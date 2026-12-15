//! Cross-CPU condition arbitration; execution contexts remain home-CPU owned.
#![forbid(unsafe_code)]
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use crate::{Error, ThreadId, TransferLease, WaitResult, WaitToken};
use core::sync::atomic::{AtomicU64, Ordering};

/// Bounded native CPU notification, invoked after the domain lock is released.
/// Implementations must not block, allocate, dispatch, unwind or call foreign code.
pub trait Notify: Send + Sync {
    fn notify(&self, cpu: usize);
    /// A native publisher can supply its own epoch, advanced by notify before the IPI.
    fn wake_epoch(&self) -> Option<fn(usize) -> u64> { None }
    fn runqueue(&self) -> Option<&'static dyn crate::eevdf::RunQueueOps> { None }
    fn begin_transfer(&self, _cpu: usize) -> Result<Option<TransferLease>, Error> { Ok(None) }
}

enum WaitTokens {
    Empty,
    One(u64),
    Many(Vec<u64>),
}

impl WaitTokens {
    #[inline]
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    #[inline]
    fn insert(&mut self, key: u64) -> bool {
        match self {
            Self::Empty => {
                *self = Self::One(key);
                true
            }
            Self::One(existing) => {
                if *existing == key {
                    return false;
                }
                let mut v = Vec::with_capacity(4);
                v.push(*existing);
                v.push(key);
                *self = Self::Many(v);
                true
            }
            Self::Many(v) => {
                if v.contains(&key) {
                    return false;
                }
                v.push(key);
                true
            }
        }
    }
}

enum WaiterBucket {
    One(u64),
    Many(Vec<u64>),
}

impl WaiterBucket {
    #[inline]
    fn push(&mut self, tid: u64) {
        match self {
            Self::One(first) => {
                let mut v = Vec::with_capacity(4);
                v.push(*first);
                v.push(tid);
                *self = Self::Many(v);
            }
            Self::Many(v) => v.push(tid),
        }
    }
    #[inline]
    fn remove_tid(&mut self, tid: u64) -> bool {
        match self {
            Self::One(first) => *first == tid,
            Self::Many(v) => {
                v.retain(|&key| key != tid);
                v.is_empty()
            }
        }
    }
}

struct Entry {
    id: ThreadId,
    cpu: usize,
    generation: u64,
    waiting_tokens: WaitTokens,
    deadline: Option<u64>,
    outcome: Option<WaitResult>,
    fork_reset: bool,
}
struct State {
    capacity: usize,
    entries: BTreeMap<u64, Entry>,
    waiters: BTreeMap<u64, WaiterBucket>,
}

fn detach_single_token(waiters: &mut BTreeMap<u64, WaiterBucket>, tok: u64, thread_key: u64) {
    if let Some(bucket) = waiters.get_mut(&tok) {
        if bucket.remove_tid(thread_key) {
            waiters.remove(&tok);
        }
    }
}

fn detach_waiter(waiters: &mut BTreeMap<u64, WaiterBucket>, thread_key: u64, tokens: &mut WaitTokens) {
    match core::mem::replace(tokens, WaitTokens::Empty) {
        WaitTokens::Empty => {}
        WaitTokens::One(tok) => detach_single_token(waiters, tok, thread_key),
        WaitTokens::Many(mut list) => {
            for tok in list.drain(..) {
                detach_single_token(waiters, tok, thread_key);
            }
        }
    }
}

enum Epochs {
    Local(alloc::boxed::Box<[AtomicU64]>),
    Native(fn(usize) -> u64),
}

