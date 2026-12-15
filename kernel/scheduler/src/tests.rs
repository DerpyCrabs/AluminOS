extern crate std;
use super::*;
use std::rc::Rc;
#[test]
fn prepared_identity_is_scheduler_bound_and_survives_tls_setup() {
    let make = || make_test_scheduler(1);
    let first = make();
    assert_eq!(first.exited_epoch(), 0);
    let second = make();
    assert_ne!(first.scheduler_id(),second.scheduler_id());
    let home=first.scheduler_id();
    let prepared = first.prepare_thread().unwrap();
    let expected = prepared.id();
    let d = Rc::new(Cell::new(0));
    let stack = || Box::new(Memory {
        bytes: std::vec![0; 512].into_boxed_slice(), drops: d.clone(),
    }) as Box<dyn Stack>;
    assert!(matches!(second.spawn_prepared(prepared, stack(), Box::new(Local), Task::new(|_| Exit(0))), Err(Error::UnknownThread)));
    let prepared = first.prepare_thread().unwrap();
    assert_ne!(prepared.id(), expected);
    let expected = prepared.id();
    let handle = first.spawn_prepared(prepared, stack(), Box::new(Local), Task::new(|_| Exit(0))).unwrap();
    assert_eq!(handle.id(), expected);
    first.locked(|c| c.current=Some(Current::Pinned(0)));
    assert_eq!(first.id(),expected);assert_ne!(first.id(),home);
    assert_eq!(first.scheduler_id(),home);
    first.locked(|c| c.current=None);
    first.locked(|c| c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state = State::Exited(Exit(0)));
    let mut handle = handle;
    assert_eq!(first.try_join(&mut handle), Ok(Some(Exit(0))));
}
struct Memory {
    bytes: Box<[u128]>,
    drops: Rc<Cell<usize>>,
}
impl Drop for Memory {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}
unsafe impl Stack for Memory {
    fn bounds(&self) -> (usize, usize) {
        let p = self.bytes.as_ptr() as usize;
        (p, p + self.bytes.len() * 16)
    }
}
struct Local;
unsafe impl Tls for Local {
    fn thread_pointer(&self) -> usize {
        0
    }
}
fn slot<'a>(state: State, drops: &Rc<Cell<usize>>) -> Option<Box<Slot<'a>>> {
    Some(Box::new(Slot {
        observation: None,
        dispatch_time: DispatchTime::default(),
        cpu_clock: None,
        vm_cpu_mask: None,
        entity: entity::SchedEntity::new(
            entity::Affinity::Pinned(0),
            0,
            0,
        ),
        last_account_ns: 0,
        yielded: false,
        id: ThreadId(identity().unwrap()),
        state,
        context: context::Context::default(),
        task: Box::new(Task::new(|_| Exit(0))),
        _stack: Box::new(Memory {
            bytes: std::vec![0; 512].into_boxed_slice(),
            drops: drops.clone(),
        }),
        stack_bounds: (0, 0),
        _tls: Box::new(Local),
        wake: WaitResult::Woken,
        shared_wait: false,
        preemption_tail: false,
        domain: None,
        _lease: None,
    }))
}
fn slot_entry<'a>(state: State, drops: &Rc<Cell<usize>>) -> Option<SlotEntry<'a>> {
    slot(state, drops).map(SlotEntry::Local)
}
pub(crate) struct SendStack(pub(crate) Box<[u128]>);
unsafe impl Stack for SendStack {
    fn bounds(&self) -> (usize, usize) {
        let p = self.0.as_ptr() as usize;
        (p, p + self.0.len() * 16)
    }
}
pub(crate) struct SendTls;
unsafe impl Tls for SendTls {
    fn thread_pointer(&self) -> usize { 0 }
}
pub(crate) fn make_send_package(target: SpawnTarget) -> TaskTransfer<'static> {
    TaskTransfer::new(
        target.prepare_thread().unwrap(),
        Box::new(SendStack(std::vec![0; 512].into_boxed_slice())),
        Box::new(SendTls),
        SendTask::new(|_| Exit(0)),
    )
}
pub(crate) struct AtomicHost {
    pub(crate) cpu: usize,
    pub(crate) now: Arc<AtomicU64>,
    pub(crate) current_cpu: Option<fn() -> Option<usize>>,
    pub(crate) on_try_disable: Option<fn()>,
}
unsafe impl Host for AtomicHost {
    type Mask = ();
    fn disable(&self) {
        if let Some(get_cpu) = self.current_cpu {
            assert_eq!(get_cpu(), Some(self.cpu), "foreign scheduler Host");
        }
        queues::lock_check::mask_enter();
    }
    fn try_disable(&self) -> Option<()> {
        if let Some(hook) = self.on_try_disable {
            hook();
        }
        queues::lock_check::mask_enter();
        if let Some(get_cpu) = self.current_cpu {
            if get_cpu() != Some(self.cpu) {
                queues::lock_check::mask_exit();
                return None;
            }
        }
        Some(())
    }
    fn restore(&self, _: ()) {
        queues::lock_check::mask_exit();
    }
    fn now_ns(&self) -> u64 { self.now.load(Ordering::Acquire) }
}
pub(crate) fn make_atomic_homes(
    domain: Arc<wait::WaitDomain>,
    capacity: usize,
    current_cpu: fn() -> Option<usize>,
) -> home::Homes<AtomicHost> {
    let homes = unsafe { home::Homes::new(domain, capacity, current_cpu).unwrap() };
    homes.set_migration_enabled(true);
    homes
}
pub(crate) fn make_atomic_scheduler(
    cpu: usize,
    capacity: usize,
    domain: Arc<wait::WaitDomain>,
    now: Arc<AtomicU64>,
) -> &'static Scheduler<'static, AtomicHost> {
    make_atomic_scheduler_checked(cpu, capacity, domain, now, None, None)
}
pub(crate) fn make_atomic_scheduler_checked(
    cpu: usize,
    capacity: usize,
    domain: Arc<wait::WaitDomain>,
    now: Arc<AtomicU64>,
    current_cpu: Option<fn() -> Option<usize>>,
    on_try_disable: Option<fn()>,
) -> &'static Scheduler<'static, AtomicHost> {
    let s = unsafe {
        Scheduler::new_on_cpu(
            AtomicHost { cpu, now, current_cpu, on_try_disable },
            capacity,
            domain,
            cpu,
        )
        .unwrap()
    };
    Box::leak(unsafe { Pin::into_inner_unchecked(s) })
}
fn make_test_scheduler<'a>(capacity: usize) -> Pin<Box<Scheduler<'a, TestHost>>> {
    make_test_scheduler_with(TestHost::new(Rc::new(Cell::new(0))), capacity)
}
fn make_test_scheduler_with<'a>(host: TestHost, capacity: usize) -> Pin<Box<Scheduler<'a, TestHost>>> {
    unsafe { Scheduler::new(host, capacity).unwrap() }
}

