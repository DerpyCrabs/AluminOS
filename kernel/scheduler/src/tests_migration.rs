#![forbid(unsafe_code)]
//! Host concurrency and state-machine regression tests for Ready-only migration,
//! work-stealing, zombie return, `MigrationGuard`, kick coalescing, and lock levels.

extern crate std;

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{
    cell::Cell,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};
use std::collections::BTreeSet;
use std::sync::Barrier;

use crate::{
    entity::{Affinity, SchedEntity},
    queues::{lock_check, LockLevel, MSlot, RqItem, SharedQueues},
    tests::{make_atomic_homes, make_atomic_scheduler, make_send_package, SendStack, SendTls},
    wait::{Notify, WaitDomain},
    DispatchTime, Error, Exit, SendTask, SlotEntry, State, Thread, ThreadId, WaitResult, WaitToken,
};

struct CountingNotify {
    total: AtomicUsize,
    per_cpu: [AtomicUsize; 64],
}

impl CountingNotify {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            total: AtomicUsize::new(0),
            per_cpu: [const { AtomicUsize::new(0) }; 64],
        })
    }
}

impl Notify for CountingNotify {
    fn notify(&self, cpu: usize) {
        self.total.fetch_add(1, Ordering::Relaxed);
        if cpu < 64 {
            self.per_cpu[cpu].fetch_add(1, Ordering::Relaxed);
        }
    }
}

std::thread_local! {
    static TEST_CPU: Cell<Option<usize>> = const { Cell::new(None) };
}

fn test_cpu() -> Option<usize> {
    TEST_CPU.with(Cell::get)
}

fn make_mslot(
    id: ThreadId,
    home: usize,
    allowed: u64,
    domain: Arc<WaitDomain>,
) -> Box<MSlot> {
    let mut entity = SchedEntity::new(Affinity::Migratable { allowed }, home, 0);
    entity.last_cpu = home as u8;
    Box::new(MSlot {
        observation: None,
        dispatch_time: DispatchTime::default(),
        cpu_clock: None,
        vm_cpu_mask: None,
        entity,
        last_account_ns: 0,
        yielded: false,
        id,
        lifecycle_home: home,
        tag: 0,
        state: State::Ready,
        context: crate::context::Context::default(),
        task: Box::new(SendTask::new(|_| Exit(0))),
        _stack: Box::new(SendStack(std::vec![0; 512].into_boxed_slice())),
        stack_bounds: (0, 0),
        _tls: Box::new(SendTls),
        wake: WaitResult::Woken,
        shared_wait: false,
        preemption_tail: false,
        domain,
        _lease: None,
    })
}

#[test]
fn steal_owner_race_every_task_in_exactly_one_place() {
    // 8 host threads acting as 8 CPUs executing 100,000 total pick/run/requeue/steal/exit
    // transitions concurrently on real SharedQueues. Verifies strict conservation:
    // no task is ever duplicated, dropped, or stolen while running.
    const CPUS: usize = 8;
    const TASKS: usize = 32;
    const OPS_PER_CPU: usize = 12_500; // 8 * 12,500 = 100,000 ops

    let notify = CountingNotify::new();
    let domain = WaitDomain::new(TASKS * 2, CPUS, notify).unwrap();
    let queues = Arc::new(SharedQueues::new(CPUS, TASKS * 2, domain.clone(), || None));
    queues.set_migration_enabled(true);

    let mut expected_ids = BTreeSet::new();
    let all_mask = (1u64 << CPUS) - 1;
    // Start all 32 tasks on CPUs 0..2 so CPUs 2..7 start idle and race to steal
    // concurrently while CPUs 0..2 pick/run/requeue.
    for i in 0..TASKS {
        let id = ThreadId(crate::identity().unwrap());
        let home = i % 2;
        domain.register(id, home).unwrap();
        let mslot = make_mslot(id, home, all_mask, domain.clone());
        expected_ids.insert(id.get());
        queues.enqueue_mig_on(home, mslot, 1_000, Some(home));
    }

    let barrier = Arc::new(Barrier::new(CPUS));
    let remaining_running = Arc::new(AtomicUsize::new(TASKS));

    std::thread::scope(|scope| {
        for cpu in 0..CPUS {
            let queues = queues.clone();
            let barrier = barrier.clone();
            let remaining = remaining_running.clone();
            scope.spawn(move || {
                barrier.wait();
                let mut rng = 0x9e37_79b9_7f4a_7c15u64 ^ ((cpu as u64 + 1).wrapping_mul(0xbf58_476d_1ce4_e5b9));
                let mut next_rand = || {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    rng
                };

                for step in 0..OPS_PER_CPU {
                    let now = ((step as u64) + 1) * 100_000;
                    // Periodically exercise steal path directly to maximize owner-vs-thief races.
                    if step % 16 == 0 {
                        let _ = queues.try_steal_idle(cpu, now);
                    }
                    // Owner picks from its own RQ.
                    let picked = queues.with_rq(cpu, now, |rq| rq.pick_next(now));
                    if let Some((RqItem::Mig(mut mslot), ent)) = picked {
                        mslot.entity = ent;
                        if usize::from(mslot.entity.last_cpu) != cpu {
                            mslot.entity.last_cpu = cpu as u8;
                            queues.record_migration();
                        }
                        // Simulate work slice and post-switch re-enqueue.
                        let slice = 50_000 + (next_rand() % 200_000);
                        queues.with_rq(cpu, now + slice, |rq| {
                            let _ = rq.account_curr(slice, now + slice, 1024, 1024);
                            if let Some(updated) = rq.finish_curr(false) {
                                mslot.entity = updated;
                            }
                            let e = mslot.entity;
                            rq.enqueue(RqItem::Mig(mslot), e, false);
                        });
                    } else {
                        // Idle: attempt non-blocking steal from another CPU.
                        let _ = queues.try_steal_idle(cpu, now);
                    }
                }
                let _ = remaining.load(Ordering::Relaxed);
            });
        }
    });

    // Drain every single CPU's RQ and verify exact 1-to-1 conservation of all 32 tasks.
    let mut found_ids = BTreeSet::new();
    for cpu in 0..CPUS {
        loop {
            let item = queues.with_rq(cpu, u64::MAX / 2, |rq| {
                let picked = rq.pick_next(u64::MAX / 2);
                if picked.is_some() {
                    let _ = rq.finish_curr(true);
                }
                picked
            });
            match item {
                Some((RqItem::Mig(mslot), _)) => {
                    assert!(
                        found_ids.insert(mslot.id.get()),
                        "duplicate task {:?} found in runqueues!",
                        mslot.id
                    );
                }
                Some((RqItem::Pinned(..), _)) => panic!("unexpected pinned task"),
                None => break,
            }
        }
    }
    assert_eq!(found_ids, expected_ids, "task conservation violated");
    let stats = queues.stats();
    assert!(stats.steals > 0, "expected concurrent steals > 0, got {:?}", stats);
    assert!(stats.migrations > 0, "expected cross-CPU migrations > 0, got {:?}", stats);
}

