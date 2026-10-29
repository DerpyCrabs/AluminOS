//! Owned Rust worker boundary; never unwinds through the foreign pthread entry.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_scheduler::{home::Homes, Thread};
use crate::{arch, thread_runtime::ClockIrq};
static DROPS: AtomicU64 = AtomicU64::new(0);
static IN_DROP: AtomicBool = AtomicBool::new(false);
static PEER: AtomicBool = AtomicBool::new(false);
static TERMINATED: AtomicBool = AtomicBool::new(false);
struct OwnedWork { clock: arch::time::CounterReader, bytes: Box<[u8; 128]> }
impl Drop for OwnedWork {
    fn drop(&mut self) {
        IN_DROP.store(true, Ordering::Release);
        let start = self.clock.now_ns().expect("worker clock");
        while !PEER.load(Ordering::Acquire) {
            if self.clock.now_ns().expect("worker clock").saturating_sub(start) > 5_000_000_000 {
                crate::component_runtime::fatal("worker-peer-stalled");
            }
            core::hint::spin_loop();
        }
        assert_eq!(self.bytes[0], 0x5a);
        DROPS.fetch_add(1, Ordering::Release);
    }
}
#[inline(never)]
fn owned_operation(clock: arch::time::CounterReader) {
    let _owned = OwnedWork { clock, bytes: Box::new([0x5a; 128]) };
    panic!("deliberate owned secondary worker panic");
}
pub(crate) fn exercise(worker: usize, homes: &'static Homes<ClockIrq<'static>>) -> usize {
    let clock = arch::time::CounterReader::for_current().expect("worker counter");
    let scheduler = homes.current().expect("worker home");
    if worker == 0 {
        assert_eq!(arch::runtime::current_cpu_index(), Some(2));
        assert_eq!(arch::runtime::host_mask_depth(), 0);
        let id = scheduler.current_id().get();
        // This pure owned operation is caught before control returns to the
        // foreign pthread frame; no foreign mutable state enters the scope.
        let result = crate::native_operation::run_owned(scheduler, move || owned_operation(clock));
        let caught = result.is_err();
        drop(result);
        assert!(caught);
        assert_eq!(scheduler.current_id().get(), id);
        assert_eq!(DROPS.load(Ordering::Acquire), 1);
        assert!(PEER.load(Ordering::Acquire));
        TERMINATED.store(true, Ordering::Release);
        // Return immediately; mlibc performs its normal thread teardown. The
        // failed operation is terminal and never resumed or retried.
    } else if worker == 1 {
        assert_eq!(arch::runtime::current_cpu_index(), Some(3));
        let start = clock.now_ns().expect("peer clock");
        while !IN_DROP.load(Ordering::Acquire) {
            assert!(clock.now_ns().expect("peer clock").saturating_sub(start) < 5_000_000_000);
            scheduler.yield_now();
        }
        // An actual scheduler round trip while CPU2's panic boundary is active.
        scheduler.yield_now();
        PEER.store(true, Ordering::Release);
    }
    if worker == 0 { 42 } else { 0 }
}
pub(crate) fn finish() {
    assert!(TERMINATED.load(Ordering::Acquire));
    // TERMINATED is published only after run_owned clears its boundary.
    // The caller has joined the worker before examining this evidence.
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-WORKER-PANIC PASS home=2 caught=1 drops=1 peer=3-progress terminal=returned-to-pthread"));
}