#[test]
fn preemption_admission_is_task_local_and_excludes_dispatcher_and_nested_tail() {
    let scheduler = make_test_scheduler(2);
    let drops=Rc::new(Cell::new(0));
    scheduler.locked(|c| {
        c.slots[0]=slot_entry(State::Running,&drops);
        c.slots[1]=slot_entry(State::Ready,&drops);
        c.current=Some(Current::Pinned(0));
    });
    // A dispatcher may still carry current until post-switch bookkeeping.
    scheduler.request_resched();
    assert!(!scheduler.prepare_preemption());
    scheduler.task_active.set(true);
    assert!(scheduler.prepare_preemption());
    scheduler.request_resched();
    assert!(!scheduler.prepare_preemption());
    scheduler.locked(|c| {
        c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Ready;
        c.slots[1].as_mut().unwrap().as_local_mut().unwrap().state=State::Running;
        c.current=Some(Current::Pinned(1));
    });
    scheduler.request_resched();
    assert!(scheduler.prepare_preemption(),"suspended peer must not suppress this task's slice");
    scheduler.finish_preemption();
    scheduler.request_resched();
    assert!(scheduler.prepare_preemption());
    scheduler.finish_preemption();
    scheduler.locked(|c| {
        c.slots[1].as_mut().unwrap().as_local_mut().unwrap().state=State::Exited(Exit(0));
        c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Running;
        c.current=Some(Current::Pinned(0));
    });
    scheduler.request_resched();
    assert!(!scheduler.prepare_preemption());
    scheduler.finish_preemption();
    scheduler.request_resched();
    assert!(scheduler.prepare_preemption());
    scheduler.finish_preemption();
    scheduler.task_active.set(false);
    scheduler.locked(|c| {c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Exited(Exit(0));c.current=None;});
    scheduler.request_resched();
    assert!(!scheduler.prepare_preemption());
}
#[test]
fn deferred_preemption_coalesces_until_native_exit_and_stays_home_local() {
    let first = make_test_scheduler(1);
    let other = make_test_scheduler(1);
    // Native-operation exclusion cannot acquire Host masks or Core borrows.
    // Retaining the request must therefore also work inside a live Core borrow.
    first.locked(|_|{for _ in 0..8{first.defer_preemption();}});
    assert!(!other.take_deferred_preemption(),"another home cannot consume the request");
    assert!(first.take_deferred_preemption(),"safe operation exit schedules once");
    assert!(!first.take_deferred_preemption(),"coalesced interrupts cannot cause repeated yields");
    first.defer_preemption();
    assert!(first.take_deferred_preemption(),"a later interrupt must survive the previous consumption");
}

