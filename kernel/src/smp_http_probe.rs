//! Focused real Manager exchange through the production native worker adapter.
#![forbid(unsafe_code)]
use alloc::{format, sync::Arc, vec, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use aluminos_acpi::host::Host;
use aluminos_http::{client::{Limits, Request, Route}, worker::{Supervisor, Work, Destination, Key, Data, Output, Terminal, Delivery}};
use aluminos_scheduler::{Scheduler, Thread};
use crate::{acpi_host::BootstrapHost, boot_https, net_device::FixedNet, thread_runtime::ClockIrq};
struct Owner { key: Key, phase: u8, cancelled: bool, headers: usize, body: Vec<u8>, held: Option<Delivery> }
struct Shared {
    supervisor: Arc<crate::local_lock::LocalLock<Supervisor>>, owner: spin::Mutex<Owner>, cancel_work: spin::Mutex<Option<Work>>, panic_work: spin::Mutex<Option<Work>>,
    cancel_ready: AtomicBool, cancel_verified: AtomicBool, panic_requested: AtomicBool,
    expected: Vec<u8>, blocked: AtomicBool, live_blocked: AtomicBool, complete: AtomicBool,
}
static ARMED: AtomicBool = AtomicBool::new(false);
static DESTROYED: AtomicBool = AtomicBool::new(false);
static UNWIND_PEERS: AtomicBool = AtomicBool::new(false);
pub(crate) fn owner_destroyed(host: &'static BootstrapHost) {
    if !ARMED.load(Ordering::Acquire) || !crate::native_operation::unwinding()
        || crate::arch::runtime::current_cpu_index() != Some(crate::smp_network_probe::HOME)
        || crate::arch::runtime::host_mask_depth() != 0 { return; }
    let before = crate::smp_network_probe::progress();
    let start = host.now_ns();
    loop {
        let now = crate::smp_network_probe::progress();
        if now.iter().zip(before).all(|(a, b)| *a > b) {
            UNWIND_PEERS.store(true, Ordering::Release); break;
        }
        if host.now_ns().saturating_sub(start) > 5_000_000_000 { break; }
        core::hint::spin_loop();
    }
    DESTROYED.store(true, Ordering::Release);
}
static SHARED: spin::Mutex<Option<Arc<Shared>>> = spin::Mutex::new(None);
fn shared() -> Arc<Shared> { SHARED.lock().as_ref().expect("HTTP probe initialized").clone() }
pub(crate) fn initialize(boot: &boot_https::Config) -> Result<(), &'static str> {
    let mut supervisor = Supervisor::new(1, 1, 65536).map_err(|_| "HTTP supervisor")?;
    let make_work = |path: &[u8]| Work {
        destination: Destination::Resolved(Route { server_name: "aluminos.test".into(),
            authority: b"aluminos.test".to_vec(), endpoint: crate::board::network::endpoint() }),
        request: Request { method: b"GET".to_vec(), path: path.to_vec(), headers: Vec::new(), body: Vec::new() },
        roots: vec![boot.root_der().to_vec()], limits: Limits { timeout_ms: 60_000, max_polls: 10_000_000, max_body: 65536 },
    };
    let key = supervisor.submit(make_work(b"/aluminos")).map_err(|_| "HTTP admission")?;
    *SHARED.lock() = Some(Arc::new(Shared { supervisor: Arc::new(crate::local_lock::LocalLock::new(supervisor)),
        owner: spin::Mutex::new(Owner { key, phase: 0, cancelled: false, headers: 0, body: Vec::new(), held: None }),
        cancel_work: spin::Mutex::new(Some(make_work(b"/smp-cancel"))),
        panic_work: spin::Mutex::new(Some(make_work(b"/smp-panic"))),
        cancel_ready: AtomicBool::new(false), cancel_verified: AtomicBool::new(false), panic_requested: AtomicBool::new(false),
        expected: format!("AluminOS HTTPS nonce={}\n", boot.nonce()).into_bytes(),
        blocked: AtomicBool::new(false), live_blocked: AtomicBool::new(false), complete: AtomicBool::new(false) }));
    Ok(())
}
/// Actual sole consumer is CPU0. The held header lease deliberately fills the
/// one-record output budget until the selected worker proves it retained unpublished data.
pub(crate) fn deliver() -> bool {
    assert_eq!(crate::arch::runtime::current_cpu_index(), Some(0));
    let s = shared();
    if s.complete.load(Ordering::Acquire) { return true; }
    let mut owner = s.owner.lock();
    if owner.held.is_some() {
        if owner.phase == 0 {
            if !s.blocked.load(Ordering::Acquire) { return true; }
            if s.supervisor.with(|state| state.complete_delivery(owner.held.take().unwrap())).is_err() { return false; }
        } else if owner.phase == 1 {
            if !s.live_blocked.load(Ordering::Acquire) { return true; }
            if !s.supervisor.with(|state| state.cancel(owner.key)) { return false; }
            owner.phase = 2;
        } else if owner.phase == 3 {
            if !s.live_blocked.load(Ordering::Acquire) { return true; }
            owner.phase = 4;
            s.panic_requested.store(true, Ordering::Release);
        }
    }
    if owner.phase == 2 && owner.cancelled && s.supervisor.with(|state| state.active()) == 0 {
        s.cancel_ready.store(true, Ordering::Release);
        if !s.cancel_verified.load(Ordering::Acquire) { return true; }
        if s.supervisor.with(|state| state.complete_delivery(owner.held.take().expect("held cancel header"))).is_err() { return false; }
        s.live_blocked.store(false, Ordering::Release);
        let work = s.panic_work.lock().take().expect("panic request");
        let Ok(key) = s.supervisor.with(|state| state.submit(work)) else { return false; };
        owner.key = key; owner.phase = 3; owner.headers = 0;
        return true;
    }
    for _ in 0..8 {
        let delivery = s.supervisor.with(|state| state.take_completion());
        let Some(delivery) = delivery else { break; };
        let c = delivery.completion();
        if c.key != owner.key { return false; }
        match &c.output {
            Output::Data(Data::Headers { status, .. }) if *status == 200 && owner.headers == 0 => {
                owner.headers += 1; owner.held = Some(delivery); return true;
            }
            Output::Data(Data::Body(bytes)) if owner.phase == 0 && owner.headers == 1 => {
                owner.body.extend_from_slice(bytes);
                if owner.body.len() > s.expected.len() { return false; }
            }
            Output::Terminal(Terminal::Complete) if owner.phase == 0 && owner.headers == 1 && owner.body == s.expected
                && s.blocked.load(Ordering::Acquire) => {
                if s.supervisor.with(|state| state.complete_delivery(delivery)).is_err() { return false; }
                if s.supervisor.with(|state| state.active()) != 0 { return false; }
                s.live_blocked.store(false, Ordering::Release);
                let work = s.cancel_work.lock().take().expect("cancel request");
                let Ok(key) = s.supervisor.with(|state| state.submit(work)) else { return false; };
                owner.key = key; owner.phase = 1; owner.headers = 0; owner.body.clear();
                return true;
            }
            Output::Terminal(Terminal::Cancelled) if owner.phase == 2 && owner.held.is_some() => {
                owner.cancelled = true;
            }
            Output::Terminal(Terminal::WorkerFailed) if owner.phase == 4 && owner.held.is_some()
                && DESTROYED.load(Ordering::Acquire) && UNWIND_PEERS.load(Ordering::Acquire) => {
                if s.supervisor.with(|state| state.complete_delivery(delivery)).is_err() { return false; }
                if s.supervisor.with(|state| state.complete_delivery(owner.held.take().unwrap())).is_err() { return false; }
                if s.supervisor.with(|supervisor| !supervisor.closed() || supervisor.active() != 0 || supervisor.has_output()) { return false; }
                s.complete.store(true, Ordering::Release);
                return true;
            }
            _ => return false,
        }
        if s.supervisor.with(|state| state.complete_delivery(delivery)).is_err() { return false; }
    }
    true
}
pub(crate) fn run(thread: &dyn Thread, scheduler: &Scheduler<'_, ClockIrq<'_>>,
    host: &'static BootstrapHost, frames: &'static crate::frame_owner::Frames, net: FixedNet, boot: &boot_https::Config, seed: u64)
    -> Result<(), &'static str> {
    let s = shared();
    let clock = crate::board::network::SystemClock::start(boot.unix_seconds(0).map_err(|_| "HTTP clock")?, host, frames).ok_or("HTTP clock")?;
    let anchor = host.now_ns();
    let (unix_seconds, _) = clock.read(anchor).ok_or("HTTP clock anchor")?;
    let read_time = move |now: u64| unix_seconds.checked_add(now.checked_sub(anchor)? / 1_000_000_000);
    let mut worker = crate::native_http::Worker::new(scheduler, host, net,
        crate::board::network::route(seed), read_time, s.supervisor.clone())
        .map_err(|_| "HTTP worker initialization")?;
    let start = host.now_ns();
    let mut caught = false;
    while !s.complete.load(Ordering::Acquire) {
        if host.now_ns().saturating_sub(start) > 65_000_000_000 { return Err("HTTP delivery timeout"); }
        if caught { thread.yield_now(); continue; }
        if s.cancel_ready.load(Ordering::Acquire) && !s.cancel_verified.load(Ordering::Acquire) {
            if worker.probe_state() != Some((0, 0, 0)) { return Err("cancel retained actual Manager state"); }
            crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-HTTP-CANCEL PASS live=1 pending=true header-held=true terminal=owner manager-retired=true"));
            s.cancel_verified.store(true, Ordering::Release);
        }
        if s.panic_requested.load(Ordering::Acquire) {
            ARMED.store(true, Ordering::Release);
            worker.probe_fail_next();
        }
        let result = match worker.drive(scheduler) {
            Ok(result) => result,
            Err(_) if ARMED.load(Ordering::Acquire) => {
                if !DESTROYED.load(Ordering::Acquire) || !UNWIND_PEERS.load(Ordering::Acquire)
                    || worker.probe_state().is_some() || !FixedNet::probe_drop_denied() {
                    return Err("HTTP failed owner destruction");
                }
                if !s.supervisor.with(|state| state.closed()) { return Err("HTTP failure accounting missing"); }
                caught = true;
                continue;
            }
            Err(_) => return Err("HTTP operation"),
        };
        if result.blocked {
            s.blocked.store(true, Ordering::Release);
            if worker.probe_state().is_some_and(|(_, pending, live)| pending > 0 && live == 1) {
                s.live_blocked.store(true, Ordering::Release);
            }
        }
        if host.now_ns().saturating_sub(start) > 65_000_000_000 { return Err("HTTP delivery timeout"); }
        thread.yield_now();
    }
    if !caught { return Err("HTTP panic not caught"); }
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-HTTP-PANIC PASS live=1 pending=true destroyed-before-terminal=true peers=0,1,2 exit=42"));
    crate::smp_foreign::diagnostic(format_args!("AluminOS: HTTPS verified host=aluminos.test path=/aluminos nonce={}", boot.nonce()));
    crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-HTTP PASS worker=3 owner=0 manager=real output=bounded delayed-delivery=held"));
    drop(worker);
    Ok(())
}
