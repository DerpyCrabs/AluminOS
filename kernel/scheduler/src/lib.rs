#![no_std]
//! Bounded cooperative, single-CPU threads. No IRQ entry, preemption or SMP.
extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
use core::{
    cell::{Cell, UnsafeCell},
    marker::PhantomPinned,
    num::NonZeroU64,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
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

/// # Safety
/// Calls operate on the same sole CPU, restore consumes exactly the matching
/// LIFO token, and now_ns is a monotonic nanosecond clock. IRQ handlers must not
/// enter this scheduler or invoke arbitrary component code/TLS.
pub unsafe trait Host {
    type Mask;
    fn disable(&self) -> Self::Mask;
    fn restore(&self, mask: Self::Mask);
    fn now_ns(&self) -> u64;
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
/// Direct calls from the running thread only. Condition closures must not
/// reenter scheduler operations, yield, panic, or call foreign code.
pub trait Thread {
    fn id(&self) -> ThreadId;
    fn yield_now(&self);
    fn join(&self, handle: &mut JoinHandle) -> Result<Exit, Error>;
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
struct Slot<'a> {
    id: ThreadId,
    state: State,
    context: context::Context,
    task: Box<Task<'a>>,
    _stack: Box<dyn Stack + 'a>,
    _tls: Box<dyn Tls + 'a>,
    wake: WaitResult,
}
struct Core<'a, M> {
    slots: Vec<Option<Box<Slot<'a>>>>,
    dispatcher: context::Context,
    current: Option<usize>,
    cursor: usize,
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
            core: UnsafeCell::new(Core {
                slots,
                dispatcher: context::Context::default(),
                current: None,
                cursor: 0,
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
        Ok(PreparedThread { id: ThreadId(identity()?), owner: self.owner })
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
            let (stack, tls, task) = owners.take().unwrap();
            let id = prepared.id;
            let context = unsafe {
                context::Context::initialize(
                    bottom,
                    top,
                    tls.thread_pointer(),
                    Self::entry,
                    self as *const Self as usize,
                )
            };
            c.slots[index] = Some(Box::new(Slot {
                id,
                state: State::Ready,
                context,
                task: Box::new(task),
                _stack: stack,
                _tls: tls,
                wake: WaitResult::Woken,
            }));
            Ok(JoinHandle { id, joined: false })
        })
    }
    pub fn current_id(&self) -> ThreadId {
        self.locked(|c| {
            c.current
                .map_or(self.owner, |i| c.slots[i].as_ref().unwrap().id)
        })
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
        self.locked(|c| wake_slots(&mut c.slots, token.0, all))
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
            let choice = self.locked(|c| {
                expire(&mut c.slots, self.host.now_ns());
                let choice = choose(&c.slots, c.cursor);
                if let Some(i) = choice {
                    c.current = Some(i);
                    c.cursor = (i + 1) % c.slots.len();
                    let s = c.slots[i].as_mut().unwrap();
                    s.state = State::Running;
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
            // Transfer the sole outer mask; destination consumes it immediately.
            unsafe {
                (*self.core.get()).transfer = Some(mask);
                context::switch(out, input);
            }
            self.arrived();
            self.locked(|c| {
                let i = c.current.take().unwrap();
                let s = c.slots[i].as_ref().unwrap();
                if matches!(s.state, State::Exited(_)) {
                    let id = s.id.0;
                    wake_slots(&mut c.slots, id, true);
                }
            });
        }
        Ok(RunResult::Budget)
    }
    fn arrived(&self) {
        let token = unsafe { (*self.core.get()).transfer.take().expect("switch mask") };
        self.host.restore(token);
    }
    fn suspend(&self, state: State) {
        let mask = self.host.disable();
        let (out, input) = self.locked(|c| {
            let i = c.current.expect("thread-only operation");
            let s = c.slots[i].as_mut().unwrap();
            s.state = state;
            (&mut s.context as *mut _, &c.dispatcher as *const _)
        });
        unsafe {
            (*self.core.get()).transfer = Some(mask);
            context::switch(out, input);
        }
        self.arrived();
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
    fn id(&self) -> ThreadId {
        self.current_id()
    }
    fn yield_now(&self) {
        self.suspend(State::Ready);
    }
    fn join(&self, handle: &mut JoinHandle) -> Result<Exit, Error> {
        loop {
            if let Some(result) = self.try_join(handle)? {
                return Ok(result);
            }
            let mask = self.host.disable();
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
                s.state = State::Waiting(handle.id.0, None);
                Ok(Some((&mut s.context as *mut _, &c.dispatcher as *const _)))
            });
            match parked {
                Err(error) => {
                    self.host.restore(mask);
                    return Err(error);
                }
                Ok(None) => self.host.restore(mask),
                Ok(Some((out, input))) => {
                    unsafe {
                        (*self.core.get()).transfer = Some(mask);
                        context::switch(out, input);
                    }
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
        // Outer mask spans comparison, publication AND switch. No wake can
        // interleave before Waiting is visible. No mask survives on parked stack.
        let mask = self.host.disable();
        let outcome = self.locked(|c| {
            let i = c.current.expect("wait outside thread");
            if !unchanged() {
                return Err(WaitResult::Changed);
            }
            if deadline.is_some_and(|d| self.host.now_ns() >= d) {
                return Err(WaitResult::TimedOut);
            }
            let s = c.slots[i].as_mut().unwrap();
            s.state = State::Waiting(token.0, deadline);
            Ok((&mut s.context as *mut _, &c.dispatcher as *const _))
        });
        match outcome {
            Err(result) => {
                self.host.restore(mask);
                result
            }
            Ok((out, input)) => {
                unsafe {
                    (*self.core.get()).transfer = Some(mask);
                    context::switch(out, input);
                }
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
fn choose(slots: &[Option<Box<Slot<'_>>>], cursor: usize) -> Option<usize> {
    (0..slots.len())
        .map(|n| (cursor + n) % slots.len())
        .find(|&i| slots[i].as_ref().is_some_and(|s| s.state == State::Ready))
}
fn expire(slots: &mut [Option<Box<Slot<'_>>>], now: u64) {
    for s in slots.iter_mut().flatten() {
        if matches!(s.state, State::Waiting(_, Some(d)) if d <= now) {
            s.state = State::Ready;
            s.wake = WaitResult::TimedOut;
        }
    }
}
fn wake_slots(slots: &mut [Option<Box<Slot<'_>>>], token: NonZeroU64, all: bool) -> usize {
    let mut count = 0;
    for s in slots.iter_mut().flatten() {
        if matches!(s.state, State::Waiting(t, _) if t == token) {
            s.state = State::Ready;
            s.wake = WaitResult::Woken;
            count += 1;
            if !all {
                break;
            }
        }
    }
    count
}
#[cfg(test)]
mod tests;