pub struct WaitDomain {
    state: spin::Mutex<State>,
    cpus: usize,
    epochs: Epochs,
    pending_wakes: [AtomicU64; 64],
    notify: Arc<dyn Notify>,
}
impl WaitDomain {
    pub fn new(capacity: usize, cpus: usize, notify: Arc<dyn Notify>) -> Result<Arc<Self>, Error> {
        if capacity == 0 || cpus == 0 || cpus > 64 { return Err(Error::Capacity); }
        let state = State { capacity, entries: BTreeMap::new(), waiters: BTreeMap::new() };
        Ok(Arc::new(Self {
            state: spin::Mutex::new(state),
            cpus,
            epochs: match notify.wake_epoch() {
                Some(read) => Epochs::Native(read),
                None => Epochs::Local((0..cpus).map(|_| AtomicU64::new(0)).collect()),
            },
            pending_wakes: [const { AtomicU64::new(0) }; 64],
            notify,
        }))
    }
    pub fn cpu_count(&self) -> usize { self.cpus }
    pub(crate) fn runqueue(&self) -> Option<&'static dyn crate::eevdf::RunQueueOps> {
        self.notify.runqueue()
    }
    pub(crate) fn begin_transfer(&self, cpu: usize) -> Result<Option<TransferLease>, Error> {
        self.notify.begin_transfer(cpu)
    }
    pub fn capacity(&self) -> usize { self.state.lock().capacity }
    /// Snapshot before dispatch; recheck after masking IRQs before WFI. A changed
    /// epoch forces another dispatch even if an early IPI was already serviced.
    pub fn epoch(&self, cpu: usize) -> u64 {
        assert!(cpu < self.cpus, "unknown CPU");
        match &self.epochs {
            Epochs::Native(read) => read(cpu),
            Epochs::Local(epochs) => epochs[cpu].load(Ordering::Acquire),
        }
    }
    pub(crate) fn register(&self, id: ThreadId, cpu: usize) -> Result<(), Error> {
        if cpu >= self.cpus { return Err(Error::Capacity); }
        let mut state = self.state.lock();
        if state.entries.contains_key(&id.get()) { return Err(Error::Busy); }
        if state.entries.len() >= state.capacity { return Err(Error::Capacity); }
        state.entries.insert(id.get(), Entry {
            id, cpu, generation: 0, waiting_tokens: WaitTokens::Empty, deadline: None, outcome: None, fork_reset: false,
        });
        Ok(())
    }
    pub(crate) fn unregister(&self, id: ThreadId) {
        let mut state = self.state.lock();
        let entry = state.entries.get(&id.get()).expect("registered thread");
        assert!(entry.waiting_tokens.is_empty() && entry.outcome.is_none(), "join of waiting thread");
        state.entries.remove(&id.get());
    }
    pub(crate) fn park(&self, id: ThreadId, cpu: usize, token: &WaitToken, deadline: Option<u64>, now: u64,
        unchanged: &mut dyn FnMut() -> bool) -> Result<(), WaitResult> {
        self.park_any(id, cpu, &[token], deadline, now, unchanged)
    }
    pub(crate) fn park_any(&self, id: ThreadId, cpu: usize, tokens: &[&WaitToken], deadline: Option<u64>, now: u64,
        unchanged: &mut dyn FnMut() -> bool) -> Result<(), WaitResult> {
        assert!(cpu < self.cpus, "unknown parking CPU");
        if tokens.is_empty() { return Err(WaitResult::Changed); }
        let _lvl = crate::queues::lock_check::enter(crate::queues::LockLevel::WaitDomain);
        let State { entries, waiters, .. } = &mut *self.state.lock();
        let entry = entries.get_mut(&id.get()).expect("registered thread");
        assert!(entry.waiting_tokens.is_empty() && entry.outcome.is_none(), "duplicate wait registration");
        if !unchanged() { return Err(WaitResult::Changed); }
        if deadline.is_some_and(|d| d <= now) { return Err(WaitResult::TimedOut); }
        // Record the actual parking CPU atomically under the domain lock so a
        // migrated task's wakeup always targets the CPU holding its waiting slot.
        entry.cpu = cpu;
        entry.generation = entry.generation.checked_add(1).expect("wait generation exhausted");
        entry.deadline = deadline;
        let tid = entry.id.get();
        for token in tokens {
            let key = token.0.get();
            if entry.waiting_tokens.insert(key) {
                match waiters.get_mut(&key) {
                    Some(bucket) => bucket.push(tid),
                    None => { waiters.insert(key, WaiterBucket::One(tid)); }
                }
            }
        }
        Ok(())
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        self.wake_n_opts(token, if all { usize::MAX } else { 1 }, false)
    }
    /// Wake one pooled worker thread and reset its PELT utilization to
    /// `FORK_INITIAL_UTIL` before hybrid placement so newly dispatched work
    /// lands on P/E cores rather than decayed-util LP-E cores.
    pub fn wake_fork(&self, token: &WaitToken) -> usize {
        self.wake_n_opts(token, 1, true)
    }
    pub fn wake_n(&self, token: &WaitToken, max: usize) -> usize {
        self.wake_n_opts(token, max, false)
    }
    fn wake_n_opts(&self, token: &WaitToken, max: usize, fork_reset: bool) -> usize {
        if max == 0 { return 0; }
        let mut cpus = 0u64;
        let count;
        {
            let State { entries, waiters, .. } = &mut *self.state.lock();
            let key = token.0.get();
            // Own this queue while detaching winners from their other queues.
            let Some(bucket) = waiters.remove(&key) else { return 0; };
            match bucket {
                WaiterBucket::One(thread_key) => {
                    count = 1;
                    let entry = entries.get_mut(&thread_key).expect("registered waiter");
                    if !matches!(entry.waiting_tokens, WaitTokens::One(k) if k == key) {
                        detach_waiter(waiters, thread_key, &mut entry.waiting_tokens);
                    } else {
                        entry.waiting_tokens = WaitTokens::Empty;
                    }
                    entry.deadline = None;
                    entry.outcome = Some(WaitResult::Woken);
                    entry.fork_reset = fork_reset;
                    self.pending_wakes[entry.cpu].fetch_add(1, Ordering::Release);
                    cpus |= 1u64 << entry.cpu;
                }
                WaiterBucket::Many(mut list) => {
                    count = max.min(list.len());
                    for thread_key in list.drain(..count) {
                        let entry = entries.get_mut(&thread_key).expect("registered waiter");
                        detach_waiter(waiters, thread_key, &mut entry.waiting_tokens);
                        entry.deadline = None;
                        entry.outcome = Some(WaitResult::Woken);
                        entry.fork_reset = fork_reset;
                        self.pending_wakes[entry.cpu].fetch_add(1, Ordering::Release);
                        cpus |= 1u64 << entry.cpu;
                    }
                    if !list.is_empty() {
                        if list.len() == 1 {
                            waiters.insert(key, WaiterBucket::One(list[0]));
                        } else {
                            waiters.insert(key, WaiterBucket::Many(list));
                        }
                    }
                }
            }
        }
        while cpus != 0 {
            let cpu = cpus.trailing_zeros() as usize;
            cpus &= cpus - 1;
            self.notify_cpu(cpu);
        }
        count
    }
    /// Publish runnable work after its owner/metadata lock is released. Idle
    /// checks this epoch even when an early notification has already arrived.
    pub fn notify_cpu(&self, cpu:usize) {
        assert!(cpu < self.cpus, "unknown CPU");
        if let Epochs::Local(epochs) = &self.epochs {
            epochs[cpu].try_update(Ordering::Release, Ordering::Relaxed, |n| n.checked_add(1)).expect("wake epoch exhausted");
        }
        self.notify.notify(cpu);
    }
    /// Allocation/deallocation-free wake check for asynchronous preemption tails:
    /// consumes an already-published `WaitResult` without detaching timed waiters.
    pub(crate) fn take_woken(&self, id: ThreadId, cpu: usize) -> Option<WaitResult> {
        self.take_woken_with_hint(id, cpu).map(|(r, _)| r)
    }
    pub(crate) fn take_woken_with_hint(&self, id: ThreadId, cpu: usize) -> Option<(WaitResult, bool)> {
        if self.pending_wakes[cpu].load(Ordering::Acquire) == 0 {
            return None;
        }
        let _lvl = crate::queues::lock_check::enter(crate::queues::LockLevel::WaitDomain);
        let State { entries, .. } = &mut *self.state.lock();
        let entry = entries.get_mut(&id.get()).expect("registered thread");
        assert_eq!(entry.cpu, cpu, "wait result polled on non-parking CPU");
        let outcome = entry.outcome.take();
        let fork_reset = core::mem::replace(&mut entry.fork_reset, false);
        if outcome == Some(WaitResult::Woken) {
            self.pending_wakes[cpu].fetch_sub(1, Ordering::AcqRel);
        }
        outcome.map(|r| (r, fork_reset))
    }
    /// Called only by the CPU holding the parked task while its slot is Waiting.
    /// Wake and timeout arbitrate against the same current registration.
    pub(crate) fn result(&self, id: ThreadId, cpu: usize, now: u64) -> Option<WaitResult> {
        self.result_with_hint(id, cpu, now).map(|(r, _)| r)
    }
    pub(crate) fn result_with_hint(&self, id: ThreadId, cpu: usize, now: u64) -> Option<(WaitResult, bool)> {
        let _lvl = crate::queues::lock_check::enter(crate::queues::LockLevel::WaitDomain);
        let State { entries, waiters, .. } = &mut *self.state.lock();
        let entry = entries.get_mut(&id.get()).expect("registered thread");
        assert_eq!(entry.cpu, cpu, "wait result polled on non-parking CPU");
        if !entry.waiting_tokens.is_empty() && entry.deadline.is_some_and(|d| d <= now) {
            detach_waiter(waiters, id.get(), &mut entry.waiting_tokens);
            entry.deadline = None;
            entry.outcome = Some(WaitResult::TimedOut);
            entry.fork_reset = false;
        }
        let outcome = entry.outcome.take();
        let fork_reset = core::mem::replace(&mut entry.fork_reset, false);
        if outcome == Some(WaitResult::Woken) {
            self.pending_wakes[cpu].fetch_sub(1, Ordering::AcqRel);
        }
        outcome.map(|r| (r, fork_reset))
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::sync::atomic::{AtomicU64, Ordering};
    struct Signals(AtomicU64);
    impl Notify for Signals { fn notify(&self, cpu: usize) { self.0.fetch_or(1 << cpu, Ordering::Release); } }
    fn id() -> ThreadId { ThreadId(crate::identity().unwrap()) }
    #[test]
    fn wake_n_wakes_exact_count_in_fifo_order() {
        let domain = WaitDomain::new(3, 1, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
        let (a, b, c) = (id(), id(), id());
        let token = WaitToken::new().unwrap();
        for thread in [a, b, c] { domain.register(thread, 0).unwrap(); }
        for thread in [c, a, b] { domain.park(thread, 0, &token, None, 0, &mut || true).unwrap(); }
        assert_eq!(domain.wake_n(&token, 0), 0);
        assert_eq!(domain.wake_n(&token, 2), 2);
        assert_eq!(domain.result(c, 0, 0), Some(WaitResult::Woken));
        assert_eq!(domain.result(a, 0, 0), Some(WaitResult::Woken));
        assert_eq!(domain.result(b, 0, 0), None);
        assert_eq!(domain.epoch(0), 1);
        assert_eq!(domain.wake_n(&token, 2), 1);
        assert_eq!(domain.result(b, 0, 0), Some(WaitResult::Woken));
    }
    #[test]
    fn park_any_wakes_on_first_signaled_token_and_cleans_up_others() {
        let domain = WaitDomain::new(1, 1, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
        let thread = id();
        domain.register(thread, 0).unwrap();
        let a = WaitToken::new().unwrap();
        let b = WaitToken::new().unwrap();
        let tokens = [&a, &b, &b];
        assert_eq!(domain.park_any(thread, 0, &[], None, 0, &mut || true), Err(WaitResult::Changed));
        domain.park_any(thread, 0, &tokens, Some(1), 0, &mut || true).unwrap();
        assert_eq!(domain.wake(&b, true), 1);
        assert_eq!(domain.wake(&a, true), 0);
        assert_eq!(domain.result(thread, 0, 1), Some(WaitResult::Woken));
        domain.park_any(thread, 0, &tokens, Some(2), 1, &mut || true).unwrap();
        assert_eq!(domain.result(thread, 0, 2), Some(WaitResult::TimedOut));
        assert_eq!(domain.wake(&a, true), 0);
        assert_eq!(domain.wake(&b, true), 0);
        domain.unregister(thread);
    }
    #[test]
    fn wake_timeout_and_reuse_have_one_winner() {
        let signals = Arc::new(Signals(AtomicU64::new(0)));
        let domain = WaitDomain::new(2, 4, signals.clone()).unwrap();
        let a = id(); let b = id(); let token = WaitToken::new().unwrap();
        domain.register(a, 1).unwrap(); domain.register(b, 3).unwrap();
        assert_eq!(domain.park(a, 1, &token, None, 0, &mut || false), Err(WaitResult::Changed));
        domain.park(a, 1, &token, Some(10), 0, &mut || true).unwrap();
        domain.park(b, 3, &token, Some(10), 0, &mut || true).unwrap();
        assert_eq!(domain.wake(&token, false), 1);
        assert_eq!(domain.result(a, 1, 10), Some(WaitResult::Woken));
        assert_eq!(domain.result(b, 3, 10), Some(WaitResult::TimedOut));
        assert_eq!(domain.wake(&token, true), 0);
        assert_eq!(signals.0.load(Ordering::Acquire), 2);
        assert_eq!(domain.epoch(1), 1);
        assert_eq!(domain.epoch(3), 0);
        domain.park(a, 1, &token, None, 11, &mut || true).unwrap();
        assert_eq!(domain.result(a, 1, 100), None);
        assert_eq!(domain.wake(&token, true), 1);
        assert_eq!(domain.result(a, 1, 101), Some(WaitResult::Woken));
        domain.unregister(a); domain.unregister(b);
        domain.register(id(), 2).unwrap();
    }
    #[test]
    fn park_registers_current_cpu_and_wake_notifies_it() {
        let signals = Arc::new(Signals(AtomicU64::new(0)));
        let domain = WaitDomain::new(2, 4, signals.clone()).unwrap();
        let task = id();
        let token = WaitToken::new().unwrap();
        // Registered on CPU 0, then migrated and parked on CPU 2.
        domain.register(task, 0).unwrap();
        domain.park(task, 2, &token, None, 100, &mut || true).unwrap();
        assert_eq!(domain.wake(&token, false), 1);
        assert_eq!(domain.epoch(0), 0, "old home CPU must not be notified");
        assert_eq!(domain.epoch(2), 1, "parking CPU must be notified");
        assert_eq!(signals.0.load(Ordering::Acquire), 1 << 2);
        assert_eq!(domain.result(task, 2, 100), Some(WaitResult::Woken));
        // Migrate again to CPU 3 and park there.
        signals.0.store(0, Ordering::Release);
        domain.park(task, 3, &token, None, 200, &mut || true).unwrap();
        assert_eq!(domain.wake(&token, true), 1);
        assert_eq!(domain.epoch(2), 1);
        assert_eq!(domain.epoch(3), 1);
        assert_eq!(signals.0.load(Ordering::Acquire), 1 << 3);
        assert_eq!(domain.result(task, 3, 200), Some(WaitResult::Woken));
        domain.unregister(task);
    }
    #[test]
    fn publication_and_registration_race_without_lost_waiter() {
        let signals = Arc::new(Signals(AtomicU64::new(0)));
        let domain = WaitDomain::new(1, 2, signals).unwrap();
        let owner = id(); domain.register(owner, 0).unwrap();
        let token = Arc::new(WaitToken::new().unwrap());
        let epoch = Arc::new(AtomicU64::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let worker = { let domain=domain.clone(); let token=token.clone(); let epoch=epoch.clone(); let barrier=barrier.clone();
            std::thread::spawn(move || for round in 1..=10000 {
                barrier.wait();
                epoch.store(round, Ordering::Release);
                domain.wake(&token, true);
                barrier.wait();
            })
        };
        for round in 1..=10000 {
            barrier.wait();
            let outcome = domain.park(owner, 0, &token, None, 0, &mut || epoch.load(Ordering::Acquire) < round);
            barrier.wait();
            match outcome {
                Ok(()) => assert_eq!(domain.result(owner, 0, 0), Some(WaitResult::Woken)),
                Err(result) => assert_eq!(result, WaitResult::Changed),
            }
        }
        worker.join().unwrap(); domain.unregister(owner);
    }

    // Proposed counter-only IRQ -> foreground wake protocol. Exercise the real
    // registration/wake arbitration, without calling a locking API from IRQ.
    // The masked-WFI case models the architectural pending-interrupt guarantee;
    // this test does not establish hardware delivery or DMA ordering.
    fn deferred_irq_round(arrival: usize, recheck_irq_before_idle: bool) -> bool {
        let domain = WaitDomain::new(1, 3, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
        let owner = id();
        let token = WaitToken::new().unwrap();
        let irq = AtomicU64::new(0);
        domain.register(owner, 2).unwrap();
        // Worker snapshots before queue drain/arm/recheck; initially no work.
        let worker_observed = irq.load(Ordering::Acquire);
        let deliver = || { irq.store(1, Ordering::Release); };
        if arrival == 0 { deliver(); }
        let parked = domain.park(owner, 2, &token, None, 0, &mut || {
            let unchanged = irq.load(Ordering::Acquire) == worker_observed;
            // Arrival after predicate read, before registration is committed.
            if arrival == 1 { deliver(); }
            unchanged
        });
        if parked == Err(WaitResult::Changed) {
            domain.unregister(owner);
            return true;
        }
        assert_eq!(parked, Ok(()));
        if arrival == 2 { deliver(); }
        // Dispatcher snapshot precedes foreground drain AND scheduler dispatch.
        let domain_observed = domain.epoch(2);
        let dispatch_irq = irq.load(Ordering::Acquire);
        if arrival == 3 { deliver(); }
        if dispatch_irq != 0 { domain.wake(&token, true); }
        if arrival == 4 { deliver(); }
        if domain.result(owner, 2, 0) == Some(WaitResult::Woken) {
            domain.unregister(owner);
            return true;
        }
        if arrival == 5 { deliver(); }
        // Local mask now spans the last checks and WFI. An IRQ already
        // serviced after drain must force another iteration; no future IRQ is
        // required and no periodic deadline is available in this test.
        let retry = domain.epoch(2) != domain_observed
            || (recheck_irq_before_idle && irq.load(Ordering::Acquire) != dispatch_irq);
        let woke_from_pending_irq = arrival == 6;
        if woke_from_pending_irq { deliver(); } // delivery after mask restores
        let progress = if retry || woke_from_pending_irq {
            if irq.load(Ordering::Acquire) != 0 { domain.wake(&token, true); }
            domain.result(owner, 2, 0) == Some(WaitResult::Woken)
        } else { false };
        if !progress { // model cleanup only, not part of the observed protocol
            domain.wake(&token, true);
            assert_eq!(domain.result(owner, 2, 0), Some(WaitResult::Woken));
        }
        domain.unregister(owner);
        progress
    }

    #[test]
    fn counter_only_irq_foreground_wake_covers_all_park_idle_windows() {
        for arrival in 0..7 {
            assert!(deferred_irq_round(arrival, true), "lost IRQ at window {arrival}");
        }
    }

    #[test]
    fn domain_epoch_alone_does_not_close_deferred_irq_idle_race() {
        // Counterexamples distinguish the planned extra idle check from the
        // existing wait-domain-only check, without a timer hiding the loss.
        for arrival in [3, 4, 5] {
            assert!(!deferred_irq_round(arrival, false), "counterexample missing at {arrival}");
        }
    }

    #[test]
    fn stress_multi_cpu_park_any_wake_n_and_deadlines_never_lose_waiters() {
        use std::sync::{Arc, Barrier};
        use std::vec::Vec;
        let signals = Arc::new(Signals(AtomicU64::new(0)));
        let cpus = 4;
        let waiters = 8;
        let domain = WaitDomain::new(waiters, cpus, signals.clone()).unwrap();
        let tokens: Arc<Vec<WaitToken>> = Arc::new((0..4).map(|_| WaitToken::new().unwrap()).collect());
        let epochs: Arc<Vec<AtomicU64>> = Arc::new((0..4).map(|_| AtomicU64::new(0)).collect());
        let clock = Arc::new(AtomicU64::new(1));
        let stop = Arc::new(core::sync::atomic::AtomicBool::new(false));
        let rounds = 800u64;
        let start = Arc::new(Barrier::new(waiters + 4));

        std::thread::scope(|outer| {
            // 4 waker threads publishing state changes and firing mixed wake/wake_n while waiters run.
            for w in 0..4usize {
                let domain = domain.clone();
                let tokens = tokens.clone();
                let epochs = epochs.clone();
                let clock = clock.clone();
                let stop = stop.clone();
                let start = start.clone();
                outer.spawn(move || {
                    start.wait();
                    let mut r = 0u64;
                    while !stop.load(Ordering::Acquire) {
                        r = r.wrapping_add(1);
                        let tok_idx = (w + (r as usize)) % tokens.len();
                        epochs[tok_idx].fetch_add(1, Ordering::Release);
                        match r % 4 {
                            0 => { domain.wake(&tokens[tok_idx], true); }
                            1 => { domain.wake(&tokens[tok_idx], false); }
                            2 => { domain.wake_n(&tokens[tok_idx], 2); }
                            _ => {
                                domain.wake_n(&tokens[tok_idx], 3);
                                domain.wake(&tokens[(tok_idx + 1) % tokens.len()], true);
                            }
                        }
                        if r % 8 == 0 {
                            clock.fetch_add(5, Ordering::Release);
                        }
                        if r % 16 == 0 {
                            std::thread::yield_now();
                        }
                    }
                    for t in 0..tokens.len() {
                        epochs[t].fetch_add(1, Ordering::Release);
                        domain.wake(&tokens[t], true);
                    }
                });
            }

            // 8 waiter threads distributed across 4 CPUs racing park_any, deadlines, and result polling.
            std::thread::scope(|waiter_scope| {
                for idx in 0..waiters {
                    let domain = domain.clone();
                    let tokens = tokens.clone();
                    let epochs = epochs.clone();
                    let clock = clock.clone();
                    let start = start.clone();
                    waiter_scope.spawn(move || {
                        let cpu = idx % cpus;
                        let tid = id();
                        domain.register(tid, cpu).unwrap();
                        start.wait();
                        let mut woke = 0usize;
                        let mut changed = 0usize;
                        let mut timed_out = 0usize;
                        for r in 0..rounds {
                            let t0 = (idx + (r as usize)) % tokens.len();
                            let t1 = (t0 + 1) % tokens.len();
                            let seen0 = epochs[t0].load(Ordering::Acquire);
                            let seen1 = epochs[t1].load(Ordering::Acquire);
                            let now = clock.load(Ordering::Acquire);
                            let deadline = if r % 3 == 0 { Some(now.saturating_add(10)) } else { None };
                            let pair = [&tokens[t0], &tokens[t1]];
                            let park_res = if r % 2 == 0 {
                                domain.park_any(tid, cpu, &pair, deadline, now, &mut || {
                                    epochs[t0].load(Ordering::Acquire) == seen0
                                        && epochs[t1].load(Ordering::Acquire) == seen1
                                })
                            } else {
                                domain.park(tid, cpu, &tokens[t0], deadline, now, &mut || {
                                    epochs[t0].load(Ordering::Acquire) == seen0
                                })
                            };
                            match park_res {
                                Err(WaitResult::Changed) => changed += 1,
                                Err(WaitResult::TimedOut) => timed_out += 1,
                                Err(WaitResult::Woken) => panic!("park returned Woken directly"),
                                Ok(()) => {
                                    let mut spins = 0u64;
                                    loop {
                                        let cur = clock.load(Ordering::Acquire);
                                        if let Some(outcome) = domain.result(tid, cpu, cur) {
                                            match outcome {
                                                WaitResult::Woken => woke += 1,
                                                WaitResult::TimedOut => {
                                                    assert!(deadline.is_some(), "timed out without deadline");
                                                    timed_out += 1;
                                                }
                                                WaitResult::Changed => panic!("result returned Changed"),
                                            }
                                            // Result must be consumed exactly once.
                                            assert_eq!(domain.result(tid, cpu, cur.saturating_add(100)), None);
                                            break;
                                        }
                                        spins += 1;
                                        assert!(spins < 2_000_000, "lost wakeup on tid={:?} round={r}", tid);
                                        std::thread::yield_now();
                                    }
                                }
                            }
                        }
                        assert_eq!(woke + changed + timed_out, rounds as usize);
                        domain.unregister(tid);
                    });
                }
            });
            stop.store(true, Ordering::Release);
        });

        // No waiter buckets may remain after every thread has unregistered.
        for token in tokens.iter() {
            assert_eq!(domain.wake(token, true), 0);
        }
        assert_ne!(signals.0.load(Ordering::Acquire), 0);
    }

    #[test]
    fn stress_bounded_capacity_register_park_unregister_churn() {
        use std::sync::{Arc, Barrier};
        let domain = WaitDomain::new(4, 4, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
        let token = Arc::new(WaitToken::new().unwrap());
        let start = Arc::new(Barrier::new(5));
        let stop = Arc::new(core::sync::atomic::AtomicBool::new(false));

        std::thread::scope(|outer| {
            {
                let domain = domain.clone();
                let token = token.clone();
                let start = start.clone();
                let stop = stop.clone();
                outer.spawn(move || {
                    start.wait();
                    while !stop.load(Ordering::Acquire) {
                        domain.wake(&token, true);
                        std::thread::yield_now();
                    }
                    domain.wake(&token, true);
                });
            }
            std::thread::scope(|workers| {
                for cpu in 0..4usize {
                    let domain = domain.clone();
                    let token = token.clone();
                    let start = start.clone();
                    workers.spawn(move || {
                        start.wait();
                        for round in 0..500u64 {
                            let tid = id();
                            loop {
                                match domain.register(tid, cpu) {
                                    Ok(()) => break,
                                    Err(Error::Capacity) => std::thread::yield_now(),
                                    Err(other) => panic!("unexpected register error: {other:?}"),
                                }
                            }
                            if domain.park(tid, cpu, &token, Some(round + 5), round, &mut || true).is_ok() {
                                let mut now = round;
                                loop {
                                    if let Some(outcome) = domain.result(tid, cpu, now) {
                                        assert!(matches!(outcome, WaitResult::Woken | WaitResult::TimedOut));
                                        break;
                                    }
                                    now += 1;
                                    std::thread::yield_now();
                                }
                            }
                            domain.unregister(tid);
                        }
                    });
                }
            });
            stop.store(true, Ordering::Release);
        });
        assert_eq!(domain.wake(&token, true), 0);
        // Full capacity must be reclaimed.
        let ids: std::vec::Vec<_> = (0..4).map(|_| id()).collect();
        for (cpu, &tid) in ids.iter().enumerate() {
            domain.register(tid, cpu).unwrap();
        }
        assert_eq!(domain.register(id(), 0), Err(Error::Capacity));
        for tid in ids {
            domain.unregister(tid);
        }
    }
}
