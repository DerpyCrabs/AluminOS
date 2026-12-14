//! Discoverable NVMe namespace channels. MMIO/DMA never leave the service home.
#![forbid(unsafe_code)]
use alloc::{sync::Arc,vec::Vec};
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use aluminos_nvme::{channel::{self,Client,Server,Notify,SchedTicket,Scheduler,Work,Ticket},identify::Namespace};
use crate::completion_event::Event;
use core::sync::atomic::{AtomicU64,AtomicUsize,Ordering};

static NEXT_BLOCK_CH: AtomicUsize = AtomicUsize::new(0);
static NEXT_BLOCK_EPOCH: AtomicU64 = AtomicU64::new(1);

struct DerpBlockScheduler {
    ch: usize,
    epoch: u64,
}

impl DerpBlockScheduler {
    fn open(depth: usize, capacity: u64, limit: u32) -> Option<Arc<dyn Scheduler>> {
        let ch = NEXT_BLOCK_CH.fetch_add(1, Ordering::AcqRel);
        if ch >= 16 {
            return None;
        }
        let epoch = NEXT_BLOCK_EPOCH.fetch_add(1, Ordering::AcqRel);
        if !crate::derpl_bridge::dma_block_open(ch, epoch, depth, capacity, limit) {
            return None;
        }
        Some(Arc::new(Self { ch, epoch }))
    }
}

