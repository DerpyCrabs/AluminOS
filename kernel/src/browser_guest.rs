//! Genuine Ladybird activation. All image/component owners remain quarantined forever.
use crate::{acpi_host::BootstrapHost, arch, board, boot_https, frame_owner::Frames,
    personality_backend::{AssignedComponentId, Backend, Hooks, NativeScheduler, PermissionPolicy},
    thread_runtime::ClockIrq};
use alloc::{boxed::Box, vec::Vec};
use crate::{browser_resources, browser_owner::{BrowserOwner, OwnerRuntime}, net_device::NativeNet, personality_threads};
use aluminos_acpi::Psci;
use aluminos_libc_thread_runtime::{NativeServices as ThreadServices, StackInfo};
use aluminos_scheduler::{Thread, ThreadId};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_libc_native_runtime::activation::{self, Allocator, Config, Principal, Startup, StatPolicy};
use aluminos_native_services::{self as native, Access, Permissions, Timestamp};
use aluminos_scheduler::{context, Exit, RunResult, Scheduler, Stack, Task, Tls};
use core::{cell::UnsafeCell, ffi::{c_char, c_void}, fmt::Write, pin::Pin, ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicI32, AtomicU64, Ordering}};

#[cfg(feature = "test-browser-google")]
const ANONYMOUS_ALLOCATIONS: usize = if cfg!(feature="test-browser-speedometer") {4096} else {8192};
#[cfg(not(feature = "test-browser-google"))]
const ANONYMOUS_ALLOCATIONS: usize = 1024;
type Runtime = activation::Runtime<Backend, 128, ANONYMOUS_ALLOCATIONS, 64>;
aluminos_libc_thread_runtime::export_threads!(THREADS, personality_threads::Backend, early_thread_fatal);
aluminos_libc_native_runtime::export_runtime!(RUNTIME, Backend, 128, ANONYMOUS_ALLOCATIONS, 64, early_runtime_fatal);

unsafe extern "C" {
    static __tls_start: u8;
    static __tls_file_end: u8;
    static __tls_end: u8;
    static __tls_alignment: u8;
    static __rela_start: u8;
    static __rela_end: u8;
    static __preinit_array_start: u8;
    static __preinit_array_end: u8;
    static __init_array_start: u8;
    static __init_array_end: u8;
    static __fini_array_start: u8;
    static __fini_array_end: u8;
}
/// Copy bounded startup metadata while the authentic Limine file is still mapped.
pub fn capture(file: &[u8], image: crate::boot_memory::Image, sections: [u64; 5])
    -> Result<arch::cxx_image::Prepared, arch::cxx_image::Error>
{
    use core::hint::black_box as address;
    arch::cxx_image::prepare(file, image, arch::cxx_image::Symbols {
        sections,
        tls: [address(&raw const __tls_start as u64), address(&raw const __tls_file_end as u64),
            address(&raw const __tls_end as u64), address(&raw const __tls_alignment as u64)],
        rela: [address(&raw const __rela_start as u64), address(&raw const __rela_end as u64)],
        callbacks: [[address(&raw const __preinit_array_start as u64), address(&raw const __preinit_array_end as u64)],
            [address(&raw const __init_array_start as u64), address(&raw const __init_array_end as u64)],
            [address(&raw const __fini_array_start as u64), address(&raw const __fini_array_end as u64)]],
    })
}

struct Services {
    host: &'static BootstrapHost,
    #[cfg(not(feature="native-x86-kvm-wall-clock"))] clock: board::network::Clock,
    #[cfg(feature="native-x86-kvm-wall-clock")] clock: board::network::FreshClock,
    psci: aluminos_acpi::Psci,
    console: UnsafeCell<board::Console>,
    console_busy: AtomicBool,
}
static SERVICES: AtomicPtr<Services> = AtomicPtr::new(ptr::null_mut());
fn services() -> Option<&'static Services> {
    // SAFETY: published only once from Box::leak; never removed or freed.
    unsafe { SERVICES.load(Ordering::Acquire).as_ref() }
}
#[cfg(any(feature="test-browser-audio",feature="test-browser-nvidia"))]
pub(crate) fn audio_thread_identity()->Option<(ThreadId,bool)> {
    if !context_ok() || arch::runtime::current_cpu_index()!=Some(0){return None;}
    let id=current_scheduler().current_id();Some((id,id==initial().id))
}
fn context_ok() -> bool {
    #[cfg(feature="test-browser-smp")]
    if arch::runtime::current_cpu_index().is_some_and(|cpu|cpu!=0) {
        return crate::component_runtime::native_threads_allowed()
            && !TERMINAL.load(Ordering::Acquire) && crate::browser_smp::admitted();
    }
    crate::component_runtime::native_threads_allowed()
        && !TERMINAL.load(Ordering::Acquire)
        && arch::interrupt::is_foreground_context()
        && services().is_some_and(|s| s.host.foreground_available())
}

