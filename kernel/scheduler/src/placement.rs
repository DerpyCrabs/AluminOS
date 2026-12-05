#![forbid(unsafe_code)]
//! Hybrid tier placement (`P > E > LP-E`) and idle work-stealing / misfit pull policy.

use crate::entity::{SchedClass, SchedEntity};
use crate::topology::{CpuSnapshot, CpuTier, Topology};

/// Tasks with effective utilization below this threshold (~10% of a P-core) and
/// no boost/Critical class prefer LP-E cores so P/E cores can enter deep C10.
pub const LPE_PACKING_THRESHOLD: u16 = 100;

/// True if utilization `u` fits within 80% of `cap` (`u * 1280 < cap * 1024`).
#[inline]
pub const fn fits_capacity(u: u16, cap: u16) -> bool {
    (u as u32) * 1280 < (cap as u32) * 1024
}

/// Select the best target CPU for a waking, spawning, or migrating task.
///
/// Pure function over lock-free snapshots: stale reads are harmless hints.
pub fn select_cpu(
    task: &SchedEntity,
    topo: &Topology,
    snaps: &[CpuSnapshot],
    waker_cpu: usize,
    now_ns: u64,
) -> Option<usize> {
    let n = topo.cpu_count().min(snaps.len());
    if n == 0 {
        return None;
    }
    let cand = task.allowed & topo.online_mask();
    if cand == 0 {
        return None;
    }
    // Pinned / single-CPU mask fast path.
    if cand.count_ones() == 1 {
        let c = cand.trailing_zeros() as usize;
        return (c < n).then_some(c);
    }

    let prev = usize::from(task.last_cpu);
    let prev_ok = prev < n && (cand & (1u64 << prev)) != 0;
    let boosted = task.is_boosted(now_ns) || task.sched_class() == SchedClass::Critical;
    let u_eff = task.effective_util(now_ns);

    // 1. Boosted / interactive / Critical: idle favored P-core (highest ITMT),
    //    else any idle P-core, else prev if P-core & short queue, else least-loaded highest tier.
    if boosted {
        let mut best_idle: Option<(usize, u8, u16, bool)> = None;
        for c in 0..n {
            if (cand & (1u64 << c)) == 0 || !snaps[c].idle {
                continue;
            }
            let info = topo.cpu(c);
            let tier = info.tier as u8;
            let same_prev = c == prev;
            let key = (tier, info.itmt_rank, same_prev);
            if best_idle.is_none_or(|(_, bt, br, bp)| key > (bt, br, bp)) {
                best_idle = Some((c, tier, info.itmt_rank, same_prev));
            }
        }
        if let Some((c, _, _, _)) = best_idle {
            return Some(c);
        }
        if prev_ok
            && topo.cpu(prev).tier == CpuTier::Performance
            && snaps[prev].nr_running <= 1
        {
            return Some(prev);
        }
        return pick_least_loaded(cand, n, topo, snaps, Some(CpuTier::Performance), prev)
            .or_else(|| pick_least_loaded(cand, n, topo, snaps, None, prev));
    }

    // 2. Low-utilization LP-E packing (e.g., idle blinking cursor browser, background daemons):
    //    keep on LP-E at full cadence so P/E cores stay in C10 and never lose turbo headroom.
    if topo.is_hybrid() && u_eff < LPE_PACKING_THRESHOLD && task.sched_class() != SchedClass::Critical
    {
        let mut best_lpe: Option<(usize, u8, u16, bool)> = None;
        for c in 0..n {
            if (cand & (1u64 << c)) == 0 || topo.cpu(c).tier != CpuTier::LowPower {
                continue;
            }
            let s = snaps[c];
            let cap = effective_cap(topo, snaps, c);
            if s.util_sum.saturating_add(u_eff) <= cap {
                let not_prev = c != prev;
                let key = (s.nr_running, s.util_sum, not_prev);
                if best_lpe.is_none_or(|(_, bn, bu, bnp)| key < (bn, bu, bnp)) {
                    best_lpe = Some((c, s.nr_running, s.util_sum, not_prev));
                }
            }
        }
        if let Some((c, _, _, _)) = best_lpe {
            return Some(c);
        }
    }

    // 3. Normal hybrid placement: find the smallest-capacity tier where `u_eff` fits.
    //    If nothing fits (very heavy task >= 80% of max capacity), use the highest tier.
    let mut target_cap = u16::MAX;
    for c in 0..n {
        if (cand & (1u64 << c)) == 0 {
            continue;
        }
        let cap = effective_cap(topo, snaps, c);
        if fits_capacity(u_eff, cap) && cap < target_cap {
            target_cap = cap;
        }
    }
    let require_cap = if target_cap == u16::MAX {
        // Task saturates even top-tier cores; target highest-capacity tier.
        let mut max_c = 0u16;
        for c in 0..n {
            if (cand & (1u64 << c)) != 0 {
                max_c = max_c.max(effective_cap(topo, snaps, c));
            }
        }
        max_c
    } else {
        target_cap
    };

    // Prefer `prev` if it is idle and fits (preserves warm L1/L2 cache).
    if prev_ok && snaps[prev].idle && effective_cap(topo, snaps, prev) >= require_cap {
        // Unless it's much larger than needed AND a fitting idle smaller tier exists?
        // Actually if `prev` is already awake/warm and fits, keep cache locality unless
        // a heavy task was on a too-small core (handled by `>= require_cap`).
        if effective_cap(topo, snaps, prev) == require_cap || !topo.is_hybrid() {
            return Some(prev);
        }
    }

    // Search idle CPUs that satisfy `cap >= require_cap`, preferring:
    //   1) smallest sufficient capacity (so mid-util doesn't steal favored P from heavy tasks,
    //      while heavy tasks strictly land on P-cores; never lands on LP-E when cap < require_cap),
    //   2) locality to `prev` (same L2 cluster, then same L3 domain, then waker L3),
    //   3) highest ITMT rank among tied tier.
    let prev_info = if prev < n { Some(*topo.cpu(prev)) } else { None };
    let waker_info = if waker_cpu < n {
        Some(*topo.cpu(waker_cpu))
    } else {
        None
    };

    let mut best_idle: Option<(usize, u16, u8, core::cmp::Reverse<u16>, usize)> = None;
    for c in 0..n {
        if (cand & (1u64 << c)) == 0 || !snaps[c].idle {
            continue;
        }
        let cap = effective_cap(topo, snaps, c);
        if cap < require_cap {
            continue;
        }
        let info = topo.cpu(c);
        let loc_penalty = if prev_info.is_some_and(|p| p.cpu == info.cpu) {
            0u8
        } else if prev_info.is_some_and(|p| p.l2_cluster == info.l2_cluster) {
            1u8
        } else if prev_info.is_some_and(|p| p.l3_domain == info.l3_domain) {
            2u8
        } else if waker_info.is_some_and(|w| w.l3_domain == info.l3_domain) {
            3u8
        } else {
            4u8
        };
        let key = (cap, loc_penalty, core::cmp::Reverse(info.itmt_rank), c);
        if best_idle.is_none_or(|(_, bc, bl, br, bi)| key < (bc, bl, br, bi)) {
            best_idle = Some((c, cap, loc_penalty, core::cmp::Reverse(info.itmt_rank), c));
        }
    }
    if let Some((c, _, _, _, _)) = best_idle {
        return Some(c);
    }

    // 4. All fitting cores are busy: if ANY idle core exists (e.g. LP-E when all 14 L3 cores
    //    are busy in a 16-thread pool!), use it immediately — idle higher-tier cores will
    //    up-migrate the misfit task the instant they finish their chunk!
    let mut best_any_idle: Option<(usize, core::cmp::Reverse<u16>, core::cmp::Reverse<u16>)> = None;
    for c in 0..n {
        if (cand & (1u64 << c)) == 0 || !snaps[c].idle {
            continue;
        }
        let info = topo.cpu(c);
        let cap = effective_cap(topo, snaps, c);
        let key = (core::cmp::Reverse(cap), core::cmp::Reverse(info.itmt_rank));
        if best_any_idle.is_none_or(|(_, bc, br)| key < (bc, br)) {
            best_any_idle = Some((c, core::cmp::Reverse(cap), core::cmp::Reverse(info.itmt_rank)));
        }
    }
    if let Some((c, _, _)) = best_any_idle {
        return Some(c);
    }

    // 5. All candidate CPUs busy: pick least-loaded CPU (preferring fitting cores first).
    let mut best_busy: Option<(usize, bool, u8, u16, core::cmp::Reverse<u16>)> = None;
    for c in 0..n {
        if (cand & (1u64 << c)) == 0 {
            continue;
        }
        let cap = effective_cap(topo, snaps, c);
        let undersized = cap < require_cap;
        let s = snaps[c];
        let key = (
            undersized,
            s.nr_running,
            s.util_sum,
            core::cmp::Reverse(topo.cpu(c).itmt_rank),
        );
        if best_busy.is_none_or(|(_, bu, bn, bs, br)| key < (bu, bn, bs, br)) {
            best_busy = Some((c, undersized, s.nr_running, s.util_sum, core::cmp::Reverse(topo.cpu(c).itmt_rank)));
        }
    }
    best_busy.map(|(c, _, _, _, _)| c)
}