#[test]
fn nested_tail_request_retries_only_after_outer_tail_finishes() {
    let scheduler = make_test_scheduler(1);
    let drops=Rc::new(Cell::new(0));
    scheduler.locked(|c|{c.slots[0]=slot_entry(State::Running,&drops);c.current=Some(Current::Pinned(0));});
    scheduler.task_active.set(true);
    scheduler.request_resched();
    assert!(scheduler.prepare_preemption());
    for _ in 0..8{
        scheduler.request_resched();
        assert!(!scheduler.prepare_preemption(),"never admit a recursive tail");
    }
    assert!(scheduler.finish_preemption(),"safe tail exit must retain a retry");
    assert!(scheduler.prepare_preemption(),"retry reuses the outer saved register frame");
    assert!(!scheduler.finish_preemption(),"one retry consumes all excluded interrupts");
    scheduler.defer_preemption();
    assert!(scheduler.prepare_preemption(),"an ordinary preemption also satisfies deferred work");
    assert!(!scheduler.finish_preemption(),"do not replay an already serviced request");
    scheduler.task_active.set(false);
    scheduler.locked(|c|{c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Exited(Exit(0));c.current=None;});
}

#[test]
fn eevdf_skips_waiters_and_zombies_and_orders_by_deadline() {
    let scheduler = make_test_scheduler(4);
    let d = Rc::new(Cell::new(0));
    let token = identity().unwrap();
    scheduler.locked(|c| {
        let mut s0 = slot(State::Ready, &d).unwrap();
        s0.entity.slice_ns = 6_000_000;
        let e0 = s0.entity;
        c.slots[0] = Some(SlotEntry::Local(s0));
        c.local_rq.enqueue(0, e0, true);

        c.slots[1] = slot_entry(State::Waiting(token, None), &d);
        c.slots[2] = slot_entry(State::Exited(Exit(7)), &d);

        let mut s3 = slot(State::Ready, &d).unwrap();
        s3.entity.slice_ns = 1_000_000;
        let e3 = s3.entity;
        c.slots[3] = Some(SlotEntry::Local(s3));
        c.local_rq.enqueue(3, e3, true);

        // Slot 3 has an earlier virtual deadline than slot 0; waiters/zombies are never queued.
        assert_eq!(c.local_rq.pick_next(0).map(|(i, _)| i), Some(3));
        let _ = c.local_rq.finish_curr(true);
        assert_eq!(c.local_rq.pick_next(0).map(|(i, _)| i), Some(0));
        let _ = c.local_rq.finish_curr(true);
        assert!(c.local_rq.pick_next(0).is_none());
    });
}
#[test]
fn wake_one_all_and_wrong_token() {
    let scheduler = make_test_scheduler(2);
    let d = Rc::new(Cell::new(0));
    let t = identity().unwrap();
    scheduler.locked(|c| {
        c.slots[0] = slot_entry(State::Waiting(t, None), &d);
        c.slots[1] = slot_entry(State::Waiting(t, None), &d);
        assert_eq!(scheduler.wake_local_waiters(c, identity().unwrap(), true, 0).0, 0);
        assert_eq!(scheduler.wake_local_waiters(c, t, false, 0).0, 1);
        assert_eq!(scheduler.wake_local_waiters(c, t, true, 0).0, 1);
        assert_eq!(scheduler.wake_local_waiters(c, t, true, 0).0, 0);
        assert_eq!(c.local_rq.len(), 2);
    });
}
#[test]
fn deadline_equality_and_wake_wins_once_published() {
    let scheduler = make_test_scheduler(2);
    let d = Rc::new(Cell::new(0));
    let t = identity().unwrap();
    scheduler.locked(|c| {
        c.slots[0] = slot_entry(State::Waiting(t, Some(10)), &d);
        c.slots[1] = slot_entry(State::Waiting(t, Some(11)), &d);
        scheduler.expire_local_waiters(c, 9);
        assert!(c.local_rq.pick_next(9).is_none());
        scheduler.expire_local_waiters(c, 10);
        assert_eq!(c.slots[0].as_ref().unwrap().as_local().unwrap().wake, WaitResult::TimedOut);
        assert_eq!(scheduler.wake_local_waiters(c, t, true, 10).0, 1);
        scheduler.expire_local_waiters(c, 11);
        assert_eq!(c.slots[1].as_ref().unwrap().as_local().unwrap().wake, WaitResult::Woken);
    });
}
struct TestHost {
    depth: Rc<Cell<usize>>,
    now: Rc<Cell<u64>>,
    rearms: Rc<Cell<usize>>,
}
impl TestHost {
    fn new(depth: Rc<Cell<usize>>) -> Self {
        Self { depth, now: Rc::new(Cell::new(0)), rearms: Rc::new(Cell::new(0)) }
    }
}

