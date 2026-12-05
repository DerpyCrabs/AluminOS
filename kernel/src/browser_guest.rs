//! Genuine Ladybird activation. All image/component owners remain quarantined forever.
use crate::{acpi_host::BootstrapHost, arch, board, boot_https, frame_owner::Frames,
    personality_backend::{AssignedComponentId, Backend, Hooks, NativeScheduler, PermissionPolicy}};
use alloc::{boxed::Box, vec::Vec};
use crate::{browser_resources, browser_owner::{BrowserOwner, OwnerRuntime}, net_device::NativeNet, personality_threads};
use aluminos_libc_thread_runtime::{NativeServices as ThreadServices, StackInfo};
use aluminos_scheduler::{Thread, ThreadId};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_libc_native_runtime::activation::{Allocator, Config, Principal, Startup, StatPolicy};
use aluminos_native_services::{self as native, Access, Permissions, Timestamp};
use aluminos_scheduler::{context, Exit, RunResult, Stack, Task, Tls};
use core::{ffi::{c_char, c_void}, fmt::Write, ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicI32, AtomicU64, Ordering}};

use crate::application_runtime::{Runtime,RUNTIME,THREADS,services};

static FOREGROUND_OWNER: spin::Once<&'static BrowserOwner> = spin::Once::new();
static FOREGROUND_WAKE_PENDING: AtomicBool = AtomicBool::new(false);

pub(crate) fn wake_foreground() {
    if crate::native_operation::active() {
        FOREGROUND_WAKE_PENDING.store(true, Ordering::Release);
        return;
    }
    if let Some(owner) = FOREGROUND_OWNER.get() {
        owner.wake_foreground();
    }
}

pub(crate) fn flush_foreground_wake() {
    if FOREGROUND_WAKE_PENDING.swap(false, Ordering::AcqRel) {
        if let Some(owner) = FOREGROUND_OWNER.get() {
            owner.wake_foreground();
        }
    }
}

