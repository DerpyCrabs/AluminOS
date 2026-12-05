#![forbid(unsafe_code)]
//! Lock-free snapshots, per-CPU EEVDF steal queues, zombie return inbox,
//! kick coalescing, and lock-hierarchy assertions for migratable tasks.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};

use crate::{
    context,
    eevdf::RunQueue,
    entity::{flags, SchedClass, SchedEntity},
    topology::{AtomicCpuSnapshot, CpuSnapshot},
    wait::WaitDomain,
    DispatchTime, SendTask, Stack, State, TaskCpuClock, TaskObservation, ThreadId, Tls, WaitResult,
};

/// Cache-line padded wrapper to prevent false sharing between per-CPU runqueues.
#[repr(align(64))]
struct CachePadded<T>(T);

/// Debug lock-hierarchy levels (strictly ascending; never nest equal or lower):
/// - L1: `Core` (owner-private scheduler state)
/// - L2: Single CPU's `RunQueue` mutex (never hold two RQ locks at once)
/// - L3: `WaitDomain` mutex
/// - L4: Per-CPU zombie/pending inbox mutex
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum LockLevel {
    Core = 1,
    RunQueue = 2,
    WaitDomain = 3,
    Inbox = 4,
}

#[cfg(test)]
pub(crate) mod lock_check {
    extern crate std;
    use super::LockLevel;
    use core::cell::Cell;

    std::thread_local! {
        static HELD_MASK: Cell<u8> = const { Cell::new(0) };
        static IRQ_MASK_DEPTH: Cell<usize> = const { Cell::new(0) };
        static REQUIRE_IRQ_MASK: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) struct LevelGuard(u8);
    pub(crate) struct IrqCheckGuard(bool);

    pub(crate) fn mask_enter() {
        IRQ_MASK_DEPTH.with(|d| d.set(d.get() + 1));
    }

    pub(crate) fn mask_exit() {
        IRQ_MASK_DEPTH.with(|d| {
            let cur = d.get();
            assert!(cur > 0, "unbalanced Host::restore in lock_check");
            d.set(cur - 1);
        });
    }

    pub(crate) fn irq_mask_depth() -> usize {
        IRQ_MASK_DEPTH.with(Cell::get)
    }

    /// Enforce that every Level 2/3/4 lock (`RunQueue`, `WaitDomain`, `Inbox`)
    /// acquired in this scope is protected by `Host::disable()`.
    pub(crate) fn require_irq_masked() -> IrqCheckGuard {
        let prev = REQUIRE_IRQ_MASK.with(|r| r.replace(true));
        IrqCheckGuard(prev)
    }

    impl Drop for IrqCheckGuard {
        fn drop(&mut self) {
            REQUIRE_IRQ_MASK.with(|r| r.set(self.0));
        }
    }

    pub(crate) fn enter(level: LockLevel) -> LevelGuard {
        if REQUIRE_IRQ_MASK.with(Cell::get) && !matches!(level, LockLevel::Core) {
            assert!(
                IRQ_MASK_DEPTH.with(Cell::get) > 0,
                "IRQ mask violation: acquired {:?} lock with IRQs enabled (self-deadlock risk with IRQ preemption tail)",
                level
            );
        }
        let bit = 1u8 << (level as u8);
        let prev = HELD_MASK.with(Cell::get);
        // Reject same-level nesting (e.g., acquiring two RQ locks simultaneously)
        // and any inversion (acquiring a lower level while holding a higher one).
        assert!(
            prev & bit == 0,
            "lock hierarchy violation: nested lock at level {:?} (held mask {:#x})",
            level,
            prev
        );
        let higher_mask = !((bit << 1).wrapping_sub(1));
        assert!(
            prev & higher_mask == 0,
            "lock hierarchy inversion: acquiring {:?} while holding higher lock (held mask {:#x})",
            level,
            prev
        );
        HELD_MASK.with(|m| m.set(prev | bit));
        LevelGuard(bit)
    }

    impl Drop for LevelGuard {
        fn drop(&mut self) {
            HELD_MASK.with(|m| m.set(m.get() & !self.0));
        }
    }
}

