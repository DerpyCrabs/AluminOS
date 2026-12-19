//! Cross-CPU condition arbitration; execution contexts remain home-CPU owned.
#![forbid(unsafe_code)]
use crate::{Error, ThreadId, TransferLease, WaitResult, WaitToken};
use alloc::{collections::BTreeMap, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

/// Bounded native CPU notification, invoked after the domain lock is released.
/// Implementations must not block, allocate, dispatch, unwind or call foreign code.
pub trait Notify: Send + Sync {
    fn notify(&self, cpu: usize);
    /// A native publisher can supply its own epoch, advanced by notify before the IPI.
    fn wake_epoch(&self) -> Option<fn(usize) -> u64> {
        None
    }
    fn runqueue(&self) -> Option<&'static dyn crate::eevdf::RunQueueOps> {
        None
    }
    fn begin_transfer(&self, _cpu: usize) -> Result<Option<TransferLease>, Error> {
        Ok(None)
    }
}

use crate::{entity::SchedEntity, sc_ffi as sc, topology::Topology};

// The two system slots are shared by independent parallel test fixtures.
#[cfg(test)]
mod pool {
    extern crate std;
    use std::sync::{Condvar, Mutex};
    pub static LOCK: Mutex<()> = Mutex::new(());
    pub static AVAILABLE: Condvar = Condvar::new();
}

#[derive(Default)]
struct Registration {
    home: usize,
    cpu: usize,
    generation: u64,
    ticket: u64,
}

impl Registration {
    fn release(&self, domain: u64, tid: u64) {
        let task = sc::sc_task(domain, tid, 0);
        match task.state {
            sc::RUNNING => {
                let a = sc::sc_finish(
                    domain,
                    task.cpu,
                    self.ticket,
                    sc::ScTime::default(),
                    sc::SLEEP,
                    0,
                );
                assert_eq!(a.status, 0);
            }
            sc::READY => assert_eq!(sc::sc_remove(domain, tid, 0).status, 0),
            _ => {}
        }
        if self.generation != 0 {
            sc::sc_poll(domain, tid, self.cpu, self.generation, 0, false, true);
        }
        assert!(sc::sc_release(
            domain,
            tid,
            self.home,
            task.state == sc::ZOMBIE
        ));
    }
}

pub struct WaitDomain {
    capacity: usize,
    cpus: usize,
    id: AtomicU64,
    tasks: spin::Mutex<BTreeMap<u64, Registration>>,
    ranks: spin::Once<Vec<u16>>,
    pub(crate) migration: core::sync::atomic::AtomicBool,
    epochs: Vec<AtomicU64>,
    native_epoch: Option<fn(usize) -> u64>,
    notify: Arc<dyn Notify>,
}

impl Drop for WaitDomain {
    fn drop(&mut self) {
        self.close();
    }
}