#[test]
fn wake_during_switch_out_window_not_lost() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 2, notify).unwrap();
    let now = Arc::new(AtomicU64::new(1_000));
    let homes = make_atomic_homes(domain.clone(), 4, test_cpu);

    TEST_CPU.set(Some(0));
    let s0 = make_atomic_scheduler(0, 4, domain.clone(), now.clone());
    homes.install(s0).unwrap();
    TEST_CPU.set(Some(1));
    let s1 = make_atomic_scheduler(1, 4, domain.clone(), now.clone());
    homes.install(s1).unwrap();

    // Spawn migratable task on CPU 0, steal it to CPU 1, park it on CPU 1, and fire a
    // wake BEFORE post-switch moves it into CPU 1's waiting_mig list.
    TEST_CPU.set(Some(0));
    let pkg = make_send_package(s0.target());
    let mut handle = s0.spawn_migratable(pkg, 0b11, 0).unwrap();
    let tid = handle.id();

    TEST_CPU.set(Some(1));
    assert!(s1.try_steal_idle(), "CPU 1 must steal the migratable task from CPU 0");

    let token = WaitToken::new().unwrap();
    // Simulate CPU 1 picking the task, task calling domain.park(id, 1, ..),
    // and CPU 0 calling domain.wake(&token) right in the switch-out window!
    let mut mslot = s1.queues.get().unwrap().with_rq(1, 1_000, |rq| {
        let (RqItem::Mig(mut m), ent) = rq.pick_next(1_000).unwrap() else { panic!() };
        m.entity = ent;
        m.entity.last_cpu = 1;
        m
    });
    domain.park(mslot.id, 1, &token, None, 1_000, &mut || true).unwrap();
    mslot.shared_wait = true;
    mslot.set_state(State::Waiting(token.0, None));

    // Concurrent wake arrives BEFORE post-switch parks mslot in s1.waiting_mig!
    assert_eq!(domain.wake(&token, true), 1);
    assert!(domain.epoch(1) >= 1);

    // Post-switch finishes and puts mslot into s1's waiting_mig.
    s1.locked(|c| {
        s1.queues.get().unwrap().with_rq(1, 1_100, |rq| {
            let _ = rq.finish_curr(true);
        });
        c.waiting_mig.push(mslot);
    });

    // Next collect_shared_wakes on CPU 1 MUST observe the wake and move mslot back to Ready!
    let (woken, _) = s1.locked(|c| s1.collect_shared_wakes(&domain, 1, c, 1_200, true));
    assert_eq!(woken, 1, "wake during switch-out window must not be lost");
    let picked = s1.queues.get().unwrap().with_rq(1, 1_200, |rq| {
        let res = rq.pick_next(1_200);
        if res.is_some() {
            let _ = rq.finish_curr(true);
        }
        res
    });
    let Some((RqItem::Mig(mut mslot), _)) = picked else {
        panic!("woken task must be back on CPU 1's runqueue");
    };
    assert_eq!(mslot.id, tid);
    assert_eq!(mslot.wake, WaitResult::Woken);

    // Cleanly exit and join on lifecycle home (CPU 0).
    mslot.set_state(State::Exited(Exit(0)));
    s1.queues.get().unwrap().push_zombie(0, mslot);
    TEST_CPU.set(Some(0));
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(0))));
    TEST_CPU.set(None);
}

#[test]
fn zombie_returns_to_lifecycle_home_and_join_succeeds() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 2, notify).unwrap();
    let now = Arc::new(AtomicU64::new(0));
    let homes = make_atomic_homes(domain.clone(), 4, test_cpu);

    TEST_CPU.set(Some(0));
    let s0 = make_atomic_scheduler(0, 2, domain.clone(), now.clone());
    homes.install(s0).unwrap();
    TEST_CPU.set(Some(1));
    let s1 = make_atomic_scheduler(1, 2, domain.clone(), now.clone());
    homes.install(s1).unwrap();

    // Spawn on lifecycle_home = CPU 0; steal onto CPU 1.
    TEST_CPU.set(Some(0));
    let mut handle = s0.spawn_migratable(make_send_package(s0.target()), 0b11, 0).unwrap();
    assert_eq!(s0.try_join(&mut handle), Ok(None));

    TEST_CPU.set(Some(1));
    assert!(s1.try_steal_idle());
    let mut mslot = s1.queues.get().unwrap().with_rq(1, 500, |rq| {
        let (RqItem::Mig(m), _) = rq.pick_next(500).unwrap() else { panic!() };
        let _ = rq.finish_curr(true);
        m
    });
    // Task exits on CPU 1 with Exit(77) and returns via zombie inbox to CPU 0.
    mslot.set_state(State::Exited(Exit(77)));
    assert_eq!(mslot.lifecycle_home, 0);
    s1.queues.get().unwrap().push_zombie(0, mslot);

    TEST_CPU.set(Some(0));
    assert!(homes.has_zombies(0));
    assert_eq!(s0.exited_epoch(), 0);
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(77))));
    assert_eq!(s0.exited_epoch(), 1);
    assert_eq!(s0.try_join(&mut handle), Err(Error::AlreadyJoined));
    TEST_CPU.set(None);
}

