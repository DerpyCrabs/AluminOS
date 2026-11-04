//! Qualification-only lifecycle deadlines on the real owner executor.
//! A quiet page may block dispatch indefinitely: checking time after pump is
//! insufficient. These tasks wake that same owner without periodic polling.
use aluminos_executor::{NativeServices, Runtime, Task};
use core::ffi::c_void;

pub trait Owner: NativeServices {
    fn request_stop(&self);
    fn verify_stop(&self);
}

pub fn schedule<O: Owner, const N: usize>(runtime: &'static Runtime<O,N>, owner: &'static O,
    delay_ns: u64, drain_ns: u64) {
    runtime.assert_owner_thread();
    let stop_at = owner.now_ns().checked_add(delay_ns).unwrap_or_else(|| owner.fatal());
    let verify_at = stop_at.checked_add(drain_ns).unwrap_or_else(|| owner.fatal());
    unsafe extern "C" fn request<O: Owner>(capture: *mut c_void) {
        // SAFETY: schedule retains only an immortal shared owner, never a stack borrow.
        unsafe { &*capture.cast::<O>() }.request_stop();
    }
    unsafe extern "C" fn verify<O: Owner>(capture: *mut c_void) {
        // SAFETY: same permanent owner; executor invokes both tasks on its owner thread.
        unsafe { &*capture.cast::<O>() }.verify_stop();
    }
    unsafe extern "C" fn release(_: *mut c_void) {} // shared immortal reference, no allocation
    let capture = core::ptr::from_ref(owner).cast_mut().cast();
    // SAFETY: both callbacks use a shared Sync owner with static lifetime; neither
    // retains an executor borrow or transfers affine C++ data between threads.
    unsafe {
        runtime.enqueue_at_ns(stop_at, Task {capture,run:Some(request::<O>),destroy:Some(release)});
        runtime.enqueue_at_ns(verify_at, Task {capture,run:Some(verify::<O>),destroy:Some(release)});
    }
}
