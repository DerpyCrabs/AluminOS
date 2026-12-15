#![forbid(unsafe_code)]
//! Host policy tests and discrete-event hybrid topology simulator for M1.

extern crate std;

use std::vec;
use std::vec::Vec;

use crate::eevdf::RunQueue;
use crate::entity::{
    flags, Affinity, SchedClass, SchedEntity, BOOST_SLICE_NS, DEFAULT_SLICE_NS, FORK_INITIAL_UTIL,
};
use crate::pelt::{PeltUtil, UTIL_SCALE};
use crate::placement::{pick_steal_action, select_cpu, StealAction};
use crate::topology::{CpuSnapshot, CpuTier, Topology};

#[test]
fn native_pick_owns_selection_and_charges_ticks_once_across_queue_edits() {
    use crate::eevdf::{Charge, RunQueueOps};
    use crate::entity::SchedClass;

    // Deliberately use LIFO and a distinctive charge so selecting or charging
    // again in the scheduler would produce a different result.
    struct Policy {
        ready: spin::Mutex<Vec<(u64, u64)>>,
        current: spin::Mutex<Option<(u64, u64)>>,
    }
    impl RunQueueOps for Policy {
        fn enqueue(&self, cpu: usize, tid: u64, e: &SchedEntity) -> bool {
            assert_eq!(cpu, 1);
            let mut ready = self.ready.lock();
            assert!(ready.len() < 256 && !ready.iter().any(|&(id, _)| id == tid));
            ready.push((tid, e.vruntime));
            true
        }
        fn pick(&self, cpu: usize, _: bool) -> u64 {
            assert_eq!(cpu, 1);
            let mut current = self.current.lock();
            assert!(current.is_none());
            *current = self.ready.lock().pop();
            current.map_or(0, |(id, _)| id)
        }
        fn finish(&self, cpu: usize, elapsed: u64, sleep: bool) -> Charge {
            assert_eq!(cpu, 1);
            let (tid, start) = self.current.lock().take().unwrap();
            let runtime = start + 2 * elapsed;
            Charge { tid, runtime, deadline: runtime + 99, credit: if sleep { 7 } else { -5 } }
        }
    }
    let ops = std::boxed::Box::leak(std::boxed::Box::new(Policy {
        ready: spin::Mutex::new(Vec::new()),
        current: spin::Mutex::new(None),
    }));
    let mut rq = RunQueue::with_capacity(257);
    rq.bind(1, ops, |id| *id);
    let e = SchedEntity::new(Affinity::Migratable { allowed: 3 }, 1, 0);
    rq.enqueue(1, e, true);
    rq.enqueue(2, e, true);
    assert_eq!(rq.pick_next(0).unwrap().0, 2);
    rq.account_curr(3, 3, 1024, 1024);
    let done = rq.finish_dispatch(4, 7, 1024, 1024, true).unwrap();
    assert_eq!((done.vruntime, done.deadline, done.vlag), (14, 113, 7));
    assert_eq!(rq.avg_vruntime(), 0);
    rq.enqueue(3, e, true);
    rq.update_queued_priority(|&id| id == 1, SchedClass::Idle, 0, 7);
    assert_eq!(rq.pick_next(7).unwrap().0, 3);
    rq.update_curr_priority(SchedClass::Fair, 5);
    assert_eq!(rq.steal_migratable(0, false, 8).unwrap().0, 1);
    rq.finish_dispatch(1, 8, 1024, 1024, false).unwrap();
    assert!(rq.pick_next(8).is_none());
    assert!(ops.ready.lock().is_empty());

    // A migrated 257th task must participate even at the ABI limit.
    for tid in 1..=257 { rq.enqueue(tid, e, true); }
    rq.update_queued_priority(|&id| id == 257, SchedClass::Critical, 0, 8);
    assert_eq!(rq.pick_next(8).unwrap().0, 257);
    rq.finish_curr(false);
    for expected in (1..=256).rev() {
        assert_eq!(rq.pick_next(9).unwrap().0, expected);
        rq.finish_curr(false);
    }
    assert!(ops.ready.lock().is_empty());
}

