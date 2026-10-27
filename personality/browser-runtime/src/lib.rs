#![no_std]
mod exports;
pub mod queue;
use core::{
    cell::UnsafeCell,
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering},
};
use queue::Queue;

/// Native implementation, not a default/simulated scheduler.
/// # Safety
/// Context is true only in this runtime's sole-CPU cooperative scheduler, outside
/// interrupts. Owner identifies the actual engine task. Mask restores prior IRQ
/// state, excludes scheduling and allocator mutation, and never reenters. All
/// hooks except poll/wait are bounded, non-scheduling and non-reentrant.
/// wait atomically compares `epoch` to `observed` before parking, wakes on notify
/// or the absolute monotonic millisecond deadline, and may yield to producers.
/// poll services actual native event sources and may enqueue. Neither wait nor
/// poll may synchronously dispatch this runtime. No hook panics/unwinds.
/// fatal terminates the component/image without unwinding on invariant failure.
/// Ordinary quit never terminates the owner; caller lifecycle remains intact.
pub unsafe trait NativeServices: Sync {
    type Mask<'a>
    where
        Self: 'a;
    fn mask(&self) -> Self::Mask<'_>;
    fn is_current_context(&self) -> bool;
    fn is_owner_thread(&self) -> bool;
    fn now_ms(&self) -> u64;
    fn poll(&self);
    fn wait(&self, epoch: &AtomicU64, observed: u64, deadline_ms: Option<u64>);
    fn notify(&self);
    fn fatal(&self) -> !;
}
#[repr(C)]
pub struct BrowserTask {
    pub capture: *mut c_void,
    pub run: Option<unsafe extern "C" fn(*mut c_void)>,
    pub destroy: Option<unsafe extern "C" fn(*mut c_void)>,
}
// Deliberately no Drop or Send: foreign capture adoption is confined to Runtime.
struct Capture(BrowserTask);
struct State<const N: usize> {
    queue: Queue<Capture, N>,
    depth: usize,
    owned: usize,
}
pub struct Runtime<B: NativeServices + 'static, const N: usize> {
    backend: &'static B,
    state: UnsafeCell<State<N>>,
    busy: AtomicBool,
    epoch: AtomicU64,
}
// Sole-CPU context + mask + checked exclusive state borrow; no foreign access
// occurs under the borrow. Producer captures are only touched on the owner.
unsafe impl<B: NativeServices, const N: usize> Sync for Runtime<B, N> {}
impl<B: NativeServices, const N: usize> Runtime<B, N> {
    pub fn new(backend: &'static B) -> Self {
        if !backend.is_current_context() || !backend.is_owner_thread() || N == 0 {
            backend.fatal();
        }
        Self {
            backend,
            state: UnsafeCell::new(State {
                queue: Queue::default(),
                depth: 0,
                owned: 0,
            }),
            busy: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
        }
    }
    fn state<R>(&self, f: impl FnOnce(&mut State<N>) -> R) -> R {
        if !self.backend.is_current_context() {
            self.backend.fatal();
        }
        let _mask = self.backend.mask();
        if self.busy.swap(true, Ordering::Acquire) {
            self.backend.fatal();
        }
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _release = Release(&self.busy);
        f(unsafe { &mut *self.state.get() })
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
    /// once. Captures may cross cooperative tasks but are accessed only by owner.
    /// Runtime must be immortal before transfer. Fatal is terminal on rejection;
    /// ownership never returns to producer and no foreign destructor runs there.
    pub unsafe fn enqueue(&'static self, task: BrowserTask) {
        unsafe {
            self.adopt(task, 0);
        }
    }
    unsafe fn adopt(&'static self, task: BrowserTask, due: u64) -> u64 {
        if task.run.is_none() || task.destroy.is_none() {
            self.backend.fatal();
        }
        let token = self.state(|s| {
            if s.owned == N {
                self.backend.fatal();
            }
            let result = s.queue.enqueue(Capture(task), due);
            if result.is_ok() {
                s.owned += 1;
            }
            result
        });
        let token = match token {
            Ok(t) => t,
            Err((_reason, _capture)) => self.backend.fatal(),
        };
        self.changed();
        token
    }
    /// # Safety
    /// Same capture ownership requirements as enqueue; owner only.
    pub unsafe fn enqueue_after(&'static self, ms: u64, task: BrowserTask) -> u64 {
        self.assert_owner_thread();
        let due = self
            .backend
            .now_ms()
            .checked_add(ms)
            .unwrap_or_else(|| self.backend.fatal());
        unsafe { self.adopt(task, due) }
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
    fn retire(&self, capture: Capture, run: bool) {
        self.assert_owner_thread();
        if run {
            unsafe {
                (capture.0.run.unwrap())(capture.0.capture);
            }
        }
        unsafe {
            (capture.0.destroy.unwrap())(capture.0.capture);
        }
        self.state(|s| s.owned -= 1);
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
            self.retire(entry.task, false);
        }
        self.state(|s| s.depth = 0);
    }
    /// Returns on quit, preserving every active callback and caller stack.
    /// The C++ loop must observe quit_requested; spin_until's explicit terminal
    /// special case belongs to that adapter, not the ordinary native pump.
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
            self.backend.poll();
            if self.quit_requested() {
                break;
            }
            let observed = self.epoch.load(Ordering::Acquire);
            let now = self.backend.now_ms();
            let (entry, deadline) = self.state(|s| (s.queue.take(now), s.queue.deadline()));
            if let Some(entry) = entry {
                self.retire(entry.task, entry.run);
                break;
            }
            self.backend.wait(&self.epoch, observed, deadline);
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