#[cfg(not(test))]
pub(crate) mod lock_check {
    use super::LockLevel;
    pub(crate) struct LevelGuard;
    #[inline(always)]
    pub(crate) fn enter(_level: LockLevel) -> LevelGuard {
        LevelGuard
    }
}

/// Owned, `Send` execution state for a migratable task.
///
/// Safety invariant (enforced structurally by the type system, zero `unsafe impl Send`):
/// Every field is naturally `Send` (`SendTask`, `Stack + Send`, `Tls + Send`,
/// `Context` plain arrays, `Arc<WaitDomain>`, `&'static TaskObservation`).
pub(crate) struct MSlot {
    pub(crate) observation: Option<&'static TaskObservation>,
    pub(crate) dispatch_time: DispatchTime,
    pub(crate) cpu_clock: Option<Arc<TaskCpuClock>>,
    pub(crate) entity: SchedEntity,
    pub(crate) last_account_ns: u64,
    pub(crate) yielded: bool,
    pub(crate) id: ThreadId,
    pub(crate) lifecycle_home: usize,
    pub(crate) tag: u32,
    pub(crate) state: State,
    pub(crate) context: context::Context,
    pub(crate) task: Box<SendTask<'static>>,
    pub(crate) _stack: Box<dyn Stack + Send + 'static>,
    pub(crate) stack_bounds: (usize, usize),
    pub(crate) _tls: Box<dyn Tls + Send + 'static>,
    pub(crate) wake: WaitResult,
    pub(crate) shared_wait: bool,
    pub(crate) preemption_tail: bool,
    pub(crate) domain: Arc<WaitDomain>,
}

impl MSlot {
    #[inline]
    pub(crate) fn set_state(&mut self, state: State) {
        self.state = state;
        if let Some(observer) = self.observation {
            observer.publish(state);
        }
    }
}

impl Drop for MSlot {
    fn drop(&mut self) {
        self.domain.unregister(self.id);
    }
}

/// Entry stored in a CPU's shared EEVDF steal runqueue.
///
/// Pinned entries store only the index into the owning CPU's private `Core.slots`
/// and are never stolen by peers. Migratable entries transfer full ownership of
/// a Ready, non-running `Box<MSlot>`.
pub(crate) enum RqItem {
    Pinned(usize),
    Mig(Box<MSlot>),
}

// Compile-time proof that MSlot and RqItem are naturally Send with zero unsafe.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<MSlot>();
    assert_send::<RqItem>();
};

/// Diagnostics snapshot of cross-CPU migration activity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MigrationStats {
    pub migrations: u64,
    pub steals: u64,
    pub kicks: u64,
    pub kicks_coalesced: u64,
}

struct CpuQueues {
    rq: spin::Mutex<RunQueue<RqItem>>,
    snapshot: AtomicCpuSnapshot,
    zombies: spin::Mutex<Vec<Box<MSlot>>>,
    zombie_count: AtomicUsize,
    kick_pending: AtomicBool,
    #[allow(dead_code)]
    pull_req: AtomicU64,
    cap_cur: AtomicUsize,
}

impl CpuQueues {
    fn new() -> Self {
        Self {
            rq: spin::Mutex::new(RunQueue::with_capacity(0)),
            snapshot: AtomicCpuSnapshot::new(1024),
            zombies: spin::Mutex::new(Vec::new()),
            zombie_count: AtomicUsize::new(0),
            kick_pending: AtomicBool::new(false),
            pull_req: AtomicU64::new(0),
            cap_cur: AtomicUsize::new(1024),
        }
    }
}

/// Type-erased, host-independent cross-CPU queues owned by `Homes<H>` and shared
/// with every installed `Scheduler` via `Arc<SharedQueues>`.
pub(crate) struct SharedQueues {
    cpus: usize,
    current_cpu: fn() -> Option<usize>,
    schedulers: [AtomicPtr<()>; 64],
    slots: [CachePadded<CpuQueues>; 64],
    domain: Arc<WaitDomain>,
    migration_enabled: AtomicBool,
    migrations: AtomicU64,
    steals: AtomicU64,
    kicks: AtomicU64,
    kicks_coalesced: AtomicU64,
}

