//! Deterministic contract checks, never performance evidence.
use aluminos_executor::{NativeServices, Runtime, Task};
use core::{ffi::c_void, sync::atomic::{AtomicU64, Ordering}};
struct Clock;
static NOW: AtomicU64 = AtomicU64::new(1_000_123);
static WAIT: AtomicU64 = AtomicU64::new(0);
static FIRED: AtomicU64 = AtomicU64::new(0);
static DESTROYED: AtomicU64 = AtomicU64::new(0);
static CLOCK: Clock = Clock;
static OBSERVED: AtomicU64 = AtomicU64::new(0);
// SAFETY: one test thread owns all dispatch. No producer, interrupt or callback
// reentry; atomics keep observations well-defined and the test owns its clock.
unsafe impl NativeServices for Clock {
    // IDLE_TRACE remains the default false even though timer tracing is enabled.
    fn observe(&self, _: aluminos_executor::Observation) { panic!("default-disabled observer called"); }
    fn timer_trace(&self) -> bool { true }
    fn timer_dispatched(&self, due:u64, start:u64) {
        assert_eq!(due,start);
        assert_eq!(FIRED.load(Ordering::Relaxed),start);
        assert_eq!(self.now_ns(),start+7,"observer runs after callback with its entry timestamp");
        OBSERVED.fetch_add(1,Ordering::Relaxed);
    }
    type Mask<'a> = ();
    fn mask(&self) {}
    fn is_current_context(&self) -> bool { true }
    fn is_owner_thread(&self) -> bool { true }
    fn now_ms(&self) -> u64 { self.now_ns()/1_000_000 }
    fn now_ns(&self) -> u64 { NOW.load(Ordering::Relaxed) }
    fn poll(&self) {}
    fn wait(&self, _: &AtomicU64, _: u64, _: Option<u64>) { panic!("native deadline rounded to ms"); }
    fn wait_ns(&self, _: &AtomicU64, _: u64, due: Option<u64>) {
        let due=due.expect("live timer deadline");
        assert!(due>self.now_ns()); WAIT.store(due,Ordering::Relaxed); NOW.store(due,Ordering::Relaxed);
    }
    fn notify(&self) {}
    fn fatal(&self) -> ! { panic!("executor invariant"); }
}
unsafe extern "C" fn run(_: *mut c_void) { FIRED.store(CLOCK.now_ns(),Ordering::Relaxed); NOW.fetch_add(7,Ordering::Relaxed); }
unsafe extern "C" fn destroy(_: *mut c_void) { DESTROYED.fetch_add(1,Ordering::Relaxed); }
fn task()->Task { Task {capture:core::ptr::null_mut(),run:Some(run),destroy:Some(destroy)} }
#[test]
fn exact_absolute_and_relative_deadlines() {
    let runtime=Box::leak(Box::new(Runtime::<_,2>::new(&CLOCK)));
    for delta in [50_000,200_000,1_000_000,5_000_000] {
        let due=CLOCK.now_ns()+delta;
        // SAFETY: immortal owner, stateless callbacks with no capture.
        unsafe { runtime.enqueue_at_ns(due,task()); }
        let before = CLOCK.now_ns();
        runtime.dispatch_ready();
        assert_eq!(CLOCK.now_ns(), before, "poll cannot sleep until a future timer");
        runtime.dispatch_one();
        assert_eq!(WAIT.load(Ordering::Relaxed),due);
        assert_eq!(FIRED.load(Ordering::Relaxed),due);
    }
    for delta in [1, 50_001, 8_333_333] {
        let due=CLOCK.now_ns()+delta;
        // SAFETY: same permanent owner and stateless capture.
        unsafe { runtime.enqueue_after_ns(delta,task()); }
        runtime.dispatch_one();
        assert_eq!(WAIT.load(Ordering::Relaxed),due);
        assert_eq!(FIRED.load(Ordering::Relaxed),due,"relative deadline must not round");
    }
    let due=CLOCK.now_ns()+1_000_000;
    // SAFETY: same permanent owner and stateless capture.
    unsafe { runtime.enqueue_after(1,task()); }
    runtime.dispatch_one();
    assert_eq!(FIRED.load(Ordering::Relaxed),due,"relative timer retains its nanosecond phase");
    // SAFETY: same owner/callback contract; cancellation must only destroy.
    let cancelled=unsafe {runtime.enqueue_at_ns(due+50_000,task())};
    runtime.cancel_task(cancelled); runtime.dispatch_one();
    assert_eq!(FIRED.load(Ordering::Relaxed),due);
    assert_eq!(DESTROYED.load(Ordering::Relaxed),9);
    assert_eq!(OBSERVED.load(Ordering::Relaxed),8,"cancelled timer is never observed as dispatched");
}