fn arrow_lake_topology() -> Topology {
    // Mind 2s: Intel Core Ultra 7 255H (6P + 8E + 2LP-E), with favored P-cores 2, 3.
    Topology::from_ranks(16, |cpu| match cpu {
        2 | 3 => (3u16 << 8) | 84,
        0..=5 => (3u16 << 8) | 82,
        6..=13 => (2u16 << 8) | 62,
        _ => (1u16 << 8) | 25,
    })
}

fn idle_snaps(topo: &Topology) -> Vec<CpuSnapshot> {
    (0..topo.cpu_count())
        .map(|c| CpuSnapshot {
            idle: true,
            cap_cur: topo.cpu(c).capacity,
            ..CpuSnapshot::default()
        })
        .collect()
}

#[test]
fn eevdf_weighted_share_converges_within_2_percent() {
    let mut rq = RunQueue::with_capacity(8);
    let mut e_hi = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    e_hi.set_nice(-5); // weight 3121
    let mut e_lo = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    e_lo.set_nice(5); // weight 335
    let w_hi = e_hi.weight as f64;
    let w_lo = e_lo.weight as f64;

    rq.enqueue(0usize, e_hi, true);
    rq.enqueue(1usize, e_lo, true);

    let mut cpu_ns = [0u64; 2];
    let mut now = 0u64;
    let step = 500_000u64; // 0.5 ms ticks over 600 ms
    for _ in 0..1200 {
        let (id, _) = rq.pick_next(now).unwrap();
        now += step;
        cpu_ns[id] += step;
        let _ = rq.account_curr(step, now, 1024, 1024);
        let ent = rq.finish_curr(false).unwrap();
        rq.enqueue(id, ent, false);
    }

    let total = (cpu_ns[0] + cpu_ns[1]) as f64;
    let expected_hi = w_hi / (w_hi + w_lo);
    let actual_hi = (cpu_ns[0] as f64) / total;
    assert!(
        (actual_hi - expected_hi).abs() < 0.02,
        "actual_hi={actual_hi:.4} expected_hi={expected_hi:.4} cpu_ns={cpu_ns:?}"
    );
}

#[test]
fn eevdf_eligibility_integer_matches_f64_reference() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    for _trial in 0..200 {
        let mut rq = RunQueue::with_capacity(16);
        let n = 2 + (next_u64() % 10) as usize;
        let mut tasks = Vec::new();
        let base_v = (next_u64() % 50_000_000) + 1_000_000;
        for i in 0..n {
            let mut e = SchedEntity::new(Affinity::Pinned(0), 0, 0);
            let nice = ((next_u64() % 30) as i8) - 15;
            e.set_nice(nice);
            e.vruntime = base_v + (next_u64() % 2_000_000);
            e.deadline = e.vruntime + e.vslice();
            tasks.push((e.vruntime, e.weight));
            rq.enqueue(i, e, false);
        }
        let sum_w: f64 = tasks.iter().map(|&(_, w)| w as f64).sum();
        let avg_f64: f64 = tasks
            .iter()
            .map(|&(v, w)| (v as f64) * (w as f64))
            .sum::<f64>()
            / sum_w;

        for &(v, _) in &tasks {
            let int_elig = rq.is_eligible(v);
            // Only compare when strictly separated from floating-point tie epsilon.
            if ((v as f64) - avg_f64).abs() > 1.0 {
                assert_eq!(int_elig, (v as f64) <= avg_f64, "v={v} avg={avg_f64}");
            }
        }
    }
}

