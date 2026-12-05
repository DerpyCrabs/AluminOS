//! Serialized, whole-context x86 TLB shootdown protocol (ADR0116).
//! Hardware admission is deliberately separate: this module grants no CR3/IPI
//! authority. All admitted CPUs share one root and remain online for its life.
//! Never weaken publication/ack ordering just because an x86 test runs on TSO.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
const CAPACITY: usize = 64;

static DIAG_BUSY: AtomicBool = AtomicBool::new(false);
static DIAG_EPOCH: AtomicU64 = AtomicU64::new(0);
static DIAG_UNACKED: AtomicU64 = AtomicU64::new(0);

#[cfg(not(test))]
pub(crate) fn diag_state() -> (bool, u64, u64) {
    (
        DIAG_BUSY.load(Ordering::Relaxed),
        DIAG_EPOCH.load(Ordering::Relaxed),
        DIAG_UNACKED.load(Ordering::Relaxed),
    )
}

/// The architecture adapter must authenticate CPU identity and perform a full
/// local translation invalidation, including any global translations admitted
/// by the root policy. IRQ service must not take the mapping owner's lock.
pub(crate) trait Backend {
    fn invalidate_local(&self, cpu: usize);
    /// Range-scoped local invalidation (e.g. `invlpg` for small 4 KiB ranges)
    /// used only when `cpu` is already caught up to the previous global epoch.
    /// Defaults to full local invalidation.
    fn invalidate_local_range(&self, cpu: usize) {
        self.invalidate_local(cpu);
    }
    fn notify(&self, cpu: usize);
    /// Return true when `cpu` is parked in idle with lazy TLB invalidation
    /// armed (it will reload CR3 on wakeup if `epoch != acknowledged[cpu]`).
    fn is_lazy(&self, _cpu: usize) -> bool {
        false
    }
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
    #[cfg(test)]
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
    #[cfg(test)]
    pub(crate) fn flush(&self, current: usize, budget: usize, backend: &impl Backend) {
        self.flush_masked(current, u64::MAX, budget, backend);
    }
    /// Like `flush`, but restricts remote invalidation to CPUs present in
    /// `target_mask`. Callers may pass a narrow `target_mask` ONLY for live
    /// present->present permission updates where CPUs outside `target_mask` are
    /// proven never to hold translations for the affected VA range (and flush
    /// locally before joining the mask). Unmaps/decommits/retires MUST pass
    /// `u64::MAX`.
    pub(crate) fn flush_masked(
        &self,
        current: usize,
        target_mask: u64,
        budget: usize,
        backend: &impl Backend,
    ) {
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
        let valid_mask = if self.count >= 64 {
            u64::MAX
        } else {
            (1u64 << self.count) - 1
        };
        let peer_mask = (target_mask & valid_mask) & !(1u64 << current);
        if target_mask != u64::MAX && peer_mask == 0 {
            // Sole participating CPU in a scoped mask: invalidate locally
            // without bumping the global epoch or sending any remote NMI.
            backend.invalidate_local_range(current);
            self.busy.store(false, Ordering::Release);
            return;
        }
        let prev_epoch = self.epoch.load(Ordering::Acquire);
        let Some(epoch) = prev_epoch.checked_add(1) else {
            backend.fatal("shootdown epoch exhausted");
        };
        let caught_up = self.acknowledged[current].load(Ordering::Acquire) == prev_epoch;
        // Publishes the owner's descriptor writes to every destination handler.
        // SeqCst pairs with idle CPUs' SeqCst lazy-flag transition (Dekker).
        DIAG_BUSY.store(true, Ordering::Relaxed);
        DIAG_EPOCH.store(epoch, Ordering::Relaxed);
        self.epoch.store(epoch, Ordering::SeqCst);
        if caught_up {
            backend.invalidate_local_range(current);
        } else {
            backend.invalidate_local(current);
        }
        self.acknowledged[current].store(epoch, Ordering::Release);
        let mut awaited = [false; CAPACITY];
        let mut awaited_mask = 0u64;
        for cpu in 0..self.count {
            let bit = 1u64 << cpu;
            if (peer_mask & bit) != 0 && !backend.is_lazy(cpu) {
                awaited[cpu] = true;
                awaited_mask |= bit;
                backend.notify(cpu);
            }
        }
        DIAG_UNACKED.store(awaited_mask, Ordering::Relaxed);
        for attempt in 0..=budget {
            let mut unacked = 0u64;
            for cpu in 0..self.count {
                if awaited[cpu]
                    && self.acknowledged[cpu].load(Ordering::Acquire) != epoch
                    && !backend.is_lazy(cpu)
                {
                    unacked |= 1u64 << cpu;
                }
            }
            DIAG_UNACKED.store(unacked, Ordering::Relaxed);
            if unacked == 0 {
                DIAG_BUSY.store(false, Ordering::Relaxed);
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

    #[test]
    fn lazy_idle_cpus_skip_nmi_until_wakeup() {
        use core::sync::atomic::AtomicUsize;
        struct LazyModel<'a> {
            protocol: &'a Shootdown,
            lazy: [AtomicBool; 4],
            notified: [AtomicUsize; 4],
            flushed: [AtomicUsize; 4],
        }
        impl Backend for LazyModel<'_> {
            fn invalidate_local(&self, cpu: usize) {
                self.flushed[cpu].fetch_add(1, Ordering::Relaxed);
            }
            fn notify(&self, cpu: usize) {
                self.notified[cpu].fetch_add(1, Ordering::Relaxed);
                self.protocol.service(cpu, self);
            }
            fn is_lazy(&self, cpu: usize) -> bool {
                self.lazy[cpu].load(Ordering::SeqCst)
            }
            fn poll(&self) {}
            fn fatal(&self, reason: &'static str) -> ! {
                panic!("{reason}")
            }
        }
        let protocol = Shootdown::new(4);
        let model = LazyModel {
            protocol: &protocol,
            lazy: [
                AtomicBool::new(false),
                AtomicBool::new(true),
                AtomicBool::new(false),
                AtomicBool::new(true),
            ],
            notified: [const { AtomicUsize::new(0) }; 4],
            flushed: [const { AtomicUsize::new(0) }; 4],
        };
        protocol.flush(0, 10, &model);
        assert_eq!(model.notified[1].load(Ordering::Relaxed), 0);
        assert_eq!(model.notified[2].load(Ordering::Relaxed), 1);
        assert_eq!(model.notified[3].load(Ordering::Relaxed), 0);
        assert_eq!(model.flushed[0].load(Ordering::Relaxed), 1);
        assert_eq!(model.flushed[2].load(Ordering::Relaxed), 1);
        assert_eq!(model.flushed[1].load(Ordering::Relaxed), 0);
        // Simulate lazy CPU 1 waking up and checking epoch vs ack.
        model.lazy[1].store(false, Ordering::SeqCst);
        let (ep, ack) = protocol.slots(1);
        assert_ne!(ack.load(Ordering::Acquire), ep.load(Ordering::SeqCst));
        protocol.service(1, &model);
        assert_eq!(ack.load(Ordering::Acquire), ep.load(Ordering::SeqCst));
        assert_eq!(model.flushed[1].load(Ordering::Relaxed), 1);
    }

    #[test]
    fn masked_flush_skips_unmasked_cpus_and_uses_range_invalidation() {
        use core::sync::atomic::AtomicUsize;
        struct MaskModel<'a> {
            protocol: &'a Shootdown,
            lazy: [AtomicBool; 4],
            notified: [AtomicUsize; 4],
            full_flushed: [AtomicUsize; 4],
            range_flushed: [AtomicUsize; 4],
        }
        impl Backend for MaskModel<'_> {
            fn invalidate_local(&self, cpu: usize) {
                self.full_flushed[cpu].fetch_add(1, Ordering::Relaxed);
            }
            fn invalidate_local_range(&self, cpu: usize) {
                self.range_flushed[cpu].fetch_add(1, Ordering::Relaxed);
            }
            fn notify(&self, cpu: usize) {
                self.notified[cpu].fetch_add(1, Ordering::Relaxed);
                self.protocol.service(cpu, self);
            }
            fn is_lazy(&self, cpu: usize) -> bool {
                self.lazy[cpu].load(Ordering::SeqCst)
            }
            fn poll(&self) {}
            fn fatal(&self, reason: &'static str) -> ! {
                panic!("{reason}")
            }
        }
        let protocol = Shootdown::new(4);
        let model = MaskModel {
            protocol: &protocol,
            lazy: [
                AtomicBool::new(false), // CPU 0 awake (host)
                AtomicBool::new(false), // CPU 1 awake (non-participant)
                AtomicBool::new(false), // CPU 2 awake (Win64 main)
                AtomicBool::new(true),  // CPU 3 lazy (Win64 worker)
            ],
            notified: [const { AtomicUsize::new(0) }; 4],
            full_flushed: [const { AtomicUsize::new(0) }; 4],
            range_flushed: [const { AtomicUsize::new(0) }; 4],
        };
        // Sole CPU 2 in mask: zero epoch bump, zero NMI, range invalidation only.
        protocol.flush_masked(2, 1u64 << 2, 10, &model);
        assert_eq!(protocol.epoch.load(Ordering::Acquire), 0);
        assert_eq!(model.range_flushed[2].load(Ordering::Relaxed), 1);
        assert_eq!(model.full_flushed[2].load(Ordering::Relaxed), 0);
        for cpu in 0..4 {
            assert_eq!(model.notified[cpu].load(Ordering::Relaxed), 0);
        }
        // Mask {2, 3} where 3 is lazy and 0, 1 are awake: bumps epoch for lazy CPU 3,
        // sends ZERO NMIs to CPU 0/1/3, and uses range invalidation on caught-up CPU 2.
        protocol.flush_masked(2, (1u64 << 2) | (1u64 << 3), 10, &model);
        assert_eq!(protocol.epoch.load(Ordering::Acquire), 1);
        assert_eq!(model.range_flushed[2].load(Ordering::Relaxed), 2);
        assert_eq!(model.full_flushed[2].load(Ordering::Relaxed), 0);
        for cpu in 0..4 {
            assert_eq!(model.notified[cpu].load(Ordering::Relaxed), 0);
        }
        // Now CPU 0 (which lagged epoch 1) runs a full flush: must fall back to full
        // invalidate_local on CPU 0 and notify awake peers 1 and 2 (not lazy 3).
        protocol.flush(0, 10, &model);
        assert_eq!(protocol.epoch.load(Ordering::Acquire), 2);
        assert_eq!(model.full_flushed[0].load(Ordering::Relaxed), 1);
        assert_eq!(model.range_flushed[0].load(Ordering::Relaxed), 0);
        assert_eq!(model.notified[1].load(Ordering::Relaxed), 1);
        assert_eq!(model.notified[2].load(Ordering::Relaxed), 1);
        assert_eq!(model.notified[3].load(Ordering::Relaxed), 0);
    }
}