#[test]
fn away_placeholder_reserves_home_capacity() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 2, notify).unwrap();
    let now = Arc::new(AtomicU64::new(0));
    let homes = make_atomic_homes(domain.clone(), 2, test_cpu);

    // Capacity = 1 on CPU 0.
    TEST_CPU.set(Some(0));
    let s0 = make_atomic_scheduler(0, 1, domain.clone(), now.clone());
    homes.install(s0).unwrap();
    TEST_CPU.set(Some(1));
    let s1 = make_atomic_scheduler(1, 2, domain.clone(), now.clone());
    homes.install(s1).unwrap();

    TEST_CPU.set(Some(0));
    let mut h1 = s0.spawn_migratable(make_send_package(s0.target()), 0b11, 0).unwrap();
    // Steal h1 away to CPU 1. CPU 0's slot must remain reserved by Away { id }.
    TEST_CPU.set(Some(1));
    assert!(s1.try_steal_idle());

    TEST_CPU.set(Some(0));
    let second = s0.spawn_migratable(make_send_package(s0.target()), 0b11, 0);
    assert!(matches!(second, Err(Error::Capacity)), "Away placeholder must reserve home capacity");
    s0.locked(|c| {
        assert!(matches!(c.slots[0], Some(SlotEntry::Away { id }) if id == h1.id()));
    });

    // Return zombie and join: capacity is now reclaimed and a new spawn succeeds.
    TEST_CPU.set(Some(1));
    let mut mslot = s1.queues.get().unwrap().with_rq(1, 100, |rq| {
        let (RqItem::Mig(m), _) = rq.pick_next(100).unwrap() else { panic!() };
        let _ = rq.finish_curr(true);
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s1.queues.get().unwrap().push_zombie(0, mslot);

    TEST_CPU.set(Some(0));
    assert_eq!(s0.try_join(&mut h1), Ok(Some(Exit(0))));
    let h2 = s0.spawn_migratable(make_send_package(s0.target()), 0b11, 0);
    assert!(h2.is_ok(), "capacity must be available after joining returned zombie");
    TEST_CPU.set(None);
}

#[test]
fn migration_guard_pins_across_park() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 2, notify).unwrap();
    let now = Arc::new(AtomicU64::new(0));
    let homes = make_atomic_homes(domain.clone(), 4, test_cpu);

    TEST_CPU.set(Some(0));
    let s0 = make_atomic_scheduler(0, 4, domain.clone(), now.clone());
    homes.install(s0).unwrap();
    TEST_CPU.set(Some(1));
    let s1 = make_atomic_scheduler(1, 4, domain.clone(), now.clone());
    homes.install(s1).unwrap();

    TEST_CPU.set(Some(0));
    let mut handle = s0.spawn_migratable(make_send_package(s0.target()), 0b11, 0).unwrap();
    // Dispatch task on CPU 0.
    s0.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s0.queues.get().unwrap().with_rq(0, 100, |rq| rq.pick_next(100).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });

    // Acquire nested MigrationGuards while running on CPU 0.
    let g1 = s0.pin_current();
    let g2 = homes.pin_current();

    // Simulate task yielding/parking and being re-enqueued while guarded:
    // rq.finish_curr must preserve migrate_disable == 2, so CPU 1 CANNOT steal it!
    let saved_mslot = s0.locked(|c| {
        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
        s0.queues.get().unwrap().with_rq(0, 200, |rq| {
            let ent = rq.finish_curr(true).unwrap();
            assert_eq!(ent.migrate_disable, 2);
            assert!(!ent.is_migratable(), "guarded entity must not be stealable");
            m.entity = ent;
            rq.enqueue(RqItem::Mig(m), ent, true);
        });
        ()
    });
    let _ = saved_mslot;

    // CPU 1 tries to steal while guarded -> MUST FAIL.
    TEST_CPU.set(Some(1));
    assert!(!s1.try_steal_idle(), "thief must never steal a MigrationGuard-pinned task");

    // Re-dispatch on CPU 0 and release both guards.
    TEST_CPU.set(Some(0));
    s0.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s0.queues.get().unwrap().with_rq(0, 300, |rq| rq.pick_next(300).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    drop(g2);
    // Still 1 guard active.
    s0.locked(|c| {
        assert_eq!(c.current_entity_mut().unwrap().migrate_disable, 1);
    });
    drop(g1);
    // Now 0 guards active -> re-enqueue and CPU 1 CAN steal!
    s0.locked(|c| {
        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
        s0.queues.get().unwrap().with_rq(0, 400, |rq| {
            let ent = rq.finish_curr(false).unwrap();
            assert_eq!(ent.migrate_disable, 0);
            assert!(ent.is_migratable());
            m.entity = ent;
            rq.enqueue(RqItem::Mig(m), ent, false);
        });
    });
    TEST_CPU.set(Some(1));
    assert!(s1.try_steal_idle(), "task must become stealable once MigrationGuard drops");

    // Clean up.
    let mut mslot = s1.queues.get().unwrap().with_rq(1, 500, |rq| {
        let (RqItem::Mig(m), _) = rq.pick_next(500).unwrap() else { panic!() };
        let _ = rq.finish_curr(true);
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s1.queues.get().unwrap().push_zombie(0, mslot);
    TEST_CPU.set(Some(0));
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(0))));
    TEST_CPU.set(None);
}

#[test]
fn lock_levels_never_nest_same_level() {
    // Valid ascending order: Core (1) -> RunQueue (2).
    {
        let _core = lock_check::enter(LockLevel::Core);
        let _rq = lock_check::enter(LockLevel::RunQueue);
    }
    // Same-level nesting (two RunQueue locks simultaneously) MUST panic.
    let nested_rq = std::panic::catch_unwind(|| {
        let _rq1 = lock_check::enter(LockLevel::RunQueue);
        let _rq2 = lock_check::enter(LockLevel::RunQueue);
    });
    assert!(nested_rq.is_err(), "nested RunQueue lock must trigger lock-level panic");

    // Lock inversion (WaitDomain (3) -> RunQueue (2)) MUST panic.
    let inverted = std::panic::catch_unwind(|| {
        let _wd = lock_check::enter(LockLevel::WaitDomain);
        let _rq = lock_check::enter(LockLevel::RunQueue);
    });
    assert!(inverted.is_err(), "lock-level inversion must trigger lock-level panic");
}

