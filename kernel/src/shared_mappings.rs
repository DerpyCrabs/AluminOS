//! One serialized table owner for both architectural mapping adapters (ADR0116).
//! No CPU identity, IRQ instructions, descriptor format or invalidation policy.
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error<E> {
    Poisoned,
    Operation(E),
}
#[derive(Clone, Copy)]
pub(crate) enum Event {
    Contended,
    Acquired,
}
pub(crate) struct SharedMappings<T> {
    value: UnsafeCell<T>,
    locked: AtomicBool,
    poisoned: AtomicBool,
    metrics: [AtomicU64; 7],
    table_pages: AtomicU64,
    table_capacity: AtomicU64,
    extent_count: AtomicU64,
    extent_capacity: AtomicU64,
}
// SAFETY: data access is exclusively through the unsafe local transaction API;
// safe methods expose atomic metrics only. No blanket Send qualification: a
// non-Send retained architectural owner must still be destroyed on its home.
unsafe impl<T> Sync for SharedMappings<T> {}
impl<T> SharedMappings<T> {
    /// # Safety
    /// Consume the unique permanent table/arena/journal owner, with no surviving
    /// mutable alias. Every later transaction must authenticate local execution
    /// and complete architectural retirement before returning backing.
    pub(crate) unsafe fn new(value: T) -> Self {
        Self {
            value: UnsafeCell::new(value),
            locked: AtomicBool::new(false),
            poisoned: AtomicBool::new(false),
            metrics: [const { AtomicU64::new(0) }; 7],
            table_pages: AtomicU64::new(0),
            table_capacity: AtomicU64::new(0),
            extent_count: AtomicU64::new(0),
            extent_capacity: AtomicU64::new(0),
        }
    }
    pub(crate) fn metrics(&self) -> [u64; 7] {
        core::array::from_fn(|i| self.metrics[i].load(Ordering::Acquire))
    }
    pub(crate) fn add_blocks(&self, count: u64) {
        self.metrics[6].fetch_add(count, Ordering::Relaxed);
    }
    #[allow(dead_code)]
    pub(crate) fn set_table_pages(&self, count: usize) {
        self.table_pages.store(count as u64, Ordering::Release);
    }
    #[allow(dead_code)]
    pub(crate) fn table_pages(&self) -> usize {
        self.table_pages.load(Ordering::Acquire) as usize
    }
    #[allow(dead_code)]
    pub(crate) fn set_table_capacity(&self, capacity: usize) {
        self.table_capacity.store(capacity as u64, Ordering::Release);
    }
    #[allow(dead_code)]
    pub(crate) fn table_capacity(&self) -> usize {
        self.table_capacity.load(Ordering::Acquire) as usize
    }
    #[allow(dead_code)]
    pub(crate) fn set_extent_stats(&self, count: usize, capacity: usize) {
        self.extent_count.store(count as u64, Ordering::Release);
        self.extent_capacity.store(capacity as u64, Ordering::Release);
    }
    #[allow(dead_code)]
    pub(crate) fn extent_stats(&self) -> (usize, usize) {
        (
            self.extent_count.load(Ordering::Acquire) as usize,
            self.extent_capacity.load(Ordering::Acquire) as usize,
        )
    }
    /// # Safety
    /// Caller holds an authenticated CPU-local mapping boundary for the whole
    /// call, including lock wait, and restores it only after this returns. Peer
    /// invalidation must make progress under that boundary. The private operation
    /// must not expose owner references/CPU-local internals, reenter, switch tasks,
    /// or unwind across partial publication. No IRQ/foreign caller is admitted.
    #[cfg(test)]
    pub(crate) unsafe fn with_local<R, E>(
        &self,
        ticks: fn() -> u64,
        operation: impl FnOnce(&mut T) -> Result<R, E>,
    ) -> Result<R, Error<E>> {
        // SAFETY: same caller contract, no observer or extra boundary behavior.
        unsafe { self.with_events(ticks, |_| {}, operation) }
    }
    /// As with_local; the native observer must be bounded, nonallocating and
    /// nonreentrant. It never receives owner data or grants mapping authority.
    #[cfg(test)]
    pub(crate) unsafe fn with_events<R, E>(
        &self,
        ticks: fn() -> u64,
        event: fn(Event),
        operation: impl FnOnce(&mut T) -> Result<R, E>,
    ) -> Result<R, Error<E>> {
        // SAFETY: same transaction contract. Every operation error poisons the owner.
        unsafe { self.with_events_checked(ticks, event, |_| true, operation) }
    }
    /// Same safety contract as with_events. The classifier may admit further
    /// transactions only if the failed operation left the owner consistent.
    pub(crate) unsafe fn with_events_checked<R, E>(
        &self,
        ticks: fn() -> u64,
        event: fn(Event),
        is_fatal: fn(&E) -> bool,
        operation: impl FnOnce(&mut T) -> Result<R, E>,
    ) -> Result<R, Error<E>> {
        let start = ticks();
        let mut contended = false;
        // Acquire/Release is mandatory on x86 too. Metrics' relaxed accesses do
        // not publish state or grant ownership; never use them as a ready flag.
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            if !contended {
                event(Event::Contended);
            }
            contended = true;
            core::hint::spin_loop();
        }
        let acquired = ticks();
        event(Event::Acquired);
        let unlock = Unlock(&self.locked);
        if self.poisoned.load(Ordering::Acquire) {
            return Err(Error::Poisoned);
        }
        // SAFETY: exclusive lock and caller's authenticated local boundary;
        // no mutable reference exists outside this private operation.
        let result = operation(unsafe { &mut *self.value.get() });
        if let Err(ref err) = result {
            if is_fatal(err) {
                self.poisoned.store(true, Ordering::Release);
            }
        }
        let held = ticks().wrapping_sub(acquired);
        let waited = acquired.wrapping_sub(start);
        self.metrics[0].fetch_add(1, Ordering::Relaxed);
        self.metrics[1].fetch_add(contended as u64, Ordering::Relaxed);
        self.metrics[2].fetch_add(waited, Ordering::Relaxed);
        self.metrics[3].fetch_add(held, Ordering::Relaxed);
        self.metrics[4].fetch_max(waited, Ordering::Relaxed);
        self.metrics[5].fetch_max(held, Ordering::Relaxed);
        drop(unlock);
        result.map_err(Error::Operation)
    }
}
struct Unlock<'a>(&'a AtomicBool);
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};
    fn clock() -> u64 {
        0
    }
    #[test]
    fn concurrent_owners_serialize_mutation_and_never_release_before_completion() {
        // SAFETY: host model, owned numeric state, no architectural resources.
        let owner = Arc::new(unsafe { SharedMappings::new(0usize) });
        let entered = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let owner = owner.clone();
                let entered = entered.clone();
                scope.spawn(move || {
                    for _ in 0..1000 {
                        // SAFETY: ordinary Send numeric model, no CPU-local objects
                        // or external references; the same production lock is used.
                        unsafe {
                            owner.with_local(clock, |value| -> Result<(), &'static str> {
                                assert_eq!(entered.fetch_add(1, Ordering::AcqRel), 0);
                                let old = *value;
                                std::thread::yield_now();
                                *value = old + 1;
                                assert_eq!(entered.fetch_sub(1, Ordering::AcqRel), 1);
                                Ok(())
                            })
                        }
                        .unwrap();
                    }
                });
            }
        });
        // SAFETY: all model threads joined; no owner reference escapes.
        assert_eq!(
            unsafe { owner.with_local(clock, |value| Ok::<_, &'static str>(*value)) },
            Ok(4000)
        );
        assert_eq!(owner.metrics()[0], 4001);
        owner.add_blocks(2);
        owner.add_blocks(3);
        assert_eq!(owner.metrics()[6], 5);
    }
    #[test]
    fn recoverable_error_does_not_poison_subsequent_transactions() {
        // SAFETY: single-threaded host model with no hardware or escaping references.
        unsafe {
            let owner = SharedMappings::new(7);
            assert_eq!(owner.with_events_checked(clock, |_| {}, |_| false, |_| Err::<(), _>("retry")),
                Err(Error::Operation("retry")));
            assert_eq!(owner.with_local(clock, |value| Ok::<_, ()>(*value)), Ok(7));
            assert_eq!(owner.with_events_checked(clock, |_| {}, |_| true, |_| Err::<(), _>("fatal")),
                Err(Error::Operation("fatal")));
            assert_eq!(owner.with_local(clock, |_| Ok::<_, ()>(())), Err(Error::Poisoned));
        }
    }
    #[test]
    fn failed_publication_quarantines_every_later_transaction() {
        // SAFETY: owned host numeric model; no hardware or CPU-local resources.
        let owner = unsafe { SharedMappings::new(0usize) };
        // SAFETY: identical single-threaded model scope, no escaping reference.
        assert_eq!(
            unsafe {
                owner.with_local(clock, |value| {
                    *value = 1;
                    Err::<(), _>("partial publication")
                })
            },
            Err(Error::Operation("partial publication"))
        );
        let mut entered = false;
        // SAFETY: identical scope; poison must prevent entry into this closure.
        assert_eq!(
            unsafe {
                owner.with_local(clock, |_| {
                    entered = true;
                    Ok::<_, &'static str>(())
                })
            },
            Err(Error::Poisoned)
        );
        assert!(!entered);
    }
}
