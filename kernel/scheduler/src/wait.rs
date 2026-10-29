//! Cross-CPU condition arbitration; execution contexts remain home-CPU owned.
#![forbid(unsafe_code)]
use alloc::{sync::Arc, vec::Vec};
use crate::{Error, ThreadId, WaitResult, WaitToken};
use core::sync::atomic::{AtomicU64, Ordering};

/// Bounded native CPU notification, invoked after the domain lock is released.
/// Implementations must not block, allocate, dispatch, unwind or call foreign code.
pub trait Notify: Send + Sync { fn notify(&self, cpu: usize); }
#[derive(Clone, Copy)]
struct Entry {
    id: ThreadId,
    cpu: usize,
    generation: u64,
    waiting: Option<(core::num::NonZeroU64, Option<u64>)>,
    outcome: Option<WaitResult>,
}
pub struct WaitDomain {
    entries: spin::Mutex<Vec<Option<Entry>>>,
    cpus: usize,
    epochs: [AtomicU64; 64],
    notify: Arc<dyn Notify>,
}
impl WaitDomain {
    pub fn new(capacity: usize, cpus: usize, notify: Arc<dyn Notify>) -> Result<Arc<Self>, Error> {
        if capacity == 0 || cpus == 0 || cpus > 64 { return Err(Error::Capacity); }
        let mut entries = Vec::new();
        entries.try_reserve_exact(capacity).map_err(|_| Error::Capacity)?;
        entries.resize(capacity, None);
        Ok(Arc::new(Self { entries: spin::Mutex::new(entries), cpus, epochs: [const { AtomicU64::new(0) }; 64], notify }))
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
        let mut entries = self.entries.lock();
        if entries.iter().flatten().any(|e| e.id == id) { return Err(Error::Busy); }
        let slot = entries.iter_mut().find(|e| e.is_none()).ok_or(Error::Capacity)?;
        *slot = Some(Entry { id, cpu, generation: 0, waiting: None, outcome: None });
        Ok(())
    }
    pub(crate) fn unregister(&self, id: ThreadId) {
        let mut entries = self.entries.lock();
        let slot = entries.iter_mut().find(|e| e.is_some_and(|e| e.id == id)).expect("registered thread");
        let entry = slot.as_ref().unwrap();
        assert!(entry.waiting.is_none() && entry.outcome.is_none(), "join of waiting thread");
        *slot = None;
    }
    pub(crate) fn park(&self, id: ThreadId, token: &WaitToken, deadline: Option<u64>, now: u64,
        unchanged: &mut dyn FnMut() -> bool) -> Result<(), WaitResult> {
        let mut entries = self.entries.lock();
        let entry = entries.iter_mut().flatten().find(|e| e.id == id).expect("registered thread");
        assert!(entry.waiting.is_none() && entry.outcome.is_none(), "duplicate wait registration");
        if !unchanged() { return Err(WaitResult::Changed); }
        if deadline.is_some_and(|d| d <= now) { return Err(WaitResult::TimedOut); }
        entry.generation = entry.generation.checked_add(1).expect("wait generation exhausted");
        entry.waiting = Some((token.0, deadline));
        Ok(())
    }
    pub fn wake(&self, token: &WaitToken, all: bool) -> usize {
        let mut cpus = 0u64;
        let mut count = 0;
        {
            let mut entries = self.entries.lock();
            for entry in entries.iter_mut().flatten() {
                if entry.waiting.is_some_and(|(t, _)| t == token.0) {
                    entry.waiting = None;
                    entry.outcome = Some(WaitResult::Woken);
                    cpus |= 1u64 << entry.cpu;
                    count += 1;
                    if !all { break; }
                }
            }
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
        let mut entries = self.entries.lock();
        let entry = entries.iter_mut().flatten().find(|e| e.id == id).expect("registered thread");
        if entry.waiting.is_some_and(|(_, deadline)| deadline.is_some_and(|d| d <= now)) {
            entry.waiting = None;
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
}
