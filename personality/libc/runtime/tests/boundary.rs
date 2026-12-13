//! Only this host test instantiates the private model. Production symbol checks
//! instantiate the separate parent's real Host/Frames/Scheduler backend.
use aluminos_libc_native_runtime::{abi, activation::*, native::*};
use std::{
    ffi::{CStr, c_char, c_void},
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
mod support;
use support::Backend;
extern "C" fn early_fatal() -> ! {
    std::process::exit(85)
}
aluminos_libc_native_runtime::export_runtime!(ACTIVE, Backend, 16, 16, 8, early_fatal);
static CALLBACKS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static PIN: AtomicUsize = AtomicUsize::new(0);
static ALLOC_SIZE: AtomicUsize = AtomicUsize::new(0);
unsafe extern "C" fn allocate(size: usize) -> *mut c_void {
    ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    // Deliberately reenter the personality just as mlibc's allocator does.
    let mut memory = ptr::null_mut();
    if unsafe { aluminos_libc_v1_AnonAllocate(size, &mut memory) } != 0 {
        return ptr::null_mut();
    }
    ALLOC_SIZE.store(size, Ordering::Relaxed);
    memory
}
unsafe extern "C" fn free(p: *mut c_void) {
    let e = unsafe { aluminos_libc_v1_AnonFree(p, ALLOC_SIZE.load(Ordering::Relaxed)) };
    if e != 0 {
        early_fatal()
    }
}
unsafe extern "C" fn init() {
    CALLBACKS.store(
        CALLBACKS.load(Ordering::Relaxed) * 10 + 1,
        Ordering::Relaxed,
    );
    unsafe { aluminos_libc_v1_Yield() };
}
unsafe extern "C" fn fini_a() {
    CALLBACKS.store(
        CALLBACKS.load(Ordering::Relaxed) * 10 + 2,
        Ordering::Relaxed,
    );
    unsafe { aluminos_libc_v1_Fini() };
}
unsafe extern "C" fn fini_b() {
    CALLBACKS.store(
        CALLBACKS.load(Ordering::Relaxed) * 10 + 3,
        Ordering::Relaxed,
    );
    unsafe { aluminos_libc_v1_Yield() };
}
fn config() -> Config {
    let arg = Box::leak(Box::new(*b"entry\0"));
    let argv = Box::leak(Box::new([
        arg.as_mut_ptr().cast::<c_char>(),
        ptr::null_mut(),
    ]));
    let envp = Box::leak(Box::new([ptr::null_mut()]));
    Config {
        startup: Startup {
            argc: 1,
            argv: argv.as_mut_ptr(),
            envc: 0,
            envp: envp.as_mut_ptr(),
        },
        cwd: b"/",
        fini: &[fini_a, fini_b],
        allocator: Allocator { allocate, free },
        stat: StatPolicy {
            volumes: &[aluminos_libc_native_runtime::activation::StorageDevice { storage: 2, device: 91 }],
            principal: Principal { uid: 12, gid: 34 },
            block_size: 4096,
            read_mode: 0o444,
            write_mode: 0o200,
            execute_mode: 0o100,
            diagnostic_device: 92,
        },
    }
}
fn setup() -> (&'static Backend, &'static Runtime<Backend, 16, 16, 8>) {
    let b = Box::leak(Box::new(Backend::new()));
    let options = abi::open(2, 0).unwrap().native;
    let streams = [
        Some((b.open(b"/input", options).unwrap(), Access::Read)),
        Some((b.open(b"/console", options).unwrap(), Access::Write)),
        Some((b.open(b"/console", options).unwrap(), Access::Write)),
    ];
    let r = Box::leak(Box::new(
        unsafe { Runtime::new(b, config(), streams) }.unwrap(),
    ));
    ACTIVE.install(r).unwrap();
    (b, r)
}
fn nested() {
    unsafe { aluminos_libc_v1_LibcLog(c"reentry".as_ptr()) };
}
fn opening_with_reserved_slot(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    nested();
    unsafe {
        assert_eq!(aluminos_libc_v1_Close(3), 9);
        assert_eq!(aluminos_libc_v1_Dup2(0, 0, 3), 16);
        for expected in 4..16 {
            let mut fd = -1;
            assert_eq!(aluminos_libc_v1_Open(c"nested".as_ptr(), 0, 0, &mut fd), 0);
            assert_eq!(fd, expected);
        }
        let before = b.opens.get(); let mut untouched = -17;
        assert_eq!(aluminos_libc_v1_Open(c"must-not-create".as_ptr(), 0o100 | 0o1000 | 2, 0o600, &mut untouched), 24);
        assert_eq!(untouched, -17); assert_eq!(b.opens.get(), before);
    }
}
fn replacing_openat_directory(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    let drops = b.files.get();
    unsafe {
        assert_eq!(aluminos_libc_v1_Close(3), 0);
        assert_eq!(b.files.get(), drops); // openat still owns the original directory.
        let mut fd = -1;
        assert_eq!(aluminos_libc_v1_Open(c"replacement".as_ptr(), 0, 0, &mut fd), 0);
        assert_eq!(fd, 3);
    }
}
fn cwd_io_reentry(b: &Backend) { assert_eq!(b.depth.get(), 0); nested(); }
fn change_cwd_during_mkdir(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    let drops = b.files.get();
    unsafe { assert_eq!(aluminos_libc_v1_Chdir(c"/other".as_ptr()), 0); }
    assert_eq!(b.files.get(), drops); // mkdir pins the old cwd until it finishes.
}
fn assert_cwd(expected: &[u8]) {
    let mut bytes = [0 as c_char; 128];
    unsafe {
        assert_eq!(aluminos_libc_v1_GetCwd(bytes.as_mut_ptr(), bytes.len()), 0);
        assert_eq!(CStr::from_ptr(bytes.as_ptr()).to_bytes(), expected);
    }
}
fn change_cwd_during_configuration(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    unsafe { assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 0); }
}
fn parked() {
    // This will fail with EBUSY because wait pins its tracked backing allocation.
    assert_eq!(
        unsafe { aluminos_libc_v1_AnonFree(PIN.load(Ordering::Relaxed) as *mut c_void, 4096) },
        16
    );
    nested();
}
fn preparing_with_full_reservation(b: &Backend) {
    // A synchronous interleaving at the real backend boundary: both the mask
    // and ledger lock must have ended before the slow allocation begins.
    assert_eq!(b.depth.get(), 0);
    // SAFETY: the test retains owners[0], containing an initialized i32, until
    // this synchronous allocation hook returns and all wake operations finish.
    assert_eq!(unsafe { aluminos_libc_v1_FutexWake(PIN.load(Ordering::Relaxed) as *mut i32, true) }, 2);
    let mut untouched = 1usize as *mut c_void;
    // SAFETY: output is a private writable local; the sentinel is never read
    // through as a pointer and must remain unchanged on allocation failure.
    assert_eq!(unsafe { aluminos_libc_v1_AnonAllocate(4096, &mut untouched) }, 12);
    assert_eq!(untouched as usize, 1);
}
fn closing_mapping_file(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    nested();
    let drops = b.files.get();
    unsafe {
        assert_eq!(aluminos_libc_v1_Close(15), 0);
        assert_eq!(b.files.get(), drops);
        assert_eq!(aluminos_libc_v1_Dup2(0, 0, 15), 0);
    }
}
fn preparing_mapping(b: &Backend) {
    assert_eq!(b.depth.get(), 0);
    // SAFETY: same retained initialized word as the anonymous preparation hook.
    assert_eq!(unsafe { aluminos_libc_v1_FutexWake(PIN.load(Ordering::Relaxed) as *mut i32, true) }, 2);
}
#[test]
fn c_boundary_semantics() {
    unsafe {
        let (b, r) = setup();
        for count in [1, 4, 64] {
            b.eligible_cpus.set(count);
            for key in [83, 84] {
                let mut reported = -1;
                assert_eq!(aluminos_libc_v1_Sysconf(key, &mut reported), 0);
                assert_eq!(reported, count as i64);
            }
        }
        b.eligible_cpus.set(0);
        let mut reported = -1;
        assert_ne!(aluminos_libc_v1_Sysconf(84, &mut reported), 0);
        assert_eq!(reported, -1);
        b.eligible_cpus.set(1);
        assert_eq!(ACTIVE.install(r), Err(Error::Busy));
        let mut argc = -1;
        let mut argv = ptr::null_mut();
        let mut envp = ptr::null_mut();
        aluminos_libc_v1_Startup(&mut argc, &mut argv, &mut envp);
        assert_eq!(argc, 1);
        assert_eq!(CStr::from_ptr(*argv).to_bytes(), b"entry");
        assert!((*envp).is_null());
        aluminos_libc_v1_Startup(&mut argc, &mut argv, &mut envp);
        assert_eq!(argc, 1);
        b.hook.set(Some(nested));
        let browser = aluminos_libc_native_runtime::browser::BrowserConfig {
            executable_path: b"/browser", hostname: b"test", clock_ticks_per_second: 100, physical_pages: 4096,
        };
        b.metadata_error.set(Some(Error::Io));
        assert_eq!(r.configure_browser(browser), Err(Error::Io)); assert_cwd(b"/");
        b.metadata_error.set(None);
        b.open_hook.set(Some(change_cwd_during_configuration));
        b.reenter_metadata.set(true);
        assert_eq!(r.configure_browser(browser), Err(Error::Busy)); assert_cwd(b"/dir");
        assert_eq!(aluminos_libc_v1_Chdir(c"/".as_ptr()), 0);
        let opens_before = b.opens.get();
        assert_eq!(r.configure_browser(browser), Ok(()));
        assert_eq!(b.opens.get(), opens_before); // Uses the pinned cwd capability.
        assert_eq!(r.configure_browser(browser), Err(Error::Busy));
        b.reenter_metadata.set(false);
        r.initialize(&[], &[init]).unwrap();
        assert_eq!(r.initialize(&[], &[]), Err(Error::Busy));
        assert_eq!(r.retire_files(),Err(Error::Busy));
        assert_eq!(CALLBACKS.load(Ordering::Relaxed), 1);
        assert_eq!(aluminos_libc_v1_GetPid(), 19);
        assert_eq!(aluminos_libc_v1_FutexTid(), 23);
        assert_eq!(aluminos_libc_v1_Isatty(1), 0);
        let mut written = -9;
        b.reenter_read.set(true);
        assert_eq!(
            aluminos_libc_v1_Write(1, c"ok".as_ptr().cast(), 2, &mut written),
            0
        );
        b.reenter_read.set(false);
        assert_eq!(written, 2);
        let mut staged = -1;
        b.open_hook.set(Some(opening_with_reserved_slot));
        assert_eq!(aluminos_libc_v1_Open(c"reserved".as_ptr(), 2, 0, &mut staged), 0);
        assert_eq!(staged, 3); assert_eq!(aluminos_libc_v1_Close(staged), 0);
        for fd in 4..16 { assert_eq!(aluminos_libc_v1_Close(fd), 0); }
        b.fail.set(true); staged = -17;
        assert_eq!(aluminos_libc_v1_Open(c"fails".as_ptr(), 2, 0, &mut staged), 2);
        assert_eq!(staged, -17); b.fail.set(false);
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(), 0, 0, &mut staged), 0);
        assert_eq!(staged, 3); // failed open relinquished its reservation.
        b.relative_open_hook.set(Some(replacing_openat_directory));
        let drops = b.files.get();
        assert_eq!(r.openat(3, c"child".as_ptr(), 0, 0, &mut staged), 0);
        assert_eq!(staged, 4); assert_eq!(b.files.get(), drops + 1);
        let mut child_path = ptr::null_mut();
        assert_eq!(aluminos_libc_v1_FdToPath(staged, &mut child_path), 0);
        assert_eq!(CStr::from_ptr(child_path).to_bytes(), b"/dir/child");
        free(child_path.cast());
        assert_eq!(aluminos_libc_v1_Close(3), 0);
        assert_eq!(aluminos_libc_v1_Close(4), 0);
        let mut fd = -7;
        assert_eq!(aluminos_libc_v1_Open(c"file".as_ptr(), 2, 0, &mut fd), 0);
        assert_eq!(fd, 3);
        let mut untouched = 811;
        assert_eq!(
            aluminos_libc_v1_Open(c"x".as_ptr(), 0x40000000, 0, &mut untouched),
            95
        );
        assert_eq!(untouched, 811);
        assert_eq!(aluminos_libc_v1_Dup2(fd, 0, 10), 0);
        let mut buf = [0u8; 2];
        let mut read = -9;
        b.reenter_read.set(true);
        assert_eq!(
            aluminos_libc_v1_Read(fd, buf.as_mut_ptr().cast(), 2, &mut read),
            0
        );
        b.reenter_read.set(false);
        assert_eq!(read, 2);
        b.reenter_metadata.set(true);
        let mut pos = -9;
        assert_eq!(aluminos_libc_v1_Seek(10, 0, 1, &mut pos), 0);
        assert_eq!(pos, 2);
        b.reenter_metadata.set(false);
        // The native read callback reenters the exported runtime. Pread must
        // have released table admission and its IRQ mask before this point.
        b.reenter_read.set(true);
        let mut positional = [0; 2];
        assert_eq!(aluminos_libc_v1_Pread(fd, positional.as_mut_ptr().cast(), 2, 1, &mut read), 0);
        b.reenter_read.set(false);
        assert_eq!(read, 2);
        assert_eq!(&positional, &b.data.borrow()[1..3]);
        assert_eq!(aluminos_libc_v1_Seek(10, 0, 1, &mut pos), 0);
        assert_eq!(pos, 2);

        assert_eq!(aluminos_libc_v1_Seek(10, 0, 99, &mut pos), 22);
        assert_eq!(pos, 2);
        let mut path = ptr::null_mut();
        let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
        b.reenter_metadata.set(true);
        assert_eq!(aluminos_libc_v1_FdToPath(fd, &mut path), 0);
        b.reenter_metadata.set(false);
        assert_eq!(CStr::from_ptr(path).to_bytes(), b"/file");
        assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), allocations_before + 1);
        free(path.cast());
        let mut stat = abi::Stat {
            inode: 999,
            ..Default::default()
        };
        b.reenter_metadata.set(true);
        assert_eq!(aluminos_libc_v1_Stat(2, fd, ptr::null(), 0, &mut stat), 0);
        assert_eq!(aluminos_libc_v1_Stat(1, -999, c"/file".as_ptr(), 0, &mut stat), 0);
        assert_eq!(aluminos_libc_v1_Stat(1, -999, c"file".as_ptr(), 0, &mut stat), 0);
        b.reenter_metadata.set(false);
        assert_eq!(stat.device, 91);
        assert_eq!(stat.inode, 7);
        assert_eq!(stat.uid, 12);
        assert_eq!(stat.gid, 34);
        assert_eq!(stat.blocks, 1);
        assert_eq!(stat.mode, 0o100644);
        assert_eq!(aluminos_libc_v1_Stat(0, fd, ptr::null(), 0, &mut stat), 22);
        assert_eq!(stat.inode, 7);
        assert_eq!(
            aluminos_libc_v1_Stat(1, -999, c"relative".as_ptr(), 0x800 | 0x100, &mut stat),
            0
        );
        assert_eq!(
            aluminos_libc_v1_Stat(3, fd, c"".as_ptr(), 0x1000, &mut stat),
            0
        );
        assert_eq!(
            aluminos_libc_v1_Stat(3, fd, c"child".as_ptr(), 0, &mut stat),
            20
        );
        let mut dir = -1;
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(), 0, 0, &mut dir), 0);
        b.reenter_metadata.set(true);
        let mut entries = [0u8; 64]; let mut entry_bytes = usize::MAX;
        assert_eq!(r.read_entries(dir, entries.as_mut_ptr().cast(), entries.len(), &mut entry_bytes), 0);
        assert_eq!(entry_bytes, 0);
        assert_eq!(aluminos_libc_v1_Seek(dir, 0, 0, &mut pos), 0);
        b.reenter_metadata.set(false);
        let metadata_calls = b.metadata_calls.get();
        let kind_calls = b.kind_calls.get();
        assert_eq!(
            aluminos_libc_v1_Stat(3, dir, c"child".as_ptr(), 0, &mut stat),
            0
        );
        assert_eq!(b.metadata_calls.get(), metadata_calls);
        assert_eq!(b.kind_calls.get(), kind_calls + 1);
        b.deny_search.set(true);
        assert_eq!(aluminos_libc_v1_Stat(3, dir, c"child".as_ptr(), 0, &mut stat), 13);
        b.deny_search.set(false);


        assert_eq!(
            aluminos_libc_v1_Stat(3, -100, c"child".as_ptr(), 0, &mut stat),
            0
        );
        assert_eq!(
            aluminos_libc_v1_Stat(3, -999, c"/absolute".as_ptr(), 0, &mut stat),
            0
        );
        stat.inode = 999;
        assert_eq!(
            aluminos_libc_v1_Stat(3, dir, c"child".as_ptr(), 0x400000, &mut stat),
            22
        );
        assert_eq!(stat.inode, 999);
        let mut seconds = 811;
        let mut nanos = 812;
        assert_eq!(aluminos_libc_v1_ClockGet(888, &mut seconds, &mut nanos), 22);
        assert_eq!((seconds, nanos), (811, 812));
        b.time.set(Some(Timestamp {
            seconds: 42,
            nanos: 17,
        }));
        assert_eq!(aluminos_libc_v1_ClockGet(1, &mut seconds, &mut nanos), 0);
        assert_eq!((seconds, nanos), (42, 17));
        let mut entropy = [0x44u8; 16];
        assert_eq!(
            aluminos_libc_v1_GetEntropy(entropy.as_mut_ptr().cast(), 16),
            95
        );
        assert_eq!(entropy, [0x44; 16]);
        b.entropy_ok.set(true);
        assert_eq!(
            aluminos_libc_v1_GetEntropy(entropy.as_mut_ptr().cast(), 16),
            0
        );
        assert_eq!(entropy, [0xa5; 16]);
        let tcb = Box::leak(Box::new([0u64; 19])).as_mut_ptr().cast();
        r.register_tcb(tcb, TaskId::assigned(23).unwrap()).unwrap();
        assert_eq!(
            r.register_tcb(tcb, TaskId::assigned(23).unwrap()),
            Err(Error::AlreadyExists)
        );
        let mut name = [0x44 as c_char; 16];
        assert_eq!(
            aluminos_libc_v1_ThreadGetname(tcb, name.as_mut_ptr(), 16),
            0
        );
        assert_eq!(CStr::from_ptr(name.as_ptr()).to_bytes(), b"task");
        assert_eq!(aluminos_libc_v1_ThreadSetname(tcb, c"StyleWorker 0".as_ptr()), 0);
        assert_eq!(aluminos_libc_v1_ThreadSetname(tcb, c"0123456789abcdef".as_ptr()), 34);
        assert_eq!(aluminos_libc_v1_ThreadGetname(tcb, name.as_mut_ptr(), 16), 0);
        assert_eq!(CStr::from_ptr(name.as_ptr()).to_bytes(), b"StyleWorker 0");
        name.fill(0x44);
        assert_eq!(
            aluminos_libc_v1_ThreadGetname(ptr::null_mut(), name.as_mut_ptr(), 16),
            3
        );
        assert_eq!(
            aluminos_libc_v1_ThreadGetname(tcb, name.as_mut_ptr(), 4),
            34
        );
        assert_eq!(name, [0x44; 16]);
        let mut memory = ptr::null_mut();
        assert_eq!(aluminos_libc_v1_AnonAllocate(4096, &mut memory), 0);
        (memory as *mut i32).write(5);
        PIN.store(memory as usize, Ordering::Relaxed);
        b.hook.set(Some(parked));
        assert_eq!(
            aluminos_libc_v1_FutexWait(memory.cast(), 5, ptr::null()),
            110
        );
        assert_eq!(
            aluminos_libc_v1_FutexWait(memory.cast(), 4, ptr::null()),
            11
        );
        b.hook.set(Some(nested));
        assert_eq!(aluminos_libc_v1_FutexWake(memory.cast(), true), 2);
        assert_eq!(aluminos_libc_v1_FutexWakeCount(memory.cast(), true), -2);
        assert_eq!(aluminos_libc_v1_AnonFree(memory, 4096), 0);
        assert_eq!(aluminos_libc_v1_AnonFree(memory, 4096), 22);
        // Synthetic aligned lease exercises the actual exported ABI and exact free.
        let mut aligned = 1usize as *mut c_void;
        assert_eq!(aluminos_libc_v1_AnonAllocateAligned(4097, 4097, &mut aligned), 22);
        assert_eq!(aligned as usize, 1);
        assert_eq!(aluminos_libc_v1_AnonAllocateAligned(4097, 262144, ptr::null_mut()), 22);
        assert_eq!(aluminos_libc_v1_AnonAllocateAligned(4097, 262144, &mut aligned), 0);
        assert_eq!(aligned as usize % 262144, 0);
        assert_eq!(aluminos_libc_v1_AnonFree(aligned, 8192), 22);
        assert_eq!(aluminos_libc_v1_AnonFree(aligned, 4097), 0);
        assert_eq!(aluminos_libc_v1_AnonFree(aligned, 4097), 22);
        // Reserve the last anonymous slot, then interleave a wake and another
        // allocation from inside backend preparation. Failure must roll back
        // its reservation; retries may not gradually consume capacity.
        b.hook.set(None);
        let mut owners = [ptr::null_mut(); 15];
        for owner in &mut owners { assert_eq!(aluminos_libc_v1_AnonAllocate(4096, owner), 0); }
        (owners[0] as *mut i32).write(0);
        PIN.store(owners[0] as usize, Ordering::Relaxed);
        for _ in 0..32 {
            b.allocation_hook.set(Some(preparing_with_full_reservation));
            b.fail.set(true);
            let mut untouched = 1usize as *mut c_void;
            assert_eq!(aluminos_libc_v1_AnonAllocate(4096, &mut untouched), 12);
            assert_eq!(untouched as usize, 1);
            b.fail.set(false);
        }
        let mut last = ptr::null_mut();
        b.allocation_hook.set(Some(preparing_with_full_reservation));
        assert_eq!(aluminos_libc_v1_AnonAllocate(4096, &mut last), 0);
        // The synthetic mapper returns Unsupported. Repeated errors must free
        // mapping capacity and permit a real pin/wake during its preparation.
        for _ in 0..32 {
            b.mapping_hook.set(Some(preparing_mapping));
            let mut untouched = 1usize as *mut c_void;
            assert_eq!(r.vm_map(ptr::null_mut(),4096,3,0x22,-1,0,&mut untouched),95);
            assert_eq!(untouched as usize,1);
        }
        let mut mapping_fd = -1;
        assert_eq!(aluminos_libc_v1_Open(c"/mapping-source".as_ptr(), 0, 0, &mut mapping_fd), 0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd, 0, 15), 0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd), 0);
        let drops = b.files.get();
        b.mapping_hook.set(Some(closing_mapping_file));
        let mut untouched = 1usize as *mut c_void;
        assert_eq!(r.vm_map(ptr::null_mut(),4096,1,2,15,0,&mut untouched),95);
        assert_eq!(untouched as usize,1);
        assert_eq!(b.mapped_file.borrow().as_deref(),Some(b"/mapping-source".as_slice()));
        assert_eq!(b.files.get(),drops+1);
        for _ in 0..32 {
            b.mapping_hook.set(Some(preparing_mapping));
            assert_eq!(r.vm_map(ptr::null_mut(),4096,1,2,15,0,&mut untouched),95);
            assert_eq!(untouched as usize,1);
        }
        assert_eq!(aluminos_libc_v1_Close(15),0);
        assert_eq!(aluminos_libc_v1_Isatty(-1),9);
        assert_eq!(aluminos_libc_v1_Open(c"/terminal-source".as_ptr(), 2, 0, &mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        b.terminal_hook.set(Some(closing_mapping_file));
        let drops = b.files.get();
        assert_eq!(aluminos_libc_v1_Isatty(15),25);
        assert_eq!(b.terminal_file.borrow().as_deref(),Some(b"/terminal-source".as_slice()));
        assert_eq!(b.files.get(),drops+1);
        assert_eq!(aluminos_libc_v1_Close(15),0);
        assert_eq!(aluminos_libc_v1_Ftruncate(-1,0),9);
        assert_eq!(aluminos_libc_v1_Open(c"/truncate-readonly".as_ptr(), 0, 0, &mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Ftruncate(mapping_fd,0),9);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        assert!(b.truncate_calls.borrow().is_empty());
        assert_eq!(aluminos_libc_v1_Open(c"/truncate-source".as_ptr(), 2, 0, &mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Ftruncate(15,usize::MAX),22);
        assert!(b.truncate_calls.borrow().is_empty());
        assert_eq!(aluminos_libc_v1_Ftruncate(15,3),95);
        let before = b.data.borrow().clone();
        b.truncate_result.set(Err(Error::Io));
        assert_eq!(aluminos_libc_v1_Ftruncate(15,3),5);
        assert_eq!(*b.data.borrow(),before);
        b.truncate_result.set(Ok(()));
        assert_eq!(aluminos_libc_v1_Seek(15,27,0,&mut pos),0);
        assert_eq!(aluminos_libc_v1_Ftruncate(15,0),0);
        assert_eq!(aluminos_libc_v1_Seek(15,0,1,&mut pos),0);
        assert_eq!(pos,27); // Shrink does not reposition an open description.
        assert_eq!(aluminos_libc_v1_Ftruncate(15,8),0);
        assert_eq!(&*b.data.borrow(), &[0;8]);
        b.truncate_hook.set(Some(closing_mapping_file));
        let drops = b.files.get();
        assert_eq!(aluminos_libc_v1_Ftruncate(15,3),0);
        assert_eq!(b.files.get(),drops+1);
        assert_eq!(b.data.borrow().len(),3);
        assert_eq!(&*b.truncate_calls.borrow(), &[(b"/truncate-source".to_vec(),3),(b"/truncate-source".to_vec(),3),(b"/truncate-source".to_vec(),0),(b"/truncate-source".to_vec(),8),(b"/truncate-source".to_vec(),3)]);
        assert_eq!(aluminos_libc_v1_Close(15),0);
        assert_eq!(aluminos_libc_v1_Fchmod(-1,0o600),9);
        assert_eq!(aluminos_libc_v1_Open(c"/chmod-readonly".as_ptr(),0,0,&mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        b.chmod_hook.set(Some(closing_mapping_file));
        assert_eq!(aluminos_libc_v1_Fchmod(15,0o751),0);
        assert_eq!(b.chmod_calls.borrow().last().unwrap(),&(b"/chmod-readonly".to_vec(),abi::creation_permissions(0o751).unwrap()));
        assert_eq!(aluminos_libc_v1_Close(15),0);
        b.chmod_result.set(Err(Error::NotOwner));assert_eq!(aluminos_libc_v1_Chmod(c"/owned-by-another".as_ptr(),0o600),1);
        b.chmod_result.set(Err(Error::Denied));assert_eq!(aluminos_libc_v1_Chmod(c"/unsearchable/file".as_ptr(),0o600),13);
        b.chmod_result.set(Err(Error::Io));assert_eq!(aluminos_libc_v1_Chmod(c"/io".as_ptr(),0o600),5);
        b.chmod_result.set(Ok(()));
        let count=b.chmod_calls.borrow().len();assert_eq!(aluminos_libc_v1_Chmod(c"/special".as_ptr(),0o4755),95);assert_eq!(b.chmod_calls.borrow().len(),count);
        assert_eq!(aluminos_libc_v1_Chmod(c"".as_ptr(),0o600),2);
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()),0);b.chmod_hook.set(Some(change_cwd_during_mkdir));
        assert_eq!(aluminos_libc_v1_Chmod(c"relative".as_ptr(),0o640),0);
        assert_eq!(b.chmod_calls.borrow().last().unwrap(),&(b"/dir/relative".to_vec(),abi::creation_permissions(0o640).unwrap()));
        assert_eq!(aluminos_libc_v1_Fsync(-1),9);
        assert_eq!(aluminos_libc_v1_Open(c"/sync-source".as_ptr(), 2, 0, &mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Fdatasync(15),95);
        b.sync_result.set(Err(Error::Io));
        assert_eq!(aluminos_libc_v1_Fsync(15),5);
        b.sync_result.set(Ok(())); b.sync_hook.set(Some(closing_mapping_file));
        let drops = b.files.get();
        assert_eq!(aluminos_libc_v1_Fsync(15),0);
        assert_eq!(b.files.get(),drops+1);
        assert_eq!(&*b.sync_calls.borrow(), &[
            (b"/sync-source".to_vec(),true), (b"/sync-source".to_vec(),false), (b"/sync-source".to_vec(),false),
        ]);
        assert_eq!(aluminos_libc_v1_Close(15),0);

        assert_eq!(aluminos_libc_v1_AnonFree(last,4096),0);
        for owner in owners { assert_eq!(aluminos_libc_v1_AnonFree(owner,4096),0); }
        assert_eq!(aluminos_libc_v1_Read(fd, ptr::null_mut(), 2, &mut read), 22);
        assert_eq!(aluminos_libc_v1_Read(fd, ptr::null_mut(), 0, &mut read), 0);
        b.open_hook.set(Some(cwd_io_reentry)); b.reenter_metadata.set(true);
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 0); assert_cwd(b"/dir");
        let before=b.removed.borrow().len();
        assert_eq!(aluminos_libc_v1_Unlinkat(-100,c"".as_ptr(),0),2);
        assert_eq!(aluminos_libc_v1_Unlinkat(-1,c"child".as_ptr(),0),9);
        assert_eq!(aluminos_libc_v1_Unlinkat(-100,c"child".as_ptr(),1),22);
        assert_eq!(b.removed.borrow().len(),before);
        b.remove_hook.set(Some(change_cwd_during_mkdir));
        let drops=b.files.get();
        assert_eq!(aluminos_libc_v1_Unlinkat(-100,c"victim".as_ptr(),0),0);
        assert_eq!(b.files.get(),drops+1);assert_cwd(b"/other");
        assert_eq!(b.removed.borrow()[before],(b"/dir/victim".to_vec(),false));
        assert_eq!(aluminos_libc_v1_Unlinkat(-1,c"/absolute-victim".as_ptr(),0),0);
        assert_eq!(aluminos_libc_v1_Rmdir(c"empty".as_ptr()),0);
        assert_eq!(b.removed.borrow()[before+2],(b"/other/empty".to_vec(),true));
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(),0,0,&mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        b.remove_hook.set(Some(closing_mapping_file));let drops=b.files.get();
        assert_eq!(aluminos_libc_v1_Unlinkat(15,c"fd-victim".as_ptr(),0),0);
        assert_eq!(b.files.get(),drops+1);
        assert_eq!(b.removed.borrow().last().unwrap(),&(b"/dir/fd-victim".to_vec(),false));
        assert_eq!(aluminos_libc_v1_Close(15),0);
        assert_eq!(aluminos_libc_v1_Open(c"/file".as_ptr(),0,0,&mut mapping_fd),0);
        let calls=b.removed.borrow().len();
        assert_eq!(aluminos_libc_v1_Unlinkat(mapping_fd,c"child".as_ptr(),0),20);
        assert_eq!(b.removed.borrow().len(),calls);
        assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        let calls=b.renamed.borrow().len();
        assert_eq!(aluminos_libc_v1_Rename(c"".as_ptr(),c"target".as_ptr()),2);
        assert_eq!(aluminos_libc_v1_Renameat(-1,c"source".as_ptr(),-100,c"target".as_ptr()),9);
        assert_eq!(aluminos_libc_v1_Renameat(-100,c"source".as_ptr(),-1,c"target".as_ptr()),9);
        assert_eq!(b.renamed.borrow().len(),calls);
        assert_eq!(aluminos_libc_v1_Renameat(-1,c"/source".as_ptr(),-1,c"/target".as_ptr()),0);
        assert_eq!(b.renamed.borrow().last().unwrap(),&(b"/source".to_vec(),b"/target".to_vec()));
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()),0);
        b.rename_hook.set(Some(change_cwd_during_mkdir));
        assert_eq!(aluminos_libc_v1_Rename(c"source".as_ptr(),c"target".as_ptr()),0);
        assert_eq!(b.renamed.borrow().last().unwrap(),&(b"/dir/source".to_vec(),b"/dir/target".to_vec()));assert_cwd(b"/other");
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(),0,0,&mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Dup2(mapping_fd,0,15),0);assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        b.rename_hook.set(Some(closing_mapping_file));let drops=b.files.get();
        assert_eq!(aluminos_libc_v1_Renameat(15,c"source".as_ptr(),15,c"target".as_ptr()),0);
        assert_eq!(b.files.get(),drops+1);assert_eq!(b.renamed.borrow().last().unwrap(),&(b"/dir/source".to_vec(),b"/dir/target".to_vec()));
        let calls=b.renamed.borrow().len();
        assert_eq!(aluminos_libc_v1_Renameat(15,c"source".as_ptr(),-100,c"target".as_ptr()),20);
        assert_eq!(aluminos_libc_v1_Renameat(-100,c"source".as_ptr(),15,c"target".as_ptr()),20);
        assert_eq!(b.renamed.borrow().len(),calls);assert_eq!(aluminos_libc_v1_Close(15),0);
        b.rename_result.set(Err(Error::Denied));assert_eq!(aluminos_libc_v1_Rename(c"source".as_ptr(),c"target".as_ptr()),13);b.rename_result.set(Ok(()));
        b.remove_result.set(Err(Error::Denied));
        assert_eq!(aluminos_libc_v1_Unlinkat(-100,c"denied".as_ptr(),0),13);
        b.remove_result.set(Ok(()));
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()),0);
        b.mkdir_hook.set(Some(change_cwd_during_mkdir));
        let drops = b.files.get();
        assert_eq!(aluminos_libc_v1_Mkdir(c"new".as_ptr(), 0o700), 0);
        assert_eq!(b.files.get(), drops + 1); assert_cwd(b"/other");
        assert_eq!(b.created_directories.borrow()[0].0, b"/dir/new");
        assert_eq!(b.created_directories.borrow()[0].1, Permissions { read: true, write: true, execute: true }.into());
        b.mkdir_hook.set(Some(cwd_io_reentry));
        assert_eq!(aluminos_libc_v1_Mkdir(c"/absolute-new".as_ptr(), 0o500), 0);
        assert_eq!(b.created_directories.borrow()[1].0, b"/absolute-new");
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(), 0, 0, &mut mapping_fd), 0);
        assert_eq!(aluminos_libc_v1_Mkdirat(mapping_fd, c"child".as_ptr(), 0o700), 0);
        assert_eq!(b.created_directories.borrow().last().unwrap().0, b"/dir/child");
        assert_eq!(aluminos_libc_v1_Close(mapping_fd), 0);
        assert_eq!(aluminos_libc_v1_Mkdirat(-1, c"child".as_ptr(), 0o700), 9);
        assert_eq!(aluminos_libc_v1_Chdir(c"/file".as_ptr()), 20); assert_cwd(b"/other");
        b.deny_search.set(true);
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 13); assert_cwd(b"/other");
        b.deny_search.set(false); b.metadata_error.set(Some(Error::Io));
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 5); assert_cwd(b"/other");
        b.metadata_error.set(None); b.path_error.set(Some(Error::Io));
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 5);
        let mut cwd_bytes=[0x55 as c_char;128];
        assert_eq!(aluminos_libc_v1_GetCwd(cwd_bytes.as_mut_ptr(),cwd_bytes.len()),5);
        assert_eq!(cwd_bytes,[0x55 as c_char;128]);
        b.path_error.set(None);assert_cwd(b"/other");
        assert_eq!(aluminos_libc_v1_Chdir(c"/dir".as_ptr()), 0);
        b.relative_open_hook.set(Some(cwd_io_reentry));
        assert_eq!(aluminos_libc_v1_Chdir(c"child".as_ptr()), 0); assert_cwd(b"/dir/child");
        *b.path_override.borrow_mut()=Some(b"/renamed/child".to_vec());assert_cwd(b"/renamed/child");
        let mut short=[0x55 as c_char;4];assert_eq!(aluminos_libc_v1_GetCwd(short.as_mut_ptr(),short.len()),34);assert_eq!(short,[0x55 as c_char;4]);
        *b.path_override.borrow_mut()=None;
        let drops=b.files.get();b.path_hook.set(Some(change_cwd_during_mkdir));assert_cwd(b"/dir/child");
        assert_eq!(b.files.get(),drops+1);assert_cwd(b"/other");
        assert_eq!(aluminos_libc_v1_Fchdir(-1),9);assert_cwd(b"/other");
        assert_eq!(aluminos_libc_v1_Open(c"/file".as_ptr(),0,0,&mut mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Fchdir(mapping_fd),20);assert_cwd(b"/other");assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);
        assert_eq!(aluminos_libc_v1_Open(c"/dir".as_ptr(),0,0,&mut mapping_fd),0);
        b.deny_search.set(true);assert_eq!(aluminos_libc_v1_Fchdir(mapping_fd),13);assert_cwd(b"/other");b.deny_search.set(false);
        assert_eq!(aluminos_libc_v1_Fchdir(mapping_fd),0);assert_eq!(aluminos_libc_v1_Close(mapping_fd),0);assert_cwd(b"/dir");
        b.reenter_metadata.set(false);
        use aluminos_libc_native_runtime::vectored::IoVec;
        assert_eq!(aluminos_libc_v1_GetPpid(),0); // Root fixture has no process parent.
        *b.data.borrow_mut()=b"abcdef".to_vec();
        let mut vector_fd=-1;assert_eq!(aluminos_libc_v1_Open(c"/vectors".as_ptr(),2,0,&mut vector_fd),0);
        let mut first=*b"12";let mut second=*b"345";
        let vectors=[IoVec{base:first.as_mut_ptr().cast(),length:2},IoVec{base:second.as_mut_ptr().cast(),length:3}];
        let mut amount=-1;
        assert_eq!(aluminos_libc_v1_Writev(vector_fd,vectors.as_ptr(),2,&mut amount),0);assert_eq!(amount,5);assert_eq!(&*b.data.borrow(),b"12345f");
        let mut position=-1;assert_eq!(aluminos_libc_v1_Seek(vector_fd,0,0,&mut position),0);
        let mut a=[0u8;2];let mut z=[0u8;4];
        let output=[IoVec{base:a.as_mut_ptr().cast(),length:2},IoVec{base:z.as_mut_ptr().cast(),length:4}];
        assert_eq!(aluminos_libc_v1_Readv(vector_fd,output.as_ptr(),2,&mut amount),0);assert_eq!(amount,6);assert_eq!(&a,b"12");assert_eq!(&z,b"345f");
        let bad=[vectors[0],IoVec{base:ptr::null_mut(),length:1}];amount=-1;
        assert_eq!(aluminos_libc_v1_Writev(vector_fd,bad.as_ptr(),2,&mut amount),22);assert_eq!(amount,-1);assert_eq!(&*b.data.borrow(),b"12345f");
        for count in [-1,1025]{assert_eq!(aluminos_libc_v1_Readv(vector_fd,output.as_ptr(),count,&mut amount),22);}
        assert_eq!(aluminos_libc_v1_Readv(-1,output.as_ptr(),2,&mut amount),9);
        assert_eq!(aluminos_libc_v1_Writev(vector_fd,ptr::null(),0,&mut amount),0);assert_eq!(amount,0);
        let mut large=vec![7u8;70000];let vector=IoVec{base:large.as_mut_ptr().cast(),length:large.len()};
        assert_eq!(aluminos_libc_v1_Writev(vector_fd,&vector,1,&mut amount),0);assert_eq!(amount,65536);
        assert_eq!(aluminos_libc_v1_Seek(vector_fd,0,1,&mut position),0);assert_eq!(position,65542);
        assert_eq!(aluminos_libc_v1_Close(vector_fd),0);
        aluminos_libc_v1_Yield();
        aluminos_libc_v1_Fini();
        aluminos_libc_v1_Fini();
        assert_eq!(CALLBACKS.load(Ordering::Relaxed), 132);
        assert_eq!(b.depth.get(), 0);
        assert!(!b.messages.borrow().is_empty());
        assert_eq!(aluminos_libc_v1_Close(fd), 0);
        assert_eq!(aluminos_libc_v1_Close(10), 0);
        assert_eq!(aluminos_libc_v1_Close(10), 9);
        let drops=b.files.get();assert_eq!(r.retire_files(),Ok(()));assert!(b.files.get()>drops);
        let drops=b.files.get();assert_eq!(r.retire_files(),Ok(()));assert_eq!(b.files.get(),drops);
    }
}
#[test]
fn terminal_exit_closes_files_without_requiring_or_running_finalizers() {
    unsafe {
        let b=Box::leak(Box::new(Backend::new()));
        let r=Runtime::<_,8,8,8>::new(b,config(),[Some((b.open(b"/input",abi::open(2,0).unwrap().native).unwrap(),Access::Read)),None,None]).unwrap();
        r.initialize(&[],&[]).unwrap();
        assert_eq!(r.retire_files(),Err(Error::Busy));
        let before=b.files.get();
        r.retire_files_on_exit().unwrap();
        assert!(b.files.get()>before);
        let before=b.files.get();
        r.retire_files_on_exit().unwrap();
        assert_eq!(b.files.get(),before);
        // Skipped fini remains skipped; termination is not fake finalization.
        assert_eq!(r.retire_files(),Err(Error::Busy));
    }
}
#[test]
fn activation_rejects_bad_vectors_and_policy() {
    unsafe {
        let b = Box::leak(Box::new(Backend::new()));
        let mut c = config();
        c.startup.argv = ptr::null_mut();
        assert!(matches!(
            Runtime::<_, 8, 8, 8>::new(b, c, [None, None, None]),
            Err(Error::Invalid)
        ));
        use aluminos_libc_native_runtime::activation::StorageDevice;
        for volumes in [
            &[][..],
            &[StorageDevice{storage:2,device:0}][..],
            &[StorageDevice{storage:2,device:91},StorageDevice{storage:2,device:92}][..],
            &[StorageDevice{storage:2,device:91},StorageDevice{storage:3,device:91}][..],
        ] {
            let mut c=config();c.stat.volumes=volumes;
            assert!(matches!(Runtime::<_,8,8,8>::new(b,c,[None,None,None]),Err(Error::Invalid)));
        }
        let volumes=Box::leak(Box::new(core::array::from_fn::<_,17,_>(|i|StorageDevice{storage:i as u64,device:i as u64+1})));
        let mut c=config();c.stat.volumes=volumes;
        assert!(matches!(Runtime::<_,8,8,8>::new(b,c,[None,None,None]),Err(Error::Invalid)));
        let mut c=config();c.stat.volumes=&[StorageDevice{storage:2,device:91},StorageDevice{storage:3,device:92}];
        assert!(Runtime::<_,8,8,8>::new(b,c,[None,None,None]).is_ok());
        let mut c = config();
        c.stat.block_size = 0;
        assert!(matches!(
            Runtime::<_, 8, 8, 8>::new(b, c, [None, None, None]),
            Err(Error::Invalid)
        ));
    }
}
#[test]
fn fatal_child() {
    let Ok(case) = std::env::var("LIBC_BOUNDARY_FATAL") else {
        return;
    };
    unsafe {
        if case == "before" {
            aluminos_libc_v1_GetPid();
        }
        let (b, _) = setup();
        match case.as_str() {
            "context" => {
                b.context.set(false);
                aluminos_libc_v1_GetPid();
            }
            "panic" => {
                b.panic_log.set(true);
                aluminos_libc_v1_LibcLog(c"panic".as_ptr());
            }
            "fatal" => aluminos_libc_v1_LibcPanic(),
            "exit" => aluminos_libc_v1_ThreadExit(),
            _ => panic!("unknown fatal case"),
        }
    }
    panic!("fatal C boundary returned");
}
#[test]
fn fatal_and_unwind_never_cross_c() {
    for (case, expected) in [
        ("before", Some(85)),
        ("context", Some(86)),
        ("fatal", Some(86)),
        ("exit", Some(87)),
        ("panic", None),
    ] {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fatal_child", "--nocapture"])
            .env("LIBC_BOUNDARY_FATAL", case)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{case}");
        assert_eq!(result.status.code(), expected, "{case}");
        if case == "panic" {
            assert!(String::from_utf8_lossy(&result.stderr).contains("cannot unwind"));
        }
    }
}

