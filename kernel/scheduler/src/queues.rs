#![forbid(unsafe_code)]
//! Lock-free snapshots, per-CPU EEVDF steal queues, zombie return inbox,
//! kick coalescing, and lock-hierarchy assertions for migratable tasks.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};

use crate::{
    DispatchTime, SendTask, Stack, State, TaskCpuClock, TaskObservation, ThreadId, Tls, WaitResult,
    context,
    eevdf::RunQueue,
    entity::{SchedClass, SchedEntity},
    placement, sc_ffi as sc,
    topology::{CpuSnapshot, Topology},
    wait::WaitDomain,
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

struct Inbox {
    zombies: spin::Mutex<Vec<Box<MSlot>>>,
    count: AtomicUsize,
}

pub(crate) struct SharedQueues {
    cpus: usize,
    current_cpu: fn() -> Option<usize>,
    schedulers: [AtomicPtr<()>; 64],
    // Publish payloads before a dispatcher can claim a newly ready ID.
    payloads: spin::Mutex<Vec<RunQueue<RqItem>>>,
    slots: Vec<CachePadded<Inbox>>,
    domain: Arc<WaitDomain>,
    topology: spin::Once<Topology>,
    default_topology: Topology,
    boost_until_ns: AtomicU64,
    boost_floor: core::sync::atomic::AtomicU16,
}
impl SharedQueues {
    pub(crate) fn new(
        cpus: usize,
        capacity: usize,
        domain: Arc<WaitDomain>,
        current_cpu: fn() -> Option<usize>,
    ) -> Self {
        let mobile = Arc::new(spin::Mutex::new(Vec::with_capacity(domain.capacity())));
        let payloads = (0..cpus)
            .map(|cpu| {
                let mut rq = RunQueue::in_domain(
                    capacity,
                    domain.clone(),
                    cpu,
                    Some(|item| match item {
                        RqItem::Pinned(_, id) => id.get(),
                        RqItem::Mig(m) => m.id.get(),
                    }),
                );
                rq.mobile = Some(mobile.clone());
                rq
            })
            .collect();
        Self {
            cpus,
            current_cpu,
            schedulers: [const { AtomicPtr::new(core::ptr::null_mut()) }; 64],
            payloads: spin::Mutex::new(payloads),
            slots: (0..cpus)
                .map(|_| {
                    CachePadded(Inbox {
                        zombies: spin::Mutex::new(Vec::with_capacity(capacity)),
                        count: AtomicUsize::new(0),
                    })
                })
                .collect(),
            domain,
            topology: spin::Once::new(),
            default_topology: Topology::uniform(cpus),
            boost_until_ns: AtomicU64::new(0),
            boost_floor: core::sync::atomic::AtomicU16::new(0),
        }
    }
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
        self.domain.migration.store(enabled, Ordering::Release);
        let id = self.domain.active();
        if id != 0 {
            sc::sc_migration(id, enabled);
        }
    }
    pub(crate) fn migration_enabled(&self) -> bool {
        self.domain.migration.load(Ordering::Acquire)
    }
    pub(crate) fn set_topology(&self, topo: Topology) {
        self.domain.configure(&topo);
        for cpu in 0..self.cpus.min(topo.cpu_count()) {
            self.set_cpu_capacity(cpu, topo.cpu(cpu).capacity);
        }
        self.topology.call_once(|| topo);
    }
    pub(crate) fn topology(&self) -> &Topology {
        self.topology.get().unwrap_or(&self.default_topology)
    }

    /// Arm an interactive foreground boost window (e.g. on keyboard/mouse input)
    /// so waking/running foreground tasks immediately promote to favored P-cores.
    #[inline]
    pub(crate) fn boost_foreground(&self, floor: u16, until_ns: u64) {
        sc::sc_foreground(self.domain.core_id(), floor, until_ns);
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
        placement::select_cpu(
            entity,
            self.topology(),
            &snaps[..self.cpus],
            waker_cpu,
            now_ns,
        )
        .unwrap_or(waker_cpu)
    }

    #[cfg(test)]
    pub(crate) fn has_pull_req(&self, cpu: usize) -> bool {
        self.take_pull_req(cpu) != 0
    }
    #[cfg(test)]
    pub(crate) fn take_pull_req(&self, cpu: usize) -> u64 {
        sc::sc_queue(self.domain.active(), cpu, 0, 0).pull
    }
    #[cfg(test)]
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
            sc::sc_capacity(self.domain.core_id(), cpu, cap, 0);
        }
    }
    pub(crate) fn cpu_capacity(&self, cpu: usize) -> u16 {
        if cpu >= self.cpus {
            return 1024;
        }
        self.load_snapshot(cpu).cap_cur
    }
    pub(crate) fn with_rq<R>(
        &self,
        cpu: usize,
        now_ns: u64,
        f: impl FnOnce(&mut RunQueue<RqItem>) -> R,
    ) -> R {
        let (res, mask) = {
            let _lvl = lock_check::enter(LockLevel::RunQueue);
            let mut queues = self.payloads.lock();
            let rq = &mut queues[cpu];
            rq.now = now_ns;
            let res = f(rq);
            (res, core::mem::take(&mut rq.notify))
        };
        self.domain.deliver(mask);
        res
    }
    pub(crate) fn load_snapshot(&self, cpu: usize) -> CpuSnapshot {
        let id = self.domain.active();
        if id == 0 {
            return CpuSnapshot {
                idle: true,
                curr_class: SchedClass::Idle as u8,
                cap_cur: 1024,
                ..Default::default()
            };
        }
        sc::sc_snapshot(id, cpu).into()
    }
    pub(crate) fn kick_cpu(&self, cpu: usize) {
        if cpu < self.cpus {
            self.domain
                .deliver(sc::sc_kick(self.domain.core_id(), cpu, false));
        }
    }
    pub(crate) fn clear_kick(&self, cpu: usize) {
        let id = self.domain.active();
        if id != 0 {
            sc::sc_kick(id, cpu, true);
        }
    }
    #[cfg(test)]
    pub(crate) fn push_zombie(&self, home: usize, m: Box<MSlot>) {
        assert_eq!(m.lifecycle_home, home);
        self.return_zombie(m, sc::sc_kick(self.domain.core_id(), home, false));
    }
    pub(crate) fn return_zombie(&self, m: Box<MSlot>, mask: u64) {
        let home = m.lifecycle_home;
        {
            let _lvl = lock_check::enter(LockLevel::Inbox);
            let slot = &self.slots[home].0;
            let mut zombies = slot.zombies.lock();
            zombies.push(m);
            slot.count.store(zombies.len(), Ordering::Release);
        }
        self.domain.deliver(mask);
    }
    pub(crate) fn has_zombies(&self, cpu: usize) -> bool {
        cpu < self.cpus && self.slots[cpu].0.count.load(Ordering::Acquire) != 0
    }
    pub(crate) fn take_zombies(&self, home: usize) -> Vec<Box<MSlot>> {
        let _lvl = lock_check::enter(LockLevel::Inbox);
        let slot = &self.slots[home].0;
        let mut zombies = slot.zombies.lock();
        let drained = core::mem::take(&mut *zombies);
        slot.count.store(0, Ordering::Release);
        while sc::sc_zombie(self.domain.active(), home) != 0 {}
        drained
    }
    pub(crate) fn enqueue_mig_on(
        &self,
        cpu: usize,
        m: Box<MSlot>,
        now: u64,
        caller: Option<usize>,
    ) -> bool {
        let e = m.entity;
        let tid = m.id.get();
        self.with_rq(cpu, now, |rq| {
            rq.submit(
                RqItem::Mig(m),
                tid,
                e,
                true,
                now,
                caller.unwrap_or(sc::AUTO),
            )
        })
    }
    pub(crate) fn resume_migrant(&self, m: Box<MSlot>, cpu: usize, now: u64) -> bool {
        // Poll has consumed the wait generation and applied any fork hint.
        // Choose a destination while preserving the task's CPU and pin depth.
        let a = {
            let _lvl = lock_check::enter(LockLevel::RunQueue);
            let mut queues = self.payloads.lock();
            let a = sc::sc_enqueue(self.domain.active(), m.id.get(), sc::AUTO, cpu, now, true);
            assert_eq!(a.status, 0);
            queues[a.cpu].accept(RqItem::Mig(m), a.tid, false, now);
            a
        };
        self.domain.deliver(a.notify);
        a.cpu == cpu && a.preempt
    }
    pub(crate) fn try_steal_idle(&self, cpu: usize, now: u64) -> bool {
        let id = self.domain.active();
        if id == 0 || !self.migration_enabled() || cpu >= self.cpus {
            return false;
        }
        // A steal only changes the selected CPU. The next dispatch claims
        // the retained payload by ID, even after several successive steals.
        let a = sc::sc_steal(id, cpu, sc::AUTO, false, now);
        self.domain.deliver(a.notify);
        a.tid != 0
    }

    pub(crate) fn finish_ready(
        &self,
        cpu: usize,
        time: sc::ScTime,
        item: RqItem,
        yielded: bool,
    ) -> SchedEntity {
        let (a, e) = {
            let _lvl = lock_check::enter(LockLevel::RunQueue);
            let mut queues = self.payloads.lock();
            let (a, e) = queues[cpu]
                .finish(time, if yielded { sc::YIELD } else { sc::REQUEUE }, 0)
                .expect("running task");
            queues[a.cpu].accept(item, a.tid, false, time.now);
            (a, e)
        };
        self.domain.deliver(a.notify);
        e
    }

    // The dispatch already incremented the counter before the host callback.
    #[cfg(test)]
    pub(crate) fn record_migration(&self) {
        debug_assert_ne!(self.domain.active(), 0);
    }
    pub(crate) fn stats(&self) -> MigrationStats {
        let stats = sc::sc_stats(self.domain.active());
        MigrationStats {
            migrations: stats.migrations,
            steals: stats.steals,
            kicks: stats.kicks,
            kicks_coalesced: stats.coalesced,
        }
    }
}
