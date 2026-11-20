//! A USB owner executes storage work; BlockDevice clients exchange owned bytes
//! only. Channel locks never span controller access, DMA waits or notifications.
use alloc::{sync::Arc,vec::Vec};
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use crate::{bot,uas,scsi,controller::{Bus,Controller,DeviceId}};
pub trait Notify:Send+Sync {
    fn request(&self);
    fn completion(&self);
}
mod active;
mod transport;
use transport::Protocol;
use active::Active;
enum Request {Read{sector:u64,sectors:u32},Write{sector:u64,bytes:Vec<u8>},Flush}
struct State {request:Option<Request>,result:Option<Result<Completion,Error>>,busy:bool,closed:bool,notify:Option<Arc<dyn Notify>>}
struct Channel {state:spin::Mutex<State>}
impl Channel {
    fn new()->Arc<Self> {Arc::new(Self{state:spin::Mutex::new(State{request:None,result:None,busy:false,closed:false,notify:None})})}
    fn finish(&self,result:Result<Completion,Error>) {
        let notify={let mut s=self.state.lock();if s.closed{return;}assert!(s.busy && s.result.is_none());s.result=Some(result);s.notify.clone()};
        if let Some(n)=notify {n.completion();}
    }
    fn close(&self) {
        let notify={let mut s=self.state.lock();s.closed=true;s.request=None;
            if s.busy && s.result.is_none(){s.result=Some(Err(Error::Device));}s.notify.clone()};
        if let Some(n)=notify {n.completion();}
    }
}
pub struct Client {channel:Arc<Channel>,geometry:Geometry,flush:bool}
impl Drop for Client {
    fn drop(&mut self) {
        // There is no remaining consumer to notify. Only an unfinished
        // request needs to wake its owner for cancellation.
        let notify={let mut s=self.channel.state.lock();
            let pending=s.busy && s.result.is_none();s.closed=true;s.request=None;s.result=None;s.busy=false;
            if pending{s.notify.clone()}else{None}};
        if let Some(n)=notify {n.request();}
    }
}
impl Client {
    /// Install before requests can be submitted. The runtime's IRQ mask policy
    /// applies to channel access just as it does to its other device queues.
    pub fn set_notifier(&mut self,notify:Arc<dyn Notify>)->Result<(),Error> {
        let mut s=self.channel.state.lock();if s.busy || s.notify.is_some(){return Err(Error::Busy);}s.notify=Some(notify);Ok(())
    }
    fn range(&self,sector:u64,sectors:u32)->Result<(),Error> {
        if sectors==0 || sectors>8
            || sector.checked_add(u64::from(sectors)).is_none_or(|end|end>self.geometry.sectors){return Err(Error::Bounds);}Ok(())
    }
    fn submit(&mut self,request:Request)->Result<(),Error> {
        let notify={let mut s=self.channel.state.lock();if s.closed{return Err(Error::Device);}if s.busy{return Err(Error::Busy);}
            s.request=Some(request);s.busy=true;s.notify.clone()};
        if let Some(n)=notify {n.request();}Ok(())
    }
}
impl BlockDevice for Client {
    fn geometry(&self)->Geometry {self.geometry}
    fn queue_depth(&self)->usize {1}
    fn max_transfer_sectors(&self)->u32 {8}
    fn supports_flush(&self)->bool {self.flush}
    fn try_read(&mut self,sector:u64,sectors:u32)->Result<(),Error> {self.range(sector,sectors)?;self.submit(Request::Read{sector,sectors})}
    fn try_write(&mut self,sector:u64,bytes:&[u8])->Result<(),Error> {
        if self.geometry.read_only{return Err(Error::ReadOnly);}
        if bytes.len()%512!=0 {return Err(Error::Bounds);}
        let sectors=u32::try_from(bytes.len()/512).map_err(|_|Error::Bounds)?;self.range(sector,sectors)?;
        let mut owned=Vec::new();owned.try_reserve_exact(bytes.len()).map_err(|_|Error::Resources)?;owned.extend_from_slice(bytes);
        self.submit(Request::Write{sector,bytes:owned})
    }
    fn try_flush(&mut self)->Result<(),Error> {if !self.flush{return Err(Error::Unsupported);}self.submit(Request::Flush)}
    fn poll(&mut self)->Result<Option<Completion>,Error> {
        let mut s=self.channel.state.lock();if let Some(result)=s.result.take(){s.busy=false;return result.map(Some);}
        if s.closed{return Err(Error::Device);}Ok(None)
    }
    fn prepare_wait(&mut self)->Result<bool,Error> {
        let s=self.channel.state.lock();if s.result.is_some(){return Ok(true);}if s.closed{return Err(Error::Device);}
        if s.notify.is_none(){return Err(Error::Unsupported);}Ok(false)
    }
}
struct Lun {disk:scsi::Disk,channel:Arc<Channel>}
struct Device {id:DeviceId,protocol:Option<Protocol>,luns:Vec<Lun>}
impl Drop for Device {fn drop(&mut self){for lun in &self.luns {lun.channel.close();}}}
/// Own alongside the controller, on its service home. Every logical disk has
/// one non-clonable client; dropping/reusing a USB slot cannot revive old clients.
pub struct Storage {discovery_error:Option<(u8,scsi::Error)>,devices:Vec<Device>,published:Vec<(DeviceId,u8,Client)>,cursor:usize,active:Option<Active>}
impl Default for Storage {fn default()->Self {Self{discovery_error:None,devices:Vec::new(),published:Vec::new(),cursor:0,active:None}}}
impl Storage {
    pub fn discovery_error(&self)->Option<(u8,scsi::Error)> {self.discovery_error}
    pub fn take_clients(&mut self)->Vec<(DeviceId,u8,Client)> {core::mem::take(&mut self.published)}
    /// Probe unclaimed LUNs before runtime publication, retaining all other clients.
    pub fn select_client<E>(&mut self,mut probe:impl FnMut(&mut Self,u8,&mut Client)->Result<bool,E>)->Result<Option<Client>,E> {
        let mut clients=self.take_clients();
        let index=clients.iter_mut().enumerate().find_map(|(i,(_,lun,client))|match probe(self,*lun,client){
            Ok(false)=>None,Ok(true)=>Some(Ok(i)),Err(error)=>Some(Err(error)),
        });
        let selected=index.transpose().map(|index|index.map(|i|clients.remove(i).2));
        self.published=clients;
        selected
    }
    pub fn ready(&self)->bool {
        if let Some(active)=&self.active{return active.channel.state.lock().closed;}
        self.devices.iter().any(|d|d.luns.iter().any(|l|l.channel.state.lock().request.is_some()))
    }
    pub fn refresh<B:Bus>(&mut self,controller:&mut Controller<B>)->crate::Result<()> {
        let bot_devices=controller.storage_devices();let uas_devices=controller.uas_devices();
        let current:Vec<_>=bot_devices.iter().map(|d|d.id).chain(uas_devices.iter().map(|d|d.id)).collect();
        if self.active.as_ref().is_some_and(|a|!current.contains(&a.id)) {
            let mut active=self.active.take().unwrap();
            if active.protocol.active(){active.protocol.cancel(&mut controller.retiring_storage_transport(active.id))?;}
            active.channel.close();
        }
        self.devices.retain(|d|current.contains(&d.id));
        self.published.retain(|(id,_,_)|current.contains(id));
        // Discovery still uses synchronous SCSI; defer a new disk until the
        // current request has returned the controller's bounded bulk slot.
        if self.active.is_some(){return Ok(());}
        for descriptor in bot_devices {
            if self.devices.iter().any(|d|d.id==descriptor.id){continue;}
            let mut transport=controller.storage_transport(descriptor.id)?;
            let mut bot=bot::Device::discover(&mut transport,descriptor.interface)?;let mut disks=Vec::new();
            for lun in 0..=bot.max_lun() {
                let mut commands=scsi::BotCommands{device:&mut bot,transport:&mut transport};
                let disk=scsi::Disk::discover(&mut commands,lun).map_err(|e|{self.discovery_error=Some((lun,e));crate::Error::Completion})?;
                disks.push(disk);
            }
            self.publish(descriptor.id,Protocol::Bot(bot::AsyncDevice::new(bot)),disks)?;
        }
        for descriptor in uas_devices {
            if self.devices.iter().any(|d|d.id==descriptor.id){continue;}
            let mut transport=controller.storage_transport(descriptor.id)?;
            let mut device=uas::Device::new(descriptor.interface)?;let mut disks=Vec::new();
            let mut commands=uas::Commands::new(&mut device,&mut transport);
            let addresses=scsi::report_luns(&mut commands).map_err(|e|{self.discovery_error=Some((0,e));crate::Error::Completion})?;
            for lun in addresses {
                let disk=scsi::Disk::discover(&mut commands,lun).map_err(|e|{self.discovery_error=Some((lun,e));crate::Error::Completion})?;
                disks.push(disk);
            }
            self.publish(descriptor.id,Protocol::Uas{device,ticket:None},disks)?;
        }
        Ok(())
    }
    fn publish(&mut self,id:DeviceId,protocol:Protocol,disks:Vec<scsi::Disk>)->crate::Result<()> {
        let mut luns=Vec::new();let mut published=Vec::new();
        for disk in disks {
            let channel=Channel::new();let block_sectors=disk.capacity.block_bytes/512;
            let geometry=Geometry{sectors:disk.capacity.blocks.checked_mul(u64::from(block_sectors)).ok_or(crate::Error::Bounds)?,read_only:disk.read_only};
            published.push((id,disk.lun,Client{channel:channel.clone(),geometry,flush:disk.supports_flush}));luns.push(Lun{disk,channel});
        }
        self.devices.push(Device{id,protocol:Some(protocol),luns});self.published.extend(published);Ok(())
    }
    /// At most one bulk receipt per call. A waiting transfer does not keep
    /// ready() asserted just because another LUN has a queued request.
    pub fn advance<B:Bus>(&mut self,controller:&mut Controller<B>)->usize {
        if let Some(mut active)=self.active.take() {
            if active.channel.state.lock().closed {
                if active.protocol.active() && active.protocol.cancel(&mut controller.retiring_storage_transport(active.id)).is_err() {
                    self.active=Some(active);return 0;
                }
                controller.bus_mut().storage_cancelled(active.id);
                self.finish(controller,active,Err(Error::Device));return 1;
            }
            match active.advance(controller) {
                Ok(None)=>{self.active=Some(active);return 0;},
                Ok(Some(completion))=>self.finish(controller,active,Ok(completion)),
                Err(error)=>self.finish(controller,active,Err(error)),
            }
            return 1;
        }
        let total:usize=self.devices.iter().map(|d|d.luns.len()).sum();
        for offset in 0..total {
            let index=(self.cursor+offset)%total;let mut relative=index;
            for device in &mut self.devices {
                if relative>=device.luns.len(){relative-=device.luns.len();continue;}
                let lun=&device.luns[relative];let request=lun.channel.state.lock().request.take();
                let Some(request)=request else{break;};self.cursor=(index+1)%total;
                let mut active=Active::new(device.id,lun,device.protocol.take().expect("idle storage owner"),request);
                match active.begin(controller) {
                    Ok(())=>self.active=Some(active),
                    Err(error)=>self.finish(controller,active,Err(error)),
                }
                return 1;
            }
        }0
    }
    fn finish<B:Bus>(&mut self,controller:&mut Controller<B>,mut active:Active,result:Result<Completion,Error>){
        if active.protocol.active() && active.protocol.cancel(&mut controller.retiring_storage_transport(active.id)).is_err(){
            active.channel.close();self.active=Some(active);return;
        }
        if result.is_err() && active.protocol.needs_recovery() {
            if let Ok(mut t)=controller.storage_transport(active.id) {
                if active.protocol.recover(&mut t).is_ok(){controller.bus_mut().storage_recovered(active.id,active.protocol.name());}
            }
        }
        if active.protocol.active() && active.protocol.cancel(&mut controller.retiring_storage_transport(active.id)).is_err(){
            active.channel.close();self.active=Some(active);return;
        }
        let id=active.id;let channel=active.channel.clone();
        assert!(!active.protocol.active());let protocol=active.protocol;
        if let Some(device)=self.devices.iter_mut().find(|d|d.id==id){assert!(device.protocol.is_none());device.protocol=Some(protocol);}
        channel.finish(result);
    }
    pub fn deadline<B:Bus>(&self,controller:&mut Controller<B>)->crate::Result<Option<u64>>{
        let Some(active)=self.active.as_ref() else{return Ok(None);};
        active.protocol.deadline(&controller.storage_transport(active.id)?)
    }
    /// Compatibility driver for synchronous callers/model tests. Native owners
    /// use advance + deadline and park on their shared IRQ/request event.
    pub fn poll<B:Bus>(&mut self,controller:&mut Controller<B>)->usize {
        let mut work=0;
        for _ in 0..2_000_000 {
            work|=self.advance(controller);
            if self.active.is_none(){return work;}
            if self.active.as_ref().is_some_and(|a|a.channel.state.lock().closed){return work;}
        }
        if let Some(mut active)=self.active.take() {
            let result=active.protocol.cancel(&mut controller.retiring_storage_transport(active.id));
            if result.is_err(){active.channel.close();self.active=Some(active);return 1;}
            self.finish(controller,active,Err(Error::Timeout));
        }1
    }
    pub fn close(&mut self) {self.devices.clear();self.published.clear();self.active=None;}

}
fn map_usb(e:crate::Error)->Error {match e {crate::Error::Timeout=>Error::Timeout,crate::Error::Busy=>Error::Busy,crate::Error::Bounds=>Error::Bounds,_=>Error::Device}}
fn map_scsi(e:scsi::Error)->Error {match e {scsi::Error::Transport(e)=>map_usb(e),scsi::Error::Bounds=>Error::Bounds,scsi::Error::Unsupported=>Error::Unsupported,_=>Error::Device}}
#[cfg(test)]
fn perform<C:scsi::Commands>(disk:&scsi::Disk,c:&mut C,request:Request)->Result<Completion,Error> {
    if matches!(request,Request::Flush){disk.flush(c).map_err(map_scsi)?;return Ok(Completion::Flush);}
    let (sector,length)=match &request {Request::Read{sector,sectors}=>(*sector,*sectors as usize*512),Request::Write{sector,bytes}=>(*sector,bytes.len()),Request::Flush=>unreachable!()};
    let writing=matches!(request,Request::Write{..});
    let mut output=Vec::new();if !writing{output.try_reserve_exact(length).map_err(|_|Error::Resources)?;output.resize(length,0);}
    let block_bytes=disk.capacity.block_bytes as usize;let scale=(block_bytes/512) as u64;
    let mut block=[0u8;4096];let mut consumed=0;
    while consumed<length {
        let position=sector+consumed as u64/512;let lba=position/scale;let offset=(position%scale) as usize*512;
        let count=(block_bytes-offset).min(length-consumed);
        // Sub-block writes preserve neighbours under the sole USB owner. A
        // command failure is returned without replaying any earlier write.
        if !writing || offset!=0 || count!=block_bytes {disk.read(c,lba,&mut block[..block_bytes]).map_err(map_scsi)?;}
        if let Request::Write{bytes,..}=&request {
            block[offset..offset+count].copy_from_slice(&bytes[consumed..consumed+count]);disk.write(c,lba,&block[..block_bytes]).map_err(map_scsi)?;
        }else{output[consumed..consumed+count].copy_from_slice(&block[offset..offset+count]);}
        consumed+=count;
    }
    if writing {Ok(Completion::Write{sector,sectors:(length/512) as u32})}else{Ok(Completion::Read{sector,data:output.into()})}
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::{AtomicUsize,Ordering};
    struct Wake {requests:AtomicUsize,completions:AtomicUsize}
    impl Notify for Wake {
        fn request(&self){self.requests.fetch_add(1,Ordering::SeqCst);}
        fn completion(&self){self.completions.fetch_add(1,Ordering::SeqCst);}
    }
    fn client()->Client {Client{channel:Channel::new(),geometry:Geometry{sectors:64,read_only:false},flush:true}}
    #[test]fn close_receipt_wins_over_late_owner_completion(){
        let mut c=client();c.try_flush().unwrap();c.channel.close();
        c.channel.finish(Ok(Completion::Flush));assert_eq!(c.poll(),Err(Error::Device));
        c.channel.finish(Ok(Completion::Flush));assert_eq!(c.poll(),Err(Error::Device));
    }
    #[test]fn queue_notification_busy_completion_and_close_contract() {
        let mut c=client();assert_eq!(c.prepare_wait(),Err(Error::Unsupported));
        let wake=Arc::new(Wake{requests:AtomicUsize::new(0),completions:AtomicUsize::new(0)});c.set_notifier(wake.clone()).unwrap();
        assert_eq!(c.prepare_wait(),Ok(false));c.try_read(63,1).unwrap();assert_eq!(wake.requests.load(Ordering::SeqCst),1);
        assert_eq!(c.try_flush(),Err(Error::Busy));assert_eq!(c.prepare_wait(),Ok(false));
        c.channel.state.lock().request.take();c.channel.finish(Err(Error::Timeout));
        assert_eq!(c.prepare_wait(),Ok(true));assert_eq!(wake.completions.load(Ordering::SeqCst),1);
        assert_eq!(c.poll(),Err(Error::Timeout));assert_eq!(c.prepare_wait(),Ok(false));
        c.try_flush().unwrap();c.channel.close();assert_eq!(c.prepare_wait(),Ok(true));assert_eq!(c.poll(),Err(Error::Device));
        assert_eq!(c.try_read(0,1),Err(Error::Device));assert_eq!(c.prepare_wait(),Err(Error::Device));
    }
    #[test]fn invalid_admission_does_not_mutate_request_slot() {
        let mut c=client();for (sector,sectors) in [(0,0),(0,9),(64,1),(u64::MAX,1)] {assert_eq!(c.try_read(sector,sectors),Err(Error::Bounds));}
        assert_eq!(c.try_write(0,&[0;513]),Err(Error::Bounds));assert!(!c.channel.state.lock().busy);
        c.geometry.read_only=true;assert_eq!(c.try_write(0,&[0;512]),Err(Error::ReadOnly));assert!(!c.channel.state.lock().busy);
    }
    struct Memory {bytes:Vec<u8>,reads:usize,writes:usize,fail_at:Option<usize>}
    impl scsi::Commands for Memory {
        fn execute(&mut self,lun:u8,cdb:&[u8],data:bot::Data<'_>)->crate::Result<bot::Completion> {
            assert_eq!(lun,0);let at=u64::from_be_bytes(cdb[2..10].try_into().unwrap()) as usize*4096;
            assert_eq!(&cdb[10..14],&1u32.to_be_bytes());
            match data {
                bot::Data::In(bytes)=>{assert_eq!(cdb[0],0x88);self.reads+=1;bytes.copy_from_slice(&self.bytes[at..at+4096]);},
                bot::Data::Out(bytes)=>{assert_eq!(cdb[0],0x8a);self.writes+=1;if self.fail_at==Some(self.writes){return Err(crate::Error::Timeout);}self.bytes[at..at+4096].copy_from_slice(bytes);},
                _=>panic!("memory command"),
            }
            Ok(bot::Completion{status:bot::Status::Passed,processed:4096})
        }
    }
    fn disk()->scsi::Disk {scsi::Disk{lun:0,capacity:scsi::Capacity{blocks:4,block_bytes:4096},read_only:false,supports_flush:true}}
    #[test]fn subblock_read_write_crosses_4k_boundary_and_preserves_neighbours() {
        let original:Vec<_>=(0..16384).map(|i|(i%251) as u8).collect();
        let mut m=Memory{bytes:original.clone(),reads:0,writes:0,fail_at:None};
        perform(&disk(),&mut m,Request::Write{sector:7,bytes:alloc::vec![0xa5;4096]}).unwrap();
        assert_eq!((m.reads,m.writes),(2,2));assert_eq!(&m.bytes[..3584],&original[..3584]);assert_eq!(&m.bytes[3584..7680],&[0xa5;4096]);assert_eq!(&m.bytes[7680..],&original[7680..]);
        let Completion::Read{sector:7,data}=perform(&disk(),&mut m,Request::Read{sector:7,sectors:8}).unwrap() else{panic!("read")};assert_eq!(data.as_ref(),&[0xa5;4096]);
    }
    #[test]fn aligned_write_skips_read_and_partial_failure_is_not_replayed() {
        let mut m=Memory{bytes:alloc::vec![0;16384],reads:0,writes:0,fail_at:None};
        perform(&disk(),&mut m,Request::Write{sector:8,bytes:alloc::vec![1;4096]}).unwrap();assert_eq!((m.reads,m.writes),(0,1));
        m.fail_at=Some(3);
        assert_eq!(perform(&disk(),&mut m,Request::Write{sector:7,bytes:alloc::vec![2;4096]}),Err(Error::Timeout));
        assert_eq!(m.writes,3);assert_eq!(&m.bytes[3584..4096],&[2;512]);assert_eq!(&m.bytes[4096..8192],&[1;4096]);
    }
}