fn with_console(f: impl FnOnce(&mut board::Console)) -> bool {
    // A local successor must never spin behind a preempted serial writer.
    arch::runtime::with_local_interrupts_masked(|| {
    let Some(s) = services() else { return false; };
    if s.console_busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        #[cfg(feature="test-worker-panic")]
        if RESPONSE_CONSOLE_ACTIVE.load(Ordering::Acquire)
            && arch::runtime::current_cpu_index()==Some(0) {
            RESPONSE_CONSOLE_CONTENDED.store(true,Ordering::Release);
        }
        return false;
    }
    // SAFETY: sole retained console owner; this atomic excludes every mutable
    // access. No C++ callback or scheduler operation occurs in these closures.
    f(unsafe { &mut *s.console.get() });
    s.console_busy.store(false, Ordering::Release);
    true
    })
}
fn fatal() -> ! {
    with_console(|c| {
        writeln!(c, "AluminOS: BROWSER fatal (acceptance unavailable)").ok();
        writeln!(c, "AluminOS: TEST FAIL").ok();
        c.drain().ok();
    });
    match services() { Some(s) => board::exit(false, s.psci), None => arch::halt() }
}
fn boundary_fatal(name: &str) -> ! {
    // No Host/context/scheduler access: this also works after Host poison.
    with_console(|c| { writeln!(c, "AluminOS: browser-fatal boundary={name}").ok(); });
    fatal()
}
pub(crate) fn native_failure(args: core::fmt::Arguments<'_>) {
    #[cfg(feature="test-smp-foreign")]
    { crate::smp_foreign::diagnostic(args); return; }
    // Diagnostic only. In particular, do not query Host health or task state.
    native_observation(args);
}
/// A deduplicating observer may advance its cache only after the record was
/// written. Console contention must leave the observation eligible for retry.
pub(crate) fn native_observation(args: core::fmt::Arguments<'_>)->bool {
    let mut written=false;
    with_console(|c| {written=writeln!(c,"AluminOS: browser-native {args}").is_ok();});
    written
}
/// Measurement records must not use the try-only emergency diagnostic path.
/// Timestamp arguments are captured before acquiring the console. The existing
/// foreground exclusion waits for bounded serial writers, never foreign code.
#[cfg(feature="test-input-latency")]
pub(crate) fn latency_record(args: core::fmt::Arguments<'_>) {
    let mut failed=false;
    foreground_console(|c| {failed=writeln!(c,"AluminOS: browser-native {args}").is_err();});
    if failed {fatal();}
}
#[cfg(feature="test-browser-nvidia")]
pub(crate) fn audio_record(args: core::fmt::Arguments<'_>) {
    foreground_console(|c| {writeln!(c,"AluminOS: AUDIO HDA {args}").expect("audio evidence serial");});
}
extern "C" fn early_thread_fatal() -> ! {
    #[cfg(feature="test-smp-foreign")] { crate::smp_foreign::fatal(); }
    boundary_fatal("thread-exports")
}
extern "C" fn early_runtime_fatal() -> ! {
    #[cfg(feature="test-smp-foreign")] { crate::smp_foreign::fatal(); }
    boundary_fatal("libc-exports")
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
        #[cfg(feature="test-smp-browser-owner")]
        crate::browser_smp_probe::stdout_contended();
        core::hint::spin_loop();
    }
}
/// Diagnostic entry archive calls this synchronous scalar hook on the owner.
#[cfg(feature="test-deadline-trace")]
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_deadline_phase_v1(active:u32) {
    if !context_ok() || arch::runtime::current_cpu_index()!=Some(0) || active>2 {fatal();}
    if active==2 {native_failure(format_args!("DEADLINE-TRACE READY"));return;}
    crate::deadline_trace::phase(active==1,services().unwrap_or_else(||fatal()).host.now_ns());
}
#[cfg(feature="test-browser-mesa")]
pub(crate) fn mesa_output(bytes:&[u8]) {output(bytes)}
#[cfg(feature="test-browser-mesa")]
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
#[cfg(feature="test-smp-browser-owner")]
pub(crate) fn smp_hold_console(f:impl FnOnce()) {
    let mut f=Some(f);foreground_console(|_|f.take().expect("single console acquisition")());
}
pub(crate) fn response_diagnostic(completion: &aluminos_browser_services::Completion) {
    use aluminos_browser_services::Completion;
    if matches!(completion, Completion::Body { .. }) && !crate::browser_diagnostics::verbose_diagnostics() {
        return;
    }
    foreground_console(|c| {
        match completion {
            Completion::Headers { cpp, status, fields, .. } => {
                writeln!(c, "AluminOS: browser-response id={cpp} headers={status} fields={}", fields.len()).ok();
            }
            Completion::Body { cpp, bytes } => {
                writeln!(c, "AluminOS: browser-response id={cpp} bytes={}", bytes.len()).ok();
            }
            Completion::Finish { cpp, error } => {
                writeln!(c, "AluminOS: browser-response id={cpp} finish={error}").ok();
            }
        }
    });
}
#[cfg(feature="test-browser-smp")]
pub(crate) fn native_response_diagnostic(cpp: u64, output: &aluminos_http::worker::Output) {
    use aluminos_http::worker::{Output, Data};
    if matches!(output, Output::Data(Data::Body(_))) && !crate::browser_diagnostics::verbose_diagnostics() {
        return;
    }
    #[cfg(feature="test-worker-panic")]
    let probe=cpp==1 && matches!(output,Output::Data(Data::Headers{..}));
    #[cfg(feature="test-worker-panic")]
    if probe {
        if !response_console_wait(&RESPONSE_CONSOLE_HELD){fatal();}
        RESPONSE_CONSOLE_ACTIVE.store(true,Ordering::Release);
    }
    let mut written=false;
    // Borrow the retained native output without constructing/copying a foreign
    // Completion. A normal response record is required by the lifecycle gate.
    foreground_console(|c| match output {
        Output::Data(Data::Headers { status, fields }) => { written=writeln!(c, "AluminOS: browser-response id={cpp} headers={status} fields={}", fields.len()).is_ok(); }
        Output::Data(Data::Body(bytes)) => { written=writeln!(c, "AluminOS: browser-response id={cpp} bytes={}", bytes.len()).is_ok(); }
        Output::Terminal(terminal) => {
            written=writeln!(c, "AluminOS: browser-response id={cpp} finish={}", crate::browser_http::terminal_error(terminal)).is_ok(); }
    });
    #[cfg(feature="test-worker-panic")]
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
#[cfg(feature="test-worker-panic")]
static RESPONSE_CONSOLE_HELD:AtomicBool=AtomicBool::new(false);
#[cfg(feature="test-worker-panic")]
static RESPONSE_CONSOLE_ACTIVE:AtomicBool=AtomicBool::new(false);
#[cfg(feature="test-worker-panic")]
static RESPONSE_CONSOLE_CONTENDED:AtomicBool=AtomicBool::new(false);
#[cfg(feature="test-worker-panic")]
static RESPONSE_CONSOLE_RELEASED:AtomicBool=AtomicBool::new(false);
#[cfg(feature="test-worker-panic")]
fn response_console_wait(flag:&AtomicBool)->bool {
    for _ in 0..100_000_000 {
        if flag.load(Ordering::Acquire){return true;}
        core::hint::spin_loop();
    }
    false
}
#[cfg(feature="test-worker-panic")]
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
#[cfg(feature="native-x86-kvm-wall-clock")]
static CLOCK_CADENCE:arch::wall_clock::Cadence=arch::wall_clock::Cadence::new();
fn wall() -> native::Result<Timestamp> {
    if !context_ok() { return Err(native::Error::Denied); }
    let s = services().ok_or(native::Error::Denied)?;
    #[cfg(feature="native-x86-kvm-wall-clock")]
    let (seconds,nanos) = {
        // sample() has returned and released the source guard/mask. Only
        // copied scalars reach console exclusion; no HostState/foreign call.
        let (sample,origin)=s.clock.fresh_sample().ok_or(native::Error::TimedOut)?;
        let elapsed=sample.paired_ns.checked_sub(origin).ok_or(native::Error::TimedOut)?;
        let reason=CLOCK_CADENCE.due(elapsed);
        if reason!=0 {
            // A peer CPU may own the console; foreground_console arbitrates
            // bounded scalar output after the pairing source has been released.
            let mut failed=false;
            foreground_console(|c| {failed=writeln!(c,"AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns={} paired-ns={} received-ns={} origin-ns={} reason={}",sample.unix_ns,sample.paired_ns,sample.received_ns,origin,reason).is_err();});
            if failed {boundary_fatal("clock-console-write");}
        }
        (sample.unix_ns/1_000_000_000,(sample.unix_ns%1_000_000_000)as u32)
    };
    #[cfg(not(feature="native-x86-kvm-wall-clock"))]
    let (seconds, nanos) = s.clock.read(s.host.now_ns()).ok_or(native::Error::TimedOut)?;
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
    fn aluminos_browser_entry_v1_start(url: *const u8, length: usize, width: u32, height: u32, view_id: u64) -> u32;
    fn aluminos_browser_entry_v1_pump(count: u32) -> u32;
    #[cfg(all(feature="test-browser-google",aluminos_entry_observer))]
    fn aluminos_browser_entry_v1_observe(kind:u32, output:*mut u8, capacity:usize, written:*mut usize)->u32;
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
        with_console(|c| { writeln!(c, "AluminOS: browser-required error={error:?} at={location}").ok(); });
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
    #[cfg(not(feature="test-browser-smp"))]
    scheduler: &'static NativeScheduler,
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
    #[cfg(feature="test-browser-smp")]
    { crate::browser_smp::homes().into() }
    #[cfg(not(feature="test-browser-smp"))]
    { initial().scheduler.into() }
}
fn current_scheduler()->&'static NativeScheduler {require(scheduler_access().current())}
fn children()->Option<&'static personality_threads::Backend>{
    // SAFETY: complete immutable backend is published once and retained forever.
    unsafe { CHILDREN.load(Ordering::Acquire).as_ref() }
}
#[cfg(feature="test-browser-smp")]
pub(crate) fn smp_fatal()->!{fatal()}
#[cfg(feature="test-browser-smp")]
pub(crate) fn smp_log(args:core::fmt::Arguments<'_>){foreground_console(|c|{writeln!(c,"{args}").ok();});}
#[cfg(feature="test-browser-smp")]
pub(crate) fn smp_drain(){if let Some(children)=children(){require(children.drain_ready());}}
#[cfg(feature="test-browser-smp")]
pub(crate) fn smp_reap()->usize{children().map_or(0,|children|require(children.reap()))}
#[cfg(feature="test-worker-panic")]
pub(crate) fn smp_thread_entry(id:aluminos_scheduler::ThreadId,tcb:usize){
    let home=arch::runtime::current_cpu_index().unwrap_or_else(||fatal());
    if home==0||current_scheduler().current_id()!=id{fatal();}
    require(aluminos_libc_thread_runtime::NativeServices::validate_current_tcb(children().unwrap_or_else(||fatal()),tcb));
    smp_log(format_args!("AluminOS: SMP-PTHREAD ENTRY phase={} home={home} id={} tcb={tcb:#x} tls=validated",if crate::worker_panic::probe_done(){"browser"}else{"fixture"},id.get()));
}
fn mapping_stack() -> Option<StackInfo> {
    if !context_ok() { return None; }
    let i = initial();
    #[cfg(feature="test-browser-smp")]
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
                THREADS.get().visit_pending_children(|id,home,live,prepared,handle,stack| {
                    foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-child id={} home={home} live={live} prepared={prepared} handle={handle} stack={:#x} bytes={}",id.get(),stack.base,stack.size).ok();});
                });
                fatal();
            }
        }
    }
}
fn terminate_component(status:i32) -> ! {
    // Called only from a registered foreign task, with no guard or owned local.
    // run(1) ensures no second component task executes after this switch.
    #[cfg(feature="test-browser-smp")]
    crate::browser_smp::detach_input();
    STATUS.store(status, Ordering::Relaxed);
    TERMINAL.store(true, Ordering::Release);
    unsafe { current_scheduler().exit(Exit(status as usize)) }
}
#[derive(Debug)]
struct TlsClock;
impl aluminos_tls::TimeSource for TlsClock {
    fn unix_time(&self) -> Option<u64> { wall().ok().and_then(|t| u64::try_from(t.seconds).ok()) }
}
#[derive(Debug)]
struct TlsEntropy;
impl aluminos_tls::Entropy for TlsEntropy {
    fn fill(&self, bytes:&mut [u8]) -> Result<(),aluminos_tls::EntropyError> {
        entropy(bytes).map_err(|_|aluminos_tls::EntropyError)
    }
}
static TLS_CLOCK:TlsClock = TlsClock;
static TLS_ENTROPY:TlsEntropy = TlsEntropy;
static TLS_RUNTIME:aluminos_tls::Runtime = aluminos_tls::Runtime::new(&TLS_ENTROPY);

