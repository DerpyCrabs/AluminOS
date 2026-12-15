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
mod queues;
pub use queues::MigrationStats;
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
    /// Disable local IRQs on the executing CPU and verify it matches this `Host`'s
    /// home CPU; returns `None` (after restoring the mask on the actual CPU) if a
    /// preemptive migration moved the caller away before IRQs were masked.
    fn try_disable(&self) -> Option<Self::Mask> {
        Some(self.disable())
    }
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
    /// Called on the destination CPU with local IRQs masked, outside Core/Slot
    /// borrows, immediately before dispatching a migratable task whose
    /// `last_cpu != current_cpu`. Used to join per-CPU TLB masks (e.g. Win64).
    fn migrated_in(&self, _tag: u32) {}
    /// Flush the executing CPU's local TLB when a task with a tracked VM CPU mask
    /// enters a CPU for the first time, purging any speculatively cached PTEs
    /// before executing after scoped present->present permission updates.
    fn flush_local_tlb(&self) {}
    /// Live frequency scaling factor in Q10 (`[256, 1024]`, 1024 = full ceiling).
    fn freq_scale_q10(&self) -> u16 { 1024 }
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
    MigClosure(*mut (dyn FnMut(&dyn Thread) -> Exit + Send + 'static)),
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
impl SendTask<'static> {
    fn start_mig<'b>(&mut self) -> Start<'b> {
        match &mut self.body {
            SendBody::Closure(f) => Start::MigClosure(&mut **f),
            SendBody::Foreign(f) => {
                let (entry, context) = f.prepare();
                Start::Foreign(entry, context)
            }
        }
    }
}
/// A single reservation at the task's lifecycle home, independent of where it runs.
pub struct TransferLease {
    cpu: usize,
    generation: u64,
    ticket: u64,
    finish: fn(usize, u64, u64),
}
impl TransferLease {
    pub fn new(cpu: usize, generation: u64, ticket: u64, finish: fn(usize, u64, u64)) -> Self {
        Self { cpu, generation, ticket, finish }
    }
}
impl Drop for TransferLease {
    fn drop(&mut self) {
        (self.finish)(self.cpu, self.generation, self.ticket);
    }
}
/// Entire pre-run ownership package; fixed target is checked by the receiver.
pub struct TaskTransfer<'a> {
    prepared: PreparedThread,
    stack: Box<dyn Stack + Send + 'a>,
    tls: Box<dyn Tls + Send + 'a>,
    task: SendTask<'a>,
    migratable: Option<(u64, u32)>,
    lease: Option<TransferLease>,
}
impl<'a> TaskTransfer<'a> {
    pub fn new(prepared: PreparedThread, stack: Box<dyn Stack + Send + 'a>, tls: Box<dyn Tls + Send + 'a>, task: SendTask<'a>) -> Self {
        Self { prepared, stack, tls, task, migratable: None, lease: None }
    }
    /// Mark this transfer package as eligible for Ready-only cross-CPU migration
    /// within `allowed` CPU mask, carrying `tag` for `Host::migrated_in`.
    pub fn with_migratable(mut self, allowed: u64, tag: u32) -> Self {
        self.migratable = Some((allowed, tag));
        self
    }
    pub fn migratable_spec(&self) -> Option<(u64, u32)> { self.migratable }
    pub fn id(&self) -> ThreadId { self.prepared.id() }
}
/// RAII guard preventing migration of the current task (including across parks).
pub struct MigrationGuard<'a>(&'a dyn Thread);
impl<'a> MigrationGuard<'a> {
    pub fn new(thread: &'a dyn Thread) -> Self {
        thread.migrate_disable_raw();
        Self(thread)
    }
}
impl Drop for MigrationGuard<'_> {
    fn drop(&mut self) {
        self.0.migrate_enable_raw();
    }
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
    /// Nestable migration-disable counter (prefer `MigrationGuard::new(thread)`).
    fn migrate_disable_raw(&self) {}
    /// Matching decrement for `migrate_disable_raw`.
    fn migrate_enable_raw(&self) {}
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
    vm_cpu_mask: Option<Arc<AtomicU64>>,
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
    // Drop last, after unregister, task, stack and TLS destruction.
    _lease: Option<TransferLease>,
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
enum SlotEntry<'a> {
    Local(Box<Slot<'a>>),
    /// Capacity reservation on `lifecycle_home` while a migratable task is live.
    Away { id: ThreadId },
    /// Returned zombie `MSlot` on its `lifecycle_home`, ready for `try_join`.
    Zombie(Box<queues::MSlot>),
}
impl<'a> SlotEntry<'a> {
    fn id(&self) -> ThreadId {
        match self {
            Self::Local(s) => s.id,
            Self::Away { id } => *id,
            Self::Zombie(m) => m.id,
        }
    }
    fn as_local(&self) -> Option<&Slot<'a>> {
        match self {
            Self::Local(s) => Some(s),
            _ => None,
        }
    }
    fn as_local_mut(&mut self) -> Option<&mut Slot<'a>> {
        match self {
            Self::Local(s) => Some(s),
            _ => None,
        }
    }
    fn is_exited(&self) -> bool {
        match self {
            Self::Local(s) => matches!(s.state, State::Exited(_)),
            Self::Zombie(m) => matches!(m.state, State::Exited(_)),
            Self::Away { .. } => false,
        }
    }
}
enum Current {
    Pinned(usize),
    Mig(Box<queues::MSlot>),
}
struct Core<'a, M> {
    slots: Vec<Option<SlotEntry<'a>>>,
    waiting_mig: Vec<Box<queues::MSlot>>,
    local_rq: eevdf::RunQueue<usize>,
    dispatcher: context::Context,
    current: Option<Current>,
    transfer: Option<M>,
}
impl<'a, M> Core<'a, M> {
    fn current_id(&self, owner: ThreadId) -> ThreadId {
        match &self.current {
            None => owner,
            Some(Current::Pinned(i)) => self.slots[*i].as_ref().unwrap().id(),
            Some(Current::Mig(m)) => m.id,
        }
    }
    fn current_is_running(&self) -> bool {
        match &self.current {
            Some(Current::Pinned(i)) => matches!(
                self.slots[*i].as_ref().and_then(SlotEntry::as_local).map(|s| s.state),
                Some(State::Running)
            ),
            Some(Current::Mig(m)) => matches!(m.state, State::Running),
            None => false,
        }
    }
    fn current_preemption_tail(&self) -> Option<bool> {
        match &self.current {
            Some(Current::Pinned(i)) => self.slots[*i].as_ref()?.as_local().map(|s| s.preemption_tail),
            Some(Current::Mig(m)) => Some(m.preemption_tail),
            None => None,
        }
    }
    fn set_current_preemption_tail(&mut self, value: bool) {
        match &mut self.current {
            Some(Current::Pinned(i)) => {
                self.slots[*i].as_mut().unwrap().as_local_mut().unwrap().preemption_tail = value;
            }
            Some(Current::Mig(m)) => m.preemption_tail = value,
            None => panic!("no active task"),
        }
    }
    fn current_wake(&self) -> WaitResult {
        match &self.current {
            Some(Current::Pinned(i)) => self.slots[*i].as_ref().unwrap().as_local().unwrap().wake,
            Some(Current::Mig(m)) => m.wake,
            None => panic!("wait outside task"),
        }
    }
    fn current_stack_bounds(&self) -> Option<(ThreadId, usize, usize)> {
        match &self.current {
            Some(Current::Pinned(i)) => {
                let s = self.slots[*i].as_ref()?.as_local()?;
                Some((s.id, s.stack_bounds.0, s.stack_bounds.1))
            }
            Some(Current::Mig(m)) => Some((m.id, m.stack_bounds.0, m.stack_bounds.1)),
            None => None,
        }
    }
    fn current_last_account_mut(&mut self) -> Option<&mut u64> {
        match &mut self.current {
            Some(Current::Pinned(i)) => {
                Some(&mut self.slots[*i].as_mut()?.as_local_mut()?.last_account_ns)
            }
            Some(Current::Mig(m)) => Some(&mut m.last_account_ns),
            None => None,
        }
    }
    fn current_entity_mut(&mut self) -> Option<&mut entity::SchedEntity> {
        match &mut self.current {
            Some(Current::Pinned(i)) => Some(&mut self.slots[*i].as_mut()?.as_local_mut()?.entity),
            Some(Current::Mig(m)) => Some(&mut m.entity),
            None => None,
        }
    }
    fn start_current(&mut self) -> Start<'a> {
        match &mut self.current {
            Some(Current::Pinned(i)) => self.slots[*i].as_mut().unwrap().as_local_mut().unwrap().task.start(),
            Some(Current::Mig(m)) => m.task.start_mig(),
            None => panic!("entry without active task"),
        }
    }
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
    queues: spin::Once<Arc<queues::SharedQueues>>,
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
            queues: spin::Once::new(),
            observed_wake_epoch: Cell::new(0),
            core: UnsafeCell::new(Core {
                slots,
                waiting_mig: Vec::new(),
                local_rq: eevdf::RunQueue::with_capacity(capacity),
                dispatcher: context::Context::default(),
                current: None,
                transfer: None,
            }),
        });
        scheduler.host.restore(mask);
        Ok(scheduler)
    }
    pub(crate) fn attach_queues(&self, queues: Arc<queues::SharedQueues>, cpu: usize) {
        self.queues.call_once(|| queues);
        self.locked(|c| {
            let now = self.host.now_ns();
            if let Some(q) = self.queues.get() {
                while let Some((idx, entity)) = c.local_rq.pick_next(now) {
                    let _ = c.local_rq.finish_curr(false);
                    q.with_rq(cpu, now, |rq| {
                        rq.enqueue(queues::RqItem::Pinned(idx, c.slots[idx].as_ref().unwrap().id()), entity, false);
                    });
                }
            }
        });
    }
    #[inline]
    fn active(&self) -> &Self {
        match self.queues.get() {
            Some(q) => {
                let ptr = q.current_scheduler_ptr().expect("authenticated scheduler");
                // SAFETY: SharedQueues stores only permanent pinned Schedulers for this H,
                // indexed by the authenticated current CPU.
                unsafe { &*(ptr as *const Self) }
            }
            None => self,
        }
    }
    /// Atomically resolve the active executing CPU's `Scheduler` and disable
    /// its local IRQs, retrying if preemptively migrated in the gap between
    /// reading the current CPU and masking interrupts.
    #[inline]
    fn active_disable(&self) -> (&Self, H::Mask) {
        loop {
            let this = self.active();
            if let Some(mask) = this.host.try_disable() {
                return (this, mask);
            }
        }
    }
    /// Guarded form of `active_disable` for short operations that do not
    /// transfer the mask across a context switch.
    #[inline]
    fn active_masked(&self) -> (&Self, Mask<'_, H>) {
        let (this, mask) = self.active_disable();
        (this, Mask(&this.host, Some(mask)))
    }
    /// Monotonic clock reading from the active scheduler's host.
    pub fn now_ns(&self) -> u64 {
        let (this, _mask) = self.active_masked();
        this.host.now_ns()
    }
    #[inline]
    fn home_cpu(&self) -> usize {
        self.shared.as_ref().map_or(0, |(_, cpu)| *cpu)
    }
    fn init_context(&self, bottom: usize, top: usize, tp: usize) -> context::Context {
        // SAFETY: validated exclusive stack bounds and TLS pointer; entry never unwinds.
        unsafe {
            context::Context::initialize(bottom, top, tp, Self::entry, self as *const Self as usize)
        }
    }
    fn locked<R>(&self, f: impl FnOnce(&mut Core<'a, H::Mask>) -> R) -> R {
        let _mask = Mask(&self.host, Some(self.host.disable()));
        assert!(!self.entered.replace(true), "scheduler reentry");
        let _entry = Enter(&self.entered);
        let _lvl = queues::lock_check::enter(queues::LockLevel::Core);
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
        self.spawn_local(package.prepared, package.lease, package.stack, package.tls, package.task.into_local())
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
        self.spawn_local(prepared, None, stack, tls, task)
    }
    fn spawn_local(
        &self,
        prepared: PreparedThread,
        lease: Option<TransferLease>,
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
        let mut owners = Some((stack, tls, task, lease));
        self.locked(|c| {
            let index = c
                .slots
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Capacity)?;
            let id = prepared.id;
            if let Some((domain, cpu)) = &self.shared { domain.register(id, *cpu)?; }
            let (stack, tls, task, lease) = owners.take().unwrap();
            let context = self.init_context(bottom, top, tls.thread_pointer());
            let now = self.host.now_ns();
            let home_cpu = self.home_cpu();
            let entity = entity::SchedEntity::new(
                entity::Affinity::Pinned(home_cpu),
                home_cpu,
                now,
            );
            c.slots[index] = Some(SlotEntry::Local(Box::new(Slot {
                observation: None,
                dispatch_time: DispatchTime::default(),
                cpu_clock: None,
                vm_cpu_mask: None,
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
                _lease: lease,
            })));
            let preempt = if let Some(q) = self.queues.get() {
                q.with_rq(home_cpu, now, |rq| {
                    rq.enqueue_and_check_preempt(queues::RqItem::Pinned(index, id), entity, true, now)
                })
            } else {
                c.local_rq.enqueue_and_check_preempt(index, entity, true, now)
            };
            if preempt {
                self.need_resched.store(true, Ordering::Release);
            }
            Ok(JoinHandle { id, joined: false })
        })
    }
    /// Pin the currently executing task to its current CPU until the guard drops.
    pub fn pin_current(&self) -> MigrationGuard<'_> {
        MigrationGuard::new(self)
    }
    /// Request a reschedule at the next safe preemption boundary.
    pub fn request_resched(&self) {
        self.need_resched.store(true, Ordering::Release);
    }
    /// Whether this scheduler is currently executing inside a task context.
    pub fn is_task_active(&self) -> bool {
        self.task_active.get()
    }
    /// Non-blocking idle work-steal: attempt to pull one Ready migratable task
    /// from a busy peer CPU onto this idle CPU without sending an IPI.
    pub fn try_steal_idle(&self) -> bool {
        let Some(q) = self.queues.get() else { return false; };
        let Some((_, cpu)) = &self.shared else { return false; };
        let _mask = Mask(&self.host, Some(self.host.disable()));
        q.try_steal_idle(*cpu, self.host.now_ns())
    }
    /// Drain returned migratable zombies onto their `lifecycle_home` slots and
    /// wake any local joiners.
    fn drain_zombies(&self) {
        let Some(q) = self.queues.get() else { return; };
        let Some((_, cpu)) = &self.shared else { return; };
        if !q.has_zombies(*cpu) {
            return;
        }
        let zombies = {
            let _mask = Mask(&self.host, Some(self.host.disable()));
            q.take_zombies(*cpu)
        };
        if zombies.is_empty() {
            return;
        }
        self.locked(|c| {
            let now = self.host.now_ns();
            for mslot in zombies {
                let id = mslot.id;
                let idx = c
                    .slots
                    .iter()
                    .position(|s| matches!(s, Some(SlotEntry::Away { id: away_id }) if *away_id == id))
                    .expect("away placeholder for returning zombie");
                c.slots[idx] = Some(SlotEntry::Zombie(mslot));
                self.exited_epoch.fetch_add(1, Ordering::Release);
                if self.wake_local_waiters(c, id.0, true, now).1 {
                    self.need_resched.store(true, Ordering::Release);
                }
            }
        });
    }
    /// Update the allowed CPU affinity mask of the currently running migratable task.
    /// Returns `true` if updated; immediately yields off the current CPU when excluded.
    pub fn set_current_allowed(&self, allowed: u64) -> bool {
        let (updated, should_yield) = {
            let (this, _mask) = self.active_masked();
            this.locked(|c| {
                let Some(q) = this.queues.get() else { return (false, false); };
                let online = u64::MAX >> (64 - q.cpu_count());
                let effective = allowed & online;
                if effective == 0 {
                    return (false, false);
                }
                let Some(Current::Mig(m)) = c.current.as_mut() else {
                    return (false, false);
                };
                let cpu = this.home_cpu();
                let excluded = (effective & (1u64 << cpu)) == 0;
                if excluded && !q.migration_enabled() {
                    return (false, false);
                }
                m.entity.allowed = effective;
                let can_migrate = m.entity.is_migratable();
                let now = this.host.now_ns();
                q.with_rq(cpu, now, |rq| {
                    if let Some(curr) = rq.curr_mut() {
                        curr.allowed = effective;
                    }
                });
                if excluded {
                    this.need_resched.store(true, Ordering::Release);
                }
                (true, excluded && can_migrate && this.task_active.get())
            })
        };
        if should_yield {
            self.suspend(State::Ready);
        }
        updated
    }
    /// Reset the currently running task's PELT utilization to `FORK_INITIAL_UTIL`
    /// so a recycled worker dispatching a new userland process/thread is never
    /// treated as a low-utilization LP-E background task.
    pub fn reset_current_fork_util(&self) {
        let (this, _mask) = self.active_masked();
        this.locked(|c| {
            if c.current.is_none() { return; }
            let now = this.host.now_ns();
            let util = pelt::PeltUtil::new_fork(entity::FORK_INITIAL_UTIL, now);
            if let Some(ent) = c.current_entity_mut() {
                ent.util = util;
            }
        });
    }
    /// Attach (or clear) a VM CPU residency bitmask on the currently running task.
    ///
    /// Whenever the scheduler dispatches or migrates this task onto any CPU `c`,
    /// it sets `1u64 << c` with `Ordering::SeqCst` before entering the task's
    /// context, providing an exact Dekker-ordered CPU mask for scoped TLB shootdowns.
    pub fn set_current_vm_cpu_mask(&self, mask: Option<Arc<AtomicU64>>) {
        let (this, _irq) = self.active_masked();
        let cpu = this.home_cpu();
        if let Some(ref m) = mask {
            if cpu < 64 {
                let bit = 1u64 << cpu;
                if (m.load(Ordering::Relaxed) & bit) == 0 {
                    m.fetch_or(bit, Ordering::SeqCst);
                }
            }
        }
        this.locked(|c| match c.current.as_mut() {
            Some(Current::Pinned(i)) => {
                if let Some(s) = c.slots[*i].as_mut().and_then(SlotEntry::as_local_mut) {
                    s.vm_cpu_mask = mask;
                }
            }
            Some(Current::Mig(m)) => {
                m.vm_cpu_mask = mask;
            }
            None => {}
        });
    }
    /// Update the scheduling class and nice value of the currently running task.
    pub fn set_current_priority(&self, class: entity::SchedClass, nice: i8) {
        let (this, _mask) = self.active_masked();
        this.locked(|c| {
            if c.current.is_none() { return; }
            let now = this.host.now_ns();
            let cpu = this.home_cpu();
            let (updated, preempt) = if let Some(q) = this.queues.get() {
                q.with_rq(cpu, now, |rq| {
                    rq.update_curr_priority(class, nice);
                    (rq.curr().copied(), rq.any_queued_should_preempt(now))
                })
            } else {
                c.local_rq.update_curr_priority(class, nice);
                (c.local_rq.curr().copied(), c.local_rq.any_queued_should_preempt(now))
            };
            if let (Some(updated), Some(ent)) = (updated, c.current_entity_mut()) {
                *ent = updated;
            }
            if preempt {
                this.need_resched.store(true, Ordering::Release);
            }
        });
    }
    /// Update the scheduling class and nice value of a thread hosted on this scheduler.
    pub fn set_thread_priority(&self, id: ThreadId, class: entity::SchedClass, nice: i8) -> bool {
        let (this, _mask) = self.active_masked();
        this.locked(|c| {
            let now = this.host.now_ns();
            let cpu = this.home_cpu();
            if c.current.as_ref().is_some_and(|cur| match cur {
                Current::Pinned(i) => c.slots[*i].as_ref().is_some_and(|s| s.id() == id),
                Current::Mig(m) => m.id == id,
            }) {
                let (updated, preempt) = if let Some(q) = this.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        rq.update_curr_priority(class, nice);
                        (rq.curr().copied(), rq.any_queued_should_preempt(now))
                    })
                } else {
                    c.local_rq.update_curr_priority(class, nice);
                    (c.local_rq.curr().copied(), c.local_rq.any_queued_should_preempt(now))
                };
                if let (Some(updated), Some(ent)) = (updated, c.current_entity_mut()) {
                    *ent = updated;
                }
                if preempt {
                    this.need_resched.store(true, Ordering::Release);
                }
                return true;
            }
            let Some(i) = c.slots.iter().position(|s| s.as_ref().is_some_and(|s| s.id() == id)) else {
                return false;
            };
            let Some(local) = c.slots[i].as_mut().and_then(SlotEntry::as_local_mut) else {
                return false;
            };
            if local.state == State::Ready {
                let preempt = if let Some(q) = this.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        rq.update_queued_priority(
                            |item| matches!(item, queues::RqItem::Pinned(idx, _) if *idx == i),
                            class,
                            nice,
                            now,
                        )
                    })
                } else {
                    c.local_rq.update_queued_priority(|&idx| idx == i, class, nice, now)
                };
                if preempt == Some(true) {
                    this.need_resched.store(true, Ordering::Release);
                }
            }
            local.entity.set_class(class, nice);
            true
        })
    }
    pub fn observe_current(&self, observer: &'a TaskObservation) {
        self.locked(|c| {
            match c.current.as_mut().expect("observe outside task") {
                Current::Pinned(i) => {
                    let slot = c.slots[*i].as_mut().unwrap().as_local_mut().unwrap();
                    observer.publish(slot.state);
                    slot.observation = Some(observer);
                }
                Current::Mig(_) => panic!("use observe_current_static for migratable tasks"),
            }
        });
    }
    pub fn observe_current_static(&self, observer: &'static TaskObservation) {
        let (this, _mask) = self.active_masked();
        this.locked(|c| {
            match c.current.as_mut().expect("observe outside task") {
                Current::Pinned(i) => {
                    let slot = c.slots[*i].as_mut().unwrap().as_local_mut().unwrap();
                    observer.publish(slot.state);
                    slot.observation = Some(observer);
                }
                Current::Mig(m) => {
                    observer.publish(m.state);
                    m.observation = Some(observer);
                }
            }
        });
    }
    pub fn current_cpu_clock(&self) -> Option<Arc<TaskCpuClock>> {
        let (this, _mask) = self.active_masked();
        this.locked(|c| match c.current.as_mut()? {
            Current::Pinned(i) => {
                let slot = c.slots[*i].as_mut()?.as_local_mut()?;
                let clock = slot.cpu_clock.get_or_insert_with(Default::default);
                clock.start(&slot.dispatch_time);
                Some(Arc::clone(clock))
            }
            Current::Mig(m) => {
                let clock = m.cpu_clock.get_or_insert_with(Default::default);
                clock.start(&m.dispatch_time);
                Some(Arc::clone(clock))
            }
        })
    }

    pub fn current_dispatch_ns(&self) -> Option<u64> {
        let (this, _mask) = self.active_masked();
        this.locked(|c| match c.current.as_ref()? {
            Current::Pinned(i) => {
                let slot = c.slots[*i].as_ref()?.as_local()?;
                (slot.state == State::Running).then(|| slot.dispatch_time.total(this.host.now_ns()))
            }
            Current::Mig(m) => {
                (m.state == State::Running).then(|| m.dispatch_time.total(this.host.now_ns()))
            }
        })
    }
    pub fn current_id(&self) -> ThreadId {
        let (this, _mask) = self.active_masked();
        this.locked(|c| c.current_id(this.owner))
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
            for entry in c.slots.iter().flatten() {
                if let Some(slot) = entry.as_local() {
                    match slot.state {
                        State::Ready | State::Running => return Ok(IdleReadiness::Runnable),
                        State::Waiting(_, Some(deadline)) => {
                            if deadline <= now { return Ok(IdleReadiness::Runnable); }
                            earliest = Some(earliest.map_or(deadline, |d: u64| d.min(deadline)));
                        }
                        _ => (),
                    }
                }
            }
            Ok(IdleReadiness::Quiescent { next_deadline: earliest })
        })
    }
    /// Snapshot of the currently executing task's retained, validated stack.
    /// Dispatcher contexts have no task stack. Safe for migratable tasks.
    pub fn current_task_stack(&self) -> Option<(ThreadId, usize, usize)> {
        let (this, _mask) = self.active_masked();
        this.locked(|c| c.current_stack_bounds())
    }
    /// True if remote CPUs have returned exited migratable zombies to this lifecycle home.
    pub fn has_pending_zombies(&self) -> bool {
        self.queues.get().is_some_and(|q| q.has_zombies(self.home_cpu()))
    }
    /// Non-mutating check whether thread `id` hosted on this lifecycle home has exited.
    pub fn is_exited(&self, id: ThreadId) -> bool {
        self.drain_zombies();
        self.locked(|c| {
            c.slots
                .iter()
                .flatten()
                .find(|s| s.id() == id)
                .is_some_and(SlotEntry::is_exited)
        })
    }
    /// Join is nonblocking; None means still live. Personality can park on its
    /// own completion token. Removes the zombie before dropping TLS/stack owners.
    pub fn try_join(&self, handle: &mut JoinHandle) -> Result<Option<Exit>, Error> {
        if handle.joined {
            return Err(Error::AlreadyJoined);
        }
        self.drain_zombies();
        let entry = self.locked(|c| {
            let i = c
                .slots
                .iter()
                .position(|s| s.as_ref().is_some_and(|s| s.id() == handle.id))
                .ok_or(Error::UnknownThread)?;
            if c.slots[i].as_ref().unwrap().is_exited() {
                Ok(c.slots[i].take())
            } else {
                Ok(None)
            }
        })?;
        if let Some(entry) = entry {
            let exit = match &entry {
                SlotEntry::Local(slot) => match slot.state {
                    State::Exited(exit) => exit,
                    _ => unreachable!(),
                },
                SlotEntry::Zombie(mslot) => match mslot.state {
                    State::Exited(exit) => exit,
                    _ => unreachable!(),
                },
                SlotEntry::Away { .. } => unreachable!(),
            };
            handle.joined = true;
            let _mask = Mask(&self.host, Some(self.host.disable()));
            drop(entry); // never on the departed stack, never under Core borrow
            Ok(Some(exit))
        } else {
            Ok(None)
        }
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        let (this, _mask) = self.active_masked();
        if let Some((domain, _)) = &this.shared {
            domain.wake(token, all)
        } else {
            this.locked(|c| {
                let now = this.host.now_ns();
                let (count, preempt) = this.wake_local_waiters(c, token.0, all, now);
                if preempt {
                    this.need_resched.store(true, Ordering::Release);
                }
                count
            })
        }
    }
    /// Wake one pooled worker thread and reset its PELT utilization to
    /// `FORK_INITIAL_UTIL` before hybrid placement so newly dispatched work
    /// lands directly on P/E cores rather than decayed-util LP-E cores.
    pub fn wake_fork(&self, token: &WaitToken) -> usize {
        let (this, _mask) = self.active_masked();
        if let Some((domain, _)) = &this.shared {
            domain.wake_fork(token)
        } else {
            this.locked(|c| {
                let now = this.host.now_ns();
                let (count, preempt) = this.wake_local_waiters(c, token.0, false, now);
                if preempt {
                    this.need_resched.store(true, Ordering::Release);
                }
                count
            })
        }
    }
    fn wake_local_waiters(
        &self,
        core: &mut Core<'a, H::Mask>,
        token: NonZeroU64,
        all: bool,
        now: u64,
    ) -> (usize, bool) {
        let mut count = 0usize;
        let mut preempt = false;
        let cpu = self.home_cpu();
        for (idx, entry) in core.slots.iter_mut().enumerate() {
            let Some(SlotEntry::Local(s)) = entry.as_mut() else { continue; };
            if matches!(s.state, State::Waiting(t, _) if t == token) {
                s.set_state(State::Ready);
                s.wake = WaitResult::Woken;
                let ent = s.entity;
                if let Some(q) = self.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        if rq.enqueue_and_check_preempt(queues::RqItem::Pinned(idx, s.id), ent, true, now) {
                            preempt = true;
                        }
                    });
                } else if core.local_rq.enqueue_and_check_preempt(idx, ent, true, now) {
                    preempt = true;
                }
                count += 1;
                if !all {
                    break;
                }
            }
        }
        if all || count == 0 {
            let mut i = 0;
            while i < core.waiting_mig.len() {
                if !core.waiting_mig[i].shared_wait
                    && matches!(core.waiting_mig[i].state, State::Waiting(t, _) if t == token)
                {
                    let mut m = core.waiting_mig.swap_remove(i);
                    m.set_state(State::Ready);
                    m.wake = WaitResult::Woken;
                    let ent = m.entity;
                    if let Some(q) = self.queues.get() {
                        q.with_rq(cpu, now, |rq| {
                            if rq.enqueue_and_check_preempt(queues::RqItem::Mig(m), ent, true, now) {
                                preempt = true;
                            }
                        });
                    }
                    count += 1;
                    if !all {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        }
        (count, preempt)
    }
    fn expire_local_waiters(&self, core: &mut Core<'a, H::Mask>, now: u64) -> bool {
        let mut preempt = false;
        let cpu = self.home_cpu();
        for (idx, entry) in core.slots.iter_mut().enumerate() {
            let Some(SlotEntry::Local(s)) = entry.as_mut() else { continue; };
            if !s.shared_wait && matches!(s.state, State::Waiting(_, Some(d)) if d <= now) {
                s.set_state(State::Ready);
                s.wake = WaitResult::TimedOut;
                let ent = s.entity;
                if let Some(q) = self.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        if rq.enqueue_and_check_preempt(queues::RqItem::Pinned(idx, s.id), ent, true, now) {
                            preempt = true;
                        }
                    });
                } else if core.local_rq.enqueue_and_check_preempt(idx, ent, true, now) {
                    preempt = true;
                }
            }
        }
        let mut i = 0;
        while i < core.waiting_mig.len() {
            if !core.waiting_mig[i].shared_wait
                && matches!(core.waiting_mig[i].state, State::Waiting(_, Some(d)) if d <= now)
            {
                let mut m = core.waiting_mig.swap_remove(i);
                m.set_state(State::Ready);
                m.wake = WaitResult::TimedOut;
                let ent = m.entity;
                if let Some(q) = self.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        if rq.enqueue_and_check_preempt(queues::RqItem::Mig(m), ent, true, now) {
                            preempt = true;
                        }
                    });
                }
            } else {
                i += 1;
            }
        }
        preempt
    }
    fn collect_shared_wakes(
        &self,
        domain: &wait::WaitDomain,
        cpu: usize,
        core: &mut Core<'a, H::Mask>,
        now: u64,
        expire_deadlines: bool,
    ) -> (usize, bool) {
        // A wake publishes its outcome before advancing this home's epoch.
        // Snapshot before consuming results so a racing wake is seen on
        // the next dispatch. Deadlines expire independently of notifications.
        // Lock hierarchy: `domain.result`/`take_woken` releases WaitDomain (L3)
        // before `q.with_rq` acquires RunQueue (L2), with zero heap allocation.
        let epoch = domain.epoch(cpu);
        let notified = self.observed_wake_epoch.replace(epoch) != epoch;
        let mut woken = 0usize;
        let mut preempt = false;
        for (idx, entry) in core.slots.iter_mut().enumerate() {
            let Some(SlotEntry::Local(s)) = entry.as_mut() else { continue; };
            if !s.shared_wait {
                continue;
            }
            let expired = matches!(s.state, State::Waiting(_, Some(d)) if d <= now);
            if !notified && !expired {
                continue;
            }
            if expired && !expire_deadlines {
                // Defer BTreeMap/Vec detachment to dispatcher `run()` so async
                // preemption tails stay strictly allocation/deallocation-free.
                preempt = true;
                continue;
            }
            let outcome = if expire_deadlines {
                domain.result(s.id, cpu, now)
            } else {
                domain.take_woken(s.id, cpu)
            };
            if let Some(outcome) = outcome {
                s.set_state(State::Ready);
                s.wake = outcome;
                s.shared_wait = false;
                let ent = s.entity;
                if let Some(q) = self.queues.get() {
                    q.with_rq(cpu, now, |rq| {
                        if rq.enqueue_and_check_preempt(queues::RqItem::Pinned(idx, s.id), ent, true, now) {
                            preempt = true;
                        }
                    });
                } else if core.local_rq.enqueue_and_check_preempt(idx, ent, true, now) {
                    preempt = true;
                }
                woken += 1;
            }
        }
        let mut i = 0;
        while i < core.waiting_mig.len() {
            if !core.waiting_mig[i].shared_wait {
                i += 1;
                continue;
            }
            let expired = matches!(core.waiting_mig[i].state, State::Waiting(_, Some(d)) if d <= now);
            if !notified && !expired {
                i += 1;
                continue;
            }
            if expired && !expire_deadlines {
                preempt = true;
                i += 1;
                continue;
            }
            let id = core.waiting_mig[i].id;
            let res = if expire_deadlines {
                domain.result_with_hint(id, cpu, now)
            } else {
                domain.take_woken_with_hint(id, cpu)
            };
            if let Some((outcome, fork_reset)) = res {
                let mut m = core.waiting_mig.swap_remove(i);
                m.set_state(State::Ready);
                m.wake = outcome;
                m.shared_wait = false;
                if fork_reset {
                    m.entity.util = pelt::PeltUtil::new_fork(entity::FORK_INITIAL_UTIL, now);
                }
                if let Some(q) = self.queues.get() {
                    q.apply_foreground_boost(&mut m.entity, now);
                    let dst = if m.entity.is_migratable() {
                        q.select_target_cpu(&m.entity, cpu, now)
                    } else {
                        cpu
                    };
                    if dst != cpu {
                        let _ = q.enqueue_mig_on(dst, m, now, Some(cpu));
                    } else {
                        let ent = m.entity;
                        let allowed = ent.allowed;
                        let migratable = ent.is_migratable();
                        let overloaded = q.with_rq(cpu, now, |rq| {
                            if rq.enqueue_and_check_preempt(queues::RqItem::Mig(m), ent, true, now) {
                                preempt = true;
                            }
                            rq.curr().is_some() && rq.nr_queued_migratable() >= 1
                        });
                        if overloaded && migratable {
                            q.kick_idle_peer(cpu, allowed);
                        }
                    }
                }
                woken += 1;
                continue;
            }
            i += 1;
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
        let cpu = self.home_cpu();
        for _ in 0..budget {
            if let Some(q) = self.queues.get() {
                q.clear_kick(cpu);
            }
            self.drain_zombies();
            let mask = self.host.disable();
            self.host.service_pending();
            let choice = self.locked(|c| {
                let now = self.host.now_ns();
                if let Some((domain, c_cpu)) = &self.shared {
                    let _ = self.collect_shared_wakes(domain, *c_cpu, c, now, true);
                }
                let _ = self.expire_local_waiters(c, now);
                let picked = if let Some(q) = self.queues.get() {
                    q.with_rq(cpu, now, |rq| rq.pick_next(now))
                } else {
                    c.local_rq.pick_next(now).map(|(i, e)| (queues::RqItem::Pinned(i, c.slots[i].as_ref().unwrap().id()), e))
                };
                match picked {
                    Some((queues::RqItem::Pinned(i, _), entity)) => {
                        self.need_resched.store(false, Ordering::Release);
                        c.current = Some(Current::Pinned(i));
                        let s = c.slots[i].as_mut().unwrap().as_local_mut().unwrap();
                        s.entity = entity;
                        s.dispatch_time.started_ns = now;
                        s.last_account_ns = now;
                        s.yielded = false;
                        if let Some(clock) = &s.cpu_clock { clock.start(&s.dispatch_time); }
                        let mut need_tlb_flush = false;
                        if let Some(mask) = &s.vm_cpu_mask {
                            if cpu < 64 {
                                let bit = 1u64 << cpu;
                                if (mask.load(Ordering::Relaxed) & bit) == 0 {
                                    mask.fetch_or(bit, Ordering::SeqCst);
                                    need_tlb_flush = true;
                                }
                            }
                        }
                        s.set_state(State::Running);
                        Some((&mut c.dispatcher as *mut _, &s.context as *const _, None, need_tlb_flush))
                    }
                    Some((queues::RqItem::Mig(mut m), mut entity)) => {
                        self.need_resched.store(false, Ordering::Release);
                        let prev_cpu = entity.last_cpu;
                        let migrated_tag = if usize::from(prev_cpu) != cpu {
                            entity.last_cpu = cpu as u8;
                            if prev_cpu != u8::MAX {
                                if let Some(q) = self.queues.get() {
                                    q.record_migration();
                                }
                            }
                            Some(m.tag)
                        } else {
                            None
                        };
                        m.entity = entity;
                        m.dispatch_time.started_ns = now;
                        m.last_account_ns = now;
                        m.yielded = false;
                        if let Some(clock) = &m.cpu_clock { clock.start(&m.dispatch_time); }
                        let mut need_tlb_flush = false;
                        if let Some(mask) = &m.vm_cpu_mask {
                            if cpu < 64 {
                                let bit = 1u64 << cpu;
                                if (mask.load(Ordering::Relaxed) & bit) == 0 {
                                    mask.fetch_or(bit, Ordering::SeqCst);
                                    need_tlb_flush = true;
                                }
                            }
                        }
                        m.set_state(State::Running);
                        let ctx_ptr = &m.context as *const _;
                        let disp_ptr = &mut c.dispatcher as *mut _;
                        c.current = Some(Current::Mig(m));
                        // Mirror updated `last_cpu` into `rq.curr` so post-switch preserves it.
                        if migrated_tag.is_some() {
                            if let Some(q) = self.queues.get() {
                                q.with_rq(cpu, now, |rq| {
                                    if let Some(curr) = rq.curr_mut() {
                                        curr.last_cpu = cpu as u8;
                                    }
                                });
                            }
                        }
                        Some((disp_ptr, ctx_ptr, migrated_tag, need_tlb_flush))
                    }
                    None => None,
                }
            });
            let Some((out, input, migrated_tag, need_tlb_flush)) = choice else {
                self.host.restore(mask);
                return Ok(RunResult::Idle {
                    next_deadline: self.locked(|c| {
                        let local_min = c
                            .slots
                            .iter()
                            .flatten()
                            .filter_map(SlotEntry::as_local)
                            .filter_map(|s| match s.state {
                                State::Waiting(_, d) => d,
                                _ => None,
                            })
                            .min();
                        let mig_min = c
                            .waiting_mig
                            .iter()
                            .filter_map(|m| match m.state {
                                State::Waiting(_, d) => d,
                                _ => None,
                            })
                            .min();
                        match (local_min, mig_min) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        }
                    }),
                });
            };
            if let Some(tag) = migrated_tag {
                self.host.migrated_in(tag);
            }
            if need_tlb_flush {
                self.host.flush_local_tlb();
            }
            self.dispatched.set(true);
            self.task_active.set(true);
            self.host.task_running(true);
            let _ = self.switch_away(out, input, mask);
            let returned_ns = self.host.now_ns();
            self.arrived();
            enum PostSwitch {
                Zombie(usize, Box<queues::MSlot>),
                Migrate(usize, Box<queues::MSlot>),
                KickIdle(u64),
            }
            let post_switch: Option<PostSwitch> = self.locked(|c| {
                let current = c.current.take().unwrap();
                let freq_q10 = self.host.freq_scale_q10();
                match current {
                    Current::Pinned(i) => {
                        let (state, yielded, id, delta) = {
                            let s = c.slots[i].as_mut().unwrap().as_local_mut().unwrap();
                            s.dispatch_time.finish(returned_ns);
                            if let Some(clock) = &s.cpu_clock { clock.stop(s.dispatch_time.completed_ns); }
                            let d = returned_ns.saturating_sub(s.last_account_ns);
                            s.last_account_ns = returned_ns;
                            (s.state, core::mem::replace(&mut s.yielded, false), s.id, d)
                        };
                        let voluntary_sleep = matches!(state, State::Waiting(_, _) | State::Exited(_));
                        let updated_entity = if let Some(q) = self.queues.get() {
                            let cap = q.cpu_capacity(cpu);
                            q.with_rq(cpu, returned_ns, |rq| {
                                let ent = rq.finish_dispatch(delta, returned_ns, cap, freq_q10, voluntary_sleep).map(|mut e| {
                                    if state == State::Ready && yielded {
                                        rq.yield_entity(&mut e, returned_ns);
                                    }
                                    e
                                });
                                if state == State::Ready {
                                    let e = ent.unwrap_or_else(|| c.slots[i].as_ref().unwrap().as_local().unwrap().entity);
                                    rq.enqueue(queues::RqItem::Pinned(i, id), e, false);
                                    Some(e)
                                } else {
                                    ent
                                }
                            })
                        } else {
                            if delta > 0 {
                                let _ = c.local_rq.account_curr(delta, returned_ns, 1024, freq_q10);
                            }
                            let ent = c.local_rq.finish_curr(voluntary_sleep).map(|mut e| {
                                if state == State::Ready && yielded {
                                    c.local_rq.yield_entity(&mut e, returned_ns);
                                }
                                e
                            });
                            if state == State::Ready {
                                let e = ent.unwrap_or_else(|| c.slots[i].as_ref().unwrap().as_local().unwrap().entity);
                                c.local_rq.enqueue(i, e, false);
                                Some(e)
                            } else {
                                ent
                            }
                        };
                        if let Some(ent) = updated_entity {
                            c.slots[i].as_mut().unwrap().as_local_mut().unwrap().entity = ent;
                        }
                        if matches!(state, State::Exited(_)) {
                            self.exited_epoch.fetch_add(1, Ordering::Release);
                            let _ = self.wake_local_waiters(c, id.0, true, returned_ns);
                        }
                        None
                    }
                    Current::Mig(mut m) => {
                        m.dispatch_time.finish(returned_ns);
                        if let Some(clock) = &m.cpu_clock { clock.stop(m.dispatch_time.completed_ns); }
                        let delta = returned_ns.saturating_sub(m.last_account_ns);
                        m.last_account_ns = returned_ns;
                        let state = m.state;
                        let yielded = core::mem::replace(&mut m.yielded, false);
                        let voluntary_sleep = matches!(state, State::Waiting(_, _) | State::Exited(_));
                        let q = self.queues.get().expect("migratable task requires SharedQueues");
                        let cap = q.cpu_capacity(cpu);
                        q.with_rq(cpu, returned_ns, |rq| {
                            if let Some(mut ent) = rq.finish_dispatch(delta, returned_ns, cap, freq_q10, voluntary_sleep) {
                                if state == State::Ready && yielded {
                                    rq.yield_entity(&mut ent, returned_ns);
                                }
                                m.entity = ent;
                            }
                        });
                        match state {
                            State::Ready => {
                                q.apply_foreground_boost(&mut m.entity, returned_ns);
                                // Cooperative misfit up-migration or affinity-mask enforcement:
                                // hand `m` directly to a higher-capacity requester or allowed CPU
                                // outside `cpu`'s RQ lock (never holding two RQ locks at once).
                                let migrate_dst = if m.entity.is_migratable() {
                                    if (m.entity.allowed & (1u64 << cpu)) == 0 {
                                        Some(q.select_target_cpu(&m.entity, cpu, returned_ns))
                                    } else if (m.entity.flags & entity::flags::MISFIT) != 0 {
                                        let pull_mask = q.take_pull_req(cpu);
                                        if pull_mask != 0 {
                                            q.pick_pull_target(pull_mask, m.entity.allowed, cpu)
                                        } else {
                                            None
                                        }
                                        .or_else(|| q.find_idle_faster_cpu(cpu, m.entity.allowed))
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                if let Some(dst) = migrate_dst.filter(|&d| d != cpu) {
                                    Some(PostSwitch::Migrate(dst, m))
                                } else {
                                    let ent = m.entity;
                                    let allowed = ent.allowed;
                                    let migratable = ent.is_migratable();
                                    let has_peers = q.with_rq(cpu, returned_ns, |rq| {
                                        rq.enqueue(queues::RqItem::Mig(m), ent, false);
                                        rq.len() >= 2
                                    });
                                    if has_peers && migratable {
                                        Some(PostSwitch::KickIdle(allowed))
                                    } else {
                                        None
                                    }
                                }
                            }
                            State::Waiting(_, _) => {
                                c.waiting_mig.push(m);
                                None
                            }
                            State::Exited(_) => {
                                if m.lifecycle_home == cpu {
                                    let id = m.id;
                                    let idx = c
                                        .slots
                                        .iter()
                                        .position(|s| matches!(s, Some(SlotEntry::Away { id: away_id }) if *away_id == id))
                                        .expect("away placeholder on lifecycle home");
                                    c.slots[idx] = Some(SlotEntry::Zombie(m));
                                    self.exited_epoch.fetch_add(1, Ordering::Release);
                                    let _ = self.wake_local_waiters(c, id.0, true, returned_ns);
                                    None
                                } else {
                                    Some(PostSwitch::Zombie(m.lifecycle_home, m))
                                }
                            }
                            State::Running => unreachable!("running task returned to dispatcher"),
                        }
                    }
                }
            });
            if let Some(action) = post_switch {
                if let Some(q) = self.queues.get() {
                    let _mask = Mask(&self.host, Some(self.host.disable()));
                    match action {
                        PostSwitch::Zombie(home, mslot) => q.push_zombie(home, mslot),
                        PostSwitch::Migrate(dst, mslot) => {
                            let _ = q.enqueue_mig_on(dst, mslot, returned_ns, Some(cpu));
                        }
                        PostSwitch::KickIdle(allowed) => q.kick_idle_peer(cpu, allowed),
                    }
                }
            }
        }
        Ok(RunResult::Budget)
    }
    /// Transfer the sole outer IRQ mask to the destination context, switch,
    /// and re-resolve the authenticated executing CPU's `Scheduler` on return
    /// (since a migratable task may resume on a different CPU).
    fn switch_away(&self, out: *mut context::Context, input: *const context::Context, mask: H::Mask) -> &Self {
        // Capture the SharedQueues pointer on this task's stack BEFORE switching;
        // after switch returns we may be on another CPU and must never read `self`.
        let queues = self.queues.get().map(Arc::as_ptr);
        // SAFETY: caller holds the sole outer mask and validated out/input contexts
        // with no Core/Slot borrow live across the switch. SharedQueues lives as
        // long as every installed permanent Scheduler.
        unsafe {
            (*self.core.get()).transfer = Some(mask);
            context::switch(out, input);
            match queues {
                Some(q) => {
                    let ptr = (*q).current_scheduler_ptr().expect("migrated scheduler");
                    &*(ptr as *const Self)
                }
                None => self,
            }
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
        let (this, mask) = self.active_disable();
        let (out, input) = this.locked(|c| {
            let disp = &c.dispatcher as *const _;
            match c.current.as_mut().expect("thread-only operation") {
                Current::Pinned(i) => {
                    let s = c.slots[*i].as_mut().unwrap().as_local_mut().unwrap();
                    s.yielded = yielded;
                    s.set_state(state);
                    (&mut s.context as *mut _, disp)
                }
                Current::Mig(m) => {
                    m.yielded = yielded;
                    m.set_state(state);
                    (&mut m.context as *mut _, disp)
                }
            }
        });
        // This transition already dispatches peers; it satisfies every
        // reschedule request retained before the switch, including exclusions.
        this.need_resched.store(false, Ordering::Release);
        this.take_deferred_preemption();
        this.leaving_task();
        let resumed = this.switch_away(out, input, mask);
        resumed.arrived();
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
            let current = c.current.as_ref()?;
            let current_pinned = match current {
                Current::Pinned(idx) => Some(*idx),
                Current::Mig(_) => None,
            };
            let mut earliest_waiter: Option<u64> = None;
            let mut expired_waiter = false;
            for (idx, entry) in c.slots.iter().enumerate() {
                if current_pinned == Some(idx) {
                    continue;
                }
                let Some(slot) = entry.as_ref().and_then(SlotEntry::as_local) else {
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
            if !expired_waiter {
                for m in &c.waiting_mig {
                    if let State::Waiting(_, Some(deadline)) = m.state {
                        if deadline <= now {
                            expired_waiter = true;
                            break;
                        }
                        earliest_waiter = Some(earliest_waiter.map_or(deadline, |prev| prev.min(deadline)));
                    }
                }
            }
            if expired_waiter {
                return Some(now);
            }
            let cpu = self.home_cpu();
            let slice_ns = if let Some(q) = self.queues.get() {
                let cap = q.cpu_capacity(cpu);
                let max_cap = q.max_capacity();
                let mut s = q.with_rq(cpu, now, |rq| rq.remaining_slice_ns(now, solo_slice_ns));
                // On lower-capacity hybrid cores (LP-E / E), cap timer at 1 ms ONLY
                // when a faster core is actually idle or requested a pull; when all
                // faster cores are busy (full-chip MC), run full solo quantum to
                // avoid unnecessary 1 kHz timer storms.
                if cap < max_cap {
                    if let Current::Mig(m) = current {
                        if m.entity.is_migratable()
                            && (q.has_pull_req(cpu)
                                || q.find_idle_faster_cpu(cpu, m.entity.allowed).is_some())
                        {
                            s = s.min(1_000_000);
                        }
                    }
                }
                s
            } else {
                c.local_rq.remaining_slice_ns(now, solo_slice_ns)
            };
            match (now.checked_add(slice_ns), earliest_waiter) {
                (Some(slice_deadline), Some(waiter)) => Some(waiter.min(slice_deadline)),
                (Some(slice_deadline), None) => Some(slice_deadline),
                (None, Some(waiter)) => Some(waiter),
                (None, None) => None,
            }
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
        let cpu = self.home_cpu();
        let (admit, should_rearm) = self.locked(|c| {
            if !self.task_active.get() { return (false, false); }
            if !c.current_is_running() {
                return (false, false);
            }
            let now = self.host.now_ns();
            if let Some(q) = self.queues.get() {
                if q.has_zombies(cpu) {
                    self.need_resched.store(true, Ordering::Release);
                }
            }
            if let Some((domain, c_cpu)) = &self.shared {
                let notified = domain.epoch(*c_cpu) != self.observed_wake_epoch.get();
                let (woken, wake_preempt) = self.collect_shared_wakes(domain, *c_cpu, c, now, false);
                if wake_preempt || (notified && woken == 0) {
                    self.need_resched.store(true, Ordering::Release);
                }
            }
            if self.expire_local_waiters(c, now) {
                self.need_resched.store(true, Ordering::Release);
            }
            let delta = {
                let last = c.current_last_account_mut().expect("active task");
                let d = now.saturating_sub(*last);
                if d > 0 { *last = now; }
                d
            };
            if delta > 0 {
                let freq_q10 = self.host.freq_scale_q10();
                let (ticked, misfit_pull) = if let Some(q) = self.queues.get() {
                    let cap = q.cpu_capacity(cpu);
                    let has_pull = q.has_pull_req(cpu);
                    let (ticked, misfit_allowed) = q.with_rq(cpu, now, |rq| {
                        let ticked = rq.account_curr(delta, now, cap, freq_q10);
                        let misfit_allowed = rq.curr().and_then(|e| {
                            (e.is_migratable() && (e.flags & entity::flags::MISFIT) != 0)
                                .then_some(e.allowed)
                        });
                        (ticked, misfit_allowed)
                    });
                    let pull = misfit_allowed.is_some_and(|allowed| {
                        has_pull || q.find_idle_faster_cpu(cpu, allowed).is_some()
                    });
                    (ticked, pull)
                } else {
                    (c.local_rq.account_curr(delta, now, 1024, freq_q10), false)
                };
                if ticked || misfit_pull {
                    self.need_resched.store(true, Ordering::Release);
                }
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
            if c.current_preemption_tail() == Some(true) {
                self.need_resched.store(false, Ordering::Release);
                self.defer_preemption();
                return (false, false);
            }
            self.need_resched.store(false, Ordering::Release);
            self.take_deferred_preemption();
            c.set_current_preemption_tail(true);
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
            && c.current_preemption_tail() == Some(true)),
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
            assert_eq!(c.current_preemption_tail(), Some(true),"unprepared preemption return");
            c.set_current_preemption_tail(false);
        });
        if self.take_deferred_preemption() {
            self.need_resched.store(true, Ordering::Release);
            true
        } else {
            false
        }
    }
    fn adjust_migrate_disable(&self, delta: i32) {
        let (this, _mask) = self.active_masked();
        this.locked(|c| {
            let Some(ent) = c.current_entity_mut() else { return; };
            let next = if delta > 0 {
                ent.migrate_disable.checked_add(delta as u16).expect("migrate_disable overflow")
            } else {
                ent.migrate_disable.checked_sub((-delta) as u16).expect("migrate_disable underflow")
            };
            ent.migrate_disable = next;
            let now = this.host.now_ns();
            let cpu = this.home_cpu();
            if let Some(q) = this.queues.get() {
                q.with_rq(cpu, now, |rq| {
                    if let Some(curr) = rq.curr_mut() {
                        curr.migrate_disable = next;
                    }
                });
            } else if let Some(curr) = c.local_rq.curr_mut() {
                curr.migrate_disable = next;
            }
        });
    }
    extern "C" fn entry(pointer: usize) -> ! {
        // C ABI is a hard no-unwind boundary. Foreign exceptions prohibited.
        // Re-resolve the active executing CPU's Scheduler immediately while IRQs
        // are still masked by the dispatcher's transferred mask, and capture the
        // start handle before unmasking so no preemption can intervene.
        let this = unsafe { &*(pointer as *const Self) }.active();
        let start = this.locked(|c| c.start_current());
        this.arrived();
        // No Core, Slot, Task or foreign-context reference spans this call.
        // Only the separately allocated closure/foreign context is borrowed.
        let result = unsafe {
            match start {
                Start::Closure(f) => (&mut *f)(this),
                Start::MigClosure(f) => (&mut *f)(this),
                Start::Foreign(entry, context) => entry(context, this),
            }
        };
        this.suspend(State::Exited(result));
        unreachable!("exited thread resumed")
    }
}
impl<H: Host> Scheduler<'static, H> {
    /// Spawn a `TaskTransfer<'static>`, honoring its migratable spec if set
    /// (and migration is admitted), otherwise spawning as a fixed-home task.
    pub fn spawn_package(&self, package: TaskTransfer<'static>) -> Result<JoinHandle, Error> {
        if let Some((allowed, tag)) = package.migratable {
            if self.queues.get().is_some_and(|q| q.migration_enabled()) {
                return self.spawn_migratable(package, allowed, tag);
            }
        }
        self.spawn_transfer(package)
    }
    /// Spawn a `Send` task eligible for Ready-only cross-CPU migration within `allowed`.
    /// Reserves an `Away { id }` capacity placeholder on this `lifecycle_home` CPU so
    /// the returning zombie can always be joined without deadlock.
    pub fn spawn_migratable(
        &self,
        package: TaskTransfer<'static>,
        allowed: u64,
        tag: u32,
    ) -> Result<JoinHandle, Error> {
        if package.prepared.owner != self.owner {
            return Err(Error::UnknownThread);
        }
        let Some((domain, home_cpu)) = &self.shared else {
            return Err(Error::Busy);
        };
        let Some(queues) = self.queues.get() else {
            return Err(Error::Busy);
        };
        let (bottom, top) = package.stack.bounds();
        if bottom == 0 || top.checked_sub(bottom).is_none_or(|n| n < 4096) || top & 15 != 0 {
            return Err(Error::InvalidStack);
        }
        let allowed = allowed & (u64::MAX >> (64 - queues.cpu_count()));
        if allowed == 0 {
            return Err(Error::Capacity);
        }
        let home_cpu = *home_cpu;
        let domain = Arc::clone(domain);
        let mut owners = Some((package.stack, package.tls, package.task, package.lease));
        let (id, mslot) = self.locked(|c| {
            let index = c
                .slots
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Capacity)?;
            let id = package.prepared.id;
            domain.register(id, home_cpu)?;
            let (stack, tls, task, lease) = owners.take().unwrap();
            let context = self.init_context(bottom, top, tls.thread_pointer());
            let now = self.host.now_ns();
            let mut entity = entity::SchedEntity::new(
                entity::Affinity::Migratable { allowed },
                home_cpu,
                now,
            );
            // Force first dispatch (even on `home_cpu`) to fire `Host::migrated_in(tag)`.
            entity.last_cpu = u8::MAX;
            c.slots[index] = Some(SlotEntry::Away { id });
            Ok((
                id,
                Box::new(queues::MSlot {
                    observation: None,
                    dispatch_time: DispatchTime::default(),
                    cpu_clock: None,
                    vm_cpu_mask: None,
                    entity,
                    last_account_ns: now,
                    yielded: false,
                    id,
                    lifecycle_home: home_cpu,
                    tag,
                    state: State::Ready,
                    context,
                    task: Box::new(task),
                    _stack: stack,
                    stack_bounds: (bottom, top),
                    _tls: tls,
                    wake: WaitResult::Woken,
                    shared_wait: false,
                    preemption_tail: false,
                    domain,
                    _lease: lease,
                }),
            ))
        })?;
        // Pick initial CPU via hybrid tier placement (P > E > LP-E, ITMT favored cores).
        let (target_cpu, preempt) = {
            let _mask = Mask(&self.host, Some(self.host.disable()));
            let now = self.host.now_ns();
            let mut mslot = mslot;
            queues.apply_foreground_boost(&mut mslot.entity, now);
            let target_cpu = if queues.migration_enabled() {
                queues.select_target_cpu(&mslot.entity, home_cpu, now)
            } else if (allowed & (1u64 << home_cpu)) != 0 {
                home_cpu
            } else {
                allowed.trailing_zeros() as usize
            };
            let preempt = queues.enqueue_mig_on(target_cpu, mslot, now, Some(home_cpu));
            (target_cpu, preempt)
        };
        if target_cpu == home_cpu && preempt {
            self.need_resched.store(true, Ordering::Release);
        }
        Ok(JoinHandle { id, joined: false })
    }
}
impl<H: Host> Thread for Scheduler<'_, H> {
    fn scheduler_id(&self) -> ThreadId {
        let (this, _mask) = self.active_masked();
        this.owner
    }
    fn id(&self) -> ThreadId {
        self.current_id()
    }
    fn yield_now(&self) {
        self.suspend_with_yield(State::Ready, true);
    }
    fn join(&self, handle: &mut JoinHandle) -> Result<Exit, Error> {
        // Pin the joiner to its current CPU for the full join (including across
        // parks) so it cannot migrate away from `lifecycle_home`'s slots/wait queue.
        let _pin = MigrationGuard::new(self);
        let (this, _m) = self.active_masked();
        drop(_m);
        loop {
            if let Some(result) = this.try_join(handle)? {
                return Ok(result);
            }
            let mask = this.host.disable();
            let caller = core::panic::Location::caller();
            let parked = this.locked(|c| {
                let current_id = c.current_id(this.owner);
                if c.current.is_none() || current_id == handle.id {
                    return Err(Error::Busy);
                }
                let target = c
                    .slots
                    .iter()
                    .flatten()
                    .find(|s| s.id() == handle.id)
                    .ok_or(Error::UnknownThread)?;
                if target.is_exited() {
                    return Ok(None);
                }
                let disp = &c.dispatcher as *const _;
                match c.current.as_mut().unwrap() {
                    Current::Pinned(i) => {
                        let s = c.slots[*i].as_mut().unwrap().as_local_mut().unwrap();
                        if let Some(observer) = s.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
                        s.set_state(State::Waiting(handle.id.0, None));
                        Ok(Some((&mut s.context as *mut _, disp)))
                    }
                    Current::Mig(m) => {
                        if let Some(observer) = m.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
                        m.shared_wait = false;
                        m.set_state(State::Waiting(handle.id.0, None));
                        Ok(Some((&mut m.context as *mut _, disp)))
                    }
                }
            });
            match parked {
                Err(error) => {
                    this.host.restore(mask);
                    return Err(error);
                }
                Ok(None) => this.host.restore(mask),
                Ok(Some((out, input))) => {
                    this.need_resched.store(false, Ordering::Release);
                    this.take_deferred_preemption();
                    this.leaving_task();
                    let resumed = this.switch_away(out, input, mask);
                    resumed.arrived();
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
        let (this, mask) = self.active_disable();
        let caller = core::panic::Location::caller();
        let outcome = this.locked(|c| {
            let disp = &c.dispatcher as *const _;
            let now = this.host.now_ns();
            match c.current.as_mut().expect("wait outside thread") {
                Current::Pinned(i) => {
                    let s = c.slots[*i].as_mut().unwrap().as_local_mut().unwrap();
                    if let Some((domain, cpu)) = &this.shared {
                        domain.park(s.id, *cpu, token, deadline, now, unchanged)?;
                        s.shared_wait = true;
                    } else {
                        if !unchanged() { return Err(WaitResult::Changed); }
                        if deadline.is_some_and(|d| now >= d) { return Err(WaitResult::TimedOut); }
                    }
                    if let Some(observer) = s.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
                    s.set_state(State::Waiting(token.0, deadline));
                    Ok((&mut s.context as *mut _, disp))
                }
                Current::Mig(m) => {
                    let (domain, cpu) = this.shared.as_ref().expect("migratable task requires WaitDomain");
                    domain.park(m.id, *cpu, token, deadline, now, unchanged)?;
                    m.shared_wait = true;
                    if let Some(observer) = m.observation { observer.last_park.store(core::ptr::from_ref(caller).cast_mut(), Ordering::Release); }
                    m.set_state(State::Waiting(token.0, deadline));
                    Ok((&mut m.context as *mut _, disp))
                }
            }
        });
        match outcome {
            Err(result) => {
                this.host.restore(mask);
                result
            }
            Ok((out, input)) => {
                this.need_resched.store(false, Ordering::Release);
                this.take_deferred_preemption();
                this.leaving_task();
                let resumed = this.switch_away(out, input, mask);
                // Read `current_wake` before unmasking IRQs so a preemptive
                // migration cannot move us off `resumed` before the read.
                let wake = resumed.locked(|c| c.current_wake());
                resumed.arrived();
                wake
            }
        }
    }
    fn wake(&self, token: &WaitToken, all: bool) -> usize {
        Scheduler::wake(self, token, all)
    }
    fn migrate_disable_raw(&self) {
        self.adjust_migrate_disable(1);
    }
    fn migrate_enable_raw(&self) {
        self.adjust_migrate_disable(-1);
    }
    unsafe fn exit(&self, result: Exit) -> ! {
        self.suspend(State::Exited(result));
        unreachable!("exited thread resumed")
    }
}
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_policy;
#[cfg(test)]
mod tests_migration;