#[inline]
fn effective_cap(topo: &Topology, snaps: &[CpuSnapshot], cpu: usize) -> u16 {
    let sc = snaps[cpu].cap_cur;
    if sc > 0 {
        sc
    } else {
        topo.cpu(cpu).capacity
    }
}

fn pick_least_loaded(
    cand: u64,
    n: usize,
    topo: &Topology,
    snaps: &[CpuSnapshot],
    tier_filter: Option<CpuTier>,
    prev: usize,
) -> Option<usize> {
    let mut best: Option<(usize, u8, u16, bool, core::cmp::Reverse<u16>)> = None;
    for c in 0..n {
        if (cand & (1u64 << c)) == 0 {
            continue;
        }
        if let Some(t) = tier_filter {
            if topo.cpu(c).tier != t {
                continue;
            }
        }
        let s = snaps[c];
        let not_prev = c != prev;
        let key = (
            s.nr_running,
            s.util_sum,
            not_prev,
            core::cmp::Reverse(topo.cpu(c).itmt_rank),
        );
        if best.is_none_or(|(_, bn, bu, bnp, br)| key < (bn, bu, bnp, br)) {
            best = Some((
                c,
                s.nr_running,
                s.util_sum,
                not_prev,
                core::cmp::Reverse(topo.cpu(c).itmt_rank),
            ));
        }
    }
    best.map(|(c, _, _, _, _)| c)
}

