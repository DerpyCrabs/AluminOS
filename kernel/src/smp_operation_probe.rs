//! Focused native-operation failure gate; no foreign entry or browser workload.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
use aluminos_scheduler::Thread;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
static ENTERED: AtomicBool = AtomicBool::new(false);
static PEERS: AtomicU64 = AtomicU64::new(0);
static DROPS: AtomicU64 = AtomicU64::new(0);
static CAUGHT: AtomicBool = AtomicBool::new(false);
static SUCCEEDED: AtomicU64 = AtomicU64::new(0);
struct Owned(Box<[u8; 128]>);
impl Drop for Owned {
    fn drop(&mut self) {
        ENTERED.store(true, Ordering::Release);
        while PEERS.load(Ordering::Acquire) != 0b1011 { core::hint::spin_loop(); }
        assert_eq!(self.0[0], 0x5a);
        DROPS.fetch_add(1, Ordering::Release);
    }
}
#[inline(never)]
fn operation() {
    let _owner = Owned(Box::new([0x5a; 128]));
    panic!("deliberate owned native operation failure");
}
pub(crate) fn exercise(cpu: usize, thread: &dyn Thread, scheduler: &aluminos_scheduler::Scheduler<'_, crate::thread_runtime::ClockIrq<'_>>) {
    if cpu == 2 {
        let value = crate::native_operation::run_owned(scheduler, || Box::new([7_u8; 16])).expect("successful owned operation");
        assert_eq!(value[0], 7);
        drop(value);
        SUCCEEDED.fetch_add(1, Ordering::Release);
        let result = crate::native_operation::run_owned(scheduler, operation);
        assert!(result.is_err());
        drop(result);
        assert_eq!(DROPS.load(Ordering::Acquire), 1);
        assert_eq!(crate::native_operation::run_owned(scheduler, || 19_u64), Ok(19));
        assert!(!crate::native_operation::active());
        SUCCEEDED.fetch_add(1, Ordering::Release);
        CAUGHT.store(true, Ordering::Release);
    } else {
        while !ENTERED.load(Ordering::Acquire) { thread.yield_now(); }
        thread.yield_now();
        PEERS.fetch_or(1 << cpu, Ordering::Release);
        while !CAUGHT.load(Ordering::Acquire) { thread.yield_now(); }
        thread.yield_now();
    }
}
pub(crate) fn passed() -> bool {
    CAUGHT.load(Ordering::Acquire) && DROPS.load(Ordering::Acquire) == 1
        && PEERS.load(Ordering::Acquire) == 0b1011 && SUCCEEDED.load(Ordering::Acquire) == 2
}
