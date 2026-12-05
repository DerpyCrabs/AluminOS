#![no_std]
//! Bounded fixed-home threads with cooperative switches and interrupt-return
//! preemption. IRQ handlers never enter the scheduler; architecture tails save
//! asynchronous register state on the interrupted task's own stack. No migration.
pub mod wait;
pub mod home;
pub mod entity;
pub mod eevdf;
pub mod pelt;
pub mod topology;
pub mod placement;
extern crate alloc;
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{
    cell::{Cell, UnsafeCell},
    marker::PhantomPinned,
    num::NonZeroU64,
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
include!(concat!(env!("OUT_DIR"), "/backend.rs"));

static NEXT: AtomicU64 = AtomicU64::new(1);
fn identity() -> Result<NonZeroU64, Error> {
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map(|n| NonZeroU64::new(n).unwrap())
        .map_err(|_| Error::Exhausted)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadId(NonZeroU64);
impl ThreadId {
    pub fn get(self) -> u64 {
        self.0.get()
    }
}
/// Assigned identity for constructing a thread's TLS before publication.
/// This affine token belongs to one scheduler; it does not reserve capacity.
/// Dropping it retires the identity permanently without publishing a task.
pub struct PreparedThread {
    id: ThreadId,
    owner: ThreadId,
}
impl PreparedThread {
    pub fn id(&self) -> ThreadId {
        self.id
    }
}
/// Transferable target identity; never contains a scheduler/context pointer.
#[derive(Clone, Copy)]
pub struct SpawnTarget { owner: ThreadId, cpu: Option<usize> }
impl SpawnTarget {
    pub fn cpu(&self) -> Option<usize> { self.cpu }
    pub fn prepare_thread(&self) -> Result<PreparedThread, Error> {
        Ok(PreparedThread { id: ThreadId(identity()?), owner: self.owner })
    }
}
/// Owned condition identity. The personality maps its private addresses to these.
pub struct WaitToken(NonZeroU64);
impl WaitToken {
    pub fn new() -> Result<Self, Error> {
        identity().map(Self)
    }
}
#[must_use = "retain and join; completed threads occupy bounded slots until joined"]
pub struct JoinHandle {
    id: ThreadId,
    joined: bool,
}
impl JoinHandle {
    pub fn id(&self) -> ThreadId {
        self.id
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Capacity,
    Exhausted,
    InvalidStack,
    UnknownThread,
    AlreadyJoined,
    Busy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitResult {
    Changed,
    Woken,
    TimedOut,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunResult {
    Budget,
    Idle { next_deadline: Option<u64> },
}

/// A fresh, non-consuming local dispatcher observation. No task or wait outcome
/// is changed. Only a caller holding its local IRQ mask may use this to decide
/// to sleep; it must recheck after servicing external sources and arming a timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleReadiness {
    Runnable,
    Quiescent { next_deadline: Option<u64> },
}

/// # Safety
/// Calls on one scheduler operate on its fixed home CPU; restore consumes the matching
/// LIFO token, and now_ns is a monotonic nanosecond clock. IRQ handlers must not
/// enter this scheduler or invoke arbitrary component code/TLS.
pub unsafe trait Host {
    type Mask;
    fn disable(&self) -> Self::Mask;
    fn restore(&self, mask: Self::Mask);
    fn now_ns(&self) -> u64;
    /// Translate retained external notifications into wait outcomes before
    /// selecting a task. Called on the dispatcher with local IRQs masked and
    /// no Core/Slot borrow. May wake waiters; must not dispatch, allocate,
    /// unwind, or enable interrupts. Events arriving after this hook remain
    /// masked until task entry and use the interrupt-return scheduling path.
    fn service_pending(&self) {}
    /// Called with local IRQs masked, outside Core/Slot borrows, immediately
    /// before a task/dispatcher transition. The host owns the timer compare;
    /// this hook must not allocate, dispatch, or enable interrupts.
    fn task_running(&self, _running: bool) {}
    /// Fast check whether an external device IRQ, pending cross-CPU transfer,
    /// or shutdown flag requires returning to this CPU's dispatcher.
    /// Called with local IRQs masked; must not allocate, dispatch, or enable IRQs.
    fn has_pending_external(&self) -> bool { false }
    /// Called with local IRQs masked, outside Core/Slot borrows, when an IRQ
    /// tail decides not to preempt the active task so the host can re-arm a
    /// fired or shortened preemption timer deadline.
    fn rearm_timer(&self) {}
}
/// # Safety
/// Bounds identify exclusive, stable, mapped writable stack memory for the
/// lifetime of this owner. Dropping releases it. No other aliases may access it.
/// Guard pages, if provided, are outside these usable bounds.
pub unsafe trait Stack {
    fn bounds(&self) -> (usize, usize);
}
/// # Safety
/// Owns all thread TLS/TCB/key/DTV backing; TP is architecture-ready (not a
/// personality TCB address on ARM), valid until drop, and isolated per thread.
pub unsafe trait Tls {
    fn thread_pointer(&self) -> usize;
}
/// An owned one-shot Rust closure, or a scheduler-retained foreign context.
pub struct Task<'a> {
    body: Body<'a>,
}
enum Body<'a> {
    Closure(Box<dyn FnMut(&dyn Thread) -> Exit + 'a>),
    Foreign(Box<dyn ForeignContext + 'a>),
}
type ForeignEntry = unsafe fn(*mut (), &dyn Thread) -> !;
enum Start<'a> {
    Closure(*mut (dyn FnMut(&dyn Thread) -> Exit + 'a)),
    Foreign(ForeignEntry, *mut ()),
}
trait ForeignContext {
    fn prepare(&mut self) -> (ForeignEntry, *mut ());
}
struct Foreign<C> {
    context: C,
    entry: unsafe fn(*mut C, &dyn Thread) -> !,
}
impl<C> Foreign<C> {
    unsafe fn enter(pointer: *mut (), thread: &dyn Thread) -> ! {
        let this = pointer.cast::<Self>();
        // Only raw access: no protected &mut context borrow survives a
        // nonreturning exit and subsequent off-stack destruction by join.
        unsafe { ((*this).entry)(core::ptr::addr_of_mut!((*this).context), thread) }
    }
}
impl<C> ForeignContext for Foreign<C> {
    fn prepare(&mut self) -> (ForeignEntry, *mut ()) {
        (Self::enter, (self as *mut Self).cast())
    }
}
impl<'a> Task<'a> {
    pub fn new(f: impl FnOnce(&dyn Thread) -> Exit + 'a) -> Self {
        let mut once = Some(f);
        Self {
            // Retain the closure allocation until off-stack join. Calling a
            // Box<dyn FnOnce> directly would free its box on the task stack,
            // with IRQs enabled and outside the bootstrap heap contract.
            body: Body::Closure(Box::new(move |thread| once.take().expect("one-shot task")(thread))),
        }
    }
    /// # Safety
    /// Entry must release foreign stack locals/thread-local destructors before
    /// Thread::exit, including every Rust borrow of the context. It must not
    /// unwind, move out of context without replacement, or let pointers escape.
    /// Context stays owned here and is destroyed by join, off-stack. The typed
    /// raw pointer avoids a Rust &mut borrow spanning abandoned foreign frames.
    pub unsafe fn foreign<C: 'a>(context: C, entry: unsafe fn(*mut C, &dyn Thread) -> !) -> Self {
        Self {
            body: Body::Foreign(Box::new(Foreign { context, entry })),
        }
    }
    fn start(&mut self) -> Start<'a> {
        match &mut self.body {
            Body::Closure(f) => Start::Closure(&mut **f),
            Body::Foreign(f) => {
                let (entry, context) = f.prepare();
                Start::Foreign(entry, context)
            }
        }
    }
}
/// One-shot body with an explicit cross-CPU ownership contract.
pub struct SendTask<'a> { body: SendBody<'a> }
enum SendBody<'a> {
    Closure(Box<dyn FnMut(&dyn Thread) -> Exit + Send + 'a>),
    Foreign(Box<dyn ForeignContext + Send + 'a>),
}
impl<'a> SendTask<'a> {
    pub fn new(f: impl FnOnce(&dyn Thread) -> Exit + Send + 'a) -> Self {
        let mut once = Some(f);
        Self { body: SendBody::Closure(Box::new(move |thread| once.take().expect("one-shot Send task")(thread))) }
    }
    /// # Safety
    /// Same foreign entry/lifetime/nonreturning-exit obligations as Task::foreign.
    /// The retained context must additionally permit transfer to its home CPU.
    pub unsafe fn foreign<C: Send + 'a>(context: C, entry: unsafe fn(*mut C, &dyn Thread) -> !) -> Self {
        Self { body: SendBody::Foreign(Box::new(Foreign { context, entry })) }
    }
    fn into_local(self) -> Task<'a> {
        Task { body: match self.body { SendBody::Closure(f) => Body::Closure(f), SendBody::Foreign(f) => Body::Foreign(f) } }
    }
}
/// Entire pre-run ownership package; fixed target is checked by the receiver.
pub struct TaskTransfer<'a> {
    prepared: PreparedThread,
    stack: Box<dyn Stack + Send + 'a>,
    tls: Box<dyn Tls + Send + 'a>,
    task: SendTask<'a>,
}
impl<'a> TaskTransfer<'a> {
    pub fn new(prepared: PreparedThread, stack: Box<dyn Stack + Send + 'a>, tls: Box<dyn Tls + Send + 'a>, task: SendTask<'a>) -> Self {
        Self { prepared, stack, tls, task }
    }
    pub fn id(&self) -> ThreadId { self.prepared.id() }
}
/// Direct calls from the running thread only. Condition closures must not
/// reenter scheduler operations, yield, panic, or call foreign code.
pub trait Thread {
    /// Stable identity of the scheduler, independent of the current task.
    fn scheduler_id(&self) -> ThreadId;
    fn id(&self) -> ThreadId;
    fn yield_now(&self);
    #[track_caller]
    fn join(&self, handle: &mut JoinHandle) -> Result<Exit, Error>;
    #[track_caller]
    fn wait(
        &self,
        token: &WaitToken,
        deadline: Option<u64>,
        unchanged: &mut dyn FnMut() -> bool,
    ) -> WaitResult;
    fn wake(&self, token: &WaitToken, all: bool) -> usize;
    /// # Safety
    /// Task::foreign exit only (never Task::new): caller has destroyed thread locals and
    /// released every owned object on its abandoned call stack. Rust closures
    /// should return Exit, allowing their captures and frames to be destroyed.
    unsafe fn exit(&self, result: Exit) -> !;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ready,
    Running,
    Waiting(NonZeroU64, Option<u64>),
    Exited(Exit),
}
/// Elapsed time on the CPU during this task's dispatch intervals, including IRQs.
#[derive(Default)]
struct DispatchTime {
    completed_ns: u64,
    started_ns: u64,
}
impl DispatchTime {
    fn total(&self, now: u64) -> u64 {
        self.completed_ns.saturating_add(now.saturating_sub(self.started_ns))
    }
    fn finish(&mut self, now: u64) {
        self.completed_ns = self.total(now);
    }
}
/// A task's dispatched time, readable from another CPU without taking the home lock.
/// While running, the low bits hold the elapsed off-CPU time since boot.
#[derive(Default)]
pub struct TaskCpuClock(AtomicU64);
impl TaskCpuClock {
    const RUNNING: u64 = 1 << 63;

