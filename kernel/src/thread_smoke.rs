//! Bounded native scheduler smoke. Real Host/Frames, no personality or guard claim.
use crate::{
    acpi_host::BootstrapHost,
    frame_owner::{self, Frames},
    thread_runtime::{ClockIrq, PageStack, ProbeTls},
};
use alloc::boxed::Box;
use aluminos_acpi::host::{Host as AcpiHost, InterruptState};
use aluminos_scheduler::{context, Error as ScheduleError, Exit, RunResult, Scheduler, Stack, Task, Tls, WaitResult, WaitToken};
use core::cell::Cell;

#[derive(Debug)]
pub enum Error {
    Frames(frame_owner::Error),
    Scheduler(ScheduleError),
    PanicBoundary,
    Evidence,
}
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Frames(error) => write!(f, "frame allocation: {error:?}"),
            Self::Scheduler(error) => write!(f, "scheduler: {error:?}"),
            error => write!(f, "{error:?}"),
        }
    }
}
impl From<frame_owner::Error> for Error {
    fn from(value: frame_owner::Error) -> Self { Self::Frames(value) }
}
impl From<ScheduleError> for Error {
    fn from(value: ScheduleError) -> Self { Self::Scheduler(value) }
}
#[derive(Debug)]
pub struct Evidence {
    pub threads: usize,
    pub yields: usize,
    pub parks: usize,
    pub wakes: usize,
    pub joins: usize,
    pub reclaimed: usize,
    pub tls_checks: usize,
    pub fp_checks: usize,
    pub dispatcher_restored: bool,
}
struct HeapMask<'a>(&'a BootstrapHost, Option<InterruptState>);
impl<'a> HeapMask<'a> {
    fn new(host: &'a BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) }
}
impl Drop for HeapMask<'_> {
    fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); }
}

struct Counted<'a, T>(T, &'a Cell<usize>);
impl<T> Drop for Counted<'_, T> {
    fn drop(&mut self) { self.1.set(self.1.get() + 1); }
}
// SAFETY: wrappers forward the same exclusive backing and retain it until drop.
unsafe impl<T: Stack> Stack for Counted<'_, T> {
    fn bounds(&self) -> (usize, usize) { self.0.bounds() }
}
// SAFETY: wrapper retains the complete underlying TLS owner until drop.
unsafe impl<T: Tls> Tls for Counted<'_, T> {
    fn thread_pointer(&self) -> usize { self.0.thread_pointer() }
}