#[test]
fn kick_coalescing_bounds_notifications() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 4, notify.clone()).unwrap();
    let queues = SharedQueues::new(4, 4, domain.clone(), || None);

    // 100 concurrent/repeated kicks to CPU 2 before it enters its dispatcher
    // must coalesce to exactly ONE WaitDomain notification!
    for _ in 0..100 {
        queues.kick_cpu(2);
    }
    assert_eq!(notify.per_cpu[2].load(Ordering::Relaxed), 1);
    assert_eq!(domain.epoch(2), 1);
    let stats = queues.stats();
    assert_eq!(stats.kicks, 1);
    assert_eq!(stats.kicks_coalesced, 99);

    // Once CPU 2 clears its kick flag on dispatcher entry, the next kick delivers again.
    queues.clear_kick(2);
    queues.kick_cpu(2);
    assert_eq!(notify.per_cpu[2].load(Ordering::Relaxed), 2);
    assert_eq!(domain.epoch(2), 2);
}

#[test]
fn thread_id_preserved_across_migration() {
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(4, 3, notify).unwrap();
    let now = Arc::new(AtomicU64::new(0));
    let homes = make_atomic_homes(domain.clone(), 4, test_cpu);

    for cpu in 0..3 {
        TEST_CPU.set(Some(cpu));
        let s = make_atomic_scheduler(cpu, 4, domain.clone(), now.clone());
        homes.install(s).unwrap();
    }

    TEST_CPU.set(Some(0));
    let s0 = homes.current().unwrap();
    let mut handle = s0.spawn_migratable(make_send_package(s0.target()), 0b111, 0).unwrap();
    let original_id = handle.id();

    // Steal 0 -> 1, check Thread::id() via Homes, then re-enqueue and steal 1 -> 2.
    TEST_CPU.set(Some(1));
    let s1 = homes.current().unwrap();
    assert!(s1.try_steal_idle());
    s1.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s1.queues.get().unwrap().with_rq(1, 100, |rq| rq.pick_next(100).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    assert_eq!(homes.id(), original_id, "ThreadId must be preserved on CPU 1");
    assert_eq!(s0.id(), original_id, "stale Scheduler ref dynamically resolves to CPU 1");

    // Re-enqueue on CPU 1 and steal to CPU 2.
    s1.locked(|c| {
        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
        s1.queues.get().unwrap().with_rq(1, 200, |rq| {
            let ent = rq.finish_curr(false).unwrap();
            m.entity = ent;
            rq.enqueue(RqItem::Mig(m), ent, false);
        });
    });

    TEST_CPU.set(Some(2));
    let s2 = homes.current().unwrap();
    assert!(s2.try_steal_idle());
    s2.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s2.queues.get().unwrap().with_rq(2, 300, |rq| rq.pick_next(300).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    assert_eq!(homes.id(), original_id, "ThreadId must be preserved on CPU 2");
    assert_eq!(s0.id(), original_id, "stale Scheduler ref dynamically resolves to CPU 2");

    // Exit on CPU 2 and join on CPU 0.
    let mut mslot = s2.locked(|c| {
        let Some(crate::Current::Mig(m)) = c.current.take() else { panic!() };
        s2.queues.get().unwrap().with_rq(2, 400, |rq| {
            let _ = rq.finish_curr(true);
        });
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s2.queues.get().unwrap().push_zombie(0, mslot);

    TEST_CPU.set(Some(0));
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(0))));
    TEST_CPU.set(None);
}

#[test]
fn preemptive_migration_between_active_and_disable_retries_safely() {
    use core::sync::atomic::AtomicBool;
    static INJECT_MIGRATION: AtomicBool = AtomicBool::new(false);
    fn race_hook() {
        // Simulate an asynchronous IRQ preempting and migrating the task from
        // CPU 3 to CPU 1 in the 2-instruction window between `active()` and
        // `try_disable()`.
        if INJECT_MIGRATION.swap(false, Ordering::AcqRel) {
            TEST_CPU.set(Some(1));
        }
    }

    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 4, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(100));
    for cpu in 0..4 {
        TEST_CPU.set(Some(cpu));
        let hook = if cpu == 3 { Some(race_hook as fn()) } else { None };
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            hook,
        );
        homes.install(s).unwrap();
    }

    let _irq_guard = crate::queues::lock_check::require_irq_masked();

    // Spawn a migratable task on CPU 0 and place it as running on CPU 1.
    TEST_CPU.set(Some(0));
    let s0 = homes.current().unwrap();
    let pkg = make_send_package(s0.target());
    let expected_id = pkg.id();
    let mut handle = s0.spawn_migratable(pkg, 0b1111, 0).unwrap();

    TEST_CPU.set(Some(1));
    let s1 = homes.current().unwrap();
    assert!(s1.try_steal_idle());
    s1.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s1.queues.get().unwrap().with_rq(1, 100, |rq| rq.pick_next(100).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });

    TEST_CPU.set(Some(3));
    let s3 = homes.current().unwrap();

    // Arm the race: caller starts on CPU 3, `active()` returns `s3`, then
    // `race_hook` moves `TEST_CPU` to CPU 1 before `try_disable()` verifies it.
    // Every task-facing method must retry onto `s1` with balanced IRQ masks!
    INJECT_MIGRATION.store(true, Ordering::Release);
    assert_eq!(s3.id(), expected_id);
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);

    // Repeat for `wake`, `migrate_disable_raw`/`enable_raw`, `set_current_priority`.
    let tok = WaitToken::new().unwrap();
    TEST_CPU.set(Some(3));
    INJECT_MIGRATION.store(true, Ordering::Release);
    assert_eq!(s3.wake(&tok, true), 0);
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);

    TEST_CPU.set(Some(3));
    INJECT_MIGRATION.store(true, Ordering::Release);
    {
        let _pin = crate::MigrationGuard::new(s3);
        assert_eq!(test_cpu(), Some(1));
    }
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);

    TEST_CPU.set(Some(3));
    INJECT_MIGRATION.store(true, Ordering::Release);
    s3.set_current_priority(crate::entity::SchedClass::Fair, -5);
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);

    // Clean exit & join under strict IRQ-mask enforcement.
    TEST_CPU.set(Some(1));
    let mut mslot = s1.locked(|c| {
        let Some(crate::Current::Mig(m)) = c.current.take() else { panic!() };
        s1.queues.get().unwrap().with_rq(1, 200, |rq| { let _ = rq.finish_curr(true); });
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s1.locked(|_| {
        s1.queues.get().unwrap().push_zombie(0, mslot);
    });
    TEST_CPU.set(Some(0));
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(0))));
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    TEST_CPU.set(None);
}

