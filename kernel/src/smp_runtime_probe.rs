//! Generic native runtime qualification; no browser/personality dependencies.
#![forbid(unsafe_code)]
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{fmt::Write, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_scheduler::{Exit, JoinHandle, RunResult, Scheduler, SendTask, TaskTransfer, WaitToken};
use crate::{acpi_host::BootstrapHost, arch, board, frame_owner::Frames,
    smp_runtime::{self, HomeService, Hooks}, thread_runtime::{ClockIrq, PageStack, ProbeTls}};
const ROUNDS: u64 = 128;
struct Shared {
    tokens: Vec<WaitToken>, sequence: AtomicU64,
    receipts: Vec<AtomicU64>, joined: Vec<AtomicU64>, dropped: Vec<AtomicU64>,
    busy_peer: Vec<AtomicU64>,
    submitted: AtomicBool,
}
static SHARED: spin::Mutex<Option<Arc<Shared>>> = spin::Mutex::new(None);
fn shared() -> Arc<Shared> { SHARED.lock().as_ref().expect("runtime probe initialized").clone() }
struct Mask(&'static BootstrapHost, Option<InterruptState>);
impl Drop for Mask {fn drop(&mut self) {self.0.restore_interrupts(self.1.take().unwrap());}}
fn mask(host: &'static BootstrapHost) -> Mask {Mask(host, Some(host.disable_interrupts()))}
fn log(_: core::fmt::Arguments<'_>) {} // Primary owns the test console, including error reporting.
pub(crate) fn initialize(cpus: usize) -> Hooks {
    assert!((1..=64).contains(&cpus));
    let counters = || (0..cpus).map(|_|AtomicU64::new(0)).collect();
    *SHARED.lock() = Some(Arc::new(Shared {
        tokens: (0..cpus*2).map(|_|WaitToken::new().expect("probe token")).collect(),
        sequence: AtomicU64::new(0), receipts: counters(), joined: counters(), dropped: counters(), busy_peer:counters(), submitted:AtomicBool::new(false),
    }));
    Hooks { service, log }
}
struct Service { scheduler: &'static Scheduler<'static, ClockIrq<'static>>, handles: Vec<JoinHandle> }
fn service(scheduler: &'static Scheduler<'static, ClockIrq<'static>>, _: &'static Frames) -> Box<dyn HomeService> {
    Box::new(Service { scheduler, handles: Vec::with_capacity(2) })
}
impl HomeService for Service {
    fn before_run(&mut self) {
        assert!(smp_runtime::dispatcher_stack().is_some(), "owned dispatcher stack admission");
        arch::smp_retirement::progress();
        while let Some(package) = smp_runtime::homes().take().expect("home queue") {
            self.handles.push(self.scheduler.spawn_transfer(package).expect("home task admission"));
        }
    }
    fn after_run(&mut self) {
        assert!(smp_runtime::dispatcher_stack().is_some(), "dispatcher stack/TLS restoration");
        let cpu = self.scheduler.target().cpu().unwrap();
        let s = shared();
        let mut i=0;
        while i < self.handles.len() {
            match self.scheduler.try_join(&mut self.handles[i]).expect("home join") {
                Some(Exit(0)) => { let _ = self.handles.swap_remove(i); s.joined[cpu].fetch_add(1, Ordering::Release); smp_runtime::notify_home(0); }
                Some(_) => panic!("runtime probe task failed"),
                None => i+=1,
            }
        }
    }
}
struct Witness { shared: Arc<Shared>, home: usize }
impl Drop for Witness { fn drop(&mut self) { assert_eq!(arch::runtime::current_cpu_index(),Some(self.home)); self.shared.dropped[self.home].fetch_add(1, Ordering::Release); } }
fn memory_turn(host: &'static BootstrapHost, frames: &'static Frames, value: u8) {
    let _mask = mask(host);
    let mut pages = frames.allocate(2,1).expect("probe frames");
    pages.as_bytes_mut()[0]=value;
    let mut mapping=host.map_owned(pages,arch::memory::owned::Layout::Guarded).expect("probe map");
    host.protect_owned(&mut mapping,arch::memory::owned::Access::ReadOnly).expect("probe RO");
    host.protect_owned(&mut mapping,arch::memory::owned::Access::ReadWrite).expect("probe RW");
    let pages=host.unmap_owned(mapping).expect("probe unmap");
    assert_eq!(pages.as_bytes()[0],value);
    drop(pages);
}
pub(crate) fn run(running: arch::smp::Running, host: &'static BootstrapHost, frames: &'static Frames,
    mut console: board::Console, psci: aluminos_acpi::Psci) -> ! {
    smp_runtime::enter_primary(move || {
        let s=shared(); let cpus=smp_runtime::homes().cpu_count(); let tasks=cpus*2;
        let scheduler=smp_runtime::homes().current().expect("primary scheduler");
        let mut primary=service(scheduler,frames);
        let before=frames.availability();
        for index in 0..tasks {
            let home=index%cpus;
            let target=smp_runtime::homes().target(home).expect("home target");
            let prepared=target.prepare_thread().expect("task identity");
            let identity=prepared.id();
            let owner=s.clone();
            let witness=Witness { shared:s.clone(), home };
            let task=SendTask::new(move |thread| {
                let _witness=witness;
                let local=smp_runtime::homes().current().expect("task home");
                while !owner.submitted.load(Ordering::Acquire) {thread.yield_now();}
                if index<cpus {
                    // The later task on this very CPU must run while this one
                    // does no wait, yield or blocking operation. A second CPU
                    // cannot satisfy this gate on its behalf.
                    let clock=arch::time::CounterReader::for_current().expect("probe counter");
                    let deadline=clock.now_ticks().unwrap().checked_add(clock.frequency()*2).unwrap();
                    owner.busy_peer[home].store(1,Ordering::Release);
                    assert_eq!(arch::preemption::probe(&owner.busy_peer[home],deadline),0,
                        "same-CPU preemption/register preservation");
                } else {
                    while owner.busy_peer[home].load(Ordering::Acquire)==0 {thread.yield_now();}
                    arch::preemption::clobber_probe_registers();
                    owner.busy_peer[home].store(2,Ordering::Release);
                }
                for round in 0..ROUNDS {
                    assert_eq!(arch::runtime::current_cpu_index(),Some(home));
                    assert_eq!(local.current_id(),identity);
                    memory_turn(host,frames,(index as u8)^(round as u8));
                    let turn=round*tasks as u64+index as u64;
                    thread.wait(&owner.tokens[index],None,&mut || owner.sequence.load(Ordering::Acquire)!=turn);
                    assert_eq!(owner.sequence.load(Ordering::Acquire),turn);
                    owner.receipts[home].fetch_add(1,Ordering::Release);
                    owner.sequence.store(turn+1,Ordering::Release);
                    local.wake(&owner.tokens[(index+1)%tasks],true);
                }
                Exit(0)
            });
            let _mask=mask(host);
            let stack=PageStack::allocate(frames,256).expect("task stack");
            let tls=ProbeTls::allocate(frames,index).expect("task TLS");
            let package=TaskTransfer::new(prepared,Box::new(stack),Box::new(tls),task);
            if smp_runtime::homes().submit(home,package).is_err() {panic!("transfer admission");}
        }
        let started=host.now_ns();
        s.submitted.store(true,Ordering::Release);
        while s.joined.iter().any(|n|n.load(Ordering::Acquire)!=2) {
            let observed=smp_runtime::epoch();
            primary.before_run();
            let result=scheduler.run(1).expect("primary task run");
            primary.after_run();
            host.dispatch().expect("primary device runtime");
            if host.now_ns().saturating_sub(started)>board::SMP_RUNTIME_TEST_BUDGET_NS {panic!("runtime probe timeout");}
            if let RunResult::Idle{next_deadline}=result {
                smp_runtime::primary_idle(observed,Some(next_deadline.unwrap_or(started+board::SMP_RUNTIME_TEST_BUDGET_NS)),None);
            }
        }
        // Phase 2: Ready-only migration + idle work-stealing stress on real hardware.
        writeln!(console, "AluminOS: SMP-MIGRATION BEGIN cpus={cpus} enabled={}", smp_runtime::homes().migration_enabled()).ok();
        console.drain().ok();
        if cpus > 1 && smp_runtime::homes().migration_enabled() {
            const MIG_ROUNDS: usize = 64;
            let mig_tasks = cpus * 2;
            let all_mask = u64::MAX >> (64 - cpus);
            let mig_tokens: Arc<Vec<WaitToken>> = Arc::new((0..mig_tasks).map(|_| WaitToken::new().expect("mig token")).collect());
            let mig_turn = Arc::new(AtomicU64::new(0));
            let mig_seen_cpus = Arc::new(AtomicU64::new(0));
            let mig_done = Arc::new(AtomicU64::new(0));
            let mut mig_handles = Vec::with_capacity(mig_tasks);
            let target0 = scheduler.target();
            for index in 0..mig_tasks {
                let prepared = target0.prepare_thread().expect("mig identity");
                let expected_id = prepared.id();
                let tokens = mig_tokens.clone();
                let turn_ctr = mig_turn.clone();
                let seen_cpus = mig_seen_cpus.clone();
                let done_ctr = mig_done.clone();
                let task = SendTask::new(move |thread| {
                    let expected_canary: u64 = 0xDEAD_BEEF_CAFE_0000u64 ^ (index as u64);
                    let canary = expected_canary;
                    let expected_fp: f64 = (index as f64) * 1.375 + 0.125;
                    let mut fp_acc: f64 = expected_fp;
                    let clock = smp_runtime::homes().current().expect("mig clock home")
                        .current_cpu_clock().expect("mig task clock");
                    let mut prev_cpu_ns = clock.read(|| host.now_ns());
                    // Yield once first so idle peer CPUs can steal before token rounds.
                    thread.yield_now();
                    for round in 0..MIG_ROUNDS {
                        assert_eq!(thread.id(), expected_id, "ThreadId changed across migration");
                        assert_eq!(canary, expected_canary, "stack canary corrupted across migration");
                        assert_eq!(fp_acc, expected_fp, "FP state corrupted across migration");
                        let cur_cpu = arch::runtime::current_cpu_index().expect("mig cpu");
                        seen_cpus.fetch_or(1u64 << cur_cpu, Ordering::Relaxed);
                        let now_cpu_ns = clock.read(|| host.now_ns());
                        assert!(now_cpu_ns >= prev_cpu_ns, "TaskCpuClock regressed across migration");
                        prev_cpu_ns = now_cpu_ns;
                        let my_turn = (round * mig_tasks + index) as u64;
                        thread.wait(&tokens[index], None, &mut || turn_ctr.load(Ordering::Acquire) != my_turn);
                        assert_eq!(turn_ctr.load(Ordering::Acquire), my_turn);
                        // Mix FP value and restore to verify live FP register survival.
                        fp_acc = (fp_acc + 2.0) - 2.0;
                        turn_ctr.store(my_turn + 1, Ordering::Release);
                        thread.wake(&tokens[(index + 1) % mig_tasks], true);
                        // Wake a peer CPU so idle thieves regularly pull Ready tasks.
                        smp_runtime::notify_home((cur_cpu + 1) % cpus);
                    }
                    assert_eq!(thread.id(), expected_id);
                    done_ctr.fetch_add(1, Ordering::Release);
                    Exit(index + 100)
                });
                let _mask = mask(host);
                let stack = PageStack::allocate(frames, 256).expect("mig stack");
                let tls = ProbeTls::allocate(frames, index).expect("mig tls");
                let pkg = TaskTransfer::new(prepared, Box::new(stack), Box::new(tls), task);
                mig_handles.push((index, scheduler.spawn_migratable(pkg, all_mask, 0).expect("mig spawn")));
            }
            for cpu in 1..cpus {
                smp_runtime::notify_home(cpu);
            }
            let mig_started = host.now_ns();
            while !mig_handles.is_empty() {
                let observed = smp_runtime::epoch();
                let result = scheduler.run(1).expect("primary mig run");
                let mut i = 0;
                while i < mig_handles.len() {
                    let expected_exit = mig_handles[i].0 + 100;
                    match scheduler.try_join(&mut mig_handles[i].1).expect("mig join") {
                        Some(Exit(code)) => {
                            assert_eq!(code, expected_exit, "unexpected mig exit code");
                            let _ = mig_handles.swap_remove(i);
                        }
                        None => i += 1,
                    }
                }
                host.dispatch().expect("primary mig dispatch");
                if host.now_ns().saturating_sub(mig_started) > board::SMP_RUNTIME_TEST_BUDGET_NS {
                    panic!("migration probe timeout remaining={}", mig_handles.len());
                }
                if let RunResult::Idle { next_deadline } = result {
                    if !mig_handles.is_empty() && !scheduler.try_steal_idle() {
                        smp_runtime::primary_idle(
                            observed,
                            Some(next_deadline.unwrap_or(mig_started + board::SMP_RUNTIME_TEST_BUDGET_NS)),
                            None,
                        );
                    }
                }
            }
            assert_eq!(mig_done.load(Ordering::Acquire), mig_tasks as u64);
            let stats = smp_runtime::homes().migration_stats();
            let seen_mask = mig_seen_cpus.load(Ordering::Acquire);
            assert!(stats.steals > 0, "expected steals > 0, got {:?}", stats);
            assert!(stats.migrations > 0, "expected migrations > 0, got {:?}", stats);
            assert!(seen_mask.count_ones() >= 2, "expected tasks to run on >= 2 CPUs, mask={seen_mask:#x}");
            writeln!(
                console,
                "AluminOS: SMP-MIGRATION PASS cpus={cpus} tasks={mig_tasks} seen_mask={seen_mask:#x} migrations={} steals={} kicks={} coalesced={} joins=complete",
                stats.migrations, stats.steals, stats.kicks, stats.kicks_coalesced
            ).expect("console");
        }
        if let Err(error)=arch::smp_retirement::exercise(host,frames,&mut console) {
            writeln!(console,"AluminOS: SMP-RETIRE FAIL {error}").ok();
            writeln!(console,"AluminOS: TEST FAIL").ok();
            console.drain().ok();board::exit(false,psci);
        }
        smp_runtime::stop_joined();
        running.finish(&mut console).expect("all CPU stop");
        assert_eq!(frames.availability(),before);
        assert_eq!(s.sequence.load(Ordering::Acquire),ROUNDS*tasks as u64);
        for cpu in 0..cpus {
            assert_eq!(s.receipts[cpu].load(Ordering::Acquire),ROUNDS*2);
            assert_eq!(s.dropped[cpu].load(Ordering::Acquire),2);
            writeln!(console,"AluminOS: SMP-RUNTIME PREEMPT id={cpu} no-yield=true integer=true fp=true").expect("console");
            writeln!(console,"AluminOS: SMP-RUNTIME CPU id={cpu} tasks=2 rounds=256 joins=2 maps=256 protects=512 unmaps=256").expect("console");
        }
        writeln!(console,"AluminOS: SMP-RUNTIME PASS cpus={cpus} tasks={tasks} transfers={tasks} turns={} fixed=true waits=complete stacks=owned backing=restored",ROUNDS*tasks as u64).expect("console");
        writeln!(console,"AluminOS: TEST PASS").expect("console");
        console.drain().ok();board::exit(true,psci)
    })
}