#[test]
fn descriptor_close_notifications_cover_alias_replacement_and_exit() {
    unsafe {
        let b=Box::leak(Box::new(Backend::new()));
        let r=Runtime::<_,8,8,8>::new(b,config(),[None,None,None]).unwrap();
        let mut fd=-1;
        assert_eq!(r.open(c"/file".as_ptr(),0,0,&mut fd),0);
        assert_eq!(r.dup2(fd,0,6),0);
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),0);
        assert_eq!(r.dup2(fd,0,6),0); // Replacing an alias still closes a descriptor.
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),1);
        assert_eq!(r.dup2(fd,0,fd),0); // The identical descriptor is a no-op.
        assert_eq!(r.close(-1),9);
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),1);
        assert_eq!(r.close(fd),0);
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),2);
        assert_eq!(b.files.get(),0); // Alias still retains the open description.
        r.retire_files_on_exit().unwrap();
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),3);
        assert_eq!(b.files.get(),1);
        r.retire_files_on_exit().unwrap();
        assert_eq!(b.descriptor_closes.load(Ordering::Relaxed),3);
    }
}

#[test]
fn fcntl_rechecks_the_pinned_file_after_unmasked_preparation() {
    unsafe {
        let b = Box::leak(Box::new(Backend::new()));
        let r = &*Box::leak(Box::new(Runtime::<_,8,8,8>::new(b, config(), [None,None,None]).unwrap()));
        let (mut fd, mut other) = (-1, -1);
        assert_eq!(r.open(c"/lazy".as_ptr(), 2, 0, &mut fd), 0);
        assert_eq!(r.open(c"/other".as_ptr(), 2, 0, &mut other), 0);
        b.prepare_lock_hook.replace(Some(Box::new(move || assert_eq!(r.dup2(other, 0, fd), 0))));
        let mut lock = abi::Flock { kind: 1, whence: 0, start: 0, length: 0, pid: 0 };
        let mut out = -1;
        assert_eq!(r.fcntl(fd, 5, (&mut lock as *mut abi::Flock) as usize, &mut out), 9);
        assert_eq!(out, -1);
        assert_eq!(b.lock_query.get(), None);
        b.prepare_lock_hook.replace(Some(Box::new(move || assert_eq!(r.close(fd), 0))));
        assert_eq!(r.fcntl(fd, 6, (&mut lock as *mut abi::Flock) as usize, &mut out), 9);
        assert_eq!(r.close(other), 0);
    }
}