#[test]
fn fuzz_migration_wake_park_steal_exit_invariants() {
    // Deterministic 32-seed state-machine fuzzer exercising random interleavings
    // of spawn, steal, park, wake, prepare_preemption (take_woken), expire,
    // zombie return, and join under strict lock-hierarchy & IRQ-mask checks.
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    const CPUS: usize = 4;
    const TASKS: usize = 12;

    for seed in 1u64..=32 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let mut next_u64 = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let notify = CountingNotify::new();
        let domain = WaitDomain::new(64, CPUS, notify).unwrap();
        let homes = make_atomic_homes(domain.clone(), 16, test_cpu);
        let now = Arc::new(AtomicU64::new(1_000));
        let mut scheds = Vec::with_capacity(CPUS);
        for cpu in 0..CPUS {
            TEST_CPU.set(Some(cpu));
            let s = crate::tests::make_atomic_scheduler_checked(
                cpu,
                16,
                domain.clone(),
                now.clone(),
                Some(test_cpu),
                None,
            );
            homes.install(s).unwrap();
            scheds.push(s);
        }

        let tokens: Vec<WaitToken> = (0..TASKS).map(|_| WaitToken::new().unwrap()).collect();
        let mut handles: Vec<(usize, crate::JoinHandle)> = Vec::with_capacity(TASKS);
        let mut parked_tokens: [Option<usize>; TASKS] = [None; TASKS];
        let mut remaining_steps: [usize; TASKS] = [8; TASKS];

        for t in 0..TASKS {
            let home = t % CPUS;
            TEST_CPU.set(Some(home));
            let pkg = make_send_package(scheds[home].target());
            let h = scheds[home].spawn_migratable(pkg, 0b1111, t as u32).unwrap();
            handles.push((home, h));
        }

        let mut finished = 0usize;
        let mut ticks = 0usize;
        while finished < TASKS && ticks < 4_000 {
            ticks += 1;
            let cpu = (next_u64() as usize) % CPUS;
            let t_now = now.fetch_add(100_000, Ordering::Relaxed) + 100_000;
            TEST_CPU.set(Some(cpu));
            let s = scheds[cpu];

            // Randomly steal if idle or drain zombies.
            if next_u64() % 3 == 0 {
                let _ = s.try_steal_idle();
            }
            s.drain_zombies();

            // Randomly wake a parked token.
            if next_u64() % 2 == 0 {
                let idx = (next_u64() as usize) % TASKS;
                if parked_tokens[idx].is_some() {
                    let _ = s.wake(&tokens[idx], true);
                }
            }

            // Simulate either preemption-tail wake collection (expire=false) or dispatcher wake collection (expire=true).
            let expire = (next_u64() % 3) != 0;
            s.locked(|c| {
                let _ = s.collect_shared_wakes(&domain, cpu, c, t_now, expire);
            });

            // Pick a task on `cpu` and perform one state transition: yield, park, or exit.
            let picked = s.locked(|c| {
                let Some((RqItem::Mig(mut m), ent)) = s.queues.get().unwrap().with_rq(cpu, t_now, |rq| rq.pick_next(t_now)) else {
                    return None;
                };
                m.entity = ent;
                m.set_state(State::Running);
                let tag = m.tag as usize;
                c.current = Some(crate::Current::Mig(m));
                Some(tag)
            });

            if let Some(tag) = picked {
                let action = next_u64() % 4;
                if remaining_steps[tag] == 0 {
                    // Exit on current CPU (possibly != lifecycle_home).
                    let (home, mslot) = s.locked(|c| {
                        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
                        s.queues.get().unwrap().with_rq(cpu, t_now, |rq| { let _ = rq.finish_curr(true); });
                        m.set_state(State::Exited(Exit(tag)));
                        (m.lifecycle_home, m)
                    });
                    s.locked(|_| {
                        s.queues.get().unwrap().push_zombie(home, mslot);
                    });
                    finished += 1;
                } else if action == 0 {
                    // Park on its token (with optional short deadline).
                    let deadline = if next_u64() % 2 == 0 { Some(t_now + 250_000) } else { None };
                    let parked = s.locked(|c| {
                        let Some(crate::Current::Mig(m)) = c.current.as_mut() else { panic!() };
                        domain.park(m.id, cpu, &tokens[tag], deadline, t_now, &mut || true).is_ok()
                    });
                    if parked {
                        parked_tokens[tag] = Some(cpu);
                        s.locked(|c| {
                            let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
                            s.queues.get().unwrap().with_rq(cpu, t_now, |rq| { let _ = rq.finish_curr(true); });
                            m.shared_wait = true;
                            m.set_state(State::Waiting(tokens[tag].0, deadline));
                            c.waiting_mig.push(m);
                        });
                    } else {
                        // Immediate re-enqueue.
                        s.locked(|c| {
                            let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
                            s.queues.get().unwrap().with_rq(cpu, t_now, |rq| {
                                let ent = rq.finish_curr(false).unwrap();
                                m.entity = ent;
                                m.set_state(State::Ready);
                                rq.enqueue(RqItem::Mig(m), ent, false);
                            });
                        });
                    }
                    remaining_steps[tag] = remaining_steps[tag].saturating_sub(1);
                } else {
                    // Yield / re-enqueue.
                    remaining_steps[tag] = remaining_steps[tag].saturating_sub(1);
                    s.locked(|c| {
                        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
                        s.queues.get().unwrap().with_rq(cpu, t_now, |rq| {
                            let mut ent = rq.finish_curr(false).unwrap();
                            rq.yield_entity(&mut ent, t_now);
                            m.entity = ent;
                            m.set_state(State::Ready);
                            rq.enqueue(RqItem::Mig(m), ent, false);
                        });
                    });
                }
            }
        }

        // Wake any remaining parked tasks and verify all 12 exit and join cleanly.
        assert_eq!(finished, TASKS, "seed={seed}: all tasks must complete without lost wake");
        for (home, handle) in &mut handles {
            TEST_CPU.set(Some(*home));
            let res = scheds[*home].try_join(handle);
            assert!(matches!(res, Ok(Some(Exit(_)))), "seed={seed}: join failed: {res:?}");
        }
        assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    }
    TEST_CPU.set(None);
}