impl SharedQueues {
    pub(crate) fn new(
        cpus: usize,
        capacity: usize,
        domain: Arc<WaitDomain>,
        current_cpu: fn() -> Option<usize>,
    ) -> Self {
        let rq_cap = domain.capacity().max(capacity);
        let slots: [CachePadded<CpuQueues>; 64] = core::array::from_fn(|i| {
            let mut q = CpuQueues::new();
            if i < cpus {
                *q.rq.get_mut() = RunQueue::with_capacity(rq_cap);
                *q.zombies.get_mut() = Vec::with_capacity(capacity);
            }
            CachePadded(q)
        });
        Self {
            cpus,
            current_cpu,
            schedulers: [const { AtomicPtr::new(core::ptr::null_mut()) }; 64],
            slots,
            domain,
            // Disabled until every online CPU has completed boot uniformity checks.
            migration_enabled: AtomicBool::new(false),
            migrations: AtomicU64::new(0),
            steals: AtomicU64::new(0),
            kicks: AtomicU64::new(0),
            kicks_coalesced: AtomicU64::new(0),
        }
    }

    #[inline]
    pub(crate) fn cpu_count(&self) -> usize {
        self.cpus
    }

    #[inline]
    pub(crate) fn current_cpu(&self) -> Option<usize> {
        (self.current_cpu)().filter(|&c| c < self.cpus)
    }

    pub(crate) fn install_scheduler(&self, cpu: usize, ptr: *mut ()) {
        assert!(cpu < self.cpus, "CPU out of range");
        self.schedulers[cpu].store(ptr, Ordering::Release);
    }

    #[inline]
    pub(crate) fn current_scheduler_ptr(&self) -> Option<*const ()> {
        let cpu = self.current_cpu()?;
        let ptr = self.schedulers[cpu].load(Ordering::Acquire);
        (!ptr.is_null()).then_some(ptr.cast_const())
    }

    #[inline]
    pub(crate) fn set_migration_enabled(&self, enabled: bool) {
        self.migration_enabled.store(enabled, Ordering::Release);
    }

    #[inline]
    pub(crate) fn migration_enabled(&self) -> bool {
        self.migration_enabled.load(Ordering::Acquire)
    }

    #[inline]
    pub(crate) fn set_cpu_capacity(&self, cpu: usize, cap: u16) {
        if cpu < self.cpus {
            self.slots[cpu].0.cap_cur.store(usize::from(cap), Ordering::Release);
        }
    }

    #[inline]
    pub(crate) fn cpu_capacity(&self, cpu: usize) -> u16 {
        if cpu < self.cpus {
            self.slots[cpu].0.cap_cur.load(Ordering::Acquire) as u16
        } else {
            1024
        }
    }

    /// Acquire CPU `cpu`'s runqueue lock (Level 2), run `f`, refresh snapshot, and release.
    pub(crate) fn with_rq<R>(
        &self,
        cpu: usize,
        now_ns: u64,
        f: impl FnOnce(&mut RunQueue<RqItem>) -> R,
    ) -> R {
        assert!(cpu < self.cpus, "CPU out of range");
        let _lvl = lock_check::enter(LockLevel::RunQueue);
        let slot = &self.slots[cpu].0;
        let mut rq = slot.rq.lock();
        let res = f(&mut rq);
        let snap = build_snapshot(&rq, slot.cap_cur.load(Ordering::Relaxed) as u16, now_ns);
        slot.snapshot.store(snap);
        res
    }

    /// Lock-free snapshot read for placement and steal victim selection.
    #[inline]
    pub(crate) fn load_snapshot(&self, cpu: usize) -> CpuSnapshot {
        self.slots[cpu].0.snapshot.load()
    }