impl WaitDomain {
    pub fn new(capacity: usize, cpus: usize, notify: Arc<dyn Notify>) -> Result<Arc<Self>, Error> {
        if !(1..=sc::LIMIT).contains(&capacity) || !(1..=64).contains(&cpus) {
            return Err(Error::Capacity);
        }
        Ok(Arc::new(Self {
            capacity,
            cpus,
            id: AtomicU64::new(0),
            tasks: spin::Mutex::new(BTreeMap::new()),
            ranks: spin::Once::new(),
            migration: core::sync::atomic::AtomicBool::new(false),
            epochs: (0..cpus).map(|_| AtomicU64::new(0)).collect(),
            native_epoch: notify.wake_epoch(),
            notify,
        }))
    }
    pub fn cpu_count(&self) -> usize {
        self.cpus
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub(crate) fn begin_transfer(&self, cpu: usize) -> Result<Option<TransferLease>, Error> {
        self.notify.begin_transfer(cpu)
    }
    pub(crate) fn configure(&self, topo: &Topology) {
        if topo.cpu_count() == self.cpus {
            self.ranks
                .call_once(|| (0..self.cpus).map(|c| topo.cpu(c).itmt_rank).collect());
        }
    }

    pub(crate) fn active(&self) -> u64 {
        self.id.load(Ordering::Acquire)
    }

    // Delay admission until first use so boot can supply the CPU ranks.
    fn open(&self) -> Result<u64, Error> {
        if self.active() != 0 {
            return Ok(self.active());
        }
        let _tasks = self.tasks.lock();
        if self.active() != 0 {
            return Ok(self.active());
        }
        let cfg = sc::ScConfig {
            cpus: self.cpus,
            capacity: self.capacity,
            per_home: self.capacity,
            combined: self.notify.runqueue().is_some(),
        };
        let ranks = self.ranks.get().map_or(&[][..], Vec::as_slice);
        #[cfg(test)]
        let mut guard = pool::LOCK.lock().unwrap();
        loop {
            let id = sc::sc_open(cfg, ranks);
            if id != 0 {
                self.id.store(id, Ordering::Release);
                sc::sc_migration(id, self.migration.load(Ordering::Acquire));
                return Ok(id);
            }
            #[cfg(not(test))]
            return Err(Error::Capacity);
            #[cfg(test)]
            {
                guard = pool::AVAILABLE.wait(guard).unwrap();
            }
        }
    }
    pub(crate) fn core_id(&self) -> u64 {
        self.open().expect("scheduler domain capacity")
    }
    pub(crate) fn close(&self) {
        let mut tasks = self.tasks.lock();
        let id = self.id.swap(0, Ordering::AcqRel);
        if id == 0 {
            return;
        }
        for (&tid, r) in tasks.iter() {
            r.release(id, tid);
        }
        tasks.clear();
        #[cfg(test)]
        let _guard = pool::LOCK.lock().unwrap();
        assert!(sc::sc_close(id));
        #[cfg(test)]
        pool::AVAILABLE.notify_one();
    }
    pub fn epoch(&self, cpu: usize) -> u64 {
        assert!(cpu < self.cpus);
        self.native_epoch.map_or_else(
            || self.epochs[cpu].load(Ordering::Acquire),
            |read| read(cpu),
        )
    }
    pub fn notify_cpu(&self, cpu: usize) {
        assert!(cpu < self.cpus);
        if self.native_epoch.is_none() {
            self.epochs[cpu].fetch_add(1, Ordering::Release);
        }
        self.notify.notify(cpu);
    }
    pub(crate) fn deliver(&self, mut mask: u64) {
        while mask != 0 {
            let cpu = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            self.notify_cpu(cpu);
        }
    }
    #[cfg(test)]
    pub(crate) fn register(&self, id: ThreadId, cpu: usize) -> Result<(), Error> {
        if cpu >= self.cpus {
            return Err(Error::Capacity);
        }
        self.register_entity(
            id.get(),
            SchedEntity::new(crate::entity::Affinity::Pinned(cpu), cpu, 0),
        )
    }
    pub(crate) fn register_entity(&self, tid: u64, e: SchedEntity) -> Result<(), Error> {
        let id = self.open()?;
        let mut tasks = self.tasks.lock();
        match sc::sc_register(id, tid, e.into()) {
            0 => {
                tasks.insert(
                    tid,
                    Registration {
                        home: e.lifecycle_home as usize,
                        ..Default::default()
                    },
                );
                Ok(())
            }
            sc::BUSY => Err(Error::Busy),
            _ => Err(Error::Capacity),
        }
    }
    // A caller can edit a detached entity before resubmitting its payload.
    // Keep the reservation and its storage across this update.
    pub(crate) fn refresh(&self, tid: u64, e: SchedEntity) {
        let mut tasks = self.tasks.lock();
        let r = tasks.get_mut(&tid).expect("registered task");
        let id = self.active();
        assert_eq!(r.generation, 0);
        assert!(sc::sc_release(id, tid, r.home, false));
        assert_eq!(sc::sc_register(id, tid, e.into()), 0);
        r.home = e.lifecycle_home as usize;
    }
    pub(crate) fn set_ticket(&self, tid: u64, ticket: u64) {
        self.tasks
            .lock()
            .get_mut(&tid)
            .expect("registered task")
            .ticket = ticket;
    }
    pub(crate) fn unregister(&self, id: ThreadId) {
        self.release(id.get());
    }
    pub(crate) fn release(&self, tid: u64) {
        let mut tasks = self.tasks.lock();
        if let Some(r) = tasks.remove(&tid) {
            r.release(self.active(), tid);
        }
    }
    pub(crate) fn park(
        &self,
        id: ThreadId,
        cpu: usize,
        token: &WaitToken,
        deadline: Option<u64>,
        now: u64,
        unchanged: &mut dyn FnMut() -> bool,
    ) -> Result<(), WaitResult> {
        self.park_any(id, cpu, &[token], deadline, now, unchanged)
    }
    pub(crate) fn park_any(
        &self,
        id: ThreadId,
        cpu: usize,
        tokens: &[&WaitToken],
        deadline: Option<u64>,
        now: u64,
        unchanged: &mut dyn FnMut() -> bool,
    ) -> Result<(), WaitResult> {
        assert!(cpu < self.cpus);
        if tokens.is_empty() {
            return Err(WaitResult::Changed);
        }
        let mut keys = [0; 64];
        let mut n = 0;
        for token in tokens {
            let key = token.0.get();
            if !keys[..n].contains(&key) {
                if n == keys.len() {
                    return Err(WaitResult::Changed);
                }
                keys[n] = key;
                n += 1;
            }
        }
        let domain = self.core_id();
        loop {
            let p = sc::ScPark {
                observed: sc::sc_observe(domain),
                now,
                deadline: deadline.unwrap_or(0),
                timed: deadline.is_some(),
                unchanged: unchanged(),
            };
            let _lvl = crate::queues::lock_check::enter(crate::queues::LockLevel::WaitDomain);
            let mut tasks = self.tasks.lock();
            let r = tasks.get_mut(&id.get()).expect("registered waiter");
            let w = sc::sc_park(domain, id.get(), cpu, &keys[..n], p);
            match w.status {
                0 => {
                    r.cpu = cpu;
                    r.generation = w.generation;
                    return Ok(());
                }
                sc::RETRY => continue,
                sc::TIMEOUT => return Err(WaitResult::TimedOut),
                sc::CHANGED => return Err(WaitResult::Changed),
                code => panic!("cannot park task ({code})"),
            }
        }
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        self.wake_n(token, if all { usize::MAX } else { 1 })
    }
    pub fn wake_n(&self, token: &WaitToken, max: usize) -> usize {
        self.signal(token.0.get(), max, false)
    }
    pub fn wake_fork(&self, token: &WaitToken) -> usize {
        self.signal(token.0.get(), 1, true)
    }
    pub(crate) fn signal(&self, key: u64, max: usize, fork_reset: bool) -> usize {
        let id = self.active();
        if id == 0 {
            return 0;
        }
        let res = sc::sc_wake(id, key, max, fork_reset);
        self.deliver(res.notify);
        res.count
    }
    pub(crate) fn take_woken(&self, id: ThreadId, cpu: usize) -> Option<WaitResult> {
        self.take_woken_with_hint(id, cpu).map(|r| r.0)
    }
    pub(crate) fn take_woken_with_hint(
        &self,
        id: ThreadId,
        cpu: usize,
    ) -> Option<(WaitResult, bool)> {
        self.poll(id, cpu, 0, false)
    }
    pub(crate) fn result(&self, id: ThreadId, cpu: usize, now: u64) -> Option<WaitResult> {
        self.result_with_hint(id, cpu, now).map(|r| r.0)
    }
    pub(crate) fn result_with_hint(
        &self,
        id: ThreadId,
        cpu: usize,
        now: u64,
    ) -> Option<(WaitResult, bool)> {
        self.poll(id, cpu, now, true)
    }
    pub(crate) fn poll(
        &self,
        id: ThreadId,
        cpu: usize,
        now: u64,
        expire: bool,
    ) -> Option<(WaitResult, bool)> {
        let _lvl = crate::queues::lock_check::enter(crate::queues::LockLevel::WaitDomain);
        let mut tasks = self.tasks.lock();
        let r = tasks.get_mut(&id.get())?;
        if r.generation == 0 {
            return None;
        }
        assert_eq!(r.cpu, cpu, "wait result polled on non-parking CPU");
        let w = sc::sc_poll(
            self.active(),
            id.get(),
            cpu,
            r.generation,
            now,
            expire,
            false,
        );
        let result = match w.status {
            sc::WOKEN => WaitResult::Woken,
            sc::TIMEOUT => WaitResult::TimedOut,
            _ => return None,
        };
        r.generation = 0;
        Some((result, w.fork_reset))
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
    fn drop_recycles_full_domain_including_pending_and_published_waits() {
        for _ in 0..3 {
            let domain = WaitDomain::new(sc::LIMIT, 1, Arc::new(Signals(AtomicU64::new(0)))).unwrap();
            let token = WaitToken::new().unwrap();
            for index in 0..sc::LIMIT {
                let thread = id();
                domain.register(thread, 0).unwrap();
                if index < 2 {
                    domain.park(thread, 0, &token, None, 0, &mut || true).unwrap();
                }
            }
            assert_eq!(domain.register(id(), 0), Err(Error::Capacity));
            assert_eq!(domain.wake(&token, false), 1);
            let handle = domain.active();
            drop(domain);
            assert_eq!(sc::sc_snapshot(handle, 0).cap_cur, 0);
        }
    }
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