    fn start(&self, dispatch: &DispatchTime) {
        let off_cpu = dispatch.started_ns.saturating_sub(dispatch.completed_ns);
        self.0.store(Self::RUNNING | off_cpu, Ordering::Release);
    }

    fn stop(&self, completed: u64) {
        self.0.store(completed, Ordering::Release);
    }

    pub fn read(&self, now: impl Fn() -> u64) -> u64 {
        loop {
            let state = self.0.load(Ordering::Acquire);
            if state & Self::RUNNING == 0 { return state; }
            let elapsed = now().saturating_sub(state & !Self::RUNNING);
            if self.0.load(Ordering::Acquire) == state { return elapsed; }
        }
    }
}

/// Snapshot for observers on other CPUs. Reading it never acquires the task's home lock.
#[derive(Default)]
pub struct TaskObservation {
    state: AtomicU64,
    last_park: core::sync::atomic::AtomicPtr<core::panic::Location<'static>>,
}
impl TaskObservation {
    pub const fn new() -> Self { Self { state: AtomicU64::new(0), last_park: core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()) } }
    pub fn state(&self) -> &'static str {
        match self.state.load(Ordering::Relaxed) {
            1 => "ready", 2 => "running", 3 => "waiting", 4 => "timed-wait", 5 => "exited", _ => "unobserved",
        }
    }
    pub fn last_park(&self) -> Option<&'static core::panic::Location<'static>> {
        // The sole writer publishes only compiler-owned static caller locations.
        unsafe { self.last_park.load(Ordering::Acquire).as_ref() }
    }
    fn publish(&self, state: State) {
        self.state.store(match state {
            State::Ready => 1, State::Running => 2, State::Waiting(_, None) => 3,
            State::Waiting(_, Some(_)) => 4, State::Exited(_) => 5,
        }, Ordering::Relaxed);
    }
}
struct Slot<'a> {
    observation: Option<&'a TaskObservation>,
    dispatch_time: DispatchTime,
    cpu_clock: Option<Arc<TaskCpuClock>>,
    entity: entity::SchedEntity,
    last_account_ns: u64,
    yielded: bool,
    id: ThreadId,
    state: State,
    context: context::Context,
    task: Box<Task<'a>>,
    _stack: Box<dyn Stack + 'a>,
    stack_bounds: (usize, usize),
    _tls: Box<dyn Tls + 'a>,
    wake: WaitResult,
    shared_wait: bool,
    preemption_tail: bool,
    domain: Option<Arc<wait::WaitDomain>>,
}
impl Slot<'_> {
    fn set_state(&mut self, state: State) {
        self.state = state;
        if let Some(observer) = self.observation { observer.publish(state); }
    }
}
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(domain) = &self.domain { domain.unregister(self.id); }
    }
}
struct Core<'a, M> {
    slots: Vec<Option<Box<Slot<'a>>>>,
    rq: eevdf::RunQueue<usize>,
    dispatcher: context::Context,
    current: Option<usize>,
    transfer: Option<M>,
}
/// Address-stable inner storage; shared methods are serialized by local IRQ
/// masking. Neither Send nor Sync. No &mut Core/Slot survives a context switch.
pub struct Scheduler<'a, H: Host> {
    host: H,
    core: UnsafeCell<Core<'a, H::Mask>>,
    owner: ThreadId,
    entered: Cell<bool>,
    running: Cell<bool>,
    dispatched: Cell<bool>,
    task_active: Cell<bool>,
    need_resched: AtomicBool,
    deferred_preemption: AtomicBool,
    exited_epoch: AtomicU64,
    shared: Option<(Arc<wait::WaitDomain>, usize)>,
    observed_wake_epoch: Cell<u64>,
    _pin: PhantomPinned,
}
struct Mask<'s, H: Host>(&'s H, Option<H::Mask>);
impl<H: Host> Drop for Mask<'_, H> {
    fn drop(&mut self) {
        self.0.restore(self.1.take().unwrap());
    }
}
struct Enter<'s>(&'s Cell<bool>);
impl Drop for Enter<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
impl<'a, H: Host> Scheduler<'a, H> {
    /// # Safety
    /// Sole CPU foreground owner; never invoke from an interrupt. Construction
    /// may be nested under a setup allocation mask, but every operation that
    /// dispatches or parks must start without an outer Host mask. All component entries are non-unwinding; the kernel
    /// panic path must terminate rather than recover across this boundary.
    /// Drain and join all started tasks before destruction. No cancellation.
    /// Caller must mask heap allocation of Task/owner arguments and destruction
    /// of the pinned scheduler itself when the allocator requires IRQ exclusion.
    /// Task captures must likewise honor that allocator contract when dropped.
    pub unsafe fn new(host: H, capacity: usize) -> Result<Pin<Box<Self>>, Error> {
        Self::build(host, capacity, None)
    }
    /// # Safety
    /// Same fixed-home foreground, mask, lifetime and no-unwind obligations as
    /// new. Host authenticates this CPU on every entry. Domain notification is
    /// native and bounded; only the home CPU may access this Scheduler.
    pub unsafe fn new_on_cpu(host: H, capacity: usize, domain: Arc<wait::WaitDomain>, cpu: usize) -> Result<Pin<Box<Self>>, Error> {
        if cpu >= domain.cpu_count() { return Err(Error::Capacity); }
        Self::build(host, capacity, Some((domain, cpu)))
    }
    fn build(host: H, capacity: usize, shared: Option<(Arc<wait::WaitDomain>, usize)>) -> Result<Pin<Box<Self>>, Error> {
        if capacity == 0 {
            return Err(Error::Capacity);
        }
        let owner = ThreadId(identity()?);
        let mask = host.disable();
        let mut slots = Vec::new();
        if slots.try_reserve_exact(capacity).is_err() {
            host.restore(mask);
            return Err(Error::Capacity);
        }
        slots.resize_with(capacity, || None);
        let scheduler = Box::pin(Self {
            _pin: PhantomPinned,
            host,
            owner,
            entered: Cell::new(false),
            running: Cell::new(false),
            dispatched: Cell::new(false),
            task_active: Cell::new(false),
            need_resched: AtomicBool::new(false),
            deferred_preemption: AtomicBool::new(false),
            exited_epoch: AtomicU64::new(0),
            shared,
            observed_wake_epoch: Cell::new(0),
            core: UnsafeCell::new(Core {
                slots,
                rq: eevdf::RunQueue::with_capacity(capacity),
                dispatcher: context::Context::default(),
                current: None,
                transfer: None,
            }),
        });
        scheduler.host.restore(mask);
        Ok(scheduler)
    }
    fn locked<R>(&self, f: impl FnOnce(&mut Core<'a, H::Mask>) -> R) -> R {
        let _mask = Mask(&self.host, Some(self.host.disable()));
        assert!(!self.entered.replace(true), "scheduler reentry");
        let _entry = Enter(&self.entered);
        // SAFETY: same-CPU IRQ mask and reentry exclusion, short exclusive access.
        f(unsafe { &mut *self.core.get() })
    }
    pub fn spawn(
        &self,
        stack: Box<dyn Stack + 'a>,
        tls: Box<dyn Tls + 'a>,
        task: Task<'a>,
    ) -> Result<JoinHandle, Error> {
        self.spawn_prepared(self.prepare_thread()?, stack, tls, task)
    }
    /// Assign an identity before constructing identity-bearing TLS. No Core
    /// borrow or IRQ mask survives this call or spans caller initialization.
    pub fn prepare_thread(&self) -> Result<PreparedThread, Error> {
        self.target().prepare_thread()
    }
    pub fn target(&self) -> SpawnTarget {
        SpawnTarget { owner: self.owner, cpu: self.shared.as_ref().map(|(_, cpu)| *cpu) }
    }
    /// Receive a uniquely owned Send package on its fixed home CPU. The same
    /// caller allocation/drop mask obligations as spawn_prepared apply.
    pub fn spawn_transfer(&self, package: TaskTransfer<'a>) -> Result<JoinHandle, Error> {
        self.spawn_prepared(package.prepared, package.stack, package.tls, package.task.into_local())
    }
    /// Publish owners with their previously assigned identity. Capacity is
    /// checked here; caller retains the existing setup/drop masking obligations.
    pub fn spawn_prepared(
        &self,
        prepared: PreparedThread,
        stack: Box<dyn Stack + 'a>,
        tls: Box<dyn Tls + 'a>,
        task: Task<'a>,
    ) -> Result<JoinHandle, Error> {
        if prepared.owner != self.owner {
            return Err(Error::UnknownThread);
        }
        let (bottom, top) = stack.bounds();
        if bottom == 0 || top.checked_sub(bottom).is_none_or(|n| n < 4096) || top & 15 != 0 {
            return Err(Error::InvalidStack);
        }
        // Capture only a borrow of these owners in locked. On capacity failure
        // they must drop after Core/Enter are released: stack disposal may read
        // current_id for admission. The caller's allocation mask still applies.
        let mut owners = Some((stack, tls, task));
        self.locked(|c| {
            let index = c
                .slots
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Capacity)?;
            let id = prepared.id;
            if let Some((domain, cpu)) = &self.shared { domain.register(id, *cpu)?; }
            let (stack, tls, task) = owners.take().unwrap();
            let context = unsafe {
                context::Context::initialize(
                    bottom,
                    top,
                    tls.thread_pointer(),
                    Self::entry,
                    self as *const Self as usize,
                )
            };
            let now = self.host.now_ns();
            let home_cpu = self.shared.as_ref().map_or(0, |(_, cpu)| *cpu);
            let entity = entity::SchedEntity::new(
                entity::Affinity::Pinned(home_cpu),
                home_cpu,
                now,
            );
            c.slots[index] = Some(Box::new(Slot {
                observation: None,
                dispatch_time: DispatchTime::default(),
                cpu_clock: None,
                entity,
                last_account_ns: now,
                yielded: false,
                id,
                state: State::Ready,
                context,
                task: Box::new(task),
                _stack: stack,
                stack_bounds: (bottom, top),
                _tls: tls,
                wake: WaitResult::Woken,
                shared_wait: false,
                preemption_tail: false,
                domain: self.shared.as_ref().map(|(domain, _)| Arc::clone(domain)),
            }));
            if c.rq.enqueue_and_check_preempt(index, entity, true, now) {
                self.need_resched.store(true, Ordering::Release);
            }
            Ok(JoinHandle { id, joined: false })
        })
    }
    /// Request a reschedule at the next safe preemption boundary.
    pub fn request_resched(&self) {
        self.need_resched.store(true, Ordering::Release);
    }
    /// Whether this scheduler is currently executing inside a task context.
    pub fn is_task_active(&self) -> bool {
        self.task_active.get()
    }
    /// Update the scheduling class and nice value of the currently running task.
    pub fn set_current_priority(&self, class: entity::SchedClass, nice: i8) {
        self.locked(|c| {
            let Some(i) = c.current else { return; };
            let now = self.host.now_ns();
            c.rq.update_curr_priority(class, nice);
            if let Some(updated) = c.rq.curr().copied() {
                c.slots[i].as_mut().unwrap().entity = updated;
            }
            if c.rq.any_queued_should_preempt(now) {
                self.need_resched.store(true, Ordering::Release);
            }
        });
    }
    /// Update the scheduling class and nice value of a thread hosted on this scheduler.
    pub fn set_thread_priority(&self, id: ThreadId, class: entity::SchedClass, nice: i8) -> bool {
        self.locked(|c| {
            let Some(i) = c.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.id == id)) else {
                return false;
            };
            let now = self.host.now_ns();
            if c.current == Some(i) {
                c.rq.update_curr_priority(class, nice);
                if let Some(updated) = c.rq.curr().copied() {
                    c.slots[i].as_mut().unwrap().entity = updated;
                }
                if c.rq.any_queued_should_preempt(now) {
                    self.need_resched.store(true, Ordering::Release);
                }
            } else if c.slots[i].as_ref().unwrap().state == State::Ready {
                if let Some(preempt) = c.rq.update_queued_priority(|&idx| idx == i, class, nice, now) {
                    if preempt {
                        self.need_resched.store(true, Ordering::Release);
                    }
                }
                c.slots[i].as_mut().unwrap().entity.set_class(class, nice);
            } else {
                c.slots[i].as_mut().unwrap().entity.set_class(class, nice);
            }
            true
        })
    }
    pub fn observe_current(&self, observer: &'a TaskObservation) {
        self.locked(|c| {
            let slot = c.slots[c.current.expect("observe outside task")].as_mut().unwrap();
            observer.publish(slot.state);
            slot.observation = Some(observer);
        });
    }
    pub fn current_cpu_clock(&self) -> Option<Arc<TaskCpuClock>> {
        self.locked(|c| {
            let slot = c.slots[c.current?].as_mut()?;
            let clock = slot.cpu_clock.get_or_insert_with(Default::default);
            clock.start(&slot.dispatch_time);
            Some(Arc::clone(clock))
        })
    }

    pub fn current_dispatch_ns(&self) -> Option<u64> {
        self.locked(|c| {
            let slot = c.slots[c.current?].as_ref()?;
            (slot.state == State::Running).then(|| slot.dispatch_time.total(self.host.now_ns()))
        })
    }
    pub fn current_id(&self) -> ThreadId {
        self.locked(|c| {
            c.current
                .map_or(self.owner, |i| c.slots[i].as_ref().unwrap().id)
        })
    }
    pub fn exited_epoch(&self) -> u64 {
        self.exited_epoch.load(Ordering::Acquire)
    }
    /// True only on the initial dispatcher before any task context was entered.
    /// Idle queries and task construction do not consume this startup state.
    pub fn is_initial_dispatcher(&self) -> bool {
        self.locked(|c| c.current.is_none() && !self.dispatched.get())
    }
    /// Single-home idle arbitration. Shared-domain schedulers require their own
    /// epoch/IPI protocol and are deliberately rejected. Includes every native
    /// waiter, rather than only the browser owner's next timer.
    pub fn idle_readiness(&self) -> Result<IdleReadiness, Error> {
        if self.shared.is_some() || self.running.get() { return Err(Error::Busy); }
        self.locked(|c| {
            if c.current.is_some() { return Err(Error::Busy); }
            let now = self.host.now_ns();
            let mut earliest = None;
            for slot in c.slots.iter().flatten() {
                match slot.state {
                    State::Ready | State::Running => return Ok(IdleReadiness::Runnable),
                    State::Waiting(_, Some(deadline)) => {
                        if deadline <= now { return Ok(IdleReadiness::Runnable); }
                        earliest = Some(earliest.map_or(deadline, |d: u64| d.min(deadline)));
                    }
                    _ => (),
                }
            }
            Ok(IdleReadiness::Quiescent { next_deadline: earliest })
        })
    }
    /// Snapshot of the currently executing task's retained, validated stack.
    /// Dispatcher contexts have no task stack. This grants no memory access or
    /// ownership; only the authenticated home CPU may call this Scheduler.
    pub fn current_task_stack(&self) -> Option<(ThreadId, usize, usize)> {
        self.locked(|c| c.current.map(|i| {
            let s = c.slots[i].as_ref().unwrap();
            (s.id, s.stack_bounds.0, s.stack_bounds.1)
        }))
    }
    /// Join is nonblocking; None means still live. Personality can park on its
    /// own completion token. Removes the zombie before dropping TLS/stack owners.
    pub fn try_join(&self, handle: &mut JoinHandle) -> Result<Option<Exit>, Error> {
        if handle.joined {
            return Err(Error::AlreadyJoined);
        }
        let slot = self.locked(|c| {
            let i = c
                .slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|s| s.id == handle.id))
                .ok_or(Error::UnknownThread)?;
            if matches!(c.slots[i].as_ref().unwrap().state, State::Exited(_)) {
                Ok(c.slots[i].take())
            } else {
                Ok(None)
            }
        })?;
        if let Some(slot) = slot {
            let State::Exited(exit) = slot.state else {
                unreachable!()
            };
            handle.joined = true;
            let _mask = Mask(&self.host, Some(self.host.disable()));
            drop(slot); // never on the departed stack, never under Core borrow
            Ok(Some(exit))
        } else {
            Ok(None)
        }
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        if let Some((domain, _)) = &self.shared {
            let _mask = Mask(&self.host, Some(self.host.disable()));
            domain.wake(token, all)
        } else {
            self.locked(|c| {
                let now = self.host.now_ns();
                let (count, preempt) = wake_slots(c, token.0, all, now);
                if preempt {
                    self.need_resched.store(true, Ordering::Release);
                }
                count
            })
        }
    }
    fn collect_shared_wakes(
        &self,
        domain: &wait::WaitDomain,
        cpu: usize,
        core: &mut Core<'a, H::Mask>,
        now: u64,
    ) -> (usize, bool) {
        // A wake publishes its outcome before advancing this home's epoch.
        // Snapshot before consuming results so a racing wake is seen on
        // the next dispatch. Deadlines expire independently of notifications.
        let epoch = domain.epoch(cpu);
        let notified = self.observed_wake_epoch.replace(epoch) != epoch;
        let mut woken = 0usize;
        let mut preempt = false;
        for (idx, slot) in core.slots.iter_mut().enumerate() {
            let Some(s) = slot.as_mut() else { continue; };
            if !s.shared_wait
                || !(notified || matches!(s.state, State::Waiting(_, Some(d)) if d <= now))
            {
                continue;
            }
            if let Some(outcome) = domain.result(s.id, now) {
                s.set_state(State::Ready);
                s.wake = outcome;
                s.shared_wait = false;
                woken += 1;
                if core.rq.enqueue_and_check_preempt(idx, s.entity, true, now) {
                    preempt = true;
                }
            }
        }
        (woken, preempt)
    }

    /// At most budget switches. Idle returns the earliest absolute deadline;
    /// caller services events/clock then calls run again. No busy idle loop.
    pub fn run(&self, budget: usize) -> Result<RunResult, Error> {
        if self.running.replace(true) {
            return Err(Error::Busy);
        }
        let _run = Enter(&self.running);
        for _ in 0..budget {
            let mask = self.host.disable();
            self.host.service_pending();
            let choice = self.locked(|c| {
                let now = self.host.now_ns();
                if let Some((domain, cpu)) = &self.shared {
                    let _ = self.collect_shared_wakes(domain, *cpu, c, now);
                }
                let _ = expire(c, now);
                let choice = c.rq.pick_next(now);
                if let Some((i, entity)) = choice {
                    self.need_resched.store(false, Ordering::Release);
                    c.current = Some(i);
                    let s = c.slots[i].as_mut().unwrap();
                    s.entity = entity;
                    s.dispatch_time.started_ns = now;
                    s.last_account_ns = now;
                    s.yielded = false;
                    if let Some(clock) = &s.cpu_clock { clock.start(&s.dispatch_time); }
                    s.set_state(State::Running);
                    Some((&mut c.dispatcher as *mut _, &s.context as *const _))
                } else {
                    None
                }
            });
            let Some((out, input)) = choice else {
                self.host.restore(mask);
                return Ok(RunResult::Idle {
                    next_deadline: self.locked(|c| {
                        c.slots
                            .iter()
                            .flatten()
                            .filter_map(|s| match s.state {
                                State::Waiting(_, d) => d,
                                _ => None,
                            })
                            .min()
                    }),
                });
            };
            self.dispatched.set(true);
            self.task_active.set(true);
            self.host.task_running(true);
            self.switch_away(out, input, mask);
            let returned_ns = self.host.now_ns();
            self.arrived();
            self.locked(|c| {
                let i = c.current.take().unwrap();
                let (is_exited, exited_id) = {
                    let s = c.slots[i].as_mut().unwrap();
                    s.dispatch_time.finish(returned_ns);
                    if let Some(clock) = &s.cpu_clock { clock.stop(s.dispatch_time.completed_ns); }
                    let delta = returned_ns.saturating_sub(s.last_account_ns);
                    s.last_account_ns = returned_ns;
                    if delta > 0 {
                        let _ = c.rq.account_curr(delta, returned_ns, 1024, 1024);
                    }
                    let voluntary_sleep = matches!(s.state, State::Waiting(_, _) | State::Exited(_));
                    let yielded = core::mem::replace(&mut s.yielded, false);
                    let state = s.state;
                    let id = s.id.0;
                    if let Some(mut entity) = c.rq.finish_curr(voluntary_sleep) {
                        if state == State::Ready {
                            if yielded {
                                c.rq.yield_entity(&mut entity);
                            }
                            s.entity = entity;
                            c.rq.enqueue(i, entity, false);
                        } else {
                            s.entity = entity;
                        }
                    } else if state == State::Ready {
                        c.rq.enqueue(i, s.entity, false);
                    }
                    (matches!(state, State::Exited(_)), id)
                };
                if is_exited {
                    self.exited_epoch.fetch_add(1, Ordering::Release);
                    let _ = wake_slots(c, exited_id, true, returned_ns);
                }
            });
        }
        Ok(RunResult::Budget)
    }
    /// Transfer the sole outer IRQ mask to the destination context and switch.
    fn switch_away(&self, out: *mut context::Context, input: *const context::Context, mask: H::Mask) {
        // SAFETY: caller holds the sole outer mask and validated out/input contexts
        // with no Core/Slot borrow live across the switch.
        unsafe {
            (*self.core.get()).transfer = Some(mask);
            context::switch(out, input);
        }
    }
    fn arrived(&self) {
        let token = unsafe { (*self.core.get()).transfer.take().expect("switch mask") };
        self.host.restore(token);
    }
    fn suspend(&self, state: State) {
        self.suspend_with_yield(state, false);
    }
    fn suspend_with_yield(&self, state: State, yielded: bool) {
        let mask = self.host.disable();
        let (out, input) = self.locked(|c| {
            let i = c.current.expect("thread-only operation");
            let s = c.slots[i].as_mut().unwrap();
            s.yielded = yielded;
            s.set_state(state);
            (&mut s.context as *mut _, &c.dispatcher as *const _)
        });
        // This transition already dispatches peers; it satisfies every
        // reschedule request retained before the switch, including exclusions.
        self.need_resched.store(false, Ordering::Release);
        self.take_deferred_preemption();
        self.leaving_task();
        self.switch_away(out, input, mask);
        self.arrived();
    }
    fn leaving_task(&self) {
        self.task_active.set(false);
        self.host.task_running(false);
    }
    /// Retain a reschedule rejected by a temporary native-operation exclusion.
    pub fn defer_preemption(&self) {
        // Exclusion callbacks cannot enter Host::disable while an owned native
        // operation is active. Recording a coalesced request needs no Core borrow.
        self.deferred_preemption.store(true,Ordering::Release);
    }
    /// Consume at an explicit safe operation exit, before a normal yield, or
    /// after the architecture tail has removed its recursive-entry exclusion.
    pub fn take_deferred_preemption(&self) -> bool {
        self.deferred_preemption.swap(false,Ordering::AcqRel)
    }
    /// Compute the next preemption timer deadline for the currently running task
    /// directly from the EEVDF runqueue's remaining slice and pending timed waiters.
    pub fn preemption_deadline(&self, now: u64) -> Option<u64> {
        self.preemption_deadline_with_solo(now, entity::SOLO_SLICE_NS)
    }
    /// Variant allowing callers/tests to specify the maximum solo-task timer bound.
    pub fn preemption_deadline_with_solo(&self, now: u64, solo_slice_ns: u64) -> Option<u64> {
        self.locked(|c| {
            let current = c.current?;
            let mut earliest_waiter: Option<u64> = None;
            let mut expired_waiter = false;
            for (idx, slot) in c.slots.iter().enumerate() {
                if idx == current {
                    continue;
                }
                let Some(slot) = slot.as_ref() else {
                    continue;
                };
                if let State::Waiting(_, Some(deadline)) = slot.state {
                    if deadline <= now {
                        expired_waiter = true;
                        break;
                    }
                    earliest_waiter = Some(earliest_waiter.map_or(deadline, |prev| prev.min(deadline)));
                }
            }
            if expired_waiter {
                return Some(now);
            }
            let slice_ns = c.rq.remaining_slice_ns(now, solo_slice_ns);
            let slice_deadline = now.checked_add(slice_ns)?;
            Some(earliest_waiter.map_or(slice_deadline, |d| d.min(slice_deadline)))
        })
    }
    /// Admit a reschedule tail on the interrupted task's own stack, after IRQ
    /// acknowledgement and full architectural register preservation. The tail
    /// calls this with raw local IRQs masked and no Host mask token outstanding.
    /// Dispatcher execution and an already suspended tail are never preempted.
    /// Gated on `need_resched`: spurious IRQs or wakes that do not outrank `curr`
    /// avoid a full switch to the dispatcher and only re-arm the timer if needed.
    /// A successful preparation must be paired with preempt_prepared/finish.
    pub fn prepare_preemption(&self) -> bool {
        let _mask = Mask(&self.host, Some(self.host.disable()));
        let (admit, should_rearm) = self.locked(|c| {
            if !self.task_active.get() { return (false, false); }
            let i = c.current.expect("active task");
            if !matches!(c.slots[i].as_ref().unwrap().state, State::Running) {
                return (false, false);
            }
            let now = self.host.now_ns();
            if let Some((domain, cpu)) = &self.shared {
                if domain.epoch(*cpu) != self.observed_wake_epoch.get() {
                    let (woken, wake_preempt) = self.collect_shared_wakes(domain, *cpu, c, now);
                    if wake_preempt || woken == 0 {
                        self.need_resched.store(true, Ordering::Release);
                    }
                }
            }
            if expire(c, now) {
                self.need_resched.store(true, Ordering::Release);
            }
            let delta = {
                let s = c.slots[i].as_mut().unwrap();
                let d = now.saturating_sub(s.last_account_ns);
                if d > 0 { s.last_account_ns = now; }
                d
            };
            if delta > 0 && c.rq.account_curr(delta, now, 1024, 1024) {
                self.need_resched.store(true, Ordering::Release);
            }
            if self.host.has_pending_external() {
                self.need_resched.store(true, Ordering::Release);
            }
            if self.deferred_preemption.load(Ordering::Acquire) {
                self.need_resched.store(true, Ordering::Release);
            }
            if !self.need_resched.load(Ordering::Acquire) {
                return (false, true);
            }
            let s = c.slots[i].as_mut().unwrap();
            if s.preemption_tail {
                self.need_resched.store(false, Ordering::Release);
                self.defer_preemption();
                return (false, false);
            }
            self.need_resched.store(false, Ordering::Release);
            self.take_deferred_preemption();
            s.preemption_tail = true;
            (true, false)
        });
        if should_rearm {
            self.host.rearm_timer();
        }
        admit
    }
    /// The architecture tail enables IRQs after preparation, then enters the
    /// ordinary scheduler transition. Its full saved state stays on this task's
    /// stack, never on a shared IRQ/IST stack. No IRQ or Host guard spans yield.
    pub fn preempt_prepared(&self) {
        assert!(self.locked(|c| self.task_active.get()
            && c.current.is_some_and(|i|c.slots[i].as_ref().unwrap().preemption_tail)),
            "unprepared preemption tail");
        self.suspend(State::Ready);
    }
    /// Called after the same tail resumes and masks raw IRQs, immediately before
    /// restoring the interrupted register/flags image. The flag belongs to the
    /// task, so another task remains preemptible while this one is suspended.
    /// True requests another prepare/suspend cycle on the same saved frame;
    /// the caller must keep raw IRQs masked between finish and retry.
    pub fn finish_preemption(&self) -> bool {
        self.locked(|c| {
            assert!(self.task_active.get(),"preemption return on dispatcher");
            let slot=c.slots[c.current.unwrap()].as_mut().unwrap();
            assert!(slot.preemption_tail,"unprepared preemption return");
            slot.preemption_tail=false;
        });
        if self.take_deferred_preemption() {
            self.need_resched.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }
    extern "C" fn entry(pointer: usize) -> ! {
        // C ABI is a hard no-unwind boundary. Foreign exceptions prohibited.
        let this = unsafe { &*(pointer as *const Self) };
        this.arrived();
        let start = this.locked(|c| c.slots[c.current.unwrap()].as_mut().unwrap().task.start());
        // No Core, Slot, Task or foreign-context reference spans this call.
        let result = match start {
            // Only the separately allocated closure is borrowed. Slot/Task/Core
            // are not borrowed; running tasks cannot be joined/reclaimed.
            Start::Closure(f) => unsafe { (&mut *f)(this) },
            Start::Foreign(entry, context) => unsafe { entry(context, this) },
        };
        this.suspend(State::Exited(result));
        unreachable!("exited thread resumed")
    }
}
impl<H: Host> Thread for Scheduler<'_, H> {
    fn scheduler_id(&self) -> ThreadId { self.owner }
    fn id(&self) -> ThreadId {
        self.current_id()
    }
    fn yield_now(&self) {
        self.suspend_with_yield(State::Ready, true);
    }
    fn join(&self, handle: &mut JoinHandle) -> Result<Exit, Error> {
        loop {
            if let Some(result) = self.try_join(handle)? {
                return Ok(result);
            }
            let mask = self.host.disable();
            let caller = core::panic::Location::caller();
            let parked = self.locked(|c| {
                let i = c.current.ok_or(Error::Busy)?;
                if c.slots[i].as_ref().unwrap().id == handle.id {
                    return Err(Error::Busy);
                }
                let target = c
                    .slots
                    .iter()
                    .flatten()
                    .find(|s| s.id == handle.id)
                    .ok_or(Error::UnknownThread)?;
                if matches!(target.state, State::Exited(_)) {
                    return Ok(None);
                }
                let s = c.slots[i].as_mut().unwrap();
                if let Some(observer) = s.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
                s.set_state(State::Waiting(handle.id.0, None));
                Ok(Some((&mut s.context as *mut _, &c.dispatcher as *const _)))
            });
            match parked {
                Err(error) => {
                    self.host.restore(mask);
                    return Err(error);
                }
                Ok(None) => self.host.restore(mask),
                Ok(Some((out, input))) => {
                    self.need_resched.store(false, Ordering::Release);
                    self.take_deferred_preemption();
                    self.leaving_task();
                    self.switch_away(out, input, mask);
                    self.arrived();
                }
            }
        }
    }
    fn wait(
        &self,
        token: &WaitToken,
        deadline: Option<u64>,
        unchanged: &mut dyn FnMut() -> bool,
    ) -> WaitResult {
        // Local mask spans publication/switch. Shared-domain wake arbitrates
        // compare/register under its mutex and may win before the local switch;
        // it never accesses this CPU's Slot/context. No lock spans the switch.
        let mask = self.host.disable();
        let caller = core::panic::Location::caller();
        let outcome = self.locked(|c| {
            let i = c.current.expect("wait outside thread");
            let s = c.slots[i].as_mut().unwrap();
            if let Some((domain, _)) = &self.shared {
                domain.park(s.id, token, deadline, self.host.now_ns(), unchanged)?;
                s.shared_wait = true;
            } else {
                if !unchanged() { return Err(WaitResult::Changed); }
                if deadline.is_some_and(|d| self.host.now_ns() >= d) { return Err(WaitResult::TimedOut); }
            }
            if let Some(observer) = s.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
            s.set_state(State::Waiting(token.0, deadline));
            Ok((&mut s.context as *mut _, &c.dispatcher as *const _))
        });
        match outcome {
            Err(result) => {
                self.host.restore(mask);
                result
            }
            Ok((out, input)) => {
                self.need_resched.store(false, Ordering::Release);
                self.take_deferred_preemption();
                self.leaving_task();
                self.switch_away(out, input, mask);
                self.arrived();
                self.locked(|c| c.slots[c.current.unwrap()].as_ref().unwrap().wake)
            }
        }
    }
    fn wake(&self, token: &WaitToken, all: bool) -> usize {
        Scheduler::wake(self, token, all)
    }
    unsafe fn exit(&self, result: Exit) -> ! {
        self.suspend(State::Exited(result));
        unreachable!("exited thread resumed")
    }
}
fn expire<M>(core: &mut Core<'_, M>, now: u64) -> bool {
    let mut preempt = false;
    for (idx, slot) in core.slots.iter_mut().enumerate() {
        let Some(s) = slot.as_mut() else { continue; };
        if !s.shared_wait && matches!(s.state, State::Waiting(_, Some(d)) if d <= now) {
            s.set_state(State::Ready);
            s.wake = WaitResult::TimedOut;
            if core.rq.enqueue_and_check_preempt(idx, s.entity, true, now) {
                preempt = true;
            }
        }
    }
    preempt
}
fn wake_slots<M>(core: &mut Core<'_, M>, token: NonZeroU64, all: bool, now: u64) -> (usize, bool) {
    let mut count = 0;
    let mut preempt = false;
    for (idx, slot) in core.slots.iter_mut().enumerate() {
        let Some(s) = slot.as_mut() else { continue; };
        if matches!(s.state, State::Waiting(t, _) if t == token) {
            s.set_state(State::Ready);
            s.wake = WaitResult::Woken;
            if core.rq.enqueue_and_check_preempt(idx, s.entity, true, now) {
                preempt = true;
            }
            count += 1;
            if !all {
                break;
            }
        }
    }
    (count, preempt)
}
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_policy;