#[test]
fn fcntl_reports_conflict_owner_and_normalized_range(){
    unsafe {
        let b=Box::leak(Box::new(Backend::new()));
        let r=Runtime::<_,8,8,8>::new(b,config(),[None,None,None]).unwrap();
        let mut fd=-1;assert_eq!(r.open(c"/file".as_ptr(),0,0,&mut fd),0);
        b.lock_conflict.set(Some(FileLock{owner:ComponentId::assigned(73).unwrap(),start:12,length:0,kind:FileLockKind::Write}));
        let mut lock=abi::Flock{kind:0,whence:0,start:10,length:-2,pid:999};let mut out=-1;
        assert_eq!(r.fcntl(fd,5,(&mut lock as *mut abi::Flock) as usize,&mut out),0);
        assert_eq!(b.lock_query.get(),Some((8,2,FileLockKind::Read)));
        assert_eq!(lock,abi::Flock{kind:1,whence:0,start:12,length:0,pid:73});assert_eq!(out,0);
        b.lock_conflict.set(None);
        assert_eq!(r.fcntl(fd,5,(&mut lock as *mut abi::Flock) as usize,&mut out),0);assert_eq!(lock.kind,2);
        let before=lock;out=99;
        assert_eq!(r.fcntl(fd,5,(&mut lock as *mut abi::Flock) as usize,&mut out),22);
        assert_eq!(lock,before);assert_eq!(out,99);
        assert_eq!(r.close(fd),0);
    }
}

