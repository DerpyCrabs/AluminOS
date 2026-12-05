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

/// Dense per-CPU runqueue holding queued runnable tasks plus the running entity
/// accounting state for exact EEVDF average virtual runtime (`avg_vruntime`).
pub struct RunQueue<T> {
    entries: Vec<(T, SchedEntity)>,
    min_vruntime: u64,
    /// Exact numerator `sum(w_i * (v_i - min_vruntime))` over all Fair entries + curr.
    sum_w_dv: i128,
    /// Exact denominator `sum(w_i)` over all Fair entries + curr.
    sum_w: u64,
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
            min_vruntime: 0,
            sum_w_dv: 0,
            sum_w: 0,
            curr: None,
            critical_window_start_ns: 0,
            critical_used_ns: 0,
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

    /// Exact weighted average virtual runtime of the Fair class (`avg_vruntime`).
    #[inline]
    pub fn avg_vruntime(&self) -> u64 {
        if self.sum_w == 0 {
            return self.min_vruntime;
        }
        let delta = self.sum_w_dv / (self.sum_w as i128);
        if delta >= 0 {
            self.min_vruntime.saturating_add(delta as u64)
        } else {
            self.min_vruntime.saturating_sub(delta.unsigned_abs() as u64)
        }
    }

    /// Exact integer EEVDF eligibility predicate (zero division):
    /// `e.vruntime <= avg_vruntime` iff `(v - min_v) * sum_w <= sum_w_dv`.
    #[inline]
    pub fn is_eligible(&self, vruntime: u64) -> bool {
        if self.sum_w == 0 {
            return true;
        }
        let dv = (vruntime as i128) - (self.min_vruntime as i128);
        dv.saturating_mul(self.sum_w as i128) <= self.sum_w_dv
    }

    /// Shift `min_vruntime` forward to the smallest active Fair vruntime, keeping
    /// `(v_i - min_vruntime)` small and maintaining `sum_w_dv` exact.
    fn update_min_vruntime(&mut self) {
        let mut lowest: Option<u64> = None;
        if let Some(c) = &self.curr {
            if c.sched_class() == SchedClass::Fair {
                lowest = Some(c.vruntime);
            }
        }
        for (_, e) in &self.entries {
            if e.sched_class() == SchedClass::Fair {
                lowest = Some(lowest.map_or(e.vruntime, |m| m.min(e.vruntime)));
            }
        }
        if let Some(new_min) = lowest {
            if new_min > self.min_vruntime {
                let shift = (new_min - self.min_vruntime) as i128;
                self.sum_w_dv -= shift.saturating_mul(self.sum_w as i128);
                self.min_vruntime = new_min;
            }
        }
    }

    #[inline]
    fn add_fair_accounting(&mut self, e: &SchedEntity) {
        if e.sched_class() != SchedClass::Fair {
            return;
        }
        let dv = (e.vruntime as i128) - (self.min_vruntime as i128);
        self.sum_w_dv += dv.saturating_mul(e.weight as i128);
        self.sum_w = self.sum_w.saturating_add(u64::from(e.weight));
    }

