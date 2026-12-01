//! Fixed-home schedulers, production Homes/WaitDomain and HLT/IPI wake gate.
//! Mirrors the ARM adapter; no migration, Rust ISR entry or foreign callbacks.
use super::{irq_local, time::CounterReader};
use crate::{
    frame_owner::Frames,
    thread_runtime::{PageStack, ProbeTls},
};
use alloc::{boxed::Box, sync::Arc};
use aluminos_scheduler::{
    Exit, Host, RunResult, Scheduler, SendTask, TaskTransfer, Thread, WaitResult, WaitToken,
    context,
    home::Homes,
    wait::{Notify, WaitDomain},
};
use core::{
    arch::asm,
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
const ITERATIONS: u64 = 1_000_000;
static START: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static FINISHED: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
static SHARED: spin::Mutex<Option<Arc<Shared>>> = spin::Mutex::new(None);
static HOMES: spin::Mutex<Option<Arc<Homes<CpuHost>>>> = spin::Mutex::new(None);
static TARGET_READY: AtomicU64 = AtomicU64::new(0);
static READY: AtomicU64 = AtomicU64::new(0);
static RECEIVED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static IDLE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static IDLE_IPI: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static TIMED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static SIGNALS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static TIMER_IRQ: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static IPI_IRQ: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static FRAME_BASELINE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static MASK_TOKENS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static MASK_PROVEN: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
struct Wake;
impl Notify for Wake {
    fn notify(&self, cpu: usize) {
        SIGNALS[cpu].fetch_add(1, Ordering::Release);
        super::smp::notify_cpu(cpu);
    }
}
struct Shared {
    domain: Arc<WaitDomain>,
    tokens: [WaitToken; 4],
    sequence: AtomicU64,
    complete: AtomicBool,
}
#[derive(Clone, Copy)]
struct CpuHost {
    cpu: usize,
    clock: CounterReader,
}
fn actual_cpu() -> usize {
    irq_local::current()
        .and_then(|c| c.index())
        .expect("scheduler CPU admission")
}
struct HostToken {
    id: usize,
    _local: core::marker::PhantomData<*mut ()>,
}
// SAFETY: permanent fixed CPU, authentic local LIFO token, coherent stable clock.
// Assembly IRQ/NMI entry never calls this adapter or scheduler Rust.
unsafe impl Host for CpuHost {
    type Mask = HostToken;
    fn disable(&self) -> Self::Mask {
        assert_eq!(actual_cpu(), self.cpu);
        HostToken {
            id: super::runtime::disable_host_interrupts().expect("local Host IRQ mask"),
            _local: core::marker::PhantomData,
        }
    }
    fn restore(&self, token: Self::Mask) {
        assert_eq!(actual_cpu(), self.cpu);
        // SAFETY: scheduler ended all mask-dependent borrows before restoration.
        unsafe {
            super::runtime::restore_host_interrupts(token.id).expect("local Host IRQ restoration");
        }
    }
    fn now_ns(&self) -> u64 {
        assert_eq!(actual_cpu(), self.cpu);
        self.clock.now_ns().unwrap()
    }
}
struct Mask<'a>(&'a CpuHost, Option<HostToken>);
impl Drop for Mask<'_> {
    fn drop(&mut self) {
        self.0.restore(self.1.take().unwrap());
    }
}
impl CpuHost {
    fn mask(&self) -> Mask<'_> {
        Mask(self, Some(self.disable()))
    }
}
pub(crate) fn initialize(frames: &'static Frames) -> Result<(), &'static str> {
    if crate::arch::runtime::cpu_count() != 4 {
        return Err("shared topology count");
    }
    let (a, b, c) = frames.availability();
    for (slot, value) in FRAME_BASELINE.iter().zip([a as u64, b, c]) {
        slot.store(value, Ordering::Release);
    }
    let tokens = [
        WaitToken::new().map_err(|_| "token")?,
        WaitToken::new().map_err(|_| "token")?,
        WaitToken::new().map_err(|_| "token")?,
        WaitToken::new().map_err(|_| "token")?,
    ];
    let shared = Arc::new(Shared {
        domain: WaitDomain::new(4, 4, Arc::new(Wake)).map_err(|_| "wait domain")?,
        tokens,
        sequence: AtomicU64::new(0),
        complete: AtomicBool::new(false),
    });
    // SAFETY: fixed admitted GS homes; no handler can enter scheduler services;
    // schedulers are permanently pinned and all task owners join on their home.
    let homes = unsafe { Homes::new(shared.domain.clone(), 4, super::smp::current_cpu_index) }
        .map_err(|_| "home registry")?;
    *HOMES.lock() = Some(Arc::new(homes));
    *SHARED.lock() = Some(shared);
    START.store(true, Ordering::Release);
    Ok(())
}
fn abort(shared: &Shared) {
    FAILED.store(true, Ordering::Release);
    for token in &shared.tokens {
        shared.domain.wake(token, true);
    }
}
fn check_tls(
    cpu: usize,
    tag: usize,
    thread: &dyn Thread,
    id: aluminos_scheduler::ThreadId,
) -> bool {
    if actual_cpu() != cpu || thread.id() != id {
        return false;
    }
    let homes = HOMES.lock().clone().unwrap();
    if homes.current().is_err() || homes.current().unwrap().current_id() != id {
        return false;
    }
    // SAFETY: actual task retains its exclusive ProbeTls page until join; IRQs
    // use GS only. No mlibc code may interpret this native probe as a TCB.
    unsafe {
        let tp = context::thread_pointer();
        tp != 0 && (tp as *const usize).read_volatile() == tag
    }
}
fn body(
    thread: &dyn Thread,
    shared: Arc<Shared>,
    host: CpuHost,
    id: aluminos_scheduler::ThreadId,
    tag: usize,
) -> Exit {
    if !check_tls(host.cpu, tag, thread, id) {
        abort(&shared);
        return Exit(1);
    }
    if thread.wait(
        &shared.tokens[host.cpu],
        Some(host.now_ns() + 1_000_000),
        &mut || true,
    ) != WaitResult::TimedOut
    {
        abort(&shared);
        return Exit(2);
    }
    TIMED[host.cpu].fetch_add(1, Ordering::Release);
    READY.fetch_or(1 << host.cpu, Ordering::Release);
    while READY.load(Ordering::Acquire) != 15 {
        if FAILED.load(Ordering::Acquire) {
            return Exit(3);
        }
        thread.yield_now();
    }
    loop {
        let waiting = || {
            shared.sequence.load(Ordering::Acquire) % 4 != host.cpu as u64
                && !shared.complete.load(Ordering::Acquire)
                && !FAILED.load(Ordering::Acquire)
        };
        while waiting() {
            if thread.wait(&shared.tokens[host.cpu], None, &mut || waiting())
                == WaitResult::TimedOut
            {
                abort(&shared);
                return Exit(4);
            }
        }
        if FAILED.load(Ordering::Acquire) {
            return Exit(5);
        }
        if shared.complete.load(Ordering::Acquire) {
            break;
        }
        let sequence = shared.sequence.load(Ordering::Acquire);
        if !check_tls(host.cpu, tag, thread, id) {
            abort(&shared);
            return Exit(6);
        }
        if sequence != 0 {
            RECEIVED[host.cpu].fetch_add(1, Ordering::Release);
        }
        if sequence == ITERATIONS {
            shared.complete.store(true, Ordering::Release);
            for token in &shared.tokens {
                thread.wake(token, true);
            }
            break;
        }
        // Release publication and WaitDomain's lock/epoch protocol are required
        // on x86 too. Neither IF masking nor TSO supplies peer exclusion.
        shared.sequence.store(sequence + 1, Ordering::Release);
        thread.wake(&shared.tokens[(host.cpu + 1) % 4], true);
    }
    Exit(0)
}
fn idle(host: &CpuHost, domain: &WaitDomain, observed: u64, deadline: Option<u64>) {
    let mask = host.mask();
    if domain.epoch(host.cpu) != observed {
        return;
    }
    let now = host.now_ns();
    let deadline = deadline.unwrap_or(now + 10_000_000);
    if deadline <= now {
        return;
    }
    let target = aluminos_platform::ns_to_ticks(deadline, host.clock.frequency()).unwrap();
    let before = super::smp::irq_counts(host.cpu);
    IDLE[host.cpu].fetch_add(1, Ordering::Release);
    super::smp::arm_local_deadline(target);
    // SAFETY: actual local token masks the epoch recheck and timer program.
    // STI's one-instruction shadow makes pending IPI/deadline wake HLT, even
    // when notification occurs between the final epoch load and STI. CLI then
    // reestablishes the token mask before any protected state is inspected.
    unsafe {
        asm!("sti", "hlt", "cli", options(nostack));
    }
    drop(mask);
    let after = super::smp::irq_counts(host.cpu);
    if after.1 > before.1 {
        IDLE_IPI[host.cpu].fetch_add(1, Ordering::Release);
    }
}
fn if_enabled() -> bool {
    let flags: u64;
    // SAFETY: read actual local IF; this observation changes no mask or token.
    unsafe {
        asm!("pushfq","pop {}",out(reg)flags,options(preserves_flags));
    }
    flags & (1 << 9) != 0
}
fn qualify_masks(host: &CpuHost) -> Result<(), &'static str> {
    use crate::irq_tokens::Error as TokenError;
    let local = irq_local::current().map_err(|_| "mask CPU")?;
    if !if_enabled() || local.depth() != Ok(0) {
        return Err("initial scheduler mask");
    }
    let first = local.disable().map_err(|_| "outer mask")?.into_raw();
    let second = local.disable().map_err(|_| "inner mask")?.into_raw();
    MASK_TOKENS[host.cpu].store(first as u64, Ordering::Release);
    let start = host.now_ns();
    while MASK_TOKENS.iter().any(|t| t.load(Ordering::Acquire) == 0) {
        if host.now_ns() - start > 10_000_000_000 {
            return Err("mask probe rendezvous");
        }
        core::hint::spin_loop();
    }
    let peer = MASK_TOKENS[(host.cpu + 1) % 4].load(Ordering::Acquire) as usize;
    // SAFETY: these are actual issued fixture tokens. The deliberate foreign,
    // stale and out-of-order attempts must reject without changing mask/stack;
    // valid pops follow only after all protected accesses end. No task exists.
    unsafe {
        if local.restore_raw(peer) != Err(irq_local::Error::Token(TokenError::WrongCpu))
            || local.restore_raw(first) != Err(irq_local::Error::Token(TokenError::Order))
            || local.depth() != Ok(2)
            || if_enabled()
        {
            return Err("foreign/order mask accepted");
        }
        local.restore_raw(second).map_err(|_| "inner restore")?;
        if local.restore_raw(second) != Err(irq_local::Error::Token(TokenError::Order))
            || local.depth() != Ok(1)
            || if_enabled()
        {
            return Err("stale token accepted");
        }
        local.restore_raw(first).map_err(|_| "outer restore")?;
    }
    if local.depth() != Ok(0) || !if_enabled() {
        return Err("actual IF restoration");
    }
    MASK_PROVEN[host.cpu].store(true, Ordering::Release);
    Ok(())
}
fn exercise(cpu: usize, frames: &'static Frames) -> Result<(), &'static str> {
    let shared = SHARED.lock().clone().ok_or("shared scheduler")?;
    let homes = HOMES.lock().clone().ok_or("homes")?;
    let host = CpuHost {
        cpu,
        clock: CounterReader::for_current().map_err(|_| "scheduler clock")?,
    };
    qualify_masks(&host)?;
    let start = host.now_ns();
    let irq_before = super::smp::irq_counts(cpu);
    // SAFETY: authentic home CPU, IRQ Rust entry excluded, no migration/unwind
    // through switch. Pin remains permanent; joined task stacks retire off-stack.
    let scheduler = unsafe { Scheduler::new_on_cpu(host, 1, shared.domain.clone(), cpu) }
        .map_err(|_| "scheduler construct")?;
    // SAFETY: Box::leak retains the existing allocation and its address forever.
    let scheduler = Box::leak(unsafe { core::pin::Pin::into_inner_unchecked(scheduler) });
    homes.install(scheduler).map_err(|_| "home installation")?;
    if homes.install(scheduler) != Err(aluminos_scheduler::Error::Busy)
        || homes.target(4).is_ok()
        || !core::ptr::eq(homes.current().map_err(|_| "current home")?, scheduler)
    {
        return Err("home rejection");
    }
    TARGET_READY.fetch_or(1 << cpu, Ordering::Release);
    if cpu == 0 {
        while TARGET_READY.load(Ordering::Acquire) != 15 {
            if host.now_ns() - start > 10_000_000_000 {
                return Err("home rendezvous");
            }
            core::hint::spin_loop();
        }
        for home in 0..4 {
            let target = homes.target(home).map_err(|_| "remote target")?;
            if target.cpu() != Some(home) {
                return Err("target affinity");
            }
            let prepared = target.prepare_thread().map_err(|_| "thread identity")?;
            let id = prepared.id();
            let tag = 0xa110_0000 + home;
            let _mask = host.mask();
            let stack = PageStack::allocate(frames, 64).map_err(|_| "task stack")?;
            let tls = ProbeTls::allocate(frames, tag).map_err(|_| "task TLS")?;
            let shared = shared.clone();
            let home_host = CpuHost {
                cpu: home,
                clock: host.clock,
            };
            let task = SendTask::new(move |thread| body(thread, shared, home_host, id, tag));
            homes
                .submit(
                    home,
                    TaskTransfer::new(prepared, Box::new(stack), Box::new(tls), task),
                )
                .map_err(|_| "home submission")?;
        }
    }
    let package = loop {
        if let Some(package) = homes.take().map_err(|_| "home receive")? {
            break package;
        }
        if FAILED.load(Ordering::Acquire) || host.now_ns() - start > 10_000_000_000 {
            return Err("producer failure");
        }
        core::hint::spin_loop();
    };
    let mut handle = {
        let _mask = host.mask();
        scheduler.spawn_transfer(package).map_err(|_| "spawn")?
    };
    loop {
        let observed = shared.domain.epoch(cpu);
        let result = scheduler.run(32).map_err(|_| "dispatch")?;
        if let Some(exit) = scheduler.try_join(&mut handle).map_err(|_| "join")? {
            if exit != Exit(0) {
                return Err("task failed");
            }
            break;
        }
        if host.now_ns().saturating_sub(start) > 600_000_000_000 {
            abort(&shared);
        }
        if let RunResult::Idle { next_deadline } = result {
            idle(&host, &shared.domain, observed, next_deadline);
        }
    }
    // SAFETY: dispatcher started with FS=0; all task TLS owners joined off-stack.
    if unsafe { context::thread_pointer() } != 0 {
        return Err("dispatcher FS restoration");
    }
    if super::runtime::host_mask_depth() != 0 || irq_local::current().unwrap().depth() != Ok(0) {
        return Err("leaked local token");
    }
    let irq_after = super::smp::irq_counts(cpu);
    TIMER_IRQ[cpu].store(irq_after.0 - irq_before.0, Ordering::Release);
    IPI_IRQ[cpu].store(irq_after.1 - irq_before.1, Ordering::Release);
    Ok(())
}
pub(crate) fn started() -> bool {
    START.load(Ordering::Acquire)
}
pub(crate) fn cpu_finished(cpu: usize) -> bool {
    FINISHED[cpu].load(Ordering::Acquire)
}
pub(crate) fn finished() -> bool {
    FINISHED.iter().all(|f| f.load(Ordering::Acquire))
}
pub(crate) fn run(cpu: usize, frames: &'static Frames) {
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpPersonality {
        crate::smp_record_probe::run(cpu, super::smp::counter_ticks, super::smp::counter_frequency().expect("admitted CPU clock"));
    }
    if let Err(_error) = exercise(cpu, frames) {
        FAILED.store(true, Ordering::Release);
        if let Some(shared) = SHARED.lock().clone() {
            abort(&shared);
        }
    }
    FINISHED[cpu].store(true, Ordering::Release);
}
pub(crate) fn finish(frames: &'static Frames, out: &mut impl Write) -> Result<(), &'static str> {
    if crate::browser_diagnostics::selected() == crate::browser_diagnostics::Diagnostic::SmpPersonality {
        crate::smp_record_probe::report(out, super::smp::counter_frequency().ok_or("CPU clock")?)?;
    }
    let (a, b, c) = frames.availability();
    if [a as u64, b, c] != FRAME_BASELINE.each_ref().map(|v| v.load(Ordering::Acquire)) {
        return Err("task stack/TLS backing not restored");
    }
    if MASK_PROVEN.iter().any(|v| !v.load(Ordering::Acquire)) {
        return Err("per-CPU IRQ token proof missing");
    }
    for cpu in 0..4 {
        writeln!(out,"AluminOS: X86-MASK CPU id={cpu} wrong-cpu=rejected stale=rejected order=rejected if=restored depth=0").map_err(|_|"console")?;
    }
    if FAILED.load(Ordering::Acquire) || !finished() {
        return Err("scheduler execution failed");
    }
    if (0..4).any(|cpu| {
        RECEIVED[cpu].load(Ordering::Acquire) != ITERATIONS / 4
            || TIMED[cpu].load(Ordering::Acquire) != 1
            || IDLE[cpu].load(Ordering::Acquire) == 0
            || SIGNALS[cpu].load(Ordering::Acquire) == 0
            || TIMER_IRQ[cpu].load(Ordering::Acquire) == 0
            || IPI_IRQ[cpu].load(Ordering::Acquire) == 0
    }) {
        return Err("scheduler wake/deadline counts");
    }
    if IDLE_IPI
        .iter()
        .map(|n| n.load(Ordering::Acquire))
        .sum::<u64>()
        == 0
    {
        return Err("no HLT/IPI wake");
    }
    for cpu in 0..4 {
        writeln!(out,"AluminOS: X86-SCHED CPU id={cpu} receipts={} timed={} hlt={} hlt-ipi={} notifications={} timer-irqs={} ipi-irqs={}",RECEIVED[cpu].load(Ordering::Acquire),TIMED[cpu].load(Ordering::Acquire),IDLE[cpu].load(Ordering::Acquire),IDLE_IPI[cpu].load(Ordering::Acquire),SIGNALS[cpu].load(Ordering::Acquire),TIMER_IRQ[cpu].load(Ordering::Acquire),IPI_IRQ[cpu].load(Ordering::Acquire)).map_err(|_|"console")?;
    }
    let homes = HOMES.lock().clone().ok_or("homes retirement")?;
    if (0..4).any(|cpu| homes.pending(cpu) != Ok(0)) {
        return Err("pending home owners");
    }
    let shared = SHARED.lock().take().ok_or("shared retirement")?;
    if Arc::strong_count(&shared) != 1 {
        return Err("retained task capture");
    }
    drop(shared);
    writeln!(out,"AluminOS: X86-SCHED PASS cpus=4 homes=shared affinity=fixed tls=isolated joins=complete transfers=4 remote=3 backing=restored").map_err(|_|"console")?;
    writeln!(
        out,
        "AluminOS: X86-WAKE PASS iterations={ITERATIONS} lost=0 idle=hlt-ipi deadline=tsc-deadline"
    )
    .map_err(|_| "console")?;
    Ok(())
}
