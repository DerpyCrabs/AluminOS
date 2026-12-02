//! Cross-CPU condition arbitration; execution contexts remain home-CPU owned.
#![forbid(unsafe_code)]
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use crate::{Error, ThreadId, WaitResult, WaitToken};
use core::sync::atomic::{AtomicU64, Ordering};

/// Bounded native CPU notification, invoked after the domain lock is released.
/// Implementations must not block, allocate, dispatch, unwind or call foreign code.
pub trait Notify: Send + Sync { fn notify(&self, cpu: usize); }
struct Entry {
    id: ThreadId,
    cpu: usize,
    generation: u64,
    waiting_tokens: Vec<u64>,
    deadline: Option<u64>,
    outcome: Option<WaitResult>,
}
struct State {
    capacity: usize,
    entries: BTreeMap<u64, Entry>,
    waiters: BTreeMap<u64, Vec<u64>>,
}

fn detach_waiter(waiters: &mut BTreeMap<u64, Vec<u64>>, thread_key: u64, tokens: &mut Vec<u64>) {
    for tok in tokens.drain(..) {
        if let Some(bucket) = waiters.get_mut(&tok) {
            bucket.retain(|&key| key != thread_key);
            if bucket.is_empty() { waiters.remove(&tok); }
        }
    }
}

