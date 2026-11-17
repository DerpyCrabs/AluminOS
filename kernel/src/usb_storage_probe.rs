//! Explicit disposable-disk preflight through the public pthread and disk APIs.
//! The worker owns channels only. Its parent joins before handing them onward.
use alloc::{sync::Arc,vec::Vec};
use core::{ffi::{c_int,c_void},ptr,sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
use aluminos_block::{BlockDevice,Error};
use aluminos_usb::{storage_directory::Key,storage_service::Client,storage_diagnostic::InitialRead};
use aluminos_acpi::host::Host;
use crate::usb_storage::{self,RequestWake};
pub(crate) type Clients=Vec<(Key,Client)>;
struct State {
    cancel:AtomicBool,done:AtomicBool,home:AtomicUsize,
    result:spin::Mutex<Option<Result<Clients,Error>>>,wake:Arc<dyn RequestWake>,
}
pub(crate) struct Probe {handle:usize,state:Arc<State>}
unsafe extern "C" {
    fn pthread_create(out:*mut *mut c_void,attr:*const c_void,entry:unsafe extern "C" fn(*mut c_void)->*mut c_void,arg:*mut c_void)->c_int;
    fn pthread_join(thread:*mut c_void,result:*mut *mut c_void)->c_int;
}
impl Probe {
    pub(crate) fn start(wake:Arc<dyn RequestWake>)->Result<Self,Error> {
        let state=crate::arch::runtime::with_local_interrupts_masked(||Arc::new(State{
            cancel:AtomicBool::new(false),done:AtomicBool::new(false),home:AtomicUsize::new(usize::MAX),
            result:spin::Mutex::new(None),wake,
        }));
        let raw=Arc::into_raw(state.clone());let mut handle=ptr::null_mut();
        // SAFETY: the callback consumes one Arc; a failed creation retains it.
        if unsafe{pthread_create(&mut handle,ptr::null(),child,raw.cast_mut().cast())}!=0 {
            crate::arch::runtime::with_local_interrupts_masked(||{unsafe{drop(Arc::from_raw(raw));}drop(state);});
            return Err(Error::Resources);
        }
        Ok(Self{handle:handle as usize,state})
    }
    pub(crate) fn done(&self)->bool {self.state.done.load(Ordering::Acquire)}
    pub(crate) fn cancel(&self) {self.state.cancel.store(true,Ordering::Release);usb_storage::wake_waiters();}
    /// May suspend: caller must hold neither the seat lock nor an IRQ mask.
    pub(crate) fn join(self)->Result<Clients,Error> {
        let mut result=ptr::null_mut();
        // SAFETY: this uniquely owned handle came from a successful create.
        if unsafe{pthread_join(self.handle as *mut c_void,&mut result)}!=0 {
            crate::application_runtime::fatal("usb-storage-unjoined-worker");
        }
        let outcome=crate::arch::runtime::with_local_interrupts_masked(||self.state.result.lock().take()).unwrap_or(Err(Error::Device));
        crate::application_runtime::diagnostic(format_args!("USB storage consumer result={} home={} joined=1 luns={} cancelled={}",
            if outcome.is_ok(){"PASS"}else{"FAIL"},self.state.home.load(Ordering::Acquire),outcome.as_ref().map_or(0,Vec::len),self.state.cancel.load(Ordering::Acquire)));
        crate::arch::runtime::with_local_interrupts_masked(||drop(self));outcome
    }
}
unsafe extern "C" fn child(arg:*mut c_void)->*mut c_void {
    // SAFETY: one successful pthread_create transfers exactly this Arc.
    let state=unsafe{Arc::from_raw(arg.cast::<State>())};
    state.home.store(crate::arch::runtime::current_cpu_index().unwrap_or(usize::MAX),Ordering::Release);
    let result=work(&state);
    crate::arch::runtime::with_local_interrupts_masked(||*state.result.lock()=Some(result));
    state.done.store(true,Ordering::Release);state.wake.request();
    crate::arch::runtime::with_local_interrupts_masked(||drop(state));ptr::null_mut()
}
fn work(state:&State)->Result<Clients,Error> {
    let host=crate::application_runtime::services().ok_or(Error::Unsupported)?.host;
    let descriptors=usb_storage::list();
    let mut clients=Vec::new();
    let result=(||{
        for descriptor in descriptors.iter().filter(|d|d.available) {
            if state.cancel.load(Ordering::Acquire){return Err(Error::Device);}
            let mut disk=usb_storage::claim(descriptor.key)?;
            let mut read=InitialRead::start(&mut disk)?;
            let deadline=host.now_ns().saturating_add(5_000_000_000);
            loop {
                // Snapshot before checking either cancellation or receipts.
                let epoch=disk.epoch();
                if state.cancel.load(Ordering::Acquire){return Err(Error::Device);}
                if crate::arch::runtime::with_local_interrupts_masked(||read.advance(&mut disk))? {break;}
                if host.now_ns()>=deadline{return Err(Error::Timeout);}
                if !disk.prepare_wait()? {disk.wait(epoch,deadline);}
            }
            crate::arch::runtime::with_local_interrupts_masked(||clients.push((descriptor.key,disk.into_client())));
        }
        if clients.is_empty(){return Err(Error::Unsupported);}Ok(())
    })();
    crate::arch::runtime::with_local_interrupts_masked(||drop(descriptors));
    match result {Ok(())=>Ok(clients),Err(e)=>{crate::arch::runtime::with_local_interrupts_masked(||drop(clients));Err(e)}}
}