pub const INITIAL_URL: &str = if cfg!(feature="test-browser-ext4") {
    "https://aluminos.test/ext4-profile"
} else if cfg!(feature="test-browser-fixture") {
    "https://aluminos.test/browser"
} else if cfg!(feature="test-browser-desktop-media") {
    "https://aluminos.test/desktop"
} else if cfg!(feature="test-browser-shell-input") {
    "https://aluminos.test/shell-input"
} else if cfg!(feature="test-browser-audio") {
    "https://aluminos.test/native-audio"
} else if cfg!(feature="test-browser-derp-root") {
    "https://aluminos.test/"
} else if cfg!(feature="test-browser-derp") {
    "https://aluminos.test/desktop"
} else if cfg!(feature="test-input-latency") {
    "https://aluminos.test/input-latency"
} else if cfg!(feature="test-page-load") {
    "https://aluminos.test/page-load-blank"
} else if cfg!(feature="test-browser-speedometer") {
    "https://aluminos.test/speedometer/"
} else if cfg!(feature="test-browser-google") {
    "https://www.google.com/"
} else { "https://aluminos.test/browser" };
static SHUTDOWN_REQUESTED:AtomicBool=AtomicBool::new(false);
pub(crate) fn request_shutdown(){SHUTDOWN_REQUESTED.store(true,Ordering::Release);}