#[test]
fn migratable_joiner_stays_pinned_and_joins_cleanly() {
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 4, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(100));
    for cpu in 0..4 {
        TEST_CPU.set(Some(cpu));
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            None,
        );
        homes.install(s).unwrap();
    }

    // Spawn child on CPU 0, steal child to CPU 2, then spawn a migratable parent on CPU 0.
    TEST_CPU.set(Some(0));
    let s0 = homes.current().unwrap();
    let mut child_handle = s0.spawn_migratable(make_send_package(s0.target()), 0b1111, 1).unwrap();

    // CPU 2 steals child and runs it to exit -> pushes zombie back to CPU 0.
    TEST_CPU.set(Some(2));
    let s2 = homes.current().unwrap();
    assert!(s2.try_steal_idle());
    let mut child_mslot = s2.locked(|_c| {
        let (RqItem::Mig(mut m), ent) = s2.queues.get().unwrap().with_rq(2, 150, |rq| rq.pick_next(150).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        assert_eq!(m.entity.last_cpu, u8::MAX, "first dispatch must see u8::MAX so migrated_in fires");
        s2.queues.get().unwrap().with_rq(2, 200, |rq| { let _ = rq.finish_curr(true); });
        m
    });
    child_mslot.set_state(State::Exited(Exit(77)));
    s2.locked(|_| s2.queues.get().unwrap().push_zombie(0, child_mslot));

    // Parent spawns on idle CPU 0 and calls `Thread::join(&mut child_handle)`.
    TEST_CPU.set(Some(0));
    let mut parent_handle = s0.spawn_migratable(make_send_package(s0.target()), 0b1111, 2).unwrap();
    s0.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s0.queues.get().unwrap().with_rq(0, 250, |rq| rq.pick_next(250).unwrap()) else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    // `join` pins via MigrationGuard during join, drains zombie, joins child, and unpins on return.
    assert_eq!(s0.join(&mut child_handle), Ok(Exit(77)));
    s0.locked(|c| {
        let Some(crate::Current::Mig(mut m)) = c.current.take() else { panic!() };
        assert_eq!(m.entity.migrate_disable, 0, "MigrationGuard must drop cleanly after join");
        s0.queues.get().unwrap().with_rq(0, 300, |rq| { let _ = rq.finish_curr(true); });
        m.set_state(State::Exited(Exit(0)));
        s0.queues.get().unwrap().push_zombie(0, m);
    });
    assert_eq!(s0.try_join(&mut parent_handle), Ok(Some(Exit(0))));
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    TEST_CPU.set(None);
}