// A watchdog owns a reference until its monitor joins. Thread IDs are never reused.
static SCRIPT_CLOCKS: spin::Mutex<alloc::collections::BTreeMap<u64, alloc::sync::Arc<aluminos_scheduler::TaskCpuClock>>> =
    spin::Mutex::new(alloc::collections::BTreeMap::new());

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_script_clock_acquire() -> u64 {
    let scheduler = current_scheduler();
    let id = scheduler.current_id().get();
    let clock = scheduler.current_cpu_clock().expect("WebContent owner task");
    assert!(SCRIPT_CLOCKS.lock().insert(id, clock).is_none());
    id
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_script_clock_read(id: u64) -> u64 {
    let clock = SCRIPT_CLOCKS.lock().get(&id).cloned().expect("registered script clock");
    clock.read(|| services().expect("browser services").host.now_ns())
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_script_clock_release(id: u64) {
    SCRIPT_CLOCKS.lock().remove(&id).expect("registered script clock");
}

pub(crate) fn audio_thread_identity()->Option<(ThreadId,bool)> {
    if !context_ok() || arch::runtime::current_cpu_index()!=Some(0){return None;}
    let id=current_scheduler().current_id();Some((id,id==initial().id))
}
pub(crate) fn audio_worker() -> Option<ThreadId> {
    if !context_ok() { return None; }
    // current_stack authenticates the calling native thread in the component
    // registry. Exclude the initial engine task even on a single-core system.
    children()?.current_stack().ok()?;
    let id = current_scheduler().current_id();
    (id != initial().id).then_some(id)
}
fn context_ok() -> bool {
    thread_context().is_ok()
}

fn thread_context() -> Result<(), &'static str> {
    if !crate::component_runtime::native_threads_allowed() {
        return Err("component-boundary");
    }
    if TERMINAL.load(Ordering::Acquire) {
        return Err("terminal");
    }
    match arch::runtime::current_cpu_index() {
        None => return Err("unknown-cpu"),
        Some(0) => (),
        Some(_) => return crate::browser_smp::admitted().then_some(()).ok_or("unadmitted-home"),
    }
    if !arch::interrupt::is_foreground_context() {
        return Err("foreground-interrupt");
    }
    services().filter(|s| s.host.foreground_available()).map(|_| ()).ok_or("foreground-host")
}

fn with_console(f:impl FnOnce(&mut board::Console))->bool {
    let written=crate::application_runtime::with_console(f);
    if !written && RESPONSE_CONSOLE_ACTIVE.load(Ordering::Acquire)
        && arch::runtime::current_cpu_index()==Some(0) {
        RESPONSE_CONSOLE_CONTENDED.store(true,Ordering::Release);
    }
    written
}

#[track_caller]
fn fatal() -> ! {
    let location=core::panic::Location::caller();
    crate::boot_journal::record_reason(format_args!("browser-fatal at={location}"));
    with_console(|c| {
        writeln!(c, "AluminOS: browser-fatal at={location}").ok();
        writeln!(c, "AluminOS: BROWSER fatal (acceptance unavailable)").ok();
        writeln!(c, "AluminOS: TEST FAIL").ok();
        c.drain().ok();
    });
    if crate::fault_log::is_installed() {
        if let Some(s) = services() {
            let deadline = s.host.now_ns().saturating_add(1_500_000_000);
            while !crate::fault_log::is_persisted() && s.host.now_ns() < deadline {
                core::hint::spin_loop();
            }
        }
    }
    match services() { Some(s) => board::exit(false, s.psci), None => arch::halt() }
}
#[track_caller]
fn boundary_fatal(name: &str) -> ! {
    crate::boot_journal::record_reason(format_args!("{name}"));
    // No Host/context/scheduler access: this also works after Host poison.
    crate::application_runtime::log_line(format_args!("AluminOS: browser-fatal boundary={name}"));
    fatal()
}
pub(crate) fn native_failure(args: core::fmt::Arguments<'_>) {
    if crate::smp_foreign::diagnostic(args) { return; }
    // Diagnostic only. In particular, do not query Host health or task state.
    native_observation(args);
}
/// A deduplicating observer may advance its cache only after the record was
/// written. Console contention must leave the observation eligible for retry.
pub(crate) fn native_observation(args: core::fmt::Arguments<'_>)->bool {
    crate::application_runtime::diagnostic(args)
}
/// Measurement records must not use the try-only emergency diagnostic path.
/// Timestamp arguments are captured before acquiring the console. The existing
/// foreground exclusion waits for bounded serial writers, never foreign code.
pub(crate) fn latency_record(args: core::fmt::Arguments<'_>) {
    let mut failed=false;
    foreground_console(|c| {failed=writeln!(c,"AluminOS: browser-native {args}").is_err();});
    if failed {fatal();}
}
pub(crate) fn audio_record(args: core::fmt::Arguments<'_>) {
    foreground_console(|c| {writeln!(c,"AluminOS: AUDIO HDA {args}").expect("audio evidence serial");});
}
fn backend_fatal() -> ! { boundary_fatal("native-services") }
fn thread_fatal() -> ! { boundary_fatal("native-threads") }
fn owner_fatal() -> ! { boundary_fatal("browser-owner") }
fn foreground_console(mut f:impl FnMut(&mut board::Console)) {
    if services().is_none() { fatal(); }
    // Foreground output is mandatory, unlike try-only emergency diagnostics.
    // Production console holders perform bounded serial writes: no callbacks,
    // scheduling, or acquisition of Host/personality/IRQ locks. A peer can
    // therefore finish while this CPU waits, even with the caller's libc
    // state lock held. Normal output is never called recursively by a holder.
    while !with_console(&mut f) {
        if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_smp_probe::stdout_contended(); }
        core::hint::spin_loop();
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_derpbird_qualification_requested()->u32 { u32::from(crate::browser_diagnostics::BrowserProfile::DerpBirdEngine.selected()) }
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_speedometer_requested()->u32 { u32::from(crate::browser_diagnostics::BrowserProfile::speedometer()) }
pub(crate) fn mesa_compiler_enter() {
    let (_,bottom,top)=current_scheduler().current_task_stack().unwrap_or_else(||fatal());
    crate::mesa_runtime::install_stack(bottom,top);
}
fn output(bytes: &[u8]) {
    if !context_ok() { fatal(); }
    let mut failed = false;
    foreground_console(|c| {
        for &b in bytes {
            if b == b'\n' && c.put(b'\r').is_err() { failed = true; break; }
            if c.put(b).is_err() { failed = true; break; }
        }
    });
    if failed { fatal(); }
}
pub(crate) fn smp_hold_console(f:impl FnOnce()) {
    let mut f=Some(f);foreground_console(|_|f.take().expect("single console acquisition")());
}
pub(crate) fn native_response_diagnostic(cpp: u64, total: u64, output: &aluminos_http::worker::Output) {
    use aluminos_http::worker::{Output, Data};
    // The stress callbacks verify every ID and byte, and the fixture retains
    // each request. Keep synchronous serial writes out of the measured batch.
    if matches!(output, Output::Data(Data::Body(_)))
        || (cpp >= 100 && crate::browser_diagnostics::BrowserProfile::HttpStress.selected()) {
        return;
    }
    let probe=crate::browser_diagnostics::BrowserProfile::WorkerPanic.selected() && cpp==1 && matches!(output,Output::Data(Data::Headers{..}));
    if probe {
        if !response_console_wait(&RESPONSE_CONSOLE_HELD){fatal();}
        RESPONSE_CONSOLE_ACTIVE.store(true,Ordering::Release);
    }
    let mut written=false;
    // Borrow the retained native output without constructing/copying a foreign
    // Completion. A normal response record is required by the lifecycle gate.
    foreground_console(|c| match output {
        Output::Data(Data::Headers { status, fields }) => { written=writeln!(c, "AluminOS: browser-response id={cpp} headers={status} fields={}", fields.len()).is_ok(); }
        Output::Data(Data::Destination(answer)) => { written = writeln!(c, "AluminOS: browser-response id={cpp} destination-addresses={}", answer.addresses.len()).is_ok(); }
        Output::Data(Data::Body(_)) => unreachable!(),
        Output::Terminal(terminal) => {
            if total != 0 { writeln!(c, "AluminOS: browser-response id={cpp} bytes={total}").ok(); }
            if let aluminos_http::worker::Terminal::Http(error) = terminal {
                writeln!(c, "AluminOS: HTTP request={cpp} error={error:?}").ok();
            }
            written=writeln!(c, "AluminOS: browser-response id={cpp} finish={}", crate::browser_http::terminal_error(terminal)).is_ok(); }
    });
    if probe {
        RESPONSE_CONSOLE_ACTIVE.store(false,Ordering::Release);
        if !response_console_wait(&RESPONSE_CONSOLE_RELEASED){fatal();}
        if !written || !RESPONSE_CONSOLE_CONTENDED.load(Ordering::Acquire) {
            smp_log(format_args!("AluminOS: SMP-RESPONSE-CONSOLE FAIL dropped=header"));fatal();
        }
        smp_log(format_args!("AluminOS: SMP-RESPONSE-CONSOLE PASS owner=0 peer=2 contended=true headers=retained"));
    }
    if !written {fatal();}
}
static RESPONSE_CONSOLE_HELD:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_ACTIVE:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_CONTENDED:AtomicBool=AtomicBool::new(false);
static RESPONSE_CONSOLE_RELEASED:AtomicBool=AtomicBool::new(false);
fn response_console_wait(flag:&AtomicBool)->bool {
    for _ in 0..100_000_000 {
        if flag.load(Ordering::Acquire){return true;}
        core::hint::spin_loop();
    }
    false
}
pub(crate) fn probe_response_console_hold() {
    // Deliberate known-point interleaving after HTTP publication/notification.
    // The holder waits only for an atomic failed console acquisition on CPU0;
    // neither side needs Host/personality locks, callbacks or a scheduler yield.
    let mut attempted=false;
    foreground_console(|_| {
        RESPONSE_CONSOLE_HELD.store(true,Ordering::Release);
        attempted=response_console_wait(&RESPONSE_CONSOLE_CONTENDED);
    });
    RESPONSE_CONSOLE_RELEASED.store(true,Ordering::Release);
    if !attempted {fatal();}
}
fn stage(name: &str) {
    let ns = services().map_or(0, |s| s.host.now_ns());
    foreground_console(|c| { writeln!(c, "AluminOS: browser-startup stage={name} ns={ns}").ok(); });
}
fn entropy(out: &mut [u8]) -> native::Result<()> {
    if !context_ok() { return Err(native::Error::Denied); }
    arch::entropy::fill(out).map_err(|_| native::Error::Io)
}
fn wall() -> native::Result<Timestamp> {
    if !context_ok() { return Err(native::Error::Denied); }
    let s = services().ok_or(native::Error::Denied)?;
    let (seconds,nanos)=s.clock.read_observed(s.host.now_ns(), |record| {
        let mut failed=false;
        foreground_console(|console| {failed=writeln!(console,"{record}").is_err();});
        if failed {boundary_fatal("clock-console-write");}
    }).ok_or(native::Error::TimedOut)?;
    Ok(Timestamp { seconds: i64::try_from(seconds).map_err(|_| native::Error::Overflow)?, nanos })
}
struct Mask(&'static BootstrapHost, Option<InterruptState>);
impl Mask { fn new(host: &'static BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) } }
impl Drop for Mask {
    fn drop(&mut self) { if let Some(token) = self.1.take() { self.0.restore_interrupts(token); } }
}
struct RetainedStack(&'static arch::memory::owned::OwnedMapping);
// SAFETY: one exclusive owned RW/NX view, with absent pages at both ends, leaked
// permanently. No other stack consumer or backing view receives its bounds.
unsafe impl Stack for RetainedStack {
    fn bounds(&self) -> (usize, usize) {
        (self.0.address() as usize, (self.0.address() + self.0.bytes()) as usize)
    }
}
struct RetainedTls(&'static arch::personality_tls::Owner<'static>);
// SAFETY: the genuine TCB owner and all its backing are permanently retained.
unsafe impl Tls for RetainedTls { fn thread_pointer(&self) -> usize { self.0.thread_pointer() } }

unsafe extern "C" {
    static aluminos_libc_tcb_layout_v1: arch::personality_tls::TcbLayoutV1;
    fn aluminos_libc_publish_initial_tls_v1(tcb: *mut c_void, canary: usize) -> i32;
    fn aluminos_desktop_runtime_v1_start(width:u32,height:u32,view:u64)->u32;
    fn aluminos_primary_browser_v1_open(url:*const u8,length:usize)->u32;
    fn aluminos_browser_entry_v1_pump(count: u32) -> u32;
    fn aluminos_browser_v1_response_headers(id: u64, status: u32, headers: *const aluminos_browser_services::Header, length: usize);
    fn aluminos_browser_v1_response_chunk(id: u64, bytes: aluminos_browser_services::Bytes);
    fn aluminos_browser_v1_response_finish(id: u64, error: u32);
    fn aluminos_personality_path_allocate(bytes: usize) -> *mut c_void;
    fn aluminos_personality_path_free(pointer: *mut c_void);
}
#[track_caller]
fn require<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
    match result { Ok(value) => value, Err(error) => {
        let location = core::panic::Location::caller();
        crate::application_runtime::log_line(format_args!("AluminOS: browser-required error={error:?} at={location}"));
        fatal()
    } }
}


// Declared personality sysconf(_SC_CLK_TCK) units, not hardware IRQ frequency.
const CLOCK_TICKS_PER_SECOND:u64 = 100;


static TERMINAL: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicI32 = AtomicI32::new(0);
static INITIAL: AtomicPtr<Initial> = AtomicPtr::new(ptr::null_mut());
static CHILDREN: AtomicPtr<personality_threads::Backend> = AtomicPtr::new(ptr::null_mut());
struct Initial {
    id: ThreadId,
    dispatcher: ThreadId,
    stack: &'static arch::memory::owned::OwnedMapping,
    tls: &'static arch::personality_tls::Owner<'static>,
}
fn initial() -> &'static Initial {
    // Immutable publication precedes any dispatch and remains resident forever.
    unsafe { INITIAL.load(Ordering::Acquire).as_ref() }.unwrap_or_else(|| fatal())
}
fn scheduler_access()->crate::personality_backend::NativeSchedulerAccess {
    crate::browser_smp::homes().into()
}
pub(crate) static FOREGROUND_TASK: aluminos_scheduler::TaskObservation = aluminos_scheduler::TaskObservation::new();
fn current_scheduler()->&'static NativeScheduler {require(scheduler_access().current())}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_browser_v1_web_content_home() -> usize {
    let owner = current_scheduler().target().cpu().unwrap_or(0);
    require(crate::thread_affinity::web_content_home_ranked(
        crate::browser_smp::homes().cpu_count(),
        owner,
        crate::arch::runtime::cpu_performance_rank,
    ).ok_or("WebContent placement"))
}
pub(crate) fn with_win64_launch_home<R>(f: impl FnOnce() -> R) -> R {
    let Some(backend) = children() else {
        return f();
    };
    let preferred = backend.preferred_worker_home();
    let previous = aluminos_libc_thread_runtime::NativeServices::exchange_creation_home(backend, Some(preferred));
    backend.reset_worker_sequence(1);
    let result = f();
    if let Ok(old) = previous {
        let _ = aluminos_libc_thread_runtime::NativeServices::exchange_creation_home(backend, old);
    }
    result
}
static WIN64_MAIN_HOME: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(usize::MAX);
static WIN64_POOL_GEN: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(1);
static WIN64_BURST_GEN: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(1);
static WIN64_ASSIGN_SEQ_GEN: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(1);
static WIN64_ASSIGN_SEQ: [core::sync::atomic::AtomicU64; 64] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 64];
static WIN64_LAST_SPAWN_NS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);
static WIN64_BURST_LOADS: [core::sync::atomic::AtomicU32; 64] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 64];
static WIN64_HOME_LOADS: [core::sync::atomic::AtomicU32; 64] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 64];
static WIN64_RUNNABLE_LOADS: [core::sync::atomic::AtomicU32; 64] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 64];
static WIN64_LOAD_LOCK: spin::Mutex<()> = spin::Mutex::new(());

