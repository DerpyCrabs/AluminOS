//! Native USB NIC publication and owned-frame consumer, without MMIO/DMA escape.
#![forbid(unsafe_code)]
use alloc::{sync::{Arc,Weak},vec::Vec};
use aluminos_net::{Error,MacAddress,FrameRef,FrameSink,NetworkDevice};
use aluminos_usb::{controller::DeviceId,ethernet::{channel::{Client,Notify},directory::{Directory,Owner,Key,Descriptor},connection::Connection}};
use crate::{completion_event::Event,usb_storage::RequestWake};
use crate::local_lock::LocalLock;
static DIRECTORY:Directory=Directory::new();
static CHANGED:spin::Once<Arc<Event>>=spin::Once::new();
static REQUESTED:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
static WORKER:LocalLock<Option<Weak<dyn RequestWake>>>=LocalLock::new(None);
static NOTIFICATIONS:LocalLock<Vec<Weak<Notification>>>=LocalLock::new(Vec::new());
/// Flush even after an owned operation fails: dropping its client queues close
/// notifications while scheduler entry is still forbidden.
pub(crate) fn flush_notifications(){
    assert!(!crate::native_operation::active());
    let pending:Vec<_>=NOTIFICATIONS.with(|list| list.iter().filter_map(Weak::upgrade).collect());
    for notification in pending{notification.pending.flush(&notification.direct);}
}
pub(crate) fn requested()->bool{REQUESTED.load(core::sync::atomic::Ordering::Acquire)}
pub(crate) fn attach_worker(wake:Arc<dyn RequestWake>)->Result<(),Error>{
    WORKER.with(|w| {if w.as_ref().is_some_and(|worker| worker.strong_count() != 0){return Err(Error::Busy);}*w=Some(Arc::downgrade(&wake));Ok(())})
}
fn wake_worker(){
    let wake=WORKER.with(|w| w.as_ref().and_then(Weak::upgrade));
    if let Some(w)=wake{w.request();}
}
pub(crate) fn await_device(host:&'static crate::acpi_host::BootstrapHost)->Result<Device,Error>{
    use aluminos_acpi::host::Host;
    let event=CHANGED.get().ok_or(Error::Device)?.clone();let deadline=host.now_ns().saturating_add(5_000_000_000);
    loop{let epoch=event.snapshot();if let Some(d)=list().into_iter().find(|d|d.available){return claim(d.key);}
        if host.now_ns()>=deadline{return Err(Error::Device);}event.wait(epoch,deadline);
    }
}
struct Direct{owner:Arc<dyn RequestWake>,event:Arc<Event>}
impl Notify for Direct{fn request(&self){self.owner.request();}fn completion(&self){self.event.notify();wake_worker();}}
struct Notification{direct:Direct,pending:aluminos_usb::ethernet::deferred::Deferred}
impl Notification{fn flush(&self){if !crate::native_operation::active(){self.pending.flush(&self.direct);}}}
impl Notify for Notification{
    fn request(&self){self.pending.request();self.flush();}
    fn completion(&self){self.pending.completion();self.flush();}
}
pub(crate) struct Publisher{owner:Owner,notify:Arc<Notification>}
impl Publisher{
    pub(crate) fn new(wake:Arc<dyn RequestWake>,present:bool)->Result<Self,Error>{
        if present{REQUESTED.store(true,core::sync::atomic::Ordering::Release);}
        let event=crate::arch::runtime::with_local_interrupts_masked(||
            CHANGED.try_call_once(|| Event::new().ok_or(Error::Busy)).cloned())?;
        let notify=Arc::new(Notification{direct:Direct{owner:wake,event},pending:Default::default()});
        NOTIFICATIONS.with(|list| {
            list.retain(|n| n.strong_count() != 0);
            list.try_reserve(1).map_err(|_| Error::Busy)?;
            list.push(Arc::downgrade(&notify));
            Ok::<(), Error>(())
        })?;
        let owner=crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.register())?;
        Ok(Self{owner,notify})
    }
    pub(crate) fn notifier(&self)->Arc<dyn Notify>{self.notify.clone()}
    pub(crate) fn refresh(&self,ids:&[DeviceId],clients:Vec<(DeviceId,Client)>)->Result<(),Error>{
        let removed=crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.retain(self.owner,ids));let changed=removed || !clients.is_empty();
        for (id,client) in clients{crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.publish(self.owner,id,client))?;}
        if changed{self.notify.completion();}Ok(())
    }
}
impl Drop for Publisher{fn drop(&mut self){crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.withdraw(self.owner));self.notify.completion();}}
pub(crate) fn list()->Vec<Descriptor>{crate::arch::runtime::with_local_interrupts_masked(||DIRECTORY.list())}
pub(crate) fn claim(key:Key)->Result<Device,Error>{crate::arch::runtime::with_local_interrupts_masked(||{
    CHANGED.get().ok_or(Error::Device)?;
    Ok(Device{client:Some(Connection::claim(&DIRECTORY,key)?)})
})}
pub(crate) struct Device{client:Option<Connection>}
impl Device{
    pub(crate) fn prepare_wait(&mut self)->Result<bool,Error>{crate::arch::runtime::with_local_interrupts_masked(||{let c=self.client.as_mut().unwrap();c.refresh(&DIRECTORY)?;c.prepare_wait()})}
}
impl NetworkDevice for Device{
    fn mac_address(&self)->MacAddress{self.client.as_ref().unwrap().mac_address()}
    fn transmit(&mut self,frame:FrameRef<'_>)->Result<(),Error>{crate::arch::runtime::with_local_interrupts_masked(||{let c=self.client.as_mut().unwrap();c.refresh(&DIRECTORY)?;c.transmit(frame)})}
    fn poll(&mut self,budget:usize,sink:&mut dyn FrameSink)->Result<usize,Error>{crate::arch::runtime::with_local_interrupts_masked(||{let c=self.client.as_mut().unwrap();c.refresh(&DIRECTORY)?;c.poll(budget,sink)})}
}
impl Drop for Device{fn drop(&mut self){crate::arch::runtime::with_local_interrupts_masked(||drop(self.client.take()));}}
