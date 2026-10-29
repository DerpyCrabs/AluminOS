#![no_std]
pub mod queue;
use core::{
    ffi::c_void,
    sync::atomic::{AtomicPtr, AtomicU64, Ordering},
};
use queue::Queue;

/// Native implementation, not a default/simulated scheduler.
/// # Safety
/// Context is true only on admitted CPUs in this runtime's cooperative scheduler,
/// outside interrupts. Owner identifies one fixed executor task/CPU. Mask restores
/// prior local IRQ state, prevents local scheduling/reentry, and never reenters;
/// it makes no exclusion claim about other CPUs. Shared backend state has its own
/// synchronization. All
/// hooks except poll/wait are bounded, non-scheduling and non-reentrant.
/// wait atomically compares `epoch` to `observed` before parking, wakes on notify
/// or the absolute monotonic millisecond deadline, and may yield to producers.
/// notify is safe on every admitted producer CPU and wakes a remote parked owner;
/// wait registration and notify must synchronize without a lost-wakeup window.
/// poll services actual native event sources and may enqueue. Neither wait nor
/// poll may synchronously dispatch this runtime. No hook panics/unwinds.
/// fatal terminates the component/image without unwinding on invariant failure.
/// Ordinary quit never terminates the owner; caller lifecycle remains intact.
pub unsafe trait NativeServices: Sync {
    /// Opt-in diagnostic observer, compiled out for ordinary backends.
    const TIMER_TRACE: bool = false;
    fn timer_trace_now_ns(&self) -> u64 { self.now_ns() }
    /// Called after run returns, using the timestamp taken immediately before
    /// its invocation. Must be bounded, non-scheduling and non-reentrant.
    fn timer_dispatched(&self, _deadline_ns: u64, _callback_start_ns: u64) {}
    type Mask<'a>
    where
        Self: 'a;
    fn mask(&self) -> Self::Mask<'_>;
    fn is_current_context(&self) -> bool;
    fn is_owner_thread(&self) -> bool;
    fn now_ms(&self) -> u64;
    /// Exact monotonic time. Legacy adapters retain their millisecond clock.
    fn now_ns(&self) -> u64 {
        self.now_ms().checked_mul(1_000_000).unwrap_or_else(|| self.fatal())
    }
    /// Absolute native deadline; legacy adapters round up, never expire early.
    fn wait_ns(&self, epoch: &AtomicU64, observed: u64, deadline: Option<u64>) {
        self.wait(epoch, observed, deadline.map(|ns| ns / 1_000_000 + u64::from(ns % 1_000_000 != 0)));
    }
    fn poll(&self);
    fn wait(&self, epoch: &AtomicU64, observed: u64, deadline_ms: Option<u64>);
    fn notify(&self);
    #[track_caller]
    fn fatal(&self) -> !;
}
#[repr(C)]
pub struct Task {
    pub capture: *mut c_void,
    pub run: Option<unsafe extern "C" fn(*mut c_void)>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
}
// Deliberately no Drop or Send: foreign capture adoption is confined to Runtime.
struct Capture { task: Task, native: bool, timer: bool }
struct State<const N: usize> {
    queue: Queue<Capture, N>,
    depth: usize,
    owned: usize,
    native_owned: usize,
}
pub struct Runtime<B: NativeServices + 'static, const N: usize> {
    backend: &'static B,
    state: spin::Mutex<State<N>>,
    epoch: AtomicU64,
    native_capacity: usize,
}
// The mutex protects opaque queue metadata, not foreign payload access. Only
// the fixed owner takes/executes/destroys captures; unsafe enqueue authenticates
// each producer-to-owner transfer. Owner-local non-Send captures never leave
// that owner. No guard or foreign callback escapes a metadata transaction.
// Neither Task nor Capture receives a general-purpose Send/Sync assertion.
unsafe impl<B: NativeServices, const N: usize> Sync for Runtime<B, N> {}
impl<B: NativeServices, const N: usize> Runtime<B, N> {
    pub fn new(backend: &'static B) -> Self { Self::with_native_capacity(backend, 0) }
    /// Reserve capture capacity for owner-delivered native completions. Both
    /// quotas include active callbacks/destructors; ordering remains one FIFO.
    pub fn with_native_capacity(backend: &'static B, native_capacity: usize) -> Self {
        if !backend.is_current_context() || !backend.is_owner_thread() || N == 0 || native_capacity > N {
            backend.fatal();
        }
        Self {
            backend,
            state: spin::Mutex::new(State {
                queue: Queue::default(),
                depth: 0,
                owned: 0,
                native_owned: 0,
            }),
            epoch: AtomicU64::new(0),
            native_capacity,
        }
    }
    fn state<R>(&self, f: impl FnOnce(&mut State<N>) -> R) -> R {
        if !self.backend.is_current_context() {
            self.backend.fatal();
        }
        let _mask = self.backend.mask();
        let mut state = self.state.lock();
        f(&mut state)
    }
    pub fn assert_owner_thread(&self) {
        if !self.backend.is_current_context() || !self.backend.is_owner_thread() {
            self.backend.fatal();
        }
    }
    fn changed(&self) {
        if self.epoch.fetch_add(1, Ordering::Release) == u64::MAX {
            self.backend.fatal();
        }
        self.backend.notify();
    }
    /// # Safety
    /// Transfer an exclusive live capture; both callbacks are authentic,
    /// nonthrowing image-lifetime code. run borrows; destroy releases exactly
    /// once. The producer relinquishes all access. If producer and owner differ,
    /// payload and dependencies must permit that cross-CPU ownership transfer;
    /// Rust payloads require Send. Only the owner accesses/runs/destroys payloads.
    /// Owner-local non-Send captures are accepted only from that same owner.
    /// Runtime must be immortal before transfer. Fatal is terminal on rejection;
    /// ownership never returns to producer and no foreign destructor runs there.
    pub unsafe fn enqueue(&'static self, task: Task) {
        if self.adopt(task, 0, false, false).is_err() { self.backend.fatal(); }
    }
    /// # Safety
    /// Same capture validity/transfer requirements as enqueue. On capacity
    /// rejection ownership remains entirely with the caller, including disposal.
    /// No callback/destructor executes on rejection and no epoch is published.
    pub unsafe fn try_enqueue(&'static self, task: Task) -> Result<(), Task> {
        self.adopt(task, 0, false, false).map(|_| ())
    }
    /// # Safety
    /// Same exclusive capture validity/lifetime contract as enqueue. Only the
    /// fixed owner may convert a native completion into this foreign capture.
    /// A rejected capture remains entirely owned by the caller.
    pub unsafe fn try_enqueue_native(&'static self, task: Task) -> Result<(), Task> {
        self.assert_owner_thread();
        self.adopt(task, 0, true, false).map(|_| ())
    }
    /// A native source published separately owned work. This consumes no foreign
    /// capture/queue slot; the sole owner observes that source on its next poll.
    pub fn notify_source(&self) {
        if !self.backend.is_current_context() { self.backend.fatal(); }
        self.changed();
    }
    fn adopt(&'static self, task: Task, due: u64, native: bool, timer: bool) -> Result<u64, Task> {
        if task.run.is_none() || task.destroy.is_none() { self.backend.fatal(); }
        let token = self.state(|s| {
            let full = if native { s.native_owned == self.native_capacity }
                else { s.owned - s.native_owned == N - self.native_capacity };
            let capture = Capture { task, native, timer: B::TIMER_TRACE && timer };
            if full { return Err(capture); }
            match s.queue.enqueue(capture, due) {
                Ok(token) => { s.owned += 1; if native { s.native_owned += 1; } Ok(token) }
                Err((queue::Failure::Full, capture)) => Err(capture),
                Err(_) => self.backend.fatal(),
            }
        });
        match token {
            Ok(token) => { self.changed(); Ok(token) }
            Err(capture) => Err(capture.task),
        }
    }
    /// # Safety
    /// Same capture ownership requirements as enqueue; owner only.
    pub unsafe fn enqueue_after(&'static self, ms: u64, task: Task) -> u64 {
        self.assert_owner_thread();
        let delay = ms.checked_mul(1_000_000).unwrap_or_else(|| self.backend.fatal());
        let due = self.backend.now_ns().checked_add(delay).unwrap_or_else(|| self.backend.fatal());
        self.adopt(task, due, false, true).unwrap_or_else(|_| self.backend.fatal())
    }
    /// # Safety
    /// Same capture ownership requirements as enqueue; owner only. The backend
    /// must implement exact now_ns/wait_ns for sub-millisecond resolution.
    pub unsafe fn enqueue_at_ns(&'static self, deadline: u64, task: Task) -> u64 {
        self.assert_owner_thread();
        self.adopt(task, deadline, false, true).unwrap_or_else(|_| self.backend.fatal())
    }
    pub fn cancel_task(&self, token: u64) {
        self.assert_owner_thread();
        self.state(|s| s.queue.cancel(token));
        self.changed();
    }
    pub fn request_quit(&'static self) {
        self.assert_owner_thread();
        self.state(|s| s.queue.quit());
        self.changed();
    }
    /// Owner-only irreversible quit query; does not pump or invoke foreign code.
    pub fn quit_requested(&self) -> bool {
        self.assert_owner_thread();
        self.state(|s| s.queue.quitting())
    }
    /// Outer lifecycle teardown is safe only after quit and every active/queued
    /// callback and destructor has returned. This query never pumps callbacks.
    pub fn retired_after_quit(&self) -> bool {
        self.assert_owner_thread();
        self.state(|s| s.queue.quitting() && s.depth == 0 && s.owned == 0)
    }
    fn retire(&self, capture: Capture, run: bool, due: u64) {
        self.assert_owner_thread();
        if run {
            let start = if capture.timer { self.backend.timer_trace_now_ns() } else { 0 };
            unsafe {
                (capture.task.run.unwrap())(capture.task.capture);
            }
            if capture.timer { self.backend.timer_dispatched(due,start); }
        }
        unsafe {
            (capture.task.destroy.unwrap())(capture.task.capture);
        }
        self.state(|s| {
            s.owned -= 1;
            if capture.native { s.native_owned -= 1; }
        });
    }
    fn drain_quit_if_idle(&'static self) {
        let drain = self.state(|s| {
            if !s.queue.quitting() || s.depth != 0 {
                return false;
            }
            // Prevent retirement reentry while a destructor is still active.
            s.depth = 1;
            true
        });
        if !drain {
            return;
        }
        while let Some(entry) = self.state(|s| s.queue.take(u64::MAX)) {
            self.retire(entry.task, false, entry.due);
        }
        self.state(|s| s.depth = 0);
    }
    /// Returns on quit, preserving every active callback and caller stack.
    /// Adapters must observe quit_requested and retain their caller lifecycle.
    pub fn dispatch_one(&'static self) {
        self.assert_owner_thread();
        if self.quit_requested() {
            self.drain_quit_if_idle();
            return;
        }
        self.state(|s| {
            s.depth = s
                .depth
                .checked_add(1)
                .unwrap_or_else(|| self.backend.fatal())
        });
        loop {
            // Include source publications that race with poll's final check.
            let observed = self.epoch.load(Ordering::Acquire);
            self.backend.poll();
            if self.quit_requested() {
                break;
            }
            let now = self.backend.now_ns();
            let (entry, deadline) = self.state(|s| (s.queue.take(now), s.queue.deadline()));
            if let Some(entry) = entry {
                self.retire(entry.task, entry.run, entry.due);
                break;
            }
            self.backend.wait_ns(&self.epoch, observed, deadline);
        }
        self.state(|s| s.depth -= 1);
        self.drain_quit_if_idle();
    }
}
pub struct Activation<B: NativeServices + 'static, const N: usize> {
    pointer: AtomicPtr<Runtime<B, N>>,
    fatal: fn() -> !,
}
impl<B: NativeServices, const N: usize> Activation<B, N> {
    pub const fn new(fatal: fn() -> !) -> Self {
        Self {
            pointer: AtomicPtr::new(core::ptr::null_mut()),
            fatal,
        }
    }
    pub fn install(&self, runtime: &'static Runtime<B, N>) {
        runtime.assert_owner_thread();
        if self
            .pointer
            .compare_exchange(
                core::ptr::null_mut(),
                core::ptr::from_ref(runtime).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_err()
        {
            (self.fatal)();
        }
    }
    pub fn get(&self) -> &'static Runtime<B, N> {
        let p = self.pointer.load(Ordering::Acquire);
        if p.is_null() {
            (self.fatal)();
        }
        unsafe { &*p }
    }
}