impl Scheduler for DerpBlockScheduler {
    fn submit(&self, op: u32, sector: u64, sectors: u32) -> Option<SchedTicket> {
        let t = crate::derpl_bridge::dma_block_submit(self.ch, self.epoch, op, sector, sectors);
        (t.sequence != 0).then_some(SchedTicket { sequence: t.sequence, slot: t.slot, channel: t.channel })
    }
    fn take(&self, peek: bool) -> Option<SchedTicket> {
        let t = crate::derpl_bridge::dma_block_take(self.ch, self.epoch, peek);
        (t.sequence != 0).then_some(SchedTicket { sequence: t.sequence, slot: t.slot, channel: t.channel })
    }
    fn finish(&self, ticket: SchedTicket) -> bool {
        crate::derpl_bridge::dma_block_finish(
            self.ch,
            self.epoch,
            crate::derpl_bridge::DmaBlockTicket {
                sequence: ticket.sequence,
                slot: ticket.slot,
                channel: ticket.channel,
            },
        )
    }
    fn poll(&self, peek: bool) -> Option<SchedTicket> {
        let t = crate::derpl_bridge::dma_block_poll(self.ch, self.epoch, peek);
        (t.sequence != 0).then_some(SchedTicket { sequence: t.sequence, slot: t.slot, channel: t.channel })
    }
    fn close(&self) {
        let _ = crate::derpl_bridge::dma_block_close(self.ch, self.epoch);
    }
}
fn masked<T>(f:impl FnOnce()->T)->T {crate::arch::runtime::with_local_interrupts_masked(f)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Key {pub owner:u64,pub namespace:u32}
#[derive(Clone,Copy)]
pub(crate) struct Descriptor {pub key:Key,pub geometry:Geometry,pub available:bool}
struct Entry {key:Key,geometry:Geometry,client:Option<Client>,event:Arc<Event>}
struct Controller { owner: u64, entries: Vec<Entry> }
struct Directory { next: u64, controllers: Vec<Controller> }
impl Directory {
    fn find(&mut self, key: Key) -> Option<&mut Entry> {
        self.controllers.iter_mut().find(|c| c.owner == key.owner)?
            .entries.iter_mut().find(|entry| entry.key == key)
    }
}
static DIRECTORY: crate::local_lock::LocalLock<Directory> =
    crate::local_lock::LocalLock::new(Directory { next: 1, controllers: Vec::new() });
struct Notification {owner:Arc<Event>,client:Arc<Event>}
impl Notify for Notification {
    fn request(&self){self.owner.notify();}
    fn completion(&self){self.client.notify();}
}
pub(crate) struct Publisher {owner:u64,servers:Vec<(u32,Server)>,cursor:usize}
impl Publisher {
    pub(crate) fn new(namespaces:&[Namespace],max_bytes:usize,request:Arc<Event>)->Result<Self,Error> {masked(||{
        let owner = DIRECTORY.with(|directory| {
            let id = directory.next;
            directory.next = id.checked_add(1).ok_or(Error::Resources)?;
            Ok::<_, Error>(id)
        })?;
        let mut servers = Vec::new();
        let mut entries = Vec::new();
        servers.try_reserve_exact(namespaces.len()).map_err(|_| Error::Resources)?;
        entries.try_reserve_exact(namespaces.len()).map_err(|_| Error::Resources)?;
        for ns in namespaces {
            let event=Event::new().ok_or(Error::Resources)?;
            let factor = ns.block_bytes() as usize / 512;
            let blocks = (max_bytes / 512).checked_div(factor).ok_or(Error::Bounds)?;
            let sectors = (blocks * factor).checked_sub(factor - 1).ok_or(Error::Bounds)?;
            let max = u32::try_from(sectors).map_err(|_| Error::Bounds)?;
            let geometry=Geometry{sectors:ns.sectors(),read_only:ns.read_only()};
            let notify=Arc::new(Notification{owner:request.clone(),client:event.clone()});
            let sched = DerpBlockScheduler::open(4, geometry.sectors, max);
            let (client,server)=channel::pair_with_scheduler(geometry,max,4,notify,sched)?;
            servers.push((ns.id(),server));
            entries.push(Entry{key:Key{owner,namespace:ns.id()},geometry,client:Some(client),event});
        }
        DIRECTORY.with(|directory| {
            directory.controllers.try_reserve(1).map_err(|_| Error::Resources)?;
            directory.controllers.push(Controller { owner, entries: core::mem::take(&mut entries) });
            Ok::<_, Error>(())
        })?;
        Ok(Self { owner, servers, cursor: 0 })
    })}
    pub(crate) fn take(&mut self)->Option<(u32,Work)> {masked(||{
        for _ in 0..self.servers.len() {
            let index=self.cursor%self.servers.len();self.cursor=(index+1)%self.servers.len();
            let (ns,server)=&mut self.servers[index];
            if let Some(work)=server.take(){return Some((*ns,work));}
        }
        None
    })}
    pub(crate) fn finish(&mut self,namespace:u32,ticket:Ticket,result:Result<Completion,Error>)->Result<(),Error> {masked(||{
        self.servers.iter_mut().find(|(id,_)|*id==namespace).ok_or(Error::Device)?.1.finish(ticket,result)
    })}
    pub(crate) fn closed(&self,namespace:u32)->bool {masked(||{
        self.servers.iter().find(|(id,_)|*id==namespace).is_none_or(|(_,s)|s.is_closed())
    })}
}
impl Drop for Publisher {
    fn drop(&mut self){masked(||{
        let retired = DIRECTORY.with(|directory| {
            let index = directory.controllers.iter().position(|c| c.owner == self.owner)?;
            Some(directory.controllers.remove(index))
        });
        for (_,server) in &mut self.servers { server.close(Error::Device); }
        drop(retired);
    });}
}
pub(crate) fn list() -> Result<Vec<Descriptor>, Error> {
    DIRECTORY.with(|directory| {
        let mut descriptors = Vec::new();
        for controller in &directory.controllers {
            descriptors.try_reserve(controller.entries.len()).map_err(|_| Error::Resources)?;
            descriptors.extend(controller.entries.iter().map(|e| Descriptor {
                key: e.key, geometry: e.geometry, available: e.client.is_some(),
            }));
        }
        Ok(descriptors)
    })
}
pub(crate) fn claim(key:Key)->Result<Disk,Error> {
    DIRECTORY.with(|directory| {
        let entry = directory.find(key).ok_or(Error::Device)?;
        Ok(Disk { key, client:Some(entry.client.take().ok_or(Error::Busy)?), event:entry.event.clone() })
    })
}
pub(crate) struct Disk {key:Key,client:Option<Client>,event:Arc<Event>}
impl Disk {
    pub(crate) fn epoch(&self)->u64 {self.event.snapshot()}
    pub(crate) fn wait(&self,observed:u64,deadline:u64) {self.event.wait(observed,deadline);}
    fn with<T>(&mut self,f:impl FnOnce(&mut Client)->T)->T {masked(||f(self.client.as_mut().unwrap()))}
}
impl Drop for Disk {
    fn drop(&mut self){masked(||{
        if self.client.as_ref().is_some_and(Client::idle) {
            DIRECTORY.with(|directory| {
                if let Some(entry) = directory.find(self.key).filter(|e| e.client.is_none()) {
                    entry.client = self.client.take();
                }
            });
        }
        drop(self.client.take());
    });}
}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry{self.client.as_ref().unwrap().geometry()}
    fn queue_depth(&self)->usize{self.client.as_ref().unwrap().queue_depth()}
    fn max_transfer_sectors(&self)->u32{self.client.as_ref().unwrap().max_transfer_sectors()}
    fn supports_flush(&self)->bool{true}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{self.with(|c|c.try_read(s,n))}
    fn try_write(&mut self,s:u64,b:&[u8])->Result<(),Error>{self.with(|c|c.try_write(s,b))}
    fn try_flush(&mut self)->Result<(),Error>{self.with(Client::try_flush)}
    fn poll(&mut self)->Result<Option<Completion>,Error>{self.with(Client::poll)}
    fn prepare_wait(&mut self)->Result<bool,Error>{self.with(Client::prepare_wait)}
}

