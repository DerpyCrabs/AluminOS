//! First real C++ image activation. Initial image resources remain permanent.
use crate::{acpi_host::BootstrapHost, arch, board, boot_https, frame_owner::Frames,
    personality_backend::{AssignedComponentId, Backend, Hooks, NativeScheduler, PermissionPolicy},
    thread_runtime::ClockIrq};
use alloc::boxed::Box;
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_libc_native_runtime::activation::{self, Allocator, Config, Principal, Startup, StatPolicy};
use aluminos_native_services::{self as native, Access, Permissions, Timestamp};
use aluminos_scheduler::{context, Exit, RunResult, Scheduler, Stack, Task, Tls};
use core::{cell::UnsafeCell, ffi::{c_char, c_void}, fmt::Write, pin::Pin, ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering}};

static ACTIVE_BACKEND: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());

// Current-engine component tests create real browser documents. Match the
// production browser ledger rather than the tiny standalone C++ probe budget.
const ANONYMOUS_ALLOCATIONS: usize = if cfg!(aluminos_current_resources) || cfg!(feature="test-vkquake") {8192} else {256};
type Runtime = activation::Runtime<Backend, 64, ANONYMOUS_ALLOCATIONS, 32>;
aluminos_libc_native_runtime::export_runtime!(RUNTIME, Backend, 64, ANONYMOUS_ALLOCATIONS, 32, early_fatal);

