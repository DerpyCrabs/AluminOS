#![forbid(unsafe_code)]
//! Lock-free snapshots, per-CPU EEVDF steal queues, zombie return inbox,
//! kick coalescing, and lock-hierarchy assertions for migratable tasks.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};

use crate::{
    context,
    eevdf::RunQueue,
    entity::{flags, SchedClass, SchedEntity},
    placement::{self, StealAction},
    topology::{AtomicCpuSnapshot, CpuSnapshot, Topology},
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
    pub(crate) vm_cpu_mask: Option<Arc<AtomicU64>>,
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
    // Last even when returned to the lifecycle home as a zombie.
    pub(crate) _lease: Option<crate::TransferLease>,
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
/// Pinned entries store their stable ID and index into the owning CPU's `Core.slots`
/// and are never stolen by peers. Migratable entries transfer full ownership of
/// a Ready, non-running `Box<MSlot>`.
pub(crate) enum RqItem {
    Pinned(usize, ThreadId),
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
    misfit_allowed: AtomicU64,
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
            misfit_allowed: AtomicU64::new(0),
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
    topology: spin::Once<Topology>,
    default_topology: Topology,
    migration_enabled: AtomicBool,
    boost_until_ns: AtomicU64,
    boost_floor: core::sync::atomic::AtomicU16,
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
                let rq = q.rq.get_mut();
                *rq = RunQueue::with_capacity(rq_cap);
                if let Some(ops) = domain.runqueue() {
                    rq.bind(i, ops, |item| match item {
                        RqItem::Pinned(_, id) => id.get(),
                        RqItem::Mig(m) => m.id.get(),
                    });
                }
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
            topology: spin::Once::new(),
            default_topology: Topology::uniform(cpus),
            // Disabled until every online CPU has completed boot uniformity checks.
            migration_enabled: AtomicBool::new(false),
            boost_until_ns: AtomicU64::new(0),
            boost_floor: core::sync::atomic::AtomicU16::new(0),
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
    pub(crate) fn set_topology(&self, topo: Topology) {
        let count = self.cpus.min(topo.cpu_count());
        for cpu in 0..count {
            let cap = topo.cpu(cpu).capacity;
            self.set_cpu_capacity(cpu, cap);
            let mut snap = self.slots[cpu].0.snapshot.load();
            snap.cap_cur = cap;
            self.slots[cpu].0.snapshot.store(snap);
        }
        self.topology.call_once(|| topo);
    }

    #[inline]
    pub(crate) fn topology(&self) -> &Topology {
        self.topology.get().unwrap_or(&self.default_topology)
    }

    #[inline]
    pub(crate) fn max_capacity(&self) -> u16 {
        self.topology().max_capacity()
    }

    /// Arm an interactive foreground boost window (e.g. on keyboard/mouse input)
    /// so waking/running foreground tasks immediately promote to favored P-cores.
    #[inline]
    pub(crate) fn boost_foreground(&self, floor: u16, until_ns: u64) {
        self.boost_floor.store(floor, Ordering::Release);
        let mut cur = self.boost_until_ns.load(Ordering::Acquire);
        while until_ns > cur {
            match self.boost_until_ns.compare_exchange_weak(
                cur,
                until_ns,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(obs) => cur = obs,
            }
        }
    }

    /// Apply any active foreground boost window to `entity` (only for non-Idle Fair tasks).
    #[inline]
    pub(crate) fn apply_foreground_boost(&self, entity: &mut SchedEntity, now_ns: u64) {
        let until = self.boost_until_ns.load(Ordering::Acquire);
        if now_ns < until && entity.sched_class() == SchedClass::Fair {
            let floor = self.boost_floor.load(Ordering::Acquire);
            if floor > 0 && (entity.boost_floor < floor || entity.boost_until_ns < until) {
                entity.apply_boost(floor, until.saturating_sub(now_ns), now_ns);
            }
        }
    }

    /// Select the best target CPU for a migratable task using lock-free snapshots
    /// and hybrid tier placement (`P > E > LP-E`, ITMT favored cores, LP-E packing).
    pub(crate) fn select_target_cpu(
        &self,
        entity: &SchedEntity,
        waker_cpu: usize,
        now_ns: u64,
    ) -> usize {
        if !self.migration_enabled() || !entity.is_migratable() {
            return waker_cpu;
        }
        let mut snaps = [CpuSnapshot::default(); 64];
        for (c, snap) in snaps.iter_mut().take(self.cpus).enumerate() {
            *snap = self.load_snapshot(c);
        }
        placement::select_cpu(entity, self.topology(), &snaps[..self.cpus], waker_cpu, now_ns)
            .unwrap_or(waker_cpu)
    }

    /// Wake at most one idle peer CPU permitted by `allowed` when `excluded_cpu`
    /// has queued migratable work so sleeping CPUs immediately wake and steal.
    pub(crate) fn kick_idle_peer(&self, excluded_cpu: usize, allowed: u64) {
        if !self.migration_enabled() || self.cpus <= 1 {
            return;
        }
        let topo = self.topology();
        let mut best: Option<(usize, u16, u16)> = None;
        for cpu in 0..self.cpus {
            if cpu == excluded_cpu || (allowed & (1u64 << cpu)) == 0 {
                continue;
            }
            let snap = self.load_snapshot(cpu);
            if !snap.idle {
                continue;
            }
            let info = topo.cpu(cpu);
            let key = (info.capacity, info.itmt_rank);
            if best.is_none_or(|(_, bc, br)| key > (bc, br)) {
                best = Some((cpu, info.capacity, info.itmt_rank));
            }
        }
        if let Some((cpu, _, _)) = best {
            self.kick_cpu(cpu);
        }
    }

    /// Fast lock-free check for an idle CPU strictly faster than `src_cpu`
    /// permitted by `allowed` (preferring highest capacity, then highest ITMT rank).
    pub(crate) fn find_idle_faster_cpu(&self, src_cpu: usize, allowed: u64) -> Option<usize> {
        if !self.migration_enabled() || src_cpu >= self.cpus {
            return None;
        }
        let src_cap = self.cpu_capacity(src_cpu);
        if src_cap >= self.max_capacity() {
            return None;
        }
        let topo = self.topology();
        let mut best: Option<(usize, u16, u16)> = None;
        for cpu in 0..self.cpus {
            if cpu == src_cpu || (allowed & (1u64 << cpu)) == 0 {
                continue;
            }
            let cap = self.cpu_capacity(cpu);
            if cap <= src_cap {
                continue;
            }
            if !self.load_snapshot(cpu).idle {
                continue;
            }
            let rank = topo.cpu(cpu).itmt_rank;
            let key = (cap, rank);
            if best.is_none_or(|(_, bc, br)| key > (bc, br)) {
                best = Some((cpu, cap, rank));
            }
        }
        best.map(|(cpu, _, _)| cpu)
    }

    /// Fast lock-free check whether any faster CPU requested cooperative up-migration.
    #[inline]
    pub(crate) fn has_pull_req(&self, cpu: usize) -> bool {
        cpu < self.cpus && self.slots[cpu].0.pull_req.load(Ordering::Acquire) != 0
    }

    /// Choose the highest-capacity target CPU from a pending `pull_req` bitmask
    /// that is allowed by the misfit task and strictly faster than `src_cpu`.
    pub(crate) fn pick_pull_target(
        &self,
        pull_mask: u64,
        allowed: u64,
        src_cpu: usize,
    ) -> Option<usize> {
        let mut cand = pull_mask & allowed & !(1u64 << src_cpu);
        if cand == 0 {
            return None;
        }
        let src_cap = self.cpu_capacity(src_cpu);
        let topo = self.topology();
        let mut best: Option<(usize, bool, u16, u16)> = None;
        while cand != 0 {
            let cpu = cand.trailing_zeros() as usize;
            cand &= cand - 1;
            if cpu >= self.cpus {
                break;
            }
            let cap = self.cpu_capacity(cpu);
            if cap <= src_cap {
                continue;
            }
            let idle = self.load_snapshot(cpu).idle;
            let rank = topo.cpu(cpu).itmt_rank;
            let key = (idle, cap, rank);
            if best.is_none_or(|(_, bi, bc, br)| key > (bi, bc, br)) {
                best = Some((cpu, idle, cap, rank));
            }
        }
        best.map(|(cpu, _, _, _)| cpu)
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
        let (snap, misfit_allowed) =
            build_snapshot(&rq, slot.cap_cur.load(Ordering::Relaxed) as u16, now_ns);
        slot.misfit_allowed.store(misfit_allowed, Ordering::Relaxed);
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
        let allowed = entity.allowed;
        let migratable = entity.is_migratable();
        let (should_kick, preempt, overloaded) = self.with_rq(target_cpu, now_ns, |rq| {
            let was_idle = rq.curr().is_none();
            let preempt = rq.enqueue_and_check_preempt(RqItem::Mig(mslot), entity, true, now_ns);
            let overloaded = !was_idle && rq.nr_queued_migratable() >= 1;
            (was_idle || preempt, preempt, overloaded)
        });
        if should_kick && caller_cpu != Some(target_cpu) {
            self.kick_cpu(target_cpu);
        }
        if overloaded && migratable {
            self.kick_idle_peer(target_cpu, allowed);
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
        let (snap, misfit_allowed) =
            build_snapshot(&rq, victim.cap_cur.load(Ordering::Relaxed) as u16, now_ns);
        victim.misfit_allowed.store(misfit_allowed, Ordering::Relaxed);
        victim.snapshot.store(snap);
        drop(rq);
        drop(_lvl);
        match stolen {
            (RqItem::Mig(mut mslot), entity) => {
                mslot.entity = entity;
                self.steals.fetch_add(1, Ordering::Relaxed);
                Some((mslot, entity))
            }
            (RqItem::Pinned(..), _) => {
                unreachable!("steal_migratable must never return a Pinned entry");
            }
        }
    }

    /// Idle work-stealing & misfit up-migration scan: pick the highest-value
    /// victim via `placement::pick_steal_action` (stealing queued work immediately,
    /// or arming `pull_req` on a slower CPU running a misfit task).
    pub(crate) fn try_steal_idle(&self, thief_cpu: usize, now_ns: u64) -> bool {
        if !self.migration_enabled() || thief_cpu >= self.cpus || self.cpus <= 1 {
            return false;
        }
        let thief_bit = 1u64 << thief_cpu;
        let mut snaps = [CpuSnapshot::default(); 64];
        for (c, snap) in snaps.iter_mut().take(self.cpus).enumerate() {
            let mut s = self.load_snapshot(c);
            if s.misfit_util > 0
                && (self.slots[c].0.misfit_allowed.load(Ordering::Relaxed) & thief_bit) == 0
            {
                s.misfit_util = 0;
            }
            *snap = s;
        }
        let action = placement::pick_steal_action(thief_cpu, self.topology(), &snaps[..self.cpus]);
        match action {
            Some(StealAction::StealQueued { victim_cpu, prefer_misfit }) => {
                let Some((mslot, entity)) =
                    self.try_steal_from(victim_cpu, thief_cpu, prefer_misfit, now_ns)
                else {
                    return false;
                };
                self.with_rq(thief_cpu, now_ns, |rq| {
                    rq.enqueue(RqItem::Mig(mslot), entity, true);
                });
                true
            }
            Some(StealAction::RequestUpMigration { victim_cpu }) => {
                self.request_pull(victim_cpu, thief_cpu);
                self.kick_cpu(victim_cpu);
                false
            }
            None => false,
        }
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

fn build_snapshot(rq: &RunQueue<RqItem>, cap_cur: u16, now_ns: u64) -> (CpuSnapshot, u64) {
    let curr = rq.curr();
    let idle = curr.is_none() && rq.is_empty();
    let nr_queued = rq.len();
    let nr_running = (nr_queued + usize::from(curr.is_some())).min(u8::MAX as usize) as u8;
    let nr_queued_mig = rq.nr_queued_migratable().min(u8::MAX as usize) as u8;
    let curr_class = curr.map_or(SchedClass::Idle, SchedEntity::sched_class);
    let curr_boosted = curr.is_some_and(|c| c.is_boosted(now_ns));
    let misfit_curr = curr.filter(|c| c.is_migratable() && (c.flags & flags::MISFIT) != 0);
    let misfit_util = misfit_curr.map_or(0, |c| c.effective_util(now_ns));
    let misfit_allowed = misfit_curr.map_or(0, |c| c.allowed);
    (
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
        },
        misfit_allowed,
    )
}