#[test]
fn misfit_pull_up_migrates_from_lpe_to_idle_pcore() {
    use crate::topology::Topology;
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 2, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(1_000_000));
    for cpu in 0..2 {
        TEST_CPU.set(Some(cpu));
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            None,
        );
        homes.install(s).unwrap();
    }
    // Hybrid topology: CPU 0 = favored P-core (cap=1024), CPU 1 = LP-E (cap=384).
    let topo = Topology::from_ranks(2, |cpu| if cpu == 0 { (3 << 8) | 84 } else { (1 << 8) | 32 });
    homes.set_topology(topo);

    // Spawn a migratable task initially pinned to LP-E (CPU 1), then widen allowed to both CPUs.
    TEST_CPU.set(Some(1));
    let s1 = homes.current().unwrap();
    let mut handle = s1.spawn_migratable(make_send_package(s1.target()), 0b10, 1).unwrap();
    s1.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s1
            .queues
            .get()
            .unwrap()
            .with_rq(1, 1_000_000, |rq| rq.pick_next(1_000_000).unwrap())
        else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    // Widen allowed mask so the task is eligible for P-core CPU 0.
    s1.set_current_allowed(0b11);
    // Simulate 16 ms of busy execution on LP-E (cap=384) so PELT util exceeds 80% of 384 (307).
    let t_busy = 17_000_000u64;
    now.store(t_busy, Ordering::Release);
    s1.locked(|c| {
        let Some(crate::Current::Mig(m)) = c.current.as_mut() else { panic!() };
        s1.queues.get().unwrap().with_rq(1, t_busy, |rq| {
            rq.account_curr(16_000_000, t_busy, 384, 1024);
            if let Some(curr) = rq.curr_mut() {
                m.entity = *curr;
            }
        });
    });
    let snap1 = s1.queues.get().unwrap().load_snapshot(1);
    assert!(snap1.misfit_util > 0, "busy task on LP-E must publish misfit_util > 0");

    // Idle P-core (CPU 0) calls try_steal_idle: sees no queued Ready tasks,
    // detects MISFIT on CPU 1, and posts a cooperative pull_req to CPU 1.
    TEST_CPU.set(Some(0));
    let s0 = homes.current().unwrap();
    assert!(!s0.try_steal_idle(), "pull request is cooperative, not an immediate steal");
    assert!(s1.queues.get().unwrap().has_pull_req(1), "CPU 1 must receive pull_req from P-core 0");

    // On CPU 1's next tick/preemption, pick_pull_target selects idle P-core 0.
    TEST_CPU.set(Some(1));
    let pull_mask = s1.queues.get().unwrap().take_pull_req(1);
    assert_eq!(
        s1.queues.get().unwrap().pick_pull_target(pull_mask, 0b11, 1),
        Some(0),
        "misfit pull must target idle P-core 0"
    );

    // Clean up task exit & join.
    let mut mslot = s1.locked(|c| {
        let Some(crate::Current::Mig(m)) = c.current.take() else { panic!() };
        s1.queues.get().unwrap().with_rq(1, t_busy, |rq| { let _ = rq.finish_curr(true); });
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s1.locked(|_| s1.queues.get().unwrap().push_zombie(1, mslot));
    assert_eq!(s1.try_join(&mut handle), Ok(Some(Exit(0))));
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    TEST_CPU.set(None);
}

#[test]
fn win64_affinity_mask_maps_to_allowed() {
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 4, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(100));
    for cpu in 0..4 {
        TEST_CPU.set(Some(cpu));
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            None,
        );
        homes.install(s).unwrap();
    }
    TEST_CPU.set(Some(0));
    let s0 = homes.current().unwrap();
    let mut handle = s0.spawn_migratable(make_send_package(s0.target()), 0b1111, 1).unwrap();
    s0.locked(|c| {
        let (RqItem::Mig(mut m), ent) = s0
            .queues
            .get()
            .unwrap()
            .with_rq(0, 100, |rq| rq.pick_next(100).unwrap())
        else {
            panic!();
        };
        m.entity = ent;
        m.set_state(State::Running);
        c.current = Some(crate::Current::Mig(m));
    });
    assert!(!s0.need_resched.load(Ordering::Acquire));

    homes.set_migration_enabled(false);
    assert!(s0.set_current_allowed(0b0011));
    assert!(!s0.set_current_allowed(0b0100));
    assert!(!s0.need_resched.load(Ordering::Acquire));
    s0.locked(|c| {
        assert_eq!(c.current_entity_mut().unwrap().allowed, 0b0011);
        s0.queues.get().unwrap().with_rq(0, 100, |rq| {
            assert_eq!(rq.curr().unwrap().allowed, 0b0011);
        });
    });
    homes.set_migration_enabled(true);
    // Narrow affinity to CPU 2 only (excluding current CPU 0): must arm need_resched
    // and update the entity's allowed mask to 0b0100.
    assert!(s0.set_current_allowed(0b0100));
    assert!(s0.need_resched.load(Ordering::Acquire), "excluding current CPU must set need_resched");
    let mut mslot = s0.locked(|c| {
        let Some(crate::Current::Mig(m)) = c.current.take() else { panic!() };
        assert_eq!(m.entity.allowed, 0b0100);
        assert_eq!(m.entity.allowed & (1u64 << 0), 0);
        assert_ne!(m.entity.allowed & (1u64 << 2), 0);
        s0.queues.get().unwrap().with_rq(0, 200, |rq| { let _ = rq.finish_curr(true); });
        m
    });
    mslot.set_state(State::Exited(Exit(0)));
    s0.locked(|_| s0.queues.get().unwrap().push_zombie(0, mslot));
    assert_eq!(s0.try_join(&mut handle), Ok(Some(Exit(0))));
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    TEST_CPU.set(None);
}

#[test]
fn foreground_boost_promotes_lpe_task_to_pcore() {
    use crate::topology::Topology;
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 2, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(1_000_000));
    for cpu in 0..2 {
        TEST_CPU.set(Some(cpu));
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            None,
        );
        homes.install(s).unwrap();
    }
    let topo = Topology::from_ranks(2, |cpu| if cpu == 0 { (3 << 8) | 84 } else { (1 << 8) | 32 });
    homes.set_topology(topo);

    // Without boost, a low-util task (util=32) packs onto LP-E (CPU 1).
    let mut ent = crate::entity::SchedEntity::new(
        crate::entity::Affinity::Migratable { allowed: 0b11 },
        1,
        1_000_000,
    );
    ent.util = crate::pelt::PeltUtil::new_fork(32, 1_000_000);
    TEST_CPU.set(Some(1));
    let q = homes.current().unwrap().queues.get().unwrap();
    assert_eq!(q.select_target_cpu(&ent, 1, 1_000_000), 1, "low-util background task packs on LP-E");

    // Foreground input boost (floor=900, 100 ms) immediately promotes the task to P-core 0.
    homes.boost_foreground(900, 101_000_000);
    q.apply_foreground_boost(&mut ent, 2_000_000);
    assert_eq!(q.select_target_cpu(&ent, 1, 2_000_000), 0, "boosted foreground task must land on P-core 0");
    TEST_CPU.set(None);
}