#[test]
fn anonymous_backing_cache_is_reused_and_drained_at_both_shutdown_boundaries() {
    use std::alloc::{dealloc,Layout};
    for normal_fini in [false,true] {
        unsafe {
            let b=Box::leak(Box::new(Backend::new()));
            // This instance is independent of the exported ACTIVE runtime.
            let mut settings=config();settings.fini=&[];
            let r=Runtime::<_,8,4,8>::new(b,settings,[None,None,None]).unwrap();
            r.initialize(&[],&[]).unwrap();
            let mut cached=ptr::null_mut();let mut live=ptr::null_mut();
            assert_eq!(r.anon_allocate(4097,&mut cached),0);
            assert_eq!(r.anon_allocate(1,&mut live),0);
            (cached as *mut u8).write_bytes(0xa5,8192);
            assert_eq!(r.anon_free(cached,4097),0);assert_eq!(b.pages.get(),0);
            assert_eq!(r.retire_files(),Err(Error::Busy)); // Failed retirement preserves the cache.
            b.fail.set(true);
            let mut reused=ptr::null_mut();assert_eq!(r.anon_allocate(8191,&mut reused),0);
            assert_eq!(reused,cached);
            assert!(std::slice::from_raw_parts(reused as *const u8,8192).iter().all(|x|*x==0));
            assert_eq!(r.anon_free(reused,8191),0);
            b.fail.set(false);
            if normal_fini {r.finalize();assert_eq!(r.retire_files(),Ok(()));}
            else {assert_eq!(r.retire_files_on_exit(),Ok(()));}
            assert_eq!(b.pages.get(),1); // Only unpublished backing was released.
            if normal_fini {assert_eq!(r.retire_files(),Ok(()));}
            else {assert_eq!(r.retire_files_on_exit(),Ok(()));}
            assert_eq!(b.pages.get(),1);
            drop(r);assert_eq!(b.pages.get(),1); // Outstanding C storage remains quarantined.
            dealloc(live.cast(),Layout::from_size_align(4096,4096).unwrap());
        }
    }
}