/// Decrement runnable count when a Win64 thread enters a blocking wait on `home`.
#[inline]
pub(crate) fn win64_enter_wait(home: usize) {
    if let Some(slot) = WIN64_RUNNABLE_LOADS.get(home) {
        let mut cur = slot.load(Ordering::Relaxed);
        while cur > 0 {
            match slot.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => break,
                Err(obs) => cur = obs,
            }
        }
    }
}

/// Increment runnable count when a Win64 thread resumes from a blocking wait on `home`.
#[inline]
pub(crate) fn win64_leave_wait(home: usize) {
    if let Some(slot) = WIN64_RUNNABLE_LOADS.get(home) {
        slot.fetch_add(1, Ordering::AcqRel);
    }
}

pub(crate) struct Win64HomeLease {
    home: usize,
    pool_gen: u64,
    burst_gen: u64,
    counted: bool,
    runnable_counted: bool,
}
impl Win64HomeLease {
    pub(crate) fn home(&self) -> usize {
        self.home
    }
}
impl Drop for Win64HomeLease {
    fn drop(&mut self) {
        if (!self.counted && !self.runnable_counted) || self.home >= WIN64_HOME_LOADS.len() {
            return;
        }
        crate::arch::runtime::with_local_interrupts_masked(|| {
            let _guard = WIN64_LOAD_LOCK.lock();
            if self.pool_gen == WIN64_POOL_GEN.load(Ordering::Acquire) {
                if self.counted {
                    let cur = WIN64_HOME_LOADS[self.home].load(Ordering::Relaxed);
                    WIN64_HOME_LOADS[self.home].store(cur.saturating_sub(1), Ordering::Release);
                    if self.burst_gen == WIN64_BURST_GEN.load(Ordering::Acquire) {
                        let bcur = WIN64_BURST_LOADS[self.home].load(Ordering::Relaxed);
                        WIN64_BURST_LOADS[self.home].store(bcur.saturating_sub(1), Ordering::Release);
                    }
                }
                if self.runnable_counted {
                    win64_enter_wait(self.home);
                }
            }
        });
    }
}