#[test]
fn eevdf_lag_bounded_across_sleep_and_renormalize() {
    let mut rq = RunQueue::with_capacity(8);
    let e_busy = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    let e_sleep = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    rq.enqueue(0usize, e_busy, true);
    rq.enqueue(1usize, e_sleep, true);

    // Task 1 runs briefly and voluntarily sleeps for a long time (10 seconds).
    let (id1, _) = rq.pick_next(0).unwrap();
    let _ = rq.account_curr(200_000, 200_000, 1024, 1024);
    let sleeper = rq.finish_curr(true).unwrap();
    assert!(sleeper.vlag >= 0, "voluntary sleeper lag must be >= 0");

    // Task 0 grinds for 10 seconds while Task 1 sleeps.
    let mut now = 200_000u64;
    for _ in 0..1000 {
        let (id0, _) = rq.pick_next(now).unwrap();
        now += 10_000_000;
        let _ = rq.account_curr(10_000_000, now, 1024, 1024);
        let busy = rq.finish_curr(false).unwrap();
        rq.enqueue(id0, busy, false);
    }

    // Wake Task 1 and verify its vruntime stays within one bounded slice of avg_vruntime.
    let avg_before = rq.avg_vruntime();
    rq.enqueue(id1, sleeper, true);
    let (_, woken_after) = rq.remove_where(|&id| id == id1).unwrap();
    let max_lag = (DEFAULT_SLICE_NS as u64) * 2;
    assert!(
        avg_before.saturating_sub(woken_after.vruntime) <= max_lag,
        "sleeper hoarded unbounded lag: avg={avg_before} v={}",
        woken_after.vruntime
    );
}

#[test]
fn eevdf_short_slice_waker_dispatched_within_one_base_slice() {
    let mut rq = RunQueue::with_capacity(8);
    let mut batch1 = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    batch1.base_slice_ns = 6_000_000;
    batch1.slice_ns = 6_000_000;
    let batch2 = batch1;
    rq.enqueue(0usize, batch1, true);
    rq.enqueue(1usize, batch2, true);

    // Batch 0 starts running.
    let (curr_id, _) = rq.pick_next(0).unwrap();
    assert_eq!(curr_id, 0);
    let _ = rq.account_curr(1_000_000, 1_000_000, 1024, 1024);

    // Interactive waker arrives with boosted 0.75 ms slice.
    let mut interactive = SchedEntity::new(Affinity::Pinned(0), 0, 1_000_000);
    interactive.apply_boost(900, 100_000_000, 1_000_000);
    assert_eq!(interactive.slice_ns, BOOST_SLICE_NS);
    rq.enqueue(2usize, interactive, true);
    assert!(
        rq.should_preempt_curr(&interactive, 1_000_000),
        "short-slice boosted waker must request preemption"
    );

    // Preempt current and pick next: interactive task must run immediately!
    let prev = rq.finish_curr(false).unwrap();
    rq.enqueue(curr_id, prev, false);
    let (next_id, _) = rq.pick_next(1_000_000).unwrap();
    assert_eq!(next_id, 2);
}

#[test]
fn pelt_step_response_up_4ms_down_32ms() {
    let mut u = PeltUtil::new_fork(0, 0);
    // Step up to 100% on a 1024-cap CPU at full frequency.
    // After 1*tau_up (4 ms), EWMA should reach ~(1 - 1/e) = 63.2% (~647).
    for ms in 1..=4u64 {
        u.update(ms * 1_000_000, true, UTIL_SCALE, UTIL_SCALE);
    }
    assert!(
        (580..=710).contains(&u.util_avg),
        "4 ms rise expected ~647, got {}",
        u.util_avg
    );

    // Continue to 20 ms -> near saturation (> 980).
    for ms in 5..=20u64 {
        u.update(ms * 1_000_000, true, UTIL_SCALE, UTIL_SCALE);
    }
    assert!(u.util_avg >= 980, "expected >= 980, got {}", u.util_avg);

    // Step down (idle) for 1*tau_down (32 ms) -> should decay to ~1/e (~377).
    let peak = u.util_avg;
    for ms in 21..=52u64 {
        u.update(ms * 1_000_000, false, UTIL_SCALE, UTIL_SCALE);
    }
    assert!(
        (330..=430).contains(&u.util_avg),
        "32 ms decay from {peak} expected ~377, got {}",
        u.util_avg
    );
}

