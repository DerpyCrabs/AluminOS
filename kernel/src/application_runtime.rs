//! Process-wide native ABI and boot services. Applications share this owner;
//! selecting an entry point cannot instantiate another libc or thread registry.
use crate::{acpi_host::BootstrapHost, arch, board, frame_owner::Frames};
#[cfg(not(feature="native-x86-kvm-wall-clock"))]
use aluminos_acpi::host::Host;
use alloc::boxed::Box;
use core::{cell::UnsafeCell, fmt::Write, ptr, sync::atomic::{AtomicBool,AtomicPtr,Ordering}};

pub(crate) const INITIAL_STACK_PAGES:u64=4096;
pub(crate) type Runtime=aluminos_libc_native_runtime::activation::Runtime<crate::personality_backend::Backend,128,8192,64>;
aluminos_libc_native_runtime::export_runtime!(RUNTIME,crate::personality_backend::Backend,128,8192,64,early_fatal);
#[cfg(any(feature="test-browser",feature="test-cxx-threads"))]
aluminos_libc_thread_runtime::export_threads!(THREADS,crate::personality_threads::Backend,early_fatal);

extern "C" fn early_fatal()->! {fatal("uninitialized-native-ABI")}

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

pub(crate) struct Services {
    pub(crate) host:&'static BootstrapHost,
    #[cfg(not(feature="native-x86-kvm-wall-clock"))]
    pub(crate) clock:board::network::Clock,
    #[cfg(feature="native-x86-kvm-wall-clock")]
    pub(crate) clock:board::network::FreshClock,
    pub(crate) psci:aluminos_acpi::Psci,
    console:UnsafeCell<board::Console>,
    console_busy:AtomicBool,
}
static SERVICES:AtomicPtr<Services>=AtomicPtr::new(ptr::null_mut());
pub(crate) fn services()->Option<&'static Services> {
    // SAFETY: the sole successful installation is retained for the OS lifetime.
    // Console access is private and separately serialized; all other fields are immutable.
    unsafe {SERVICES.load(Ordering::Acquire).as_ref()}
}
pub(crate) fn install(host:&'static BootstrapHost,frames:&'static Frames,
    config:&crate::boot_https::Config,console:board::Console,psci:aluminos_acpi::Psci)
    ->Result<(),&'static str> {
    if services().is_some(){return Err("native boot services already installed");}
    let seconds=config.unix_seconds(0).map_err(|_|"native boot time")?;
    #[cfg(feature="native-x86-kvm-wall-clock")]
    let clock=board::network::FreshClock::with_kvm(seconds,host,frames).ok_or("native clock")?;
    #[cfg(not(feature="native-x86-kvm-wall-clock"))]
    let clock={let _=frames;board::network::Clock::new(seconds,host.now_ns()).ok_or("native clock")?};
    let service=Box::into_raw(Box::new(Services{host,clock,psci,console:UnsafeCell::new(console),console_busy:AtomicBool::new(false)}));
    if SERVICES.compare_exchange(ptr::null_mut(),service,Ordering::Release,Ordering::Relaxed).is_err() {
        // SAFETY: failed publication left this allocation exclusively owned here.
        unsafe {drop(Box::from_raw(service));}
        return Err("native boot services already installed");
    }
    Ok(())
}
pub(crate) fn with_console(f:impl FnOnce(&mut board::Console))->bool {
    arch::runtime::with_local_interrupts_masked(|| {
        let Some(s)=services() else{return false;};
        if s.console_busy.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_err(){return false;}
        // SAFETY: the atomic excludes every console borrow; local masking prevents
        // a successor from waiting on a preempted writer. Closures cannot schedule.
        f(unsafe {&mut *s.console.get()});
        s.console_busy.store(false,Ordering::Release);
        true
    })
}
#[track_caller]
pub(crate) fn fatal(reason:&str)->! {
    crate::boot_journal::record_reason(format_args!("native runtime fatal: {reason}"));
    with_console(|c| {
        writeln!(c,"AluminOS: native-runtime fatal={reason}").ok();
        writeln!(c,"AluminOS: TEST FAIL").ok();c.drain().ok();
    });
    match services(){Some(s)=>board::exit(false,s.psci),None=>{
        #[cfg(all(target_arch="x86_64",feature="test-network"))]
        arch::tco::reset_active_trial();
        arch::halt()
    }}
}

/// Shared diagnostic sink; device services never select an application's console.
pub(crate) fn output(bytes:&[u8]) {
    if services().is_none(){fatal("console-before-install");}
    let mut failed=false;
    while !with_console(|console| {
        for &byte in bytes {
            if byte==b'\n' && console.put(b'\r').is_err(){failed=true;break;}
            if console.put(byte).is_err(){failed=true;break;}
        }
    }) {core::hint::spin_loop();}
    if failed{fatal("console-write");}
}

pub(crate) fn diagnostic(args:core::fmt::Arguments<'_>)->bool {
    log_line(format_args!("AluminOS: browser-native {args}"));
    true
}
/// Normal diagnostics survive contention for the physical serial console.
/// Arguments must be plain diagnostic data; formatting must not reenter logging.
pub(crate) fn log_line(args: core::fmt::Arguments<'_>) {
    if !with_console(|console| { let _ = writeln!(console, "{args}"); }) {
        board::journal_line(args);
    }
}

/// Mandatory lifecycle evidence uses the serialized output path. The emergency
/// diagnostic helper is try-only and may drop records under console contention.
pub(crate) fn record(args:core::fmt::Arguments<'_>){
    output(alloc::format!("AluminOS: browser-native {args}\n").as_bytes());
}

// Observed by the network owner without taking a lock on the application.
static FOREGROUND: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FOREGROUND_WAIT_NS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub(crate) fn foreground_wait_total() -> u64 {
    FOREGROUND_WAIT_NS.load(core::sync::atomic::Ordering::Relaxed)
}
pub(crate) fn foreground_wait_begin() -> u64 {
    FOREGROUND.swap(u64::MAX, core::sync::atomic::Ordering::AcqRel)
}
pub(crate) fn foreground_wait_end(previous: u64, elapsed: u64) {
    FOREGROUND_WAIT_NS.fetch_add(elapsed, core::sync::atomic::Ordering::Relaxed);
    let resumed = if previous >= 3 { previous.saturating_add(elapsed) } else { previous };
    FOREGROUND.store(resumed, core::sync::atomic::Ordering::Release);
}
pub(crate) fn foreground_entering() { FOREGROUND.store(1, core::sync::atomic::Ordering::Release); }
pub(crate) fn foreground_pumping(start_ns: u64) { FOREGROUND.store(start_ns.max(3), core::sync::atomic::Ordering::Release); }
pub(crate) fn foreground_returned() { FOREGROUND.store(2, core::sync::atomic::Ordering::Release); }
pub(crate) fn foreground_status(now_ms: u64) -> (&'static str, u64) {
    match FOREGROUND.load(core::sync::atomic::Ordering::Acquire) {
        u64::MAX => ("waiting", 0),
        0 => ("not-started", 0),
        1 => ("starting", 0),
        2 => ("between-events", 0),
        ns => ("dispatching", now_ms.saturating_sub(ns / 1_000_000)),
    }
}
