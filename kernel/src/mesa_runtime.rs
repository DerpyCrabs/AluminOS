//! Native NAK boundary, owned by one admitted compiler/compositor task.
extern crate aluminos_mesa_native_nak;
extern crate aluminos_mesa_native_nil;
use alloc::boxed::Box;
use core::{ffi::c_void, sync::atomic::{AtomicBool, AtomicUsize, Ordering}};
use crate::arch;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static PANICKING: AtomicBool = AtomicBool::new(false);
static BOTTOM: AtomicUsize = AtomicUsize::new(0);
static TOP: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn panicking() -> bool { PANICKING.load(Ordering::Acquire) }
pub(crate) fn panic_if_active() {
    if !ACTIVE.load(Ordering::Acquire) { return; }
    let sp = aluminos_scheduler::context::stack_pointer();
    if !arch::interrupt::is_foreground_context() || sp < BOTTOM.load(Ordering::Relaxed) || sp >= TOP.load(Ordering::Relaxed)
        || arch::runtime::host_mask_depth() != 0 || PANICKING.swap(true, Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-recursive-masked-or-wrong-stack");
    }
    let _ = unwinding::panic::begin_panic(Box::new("NAK compilation panic"));
    crate::component_runtime::fatal("mesa-unwind-returned");
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_mesa_log(bytes: *const u8, length: usize) {
    // Trusted compiler passes a live formatting buffer for this synchronous call.
    let bytes = unsafe { core::slice::from_raw_parts(bytes, length) };
    #[cfg(feature="test-browser")] crate::browser_guest::mesa_output(bytes);
    #[cfg(not(feature="test-browser"))] crate::cxx_guest::output(bytes);
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn aluminos_mesa_compile_guard(
    callback: unsafe extern "C-unwind" fn(*mut c_void), context: *mut c_void,
) -> bool {
    if !arch::interrupt::is_foreground_context() || arch::runtime::host_mask_depth() != 0
        || BOTTOM.load(Ordering::Acquire) == 0 || ACTIVE.swap(true, Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-unqualified-or-nested-compile");
    }
    let result = unwinding::panic::catch_unwind(|| unsafe { callback(context) });
    let success = result.is_ok();
    drop(result);
    PANICKING.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    success
}


/// The caller retains this authenticated task stack until it clears the scope.
/// Install once on the dedicated compositor, outside all native/IRQ locks.
pub(crate) fn install_stack(bottom:usize,top:usize) {
    let sp=aluminos_scheduler::context::stack_pointer();
    assert!(bottom<=sp && sp<top && !ACTIVE.load(Ordering::Acquire));
    assert_eq!(BOTTOM.swap(bottom,Ordering::AcqRel),0);
    TOP.store(top,Ordering::Release);
}
pub(crate) fn clear_stack() {
    assert!(!ACTIVE.load(Ordering::Acquire));
    BOTTOM.store(0,Ordering::Release);TOP.store(0,Ordering::Release);
}