/// Execute exactly two cooperative native tasks with at most eight dispatches.
/// Setup failures release unstarted owners. Unexpected liveness failure is fatal:
/// never drop started/parked tasks or return borrowed state while they are live.
///
/// # Safety
/// Sole foreground CPU, authentic initialized permanent Host/Frames; outside
/// catch_owned, every Host callback and any outer interrupt mask. Native floating-point controls must
/// already be initialized by PREPARE_COMPONENT_UNWIND. No nested scheduler,
/// personality, foreign code, SMP or TLS-dependent IRQ handler may execute.
/// The two 64 KiB stacks are real RW/NX leases but have NO guard pages. This
/// finite smoke is not permission to use unguarded stacks for browser threads.
pub unsafe fn run(host: &BootstrapHost, frames: &Frames) -> Result<Evidence, Error> {
    if !crate::component_runtime::native_threads_allowed() {
        return Err(Error::PanicBoundary);
    }
    // Declared before all owners so setup-error destruction remains masked.
    let setup_mask = HeapMask::new(host);
    let reclaimed = Cell::new(0);
    let progress = Cell::new(0u8);
    let tls_checks = Cell::new(0);
    let fp_checks = Cell::new(0);
    let condition = Cell::new(false);
    let token = WaitToken::new()?;
    let stack_a = Box::new(Counted(PageStack::allocate(frames, 16)?, &reclaimed));
    let stack_b = Box::new(Counted(PageStack::allocate(frames, 16)?, &reclaimed));
    let tls_a = Box::new(Counted(ProbeTls::allocate(frames, 0xa11a)?, &reclaimed));
    let tls_b = Box::new(Counted(ProbeTls::allocate(frames, 0xb22b)?, &reclaimed));
    let (tp_a, tp_b) = (tls_a.thread_pointer(), tls_b.thread_pointer());
    assert_ne!(tp_a, tp_b);
    // SAFETY: caller established privileged execution, FP setup and the non-unwind scope.
    let (dispatcher_tp, dispatcher_fp) = unsafe { (context::thread_pointer(), context::Controls::read()) };
    let (progress, condition, token, tls_checks, fp_checks) =
        (&progress, &condition, &token, &tls_checks, &fp_checks);
    let scheduler = unsafe { Scheduler::new(ClockIrq::new(host), 2)? };
    let owner_id = scheduler.current_id();
    let [a_fp, b_fp] = context::Controls::diagnostic_pair();
    let mut a = scheduler.spawn(stack_a, tls_a, Task::new(move |thread| {
        assert_ne!(thread.id(), owner_id);
        // SAFETY: this task owns installed native probe TLS and valid FP controls.
        unsafe { a_fp.install(); }
        probe(tp_a, 0xa11a, a_fp, &tls_checks, &fp_checks);
        progress.set(progress.get() | 1);
        thread.yield_now();
        probe(tp_a, 0xa11a, a_fp, &tls_checks, &fp_checks);
        assert_eq!(thread.wait(&token, None, &mut || !condition.get()), WaitResult::Woken);
        probe(tp_a, 0xa11a, a_fp, &tls_checks, &fp_checks);
        assert!(condition.get());
        progress.set(progress.get() | 4);
        Exit(11)
    }))?;
    // Capture references explicitly: join parks B while A retains its backing.
    let a_id = a.id();
    let mut b = scheduler.spawn(stack_b, tls_b, Task::new(move |thread| {
        assert_ne!(thread.id(), a_id);
        assert_ne!(thread.id(), owner_id);
        unsafe { b_fp.install(); }
        probe(tp_b, 0xb22b, b_fp, tls_checks, fp_checks);
        progress.set(progress.get() | 2);
        thread.yield_now();
        probe(tp_b, 0xb22b, b_fp, tls_checks, fp_checks);
        condition.set(true);
        assert_eq!(thread.wake(token, false), 1);
        assert_eq!(thread.join(&mut a), Ok(Exit(11)));
        probe(tp_b, 0xb22b, b_fp, tls_checks, fp_checks);
        progress.set(progress.get() | 8);
        Exit(22)
    }))?;
    drop(setup_mask); // no outer Host token may survive a context switch
    if scheduler.run(8) != Ok(RunResult::Idle { next_deadline: None }) {
        crate::component_runtime::fatal("thread-smoke-dispatch");
    }
    if scheduler.try_join(&mut b) != Ok(Some(Exit(22))) {
        crate::component_runtime::fatal("thread-smoke-join");
    }
    let restored = unsafe { context::thread_pointer() == dispatcher_tp && context::Controls::read() == dispatcher_fp };
    let current_id = scheduler.current_id();
    // Also mask Vec and pinned scheduler Box deallocation, after all joins.
    let cleanup_mask = HeapMask::new(host);
    drop(scheduler);
    drop(cleanup_mask);
    if progress.get() != 15 || reclaimed.get() != 4 || !restored
        || tls_checks.get() != 6 || fp_checks.get() != 6
        || current_id != owner_id {
        return Err(Error::Evidence);
    }
    Ok(Evidence { threads: 2, yields: 2, parks: 2, wakes: 1, joins: 2,
        reclaimed: reclaimed.get(), tls_checks: tls_checks.get(),
        fp_checks: fp_checks.get(), dispatcher_restored: restored })
}

// Only called on the controlled task stacks after the scheduler installed TLS.
fn probe(pointer: usize, word: usize, fp: context::Controls, tls: &Cell<usize>, controls: &Cell<usize>) {
    // SAFETY: private caller owns probe TLS; authenticate the installed thread pointer before reading its initialized word.
    unsafe {
        let installed = context::thread_pointer();
        assert_eq!(installed, pointer);
        assert_eq!((installed as *const usize).read_volatile(), word);
        tls.set(tls.get() + 1);
        assert_eq!(context::Controls::read(), fp);
        controls.set(controls.get() + 1);
    }
}