#[test]
fn pending_external_completion_is_published_under_mask_before_dispatch_scan() {
    struct Notify;
    impl wait::Notify for Notify { fn notify(&self, _: usize) {} }
    struct CompletionHost {
        mask: TestHost,
        domain: Arc<wait::WaitDomain>,
        token: WaitToken,
        published: Rc<Cell<bool>>,
    }
    // SAFETY: hosted state model only, balanced LIFO masks, fixed clock/home.
    unsafe impl Host for CompletionHost {
        type Mask=usize;
        fn disable(&self)->usize {self.mask.disable()}
        fn restore(&self,mask:usize) {self.mask.restore(mask)}
        fn now_ns(&self)->u64 {
            assert!(self.published.get(),"selection must see external completion first");0
        }
        fn service_pending(&self) {
            assert!(self.mask.depth.get()>0,"notification-to-selection gap must stay masked");
            if !self.published.replace(true) {assert_eq!(self.domain.wake(&self.token,true),1);}
        }
    }
    let domain=wait::WaitDomain::new(1,1,Arc::new(Notify)).unwrap();
    let id=ThreadId(identity().unwrap());let token=WaitToken::new().unwrap();
    domain.register(id,0).unwrap();
    domain.park(id,0,&token,None,0,&mut ||true).unwrap();
    let depth=Rc::new(Cell::new(0));let published=Rc::new(Cell::new(false));
    // The pending completion belongs to another retained waiter; no model
    // context switch is needed to exercise the real dispatcher boundary.
    let scheduler=unsafe {Scheduler::new(CompletionHost {
        mask:TestHost::new(depth.clone()),domain:domain.clone(),token,published:published.clone(),
    },1)}.unwrap();
    assert_eq!(domain.result(id,0,0),None);
    assert_eq!(scheduler.run(1),Ok(RunResult::Idle{next_deadline:None}));
    assert_eq!(domain.result(id,0,0),Some(WaitResult::Woken));
    assert_eq!(depth.get(),0);
    domain.unregister(id);
}
unsafe impl Host for TestHost {
    type Mask = usize;
    fn disable(&self) -> usize {
        let d = self.depth.get();
        self.depth.set(d + 1);
        d
    }
    fn restore(&self, d: usize) {
        assert_eq!(self.depth.get(), d + 1);
        self.depth.set(d);
    }
    fn now_ns(&self) -> u64 {
        self.now.get()
    }
    fn rearm_timer(&self) {
        self.rearms.set(self.rearms.get() + 1);
    }
}
#[test]
fn join_reclaims_only_zombie_and_ids_never_recycle() {
    let d = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler(1);
    let item = slot_entry(State::Ready, &d);
    let id = item.as_ref().unwrap().id();
    scheduler.locked(|c| c.slots[0] = item);
    let mut h = JoinHandle { id, joined: false };
    assert_eq!(scheduler.try_join(&mut h), Ok(None));
    assert_eq!(d.get(), 0);
    scheduler.locked(|c| c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state = State::Exited(Exit(42)));
    assert_eq!(scheduler.try_join(&mut h), Ok(Some(Exit(42))));
    assert_eq!(d.get(), 1);
    assert_eq!(scheduler.try_join(&mut h), Err(Error::AlreadyJoined));
    assert!(identity().unwrap().get() > id.get());
    assert_eq!(scheduler.host.depth.get(), 0);
}
#[test]
fn condition_recheck_is_masked_and_mismatch_precedes_timeout() {
    let d = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler(1);
    scheduler.locked(|c| {
        c.slots[0] = slot_entry(State::Running, &d);
        c.current = Some(Current::Pinned(0));
    });
    let token = WaitToken::new().unwrap();
    assert_eq!(
        scheduler.wait(&token, Some(0), &mut || {
            assert!(scheduler.host.depth.get() > 0);
            false
        }),
        WaitResult::Changed
    );
    assert_eq!(
        scheduler.wait(&token, Some(0), &mut || true),
        WaitResult::TimedOut
    );
    scheduler.locked(|c| assert_eq!(c.slots[0].as_ref().unwrap().as_local().unwrap().state, State::Running));
    assert_eq!(scheduler.host.depth.get(), 0);
}
#[test]
fn failed_spawn_drops_all_transferred_owners() {
    struct Capture(Rc<Cell<usize>>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let d = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler(1);
    scheduler.locked(|c| c.slots[0] = slot_entry(State::Ready, &d));
    let capture = Capture(d.clone());
    let task = Task::new(move |_| {
        drop(capture);
        Exit(0)
    });
    let stack = Box::new(Memory {
        bytes: std::vec![0;512].into_boxed_slice(),
        drops: d.clone(),
    });
    assert!(matches!(
        scheduler.spawn(stack, Box::new(Local), task),
        Err(Error::Capacity)
    ));
    assert_eq!(d.get(), 2);
}
#[test]
fn retained_foreign_context_drops_on_join() {
    struct Capture(Rc<Cell<usize>>);
    impl Drop for Capture {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    unsafe fn unused(_: *mut Capture, _: &dyn Thread) -> ! {
        panic!("model must not execute foreign entry")
    }
    let d = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler(1);
    let mut item = slot(State::Exited(Exit(0)), &d).unwrap();
    item.task = Box::new(unsafe { Task::foreign(Capture(d.clone()), unused) });
    let mut handle = JoinHandle {
        id: item.id,
        joined: false,
    };
    scheduler.locked(|c| c.slots[0] = Some(SlotEntry::Local(item)));
    assert_eq!(d.get(), 0);
    scheduler.try_join(&mut handle).unwrap();
    assert_eq!(d.get(), 2); // stack and retained context, after leaving departed stack
}

#[test]
fn join_destroys_retained_context_with_heap_mask() {
    struct RequiresMask(Rc<Cell<usize>>, Rc<Cell<usize>>);
    impl Drop for RequiresMask {
        fn drop(&mut self) {
            assert!(self.0.get() > 0, "join destruction requires heap mask");
            self.1.set(self.1.get() + 1);
        }
    }
    unsafe fn unused(_: *mut RequiresMask, _: &dyn Thread) -> ! {
        panic!("model must not enter task")
    }
    let depth = Rc::new(Cell::new(0));
    let drops = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler_with(TestHost::new(depth.clone()), 1);
    let mut item = slot(State::Exited(Exit(0)), &drops).unwrap();
    item.task = Box::new(unsafe { Task::foreign(RequiresMask(depth.clone(), drops.clone()), unused) });
    let mut handle = JoinHandle { id: item.id, joined: false };
    scheduler.locked(|core| core.slots[0] = Some(SlotEntry::Local(item)));
    assert_eq!(depth.get(), 0);
    assert_eq!(scheduler.try_join(&mut handle), Ok(Some(Exit(0))));
    assert_eq!(drops.get(), 2);
    assert_eq!(depth.get(), 0);
}

#[test]
fn capacity_cleanup_admission_can_read_current_id_under_caller_mask() {
    // Hosted model executes actual spawn/locked/drop ordering, never switching.
    struct AdmittedStack {
        memory: Memory,
        scheduler: &'static Scheduler<'static, TestHost>,
        expected: ThreadId,
        admitted: Rc<Cell<usize>>,
    }
    impl Drop for AdmittedStack {
        fn drop(&mut self) {
            assert!(self.scheduler.host.depth.get() > 0, "caller allocation mask lost");
            // Same scheduler read required by authentic mapping-stack admission.
            assert_eq!(self.scheduler.current_id(), self.expected);
            self.admitted.set(self.admitted.get() + 1);
        }
    }
    unsafe impl Stack for AdmittedStack {
        fn bounds(&self) -> (usize, usize) { self.memory.bounds() }
    }
    let depth = Rc::new(Cell::new(0));
    let drops = Rc::new(Cell::new(0));
    let admitted = Rc::new(Cell::new(0));
    let pinned = make_test_scheduler_with(TestHost::new(depth.clone()), 1);
    // Stable test-only scheduler reference for a destructor callback. No dispatch.
    let scheduler: &'static Scheduler<'static, TestHost> = Box::leak(unsafe { Pin::into_inner_unchecked(pinned) });
    scheduler.locked(|c| c.slots[0] = slot_entry(State::Ready, &drops));
    let expected = scheduler.current_id();
    let prepared = scheduler.prepare_thread().unwrap();
    let caller_mask = Mask(&scheduler.host, Some(scheduler.host.disable()));
    let stack = Box::new(AdmittedStack {
        memory: Memory { bytes: std::vec![0;512].into_boxed_slice(), drops: drops.clone() },
        scheduler, expected, admitted: admitted.clone(),
    });
    assert!(matches!(scheduler.spawn_prepared(prepared, stack, Box::new(Local), Task::new(|_| Exit(0))), Err(Error::Capacity)));
    assert_eq!(admitted.get(), 1);
    assert_eq!(drops.get(), 1);
    assert_eq!(scheduler.current_id(), expected);
    assert_eq!(depth.get(), 1);
    drop(caller_mask);
    assert_eq!(depth.get(), 0);
    // Rejected publication did not disturb the occupied slot.
    let occupied = scheduler.locked(|c| c.slots[0].take());
    assert!(occupied.is_some());
    drop(occupied);
    assert_eq!(drops.get(), 2);
}

#[test]
fn dropping_unstarted_shared_scheduler_releases_domain_capacity() {
    struct Notify;
    impl wait::Notify for Notify { fn notify(&self, _: usize) {} }
    let domain = wait::WaitDomain::new(1, 2, Arc::new(Notify)).unwrap();
    let drops = Rc::new(Cell::new(0));
    for cpu in 0..2 {
        // Host-model only; no architecture switch is attempted. Each scheduler
        // and its unstarted owners are destroyed on the creating host thread.
        let scheduler = unsafe { Scheduler::new_on_cpu(TestHost::new(Rc::new(Cell::new(0))), 1, domain.clone(), cpu) }.unwrap();
        assert_eq!(scheduler.idle_readiness(), Err(Error::Busy));
        let _handle = scheduler.spawn(Box::new(Memory { bytes: std::vec![0;512].into_boxed_slice(), drops: drops.clone() }), Box::new(Local), Task::new(|_| Exit(0))).unwrap();
        drop(scheduler);
    }
    assert_eq!(drops.get(), 2);
}

#[test]
fn idle_rescan_observes_all_waiters_and_foreground_wakes_without_consuming() {
    let depth=Rc::new(Cell::new(0));
    let drops=Rc::new(Cell::new(0));
    // SAFETY: model-only scheduler; no privileged switch or real task execution.
    let scheduler = make_test_scheduler_with(TestHost::new(depth.clone()), 64);
    let token=WaitToken::new().unwrap();
    scheduler.locked(|c| {
        c.slots[0]=slot_entry(State::Waiting(token.0,Some(10_000_000)),&drops);
        c.slots[63]=slot_entry(State::Waiting(token.0,Some(1_000_000)),&drops);
    });
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Quiescent {next_deadline:Some(1_000_000)}));
    // Host foreground work may wake a nonowner after run returned Idle.
    assert_eq!(scheduler.wake(&token,false),1);
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
    scheduler.locked(|c|c.slots[0].as_mut().unwrap().as_local_mut().unwrap().state=State::Exited(Exit(0)));
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Quiescent {next_deadline:Some(1_000_000)}));
    scheduler.locked(|c|c.slots[63].as_mut().unwrap().as_local_mut().unwrap().state=State::Waiting(token.0,Some(0)));
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Runnable));
    scheduler.locked(|c| {
        // Equality is due, but a query must not fabricate timeout/completion.
        assert_eq!(c.slots[63].as_ref().unwrap().as_local().unwrap().state,State::Waiting(token.0,Some(0)));
        c.slots[63].as_mut().unwrap().as_local_mut().unwrap().state=State::Waiting(token.0,None);
    });
    assert_eq!(scheduler.idle_readiness(),Ok(IdleReadiness::Quiescent {next_deadline:None}));
    scheduler.running.set(true);
    assert_eq!(scheduler.idle_readiness(),Err(Error::Busy));
    scheduler.running.set(false);
    scheduler.locked(|c|c.current=Some(Current::Pinned(63)));
    assert_eq!(scheduler.idle_readiness(),Err(Error::Busy));
    scheduler.locked(|c|c.current=None);
    assert_eq!(depth.get(),0);
    assert_eq!(drops.get(),0);
}

