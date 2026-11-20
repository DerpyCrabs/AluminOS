//! Native USB disk discovery. Consumers receive owned channels, never MMIO/DMA.
#![forbid(unsafe_code)]
use alloc::{sync::Arc,vec::Vec};
use aluminos_block::{BlockDevice,Completion,Error,Geometry};
use aluminos_usb::{controller::DeviceId,storage_directory::{Directory,Owner,Key,Descriptor},storage_service::{Client,Notify}};
use crate::completion_event::Event;
static DIRECTORY:Directory=Directory::new();
static CHANGED:spin::Once<Arc<Event>>=spin::Once::new();
pub(crate) trait RequestWake:Send+Sync {fn request(&self);}
struct Notification {owner:Arc<dyn RequestWake>,event:Arc<Event>}
impl Notify for Notification {
    fn request(&self){self.owner.request();}
    fn completion(&self){self.event.notify();}
}
pub(crate) struct Publisher {owner:Owner,notify:Arc<Notification>}
impl Publisher {
    pub(crate) fn owner(&self)->Owner {self.owner}
    pub(crate) fn owns(&self,key:Key)->bool {key.owner==self.owner}
    pub(crate) fn new(wake:Arc<dyn RequestWake>)->Result<Self,Error> {
        let event=CHANGED.call_once(||Event::new().expect("USB storage event")).clone();
        Ok(Self{owner:DIRECTORY.register()?,notify:Arc::new(Notification{owner:wake,event})})
    }
    pub(crate) fn refresh(&self,devices:&[DeviceId],clients:Vec<(DeviceId,u8,Client)>)->Result<(),Error> {
        let removed=DIRECTORY.retain(self.owner,devices);
        let changed=removed || !clients.is_empty();
        for (id,lun,mut client) in clients {client.set_notifier(self.notify.clone())?;DIRECTORY.publish(self.owner,id,lun,client)?;}
        if changed {self.notify.event.notify();}
        Ok(())
    }
    /// Existing explicit fixture commands use the same discovery path as other consumers.
    pub(crate) fn claim_available(&self)->Vec<(DeviceId,u8,Client)> {
        DIRECTORY.list().into_iter().filter(|d|d.key.owner==self.owner && d.available)
            .filter_map(|d|DIRECTORY.claim(d.key).ok().map(|c|(d.key.device,d.key.lun,c))).collect()
    }
}
impl Drop for Publisher {fn drop(&mut self){DIRECTORY.withdraw(self.owner);self.notify.event.notify();}}
pub(crate) fn list()->Vec<Descriptor> {crate::arch::runtime::with_local_interrupts_masked(||DIRECTORY.list())}
pub(crate) fn claim(key:Key)->Result<Disk,Error> {
    crate::arch::runtime::with_local_interrupts_masked(||{
        let event=CHANGED.get().ok_or(Error::Unsupported)?.clone();
        Ok(Disk{client:Some(DIRECTORY.claim(key)?),event})
    })
}
pub(crate) struct Disk {client:Option<Client>,event:Arc<Event>}
impl Disk {
    pub(crate) fn new(client:Client,event:Arc<Event>)->Self {Self{client:Some(client),event}}
    pub(crate) fn into_client(mut self)->Client {self.client.take().unwrap()}
    pub(crate) fn epoch(&self)->u64 {self.event.snapshot()}
    /// Snapshot before polling; Event rechecks that epoch while registering the waiter.
    pub(crate) fn wait(&self,observed:u64,deadline:u64) {self.event.wait(observed,deadline);}
    fn with<T>(&mut self,f:impl FnOnce(&mut Client)->T)->T {
        crate::arch::runtime::with_local_interrupts_masked(||f(self.client.as_mut().unwrap()))
    }
}
pub(crate) fn wake_waiters() {if let Some(event)=CHANGED.get(){event.notify();}}
impl Drop for Disk {fn drop(&mut self){crate::arch::runtime::with_local_interrupts_masked(||drop(self.client.take()));}}
impl BlockDevice for Disk {
    fn geometry(&self)->Geometry {self.client.as_ref().unwrap().geometry()}
    fn queue_depth(&self)->usize {1}
    fn max_transfer_sectors(&self)->u32 {8}
    fn supports_flush(&self)->bool {self.client.as_ref().unwrap().supports_flush()}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),Error>{self.with(|c|c.try_read(s,n))}
    fn try_write(&mut self,s:u64,b:&[u8])->Result<(),Error>{self.with(|c|c.try_write(s,b))}
    fn try_flush(&mut self)->Result<(),Error>{self.with(|c|c.try_flush())}
    fn poll(&mut self)->Result<Option<Completion>,Error>{self.with(|c|c.poll())}
    fn prepare_wait(&mut self)->Result<bool,Error>{self.with(|c|c.prepare_wait())}
}
