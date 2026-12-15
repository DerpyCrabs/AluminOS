#![forbid(unsafe_code)]
//! Per-CPU EEVDF-lite runqueue with Critical / Fair / Idle classes.
//!
//! Dense linear scan over `Vec<(T, SchedEntity)>` (typically <= 8 runnable tasks
//! per CPU): zero pointer chasing, exact integer eligibility without division,
//! and bounded virtual lag preservation across sleep and cross-CPU migration.

use alloc::vec::Vec;

use crate::entity::{
    calc_delta_fair, flags, SchedClass, SchedEntity, CRITICAL_BUDGET_NS, CRITICAL_WINDOW_NS,
    DEFAULT_SLICE_NS,
};

/// Kernel-provided policy operations. Calls are serialized by the payload
/// queue lock, including peers stealing work or publishing a wakeup.
pub trait RunQueueOps: Sync {
    fn enqueue(&self, cpu: usize, tid: u64, placed: &SchedEntity) -> bool;
    fn pick(&self, cpu: usize, critical_budget: bool) -> u64;
    fn finish(&self, cpu: usize, elapsed_ns: u64, sleep: bool) -> Charge;
}

pub struct Charge {
    pub tid: u64,
    pub runtime: u64,
    pub deadline: u64,
    pub credit: i64,
}

const NATIVE_CAPACITY: usize = 256;

struct Native<T> {
    ops: &'static dyn RunQueueOps,
    cpu: usize,
    id: fn(&T) -> u64,
    running: Option<u64>,
    tick_ns: u64,
    dirty: bool,
}

impl<T> Native<T> {
    fn enqueue(&self, item: &T, entity: &SchedEntity) {
        assert!(self.ops.enqueue(self.cpu, (self.id)(item), entity), "native runqueue admission");
    }

    // The ABI has no arbitrary removal or priority update. Invalidate once
    // under the payload lock, then discard stale IDs before the next pick.
    // These removals charge no runtime and never dispatch a context.
    fn rebuild(&mut self, entries: &[(T, SchedEntity)]) {
        assert!(self.running.is_none());
        loop {
            let tid = self.ops.pick(self.cpu, true);
            if tid == 0 { break; }
            assert_eq!(self.ops.finish(self.cpu, 0, false).tid, tid);
        }
        for (item, entity) in entries {
            self.enqueue(item, entity);
        }
        self.dirty = false;
    }

    fn finish(&mut self, delta: u64, sleep: bool) -> Option<Charge> {
        let tid = self.running.take()?;
        let elapsed = core::mem::take(&mut self.tick_ns).saturating_add(delta);
        let charge = self.ops.finish(self.cpu, elapsed, sleep);
        assert_eq!(charge.tid, tid, "native runqueue completion");
        Some(charge)
    }
}

// Wake placement, stealing and IRQ preemption need a view of the current
// payloads. Derive it once per scan, including any tick projection, without
// maintaining a second set of weighted counters alongside the native queue.
#[derive(Default)]
struct FairSum {
    weighted: u128,
    weight: u64,
}

impl FairSum {
    fn eligible(&self, runtime: u64) -> bool {
        u128::from(runtime) * u128::from(self.weight) <= self.weighted
    }
}

/// Dense per-CPU queue of runnable payloads and the current task's timer state.
pub struct RunQueue<T> {
    entries: Vec<(T, SchedEntity)>,
    native: Option<Native<T>>,
    min_vruntime: u64,
    /// Currently running task's entity (participates in `avg_vruntime` when Fair).
    curr: Option<SchedEntity>,
    /// Start of the current 1 ms Critical-class budget window.
    critical_window_start_ns: u64,
    /// Consumed Critical-class runtime in the current window.
    critical_used_ns: u32,
}