#[test]
fn pelt_frequency_invariance_lpe_busy_reports_capacity() {
    let topo = arrow_lake_topology();
    let lpe_cap = topo.cpu(14).capacity;
    assert!(
        (240..=420).contains(&lpe_cap),
        "Arrow Lake LP-E capacity should be ~260..420, got {lpe_cap}"
    );

    let mut u = PeltUtil::new_fork(0, 0);
    // Task saturating LP-E at full LP-E frequency for 40 ms.
    for ms in 1..=40u64 {
        u.update(ms * 1_000_000, true, lpe_cap, UTIL_SCALE);
    }
    assert!(
        u.util_avg >= (lpe_cap * 9) / 10,
        "busy LP-E task should converge near lpe_cap={lpe_cap}, got {}",
        u.util_avg
    );
    assert!(
        u.is_misfit(lpe_cap),
        "100% busy task on LP-E must be flagged misfit!"
    );
    // At half frequency, sample is half of lpe_cap.
    let mut u_half = PeltUtil::new_fork(0, 0);
    for ms in 1..=40u64 {
        u_half.update(ms * 1_000_000, true, lpe_cap, UTIL_SCALE / 2);
    }
    assert!(
        u_half.util_avg <= (lpe_cap / 2) + 15,
        "half-freq util expected <={}, got {}",
        lpe_cap / 2 + 15,
        u_half.util_avg
    );
}

#[test]
fn placement_arrow_lake_new_worker_never_starts_on_lpe() {
    let topo = arrow_lake_topology();
    let snaps = idle_snaps(&topo);
    let worker = SchedEntity::new(Affinity::Migratable { allowed: u64::MAX }, 1, 10_000_000);
    assert_eq!(worker.util.util_avg, FORK_INITIAL_UTIL);

    let chosen = select_cpu(&worker, &topo, &snaps, 1, 10_000_000).unwrap();
    assert!(
        chosen == 2 || chosen == 3,
        "newly forked worker (util=512) must start on a favored P-core (2 or 3) when idle, got cpu {chosen}"
    );
}

#[test]
fn placement_low_util_packs_lpe_boost_promotes_favored_p() {
    let topo = arrow_lake_topology();
    let snaps = idle_snaps(&topo);

    // Blinking cursor browser thread: ~0.2 ms every 500 ms -> tiny util (~3).
    let mut cursor = SchedEntity::new(
        Affinity::Migratable {
            allowed: !1u64, // off CPU0
        },
        14,
        0,
    );
    cursor.util = PeltUtil::new_fork(4, 0);
    let cpu_idle_blink = select_cpu(&cursor, &topo, &snaps, 0, 500_000_000).unwrap();
    assert_eq!(
        topo.cpu(cpu_idle_blink).tier,
        CpuTier::LowPower,
        "low-util blinking cursor must pack onto LP-E, got cpu {cpu_idle_blink}"
    );

    // User moves mouse / types -> interactive boost promotes immediately to favored P-core (2 or 3)!
    cursor.apply_boost(900, 100_000_000, 500_000_000);
    let cpu_boosted = select_cpu(&cursor, &topo, &snaps, 0, 500_000_000).unwrap();
    assert!(
        cpu_boosted == 2 || cpu_boosted == 3,
        "boosted interactive thread must promote to favored P-core 2/3, got cpu {cpu_boosted}"
    );

    // Once LP-E cores are busy, additional low-util tasks must spill to idle P-cores
    // instead of stacking multiple tasks onto 2.5 GHz no-L3 LP-E cores.
    let mut busy_lpe = idle_snaps(&topo);
    for c in 14..16 {
        busy_lpe[c].idle = false;
        busy_lpe[c].nr_running = 1;
    }
    let mut worker = SchedEntity::new(Affinity::Migratable { allowed: u64::MAX }, 14, 0);
    worker.util = PeltUtil::new_fork(0, 0);
    let spilled = select_cpu(&worker, &topo, &busy_lpe, 0, 500_000_000).unwrap();
    assert_eq!(
        topo.cpu(spilled).tier,
        CpuTier::Performance,
        "must not stack additional tasks onto busy LP-E when P-cores are idle, got cpu {spilled}"
    );
}