pub struct WaitDomain {
    state: spin::Mutex<State>,
    cpus: usize,
    epochs: [AtomicU64; 64],
    notify: Arc<dyn Notify>,
}
impl WaitDomain {
    pub fn new(capacity: usize, cpus: usize, notify: Arc<dyn Notify>) -> Result<Arc<Self>, Error> {
        if capacity == 0 || cpus == 0 || cpus > 64 { return Err(Error::Capacity); }
        let state = State { capacity, entries: BTreeMap::new(), waiters: BTreeMap::new() };
        Ok(Arc::new(Self { state: spin::Mutex::new(state), cpus, epochs: [const { AtomicU64::new(0) }; 64], notify }))
    }
    pub fn cpu_count(&self) -> usize { self.cpus }
    /// Snapshot before dispatch; recheck after masking IRQs before WFI. A changed
    /// epoch forces another dispatch even if an early IPI was already serviced.
    pub fn epoch(&self, cpu: usize) -> u64 {
        assert!(cpu < self.cpus, "unknown CPU");
        self.epochs[cpu].load(Ordering::Acquire)
    }
    pub(crate) fn register(&self, id: ThreadId, cpu: usize) -> Result<(), Error> {
        if cpu >= self.cpus { return Err(Error::Capacity); }
        let mut state = self.state.lock();
        if state.entries.contains_key(&id.get()) { return Err(Error::Busy); }
        if state.entries.len() >= state.capacity { return Err(Error::Capacity); }
        state.entries.insert(id.get(), Entry {
            id, cpu, generation: 0, waiting_tokens: Vec::new(), deadline: None, outcome: None,
        });
        Ok(())
    }
    pub(crate) fn unregister(&self, id: ThreadId) {
        let mut state = self.state.lock();
        let entry = state.entries.get(&id.get()).expect("registered thread");
        assert!(entry.waiting_tokens.is_empty() && entry.outcome.is_none(), "join of waiting thread");
        state.entries.remove(&id.get());
    }
    pub(crate) fn park(&self, id: ThreadId, token: &WaitToken, deadline: Option<u64>, now: u64,
        unchanged: &mut dyn FnMut() -> bool) -> Result<(), WaitResult> {
        self.park_any(id, &[token], deadline, now, unchanged)
    }
    pub(crate) fn park_any(&self, id: ThreadId, tokens: &[&WaitToken], deadline: Option<u64>, now: u64,
        unchanged: &mut dyn FnMut() -> bool) -> Result<(), WaitResult> {
        if tokens.is_empty() { return Err(WaitResult::Changed); }
        let State { entries, waiters, .. } = &mut *self.state.lock();
        let entry = entries.get_mut(&id.get()).expect("registered thread");
        assert!(entry.waiting_tokens.is_empty() && entry.outcome.is_none(), "duplicate wait registration");
        if !unchanged() { return Err(WaitResult::Changed); }
        if deadline.is_some_and(|d| d <= now) { return Err(WaitResult::TimedOut); }
        entry.generation = entry.generation.checked_add(1).expect("wait generation exhausted");
        entry.deadline = deadline;
        for token in tokens {
            let key = token.0.get();
            if !entry.waiting_tokens.contains(&key) {
                entry.waiting_tokens.push(key);
                waiters.entry(key).or_default().push(entry.id.get());
            }
        }
        Ok(())
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        self.wake_n(token, if all { usize::MAX } else { 1 })
    }
    pub fn wake_n(&self, token: &WaitToken, max: usize) -> usize {
        if max == 0 { return 0; }
        let mut cpus = 0u64;
        let count;
        {
            let State { entries, waiters, .. } = &mut *self.state.lock();
            let key = token.0.get();
            // Own this queue while detaching winners from their other queues.
            let Some(mut bucket) = waiters.remove(&key) else { return 0; };
            count = max.min(bucket.len());
            for thread_key in bucket.drain(..count) {
                let entry = entries.get_mut(&thread_key).expect("registered waiter");
                detach_waiter(waiters, thread_key, &mut entry.waiting_tokens);
                entry.deadline = None;
                entry.outcome = Some(WaitResult::Woken);
                cpus |= 1u64 << entry.cpu;
            }
            if !bucket.is_empty() { waiters.insert(key, bucket); }
        }
        for cpu in 0..self.cpus {
            if cpus & (1u64 << cpu) != 0 {
                self.notify_cpu(cpu);
            }
        }
        count
    }
    /// Publish runnable work after its owner/metadata lock is released. Idle
    /// checks this epoch even when an early notification has already arrived.
    pub fn notify_cpu(&self, cpu:usize) {
        assert!(cpu < self.cpus, "unknown CPU");
        self.epochs[cpu].try_update(Ordering::Release, Ordering::Relaxed, |n| n.checked_add(1)).expect("wake epoch exhausted");
        self.notify.notify(cpu);
    }
    /// Called only by the home scheduler while its local slot is Waiting.
    /// Wake and timeout arbitrate against the same current registration.
    pub(crate) fn result(&self, id: ThreadId, now: u64) -> Option<WaitResult> {
        let State { entries, waiters, .. } = &mut *self.state.lock();
        let entry = entries.get_mut(&id.get()).expect("registered thread");
        if !entry.waiting_tokens.is_empty() && entry.deadline.is_some_and(|d| d <= now) {
            detach_waiter(waiters, id.get(), &mut entry.waiting_tokens);
            entry.deadline = None;
            entry.outcome = Some(WaitResult::TimedOut);
        }
        entry.outcome.take()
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
        for thread in [c, a, b] { domain.park(thread, &token, None, 0, &mut || true).unwrap(); }
        assert_eq!(domain.wake_n(&token, 0), 0);
        assert_eq!(domain.wake_n(&token, 2), 2);
        assert_eq!(domain.result(c, 0), Some(WaitResult::Woken));
        assert_eq!(domain.result(a, 0), Some(WaitResult::Woken));
        assert_eq!(domain.result(b, 0), None);
        assert_eq!(domain.epoch(0), 1);
        assert_eq!(domain.wake_n(&token, 2), 1);
        assert_eq!(domain.result(b, 0), Some(WaitResult::Woken));
    }
    #[test]
    fn park_any_wakes_on_first_signaled_token_and_cleans_up_others() {
        let domain = WaitDomain::new(1, 1, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
        let thread = id();
        domain.register(thread, 0).unwrap();
        let a = WaitToken::new().unwrap();
        let b = WaitToken::new().unwrap();
        let tokens = [&a, &b, &b];
        assert_eq!(domain.park_any(thread, &[], None, 0, &mut || true), Err(WaitResult::Changed));
        domain.park_any(thread, &tokens, Some(1), 0, &mut || true).unwrap();
        assert_eq!(domain.wake(&b, true), 1);
        assert_eq!(domain.wake(&a, true), 0);
        assert_eq!(domain.result(thread, 1), Some(WaitResult::Woken));
        domain.park_any(thread, &tokens, Some(2), 1, &mut || true).unwrap();
        assert_eq!(domain.result(thread, 2), Some(WaitResult::TimedOut));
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
        assert_eq!(domain.park(a, &token, None, 0, &mut || false), Err(WaitResult::Changed));
        domain.park(a, &token, Some(10), 0, &mut || true).unwrap();
        domain.park(b, &token, Some(10), 0, &mut || true).unwrap();
        assert_eq!(domain.wake(&token, false), 1);
        assert_eq!(domain.result(a, 10), Some(WaitResult::Woken));
        assert_eq!(domain.result(b, 10), Some(WaitResult::TimedOut));
        assert_eq!(domain.wake(&token, true), 0);
        assert_eq!(signals.0.load(Ordering::Acquire), 2);
        assert_eq!(domain.epoch(1), 1);
        assert_eq!(domain.epoch(3), 0);
        domain.park(a, &token, None, 11, &mut || true).unwrap();
        assert_eq!(domain.result(a, 100), None);
        assert_eq!(domain.wake(&token, true), 1);
        assert_eq!(domain.result(a, 101), Some(WaitResult::Woken));
        domain.unregister(a); domain.unregister(b);
        domain.register(id(), 2).unwrap();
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
            let outcome = domain.park(owner, &token, None, 0, &mut || epoch.load(Ordering::Acquire) < round);
            barrier.wait();
            match outcome {
                Ok(()) => assert_eq!(domain.result(owner, 0), Some(WaitResult::Woken)),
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
        let parked = domain.park(owner, &token, None, 0, &mut || {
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
        if domain.result(owner, 0) == Some(WaitResult::Woken) {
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
            domain.result(owner, 0) == Some(WaitResult::Woken)
        } else { false };
        if !progress { // model cleanup only, not part of the observed protocol
            domain.wake(&token, true);
            assert_eq!(domain.result(owner, 0), Some(WaitResult::Woken));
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
}
