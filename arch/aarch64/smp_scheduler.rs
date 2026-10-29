//! Real fixed-CPU schedulers and cross-CPU condition ring; ADR0115.
use alloc::{boxed::Box, sync::Arc};
use core::{arch::asm, fmt::Write, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use aluminos_scheduler::{context, Exit, Host, RunResult, Scheduler, SendTask, SpawnTarget, TaskTransfer, Thread, WaitResult, WaitToken, wait::{Notify, WaitDomain}};
use crate::{frame_owner::Frames, thread_runtime::{PageStack, ProbeTls}};
use super::{irq_local, time::CounterReader};
const ITERATIONS: u64 = if cfg!(feature="test-smp-personality") {4096} else {1_000_000};
#[cfg(feature="test-smp-personality")]
static HOMES:spin::Mutex<Option<Arc<aluminos_scheduler::home::Homes<CpuHost>>>>=spin::Mutex::new(None);
static START: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static FINISHED: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
static SHARED: spin::Mutex<Option<Arc<Shared>>> = spin::Mutex::new(None);
static TARGETS: spin::Mutex<[Option<SpawnTarget>; 4]> = spin::Mutex::new([None; 4]);
static INBOX: spin::Mutex<[Option<TaskTransfer<'static>>; 4]> = spin::Mutex::new([const { None }; 4]);
static TARGET_READY: AtomicU64 = AtomicU64::new(0);
static TIMER_IRQ: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static SGI_IRQ: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static READY: AtomicU64 = AtomicU64::new(0);
static RECEIVED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static IDLE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static IDLE_SGI: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static TIMED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static SIGNALS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static MAX: AtomicU64 = AtomicU64::new(0);
static SUM: AtomicU64 = AtomicU64::new(0);
static HIST: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
struct Wake;
impl Notify for Wake { fn notify(&self, cpu: usize) { SIGNALS[cpu].fetch_add(1, Ordering::Release); super::smp::notify_cpu(cpu); } }
struct Shared { domain: Arc<WaitDomain>, tokens: [WaitToken; 4], sequence: AtomicU64, stamp: AtomicU64, complete: AtomicBool }
#[derive(Clone, Copy)]
struct CpuHost { cpu: usize, clock: CounterReader }
fn actual_cpu() -> usize { irq_local::current().and_then(|c| c.index()).expect("scheduler CPU admission") }
// SAFETY: each instance belongs only to its creating CPU. IRQ handlers never
// enter scheduler/heap; tokens authenticate the same CPU's actual LIFO masks.
unsafe impl Host for CpuHost {
    type Mask = irq_local::Token;
    fn disable(&self) -> Self::Mask {
        assert_eq!(actual_cpu(), self.cpu);
        irq_local::current().unwrap().disable().unwrap()
    }
    fn restore(&self, token: Self::Mask) {
        assert_eq!(actual_cpu(), self.cpu);
        // SAFETY: caller has ended scheduler/domain borrows before handing back
        // its locally issued top token; context switches never migrate CPUs.
        unsafe { irq_local::current().unwrap().restore(token).unwrap(); }
    }
    fn now_ns(&self) -> u64 { assert_eq!(actual_cpu(), self.cpu); self.clock.now_ns().unwrap() }
}
struct Mask<'a>(&'a CpuHost, Option<irq_local::Token>);
impl Drop for Mask<'_> { fn drop(&mut self) { self.0.restore(self.1.take().unwrap()); } }
impl CpuHost { fn mask(&self) -> Mask<'_> { Mask(self, Some(self.disable())) } }
pub(crate) fn initialize() -> Result<(), &'static str> {
    let tokens = [WaitToken::new().map_err(|_|"token")?, WaitToken::new().map_err(|_|"token")?, WaitToken::new().map_err(|_|"token")?, WaitToken::new().map_err(|_|"token")?];
    let shared = Arc::new(Shared { domain: WaitDomain::new(4, 4, Arc::new(Wake)).map_err(|_|"wait domain")?, tokens,
        sequence: AtomicU64::new(0), stamp: AtomicU64::new(0), complete: AtomicBool::new(false) });
    #[cfg(feature="test-smp-personality")]
    {
        // SAFETY: the fixture admits fixed CPUs; its bounded assembly handlers
        // cannot call Rust. No migration or scheduler access from exceptions.
        let homes=unsafe{aluminos_scheduler::home::Homes::new(shared.domain.clone(),4,||irq_local::current().and_then(|c|c.index()).ok())}.map_err(|_|"home registry")?;
        *HOMES.lock()=Some(Arc::new(homes));
    }
    *SHARED.lock() = Some(shared);
    START.store(true, Ordering::Release);
    Ok(())
}
fn abort(shared: &Shared) {
    FAILED.store(true, Ordering::Release);
    for token in &shared.tokens { shared.domain.wake(token, true); }
}
fn check_tls(cpu: usize, expected: usize, thread: &dyn Thread, id: aluminos_scheduler::ThreadId) -> bool {
    if actual_cpu() != cpu || thread.id() != id { return false; }
    #[cfg(feature="test-smp-personality")]
    {
        let homes=HOMES.lock().clone().unwrap();
        if homes.current().is_err() || homes.current().unwrap().current_id()!=id {return false;}
    }
    // SAFETY: current task exclusively retains an actual ProbeTls page; only
    // its initialized first word is read, and IRQs never use component TLS.
    unsafe { let tp = context::thread_pointer(); tp != 0 && (tp as *const usize).read_volatile() == expected }
}
fn body(thread: &dyn Thread, shared: Arc<Shared>, host: CpuHost, id: aluminos_scheduler::ThreadId, tag: usize) -> Exit {
    if !check_tls(host.cpu, tag, thread, id) { abort(&shared); return Exit(1); }
    if thread.wait(&shared.tokens[host.cpu], Some(host.now_ns() + 1_000_000), &mut || true) != WaitResult::TimedOut {
        abort(&shared); return Exit(2);
    }
    TIMED[host.cpu].fetch_add(1, Ordering::Release);
    READY.fetch_or(1 << host.cpu, Ordering::Release);
    while READY.load(Ordering::Acquire) != 15 {
        if FAILED.load(Ordering::Acquire) { return Exit(3); }
        thread.yield_now();
    }
    loop {
        while shared.sequence.load(Ordering::Acquire) % 4 != host.cpu as u64
            && !shared.complete.load(Ordering::Acquire) && !FAILED.load(Ordering::Acquire) {
            let result = thread.wait(&shared.tokens[host.cpu], None, &mut || shared.sequence.load(Ordering::Acquire) % 4 != host.cpu as u64
                && !shared.complete.load(Ordering::Acquire) && !FAILED.load(Ordering::Acquire));
            if result == WaitResult::TimedOut { abort(&shared); return Exit(4); }
        }
        if FAILED.load(Ordering::Acquire) { return Exit(5); }
        if shared.complete.load(Ordering::Acquire) { break; }
        let sequence = shared.sequence.load(Ordering::Acquire);
        if !check_tls(host.cpu, tag, thread, id) { abort(&shared); return Exit(6); }
        if sequence != 0 {
            let latency = host.now_ns().checked_sub(shared.stamp.load(Ordering::Acquire)).expect("ordered clock");
            MIN.fetch_min(latency, Ordering::Relaxed); MAX.fetch_max(latency, Ordering::Relaxed); SUM.fetch_add(latency, Ordering::Relaxed);
            let bucket = (63 - latency.max(1).leading_zeros() as usize).min(31);
            HIST[bucket].fetch_add(1, Ordering::Relaxed);
            RECEIVED[host.cpu].fetch_add(1, Ordering::Release);
        }
        if sequence == ITERATIONS {
            shared.complete.store(true, Ordering::Release);
            for token in &shared.tokens { thread.wake(token, true); }
            break;
        }
        shared.stamp.store(host.now_ns(), Ordering::Relaxed);
        shared.sequence.store(sequence + 1, Ordering::Release);
        thread.wake(&shared.tokens[(host.cpu + 1) % 4], true);
    }
    Exit(0)
}
fn idle(host: &CpuHost, domain: &WaitDomain, observed: u64, deadline: Option<u64>) {
    let mask = host.mask();
    if domain.epoch(host.cpu) != observed { return; }
    let now = host.now_ns();
    let deadline = deadline.unwrap_or(now + 10_000_000);
    if deadline <= now { return; }
    let target = aluminos_platform::ns_to_ticks(deadline, host.clock.frequency()).unwrap();
    let before = super::smp::irq_counts(host.cpu);
    IDLE[host.cpu].fetch_add(1, Ordering::Release);
    // SAFETY: terminal focused takeover gave this CPU exclusive timer ownership.
    // IRQs are locally masked across epoch-check/program/WFI; pending SGI or
    // authenticated physical timer wakes WFI before the token restores DAIF.
    unsafe { asm!("msr cntp_ctl_el0,xzr", "isb", "msr cntp_cval_el0,{target}", "msr cntp_ctl_el0,{one}", "isb", "dsb sy", "wfi", target=in(reg) target, one=in(reg) 1u64, options(nostack)); }
    drop(mask);
    let after = super::smp::irq_counts(host.cpu);
    if after.1 > before.1 { IDLE_SGI[host.cpu].fetch_add(1, Ordering::Release); }
}
fn exercise(cpu: usize, frames: &'static Frames) -> Result<(), &'static str> {
    let shared = SHARED.lock().clone().ok_or("shared scheduler absent")?;
    let host = CpuHost { cpu, clock: CounterReader::for_current().map_err(|_|"scheduler clock")? };
    let start = host.now_ns();
    let irq_before = super::smp::irq_counts(cpu);
    // SAFETY: actual CPU owns this pinned instance, no IRQ entry/unwind, and all
    // task/stack/TLS owners are joined off-stack before masked destruction.
    let scheduler = unsafe { Scheduler::new_on_cpu(host, 1, shared.domain.clone(), cpu) }.map_err(|_|"scheduler construct")?;
    #[cfg(feature="test-smp-personality")]
    let scheduler = {
        // SAFETY: retain the pinned scheduler permanently like production;
        // tasks still join off-stack. No context moves or scheduler destruction.
        let scheduler=Box::leak(unsafe{core::pin::Pin::into_inner_unchecked(scheduler)});
        let homes=HOMES.lock().clone().ok_or("home registry absent")?;
        homes.install(scheduler).map_err(|_|"home installation")?;
        if homes.install(scheduler)!=Err(aluminos_scheduler::Error::Busy) || homes.target(4).is_ok(){return Err("home rejection");}
        let current=homes.current().map_err(|_|"home lookup")?;
        if !core::ptr::eq(current,scheduler){return Err("foreign scheduler selected");}
        current
    };
    TARGETS.lock()[cpu] = Some(scheduler.target());
    TARGET_READY.fetch_or(1 << cpu, Ordering::Release);
    if cpu == 0 {
        while TARGET_READY.load(Ordering::Acquire) != 15 { core::hint::spin_loop(); }
        for home in 0..4 {
            #[cfg(not(feature="test-smp-personality"))]
            let target = TARGETS.lock()[home].ok_or("spawn target absent")?;
            #[cfg(feature="test-smp-personality")]
            let target = HOMES.lock().as_ref().ok_or("home registry absent")?.target(home).map_err(|_|"remote spawn target")?;
            if target.cpu() != Some(home) { return Err("spawn target affinity"); }
            let prepared = target.prepare_thread().map_err(|_|"scheduler identity")?;
            let id = prepared.id(); let tag = 0xa110_0000 + home;
            let _mask = host.mask();
            let stack = PageStack::allocate(frames, 64).map_err(|_|"scheduler stack")?;
            let tls = ProbeTls::allocate(frames, tag).map_err(|_|"scheduler TLS")?;
            let shared = shared.clone();
            let home_host = CpuHost { cpu: home, clock: host.clock };
            let task = SendTask::new(move |thread| body(thread, shared, home_host, id, tag));
            let package = TaskTransfer::new(prepared, Box::new(stack), Box::new(tls), task);
            #[cfg(not(feature="test-smp-personality"))]
            {
                let mut inbox = INBOX.lock();
                if inbox[home].is_some() { return Err("spawn inbox occupied"); }
                inbox[home] = Some(package);
            }
            #[cfg(feature="test-smp-personality")]
            {
                let homes=HOMES.lock().clone().ok_or("home queue absent")?;
                homes.submit(home,package).map_err(|_|"home submission")?;
            }
        }
    }
    let package = loop {
        #[cfg(not(feature="test-smp-personality"))]
        if let Some(package) = INBOX.lock()[cpu].take() { break package; }
        #[cfg(feature="test-smp-personality")]
        {
            let homes=HOMES.lock().clone().ok_or("home queue absent")?;
            if let Some(package)=homes.take().map_err(|_|"home receive")?{break package;}
        }
        if FAILED.load(Ordering::Acquire) { return Err("spawn producer failed"); }
        core::hint::spin_loop();
    };
    let mut handle = { let _mask = host.mask(); scheduler.spawn_transfer(package).map_err(|_|"scheduler spawn")? };
    loop {
        let observed = shared.domain.epoch(cpu);
        let result = scheduler.run(32).map_err(|_|"scheduler dispatch")?;
        if let Some(exit) = scheduler.try_join(&mut handle).map_err(|_|"scheduler join")? {
            if exit != Exit(0) { return Err("scheduler task failed"); }
            break;
        }
        if host.now_ns().saturating_sub(start) > 150_000_000_000 { abort(&shared); }
        if let RunResult::Idle { next_deadline } = result { idle(&host, &shared.domain, observed, next_deadline); }
    }
    // SAFETY: dispatcher TP was zeroed during this CPU's authenticated bring-up;
    // all task contexts have returned and their TLS has been destroyed by join.
    if unsafe { context::thread_pointer() } != 0 { return Err("dispatcher TLS not restored"); }
    #[cfg(not(feature="test-smp-personality"))]
    { let _mask = host.mask(); drop(scheduler); }
    let irq_after = super::smp::irq_counts(cpu);
    TIMER_IRQ[cpu].store(irq_after.0 - irq_before.0, Ordering::Release);
    SGI_IRQ[cpu].store(irq_after.1 - irq_before.1, Ordering::Release);
    Ok(())
}
pub(crate) fn run(cpu: usize, frames: &'static Frames) {
    while !START.load(Ordering::Acquire) { core::hint::spin_loop(); }
    if exercise(cpu, frames).is_err() { FAILED.store(true, Ordering::Release); }
    FINISHED[cpu].store(true, Ordering::Release);
}
pub(crate) fn finished() -> bool { FINISHED.iter().all(|c| c.load(Ordering::Acquire)) }
pub(crate) fn finish(out: &mut impl Write) -> Result<(), &'static str> {
    if FAILED.load(Ordering::Acquire) || !finished() { return Err("scheduler execution failed"); }
    let count: u64 = RECEIVED.iter().map(|n| n.load(Ordering::Acquire)).sum();
    let samples: u64 = HIST.iter().map(|n| n.load(Ordering::Acquire)).sum();
    if count != ITERATIONS || samples != count || (0..4).any(|cpu| RECEIVED[cpu].load(Ordering::Acquire) != ITERATIONS / 4 || TIMED[cpu].load(Ordering::Acquire) != 1
        || IDLE[cpu].load(Ordering::Acquire) == 0 || SIGNALS[cpu].load(Ordering::Acquire) == 0
        || TIMER_IRQ[cpu].load(Ordering::Acquire) == 0 || SGI_IRQ[cpu].load(Ordering::Acquire) == 0) { return Err("scheduler wake/deadline evidence"); }
    if IDLE_SGI.iter().map(|n| n.load(Ordering::Acquire)).sum::<u64>() == 0 { return Err("no observed SGI idle wake"); }
    for cpu in 0..4 { writeln!(out,"AluminOS: SMP-SCHEDULER CPU id={cpu} receipts={} timer={} wfi={} wfi-sgi={} notifications={} timer-irqs={} sgi-irqs={}",RECEIVED[cpu].load(Ordering::Acquire),TIMED[cpu].load(Ordering::Acquire),IDLE[cpu].load(Ordering::Acquire),IDLE_SGI[cpu].load(Ordering::Acquire),SIGNALS[cpu].load(Ordering::Acquire),TIMER_IRQ[cpu].load(Ordering::Acquire),SGI_IRQ[cpu].load(Ordering::Acquire)).map_err(|_|"console")?; }
    writeln!(out,"AluminOS: SMP-WAKE LATENCY count={count} min-ns={} max-ns={} sum-ns={}",MIN.load(Ordering::Relaxed),MAX.load(Ordering::Relaxed),SUM.load(Ordering::Relaxed)).map_err(|_|"console")?;
    for (bucket, n) in HIST.iter().enumerate() { if n.load(Ordering::Relaxed) != 0 { writeln!(out,"AluminOS: SMP-WAKE HIST log2-ns={bucket} count={}",n.load(Ordering::Relaxed)).map_err(|_|"console")?; } }
    writeln!(out,"AluminOS: SMP-WAKE PASS iterations={ITERATIONS} lost=0 idle=sgi deadline=timer").map_err(|_|"console")?;
    #[cfg(feature="test-smp-personality")]
    {
        let homes=HOMES.lock().clone().ok_or("home queue absent")?;
        if (0..4).any(|cpu|homes.pending(cpu)!=Ok(0)){return Err("pending home owners");}
        writeln!(out,"AluminOS: SMP-HANDOFF PASS tasks=4 remote=3 queue=bounded epoch=published notify=sgi owners=joined").map_err(|_|"console")?;
    }
    if INBOX.lock().iter().any(Option::is_some) { return Err("unconsumed Send transfer"); }
    writeln!(out,"AluminOS: SMP-TRANSFER PASS tasks=4 remote=3 creator=cpu0 owners=send home=fixed").map_err(|_|"console")?;
    let shared = SHARED.lock().take().ok_or("shared scheduler retirement")?;
    if Arc::strong_count(&shared) != 1 { return Err("scheduler retained capture"); }
    drop(shared);
    Ok(())
}