#[test]
fn tlb_mask_join_vs_protect_dekker_model() {
    use core::sync::atomic::{fence, AtomicU64, AtomicUsize, Ordering};
    // Model the exact Dekker ordering between:
    //   Side A (VirtualProtect on CPU 0): write PTE=1 -> fence(SeqCst) -> mask.load(SeqCst) -> shootdown
    //   Side B (migrated_in on CPU 1):    mask.fetch_or(bit1, SeqCst) -> (CR3 flush on 0->1) -> read PTE
    // Formal Dekker invariant: it is impossible for Side A to skip CPU 1 (`!sent_ipi`)
    // AND for Side B to execute its CR3 flush before seeing `PTE == 1` (`saw_pte == 0`).
    const ITERS: usize = 20_000;
    let pte_gen = Arc::new(AtomicUsize::new(0));
    let cpu_mask = Arc::new(AtomicU64::new(1)); // CPU 0 already present
    let saw_pte = Arc::new(AtomicUsize::new(0));
    let phase = Arc::new(AtomicUsize::new(0));

    let pte_b = pte_gen.clone();
    let mask_b = cpu_mask.clone();
    let saw_b = saw_pte.clone();
    let phase_b = phase.clone();

    let joiner = std::thread::spawn(move || {
        for iter in 1..=ITERS {
            while phase_b.load(Ordering::Acquire) != iter * 2 - 1 {
                core::hint::spin_loop();
            }
            let prev = mask_b.fetch_or(1u64 << 1, Ordering::SeqCst);
            assert_eq!(prev & (1u64 << 1), 0);
            // Local CR3 reload is serializing; subsequent page walk observes pte_gen.
            saw_b.store(pte_b.load(Ordering::SeqCst), Ordering::Release);
            phase_b.store(iter * 2, Ordering::Release);
        }
    });

    let mut violations = 0usize;
    for iter in 1..=ITERS {
        pte_gen.store(0, Ordering::SeqCst);
        cpu_mask.store(1u64 << 0, Ordering::SeqCst);
        saw_pte.store(0, Ordering::SeqCst);
        phase.store(iter * 2 - 1, Ordering::Release);

        // Side A: publish new PTE=1, SeqCst fence, load WIN64_CPU_MASK.
        pte_gen.store(1, Ordering::SeqCst);
        fence(Ordering::SeqCst);
        let mask = cpu_mask.load(Ordering::SeqCst);
        let sent_ipi = (mask & (1u64 << 1)) != 0;

        while phase.load(Ordering::Acquire) != iter * 2 {
            core::hint::spin_loop();
        }
        if !sent_ipi && saw_pte.load(Ordering::Acquire) == 0 {
            violations += 1;
        }
    }
    joiner.join().unwrap();
    assert_eq!(violations, 0, "Dekker protocol must forbid (!sent_ipi && saw_old_pte)");
}

#[test]
fn pinned_and_disallowed_misfit_never_triggers_pull_ipi() {
    use crate::topology::Topology;
    let _irq_guard = crate::queues::lock_check::require_irq_masked();
    let notify = CountingNotify::new();
    let domain = WaitDomain::new(16, 3, notify).unwrap();
    let homes = make_atomic_homes(domain.clone(), 8, test_cpu);
    let now = Arc::new(AtomicU64::new(1_000_000));
    for cpu in 0..3 {
        TEST_CPU.set(Some(cpu));
        let s = crate::tests::make_atomic_scheduler_checked(
            cpu,
            8,
            domain.clone(),
            now.clone(),
            Some(test_cpu),
            None,
        );
        homes.install(s).unwrap();
    }
    // CPU 0 = P-core (excluded by scanout_exclusive), CPU 1 = P-core, CPU 2 = LP-E.
    let topo = Topology::from_ranks(3, |c| match c {
        0 | 1 => (3u16 << 8) | 84,
        _ => (1u16 << 8) | 40,
    });
    homes.set_topology(topo);

    // 1. Pinned heavy task on LP-E CPU 2 must NOT publish misfit_util or receive pull_req.
    TEST_CPU.set(Some(2));
    let s2 = homes.current().unwrap();
    let q = s2.queues.get().unwrap();
    let lpe_cap = q.cpu_capacity(2);
    s2.locked(|_| {
        q.with_rq(2, 1_000_000, |rq| {
            let mut ent = crate::entity::SchedEntity::new(crate::entity::Affinity::Pinned(2), 2, 1_000_000);
            ent.util = crate::pelt::PeltUtil::new_fork(900, 1_000_000);
            rq.enqueue(RqItem::Pinned(0, ThreadId(crate::identity().unwrap())), ent, true);
            let _ = rq.pick_next(1_000_000);
            let _ = rq.account_curr(2_000_000, 3_000_000, lpe_cap, 1024);
        });
    });
    assert!(!q.try_steal_idle(1, 3_000_000));
    assert!(!q.has_pull_req(2), "pinned task on LP-E must not trigger pull_req");
    s2.locked(|_| {
        q.with_rq(2, 3_000_000, |rq| {
            let _ = rq.finish_curr(true);
        });
    });

    // 2. Migratable heavy task on LP-E CPU 2 with allowed = {1, 2} (excluding CPU 0):
    //    idle CPU 0 must NOT trigger pull_req, while idle CPU 1 MUST trigger pull_req.
    let mut handle = s2.spawn_migratable(make_send_package(s2.target()), 0b110, 0).unwrap();
    // spawn_migratable may have placed it on idle P-core 1; move it onto LP-E 2 as running misfit.
    let mut mslot = None;
    s2.locked(|_| {
        for c in 0..3 {
            if let Some((RqItem::Mig(m), _)) = q.with_rq(c, 3_000_000, |rq| rq.pick_next(3_000_000)) {
                q.with_rq(c, 3_000_000, |rq| {
                    let _ = rq.finish_curr(true);
                });
                mslot = Some(m);
                break;
            }
        }
    });
    let mut mslot = mslot.expect("spawned migratable slot");
    mslot.entity.util = crate::pelt::PeltUtil::new_fork(900, 3_000_000);
    let ent = mslot.entity;
    let mslot_back = s2.locked(|_| {
        q.with_rq(2, 3_000_000, |rq| {
            rq.enqueue(RqItem::Mig(mslot), ent, true);
            let (RqItem::Mig(m), _) = rq.pick_next(3_000_000).unwrap() else { panic!() };
            let _ = rq.account_curr(2_000_000, 5_000_000, lpe_cap, 1024);
            m
        })
    });
    assert!(!q.try_steal_idle(0, 5_000_000));
    assert!(!q.has_pull_req(2), "disallowed CPU 0 must not pull misfit task");
    assert!(!q.try_steal_idle(1, 5_000_000));
    assert!(q.has_pull_req(2), "allowed idle P-core 1 must pull misfit task");

    s2.locked(|_| {
        q.with_rq(2, 5_000_000, |rq| {
            let _ = rq.finish_curr(true);
        });
    });
    let mut mslot_back = mslot_back;
    mslot_back.set_state(State::Exited(Exit(0)));
    s2.locked(|_| q.push_zombie(2, mslot_back));
    assert_eq!(s2.try_join(&mut handle), Ok(Some(Exit(0))));
    assert_eq!(crate::queues::lock_check::irq_mask_depth(), 0);
    TEST_CPU.set(None);
}