#[test]
fn shared_waiters_observe_wakes_and_deadlines_without_another_notification() {
    struct Notify;
    impl wait::Notify for Notify { fn notify(&self, _: usize) {} }
    let domain = wait::WaitDomain::new(2, 1, Arc::new(Notify)).unwrap();
    let scheduler = unsafe {
        Scheduler::new_on_cpu(TestHost::new(Rc::new(Cell::new(0))), 2, domain.clone(), 0)
    }.unwrap();
    let drops = Rc::new(Cell::new(0));
    let event = WaitToken::new().unwrap();
    let timeout = WaitToken::new().unwrap();
    scheduler.locked(|c| {
        c.slots[0] = slot_entry(State::Waiting(event.0, None), &drops);
        c.slots[1] = slot_entry(State::Waiting(timeout.0, Some(10)), &drops);
        for (slot, (token, deadline)) in c.slots.iter_mut().zip([(&event, None), (&timeout, Some(10))]) {
            let entry = slot.as_mut().unwrap().as_local_mut().unwrap();
            domain.register(entry.id, 0).unwrap();
            domain.park(entry.id, 0, token, deadline, 0, &mut || true).unwrap();
            entry.shared_wait = true;
        }
        scheduler.collect_shared_wakes(&domain, 0, c, 3, true);
        assert!(c.local_rq.pick_next(3).is_none());
        assert_eq!(domain.wake(&event, false), 1);
        scheduler.collect_shared_wakes(&domain, 0, c, 4, true);
        assert_eq!(c.local_rq.pick_next(4).map(|(i, _)| i), Some(0));
        let _ = c.local_rq.finish_curr(true);
        assert_eq!(c.slots[0].as_ref().unwrap().as_local().unwrap().wake, WaitResult::Woken);
        assert!(c.slots[1].as_ref().unwrap().as_local().unwrap().shared_wait);
        scheduler.collect_shared_wakes(&domain, 0, c, 10, true);
        assert_eq!(c.local_rq.pick_next(10).map(|(i, _)| i), Some(1));
        assert_eq!(c.slots[1].as_ref().unwrap().as_local().unwrap().wake, WaitResult::TimedOut);
    });
}

