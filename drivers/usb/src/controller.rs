//! xHCI 1.2 controller with bounded command/control transfers and one interrupt
//! TD per HID endpoint. Retained DMA storage is reused only after Disable Slot.
use alloc::{collections::VecDeque,vec::Vec};
use aluminos_input::{Capabilities,Event,InputSink,Led};
use crate::control::{ControlTd,PendingControl};
use crate::{hub,topology::Route};
use crate::{Error,Result,descriptors::{hid_interfaces,interval},hid::{Keyboard,Pointer},ring::{Producer,Consumer,Trb}};
mod storage;
mod bulk_regions;
mod audio;
pub use audio::{AudioDevice,AudioToken};
pub use storage::{DeviceId,StorageDevice,BulkTransport,BulkToken,UasDevice,EthernetDevice};
use storage::{Storage,PendingBulk};
const EXTRA_HID:usize=0x40000+(SLOTS+1)*0x90000;
const AUDIO_DMA:usize=EXTRA_HID+(SLOTS+1)*14*0x2000;
pub const MEMORY_BYTES:usize=AUDIO_DMA+(SLOTS+1)*0x9000;
const ENTRIES:usize=256;
const COMMAND:usize=0x1000;
const DCBAA:usize=0x2000;
const ERST:usize=0x3000;
const SLOTS:usize=32;
fn slot_base(slot:u8)->usize {0x8000+usize::from(slot)*0x5000}
fn hid_dma(slot:u8,channel:usize)->(usize,usize) {
    if channel==0{return (slot_base(slot)+0x3000,slot_base(slot)+0x4800);}
    let ring=EXTRA_HID+(usize::from(slot)*14+channel-1)*0x2000;
    (ring,ring+0x1000)
}
#[test]
fn retained_slot_dma_regions_do_not_overlap(){
    let mut regions=alloc::vec![(0,0x8000)];
    for slot in 1..=SLOTS{
        regions.push((slot_base(slot as u8),slot_base(slot as u8)+0x5000));
        regions.push((storage::arena(slot as u8),storage::arena(slot as u8)+0x90000));
        regions.push((audio::arena(slot as u8),audio::arena(slot as u8)+0x9000));
        for channel in 1..15 {let (ring,payload)=hid_dma(slot as u8,channel);assert_eq!(payload,ring+0x1000);regions.push((ring,ring+0x2000));}
    }
    regions.sort_unstable();
    assert!(regions.windows(2).all(|r|r[0].1<=r[1].0));
    assert!(regions.iter().all(|&(start,end)|start<end && end<=MEMORY_BYTES));
    assert!(DCBAA+(SLOTS+1)*8<=ERST);
}
/// Adapter owns and retains an exclusive BAR and zeroed coherent DMA memory.
/// Word operations are volatile; acquire/publish implement ISA DMA barriers.
/// Storage must remain allocated even if controller initialization fails.
pub trait Bus {
    fn base(&self)->u64;
    fn read_reg(&mut self,offset:usize)->Result<u32>;
    fn write_reg(&mut self,offset:usize,value:u32)->Result<()>;
    fn read_word(&mut self,offset:usize)->Result<u32>;
    fn write_word(&mut self,offset:usize,value:u32)->Result<()>;
    fn read_bytes(&mut self,offset:usize,output:&mut[u8])->Result<()>;
    fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<()>;
    fn acquire(&mut self);
    fn publish(&mut self);
    fn now_ns(&self)->u64;
    /// Optional observation after a bulk TD has remained in flight for 50 ms.
    fn bulk_waiting(&mut self,_slot:u8,_endpoint:u8,_bytes:usize) {}
    fn storage_cancelled(&mut self,_id:DeviceId) {}
    fn bulk_recovered(&mut self,_slot:u8,_endpoint:u8) {}
    fn storage_recovered(&mut self,_device:DeviceId,_protocol:&'static str) {}
    fn hid_report_rejected(&mut self,_slot:u8,_endpoint:u8,_completion:u8,_bytes:&[u8]) {}
}
struct Hub {descriptor:hub::Descriptor,changes:u16}
enum Hid {Keyboard(Keyboard),Pointer(Pointer),Wacom(crate::wacom::Pen),Hub(Hub)}
struct HidChannel {interface:u8,endpoint:u8,packet:u16,interrupt:Producer,pending:Option<u64>,state:Hid}
struct Slot {generation:u64,audio:Option<audio::Audio>,storage:Vec<Storage>,route:Route,parent:Option<u8>,failed:bool,control:Producer,hid:Vec<HidChannel>}
struct Collect<'a>(&'a mut VecDeque<Event>);
impl InputSink for Collect<'_> {fn batch(&mut self,e:&[Event]) {self.0.extend(e.iter().copied());}}
pub struct Controller<B:Bus> {
    identity:u64,
    bus:B,op:usize,runtime:usize,doorbell:usize,context:usize,ports:u8,slot_limit:usize,
    network_selection:crate::ethernet::Selection,
    bulk_regions:bulk_regions::Pool,
    commands:Producer,events:Consumer,slots:[Option<Slot>;SLOTS+1],
    command_wait:Option<u64>,command_result:Option<Trb>,control_wait:Option<PendingControl>,control_result:Option<Result<usize>>,
    pending_ports:u32,output:VecDeque<Event>,failed:bool,interrupts:bool,stopped:bool,
    connected:u64,disconnected:u64,leds:u8,next_generation:u64,bulk_sequence:u64,max_streams:u16,bulk_wait:Vec<PendingBulk>,audio_wait:Vec<audio::Wait>,
}
impl<B:Bus> Controller<B> {
    pub fn initialize(bus:B)->Result<Self> {Self::initialize_with_network(bus,crate::ethernet::Selection::Auto)}
    pub fn initialize_with_network(mut bus:B,network_selection:crate::ethernet::Selection)->Result<Self> {
        static NEXT_CONTROLLER:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(1);
        let identity=NEXT_CONTROLLER.fetch_update(core::sync::atomic::Ordering::Relaxed,core::sync::atomic::Ordering::Relaxed,|n|n.checked_add(1)).map_err(|_|Error::Bounds)?;
        let base=bus.base();
        if base%4096!=0 || base.checked_add(MEMORY_BYTES as u64).is_none() {return Err(Error::Bounds);}
        let cap=bus.read_reg(0)?;
        let op=(cap&255) as usize;
        if op<0x20 || op>0x100 || cap>>16<0x100 {return Err(Error::Unsupported);}
        let hcs=bus.read_reg(4)?;
        let ports=(hcs>>24) as u8;
        if hcs&255==0 || ports==0 || ports>16 || bus.read_reg(8)?&0xf800_03e0!=0 {return Err(Error::Unsupported);}
        let hcc=bus.read_reg(0x10)?;
        if hcc&1==0 {return Err(Error::Unsupported);}
        let context=if hcc&4!=0 {64}else{32};
        let runtime=(bus.read_reg(0x18)?&!31) as usize+0x20;
        let doorbell=(bus.read_reg(0x14)?&!3) as usize;
        let mut c=Self {identity,bus,network_selection,bulk_regions:bulk_regions::Pool::new(),op,runtime,doorbell,context,ports,slot_limit:((hcs&255) as usize).min(SLOTS),commands:Producer::new(base+COMMAND as u64,ENTRIES)?,events:Consumer::new(ENTRIES)?,slots:core::array::from_fn(|_|None),command_wait:None,command_result:None,control_wait:None,control_result:None,pending_ports:0,output:VecDeque::new(),failed:false,interrupts:false,stopped:false,connected:0,disconnected:0,leds:0,next_generation:1,bulk_sequence:0,max_streams:if hcc&0xf000==0{0}else{((1u32<<(((hcc>>12)&15).min(4)+1))-1).min(16) as u16},bulk_wait:Vec::new(),audio_wait:Vec::new()};
        c.bus.write_reg(op,0)?;c.wait_register(op+4,1,1)?;
        c.bus.write_reg(op,2)?;c.wait_register(op,2,0)?;c.wait_register(op+4,1<<11,0)?;
        if c.bus.read_reg(op+8)?&1==0 {return Err(Error::Unsupported);}
        c.write64(DCBAA,0)?;
        c.write64(ERST,base)?;c.bus.write_word(ERST+8,ENTRIES as u32)?;
        c.reg64(op+0x30,base+DCBAA as u64)?;c.reg64(op+0x18,(base+COMMAND as u64)|1)?;
        c.bus.write_reg(op+0x38,c.slot_limit as u32)?;
        c.bus.write_reg(runtime+8,1)?;c.reg64(runtime+0x10,base+ERST as u64)?;c.reg64(runtime+0x18,base)?;
        c.bus.write_reg(runtime+4,0)?;c.bus.publish();
        c.bus.write_reg(op,1)?;c.wait_register(op+4,1,0)?;
        for port in 1..=ports {c.pending_ports|=1<<port;}
        c.service_ports()?;c.service_hubs()?;
        Ok(c)
    }
    fn wait_register(&mut self,offset:usize,mask:u32,value:u32)->Result<()> {
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            if self.bus.read_reg(offset)?&mask==value {return Ok(());}
            if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {break;}
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn write64(&mut self,offset:usize,value:u64)->Result<()> {self.bus.write_word(offset,value as u32)?;self.bus.write_word(offset+4,(value>>32) as u32)}
    fn reg64(&mut self,offset:usize,value:u64)->Result<()> {self.bus.write_reg(offset,value as u32)?;self.bus.write_reg(offset+4,(value>>32) as u32)}
    fn write_trb(&mut self,offset:usize,trb:Trb)->Result<()> {
        self.write64(offset,trb.parameter)?;self.bus.write_word(offset+8,trb.status)?;
        self.bus.publish();self.bus.write_word(offset+12,trb.control)
    }
    fn publish_submission(&mut self,base:usize,s:crate::ring::Submission)->Result<u64> {
        // Publish the link before the final data TRB can expose it to hardware.
        if let Some((offset,trb))=s.link {self.write_trb(base+offset,trb)?;}
        self.write_trb(base+s.offset,s.trb)?;self.bus.publish();Ok(self.bus.base()+(base+s.offset) as u64)
    }
    fn command(&mut self,trb:Trb)->Result<Trb> {
        if self.command_wait.is_some() {return Err(Error::Busy);}
        let s=self.commands.submit(trb)?;
        self.command_wait=Some(self.publish_submission(COMMAND,s)?);self.command_result=None;
        self.bus.write_reg(self.doorbell,0)?;
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            self.drain(ENTRIES)?;
            if let Some(event)=self.command_result.take() {
                self.command_wait=None;self.commands.complete(1)?;
                if event.completion()!=1 {return Err(Error::Completion);}return Ok(event);
            }
            if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {break;}
        }
        self.failed=true;Err(Error::Timeout)
    }
    fn drain(&mut self,budget:usize)->Result<usize> {
        let mut count=0;
        for _ in 0..budget {
            let offset=self.events.offset();let control=self.bus.read_word(offset+12)?;
            if !self.events.ready(control) {break;}
            self.bus.acquire();
            let parameter=u64::from(self.bus.read_word(offset)?)|(u64::from(self.bus.read_word(offset+4)?)<<32);
            let event=Trb{parameter,status:self.bus.read_word(offset+8)?,control};
            self.events.advance();count+=1;
            match event.kind() {
                33=>{if self.command_wait!=Some(parameter) || self.command_result.is_some(){return Err(Error::Completion);}self.command_result=Some(event);},
                34=>{let port=(parameter>>24) as u8;if port==0||port>self.ports{return Err(Error::Completion);}self.pending_ports|=1<<port;},
                32=>self.transfer_event(event)?,
                37=>return Err(Error::Controller),
                _=>return Err(Error::Unsupported),
            }
        }
        if count!=0 {
            // Acknowledge the consumed notification before releasing EHB.
            // Clearing IP after EHB can erase a new notification raised by
            // hardware as soon as it sees the updated dequeue pointer.
            self.bus.write_reg(self.op+4,1<<3)?;
            self.bus.write_reg(self.runtime,1|if self.interrupts{2}else{0})?;
            self.reg64(self.runtime+0x18,self.bus.base()+self.events.offset() as u64|8)?;
        }
        if self.bus.read_reg(self.op+4)?&((1<<2)|(1<<12))!=0 {return Err(Error::Controller);}
        Ok(count)
    }
    fn transfer_event(&mut self,e:Trb)->Result<()> {
        let slot=e.slot();let index=usize::from(slot);
        if index==0 || index>self.slot_limit {return Err(Error::Completion);}
        if e.endpoint()==1 {
            if self.control_result.is_some() {return Err(Error::Completion);}
            self.control_result=self.control_wait.as_mut().ok_or(Error::Completion)?.accept(e)?;
            return Ok(());
        }
        if self.audio_wait.iter().any(|p|p.slot==slot && p.endpoint==e.endpoint()) || self.slots[index].as_ref().and_then(|s|s.audio.as_ref()).is_some_and(|a|a.profile.endpoint.context_index()==e.endpoint()) {return self.audio_event(e);}
        if self.bulk_wait.iter().any(|p|p.slot==slot && p.endpoint==e.endpoint()) {
            return self.bulk_event(e);
        }
        let s=self.slots[index].as_mut().ok_or(Error::Completion)?;
        let channel=s.hid.iter().position(|h|h.endpoint==e.endpoint()).ok_or(Error::Completion)?;
        let h=&mut s.hid[channel];
        if h.pending!=Some(e.parameter) {return Err(Error::Completion);}
        h.pending=None;h.interrupt.complete(1)?;
        // An unplugged port can complete its outstanding TD with USB transaction
        // error; the port change path disables the slot before any memory reuse.
        if !matches!(e.completion(),1|13) {
            let port=s.route.root_port();
            if let Some(parent)=s.parent {
                let child=s.route.port();s.failed=true;
                if let Some(Hid::Hub(h))=self.slots[usize::from(parent)].as_mut().and_then(|s|s.hid.first_mut()).map(|h|&mut h.state) {h.changes|=1<<child;return Ok(());}
            }
            if self.bus.read_reg(self.op+0x400+(usize::from(port)-1)*16)?&1==0 {self.pending_ports|=1<<port;return Ok(());}
            return Err(Error::Completion);
        }
        let residual=e.status&0x00ff_ffff;
        if residual>u32::from(h.packet){return Err(Error::Completion);}
        let n=usize::from(h.packet)-residual as usize;let mut bytes=[0;64];
        // A terminating zero-length USB packet is not an empty HID report.
        // usb-host can expose it after an exact-maxpacket gadget transfer.
        // Retire/rearm this TD without changing held keys or pointer state.
        if n==0 && e.completion()==13 {return self.submit_interrupt(slot,channel);}
        self.bus.read_bytes(hid_dma(slot,channel).1,&mut bytes[..n])?;
        let mut sink=Collect(&mut self.output);
        let result=match &mut h.state {
            Hid::Keyboard(k)=>k.report(&bytes[..n],&mut sink),Hid::Pointer(p)=>p.report(&bytes[..n],&mut sink),Hid::Wacom(p)=>p.report(&bytes[..n],&mut sink),
            Hid::Hub(h)=>{h.changes|=h.descriptor.changes(&bytes[..n])?;return Ok(());},
        };
        if let Err(error)=result {self.bus.hid_report_rejected(slot,e.endpoint(),e.completion(),&bytes[..n]);return Err(error);}
        if self.output.len()>4096 {return Err(Error::Busy);}
        // Keep one live TD. Completion ownership makes the payload writable again.
        self.submit_interrupt(slot,channel)
    }
    fn control(&mut self,slot:u8,setup:[u8;8],payload:&mut[u8])->Result<usize> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        if slot==0 || usize::from(slot)>self.slot_limit {return Err(Error::Bounds);}
        if self.control_wait.is_some() {return Err(Error::Busy);}
        let base=slot_base(slot);let data=self.bus.base()+(base+0x4000) as u64;
        let td=ControlTd::new(setup,data,payload.len().min(1024))?;
        if self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.control.available()<td.entries() {return Err(Error::Busy);}
        let result=(|| {
            if !td.incoming && td.length!=0 {self.bus.write_bytes(base+0x4000,&payload[..td.length])?;}
            let s=self.slots[usize::from(slot)].as_mut().unwrap().control.submit(td.setup)?;
            let setup_address=self.publish_submission(base+0x2000,s)?;
            let data_address=if let Some(trb)=td.data {
                let s=self.slots[usize::from(slot)].as_mut().unwrap().control.submit(trb)?;
                Some(self.publish_submission(base+0x2000,s)?)
            }else{None};
            let s=self.slots[usize::from(slot)].as_mut().unwrap().control.submit(td.status)?;
            let status_address=self.publish_submission(base+0x2000,s)?;
            self.control_wait=Some(PendingControl::new(slot,td,setup_address,data_address,status_address)?);
            self.control_result=None;
            self.bus.write_reg(self.doorbell+usize::from(slot)*4,1)?;
            let start=self.bus.now_ns();
            for _ in 0..2_000_000 {
                self.drain(ENTRIES)?;
                if let Some(result)=self.control_result.take() {
                    if result==Err(Error::Stall) {
                        let dequeue=self.slots[usize::from(slot)].as_ref().unwrap().control.dequeue();
                        self.reset_endpoint(slot,1,dequeue)?;
                        self.control_wait=None;
                        self.slots[usize::from(slot)].as_mut().unwrap().control.complete(td.entries())?;
                        return Err(Error::Stall);
                    }
                    let transferred=result?;
                    self.control_wait=None;
                    self.slots[usize::from(slot)].as_mut().unwrap().control.complete(td.entries())?;
                    if td.incoming && transferred!=0 {self.bus.read_bytes(base+0x4000,&mut payload[..transferred])?;}
                    return Ok(transferred);
                }
                if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {break;}
            }
            Err(Error::Timeout)
        })();
        // Any error after publication retains ownership. Endpoint recovery must
        // explicitly retire/reset this TD before another request can reuse it.
        if result.is_err() && result!=Err(Error::Stall) {self.failed=true;}
        result
    }
    fn descriptor(&mut self,slot:u8,kind:u8,index:u16,bytes:&mut[u8])->Result<()> {
        let n=u16::try_from(bytes.len()).map_err(|_|Error::Bounds)?;
        let transferred=self.control(slot,[if kind==0x22{0x81}else{0x80},6,0,kind,index as u8,(index>>8) as u8,n as u8,(n>>8) as u8],bytes)?;if transferred!=bytes.len(){return Err(Error::Descriptor);}Ok(())
    }
    fn configuration(&mut self,slot:u8,index:u8)->Result<Vec<u8>> {
        let mut header=[0;9];
        if self.control(slot,[0x80,6,index,2,0,0,9,0],&mut header)?!=9 || header[0]!=9 || header[1]!=2 {return Err(Error::Descriptor);}
        let length=u16::from_le_bytes([header[2],header[3]]);
        if !(9..=1024).contains(&length){return Err(Error::Descriptor);}
        let mut bytes=alloc::vec![0;usize::from(length)];
        if self.control(slot,[0x80,6,index,2,0,0,length as u8,(length>>8) as u8],&mut bytes)?!=usize::from(length) || bytes[..9]!=header {return Err(Error::Descriptor);}
        Ok(bytes)
    }
    fn input_context(&mut self,slot:u8,flags:u32)->Result<usize> {
        let base=slot_base(slot)+0x1000;
        self.bus.write_bytes(base,&[0;2112])?;self.bus.write_word(base+4,flags)?;Ok(base)
    }
    fn configure_port(&mut self,port:u8)->Result<()> {
        let offset=self.op+0x400+(usize::from(port)-1)*16;
        let status=self.bus.read_reg(offset)?;
        if status&1==0 {return Ok(());}
        let speed=((status>>10)&15) as u8;
        if !matches!(speed,1..=4) {return Err(Error::Unsupported);}
        // Preserve only power; all change bits and PED have write-one semantics.
        self.bus.write_reg(offset,(status&(1<<9))|(1<<4))?;
        self.wait_register(offset,1<<4,0)?;
        if self.bus.read_reg(offset)?&3!=3 {return Err(Error::Disconnected);}
        self.configure_device(Route::root(port)?,None,speed)
    }
    fn configure_device(&mut self,route:Route,parent:Option<u8>,speed:u8)->Result<()> {
        let slot=self.command(Trb::new(9,0,0,0))?.slot();
        if slot==0 || usize::from(slot)>self.slot_limit || self.slots[usize::from(slot)].is_some() {return Err(Error::Completion);}
        let base=slot_base(slot);
        self.bus.write_bytes(base,&[0;0x5000])?;
        self.slots[usize::from(slot)]=Some(Slot{generation:self.next_generation,audio:None,storage:Vec::new(),route,parent,failed:false,control:Producer::new(self.bus.base()+(base+0x2000) as u64,ENTRIES)?,hid:Vec::new()});
        self.next_generation=self.next_generation.checked_add(1).ok_or(Error::Bounds)?;
        self.write64(DCBAA+usize::from(slot)*8,self.bus.base()+base as u64)?;
        let input=self.input_context(slot,3)?;
        self.bus.write_word(input+self.context,route.string()|(u32::from(speed)<<20)|(1<<27))?;
        self.bus.write_word(input+self.context+4,u32::from(route.root_port())<<16)?;
        let ep=input+2*self.context;
        let initial_packet=if speed==4{512}else if speed==3{64}else{8};
        self.bus.write_word(ep+4,initial_packet<<16|4<<3|3<<1)?;
        self.write64(ep+8,(self.bus.base()+(base+0x2000) as u64)|1)?;self.bus.write_word(ep+16,8)?;
        self.bus.publish();self.command(Trb::new(11,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        let mut first=[0;8];self.descriptor(slot,1,0,&mut first)?;
        if first[0]!=18 || first[1]!=1 || (if speed==4{first[7]!=9}else{!matches!(first[7],8|16|32|64)}) {return Err(Error::Descriptor);}
        let packet=if speed==4{512}else{u32::from(first[7])};
        if packet!=initial_packet {
            let input=self.input_context(slot,2)?;
            let mut ctx=[0;64];self.bus.read_bytes(base+self.context,&mut ctx[..self.context])?;
            self.bus.write_bytes(input+2*self.context,&ctx[..self.context])?;
            let old=self.bus.read_word(input+2*self.context+4)?;
            self.bus.write_word(input+2*self.context+4,(old&0xffff)|(packet<<16))?;
            self.bus.publish();self.command(Trb::new(13,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
        }
        let mut device=[0;18];self.descriptor(slot,1,0,&mut device)?;
        if device[0]!=18 || device[1]!=1 || device[17]==0 {return Err(Error::Descriptor);}
        let config=self.configuration(slot,0)?;
        let parsed=crate::configuration::Configuration::parse(&config)?;
        use crate::ethernet::{Interface, Mode, Selection};
        let selection = self.network_selection;
        let first_mode = parsed.interfaces.iter().find(|i| i.alternate == 0 && i.class == 2)
            .map(|i| Interface::parse(&parsed, i.number)).transpose()?.map(|i| i.mode);
        // Some adapters expose a vendor-specific first configuration and ECM later.
        if !first_mode.is_some_and(|mode| selection.accepts(mode)
            && (selection != Selection::Auto || matches!(mode, Mode::Cdc { .. }))) {
            for index in 1..device[17] {
                let bytes = self.configuration(slot, index)?;
                let alternate = crate::configuration::Configuration::parse(&bytes)?;
                for control in alternate.interfaces.iter().filter(|i| i.alternate == 0 && i.class == 2) {
                    let candidate = Interface::parse(&alternate, control.number)?;
                    if selection.accepts(candidate.mode)
                        && (selection != Selection::Auto || matches!(candidate.mode, Mode::Cdc { .. })) {
                        return self.configure_functions(slot, speed, &device, &bytes);
                    }
                }
            }
            if first_mode.is_some_and(|mode| !selection.accepts(mode)) {
                return Err(Error::Unsupported);
            }
        }
        self.configure_functions(slot,speed,&device,&config)
    }
    fn configure_functions(&mut self,slot:u8,speed:u8,device:&[u8;18],config:&[u8])->Result<()> {
        let parsed=crate::configuration::Configuration::parse(config)?;
        let bulk:Vec<_>=parsed.interfaces.iter().filter(|i|i.alternate==0 && matches!(i.class,2|8)).collect();
        let audio:Vec<_>=parsed.interfaces.iter().filter(|i|i.alternate==0 && (i.class,i.subclass)==(1,1)).collect();
        // Audio retains one owner; bulk functions each own separate rings and DMA.
        if audio.len()>1 {return Err(Error::Unsupported);}
        let has_hid=parsed.interfaces.iter().any(|i|i.alternate==0 && i.class==3);
        let is_hub=device[4]==9;
        if is_hub && (!bulk.is_empty() || !audio.is_empty() || has_hid) {return Err(Error::Unsupported);}
        let hid=if has_hid {hid_interfaces(config)?}else{Vec::new()};
        if !is_hub && hid.is_empty() && bulk.is_empty() && audio.is_empty(){return Err(Error::Unsupported);}
        self.control(slot,[0,9,parsed.value,0,0,0,0,0],&mut[])?;
        for i in bulk {
            if i.class==2 {
                let interface=crate::ethernet::Interface::parse(&parsed,i.number)?;
                if !self.network_selection.accepts(interface.mode){return Err(Error::Unsupported);}
                self.configure_ethernet(slot,speed,interface)?;
            }else if i.protocol==0x62 {
                self.configure_uas(slot,speed,crate::uas::Interface::parse(&parsed,i.number,0)?)?;
            }else{
                self.configure_storage(slot,speed,crate::bot::Interface::parse(&parsed,i.number)?)?;
            }
        }
        if let Some(i)=audio.first() {
            self.configure_audio(slot,speed,crate::audio::Profile::parse(&parsed,i.number,1)?)?;
        }
        if is_hub || !hid.is_empty(){self.configure_hid(slot,speed,device,config,hid)?;}
        self.connected+=1;
        Ok(())
    }
    fn configure_hid(&mut self,slot:u8,speed:u8,device:&[u8;18],config:&[u8],hid:Vec<crate::descriptors::HidInterface>)->Result<()> {
        let base=slot_base(slot);
        let is_hub=device[4]==9;
        let interfaces=if is_hub {
            let h=hub::Interface::parse(&config)?;
            alloc::vec![crate::descriptors::HidInterface{configuration:h.configuration,interface:0,protocol:255,boot:false,endpoint:h.endpoint,packet:h.packet,interval:h.interval,report_bytes:0}]
        }else{hid};
        if interfaces.len()>15{return Err(Error::Unsupported);}
        for (channel,iface) in interfaces.iter().enumerate() {
            let (ring,_)=hid_dma(slot,channel);
            if channel!=0 {self.bus.write_bytes(ring,&[0;0x2000])?;}
            let hid=if is_hub {Hid::Hub(self.initialize_hub(slot,iface.packet,device[8..14]==[9,4,0xaa,0x55,1,1])?)}else if crate::wacom::Pen::matches(device) {
                if iface.protocol!=2 || !iface.boot || iface.packet!=8 {return Err(Error::Descriptor);}
                self.control(slot,[0x21,9,2,3,iface.interface,0,1,0],&mut[2])?;
                // QEMU registers its absolute input handler on the first report
                // poll. Fetch once before waiting for change-only interrupts.
                let mut initial=[0;7];
                if self.control(slot,[0xa1,1,2,1,iface.interface,0,7,0],&mut initial)?!=7 {return Err(Error::Descriptor);}
                crate::wacom::Sample::parse(&initial)?;
                Hid::Wacom(crate::wacom::Pen::default())
            }else if iface.protocol==1 {
                self.control(slot,[0x21,11,0,0,iface.interface,0,0,0],&mut[])?;Hid::Keyboard(Keyboard::default())
            }else{
                let mut report=alloc::vec![0;usize::from(iface.report_bytes)];self.descriptor(slot,0x22,u16::from(iface.interface),&mut report)?;
                // SET_PROTOCOL is defined only for boot interfaces. Report-only
                // tablets correctly STALL that request.
                if iface.boot {self.control(slot,[0x21,11,1,0,iface.interface,0,0,0],&mut[])?;}
                Hid::Pointer(Pointer::parse(&report)?)
            };
            if !is_hub {self.control(slot,[0x21,10,0,0,iface.interface,0,0,0],&mut[])?;}
            let endpoint=(iface.endpoint&15)*2+1;
            let input=self.input_context(slot,1|(1<<endpoint))?;
            let mut slot_ctx=[0;64];self.bus.read_bytes(base,&mut slot_ctx[..self.context])?;self.bus.write_bytes(input+self.context,&slot_ctx[..self.context])?;
            let old=self.bus.read_word(input+self.context)?;self.bus.write_word(input+self.context,(old&0x07ff_ffff)|((old>>27).max(u32::from(endpoint))<<27))?;
            let ep=input+(usize::from(endpoint)+1)*self.context;
            self.bus.write_word(ep,u32::from(interval(speed,iface.interval)?)<<16)?;
            self.bus.write_word(ep+4,u32::from(iface.packet)<<16|7<<3|3<<1)?;
            self.write64(ep+8,(self.bus.base()+ring as u64)|1)?;
            self.bus.write_word(ep+16,u32::from(iface.packet)|(u32::from(iface.packet)<<16))?;
            self.bus.publish();self.command(Trb::new(12,self.bus.base()+input as u64,0,u32::from(slot)<<24))?;
            let s=self.slots[usize::from(slot)].as_mut().unwrap();
            s.hid.push(HidChannel{interface:iface.interface,endpoint,packet:iface.packet,state:hid,interrupt:Producer::new(self.bus.base()+ring as u64,ENTRIES)?,pending:None});
            if iface.protocol==1 {self.keyboard_report(slot,iface.interface,self.leds)?;}
        }
        if !is_hub {for channel in 0..interfaces.len(){self.submit_interrupt(slot,channel)?;}}
        Ok(())
    }
    fn submit_interrupt(&mut self,slot:u8,channel:usize)->Result<()> {
        let (ring,payload)=hid_dma(slot,channel);let address=self.bus.base()+payload as u64;
        let h=self.slots[usize::from(slot)].as_mut().and_then(|s|s.hid.get_mut(channel)).ok_or(Error::Controller)?;
        if h.pending.is_some(){return Err(Error::Busy);}
        let endpoint=h.endpoint;
        let submission=h.interrupt.submit(Trb::new(1,address,u32::from(h.packet),(1<<5)|(1<<2)))?;
        let trb=self.publish_submission(ring,submission)?;
        self.slots[usize::from(slot)].as_mut().unwrap().hid[channel].pending=Some(trb);
        self.bus.write_reg(self.doorbell+usize::from(slot)*4,u32::from(endpoint))
    }
    fn service_ports(&mut self)->Result<()> {
        let pending=core::mem::take(&mut self.pending_ports);
        for port in 1..=self.ports {
            if pending&(1<<port)==0 {continue;}
            let offset=self.op+0x400+(usize::from(port)-1)*16;
            let status=self.bus.read_reg(offset)?;
            self.bus.write_reg(offset,(status&(1<<9))|(status&0x00fe_0000))?;
            let route=Route::root(port)?;
            let existing=self.slots.iter().position(|s|s.as_ref().is_some_and(|s|s.route==route));
            if existing.is_some() {
                if status&1==0 || status&(1<<17)!=0 {self.disconnect_branch(route)?;}
                else {continue;}
            }
            if status&1!=0 {self.configure_port(port)?;}
        }
        Ok(())
    }
    fn initialize_hub(&mut self,slot:u8,packet:u16,qemu:bool)->Result<Hub> {
        let mut header=[0;7];
        if self.control(slot,hub::descriptor(7),&mut header)?!=7 {return Err(Error::Descriptor);}
        let length=if qemu{hub::Descriptor::qemu_length(&header)?}else{hub::Descriptor::length(&header)?};let mut bytes=alloc::vec![0;length];
        if self.control(slot,hub::descriptor(length as u8),&mut bytes)?!=length {return Err(Error::Descriptor);}
        let descriptor=if qemu{hub::Descriptor::parse_qemu(&bytes)?}else{hub::Descriptor::parse(&bytes)?};
        if usize::from(packet)<descriptor.bitmap_bytes(){return Err(Error::Descriptor);}
        for port in 1..=descriptor.ports {self.control(slot,hub::power(port)?,&mut[])?;}
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            if self.bus.now_ns().saturating_sub(start)>=descriptor.power_good_ns {
                return Ok(Hub{descriptor,changes:((1u32<<(descriptor.ports+1))-2) as u16});
            }
            core::hint::spin_loop();
        }
        Err(Error::Timeout)
    }
    fn hub_status(&mut self,slot:u8,port:u8)->Result<hub::PortStatus> {
        let mut bytes=[0;4];
        if self.control(slot,hub::status(port)?,&mut bytes)?!=4 {return Err(Error::Descriptor);}
        hub::PortStatus::parse(&bytes)
    }
    fn hub_ack(&mut self,slot:u8,port:u8,status:hub::PortStatus)->Result<()> {
        for request in status.clear_requests(port)? {self.control(slot,request,&mut[])?;}Ok(())
    }
    fn disconnect_branch(&mut self,route:Route)->Result<()> {
        // Descendants must release endpoint ownership before their hub slot.
        for depth in (route.depth()..=5).rev() {
            for index in 1..=SLOTS {
                if !self.slots[index].as_ref().is_some_and(|s|s.route.depth()==depth && (s.route==route || s.route.below(route))) {continue;}
                for p in self.bulk_wait.iter_mut().filter(|p|usize::from(p.slot)==index) {p.retiring=true;p.result=None;}
                for p in self.audio_wait.iter_mut().filter(|p|usize::from(p.slot)==index){p.retiring=true;p.result=None;}
                let fence=self.command(Trb::new(10,0,0,(index as u32)<<24)).map(|_|());
                self.bulk_regions.retire(index as u8,fence)?;
                for p in self.audio_wait.iter_mut().filter(|p|usize::from(p.slot)==index){p.result=Some(Err(Error::Disconnected));}
                for p in self.bulk_wait.iter_mut().filter(|p|usize::from(p.slot)==index) {p.result=Some(Err(Error::Disconnected));}
                let mut s=self.slots[index].take().unwrap();let mut sink=Collect(&mut self.output);
                for h in &mut s.hid {match &mut h.state {
                    Hid::Keyboard(k)=>k.disconnect(&mut sink),Hid::Pointer(p)=>p.disconnect(&mut sink),
                    Hid::Wacom(p)=>p.disconnect(&mut sink),Hid::Hub(_)=>{},
                }}
                self.write64(DCBAA+index*8,0)?;self.disconnected+=1;
            }
        }
        Ok(())
    }
    fn service_hub_port(&mut self,slot:u8,port:u8)->Result<()> {
        let route=self.slots[usize::from(slot)].as_ref().ok_or(Error::Disconnected)?.route.child(port)?;
        let status=self.hub_status(slot,port)?;self.hub_ack(slot,port,status)?;
        let existing=self.slots.iter().position(|s|s.as_ref().is_some_and(|s|s.route==route));
        if let Some(index)=existing {
            if !status.connected() || status.changes&1!=0 || !status.ready() {self.disconnect_branch(route)?;}
            else {
                if self.slots[index].as_ref().unwrap().failed {return Err(Error::Completion);}
                return Ok(());
            }
        }
        if !status.connected() {return Ok(());}
        self.control(slot,hub::reset(port)?,&mut[])?;
        let start=self.bus.now_ns();
        for _ in 0..2_000_000 {
            let status=self.hub_status(slot,port)?;
            if !status.connected(){self.hub_ack(slot,port,status)?;return Ok(());}
            if status.ready() {
                self.hub_ack(slot,port,status)?;
                return self.configure_device(route,Some(slot),status.speed()?);
            }
            if self.bus.now_ns().saturating_sub(start)>1_000_000_000 {return Err(Error::Timeout);}
        }
        Err(Error::Timeout)
    }
    fn service_hubs(&mut self)->Result<()> {
        // New nested hubs may reuse a lower slot number. Iterate to a bounded
        // fixed point before rearming any level-triggered hub notification.
        for _ in 0..=SLOTS {
            let mut worked=false;
            for slot in 1..=SLOTS {
                let changes=match self.slots[slot].as_mut().and_then(|s|s.hid.first_mut()).map(|h|&mut h.state) {
                    Some(Hid::Hub(h))=>core::mem::take(&mut h.changes),_=>continue,
                };
                if changes==0 {continue;}worked=true;
                if changes&1!=0 {
                    let mut status=[0;4];
                    if self.control(slot as u8,[0xa0,0,0,0,0,0,4,0],&mut status)?!=4 {return Err(Error::Descriptor);}
                    if status[0]&2!=0 {return Err(Error::Controller);}
                    for bit in 0..2 {if status[2]&(1<<bit)!=0 {self.control(slot as u8,[0x20,1,bit,0,0,0,0,0],&mut[])?;}}
                }
                for port in 1..=15 {if changes&(1<<port)!=0 {self.service_hub_port(slot as u8,port)?;}}
            }
            if !worked {
                for slot in 1..=SLOTS {
                    if self.slots[slot].as_ref().is_some_and(|s|s.hid.first().is_some_and(|h|matches!(h.state,Hid::Hub(_)) && h.pending.is_none())) {self.submit_interrupt(slot as u8,0)?;}
                }
                return Ok(());
            }
        }
        Err(Error::Busy)
    }
    pub fn capabilities(&self)->Capabilities {
        let mut c=Capabilities::default();
        for h in self.slots.iter().flatten().flat_map(|s|&s.hid) {match &h.state {Hid::Keyboard(_)=>c.keyboard=true,Hid::Pointer(p)=>if p.absolute(){c.absolute_pointer=true}else{c.relative_pointer=true},Hid::Wacom(_)=>c.absolute_pointer=true,Hid::Hub(_)=>{}}}
        c
    }
    fn keyboard_report(&mut self,slot:u8,interface:u8,leds:u8)->Result<()> {
        self.control(slot,[0x21,9,0,2,interface,0,1,0],&mut[leds])?;Ok(())
    }
    pub fn set_led(&mut self,led:Led,enabled:bool)->Result<()> {
        if self.failed || self.stopped {return Err(Error::Controller);}
        let bit=match led {Led::NumLock=>1,Led::CapsLock=>2,Led::ScrollLock=>4};
        let leds=if enabled {self.leds|bit}else{self.leds&!bit};
        let mut found=false;
        for slot in 1..=SLOTS {
            let interfaces:Vec<_>=self.slots[slot].iter().flat_map(|s|&s.hid).filter_map(|h|matches!(h.state,Hid::Keyboard(_)).then_some(h.interface)).collect();
            for interface in interfaces {self.keyboard_report(slot as u8,interface,leds)?;found=true;}
        }
        self.leds=leds;
        if !found {return Err(Error::Unsupported);}
        Ok(())
    }
    pub fn poll(&mut self,budget:usize,sink:&mut dyn InputSink)->Result<usize> {
        if self.failed || self.stopped{return Err(Error::Controller);}
        let result=(||{let n=self.drain(budget.min(ENTRIES))?;self.service_ports()?;self.service_hubs()?;
            let events:Vec<_>=self.output.drain(..).collect();if !events.is_empty(){sink.batch(&events);}Ok(n)})();
        if result.is_err(){self.failed=true;sink.batch(&[Event::Resynchronize]);}result
    }
    pub fn enable_interrupts(&mut self)->Result<()> {
        self.bus.write_reg(self.runtime,3)?;self.bus.write_reg(self.op,5)?;self.interrupts=true;Ok(())
    }
    pub fn prepare_wait(&mut self)->Result<bool> {
        if self.failed || self.stopped{return Err(Error::Controller);}
        let ready=self.audio_wait.iter().any(|p|p.result.is_some()) || self.bulk_wait.iter().any(|p|p.result.is_some()) || self.pending_ports!=0 || self.slots.iter().flatten().flat_map(|s|&s.hid).any(|h|matches!(&h.state,Hid::Hub(h) if h.changes!=0)) || !self.output.is_empty() || self.events.ready(self.bus.read_word(self.events.offset()+12)?);
        self.bus.acquire();Ok(ready)
    }
    pub fn shutdown(&mut self)->Result<()> {
        if self.stopped{return Ok(());}
        self.bus.write_reg(self.runtime,1)?;self.bus.write_reg(self.op,0)?;self.wait_register(self.op+4,1,1)?;
        for p in &mut self.bulk_wait {p.retiring=true;p.result=Some(Err(Error::Disconnected));}
        for p in &mut self.audio_wait{p.retiring=true;p.result=Some(Err(Error::Disconnected));}
        self.interrupts=false;self.stopped=true;Ok(())
    }
    pub fn counts(&self)->(u64,u64) {(self.connected,self.disconnected)}
    pub fn bus_mut(&mut self)->&mut B {&mut self.bus}
}