impl<T> RunQueue<T> {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
            native: None,
            min_vruntime: 0,
            curr: None,
            critical_window_start_ns: 0,
            critical_used_ns: 0,
        }
    }

    pub(crate) fn bind(&mut self, cpu: usize, ops: &'static dyn RunQueueOps, id: fn(&T) -> u64) {
        self.native = Some(Native { ops, cpu, id, running: None, tick_ns: 0, dirty: false });
    }

    fn invalidate_ready(&mut self) {
        if let Some(native) = &mut self.native {
            native.dirty = true;
        }
    }

    // After an in-place weight or slice change, the remaining interval
    // starts from the already ticked entity with its new parameters.
    fn replace_running(&mut self, entity: &SchedEntity) {
        let Some(native) = &mut self.native else { return };
        let Some(old) = native.finish(0, false) else { return };
        native.rebuild(&[]);
        assert!(native.ops.enqueue(native.cpu, old.tid, entity));
        assert_eq!(native.ops.pick(native.cpu, true), old.tid);
        native.running = Some(old.tid);
        if self.entries.len() >= NATIVE_CAPACITY {
            native.dirty = true;
        } else {
            for (item, e) in &self.entries {
                native.enqueue(item, e);
            }
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn min_vruntime(&self) -> u64 {
        self.min_vruntime
    }

    #[inline]
    pub fn curr(&self) -> Option<&SchedEntity> {
        self.curr.as_ref()
    }

    #[inline]
    pub fn curr_mut(&mut self) -> Option<&mut SchedEntity> {
        self.curr.as_mut()
    }

    /// Number of queued migratable tasks eligible to be stolen.
    pub fn nr_queued_migratable(&self) -> usize {
        self.entries.iter().filter(|(_, e)| e.is_migratable()).count()
    }

    /// Sum of `effective_util` across queued entries and `curr`.
    pub fn util_sum(&self, now_ns: u64) -> u16 {
        let mut sum = 0u32;
        if let Some(c) = &self.curr {
            sum = sum.saturating_add(u32::from(c.effective_util(now_ns)));
        }
        for (_, e) in &self.entries {
            sum = sum.saturating_add(u32::from(e.effective_util(now_ns)));
        }
        sum.min(u32::from(u16::MAX)) as u16
    }

    fn fair_entities(&self) -> impl Iterator<Item = &SchedEntity> {
        self.curr.iter().chain(self.entries.iter().map(|(_, e)| e))
            .filter(|e| e.sched_class() == SchedClass::Fair)
    }

    fn fair_sum(&self) -> FairSum {
        let mut sum = FairSum::default();
        for e in self.fair_entities() {
            sum.weight += u64::from(e.weight);
            sum.weighted += u128::from(e.vruntime) * u128::from(e.weight);
        }
        sum
    }

    pub fn avg_vruntime(&self) -> u64 {
        let sum = self.fair_sum();
        if sum.weight == 0 { self.min_vruntime }
        else { (sum.weighted / u128::from(sum.weight)) as u64 }
    }

    pub fn is_eligible(&self, vruntime: u64) -> bool {
        self.fair_sum().eligible(vruntime)
    }

    fn update_min_vruntime(&mut self) {
        let lowest = self.fair_entities().map(|e| e.vruntime).min();
        if let Some(lowest) = lowest {
            self.min_vruntime = self.min_vruntime.max(lowest);
        }
    }

    #[inline]
    fn clamp_lag(lag: i64, slice_ns: u32, weight: u32, inv_weight: u32) -> i64 {
        let vslice = calc_delta_fair(slice_ns as u64, weight, inv_weight);
        let limit = (vslice.saturating_mul(2)).max(DEFAULT_SLICE_NS as u64) as i64;
        lag.clamp(-limit, limit)
    }

    /// Place an entity into this runqueue (new task, wakeup, or migrated task).
    ///
    /// - `migrated_or_woken`: if true, renormalizes `vruntime = avg_v - vlag`
    ///   and computes a fresh `deadline = vruntime + vslice`.
    pub fn enqueue(&mut self, item: T, mut entity: SchedEntity, migrated_or_woken: bool) {
        if entity.sched_class() == SchedClass::Fair {
            if migrated_or_woken {
                let avg = self.avg_vruntime();
                let clamped_lag = Self::clamp_lag(
                    entity.vlag,
                    entity.slice_ns,
                    entity.weight,
                    entity.inv_weight,
                );
                entity.vruntime = if clamped_lag >= 0 {
                    avg.saturating_sub(clamped_lag as u64)
                } else {
                    avg.saturating_add(clamped_lag.unsigned_abs())
                };
                entity.deadline = entity.vruntime.saturating_add(entity.vslice());
            } else if entity.deadline <= entity.vruntime {
                entity.deadline = entity.vruntime.saturating_add(entity.vslice());
            }
        }
        if let Some(native) = &mut self.native {
            if self.entries.len() + usize::from(self.curr.is_some()) >= NATIVE_CAPACITY {
                native.dirty = true;
            }
            if !native.dirty {
                native.enqueue(&item, &entity);
            }
        }
        self.entries.push((item, entity));
        self.update_min_vruntime();
    }

    /// Place an entity into this runqueue and report whether the newly placed
    /// entity should preempt `curr` at `now_ns`.
    pub fn enqueue_and_check_preempt(
        &mut self,
        item: T,
        entity: SchedEntity,
        migrated_or_woken: bool,
        now_ns: u64,
    ) -> bool {
        self.enqueue(item, entity, migrated_or_woken);
        let placed = &self.entries.last().expect("just enqueued").1;
        self.should_preempt_curr(placed, now_ns)
    }

    /// Cooperative `yield_now`: relinquish positive virtual lag and push
    /// `entity`'s deadline behind queued Fair peers so a peer runs next
    /// immediately rather than spinning through the rest of `entity`'s slice.
    /// For `Critical` tasks, relinquish the remainder of the current critical
    /// budget window so a spinning RT/Critical waiter cannot priority-invert
    /// and starve a `Fair` lock holder queued on the same CPU.
    pub fn yield_entity(&mut self, entity: &mut SchedEntity, now_ns: u64) {
        if entity.sched_class() == SchedClass::Critical {
            if !self.entries.is_empty() {
                self.critical_window_start_ns = now_ns;
                self.critical_used_ns = CRITICAL_BUDGET_NS;
            }
            return;
        }
        if entity.sched_class() != SchedClass::Fair {
            return;
        }
        let mut min_peer_deadline: Option<u64> = None;
        for (_, e) in &self.entries {
            if e.sched_class() == SchedClass::Fair {
                min_peer_deadline =
                    Some(min_peer_deadline.map_or(e.deadline, |d| d.min(e.deadline)));
            }
        }
        let Some(peer_d) = min_peer_deadline else {
            return;
        };
        let avg = self.avg_vruntime();
        if entity.vruntime < avg {
            entity.vruntime = avg;
        }
        let fresh = entity.vruntime.saturating_add(entity.vslice());
        entity.deadline = fresh.max(peer_d.saturating_add(1));
    }

    /// Update the priority/class of `curr`.
    pub fn update_curr_priority(&mut self, class: SchedClass, nice: i8) {
        let Some(mut c) = self.curr.take() else {
            return;
        };
        let was_fair = c.sched_class() == SchedClass::Fair;
        c.set_class(class, nice);
        if c.sched_class() == SchedClass::Fair {
            if !was_fair {
                c.vruntime = self.avg_vruntime();
            }
            c.deadline = c.vruntime.saturating_add(c.vslice());
        }
        self.replace_running(&c);
        self.curr = Some(c);
        self.update_min_vruntime();
    }

    /// Update the priority/class of a queued entry matching `pred`, keeping
    /// Fair accounting exact. Returns `Some(should_preempt)` if found.
    pub fn update_queued_priority(
        &mut self,
        mut pred: impl FnMut(&T) -> bool,
        class: SchedClass,
        nice: i8,
        now_ns: u64,
    ) -> Option<bool> {
        let idx = self.entries.iter().position(|(item, _)| pred(item))?;
        let mut entity = self.entries[idx].1;
        let was_fair = entity.sched_class() == SchedClass::Fair;
        entity.set_class(class, nice);
        if entity.sched_class() == SchedClass::Fair {
            if !was_fair {
                entity.vruntime = self.avg_vruntime();
            }
            entity.deadline = entity.vruntime.saturating_add(entity.vslice());
        }
        self.invalidate_ready();
        self.entries[idx].1 = entity;
        self.update_min_vruntime();
        Some(self.should_preempt_curr(&entity, now_ns))
    }

    /// Save clamped virtual lag when an entity leaves the runqueue (sleep or steal).
    ///
    /// Voluntary sleepers clamp `vlag >= 0` (preventing sleeper-bonus gaming
    /// while preserving negative debt only for active/migrated preempted tasks?
    /// Actually: clamping `vlag >= 0` on voluntary sleep avoids punishing a sleeper
    /// with negative lag; capping upper lag at `+vslice` prevents sleeper exploits).
    fn compute_saved_lag(&self, entity: &SchedEntity, voluntary_sleep: bool) -> i64 {
        let avg = self.avg_vruntime();
        let raw = (avg as i128) - (entity.vruntime as i128);
        let clamped = Self::clamp_lag(
            raw.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
            entity.slice_ns,
            entity.weight,
            entity.inv_weight,
        );
        if voluntary_sleep {
            // Sleepers keep bounded non-negative lag (0..=vslice) to avoid
            // starvation without enabling unbounded sleeper-bonus hoarding.
            let max_sleep_lag = entity.vslice().max(DEFAULT_SLICE_NS as u64) as i64;
            clamped.clamp(0, max_sleep_lag)
        } else {
            clamped
        }
    }

    fn critical_budget_available(&mut self, now_ns: u64) -> bool {
        if now_ns.saturating_sub(self.critical_window_start_ns) >= CRITICAL_WINDOW_NS {
            self.critical_window_start_ns = now_ns;
            self.critical_used_ns = 0;
        }
        self.critical_used_ns < CRITICAL_BUDGET_NS
    }

    /// Pick the next task to run and install its entity as `curr`.
    pub fn pick_next(&mut self, now_ns: u64) -> Option<(T, SchedEntity)> {
        let critical = self.critical_budget_available(now_ns);
        // Migration can concentrate more than one home's worth of runnable
        // contexts here. Never choose from a truncated set of candidates.
        if let Some(native) = &mut self.native && self.entries.len() <= NATIVE_CAPACITY {
            if native.dirty {
                native.rebuild(&self.entries);
            }
            if self.entries.is_empty() { return None; }
            let tid = native.ops.pick(native.cpu, critical);
            let idx = self.entries.iter().position(|(item, _)| (native.id)(item) == tid)
                .expect("native runqueue selected unknown task");
            let (item, entity) = self.entries.remove(idx);
            native.running = Some(tid);
            self.curr = Some(entity);
            return Some((item, entity));
        }
        if self.entries.is_empty() {
            return None;
        }

        // Standalone schedulers and queues exceeding the native ABI bound.
        if critical {
            if let Some(pos) = self
                .entries
                .iter()
                .position(|(_, e)| e.sched_class() == SchedClass::Critical)
            {
                let (item, entity) = self.entries.remove(pos);
                self.curr = Some(entity);
                return Some((item, entity));
            }
        }

        // 2. Fair class: EEVDF — argmin deadline among eligible, fallback argmin vruntime.
        let sum = self.fair_sum();
        let mut best_eligible: Option<(usize, u64)> = None;
        let mut best_fallback: Option<(usize, u64)> = None;
        for (idx, (_, e)) in self.entries.iter().enumerate() {
            if e.sched_class() != SchedClass::Fair {
                continue;
            }
            if sum.eligible(e.vruntime) {
                if best_eligible.is_none_or(|(_, d)| e.deadline < d) {
                    best_eligible = Some((idx, e.deadline));
                }
            }
            if best_fallback.is_none_or(|(_, v)| e.vruntime < v) {
                best_fallback = Some((idx, e.vruntime));
            }
        }
        if let Some((idx, _)) = best_eligible.or(best_fallback) {
            let (item, entity) = self.entries.swap_remove(idx);
            // Entity stays in Fair accounting while running as `curr`.
            self.curr = Some(entity);
            return Some((item, entity));
        }

        // 3. Idle class (or Critical whose budget just exhausted, fallback FIFO).
        let idx = self
            .entries
            .iter()
            .position(|(_, e)| e.sched_class() == SchedClass::Idle)
            .unwrap_or(0);
        let (item, entity) = self.entries.remove(idx);
        self.curr = Some(entity);
        Some((item, entity))
    }

    fn refresh_slice(&mut self, now: u64) {
        let Some(c) = &mut self.curr else { return };
        let old = c.slice_ns;
        c.refresh_boost(now);
        if c.slice_ns != old {
            let updated = *c;
            self.replace_running(&updated);
        }
    }

    /// Account `delta_ns` of execution for `curr`.
    /// Returns `true` if a reschedule is warranted (`need_resched`).
    pub fn account_curr(
        &mut self,
        delta_ns: u64,
        now_ns: u64,
        cpu_cap: u16,
        freq_scale_q10: u16,
    ) -> bool {
        self.refresh_slice(now_ns);
        if let Some(native) = &mut self.native && native.running.is_some() {
            // IRQ ticks project the running state for timer/preemption only.
            // The native dispatch is charged once, on switch-out.
            native.tick_ns = native.tick_ns.saturating_add(delta_ns);
        }
        self.account(delta_ns, now_ns, cpu_cap, freq_scale_q10, true)
    }

    fn account(
        &mut self,
        delta_ns: u64,
        now_ns: u64,
        cpu_cap: u16,
        freq_scale_q10: u16,
        advance_fair: bool,
    ) -> bool {
        let Some(mut c) = self.curr.take() else { return false; };
        c.util.update(now_ns, true, cpu_cap, freq_scale_q10);
        c.last_ran_ns = now_ns;
        let u_eff = c.effective_util(now_ns);
        if c.util.is_misfit(cpu_cap)
            || (cpu_cap < 1024 && !crate::placement::fits_capacity(u_eff, cpu_cap))
        {
            c.flags |= flags::MISFIT;
        } else {
            c.flags &= !flags::MISFIT;
        }

        let mut need_resched = false;
        match c.sched_class() {
            SchedClass::Critical => {
                if now_ns.saturating_sub(self.critical_window_start_ns) >= CRITICAL_WINDOW_NS {
                    self.critical_window_start_ns = now_ns;
                    self.critical_used_ns = 0;
                }
                self.critical_used_ns = self
                    .critical_used_ns
                    .saturating_add(delta_ns.min(u64::from(u32::MAX)) as u32);
                if self.critical_used_ns >= CRITICAL_BUDGET_NS && !self.entries.is_empty() {
                    need_resched = true;
                }
            }
            SchedClass::Fair if advance_fair => {
                let dv = calc_delta_fair(delta_ns, c.weight, c.inv_weight);
                c.vruntime = c.vruntime.saturating_add(dv);
                if c.vruntime >= c.deadline {
                    c.deadline = c.vruntime.saturating_add(c.vslice());
                    need_resched = !self.entries.is_empty();
                }
            }
            SchedClass::Fair => {}
            SchedClass::Idle => {
                if self
                    .entries
                    .iter()
                    .any(|(_, e)| e.sched_class() != SchedClass::Idle)
                {
                    need_resched = true;
                }
            }
        }
        self.curr = Some(c);
        self.update_min_vruntime();
        if !need_resched {
            need_resched = self.any_queued_should_preempt(now_ns);
        }
        need_resched
    }

    /// Finish running `curr` (called by dispatcher right after context switch out).
    /// Returns the updated entity removed from `curr` and Fair accounting.
    pub fn finish_curr(&mut self, voluntary_sleep: bool) -> Option<SchedEntity> {
        self.finish_dispatch(0, 0, 1024, 1024, voluntary_sleep)
    }

    pub(crate) fn finish_dispatch(
        &mut self, delta: u64, now: u64, cap: u16, freq: u16, voluntary_sleep: bool,
    ) -> Option<SchedEntity> {
        if delta != 0 {
            self.refresh_slice(now);
        }
        let charge = self.native.as_mut().and_then(|n| n.finish(delta, voluntary_sleep));
        if let Some(charge) = &charge {
            let c = self.curr.as_mut().expect("native dispatch without context");
            if c.sched_class() == SchedClass::Fair {
                c.vruntime = charge.runtime;
                c.deadline = charge.deadline;
            }
        }
        if delta != 0 {
            self.account(delta, now, cap, freq, charge.is_none());
        } else if charge.is_some() {
            self.update_min_vruntime();
        }
        let mut c = self.curr?;
        if c.sched_class() == SchedClass::Fair {
            // A steal or priority edit can change the peer set mid-dispatch.
            c.vlag = match charge {
                Some(charge) if self.native.as_ref().is_some_and(|n| !n.dirty) => charge.credit,
                _ => self.compute_saved_lag(&c, voluntary_sleep),
            };
        }
        self.curr = None;
        if voluntary_sleep {
            c.util.on_dequeue();
        }
        self.update_min_vruntime();
        Some(c)
    }

    /// Decide whether a freshly enqueued `woken` entity should preempt `curr`.
    pub fn should_preempt_curr(&self, woken: &SchedEntity, now_ns: u64) -> bool {
        self.preempts(woken, now_ns, &mut None)
    }

    fn preempts(&self, woken: &SchedEntity, now_ns: u64, sum: &mut Option<FairSum>) -> bool {
        let Some(curr) = &self.curr else {
            return false;
        };
        let wc = woken.sched_class();
        let cc = curr.sched_class();
        if wc < cc {
            return true;
        }
        if wc > cc {
            return false;
        }
        if wc != SchedClass::Fair {
            return false;
        }
        if woken.is_boosted(now_ns) && !curr.is_boosted(now_ns) {
            return true;
        }
        woken.deadline < curr.deadline && sum.get_or_insert_with(|| self.fair_sum()).eligible(woken.vruntime)
    }

    pub fn any_queued_should_preempt(&self, now_ns: u64) -> bool {
        let mut sum = None;
        self.entries.iter().any(|(_, e)| self.preempts(e, now_ns, &mut sum))
    }

    /// Compute the remaining time slice (ns) before `curr` hits its virtual deadline
    /// or budget cap, for arming the preemption timer.
    pub fn remaining_slice_ns(&self, now_ns: u64, solo_slice_ns: u64) -> u64 {
        let Some(curr) = &self.curr else {
            return solo_slice_ns;
        };
        if self.entries.is_empty() {
            return solo_slice_ns;
        }
        match curr.sched_class() {
            SchedClass::Critical => {
                let rem = CRITICAL_BUDGET_NS.saturating_sub(self.critical_used_ns);
                u64::from(rem).max(100_000)
            }
            SchedClass::Fair => {
                if curr.vruntime >= curr.deadline {
                    return 250_000; // already overdue; reschedule promptly
                }
                let rem_v = curr.deadline - curr.vruntime;
                // Convert virtual time back to wall time: rem_v * weight / NICE0_WEIGHT.
                let wall = ((rem_v as u128) * (curr.weight as u128) / 1024) as u64;
                let _ = now_ns;
                wall.clamp(250_000, solo_slice_ns)
            }
            SchedClass::Idle => 500_000,
        }
    }

    /// Steal one migratable task allowed to run on `thief_cpu`.
    ///
    /// Prefers misfit tasks first (especially when `prefer_misfit` is true, e.g.
    /// P-core stealing from LP-E), then cache-cold migratable tasks, then any
    /// allowed migratable task. Saves renormalized `vlag` on the stolen entity.
    pub fn steal_migratable(
        &mut self,
        thief_cpu: usize,
        prefer_misfit: bool,
        now_ns: u64,
    ) -> Option<(T, SchedEntity)> {
        if thief_cpu >= 64 || self.entries.is_empty() {
            return None;
        }
        let bit = 1u64 << thief_cpu;
        let mut best: Option<(usize, u8, u64)> = None;
        for (idx, (_, e)) in self.entries.iter().enumerate() {
            if !e.is_migratable() || (e.allowed & bit) == 0 {
                continue;
            }
            let misfit = (e.flags & flags::MISFIT) != 0;
            let hot = e.is_cache_hot(now_ns);
            // Lower rank = higher steal priority.
            let rank = if prefer_misfit && misfit {
                0u8
            } else if misfit {
                1u8
            } else if !hot {
                2u8
            } else {
                3u8
            };
            if best.is_none_or(|(_, br, bd)| (rank, e.deadline) < (br, bd)) {
                best = Some((idx, rank, e.deadline));
            }
        }
        let (idx, _, _) = best?;
        Some(self.remove_ready(idx))
    }

    fn remove_ready(&mut self, idx: usize) -> (T, SchedEntity) {
        self.invalidate_ready();
        let mut entity = self.entries[idx].1;
        if entity.sched_class() == SchedClass::Fair {
            entity.vlag = self.compute_saved_lag(&entity, false);
        }
        let (item, _) = self.entries.swap_remove(idx);
        self.update_min_vruntime();
        (item, entity)
    }

    /// Remove a specific queued entry matching `pred` (e.g. for cancellation/migration).
    pub fn remove_where(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<(T, SchedEntity)> {
        let idx = self.entries.iter().position(|(item, _)| pred(item))?;
        Some(self.remove_ready(idx))
    }
}
