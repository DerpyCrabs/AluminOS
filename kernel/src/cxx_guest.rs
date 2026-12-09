//! First real C++ image activation. Initial image resources remain permanent.
use crate::{acpi_host::BootstrapHost, arch, board, frame_owner::Frames,
    personality_backend::{AssignedComponentId, Backend, Hooks, NativeScheduler, PermissionPolicy}};
use alloc::boxed::Box;
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_libc_native_runtime::activation::{Allocator, Config, Principal, Startup, StatPolicy};
use aluminos_native_services::{self as native, Access, Permissions, Timestamp};
use aluminos_scheduler::{context, Exit, RunResult, Stack, Task, Tls};
use core::{ffi::{c_char, c_void}, fmt::Write, ptr,
    sync::atomic::{AtomicPtr, Ordering}};

static ACTIVE_BACKEND: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());

use crate::application_runtime::{Runtime,RUNTIME,services,with_console,aluminos_libc_v1_Fini};

mod child_threads {
    use super::*;
    use aluminos_scheduler::Thread;
    use aluminos_libc_thread_runtime::{NativeServices,StackInfo};
    use crate::application_runtime::THREADS;
    unsafe fn register(tcb:*mut c_void,task:native::TaskId)->native::Result<()> {unsafe {RUNTIME.get().register_tcb(tcb,task)}}
    unsafe fn unregister(tcb:*mut c_void)->native::Result<()> {unsafe {RUNTIME.get().unregister_tcb(tcb)}}
    static WORKER_HOMES:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(0);
    static RETIRED:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(0);
    static CHILDREN:AtomicPtr<crate::personality_threads::Backend>=AtomicPtr::new(ptr::null_mut());
    static INITIAL: AtomicPtr<Initial> = AtomicPtr::new(ptr::null_mut());
    struct Initial { scheduler: &'static NativeScheduler, id: aluminos_scheduler::ThreadId,
        stack: &'static arch::memory::owned::OwnedMapping, tls: &'static arch::personality_tls::Owner<'static> }
    pub(super) fn retain_initial(scheduler: &'static NativeScheduler,id:aluminos_scheduler::ThreadId,
        stack: &'static arch::memory::owned::OwnedMapping,tls: &'static arch::personality_tls::Owner<'static>) {
        let initial=Box::leak(Box::new(Initial {scheduler,id,stack,tls}));
        if INITIAL.compare_exchange(ptr::null_mut(),initial,Ordering::Release,Ordering::Relaxed).is_err(){fatal();}
    }
    fn mapping_stack()->Option<StackInfo> {
        if !context_ok(){return None;}
        if let Some((base,size))=crate::smp_runtime::dispatcher_stack(){return Some(StackInfo{base,size});}
        // SAFETY: sole permanent publication before dispatch; no mutable access.
        let initial=unsafe {INITIAL.load(Ordering::Acquire).as_ref()}?;
        if require(crate::smp_runtime::homes().current()).current_id()==initial.id && unsafe {context::thread_pointer()}==initial.tls.thread_pointer() {
            return Some(StackInfo {base:initial.stack.address() as usize,size:initial.stack.bytes() as usize});
        }
        THREADS.get().current_stack().ok()
    }
    pub(super) fn stack_admitted()->bool {
        let bounds=mapping_stack(); let sp=context::stack_pointer();
        let admitted=crate::personality_threads::admits_current_mapping_stack(bounds,sp);
        if !admitted {with_console(|c| {writeln!(c,"AluminOS: native-stack denied bounds={bounds:?} sp={sp:#x}").ok();});}
        admitted
    }
    fn terminate(status:i32)->! {
        // Qualification supports termination from the authentic initial task
        // only, after every child has departed. Never abandon a live worker
        // and then release its filesystem capabilities.
        let initial=unsafe {INITIAL.load(Ordering::Acquire).as_ref()}.unwrap_or_else(||fatal());
        if require(crate::smp_runtime::homes().current()).current_id()!=initial.id || unsafe {context::thread_pointer()}!=initial.tls.thread_pointer(){fatal();}
        crate::native_application::stop();
        quiescent();
        // SAFETY: sole remaining application task, no outstanding file calls.
        // This is the final libc boundary; _Exit must not run skipped fini.
        require(unsafe {RUNTIME.get().retire_files_on_exit()});
        // SAFETY: no owner/guard survives this terminal scheduler switch.
        unsafe {initial.scheduler.exit(Exit(status as usize))}
    }
    // A poisoned Host cannot be consulted by the terminal thread-owner hook.
    fn thread_fatal()->! {thread_fatal_reason("native-threads/fatal")}
    fn thread_fatal_reason(reason:&str)->! {
        // Diagnostic sink only: no Host, allocator, scheduler query or unwind.
        with_console(|c| {
            writeln!(c,"AluminOS: CXX thread fatal cpu={:?} boundary={reason}",arch::runtime::current_cpu_index()).ok();
            writeln!(c,"AluminOS: TEST FAIL").ok();c.drain().ok();
        });
        arch::halt()
    }
    pub(super) unsafe fn install(host:&'static BootstrapHost,frames:&'static Frames,
        backend:&'static Backend,prepared:&'static arch::cxx_image::Prepared,id:aluminos_scheduler::ThreadId,
        stack:&'static arch::memory::owned::OwnedMapping,tls:&'static arch::personality_tls::Owner<'static>) {
        let children=Box::leak(Box::new(require(unsafe {crate::personality_threads::Backend::new(
            host,frames,crate::smp_runtime::homes(),backend,prepared.tls,prepared.initialized(),&aluminos_libc_tcb_layout_v1,&[0],
            crate::personality_threads::Hooks {context:||context_ok().then_some(()).ok_or("cxx-task-context"),entropy,register_tcb:register,
                unregister_tcb:unregister,mapping_stack,terminate_component:terminate,fatal:thread_fatal,fatal_reason:thread_fatal_reason})})));
        require(unsafe {children.register_initial(id,stack,tls)});
        require(THREADS.install(children));
        CHILDREN.store(children as *const _ as *mut _,Ordering::Release);
    }
    pub(super) fn drain_ready() {
        // SAFETY: the immutable child owner is published before task creation.
        if let Some(children)=unsafe{CHILDREN.load(Ordering::Acquire).as_ref()} {
            if require(children.drain_ready())!=0 {WORKER_HOMES.fetch_or(1<<arch::runtime::current_cpu_index().unwrap(),Ordering::Release);}
        }
    }
    pub(super) fn reap() {
        // SAFETY: complete immutable publication, retained for application life.
        if let Some(children)=unsafe{CHILDREN.load(Ordering::Acquire).as_ref()} {RETIRED.fetch_add(require(children.reap()) as u64,Ordering::Relaxed);}
    }
    pub(super) fn report(require_workers:bool) {
        let homes=WORKER_HOMES.load(Ordering::Acquire);let retired=RETIRED.load(Ordering::Acquire);
        with_console(|c|{writeln!(c,"AluminOS: CXX SMP workers-mask={homes:#x} retired={retired}").ok();});
        if require_workers {assert!(homes & !1 != 0 && retired!=0,"Mesa workers must execute and retire on secondary CPUs");}
    }
    pub(super) fn quiescent() {
        let deadline=services().unwrap().host.now_ns().saturating_add(5_000_000_000);
        loop {
            // SAFETY: entry/finalizers returned or the initial task requested
            // exit; callers must already have joined application producers.
            match unsafe{THREADS.get().reap_stopped_children()} {
                Ok(())=>return,
                Err(aluminos_libc_thread_runtime::Error::Busy) if services().unwrap().host.now_ns()<deadline =>require(crate::smp_runtime::homes().current()).yield_now(),
                Err(error)=>{with_console(|c|{writeln!(c,"AluminOS: CXX children error={error:?}").ok();});fatal();}
            }
        }
    }
}

fn context_ok() -> bool {
    if arch::runtime::current_cpu_index().is_some_and(|cpu|cpu!=0) {
        return crate::component_runtime::native_threads_allowed() && crate::smp_runtime::admitted();
    }
    arch::interrupt::is_foreground_context()
        && services().is_some_and(|s| s.host.foreground_available())
}

fn fatal() -> ! {
    with_console(|c| {
        writeln!(c, "AluminOS: CXX failure").ok();
        writeln!(c, "AluminOS: TEST FAIL").ok();
        c.drain().ok();
    });
    match services() { Some(s) => board::exit(false, s.psci), None => arch::halt() }
}
pub(crate) fn output(bytes: &[u8]) {
    if !context_ok() { fatal(); }
    let mut failed = false;
    while !with_console(|c| {
        for &b in bytes {
            if b == b'\n' && c.put(b'\r').is_err() { failed = true; break; }
            if c.put(b).is_err() { failed = true; break; }
        }
    }) {core::hint::spin_loop();}
    if failed {fatal();}
}
fn stage(name: &str) {
    if !with_console(|c| { writeln!(c, "AluminOS: native-startup stage={name}").ok(); }) { fatal(); }
}

pub(crate) fn qualification_now_ns()->u64 {
    let s=services().expect("native clock service");
    let _mask=Mask::new(s.host);
    s.host.now_ns()
}

pub(crate) fn qualification_failure()->! {fatal()}
fn entropy(out: &mut [u8]) -> native::Result<()> {
    if !context_ok() { return Err(native::Error::Denied); }
    arch::entropy::fill(out).map_err(|_| native::Error::Io)
}
fn wall() -> native::Result<Timestamp> {
    if !context_ok() { return Err(native::Error::Denied); }
    let s = services().ok_or(native::Error::Denied)?;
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
    fn aluminos_profile_ext4_entry_v1() -> u32;
    fn aluminos_sqlite_ext4_entry_v1() -> u32;
    fn aluminos_git_ext4_entry_v1() -> u32;
    fn aluminos_vkquake_entry_v1() -> u32;
    fn aluminos_personality_path_allocate(bytes: usize) -> *mut c_void;
    fn aluminos_personality_path_free(pointer: *mut c_void);
}
#[track_caller]
fn require<T, E:core::fmt::Debug>(result: Result<T, E>) -> T {
    match result { Ok(value) => value, Err(error) => {
        let location=core::panic::Location::caller();
        with_console(|c| {writeln!(c,"AluminOS: cxx-required error={error:?} at={location}").ok();});
        fatal()
    } }
}

fn mapping_smoke(host: &'static BootstrapHost, frames: &'static Frames) {
    use arch::memory::owned::{Access, Layout};
    let mut pages = require(frames.allocate(2, 1));
    let physical = pages.range();
    pages.as_bytes_mut()[0] = 0x35;
    let mut view = require(host.map_owned(pages, Layout::Guarded));
    let pointer = view.address() as *mut u8;
    // SAFETY: genuine exclusive mapped lease, no live HHDM view; scalar access
    // stays inside the retained allocation and ends before protection/unmap.
    unsafe {
        if pointer.read_volatile() != 0x35 { fatal(); }
        pointer.write_volatile(0x6a);
    }
    require(host.protect_owned(&mut view, Access::ReadOnly));
    // SAFETY: same retained lease now RO; no write or reference escapes.
    if unsafe { pointer.read_volatile() } != 0x6a { fatal(); }
    require(host.protect_owned(&mut view, Access::ReadWrite));
    let mut pages = require(host.unmap_owned(view));
    if pages.range() != physical || pages.as_bytes()[0] != 0x6a { fatal(); }
    pages.as_bytes_mut()[0] = 0;
    drop(pages);
    let reused = require(frames.allocate(2, 1));
    if reused.range() != physical || reused.as_bytes().iter().any(|b| *b != 0) { fatal(); }
    drop(reused);
    if !with_console(|c| {
        writeln!(c, "AluminOS: OWNED-VM mapped=2 protected=ro-rw unmapped=2 reclaimed=2 reused=2").ok();
    }) { fatal(); }
}

/// # Safety
struct ApplicationHome;
impl crate::smp_runtime::HomeService for ApplicationHome {
    fn before_run(&mut self) {child_threads::drain_ready();}
    fn after_run(&mut self) {child_threads::reap();}
}
fn application_hooks()->crate::smp_runtime::Hooks {
    crate::smp_runtime::Hooks{service:|_,_|Box::new(ApplicationHome),log:|args|{with_console(|c|{writeln!(c,"{args}").ok();});}}
}
fn scheduler_access()->crate::personality_backend::NativeSchedulerAccess {
    crate::smp_runtime::homes().into()
}

pub(crate) enum Application {
    Program(crate::browser_diagnostics::Program),
    Mesa {gpu:Option<crate::nvidia_probe::RetainedDisplay>,skia:bool},
    Nvidia(crate::nvidia_probe::RetainedDisplay),
    Intel(crate::intel_memory::Retained),
    IntelOffscreen(crate::intel_memory::Retained),
}
impl From<crate::nvidia_probe::RetainedDisplay> for Application{
    fn from(gpu:crate::nvidia_probe::RetainedDisplay)->Self{Self::Nvidia(gpu)}
}

/// Bootstrap foreground CPU, real permanent Host/Frames, initialized FP and
/// completed component unwind smoke. Prepared comes from this exact boot ELF.
/// No outer mask, callback, catch scope, prior C++/TLS initialization or scheduler.
/// Shared boot services must be installed before entering application startup.
/// The initial C++ image remains resident after fini; its guarded virtual
/// stack and TLS are retained, not advertised as a general thread lifecycle.
pub(crate) unsafe fn run(
    host: &'static BootstrapHost, frames: &'static Frames,
    prepared: arch::cxx_image::Prepared,
    application:Application,
    disk:crate::ext4_mount::MountedRoot,
    smp_prepared:arch::smp::Prepared,
    inputs:alloc::vec::Vec<crate::input_device::NativeInput>,
    nvme:alloc::vec::Vec<crate::nvme_device::NativeNvme>,
) -> ! {
    let qualification=matches!(&application,Application::Mesa {..}|Application::Program(_));
    let offscreen=matches!(&application,Application::IntelOffscreen(_));
    let require_workers=matches!(&application,Application::Mesa {gpu:Some(_),..});
    let setup = Mask::new(host);
    if !context_ok() || !crate::component_runtime::native_threads_allowed() { fatal(); }
    mapping_smoke(host, frames);
    stage("relocations");
    let prepared: &'static arch::cxx_image::Prepared = Box::leak(Box::new(prepared));
    // SAFETY: authenticated image, retained mappings, FP ready, mask held; no
    // C++ entry or constructors ran. Resolver itself uses no TLS/allocation.
    require(unsafe { prepared.resolve_once() });
    // SAFETY: exact prepared ELF and permanent owned RO/RX image mappings.
    let (preinit, init, fini) = unsafe {
        (require(prepared.preinit()), require(prepared.init()), require(prepared.fini()))
    };
    let running={
        drop(setup);
        // SAFETY: authenticated MP/Host owners; no foreign tasks or mask yet.
        unsafe{crate::smp_runtime::start(smp_prepared,host,application_hooks())}.unwrap_or_else(|_|crate::component_runtime::fatal("native SMP runtime failure"))
    };
    let setup=Mask::new(host);
    let scheduler=require(crate::smp_runtime::homes().current());
    // SAFETY: extracting the Box moves no Scheduler allocation. It is leaked
    // immediately and cannot subsequently move or be freed.

    let disk_running=require(disk.start(host,frames,scheduler,scheduler_access(),require(running.service_destination(2))));

    let disk_diagnostic=disk_running.read_diagnostic();

    let disk_binding=disk_running.binding(Permissions{read:true,write:true,execute:true});
    let identity = require(scheduler.prepare_thread());
    let tid = require(i32::try_from(identity.id().get()));
    // Match full current-browser startup: the larger owned libc ledger has a
    // multi-MiB construction frame, in addition to normal mapping headroom.
    let owner_stack_pages=crate::application_runtime::INITIAL_STACK_PAGES;
    let stack: &'static arch::memory::owned::OwnedMapping = Box::leak(Box::new(require(host.map_owned(
        require(frames.allocate(owner_stack_pages, 1)), arch::memory::owned::Layout::Guarded))));
    let (bottom, top) = RetainedStack(stack).bounds();
    let mut canary_bytes = [0u8; 8];
    require(entropy(&mut canary_bytes));
    let canary = usize::from_le_bytes(canary_bytes);
    if canary == 0 { fatal(); }
    let initial = require(arch::personality_tls::InitialThread::new(tid, bottom, top, 4096, canary));
    stage("tls-owner");
    // SAFETY: true final metadata, real linked descriptor/helper, exclusive
    // retained stack, fresh entropy and assigned scheduler identity, IRQ masked.
    let tls: &'static arch::personality_tls::Owner<'static> = Box::leak(Box::new(require(unsafe { arch::personality_tls::Owner::construct(
        frames, prepared.tls, prepared.initialized(), &aluminos_libc_tcb_layout_v1, initial,
    ) })));
    let pointer = tls.thread_pointer();
    let tcb = tls.tcb_pointer();
    let initial_id=identity.id();
    child_threads::retain_initial(scheduler,initial_id,stack,tls);
    let constructors = preinit.len() + init.len();
    let tls_bytes = prepared.tls.memory_size;
    let mut handle = require(scheduler.spawn_prepared(identity, Box::new(RetainedStack(stack)),
        Box::new(RetainedTls(tls)), Task::new(move |_| {
            let nvme_running=require(crate::nvme_service::start_all(nvme,frames));
            stage("publish-tls");
            // SAFETY: scheduler installed this actual owner's hardware TP. No protected
            // C++ frame is entered until the pinned publication helper succeeds.
            if unsafe { context::thread_pointer() } != pointer
                || unsafe { aluminos_libc_publish_initial_tls_v1(tcb as *mut c_void, canary) } != 0 { fatal(); }
            let permissions = Permissions { read: true, write: true, execute: true };
            // SAFETY: the boot supervisor assigns its sole C++ component identity 1.
            // All callbacks below are permanent native calls, never C++ or scheduling.
            let mut backend = require(unsafe { Backend::new(host, frames, scheduler_access(),
                require(AssignedComponentId::new(1)), PermissionPolicy { root: permissions,
                    maximum_created: permissions, allow_create: true },
                    if cfg!(aluminos_current_resources) { 32 * 1024 * 1024 } else { 1024 * 1024 },
                Hooks { is_current_context: context_ok, entropy, wall, output, diagnostic: output, fatal },
            ) });

            require(backend.install_ext4(disk_binding));
            require(unsafe { backend.configure_vm(crate::personality_backend::VmAdmission {
                current_stack: child_threads::stack_admitted, anonymous: true }) });
            let backend: &'static Backend = Box::leak(Box::new(backend));
            let argument = Box::leak(Box::new(*b"aluminos-cxx\0"));
            let argv = Box::leak(Box::new([argument.as_mut_ptr().cast::<c_char>(), ptr::null_mut()]));
            let envp = Box::leak(Box::new([ptr::null_mut::<c_char>()]));
            let streams = [Some((require(backend.empty_input()), Access::Read)),
                Some((require(backend.diagnostic_sink()), Access::Write)),
                Some((require(backend.diagnostic_sink()), Access::Write))];
            // SAFETY: immutable configuration and writable argv/env storage are retained
            // forever; exact mlibc allocator bridge and verified callbacks are linked.
            let runtime: &'static Runtime = Box::leak(Box::new(require(unsafe { Runtime::new(backend, Config {
                startup: Startup { argc: 1, argv: argv.as_mut_ptr(), envc: 0, envp: envp.as_mut_ptr() },
                cwd: b"/", fini, allocator: Allocator {
                    allocate: aluminos_personality_path_allocate, free: aluminos_personality_path_free },
                stat: StatPolicy { volumes: &[aluminos_libc_native_runtime::activation::StorageDevice{storage:0,device:1},
                    aluminos_libc_native_runtime::activation::StorageDevice{storage:1,device:2}], principal: Principal {uid:1000,gid:1000},
                    block_size: 4096, read_mode: 0o400, write_mode: 0o200, execute_mode: 0o100, diagnostic_device: 2 },
            }, streams) })));
            require(RUNTIME.install(runtime));
            // SAFETY: same retained image/stack/TLS and native services as the initial task.
            unsafe {child_threads::install(host,frames,backend,prepared,initial_id,stack,tls);}
            let assigned = require(unsafe { backend.register_task(initial_id, b"native-cxx", false) });
            require(unsafe { runtime.register_tcb(tcb as *mut c_void, assigned) });
            ACTIVE_BACKEND.store(backend as *const Backend as *mut Backend, Ordering::Release);
            stage("constructors");
            require(unsafe { runtime.initialize(preinit, init) });

            crate::ext4_read_diagnostic::run(disk_diagnostic);
            stage("entry");
            let result = match application {
                Application::Program(program)=>unsafe {
                    use crate::browser_diagnostics::Program;
                    match program {
                        Program::Sqlite => aluminos_sqlite_ext4_entry_v1(),
                        Program::Profile => aluminos_profile_ext4_entry_v1(),
                        Program::Git => aluminos_git_ext4_entry_v1(),
                    }
                },
                Application::Mesa {gpu,skia}=>{crate::mesa_guest::run(scheduler,gpu,skia);0},
                Application::Nvidia(gpu)=>{
                    crate::native_application::start(Box::new(gpu),inputs,frames);
                    let result=unsafe { aluminos_vkquake_entry_v1() };
                    crate::native_application::stop();result
                },
                Application::Intel(gpu)=>{
                    crate::native_application::start_intel(Box::new(gpu),inputs,frames);
                    let result=unsafe { aluminos_vkquake_entry_v1() };
                    crate::native_application::stop();result
                },
                Application::IntelOffscreen(gpu)=>{crate::intel_application::run(gpu,inputs,frames);0},
            };
            child_threads::quiescent();
            stage("fini");
            unsafe { aluminos_libc_v1_Fini(); }
            child_threads::quiescent(); // Finalizers may have created workers.

            // SAFETY: this filesystem program has one application task; its
            // entry and finalizers returned and no further file calls follow.
            require(unsafe{runtime.retire_files()});
            crate::native_hda::stop_platform().expect("platform HDA shutdown");
            require(crate::nvme_service::stop_all(nvme_running));
            Exit(result as usize)
        })));

    let component_start=host.now_ns();
    drop(setup);
    let dispatch=move ||->core::convert::Infallible {
    // SAFETY: the retained primary dispatcher stack is installed. Snapshot its
    // own TP and FP controls before this dispatcher switches to any task.
    let original_tp = unsafe { context::thread_pointer() };
    let original_fp = unsafe { context::Controls::read() };
    stage("dispatch");
    {
        // Service native timer/futex wakeups while libc waits park tasks.
        // Qualification has a deadline; an interactive application owns its
        // lifetime and exits through the normal joined-thread path.
        let deadline=qualification.then(||host.now_ns().saturating_add(120_000_000_000));
        loop {
            let observed=crate::smp_runtime::epoch();
            child_threads::drain_ready();
            // Return to foreground IRQ delivery between tasks, as the browser
            // dispatcher does; a batch must not postpone completion wakeups.
            let result=require(scheduler.run(1));
            child_threads::reap();
            if let Some(exit)=require(scheduler.try_join(&mut handle)) {
                if exit!=Exit(0) {with_console(|c|{writeln!(c,"AluminOS: CXX returned error={}",exit.0).ok();});fatal();} break;
            }
            if deadline.is_some_and(|end|host.now_ns()>=end) {fatal();}
            require(host.dispatch());
            if let RunResult::Idle {next_deadline}=result {
                let idle_deadline=match (next_deadline,deadline) {
                    (Some(a),Some(b))=>Some(a.min(b)),(a,b)=>a.or(b),
                };
                crate::smp_runtime::primary_idle(observed,idle_deadline,None);
            }
        }
    }

    {
        let component_end=host.now_ns();
        let stats=match disk_running.stop(host,scheduler){Ok(stats)=>stats,Err(error)=>{with_console(|c|{writeln!(c,"AluminOS: EXT4 C program stop error={error}").ok();});fatal();}};
        with_console(|c|{writeln!(c,"\nAluminOS: EXT4 cache {stats:?}").ok();});
        let retirement_end=host.now_ns();
        // Guest monotonic wall time, including component setup/constructors and
        // finalizers. Device counters also include mount reads. This is neither
        // CPU time nor a filesystem-only latency measurement.
        let component_ns=component_end.checked_sub(component_start).unwrap_or_else(||fatal());
        let retirement_ns=retirement_end.checked_sub(component_end).unwrap_or_else(||fatal());
        with_console(|c|{writeln!(c,"AluminOS: EXT4 workload component_ns={component_ns} retirement_ns={retirement_ns} device_reads={} device_read_bytes={} device_writes={} device_write_bytes={} read_hits={} cache_hit_bytes={} flushes={} peak_clean_bytes={} peak_dirty_bytes={} peak_device_writes={} peak_device_reads={} cache_shared_bytes={} cache_assembly_bytes={} cache_adopted_bytes={}",stats.device_reads,stats.device_read_bytes,stats.device_writes,stats.device_write_bytes,stats.read_hits,stats.cache_hit_bytes,stats.flushes,stats.peak_clean_bytes,stats.peak_dirty_bytes,stats.peak_device_writes,stats.peak_device_reads,stats.cache_shared_bytes,stats.cache_assembly_bytes,stats.cache_adopted_bytes).ok();});
        // Foreign stderr may end mid-line; supervisor evidence has its own frame.
        with_console(|c|{writeln!(c,"\nAluminOS: EXT4 C program owner=stopped mount=clean").ok();});
    }
    {
        crate::smp_runtime::stop_joined();
        with_console(|c|require(running.finish(c)));
        child_threads::report(require_workers);
    }
    if unsafe { context::thread_pointer() } != original_tp || unsafe { context::Controls::read() } != original_fp { fatal(); }
    // SAFETY: joined, no foreign frame or task can access the TCB/name. Backing
    // remains retained because this is the initial resident image, not unloading.
    require(unsafe { RUNTIME.get().unregister_tcb(tcb as *mut c_void) });
    // SAFETY: permanent backend was published by the joined initial task.
    let backend=unsafe {ACTIVE_BACKEND.load(Ordering::Acquire).as_ref()}.unwrap_or_else(||fatal());
    require(unsafe { backend.unregister_joined_task(handle.id()) });
    if !with_console(|c| {
        writeln!(c, "AluminOS: CXX entry=0 constructors={constructors} tls={tls_bytes} thread={tid} returned=true").ok();
        if !offscreen{writeln!(c, "AluminOS: DISPLAY ready width=1024 height=768").ok();}
        writeln!(c, "AluminOS: TEST PASS").ok();
        c.drain().ok();
    }) { fatal(); }
        board::exit(true,services().unwrap_or_else(||fatal()).psci);
    };
    crate::smp_runtime::enter_primary(dispatch);
}
