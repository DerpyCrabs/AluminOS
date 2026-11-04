//! Exact fractional-frame timers through the C ABI, including capture retirement.
use aluminos_browser_runtime::{BrowserTask, NativeServices, Runtime};
use core::{ffi::c_void, sync::atomic::{AtomicU64, Ordering}};
struct Clock;
static CLOCK: Clock = Clock;
static NOW: AtomicU64 = AtomicU64::new(123);
static FIRED: AtomicU64 = AtomicU64::new(0);
static DESTROYED: AtomicU64 = AtomicU64::new(0);
// SAFETY: one test owns this runtime and its deterministic clock.
unsafe impl NativeServices for Clock {
    type Mask<'a> = ();
    fn mask(&self) {}
    fn is_current_context(&self) -> bool { true }
    fn is_owner_thread(&self) -> bool { true }
    fn now_ms(&self) -> u64 { self.now_ns() / 1_000_000 }
    fn now_ns(&self) -> u64 { NOW.load(Ordering::Relaxed) }
    fn poll(&self) {}
    fn wait(&self, _: &AtomicU64, _: u64, _: Option<u64>) { panic!("rounded timer"); }
    fn wait_ns(&self, _: &AtomicU64, _: u64, due: Option<u64>) {
        let due = due.expect("timer deadline");
        assert!(due > self.now_ns());
        NOW.store(due, Ordering::Relaxed);
    }
    fn notify(&self) {}
    fn fatal(&self) -> ! { panic!("runtime invariant"); }
}
fn fatal() -> ! { panic!("inactive runtime"); }
aluminos_browser_runtime::export_browser_runtime!(OWNER, Clock, 4, fatal);
unsafe extern "C" fn run(_: *mut c_void) { FIRED.fetch_add(1, Ordering::Relaxed); }
unsafe extern "C" fn destroy(_: *mut c_void) { DESTROYED.fetch_add(1, Ordering::Relaxed); }
fn task() -> BrowserTask { BrowserTask { capture: core::ptr::null_mut(), run: Some(run), destroy: Some(destroy) } }
#[test]
fn fractional_frame_abi_preserves_deadline_and_ownership() {
    let runtime = Box::leak(Box::new(Runtime::<_, 4>::new(&CLOCK)));
    OWNER.install(runtime);
    for interval in [8_333_333, 1, 50_001] {
        let due = CLOCK.now_ns() + interval;
        // SAFETY: permanent owner and stateless capture.
        unsafe { aluminos_browser_v1_enqueue_after_ns(interval, task()); }
        assert_eq!(FIRED.load(Ordering::Relaxed), DESTROYED.load(Ordering::Relaxed));
        aluminos_browser_v1_dispatch_one();
        assert_eq!(CLOCK.now_ns(), due);
    }
    // SAFETY: same owner/callback contract; cancel retires without running.
    let token = unsafe { aluminos_browser_v1_enqueue_after_ns(1, task()) };
    aluminos_browser_v1_cancel_task(token);
    aluminos_browser_v1_dispatch_one();
    assert_eq!(FIRED.load(Ordering::Relaxed), 3);
    assert_eq!(DESTROYED.load(Ordering::Relaxed), 4);
    // SAFETY: pending task is destroyed exactly once by returning shutdown.
    unsafe { aluminos_browser_v1_enqueue_after_ns(1, task()); }
    aluminos_browser_v1_request_quit();
    aluminos_browser_v1_dispatch_one();
    assert_eq!(FIRED.load(Ordering::Relaxed), 3);
    assert_eq!(DESTROYED.load(Ordering::Relaxed), 5);
}