pub(crate) fn reset_win64_worker_loads() {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        let _guard = WIN64_LOAD_LOCK.lock();
        WIN64_POOL_GEN.fetch_add(1, Ordering::AcqRel);
        WIN64_BURST_GEN.fetch_add(1, Ordering::AcqRel);
        WIN64_MAIN_HOME.store(usize::MAX, Ordering::Release);
        WIN64_ASSIGN_SEQ_GEN.store(1, Ordering::Release);
        WIN64_LAST_SPAWN_NS.store(0, Ordering::Release);
        for slot in &WIN64_ASSIGN_SEQ {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_BURST_LOADS {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_HOME_LOADS {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_RUNNABLE_LOADS {
            slot.store(0, Ordering::Release);
        }
    });
}

pub(crate) fn register_win64_main_home(_tid: u64, home: usize) -> Win64HomeLease {
    let (pool_gen, burst_gen) = crate::arch::runtime::with_local_interrupts_masked(|| {
        let _guard = WIN64_LOAD_LOCK.lock();
        let next_gen = WIN64_POOL_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let next_burst = WIN64_BURST_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        WIN64_MAIN_HOME.store(home, Ordering::Release);
        WIN64_ASSIGN_SEQ_GEN.store(1, Ordering::Release);
        WIN64_LAST_SPAWN_NS.store(0, Ordering::Release);
        for slot in &WIN64_ASSIGN_SEQ {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_BURST_LOADS {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_HOME_LOADS {
            slot.store(0, Ordering::Release);
        }
        for slot in &WIN64_RUNNABLE_LOADS {
            slot.store(0, Ordering::Release);
        }
        if home < WIN64_RUNNABLE_LOADS.len() {
            WIN64_RUNNABLE_LOADS[home].store(1, Ordering::Release);
        }
        (next_gen, next_burst)
    });
    Win64HomeLease { home, pool_gen, burst_gen, counted: false, runnable_counted: true }
}

pub(crate) fn win64_home_live_mask() -> (u64, u64) {
    let mut live_mask = 0u64;
    let mut run_mask = 0u64;
    for c in 0..64 {
        if WIN64_HOME_LOADS[c].load(Ordering::Relaxed) > 0 {
            live_mask |= 1u64 << c;
        }
        if WIN64_RUNNABLE_LOADS[c].load(Ordering::Relaxed) > 0 {
            run_mask |= 1u64 << c;
        }
    }
    (live_mask, run_mask)
}

pub(crate) fn reserve_win64_worker_home(_tid: u64) -> Option<Win64HomeLease> {
    let _backend = children()?;
    let cpus = crate::browser_smp::homes().cpu_count();
    let allow_owner = !crate::desktop_window::scanout_exclusive();
    let now_ns = crate::arch::fast_now_ns().unwrap_or(0);
    let (home, pool_gen, burst_gen) = crate::arch::runtime::with_local_interrupts_masked(|| {
        let _guard = WIN64_LOAD_LOCK.lock();
        let main_home = WIN64_MAIN_HOME.load(Ordering::Acquire);
        let prev_spawn = WIN64_LAST_SPAWN_NS.load(Ordering::Relaxed);
        // After a sustained quiet gap (>5 s since last CreateThread) with no
        // actively running workers, start a fresh burst epoch so dormant helper
        // threads from earlier phases never skew a new compute pool off top P-cores,
        // while live workers within an active phase still track exact 1:1 load
        // and short-lived sequential threads immediately free their P-core on exit.
        let quiet = prev_spawn == 0
            || (now_ns != 0 && now_ns.saturating_sub(prev_spawn) > 5_000_000_000);
        if quiet {
            let limit = cpus.min(WIN64_RUNNABLE_LOADS.len());
            let any_worker_runnable = (0..limit)
                .any(|c| c != main_home && WIN64_RUNNABLE_LOADS[c].load(Ordering::Relaxed) > 0);
            if !any_worker_runnable {
                WIN64_BURST_GEN.fetch_add(1, Ordering::AcqRel);
                WIN64_ASSIGN_SEQ_GEN.store(1, Ordering::Release);
                for slot in &WIN64_ASSIGN_SEQ {
                    slot.store(0, Ordering::Release);
                }
                for slot in &WIN64_BURST_LOADS {
                    slot.store(0, Ordering::Release);
                }
            }
        }
        let picked = crate::thread_affinity::pick_least_loaded_worker_lru(
            cpus,
            0,
            main_home,
            allow_owner,
            false,
            crate::arch::runtime::cpu_performance_rank,
            |cpu| WIN64_BURST_LOADS[cpu].load(Ordering::Relaxed),
            |cpu| WIN64_ASSIGN_SEQ[cpu].load(Ordering::Relaxed),
        )?;
        let seq = WIN64_ASSIGN_SEQ_GEN.fetch_add(1, Ordering::AcqRel);
        WIN64_ASSIGN_SEQ[picked].store(seq, Ordering::Release);
        WIN64_LAST_SPAWN_NS.store(now_ns, Ordering::Release);
        let bcur = WIN64_BURST_LOADS[picked].load(Ordering::Relaxed);
        WIN64_BURST_LOADS[picked].store(bcur.saturating_add(1), Ordering::Release);
        let cur = WIN64_HOME_LOADS[picked].load(Ordering::Relaxed);
        WIN64_HOME_LOADS[picked].store(cur.saturating_add(1), Ordering::Release);
        WIN64_RUNNABLE_LOADS[picked].fetch_add(1, Ordering::AcqRel);
        let pool_gen = WIN64_POOL_GEN.load(Ordering::Acquire);
        let burst_gen = WIN64_BURST_GEN.load(Ordering::Acquire);
        Some((picked, pool_gen, burst_gen))
    })?;
    Some(Win64HomeLease { home, pool_gen, burst_gen, counted: true, runnable_counted: true })
}

pub(crate) fn with_win64_creation_home<R>(home: Option<usize>, f: impl FnOnce() -> R) -> R {
    let Some(backend) = children() else {
        return f();
    };
    let previous = home.and_then(|h| {
        aluminos_libc_thread_runtime::NativeServices::exchange_creation_home(backend, Some(h)).ok()
    });
    let result = f();
    if let Some(old) = previous {
        let _ = aluminos_libc_thread_runtime::NativeServices::exchange_creation_home(backend, old);
    }
    result
}
fn children()->Option<&'static personality_threads::Backend>{
    // SAFETY: complete immutable backend is published once and retained forever.
    unsafe { CHILDREN.load(Ordering::Acquire).as_ref() }
}
pub(crate) fn smp_fatal()->!{fatal()}
pub(crate) fn smp_log(args:core::fmt::Arguments<'_>){foreground_console(|c|{writeln!(c,"{args}").ok();});}
pub(crate) fn smp_drain(){if let Some(children)=children(){require(children.drain_ready());}}
pub(crate) fn smp_reap()->usize{children().map_or(0,|children|require(children.reap()))}
pub(crate) fn worker_home(index:usize)->usize{children().unwrap_or_else(||fatal()).worker_home(index)}
pub(crate) fn smp_thread_entry(id:aluminos_scheduler::ThreadId,tcb:usize){
    let home=arch::runtime::current_cpu_index().unwrap_or_else(||fatal());
    if home==0||current_scheduler().current_id()!=id{fatal();}
    require(aluminos_libc_thread_runtime::NativeServices::validate_current_tcb(children().unwrap_or_else(||fatal()),tcb));
    smp_log(format_args!("AluminOS: SMP-PTHREAD ENTRY phase={} home={home} id={} tcb={tcb:#x} tls=validated",if crate::worker_panic::probe_done(){"browser"}else{"fixture"},id.get()));
}
fn mapping_stack() -> Option<StackInfo> {
    if !context_ok() { return None; }
    let i = initial();
    if let Some((base,size))=crate::browser_smp::dispatcher_stack(){return Some(StackInfo{base,size});}
    let id = current_scheduler().current_id();
    let tp = unsafe { context::thread_pointer() };
    if id == i.dispatcher { return None; }
    if id == i.id && tp == i.tls.thread_pointer() {
        return Some(StackInfo {base:i.stack.address() as usize, size:i.stack.bytes() as usize});
    }
    // No registry borrow survives this call. Unknown FS/identity is denied.
    let children = children()?;
    children.current_stack().ok()
}
fn current_stack_admitted() -> bool {
    let Some(stack) = mapping_stack() else {return false;};
    let sp = context::stack_pointer();
    crate::personality_threads::admits_current_mapping_stack(Some(stack),sp)
}
unsafe fn register_tcb(tcb:*mut c_void, task:native::TaskId) -> native::Result<()> {
    unsafe { RUNTIME.get().register_tcb(tcb, task) }
}
unsafe fn unregister_tcb(tcb:*mut c_void) -> native::Result<()> {
    unsafe { RUNTIME.get().unregister_tcb(tcb) }
}
// Application services have stopped and joined. Native scheduler handles
// retire on their own homes after ThreadExit switches off each child stack.
// A pthread join alone does not mean those home-side records have been reaped.
fn wait_for_departed_children() {
    let deadline=services().unwrap_or_else(||fatal()).host.now_ns().saturating_add(5_000_000_000);
    loop {
        // SAFETY: terminal owner path, producers already joined; no application
        // task can create a new child. Other homes may only finish retirement.
        match unsafe {THREADS.get().reap_stopped_children()} {
            Ok(())=>return,
            Err(aluminos_libc_thread_runtime::Error::Busy) if services().unwrap().host.now_ns()<deadline=>current_scheduler().yield_now(),
            Err(error)=>{
                foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-children error={error:?}").ok();});
                THREADS.get().visit_pending_children(|id,home,live,prepared,handle,stack,entry,name| {
                    let name = core::str::from_utf8(name).unwrap_or("?");
                    foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-child id={} name={name:?} home={home} entry={entry:x?} live={live} prepared={prepared} handle={handle} stack={:#x} bytes={}",id.get(),stack.base,stack.size).ok();});
                });
                fatal();
            }
        }
    }
}
#[derive(Clone, Copy)]
struct ExitTrace { pcs: [usize; 20], count: usize, last_frame: usize }
extern "C" fn trace_exit(ctx: &unwinding::abi::UnwindContext<'_>, data: *mut c_void) -> unwinding::abi::UnwindReasonCode {
    use unwinding::abi::*;
    // The synchronous walker passes back the uniquely borrowed buffer.
    let trace = unsafe { &mut *data.cast::<ExitTrace>() };
    if trace.count == trace.pcs.len() { return UnwindReasonCode::END_OF_STACK; }
    trace.last_frame = _Unwind_GetGR(ctx, crate::arch::FRAME_POINTER_REGISTER);
    trace.pcs[trace.count] = _Unwind_GetIP(ctx);
    trace.count += 1;
    UnwindReasonCode::NO_REASON
}
fn unwind_trace() -> ExitTrace {
        let mut trace = ExitTrace { pcs: [0; 20], count: 0, last_frame: 0 };
        unwinding::abi::_Unwind_Backtrace(trace_exit, core::ptr::from_mut(&mut trace).cast());
        trace
}
/// Only use unwind metadata here. Looking up the registered application stack
/// would acquire runtime state that may already be held by the failing task.
pub(crate) fn write_fault_trace(output: &mut impl core::fmt::Write) {
    let trace = unwind_trace();
    let sp = aluminos_scheduler::context::stack_pointer();
    let _ = write!(output, "sp={sp:#x} backtrace=");
    for pc in &trace.pcs[..trace.count] {
        let _ = write!(output, " {pc:#x}");
    }
}
fn capture_trace() -> ExitTrace {
        let mut trace = unwind_trace();
        // Some native objects retain SysV frame records without unwind tables.
        // Only follow aligned, ascending frames inside this registered stack.
        if let Some(stack) = mapping_stack() {
            let top = stack.base.saturating_add(stack.size);
            let mut frame = trace.last_frame;
            while trace.count < trace.pcs.len() && frame >= stack.base && frame <= top.saturating_sub(16) && frame.is_multiple_of(8) {
                // SAFETY: the aligned two-word record lies inside the live
                // thread stack as checked above. This thread owns the stack.
                let (next, pc) = unsafe { crate::arch::read_frame_record(frame) };
                trace.pcs[trace.count] = pc;
                trace.count += 1;
                if next <= frame { break; }
                frame = next;
            }
        }
        trace
}
pub(crate) mod wait_tracing {
    use super::*;
    type Slot = spin::Mutex<Option<(usize,i32,ExitTrace)>>;
    static SLOTS: [Slot;3] = [const { spin::Mutex::new(None) };3];
    type Win64Slot = spin::Mutex<Option<(u64, &'static core::panic::Location<'static>)>>;
    static WIN64_SLOTS: [Win64Slot;8] = [const { spin::Mutex::new(None) };8];
    static UNTIL_MS: AtomicU64 = AtomicU64::new(0);
    pub(crate) fn arm(now_ms:u64) {
        UNTIL_MS.store(now_ms.saturating_add(120_000),Ordering::Release);
    }
    pub(crate) fn enabled() -> bool {
        let until = UNTIL_MS.load(Ordering::Acquire);
        until != 0 && services().is_some_and(|s| s.host.now_ns()/1_000_000 < until)
    }
    pub(crate) struct TraceGuard(usize);
    impl Drop for TraceGuard {
        fn drop(&mut self) {
            crate::arch::runtime::with_local_interrupts_masked(|| SLOTS[self.0].lock().take());
        }
    }
    pub(crate) struct Win64TraceGuard(usize);
    impl Drop for Win64TraceGuard {
        fn drop(&mut self) {
            crate::arch::runtime::with_local_interrupts_masked(|| WIN64_SLOTS[self.0].lock().take());
        }
    }
    pub(crate) fn enter_win64(tid: u64, loc: &'static core::panic::Location<'static>) -> Option<Win64TraceGuard> {
        if !enabled() {
            return None;
        }
        let mut chosen = None;
        crate::arch::runtime::with_local_interrupts_masked(|| {
            for (idx, slot) in WIN64_SLOTS.iter().enumerate() {
                let mut guard = slot.lock();
                if guard.is_none() {
                    *guard = Some((tid, loc));
                    chosen = Some(idx);
                    break;
                }
            }
        });
        chosen.map(Win64TraceGuard)
    }
    pub(crate) fn enter(name:&[u8],word:usize,expected:i32) -> Option<TraceGuard> {
        let index = match name {
            b"Render" => 1,
            b"Paint" => 2,
            _ if current_scheduler().current_id() == initial().id => 0,
            _ => return None,
        };
        let trace = capture_trace();
        crate::arch::runtime::with_local_interrupts_masked(|| {
            *SLOTS[index].lock() = Some((word,expected,trace));
        });
        Some(TraceGuard(index))
    }
    pub(crate) fn describe(out:&mut alloc::string::String) {
        for (slot,name) in SLOTS.iter().zip(["foreground","render","paint"]) {
            let snapshot = slot.try_lock().and_then(|guard| *guard);
            if let Some((word,expected,trace)) = snapshot {
                let _ = writeln!(out,"{name}-futex={word:#x} expected={expected} pcs={:x?}", &trace.pcs[..trace.count]);
            }
        }
        let (running, workers) = crate::win64_runtime::status_summary();
        let apst = crate::nvme_device::apst_deepest_ps();
        let _ = writeln!(out, "win64-state=running:{running} live_workers:{workers} nvme-apst:{apst:?}");
        for (idx, slot) in WIN64_SLOTS.iter().enumerate() {
            let snapshot = slot.try_lock().and_then(|guard| *guard);
            if let Some((tid, loc)) = snapshot {
                let _ = writeln!(out,"win64-wait-{idx}=tid:{tid} loc:{}:{}", loc.file(), loc.line());
            }
        }
    }
}
#[track_caller]
fn terminate_component(status:i32) -> ! {
    {
        let trace = capture_trace();
        crate::boot_journal::record_reason(format_args!("component exit status={status} pcs={:x?}", &trace.pcs[..trace.count]));
    }
    // Called only from a registered foreign task, with no guard or owned local.
    // run(1) ensures no second component task executes after this switch.
    crate::browser_smp::detach_input();
    STATUS.store(status, Ordering::Relaxed);
    TERMINAL.store(true, Ordering::Release);
    unsafe { current_scheduler().exit(Exit(status as usize)) }
}
static INITIAL_URL:spin::Once<alloc::string::String>=spin::Once::new();
pub(crate) fn initial_url()->&'static str {INITIAL_URL.get().expect("runtime browser URL installed").as_str()}
pub(crate) use crate::system_power::{request_shutdown, shutdown_requested};

struct Boot {
    diagnostic:crate::browser_diagnostics::Diagnostic,
    nvme:Vec<crate::nvme_device::NativeNvme>,
    disk_running:crate::ext4_mount::NativeRoot,
    host: &'static BootstrapHost, frames: &'static Frames,
    prepared: &'static arch::cxx_image::Prepared,
    roots: Vec<Vec<u8>>,
    device: Option<NativeNet>, inputs:alloc::vec::Vec<crate::input_device::NativeInput>, route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
    physical_pages:u64,
    display: Box<dyn aluminos_display::Display>,
    gpu:Option<crate::browser_gpu::Device>,
    audio:Option<crate::native_virtio_audio::Device>,
    running:arch::smp::Running,
}
struct Entry { boot: Option<Boot> }
struct Started {
    diagnostic:crate::browser_diagnostics::Diagnostic,
    nvme_running:Vec<crate::nvme_service::Running>,
    disk_running:crate::ext4_mount::NativeRoot,
    backend: &'static Backend,
    runtime: &'static Runtime,
    preinit: &'static [unsafe extern "C" fn()],
    init: &'static [unsafe extern "C" fn()],
    owner: &'static BrowserOwner,
    running:arch::smp::Running,
}
// Finish native setup before any foreign callback or abandonable execution.
// Persistent filesystem calls may wait; they protect their own short mutations.
fn setup(boot: Boot) -> Started {
    let Boot {diagnostic,nvme,disk_running,host,frames,prepared,roots,mut device,mut inputs,route,endpoint,physical_pages,display,gpu,audio,running} = boot;
    let _mask = Mask::new(host);
    if !current_stack_admitted() {
        native_failure(format_args!("startup-stack rejected bounds={:?} sp={:#x}", mapping_stack(), context::stack_pointer()));
        fatal();
    }
    if let Some(audio)=audio { crate::native_virtio_audio::install(host,audio); }
    stage("resources");
    let cpus = crate::browser_smp::homes().cpu_count();
    if cpus > 2 {
        let net_cpu = crate::thread_affinity::background_service_home(
            cpus,
            0,
            1,
            crate::arch::runtime::cpu_performance_rank,
        );
        let mut destination=Some(require(running.service_destination(net_cpu)));
        if let Some(device) = device.as_mut() {
            let (home,intid)=require(device.prepare_irq(destination.take().unwrap(),frames));
        crate::application_runtime::log_line(format_args!("AluminOS: NET-IRQ ROUTE-READY home={home} intid={intid} source=enabled"));
        }
        for (index,input) in inputs.iter_mut().enumerate() {
            let (home,intid)=require(input.prepare_irq(destination.take().map(|dest|(dest,frames))));
            crate::application_runtime::log_line(format_args!("AluminOS: INPUT-IRQ ROUTE-READY device={index} home={home} intid={intid} source=enabled"));
        }
    }
    let input_irqs=inputs.iter().map(|input|input.irq()).collect::<Option<alloc::vec::Vec<_>>>();
    let permissions = Permissions {read:true,write:true,execute:true};
    let mut backend = require(unsafe {Backend::new(host,frames,scheduler_access(),
        require(AssignedComponentId::new(1)), PermissionPolicy {root:permissions,
            maximum_created:permissions,allow_create:true},isize::MAX as usize,
        Hooks {is_current_context:context_ok,entropy,wall,output,diagnostic:output,fatal:backend_fatal})});
    require(unsafe {backend.configure_vm(crate::personality_backend::VmAdmission {
        current_stack:current_stack_admitted, anonymous:true})});

    require(backend.install_ext4(disk_running.binding(permissions)));
    // Persistent root lookup during Runtime construction can wait for its owner.
    // Backend methods protect only their own allocator/registry mutations.

    drop(_mask);
    let backend: &'static Backend = Box::leak(Box::new(backend));
    let (preinit,init,fini) = unsafe {(require(prepared.preinit()),require(prepared.init()),require(prepared.fini()))};
    let argument = Box::leak(Box::new(*b"/bin/Ladybird\0"));
    let argv = Box::leak(Box::new([argument.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]));

    let envp = {
        let root = Box::leak(Box::new(*b"ALUMINOS_PROFILE_ROOT=/home/browser/profiles\0"));
        let downloads = Box::leak(Box::new(*b"XDG_DOWNLOAD_DIR=/home/browser/Downloads\0"));
        let home = Box::leak(Box::new(*b"HOME=/home/browser\0"));
        let cache = Box::leak(Box::new(*b"XDG_CACHE_HOME=/home/browser/.cache\0"));
        let mesa_cache = Box::leak(Box::new(*b"MESA_SHADER_CACHE_DIR=/home/browser/.cache\0"));
        let mesa_cache_max = Box::leak(Box::new(*b"MESA_SHADER_CACHE_MAX_SIZE=2G\0"));
        let mesa_single = Box::leak(Box::new(*b"MESA_DISK_CACHE_SINGLE_FILE=1\0"));
        Box::leak(Box::new([
            root.as_mut_ptr().cast::<c_char>(),
            downloads.as_mut_ptr().cast::<c_char>(),
            home.as_mut_ptr().cast::<c_char>(),
            cache.as_mut_ptr().cast::<c_char>(),
            mesa_cache.as_mut_ptr().cast::<c_char>(),
            mesa_cache_max.as_mut_ptr().cast::<c_char>(),
            mesa_single.as_mut_ptr().cast::<c_char>(),
            ptr::null_mut(),
        ]))
    };
    let streams = [Some((require(backend.empty_input()),Access::Read)),
        Some((require(backend.diagnostic_sink()),Access::Write)),
        Some((require(backend.diagnostic_sink()),Access::Write))];
    let runtime: &'static Runtime = Box::leak(Box::new(require(unsafe {Runtime::new(backend,Config {
        startup:Startup {argc:1,argv:argv.as_mut_ptr(),envc:envp.len()-1,envp:envp.as_mut_ptr()},cwd:b"/",fini,
        allocator:Allocator {allocate:aluminos_personality_path_allocate,free:aluminos_personality_path_free},
        stat:StatPolicy {volumes: &[aluminos_libc_native_runtime::activation::StorageDevice{storage:0,device:1},aluminos_libc_native_runtime::activation::StorageDevice{storage:1,device:2}],principal:Principal {uid:1000,gid:1000},block_size:4096,
            read_mode:0o400,write_mode:0o200,execute_mode:0o100,diagnostic_device:2},
    },streams)})));
    require(runtime.configure_browser(aluminos_libc_native_runtime::browser::BrowserConfig {
        executable_path:b"/bin/Ladybird",hostname:b"aluminos",clock_ticks_per_second:CLOCK_TICKS_PER_SECOND,physical_pages}));
    require(RUNTIME.install(runtime));
    crate::win64_runtime::install(host, frames, backend);

    crate::application_runtime::log_line(format_args!("AluminOS: EXT4 browser root=mounted profile=/home/browser/profiles"));
    // Initial task is already executing, but cannot invoke libc until registry
    // publication completes here; parent owns its actual identity and owners.
    let assigned = require(unsafe {backend.register_task(initial().id,b"Ladybird",true)});
    require(unsafe {runtime.register_tcb(initial().tls.tcb_pointer() as *mut c_void,assigned)});
    // General browser workers use independent homes. Device services must
    // publish work to their explicit owner, never pin the whole browser here.
    let owner = current_scheduler().target().cpu().unwrap_or(0);
    let cpus = crate::browser_smp::homes().cpu_count();
    let mut reserved_workers = alloc::vec![owner];
    let web_home = if cpus > 2 {
        let h = require(crate::thread_affinity::web_content_home_ranked(
            cpus,
            owner,
            crate::arch::runtime::cpu_performance_rank,
        ).ok_or("WebContent placement"));
        reserved_workers.push(h);
        Some(h)
    } else {
        None
    };
    let (mut p_cores, mut e_cores, mut lpe_cores) = (0usize, 0usize, 0usize);
    for c in 0..cpus {
        match crate::arch::runtime::cpu_performance_tier(c) {
            3 => p_cores += 1,
            1 => lpe_cores += 1,
            _ => e_cores += 1,
        }
    }
    crate::application_runtime::log_line(format_args!(
        "AluminOS: SMP TIERS cpus={cpus} p={p_cores} e={e_cores} lpe={lpe_cores} web_home={:?}",
        web_home
    ));
    let children: &'static personality_threads::Backend = Box::leak(Box::new(require(unsafe {
        personality_threads::Backend::new(host,frames,scheduler_access(),backend,prepared.tls,
            prepared.initialized(),&aluminos_libc_tcb_layout_v1,
            &reserved_workers,personality_threads::Hooks {
                context:thread_context, entropy, register_tcb, unregister_tcb,
                mapping_stack,terminate_component,fatal:thread_fatal,fatal_reason:boundary_fatal})
    })));
    require(unsafe {children.register_initial(initial().id,initial().stack,initial().tls)});
    if CHILDREN.compare_exchange(ptr::null_mut(),children as *const _ as *mut _,Ordering::Release,Ordering::Relaxed).is_err() {fatal();}
    require(THREADS.install(children));
    crate::native_virtio_audio::probe_engine_guard();
    stage("browser-owner");
    let route = crate::browser_services::network_config(route);
    let http_home = crate::thread_affinity::background_service_home(
        crate::browser_smp::homes().cpu_count(),
        current_scheduler().target().cpu().unwrap_or(0),
        1,
        crate::arch::runtime::cpu_performance_rank,
    );
    let http = require(crate::browser_http::Channel::launch(host, device, route, http_home));
    let (desktop_width,desktop_height)=(display.info().width(),display.info().height());

    let mut desktop = require(aluminos_desktop::Desktop::new(desktop_width,desktop_height));
    if let Some(gpu)=gpu.as_ref() {
    require(desktop.configure_outputs(require(crate::browser_gpu::output_layout(gpu)).outputs()));
    for (index,rect) in desktop.output_layout().outputs().iter().enumerate() {
        native_failure(format_args!("gpu-output index={index} x={} y={} width={} height={}",rect.x,rect.y,rect.width,rect.height));
        let (display,head,mode)=require(gpu.output_mode(index));
        native_failure(format_args!("gpu-output-mode index={index} display={display:#x} head={head} width={} height={} refresh-millihz={} pixel-clock-hz={} htotal={} vtotal={}",
            mode.width,mode.height,require(mode.refresh_millihz().ok_or("display refresh")),mode.pixel_clock_hz,mode.htotal,mode.vtotal));
    }}
    let window = require(desktop.add_window(aluminos_scene::Rect {x:0,y:0,width:1024,height:768},
        aluminos_scene::Color::rgba(240,240,240,255)));
    require(desktop.set_resizable(window,false));
    let accelerated=gpu.is_some();
    let output=(!accelerated).then(||require(aluminos_scene::Frame::new_with_format(desktop_width,desktop_height,desktop_width as usize*4,aluminos_scene::PixelFormat::Bgra8Premultiplied)));
    let owner: &'static BrowserOwner = Box::leak(Box::new(unsafe {BrowserOwner::new(host,frames,
        scheduler_access(),initial().id,crate::browser_owner::Hooks {context:context_ok,fatal:owner_fatal}, inputs,
        crate::browser_services::Inputs {
            http: http.clone(),
            route:aluminos_http::client::Route {server_name:"aluminos.test".into(),authority:b"aluminos.test".to_vec(),endpoint},
            roots,
            limits:crate::browser_services::limits(),
            desktop,window,view_id:1,output,display,
            gpu,
            callbacks: if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_http_probe::callbacks() } else { crate::browser_services::Callbacks {
                headers:aluminos_browser_v1_response_headers,chunk:aluminos_browser_v1_response_chunk,
                finish:aluminos_browser_v1_response_finish} }})}));
    // Foreign application tasks use available memory beyond the inline slots;
    // native HTTP completion reservations remain separate and bounded.
    let queue = Box::leak(Box::new(OwnerRuntime::with_memory_backed_foreign_capacity(owner,
        crate::browser_http::RESERVATION)));

    unsafe {owner.activate(queue)};
    FOREGROUND_OWNER.call_once(|| owner);
    http.attach(owner);
    if let Some(irqs)=input_irqs {
        crate::browser_smp::attach_input(owner,irqs);
    }
    Started {runtime,preinit,init,owner,
        nvme_running:require(crate::nvme_service::start_all(nvme,frames)),
        disk_running,
        running,
        diagnostic, backend}
}
fn initialize_libc(started:&Started){
    started.owner.assert_owner();
    stage("publish-tls");
    let tls = initial().tls;
    if unsafe {context::thread_pointer()} != tls.thread_pointer()
        || unsafe {aluminos_libc_publish_initial_tls_v1(tls.tcb_pointer() as *mut c_void,tls.canary())} != 0 {fatal();}
    started.owner.start_usb_services();
    started.owner.start_http_service();
    stage("constructors");
    require(unsafe {started.runtime.initialize(started.preinit,started.init)});

    if !crate::browser_diagnostics::BrowserProfile::HttpStress.selected() {
        crate::ext4_read_diagnostic::run(started.disk_running.read_diagnostic());
    }
}
// The primary dispatcher owns the radio and runs between foreground time slices.
static WIFI_QUIESCE_PENDING: AtomicBool = AtomicBool::new(false);