    /// Coalesced cross-CPU kick: at most one notification per dispatcher entry.
    pub(crate) fn kick_cpu(&self, cpu: usize) {
        if cpu >= self.cpus {
            return;
        }
        if !self.slots[cpu].0.kick_pending.swap(true, Ordering::AcqRel) {
            self.kicks.fetch_add(1, Ordering::Relaxed);
            self.domain.notify_cpu(cpu);
        } else {
            self.kicks_coalesced.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Clear coalesced kick flag on dispatcher entry.
    #[inline]
    pub(crate) fn clear_kick(&self, cpu: usize) {
        if cpu < self.cpus {
            self.slots[cpu].0.kick_pending.store(false, Ordering::Release);
        }
    }

    /// Request cooperative up-migration from `victim_cpu` toward `requester_cpu`.
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn request_pull(&self, victim_cpu: usize, requester_cpu: usize) {
        if victim_cpu < self.cpus && requester_cpu < 64 {
            self.slots[victim_cpu]
                .0
                .pull_req
                .fetch_or(1u64 << requester_cpu, Ordering::Release);
        }
    }

    /// Consume pending up-migration request bitmask on `cpu`.
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn take_pull_req(&self, cpu: usize) -> u64 {
        if cpu < self.cpus {
            self.slots[cpu].0.pull_req.swap(0, Ordering::AcqRel)
        } else {
            0
        }
    }

    /// Push a finished migratable task back to its `lifecycle_home` zombie inbox.
    pub(crate) fn push_zombie(&self, lifecycle_home: usize, mslot: Box<MSlot>) {
        assert!(lifecycle_home < self.cpus, "invalid lifecycle_home");
        {
            let _lvl = lock_check::enter(LockLevel::Inbox);
            let slot = &self.slots[lifecycle_home].0;
            let mut zombies = slot.zombies.lock();
            zombies.push(mslot);
            slot.zombie_count.store(zombies.len(), Ordering::Release);
        }
        self.kick_cpu(lifecycle_home);
    }

    /// Fast lock-free check whether returned zombies are waiting for `cpu`.
    #[inline]
    pub(crate) fn has_zombies(&self, cpu: usize) -> bool {
        cpu < self.cpus && self.slots[cpu].0.zombie_count.load(Ordering::Acquire) != 0
    }

    /// Drain all returned zombies for `lifecycle_home`.
    pub(crate) fn take_zombies(&self, lifecycle_home: usize) -> Vec<Box<MSlot>> {
        if !self.has_zombies(lifecycle_home) {
            return Vec::new();
        }
        let _lvl = lock_check::enter(LockLevel::Inbox);
        let slot = &self.slots[lifecycle_home].0;
        let mut zombies = slot.zombies.lock();
        let drained = core::mem::take(&mut *zombies);
        slot.zombie_count.store(0, Ordering::Release);
        drained
    }

    /// Enqueue a migratable task onto `target_cpu` and optionally kick it if idle
    /// or if the newly queued entity should preempt `target_cpu`'s current task.
    pub(crate) fn enqueue_mig_on(
        &self,
        target_cpu: usize,
        mslot: Box<MSlot>,
        now_ns: u64,
        caller_cpu: Option<usize>,
    ) -> bool {
        let entity = mslot.entity;
        let (should_kick, preempt) = self.with_rq(target_cpu, now_ns, |rq| {
            let was_idle = rq.curr().is_none();
            let preempt = rq.enqueue_and_check_preempt(RqItem::Mig(mslot), entity, true, now_ns);
            (was_idle || preempt, preempt)
        });
        if should_kick && caller_cpu != Some(target_cpu) {
            self.kick_cpu(target_cpu);
        }
        preempt
    }

    /// Non-blocking `try_lock` work-steal from `victim_cpu` for `thief_cpu`.
    /// Never holds two RQ locks simultaneously.
    pub(crate) fn try_steal_from(
        &self,
        victim_cpu: usize,
        thief_cpu: usize,
        prefer_misfit: bool,
        now_ns: u64,
    ) -> Option<(Box<MSlot>, SchedEntity)> {
        if !self.migration_enabled()
            || victim_cpu == thief_cpu
            || victim_cpu >= self.cpus
            || thief_cpu >= self.cpus
        {
            return None;
        }
        let _lvl = lock_check::enter(LockLevel::RunQueue);
        let victim = &self.slots[victim_cpu].0;
        let mut rq = victim.rq.try_lock()?;
        let stolen = rq.steal_migratable(thief_cpu, prefer_misfit, now_ns)?;
        let snap = build_snapshot(&rq, victim.cap_cur.load(Ordering::Relaxed) as u16, now_ns);
        victim.snapshot.store(snap);
        drop(rq);
        drop(_lvl);
        match stolen {
            (RqItem::Mig(mut mslot), entity) => {
                mslot.entity = entity;
                self.steals.fetch_add(1, Ordering::Relaxed);
                Some((mslot, entity))
            }
            (RqItem::Pinned(_), _) => {
                unreachable!("steal_migratable must never return a Pinned entry");
            }
        }
    }

    /// Idle work-stealing scan: find the best peer with queued migratable work,
    /// steal one task via `try_lock`, and install it into `thief_cpu`'s runqueue.
    pub(crate) fn try_steal_idle(&self, thief_cpu: usize, now_ns: u64) -> bool {
        if !self.migration_enabled() || thief_cpu >= self.cpus || self.cpus <= 1 {
            return false;
        }
        let thief_cap = self.cpu_capacity(thief_cpu);
        // Prefer victims with misfit tasks (when thief has higher capacity), then
        // highest number of queued migratable tasks.
        let mut best: Option<(usize, bool, u8, u16)> = None;
        for cpu in 0..self.cpus {
            if cpu == thief_cpu {
                continue;
            }
            let snap = self.load_snapshot(cpu);
            if snap.nr_queued_mig == 0 {
                continue;
            }
            let prefer_misfit = snap.misfit_util > 0 && thief_cap > snap.cap_cur;
            let score = (prefer_misfit, snap.nr_queued_mig, snap.util_sum);
            if best.is_none_or(|(_, bm, bn, bu)| score > (bm, bn, bu)) {
                best = Some((cpu, prefer_misfit, snap.nr_queued_mig, snap.util_sum));
            }
        }
        let Some((victim_cpu, prefer_misfit, _, _)) = best else {
            return false;
        };
        let Some((mslot, entity)) = self.try_steal_from(victim_cpu, thief_cpu, prefer_misfit, now_ns)
        else {
            return false;
        };
        self.with_rq(thief_cpu, now_ns, |rq| {
            rq.enqueue(RqItem::Mig(mslot), entity, true);
        });
        true
    }

    #[inline]
    pub(crate) fn record_migration(&self) {
        self.migrations.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn stats(&self) -> MigrationStats {
        MigrationStats {
            migrations: self.migrations.load(Ordering::Relaxed),
            steals: self.steals.load(Ordering::Relaxed),
            kicks: self.kicks.load(Ordering::Relaxed),
            kicks_coalesced: self.kicks_coalesced.load(Ordering::Relaxed),
        }
    }
}

fn build_snapshot(rq: &RunQueue<RqItem>, cap_cur: u16, now_ns: u64) -> CpuSnapshot {
    let curr = rq.curr();
    let idle = curr.is_none() && rq.is_empty();
    let nr_queued = rq.len();
    let nr_running = (nr_queued + usize::from(curr.is_some())).min(u8::MAX as usize) as u8;
    let nr_queued_mig = rq.nr_queued_migratable().min(u8::MAX as usize) as u8;
    let curr_class = curr.map_or(SchedClass::Idle, SchedEntity::sched_class);
    let curr_boosted = curr.is_some_and(|c| c.is_boosted(now_ns));
    let misfit_util = curr
        .filter(|c| (c.flags & flags::MISFIT) != 0)
        .map_or(0, |c| c.effective_util(now_ns));
    CpuSnapshot {
        nr_running,
        nr_queued_mig,
        idle,
        curr_class: curr_class as u8,
        curr_boosted,
        util_sum: rq.util_sum(now_ns),
        misfit_util,
        cap_cur,
        seq: 0,
    }
}