struct Boot {
    #[cfg(feature="native-browser-storage")] disk_running:crate::ext4_mount::Running,
    #[cfg(feature="native-browser-storage")] disk_channel: &'static crate::ext4_channel::Channel<'static>,
    #[cfg(feature="native-browser-storage")] disk_clients: &'static crate::personality_backend::NativeSchedulerAccess,
    host: &'static BootstrapHost, frames: &'static Frames,
    prepared: &'static arch::cxx_image::Prepared,
    resources: &'static [u8], roots: Vec<Vec<u8>>,
    device: NativeNet, inputs:[crate::input_device::NativeInput;2], route: aluminos_network::Config, endpoint: aluminos_network::Endpoint,
    physical_pages:u64,
    display: Box<dyn aluminos_display::Display>,
    #[cfg(feature="test-browser-mesa")] gpu:Box<crate::nvidia_probe::RetainedDisplay>,
    #[cfg(feature="test-browser-audio")] audio:aluminos_virtio::sound::Driver<crate::virtio_device::Backend>,
    #[cfg(feature="test-browser-smp")] running:arch::smp::Running,
}
struct Entry { boot: Option<Boot> }
struct Started {
    #[cfg(feature="native-browser-storage")] disk_running:crate::ext4_mount::Running,
    #[cfg(feature="test-mapping-benchmark")]
    backend: &'static Backend,
    runtime: &'static Runtime,
    preinit: &'static [unsafe extern "C" fn()],
    init: &'static [unsafe extern "C" fn()],
    owner: &'static BrowserOwner,
    #[cfg(feature="test-browser-smp")] running:arch::smp::Running,
}
// Finish native setup before any foreign callback or abandonable execution.
// Persistent filesystem calls may wait; they protect their own short mutations.
fn setup(boot: Boot) -> Started {
    let Boot {#[cfg(feature="native-browser-storage")] disk_running,#[cfg(feature="native-browser-storage")] disk_channel,#[cfg(feature="native-browser-storage")] disk_clients,host,frames,prepared,resources,roots,mut device,mut inputs,route,endpoint,physical_pages,display,#[cfg(feature="test-browser-mesa")] gpu,#[cfg(feature="test-browser-audio")] audio,#[cfg(feature="test-browser-smp")] running} = boot;
    let _mask = Mask::new(host);
    if !current_stack_admitted() {
        native_failure(format_args!("startup-stack rejected bounds={:?} sp={:#x}", mapping_stack(), context::stack_pointer()));
        fatal();
    }
    #[cfg(feature="test-browser-audio")] crate::browser_audio::install(host,audio);
    stage("resources");
    #[cfg(feature="test-browser-smp")]
    if crate::browser_smp::homes().cpu_count()>2 {
        let destination=require(running.service_destination(2));
        let (home,intid)=require(device.prepare_irq(destination,frames));
        with_console(|c| { writeln!(c,"AluminOS: NET-IRQ ROUTE-READY home={home} intid={intid} source=enabled").ok(); });
        for (index,input) in inputs.iter_mut().enumerate() {
            let (home,intid)=require(input.prepare_irq());
            with_console(|c| {writeln!(c,"AluminOS: INPUT-IRQ ROUTE-READY device={index} home={home} intid={intid} source=enabled").ok();});
        }
    }
    #[cfg(feature="test-browser-smp")]
    let input_irqs=inputs.each_ref().map(|input|input.irq());
    let permissions = Permissions {read:true,write:true,execute:true};
    let mut backend = require(unsafe {Backend::new(host,frames,scheduler_access(),
        require(AssignedComponentId::new(1)), PermissionPolicy {root:permissions,
            maximum_created:permissions,allow_create:true},isize::MAX as usize,
        Hooks {is_current_context:context_ok,entropy,wall,output,diagnostic:output,fatal:backend_fatal})});
    require(unsafe {backend.configure_vm(crate::personality_backend::VmAdmission {
        current_stack:current_stack_admitted, anonymous:true})});
    #[cfg(feature="native-browser-storage")]
    require(backend.install_ext4(crate::ext4_native::Mount::new(disk_channel,disk_clients,1,1000,1000,permissions)));
    #[cfg(not(feature="native-browser-storage"))]
    {
    let entries = require(aluminos_filesystem::archive::parse(resources,resources.len()/512,isize::MAX as usize));
    let files:Vec<_> = entries.iter().map(|file| crate::personality_backend::ResourceFile {path:file.path().as_bytes(),data:file.bytes()}).collect();
    require(backend.install_resources(&files));
    drop(files); drop(entries);
    }
    // Persistent root lookup during Runtime construction can wait for its owner.
    // Backend methods protect only their own allocator/registry mutations.
    #[cfg(feature="native-browser-storage")]
    drop(_mask);
    let backend: &'static Backend = Box::leak(Box::new(backend));
    let (preinit,init,fini) = unsafe {(require(prepared.preinit()),require(prepared.init()),require(prepared.fini()))};
    let argument = Box::leak(Box::new(*b"/bin/Ladybird\0"));
    let argv = Box::leak(Box::new([argument.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]));
    #[cfg(not(feature="native-browser-storage"))]
    let envp = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
    #[cfg(feature="native-browser-storage")]
    let envp = {
        let root=Box::leak(Box::new(*b"ALUMINOS_PROFILE_ROOT=/home/browser/profiles\0"));
        Box::leak(Box::new([root.as_mut_ptr().cast::<c_char>(),ptr::null_mut()]))
    };
    let streams = [Some((require(backend.empty_input()),Access::Read)),
        Some((require(backend.diagnostic_sink()),Access::Write)),
        Some((require(backend.diagnostic_sink()),Access::Write))];
    let runtime: &'static Runtime = Box::leak(Box::new(require(unsafe {Runtime::new(backend,Config {
        startup:Startup {argc:1,argv:argv.as_mut_ptr(),envc:usize::from(cfg!(feature="native-browser-storage")),envp:envp.as_mut_ptr()},cwd:b"/",fini,
        allocator:Allocator {allocate:aluminos_personality_path_allocate,free:aluminos_personality_path_free},
        stat:StatPolicy {volumes: if cfg!(feature="native-browser-storage") {
            &[aluminos_libc_native_runtime::activation::StorageDevice{storage:0,device:1},aluminos_libc_native_runtime::activation::StorageDevice{storage:1,device:2}]
        } else {&[aluminos_libc_native_runtime::activation::StorageDevice { storage: 0, device: 1 }]},principal:Principal {uid:if cfg!(feature="native-browser-storage"){1000}else{0},gid:if cfg!(feature="native-browser-storage"){1000}else{0}},block_size:4096,
            read_mode:0o400,write_mode:0o200,execute_mode:0o100,diagnostic_device:2},
    },streams)})));
    require(runtime.configure_browser(aluminos_libc_native_runtime::browser::BrowserConfig {
        executable_path:b"/bin/Ladybird",hostname:b"aluminos",clock_ticks_per_second:CLOCK_TICKS_PER_SECOND,physical_pages}));
    require(RUNTIME.install(runtime));
    #[cfg(feature="native-browser-storage")]
    with_console(|c| {writeln!(c,"AluminOS: EXT4 browser root=mounted profile=/home/browser/profiles").ok();});
    // Initial task is already executing, but cannot invoke libc until registry
    // publication completes here; parent owns its actual identity and owners.
    let assigned = require(unsafe {backend.register_task(initial().id,b"Ladybird",true)});
    require(unsafe {runtime.register_tcb(initial().tls.tcb_pointer() as *mut c_void,assigned)});
    // General browser workers use independent homes. Device services must
    // publish work to their explicit owner, never pin the whole browser here.
    let reserved_workers=alloc::vec![current_scheduler().target().cpu().unwrap_or(0)];
    let children: &'static personality_threads::Backend = Box::leak(Box::new(require(unsafe {
        personality_threads::Backend::new(host,frames,scheduler_access(),backend,prepared.tls,
            prepared.initialized(),&aluminos_libc_tcb_layout_v1,
            &reserved_workers,personality_threads::Hooks {
                is_current_context:context_ok, entropy, register_tcb, unregister_tcb,
                mapping_stack,terminate_component,fatal:thread_fatal,fatal_reason:boundary_fatal})
    })));
    require(unsafe {children.register_initial(initial().id,initial().stack,initial().tls)});
    if CHILDREN.compare_exchange(ptr::null_mut(),children as *const _ as *mut _,Ordering::Release,Ordering::Relaxed).is_err() {fatal();}
    require(THREADS.install(children));
    #[cfg(feature="test-browser-audio")] crate::browser_audio::probe_engine_guard();
    stage("browser-owner");
    let route = crate::browser_services::network_config(route);
    #[cfg(not(feature="test-browser-smp"))]
    let network = require(aluminos_network::Network::new(route,&mut device,host.now_ns()/1_000_000));
    #[cfg(feature="test-browser-smp")]
    let http = require(crate::browser_http::Channel::launch(host, device, route,
        require(crate::thread_affinity::Placement::new(crate::browser_smp::homes().cpu_count(),
            current_scheduler().target().cpu().unwrap_or(0)).ok_or("HTTP placement")).worker(1),
        require(services().unwrap().clock.read(host.now_ns()).ok_or("HTTP clock")).0));
    #[cfg(feature="test-browser-mesa")]
    let (desktop_width,desktop_height)=(display.info().width(),display.info().height());
    #[cfg(not(feature="test-browser-mesa"))]
    let (desktop_width,desktop_height)=(1024,768);
    let mut desktop = require(aluminos_desktop::Desktop::new(desktop_width,desktop_height));
    #[cfg(feature="test-browser-mesa")]
    require(desktop.configure_outputs(require(crate::browser_gpu::output_layout(&gpu)).outputs()));
    #[cfg(feature="test-browser-mesa")]
    for (index,rect) in desktop.output_layout().outputs().iter().enumerate() {
        native_failure(format_args!("gpu-output index={index} x={} y={} width={} height={}",rect.x,rect.y,rect.width,rect.height));
        let (display,head,mode)=require(gpu.render_output_mode(index));
        native_failure(format_args!("gpu-output-mode index={index} display={display:#x} head={head} width={} height={} refresh-millihz={} pixel-clock-hz={} htotal={} vtotal={}",
            mode.width,mode.height,require(mode.refresh_millihz().ok_or("display refresh")),mode.pixel_clock_hz,mode.htotal,mode.vtotal));
    }
    #[cfg(feature="test-browser-mesa")]
    let (initial_width,initial_height)={let mode=require(gpu.render_scanout_surface());(mode.width,mode.height)};
    #[cfg(not(feature="test-browser-mesa"))]
    let (initial_width,initial_height)=(desktop_width,desktop_height);
    let window = require(desktop.add_window(if cfg!(feature="test-browser-scanout") { aluminos_scene::Rect {x:0,y:0,width:1024,height:768} }
        else { aluminos_scene::Rect {x:32,y:32,width:initial_width.saturating_sub(64),height:initial_height.saturating_sub(64)} },
        aluminos_scene::Color::rgba(240,240,240,255)));
    require(desktop.set_resizable(window,!cfg!(feature="test-browser-scanout")));
    #[cfg(not(feature="test-browser-mesa"))]
    let output = require(aluminos_scene::Frame::new_with_format(1024,768,4096,aluminos_scene::PixelFormat::Bgra8Premultiplied));
    let owner: &'static BrowserOwner = Box::leak(Box::new(unsafe {BrowserOwner::new(host,frames,
        scheduler_access(),initial().id,crate::browser_owner::Hooks {context:context_ok,fatal:owner_fatal}, inputs,
        crate::browser_services::Inputs {
            #[cfg(not(feature="test-browser-smp"))] network,
            #[cfg(not(feature="test-browser-smp"))] device,
            #[cfg(feature="test-browser-smp")] http: http.clone(),
            route:aluminos_http::client::Route {server_name:"aluminos.test".into(),authority:b"aluminos.test".to_vec(),endpoint},
            roots,time:&TLS_CLOCK,entropy:&TLS_RUNTIME,
            limits:crate::browser_services::limits(),
            desktop,window,view_id:1,#[cfg(not(feature="test-browser-mesa"))] output,display,
            #[cfg(feature="test-browser-mesa")] gpu:Some(gpu),
            #[cfg(feature="test-smp-browser-owner")] callbacks:crate::browser_http_probe::callbacks(),
            #[cfg(not(feature="test-smp-browser-owner"))] callbacks:crate::browser_services::Callbacks {
                headers:aluminos_browser_v1_response_headers,chunk:aluminos_browser_v1_response_chunk,
                finish:aluminos_browser_v1_response_finish}})}));
    // Foreign application tasks use available memory beyond the inline slots;
    // native HTTP completion reservations remain separate and bounded.
    let queue = Box::leak(Box::new(OwnerRuntime::with_memory_backed_foreign_capacity(owner,
        { #[cfg(feature="test-browser-smp")] { crate::browser_http::RESERVATION }
          #[cfg(not(feature="test-browser-smp"))] { 0 } })));

    unsafe {owner.activate(queue)};
    #[cfg(feature="test-browser-smp")]
    http.attach(owner);
    #[cfg(feature="test-browser-smp")]
    if let [Some(keyboard),Some(pointer)]=input_irqs {
        crate::browser_smp::attach_input(owner,[keyboard,pointer]);
    }
    Started {runtime,preinit,init,owner,
        #[cfg(feature="native-browser-storage")] disk_running,
        #[cfg(feature="test-browser-smp")] running,
        #[cfg(feature="test-mapping-benchmark")] backend}
}
fn initialize_libc(started:&Started){
    started.owner.assert_owner();
    stage("publish-tls");
    let tls = initial().tls;
    if unsafe {context::thread_pointer()} != tls.thread_pointer()
        || unsafe {aluminos_libc_publish_initial_tls_v1(tls.tcb_pointer() as *mut c_void,tls.canary())} != 0 {fatal();}
    stage("constructors");
    require(unsafe {started.runtime.initialize(started.preinit,started.init)});
}
unsafe fn enter(pointer:*mut Entry,_thread:&dyn Thread) -> ! {
    // Move all owned startup inputs out of scheduler-retained storage. setup
    // consumes/drops every temporary before returning; only immortal refs remain.
    let started = setup(unsafe {(*pointer).boot.take()}.unwrap_or_else(||fatal()));
    #[cfg(feature="test-mapping-benchmark")]
    {
        let services = services().unwrap_or_else(||fatal());
        let _mask = Mask::new(services.host);
        #[cfg(feature="test-owner-ledger")]
        let result = crate::owner_ledger_smoke::run(started.backend, RUNTIME.get(), |args| {
            with_console(|c| { writeln!(c, "{args}").ok(); });
        });
        #[cfg(all(feature="test-memory-compare",not(feature="test-owner-ledger")))]
        let result = crate::memory_compare::run(started.backend, services.host, |args| {
            with_console(|c| { writeln!(c, "{args}").ok(); });
        });
        #[cfg(not(any(feature="test-memory-compare",feature="test-owner-ledger")))]
        let result = {
        let result = crate::mapping_benchmark::run(started.backend, services.host, |args| {
            with_console(|c| { writeln!(c, "{args}").ok(); });
        });
        mapping_profile_report();
        let result=result.and_then(|()| crate::memory_primitives::run(started.backend, services.host, |args| {
            with_console(|c| { writeln!(c, "{args}").ok(); });
        }));
        let result=result.and_then(|()| crate::memory_fill::run(started.backend, services.host, |args| {
            with_console(|c| { writeln!(c, "{args}").ok(); });
        }));
        result
        };
        #[cfg(feature="test-browser-smp")]
        {
            drop(_mask);
            if result.is_err(){fatal();}
            initialize_libc(&started);
            crate::browser_smp_probe::exercise(started.owner);
            started.owner.shutdown();
            started.owner.probe_runtime().request_quit();
            let shutdown_started = services.host.now_ns();
            while !started.owner.retire_http_after_quit() {
                if services.host.now_ns().saturating_sub(shutdown_started) > 5_000_000_000 { smp_log(format_args!("AluminOS: SMP-HTTP-SHUTDOWN FAIL retirement")); fatal(); }
                current_scheduler().yield_now();
            }
            smp_log(format_args!("AluminOS: SMP-HTTP-SHUTDOWN PASS requests=0 callbacks=0 captures=retired source=retired worker=finished"));
            crate::browser_smp::stop_joined();
            with_console(|c|require(started.running.finish(c)));
        }
        with_console(|c| {
            writeln!(c, "AluminOS: {} {}", if cfg!(feature="test-owner-ledger") {"OWNER-LEDGER"} else if cfg!(feature="test-memory-compare") {"MEMORY-COMPARE"} else {"MAPPING-BENCHMARK"}, if result.is_ok() {"PASS"} else {"FAIL"}).ok();
            writeln!(c, "AluminOS: TEST {}", if result.is_ok() {"PASS"} else {"FAIL"}).ok();
            c.drain().ok();
        });
        board::exit(result.is_ok(), services.psci);
    }
    initialize_libc(&started);
    #[cfg(feature="test-worker-panic")]
    {
        // SAFETY: initialized owner mlibc TCB with no mask or service borrow.
        // The unchanged fixture retains records until all public pthread_join
        // calls finish; trusted callbacks never unwind through the C ABI.
        let report=require(unsafe{aluminos_libc_thread_runtime::smp_probe::run(crate::worker_panic::probe_cpu,smp_fatal,
            crate::worker_panic::probe_drive,crate::worker_panic::probe_work,
            aluminos_libc_thread_runtime::smp_probe::Expected{owner:0,homes:[1,2,3,1],outcomes:[0,42,0,0],console:None})});
        crate::worker_panic::report_pthreads(report);
    }
    stage("entry");
    crate::copy_profile::enable();
    let url = INITIAL_URL.as_bytes();
    #[cfg(feature="test-browser-mesa")]
    let (width,height)=require(started.owner.state(|state|state.initial_viewport()));
    #[cfg(not(feature="test-browser-mesa"))]
    let (width,height) = if cfg!(feature="test-browser-scanout") { (1024,732) } else { (960,668) };
    let result = unsafe {aluminos_browser_entry_v1_start(url.as_ptr(),url.len(),width,height,1)};
    foreground_console(|c| {writeln!(c,"AluminOS: BROWSER entry-result={result} startup=ready").ok();});
    if result != 0 {terminate_component(result as i32);}
    #[cfg(feature="test-browser-shell")]
    crate::shell_native::start();
    stage("pump");
    let mut next_copy_profile = 0u64;
    // Explicit lifecycle qualification only; ordinary desktop builds never
    // stop themselves. Keep the engine alive to observe compositor retirement.
    #[cfg(feature="test-browser-mesa-stop")]
    started.owner.schedule_compositor_stop_qualification();

    #[cfg(all(feature="test-browser-google",aluminos_entry_observer))]
    let (observation, mut next_observation, mut observed_done) = {
        let _mask=Mask::new(services().unwrap_or_else(||fatal()).host);
        (Box::leak(alloc::vec![0u8;1024*1024].into_boxed_slice()),0u64,false)
    };
    loop {
        // Reap off departed child stacks, on the authentic initial owner stack.
        require(THREADS.get().reap());
        if SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
            native_failure(format_args!("system-shutdown requested"));
            unsafe extern "C" {fn aluminos_browser_entry_v1_close()->u32;}
            if unsafe {aluminos_browser_entry_v1_close()}!=0 {fatal();}
            foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-producers joined").ok();});
            #[cfg(feature="test-browser-smp")]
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
            wait_for_departed_children();
            foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-children joined").ok();});
            unsafe extern "C" {fn aluminos_libc_v1_Fini();}
            unsafe {aluminos_libc_v1_Fini();}
            foreground_console(|c| {writeln!(c,"AluminOS: browser-native shutdown-finalizers completed").ok();});
            wait_for_departed_children();
            #[cfg(feature="native-browser-storage")]
            {
                // SAFETY: entry and finalizers are finished, all children have
                // joined, and this terminal path never reenters libc. Release
                // cwd and process descriptors before draining native closes.
                require(unsafe {RUNTIME.get().retire_files()});
                let stats=require(started.disk_running.stop_from_thread(services().unwrap().host,current_scheduler()));
                native_failure(format_args!("ext4-shutdown completed handles=0 requests=0 dirty=0 device-writes={} flushes={}",stats.device_writes,stats.flushes));
            }
            #[cfg(feature="test-browser-smp")]
            {crate::browser_smp::stop_joined();with_console(|c|require(started.running.finish(c)));}
            native_failure(format_args!("system-shutdown completed"));
            arch::halt();
        }
        #[cfg(feature="test-browser-mesa-stop")]
        if started.owner.compositor_stopped() {
            started.owner.dispatch_after_browser_shutdown();
            continue;
        }
        let before = services().unwrap_or_else(||fatal()).host.now_ns();
        let result = unsafe {aluminos_browser_entry_v1_pump(1)};
        #[cfg(feature="test-browser-mesa-stop")]
        if started.owner.compositor_stopped() {continue;}
        #[cfg(feature="test-browser-shell")]
        crate::shell_native::tick();
        let elapsed = services().unwrap_or_else(||fatal()).host.now_ns().saturating_sub(before);
        if crate::copy_profile::ENABLED && before >= next_copy_profile {
            next_copy_profile = before.saturating_add(5_000_000_000);
            crate::copy_profile::snapshot(|counts| {
                with_console(|c| { writeln!(c,"AluminOS: COPY-PROFILE ns={before} counts={counts:?}").ok(); });
            });
        }
        if elapsed > 100_000_000 {native_failure(format_args!("slow-pump ns={elapsed}"));}
        if result != 0 {
            with_console(|c| {writeln!(c,"AluminOS: BROWSER pump-result={result}").ok();});
            terminate_component(result as i32);
        }
        started.owner.refresh_input_overlay();
        #[cfg(all(feature="test-browser-google",aluminos_entry_observer))]
        {
            let now=services().unwrap_or_else(||fatal()).host.now_ns();
            if !observed_done && now>=next_observation {
                next_observation=now.saturating_add(2_000_000_000);
                let mut written=0usize;
                let kind=u32::from(cfg!(feature="test-browser-speedometer"));
                // SAFETY: authentic engine owner at dispatch boundary; disjoint
                // live writable buffer/length, no other access or retained pointer.
                let status=unsafe {aluminos_browser_entry_v1_observe(kind,observation.as_mut_ptr(),observation.len(),&mut written)};
                if status==0 && written<=observation.len() {
                    let text=core::str::from_utf8(&observation[..written]).unwrap_or_else(|_|fatal());
                    native_failure(format_args!("observation kind={kind} ns={now} bytes={written} json={text}"));
                    if kind==1 {
                        observed_done=true;
                        #[cfg(feature="test-deadline-trace")]
                        crate::deadline_trace::report(native_failure);
                    }
                } else if status!=1 {
                    native_failure(format_args!("observation kind={kind} status={status} required={written}"));
                    if kind==1 {observed_done=true;}
                }
            }
        }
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
    config:&boot_https::Config,
    #[cfg(feature="native-browser-storage")] disk:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,
    resources:&browser_resources::Verified,device:NativeNet,inputs:[crate::input_device::NativeInput;2],
    route:aluminos_network::Config,endpoint:aluminos_network::Endpoint,physical_pages:u64,
    console:board::Console,psci:Psci, display: Box<dyn aluminos_display::Display>,
    #[cfg(feature="test-browser-mesa")] gpu:Box<crate::nvidia_probe::RetainedDisplay>,
    #[cfg(feature="test-browser-audio")] audio:aluminos_virtio::sound::Driver<crate::virtio_device::Backend>,
    #[cfg(feature="test-browser-smp")] smp_prepared:arch::smp::Prepared,
) -> ! {
    let setup_mask = Mask::new(host);
    #[cfg(feature="test-smp-browser-owner")]
    crate::browser_http_probe::configure(config.nonce());
    #[cfg(feature="native-x86-kvm-wall-clock")]
    let clock=require(board::network::FreshClock::with_kvm(require(config.unix_seconds(0)),host,frames).ok_or(native::Error::TimedOut));
    #[cfg(not(feature="native-x86-kvm-wall-clock"))]
    let clock=require(board::network::Clock::new(require(config.unix_seconds(0)),host.now_ns()).ok_or(native::Error::TimedOut));
    let services = Box::leak(Box::new(Services {host,clock,psci,
        console:UnsafeCell::new(console),console_busy:AtomicBool::new(false)}));
    if SERVICES.compare_exchange(ptr::null_mut(),services,Ordering::Release,Ordering::Relaxed).is_err() {fatal();}
    if !context_ok() {fatal();}
    #[cfg(feature="native-browser-storage")]
    let disk_owner={
        drop(setup_mask);
        require(crate::ext4_mount::mount(disk,host,65536))
    };
    #[cfg(feature="native-browser-storage")]
    let setup_mask=Mask::new(host);
    let prepared = Box::leak(Box::new(prepared));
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
    with_console(|c| { writeln!(c, "AluminOS: OWNED-VA cycles=16 address-reuse=verified guards=inspected").ok(); });
    stage("relocations");
    require(unsafe {prepared.resolve_once()});
    #[cfg(feature="test-browser-smp")]
    let running={
        drop(setup_mask);
        // SAFETY: fresh permanent Host/MP owners; no task yet and no mask or
        // mapping mutation spans the actual AP root/scheduler admission join.
        unsafe {crate::smp_runtime::start(smp_prepared,host,crate::browser_smp::hooks())}
    };
    #[cfg(feature="test-worker-panic")]
    with_console(|c|require(running.report_start(c)));
    #[cfg(feature="test-browser-smp")]
    let setup_mask=Mask::new(host);
    #[cfg(feature="test-browser-smp")]
    let scheduler=require(crate::browser_smp::homes().current());
    #[cfg(not(feature="test-browser-smp"))]
    let scheduler = require(unsafe {Scheduler::new(ClockIrq::new(host),64)});
    #[cfg(not(feature="test-browser-smp"))]
    let scheduler: &'static NativeScheduler = Box::leak(unsafe {Pin::into_inner_unchecked(scheduler)});
    #[cfg(not(feature="test-browser-smp"))]
    crate::thread_runtime::preemption::register(scheduler);
    #[cfg(feature="native-browser-storage")]
    let disk_clients=Box::leak(Box::new({
        #[cfg(feature="test-browser-smp")] {crate::personality_backend::NativeSchedulerAccess::from(crate::browser_smp::homes())}
        #[cfg(not(feature="test-browser-smp"))] {crate::personality_backend::NativeSchedulerAccess::from(scheduler)}
    }));
    #[cfg(feature="native-browser-storage")]
    let disk_running=require(crate::ext4_mount::Running::start_clients(disk_owner,host,frames,scheduler,Some(disk_clients)));
    let identity = require(scheduler.prepare_thread());
    // Google startup constructs the larger owned libc ledger in a measured
    // 3.56 MiB temporary frame; retain the 2 MiB mapping headroom underneath it.
    let owner_stack_pages = if cfg!(all(feature="test-browser-google",not(feature="test-browser-speedometer"))) {
        4096
    } else if cfg!(feature="test-browser-google") {2048} else {1024};
    let stack = Box::leak(Box::new(require(host.map_owned(require(frames.allocate(owner_stack_pages,1)),arch::memory::owned::Layout::Guarded))));
    let (bottom,top) = RetainedStack(stack).bounds();
    let mut random=[0u8;8];require(entropy(&mut random));
    let thread = require(arch::personality_tls::InitialThread::new(require(i32::try_from(identity.id().get())),bottom,top,4096,usize::from_le_bytes(random)));
    let tls = Box::leak(Box::new(require(unsafe {arch::personality_tls::Owner::construct(frames,
        prepared.tls,prepared.initialized(),&aluminos_libc_tcb_layout_v1,thread)})));
    let initial = Box::leak(Box::new(Initial {#[cfg(not(feature="test-browser-smp"))] scheduler,id:identity.id(),dispatcher:scheduler.current_id(),
        stack,tls}));
    if INITIAL.compare_exchange(ptr::null_mut(),initial,Ordering::Release,Ordering::Relaxed).is_err() {fatal();}
    let boot = Boot {#[cfg(feature="native-browser-storage")] disk_channel:disk_running.service.channel(),#[cfg(feature="native-browser-storage")] disk_running,#[cfg(feature="native-browser-storage")] disk_clients,host,frames,prepared,resources:resources.bytes(),roots:alloc::vec![config.root_der().to_vec()],
        device,inputs,route,endpoint,physical_pages,display,#[cfg(feature="test-browser-mesa")] gpu,#[cfg(feature="test-browser-audio")] audio,#[cfg(feature="test-browser-smp")] running};
    let task = unsafe {Task::foreign(Entry {boot:Some(boot)},enter)};
    // Retain initial handle; terminal Exit never joins/drops its task or owners.
    let mut handle = require(scheduler.spawn_prepared(identity,Box::new(RetainedStack(stack)),Box::new(RetainedTls(tls)),task));
    drop(setup_mask);
    stage("dispatch");
    let dispatch = move || {
    #[cfg(feature="test-browser-smp")]
    let mut home_services = crate::browser_smp::service(scheduler, frames);
    loop {
        // Exactly one switch: Exit cannot be followed by another child in the
        // same scheduler batch. Terminal branch uses no Host/reap/fini calls.
        #[cfg(feature="test-browser-smp")]
        let observed=crate::browser_smp::epoch();
        #[cfg(feature="test-browser-smp")]
        let irq_observed=home_services.irq_observations();
        #[cfg(feature="test-browser-smp")]
        home_services.before_run();
        let result = require(scheduler.run(1));
        if TERMINAL.load(Ordering::Acquire) {
            with_console(|c| {writeln!(c,"AluminOS: BROWSER terminal status={} owners=quarantined",STATUS.load(Ordering::Relaxed)).ok();c.drain().ok();});
            arch::halt();
        }
        #[cfg(feature="test-browser-idle-counters")]
        crate::browser_idle::scheduler(host.now_ns(),result);
        // Unexpected initial ThreadExit is observable through its genuine join.
        // These wrappers retain immortal stack/TLS mappings and have no unmap
        // destructor; scheduler frees only its metadata under its own mask.
        // This is not child reap and does not require dispatcher mapper admission.
        if let Some(exit) = require(scheduler.try_join(&mut handle)) {
            #[cfg(feature="test-browser-smp")]
            crate::browser_smp::detach_input();
            TERMINAL.store(true,Ordering::Release);
            with_console(|c| {writeln!(c,"AluminOS: BROWSER unexpected-owner-exit={} owners=quarantined",exit.0).ok();c.drain().ok();});
            arch::halt();
        }
        #[cfg(feature="test-browser-smp")]
        home_services.after_run();
        #[cfg(feature="native-primary-idle")]
        let idle_events=host.primary_idle_events();
        require(host.dispatch());
        #[cfg(feature="test-browser-idle-counters")]
        crate::browser_idle::report(host.now_ns());
        if let RunResult::Idle {next_deadline} = result {
            // Host stall services clock/IRQ; repeat bounded intervals so native
            // event delivery stays live even without a scheduler deadline.
            #[cfg(feature="test-browser-smp")]
            crate::browser_smp::primary_idle(observed,next_deadline,irq_observed);
            #[cfg(not(feature="test-browser-smp"))]
            {
                #[cfg(feature="native-primary-idle")]
                {
                    if services.console_busy.load(Ordering::Acquire) {fatal();}
                    require(crate::primary_idle::try_once(host,&scheduler,idle_events));
                }
                #[cfg(not(feature="native-primary-idle"))]
                {
                // Foreground dispatch may have woken a native waiter or changed
                // its deadline since run() returned Idle. Never delay that work
                // using the cached run result.
                let poll=match require(scheduler.idle_readiness()) {
                    aluminos_scheduler::IdleReadiness::Runnable=>false,
                    aluminos_scheduler::IdleReadiness::Quiescent {next_deadline}=>
                        next_deadline.is_none_or(|deadline|deadline>host.now_ns()),
                };
                if poll {
                    #[cfg(feature="test-browser-idle-counters")]
                    let idle_stall_start=host.now_ns();
                    host.stall_us(50);
                    #[cfg(feature="test-browser-idle-counters")]
                    {
                        use crate::browser_idle_counters::Counter;
                        crate::browser_idle::COUNTERS.add(Counter::LegacyStallCalls,1);
                        crate::browser_idle::COUNTERS.add(Counter::LegacyStallNs,host.now_ns().saturating_sub(idle_stall_start));
                    }
                }
                }
            }
        }
    }
    };
    #[cfg(feature="test-browser-smp")]
    crate::smp_runtime::enter_primary(dispatch);
    #[cfg(not(feature="test-browser-smp"))]
    {
        let mut dispatch = dispatch;
        dispatch()
    }
}

#[cfg(feature="test-browser-google")]
static LIVE_MAPPINGS: AtomicU64 = AtomicU64::new(0);
#[cfg(feature="test-browser-google")]
static MAPPED_PAGES: AtomicU64 = AtomicU64::new(0);
#[cfg(feature="test-browser-google")]
pub(crate) fn mapped_memory_bytes()->u64 {MAPPED_PAGES.load(Ordering::Relaxed)*4096}
#[cfg(feature="test-browser-google")]
pub(crate) fn mapping_metric(pages: u64, action: &str) {
    static MAPS: AtomicU64 = AtomicU64::new(0);
    match action {
        "map" => {LIVE_MAPPINGS.fetch_add(1,Ordering::Relaxed);MAPPED_PAGES.fetch_add(pages,Ordering::Relaxed);},
        "unmap" => {LIVE_MAPPINGS.fetch_sub(1,Ordering::Relaxed);MAPPED_PAGES.fetch_sub(pages,Ordering::Relaxed);},
        _ => (),
    }
    let count=if action=="map" {MAPS.fetch_add(1,Ordering::Relaxed)+1} else {MAPS.load(Ordering::Relaxed)};
    if action=="failed" || (crate::browser_diagnostics::verbose_diagnostics() && !cfg!(feature="test-mapping-benchmark") && action=="map" && count%64==0) {
        native_failure(format_args!("owned-mapping action={action} requested-pages={pages} live={} pages={} maps={count}",
            LIVE_MAPPINGS.load(Ordering::Relaxed),MAPPED_PAGES.load(Ordering::Relaxed)));
    }
}

#[cfg(feature="test-browser-google")]
pub(crate) fn mapping_time(ns:u64) {
    static TOTAL:AtomicU64=AtomicU64::new(0);
    static COUNT:AtomicU64=AtomicU64::new(0);
    let total=TOTAL.fetch_add(ns,Ordering::Relaxed)+ns;
    let count=COUNT.fetch_add(1,Ordering::Relaxed)+1;
    if crate::browser_diagnostics::verbose_diagnostics() && !cfg!(feature="test-mapping-benchmark") && count%64==0 {native_failure(format_args!("owned-mapping-time count={count} total-ns={total} last-ns={ns}"));}
}

#[cfg(feature="test-browser-google")]
static MAPPING_PHASE_TOTAL:[AtomicU64;4]=[const {AtomicU64::new(0)};4];
#[cfg(feature="test-browser-google")]
static MAPPING_PHASE_COUNT:[AtomicU64;4]=[const {AtomicU64::new(0)};4];
#[cfg(feature="test-mapping-benchmark")]
fn mapping_profile_report() {
    for stage in 0..4 {
        native_failure(format_args!("mapping-profile stage={stage} count={} total-ns={}",
            MAPPING_PHASE_COUNT[stage].load(Ordering::Relaxed), MAPPING_PHASE_TOTAL[stage].load(Ordering::Relaxed)));
    }
}
/// Read-only timing observations from the authenticated ARM timer owner.
#[cfg(feature="test-browser-google")]
pub(crate) fn mapping_phase(stage:u8,ticks:u64,hz:u64) {

    let index=usize::from(stage);
    if index>=MAPPING_PHASE_TOTAL.len() || hz==0 {return;}
    let ns=(u128::from(ticks)*1_000_000_000/u128::from(hz)).min(u128::from(u64::MAX)) as u64;
    let total=MAPPING_PHASE_TOTAL[index].fetch_add(ns,Ordering::Relaxed)+ns;
    let count=MAPPING_PHASE_COUNT[index].fetch_add(1,Ordering::Relaxed)+1;
    if crate::browser_diagnostics::verbose_diagnostics() && !cfg!(feature="test-mapping-benchmark") && count%64==0 {
        native_failure(format_args!("mapping-phase stage={stage} count={count} total-ns={total} last-ns={ns}"));
    }
}