fn quiesce_wifi() {
    WIFI_QUIESCE_PENDING.store(true, Ordering::Release);
    while WIFI_QUIESCE_PENDING.load(Ordering::Acquire) {
        current_scheduler().yield_now();
    }
}

fn finalize_libc() {
    wait_for_departed_children();
    foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-children joined").ok();});
    unsafe extern "C" {fn aluminos_libc_v1_Fini();}
    unsafe {aluminos_libc_v1_Fini();}
    foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-finalizers completed").ok();});
    wait_for_departed_children();

    // SAFETY: all application tasks and finalizers have retired. The owner
    // shuts down immediately and never reenters libc after releasing files.
    require(unsafe {RUNTIME.get().retire_files()});
}
unsafe fn enter(pointer:*mut Entry,_thread:&dyn Thread) -> ! {
    // Move all owned startup inputs out of scheduler-retained storage. setup
    // consumes/drops every temporary before returning; only immortal refs remain.
    let started = setup(unsafe {(*pointer).boot.take()}.unwrap_or_else(||fatal()));
    use crate::browser_diagnostics::Diagnostic;
    if matches!(started.diagnostic, Diagnostic::OwnerLedger | Diagnostic::MemoryCompare | Diagnostic::MappingBenchmark | Diagnostic::CompareScanout) {
        let host=services().unwrap_or_else(||fatal()).host;
        let _mask=Mask::new(host);
        let emit=crate::application_runtime::log_line;
        crate::browser_diagnostics::set_measuring_memory(matches!(started.diagnostic,Diagnostic::MappingBenchmark|Diagnostic::MemoryCompare));
        match started.diagnostic {
            Diagnostic::OwnerLedger => {
                require(crate::owner_ledger_smoke::run(started.backend, RUNTIME.get(), emit));
                emit(format_args!("AluminOS: OWNER-LEDGER PASS"));
            }
            Diagnostic::MemoryCompare => {
                require(crate::memory_compare::run(started.backend,host,emit));
                emit(format_args!("AluminOS: MEMORY-COMPARE PASS"));
            }
            Diagnostic::MappingBenchmark => {
                require(crate::mapping_benchmark::run(started.backend,host,emit));
                arch::memory::mapping_profile_report();
                require(crate::memory_primitives::run(started.backend,host,emit));
                require(crate::memory_fill::run(started.backend,host,emit));
                emit(format_args!("AluminOS: MAPPING-BENCHMARK PASS"));
            }
            Diagnostic::CompareScanout => crate::browser_diagnostics::enable_scanout_verification(),
            _ => unreachable!("checked diagnostic selection"),
        }
        crate::browser_diagnostics::set_measuring_memory(false);
    }
    if crate::browser_diagnostics::BrowserProfile::owner_probe() {
        let services = services().unwrap_or_else(|| fatal());
        {
            let _mask = Mask::new(services.host);
            require(crate::owner_ledger_smoke::run(started.backend, RUNTIME.get(), crate::application_runtime::log_line));
        }
        initialize_libc(&started);
        crate::browser_smp_probe::exercise(started.owner, started.disk_running.read_diagnostic());
        started.owner.shutdown();
        started.owner.probe_runtime().request_quit();
        let start = services.host.now_ns();
        while !started.owner.retire_http_after_quit() {
            if services.host.now_ns().saturating_sub(start) > 5_000_000_000 { fatal(); }
            current_scheduler().yield_now();
        }
        smp_log(format_args!("AluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished"));
        quiesce_wifi();
        finalize_libc();
        require(started.disk_running.stop_from_thread(services.host, current_scheduler()));
        started.owner.stop_usb_services();
        require(crate::nvme_service::stop_all(started.nvme_running));
        crate::browser_smp::stop_joined();
        let mut running = Some(started.running);
        foreground_console(|c| require(running.take().expect("single shutdown").finish(c)));
        smp_log(format_args!("AluminOS: OWNER-LEDGER PASS"));
        smp_log(format_args!("AluminOS: TEST PASS"));
        board::exit(true, services.psci);
    }
    initialize_libc(&started);
    if crate::browser_diagnostics::BrowserProfile::WorkerPanic.selected() {
        // SAFETY: initialized owner mlibc TCB with no mask or service borrow.
        // The unchanged fixture retains records until all public pthread_join
        // calls finish; trusted callbacks never unwind through the C ABI.
        let expected_homes = core::array::from_fn(worker_home);
        let report=require(unsafe{aluminos_libc_thread_runtime::smp_probe::run(crate::worker_panic::probe_cpu,smp_fatal,
            crate::worker_panic::probe_drive,crate::worker_panic::probe_work,
            aluminos_libc_thread_runtime::smp_probe::Expected{owner:0,homes:expected_homes,outcomes:[0,42,0,0],console:None})});
        crate::worker_panic::report_pthreads(report,expected_homes);
    }
    stage("entry");
    crate::copy_profile::enable();
    let url = initial_url().as_bytes();
    let (width,height)=require(started.owner.state(|state|state.initial_viewport()));
    current_scheduler().observe_current(&FOREGROUND_TASK);
    crate::application_runtime::foreground_entering();
    let result = unsafe {aluminos_desktop_runtime_v1_start(width,height,1)};
    foreground_console(|c| {writeln!(c,"AluminOS: BROWSER entry-result={result} startup=ready").ok();});
    if result != 0 {terminate_component(result as i32);}
    crate::shell_native::start();
    let mut launch_browser = true;
    stage("pump");
    let mut next_copy_profile = 0u64;
    loop {
        // Reap off departed child stacks, on the authentic initial owner stack.
        require(THREADS.get().reap());
        if shutdown_requested() {
            native_failure(format_args!("system-shutdown requested"));
            if crate::browser_diagnostics::BrowserProfile::DeadlineTrace.selected() { crate::deadline_trace::report(native_failure); }
            crate::win64_runtime::join_shutdown(services().unwrap().host);
            unsafe {
                unsafe extern "C" {fn aluminos_camera_join();}
                aluminos_camera_join();
            }
            unsafe {
                unsafe extern "C" { fn aluminos_vkquake_join(); }
                aluminos_vkquake_join();
            }
            // Join disk readers before frontend/GPU cleanup can consume their
            // I/O deadline. No seat lock or IRQ mask spans this cancellation.
            started.owner.finish_usb_consumer(true);
            unsafe extern "C" {fn aluminos_browser_entry_v1_close()->u32;}
            let close_result=unsafe {aluminos_browser_entry_v1_close()};
            if close_result!=0 {
                native_failure(format_args!("shutdown-close result={close_result}"));
                fatal();
            }
            foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-producers joined").ok();});
            {
                started.owner.quit_after_producers();
                let deadline=services().unwrap().host.now_ns().saturating_add(5_000_000_000);
                while !started.owner.retire_http_after_quit() {
                    if services().unwrap().host.now_ns()>=deadline{fatal();}
                    current_scheduler().yield_now();
                }
            }
            // All component services have closed and joined. Validate every
            // child home before finalizers, and again after finalizers return.
            foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-http retired").ok();});
            quiesce_wifi();
            finalize_libc();
            let stats=require(started.disk_running.stop_from_thread(services().unwrap().host,current_scheduler()));
            native_failure(format_args!("ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes={} flushes={}",stats.device_writes,stats.flushes));
            crate::native_hda::stop_platform().expect("platform HDA shutdown");
            started.owner.stop_usb_services();
            require(crate::nvme_service::stop_all(started.nvme_running));
            {
                let stale = crate::smp_host_probe::enabled().then(|| require(started.running.service_destination(2)));
                crate::browser_smp::stop_joined();
                let mut running = Some(started.running);
                foreground_console(|c|require(running.take().expect("single shutdown").finish(c)));
                if let Some(receipt) = stale {
                    assert!(receipt.into_parts().is_err(), "service destination survived shutdown");
                    crate::application_runtime::log_line(format_args!("AluminOS: SMP-HOST service destination home=2 stopped=rejected"));
                }
            }
            started.owner.shutdown_input();
            native_failure(format_args!("system-shutdown completed"));
            crate::system_power::finish_shutdown();
            arch::halt();
        }
        let before = services().unwrap_or_else(||fatal()).host.now_ns();
        let dispatch_time = || current_scheduler().current_dispatch_ns().expect("foreground task");
        let dispatch_before = dispatch_time();
        let wait_before = crate::application_runtime::foreground_wait_total();
        crate::application_runtime::foreground_pumping(before);
        let result = unsafe {aluminos_browser_entry_v1_pump(1)};
        crate::application_runtime::foreground_returned();
        let pump_end = dispatch_time();
        let shell_end = {
            crate::shell_native::tick();
            let shell_end = dispatch_time();
            if crate::shell_native::desktop_ready() {crate::remote_control::dispatch_launch();}
            if launch_browser && crate::shell_native::desktop_ready() {
                launch_browser = false;
                let status = unsafe { aluminos_primary_browser_v1_open(url.as_ptr(),url.len()) };
                native_failure(format_args!("primary-browser open status={status}"));
            }
            shell_end
        };
        let elapsed = services().unwrap_or_else(||fatal()).host.now_ns().saturating_sub(before);
        if crate::copy_profile::ENABLED && before >= next_copy_profile {
            next_copy_profile = before.saturating_add(5_000_000_000);
            crate::copy_profile::snapshot(|counts| {
                crate::application_runtime::log_line(format_args!("AluminOS: COPY-PROFILE ns={before} counts={counts:?}"));
            });
        }
        let waited = crate::application_runtime::foreground_wait_total().saturating_sub(wait_before);
        let active = elapsed.saturating_sub(waited);
        if active > 100_000_000 {
            let dispatch_end = dispatch_time();
            native_failure(format_args!("slow-pump ns={active} wait-ns={waited} dispatched-ns={} pump-cpu-ns={} shell-cpu-ns={} after-shell-cpu-ns={}",
                dispatch_end - dispatch_before, pump_end - dispatch_before, shell_end - pump_end, dispatch_end - shell_end));
        }
        if result != 0 {
            crate::application_runtime::log_line(format_args!("AluminOS: BROWSER pump-result={result}"));
            terminate_component(result as i32);
        }
        started.owner.refresh_input_overlay();
        current_scheduler().yield_now();
    }
}