/// Fixture consumer runs as a different scheduler task. It receives only the
/// public directory/client API and never a reference to a native controller.
pub(crate) struct Probe {done:Arc<core::sync::atomic::AtomicBool>,task:aluminos_scheduler::JoinHandle}
impl Probe {
    pub(crate) fn start(frames:&'static crate::frame_owner::Frames,wake:Arc<Event>,fault:Option<aluminos_nvme::diagnostic::Fault>,cancel_gate:Option<Arc<Event>>)->Result<Self,Error> {
        Self::spawn(frames,wake,move || {
            let result=probe_clients().and_then(|()|fault.map_or(Ok(()),|fault|probe_fault(fault,cancel_gate.as_deref())));
            crate::application_runtime::record(format_args!("NVMe clients result={} namespaces=2 reads=12 writes=2 flushes=2 reclaims=2",if result.is_ok(){"PASS"}else{"FAIL"}));
            result
        })
    }
    pub(crate) fn waiting_client(frames:&'static crate::frame_owner::Frames,wake:Arc<Event>,key:Key)->Result<Self,Error> {
        Self::spawn(frames,wake,move || {
            let mut disk=claim(key)?;disk.try_read(80,1)?;
            // The owner intentionally retires its publisher with this request
            // outstanding. Preserve the error as the task's real exit status.
            match client_completion(&mut disk) {Err(Error::Device)=>Err(Error::Device),_=>Ok(())}
        })
    }
    fn spawn(frames:&'static crate::frame_owner::Frames,wake:Arc<Event>,body:impl FnOnce()->Result<(),Error>+'static)->Result<Self,Error> {masked(||{
        use alloc::boxed::Box;
        use core::sync::atomic::{AtomicBool,Ordering};
        let scheduler=crate::smp_runtime::homes().current().map_err(|_|Error::Device)?;
        let done=Arc::new(AtomicBool::new(false));let finished=done.clone();
        let stack=Box::new(crate::thread_runtime::PageStack::allocate(frames,64).map_err(|_|Error::Resources)?);
        let tls=Box::new(crate::thread_runtime::ProbeTls::allocate(frames,1).map_err(|_|Error::Resources)?);
        let task=scheduler.spawn(stack,tls,aluminos_scheduler::Task::new(move |_|{
            let result=body();
            finished.store(true,Ordering::Release);wake.notify();
            aluminos_scheduler::Exit(usize::from(result.is_err()))
        })).map_err(|_|Error::Resources)?;
        Ok(Self{done,task})
    })}
    pub(crate) fn done(&self)->bool {self.done.load(core::sync::atomic::Ordering::Acquire)}
    pub(crate) fn join(self)->Result<(),Error> {
        if self.join_exit()?==aluminos_scheduler::Exit(0) {Ok(())} else {Err(Error::Device)}
    }
    pub(crate) fn join_exit(mut self)->Result<aluminos_scheduler::Exit,Error> {
        use aluminos_scheduler::Thread;
        let scheduler=crate::smp_runtime::homes().current().map_err(|_|Error::Device)?;
        let result=scheduler.join(&mut self.task).map_err(|_|Error::Device);
        masked(||drop(self));result
    }
}
fn probe_clients()->Result<(),Error> {
    let descriptors=list()?;if descriptors.len()!=2 {return Err(Error::Device);}
    for descriptor in descriptors {
        if !descriptor.available || descriptor.geometry.sectors!=16384 {return Err(Error::Device);}
        {
            let mut disk=claim(descriptor.key)?;
            match claim(descriptor.key) {Err(Error::Busy)=>{},_=>return Err(Error::Device)}
            for sector in 64..68 {disk.try_read(sector,1)?;}
            if disk.try_read(80,1)!=Err(Error::Busy){return Err(Error::Device);}
            let mut seen=0u8;
            for _ in 0..4 {
                let c=client_completion(&mut disk)?;
                let Completion::Read{sector,data}=c else{return Err(Error::Device)};
                if !(64..68).contains(&sector) || seen&(1<<(sector-64))!=0 || !probe_data(descriptor.key.namespace,sector,&data) {return Err(Error::Device);}
                seen|=1<<(sector-64);
            }
        }
        let mut disk=claim(descriptor.key)?;disk.try_read(80,1)?;
        let Completion::Read{sector,data}=client_completion(&mut disk)? else{return Err(Error::Device)};
        if sector!=80 || !probe_data(descriptor.key.namespace,sector,&data) {return Err(Error::Device);}
        // An unaligned nine-sector write exercises the 4 KiB adapter through
        // the public channel, including ownership of the caller's buffer.
        let expected:Vec<u8>=(0..9*512).map(|i|((descriptor.key.namespace as usize*19+i*7)%251) as u8).collect();
        let mut source=expected.clone();
        disk.try_write(641,&source)?;source.fill(0xee);
        if disk.try_flush()!=Err(Error::Busy){return Err(Error::Device);}
        if client_completion(&mut disk)?!=(Completion::Write{sector:641,sectors:9}) {return Err(Error::Device);}
        disk.try_flush()?;
        if client_completion(&mut disk)?!=Completion::Flush {return Err(Error::Device);}
        disk.try_read(641,9)?;
        if client_completion(&mut disk)?!=(Completion::Read{sector:641,data:expected.into()}) {return Err(Error::Device);}
    }
    Ok(())
}
fn probe_data(namespace:u32,sector:u64,data:&[u8])->bool {
    data.len()==512 && data.iter().enumerate().all(|(i,&b)|b==((u64::from(namespace)*17+sector*13+i as u64)%251) as u8)
}
fn client_completion(disk:&mut Disk)->Result<Completion,Error> {
    use aluminos_acpi::host::Host;
    let host=crate::application_runtime::services().ok_or(Error::Device)?.host;
    let deadline=host.now_ns().saturating_add(5_000_000_000);
    loop {
        let epoch=disk.epoch();if let Some(c)=disk.poll()?{return Ok(c);}
        if host.now_ns()>=deadline{return Err(Error::Timeout);}
        if !disk.prepare_wait()? {disk.wait(epoch,deadline);}
    }
}