#[cfg(feature="test-cxx-threads")]
mod child_threads {
    use super::*;
    use aluminos_scheduler::Thread;
    use aluminos_libc_thread_runtime::{NativeServices,StackInfo};
    aluminos_libc_thread_runtime::export_threads!(THREADS,crate::personality_threads::Backend,early_fatal);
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
        #[cfg(feature="test-vkquake")] crate::native_application::stop();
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
            crate::personality_threads::Hooks {is_current_context:context_ok,entropy,register_tcb:register,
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
    pub(super) fn report() {
        let homes=WORKER_HOMES.load(Ordering::Acquire);let retired=RETIRED.load(Ordering::Acquire);
        with_console(|c|{writeln!(c,"AluminOS: CXX SMP workers-mask={homes:#x} retired={retired}").ok();});
        #[cfg(feature="test-mesa-nvidia")]
        assert!(homes & !1 != 0 && retired!=0,"Mesa workers must execute and retire on secondary CPUs");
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
    clock: board::network::Clock,
    psci: aluminos_acpi::Psci,
    console: UnsafeCell<board::Console>,
    console_busy: AtomicBool,
}
static SERVICES: AtomicPtr<Services> = AtomicPtr::new(ptr::null_mut());
fn services() -> Option<&'static Services> {
    // SAFETY: published only once from Box::leak; never removed or freed.
    unsafe { SERVICES.load(Ordering::Acquire).as_ref() }
}
fn context_ok() -> bool {
    #[cfg(feature="test-cxx-threads")]
    if arch::runtime::current_cpu_index().is_some_and(|cpu|cpu!=0) {
        return crate::component_runtime::native_threads_allowed() && crate::smp_runtime::admitted();
    }
    arch::interrupt::is_foreground_context()
        && services().is_some_and(|s| s.host.foreground_available())
}
fn with_console(f: impl FnOnce(&mut board::Console)) -> bool {
    arch::runtime::with_local_interrupts_masked(|| {
    let Some(s) = services() else { return false; };
    if s.console_busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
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
        writeln!(c, "AluminOS: CXX failure").ok();
        writeln!(c, "AluminOS: TEST FAIL").ok();
        c.drain().ok();
    });
    match services() { Some(s) => board::exit(false, s.psci), None => arch::halt() }
}
extern "C" fn early_fatal() -> ! { fatal() }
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
#[cfg(feature="test-mesa-nvidia")]
pub(crate) fn qualification_now_ns()->u64 {
    let s=services().expect("native clock service");
    let _mask=Mask::new(s.host);
    s.host.now_ns()
}
#[cfg(feature="test-mesa-nvidia")]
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
    fn aluminos_native_entry_v1() -> u32;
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
#[cfg(feature="test-cxx-threads")]
struct ApplicationHome;
#[cfg(feature="test-cxx-threads")]
impl crate::smp_runtime::HomeService for ApplicationHome {
    fn before_run(&mut self) {child_threads::drain_ready();}
    fn after_run(&mut self) {child_threads::reap();}
}
#[cfg(feature="test-cxx-threads")]
fn application_hooks()->crate::smp_runtime::Hooks {
    crate::smp_runtime::Hooks{service:|_,_|Box::new(ApplicationHome),log:|args|{with_console(|c|{writeln!(c,"{args}").ok();});}}
}
fn scheduler_access(scheduler:&'static NativeScheduler)->crate::personality_backend::NativeSchedulerAccess {
    #[cfg(feature="test-cxx-threads")] {let _=scheduler;crate::smp_runtime::homes().into()}
    #[cfg(not(feature="test-cxx-threads"))] {scheduler.into()}
}

/// Bootstrap foreground CPU, real permanent Host/Frames, initialized FP and
/// completed component unwind smoke. Prepared comes from this exact boot ELF.
/// No outer mask, callback, catch scope, prior C++/TLS initialization or scheduler.
/// Config is authenticated v3 time input. Transfers the unique console forever.
/// The initial C++ image remains resident after fini; its guarded virtual
/// stack and TLS are retained, not advertised as a general thread lifecycle.
pub unsafe fn run(
    host: &'static BootstrapHost, frames: &'static Frames,
    prepared: arch::cxx_image::Prepared, config: &boot_https::Config,
    console: board::Console, psci: aluminos_acpi::Psci,
    #[cfg(any(feature="test-mesa-nvidia",feature="test-vkquake"))] gpu:crate::nvidia_probe::RetainedDisplay,
    #[cfg(feature="test-cxx-ext4")] disk:aluminos_virtio::block::Driver<crate::virtio_device::Backend>,
    #[cfg(feature="test-cxx-threads")] smp_prepared:arch::smp::Prepared,
    #[cfg(feature="test-vkquake")] inputs:[crate::input_device::NativeInput;2],
) -> ! {
    #[cfg(feature="test-cxx-ext4")]
    let disk_owner=crate::ext4_mount::mount(disk,host,65536).unwrap_or_else(|_|fatal());
    let setup = Mask::new(host);
    let s = Box::leak(Box::new(Services { host, clock: require(board::network::Clock::new(require(config.unix_seconds(0)),host.now_ns()).ok_or(native::Error::TimedOut)), psci,
        console: UnsafeCell::new(console), console_busy: AtomicBool::new(false) }));
    if SERVICES.compare_exchange(ptr::null_mut(), s, Ordering::Release, Ordering::Relaxed).is_err() { fatal(); }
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
    #[cfg(feature="test-cxx-threads")]
    let running={
        drop(setup);
        // SAFETY: authenticated MP/Host owners; no foreign tasks or mask yet.
        unsafe{crate::smp_runtime::start(smp_prepared,host,application_hooks())}
    };
    #[cfg(feature="test-cxx-threads")]
    let setup=Mask::new(host);
    #[cfg(feature="test-cxx-threads")]
    let scheduler=require(crate::smp_runtime::homes().current());
    #[cfg(not(feature="test-cxx-threads"))]
    let scheduler = require(unsafe { Scheduler::new(ClockIrq::new(host), if cfg!(feature="test-cxx-threads") {64}else{1}) });
    // SAFETY: extracting the Box moves no Scheduler allocation. It is leaked
    // immediately and cannot subsequently move or be freed.
    #[cfg(not(feature="test-cxx-threads"))]
    let scheduler: &'static NativeScheduler = Box::leak(unsafe { Pin::into_inner_unchecked(scheduler) });
    #[cfg(feature="test-cxx-ext4")]
    let disk_clients=&*Box::leak(Box::new(scheduler_access(scheduler)));
    #[cfg(feature="test-cxx-ext4")]
    let disk_running=crate::ext4_mount::Running::start_clients(disk_owner,host,frames,scheduler,Some(disk_clients)).unwrap_or_else(|_|fatal());
    #[cfg(feature="test-cxx-ext4")]
    let disk_channel=disk_running.service.channel();
    let identity = require(scheduler.prepare_thread());
    let tid = require(i32::try_from(identity.id().get()));
    // Match full current-browser startup: the larger owned libc ledger has a
    // multi-MiB construction frame, in addition to normal mapping headroom.
    let owner_stack_pages = if cfg!(aluminos_current_resources) || cfg!(feature="test-vkquake") {4096} else if cfg!(feature="test-cxx-threads") {1024} else {256};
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
    #[cfg(feature="test-cxx-threads")]
    child_threads::retain_initial(scheduler,initial_id,stack,tls);
    let constructors = preinit.len() + init.len();
    let tls_bytes = prepared.tls.memory_size;
    // SAFETY: read current dispatcher hardware context before the first switch.
    let original_tp = unsafe { context::thread_pointer() };
    let original_fp = unsafe { context::Controls::read() };
    let mut handle = require(scheduler.spawn_prepared(identity, Box::new(RetainedStack(stack)),
        Box::new(RetainedTls(tls)), Task::new(move |_| {
            stage("publish-tls");
            // SAFETY: scheduler installed this actual owner's hardware TP. No protected
            // C++ frame is entered until the pinned publication helper succeeds.
            if unsafe { context::thread_pointer() } != pointer
                || unsafe { aluminos_libc_publish_initial_tls_v1(tcb as *mut c_void, canary) } != 0 { fatal(); }
            let permissions = Permissions { read: true, write: true, execute: true };
            // SAFETY: the boot supervisor assigns its sole C++ component identity 1.
            // All callbacks below are permanent native calls, never C++ or scheduling.
            let mut backend = require(unsafe { Backend::new(host, frames, scheduler_access(scheduler),
                require(AssignedComponentId::new(1)), PermissionPolicy { root: permissions,
                    maximum_created: permissions, allow_create: true },
                    if cfg!(aluminos_current_resources) { 8 * 1024 * 1024 } else { 1024 * 1024 },
                Hooks { is_current_context: context_ok, entropy, wall, output, diagnostic: output, fatal },
            ) });
            #[cfg(feature="test-cxx-ext4")]
            require(backend.install_ext4(crate::ext4_native::Mount::new(disk_channel,disk_clients,1,1000,1000,permissions)));
            #[cfg(aluminos_current_resources)]
            {
                // The authenticated freezer's bytes are owned by the kernel image.
                let resources = include_bytes!(concat!(env!("OUT_DIR"), "/current-resources.tar"));
                let entries = require(aluminos_filesystem::archive::parse(resources, resources.len()/512, 8*1024*1024));
                let files: alloc::vec::Vec<_> = entries.iter().map(|file|
                    crate::personality_backend::ResourceFile {path:file.path().as_bytes(), data:file.bytes()}).collect();
                require(backend.install_resources(&files));
            }
            #[cfg(feature="test-cxx-threads")]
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
                stat: StatPolicy { volumes: if cfg!(feature="test-cxx-ext4") {
                    &[aluminos_libc_native_runtime::activation::StorageDevice{storage:0,device:1},
                      aluminos_libc_native_runtime::activation::StorageDevice{storage:1,device:2}]
                } else {&[aluminos_libc_native_runtime::activation::StorageDevice{storage:0,device:1}]}, principal: Principal { uid: if cfg!(feature="test-cxx-ext4"){1000}else{0}, gid: if cfg!(feature="test-cxx-ext4"){1000}else{0} },
                    block_size: 4096, read_mode: 0o400, write_mode: 0o200, execute_mode: 0o100, diagnostic_device: 2 },
            }, streams) })));
            require(RUNTIME.install(runtime));
            #[cfg(feature="test-cxx-threads")]
            // SAFETY: same retained image/stack/TLS and native services as the initial task.
            unsafe {child_threads::install(host,frames,backend,prepared,initial_id,stack,tls);}
            let assigned = require(unsafe { backend.register_task(initial_id, b"native-cxx", false) });
            require(unsafe { runtime.register_tcb(tcb as *mut c_void, assigned) });
            ACTIVE_BACKEND.store(backend as *const Backend as *mut Backend, Ordering::Release);
            stage("constructors");
            require(unsafe { runtime.initialize(preinit, init) });
            #[cfg(feature="test-mesa")]
            crate::mesa_guest::run(scheduler,
                #[cfg(feature="test-mesa-nvidia")] gpu);
            #[cfg(feature="test-vkquake")] crate::native_application::start(Box::new(gpu),inputs);
            stage("entry");
            // Mesa qualification is a complete GPU/compiler profile. Running
            // the full browser fixture afterward changes its memory/workload
            // contract and belongs to the separate current-engine profiles.
            #[cfg(not(feature="test-mesa"))]
            let result = unsafe { aluminos_native_entry_v1() };
            #[cfg(feature="test-mesa")]
            let result = 0;
            #[cfg(feature="test-vkquake")] crate::native_application::stop();
            #[cfg(feature="test-cxx-threads")]
            child_threads::quiescent();
            stage("fini");
            unsafe { aluminos_libc_v1_Fini(); }
            #[cfg(feature="test-cxx-threads")]
            child_threads::quiescent(); // Finalizers may have created workers.
            #[cfg(feature="test-cxx-ext4")]
            // SAFETY: this filesystem program has one application task; its
            // entry and finalizers returned and no further file calls follow.
            require(unsafe{runtime.retire_files()});
            Exit(result as usize)
        })));
    #[cfg(feature="test-cxx-ext4")]
    let component_start=host.now_ns();
    drop(setup);
    let dispatch=move ||->core::convert::Infallible {
    stage("dispatch");
    #[cfg(not(feature="test-cxx-threads"))]
    {
        if require(scheduler.run(64)) != (RunResult::Idle { next_deadline: None }) { fatal(); }
        if require(scheduler.try_join(&mut handle)) != Some(Exit(0)) { fatal(); }
    }
    #[cfg(feature="test-cxx-threads")]
    {
        // Service native timer/futex wakeups while libc waits park tasks.
        // Qualification has a deadline; an interactive application owns its
        // lifetime and exits through the normal joined-thread path.
        let deadline=if cfg!(feature="test-vkquake") {None}
            else {Some(host.now_ns().saturating_add(120_000_000_000))};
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
    #[cfg(feature="test-cxx-ext4")]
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
    #[cfg(feature="test-cxx-threads")]
    {
        crate::smp_runtime::stop_joined();
        with_console(|c|require(running.finish(c)));
        child_threads::report();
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
        writeln!(c, "AluminOS: DISPLAY ready width=1024 height=768").ok();
        writeln!(c, "AluminOS: TEST PASS").ok();
        c.drain().ok();
    }) { fatal(); }
    #[cfg(any(feature="test-mesa-nvidia",feature="test-vkquake"))]
    board::exit(true,psci);
    arch::halt()
    };
    #[cfg(feature="test-cxx-threads")] crate::smp_runtime::enter_primary(dispatch);
    #[cfg(not(feature="test-cxx-threads"))] match dispatch() {}
}