/// # Safety
/// CPU0 foreground, initialized FP and completed unwind smoke; authenticated
/// boot/image/resources/route/time and fresh NativeNet. No outer IRQ mask, catch
/// scope or prior libc/TLS initialization. Initial mapping uses the established
/// boot mapping path; VM and thread mappings require actual guarded task stacks.
/// Local mode remains sole-CPU. SMP requires the unreleased authentic MP
/// capability; this function admits fixed homes before creating the owner.
/// CPU0 retains all device resources; APs access only their own scheduler and
/// explicitly shared native services. No raw device/initial scheduler transfer.
/// This function quarantines the entire component on Exit;
/// it neither unloads nor calls fini with live children nor permits restart.
pub unsafe fn run(
    host:&'static BootstrapHost,frames:&'static Frames,prepared:arch::cxx_image::Prepared,
    config:&boot_https::Config,start_url:&str,diagnostic:crate::browser_diagnostics::Diagnostic,
    disk:crate::ext4_mount::MountedRoot,
    namespace_fixture:Option<aluminos_virtio::block::Driver<crate::virtio_device::Backend>>,
    _resources:&browser_resources::Verified,device:Option<NativeNet>,
    mut wifi:Option<crate::acpi_guest::WifiBoot>, inputs:alloc::vec::Vec<crate::input_device::NativeInput>,
    nvme:Vec<crate::nvme_device::NativeNvme>,
    route:aluminos_network::Config,endpoint:aluminos_network::Endpoint,physical_pages:u64,
    display: Box<dyn aluminos_display::Display>,
    gpu:Option<crate::browser_gpu::Device>,
    audio:Option<crate::native_virtio_audio::Device>,
    smp_prepared:arch::smp::Prepared,
) -> ! {
    assert!(INITIAL_URL.get().is_none(),"browser URL already installed");
    INITIAL_URL.call_once(||alloc::string::String::from(start_url));
    let setup_mask = Mask::new(host);
    if crate::browser_diagnostics::BrowserProfile::owner_probe() { crate::browser_http_probe::configure(config.nonce()); }
    if !context_ok() {fatal();}
    let prepared = Box::leak(Box::new(prepared));
    if diagnostic == crate::browser_diagnostics::Diagnostic::Bootstrap {
        // Bootstrap has the authenticated 1 MiB mapping stack and owns the mask.
        // No foreign pointers or running task can retain these temporary views.
        let mut previous = None;
        for cycle in 0..16u8 {
            let mut pages = require(frames.allocate(2, 1));
            pages.as_bytes_mut()[0] = cycle;
            let view = require(host.map_owned(pages, arch::memory::owned::Layout::Guarded));
            if previous.is_some_and(|address| address != view.address()) { fatal(); }
            previous = Some(view.address());
            let pages = require(host.unmap_owned(view));
            if pages.as_bytes()[0] != cycle { fatal(); }
            drop(pages);
        }
        crate::application_runtime::log_line(format_args!("AluminOS: OWNED-VA cycles=16 address-reuse=verified guards=inspected"));
    }
    stage("relocations");
    require(unsafe {prepared.resolve_once()});
    if diagnostic == crate::browser_diagnostics::Diagnostic::SmpHost {
        require(crate::smp_host_probe::initialize(smp_prepared.cpu_count(), frames));
    }
    let running={
        drop(setup_mask);
        // SAFETY: fresh permanent Host/MP owners; no task yet and no mask or
        // mapping mutation spans the actual AP root/scheduler admission join.
        unsafe {crate::smp_runtime::start(smp_prepared,host,crate::browser_smp::hooks())}
    };
    if crate::browser_diagnostics::BrowserProfile::WorkerPanic.selected() || crate::browser_diagnostics::BrowserProfile::owner_probe() {
        let mut report = Ok(());
        with_console(|c| { report = running.report_start(c); });
        require(report);
    }
    crate::smp_runtime::enter_primary(move || {
    if let Some(device) = namespace_fixture {
        let mut report = alloc::string::String::new();
        let result=crate::ext4_guest::namespace(device,host,frames,&mut report);
        for line in report.lines(){crate::application_runtime::log_line(format_args!("{line}"));}
        require(result);
    }
    let setup_mask=Mask::new(host);
    let scheduler=require(crate::browser_smp::homes().current());

    let disk_clients=crate::personality_backend::NativeSchedulerAccess::from(crate::browser_smp::homes());

    let disk_cpu = crate::thread_affinity::background_service_home(
        crate::browser_smp::homes().cpu_count(),
        0,
        0,
        crate::arch::runtime::cpu_performance_rank,
    );
    let disk_running=require(disk.start(host,frames,scheduler,disk_clients,require(running.service_destination(disk_cpu))));
    let identity = require(scheduler.prepare_thread());
    // Google startup constructs the larger owned libc ledger in a measured
    // 3.56 MiB temporary frame; retain the 2 MiB mapping headroom underneath it.
    let owner_stack_pages=crate::application_runtime::INITIAL_STACK_PAGES;
    let stack = Box::leak(Box::new(require(host.map_owned(require(frames.allocate(owner_stack_pages,1)),arch::memory::owned::Layout::Guarded))));
    let (bottom,top) = RetainedStack(stack).bounds();
    let mut random=[0u8;8];require(entropy(&mut random));
    let thread = require(arch::personality_tls::InitialThread::new(require(i32::try_from(identity.id().get())),bottom,top,4096,usize::from_le_bytes(random)));
    let tls = Box::leak(Box::new(require(unsafe {arch::personality_tls::Owner::construct(frames,
        prepared.tls,prepared.initialized(),&aluminos_libc_tcb_layout_v1,thread)})));
    let initial = Box::leak(Box::new(Initial {id:identity.id(),dispatcher:scheduler.current_id(),
        stack,tls}));
    if INITIAL.compare_exchange(ptr::null_mut(),initial,Ordering::Release,Ordering::Relaxed).is_err() {fatal();}
    let boot = Boot {diagnostic,nvme,disk_running,host,frames,prepared,roots:alloc::vec![config.root_der().to_vec()],
        device,inputs,route,endpoint,physical_pages,display,gpu,audio,running};
    let task = unsafe {Task::foreign(Entry {boot:Some(boot)},enter)};
    // Retain initial handle; terminal Exit never joins/drops its task or owners.
    let mut handle = require(scheduler.spawn_prepared(identity,Box::new(RetainedStack(stack)),Box::new(RetainedTls(tls)),task));
    drop(setup_mask);
    stage("dispatch");
    let mut home_services = crate::browser_smp::service(scheduler, frames);
    // Retain the DMA backing through reboot even if master-disable fails.
    let mut wifi = wifi.as_mut();
    loop {
        // Exactly one switch: Exit cannot be followed by another child in the
        // same scheduler batch. Terminal branch uses no Host/reap/fini calls.
        let observed=crate::browser_smp::epoch();
        let irq_observed=home_services.irq_observations();
        home_services.before_run();
        crate::smp_runtime::set_irq_observations(0, irq_observed);
        let result = require(scheduler.run(1));
        crate::smp_runtime::clear_irq_observations(0);
        if TERMINAL.load(Ordering::Acquire) {
            with_console(|c| {writeln!(c,"AluminOS: BROWSER terminal status={} owners=quarantined",STATUS.load(Ordering::Relaxed)).ok();c.drain().ok();});
            if let Some(device) = wifi.as_mut() {
                loop {
                    let _ = device.poll_association(host);
                    let _ = host.dispatch();
                    if crate::system_power::reboot_requested() {
                        crate::system_power::reset_machine();
                    }
                    core::hint::spin_loop();
                }
            }
            arch::halt();
        }
        if crate::browser_diagnostics::BrowserProfile::IdleCounters.selected() { crate::browser_idle::scheduler(host.now_ns(),result); }
        // Unexpected initial ThreadExit is observable through its genuine join.
        // These wrappers retain immortal stack/TLS mappings and have no unmap
        // destructor; scheduler frees only its metadata under its own mask.
        // This is not child reap and does not require dispatcher mapper admission.
        if let Some(exit) = require(scheduler.try_join(&mut handle)) {
            crate::browser_smp::detach_input();
            TERMINAL.store(true,Ordering::Release);
            with_console(|c| {writeln!(c,"AluminOS: BROWSER unexpected-owner-exit={} owners=quarantined",exit.0).ok();c.drain().ok();});
            arch::halt();
        }
        home_services.after_run();
        require(host.dispatch());
        if !crate::desktop_window::scanout_exclusive()
            && crate::acpi_guest::cached_power().is_some_and(|p| p.battery_flags.is_some())
        {
            crate::acpi_guest::power_reading(host);
        }
        if WIFI_QUIESCE_PENDING.load(Ordering::Acquire) {
            if let Some(radio) = wifi.take() {
                radio.quiesce(host);
            }
            WIFI_QUIESCE_PENDING.store(false, Ordering::Release);
        }
        if let Some(device) = wifi.as_mut() {
            match device.poll_association(host) {
                Ok(Some(aid)) => native_failure(format_args!("Wi-Fi associated aid={aid}")),
                Err(error) => native_failure(format_args!("Wi-Fi association failed={error:?} tx={:?}", device.management_status)),
                Ok(None) => {}
            }
            let scanning = device.poll_rescan(host).unwrap_or_else(|error| {
                native_failure(format_args!("Wi-Fi scan failed={error:?}")); false
            });
            if !scanning && let Some(request) = crate::shell_native::take_wifi_request() {
                let result = device.authenticate_selected(host, request.bssid);
                native_failure(format_args!("Wi-Fi authentication submitted={result:?}"));
                if result.is_ok() { device.profile = Some(request.profile); }
            }
        }
        if crate::browser_diagnostics::BrowserProfile::IdleCounters.selected() { crate::browser_idle::report(host.now_ns()); }
        if let RunResult::Idle {next_deadline} = result {
            // Host stall services clock/IRQ; repeat bounded intervals so native
            // event delivery stays live even without a scheduler deadline.
            // The AX211 RX ring currently has a polling owner. Network replies
            // can arrive while every application task is waiting for input.
            let next_deadline = if wifi.as_ref().is_some_and(|device| device.association.is_some() || device.scanning()) {
                // Keep >= 4 ms so CPU 0 can enter deep C10 (>= 3 ms threshold);
                // relax further to 10 ms under exclusive fullscreen scanout.
                let poll_ns = if crate::desktop_window::scanout_exclusive()
                    || crate::win64_runtime::status_summary().0
                {
                    10_000_000
                } else {
                    4_000_000
                };
                let receive_poll = host.now_ns().saturating_add(poll_ns);
                Some(next_deadline.map_or(receive_poll, |due| due.min(receive_poll)))
            } else { next_deadline };
            crate::browser_smp::primary_idle(observed,next_deadline,irq_observed);
        }
    }
    });
}

