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
    exercise_on(worker, homes, 2, 3)
}
pub(crate) fn exercise_on(worker: usize, homes: &'static Homes<ClockIrq<'static>>, panic_cpu: usize, peer_cpu: usize) -> usize {
    assert_ne!(panic_cpu, peer_cpu);
    let clock = arch::time::CounterReader::for_current().expect("worker counter");
    let scheduler = homes.current().expect("worker home");
    if worker == 0 {
        assert_eq!(arch::runtime::current_cpu_index(), Some(panic_cpu));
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
        assert_eq!(arch::runtime::current_cpu_index(), Some(peer_cpu));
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


// Callbacks for the unchanged public-pthread fixture; real joins retain all
// borrowed records and native failure returns through normal mlibc teardown.
static PTHREAD_PROBE_DONE:AtomicBool=AtomicBool::new(false);
pub(crate) fn probe_done()->bool{PTHREAD_PROBE_DONE.load(Ordering::Acquire)}
pub(crate) fn probe_cpu()->usize{arch::runtime::current_cpu_index().expect("pthread probe home")}
pub(crate) fn probe_work(worker:usize)->usize{
    let panic_cpu = crate::browser_guest::worker_home(1);
    let peer_cpu = crate::browser_guest::worker_home(2);
    match worker {
        1 => exercise_on(0, crate::browser_smp::homes(), panic_cpu, peer_cpu),
        2 => exercise_on(1, crate::browser_smp::homes(), panic_cpu, peer_cpu),
        _ => 0,
    }
}
pub(crate) fn probe_drive(){
    // The Browser owner has no executor work before engine entry. Yield once,
    // then let the unchanged public pthread_join park it until each child
    // completes. A busy owner-side panic poll would add an unrelated deadline
    // to the mutex/condition fixture under round-robin TCG.
    crate::browser_smp::homes().current().expect("probe owner").yield_now();
}
pub(crate) fn report_pthreads(report:aluminos_libc_thread_runtime::smp_probe::Report, expected_homes:[usize;4]){
    assert_eq!(arch::runtime::current_cpu_index(),Some(0));assert_eq!(report.homes,expected_homes);assert_eq!(report.sync_rounds,1024);
    assert!(report.condition_waits>0&&TERMINATED.load(Ordering::Acquire)&&PEER.load(Ordering::Acquire));assert_eq!(DROPS.load(Ordering::Acquire),1);
    crate::browser_guest::smp_log(format_args!("AluminOS: SMP-PTHREAD-PROBE PASS owner=0 children=4 homes={},{},{},{} tls=isolated mutex-turns=1024 condition-waits={} joins=4",expected_homes[0],expected_homes[1],expected_homes[2],expected_homes[3],report.condition_waits));
    crate::browser_guest::smp_log(format_args!("AluminOS: SMP-WORKER-PANIC PASS home={} caught=1 drops=1 peer={}-progress terminal=returned-to-pthread joins=4",expected_homes[1],expected_homes[2]));
    PTHREAD_PROBE_DONE.store(true,Ordering::Release);
}