#[test]
fn dispatch_time_excludes_intervening_peer_and_idle_intervals() {
    let mut time = DispatchTime::default();
    time.started_ns = 10;
    assert_eq!(time.total(19), 9);
    time.finish(25);
    time.started_ns = 400;
    assert_eq!(time.total(400), 15);
    time.finish(408);
    assert_eq!(time.completed_ns, 23);
}

#[test]
fn observed_wait_reports_wake_before_redispatch() {
    let observation = TaskObservation::new();
    let scheduler = make_test_scheduler(1);
    let drops = Rc::new(Cell::new(0));
    let token = WaitToken::new().unwrap();
    scheduler.locked(|c| {
        c.slots[0] = slot_entry(State::Running, &drops);
        let task = c.slots[0].as_mut().unwrap().as_local_mut().unwrap();
        task.observation = Some(&observation);
        task.set_state(State::Waiting(token.0, None));
        assert_eq!(observation.state(), "waiting");
        assert_eq!(scheduler.wake_local_waiters(c, token.0, false, 0).0, 1);
        assert_eq!(observation.state(), "ready");
    });
}

#[test]
fn task_cpu_clock_excludes_waits_between_dispatches() {
    let clock = TaskCpuClock::default();
    let mut time = DispatchTime { completed_ns: 10, started_ns: 40 };
    clock.start(&time);
    assert_eq!(clock.read(|| 48), 18);
    time.finish(50);
    clock.stop(time.completed_ns);
    assert_eq!(clock.read(|| 5000), 20);
    time.started_ns = 6000;
    clock.start(&time);
    assert_eq!(clock.read(|| 6005), 25);
}