#[test]
fn placement_respects_allowed_mask_and_cpu0_policy() {
    let topo = arrow_lake_topology();
    let mut snaps = idle_snaps(&topo);
    // Exclude CPU0 (e.g. exclusive fullscreen or Ladybird pthread).
    let mut t = SchedEntity::new(Affinity::Migratable { allowed: !1u64 }, 1, 0);
    t.apply_boost(1024, 100_000_000, 0);
    for c in 1..16 {
        snaps[c].idle = false;
        snaps[c].nr_running = 2;
    }
    let chosen = select_cpu(&t, &topo, &snaps, 1, 0).unwrap();
    assert_ne!(chosen, 0, "must never violate allowed mask to pick CPU 0");

    // Pinned task always stays on its pinned CPU regardless of load.
    let pinned = SchedEntity::new(Affinity::Pinned(5), 5, 0);
    assert_eq!(select_cpu(&pinned, &topo, &snaps, 1, 0), Some(5));
}

#[test]
fn sim_gb7_barrier_16_threads_migratable_makespan_lt_pinned() {
    // Discrete-event simulation of a 16-worker Geekbench-style compute barrier
    // on Arrow Lake-H (6P @ 1024, 8E @ 774, 2LP-E @ 265), each worker doing equal work.
    let topo = arrow_lake_topology();
    let n = topo.cpu_count();
    let work_per_thread = 10_000_000u64; // work units (10 ms on a 1024-cap P-core)

    // 1. Pinned makespan: 16 threads pinned 1:1 to CPUs 0..15.
    //    Slowest thread on LP-E determines total barrier makespan!
    let pinned_makespan_ms = (0..n)
        .map(|c| {
            let cap = u64::from(topo.cpu(c).capacity);
            work_per_thread.div_ceil(cap) // ticks of 1/1024 ms -> ms * 1024
        })
        .max()
        .unwrap();

    // 2. Migratable makespan with 1 ms misfit up-migration:
    //    As soon as P-cores finish their work and go idle, they pull the misfit LP-E threads!
    #[derive(Clone)]
    struct SimTask {
        rem_work: u64,
        cpu: usize,
        entity: SchedEntity,
    }
    let mut tasks: Vec<SimTask> = (0..n)
        .map(|c| {
            let mut e = SchedEntity::new(Affinity::Migratable { allowed: u64::MAX }, c, 0);
            e.last_cpu = c as u8;
            e.util = PeltUtil::new_fork(1024, 0); // saturated compute worker
            SimTask {
                rem_work: work_per_thread,
                cpu: c,
                entity: e,
            }
        })
        .collect();

    let mut tick_ms = 0u64;
    let mut pull_req = vec![false; n];
    while tasks.iter().any(|t| t.rem_work > 0) {
        tick_ms += 1;
        let now_ns = tick_ms * 1_000_000;
        // Advance each running task by 1 ms * cpu_cap.
        for t in &mut tasks {
            if t.rem_work == 0 {
                continue;
            }
            let cap = topo.cpu(t.cpu).capacity;
            t.rem_work = t.rem_work.saturating_sub(u64::from(cap));
            t.entity.util.update(now_ns, true, cap, UTIL_SCALE);
            if t.entity.util.is_misfit(cap) {
                t.entity.flags |= flags::MISFIT;
            }
        }
        // Build snapshots.
        let mut snaps = idle_snaps(&topo);
        for t in &tasks {
            if t.rem_work > 0 {
                let s = &mut snaps[t.cpu];
                s.idle = false;
                s.nr_running += 1;
                let cap = topo.cpu(t.cpu).capacity;
                if t.entity.util.is_misfit(cap) {
                    s.misfit_util = s.misfit_util.max(t.entity.effective_util(now_ns));
                }
            }
        }
        // Fulfill pull requests from previous tick -> move misfit off LP-E onto fastest idle core!
        for t in &mut tasks {
            if t.rem_work > 0 && pull_req[t.cpu] {
                pull_req[t.cpu] = false;
                if let Some(best_idle) = (0..n)
                    .filter(|&c| snaps[c].idle && topo.cpu(c).capacity > topo.cpu(t.cpu).capacity)
                    .max_by_key(|&c| topo.cpu(c).capacity)
                {
                    snaps[t.cpu].idle = true;
                    snaps[t.cpu].nr_running = 0;
                    snaps[t.cpu].misfit_util = 0;
                    t.cpu = best_idle;
                    t.entity.last_cpu = best_idle as u8;
                    snaps[best_idle].idle = false;
                    snaps[best_idle].nr_running = 1;
                }
            }
        }
        // Newly idle cores ask `pick_steal_action` for up-migration!
        for c in 0..n {
            if snaps[c].idle {
                if let Some(StealAction::RequestUpMigration { victim_cpu }) =
                    pick_steal_action(c, &topo, &snaps)
                {
                    pull_req[victim_cpu] = true;
                }
            }
        }
        assert!(tick_ms < 200_000, "simulation did not converge");
    }

    let migratable_makespan_ms = tick_ms;
    assert!(
        migratable_makespan_ms * 100 < pinned_makespan_ms * 65,
        "migratable barrier ({migratable_makespan_ms} ms) must be >35% faster than LP-E-pinned ({pinned_makespan_ms} ms)"
    );
}

