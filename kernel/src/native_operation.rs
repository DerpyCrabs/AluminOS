//! Trusted composition boundary for owned native Rust operations (ADR0118).
//! No scheduling, foreign calls or borrowed mutable service recovery in a scope.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
use aluminos_scheduler::{Scheduler,Thread};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use crate::arch;

struct Boundary {
    task: AtomicU64,
    panicking: AtomicBool,
    bottom: AtomicUsize,
    top: AtomicUsize,
}
static BOUNDARIES: [Boundary; arch::CPU_CAPACITY] = [const { Boundary {
    task: AtomicU64::new(0), panicking: AtomicBool::new(false),
    bottom: AtomicUsize::new(0), top: AtomicUsize::new(0),
}}; arch::CPU_CAPACITY];
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Failed;
fn current() -> Option<&'static Boundary> {
    BOUNDARIES.get(arch::runtime::current_cpu_index()?)
}
#[cfg(any(feature="test-smp-foreign",feature="test-smp-browser-owner"))]
pub(crate) fn unwinding() -> bool {
    current().is_some_and(|b| b.task.load(Ordering::Acquire) != 0 && b.panicking.load(Ordering::Acquire))
}
pub(crate) fn active() -> bool {
    current().is_some_and(|b| b.task.load(Ordering::Acquire) != 0)
}
/// Private trusted entry: every call site must consume owned operation state;
/// never call C/C++, schedule, or resume borrowed partially mutated state.
/// Send/'static excludes stack borrows and affine foreign owners, but does not
/// replace review of shared captures or functions invoked by the operation.
pub(crate) fn run_owned<F, T>(scheduler: &Scheduler<'_, crate::thread_runtime::ClockIrq<'_>>, operation: F) -> Result<T, Failed>
where F: FnOnce() -> T + Send + 'static, T: Send + 'static {
    assert!(crate::component_runtime::native_threads_allowed(), "nested native operation");
    assert_eq!(arch::runtime::host_mask_depth(), 0, "masked native operation");
    let (id, bottom, top) = scheduler.current_task_stack().expect("native task stack");
    let sp = aluminos_scheduler::context::stack_pointer();
    assert!(bottom <= sp && sp < top, "native operation stack identity");
    let b = current().expect("native operation home");
    b.bottom.store(bottom, Ordering::Relaxed);
    b.top.store(top, Ordering::Relaxed);
    assert!(!b.panicking.load(Ordering::Acquire));
    assert!(b.task.compare_exchange(0, id.get(), Ordering::AcqRel, Ordering::Acquire).is_ok());
    // Scope remains active through unwinding and destruction of the panic
    // payload. No native scheduler operation can run on this CPU meanwhile.
    let caught = unwinding::panic::catch_unwind(operation);
    let result = match caught {
        Ok(value) => Ok(value),
        Err(payload) => { drop(payload); Err(Failed) },
    };
    b.panicking.store(false, Ordering::Release);
    b.task.store(0, Ordering::Release);
    assert_eq!(scheduler.current_id(), id, "native operation task changed");
    // The operation and panic-payload destructors have returned, and the scope
    // no longer excludes task switches. No borrowed operation state or mask
    // crosses this explicit scheduling boundary.
    assert_eq!(arch::runtime::host_mask_depth(),0,"native operation exit masked");
    if scheduler.take_deferred_preemption(){scheduler.yield_now();}
    result
}
/// Called before the legacy global panic state is touched. Any failure outside
/// a qualified scope continues through that legacy handler, unchanged.
pub(crate) fn panic_if_active() {
    let Some(b) = current().filter(|b| b.task.load(Ordering::Acquire) != 0) else { return; };
    let sp = aluminos_scheduler::context::stack_pointer();
    if sp < b.bottom.load(Ordering::Acquire) || sp >= b.top.load(Ordering::Acquire)
        || arch::runtime::host_mask_depth() != 0
        || b.panicking.swap(true, Ordering::AcqRel) {
        crate::component_runtime::fatal("native-operation-recursive-masked-or-wrong-stack");
    }
    let _ = unwinding::panic::begin_panic(Box::new("owned native operation failed"));
    crate::component_runtime::fatal("native-operation-unwind-returned");
}