// The runner injects EIO into precisely this operation. The client must observe an
// error, remain closed, and an independent namespace must work after reset.
fn probe_fault(fault:aluminos_nvme::diagnostic::Fault,cancel_gate:Option<&Event>)->Result<(),Error> {
    let descriptors=list()?;
    let failed=descriptors.iter().find(|d|d.key.namespace==1).ok_or(Error::Device)?;
    let other=descriptors.iter().find(|d|d.key.namespace==9).ok_or(Error::Device)?;
    let mut disk=claim(failed.key)?;
    match fault {
        aluminos_nvme::diagnostic::Fault::Read | aluminos_nvme::diagnostic::Fault::Cancel=>disk.try_read(1024,1)?,
        aluminos_nvme::diagnostic::Fault::Write | aluminos_nvme::diagnostic::Fault::Timeout=>disk.try_write(1024,&[0xa7;512])?,
        aluminos_nvme::diagnostic::Fault::Flush=>return Err(Error::Unsupported),
    }
    let cancelled=fault==aluminos_nvme::diagnostic::Fault::Cancel;
    if cancelled {
        use aluminos_acpi::host::Host;
        let gate=cancel_gate.ok_or(Error::Device)?;
        let host=crate::application_runtime::services().ok_or(Error::Device)?.host;
        let deadline=host.now_ns().saturating_add(5_000_000_000);
        while gate.snapshot()==0 {
            if host.now_ns()>=deadline {return Err(Error::Timeout);}
            gate.wait(0,deadline);
        }
    } else {
        let expected=if fault==aluminos_nvme::diagnostic::Fault::Timeout {Error::Timeout} else {Error::Device};
        if client_completion(&mut disk)!=Err(expected) {return Err(Error::Device);}
        if disk.try_read(1025,1)!=Err(expected) {return Err(Error::Device);}
    }
    drop(disk);
    let mut disk=claim(other.key)?;
    disk.try_read(1024,8)?;
    let Completion::Read{sector,data}=client_completion(&mut disk)? else {return Err(Error::Device)};
    if sector!=1024 || data.len()!=4096 || !data.chunks_exact(512).enumerate().all(|(i,b)|probe_data(9,1024+i as u64,b)) {return Err(Error::Device);}
    disk.try_flush()?;
    if client_completion(&mut disk)?!=Completion::Flush {return Err(Error::Device);}
    crate::application_runtime::record(format_args!("NVMe fault result=PASS operation={fault:?} device-errors={} closed-clients=1 independent-reads=1 independent-flushes=1",usize::from(!cancelled)));
    Ok(())
}