    #[inline]
    fn remove_fair_accounting(&mut self, e: &SchedEntity) {
        if e.sched_class() != SchedClass::Fair {
            return;
        }
        let dv = (e.vruntime as i128) - (self.min_vruntime as i128);
        self.sum_w_dv -= dv.saturating_mul(e.weight as i128);
        self.sum_w = self.sum_w.saturating_sub(u64::from(e.weight));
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
            self.add_fair_accounting(&entity);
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
    pub fn yield_entity(&self, entity: &mut SchedEntity) {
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

    /// Update the priority/class of `curr`, keeping Fair weighted accounting exact.
    pub fn update_curr_priority(&mut self, class: SchedClass, nice: i8) {
        let Some(mut c) = self.curr.take() else {
            return;
        };
        let was_fair = c.sched_class() == SchedClass::Fair;
        if was_fair {
            self.remove_fair_accounting(&c);
        }
        c.set_class(class, nice);
        if c.sched_class() == SchedClass::Fair {
            if !was_fair {
                c.vruntime = self.avg_vruntime();
            }
            c.deadline = c.vruntime.saturating_add(c.vslice());
            self.add_fair_accounting(&c);
        }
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
        if was_fair {
            self.remove_fair_accounting(&entity);
        }
        entity.set_class(class, nice);
        if entity.sched_class() == SchedClass::Fair {
            if !was_fair {
                entity.vruntime = self.avg_vruntime();
            }
            entity.deadline = entity.vruntime.saturating_add(entity.vslice());
            self.add_fair_accounting(&entity);
        }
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
        if self.entries.is_empty() {
            return None;
        }

        // 1. Critical class (FIFO, bounded 950 us / 1 ms window).
        if self.critical_budget_available(now_ns) {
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
        let mut best_eligible: Option<(usize, u64)> = None;
        let mut best_fallback: Option<(usize, u64)> = None;
        for (idx, (_, e)) in self.entries.iter().enumerate() {
            if e.sched_class() != SchedClass::Fair {
                continue;
            }
            if self.is_eligible(e.vruntime) {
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

    /// Account `delta_ns` of execution for `curr`.
    /// Returns `true` if a reschedule is warranted (`need_resched`).
    pub fn account_curr(
        &mut self,
        delta_ns: u64,
        now_ns: u64,
        cpu_cap: u16,
        freq_scale_q10: u16,
    ) -> bool {
        let Some(mut c) = self.curr.take() else {
            return false;
        };
        c.refresh_boost(now_ns);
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
            SchedClass::Fair => {
                let dv = calc_delta_fair(delta_ns, c.weight, c.inv_weight);
                c.vruntime = c.vruntime.saturating_add(dv);
                self.sum_w_dv += (dv as i128).saturating_mul(c.weight as i128);
                if c.vruntime >= c.deadline {
                    c.deadline = c.vruntime.saturating_add(c.vslice());
                    if !self.entries.is_empty() {
                        need_resched = true;
                    }
                }
            }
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
        let mut c = self.curr.take()?;
        if c.sched_class() == SchedClass::Fair {
            c.vlag = self.compute_saved_lag(&c, voluntary_sleep);
            self.remove_fair_accounting(&c);
        }
        if voluntary_sleep {
            c.util.on_dequeue();
        }
        self.update_min_vruntime();
        Some(c)
    }

    /// Decide whether a freshly enqueued `woken` entity should preempt `curr`.
    pub fn should_preempt_curr(&self, woken: &SchedEntity, now_ns: u64) -> bool {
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
        self.is_eligible(woken.vruntime) && woken.deadline < curr.deadline
    }

    pub fn any_queued_should_preempt(&self, now_ns: u64) -> bool {
        let Some(curr) = &self.curr else {
            return false;
        };
        for (_, e) in &self.entries {
            if self.should_preempt_curr(e, now_ns) {
                return true;
            }
        }
        let _ = curr;
        false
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
        let (item, mut entity) = self.entries.swap_remove(idx);
        if entity.sched_class() == SchedClass::Fair {
            entity.vlag = self.compute_saved_lag(&entity, false);
            self.remove_fair_accounting(&entity);
            self.update_min_vruntime();
        }
        Some((item, entity))
    }

    /// Remove a specific queued entry matching `pred` (e.g. for cancellation/migration).
    pub fn remove_where(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<(T, SchedEntity)> {
        let idx = self.entries.iter().position(|(item, _)| pred(item))?;
        let (item, mut entity) = self.entries.swap_remove(idx);
        if entity.sched_class() == SchedClass::Fair {
            entity.vlag = self.compute_saved_lag(&entity, false);
            self.remove_fair_accounting(&entity);
            self.update_min_vruntime();
        }
        Some((item, entity))
    }
}