#[test]
fn preemption_deadline_extends_solo_quantum_and_respects_peers_and_waiters() {
    let scheduler = make_test_scheduler(4);
    let drops = Rc::new(Cell::new(0));
    let token = WaitToken::new().unwrap();
    // Solo running task gets the extended solo quantum.
    scheduler.locked(|c| {
        let s0 = slot(State::Ready, &drops).unwrap();
        let e0 = s0.entity;
        c.slots[0] = Some(SlotEntry::Local(s0));
        c.local_rq.enqueue(0, e0, true);
        let (idx, ent) = c.local_rq.pick_next(1_000).unwrap();
        assert_eq!(idx, 0);
        let l0 = c.slots[0].as_mut().unwrap().as_local_mut().unwrap();
        l0.entity = ent;
        l0.state = State::Running;
        c.current = Some(Current::Pinned(0));
    });
    assert_eq!(scheduler.preemption_deadline_with_solo(1_000, 100_000_000), Some(100_001_000));
    // A timed waiter sooner than solo_slice clamps the deadline to the waiter.
    scheduler.locked(|c| {
        c.slots[1] = slot_entry(State::Waiting(token.0, Some(25_000)), &drops);
    });
    assert_eq!(scheduler.preemption_deadline_with_solo(1_000, 100_000_000), Some(25_000));
    // An already-expired waiter triggers immediate deadline at `now`.
    scheduler.locked(|c| {
        c.slots[1] = slot_entry(State::Waiting(token.0, Some(900)), &drops);
    });
    assert_eq!(scheduler.preemption_deadline_with_solo(1_000, 100_000_000), Some(1_000));
    // A Ready peer in the EEVDF runqueue uses curr's remaining EEVDF slice (3 ms).
    scheduler.locked(|c| {
        let s1 = slot(State::Ready, &drops).unwrap();
        let e1 = s1.entity;
        c.slots[1] = Some(SlotEntry::Local(s1));
        c.local_rq.enqueue(1, e1, true);
    });
    assert_eq!(
        scheduler.preemption_deadline_with_solo(1_000, 100_000_000),
        Some(1_000 + u64::from(entity::DEFAULT_SLICE_NS))
    );
}

