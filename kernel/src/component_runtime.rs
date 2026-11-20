//! Trusted single-CPU boot boundary. Native components remain safe Rust.
//! No IRQ/SMP entry, foreign unwinds, nested boundaries, or borrowed FS recovery.
use crate::board;
use alloc::{boxed::Box, format};
use aluminos_filesystem::{Filesystem, RamFilesystem};
use core::{
    cell::Cell,
    fmt::Write,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};

static BOUNDARY: AtomicBool = AtomicBool::new(false);
static PANICKING: AtomicBool = AtomicBool::new(false);
static FATAL: AtomicPtr<FatalContext> = AtomicPtr::new(ptr::null_mut());

/// The bootstrap unwind boundary is global, so native task switching must stay
/// outside it until panic and fatal-sink ownership become task-local.
pub fn native_threads_allowed() -> bool {
    #[cfg(feature="test-smp-host")]
    if crate::native_operation::active() { return false; }
    !BOUNDARY.load(Ordering::SeqCst)
        && !PANICKING.load(Ordering::SeqCst)
        && FATAL.load(Ordering::SeqCst).is_null()
}

struct FatalContext {
    console: *mut board::Console,
    psci: aluminos_acpi::Psci,
}
struct Scope;
impl Drop for Scope {
    fn drop(&mut self) {
        BOUNDARY.store(false, Ordering::SeqCst);
        FATAL.store(ptr::null_mut(), Ordering::SeqCst);
    }
}

pub fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    #[cfg(feature="native-mesa")]
    crate::mesa_runtime::panic_if_active();
    #[cfg(feature="test-smp-host")]
    crate::native_operation::panic_if_active();
    #[cfg(any(feature="test-browser",feature="test-cxx"))]
    if !BOUNDARY.load(Ordering::SeqCst) {
        if let Some(location)=info.location() {
            crate::application_runtime::with_console(|console| {
                writeln!(console,"AluminOS: kernel panic at {location}: {}",info.message()).ok();
            });
        }
    }
    if !BOUNDARY.load(Ordering::SeqCst) {crate::boot_journal::record_reason(format_args!("{info}"));}
    if PANICKING.swap(true, Ordering::SeqCst) {
        fatal("recursive-panic");
    }
    if !BOUNDARY.load(Ordering::SeqCst) {
        fatal("outside-boundary");
    }
    // The boundary exists only after heap initialization. Own the payload;
    // never retain PanicInfo references to the stack being unwound.
    let _ = unwinding::panic::begin_panic(Box::new(format!("{info}")));
    fatal("unwind-returned")
}

#[track_caller]
pub fn fatal(reason: &str) -> ! {
    crate::boot_journal::record_reason(format_args!("component fatal: {reason}"));
    // Take once before formatting: a panic in this sink cannot alias/reenter it.
    let context = FATAL.swap(ptr::null_mut(), Ordering::SeqCst);
    if !context.is_null() {
        // SAFETY: only catch_owned installs this private pointer, with its stack
        // context and exclusive console borrow alive until catch completes.
        // The component cannot access the console; interrupts/SMP are absent.
        // Taking the pointer gives the fatal sink its sole access, and exit
        // never returns. No safe API accepts a raw hook or caller-made context.
        let context = unsafe { &mut *context };
        // SAFETY: same exclusive scoped console ownership as above.
        let console = unsafe { &mut *context.console };
        writeln!(console, "AluminOS: COMPONENT FATAL {reason}").ok();
        writeln!(console, "AluminOS: TEST FAIL").ok();
        console.drain().ok();
        board::exit(false, context.psci);
    }
    #[cfg(all(target_arch="x86_64",feature="test-network"))]
    crate::arch::tco::reset_active_trial();
    crate::arch::halt()
}

// Private and monomorphic: no public generic catch that could resume borrowed
// mutable component state or run arbitrary code with console access.
fn catch_owned(console: &mut board::Console, psci: aluminos_acpi::Psci, drops: &Cell<usize>) {
    let mut context = FatalContext { console, psci };
    assert!(FATAL.load(Ordering::SeqCst).is_null());
    FATAL.store(&mut context, Ordering::SeqCst);
    let scope = Scope;
    BOUNDARY.store(true, Ordering::SeqCst);
    let result = unwinding::panic::catch_unwind(|| {
        // All filesystem allocations belong to this invocation and unwind with
        // it; no mutable filesystem reference crosses the catch boundary.
        let mut fs = RamFilesystem::new(1024 * 1024);
        let _outer = Guard(drops);
        fs.create_dir("/component").unwrap();
        fs.create_file("/component/owned").unwrap();
        fs.write("/component/owned", 0, &[0x5a; 8192]).unwrap();
        nested(fs, drops);
    });
    // The exception wrapper is released by catch_unwind; release its owned
    // payload before measuring the heap or allowing another panic to unwind.
    let caught = result.is_err();
    drop(result);
    PANICKING.store(false, Ordering::SeqCst);
    drop(scope);
    assert!(caught, "component must panic");
}

struct Guard<'a>(&'a Cell<usize>);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}
struct FatalDrop;
impl Drop for FatalDrop {
    fn drop(&mut self) {
        if crate::COMPONENT_FATAL {
            panic!("deliberate destructor panic");
        }
    }
}
#[inline(never)]
fn nested(fs: RamFilesystem, drops: &Cell<usize>) {
    let _middle = Guard(drops);
    innermost(fs, drops);
}
#[inline(never)]
fn innermost(mut fs: RamFilesystem, drops: &Cell<usize>) {
    let _inner = Guard(drops);
    let _fatal = FatalDrop;
    assert_eq!(fs.metadata("/component/owned").unwrap().len, 8192);
    panic!("deliberate owned filesystem panic");
}

pub fn smoke(console: &mut board::Console, psci: aluminos_acpi::Psci) {
    // A separately owned service survives both failed component generations.
    let mut sentinel = RamFilesystem::new(128);
    sentinel.create_file("/sentinel").unwrap();
    sentinel.write("/sentinel", 0, b"survives").unwrap();
    writeln!(console, "AluminOS: COMPONENT begin").expect("serial failed");
    for cycle in 1..=2 {
        let drops = Cell::new(0);
        let before = crate::HEAP.used_bytes();
        catch_owned(console, psci, &drops);
        assert_eq!(drops.get(), 3);
        assert_eq!(crate::HEAP.used_bytes(), before);
        // Restart with a fresh owned tree and exercise the complete CRUD path.
        crate::filesystem_smoke();
        let mut bytes = [0; 8];
        assert_eq!(sentinel.read("/sentinel", 0, &mut bytes).unwrap(), 8);
        assert_eq!(&bytes, b"survives");
        let after = crate::HEAP.used_bytes();
        assert_eq!(after, before);
        writeln!(console, "AluminOS: COMPONENT cycle={cycle} caught=1 drops=3 heap-before={before} heap-after={after} fresh=1 sentinel=1").expect("serial failed");
    }
    writeln!(console, "AluminOS: COMPONENT restart=ok").expect("serial failed");
}