#[test]
fn sim_misfit_pulled_within_one_misfit_tick() {
    let topo = arrow_lake_topology();
    let mut snaps = idle_snaps(&topo);
    let lpe = 14usize;
    let p_core = 2usize;

    // LP-E core 14 is running a misfit compute task; P-core 2 just went idle.
    snaps[lpe].idle = false;
    snaps[lpe].nr_running = 1;
    snaps[lpe].misfit_util = topo.cpu(lpe).capacity;
    snaps[lpe].util_sum = topo.cpu(lpe).capacity;

    let action = pick_steal_action(p_core, &topo, &snaps);
    assert_eq!(
        action,
        Some(StealAction::RequestUpMigration { victim_cpu: lpe }),
        "idle P-core must immediately request up-migration of misfit LP-E task"
    );

    // If a queued migratable task is also waiting on LP-E, prefer direct steal first.
    snaps[lpe].nr_queued_mig = 1;
    let action_queued = pick_steal_action(p_core, &topo, &snaps);
    assert_eq!(
        action_queued,
        Some(StealAction::StealQueued {
            victim_cpu: lpe,
            prefer_misfit: true
        })
    );
}

#[test]
fn critical_class_budget_prevents_fair_starvation() {
    let mut rq = RunQueue::with_capacity(4);
    let mut crit = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    crit.set_class(SchedClass::Critical, -20);
    let fair = SchedEntity::new(Affinity::Pinned(0), 0, 0);

    rq.enqueue(0usize, crit, true);
    rq.enqueue(1usize, fair, true);

    // Critical runs first and exhausts its 950 us budget in the 1 ms window.
    let (first, _) = rq.pick_next(0).unwrap();
    assert_eq!(first, 0);
    let need = rq.account_curr(950_000, 950_000, 1024, 1024);
    assert!(need, "exhausting critical budget must set need_resched");
    let crit_back = rq.finish_curr(false).unwrap();
    rq.enqueue(0, crit_back, false);

    // Next pick within the same 1 ms window must dispatch Fair task 1!
    let (second, _) = rq.pick_next(950_000).unwrap();
    assert_eq!(second, 1);
}

#[test]
fn critical_yield_relinquishes_window_to_fair_peer() {
    let mut rq: RunQueue<usize> = RunQueue::with_capacity(4);
    let mut crit = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    crit.set_class(SchedClass::Critical, -20);
    let fair = SchedEntity::new(Affinity::Pinned(0), 0, 0);
    rq.enqueue(0, crit, false);
    rq.enqueue(1, fair, false);

    // Critical task 0 runs for only 2 us and calls yield_now() (e.g. spinning on a lock
    // held by Fair task 1). Yielding must immediately open the floor to Fair task 1.
    let (first, _) = rq.pick_next(100_000).unwrap();
    assert_eq!(first, 0);
    let mut crit_back = rq.finish_dispatch(2_000, 102_000, 1024, 1024, false).unwrap();
    rq.yield_entity(&mut crit_back, 102_000);
    rq.enqueue(0, crit_back, false);

    let (second, _) = rq.pick_next(102_000).unwrap();
    assert_eq!(second, 1, "yielding Critical task must not starve queued Fair peer");
}
