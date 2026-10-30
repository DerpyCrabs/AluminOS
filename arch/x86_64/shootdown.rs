//! Serialized, whole-context x86 TLB shootdown protocol (ADR0116).
//! Hardware admission is deliberately separate: this module grants no CR3/IPI
//! authority. All admitted CPUs share one root and remain online for its life.
//! Never weaken publication/ack ordering just because an x86 test runs on TSO.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
const CAPACITY: usize = 64;

/// The architecture adapter must authenticate CPU identity and perform a full
/// local translation invalidation, including any global translations admitted
/// by the root policy. IRQ service must not take the mapping owner's lock.
pub(crate) trait Backend {
    fn invalidate_local(&self, cpu: usize);
    fn notify(&self, cpu: usize);
    /// Bounded poll point; tests may force a vCPU interleaving here.
    fn poll(&self);
    /// Terminal fail-stop, with backing and mapping owner retained forever.
    fn fatal(&self, reason: &'static str) -> !;
}
pub(crate) struct Shootdown {
    count: usize,
    busy: AtomicBool,
    epoch: AtomicU64,
    acknowledged: [AtomicU64; CAPACITY],
}
impl Shootdown {
    pub(crate) const fn new(count: usize) -> Self {
        assert!(count > 0 && count <= CAPACITY);
        Self {
            count,
            busy: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            acknowledged: [const { AtomicU64::new(0) }; CAPACITY],
        }
    }
    /// Permanent atomics used by the counter-only architectural NMI entry.
    /// Addresses confer no interrupt or root authority; admission retains this
    /// protocol for every handler's lifetime. The handler implements the same
    /// Acquire request / completed invalidation / Release ACK sequence as service.
    pub(crate) fn slots(&self, cpu: usize) -> (&AtomicU64, &AtomicU64) {
        assert!(cpu < self.count);
        (&self.epoch, &self.acknowledged[cpu])
    }
    /// Called by the authenticated destination's bounded IPI handler. No locks,
    /// allocation, scheduler access or foreign callbacks. Local IRQ serialization
    /// must exclude two handlers servicing this same CPU simultaneously.
    pub(crate) fn service(&self, cpu: usize, backend: &impl Backend) {
        assert!(cpu < self.count);
        let epoch = self.epoch.load(Ordering::Acquire);
        if self.acknowledged[cpu].load(Ordering::Acquire) == epoch {
            return;
        }
        backend.invalidate_local(cpu);
        // The invalidation and its architectural completion precede retirement.
        self.acknowledged[cpu].store(epoch, Ordering::Release);
    }
    /// Called inside the single SharedMappings publication transaction after
    /// breaking old descriptors and before make/reuse/backing retirement. All
    /// possible translation holders participate, including the initiating CPU.
    /// The adapter must keep remote IPI service possible even when a remote CPU
    /// waits for the mapping lock with ordinary device IRQs masked.
    pub(crate) fn flush(&self, current: usize, budget: usize, backend: &impl Backend) {
        if current >= self.count || budget == 0 {
            backend.fatal("invalid shootdown admission");
        }
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            backend.fatal("overlapping shootdown transaction");
        }
        let Some(epoch) = self.epoch.load(Ordering::Acquire).checked_add(1) else {
            backend.fatal("shootdown epoch exhausted");
        };
        // Publishes the owner's descriptor writes to every destination handler.
        self.epoch.store(epoch, Ordering::Release);
        self.service(current, backend);
        for cpu in 0..self.count {
            if cpu != current {
                backend.notify(cpu);
            }
        }
        for attempt in 0..=budget {
            if self.acknowledged[..self.count]
                .iter()
                .all(|ack| ack.load(Ordering::Acquire) == epoch)
            {
                self.busy.store(false, Ordering::Release);
                return;
            }
            if attempt == budget {
                break;
            }
            backend.poll();
        }
        // Never release serialization or return backing on a missing peer ACK.
        backend.fatal("TLB shootdown acknowledgement timeout");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
    };
    struct Model<'a> {
        protocol: &'a Shootdown,
        cached: RefCell<Vec<bool>>,
        pending: RefCell<Vec<usize>>,
        skip: Option<usize>,
        dishonest: bool,
        polls: Cell<usize>,
    }
    impl<'a> Model<'a> {
        fn new(protocol: &'a Shootdown) -> Self {
            Self {
                protocol,
                cached: RefCell::new(vec![true; protocol.count]),
                pending: RefCell::new(Vec::new()),
                skip: None,
                dishonest: false,
                polls: Cell::new(0),
            }
        }
    }
    impl Backend for Model<'_> {
        fn invalidate_local(&self, cpu: usize) {
            if !(self.dishonest && self.skip == Some(cpu)) {
                self.cached.borrow_mut()[cpu] = false;
            }
        }
        fn notify(&self, cpu: usize) {
            self.pending.borrow_mut().push(cpu);
        }
        fn poll(&self) {
            self.polls.set(self.polls.get() + 1);
            let next = self.pending.borrow_mut().pop();
            if let Some(cpu) = next {
                if self.skip != Some(cpu) || self.dishonest {
                    self.protocol.service(cpu, self);
                }
            }
        }
        fn fatal(&self, reason: &'static str) -> ! {
            panic!("{reason}")
        }
    }
    #[test]
    fn every_home_can_initiate_and_coalesced_duplicate_ipis_are_harmless() {
        for count in [1, 4, 64] {
            let protocol = Shootdown::new(count);
            let model = Model::new(&protocol);
            for current in 0..count {
                model.cached.borrow_mut().fill(true);
                protocol.flush(current, count + 1, &model);
                assert!(model.cached.borrow().iter().all(|cached| !*cached));
                for cpu in 0..count {
                    protocol.service(cpu, &model);
                }
                assert_eq!(protocol.epoch.load(Ordering::Acquire), current as u64 + 1);
            }
        }
    }
    #[test]
    fn final_permitted_poll_can_complete_the_transaction() {
        let protocol = Shootdown::new(4);
        let model = Model::new(&protocol);
        protocol.flush(0, 3, &model);
        assert_eq!(model.polls.get(), 3);
        assert!(!protocol.busy.load(Ordering::Acquire));
        assert!(model.cached.borrow().iter().all(|cached| !*cached));
    }
    #[test]
    fn skipped_destination_is_fatal_and_does_not_unlock_retirement() {
        let protocol = Shootdown::new(4);
        let mut model = Model::new(&protocol);
        model.skip = Some(2);
        let backing_retired = Cell::new(false);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                protocol.flush(0, 8, &model);
                backing_retired.set(true);
            }))
            .is_err()
        );
        assert!(!backing_retired.get());
        assert!(model.cached.borrow()[2]);
        assert!(protocol.busy.load(Ordering::Acquire));
        assert_eq!(model.polls.get(), 8);
    }
    #[test]
    fn stale_ack_from_previous_unmap_cannot_retire_the_next_backing() {
        let protocol = Shootdown::new(4);
        let mut model = Model::new(&protocol);
        protocol.flush(0, 8, &model);
        model.cached.borrow_mut().fill(true);
        model.skip = Some(3);
        assert!(catch_unwind(AssertUnwindSafe(|| protocol.flush(1, 8, &model))).is_err());
        assert_eq!(protocol.acknowledged[3].load(Ordering::Acquire), 1);
        assert_eq!(protocol.epoch.load(Ordering::Acquire), 2);
    }
    #[test]
    fn negative_translation_gate_detects_ack_without_invalidation() {
        let protocol = Shootdown::new(4);
        let mut model = Model::new(&protocol);
        model.skip = Some(2);
        model.dishonest = true;
        protocol.flush(0, 8, &model);
        // This is why actual fault-on-every-CPU guest evidence is mandatory:
        // an ACK-only gate cannot detect a defective architectural backend.
        assert!(!model.cached.borrow().iter().all(|cached| !*cached));
        assert!(model.cached.borrow()[2]);
    }
    #[test]
    fn invalid_admission_overlap_and_epoch_wrap_fail_closed() {
        let protocol = Shootdown::new(4);
        let model = Model::new(&protocol);
        for (cpu, budget) in [(4, 8), (0, 0)] {
            assert!(
                catch_unwind(AssertUnwindSafe(|| protocol.flush(cpu, budget, &model))).is_err()
            );
            assert!(!protocol.busy.load(Ordering::Acquire));
        }
        protocol.epoch.store(u64::MAX, Ordering::Release);
        assert!(catch_unwind(AssertUnwindSafe(|| protocol.flush(0, 8, &model))).is_err());
        assert!(protocol.busy.load(Ordering::Acquire));
        assert!(catch_unwind(AssertUnwindSafe(|| protocol.flush(0, 8, &model))).is_err());
        assert_eq!(protocol.epoch.load(Ordering::Acquire), u64::MAX);
        assert!(model.pending.borrow().is_empty());
    }
    #[test]
    fn real_host_threads_observe_descriptor_publication_before_acknowledging() {
        use std::sync::{Arc, atomic::AtomicUsize};
        struct Concurrent {
            protocol: Shootdown,
            descriptor: AtomicUsize,
            observed: [AtomicUsize; 4],
            stop: AtomicBool,
        }
        impl Backend for Concurrent {
            fn invalidate_local(&self, cpu: usize) {
                self.observed[cpu]
                    .store(self.descriptor.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            fn notify(&self, _: usize) {}
            fn poll(&self) {
                std::thread::yield_now();
            }
            fn fatal(&self, reason: &'static str) -> ! {
                panic!("{reason}")
            }
        }
        let state = Arc::new(Concurrent {
            protocol: Shootdown::new(4),
            descriptor: AtomicUsize::new(0),
            observed: [const { AtomicUsize::new(0) }; 4],
            stop: AtomicBool::new(false),
        });
        std::thread::scope(|scope| {
            for cpu in 1..4 {
                let state = state.clone();
                scope.spawn(move || {
                    while !state.stop.load(Ordering::Acquire) {
                        state.protocol.service(cpu, state.as_ref());
                        std::thread::yield_now();
                    }
                });
            }
            struct StopOnExit<'a>(&'a AtomicBool);
            impl Drop for StopOnExit<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _stop = StopOnExit(&state.stop);
            for generation in 1..=1000 {
                state.descriptor.store(generation, Ordering::Relaxed);
                state.protocol.flush(0, 1_000_000, state.as_ref());
                for observed in &state.observed {
                    assert_eq!(observed.load(Ordering::Relaxed), generation);
                }
            }
        });
    }
}