static LIVE_MAPPINGS: AtomicU64 = AtomicU64::new(0);
static MAPPED_PAGES: AtomicU64 = AtomicU64::new(0);
pub(crate) fn mapped_memory_bytes()->u64 {MAPPED_PAGES.load(Ordering::Relaxed)*4096}
pub(crate) fn mapping_metric(pages: u64, action: &str) {
    static MAPS: AtomicU64 = AtomicU64::new(0);
    match action {
        "map" => {LIVE_MAPPINGS.fetch_add(1,Ordering::Relaxed);MAPPED_PAGES.fetch_add(pages,Ordering::Relaxed);},
        "unmap" => {LIVE_MAPPINGS.fetch_sub(1,Ordering::Relaxed);MAPPED_PAGES.fetch_sub(pages,Ordering::Relaxed);},
        _ => (),
    }
    let count=if action=="map" {MAPS.fetch_add(1,Ordering::Relaxed)+1} else {MAPS.load(Ordering::Relaxed)};
    if action=="failed" || (crate::browser_diagnostics::verbose_diagnostics() && !crate::browser_diagnostics::measuring_memory() && action=="map" && count%1024==0) {
        native_failure(format_args!("owned-mapping action={action} requested-pages={pages} live={} pages={} maps={count}",
            LIVE_MAPPINGS.load(Ordering::Relaxed),MAPPED_PAGES.load(Ordering::Relaxed)));
    }
}

pub(crate) fn mapping_time(ns:u64) {
    static TOTAL:AtomicU64=AtomicU64::new(0);
    static COUNT:AtomicU64=AtomicU64::new(0);
    let total=TOTAL.fetch_add(ns,Ordering::Relaxed)+ns;
    let count=COUNT.fetch_add(1,Ordering::Relaxed)+1;
    if crate::browser_diagnostics::verbose_diagnostics() && !crate::browser_diagnostics::measuring_memory() && count%1024==0 {native_failure(format_args!("owned-mapping-time count={count} total-ns={total} last-ns={ns}"));}
}