/// Action chosen by a newly idle CPU when looking for work across peer CPUs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StealAction {
    /// Directly `try_lock` and steal a queued migratable task from `victim_cpu`.
    StealQueued { victim_cpu: usize, prefer_misfit: bool },
    /// Set `pull_req[victim_cpu]` so a running misfit task on a lower-capacity CPU
    /// yields at its 1 ms misfit tick and migrates up to this faster idle CPU.
    RequestUpMigration { victim_cpu: usize },
}

/// Select the highest-value work-stealing or up-migration target for newly idle `thief_cpu`.
pub fn pick_steal_action(
    thief_cpu: usize,
    topo: &Topology,
    snaps: &[CpuSnapshot],
) -> Option<StealAction> {
    let n = topo.cpu_count().min(snaps.len());
    if thief_cpu >= n {
        return None;
    }
    let thief_cap = effective_cap(topo, snaps, thief_cpu);
    let thief_info = topo.cpu(thief_cpu);

    // 1. Prefer stealing a queued migratable task (zero wait):
    //    - highest priority: queued task on a lower-capacity CPU with misfit_util > 0,
    //    - next: most-overloaded peer (highest nr_queued_mig, preferring same L3 domain).
    let mut best_queued: Option<(usize, bool, bool, u8, u16)> = None;
    for c in 0..n {
        if c == thief_cpu {
            continue;
        }
        let s = snaps[c];
        if s.nr_queued_mig == 0 {
            continue;
        }
        let v_cap = effective_cap(topo, snaps, c);
        let is_lower_misfit = v_cap < thief_cap && s.misfit_util > 0;
        let same_l3 = topo.cpu(c).l3_domain == thief_info.l3_domain;
        // Higher tuple = better victim.
        let key = (is_lower_misfit, same_l3, s.nr_queued_mig, s.util_sum);
        if best_queued.is_none_or(|(_, bm, bl, bq, bu)| key > (bm, bl, bq, bu)) {
            best_queued = Some((c, is_lower_misfit, same_l3, s.nr_queued_mig, s.util_sum));
        }
    }
    if let Some((victim_cpu, prefer_misfit, _, _, _)) = best_queued {
        return Some(StealAction::StealQueued {
            victim_cpu,
            prefer_misfit,
        });
    }

    // 2. No queued work anywhere: if a strictly lower-capacity CPU is running a misfit
    //    task (e.g. LP-E core running a compute worker while this P/E core is idle!),
    //    request cooperative up-migration at its next 1 ms misfit tick.
    let mut best_up: Option<(usize, u16, core::cmp::Reverse<u16>)> = None;
    for c in 0..n {
        if c == thief_cpu {
            continue;
        }
        let s = snaps[c];
        if s.idle || s.misfit_util == 0 {
            continue;
        }
        let v_cap = effective_cap(topo, snaps, c);
        if v_cap < thief_cap && fits_capacity(s.misfit_util, thief_cap) || (v_cap < thief_cap && thief_cap == topo.max_capacity()) {
            // Pull the heaviest misfit from the slowest core first.
            let key = (s.misfit_util, core::cmp::Reverse(v_cap));
            if best_up.is_none_or(|(_, bm, bc)| key > (bm, bc)) {
                best_up = Some((c, s.misfit_util, core::cmp::Reverse(v_cap)));
            }
        }
    }
    best_up.map(|(victim_cpu, _, _)| StealAction::RequestUpMigration { victim_cpu })
}