#[test]
fn irq_without_need_resched_does_not_preempt() {
    let now = Rc::new(Cell::new(0));
    let rearms = Rc::new(Cell::new(0));
    let scheduler = make_test_scheduler_with(
        TestHost { depth: Rc::new(Cell::new(0)), now: now.clone(), rearms: rearms.clone() },
        2,
    );
    let drops = Rc::new(Cell::new(0));
    scheduler.locked(|c| {
        let s0 = slot(State::Ready, &drops).unwrap();
        let e0 = s0.entity;
        c.slots[0] = Some(SlotEntry::Local(s0));
        c.local_rq.enqueue(0, e0, true);
        let (idx, ent) = c.local_rq.pick_next(0).unwrap();
        assert_eq!(idx, 0);
        let l0 = c.slots[0].as_mut().unwrap().as_local_mut().unwrap();
        l0.entity = ent;
        l0.state = State::Running;
        c.current = Some(Current::Pinned(0));
    });
    scheduler.task_active.set(true);
    // Spurious IRQ mid-slice (1 ms elapsed, solo): must NOT preempt, only re-arm.
    now.set(1_000_000);
    assert!(!scheduler.prepare_preemption());
    assert_eq!(rearms.get(), 1);
    // Even after 10 ms while solo, no peer exists: must NOT preempt.
    now.set(10_000_000);
    assert!(!scheduler.prepare_preemption());
    assert_eq!(rearms.get(), 2);
    // Add a peer with a later deadline (same nice 0, fresh vslice); at +1 ms still inside curr's slice.
    scheduler.locked(|c| {
        let s1 = slot(State::Ready, &drops).unwrap();
        let e1 = s1.entity;
        c.slots[1] = Some(SlotEntry::Local(s1));
        c.local_rq.enqueue(1, e1, true);
    });
    now.set(11_000_000);
    assert!(!scheduler.prepare_preemption());
    assert_eq!(rearms.get(), 3);
    // Once curr runs past its 3 ms deadline with a peer queued, prepare_preemption admits!
    now.set(15_000_000);
    assert!(scheduler.prepare_preemption());
    assert!(!scheduler.finish_preemption());
    scheduler.task_active.set(false);
    scheduler.locked(|c| { c.current = None; });
}

#[test]
fn wake_preempts_only_with_earlier_eligible_deadline() {
    let scheduler = make_test_scheduler(3);
    let drops = Rc::new(Cell::new(0));
    let tok_batch = WaitToken::new().unwrap();
    let tok_short = WaitToken::new().unwrap();
    scheduler.locked(|c| {
        // Task 0 running with standard 3 ms slice (vruntime=0, deadline=3_000_000).
        let s0 = slot(State::Ready, &drops).unwrap();
        let e0 = s0.entity;
        c.slots[0] = Some(SlotEntry::Local(s0));
        c.local_rq.enqueue(0, e0, true);
        let (idx, ent) = c.local_rq.pick_next(0).unwrap();
        assert_eq!(idx, 0);
        let l0 = c.slots[0].as_mut().unwrap().as_local_mut().unwrap();
        l0.entity = ent;
        l0.state = State::Running;
        c.current = Some(Current::Pinned(0));

        // Task 1 waiting: batch task (nice +10 => huge vslice, later deadline).
        let mut s1 = slot(State::Waiting(tok_batch.0, None), &drops).unwrap();
        s1.entity.set_class(entity::SchedClass::Fair, 10);
        c.slots[1] = Some(SlotEntry::Local(s1));

        // Task 2 waiting: high-priority / short-slice interactive task (nice -5, 0.75 ms slice).
        let mut s2 = slot(State::Waiting(tok_short.0, None), &drops).unwrap();
        s2.entity.set_class(entity::SchedClass::Fair, -5);
        s2.entity.slice_ns = entity::BOOST_SLICE_NS;
        c.slots[2] = Some(SlotEntry::Local(s2));
    });
    scheduler.task_active.set(true);
    // Waking low-priority batch task must NOT trigger immediate preemption.
    assert_eq!(scheduler.wake(&tok_batch, false), 1);
    assert!(!scheduler.prepare_preemption(), "later-deadline wake must not preempt curr");
    // Waking short-slice high-priority task DOES have earlier eligible deadline => preempts!
    assert_eq!(scheduler.wake(&tok_short, false), 1);
    assert!(scheduler.prepare_preemption(), "earlier eligible deadline wake must preempt curr");
    assert!(!scheduler.finish_preemption());
    scheduler.task_active.set(false);
    scheduler.locked(|c| { c.current = None; });
}

#[test]
fn set_thread_priority_updates_class_and_triggers_preemption() {
    let scheduler = make_test_scheduler(2);
    let drops = Rc::new(Cell::new(0));
    let peer_id = scheduler.locked(|c| {
        let s0 = slot(State::Ready, &drops).unwrap();
        let e0 = s0.entity;
        c.slots[0] = Some(SlotEntry::Local(s0));
        c.local_rq.enqueue(0, e0, true);
        let (_, ent) = c.local_rq.pick_next(0).unwrap();
        let l0 = c.slots[0].as_mut().unwrap().as_local_mut().unwrap();
        l0.entity = ent;
        l0.state = State::Running;
        c.current = Some(Current::Pinned(0));

        let s1 = slot(State::Ready, &drops).unwrap();
        let id = s1.id;
        let e1 = s1.entity;
        c.slots[1] = Some(SlotEntry::Local(s1));
        c.local_rq.enqueue(1, e1, true);
        id
    });
    scheduler.task_active.set(true);
    assert!(!scheduler.prepare_preemption());
    // Promoting peer to Critical class must request immediate preemption.
    assert!(scheduler.set_thread_priority(peer_id, entity::SchedClass::Critical, 0));
    assert!(scheduler.prepare_preemption());
    assert!(!scheduler.finish_preemption());
    scheduler.task_active.set(false);
    scheduler.locked(|c| { c.current = None; });
}
