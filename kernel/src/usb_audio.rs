//! CPU-owned USB PCM publication; controller authority stays on its USB home.
#![forbid(unsafe_code)]
use alloc::{sync::Arc,vec::Vec};
use aluminos_audio::Error;
use aluminos_usb::{controller::DeviceId,audio::{session::{Client,Notify},directory::{Directory,Owner,Key,Descriptor}}};
use crate::{completion_event::Event,usb_storage::RequestWake};
static DIRECTORY:Directory=Directory::new();
static CHANGED:spin::Once<Arc<Event>>=spin::Once::new();
struct Notification{owner:Arc<dyn RequestWake>,event:Arc<Event>}
impl Notify for Notification{fn request(&self){self.owner.request();}fn completion(&self){self.event.notify();}}
pub(crate) struct Publisher{owner:Owner,notify:Arc<Notification>}
impl Publisher{
 pub(crate) fn new(wake:Arc<dyn RequestWake>)->Result<Self,Error>{
  let (event, owner) = crate::arch::runtime::with_local_interrupts_masked(|| {
      let event = CHANGED.try_call_once(|| Event::new().ok_or(Error::Busy))?.clone();
      Ok::<_, Error>((event, DIRECTORY.register()?))
  })?;
  Ok(Self{owner,notify:Arc::new(Notification{owner:wake,event})})
 }
 pub(crate) fn notifier(&self)->Arc<dyn Notify>{self.notify.clone()}
 pub(crate) fn refresh(&self,ids:&[DeviceId],clients:Vec<(DeviceId,Client)>)->Result<(),Error>{
  let removed=crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.retain(self.owner,ids));let changed=removed || !clients.is_empty();
  for (id,client) in clients{crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.publish(self.owner,id,client))?;}
  if changed{self.notify.completion();}Ok(())
 }
}
impl Drop for Publisher{fn drop(&mut self){crate::arch::runtime::with_local_interrupts_masked(|| DIRECTORY.withdraw(self.owner));self.notify.completion();}}

/// Channel operations take short interrupt masks; control/completion waits run
/// on the caller's foreground task after those masks have been released.
pub(crate) struct NativeWait{host:&'static crate::acpi_host::BootstrapHost,event:Arc<Event>}
impl aluminos_usb::audio::consumer::Wait for NativeWait{
 fn now_ns(&self)->u64{aluminos_acpi::host::Host::now_ns(self.host)}
 fn epoch(&self)->u64{self.event.snapshot()}
 fn wait(&self,epoch:u64,deadline:u64){
  assert!(!crate::native_operation::active(),"USB PCM wait inside owned operation");
  self.event.wait(epoch,deadline);
 }
 fn access<T>(&self,f:impl FnOnce()->T)->T{
  assert!(!crate::native_operation::active(),"USB PCM callback inside owned operation");
  crate::arch::runtime::with_local_interrupts_masked(f)
 }
}
pub(crate) type Device=aluminos_usb::audio::consumer::Consumer<NativeWait>;
pub(crate) fn list()->Vec<Descriptor>{crate::arch::runtime::with_local_interrupts_masked(||DIRECTORY.list())}
pub(crate) fn claim(host:&'static crate::acpi_host::BootstrapHost,key:Key)->Result<Device,Error>{
 assert!(!crate::native_operation::active(),"USB PCM discovery inside owned operation");
 crate::arch::runtime::with_local_interrupts_masked(||{
  let event=CHANGED.get().ok_or(Error::Device)?.clone();
  let client=DIRECTORY.claim(key)?;Ok(Device::new(client,NativeWait{host,event}))
 })
}
