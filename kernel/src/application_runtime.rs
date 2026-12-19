//! Process-wide native ABI and boot services. Applications share this owner;
//! selecting an entry point cannot instantiate another libc or thread registry.
use crate::{acpi_host::BootstrapHost, arch, board, frame_owner::Frames};
use alloc::boxed::Box;
use aluminos_desktop::native_abi_ffi::*;
use core::{cell::UnsafeCell, fmt::Write, ptr, sync::atomic::{AtomicPtr,Ordering}};

pub(crate) const INITIAL_STACK_PAGES:u64=4096;
pub(crate) type Runtime=aluminos_libc_native_runtime::activation::Runtime<crate::personality_backend::Backend,128,8192,512>;
aluminos_libc_native_runtime::export_runtime!(RUNTIME,crate::personality_backend::Backend,128,8192,512,early_fatal);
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
    pub(crate) frames: &'static Frames,
    pub(crate) host:&'static BootstrapHost,
    pub(crate) clock:board::network::SystemClock,
    pub(crate) psci:aluminos_acpi::Psci,
    console:UnsafeCell<board::Console>,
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
    let clock=board::network::SystemClock::start(seconds,host,frames).ok_or("native clock")?;
    let mut service=Box::new(Services{host,frames,clock,psci,console:UnsafeCell::new(console)});
    if !nsa_services(ptr::from_mut(&mut *service) as u64, true) {
        return Err("native boot services already installed");
    }
    SERVICES.store(Box::into_raw(service), Ordering::Release);
    Ok(())
}
pub(crate) fn console_is_busy()->bool { nsa_runtime().console != 0 }
fn console_write(f: impl FnOnce(&mut board::Console, u64)) -> bool {
    arch::runtime::with_local_interrupts_masked(|| {
        let Some(s)=services() else{return false;};
        let token = nsa_console_enter();
        if token == 0 { return false; }
        // SAFETY: the unique console token excludes every other writer.
        f(unsafe {&mut *s.console.get()}, token);
        assert!(nsa_console_leave(token));
        true
    })
}
pub(crate) fn with_console(f:impl FnOnce(&mut board::Console))->bool {
    console_write(|console, _| f(console))
}

pub(crate) fn launch(application: u32, source: u64, software: bool) -> u32 {
    let ticket = crate::derpl_bridge::bs_producer_start();
    if ticket == 0 { return 0; }
    let result = nsa_launch(ticket, application, source, software);
    if result == 1 && crate::desktop_window::stopping() && nsa_launch_cancel(ticket) {
        join(ticket);
        return 0;
    }
    if result == 0 { join(ticket); }
    result
}

pub(crate) fn join(ticket: u64) {
    if crate::derpl_bridge::bs_producer_join(ticket) {
        crate::browser_owner::shell_owner().notify_compositor();
    }
}

#[track_caller]
pub(crate) fn fatal(reason:&str)->! {
    crate::boot_journal::record_reason(format_args!("native runtime fatal: {reason}"));
    with_console(|c| {
        writeln!(c,"AluminOS: native-runtime fatal={reason}").ok();
        writeln!(c,"AluminOS: TEST FAIL").ok();c.drain().ok();
    });
    match services(){Some(s)=>board::exit(false,s.psci),None=>{
        arch::reset_active_trial();
        arch::halt()
    }}
}

/// Shared diagnostic sink; device services never select an application's console.
pub(crate) fn output(bytes:&[u8]) {
    if services().is_none(){fatal("console-before-install");}
    let mut failed=false;
    while !console_write(|console, token| {
        let mut buffer = [0; 256];
        for chunk in bytes.chunks(buffer.len() / 2) {
            let len = nsa_console_bytes(token, chunk, &mut buffer);
            if buffer[..len].iter().any(|&byte| console.put(byte).is_err()) {
                failed = true;
                break;
            }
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
        crate::boot_console::journal_line(args);
    }
}

/// Mandatory lifecycle evidence uses the serialized output path. The emergency
/// diagnostic helper is try-only and may drop records under console contention.
pub(crate) fn record(args:core::fmt::Arguments<'_>){
    output(alloc::format!("AluminOS: browser-native {args}\n").as_bytes());
}

pub(crate) fn foreground_wait_begin() -> u64 { nsa_foreground(4, 0) }
pub(crate) fn foreground_wait_end(previous: u64, elapsed: u64) { nsa_wait_end(previous, elapsed); }
pub(crate) fn foreground_entering() { nsa_foreground(1, 0); }
pub(crate) fn foreground_pumping(start_ns: u64) { nsa_foreground(3, start_ns); }
pub(crate) fn foreground_returned() { nsa_foreground(2, 0); }
pub(crate) fn foreground_status(now_ms: u64) -> (&'static str, u64) {
    match nsa_runtime().foreground {
        u64::MAX => ("waiting", 0),
        0 => ("not-started", 0),
        1 => ("starting", 0),
        2 => ("between-events", 0),
        _ => ("dispatching", nsa_dispatch_ms(now_ms)),
    }
}
