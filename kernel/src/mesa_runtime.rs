//! Native NAK unwind boundaries, owned independently by admitted task stacks.
extern crate aluminos_mesa_native_nak;
extern crate aluminos_mesa_native_nil;
use alloc::boxed::Box;
use core::{ffi::c_void, sync::atomic::{AtomicBool, AtomicUsize, Ordering}};
use crate::arch;

struct Scope {
    bottom:AtomicUsize,top:AtomicUsize,active:AtomicBool,panicking:AtomicBool,
}
impl Scope {
    const fn new()->Self {Self{bottom:AtomicUsize::new(0),top:AtomicUsize::new(0),active:AtomicBool::new(false),panicking:AtomicBool::new(false)}}
}
// Admission capacity, independent of CPU count. Native tasks currently have a
// smaller thread limit; exhaustion rejects admission instead of sharing state.
static SCOPES:[Scope;128]=[const{Scope::new()};128];
static ADMISSION:spin::Mutex<()>=spin::Mutex::new(());
fn current_scope()->Option<&'static Scope> {
    let sp=aluminos_scheduler::context::stack_pointer();
    SCOPES.iter().find(|scope| {
        let bottom=scope.bottom.load(Ordering::Acquire);
        bottom!=0 && bottom<=sp && sp<scope.top.load(Ordering::Acquire)
    })
}
// Panic paths never acquire ADMISSION or touch native TLS: a panic can arrive
// before libc TLS activation, or on a different task while NAK is compiling.
pub(crate) fn panicking()->bool {current_scope().is_some_and(|s|s.panicking.load(Ordering::Acquire))}
pub(crate) fn panic_if_active() {
    let Some(scope)=current_scope() else{return;};
    if !scope.active.load(Ordering::Acquire){return;}
    if !arch::interrupt::is_foreground_context() || arch::runtime::host_mask_depth()!=0
        || scope.panicking.swap(true,Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-recursive-or-masked-panic");
    }
    let _=unwinding::panic::begin_panic(Box::new("NAK compilation panic"));
    crate::component_runtime::fatal("mesa-unwind-returned");
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_mesa_log(bytes:*const u8,length:usize) {
    // Trusted compiler passes a live formatting buffer for this synchronous call.
    let bytes=unsafe {core::slice::from_raw_parts(bytes,length)};
    #[cfg(feature="test-browser")] crate::browser_guest::mesa_output(bytes);
    #[cfg(not(feature="test-browser"))] crate::cxx_guest::output(bytes);
}

#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn aluminos_mesa_compile_guard(
    callback:unsafe extern "C-unwind" fn(*mut c_void),context:*mut c_void,
)->bool {
    let scope=current_scope().unwrap_or_else(||crate::component_runtime::fatal("mesa-unqualified-stack"));
    if !arch::interrupt::is_foreground_context() || arch::runtime::host_mask_depth()!=0
        || scope.active.swap(true,Ordering::AcqRel) {
        crate::component_runtime::fatal("mesa-unqualified-or-nested-compile");
    }
    let result=unwinding::panic::catch_unwind(||unsafe {callback(context)});
    let success=result.is_ok();
    drop(result);
    scope.panicking.store(false,Ordering::Release);
    scope.active.store(false,Ordering::Release);
    if !success {crate::thread_runtime::preemption::compiler_unwind_finished();}
    success
}

/// The caller retains the authenticated stack through clear_stack. This is
/// task ownership, not CPU ownership: other tasks may compile simultaneously.
pub(crate) fn install_stack(bottom:usize,top:usize) {
    let sp=aluminos_scheduler::context::stack_pointer();
    assert!(bottom!=0 && bottom<=sp && sp<top);
    let _admission=ADMISSION.lock();
    assert!(SCOPES.iter().all(|scope| {
        let other=scope.bottom.load(Ordering::Acquire);
        other==0 || top<=other || bottom>=scope.top.load(Ordering::Acquire)
    }),"overlapping native compiler stacks");
    let scope=SCOPES.iter().find(|s|s.bottom.load(Ordering::Acquire)==0).expect("native compiler scope capacity");
    scope.top.store(top,Ordering::Relaxed);
    scope.panicking.store(false,Ordering::Relaxed);
    scope.active.store(false,Ordering::Relaxed);
    scope.bottom.store(bottom,Ordering::Release);
}
pub(crate) fn clear_stack() {
    let _admission=ADMISSION.lock();
    let scope=current_scope().expect("native compiler scope ownership");
    assert!(!scope.active.load(Ordering::Acquire));
    scope.bottom.store(0,Ordering::Release);
    scope.top.store(0,Ordering::Release);
}
