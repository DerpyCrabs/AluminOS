//! Focused production Host dispatch qualification, before foreign entry.
use alloc::{boxed::Box, sync::Arc};
use aluminos_acpi::host::{Host as AcpiHost, InterruptState};
use aluminos_scheduler::{context, home::Homes, wait::{Notify, WaitDomain}, Exit,
    Scheduler, SendTask, TaskTransfer, Thread, ThreadId, Tls, WaitToken};
use core::{fmt::Write, sync::atomic::{AtomicBool, AtomicU64, Ordering}};
use crate::{acpi_host::BootstrapHost, frame_owner::Frames,
    thread_runtime::{ClockIrq, PageStack, ProbeTls}};

type NativeHomes = Homes<ClockIrq<'static>>;
struct Shared {
    homes: NativeHomes,
    domain: Arc<WaitDomain>,
    tokens: [WaitToken; 4],
    sequence: AtomicU64,
}
static SHARED: spin::Mutex<Option<Arc<Shared>>> = spin::Mutex::new(None);
static READY: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);
static JOINED: AtomicU64 = AtomicU64::new(0);
static RECEIPTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
struct Wake;
impl Notify for Wake {
    fn notify(&self, cpu: usize) { crate::arch::smp::notify_cpu(cpu); }
}
struct Mask(&'static BootstrapHost, Option<InterruptState>);
impl Drop for Mask {
    fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); }
}
fn mask(host: &'static BootstrapHost) -> Mask { Mask(host, Some(host.disable_interrupts())) }

pub(crate) fn initialize() -> Result<(), &'static str> {
    crate::smp_request_probe::initialize()?;
    let domain = WaitDomain::new(4, 4, Arc::new(Wake)).map_err(|_| "Host wait domain")?;
    // SAFETY: architecture admission authenticates fixed foreground CPUs. The
    // bounded assembly IRQ handlers never call Rust or this registry.
    let homes = unsafe { Homes::new(domain.clone(), 1, crate::arch::runtime::current_cpu_index) }
        .map_err(|_| "Host homes")?;
    let tokens = [WaitToken::new(), WaitToken::new(), WaitToken::new(), WaitToken::new()];
    let [a,b,c,d] = tokens;
    let tokens = [a.map_err(|_| "token")?,b.map_err(|_| "token")?,c.map_err(|_| "token")?,d.map_err(|_| "token")?];
    *SHARED.lock() = Some(Arc::new(Shared { homes, domain, tokens, sequence: AtomicU64::new(0) }));
    Ok(())
}
fn abort(shared: &Shared) {
    FAILED.store(true, Ordering::Release);
    for token in &shared.tokens { shared.domain.wake(token, true); }
}
fn pointer() -> usize {
    // SAFETY: reads the current admitted CPU's TP without dereferencing it.
    unsafe { context::thread_pointer() }
}
fn body(thread: &dyn Thread, shared: Arc<Shared>, cpu: usize, id: ThreadId, tp: usize) -> Exit {
    loop {
        while shared.sequence.load(Ordering::Acquire) < 1024
            && shared.sequence.load(Ordering::Acquire) % 4 != cpu as u64
            && !FAILED.load(Ordering::Acquire) {
            thread.wait(&shared.tokens[cpu], None, &mut || {
                let n = shared.sequence.load(Ordering::Acquire);
                n < 1024 && n % 4 != cpu as u64 && !FAILED.load(Ordering::Acquire)
            });
        }
        if FAILED.load(Ordering::Acquire) { return Exit(1); }
        let n = shared.sequence.load(Ordering::Acquire);
        if n == 1024 { break; }
        if crate::arch::runtime::current_cpu_index() != Some(cpu) || pointer() != tp
            || thread.id() != id || shared.homes.current().map(|s| s.current_id()) != Ok(id) {
            abort(&shared); return Exit(2);
        }
        RECEIPTS[cpu].fetch_add(1, Ordering::Release);
        shared.sequence.store(n + 1, Ordering::Release);
        if n + 1 == 1024 {
            for token in &shared.tokens { thread.wake(token, true); }
        } else { thread.wake(&shared.tokens[(cpu + 1) % 4], true); }
    }
    crate::smp_operation_probe::exercise(cpu, thread, shared.homes.current().expect("operation home"));
    if !crate::smp_request_probe::exercise(cpu, thread, shared.homes.current().expect("request home")) {
        abort(&shared); return Exit(1);
    }
    Exit(if cpu == 2 { 42 } else { 0 })
}
fn exercise(cpu: usize, host: &'static BootstrapHost, frames: &'static Frames,
    shared: &Arc<Shared>) -> Result<(), &'static str> {
    let started = host.now_ns();
    let dispatcher_tp = pointer();
    // SAFETY: actual native Host, fixed current CPU, counter-only IRQs; no
    // unwind boundary. All task owners are joined off-stack below.
    let scheduler = unsafe { Scheduler::new_on_cpu(ClockIrq::new(host), 1, shared.domain.clone(), cpu) }
        .map_err(|_| "Host scheduler")?;
    // SAFETY: retain the pinned allocation permanently; never move its Core.
    let scheduler = Box::leak(unsafe { core::pin::Pin::into_inner_unchecked(scheduler) });
    shared.homes.install(scheduler).map_err(|_| "Host home install")?;
    READY.fetch_or(1 << cpu, Ordering::Release);
    while READY.load(Ordering::Acquire) != 15 {
        if FAILED.load(Ordering::Acquire) || host.now_ns().saturating_sub(started) > 5_000_000_000 {
            return Err("Host home admission timeout");
        }
        core::hint::spin_loop();
    }
    if cpu == 0 {
        for home in 0..4 {
            let _mask = mask(host);
            let target = shared.homes.target(home).map_err(|_| "Host target")?;
            let prepared = target.prepare_thread().map_err(|_| "Host task identity")?;
            let id = prepared.id();
            let stack = PageStack::allocate(frames, 64).map_err(|_| "Host task stack")?;
            let tls = ProbeTls::allocate(frames, home).map_err(|_| "Host task TLS")?;
            let tp = tls.thread_pointer();
            let owner = shared.clone();
            let task = SendTask::new(move |thread| body(thread, owner, home, id, tp));
            shared.homes.submit(home, TaskTransfer::new(prepared, Box::new(stack), Box::new(tls), task))
                .map_err(|_| "Host task submit")?;
        }
    }
    let package = loop {
        if let Some(package) = shared.homes.take().map_err(|_| "Host task receive")? { break package; }
        if FAILED.load(Ordering::Acquire) || host.now_ns().saturating_sub(started) > 5_000_000_000 {
            return Err("Host task receive timeout");
        }
        core::hint::spin_loop();
    };
    let mut handle = {
        let _mask = mask(host);
        scheduler.spawn_transfer(package).map_err(|_| "Host task spawn")?
    };
    loop {
        scheduler.run(32).map_err(|_| "Host scheduler dispatch")?;
        if let Some(exit) = scheduler.try_join(&mut handle).map_err(|_| "Host task join")? {
            if exit != Exit(if cpu == 2 { 42 } else { 0 }) { return Err("Host task failed"); }
            break;
        }
        if host.now_ns().saturating_sub(started) > 5_000_000_000 { abort(shared); }
        if cpu == 0 { host.dispatch().map_err(|_| "Host device dispatch")?; }
    }
    if pointer() != dispatcher_tp || shared.homes.pending(cpu) != Ok(0) {
        return Err("Host dispatcher restoration");
    }
    JOINED.fetch_or(1 << cpu, Ordering::Release);
    Ok(())
}
pub(crate) fn run(cpu: usize, host: &'static BootstrapHost, frames: &'static Frames) {
    let shared = SHARED.lock().clone().expect("initialized native homes");
    if let Err(cause) = exercise(cpu, host, frames, &shared) {
        crate::application_runtime::log_line(format_args!("AluminOS: SMP-HOST scheduler cpu={cpu} error={cause}"));
        abort(&shared);
    }
}
pub(crate) fn finish(out: &mut impl Write) -> Result<(), &'static str> {
    if !crate::smp_request_probe::passed() || !crate::smp_operation_probe::passed() || FAILED.load(Ordering::Acquire) || JOINED.load(Ordering::Acquire) != 15
        || RECEIPTS.iter().any(|n| n.load(Ordering::Acquire) != 256) {
        crate::application_runtime::log_line(format_args!("AluminOS: SMP-HOST scheduler requests={} operation={} failed={} joined={:#x} receipts={:?}",
            crate::smp_request_probe::passed(), crate::smp_operation_probe::passed(), FAILED.load(Ordering::Acquire),
            JOINED.load(Ordering::Acquire), RECEIPTS.each_ref().map(|n| n.load(Ordering::Acquire))));
        return Err("Host scheduler evidence");
    }
    writeln!(out, "AluminOS: SMP-REQUESTS PASS accepted=4 terminals=4 data=1 body-identity=retained capacity=input+output panic-drops=2 cancel=peer completion=peer stale=rejected retirement=worker+delivery").map_err(|_| "console")?;
    writeln!(out, "AluminOS: SMP-OPERATION PASS home=2 caught=1 drops=1 success=2 unwind-peers=0,1,3 terminal=42 joined=4").map_err(|_| "console")?;
    writeln!(out, "AluminOS: SMP-HOST-SCHEDULER PASS cpus=4 receipts=1024 home=authenticated tls=restored joined=4")
        .map_err(|_| "console")
}
