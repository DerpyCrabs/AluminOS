//! Focused real-CPU executor metadata test; parking/IPI belongs to stages3/4.
use alloc::boxed::Box;
use core::{ffi::c_void, sync::atomic::{AtomicU64, Ordering}};
use aluminos_executor::{NativeServices, Runtime, Task};
use crate::arch::smp_frames::{barrier, ROUNDS};
use aluminos_acpi::host::InterruptState;
struct Backend;
static BACKEND: Backend = Backend;
type Executor = Runtime<Backend, 8>;
static EXECUTOR: spin::Mutex<Option<&'static Executor>> = spin::Mutex::new(None);
static RUN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static DESTROY: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static NOTIFY: AtomicU64 = AtomicU64::new(0);
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
fn cpu() -> usize { super::irq_local::current().and_then(|c| c.index()).expect("executor CPU admission") }
fn unmasked_owner() {
    assert_eq!(cpu(), 0);
    assert_eq!(super::irq_local::current().unwrap().depth().unwrap(), 0);
}
struct Mask(Option<InterruptState>);
impl Drop for Mask {
    fn drop(&mut self) { crate::acpi_host::restore_mask(self.0.take().unwrap()).expect("executor IRQ restore"); }
}
// SAFETY: actual admitted CPU and local mask; CPU0 is the only consumer. The
// focused driver never parks: every dispatch follows a published batch barrier.
unsafe impl NativeServices for Backend {
    type Mask<'a> = Mask;
    fn mask(&self) -> Mask { Mask(Some(crate::acpi_host::disable_mask())) }
    fn is_current_context(&self) -> bool { super::irq_local::current().is_ok() }
    fn is_owner_thread(&self) -> bool { cpu() == 0 }
    fn now_ms(&self) -> u64 { 0 }
    fn poll(&self) { unmasked_owner(); }
    fn wait(&self, _: &AtomicU64, _: u64, _: Option<u64>) { panic!("SMP executor unexpected wait"); }
    fn notify(&self) {
        assert_eq!(super::irq_local::current().unwrap().depth().unwrap(), 0);
        NOTIFY.fetch_add(1, Ordering::Release);
    }
    fn fatal(&self) -> ! { panic!("SMP executor invariant failure"); }
}
struct Capture { producer: usize, round: u64 }
unsafe extern "C" fn run(pointer: *mut c_void) {
    unmasked_owner();
    // SAFETY: a unique boxed Capture was transferred through this exact queue;
    // only the owner accesses it, until the following destroy callback.
    let capture = unsafe { &*pointer.cast::<Capture>() };
    assert_eq!(RUN[capture.producer].fetch_add(1, Ordering::Release), capture.round);
}
unsafe extern "C" fn destroy(pointer: *mut c_void) {
    unmasked_owner();
    // SAFETY: exclusive capture retirement after run, exactly once on CPU0.
    let capture = unsafe { Box::from_raw(pointer.cast::<Capture>()) };
    assert_eq!(DESTROY[capture.producer].fetch_add(1, Ordering::Release), capture.round);
}
pub(crate) fn initialize() {
    fn transferable<T: Send>() {}
    transferable::<Capture>();
    // Production executor lifetime is immortal. Reserve it before the measured
    // allocation baseline; all submitted capture boxes must be reclaimed.
    *EXECUTOR.lock() = Some(Box::leak(Box::new(Executor::new(&BACKEND))));
}
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let executor = EXECUTOR.lock().ok_or("executor not initialized")?;
    let start = ticks();
    for round in 0..ROUNDS {
        let phase = 30 * ROUNDS + 3 * round;
        let capture = Box::new(Capture { producer: id, round });
        barrier(id, phase + 1, ticks, frequency)?;
        // SAFETY: Capture is Send, uniquely owned, with no retained aliases;
        // callbacks are fixed image code and never unwind on the accepted path.
        unsafe { executor.enqueue(Task { capture: Box::into_raw(capture).cast(), run: Some(run), destroy: Some(destroy) }); }
        barrier(id, phase + 2, ticks, frequency)?;
        if id == 0 { for _ in 0..4 { executor.dispatch_one(); } }
        barrier(id, phase + 3, ticks, frequency)?;
        if RUN[id].load(Ordering::Acquire) != round + 1 || DESTROY[id].load(Ordering::Acquire) != round + 1 {
            return Err("executor capture missing or duplicated");
        }
    }
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn finish() -> bool {
    NOTIFY.load(Ordering::Acquire) == 4 * ROUNDS
        && (0..4).all(|id| RUN[id].load(Ordering::Acquire) == ROUNDS && DESTROY[id].load(Ordering::Acquire) == ROUNDS)
}
