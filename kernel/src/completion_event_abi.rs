//! C lease for the independent Rust notification, never a device borrow.
use alloc::sync::Arc;
use core::ffi::c_void;
use crate::completion_event::Event;
#[repr(C)]
pub(crate) struct Handle {owner:*mut c_void,ops:*const Operations}
#[repr(C)]
struct Operations {
    retain:unsafe extern "C" fn(*mut c_void),
    release:unsafe extern "C" fn(*mut c_void),
    snapshot:unsafe extern "C" fn(*mut c_void)->u64,
    wait:unsafe extern "C" fn(*mut c_void,u64,u64),
    notify:unsafe extern "C" fn(*mut c_void),
}
impl Handle {
    pub(crate) fn new(event:Arc<Event>)->Self {Self {owner:Arc::into_raw(event).cast_mut().cast(),ops:&OPS}}
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_completion_event_create(out:&mut Handle)->bool {
    let Some(event)=Event::new() else {return false;};
    *out=Handle::new(event);
    true
}
static OPS:Operations=Operations {retain,release,snapshot,wait,notify};
unsafe extern "C" fn retain(owner:*mut c_void) {
    // SAFETY: C holds an existing strong lease while acquiring another.
    unsafe {Arc::increment_strong_count(owner.cast::<Event>());}
}
unsafe extern "C" fn release(owner:*mut c_void) {
    // SAFETY: consumes exactly one lease; C has finished using that reference.
    unsafe {Arc::decrement_strong_count(owner.cast::<Event>());}
}
unsafe extern "C" fn snapshot(owner:*mut c_void)->u64 {
    // SAFETY: caller retains its independent Event lease for this whole call.
    unsafe {&*owner.cast::<Event>()}.snapshot()
}
unsafe extern "C" fn wait(owner:*mut c_void,observed:u64,deadline:u64) {
    // SAFETY: lease stays retained across suspension; Event is synchronized.
    // No GPU dispatch gate, mutable device reference or sync mutex is held.
    unsafe {&*owner.cast::<Event>()}.wait(observed,deadline);
}
unsafe extern "C" fn notify(owner:*mut c_void) {
    // SAFETY: retained event; this only updates an epoch and wakes native tasks.
    unsafe {&*owner.cast::<Event>()}.notify();
}
