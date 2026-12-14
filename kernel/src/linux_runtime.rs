//! Flat-space Linux x86_64 ELF64 personality runtime inside AluminOS's single address space.
//!
//! Runs unmodified Linux x86_64 ELF64 binaries (ET_DYN PIE and ET_EXEC fixed-VA,
//! static or dynamically linked via `ld-linux-x86-64.so.2`) directly in CPL0 using
//! IA32_LSTAR SYSCALL entry, FS_BASE for Linux TLS, OwnedReservation for VMA
//! management (2 MiB huge pages, MAP_FIXED overlays, low-canonical ET_EXEC),
//! migratable SMP threads (`clone`), SASOS multi-process (`vfork`/`posix_spawn` +
//! `execve` + `wait4`), 64-way sharded futex queues, pipes/socketpair/eventfd/timerfd/
//! epoll/memfd, and AluminOS's native ext4/VFS/page-cache.

use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::String,
    sync::Arc,
    vec,
    vec::Vec,
};
use aluminos_acpi::host::Host;
use aluminos_network::{
    Connection as NetConnection, DnsQuery as NetDnsQuery, Endpoint as NetEndpoint,
    Error as NetError, Network as AluminosNetwork, ReceiveStatus as NetReceiveStatus,
    State as NetTcpState,
};
use aluminos_linux::{
    abi::*,
    auxv::{self, InitialStackSpec},
    elf::{
        ElfImage, PF_W, PF_X, align_down, align_up, find_defined_dynsym_vaddr,
        find_dynsym_sections, parse_section_table_info,
    },
    path::{
        VirtualPath, classify_virtual_path, normalize_posix_path, overlay_fallback,
        redirect_tmp_path,
    },
};
use aluminos_native_services::{
    Access as FileAccess, CreationPermissions, DirectorySnapshot, Error as NativeError, FileKind,
    FileLockKind, Metadata as NativeMetadata, NativeServices as _, OpenOptions,
    Permissions as NativePermissions, WritePosition,
};
use aluminos_scheduler::{Thread as _, WaitToken};
use core::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

use crate::{
    acpi_host::BootstrapHost,
    arch::{
        linux_syscall::{
            LinuxSyscallFrame, clear_handlers, clear_pf_handler, enter_clone_child, enter_entry,
            exit_thread, install_handlers, install_pf_handler, is_supported, read_fs_base,
            write_fs_base,
        },
        memory::owned::{OwnedReservation, ReservationAccess, SharedPhysExtent},
    },
    frame_owner::Frames,
    personality_backend::{Backend, OwnedFile},
};

const PAGE_BYTES: u64 = 4096;
const HUGEPAGE_BYTES: u64 = 2 * 1024 * 1024;
const HUGEPAGE_PAGES: u64 = HUGEPAGE_BYTES / PAGE_BYTES;
const LINUX_USER_STACK_BYTES: u64 = 8 * 1024 * 1024;
const LINUX_BRK_RESERVE_BYTES: u64 = 512 * 1024 * 1024;
const LINUX_KERNEL_THREAD_STACK_BYTES: usize = 4 * 1024 * 1024;
const MAX_THREADS: usize = 512;
const FUTEX_SHARDS: usize = 64;
const PIPE_CAPACITY: usize = 65536;
const MAX_CONSOLE_LINES: usize = 512;
const LINUX_UID: u32 = 1000;
const LINUX_GID: u32 = 1000;

unsafe extern "C" {
    fn aluminos_libc_thread_create(
        stack: usize,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn pthread_detach(thread: *mut c_void) -> i32;
}

struct HostEnv {
    host: &'static BootstrapHost,
    frames: &'static Frames,
}

#[repr(align(64))]
struct AlignedMutex<T>(spin::Mutex<T>);
impl<T> AlignedMutex<T> {
    const fn new(v: T) -> Self {
        Self(spin::Mutex::new(v))
    }
    fn lock(&self) -> spin::MutexGuard<'_, T> {
        self.0.lock()
    }
}

static HOST_ENV: spin::Once<HostEnv> = spin::Once::new();
static BACKEND_PTR: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());
static LAUNCH_RUNNING: AtomicBool = AtomicBool::new(false);
static PROCESSES: spin::Mutex<BTreeMap<i32, Arc<LinuxProcess>>> = spin::Mutex::new(BTreeMap::new());
static NEXT_TID: AtomicI32 = AtomicI32::new(1001);
static LINUX_LAZY_REGIONS_COUNT: AtomicUsize = AtomicUsize::new(0);
static LINUX_LAZY_RANGE_MIN: AtomicU64 = AtomicU64::new(u64::MAX);
static LINUX_LAZY_RANGE_MAX: AtomicU64 = AtomicU64::new(0);
static LINUX_PF_HUGE_COMMITS: AtomicU64 = AtomicU64::new(0);
static LINUX_PF_BASE_COMMITS: AtomicU64 = AtomicU64::new(0);
static LINUX_PF_RETRIES: AtomicU64 = AtomicU64::new(0);
static NEXT_VM_REGION_ID: AtomicU64 = AtomicU64::new(1);

// Per-CPU cache-line-isolated syscall / #PF / CPU-residency profiler counters
// (tree-wide per root run, zero cross-core cache-line bouncing or LOCK RMWs).
const PROF_CPUS: usize = 64;
const PROF_COUNTERS: usize = 21;
const PROF_MADVISE_NS: usize = 0;
const PROF_MADVISE_CALLS: usize = 1;
const PROF_MMAP_NS: usize = 2;
const PROF_MMAP_CALLS: usize = 3;
const PROF_MMAP_SF_LOAD_NS: usize = 4;
const PROF_MMAP_FILE_READ_NS: usize = 5;
const PROF_MMAP_ANON_NS: usize = 6;
const PROF_MUNMAP_NS: usize = 7;
const PROF_MPROTECT_NS: usize = 8;
const PROF_PF_NS: usize = 9;
const PROF_PF_ALLOC_NS: usize = 10;
const PROF_PF_COMMIT_NS: usize = 11;
const PROF_PF_LOCK_NS: usize = 12;
const PROF_PF_SF_NS: usize = 13;
const PROF_PF_PRIV_NS: usize = 14;
const PROF_OPEN_NS: usize = 15;
const PROF_STAT_NS: usize = 16;
const PROF_READ_NS: usize = 17;
const PROF_WRITE_NS: usize = 18;
const PROF_FUTEX_NS: usize = 19;
const PROF_SPAWN_EXEC_NS: usize = 20;

#[repr(align(64))]
struct PerCpuProf {
    counters: [AtomicU64; PROF_COUNTERS],
    cpu_syscalls: AtomicU64,
}

impl PerCpuProf {
    const fn new() -> Self {
        Self {
            counters: [const { AtomicU64::new(0) }; PROF_COUNTERS],
            cpu_syscalls: AtomicU64::new(0),
        }
    }
}

static PROF_PER_CPU: [PerCpuProf; PROF_CPUS] = [const { PerCpuProf::new() }; PROF_CPUS];

#[inline]
fn prof_add(idx: usize, delta: u64) {
    let cpu = crate::arch::runtime::current_cpu_index().unwrap_or(0) & (PROF_CPUS - 1);
    let slot = &PROF_PER_CPU[cpu].counters[idx];
    slot.store(slot.load(Ordering::Relaxed).wrapping_add(delta), Ordering::Relaxed);
}

#[inline]
fn prof_add_cpu_syscall(cpu: usize) {
    let slot = &PROF_PER_CPU[cpu & (PROF_CPUS - 1)].cpu_syscalls;
    slot.store(slot.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
}

#[inline]
fn prof_sum(idx: usize) -> u64 {
    let mut sum = 0u64;
    for p in &PROF_PER_CPU {
        sum = sum.wrapping_add(p.counters[idx].load(Ordering::Relaxed));
    }
    sum
}

#[inline]
fn prof_cpu_hist(cpu: usize) -> u64 {
    PROF_PER_CPU[cpu & (PROF_CPUS - 1)].cpu_syscalls.load(Ordering::Relaxed)
}

fn prof_reset() {
    for p in &PROF_PER_CPU {
        for c in &p.counters {
            c.store(0, Ordering::Relaxed);
        }
        p.cpu_syscalls.store(0, Ordering::Relaxed);
    }
}

#[repr(align(64))]
struct ThreadSlot {
    active: AtomicBool,
    paused: AtomicBool,
    pending_intr: AtomicBool,
    pid: AtomicI32,
    tid: AtomicI32,
    fs_base: AtomicU64,
    orig_fs_base: AtomicU64,
    enter_rsp: AtomicU64,
    clear_child_tid: AtomicU64,
    user_stack_lo: AtomicU64,
    user_stack_hi: AtomicU64,
    last_nr: AtomicU64,
    syscall_count: AtomicU64,
}

impl ThreadSlot {
    const fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            pending_intr: AtomicBool::new(false),
            pid: AtomicI32::new(0),
            tid: AtomicI32::new(0),
            fs_base: AtomicU64::new(0),
            orig_fs_base: AtomicU64::new(0),
            enter_rsp: AtomicU64::new(0),
            clear_child_tid: AtomicU64::new(0),
            user_stack_lo: AtomicU64::new(0),
            user_stack_hi: AtomicU64::new(0),
            last_nr: AtomicU64::new(u64::MAX),
            syscall_count: AtomicU64::new(0),
        }
    }
}

#[derive(Clone)]
enum SlotWakeTarget {
    Signal(Arc<WaitSignal>),
    Token(Arc<WaitToken>),
}

#[repr(align(64))]
struct AlignedWakeSlot(spin::Mutex<Option<SlotWakeTarget>>);

impl AlignedWakeSlot {
    const fn new() -> Self {
        Self(spin::Mutex::new(None))
    }
}

#[repr(align(64))]
struct AlignedProcSlot(spin::RwLock<Option<Arc<LinuxProcess>>>);

impl AlignedProcSlot {
    const fn new() -> Self {
        Self(spin::RwLock::new(None))
    }
}

#[repr(align(64))]
struct PerCpuSlotCache {
    fs_base: AtomicU64,
    slot_idx: AtomicUsize,
}

impl PerCpuSlotCache {
    const fn new() -> Self {
        Self {
            fs_base: AtomicU64::new(0),
            slot_idx: AtomicUsize::new(usize::MAX),
        }
    }
}

static THREAD_SLOTS: [ThreadSlot; MAX_THREADS] = [const { ThreadSlot::new() }; MAX_THREADS];
static THREAD_SLOT_PROCS: [AlignedProcSlot; MAX_THREADS] = [const { AlignedProcSlot::new() }; MAX_THREADS];
static THREAD_SLOT_WAKE: [AlignedWakeSlot; MAX_THREADS] = [const { AlignedWakeSlot::new() }; MAX_THREADS];

struct SlotWaitGuard(Option<usize>);

impl Drop for SlotWaitGuard {
    fn drop(&mut self) {
        if let Some(idx) = self.0 {
            if let Some(slot) = THREAD_SLOT_WAKE.get(idx) {
                *slot.0.lock() = None;
            }
        }
    }
}

#[inline]
fn register_slot_wait_signal(cur_slot: Option<usize>, sig: &Arc<WaitSignal>) -> SlotWaitGuard {
    if let Some(idx) = cur_slot {
        if let Some(slot) = THREAD_SLOT_WAKE.get(idx) {
            *slot.0.lock() = Some(SlotWakeTarget::Signal(sig.clone()));
            core::sync::atomic::fence(Ordering::SeqCst);
            return SlotWaitGuard(Some(idx));
        }
    }
    SlotWaitGuard(None)
}

#[inline]
fn register_slot_wait_token(cur_slot: Option<usize>, tok: &Arc<WaitToken>) -> SlotWaitGuard {
    if let Some(idx) = cur_slot {
        if let Some(slot) = THREAD_SLOT_WAKE.get(idx) {
            *slot.0.lock() = Some(SlotWakeTarget::Token(tok.clone()));
            core::sync::atomic::fence(Ordering::SeqCst);
            return SlotWaitGuard(Some(idx));
        }
    }
    SlotWaitGuard(None)
}

#[inline]
fn is_thread_intr(cur_slot: Option<usize>) -> bool {
    cur_slot
        .and_then(|idx| THREAD_SLOTS.get(idx))
        .is_some_and(|s| s.pending_intr.load(Ordering::SeqCst))
}

#[inline]
fn take_thread_intr(cur_slot: Option<usize>) -> bool {
    cur_slot
        .and_then(|idx| THREAD_SLOTS.get(idx))
        .is_some_and(|s| s.pending_intr.swap(false, Ordering::SeqCst))
}

fn wake_slot_target(target: SlotWakeTarget) {
    match target {
        SlotWakeTarget::Signal(sig) => {
            sig.signaled.store(true, Ordering::SeqCst);
            if let Ok(home) = crate::browser_smp::homes().current() {
                let _ = home.wake(&sig.token, true);
            }
        }
        SlotWakeTarget::Token(tok) => {
            if let Ok(home) = crate::browser_smp::homes().current() {
                let _ = home.wake(&tok, true);
            }
        }
    }
}

fn interrupt_thread(pid: i32, tid: i32) -> bool {
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let mut found = false;
    for idx in 0..hwm {
        let slot = &THREAD_SLOTS[idx];
        if !slot.active.load(Ordering::Acquire) {
            continue;
        }
        if slot.pid.load(Ordering::Acquire) != pid {
            continue;
        }
        if tid > 0 && slot.tid.load(Ordering::Acquire) != tid {
            continue;
        }
        slot.pending_intr.store(true, Ordering::SeqCst);
        let wake = THREAD_SLOT_WAKE[idx].0.lock().clone();
        if let Some(w) = wake {
            wake_slot_target(w);
        }
        found = true;
        if tid > 0 {
            break;
        }
    }
    found
}

fn wake_all_thread_slots_for_pid(pid: i32) {
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    for idx in 0..hwm {
        let slot = &THREAD_SLOTS[idx];
        if !slot.active.load(Ordering::Acquire) {
            continue;
        }
        if slot.pid.load(Ordering::Acquire) != pid {
            continue;
        }
        let wake = THREAD_SLOT_WAKE[idx].0.lock().clone();
        if let Some(w) = wake {
            wake_slot_target(w);
        }
    }
}
static PER_CPU_SLOT_CACHE: [PerCpuSlotCache; crate::arch::CPU_CAPACITY] =
    [const { PerCpuSlotCache::new() }; crate::arch::CPU_CAPACITY];
static THREAD_SLOT_HWM: AtomicUsize = AtomicUsize::new(0);

struct FutexWaiter {
    pid: i32,
    token: Arc<WaitToken>,
    bitset: u32,
    woken: Arc<AtomicBool>,
}

static FUTEX_BUCKETS: [AlignedMutex<BTreeMap<u64, VecDeque<FutexWaiter>>>; FUTEX_SHARDS] =
    [const { AlignedMutex::new(BTreeMap::new()) }; FUTEX_SHARDS];
static SLEEP_WAITERS: spin::Mutex<Vec<(i32, Arc<WaitToken>)>> = spin::Mutex::new(Vec::new());

fn wake_all_sleepers() {
    let tokens: Vec<Arc<WaitToken>> = SLEEP_WAITERS
        .lock()
        .drain(..)
        .map(|(_, tok)| tok)
        .collect();
    wake_wait_tokens(tokens);
}

fn wake_sleepers_for_pid(pid: i32) {
    let mut tokens = Vec::new();
    {
        let mut guard = SLEEP_WAITERS.lock();
        let mut i = 0;
        while i < guard.len() {
            if guard[i].0 == pid {
                tokens.push(guard.swap_remove(i).1);
            } else {
                i += 1;
            }
        }
    }
    wake_wait_tokens(tokens);
}

#[inline]
fn futex_shard(addr: u64) -> usize {
    (((addr >> 2) ^ (addr >> 12)) as usize) & (FUTEX_SHARDS - 1)
}

pub(crate) fn install(host: &'static BootstrapHost, frames: &'static Frames, backend: &'static Backend) {
    HOST_ENV.call_once(|| HostEnv { host, frames });
    BACKEND_PTR.store(core::ptr::from_ref(backend).cast_mut(), Ordering::Release);
}

pub(crate) fn is_running() -> bool {
    LAUNCH_RUNNING.load(Ordering::Acquire)
}

pub(crate) fn join_shutdown(host: &BootstrapHost) {
    let deadline = host.now_ns().saturating_add(3_000_000_000);
    let procs: Vec<Arc<LinuxProcess>> = PROCESSES.lock().values().cloned().collect();
    for p in procs {
        p.exiting.store(true, Ordering::Release);
        p.signal_vfork_done();
        p.wake_child_waiters();
    }
    futex_wake_all();
    wake_all_sleepers();
    while LAUNCH_RUNNING.load(Ordering::Acquire) && host.now_ns() < deadline {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
}

fn host_env() -> Result<&'static HostEnv, i64> {
    HOST_ENV.get().ok_or(ENOMEM)
}

fn get_backend() -> Result<&'static Backend, i64> {
    let p = BACKEND_PTR.load(Ordering::Acquire);
    if p.is_null() {
        return Err(EIO);
    }
    // SAFETY: installed once from a leaked &'static Backend during boot.
    Ok(unsafe { &*p })
}

fn linux_allowed_mask() -> u64 {
    let cpus = crate::browser_smp::homes().cpu_count().clamp(1, 64);
    if cpus >= 64 { u64::MAX } else { (1u64 << cpus) - 1 }
}

fn map_native_err(err: NativeError) -> i64 {
    match err {
        NativeError::Invalid => EINVAL,
        NativeError::Missing => ENOENT,
        NativeError::Denied | NativeError::NotOwner => EACCES,
        NativeError::Exhausted => ENOMEM,
        NativeError::HandleLimit => EMFILE,
        NativeError::Busy => EBUSY,
        NativeError::Interrupted => EINTR,
        NativeError::TimedOut => ETIMEDOUT,
        NativeError::CompareMismatch => EAGAIN,
        NativeError::NotDirectory => ENOTDIR,
        NativeError::IsDirectory => EISDIR,
        NativeError::ReadOnly => EROFS,
        NativeError::AlreadyExists => EEXIST,
        NativeError::NotSeekable => ESPIPE,
        NativeError::NotTerminal => ENOTTY,
        NativeError::NameTooLong => ENAMETOOLONG,
        NativeError::Overflow => EOVERFLOW,
        NativeError::Io => EIO,
        NativeError::Unsupported => ENOSYS,
        NativeError::BadHandle => EBADF,
        NativeError::NoSpace => ENOSPC,
        NativeError::DirectoryNotEmpty => ENOTEMPTY,
        NativeError::TooManyLinks => ELOOP,
        NativeError::SymlinkLoop => ELOOP,
    }
}

// --- Safe-checked user memory helpers ---

#[inline]
fn user_addr_ok(addr: u64, len: usize) -> bool {
    if addr < 0x1000 || addr >= 0x0000_8000_0000_0000 {
        return false;
    }
    match addr.checked_add(len as u64) {
        Some(end) => end <= 0x0000_8000_0000_0000,
        None => false,
    }
}

fn zero_user_bytes(addr: u64, len: usize) -> Result<(), i64> {
    if len == 0 {
        return Ok(());
    }
    if !user_addr_ok(addr, len) {
        return Err(EFAULT);
    }
    // SAFETY: Linux user space shares our CPL0 address space; caller validated canonical writable range.
    unsafe {
        #[cfg(not(test))]
        crate::native_memory_copy::aluminos_x86_zero_streaming(addr as *mut u8, len);
        #[cfg(test)]
        ptr::write_bytes(addr as *mut u8, 0, len);
    }
    Ok(())
}

fn write_user_bytes(addr: u64, src: &[u8]) -> Result<(), i64> {
    if src.is_empty() {
        return Ok(());
    }
    if !user_addr_ok(addr, src.len()) {
        return Err(EFAULT);
    }
    // SAFETY: Linux user space shares our CPL0 address space; caller validated canonical range.
    unsafe {
        ptr::copy_nonoverlapping(src.as_ptr(), addr as *mut u8, src.len());
    }
    Ok(())
}

fn read_user_slice<'a>(addr: u64, len: usize) -> Result<&'a [u8], i64> {
    if len == 0 {
        return Ok(&[]);
    }
    if !user_addr_ok(addr, len) {
        return Err(EFAULT);
    }
    // SAFETY: Linux user space shares our CPL0 address space; caller validated canonical mapped range.
    Ok(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
}

fn user_slice_mut<'a>(addr: u64, len: usize) -> Result<&'a mut [u8], i64> {
    if len == 0 {
        return Ok(&mut []);
    }
    if !user_addr_ok(addr, len) {
        return Err(EFAULT);
    }
    // SAFETY: Linux user space shares our CPL0 address space; caller validated canonical writable range.
    Ok(unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len) })
}

fn read_user_pod<T: Copy>(addr: u64) -> Result<T, i64> {
    if !user_addr_ok(addr, size_of::<T>()) {
        return Err(EFAULT);
    }
    // SAFETY: validated canonical address; unaligned read handles packed/unaligned user pointers.
    Ok(unsafe { ptr::read_unaligned(addr as *const T) })
}

fn write_user_pod<T: Copy>(addr: u64, val: T) -> Result<(), i64> {
    if !user_addr_ok(addr, size_of::<T>()) {
        return Err(EFAULT);
    }
    // SAFETY: validated canonical address; unaligned write handles packed/unaligned user pointers.
    unsafe { ptr::write_unaligned(addr as *mut T, val) };
    Ok(())
}

enum UserPathBuf {
    Stack { buf: [u8; 512], len: usize },
    Heap(String),
}

impl UserPathBuf {
    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Stack { buf, len } => core::str::from_utf8(&buf[..*len]).unwrap_or(""),
            Self::Heap(s) => s.as_str(),
        }
    }

    #[inline]
    fn into_string(self) -> String {
        match self {
            Self::Stack { buf, len } => {
                String::from(core::str::from_utf8(&buf[..len]).unwrap_or(""))
            }
            Self::Heap(s) => s,
        }
    }
}

#[inline]
fn is_clean_abs_posix_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b[0] != b'/' {
        return false;
    }
    if b.len() > 1 && b[b.len() - 1] == b'/' {
        return false;
    }
    let mut i = 1usize;
    while i < b.len() {
        if b[i] == b'/' && b[i - 1] == b'/' {
            return false;
        }
        if b[i] == b'.' && b[i - 1] == b'/' {
            if i + 1 == b.len() || b[i + 1] == b'/' {
                return false;
            }
            if b[i + 1] == b'.' && (i + 2 == b.len() || b[i + 2] == b'/') {
                return false;
            }
        }
        i += 1;
    }
    true
}

#[inline]
fn is_clean_rel_posix_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b[0] == b'/' || b[b.len() - 1] == b'/' {
        return false;
    }
    let mut i = 0usize;
    while i < b.len() {
        if b[i] == b'/' && i > 0 && b[i - 1] == b'/' {
            return false;
        }
        if b[i] == b'.' && (i == 0 || b[i - 1] == b'/') {
            if i + 1 == b.len() || b[i + 1] == b'/' {
                return false;
            }
            if b[i + 1] == b'.' && (i + 2 == b.len() || b[i + 2] == b'/') {
                return false;
            }
        }
        i += 1;
    }
    true
}

fn read_user_cstr_buf(addr: u64, max_len: usize) -> Result<UserPathBuf, i64> {
    if !user_addr_ok(addr, 1) {
        return Err(EFAULT);
    }
    let mut stack = [0u8; 512];
    let mut heap: Option<Vec<u8>> = None;
    let mut len = 0usize;
    for i in 0..max_len {
        let p = addr.checked_add(i as u64).ok_or(EFAULT)?;
        if p >= 0x0000_8000_0000_0000 {
            return Err(EFAULT);
        }
        // SAFETY: validated canonical address within single address space.
        let b = unsafe { *(p as *const u8) };
        if b == 0 {
            return if let Some(v) = heap {
                String::from_utf8(v).map(UserPathBuf::Heap).map_err(|_| EINVAL)
            } else {
                core::str::from_utf8(&stack[..len]).map_err(|_| EINVAL)?;
                Ok(UserPathBuf::Stack { buf: stack, len })
            };
        }
        if let Some(ref mut v) = heap {
            v.push(b);
        } else if len < stack.len() {
            stack[len] = b;
            len += 1;
        } else {
            let mut v = Vec::with_capacity(1024);
            v.extend_from_slice(&stack);
            v.push(b);
            heap = Some(v);
        }
    }
    Err(ENAMETOOLONG)
}

fn read_user_cstr(addr: u64, max_len: usize) -> Result<String, i64> {
    Ok(read_user_cstr_buf(addr, max_len)?.into_string())
}

fn read_user_str_array(arr_ptr: u64, max_items: usize) -> Result<Vec<String>, i64> {
    if arr_ptr == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for i in 0..max_items {
        let entry = read_user_pod::<u64>(arr_ptr + (i * 8) as u64)?;
        if entry == 0 {
            break;
        }
        out.push(read_user_cstr(entry, 16384)?);
    }
    Ok(out)
}

fn user_atomic_u32_load(addr: u64) -> Result<u32, i64> {
    if !user_addr_ok(addr, 4) || (addr & 3) != 0 {
        return Err(EFAULT);
    }
    // SAFETY: 4-byte aligned valid user address in shared address space.
    let atom = unsafe { &*(addr as *const AtomicU32) };
    Ok(atom.load(Ordering::Acquire))
}

fn user_atomic_u32_store(addr: u64, val: u32) -> Result<(), i64> {
    if !user_addr_ok(addr, 4) || (addr & 3) != 0 {
        return Err(EFAULT);
    }
    // SAFETY: 4-byte aligned valid user address in shared address space.
    let atom = unsafe { &*(addr as *const AtomicU32) };
    atom.store(val, Ordering::Release);
    Ok(())
}

// --- Thread slot registry & kstack lookup ---

fn alloc_thread_slot(
    proc_arc: &Arc<LinuxProcess>,
    pid: i32,
    tid: i32,
    fs_base: u64,
    orig_fs_base: u64,
    user_stack_lo: u64,
    user_stack_hi: u64,
    clear_child_tid: u64,
) -> Option<usize> {
    for (idx, slot) in THREAD_SLOTS.iter().enumerate() {
        if slot
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            *THREAD_SLOT_PROCS[idx].0.write() = Some(proc_arc.clone());
            slot.pid.store(pid, Ordering::Release);
            slot.tid.store(tid, Ordering::Release);
            slot.paused.store(false, Ordering::Release);
            slot.pending_intr.store(false, Ordering::Release);
            *THREAD_SLOT_WAKE[idx].0.lock() = None;
            slot.fs_base.store(fs_base, Ordering::Release);
            slot.orig_fs_base.store(orig_fs_base, Ordering::Release);
            slot.enter_rsp.store(0, Ordering::Release);
            slot.clear_child_tid.store(clear_child_tid, Ordering::Release);
            slot.user_stack_lo.store(user_stack_lo, Ordering::Release);
            slot.user_stack_hi.store(user_stack_hi, Ordering::Release);
            slot.syscall_count.store(0, Ordering::Release);
            let need = idx + 1;
            let mut cur_hwm = THREAD_SLOT_HWM.load(Ordering::Acquire);
            while need > cur_hwm {
                match THREAD_SLOT_HWM.compare_exchange_weak(
                    cur_hwm,
                    need,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur_hwm = actual,
                }
            }
            return Some(idx);
        }
    }
    None
}

fn free_thread_slot(idx: usize) {
    if let Some(slot) = THREAD_SLOTS.get(idx) {
        let old_fs = slot.fs_base.load(Ordering::Acquire);
        let old_lo = slot.user_stack_lo.load(Ordering::Acquire);
        crate::arch::linux_syscall::invalidate_fast_cache(old_fs, old_lo);
        let count = slot.syscall_count.swap(0, Ordering::Relaxed);
        slot.paused.store(false, Ordering::Release);
        slot.pending_intr.store(false, Ordering::Release);
        *THREAD_SLOT_WAKE[idx].0.lock() = None;
        slot.fs_base.store(0, Ordering::Release);
        slot.enter_rsp.store(0, Ordering::Release);
        slot.user_stack_lo.store(0, Ordering::Release);
        slot.user_stack_hi.store(0, Ordering::Release);
        slot.clear_child_tid.store(0, Ordering::Release);
        slot.pid.store(0, Ordering::Release);
        slot.tid.store(0, Ordering::Release);
        slot.active.store(false, Ordering::Release);
        let old = THREAD_SLOT_PROCS[idx].0.write().take();
        if count > 0 {
            if let Some(ref proc_arc) = old {
                proc_arc.syscall_count.fetch_add(count, Ordering::Relaxed);
            }
        }
    }
}

#[inline]
fn try_cached_slot(fs: u64, user_rsp: u64) -> Option<usize> {
    if fs == 0 {
        return None;
    }
    let cpu = crate::arch::runtime::current_cpu_index()?;
    let cache = PER_CPU_SLOT_CACHE.get(cpu)?;
    if cache.fs_base.load(Ordering::Relaxed) != fs {
        return None;
    }
    let idx = cache.slot_idx.load(Ordering::Relaxed);
    let slot = THREAD_SLOTS.get(idx)?;
    if !slot.active.load(Ordering::Acquire)
        || slot.paused.load(Ordering::Acquire)
        || slot.fs_base.load(Ordering::Acquire) != fs
    {
        return None;
    }
    let lo = slot.user_stack_lo.load(Ordering::Acquire);
    let hi = slot.user_stack_hi.load(Ordering::Acquire);
    if lo != 0 && (user_rsp < lo || user_rsp > hi) {
        return None;
    }
    Some(idx)
}

#[inline]
fn record_cached_slot(fs: u64, idx: usize) {
    if fs == 0 {
        return;
    }
    if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
        if let Some(cache) = PER_CPU_SLOT_CACHE.get(cpu) {
            cache.slot_idx.store(idx, Ordering::Relaxed);
            cache.fs_base.store(fs, Ordering::Relaxed);
        }
        if let Some(slot) = THREAD_SLOTS.get(idx) {
            if !slot.paused.load(Ordering::Acquire) {
                let ersp = slot.enter_rsp.load(Ordering::Acquire);
                let lo = slot.user_stack_lo.load(Ordering::Acquire);
                let hi = slot.user_stack_hi.load(Ordering::Acquire);
                if ersp > 4096 && lo != 0 && hi > lo {
                    let ktop = (ersp - 64) & !15;
                    let pid = slot.pid.load(Ordering::Acquire);
                    let tid = slot.tid.load(Ordering::Acquire);
                    crate::arch::linux_syscall::update_fast_cache(cpu, fs, lo, hi, ktop, pid, tid);
                }
            }
        }
    }
}

fn find_current_thread_slot(user_rsp: u64) -> Option<usize> {
    let fs = read_fs_base();
    if let Some(idx) = try_cached_slot(fs, user_rsp) {
        return Some(idx);
    }
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let slots = &THREAD_SLOTS[..hwm];
    // Skip any slot currently paused in vfork/spawn so the child running on the
    // shared stack/FS_BASE always resolves to its own ThreadSlot and 4 MiB kstack!
    if fs != 0 {
        let mut first_fs_match = None;
        for (idx, slot) in slots.iter().enumerate() {
            if slot.active.load(Ordering::Acquire)
                && !slot.paused.load(Ordering::Acquire)
                && slot.fs_base.load(Ordering::Acquire) == fs
            {
                let lo = slot.user_stack_lo.load(Ordering::Acquire);
                let hi = slot.user_stack_hi.load(Ordering::Acquire);
                if lo != 0 && user_rsp >= lo && user_rsp <= hi {
                    record_cached_slot(fs, idx);
                    return Some(idx);
                }
                if first_fs_match.is_none() {
                    first_fs_match = Some(idx);
                }
            }
        }
        if let Some(idx) = first_fs_match {
            record_cached_slot(fs, idx);
            return Some(idx);
        }
    }
    for (idx, slot) in slots.iter().enumerate() {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            let lo = slot.user_stack_lo.load(Ordering::Acquire);
            let hi = slot.user_stack_hi.load(Ordering::Acquire);
            if lo != 0 && user_rsp >= lo && user_rsp <= hi {
                return Some(idx);
            }
        }
    }
    let mut only = None;
    for (idx, slot) in slots.iter().enumerate() {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            if only.is_some() {
                return None;
            }
            only = Some(idx);
        }
    }
    only
}

/// Called with IF=0 from `aluminos_linux_syscall_entry` to find the current
/// thread's exclusive 4 MiB kernel PageStack (lock-free, no allocation).
extern "C" fn lookup_kstack_for_syscall(fs_base: u64, user_rsp: u64) -> u64 {
    if let Some(idx) = try_cached_slot(fs_base, user_rsp) {
        let ersp = THREAD_SLOTS[idx].enter_rsp.load(Ordering::Acquire);
        if ersp > 4096 {
            return (ersp - 64) & !15;
        }
    }
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let slots = &THREAD_SLOTS[..hwm];
    if fs_base != 0 {
        let mut first_fs = (0u64, usize::MAX);
        for (idx, slot) in slots.iter().enumerate() {
            if slot.active.load(Ordering::Acquire)
                && !slot.paused.load(Ordering::Acquire)
                && slot.fs_base.load(Ordering::Acquire) == fs_base
            {
                let ersp = slot.enter_rsp.load(Ordering::Acquire);
                if ersp > 4096 {
                    let lo = slot.user_stack_lo.load(Ordering::Acquire);
                    let hi = slot.user_stack_hi.load(Ordering::Acquire);
                    if lo != 0 && user_rsp >= lo && user_rsp <= hi {
                        record_cached_slot(fs_base, idx);
                        return (ersp - 64) & !15;
                    }
                    if first_fs.0 == 0 {
                        first_fs = ((ersp - 64) & !15, idx);
                    }
                }
            }
        }
        if first_fs.0 != 0 {
            record_cached_slot(fs_base, first_fs.1);
            return first_fs.0;
        }
    }
    for slot in slots {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            let lo = slot.user_stack_lo.load(Ordering::Acquire);
            let hi = slot.user_stack_hi.load(Ordering::Acquire);
            if lo != 0 && user_rsp >= lo && user_rsp <= hi {
                let ersp = slot.enter_rsp.load(Ordering::Acquire);
                if ersp > 4096 {
                    return (ersp - 64) & !15;
                }
            }
        }
    }
    let mut only_kstack = 0u64;
    for slot in slots {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            let ersp = slot.enter_rsp.load(Ordering::Acquire);
            if ersp > 4096 {
                if only_kstack != 0 {
                    return 0;
                }
                only_kstack = (ersp - 64) & !15;
            }
        }
    }
    only_kstack
}

/// Called with IF=0 from `aluminos_preempt_tail_linux_x86` to check whether an
/// interrupted low-half thread is currently executing Linux userland (not a
/// browser thread and not already on a 4 MiB Linux kernel thread stack).
/// Returns `(enter_rsp - 64) & !15` ONLY for a confirmed Linux userland thread,
/// or `0` to keep preemption on `interrupted_rsp - 256`.
extern "C" fn lookup_kstack_for_preempt(fs_base: u64, interrupted_rsp: u64) -> u64 {
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let slots = &THREAD_SLOTS[..hwm];
    let kstack_span = LINUX_KERNEL_THREAD_STACK_BYTES as u64;
    for slot in slots {
        if slot.active.load(Ordering::Acquire) {
            let ersp = slot.enter_rsp.load(Ordering::Acquire);
            if ersp > kstack_span
                && interrupted_rsp >= ersp.saturating_sub(kstack_span)
                && interrupted_rsp <= ersp.saturating_add(8192)
            {
                return 0;
            }
        }
    }
    if fs_base != 0 {
        let mut first_fs = 0u64;
        for slot in slots {
            if slot.active.load(Ordering::Acquire)
                && !slot.paused.load(Ordering::Acquire)
                && slot.fs_base.load(Ordering::Acquire) == fs_base
            {
                let ersp = slot.enter_rsp.load(Ordering::Acquire);
                if ersp > 4096 {
                    let lo = slot.user_stack_lo.load(Ordering::Acquire);
                    let hi = slot.user_stack_hi.load(Ordering::Acquire);
                    if lo != 0 && interrupted_rsp >= lo && interrupted_rsp <= hi {
                        return (ersp - 64) & !15;
                    }
                    if first_fs == 0 {
                        first_fs = (ersp - 64) & !15;
                    }
                }
            }
        }
        if first_fs != 0 {
            return first_fs;
        }
    }
    for slot in slots {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            let lo = slot.user_stack_lo.load(Ordering::Acquire);
            let hi = slot.user_stack_hi.load(Ordering::Acquire);
            if lo != 0 && interrupted_rsp >= lo && interrupted_rsp <= hi {
                let ersp = slot.enter_rsp.load(Ordering::Acquire);
                if ersp > 4096 {
                    return (ersp - 64) & !15;
                }
            }
        }
    }
    0
}

// --- VMA / OwnedReservation memory manager ---

fn prot_to_access(prot: u32) -> ReservationAccess {
    if prot == PROT_NONE {
        ReservationAccess::NoAccess
    } else if (prot & PROT_WRITE) != 0 {
        // Under W^X, RWX mappings (e.g. pthread stacks for PT_GNU_STACK=RWE binaries
        // such as Geekbench 7) must remain writable rather than read-only ReadExecute.
        ReservationAccess::ReadWrite
    } else if (prot & PROT_EXEC) != 0 {
        ReservationAccess::ReadExecute
    } else {
        ReservationAccess::ReadOnly
    }
}

fn merge_interval(list: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    list.push((start, end));
    list.sort_unstable_by_key(|r| r.0);
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(list.len());
    for (s, e) in list.drain(..) {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }
    *list = merged;
}

fn subtract_interval(list: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    let mut next = Vec::with_capacity(list.len() + 1);
    for (s, e) in list.drain(..) {
        if e <= start || s >= end {
            next.push((s, e));
        } else {
            if s < start {
                next.push((s, start));
            }
            if e > end {
                next.push((end, e));
            }
        }
    }
    *list = next;
}

fn is_interval_covered(list: &[(u64, u64)], start: u64, end: u64) -> bool {
    if start >= end {
        return true;
    }
    let mut cur = start;
    for &(s, e) in list {
        if e <= cur {
            continue;
        }
        if s > cur {
            return false;
        }
        cur = e;
        if cur >= end {
            return true;
        }
    }
    false
}

#[derive(Clone)]
enum SharedBacking {
    Regular {
        file: Arc<OpenDesc>,
        file_offset: u64,
        mapped_len: u64,
    },
    MemFd {
        memfd: Arc<LinuxMemFd>,
        file_offset: u64,
        mapped_len: u64,
    },
    Tmpfs {
        file: Arc<crate::linux_tmpfs::TmpfsFile>,
        file_offset: u64,
        mapped_len: u64,
    },
}

impl SharedBacking {
    fn mapped_len(&self) -> u64 {
        match self {
            Self::Regular { mapped_len, .. }
            | Self::MemFd { mapped_len, .. }
            | Self::Tmpfs { mapped_len, .. } => *mapped_len,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SharedRoKey {
    ino: u64,
    file_len: u64,
    mtime_sec: i64,
    mtime_nsec: u32,
    offset: u64,
    aligned_len: u64,
}

struct SharedRoMapping {
    base: u64,
    len: u64,
    res: spin::Mutex<Option<OwnedReservation>>,
}

impl Drop for SharedRoMapping {
    fn drop(&mut self) {
        if let Some(res) = self.res.lock().take() {
            if let Ok(env) = host_env() {
                let mut batch = alloc::vec![res];
                if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut batch) {
                    for r in retired_list {
                        r.release();
                    }
                }
            }
        }
    }
}

fn drop_shared_ro_batch(env: &HostEnv, mappings: Vec<Arc<SharedRoMapping>>) {
    if mappings.is_empty() {
        return;
    }
    let mut batch: Vec<OwnedReservation> = Vec::new();
    for m in mappings {
        if let Ok(unwrapped) = Arc::try_unwrap(m) {
            if let Some(res) = unwrapped.res.lock().take() {
                batch.push(res);
            }
        }
    }
    if !batch.is_empty() {
        if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut batch) {
            for r in retired_list {
                r.release();
            }
        }
    }
}

const SHARED_RO_SHARDS: usize = 16;

#[repr(align(64))]
struct AlignedSharedRoShard(spin::RwLock<BTreeMap<SharedRoKey, Arc<SharedRoMapping>>>);

impl AlignedSharedRoShard {
    const fn new() -> Self {
        Self(spin::RwLock::new(BTreeMap::new()))
    }
}

static SHARED_RO_MAPPINGS: [AlignedSharedRoShard; SHARED_RO_SHARDS] =
    [const { AlignedSharedRoShard::new() }; SHARED_RO_SHARDS];
static SHARED_RO_COUNT: AtomicUsize = AtomicUsize::new(0);
static SHARED_RO_INFLIGHT: spin::Mutex<BTreeMap<SharedRoKey, Arc<spin::Mutex<()>>>> =
    spin::Mutex::new(BTreeMap::new());

#[inline]
fn shared_ro_shard(ino: u64) -> &'static spin::RwLock<BTreeMap<SharedRoKey, Arc<SharedRoMapping>>> {
    &SHARED_RO_MAPPINGS[(ino as usize) & (SHARED_RO_SHARDS - 1)].0
}

fn acquire_shared_ro_loader(key: SharedRoKey) -> Arc<spin::Mutex<()>> {
    let mut map = SHARED_RO_INFLIGHT.lock();
    if let Some(m) = map.get(&key) {
        return m.clone();
    }
    let m = Arc::new(spin::Mutex::new(()));
    map.insert(key, m.clone());
    m
}

fn release_shared_ro_loader(key: SharedRoKey, loader: Arc<spin::Mutex<()>>) {
    let mut map = SHARED_RO_INFLIGHT.lock();
    if let Some(cur) = map.get(&key) {
        if Arc::ptr_eq(cur, &loader) && Arc::strong_count(cur) <= 2 {
            map.remove(&key);
        }
    }
}

struct SharedRoLoadSlot {
    key: SharedRoKey,
    loader: Option<Arc<spin::Mutex<()>>>,
}

impl SharedRoLoadSlot {
    fn new(key: SharedRoKey) -> Self {
        Self {
            key,
            loader: Some(acquire_shared_ro_loader(key)),
        }
    }
    fn lock(&self) -> spin::MutexGuard<'_, ()> {
        self.loader.as_ref().unwrap().lock()
    }
}

impl Drop for SharedRoLoadSlot {
    fn drop(&mut self) {
        if let Some(loader) = self.loader.take() {
            release_shared_ro_loader(self.key, loader);
        }
    }
}

/// Stage 4: Immutable physical-frame backing for large ELF binaries and shared libraries
/// (`libLLVM.so`, `librustc_driver.so`, `libc.so`, `rustc`, `clang`, `ld.lld`, etc.).
/// Multiple processes map these same 2 MiB / 4 KiB physical frames read-only / read-execute
/// at their own distinct SAS virtual addresses — zero allocation, zero memcpy, 2 MiB huge
/// iTLB pages, and a single shared physical copy in L3 cache across all 16 cores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SharedFileKey {
    ino: u64,
    file_len: u64,
    mtime_sec: i64,
    mtime_nsec: u32,
}

/// 2 MiB-aligned physical copy of an immutable RO/RX `PT_LOAD` segment whose ELF
/// `(p_vaddr - p_offset) % 2 MiB != 0` (e.g. `librustc_driver.so` 67 MiB `.text`
/// where `p_vaddr - p_offset = +0x1000`). Keeping `[file_start, file_end)` in
/// 2 MiB-aligned `SharedPhysExtent` chunks lets every process map the entire segment
/// with 2 MiB huge iTLB pages in 1 `#PF` instead of ~135 4 KiB-PTE faults.
struct AlignedSegmentChunks {
    file_start: u64,
    file_end: u64,
    va_minus_file_mod_2m: u64,
    chunks: Vec<(u64, Arc<SharedPhysExtent>)>,
}

fn aligned_huge_file_span(
    seg_vaddr: u64,
    seg_file_offset: u64,
    seg_file_size: u64,
    aligned_total: u64,
) -> Option<(u64, u64, u64)> {
    if seg_file_size < 2 * HUGEPAGE_BYTES {
        return None;
    }
    let delta_mod_2m = seg_vaddr.wrapping_sub(seg_file_offset) & (HUGEPAGE_BYTES - 1);
    if delta_mod_2m == 0 {
        return None;
    }
    let seg_file_start = align_down(seg_file_offset, PAGE_BYTES);
    let seg_file_end = align_up(seg_file_offset.saturating_add(seg_file_size), PAGE_BYTES)?
        .min(aligned_total);
    let rem_mod = seg_file_start.wrapping_add(delta_mod_2m) & (HUGEPAGE_BYTES - 1);
    let f0 = if rem_mod == 0 {
        seg_file_start
    } else {
        seg_file_start.saturating_add(HUGEPAGE_BYTES - rem_mod)
    };
    let huge_len = align_down(seg_file_end.saturating_sub(f0), HUGEPAGE_BYTES);
    if huge_len == 0 {
        return None;
    }
    Some((f0, f0.saturating_add(huge_len), delta_mod_2m))
}

struct SharedFileBacking {
    file_len: u64,
    /// Ordered, contiguous `(file_offset, extent)` chunks covering `align_up(file_len, PAGE_BYTES)`.
    chunks: Vec<(u64, Arc<SharedPhysExtent>)>,
    /// Optional 2 MiB-realigned copies for large shifted RO/RX `ET_DYN` `PT_LOAD` segments.
    aligned_segments: Vec<AlignedSegmentChunks>,
    /// Cached parsed ELF64 headers when this file is a valid ELF binary/library.
    elf_image: Option<ElfImage>,
    /// True if `libc.so.6` `fork() -> _Fork()` PC-relative jump was pre-patched once
    /// into this immutable shared backing (eliminating per-process CoW/mprotect on exec).
    libc_fork_patched: bool,
}

impl SharedFileBacking {
    fn chunks_for(&self, va_abs: u64, file_off: u64) -> (&[(u64, Arc<SharedPhysExtent>)], Option<u64>) {
        if !self.aligned_segments.is_empty() {
            let delta = va_abs.wrapping_sub(file_off) & (HUGEPAGE_BYTES - 1);
            let mut next_seg_start: Option<u64> = None;
            for seg in &self.aligned_segments {
                if seg.va_minus_file_mod_2m != delta {
                    continue;
                }
                if file_off >= seg.file_start && file_off < seg.file_end {
                    return (&seg.chunks, Some(seg.file_end));
                }
                if seg.file_start > file_off {
                    next_seg_start = Some(match next_seg_start {
                        Some(cur) => cur.min(seg.file_start),
                        None => seg.file_start,
                    });
                }
            }
            return (&self.chunks, next_seg_start);
        }
        (&self.chunks, None)
    }

    fn copy_range(&self, file_off: u64, dst: &mut [u8]) {
        let mut out_pos = 0usize;
        let mut cur_off = file_off;
        while out_pos < dst.len() {
            let rem_file = self.file_len.saturating_sub(cur_off);
            if rem_file == 0 {
                dst[out_pos..].fill(0);
                break;
            }
            let idx = self.chunks.partition_point(|(off, ext)| off + ext.bytes() <= cur_off);
            let Some((c_off, ext)) = self.chunks.get(idx) else {
                dst[out_pos..].fill(0);
                break;
            };
            if *c_off > cur_off {
                dst[out_pos..].fill(0);
                break;
            }
            let in_chunk = (cur_off - *c_off) as usize;
            let slice = ext.as_bytes();
            let avail = slice.len().saturating_sub(in_chunk).min(rem_file as usize);
            if avail == 0 {
                dst[out_pos..].fill(0);
                break;
            }
            let take = avail.min(dst.len() - out_pos);
            dst[out_pos..out_pos + take].copy_from_slice(&slice[in_chunk..in_chunk + take]);
            out_pos += take;
            cur_off += take as u64;
        }
    }
}

const SHARED_FILE_SHARDS: usize = 16;

#[repr(align(64))]
struct AlignedSharedFileShard(spin::RwLock<BTreeMap<SharedFileKey, Arc<SharedFileBacking>>>);

impl AlignedSharedFileShard {
    const fn new() -> Self {
        Self(spin::RwLock::new(BTreeMap::new()))
    }
}

static SHARED_FILE_BACKINGS: [AlignedSharedFileShard; SHARED_FILE_SHARDS] =
    [const { AlignedSharedFileShard::new() }; SHARED_FILE_SHARDS];
static SHARED_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn shared_file_shard(ino: u64) -> &'static spin::RwLock<BTreeMap<SharedFileKey, Arc<SharedFileBacking>>> {
    &SHARED_FILE_BACKINGS[(ino as usize) & (SHARED_FILE_SHARDS - 1)].0
}

/// Non-blocking O(log N) check used by `ext4_native::open` (under `Mask`) to detect
/// immutable shared libraries / git packs / `.rlib`s already cached in RAM so they
/// qualify for zero-IPC `CachedReadOpen::Lazy`.
#[inline]
pub(crate) fn has_shared_file_backing(ino: u32) -> bool {
    if SHARED_FILE_COUNT.load(Ordering::Relaxed) == 0 {
        return false;
    }
    let ino_u64 = u64::from(ino);
    let lo = SharedFileKey {
        ino: ino_u64,
        file_len: 0,
        mtime_sec: i64::MIN,
        mtime_nsec: 0,
    };
    let hi = SharedFileKey {
        ino: ino_u64,
        file_len: u64::MAX,
        mtime_sec: i64::MAX,
        mtime_nsec: u32::MAX,
    };
    shared_file_shard(ino_u64)
        .try_read()
        .is_some_and(|map| map.range(lo..=hi).next().is_some())
}
static SHARED_FILE_INFLIGHT: spin::Mutex<BTreeMap<SharedFileKey, Arc<spin::Mutex<()>>>> =
    spin::Mutex::new(BTreeMap::new());
static EXEC_ELF_PATH_CACHE: spin::RwLock<BTreeMap<String, (u64, Arc<SharedFileBacking>)>> =
    spin::RwLock::new(BTreeMap::new());

fn acquire_shared_file_loader(key: SharedFileKey) -> Arc<spin::Mutex<()>> {
    let mut map = SHARED_FILE_INFLIGHT.lock();
    if let Some(m) = map.get(&key) {
        return m.clone();
    }
    let m = Arc::new(spin::Mutex::new(()));
    map.insert(key, m.clone());
    m
}

fn release_shared_file_loader(key: SharedFileKey, loader: Arc<spin::Mutex<()>>) {
    let mut map = SHARED_FILE_INFLIGHT.lock();
    if let Some(cur) = map.get(&key) {
        if Arc::ptr_eq(cur, &loader) && Arc::strong_count(cur) <= 2 {
            map.remove(&key);
        }
    }
}

const SHARED_FILE_MIN_BYTES: u64 = 16 * 1024;
const SHARED_FILE_MAX_BYTES: u64 = 256 * 1024 * 1024;

fn copy_from_shared_chunks(
    chunks: &[(u64, Arc<SharedPhysExtent>)],
    file_len: u64,
    file_off: u64,
    dst: &mut [u8],
) {
    let mut out_pos = 0usize;
    let mut cur_off = file_off;
    while out_pos < dst.len() {
        let rem_file = file_len.saturating_sub(cur_off);
        if rem_file == 0 {
            dst[out_pos..].fill(0);
            break;
        }
        let idx = chunks.partition_point(|(off, ext)| off + ext.bytes() <= cur_off);
        let Some((c_off, ext)) = chunks.get(idx) else {
            dst[out_pos..].fill(0);
            break;
        };
        if *c_off > cur_off {
            dst[out_pos..].fill(0);
            break;
        }
        let in_chunk = (cur_off - *c_off) as usize;
        let slice = ext.as_bytes();
        let avail = slice.len().saturating_sub(in_chunk).min(rem_file as usize);
        if avail == 0 {
            dst[out_pos..].fill(0);
            break;
        }
        let take = avail.min(dst.len() - out_pos);
        dst[out_pos..out_pos + take].copy_from_slice(&slice[in_chunk..in_chunk + take]);
        out_pos += take;
        cur_off += take as u64;
    }
}

fn build_aligned_segments(
    env: &HostEnv,
    base_chunks: &[(u64, Arc<SharedPhysExtent>)],
    file_len: u64,
    aligned_total: u64,
    img: &ElfImage,
) -> Vec<AlignedSegmentChunks> {
    if img.header.e_type != 3 {
        return Vec::new();
    }
    let mut out: Vec<AlignedSegmentChunks> = Vec::new();
    for seg in &img.segments {
        if (seg.flags & PF_W) != 0 {
            continue;
        }
        let Some((f0, f1, delta_mod_2m)) =
            aligned_huge_file_span(seg.vaddr, seg.file_offset, seg.file_size, aligned_total)
        else {
            continue;
        };
        if out.iter().any(|existing| {
            existing.va_minus_file_mod_2m == delta_mod_2m
                && existing.file_start < f1
                && f0 < existing.file_end
        }) {
            continue;
        }
        let span_bytes = f1 - f0;
        if !va_cache_has_headroom(env, span_bytes) {
            continue;
        }
        let mut seg_chunks: Vec<(u64, Arc<SharedPhysExtent>)> = Vec::new();
        let mut cur = f0;
        let mut ok = true;
        while cur < f1 {
            let rem = f1 - cur;
            let max_huge_pages = ((rem / HUGEPAGE_BYTES).min(16)) * HUGEPAGE_PAGES;
            let mut try_pages = max_huge_pages;
            let mut got = None;
            while try_pages >= HUGEPAGE_PAGES {
                if let Ok(p) = env.frames.allocate_for_dma(try_pages, HUGEPAGE_PAGES) {
                    got = Some(p);
                    break;
                }
                try_pages = (try_pages / 2).max(HUGEPAGE_PAGES);
                try_pages = (try_pages / HUGEPAGE_PAGES) * HUGEPAGE_PAGES;
                if try_pages == HUGEPAGE_PAGES {
                    if let Ok(p) = env.frames.allocate_for_dma(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                        got = Some(p);
                    }
                    break;
                }
            }
            let Some(mut pages) = got else {
                ok = false;
                break;
            };
            let chunk_bytes = pages.range().page_count() * PAGE_BYTES;
            copy_from_shared_chunks(base_chunks, file_len, cur, pages.as_bytes_mut());
            seg_chunks.push((cur, SharedPhysExtent::new(pages)));
            cur += chunk_bytes;
        }
        if ok && cur == f1 {
            out.push(AlignedSegmentChunks {
                file_start: f0,
                file_end: f1,
                va_minus_file_mod_2m: delta_mod_2m,
                chunks: seg_chunks,
            });
        }
    }
    out
}

fn read_from_raw_chunks(
    chunks: &[(u64, crate::frame_owner::Pages<'static>)],
    file_len: u64,
    off: u64,
    len: usize,
) -> Option<Vec<u8>> {
    if off.checked_add(len as u64)? > file_len {
        return None;
    }
    let mut out = vec![0u8; len];
    let mut pos = 0usize;
    let mut cur = off;
    while pos < len {
        let idx = chunks.partition_point(|(c_off, p)| c_off + p.range().page_count() * PAGE_BYTES <= cur);
        let (c_off, p) = chunks.get(idx)?;
        if *c_off > cur {
            return None;
        }
        let in_c = (cur - *c_off) as usize;
        let bytes = p.as_bytes();
        let take = bytes.len().saturating_sub(in_c).min(len - pos);
        if take == 0 {
            return None;
        }
        out[pos..pos + take].copy_from_slice(&bytes[in_c..in_c + take]);
        pos += take;
        cur += take as u64;
    }
    Some(out)
}

fn patch_libc_fork_in_raw_chunks(
    chunks: &mut [(u64, crate::frame_owner::Pages<'static>)],
    file_len: u64,
    img: &ElfImage,
) -> bool {
    let Some(ehdr) = read_from_raw_chunks(chunks, file_len, 0, 64) else {
        return false;
    };
    let Some(info) = parse_section_table_info(&ehdr) else {
        return false;
    };
    let sh_bytes = usize::from(info.e_shentsize).saturating_mul(usize::from(info.e_shnum));
    if sh_bytes == 0 || sh_bytes > 256 * 1024 {
        return false;
    }
    let Some(shdrs) = read_from_raw_chunks(chunks, file_len, info.e_shoff, sh_bytes) else {
        return false;
    };
    let Some(locs) = find_dynsym_sections(&shdrs, info) else {
        return false;
    };
    let (Some(sym_len), Some(str_len)) = (
        usize::try_from(locs.sym_size).ok().filter(|&n| n <= 1024 * 1024),
        usize::try_from(locs.str_size).ok().filter(|&n| n <= 1024 * 1024),
    ) else {
        return false;
    };
    let Some(dynsym) = read_from_raw_chunks(chunks, file_len, locs.sym_off, sym_len) else {
        return false;
    };
    let Some(dynstr) = read_from_raw_chunks(chunks, file_len, locs.str_off, str_len) else {
        return false;
    };
    let fork_v =
        find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"__fork")
            .or_else(|| find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"fork"));
    let raw_fork_v = find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"_Fork");
    let (Some(fv), Some(rfv)) = (fork_v, raw_fork_v) else {
        return false;
    };
    if fv == rfv {
        return false;
    }
    let Some(seg) = img
        .segments
        .iter()
        .find(|s| (s.flags & PF_X) != 0 && fv >= s.vaddr && fv.saturating_add(16) <= s.vaddr.saturating_add(s.file_size))
    else {
        return false;
    };
    let foff = seg.file_offset + (fv - seg.vaddr);
    let idx = chunks.partition_point(|(c_off, p)| c_off + p.range().page_count() * PAGE_BYTES <= foff);
    let Some((c_off, pages)) = chunks.get_mut(idx) else {
        return false;
    };
    let in_c = (foff - *c_off) as usize;
    let slice = pages.as_bytes_mut();
    if in_c + 9 > slice.len() {
        return false;
    }
    let has_endbr = slice[in_c..in_c + 4] == [0xf3, 0x0f, 0x1e, 0xfa];
    let shift = if has_endbr { 4u64 } else { 0u64 };
    let patch_va = fv + shift;
    let Ok(rel) = i32::try_from((rfv as i64).wrapping_sub(patch_va as i64 + 5)) else {
        return false;
    };
    let b = rel.to_le_bytes();
    let dst = in_c + shift as usize;
    slice[dst..dst + 5].copy_from_slice(&[0xe9u8, b[0], b[1], b[2], b[3]]);
    true
}

fn get_or_load_shared_file_backing(
    env: &HostEnv,
    backend: &Backend,
    path: &str,
    file: &OwnedFile,
    meta: &NativeMetadata,
) -> Option<Arc<SharedFileBacking>> {
    if !is_supported()
        || meta.length < SHARED_FILE_MIN_BYTES
        || meta.length > SHARED_FILE_MAX_BYTES
    {
        return None;
    }
    let key = SharedFileKey {
        ino: meta.object.max(1),
        file_len: meta.length,
        mtime_sec: meta.modified.seconds,
        mtime_nsec: meta.modified.nanos,
    };
    if let Some(existing) = shared_file_shard(key.ino).read().get(&key).cloned() {
        return Some(existing);
    }
    let loader = acquire_shared_file_loader(key);
    let _load_guard = loader.lock();
    if let Some(existing) = shared_file_shard(key.ino).read().get(&key).cloned() {
        drop(_load_guard);
        release_shared_file_loader(key, loader);
        return Some(existing);
    }
    let aligned_total = align_up(meta.length, PAGE_BYTES)?;
    if !va_cache_has_headroom(env, aligned_total) {
        let _ = reclaim_memory_on_pressure(env);
        if !va_cache_has_headroom(env, aligned_total) {
            drop(_load_guard);
            release_shared_file_loader(key, loader);
            return None;
        }
    }
    let mut raw_chunks: Vec<(u64, crate::frame_owner::Pages<'static>)> = Vec::new();
    let mut cur = 0u64;
    while cur < aligned_total {
        let rem = aligned_total - cur;
        let mut pages = if rem >= HUGEPAGE_BYTES {
            // Allocate up to 32 MiB contiguous 2 MiB-aligned extents so large .text
            // segments (e.g. libLLVM.so / elf_so_load_32m) commit in 1 HostMappings lock!
            let max_huge_pages = ((rem / HUGEPAGE_BYTES).min(16)) * HUGEPAGE_PAGES;
            let mut try_pages = max_huge_pages;
            let mut got = None;
            while try_pages >= HUGEPAGE_PAGES {
                if let Ok(p) = env.frames.allocate_for_dma(try_pages, HUGEPAGE_PAGES) {
                    got = Some(p);
                    break;
                }
                if try_pages == HUGEPAGE_PAGES {
                    let _ = reclaim_memory_on_pressure(env);
                    if let Ok(p) = env.frames.allocate_for_dma(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                        got = Some(p);
                    }
                    break;
                }
                try_pages = (try_pages / 2).max(HUGEPAGE_PAGES);
                try_pages = (try_pages / HUGEPAGE_PAGES) * HUGEPAGE_PAGES;
            }
            match got {
                Some(p) => p,
                None => {
                    let step_pages = (rem / PAGE_BYTES).min(256);
                    match env.frames.allocate_for_dma(step_pages, 1) {
                        Ok(p) => p,
                        Err(_) => {
                            drop(_load_guard);
                            release_shared_file_loader(key, loader);
                            return None;
                        }
                    }
                }
            }
        } else {
            let mut step_pages = (rem / PAGE_BYTES).min(256);
            loop {
                match env.frames.allocate_for_dma(step_pages, 1) {
                    Ok(p) => break p,
                    Err(_) if step_pages > 1 => step_pages = (step_pages / 2).max(1),
                    Err(_) => {
                        drop(_load_guard);
                        release_shared_file_loader(key, loader);
                        return None;
                    }
                }
            }
        };
        let chunk_bytes = pages.range().page_count() * PAGE_BYTES;
        let dst = pages.as_bytes_mut();
        let file_rem = meta.length.saturating_sub(cur) as usize;
        let to_read = dst.len().min(file_rem);
        let mut done = 0usize;
        while done < to_read {
            match backend.read_at(file, cur + done as u64, &mut dst[done..to_read]) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(_) => {
                    drop(_load_guard);
                    release_shared_file_loader(key, loader);
                    return None;
                }
            }
        }
        if done < dst.len() {
            dst[done..].fill(0);
        }
        raw_chunks.push((cur, pages));
        cur += chunk_bytes;
    }
    let elf_image = raw_chunks.first().and_then(|(_, first_pages)| {
        let s = first_pages.as_bytes();
        let hdr_len = s.len().min(65536).min(meta.length as usize);
        if hdr_len < 64 || &s[..4] != b"\x7fELF" {
            return None;
        }
        if meta.length as usize <= hdr_len {
            ElfImage::parse(&s[..hdr_len]).ok()
        } else {
            ElfImage::parse_streaming(&s[..hdr_len], meta.length).ok()
        }
    });
    let libc_fork_patched = if path.contains("/libc.so") {
        elf_image
            .as_ref()
            .is_some_and(|img| patch_libc_fork_in_raw_chunks(&mut raw_chunks, meta.length, img))
    } else {
        false
    };
    let chunks: Vec<(u64, Arc<SharedPhysExtent>)> = raw_chunks
        .into_iter()
        .map(|(off, p)| (off, SharedPhysExtent::new(p)))
        .collect();
    let aligned_segments = elf_image
        .as_ref()
        .map(|img| build_aligned_segments(env, &chunks, meta.length, aligned_total, img))
        .unwrap_or_default();
    let backing = Arc::new(SharedFileBacking {
        file_len: meta.length,
        chunks,
        aligned_segments,
        elf_image,
        libc_fork_patched,
    });
        let mut map = shared_file_shard(key.ino).write();
        if let Some(prev) = map.get(&key) {
            let out = prev.clone();
            drop(map);
            drop(_load_guard);
            release_shared_file_loader(key, loader);
            return Some(out);
        }
        map.insert(key, backing.clone());
        SHARED_FILE_COUNT.fetch_add(1, Ordering::Relaxed);
        drop(map);
        drop(_load_guard);
        release_shared_file_loader(key, loader);
        Some(backing)
}

fn get_or_load_shared_file_backing_tmpfs(
    env: &HostEnv,
    file: &Arc<crate::linux_tmpfs::TmpfsFile>,
) -> Option<Arc<SharedFileBacking>> {
    let file_len = file.len();
    if !is_supported()
        || file_len < SHARED_FILE_MIN_BYTES
        || file_len > SHARED_FILE_MAX_BYTES
    {
        return None;
    }
    let cgen = file.content_gen.load(Ordering::Acquire);
    let key = SharedFileKey {
        ino: file.ino | (1u64 << 63),
        file_len,
        mtime_sec: cgen as i64,
        mtime_nsec: 0,
    };
    if let Some(existing) = shared_file_shard(key.ino).read().get(&key).cloned() {
        return Some(existing);
    }
    // Always back ET_DYN (.so / PIE) tmpfs files immediately; skip single-use non-ET_DYN
    // scratch objects (.rcgu.o) so they do not bloat SHARED_FILE_BACKINGS.
    if file.mmap_count.load(Ordering::Relaxed) <= 1 {
        let mut hdr = [0u8; 20];
        let n = crate::linux_tmpfs::Tmpfs::read_at(file, 0, &mut hdr);
        let is_et_dyn = n >= 18
            && &hdr[0..4] == b"\x7fELF"
            && u16::from_le_bytes([hdr[16], hdr[17]]) == 3;
        if !is_et_dyn {
            return None;
        }
    }
    let loader = acquire_shared_file_loader(key);
    let _load_guard = loader.lock();
    if let Some(existing) = shared_file_shard(key.ino).read().get(&key).cloned() {
        drop(_load_guard);
        release_shared_file_loader(key, loader);
        return Some(existing);
    }
    let aligned_total = align_up(file_len, PAGE_BYTES)?;
    if !va_cache_has_headroom(env, aligned_total) {
        let _ = reclaim_memory_on_pressure(env);
        if !va_cache_has_headroom(env, aligned_total) {
            return None;
        }
    }
    let mut chunks: Vec<(u64, Arc<SharedPhysExtent>)> = Vec::new();
    let mut cur = 0u64;
    while cur < aligned_total {
        let rem = aligned_total - cur;
        let mut pages = if rem >= HUGEPAGE_BYTES {
            let max_huge_pages = ((rem / HUGEPAGE_BYTES).min(16)) * HUGEPAGE_PAGES;
            let mut try_pages = max_huge_pages;
            let mut got = None;
            while try_pages >= HUGEPAGE_PAGES {
                if let Ok(p) = env.frames.allocate_for_dma(try_pages, HUGEPAGE_PAGES) {
                    got = Some(p);
                    break;
                }
                if try_pages == HUGEPAGE_PAGES {
                    let _ = reclaim_memory_on_pressure(env);
                    if let Ok(p) = env.frames.allocate_for_dma(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                        got = Some(p);
                    }
                    break;
                }
                try_pages = (try_pages / 2).max(HUGEPAGE_PAGES);
                try_pages = (try_pages / HUGEPAGE_PAGES) * HUGEPAGE_PAGES;
            }
            match got {
                Some(p) => p,
                None => {
                    let step_pages = (rem / PAGE_BYTES).min(256);
                    env.frames.allocate_for_dma(step_pages, 1).ok()?
                }
            }
        } else {
            let mut step_pages = (rem / PAGE_BYTES).min(256);
            loop {
                match env.frames.allocate_for_dma(step_pages, 1) {
                    Ok(p) => break p,
                    Err(_) if step_pages > 1 => step_pages = (step_pages / 2).max(1),
                    Err(_) => return None,
                }
            }
        };
        let chunk_bytes = pages.range().page_count() * PAGE_BYTES;
        let dst = pages.as_bytes_mut();
        let file_rem = file_len.saturating_sub(cur) as usize;
        let to_read = dst.len().min(file_rem);
        let done = if to_read > 0 {
            crate::linux_tmpfs::Tmpfs::read_at(file, cur, &mut dst[..to_read])
        } else {
            0
        };
        if done < dst.len() {
            dst[done..].fill(0);
        }
        chunks.push((cur, SharedPhysExtent::new(pages)));
        cur += chunk_bytes;
    }
    if file.content_gen.load(Ordering::Acquire) != cgen {
        drop(_load_guard);
        release_shared_file_loader(key, loader);
        return None;
    }
    let elf_image = chunks.first().and_then(|(_, first_ext)| {
        let s = first_ext.as_bytes();
        let hdr_len = s.len().min(65536).min(file_len as usize);
        if hdr_len < 64 || &s[..4] != b"\x7fELF" {
            return None;
        }
        if file_len as usize <= hdr_len {
            ElfImage::parse(&s[..hdr_len]).ok()
        } else {
            ElfImage::parse_streaming(&s[..hdr_len], file_len).ok()
        }
    });
    let aligned_segments = elf_image
        .as_ref()
        .map(|img| build_aligned_segments(env, &chunks, file_len, aligned_total, img))
        .unwrap_or_default();
    let backing = Arc::new(SharedFileBacking {
        file_len,
        chunks,
        aligned_segments,
        elf_image,
        libc_fork_patched: false,
    });
        let mut map = shared_file_shard(key.ino).write();
        if let Some(prev) = map.get(&key) {
            let out = prev.clone();
            drop(map);
            drop(_load_guard);
            release_shared_file_loader(key, loader);
            return Some(out);
        }
        map.insert(key, backing.clone());
        SHARED_FILE_COUNT.fetch_add(1, Ordering::Relaxed);
        drop(map);
        drop(_load_guard);
        release_shared_file_loader(key, loader);
        Some(backing)
}

fn evict_shared_ro_inode(ino: u64) {
    if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
        let dropped: Vec<Arc<SharedRoMapping>> = {
            let mut map = shared_ro_shard(ino).write();
            let keys: Vec<SharedRoKey> = map.keys().copied().filter(|k| k.ino == ino).collect();
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(m) = map.remove(&k) {
                    out.push(m);
                }
            }
            if !out.is_empty() {
                SHARED_RO_COUNT.fetch_sub(out.len(), Ordering::Relaxed);
            }
            out
        };
        drop(dropped);
    }
    if SHARED_FILE_COUNT.load(Ordering::Relaxed) != 0 {
        let dropped: Vec<Arc<SharedFileBacking>> = {
            let mut map = shared_file_shard(ino).write();
            let keys: Vec<SharedFileKey> = map.keys().copied().filter(|k| k.ino == ino).collect();
            let mut out = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(m) = map.remove(&k) {
                    out.push(m);
                }
            }
            if !out.is_empty() {
                SHARED_FILE_COUNT.fetch_sub(out.len(), Ordering::Relaxed);
            }
            out
        };
        if !EXEC_ELF_PATH_CACHE.read().is_empty() {
            EXEC_ELF_PATH_CACHE.write().retain(|_, (cached_ino, _)| *cached_ino != ino);
        }
        drop(dropped);
    }
}

fn evict_shared_ro_for_file(backend: &Backend, file: &OwnedFile) {
    if SHARED_RO_COUNT.load(Ordering::Relaxed) == 0 && SHARED_FILE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    if let Ok(meta) = backend.metadata(file) {
        evict_shared_ro_inode(meta.object.max(1));
    }
}

fn evict_shared_ro_path(backend: &Backend, path: &str) {
    if !CANONICAL_EXE_CACHE.read().is_empty() {
        CANONICAL_EXE_CACHE.write().remove(path);
    }
    if !EXEC_ELF_PATH_CACHE.read().is_empty() {
        EXEC_ELF_PATH_CACHE.write().remove(path);
    }
    if SHARED_RO_COUNT.load(Ordering::Relaxed) == 0 && SHARED_FILE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    if let Ok(meta) = backend.path_metadata(path.as_bytes(), false) {
        evict_shared_ro_inode(meta.object.max(1));
    }
}

#[derive(Clone)]
struct LazyFileSlice {
    start: u64,
    end: u64,
    backing: Arc<SharedFileBacking>,
    file_off: u64,
    access: ReservationAccess,
}

struct VmRegion {
    id: u64,
    base: u64,
    len: u64,
    res: OwnedReservation,
    committed: Vec<(u64, u64)>,
    rw_ranges: Vec<(u64, u64)>,
    /// Uncommitted offset intervals eligible for demand-zero #PF commit.
    lazy_ranges: Vec<(u64, u64)>,
    /// Uncommitted file-backed intervals eligible for demand-paged SharedFileBacking #PF commit.
    lazy_file_slices: Vec<LazyFileSlice>,
    has_lazy_tracking: bool,
    is_anon: bool,
    allow_huge: bool,
    is_exec_stack: bool,
    /// When populated by a clean read-only file mapping (`!MAP_FIXED`, `PROT_READ`),
    /// records `(inode, file_base_offset)` so subsequent `ld.so` `MAP_FIXED` segment
    /// overlays of the same file at matching offsets avoid redundant zeroing + re-reads.
    source_file: Option<(u64, u64)>,
    /// Writable `MAP_SHARED` file/memfd backing so `munmap`, `msync`, `execve`, and
    /// process exit write modified pages back to the underlying file (e.g. `rust-lld`
    /// `FileOutputBuffer` ELF emission).
    shared_backing: Option<SharedBacking>,
    /// Subranges `[va_off_start, va_off_end)` committed via immutable `SharedPhysExtent`
    /// physical frame aliasing from `(backing, file_off_start)`.
    shared_slices: Vec<(u64, u64, Arc<SharedFileBacking>, u64)>,
}

impl VmRegion {
    fn new(res: OwnedReservation, is_anon: bool) -> Self {
        let base = res.address();
        let len = res.bytes();
        Self {
            id: NEXT_VM_REGION_ID.fetch_add(1, Ordering::Relaxed),
            base,
            len,
            res,
            committed: Vec::new(),
            rw_ranges: Vec::new(),
            lazy_ranges: Vec::new(),
            lazy_file_slices: Vec::new(),
            has_lazy_tracking: false,
            is_anon,
            allow_huge: true,
            is_exec_stack: false,
            source_file: None,
            shared_backing: None,
            shared_slices: Vec::new(),
        }
    }

    fn record_shared_committed(&mut self, start: u64, end: u64, backing: Arc<SharedFileBacking>, file_off: u64) {
        merge_interval(&mut self.committed, start, end);
        subtract_interval(&mut self.rw_ranges, start, end);
        self.clear_lazy_range(start, end);
        self.remove_shared_slices_range(start, end);
        self.shared_slices.push((start, end, backing, file_off));
    }

    fn has_shared_overlap(&self, start: u64, end: u64) -> bool {
        self.shared_slices.iter().any(|&(s, e, _, _)| e > start && s < end)
    }

    fn remove_shared_slices_range(&mut self, start: u64, end: u64) {
        let mut i = 0usize;
        while i < self.shared_slices.len() {
            let (s, e, _, _) = self.shared_slices[i];
            if e <= start || s >= end {
                i += 1;
                continue;
            }
            if s >= start && e <= end {
                self.shared_slices.remove(i);
            } else if start <= s {
                let delta = end - s;
                self.shared_slices[i].0 = end;
                self.shared_slices[i].3 += delta;
                i += 1;
            } else if end >= e {
                self.shared_slices[i].1 = start;
                i += 1;
            } else {
                let backing = self.shared_slices[i].2.clone();
                let foff = self.shared_slices[i].3;
                self.shared_slices[i].1 = start;
                self.shared_slices.insert(i + 1, (end, e, backing, foff + (end - s)));
                i += 2;
            }
        }
    }

    fn decommit_range_dynamic(
        &mut self,
        env: &HostEnv,
        start: u64,
        end: u64,
        _cpu_mask: &AtomicU64,
    ) -> Result<(), i64> {
        self.clear_lazy_range(start, end);
        let committed_copy = self.committed.clone();
        for (cs, ce) in committed_copy {
            let os = cs.max(start);
            let oe = ce.min(end);
            if os < oe {
                // Single-CR3 Intel SDM law: decommit frees physical frames and leaves
                // PTEs non-present; all CPUs must be flushed before frames/VAs reuse.
                let retired = env
                    .host
                    .decommit_owned(&mut self.res, os, oe - os)
                    .map_err(|_| ENOMEM)?;
                retired.release();
                self.remove_committed(os, oe);
                self.remove_shared_slices_range(os, oe);
            }
        }
        Ok(())
    }

    fn collect_shared_commit_specs(
        &self,
        va_off: u64,
        len: u64,
        backing: &Arc<SharedFileBacking>,
        file_off: u64,
        access: ReservationAccess,
        out: &mut Vec<(u64, Arc<SharedPhysExtent>, u64, u64, ReservationAccess, bool)>,
    ) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let end_off = va_off.checked_add(len).ok_or(ENOMEM)?;
        if end_off > self.len {
            return Err(ENOMEM);
        }
        let mut cur_va = va_off;
        let mut cur_file = file_off;
        while cur_va < end_off {
            let rem = end_off - cur_va;
            let va_abs = self.base + cur_va;
            let (chunks, seg_limit) = backing.chunks_for(va_abs, cur_file);
            let idx = chunks.partition_point(|(off, ext)| off + ext.bytes() <= cur_file);
            let Some((c_off, ext)) = chunks.get(idx) else {
                return Err(ENOMEM);
            };
            if *c_off > cur_file {
                return Err(ENOMEM);
            }
            let in_chunk = cur_file - *c_off;
            let avail = ext.bytes().saturating_sub(in_chunk);
            if avail == 0 {
                return Err(ENOMEM);
            }
            let mut step = rem.min(avail);
            if let Some(lim) = seg_limit {
                let to_lim = lim.saturating_sub(cur_file);
                if to_lim > 0 && to_lim < step {
                    step = to_lim;
                }
            }
            let phys_abs = ext.phys_start() + in_chunk;
            let use_huge = step >= HUGEPAGE_BYTES
                && (va_abs % HUGEPAGE_BYTES == 0)
                && (phys_abs % HUGEPAGE_BYTES == 0);
            let commit_bytes = if use_huge {
                align_down(step, HUGEPAGE_BYTES)
            } else if step >= HUGEPAGE_BYTES && (phys_abs % HUGEPAGE_BYTES) == (va_abs % HUGEPAGE_BYTES) {
                let to_huge = HUGEPAGE_BYTES - (va_abs % HUGEPAGE_BYTES);
                if to_huge < step { to_huge } else { step }
            } else {
                step
            };
            out.push((cur_va, ext.clone(), in_chunk, commit_bytes, access, use_huge));
            cur_va += commit_bytes;
            cur_file += commit_bytes;
        }
        Ok(())
    }

    fn commit_shared_range(
        &mut self,
        env: &HostEnv,
        va_off: u64,
        len: u64,
        backing: &Arc<SharedFileBacking>,
        file_off: u64,
        access: ReservationAccess,
    ) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let end_off = va_off.checked_add(len).ok_or(ENOMEM)?;
        let mut specs = Vec::new();
        self.collect_shared_commit_specs(va_off, len, backing, file_off, access, &mut specs)?;
        if specs.len() == 1 {
            let (cur_va, ext, in_chunk, commit_bytes, acc, use_huge) = specs.pop().unwrap();
            env.host
                .commit_shared_owned(&mut self.res, cur_va, ext, in_chunk, commit_bytes, acc, use_huge)
                .map_err(|_| ENOMEM)?;
        } else if !specs.is_empty() {
            env.host
                .commit_shared_owned_batch(&mut self.res, specs)
                .map_err(|_| ENOMEM)?;
        }
        self.record_shared_committed(va_off, end_off, backing.clone(), file_off);
        Ok(())
    }

    fn commit_shared_runs_batch(
        &mut self,
        env: &HostEnv,
        backing: &Arc<SharedFileBacking>,
        runs: &[(u64, u64, u64, ReservationAccess)],
    ) -> Result<(), i64> {
        if runs.is_empty() {
            return Ok(());
        }
        let mut specs = Vec::with_capacity(runs.len());
        for &(va_off, len, file_off, access) in runs {
            self.collect_shared_commit_specs(va_off, len, backing, file_off, access, &mut specs)?;
        }
        if specs.len() == 1 {
            let (cur_va, ext, in_chunk, commit_bytes, acc, use_huge) = specs.pop().unwrap();
            env.host
                .commit_shared_owned(&mut self.res, cur_va, ext, in_chunk, commit_bytes, acc, use_huge)
                .map_err(|_| ENOMEM)?;
        } else if !specs.is_empty() {
            env.host
                .commit_shared_owned_batch(&mut self.res, specs)
                .map_err(|_| ENOMEM)?;
        }
        for &(va_off, len, file_off, _) in runs {
            self.record_shared_committed(va_off, va_off + len, backing.clone(), file_off);
        }
        Ok(())
    }

    fn materialize_private_rw(
        &mut self,
        env: &HostEnv,
        start: u64,
        end: u64,
        cpu_mask: &AtomicU64,
    ) -> Result<(), i64> {
        if !self.has_shared_overlap(start, end) {
            return Ok(());
        }
        let overlaps: Vec<(u64, u64, Arc<SharedFileBacking>, u64)> = self
            .shared_slices
            .iter()
            .filter_map(|(s, e, b, fo)| {
                let os = (*s).max(start);
                let oe = (*e).min(end);
                (os < oe).then(|| (os, oe, b.clone(), fo + (os - *s)))
            })
            .collect();
        for (os, oe, backing, foff) in overlaps {
            let bytes = oe - os;
            self.decommit_range_dynamic(env, os, oe, cpu_mask)?;
            self.ensure_committed_mode(env, os, bytes, bytes >= HUGEPAGE_BYTES, false)?;
            let dst = user_slice_mut(self.base + os, bytes as usize)?;
            backing.copy_range(foff, dst);
        }
        Ok(())
    }

    fn end(&self) -> u64 {
        self.base + self.len
    }

    fn add_lazy_range(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        self.remove_lazy_file_range(start, end);
        merge_interval(&mut self.lazy_ranges, start, end);
        self.ensure_lazy_tracked();
    }

    fn add_lazy_file_slice(
        &mut self,
        start: u64,
        end: u64,
        backing: Arc<SharedFileBacking>,
        file_off: u64,
        access: ReservationAccess,
    ) {
        if start >= end {
            return;
        }
        subtract_interval(&mut self.lazy_ranges, start, end);
        self.remove_lazy_file_range(start, end);
        self.lazy_file_slices.push(LazyFileSlice {
            start,
            end,
            backing,
            file_off,
            access,
        });
        self.ensure_lazy_tracked();
    }

    fn ensure_lazy_tracked(&mut self) {
        if !self.has_lazy_tracking {
            self.has_lazy_tracking = true;
            LINUX_LAZY_REGIONS_COUNT.fetch_add(1, Ordering::AcqRel);
        }
        LINUX_LAZY_RANGE_MIN.fetch_min(self.base, Ordering::Release);
        LINUX_LAZY_RANGE_MAX.fetch_max(self.end(), Ordering::Release);
    }

    fn remove_lazy_file_range(&mut self, start: u64, end: u64) {
        let mut i = 0usize;
        while i < self.lazy_file_slices.len() {
            let s = self.lazy_file_slices[i].start;
            let e = self.lazy_file_slices[i].end;
            if e <= start || s >= end {
                i += 1;
                continue;
            }
            if s >= start && e <= end {
                self.lazy_file_slices.remove(i);
            } else if start <= s {
                let delta = end - s;
                self.lazy_file_slices[i].start = end;
                self.lazy_file_slices[i].file_off += delta;
                i += 1;
            } else if end >= e {
                self.lazy_file_slices[i].end = start;
                i += 1;
            } else {
                let tail = LazyFileSlice {
                    start: end,
                    end: e,
                    backing: self.lazy_file_slices[i].backing.clone(),
                    file_off: self.lazy_file_slices[i].file_off + (end - s),
                    access: self.lazy_file_slices[i].access,
                };
                self.lazy_file_slices[i].end = start;
                self.lazy_file_slices.insert(i + 1, tail);
                i += 2;
            }
        }
    }

    fn update_lazy_file_access(&mut self, start: u64, end: u64, access: ReservationAccess) {
        if access == ReservationAccess::NoAccess {
            self.remove_lazy_file_range(start, end);
            if self.lazy_ranges.is_empty() && self.lazy_file_slices.is_empty() {
                self.release_lazy_tracking();
            }
            return;
        }
        let mut updated: Vec<LazyFileSlice> = Vec::new();
        for sl in &self.lazy_file_slices {
            let os = sl.start.max(start);
            let oe = sl.end.min(end);
            if os < oe {
                updated.push(LazyFileSlice {
                    start: os,
                    end: oe,
                    backing: sl.backing.clone(),
                    file_off: sl.file_off + (os - sl.start),
                    access,
                });
            }
        }
        if !updated.is_empty() {
            self.remove_lazy_file_range(start, end);
            self.lazy_file_slices.extend(updated);
        }
    }

    fn clear_lazy_range(&mut self, start: u64, end: u64) {
        if !self.has_lazy_tracking || start >= end {
            return;
        }
        subtract_interval(&mut self.lazy_ranges, start, end);
        self.remove_lazy_file_range(start, end);
        if self.lazy_ranges.is_empty() && self.lazy_file_slices.is_empty() {
            self.release_lazy_tracking();
        }
    }

    fn release_lazy_tracking(&mut self) {
        if self.has_lazy_tracking {
            self.has_lazy_tracking = false;
            self.lazy_ranges.clear();
            self.lazy_file_slices.clear();
            if LINUX_LAZY_REGIONS_COUNT.fetch_sub(1, Ordering::AcqRel) == 1 {
                LINUX_LAZY_RANGE_MIN.store(u64::MAX, Ordering::Release);
                LINUX_LAZY_RANGE_MAX.store(0, Ordering::Release);
            }
        }
    }

    fn record_committed(&mut self, start: u64, end: u64) {
        merge_interval(&mut self.committed, start, end);
        merge_interval(&mut self.rw_ranges, start, end);
        self.clear_lazy_range(start, end);
    }

    fn remove_committed(&mut self, start: u64, end: u64) {
        subtract_interval(&mut self.committed, start, end);
        subtract_interval(&mut self.rw_ranges, start, end);
    }

    fn lazy_interval_containing(&self, page_off: u64) -> Option<(u64, u64)> {
        self.lazy_ranges
            .iter()
            .copied()
            .find(|&(ls, le)| page_off >= ls && page_off < le)
    }

    fn lazy_file_containing(&self, page_off: u64) -> Option<&LazyFileSlice> {
        self.lazy_file_slices
            .iter()
            .find(|sl| page_off >= sl.start && page_off < sl.end)
    }

    fn plan_lazy_fault(&self, fault_off: u64) -> LazyFaultPlan {
        let page_off = align_down(fault_off, PAGE_BYTES);
        if page_off >= self.len {
            return LazyFaultPlan::Decline;
        }
        if is_interval_covered(&self.committed, page_off, page_off + PAGE_BYTES) {
            return LazyFaultPlan::AlreadyCommitted;
        }
        if let Some(sl) = self.lazy_file_containing(page_off) {
            let page_foff = sl.file_off + (page_off - sl.start);
            let file_aligned_end = align_up(sl.backing.file_len, PAGE_BYTES).unwrap_or(sl.backing.file_len);
            if matches!(sl.access, ReservationAccess::ReadOnly | ReservationAccess::ReadExecute)
                && page_foff < file_aligned_end
            {
                // Shared RO/RX demand fault: commit 2 MiB huge SharedPhysExtent if aligned
                // and completely covered by this slice + file chunk; else up to 512 KiB slice.
                let (chunks, seg_limit) = sl.backing.chunks_for(self.base + page_off, page_foff);
                let idx = chunks.partition_point(|(off, ext)| off + ext.bytes() <= page_foff);
                if let Some((c_off, ext)) = chunks.get(idx) {
                    if *c_off <= page_foff && page_foff < *c_off + ext.bytes() {
                        let mut c_end = (*c_off + ext.bytes()).min(file_aligned_end);
                        if let Some(lim) = seg_limit {
                            c_end = c_end.min(lim);
                        }
                        let slice_file_end = sl.file_off + (sl.end - sl.start);
                        let max_va_end = sl.start + (c_end.min(slice_file_end) - sl.file_off);
                        let min_va_start = sl.start + ((*c_off).max(sl.file_off) - sl.file_off);
                        let huge_va = align_down(page_off, HUGEPAGE_BYTES);
                        let huge_end = huge_va.saturating_add(HUGEPAGE_BYTES);
                        let huge_foff = sl.file_off + huge_va.saturating_sub(sl.start);
                        let phys_huge = ext.phys_start() + huge_foff.saturating_sub(*c_off);
                        if huge_va >= min_va_start
                            && huge_end <= max_va_end
                            && (self.base + huge_va) % HUGEPAGE_BYTES == 0
                            && phys_huge % HUGEPAGE_BYTES == 0
                        {
                            // Fault-around consecutive 2 MiB-aligned chunks within this slice (up to 64 MiB)
                            // so large .text/.rodata segments (including librustc_driver.so 64 MiB LOAD 1) map in 1 #PF.
                            const HUGE_FA_MAX: u64 = 32 * HUGEPAGE_BYTES;
                            let seg_end_file = seg_limit.map_or(file_aligned_end, |lim| file_aligned_end.min(lim));
                            let slice_end_aligned = sl.start
                                + (seg_end_file.min(slice_file_end).saturating_sub(sl.file_off));
                            let mut run_lo = huge_va;
                            let mut run_hi = huge_end;
                            while run_hi + HUGEPAGE_BYTES <= slice_end_aligned
                                && (run_hi - run_lo) < HUGE_FA_MAX
                            {
                                let next_foff = sl.file_off + (run_hi - sl.start);
                                let nidx = chunks.partition_point(|(o, e)| o + e.bytes() <= next_foff);
                                let Some((nc_off, next_ext)) = chunks.get(nidx) else { break };
                                let in_c = next_foff.saturating_sub(*nc_off);
                                if *nc_off > next_foff
                                    || next_ext.bytes().saturating_sub(in_c) < HUGEPAGE_BYTES
                                    || (next_ext.phys_start() + in_c) % HUGEPAGE_BYTES != 0
                                    || (self.base + run_hi) % HUGEPAGE_BYTES != 0
                                {
                                    break;
                                }
                                run_hi += HUGEPAGE_BYTES;
                            }
                            while run_lo >= sl.start + HUGEPAGE_BYTES
                                && (run_hi - run_lo) < HUGE_FA_MAX
                            {
                                let prev_va = run_lo - HUGEPAGE_BYTES;
                                let prev_foff = sl.file_off + (prev_va - sl.start);
                                let pidx = chunks.partition_point(|(o, e)| o + e.bytes() <= prev_foff);
                                let Some((pc_off, prev_ext)) = chunks.get(pidx) else { break };
                                let in_c = prev_foff.saturating_sub(*pc_off);
                                if *pc_off > prev_foff
                                    || prev_ext.bytes().saturating_sub(in_c) < HUGEPAGE_BYTES
                                    || (prev_ext.phys_start() + in_c) % HUGEPAGE_BYTES != 0
                                    || (self.base + prev_va) % HUGEPAGE_BYTES != 0
                                {
                                    break;
                                }
                                run_lo = prev_va;
                            }
                            let gaps = self.uncommitted_gaps(run_lo, run_hi);
                            if let Some((gs, ge)) = gaps.into_iter().find(|&(gs, ge)| huge_va >= gs && huge_end <= ge) {
                                let g_lo = align_up(gs, HUGEPAGE_BYTES).unwrap_or(huge_va).min(huge_va);
                                let g_hi = align_down(ge, HUGEPAGE_BYTES).max(huge_end);
                                if g_lo <= huge_va && g_hi >= huge_end {
                                    return LazyFaultPlan::SharedFile {
                                        va_off: g_lo,
                                        len: g_hi - g_lo,
                                        backing: sl.backing.clone(),
                                        file_off: sl.file_off + (g_lo - sl.start),
                                        access: sl.access,
                                    };
                                }
                            }
                        }
                        let cluster = 256 * PAGE_BYTES;
                        let cl_lo = align_down(page_off, cluster).max(min_va_start);
                        let cl_hi = cl_lo.saturating_add(cluster).min(max_va_end);
                        let gaps = self.uncommitted_gaps(cl_lo, cl_hi);
                        if let Some((gs, ge)) = gaps.into_iter().find(|&(gs, ge)| page_off >= gs && page_off < ge) {
                            return LazyFaultPlan::SharedFile {
                                va_off: gs,
                                len: ge - gs,
                                backing: sl.backing.clone(),
                                file_off: sl.file_off + (gs - sl.start),
                                access: sl.access,
                            };
                        }
                    }
                }
            }
            // Private RW (.data CoW) or beyond-EOF zero page: fault up to 512 KiB (128 x 4 KiB
            // non-huge PTEs) so ld.so relocation on large .so files (librustc_driver.so) cuts
            // #PF & HostMappings locks by 128x while avoiding 2 MiB demotion on RELRO mprotect.
            const PRIV_CLUSTER: u64 = 128 * PAGE_BYTES;
            let pc_lo = align_down(page_off, PRIV_CLUSTER).max(sl.start);
            let pc_hi = pc_lo.saturating_add(PRIV_CLUSTER).min(sl.end);
            let gaps = self.uncommitted_gaps(pc_lo, pc_hi);
            let (gs, ge) = gaps
                .into_iter()
                .find(|&(gs, ge)| page_off >= gs && page_off < ge)
                .unwrap_or((page_off, page_off + PAGE_BYTES));
            return LazyFaultPlan::PrivateFile {
                va_off: gs,
                len: ge - gs,
                backing: sl.backing.clone(),
                file_off: sl.file_off + (gs - sl.start),
                access: sl.access,
            };
        }
        let Some((ls, le)) = self.lazy_interval_containing(page_off) else {
            return LazyFaultPlan::Decline;
        };
        if self.allow_huge {
            let huge_start = align_down(page_off, HUGEPAGE_BYTES);
            let huge_end = huge_start.saturating_add(HUGEPAGE_BYTES);
            if huge_start >= ls
                && huge_end <= le
                && huge_end <= self.len
                && (self.base + huge_start) % HUGEPAGE_BYTES == 0
            {
                let gaps = self.uncommitted_gaps(huge_start, huge_end);
                if gaps.len() == 1 && gaps[0] == (huge_start, huge_end) {
                    return LazyFaultPlan::Huge {
                        chunk_off: huge_start,
                        page_off,
                        gap_lo: huge_start,
                        gap_hi: huge_end,
                    };
                }
            }
        }
        let gaps = self.uncommitted_gaps(ls, le);
        let Some((gs, ge)) = gaps.into_iter().find(|&(gs, ge)| page_off >= gs && page_off < ge) else {
            return LazyFaultPlan::AlreadyCommitted;
        };
        LazyFaultPlan::Base {
            page_off,
            gap_lo: gs,
            gap_hi: ge,
            small_chunk: !self.allow_huge,
        }
    }

    fn install_lazy_backing(
        &mut self,
        env: &HostEnv,
        fault_off: u64,
        chunk_off: u64,
        backing: crate::frame_owner::Pages<'static>,
        huge: bool,
    ) -> bool {
        let page_off = align_down(fault_off, PAGE_BYTES);
        if page_off >= self.len {
            if huge {
                crate::frame_owner::Frames::recycle_zeroed_2m(backing);
            }
            return false;
        }
        if is_interval_covered(&self.committed, page_off, page_off + PAGE_BYTES) {
            if huge {
                crate::frame_owner::Frames::recycle_zeroed_2m(backing);
            }
            return is_interval_covered(&self.rw_ranges, page_off, page_off + PAGE_BYTES);
        }
        let Some((ls, le)) = self.lazy_interval_containing(page_off) else {
            if huge {
                crate::frame_owner::Frames::recycle_zeroed_2m(backing);
            }
            return false;
        };
        let bytes = backing.range().page_count() * PAGE_BYTES;
        let end_off = chunk_off.saturating_add(bytes);
        if chunk_off < ls || end_off > le || end_off > self.len {
            // Geometry changed concurrently (e.g. partial mprotect/munmap); retry cleanly.
            if huge {
                crate::frame_owner::Frames::recycle_zeroed_2m(backing);
            }
            return true;
        }
        let gaps = self.uncommitted_gaps(chunk_off, end_off);
        if gaps.len() != 1 || gaps[0] != (chunk_off, end_off) {
            // Sibling thread partially/fully committed overlapping range; retry cleanly.
            if huge {
                crate::frame_owner::Frames::recycle_zeroed_2m(backing);
            }
            return true;
        }
        let commit_t0 = env.host.now_ns();
        let ok = if huge {
            env.host.commit_owned_huge(&mut self.res, chunk_off, backing).is_ok()
        } else {
            env.host.commit_owned(&mut self.res, chunk_off, backing).is_ok()
        };
        prof_add(PROF_PF_COMMIT_NS, env.host.now_ns().saturating_sub(commit_t0));
        if ok {
            self.record_committed(chunk_off, end_off);
            if huge {
                LINUX_PF_HUGE_COMMITS.fetch_add(1, Ordering::Relaxed);
            } else {
                LINUX_PF_BASE_COMMITS.fetch_add(1, Ordering::Relaxed);
            }
            true
        } else {
            false
        }
    }

    fn uncommitted_gaps(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut gaps = Vec::new();
        let mut cur = start;
        for &(cs, ce) in &self.committed {
            if ce <= cur {
                continue;
            }
            if cs >= end {
                break;
            }
            if cs > cur {
                gaps.push((cur, cs));
            }
            cur = ce.min(end);
            if cur >= end {
                break;
            }
        }
        if cur < end {
            gaps.push((cur, end));
        }
        gaps
    }

    fn ensure_committed(&mut self, env: &HostEnv, start_off: u64, len: u64, allow_huge: bool) -> Result<(), i64> {
        self.ensure_committed_mode(env, start_off, len, allow_huge, true)
    }

    fn ensure_committed_mode(
        &mut self,
        env: &HostEnv,
        start_off: u64,
        len: u64,
        allow_huge: bool,
        zero_fill: bool,
    ) -> Result<(), i64> {
        let end_off = start_off.checked_add(len).ok_or(ENOMEM)?;
        if end_off > self.len {
            return Err(ENOMEM);
        }
        let gaps = self.uncommitted_gaps(start_off, end_off);
        let mut pending: Vec<(u64, crate::frame_owner::Pages<'static>, bool)> = Vec::new();
        let mut pending_ranges: Vec<(u64, u64)> = Vec::new();
        const MAX_BATCH: usize = 32;
        let flush_batch = |this: &mut Self,
                           pending: &mut Vec<(u64, crate::frame_owner::Pages<'static>, bool)>,
                           pending_ranges: &mut Vec<(u64, u64)>|
         -> Result<(), i64> {
            if pending.is_empty() {
                return Ok(());
            }
            let batch = core::mem::take(pending);
            let ranges = core::mem::take(pending_ranges);
            if batch.len() == 1 {
                let (off, backing, huge) = batch.into_iter().next().unwrap();
                if huge {
                    env.host.commit_owned_huge(&mut this.res, off, backing).map_err(|_| ENOMEM)?;
                } else {
                    env.host.commit_owned(&mut this.res, off, backing).map_err(|_| ENOMEM)?;
                }
            } else {
                env.host.commit_owned_batch(&mut this.res, batch).map_err(|_| ENOMEM)?;
            }
            for (s, e) in ranges {
                this.record_committed(s, e);
            }
            Ok(())
        };
        for (gs, ge) in gaps {
            let mut cur = gs;
            while cur < ge {
                let rem = ge - cur;
                let va = self.base + cur;
                if allow_huge && (va % HUGEPAGE_BYTES == 0) && rem >= HUGEPAGE_BYTES {
                    let alloc_huge = if zero_fill {
                        // Allocate 1 x 2 MiB per step so Frames::allocate pops directly from
                        // PREZERO_2M_POOL (which already guarantees zeroed pages, no re-zeroing).
                        env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES).ok().or_else(|| {
                            if reclaim_memory_on_pressure(env) > 0 {
                                env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES).ok()
                            } else {
                                None
                            }
                        })
                    } else {
                        env.frames.allocate_for_dma(HUGEPAGE_PAGES, HUGEPAGE_PAGES).ok().or_else(|| {
                            if reclaim_memory_on_pressure(env) > 0 {
                                env.frames.allocate_for_dma(HUGEPAGE_PAGES, HUGEPAGE_PAGES).ok()
                            } else {
                                None
                            }
                        })
                    };
                    if let Some(backing) = alloc_huge {
                        pending.push((cur, backing, true));
                        pending_ranges.push((cur, cur + HUGEPAGE_BYTES));
                        cur += HUGEPAGE_BYTES;
                        if pending.len() >= MAX_BATCH {
                            flush_batch(self, &mut pending, &mut pending_ranges)?;
                        }
                        continue;
                    }
                }
                let step = rem.min(256 * PAGE_BYTES);
                let step_aligned = if allow_huge && rem >= HUGEPAGE_BYTES {
                    let next_huge = align_up(va, HUGEPAGE_BYTES).unwrap_or(va + step);
                    let to_huge = next_huge.saturating_sub(va);
                    if to_huge > 0 && to_huge < step { to_huge } else { step }
                } else {
                    step
                };
                let mut pages = step_aligned / PAGE_BYTES;
                let mut reclaimed_once = false;
                let backing = loop {
                    let alloc_res = if zero_fill {
                        env.frames.allocate(pages, 1)
                    } else {
                        env.frames.allocate_for_dma(pages, 1)
                    };
                    match alloc_res {
                        Ok(b) => break b,
                        Err(_) if !reclaimed_once => {
                            reclaimed_once = true;
                            reclaim_memory_on_pressure(env);
                        }
                        Err(_) if pages > 1 => {
                            pages = (pages / 2).max(1);
                        }
                        Err(_) => return Err(ENOMEM),
                    }
                };
                let actual_bytes = pages * PAGE_BYTES;
                pending.push((cur, backing, false));
                pending_ranges.push((cur, cur + actual_bytes));
                cur += actual_bytes;
                if pending.len() >= MAX_BATCH {
                    flush_batch(self, &mut pending, &mut pending_ranges)?;
                }
            }
        }
        flush_batch(self, &mut pending, &mut pending_ranges)?;
        Ok(())
    }
}

fn retire_region(env: &HostEnv, region: VmRegion) {
    retire_region_masked(env, region, u64::MAX);
}

fn retire_region_masked(env: &HostEnv, mut region: VmRegion, cpu_mask: u64) {
    region.release_lazy_tracking();
    if let Ok(retired) = env.host.retire_reserved_masked(region.res, cpu_mask) {
        retired.release();
    }
}

fn retire_regions_deferred(env: &HostEnv, regions: Vec<VmRegion>) {
    if regions.is_empty() {
        return;
    }
    let mut batch: Vec<OwnedReservation> = Vec::with_capacity(regions.len());
    for mut r in regions {
        r.release_lazy_tracking();
        batch.push(r.res);
    }
    if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut batch) {
        for r in retired_list {
            r.release();
        }
    }
}

#[allow(dead_code)]
fn retire_region_dynamic(env: &HostEnv, mut region: VmRegion, _cpu_mask: &AtomicU64) {
    region.release_lazy_tracking();
    // Single-CR3 Intel SDM law: unmap PTEs immediately and quarantine spans + frames
    // until a batched all-CPU shootdown completes (amortizing NMI shootdowns ~32x).
    let mut batch = alloc::vec![region.res];
    if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut batch) {
        for r in retired_list {
            r.release();
        }
    }
}

#[inline]
fn set_scheduler_vm_mask(mask: Option<Arc<AtomicU64>>) {
    if let Ok(home) = crate::browser_smp::homes().current() {
        home.set_current_vm_cpu_mask(mask);
    }
}

const VA_CACHE_HUGE_ENTRY_MAX: u64 = 256 * 1024 * 1024;
const VA_CACHE_ANON_HUGE_MAX: u64 = 128 * 1024 * 1024;
const INITIAL_STACK_COMMIT: u64 = 64 * 1024;
const EXEC_STACK_POOL_PER_CPU_CAP: usize = 8;
const SHARED_RO_MAX_ENTRIES: usize = 4096;

#[repr(align(64))]
struct AlignedStackPool(spin::Mutex<Vec<VmRegion>>);

impl AlignedStackPool {
    const fn new() -> Self {
        Self(spin::Mutex::new(Vec::new()))
    }
}

/// Per-CPU recycled 8 MiB exec stacks (only populated by single-CPU processes
/// whose `used_cpus == 1 << cpu`), guaranteeing zero cross-CPU TLB mask
/// contamination and zero global lock contention on `posix_spawn`/`execve`.
static EXEC_STACK_POOLS: [AlignedStackPool; crate::arch::CPU_CAPACITY] =
    [const { AlignedStackPool::new() }; crate::arch::CPU_CAPACITY];

/// Dynamic Linux-style memory-pressure check: cache unmapped anonymous VA
/// regions only while physical free RAM stays above a 25% low watermark.
#[inline]
fn va_cache_has_headroom(env: &HostEnv, extra_bytes: u64) -> bool {
    let (total, free) = env.frames.memory_budget();
    let low_watermark = total / 4;
    free.saturating_sub(extra_bytes) > low_watermark
}

/// Linux-style shrinker invoked when physical frame allocation faces pressure:
/// drains idle pre-zeroed 2 MiB frames and reclaims unmapped VA caches across
/// all live Linux processes (using `try_lock` so callers holding their own VM
/// lock can never deadlock).
fn reclaim_memory_on_pressure(env: &HostEnv) -> u64 {
    Frames::drain_prezero_pool();
    let mut reclaimed = crate::folio_pool::drain() as u64;
    if let Ok(flushed) = env.host.flush_deferred_retires() {
        for r in flushed {
            reclaimed = reclaimed.saturating_add(PAGE_BYTES);
            r.release();
        }
    }
    if SHARED_RO_COUNT.load(Ordering::Relaxed) > 0 {
        let mut dropped = Vec::new();
        for shard in &SHARED_RO_MAPPINGS {
            if let Some(mut map) = shard.0.try_write() {
                let removed = map.len();
                for (_, m) in core::mem::take(&mut *map) {
                    reclaimed = reclaimed.saturating_add(m.len);
                    dropped.push(m);
                }
                if removed > 0 {
                    SHARED_RO_COUNT.fetch_sub(removed, Ordering::Relaxed);
                }
            }
        }
        drop_shared_ro_batch(env, dropped);
    }
    if SHARED_FILE_COUNT.load(Ordering::Relaxed) > 0 {
        let mut dropped = Vec::new();
        for shard in &SHARED_FILE_BACKINGS {
            if let Some(mut map) = shard.0.try_write() {
                let removed = map.len();
                for (_, m) in core::mem::take(&mut *map) {
                    reclaimed = reclaimed.saturating_add(m.file_len);
                    dropped.push(m);
                }
                if removed > 0 {
                    SHARED_FILE_COUNT.fetch_sub(removed, Ordering::Relaxed);
                }
            }
        }
        if !dropped.is_empty() {
            if let Some(mut pcache) = EXEC_ELF_PATH_CACHE.try_write() {
                pcache.clear();
            }
            drop(dropped);
        }
    }
    for slot in &EXEC_STACK_POOLS {
        if let Some(mut pool) = slot.0.try_lock() {
            let drained: Vec<VmRegion> = core::mem::take(&mut *pool);
            drop(pool);
            for region in drained {
                reclaimed = reclaimed.saturating_add(INITIAL_STACK_COMMIT);
                retire_region(env, region);
            }
        }
    }
    let procs: Vec<Arc<LinuxProcess>> = match PROCESSES.try_lock() {
        Some(map) => map.values().cloned().collect(),
        None => Vec::new(),
    };
    for p in procs {
        let vm_arc = match p.vm.try_lock() {
            Some(g) => g.clone(),
            None => continue,
        };
        if let Some(mut vm) = vm_arc.try_write() {
            reclaimed = reclaimed.saturating_add(vm.drain_va_caches(env));
        }
    }
    if let Ok(flushed) = env.host.flush_deferred_retires() {
        for r in flushed {
            reclaimed = reclaimed.saturating_add(PAGE_BYTES);
            r.release();
        }
    }
    reclaimed
}

struct VmSpace {
    regions: Vec<VmRegion>,
    /// Attached cross-process read-only file mappings (`(mapped_start, mapped_end, mapping)`).
    /// Unmapping or exiting drops the `Arc` with zero PTE writes and zero TLB shootdowns.
    shared_ro_regions: Vec<(u64, u64, Arc<SharedRoMapping>)>,
    /// Exact scheduler-maintained bitmask of every CPU that has ever executed a thread
    /// while this `VmSpace` was attached (updated with `SeqCst` before `context::switch`).
    used_cpus: Arc<AtomicU64>,
    va_cache_huge: BTreeMap<u64, Vec<VmRegion>>,
    va_cache_huge_bytes: u64,
    va_cache_small: BTreeMap<u64, Vec<VmRegion>>,
    va_cache_small_bytes: u64,
    brk_region_idx: Option<usize>,
    brk_base: u64,
    brk_cur: u64,
    brk_limit: u64,
}

impl VmSpace {
    fn new() -> Self {
        let init_mask = crate::arch::runtime::current_cpu_index()
            .filter(|&c| c < 64)
            .map(|c| 1u64 << c)
            .unwrap_or(u64::MAX);
        Self {
            regions: Vec::new(),
            shared_ro_regions: Vec::new(),
            used_cpus: Arc::new(AtomicU64::new(init_mask)),
            va_cache_huge: BTreeMap::new(),
            va_cache_huge_bytes: 0,
            va_cache_small: BTreeMap::new(),
            va_cache_small_bytes: 0,
            brk_region_idx: None,
            brk_base: 0,
            brk_cur: 0,
            brk_limit: 0,
        }
    }

    #[inline]
    fn note_current_cpu(&self) {
        if let Some(c) = crate::arch::runtime::current_cpu_index() {
            if c < 64 {
                let bit = 1u64 << c;
                if (self.used_cpus.load(Ordering::Relaxed) & bit) == 0 {
                    self.used_cpus.fetch_or(bit, Ordering::SeqCst);
                }
            }
        }
    }

    fn init_brk(&mut self, env: &HostEnv) -> Result<(), i64> {
        let res = match env.host.reserve_owned(LINUX_BRK_RESERVE_BYTES, HUGEPAGE_BYTES) {
            Ok(r) => r,
            Err(_) => {
                let _ = reclaim_memory_on_pressure(env);
                env.host
                    .reserve_owned(LINUX_BRK_RESERVE_BYTES, HUGEPAGE_BYTES)
                    .map_err(|_| ENOMEM)?
            }
        };
        let base = res.address();
        let idx = self.regions.len();
        self.regions.push(VmRegion::new(res, true));
        self.brk_region_idx = Some(idx);
        self.brk_base = base;
        self.brk_cur = base;
        self.brk_limit = base + LINUX_BRK_RESERVE_BYTES;
        Ok(())
    }

    fn set_brk(&mut self, env: &HostEnv, addr: u64) -> u64 {
        if self.brk_region_idx.is_none() {
            if self.init_brk(env).is_err() {
                return 0;
            }
        }
        if addr == 0 || addr < self.brk_base || addr > self.brk_limit {
            return self.brk_cur;
        }
        let Some(idx) = self.brk_region_idx else {
            return self.brk_cur;
        };
        let target_end = match align_up(addr - self.brk_base, HUGEPAGE_BYTES) {
            Some(v) => v.min(self.brk_limit - self.brk_base),
            None => return self.brk_cur,
        };
        if target_end > 0 {
            if self.regions[idx]
                .ensure_committed(env, 0, target_end, true)
                .is_err()
            {
                let freed = self
                    .drain_va_caches(env)
                    .saturating_add(reclaim_memory_on_pressure(env));
                if freed == 0
                    || self.regions[idx]
                        .ensure_committed(env, 0, target_end, true)
                        .is_err()
                {
                    return self.brk_cur;
                }
            }
        }
        self.brk_cur = addr;
        self.brk_cur
    }

    fn exact_stack_bounds(&self, sp: u64, fallback_size: u64) -> (u64, u64) {
        let probe = sp.saturating_sub(16);
        if let Some(r) = self.regions.iter().find(|r| probe >= r.base && probe < r.end()) {
            if r.len <= 32 * 1024 * 1024 {
                return (r.base, r.end());
            }
        }
        (sp.saturating_sub(fallback_size), sp.saturating_add(4096))
    }

    fn find_containing_idx(&self, start: u64, len: u64) -> Option<usize> {
        let end = start.checked_add(len)?;
        self.regions
            .iter()
            .position(|r| start >= r.base && end <= r.end())
    }

    fn map_new_region(
        &mut self,
        env: &HostEnv,
        hint_addr: u64,
        len: u64,
        prot: u32,
        fixed: bool,
        allow_huge: bool,
        is_anon: bool,
    ) -> Result<usize, i64> {
        self.map_new_region_mode(env, hint_addr, len, prot, fixed, allow_huge, is_anon, true)
    }

    fn map_new_region_mode(
        &mut self,
        env: &HostEnv,
        hint_addr: u64,
        len: u64,
        prot: u32,
        fixed: bool,
        allow_huge: bool,
        is_anon: bool,
        zero_fill: bool,
    ) -> Result<usize, i64> {
        self.map_new_region_opts(
            env, hint_addr, len, prot, fixed, allow_huge, is_anon, zero_fill, false,
        )
    }

    fn pop_va_cache(&mut self, aligned_len: u64, allow_huge: bool) -> Option<VmRegion> {
        if allow_huge
            && aligned_len >= HUGEPAGE_BYTES
            && aligned_len <= VA_CACHE_ANON_HUGE_MAX
        {
            if let Some(bucket) = self.va_cache_huge.get_mut(&aligned_len) {
                let reg = bucket.pop();
                if bucket.is_empty() {
                    self.va_cache_huge.remove(&aligned_len);
                }
                if let Some(ref r) = reg {
                    let cbytes: u64 = r.committed.iter().map(|&(s, e)| e - s).sum();
                    self.va_cache_huge_bytes = self.va_cache_huge_bytes.saturating_sub(cbytes);
                }
                return reg;
            }
        } else if aligned_len < HUGEPAGE_BYTES {
            if let Some(bucket) = self.va_cache_small.get_mut(&aligned_len) {
                let reg = bucket.pop();
                if bucket.is_empty() {
                    self.va_cache_small.remove(&aligned_len);
                }
                if let Some(ref r) = reg {
                    self.va_cache_small_bytes = self.va_cache_small_bytes.saturating_sub(r.len);
                }
                return reg;
            }
        }
        None
    }

    fn map_new_region_opts(
        &mut self,
        env: &HostEnv,
        hint_addr: u64,
        len: u64,
        prot: u32,
        fixed: bool,
        allow_huge: bool,
        is_anon: bool,
        zero_fill: bool,
        allow_lazy: bool,
    ) -> Result<usize, i64> {
        let aligned_len = align_up(len.max(PAGE_BYTES), PAGE_BYTES).ok_or(ENOMEM)?;
        if !fixed && is_anon && prot != PROT_NONE {
            if let Some(mut region) = self.pop_va_cache(aligned_len, allow_huge) {
                region.id = NEXT_VM_REGION_ID.fetch_add(1, Ordering::Relaxed);
                region.allow_huge = allow_huge;
                region.source_file = None;
                if zero_fill {
                    for &(cs, ce) in &region.committed {
                        let _ = zero_user_bytes(region.base + cs, (ce - cs) as usize);
                    }
                }
                let gaps = region.uncommitted_gaps(0, region.len);
                if !gaps.is_empty() {
                    if allow_lazy {
                        for (gs, ge) in gaps {
                            region.add_lazy_range(gs, ge);
                        }
                    } else if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, zero_fill) {
                        retire_region(env, region);
                        return Err(e);
                    }
                }
                let idx = self.regions.len();
                self.regions.push(region);
                return Ok(idx);
            }
        }
        let res = if fixed {
            match env.host.reserve_owned_at(hint_addr, aligned_len) {
                Ok(r) => r,
                Err(_) => {
                    let _ = self.drain_va_caches(env);
                    let _ = reclaim_memory_on_pressure(env);
                    env.host
                        .reserve_owned_at(hint_addr, aligned_len)
                        .map_err(|_| ENOMEM)?
                }
            }
        } else {
            let align = if allow_huge && aligned_len >= HUGEPAGE_BYTES {
                HUGEPAGE_BYTES
            } else {
                PAGE_BYTES
            };
            match env.host.reserve_owned(aligned_len, align) {
                Ok(r) => r,
                Err(_) => {
                    let _ = self.drain_va_caches(env);
                    let _ = reclaim_memory_on_pressure(env);
                    env.host
                        .reserve_owned(aligned_len, align)
                        .map_err(|_| ENOMEM)?
                }
            }
        };
        let mut region = VmRegion::new(res, is_anon);
        region.allow_huge = allow_huge;
        if prot != PROT_NONE {
            if allow_lazy {
                region.add_lazy_range(0, aligned_len);
            } else if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, zero_fill) {
                if e == ENOMEM {
                    let freed = self.drain_va_caches(env)
                        .saturating_add(reclaim_memory_on_pressure(env));
                    if freed > 0 {
                        region.ensure_committed_mode(env, 0, aligned_len, allow_huge, zero_fill)?;
                    } else {
                        return Err(e);
                    }
                } else {
                    return Err(e);
                }
            }
        }
        let idx = self.regions.len();
        self.regions.push(region);
        Ok(idx)
    }

    fn drain_va_caches(&mut self, env: &HostEnv) -> u64 {
        let total = self.va_cache_huge_bytes.saturating_add(self.va_cache_small_bytes);
        let mut to_retire: Vec<OwnedReservation> = Vec::new();
        for (_, bucket) in core::mem::take(&mut self.va_cache_huge) {
            for mut region in bucket {
                region.release_lazy_tracking();
                to_retire.push(region.res);
            }
        }
        self.va_cache_huge_bytes = 0;
        for (_, bucket) in core::mem::take(&mut self.va_cache_small) {
            for mut region in bucket {
                region.release_lazy_tracking();
                to_retire.push(region.res);
            }
        }
        self.va_cache_small_bytes = 0;
        if !to_retire.is_empty() {
            if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut to_retire) {
                for r in retired_list {
                    r.release();
                }
            }
        }
        total
    }

    fn protect(&mut self, env: &HostEnv, addr: u64, len: u64, prot: u32) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let start = align_down(addr, PAGE_BYTES);
        let end = align_up(addr.checked_add(len).ok_or(EINVAL)?, PAGE_BYTES).ok_or(EINVAL)?;
        let access = prot_to_access(prot);
        let used_cpus = self.used_cpus.clone();
        let mut covered = start;
        while covered < end {
            if let Some((_, s_end, _)) = self
                .shared_ro_regions
                .iter()
                .find(|(s_start, s_end, _)| covered >= *s_start && covered < *s_end)
            {
                if prot == PROT_READ || prot == PROT_NONE {
                    covered = end.min(*s_end);
                    continue;
                }
                return Err(EACCES);
            }
            let Some(idx) = self.regions.iter().position(|r| covered >= r.base && covered < r.end()) else {
                return Err(ENOMEM);
            };
            let region = &mut self.regions[idx];
            let sub_end = end.min(region.end());
            let off = covered - region.base;
            let bytes = sub_end - covered;
            if prot != PROT_NONE {
                if region.is_anon
                    && access == ReservationAccess::ReadWrite
                    && (prot & PROT_EXEC) == 0
                    && is_supported()
                {
                    // Upgrade already-committed slices to RW and mark uncommitted gaps as lazy
                    // demand-zero ranges (so PROT_NONE -> mprotect(RW) arenas & small extents
                    // never eagerly allocate/zero or issue unnecessary TLB shootdowns).
                    let committed_copy = region.committed.clone();
                    for (cs, ce) in committed_copy {
                        let os = cs.max(off);
                        let oe = ce.min(off + bytes);
                        if os < oe && !is_interval_covered(&region.rw_ranges, os, oe) {
                            env.host
                                .protect_reserved_dynamic(&mut region.res, os, oe - os, ReservationAccess::ReadWrite, &used_cpus)
                                .map_err(|_| ENOMEM)?;
                            merge_interval(&mut region.rw_ranges, os, oe);
                        }
                    }
                    let gaps = region.uncommitted_gaps(off, off + bytes);
                    for (gs, ge) in gaps {
                        region.add_lazy_range(gs, ge);
                    }
                } else {
                    if !region.lazy_file_slices.is_empty() {
                        // Update uncommitted file-backed slices in O(1) without eagerly committing them;
                        // only protect/materialize the already-committed subranges!
                        region.update_lazy_file_access(off, off + bytes, access);
                        let committed_copy = region.committed.clone();
                        for (cs, ce) in committed_copy {
                            let os = cs.max(off);
                            let oe = ce.min(off + bytes);
                            if os < oe {
                                if access == ReservationAccess::ReadWrite && region.has_shared_overlap(os, oe) {
                                    region.materialize_private_rw(env, os, oe, &used_cpus)?;
                                }
                                let sub_already_rw = access == ReservationAccess::ReadWrite
                                    && is_interval_covered(&region.rw_ranges, os, oe);
                                if !sub_already_rw {
                                    env.host
                                        .protect_reserved_dynamic(&mut region.res, os, oe - os, access, &used_cpus)
                                        .map_err(|_| ENOMEM)?;
                                }
                                if access == ReservationAccess::ReadWrite {
                                    merge_interval(&mut region.rw_ranges, os, oe);
                                } else {
                                    subtract_interval(&mut region.rw_ranges, os, oe);
                                }
                            }
                        }
                    } else {
                        if access == ReservationAccess::ReadWrite && region.has_shared_overlap(off, off + bytes) {
                            region.materialize_private_rw(env, off, off + bytes, &used_cpus)?;
                        }
                        let allow_huge = region.allow_huge && bytes >= HUGEPAGE_BYTES;
                        region.ensure_committed(env, off, bytes, allow_huge)?;
                        let already_rw = access == ReservationAccess::ReadWrite
                            && is_interval_covered(&region.rw_ranges, off, off + bytes);
                        if !already_rw {
                            env.host
                                .protect_reserved_dynamic(&mut region.res, off, bytes, access, &used_cpus)
                                .map_err(|_| ENOMEM)?;
                        }
                        if access == ReservationAccess::ReadWrite {
                            merge_interval(&mut region.rw_ranges, off, off + bytes);
                        } else {
                            subtract_interval(&mut region.rw_ranges, off, off + bytes);
                        }
                    }
                }
            } else {
                region.clear_lazy_range(off, off + bytes);
                let committed_copy = region.committed.clone();
                for (cs, ce) in committed_copy {
                    let os = cs.max(off);
                    let oe = ce.min(off + bytes);
                    if os < oe {
                        env.host
                            .protect_reserved_dynamic(&mut region.res, os, oe - os, ReservationAccess::NoAccess, &used_cpus)
                            .map_err(|_| ENOMEM)?;
                        subtract_interval(&mut region.rw_ranges, os, oe);
                    }
                }
            }
            covered = sub_end;
        }
        Ok(())
    }

    /// Execute small MADV_DONTNEED ranges in-place under `vm.read()` on COMMITTED
    /// writable anonymous pages only (skipping uncommitted lazy pages at O(1) cost!).
    /// Returns any large committed overlaps (> 512 KiB) so the caller can decommit
    /// them under `vm.write()` and re-arm lazy demand paging without zeroing megabytes.
    fn madvise_dontneed_read(&self, addr: u64, len: u64) -> Result<Vec<(u64, u64, u64)>, i64> {
        if (addr & (PAGE_BYTES - 1)) != 0 {
            return Err(EINVAL);
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let aligned_len = align_up(len, PAGE_BYTES).ok_or(EINVAL)?;
        let end = addr.checked_add(aligned_len).ok_or(EINVAL)?;
        const INPLACE_ZERO_MAX: u64 = 2 * HUGEPAGE_BYTES;
        let lazy_ok = is_supported();
        let mut large_decommits = Vec::new();
        for region in &self.regions {
            if !region.is_anon
                || region.end() <= addr
                || region.base >= end
                || region.committed.is_empty()
            {
                continue;
            }
            let sub_start = addr.max(region.base) - region.base;
            let sub_end = end.min(region.end()) - region.base;
            for &(rs, re) in &region.rw_ranges {
                let ws = rs.max(sub_start);
                let we = re.min(sub_end);
                if ws >= we {
                    continue;
                }
                for &(cs, ce) in &region.committed {
                    if ce <= ws {
                        continue;
                    }
                    if cs >= we {
                        break;
                    }
                    let os = ws.max(cs);
                    let oe = we.min(ce);
                    if os < oe {
                        let bytes = oe - os;
                        if !lazy_ok || bytes <= INPLACE_ZERO_MAX {
                            let _ = zero_user_bytes(region.base + os, bytes as usize);
                        } else {
                            large_decommits.push((region.id, os, oe));
                        }
                    }
                }
            }
        }
        Ok(large_decommits)
    }

    fn madvise_dontneed_decommit(
        &mut self,
        env: &HostEnv,
        decommits: &[(u64, u64, u64)],
    ) {
        let used_cpus = self.used_cpus.clone();
        for &(region_id, start, end) in decommits {
            let Some(region) = self.regions.iter_mut().find(|r| r.id == region_id) else {
                continue;
            };
            if !region.is_anon {
                continue;
            }
            let rw_copy = region.rw_ranges.clone();
            for (rs, re) in rw_copy {
                let os = rs.max(start);
                let oe = re.min(end);
                if os < oe {
                    if region.decommit_range_dynamic(env, os, oe, &used_cpus).is_ok() {
                        region.add_lazy_range(os, oe);
                    } else {
                        let _ = zero_user_bytes(region.base + os, (oe - os) as usize);
                    }
                }
            }
        }
    }

    fn collect_shared_flushes(&self, start: u64, end: u64) -> Vec<(u64, u64, u64, SharedBacking)> {
        let mut out = Vec::new();
        for region in &self.regions {
            let Some(ref backing) = region.shared_backing else {
                continue;
            };
            let map_end = region.base.saturating_add(backing.mapped_len()).min(region.end());
            let req_lo = start.max(region.base);
            let req_hi = end.min(map_end);
            if req_lo >= req_hi {
                continue;
            }
            for &(cs, ce) in &region.committed {
                let lo = req_lo.max(region.base.saturating_add(cs));
                let hi = req_hi.min(region.base.saturating_add(ce));
                if lo < hi {
                    out.push((lo, hi, region.base, backing.clone()));
                }
            }
        }
        out
    }

    fn unmap(&mut self, env: &HostEnv, addr: u64, len: u64) -> Result<(), i64> {
        let detached = self.unmap_detach(env, addr, len)?;
        retire_regions_deferred(env, detached);
        Ok(())
    }

    fn unmap_detach(&mut self, env: &HostEnv, addr: u64, len: u64) -> Result<Vec<VmRegion>, i64> {
        if len == 0 || (addr & (PAGE_BYTES - 1)) != 0 {
            return Err(EINVAL);
        }
        let aligned_len = align_up(len, PAGE_BYTES).ok_or(EINVAL)?;
        let end = addr.checked_add(aligned_len).ok_or(EINVAL)?;
        let mut to_retire: Vec<VmRegion> = Vec::new();
        // Detach any overlapping cross-process shared RO file mappings first:
        // dropping the Arc requires zero PTE writes and zero TLB shootdowns.
        let mut s_idx = 0usize;
        while s_idx < self.shared_ro_regions.len() {
            let (s_start, s_end, _) = self.shared_ro_regions[s_idx];
            if s_end <= addr || s_start >= end {
                s_idx += 1;
                continue;
            }
            if s_start >= addr && s_end <= end {
                self.shared_ro_regions.remove(s_idx);
            } else if addr <= s_start {
                self.shared_ro_regions[s_idx].0 = end;
                s_idx += 1;
            } else if end >= s_end {
                self.shared_ro_regions[s_idx].1 = addr;
                s_idx += 1;
            } else {
                let mapping = self.shared_ro_regions[s_idx].2.clone();
                self.shared_ro_regions[s_idx].1 = addr;
                self.shared_ro_regions.insert(s_idx + 1, (end, s_end, mapping));
                s_idx += 2;
            }
        }
        let mut i = 0usize;
        while i < self.regions.len() {
            let r_base = self.regions[i].base;
            let r_end = self.regions[i].end();
            if r_end <= addr || r_base >= end {
                i += 1;
                continue;
            }
            if r_base >= addr && r_end <= end && Some(i) != self.brk_region_idx {
                let mut region = self.regions.remove(i);
                if let Some(bidx) = self.brk_region_idx {
                    if bidx > i {
                        self.brk_region_idx = Some(bidx - 1);
                    }
                }
                let clean_rw_anon = region.is_anon
                    && region.shared_backing.is_none()
                    && region.shared_slices.is_empty()
                    && !region.committed.is_empty()
                    && region.committed == region.rw_ranges;
                let committed_bytes: u64 = region.committed.iter().map(|&(s, e)| e - s).sum();
                let fully_rw_anon = clean_rw_anon
                    && !region.has_lazy_tracking
                    && region.committed.len() == 1
                    && region.committed[0] == (0, region.len);
                if clean_rw_anon
                    && region.allow_huge
                    && region.len >= HUGEPAGE_BYTES
                    && region.len <= VA_CACHE_ANON_HUGE_MAX
                    && (region.base % HUGEPAGE_BYTES) == 0
                    && va_cache_has_headroom(env, committed_bytes)
                {
                    region.release_lazy_tracking();
                    self.va_cache_huge_bytes += committed_bytes;
                    self.va_cache_huge.entry(region.len).or_default().push(region);
                } else if fully_rw_anon
                    && region.len < HUGEPAGE_BYTES
                    && va_cache_has_headroom(env, region.len)
                {
                    self.va_cache_small_bytes += region.len;
                    self.va_cache_small.entry(region.len).or_default().push(region);
                } else {
                    to_retire.push(region);
                }
                continue;
            }
            let sub_start = addr.max(r_base) - r_base;
            let sub_end = end.min(r_end) - r_base;
            self.regions[i].clear_lazy_range(sub_start, sub_end);
            let committed_copy = self.regions[i].committed.clone();
            for (cs, ce) in committed_copy {
                let os = cs.max(sub_start);
                let oe = ce.min(sub_end);
                if os < oe {
                    if let Ok(retired) = env.host.decommit_owned(&mut self.regions[i].res, os, oe - os) {
                        retired.release();
                        self.regions[i].remove_committed(os, oe);
                        self.regions[i].remove_shared_slices_range(os, oe);
                    }
                }
            }
            i += 1;
        }
        Ok(to_retire)
    }

    fn retire_all(&mut self, env: &HostEnv) {
        self.note_current_cpu();
        self.brk_region_idx = None;
        self.shared_ro_regions.clear();
        let stack_cpus = self.used_cpus.load(Ordering::Acquire);
        let mut to_retire: Vec<OwnedReservation> = Vec::with_capacity(self.regions.len());
        for mut region in self.regions.drain(..) {
            let recyclable_stack = region.is_exec_stack
                && region.len == LINUX_USER_STACK_BYTES
                && region.committed.len() == 1
                && region.committed[0]
                    == (LINUX_USER_STACK_BYTES - INITIAL_STACK_COMMIT, LINUX_USER_STACK_BYTES)
                && region.rw_ranges == region.committed
                && region.shared_slices.is_empty()
                && region.shared_backing.is_none();
            if recyclable_stack && stack_cpus != 0 && (stack_cpus & (stack_cpus - 1)) == 0 {
                let cpu_idx = stack_cpus.trailing_zeros() as usize;
                if let Some(slot) = EXEC_STACK_POOLS.get(cpu_idx) {
                    let mut pool = slot.0.lock();
                    if pool.len() < EXEC_STACK_POOL_PER_CPU_CAP {
                        region.release_lazy_tracking();
                        pool.push(region);
                        continue;
                    }
                }
            }
            region.release_lazy_tracking();
            to_retire.push(region.res);
        }
        for (_, bucket) in core::mem::take(&mut self.va_cache_huge) {
            for mut region in bucket {
                region.release_lazy_tracking();
                to_retire.push(region.res);
            }
        }
        self.va_cache_huge_bytes = 0;
        for (_, bucket) in core::mem::take(&mut self.va_cache_small) {
            for mut region in bucket {
                region.release_lazy_tracking();
                to_retire.push(region.res);
            }
        }
        self.va_cache_small_bytes = 0;
        if !to_retire.is_empty() {
            if let Ok(retired_list) = env.host.retire_reserved_batch_deferred(&mut to_retire) {
                for r in retired_list {
                    r.release();
                }
            }
        }
    }

    fn ensure_lazy_committed(&mut self, env: &HostEnv, addr: u64, len: u64) -> Result<(), i64> {
        if len == 0 {
            return Ok(());
        }
        let start = align_down(addr, PAGE_BYTES);
        let end = align_up(addr.checked_add(len).ok_or(EFAULT)?, PAGE_BYTES).ok_or(EFAULT)?;
        for region in &mut self.regions {
            if !region.has_lazy_tracking || region.end() <= start || region.base >= end {
                continue;
            }
            let sub_start = start.max(region.base) - region.base;
            let sub_end = end.min(region.end()) - region.base;
            if !region.lazy_file_slices.is_empty() {
                let slices_copy = region.lazy_file_slices.clone();
                let local_mask = crate::arch::runtime::current_cpu_index()
                    .map(|c| 1u64 << c)
                    .unwrap_or(u64::MAX);
                for sl in slices_copy {
                    let os = sl.start.max(sub_start);
                    let oe = sl.end.min(sub_end);
                    if os >= oe {
                        continue;
                    }
                    let gaps = region.uncommitted_gaps(os, oe);
                    for (gs, ge) in gaps {
                        let gfoff = sl.file_off + (gs - sl.start);
                        let file_aligned_end = align_up(sl.backing.file_len, PAGE_BYTES).unwrap_or(sl.backing.file_len);
                        if matches!(sl.access, ReservationAccess::ReadOnly | ReservationAccess::ReadExecute)
                            && gfoff < file_aligned_end
                        {
                            let shared_len = (ge - gs).min(file_aligned_end - gfoff);
                            if shared_len > 0 {
                                region.commit_shared_range(env, gs, shared_len, &sl.backing, gfoff, sl.access)?;
                            }
                            if shared_len < ge - gs {
                                let t_start = gs + shared_len;
                                let t_len = (ge - gs) - shared_len;
                                region.ensure_committed_mode(env, t_start, t_len, false, true)?;
                                env.host
                                    .protect_reserved_masked(&mut region.res, t_start, t_len, sl.access, local_mask)
                                    .map_err(|_| ENOMEM)?;
                                subtract_interval(&mut region.rw_ranges, t_start, t_start + t_len);
                            }
                        } else {
                            region.ensure_committed_mode(env, gs, ge - gs, false, false)?;
                            let dst = user_slice_mut(region.base + gs, (ge - gs) as usize)?;
                            sl.backing.copy_range(gfoff, dst);
                            if sl.access != ReservationAccess::ReadWrite {
                                env.host
                                    .protect_reserved_masked(&mut region.res, gs, ge - gs, sl.access, local_mask)
                                    .map_err(|_| ENOMEM)?;
                                subtract_interval(&mut region.rw_ranges, gs, ge);
                            }
                        }
                    }
                }
            }
            let lazy_copy = region.lazy_ranges.clone();
            for (ls, le) in lazy_copy {
                let os = ls.max(sub_start);
                let oe = le.min(sub_end);
                if os < oe {
                    // Expand to 2 MiB boundaries when aligned and fully inside the lazy interval
                    // so kernel syscalls preserve 2 MiB huge-page layout too.
                    let commit_lo = {
                        let h = align_down(os, HUGEPAGE_BYTES);
                        if h >= ls && (region.base + h) % HUGEPAGE_BYTES == 0 && (h + HUGEPAGE_BYTES) <= le {
                            h
                        } else {
                            os
                        }
                    };
                    let commit_hi = {
                        let h = align_up(oe, HUGEPAGE_BYTES).unwrap_or(oe);
                        if h <= le && (region.base + commit_lo) % HUGEPAGE_BYTES == 0 {
                            h
                        } else {
                            oe
                        }
                    };
                    let bytes = commit_hi - commit_lo;
                    let allow_huge = bytes >= HUGEPAGE_BYTES;
                    region.ensure_committed(env, commit_lo, bytes, allow_huge)?;
                }
            }
        }
        Ok(())
    }

    fn collect_committed_subranges(&self, addr: u64, len: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let Some(end) = addr.checked_add(len) else {
            return out;
        };
        for region in &self.regions {
            if region.end() <= addr || region.base >= end {
                continue;
            }
            for &(cs, ce) in &region.committed {
                let lo = addr.max(region.base.saturating_add(cs));
                let hi = end.min(region.base.saturating_add(ce));
                if lo < hi {
                    out.push((lo, hi));
                }
            }
        }
        out
    }
}

#[inline]
fn prefault_lazy_slice(buf: &[u8]) {
    if buf.is_empty() || LINUX_LAZY_REGIONS_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let addr = buf.as_ptr() as u64;
    let Some(end) = addr.checked_add(buf.len() as u64) else {
        return;
    };
    if end <= LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire)
        || addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire)
    {
        return;
    }
    let mut off = 0usize;
    while off < buf.len() {
        core::hint::black_box(buf[off]);
        off = off.saturating_add(PAGE_BYTES as usize);
    }
    core::hint::black_box(buf[buf.len() - 1]);
}

fn ensure_lazy_committed(proc_ref: &LinuxProcess, addr: u64, len: u64) -> Result<(), i64> {
    if len == 0 || LINUX_LAZY_REGIONS_COUNT.load(Ordering::Acquire) == 0 {
        return Ok(());
    }
    let Some(end) = addr.checked_add(len) else {
        return Err(EFAULT);
    };
    if end <= LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire)
        || addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire)
    {
        return Ok(());
    }
    let Ok(env) = host_env() else {
        return Err(ENOMEM);
    };
    let vm_arc = proc_ref.current_vm();
    let mut vm = vm_arc.write();
    vm.ensure_lazy_committed(env, addr, len)
}

fn find_pid_for_pf(fs_base: u64, old_rsp: u64) -> Option<i32> {
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let slots = &THREAD_SLOTS[..hwm];
    let kstack_span = LINUX_KERNEL_THREAD_STACK_BYTES as u64;
    for slot in slots {
        if slot.active.load(Ordering::Acquire) {
            let ersp = slot.enter_rsp.load(Ordering::Acquire);
            if ersp > kstack_span
                && old_rsp >= ersp.saturating_sub(kstack_span)
                && old_rsp <= ersp.saturating_add(8192)
            {
                return Some(slot.pid.load(Ordering::Acquire));
            }
        }
    }
    if fs_base != 0 {
        let mut first_pid = None;
        for slot in slots {
            if slot.active.load(Ordering::Acquire)
                && !slot.paused.load(Ordering::Acquire)
                && slot.fs_base.load(Ordering::Acquire) == fs_base
            {
                let pid = slot.pid.load(Ordering::Acquire);
                let lo = slot.user_stack_lo.load(Ordering::Acquire);
                let hi = slot.user_stack_hi.load(Ordering::Acquire);
                if lo != 0 && old_rsp >= lo && old_rsp <= hi {
                    return Some(pid);
                }
                if first_pid.is_none() {
                    first_pid = Some(pid);
                }
            }
        }
        if first_pid.is_some() {
            return first_pid;
        }
    }
    for slot in slots {
        if slot.active.load(Ordering::Acquire) && !slot.paused.load(Ordering::Acquire) {
            let lo = slot.user_stack_lo.load(Ordering::Acquire);
            let hi = slot.user_stack_hi.load(Ordering::Acquire);
            if lo != 0 && old_rsp >= lo && old_rsp <= hi {
                return Some(slot.pid.load(Ordering::Acquire));
            }
        }
    }
    None
}

enum LazyFaultPlan {
    AlreadyCommitted,
    Decline,
    Huge {
        chunk_off: u64,
        page_off: u64,
        gap_lo: u64,
        gap_hi: u64,
    },
    Base {
        page_off: u64,
        gap_lo: u64,
        gap_hi: u64,
        small_chunk: bool,
    },
    SharedFile {
        va_off: u64,
        len: u64,
        backing: Arc<SharedFileBacking>,
        file_off: u64,
        access: ReservationAccess,
    },
    PrivateFile {
        va_off: u64,
        len: u64,
        backing: Arc<SharedFileBacking>,
        file_off: u64,
        access: ReservationAccess,
    },
}

fn try_read_vm_bounded<'a>(vm_arc: &'a spin::RwLock<VmSpace>) -> Option<spin::RwLockReadGuard<'a, VmSpace>> {
    if let Some(g) = vm_arc.try_read() {
        return Some(g);
    }
    for _ in 0..8192 {
        for _ in 0..4 {
            core::hint::spin_loop();
        }
        if let Some(g) = vm_arc.try_read() {
            return Some(g);
        }
    }
    None
}

fn try_write_vm_bounded<'a>(vm_arc: &'a spin::RwLock<VmSpace>) -> Option<spin::RwLockWriteGuard<'a, VmSpace>> {
    if let Some(g) = vm_arc.try_write() {
        return Some(g);
    }
    for _ in 0..8192 {
        for _ in 0..4 {
            core::hint::spin_loop();
        }
        if let Some(g) = vm_arc.try_write() {
            return Some(g);
        }
    }
    None
}

fn allocate_lazy_backing(
    env: &HostEnv,
    plan: LazyFaultPlan,
) -> Option<(u64, crate::frame_owner::Pages<'static>, bool)> {
    let (page_off, gs, ge, max_chunk_bytes) = match plan {
        LazyFaultPlan::Huge { chunk_off, page_off, gap_lo, gap_hi } => {
            if let Ok(backing) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                return Some((chunk_off, backing, true));
            }
            (page_off, gap_lo, gap_hi, 64 * PAGE_BYTES)
        }
        LazyFaultPlan::Base { page_off, gap_lo, gap_hi, small_chunk } => (
            page_off,
            gap_lo,
            gap_hi,
            if small_chunk { 64 * PAGE_BYTES } else { 256 * PAGE_BYTES },
        ),
        LazyFaultPlan::AlreadyCommitted
        | LazyFaultPlan::Decline
        | LazyFaultPlan::SharedFile { .. }
        | LazyFaultPlan::PrivateFile { .. } => return None,
    };
    let chunk_lo = align_down(page_off, max_chunk_bytes).max(gs);
    let chunk_hi = chunk_lo.saturating_add(max_chunk_bytes).min(ge);
    let mut pages = ((chunk_hi - chunk_lo) / PAGE_BYTES).max(1);
    let mut base_off = chunk_lo;
    loop {
        if let Ok(backing) = env.frames.allocate(pages, 1) {
            return Some((base_off, backing, false));
        }
        if pages <= 1 {
            return None;
        }
        pages = (pages / 2).max(1);
        let span = pages * PAGE_BYTES;
        if page_off >= base_off + span {
            base_off = align_down(page_off, span).max(gs);
            if base_off + span > ge {
                base_off = page_off;
                pages = 1;
            }
        }
    }
}

fn resolve_vm_lazy_fault(env: &HostEnv, vm_arc: &Arc<spin::RwLock<VmSpace>>, fault_addr: u64) -> u64 {
    let pf_t0 = env.host.now_ns();
    let res = resolve_vm_lazy_fault_inner(env, vm_arc, fault_addr);
    prof_add(PROF_PF_NS, env.host.now_ns().saturating_sub(pf_t0));
    res
}

fn resolve_vm_lazy_fault_inner(env: &HostEnv, vm_arc: &Arc<spin::RwLock<VmSpace>>, fault_addr: u64) -> u64 {
    let (region_id, plan) = {
        let Some(vm) = try_read_vm_bounded(vm_arc) else {
            LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
            return 1;
        };
        let Some(region) = vm
            .regions
            .iter()
            .find(|r| fault_addr >= r.base && fault_addr < r.end())
        else {
            return 0;
        };
        (region.id, region.plan_lazy_fault(fault_addr - region.base))
    };
    match plan {
        LazyFaultPlan::AlreadyCommitted => return 1,
        LazyFaultPlan::Decline => return 0,
        LazyFaultPlan::SharedFile { va_off, len, backing, file_off, access } => {
            let sf_t0 = env.host.now_ns();
            let Some(mut vm) = try_write_vm_bounded(vm_arc) else {
                LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
                prof_add(PROF_PF_SF_NS, env.host.now_ns().saturating_sub(sf_t0));
                return 1;
            };
            let Some(region) = vm
                .regions
                .iter_mut()
                .find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end())
            else {
                prof_add(PROF_PF_SF_NS, env.host.now_ns().saturating_sub(sf_t0));
                return 0;
            };
            let page_off = align_down(fault_addr - region.base, PAGE_BYTES);
            if is_interval_covered(&region.committed, page_off, page_off + PAGE_BYTES) {
                prof_add(PROF_PF_SF_NS, env.host.now_ns().saturating_sub(sf_t0));
                return 1;
            }
            if region.uncommitted_gaps(va_off, va_off + len).as_slice() != [(va_off, va_off + len)] {
                // Concurrent sibling fault changed geometry; retry cleanly.
                prof_add(PROF_PF_SF_NS, env.host.now_ns().saturating_sub(sf_t0));
                return 1;
            }
            let res = if region.commit_shared_range(env, va_off, len, &backing, file_off, access).is_ok() {
                if len >= HUGEPAGE_BYTES {
                    LINUX_PF_HUGE_COMMITS.fetch_add(1, Ordering::Relaxed);
                } else {
                    LINUX_PF_BASE_COMMITS.fetch_add(1, Ordering::Relaxed);
                }
                1
            } else {
                0
            };
            prof_add(PROF_PF_SF_NS, env.host.now_ns().saturating_sub(sf_t0));
            return res;
        }
        LazyFaultPlan::PrivateFile { va_off, len, backing, file_off, access } => {
            let priv_t0 = env.host.now_ns();
            // Allocate + populate private 4 KiB..16 KiB cluster OUTSIDE vm_arc lock for full SMP scaling.
            // Use allocate_for_dma since backing.copy_range overwrites all in-file bytes and zeroes any past-EOF tail.
            let page_count = (len / PAGE_BYTES).max(1);
            let (commit_off, commit_len, mut pages) = match env.frames.allocate_for_dma(page_count, 1) {
                Ok(p) => (va_off, len, p),
                Err(_) if page_count > 1 => {
                    let Ok(p) = env.frames.allocate_for_dma(1, 1) else {
                        prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                        return 0;
                    };
                    let single_off = align_down(fault_addr, PAGE_BYTES);
                    // Recompute relative offset under vm lock below via fault_page fallback:
                    let _ = single_off;
                    (u64::MAX, PAGE_BYTES, p)
                }
                Err(_) => {
                    prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                    return 0;
                }
            };
            if commit_off != u64::MAX {
                backing.copy_range(file_off, pages.as_bytes_mut());
            }
            let Some(mut vm) = try_write_vm_bounded(vm_arc) else {
                LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
                prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                return 1;
            };
            let Some(region) = vm
                .regions
                .iter_mut()
                .find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end())
            else {
                prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                return 0;
            };
            let fault_page = align_down(fault_addr - region.base, PAGE_BYTES);
            if is_interval_covered(&region.committed, fault_page, fault_page + PAGE_BYTES) {
                prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                return 1;
            }
            let (actual_off, actual_len) = if commit_off == u64::MAX {
                let foff = file_off + (fault_page - va_off);
                backing.copy_range(foff, pages.as_bytes_mut());
                (fault_page, PAGE_BYTES)
            } else {
                if region.uncommitted_gaps(va_off, va_off + len).as_slice() != [(va_off, va_off + len)] {
                    prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                    return 1;
                }
                (commit_off, commit_len)
            };
            if env.host.commit_owned(&mut region.res, actual_off, pages).is_err() {
                prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
                return 0;
            }
            region.record_committed(actual_off, actual_off + actual_len);
            if access != ReservationAccess::ReadWrite {
                let local_mask = crate::arch::runtime::current_cpu_index()
                    .map(|c| 1u64 << c)
                    .unwrap_or(u64::MAX);
                let _ = env.host.protect_reserved_masked(&mut region.res, actual_off, actual_len, access, local_mask);
                subtract_interval(&mut region.rw_ranges, actual_off, actual_off + actual_len);
            }
            LINUX_PF_BASE_COMMITS.fetch_add(1, Ordering::Relaxed);
            prof_add(PROF_PF_PRIV_NS, env.host.now_ns().saturating_sub(priv_t0));
            return 1;
        }
        _ => {}
    }
    // Allocate and zero physical pages OUTSIDE vm_arc lock (like Linux do_anonymous_page)
    // so multi-threaded faults scale in parallel across all cores without serializing on VM lock.
    let alloc_t0 = env.host.now_ns();
    let Some((chunk_off, backing, huge)) = allocate_lazy_backing(env, plan) else {
        prof_add(PROF_PF_ALLOC_NS, env.host.now_ns().saturating_sub(alloc_t0));
        return 0;
    };
    prof_add(PROF_PF_ALLOC_NS, env.host.now_ns().saturating_sub(alloc_t0));
    let lock_t0 = env.host.now_ns();
    let Some(mut vm) = try_write_vm_bounded(vm_arc) else {
        prof_add(PROF_PF_LOCK_NS, env.host.now_ns().saturating_sub(lock_t0));
        if huge {
            crate::frame_owner::Frames::recycle_zeroed_2m(backing);
        }
        LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
        return 1;
    };
    prof_add(PROF_PF_LOCK_NS, env.host.now_ns().saturating_sub(lock_t0));
    let Some(region) = vm
        .regions
        .iter_mut()
        .find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end())
    else {
        if huge {
            crate::frame_owner::Frames::recycle_zeroed_2m(backing);
        }
        return 0;
    };
    if region.install_lazy_backing(env, fault_addr - region.base, chunk_off, backing, huge) {
        1
    } else {
        0
    }
}

/// Demand-zero `#PF` handler invoked from `aluminos_x86_linux_pf_entry` on IST5 with IF=0.
/// Returns `1` to resume/retry the faulting instruction, or `0` to decline into fatal `#PF`.
extern "C" fn linux_pf_handler(
    fault_addr: u64,
    error_code: u64,
    _rip: u64,
    old_rsp: u64,
    rflags: u64,
    fs_base: u64,
) -> u64 {
    // Only handle not-present faults (bit 0 == 0) in canonical low-half userland,
    // and only when the interrupted context had IF=1 (never inside MappingGuard /
    // LocalMask / irq-masked allocator critical sections).
    if (error_code & 1) != 0
        || (rflags & 0x200) == 0
        || fault_addr < PAGE_BYTES
        || fault_addr >= 0x0000_8000_0000_0000
    {
        return 0;
    }
    if LINUX_LAZY_REGIONS_COUNT.load(Ordering::Acquire) == 0 {
        return 0;
    }
    if fault_addr < LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire)
        || fault_addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire)
    {
        return 0;
    }
    let Some(env) = HOST_ENV.get() else {
        return 0;
    };
    // Lock-free per-CPU fast path: resolve faulting thread's VM directly from its
    // ThreadSlot without contending on the global PROCESSES spinlock.
    if let Some(sidx) = try_cached_slot(fs_base, old_rsp) {
        if let Some(guard) = THREAD_SLOT_PROCS[sidx].0.try_read() {
            if let Some(ref proc_arc) = *guard {
                let Some(vm_guard) = proc_arc.vm.try_lock() else {
                    LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
                    return 1;
                };
                let vm_arc = vm_guard.clone();
                drop(vm_guard);
                drop(guard);
                return resolve_vm_lazy_fault(env, &vm_arc, fault_addr);
            }
        }
    }
    let Some(procs) = PROCESSES.try_lock() else {
        LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
        return 1;
    };
    // Try the faulting thread's own process first; release PROCESSES before locking VM.
    if let Some(pid) = find_pid_for_pf(fs_base, old_rsp) {
        if let Some(proc_arc) = procs.get(&pid) {
            let Some(vm_guard) = proc_arc.vm.try_lock() else {
                LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
                return 1;
            };
            let vm_arc = vm_guard.clone();
            drop(vm_guard);
            drop(procs);
            return resolve_vm_lazy_fault(env, &vm_arc, fault_addr);
        }
    }
    let mut found_vm: Option<Arc<spin::RwLock<VmSpace>>> = None;
    let mut any_contended = false;
    for proc_arc in procs.values() {
        let Some(vm_guard) = proc_arc.vm.try_lock() else {
            any_contended = true;
            continue;
        };
        let Some(vm) = vm_guard.try_read() else {
            any_contended = true;
            continue;
        };
        if vm.regions.iter().any(|r| fault_addr >= r.base && fault_addr < r.end()) {
            found_vm = Some(vm_guard.clone());
            break;
        }
    }
    drop(procs);
    if let Some(vm_arc) = found_vm {
        return resolve_vm_lazy_fault(env, &vm_arc, fault_addr);
    }
    if any_contended {
        LINUX_PF_RETRIES.fetch_add(1, Ordering::Relaxed);
        return 1;
    }
    0
}

// --- Pipes, SocketPair, MemFd, EventFd, TimerFd, Epoll, Open File Descriptions ---

struct WaitSignal {
    token: WaitToken,
    signaled: AtomicBool,
}

impl WaitSignal {
    fn new() -> Option<Arc<Self>> {
        WaitToken::new().ok().map(|token| {
            Arc::new(Self {
                token,
                signaled: AtomicBool::new(false),
            })
        })
    }

    #[inline]
    fn reset(&self) {
        self.signaled.store(false, Ordering::SeqCst);
    }

    #[inline]
    fn is_signaled(&self) -> bool {
        self.signaled.load(Ordering::SeqCst)
    }
}

struct PipeState {
    buf: VecDeque<u8>,
    readers: usize,
    writers: usize,
    waiters: Vec<Arc<WaitSignal>>,
}

fn wake_wait_tokens(tokens: Vec<Arc<WaitToken>>) {
    if tokens.is_empty() {
        return;
    }
    if let Ok(home) = crate::browser_smp::homes().current() {
        for tok in tokens {
            let _ = home.wake(&tok, true);
        }
    }
}

fn wake_wait_signals(signals: Vec<Arc<WaitSignal>>) {
    if signals.is_empty() {
        return;
    }
    let home = crate::browser_smp::homes().current().ok();
    for sig in signals {
        sig.signaled.store(true, Ordering::SeqCst);
        if let Some(ref h) = home {
            let _ = h.wake(&sig.token, true);
        }
    }
}

struct LinuxPipe {
    state: spin::Mutex<PipeState>,
    seq: AtomicU64,
}

impl LinuxPipe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: spin::Mutex::new(PipeState {
                buf: VecDeque::new(),
                readers: 1,
                writers: 1,
                waiters: Vec::new(),
            }),
            seq: AtomicU64::new(0),
        })
    }

    /// Bump the lock-free sequence counter and drain waiters while holding
    /// `state`. Caller MUST drop the `PipeState` lock BEFORE calling
    /// `wake_wait_signals()` so `pipe.state` and `WaitDomain`'s internal lock
    /// never invert lock order across CPUs.
    fn take_waiters_and_bump(&self, st: &mut PipeState) -> Vec<Arc<WaitSignal>> {
        self.seq.fetch_add(1, Ordering::SeqCst);
        st.waiters.drain(..).collect()
    }
}

struct EventFdState {
    counter: u64,
    semaphore: bool,
    waiters: Vec<Arc<WaitSignal>>,
}

struct LinuxEventFd {
    state: spin::Mutex<EventFdState>,
    seq: AtomicU64,
}

struct TimerFdState {
    next_deadline_ns: u64, // 0 = disarmed
    interval_ns: u64,
}

struct LinuxTimerFd {
    state: spin::Mutex<TimerFdState>,
}

struct LinuxMemFd {
    data: spin::Mutex<Vec<u8>>,
    offset: AtomicU64,
}

struct LinuxEpoll {
    entries: spin::Mutex<BTreeMap<i32, (u32, u64)>>,
}

// --- Native TCP + Virtual DNS-over-UDP-53 Sockets (backed by aluminos_network::Network) ---

#[derive(Clone, Copy, PartialEq, Eq)]
enum NetTcpPhase {
    Unbound,
    Connecting,
    Connected,
    Closed,
    Failed(i64),
}

const LINUX_NET_BUF_CAP: usize = 1024 * 1024;

struct LinuxNetTcpState {
    phase: NetTcpPhase,
    conn: Option<NetConnection>,
    pending_connect: Option<NetEndpoint>,
    pending_close: bool,
    peer_ip: [u8; 4],
    peer_port: u16,
    local_ip: [u8; 4],
    local_port: u16,
    tx_queue: VecDeque<u8>,
    tx_writable: bool,
    rx_queue: VecDeque<u8>,
    peer_eof: bool,
    so_error: i32,
    waiters: Vec<Arc<WaitSignal>>,
}

struct LinuxNetTcp {
    id: u64,
    state: spin::Mutex<LinuxNetTcpState>,
}

struct LinuxDnsReq {
    host: String,
    raw_query: Vec<u8>,
    q_end: usize,
    qtype: u16,
    query: Option<NetDnsQuery>,
    done: bool,
    cancelled: bool,
}

struct LinuxNetUdpDnsState {
    peer_ip: [u8; 4],
    peer_port: u16,
    local_port: u16,
    responses: VecDeque<(Vec<u8>, [u8; 4], u16)>,
    pending_ids: Vec<u64>,
}

struct LinuxNetUdpDns {
    state: spin::Mutex<LinuxNetUdpDnsState>,
}

enum LinuxNetRetire {
    Release(NetConnection),
    CancelDns(NetDnsQuery),
}

static NEXT_NET_ID: AtomicU64 = AtomicU64::new(1);
static LINUX_LOCAL_IPV4: AtomicU32 = AtomicU32::new(0);
static LINUX_NET_TCP: spin::Mutex<BTreeMap<u64, Arc<LinuxNetTcp>>> = spin::Mutex::new(BTreeMap::new());
static LINUX_NET_DNS: spin::Mutex<BTreeMap<u64, (LinuxDnsReq, Arc<LinuxNetUdpDns>)>> =
    spin::Mutex::new(BTreeMap::new());
static LINUX_NET_RETIRED: spin::Mutex<Vec<LinuxNetRetire>> = spin::Mutex::new(Vec::new());
static LINUX_NET_DEFERRED_WAKES: spin::Mutex<Vec<Arc<WaitSignal>>> = spin::Mutex::new(Vec::new());

pub(crate) fn flush_network_wakes() {
    let wakes = {
        let mut q = LINUX_NET_DEFERRED_WAKES.lock();
        if q.is_empty() {
            return;
        }
        core::mem::take(&mut *q)
    };
    wake_wait_signals(wakes);
}

fn wake_linux_net_worker() {
    if let Some(ch) = crate::browser_http::global() {
        ch.irq_wake();
    }
}

pub(crate) fn has_pending_network_work() -> bool {
    !LINUX_NET_RETIRED.lock().is_empty()
        || !LINUX_NET_DNS.lock().is_empty()
        || !LINUX_NET_TCP.lock().is_empty()
}

pub(crate) fn drive_network(net: &mut AluminosNetwork, now_ms: u64) -> Option<u64> {
    if let Some(cfg) = net.ipv4_configuration() {
        LINUX_LOCAL_IPV4.store(u32::from_be_bytes(cfg.address), Ordering::Release);
    }
    let local_ip = LINUX_LOCAL_IPV4.load(Ordering::Acquire).to_be_bytes();
    let mut any_active = false;

    let retired = {
        let mut q = LINUX_NET_RETIRED.lock();
        core::mem::take(&mut *q)
    };
    for cmd in retired {
        match cmd {
            LinuxNetRetire::Release(c) => {
                let _ = net.release(c);
            }
            LinuxNetRetire::CancelDns(q) => {
                let _ = net.cancel_resolve(q);
            }
        }
    }

    // Drive pending DNS queries for Linux UDP-53 resolver sockets.
    {
        let mut dns_map = LINUX_NET_DNS.lock();
        let mut finished = Vec::new();
        for (&id, (req, sock)) in dns_map.iter_mut() {
            if req.cancelled {
                if let Some(q) = req.query.take() {
                    let _ = net.cancel_resolve(q);
                }
                finished.push(id);
                continue;
            }
            if req.done {
                finished.push(id);
                continue;
            }
            if req.query.is_none() {
                let server = net
                    .dns_server()
                    .or_else(|| net.ipv4_configuration().and_then(|c| c.gateway))
                    .unwrap_or([8, 8, 8, 8]);
                match net.start_resolve_ipv4(server, &req.host, now_ms) {
                    Ok(q) => {
                        req.query = Some(q);
                        any_active = true;
                    }
                    Err(NetError::WouldBlock) => {
                        any_active = true;
                    }
                    Err(_) => {
                        let pkt = build_dns_response(&req.raw_query, req.q_end, req.qtype, &[], true);
                        let mut st = sock.state.lock();
                        let (pip, pport) = (st.peer_ip, st.peer_port);
                        st.responses.push_back((pkt, pip, pport));
                        req.done = true;
                        finished.push(id);
                    }
                }
            }
            if let Some(q) = req.query {
                match net.resolve_destination(q, now_ms) {
                    Ok(Some(ans)) => {
                        req.query = None;
                        let pkt = build_dns_response(
                            &req.raw_query,
                            req.q_end,
                            req.qtype,
                            &ans.addresses,
                            ans.addresses.is_empty(),
                        );
                        let mut st = sock.state.lock();
                        let (pip, pport) = (st.peer_ip, st.peer_port);
                        st.responses.push_back((pkt, pip, pport));
                        req.done = true;
                        finished.push(id);
                    }
                    Ok(None) => {
                        any_active = true;
                    }
                    Err(_) => {
                        req.query = None;
                        let pkt = build_dns_response(&req.raw_query, req.q_end, req.qtype, &[], true);
                        let mut st = sock.state.lock();
                        let (pip, pport) = (st.peer_ip, st.peer_port);
                        st.responses.push_back((pkt, pip, pport));
                        req.done = true;
                        finished.push(id);
                    }
                }
            }
        }
        for id in finished {
            dns_map.remove(&id);
        }
    }

    // Drive native Linux TCP sockets.
    let mut moved_data = false;
    let sockets: Vec<Arc<LinuxNetTcp>> = LINUX_NET_TCP.lock().values().cloned().collect();
    for sock in sockets {
        let woken = {
            let mut st = sock.state.lock();
            let mut notify = false;
            if st.conn.is_none() {
                if let Some(ep) = st.pending_connect {
                    match net.connect(ep, now_ms) {
                        Ok(c) => {
                            st.conn = Some(c);
                            st.pending_connect = None;
                            any_active = true;
                            moved_data = true;
                        }
                        Err(NetError::WouldBlock) => {
                            any_active = true;
                        }
                        Err(_) => {
                            st.pending_connect = None;
                            st.phase = NetTcpPhase::Failed(ECONNREFUSED);
                            st.so_error = (-ECONNREFUSED) as i32;
                            st.tx_writable = false;
                            notify = true;
                        }
                    }
                }
            }
            if let Some(c) = st.conn {
                match net.state(c) {
                    Ok(NetTcpState::Connecting) => {
                        any_active = true;
                    }
                    Ok(NetTcpState::Connected) => {
                        if st.phase == NetTcpPhase::Connecting {
                            st.phase = NetTcpPhase::Connected;
                            st.so_error = 0;
                            if st.local_ip == [0; 4] && local_ip != [0; 4] {
                                st.local_ip = local_ip;
                            }
                            notify = true;
                        }
                        while !st.tx_queue.is_empty() {
                            let (head, _) = st.tx_queue.as_slices();
                            let take = head.len().min(65536);
                            match net.write_some(c, &head[..take]) {
                                Ok(0) => break,
                                Ok(n) => {
                                    st.tx_queue.drain(..n);
                                    moved_data = true;
                                    notify = true;
                                }
                                Err(NetError::WouldBlock) => break,
                                Err(_) => {
                                    st.phase = NetTcpPhase::Failed(ECONNRESET);
                                    st.so_error = (-ECONNRESET) as i32;
                                    st.tx_writable = false;
                                    notify = true;
                                    break;
                                }
                            }
                        }
                        if st.pending_close && st.tx_queue.is_empty() {
                            let _ = net.close(c);
                            st.pending_close = false;
                        }
                        let writable_now = net.write_ready(c, 1).unwrap_or(false);
                        if writable_now && !st.tx_writable {
                            notify = true;
                        }
                        st.tx_writable = writable_now;
                        let avail = LINUX_NET_BUF_CAP.saturating_sub(st.rx_queue.len());
                        if avail > 0 && !st.peer_eof {
                            let rxq = &mut st.rx_queue;
                            match net.receive_with(c, avail, |bytes| {
                                rxq.extend(bytes);
                                bytes.len()
                            }) {
                                Ok(NetReceiveStatus::Bytes(n)) if n > 0 => {
                                    moved_data = true;
                                    notify = true;
                                }
                                Ok(NetReceiveStatus::End) => {
                                    st.peer_eof = true;
                                    notify = true;
                                }
                                Ok(NetReceiveStatus::Bytes(_) | NetReceiveStatus::Pending) => {}
                                Err(_) => {
                                    st.peer_eof = true;
                                    notify = true;
                                }
                            }
                        }
                        any_active = true;
                    }
                    Ok(NetTcpState::Closing) => {
                        let avail = LINUX_NET_BUF_CAP.saturating_sub(st.rx_queue.len());
                        if avail > 0 && !st.peer_eof {
                            let rxq = &mut st.rx_queue;
                            match net.receive_with(c, avail, |bytes| {
                                rxq.extend(bytes);
                                bytes.len()
                            }) {
                                Ok(NetReceiveStatus::Bytes(n)) if n > 0 => {
                                    moved_data = true;
                                    notify = true;
                                }
                                Ok(NetReceiveStatus::End) | Err(_) => {
                                    st.peer_eof = true;
                                    notify = true;
                                }
                                _ => {}
                            }
                        }
                        any_active = true;
                    }
                    Ok(NetTcpState::Closed | NetTcpState::Failed) | Err(_) => {
                        if st.phase == NetTcpPhase::Connecting {
                            st.phase = NetTcpPhase::Failed(ECONNREFUSED);
                            st.so_error = (-ECONNREFUSED) as i32;
                            notify = true;
                        } else if !st.peer_eof || st.tx_writable {
                            st.peer_eof = true;
                            st.tx_writable = false;
                            notify = true;
                        }
                    }
                }
            }
            if notify && !st.waiters.is_empty() {
                core::mem::take(&mut st.waiters)
            } else {
                Vec::new()
            }
        };
        if !woken.is_empty() {
            for sig in &woken {
                sig.signaled.store(true, Ordering::SeqCst);
            }
            LINUX_NET_DEFERRED_WAKES.lock().extend(woken);
        }
    }

    if moved_data {
        Some(now_ms)
    } else if any_active {
        Some(now_ms.saturating_add(5))
    } else {
        None
    }
}

struct DirEntrySnap {
    ino: u64,
    d_type: u8,
    name: Vec<u8>,
}

struct SharedOwnedFile(OwnedFile);
// SAFETY: `OwnedFile` routes ext4 channel I/O and Drop retirement through synchronized channel/IRQ primitives.
unsafe impl Send for SharedOwnedFile {}
unsafe impl Sync for SharedOwnedFile {}

enum RegularDirSnap {
    Cached(Arc<[crate::vfs_cache::CachedDirEntry]>),
    Fallback(Vec<DirEntrySnap>),
}

const INLINE_PATH_CAP: usize = 160;

enum InlinePath {
    Inline { buf: [u8; INLINE_PATH_CAP], len: u8 },
    Heap(String),
}

impl InlinePath {
    #[inline]
    fn from_str(s: &str) -> Self {
        let b = s.as_bytes();
        if b.len() <= INLINE_PATH_CAP {
            let mut buf = [0u8; INLINE_PATH_CAP];
            buf[..b.len()].copy_from_slice(b);
            Self::Inline { buf, len: b.len() as u8 }
        } else {
            Self::Heap(String::from(s))
        }
    }

    #[inline]
    fn from_string(s: String) -> Self {
        if s.len() <= INLINE_PATH_CAP {
            Self::from_str(&s)
        } else {
            Self::Heap(s)
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Inline { buf, len } => {
                core::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or("")
            }
            Self::Heap(s) => s.as_str(),
        }
    }

    #[inline]
    fn to_string_owned(&self) -> String {
        String::from(self.as_str())
    }
}

struct OpenRegular {
    file: SharedOwnedFile,
    path: InlinePath,
    is_dir: bool,
    read_only: bool,
    shared_file: spin::Mutex<Option<Option<Arc<SharedFileBacking>>>>,
    offset: AtomicU64,
    dir_snap: spin::Mutex<Option<RegularDirSnap>>,
    dir_idx: AtomicUsize,
}

struct OpenTmpfs {
    node: Arc<crate::linux_tmpfs::TmpfsNode>,
    path: InlinePath,
    offset: AtomicU64,
    dir_snap: spin::Mutex<Option<Vec<DirEntrySnap>>>,
    dir_idx: AtomicUsize,
}

enum DescKind {
    StdinNull,
    Console { is_stderr: bool },
    Regular(OpenRegular),
    Tmpfs(OpenTmpfs),
    Virtual {
        kind: VirtualPath,
        data: Vec<u8>,
        offset: AtomicU64,
    },
    PipeRead(Arc<LinuxPipe>),
    PipeWrite(Arc<LinuxPipe>),
    SocketPair {
        rx: Arc<LinuxPipe>,
        tx: Arc<LinuxPipe>,
    },
    NetTcp(Arc<LinuxNetTcp>),
    NetUdpDns(Arc<LinuxNetUdpDns>),
    MemFd(Arc<LinuxMemFd>),
    EventFd(Arc<LinuxEventFd>),
    TimerFd(Arc<LinuxTimerFd>),
    SignalFd,
    Epoll(Arc<LinuxEpoll>),
}

struct OpenDesc {
    kind: DescKind,
    status_flags: AtomicU32,
}

impl OpenDesc {
    #[inline]
    fn as_regular(&self) -> Option<&OpenRegular> {
        match &self.kind {
            DescKind::Regular(r) => Some(r),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct DescSlot {
    open: Arc<OpenDesc>,
    cloexec: bool,
}

struct ConsoleBuffer {
    buf: Vec<u8>,
    lines_logged: usize,
    suppressed: usize,
    total_bytes: usize,
    tail: alloc::collections::VecDeque<String>,
}

impl ConsoleBuffer {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            lines_logged: 0,
            suppressed: 0,
            total_bytes: 0,
            tail: alloc::collections::VecDeque::new(),
        }
    }

    fn push(&mut self, tag: &str, data: &[u8]) {
        self.total_bytes += data.len();
        self.buf.extend_from_slice(data);
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let trimmed = line.strip_suffix(b"\n").unwrap_or(&line);
            let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
            self.emit_line(tag, trimmed);
        }
        if self.buf.len() >= 1024 {
            let chunk: Vec<u8> = self.buf.drain(..).collect();
            self.emit_line(tag, &chunk);
        }
    }

    fn flush(&mut self, tag: &str) {
        if !self.buf.is_empty() {
            let chunk: Vec<u8> = self.buf.drain(..).collect();
            self.emit_line(tag, &chunk);
        }
        if self.suppressed > 0 {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: {tag} ... ({} lines suppressed, {} total bytes)",
                self.suppressed, self.total_bytes
            ));
            for line in self.tail.drain(..) {
                crate::application_runtime::log_line(format_args!("AluminOS: {tag}-tail {line}"));
            }
            self.suppressed = 0;
        }
    }

    fn emit_line(&mut self, tag: &str, bytes: &[u8]) {
        if self.lines_logged < MAX_CONSOLE_LINES {
            self.lines_logged += 1;
            let text = String::from_utf8_lossy(bytes);
            crate::application_runtime::log_line(format_args!("AluminOS: {tag} {text}"));
        } else {
            self.suppressed += 1;
            if self.tail.len() >= 32 {
                self.tail.pop_front();
            }
            self.tail.push_back(String::from_utf8_lossy(bytes).into_owned());
        }
    }
}

const DESC_FAST_CAP: usize = 256;
const DESC_BITMAP_WORDS: usize = DESC_FAST_CAP / 64;

const DESC_LO_CAP: usize = 32;
const DESC_HI_CAP: usize = DESC_FAST_CAP - DESC_LO_CAP;

#[repr(align(64))]
struct AlignedDescSlot(spin::RwLock<Option<DescSlot>>);

/// Lock-free-claim, direct-indexed per-process descriptor table.
/// Fast slots `0..32` (`2 KiB`) are allocated upfront and `32..256` (`14 KiB`)
/// are materialized lazily via `spin::Once` only when a process opens `fd >= 32`,
/// avoiding 16 KiB zeroing on short `posix_spawn`/`vfork` children while keeping
/// cache-line isolation across all 256 fast slots.
struct DescTable {
    bitmap: [AtomicU64; DESC_BITMAP_WORDS],
    slots_lo: Box<[AlignedDescSlot]>,
    slots_hi: spin::Once<Box<[AlignedDescSlot]>>,
    overflow: spin::RwLock<BTreeMap<i32, DescSlot>>,
}

impl DescTable {
    fn new_empty() -> Self {
        let mut lo = Vec::with_capacity(DESC_LO_CAP);
        for _ in 0..DESC_LO_CAP {
            lo.push(AlignedDescSlot(spin::RwLock::new(None)));
        }
        Self {
            bitmap: [const { AtomicU64::new(0) }; DESC_BITMAP_WORDS],
            slots_lo: lo.into_boxed_slice(),
            slots_hi: spin::Once::new(),
            overflow: spin::RwLock::new(BTreeMap::new()),
        }
    }

    #[inline]
    fn slot_mut_or_init(&self, idx: usize) -> &AlignedDescSlot {
        if idx < DESC_LO_CAP {
            &self.slots_lo[idx]
        } else {
            let hi = self.slots_hi.call_once(|| {
                let mut v = Vec::with_capacity(DESC_HI_CAP);
                for _ in 0..DESC_HI_CAP {
                    v.push(AlignedDescSlot(spin::RwLock::new(None)));
                }
                v.into_boxed_slice()
            });
            &hi[idx - DESC_LO_CAP]
        }
    }

    #[inline]
    fn slot_if_present(&self, idx: usize) -> Option<&AlignedDescSlot> {
        if idx < DESC_LO_CAP {
            Some(&self.slots_lo[idx])
        } else {
            self.slots_hi.get().map(|hi| &hi[idx - DESC_LO_CAP])
        }
    }

    fn from_map(map: BTreeMap<i32, DescSlot>) -> Self {
        let table = Self::new_empty();
        for (num, slot) in map {
            table.insert_exact(num, slot);
        }
        table
    }

    fn clone_for_fork(&self) -> Self {
        let child = Self::new_empty();
        for w in 0..DESC_BITMAP_WORDS {
            let mut bits = self.bitmap[w].load(Ordering::Acquire);
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let idx = w * 64 + b;
                if let Some(slot_ref) = self.slot_if_present(idx) {
                    if let Some(ref s) = *slot_ref.0.read() {
                        child.insert_exact(idx as i32, s.clone());
                    }
                }
            }
        }
        let ov = self.overflow.read();
        if !ov.is_empty() {
            let mut cov = child.overflow.write();
            for (&k, v) in ov.iter() {
                cov.insert(k, v.clone());
            }
        }
        child
    }

    fn alloc(&self, min_num: i32, open: Arc<OpenDesc>, cloexec: bool) -> i32 {
        let start = min_num.max(0) as usize;
        if start < DESC_FAST_CAP {
            let start_w = start / 64;
            for w in start_w..DESC_BITMAP_WORDS {
                let low_mask = if w == start_w {
                    let b = start % 64;
                    if b == 0 { 0u64 } else { (1u64 << b) - 1 }
                } else {
                    0u64
                };
                loop {
                    let cur = self.bitmap[w].load(Ordering::Acquire);
                    let masked = cur | low_mask;
                    if masked == u64::MAX {
                        break;
                    }
                    let bit = (!masked).trailing_zeros() as usize;
                    let next = cur | (1u64 << bit);
                    if self.bitmap[w]
                        .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let num = (w * 64 + bit) as i32;
                        *self.slot_mut_or_init(num as usize).0.write() =
                            Some(DescSlot { open, cloexec });
                        return num;
                    }
                }
            }
        }
        let mut ov = self.overflow.write();
        let mut num = min_num.max(DESC_FAST_CAP as i32);
        while ov.contains_key(&num) {
            num += 1;
        }
        ov.insert(num, DescSlot { open, cloexec });
        num
    }

    #[inline]
    fn get(&self, num: i32) -> Result<DescSlot, i64> {
        if num >= 0 && (num as usize) < DESC_FAST_CAP {
            return self
                .slot_if_present(num as usize)
                .and_then(|s| s.0.read().clone())
                .ok_or(EBADF);
        }
        self.overflow.read().get(&num).cloned().ok_or(EBADF)
    }

    fn insert_exact(&self, num: i32, slot: DescSlot) -> Option<DescSlot> {
        if num >= 0 && (num as usize) < DESC_FAST_CAP {
            let idx = num as usize;
            let mut guard = self.slot_mut_or_init(idx).0.write();
            self.bitmap[idx / 64].fetch_or(1u64 << (idx % 64), Ordering::AcqRel);
            return guard.replace(slot);
        }
        self.overflow.write().insert(num, slot)
    }

    fn remove(&self, num: i32) -> Option<DescSlot> {
        if num >= 0 && (num as usize) < DESC_FAST_CAP {
            let idx = num as usize;
            let slot_ref = self.slot_if_present(idx)?;
            let mut guard = slot_ref.0.write();
            let prev = guard.take();
            if prev.is_some() {
                self.bitmap[idx / 64].fetch_and(!(1u64 << (idx % 64)), Ordering::Release);
            }
            return prev;
        }
        self.overflow.write().remove(&num)
    }

    fn set_cloexec(&self, num: i32, cloexec: bool) -> Result<(), i64> {
        if num >= 0 && (num as usize) < DESC_FAST_CAP {
            let Some(slot_ref) = self.slot_if_present(num as usize) else {
                return Err(EBADF);
            };
            let mut guard = slot_ref.0.write();
            if let Some(ref mut s) = *guard {
                s.cloexec = cloexec;
                return Ok(());
            }
            return Err(EBADF);
        }
        let mut ov = self.overflow.write();
        if let Some(s) = ov.get_mut(&num) {
            s.cloexec = cloexec;
            Ok(())
        } else {
            Err(EBADF)
        }
    }

    fn snapshot_all_open(&self) -> Vec<Arc<OpenDesc>> {
        let mut out = Vec::new();
        for w in 0..DESC_BITMAP_WORDS {
            let mut bits = self.bitmap[w].load(Ordering::Acquire);
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if let Some(slot_ref) = self.slot_if_present(w * 64 + b) {
                    if let Some(ref s) = *slot_ref.0.read() {
                        out.push(s.open.clone());
                    }
                }
            }
        }
        for s in self.overflow.read().values() {
            out.push(s.open.clone());
        }
        out
    }

    fn drain_all(&self) -> Vec<DescSlot> {
        let mut out = Vec::new();
        for w in 0..DESC_BITMAP_WORDS {
            let mut bits = self.bitmap[w].load(Ordering::Acquire);
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let idx = w * 64 + b;
                if let Some(slot_ref) = self.slot_if_present(idx) {
                    let mut guard = slot_ref.0.write();
                    if let Some(s) = guard.take() {
                        self.bitmap[w].fetch_and(!(1u64 << b), Ordering::Release);
                        out.push(s);
                    }
                }
            }
        }
        let mut ov = self.overflow.write();
        out.extend(ov.values().cloned());
        ov.clear();
        out
    }

    fn cloexec_nums(&self) -> Vec<i32> {
        let mut out = Vec::new();
        for w in 0..DESC_BITMAP_WORDS {
            let mut bits = self.bitmap[w].load(Ordering::Acquire);
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let idx = w * 64 + b;
                if let Some(slot_ref) = self.slot_if_present(idx) {
                    if let Some(ref s) = *slot_ref.0.read() {
                        if s.cloexec {
                            out.push(idx as i32);
                        }
                    }
                }
            }
        }
        for (&k, v) in self.overflow.read().iter() {
            if v.cloexec {
                out.push(k);
            }
        }
        out
    }

    fn nums_in_range(&self, first: u32, last: u32) -> Vec<i32> {
        let mut out = Vec::new();
        for w in 0..DESC_BITMAP_WORDS {
            let mut bits = self.bitmap[w].load(Ordering::Acquire);
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let num = (w * 64 + b) as u32;
                if num >= first && num <= last {
                    out.push(num as i32);
                }
            }
        }
        for &k in self.overflow.read().keys() {
            if k >= 0 && (k as u32) >= first && (k as u32) <= last {
                out.push(k);
            }
        }
        out
    }
}

const STABLE_INO_CPUS: usize = 64;
const STABLE_INO_SLOTS: usize = 16;
const STABLE_INO_MAX_PATH: usize = 224;

#[inline]
fn stable_ino_hash(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Clone, Copy)]
struct StableInoSlot {
    pid: i32,
    len: u16,
    seq: u64,
    hash: u64,
    ino: u64,
    path: [u8; STABLE_INO_MAX_PATH],
}

impl StableInoSlot {
    const fn empty() -> Self {
        Self {
            pid: 0,
            len: 0,
            seq: 0,
            hash: 0,
            ino: 0,
            path: [0u8; STABLE_INO_MAX_PATH],
        }
    }
}

struct PerCpuStableInoTable {
    slots: [StableInoSlot; STABLE_INO_SLOTS],
}

impl PerCpuStableInoTable {
    const fn new() -> Self {
        Self {
            slots: [const { StableInoSlot::empty() }; STABLE_INO_SLOTS],
        }
    }

    #[inline]
    fn slot_idx(hash: u64) -> usize {
        ((hash ^ (hash >> 16)) as usize) & (STABLE_INO_SLOTS - 1)
    }

    #[inline]
    fn lookup(&self, pid: i32, seq: u64, hash: u64, path: &[u8]) -> Option<u64> {
        let s = &self.slots[Self::slot_idx(hash)];
        if s.seq == seq
            && s.pid == pid
            && s.hash == hash
            && s.len as usize == path.len()
            && &s.path[..path.len()] == path
        {
            Some(s.ino)
        } else {
            None
        }
    }

    #[inline]
    fn insert(&mut self, pid: i32, seq: u64, hash: u64, path: &[u8], ino: u64) {
        if path.len() > STABLE_INO_MAX_PATH {
            return;
        }
        let s = &mut self.slots[Self::slot_idx(hash)];
        s.pid = pid;
        s.len = path.len() as u16;
        s.seq = seq;
        s.hash = hash;
        s.ino = ino;
        s.path[..path.len()].copy_from_slice(path);
    }
}

#[repr(align(64))]
struct AlignedStableInoCache(spin::Mutex<PerCpuStableInoTable>);

impl AlignedStableInoCache {
    const fn new() -> Self {
        Self(spin::Mutex::new(PerCpuStableInoTable::new()))
    }
}

static STABLE_INO_CACHE: [AlignedStableInoCache; STABLE_INO_CPUS] =
    [const { AlignedStableInoCache::new() }; STABLE_INO_CPUS];

struct LinuxProcess {
    pid: i32,
    ppid: i32,
    exe_path: spin::Mutex<String>,
    cmdline: spin::Mutex<Vec<String>>,
    cwd: spin::RwLock<String>,
    /// Shared handle to the active VmSpace (shared with parent during vfork until execve).
    vm: spin::Mutex<Arc<spin::RwLock<VmSpace>>>,
    descs: DescTable,
    stdout_buf: Arc<spin::Mutex<ConsoleBuffer>>,
    stderr_buf: Arc<spin::Mutex<ConsoleBuffer>>,
    sig_actions: spin::Mutex<BTreeMap<u32, LinuxSigAction>>,
    sig_interrupt_mask: AtomicU64,
    sig_mask: AtomicU64,
    umask_val: AtomicU32,
    exiting: AtomicBool,
    exited: AtomicBool,
    exit_code: AtomicI32,
    live_workers: AtomicUsize,
    unimpl_logged: spin::Mutex<Vec<u64>>,
    syscall_count: AtomicU64,
    vfork_done: AtomicBool,
    vfork_in_progress: AtomicBool,
    vfork_waiter: spin::Mutex<Option<Arc<WaitToken>>>,
    child_exit_waiters: spin::Mutex<Vec<Arc<WaitToken>>>,
    child_exit_seq: AtomicU64,
    /// Bitmask of CPUs that have executed code inside this process's VM, enabling
    /// scoped TLB shootdowns on `mprotect`/`munmap`/`retire_all` instead of all-CPU NMIs.
    used_cpus: AtomicU64,
    /// Stable virtual-inode aliases for newly created ext4 files before materialization.
    stable_inos: spin::RwLock<BTreeMap<String, u64>>,
    stable_inos_seq: AtomicU64,
    has_stable_inos: AtomicBool,
    /// Runtime address(es) of glibc `__environ` in this process's loaded libc, saved and
    /// restored across `fork()` (without `CLONE_VM`) so a child overwriting `*environ = envp`
    /// before `execvp()` never leaves the parent's `__environ` pointing at freed heap memory.
    environ_addrs: spin::Mutex<Vec<u64>>,
    /// Parent's saved `(environ_addr, value)` snapshot for a vfork/fork child so
    /// `sys_execve` can restore parent's `*__environ` immediately after copying
    /// `argv`/`envp` (before the slow ELF load in `prepare_fresh_vm_for_exec`).
    vfork_saved_environs: spin::Mutex<Vec<(u64, u64)>>,
    /// `(fork_va, _Fork_va)` in loaded `libc.so.6` so flat-space `fork()` routes to
    /// async-signal-safe `_Fork()` without running glibc's destructive child arena/rtld reset.
    libc_fork_redirect: spin::Mutex<Option<(u64, u64)>>,
}

impl LinuxProcess {
    fn new(
        pid: i32,
        ppid: i32,
        exe_path: String,
        cmdline: Vec<String>,
        cwd: String,
        vm: Arc<spin::RwLock<VmSpace>>,
        descs: DescTable,
        stdout_buf: Arc<spin::Mutex<ConsoleBuffer>>,
        stderr_buf: Arc<spin::Mutex<ConsoleBuffer>>,
    ) -> Self {
        Self {
            pid,
            ppid,
            exe_path: spin::Mutex::new(exe_path),
            cmdline: spin::Mutex::new(cmdline),
            cwd: spin::RwLock::new(cwd),
            vm: spin::Mutex::new(vm),
            descs,
            stdout_buf,
            stderr_buf,
            sig_actions: spin::Mutex::new(BTreeMap::new()),
            sig_interrupt_mask: AtomicU64::new(0),
            sig_mask: AtomicU64::new(0),
            umask_val: AtomicU32::new(0o022),
            exiting: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
            live_workers: AtomicUsize::new(0),
            unimpl_logged: spin::Mutex::new(Vec::new()),
            syscall_count: AtomicU64::new(0),
            vfork_done: AtomicBool::new(false),
            vfork_in_progress: AtomicBool::new(false),
            vfork_waiter: spin::Mutex::new(None),
            child_exit_waiters: spin::Mutex::new(Vec::new()),
            child_exit_seq: AtomicU64::new(0),
            used_cpus: AtomicU64::new(
                crate::arch::runtime::current_cpu_index()
                    .map(|c| 1u64 << c)
                    .unwrap_or(u64::MAX),
            ),
            stable_inos: spin::RwLock::new(BTreeMap::new()),
            stable_inos_seq: AtomicU64::new(1),
            has_stable_inos: AtomicBool::new(false),
            environ_addrs: spin::Mutex::new(Vec::new()),
            vfork_saved_environs: spin::Mutex::new(Vec::new()),
            libc_fork_redirect: spin::Mutex::new(None),
        }
    }

    #[inline]
    fn note_current_cpu(&self) {
        if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
            let bit = 1u64 << cpu;
            if (self.used_cpus.load(Ordering::Relaxed) & bit) == 0 {
                self.used_cpus.fetch_or(bit, Ordering::AcqRel);
            }
        }
    }

    fn stabilize_stat_ino(&self, path: &str, st: &mut LinuxStat) {
        if st.st_ino < 0x8000_0000 && !self.has_stable_inos.load(Ordering::Acquire) {
            return;
        }
        let seq = self.stable_inos_seq.load(Ordering::Acquire);
        let bytes = path.as_bytes();
        let hash = stable_ino_hash(bytes);
        if bytes.len() <= STABLE_INO_MAX_PATH {
            if let Some(cpu) = crate::arch::runtime::current_cpu_index().filter(|&c| c < STABLE_INO_CPUS) {
                let _mask = crate::arch::runtime::LocalMask::new();
                let cache = STABLE_INO_CACHE[cpu].0.lock();
                if let Some(hit) = cache.lookup(self.pid, seq, hash, bytes) {
                    if st.st_ino >= 0x8000_0000 {
                        if hit == st.st_ino {
                            return;
                        }
                    } else {
                        if hit != 0 {
                            st.st_ino = hit;
                        }
                        return;
                    }
                }
            }
        }
        if st.st_ino >= 0x8000_0000 {
            let need_insert = {
                let map = self.stable_inos.read();
                map.get(path).copied() != Some(st.st_ino)
            };
            let new_seq = if need_insert {
                let mut map = self.stable_inos.write();
                map.insert(String::from(path), st.st_ino);
                self.has_stable_inos.store(true, Ordering::Release);
                self.stable_inos_seq.fetch_add(1, Ordering::AcqRel) + 1
            } else {
                self.stable_inos_seq.load(Ordering::Acquire)
            };
            if bytes.len() <= STABLE_INO_MAX_PATH {
                if let Some(cpu) = crate::arch::runtime::current_cpu_index().filter(|&c| c < STABLE_INO_CPUS) {
                    let _mask = crate::arch::runtime::LocalMask::new();
                    STABLE_INO_CACHE[cpu].0.lock().insert(self.pid, new_seq, hash, bytes, st.st_ino);
                }
            }
        } else {
            let mapped = {
                let map = self.stable_inos.read();
                map.get(path).copied().unwrap_or(0)
            };
            let cur_seq = self.stable_inos_seq.load(Ordering::Acquire);
            if mapped != 0 {
                st.st_ino = mapped;
            }
            if cur_seq == seq && bytes.len() <= STABLE_INO_MAX_PATH {
                if let Some(cpu) = crate::arch::runtime::current_cpu_index().filter(|&c| c < STABLE_INO_CPUS) {
                    let _mask = crate::arch::runtime::LocalMask::new();
                    STABLE_INO_CACHE[cpu].0.lock().insert(self.pid, cur_seq, hash, bytes, mapped);
                }
            }
        }
    }

    fn forget_stable_ino(&self, path: &str) {
        if !self.has_stable_inos.load(Ordering::Acquire) {
            return;
        }
        let mut map = self.stable_inos.write();
        if map.remove(path).is_some() {
            self.stable_inos_seq.fetch_add(1, Ordering::AcqRel);
        }
        if map.is_empty() {
            self.has_stable_inos.store(false, Ordering::Release);
        }
    }

    fn default_descs() -> BTreeMap<i32, DescSlot> {
        let mut descs = BTreeMap::new();
        descs.insert(
            0,
            DescSlot {
                open: Arc::new(OpenDesc {
                    kind: DescKind::StdinNull,
                    status_flags: AtomicU32::new(O_RDONLY),
                }),
                cloexec: false,
            },
        );
        descs.insert(
            1,
            DescSlot {
                open: Arc::new(OpenDesc {
                    kind: DescKind::Console { is_stderr: false },
                    status_flags: AtomicU32::new(O_WRONLY),
                }),
                cloexec: false,
            },
        );
        descs.insert(
            2,
            DescSlot {
                open: Arc::new(OpenDesc {
                    kind: DescKind::Console { is_stderr: true },
                    status_flags: AtomicU32::new(O_WRONLY),
                }),
                cloexec: false,
            },
        );
        descs
    }

    fn current_vm(&self) -> Arc<spin::RwLock<VmSpace>> {
        self.vm.lock().clone()
    }

    fn signal_vfork_done(&self) {
        self.vfork_done.store(true, Ordering::Release);
        if let Some(tok) = self.vfork_waiter.lock().take() {
            if let Ok(home) = crate::browser_smp::homes().current() {
                let _ = home.wake(&tok, true);
            }
        }
    }

    fn wake_child_waiters(&self) {
        let tokens: Vec<Arc<WaitToken>> = {
            let mut waiters = self.child_exit_waiters.lock();
            self.child_exit_seq.fetch_add(1, Ordering::SeqCst);
            waiters.drain(..).collect()
        };
        wake_wait_tokens(tokens);
    }

    fn alloc_desc(&self, min_num: i32, open: Arc<OpenDesc>, cloexec: bool) -> i32 {
        self.descs.alloc(min_num, open, cloexec)
    }

    fn get_desc(&self, num: i32) -> Result<DescSlot, i64> {
        self.descs.get(num)
    }

    fn close_desc(&self, num: i32) -> Result<(), i64> {
        let slot = self.descs.remove(num).ok_or(EBADF)?;
        drop_desc_cleanup(slot.open);
        Ok(())
    }

    fn wake_all_desc_waiters(&self) {
        let all: Vec<Arc<OpenDesc>> = self.descs.snapshot_all_open();
        for open in all {
            match &open.kind {
                DescKind::PipeRead(pipe) | DescKind::PipeWrite(pipe) => {
                    let toks = {
                        let mut st = pipe.state.lock();
                        pipe.take_waiters_and_bump(&mut st)
                    };
                    wake_wait_signals(toks);
                }
                DescKind::SocketPair { rx, tx } => {
                    let rx_toks = {
                        let mut st = rx.state.lock();
                        rx.take_waiters_and_bump(&mut st)
                    };
                    wake_wait_signals(rx_toks);
                    let tx_toks = {
                        let mut st = tx.state.lock();
                        tx.take_waiters_and_bump(&mut st)
                    };
                    wake_wait_signals(tx_toks);
                }
                DescKind::EventFd(ev) => {
                    let tokens: Vec<Arc<WaitSignal>> = {
                        let mut st = ev.state.lock();
                        ev.seq.fetch_add(1, Ordering::SeqCst);
                        st.waiters.drain(..).collect()
                    };
                    wake_wait_signals(tokens);
                }
                _ => {}
            }
        }
    }

    fn close_all_descs(&self) {
        let all = self.descs.drain_all();
        for s in all {
            drop_desc_cleanup(s.open);
        }
    }

    fn close_cloexec_descs(&self) {
        let to_close = self.descs.cloexec_nums();
        for k in to_close {
            let _ = self.close_desc(k);
        }
    }

    fn resolve_path_buf(&self, dir_num: i32, raw_buf: UserPathBuf) -> Result<UserPathBuf, i64> {
        if let UserPathBuf::Stack { buf, len } = raw_buf {
            let raw = core::str::from_utf8(&buf[..len]).map_err(|_| EINVAL)?;
            if is_clean_abs_posix_path(raw) && !raw.starts_with("/tmp") {
                return Ok(UserPathBuf::Stack { buf, len });
            }
            if raw == "/tmp" || raw.starts_with("/tmp/") {
                // Fast stack-only rewrite of `/tmp...` -> `/native/linux/tmp...` when clean!
                if is_clean_abs_posix_path(raw) && len + 13 <= 512 {
                    let mut out = [0u8; 512];
                    out[..13].copy_from_slice(b"/native/linux");
                    out[13..13 + len].copy_from_slice(&buf[..len]);
                    return Ok(UserPathBuf::Stack { buf: out, len: 13 + len });
                }
            } else if is_clean_rel_posix_path(raw) {
                // Zero-allocation stack join for clean relative paths (e.g. `git status`
                // `lstat("kernel/src/...")`, `git log` `.git/objects/...`, `rg` `openat(dirfd, ...)`),
                // avoiding 6 global kernel `HEAP` locks and `cwd` write-lock contention!
                let join_stack = |base: &str| -> Option<UserPathBuf> {
                    if !is_clean_abs_posix_path(base) {
                        return None;
                    }
                    let base_b = base.as_bytes();
                    let need_slash = base_b.len() > 1;
                    let prefix_tmp = base == "/tmp" || base.starts_with("/tmp/");
                    let extra = if prefix_tmp { 13 } else { 0 };
                    let total = extra + base_b.len() + usize::from(need_slash) + len;
                    if total > 512 {
                        return None;
                    }
                    let mut out = [0u8; 512];
                    let mut pos = 0usize;
                    if prefix_tmp {
                        out[..13].copy_from_slice(b"/native/linux");
                        pos = 13;
                    }
                    out[pos..pos + base_b.len()].copy_from_slice(base_b);
                    pos += base_b.len();
                    if need_slash {
                        out[pos] = b'/';
                        pos += 1;
                    }
                    out[pos..pos + len].copy_from_slice(&buf[..len]);
                    pos += len;
                    Some(UserPathBuf::Stack { buf: out, len: pos })
                };
                if dir_num == AT_FDCWD {
                    let cwd = self.cwd.read();
                    if let Some(joined) = join_stack(cwd.as_str()) {
                        return Ok(joined);
                    }
                } else if let Ok(slot) = self.get_desc(dir_num) {
                    let base_opt: Option<&str> = match &slot.open.kind {
                        DescKind::Regular(reg) => Some(reg.path.as_str()),
                        DescKind::Tmpfs(tmp) => Some(tmp.path.as_str()),
                        _ => None,
                    };
                    if let Some(base) = base_opt {
                        if let Some(joined) = join_stack(base) {
                            return Ok(joined);
                        }
                    }
                }
            }
            return Ok(UserPathBuf::Heap(self.resolve_path(dir_num, raw)?));
        }
        let raw = raw_buf.as_str();
        Ok(UserPathBuf::Heap(self.resolve_path(dir_num, raw)?))
    }

    fn resolve_path(&self, dir_num: i32, raw_path: &str) -> Result<String, i64> {
        let norm = if raw_path.starts_with('/') {
            normalize_posix_path("/", raw_path)
        } else {
            let base = if dir_num == AT_FDCWD {
                self.cwd.read().clone()
            } else {
                let slot = self.get_desc(dir_num)?;
                match &slot.open.kind {
                    DescKind::Regular(reg) => reg.path.to_string_owned(),
                    DescKind::Tmpfs(tmp) => tmp.path.to_string_owned(),
                    DescKind::Virtual { kind: VirtualPath::SysCpuDir, .. } => {
                        String::from("/sys/devices/system/cpu")
                    }
                    DescKind::Virtual { kind: VirtualPath::SysCpuItemDir(c), .. } => {
                        format!("/sys/devices/system/cpu/cpu{c}")
                    }
                    DescKind::Virtual { kind: VirtualPath::SysCpuTopologyDir(c), .. } => {
                        format!("/sys/devices/system/cpu/cpu{c}/topology")
                    }
                    _ => return Err(ENOTDIR),
                }
            };
            normalize_posix_path(&base, raw_path)
        };
        Ok(redirect_tmp_path(&norm).unwrap_or(norm))
    }

    fn build_virtual_bytes(&self, kind: &VirtualPath) -> Vec<u8> {
        let cpus = crate::browser_smp::homes().cpu_count().max(1);
        match kind {
            VirtualPath::ProcSelfExe => self.exe_path.lock().as_bytes().to_vec(),
            VirtualPath::ProcSelfCmdline => {
                let mut out = Vec::new();
                for a in self.cmdline.lock().iter() {
                    out.extend_from_slice(a.as_bytes());
                    out.push(0);
                }
                out
            }
            VirtualPath::ProcSelfMaps => {
                let vm_arc = self.current_vm();
                let vm = vm_arc.read();
                let mut s = String::new();
                for r in &vm.regions {
                    let _ = core::fmt::Write::write_fmt(
                        &mut s,
                        format_args!("{:012x}-{:012x} rw-p 00000000 00:00 0\n", r.base, r.end()),
                    );
                }
                for (s_start, s_end, _) in &vm.shared_ro_regions {
                    let _ = core::fmt::Write::write_fmt(
                        &mut s,
                        format_args!("{:012x}-{:012x} r--p 00000000 00:00 0\n", s_start, s_end),
                    );
                }
                s.into_bytes()
            }
            VirtualPath::ProcSelfStat => {
                format!(
                    "{} (linux) R {} {} {} 0 -1 0 0 0 0 0 0 0 0 0 20 0 {} 0 1 0 0\n",
                    self.pid,
                    self.ppid,
                    self.pid,
                    self.pid,
                    1 + self.live_workers.load(Ordering::Relaxed)
                )
                .into_bytes()
            }
            VirtualPath::ProcSelfStatus => {
                format!(
                    "Name:\tlinux\nState:\tR (running)\nTgid:\t{}\nPid:\t{}\nPPid:\t{}\nUid:\t{LINUX_UID}\t{LINUX_UID}\t{LINUX_UID}\t{LINUX_UID}\nGid:\t{LINUX_GID}\t{LINUX_GID}\t{LINUX_GID}\t{LINUX_GID}\nThreads:\t{}\n",
                    self.pid,
                    self.pid,
                    self.ppid,
                    1 + self.live_workers.load(Ordering::Relaxed)
                )
                .into_bytes()
            }
            VirtualPath::ProcSelfLimits => {
                b"Limit                     Soft Limit           Hard Limit           Units\nMax open files            65536                65536                files\nMax stack size            8388608              unlimited            bytes\n".to_vec()
            }
            VirtualPath::ProcCpuinfo => {
                let mut s = String::new();
                for c in 0..cpus {
                    let _ = core::fmt::Write::write_fmt(
                        &mut s,
                        format_args!("processor\t: {c}\nvendor_id\t: GenuineIntel\nmodel name\t: Intel(R) Core(TM) Ultra 7 255H\ncpu MHz\t\t: 3800.000\ncache size\t: 24576 KB\nflags\t\t: fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 ss ht syscall nx pdpe1gb rdtscp lm constant_tsc rep_good nopl xtopology tsc_reliable nonstop_tsc cpuid aperfmperf pni pclmulqdq ssse3 fma cx16 sse4_1 sse4_2 x2apic movbe popcnt aes xsave avx f16c rdrand hypervisor lahf_lm abm 3dnowprefetch fsgsbase bmi1 avx2 smep bmi2 erms rdseed adx clflushopt sha_ni\n\n"),
                    );
                }
                s.into_bytes()
            }
            VirtualPath::ProcMeminfo => {
                b"MemTotal:       32768000 kB\nMemFree:        24576000 kB\nMemAvailable:   24576000 kB\nBuffers:          512000 kB\nCached:          4096000 kB\n".to_vec()
            }
            VirtualPath::ProcStat => {
                let mut s = String::from("cpu  100 0 100 10000 0 0 0 0 0 0\n");
                for c in 0..cpus {
                    let _ = core::fmt::Write::write_fmt(&mut s, format_args!("cpu{c} 10 0 10 1000 0 0 0 0 0 0\n"));
                }
                s.into_bytes()
            }
            VirtualPath::ProcUptime => {
                let secs = host_env().map_or(1, |e| e.host.now_ns() / 1_000_000_000);
                format!("{secs}.00 {secs}.00\n").into_bytes()
            }
            VirtualPath::ProcSysVmOvercommitMemory => b"0\n".to_vec(),
            VirtualPath::ProcSysVmMaxMapCount => b"1048576\n".to_vec(),
            VirtualPath::SysCpuOnline | VirtualPath::SysCpuPossible | VirtualPath::SysCpuPresent => {
                if cpus <= 1 {
                    b"0\n".to_vec()
                } else {
                    format!("0-{}\n", cpus - 1).into_bytes()
                }
            }
            VirtualPath::SysCpuTopologyCoreId(cpu) => format!("{cpu}\n").into_bytes(),
            VirtualPath::SysCpuTopologyPackageId(_) => b"0\n".to_vec(),
            VirtualPath::SysCpuTopologyThreadSiblings(cpu) => format!("{cpu}\n").into_bytes(),
            VirtualPath::SysCpuTopologyCoreSiblings(_) => {
                if cpus <= 1 {
                    b"0\n".to_vec()
                } else {
                    format!("0-{}\n", cpus - 1).into_bytes()
                }
            }
            VirtualPath::EtcResolvConf => b"nameserver 127.0.0.53\noptions attempts:2 timeout:3\n".to_vec(),
            VirtualPath::EtcNsswitchConf => b"hosts: files dns\n".to_vec(),
            VirtualPath::EtcHosts => b"127.0.0.1 localhost\n::1 localhost\n".to_vec(),
            _ => Vec::new(),
        }
    }
}

fn drop_desc_cleanup(open: Arc<OpenDesc>) {
    if Arc::strong_count(&open) > 1 {
        return;
    }
    match &open.kind {
        DescKind::PipeRead(pipe) => {
            let toks = {
                let mut st = pipe.state.lock();
                st.readers = st.readers.saturating_sub(1);
                pipe.take_waiters_and_bump(&mut st)
            };
            wake_wait_signals(toks);
        }
        DescKind::PipeWrite(pipe) => {
            let toks = {
                let mut st = pipe.state.lock();
                st.writers = st.writers.saturating_sub(1);
                pipe.take_waiters_and_bump(&mut st)
            };
            wake_wait_signals(toks);
        }
        DescKind::SocketPair { rx, tx } => {
            let rx_toks = {
                let mut st = rx.state.lock();
                st.readers = st.readers.saturating_sub(1);
                rx.take_waiters_and_bump(&mut st)
            };
            wake_wait_signals(rx_toks);
            let tx_toks = {
                let mut st = tx.state.lock();
                st.writers = st.writers.saturating_sub(1);
                tx.take_waiters_and_bump(&mut st)
            };
            wake_wait_signals(tx_toks);
        }
        DescKind::NetTcp(sock) => {
            LINUX_NET_TCP.lock().remove(&sock.id);
            let conn = {
                let mut st = sock.state.lock();
                st.phase = NetTcpPhase::Closed;
                st.pending_connect = None;
                st.conn.take()
            };
            if let Some(c) = conn {
                LINUX_NET_RETIRED.lock().push(LinuxNetRetire::Release(c));
                wake_linux_net_worker();
            }
        }
        DescKind::NetUdpDns(sock) => {
            let ids: Vec<u64> = core::mem::take(&mut sock.state.lock().pending_ids);
            if !ids.is_empty() {
                let mut dns_map = LINUX_NET_DNS.lock();
                for id in ids {
                    if let Some((req, _)) = dns_map.get_mut(&id) {
                        req.cancelled = true;
                        if let Some(q) = req.query.take() {
                            LINUX_NET_RETIRED.lock().push(LinuxNetRetire::CancelDns(q));
                        }
                    }
                }
                wake_linux_net_worker();
            }
        }
        DescKind::Regular(reg) => {
            if let Ok(backend) = get_backend() {
                backend.descriptor_closed(&reg.file.0);
            }
        }
        _ => {}
    }
}

// --- Native filesystem helpers with /native/linux overlay ---

fn open_with_overlay(backend: &Backend, path: &str, opts: OpenOptions) -> Result<(OwnedFile, InlinePath), i64> {
    match backend.open(path.as_bytes(), opts) {
        Ok(f) => Ok((f, InlinePath::from_str(path))),
        Err(NativeError::Missing) if !opts.create => {
            if let Some(alt) = overlay_fallback(path) {
                let f = backend.open(alt.as_bytes(), opts).map_err(map_native_err)?;
                Ok((f, InlinePath::from_string(alt)))
            } else {
                Err(ENOENT)
            }
        }
        Err(e) => Err(map_native_err(e)),
    }
}

fn path_metadata_with_overlay(backend: &Backend, path: &str, follow: bool) -> Result<NativeMetadata, i64> {
    match backend.path_metadata(path.as_bytes(), follow) {
        Ok(m) => Ok(m),
        Err(NativeError::Missing) => {
            if let Some(alt) = overlay_fallback(path) {
                backend.path_metadata(alt.as_bytes(), follow).map_err(map_native_err)
            } else {
                Err(ENOENT)
            }
        }
        Err(e) => Err(map_native_err(e)),
    }
}

fn native_meta_to_linux_stat(m: NativeMetadata) -> LinuxStat {
    let type_bits = match m.kind {
        FileKind::Regular => S_IFREG,
        FileKind::Directory => S_IFDIR,
        FileKind::Symlink => S_IFLNK,
        FileKind::Diagnostic | FileKind::Null => S_IFCHR,
    };
    let perm_bits = if let Some(stored) = m.stored {
        u32::from(stored.mode & 0o7777)
    } else {
        let mut p = 0u32;
        if m.permissions.read {
            p |= 0o444;
        }
        if m.permissions.write {
            p |= 0o222;
        }
        if m.permissions.execute || m.kind == FileKind::Directory {
            p |= 0o111;
        }
        p
    };
    let (uid, gid, blocks) = if let Some(stored) = m.stored {
        // AluminOS's ext4 mount creates new files with stored uid/gid 0; present them as
        // belonging to the Linux personality's active user so access(W_OK)/fstat() see
        // owner write permission on freshly created files (e.g. SQLite databases, Cargo deps).
        let u = if stored.owner == 0 { LINUX_UID } else { stored.owner };
        let g = if stored.group == 0 { LINUX_GID } else { stored.group };
        (u, g, stored.allocated_sectors as i64)
    } else {
        (LINUX_UID, LINUX_GID, ((m.length + 511) / 512) as i64)
    };
    LinuxStat {
        st_dev: m.storage.max(1),
        st_ino: m.object.max(1),
        st_nlink: m.links.max(1),
        st_mode: type_bits | perm_bits,
        st_uid: uid,
        st_gid: gid,
        __pad0: 0,
        st_rdev: 0,
        st_size: m.length as i64,
        st_blksize: 4096,
        st_blocks: blocks,
        st_atime: m.accessed.seconds,
        st_atime_nsec: i64::from(m.accessed.nanos),
        st_mtime: m.modified.seconds,
        st_mtime_nsec: i64::from(m.modified.nanos),
        st_ctime: m.changed.seconds,
        st_ctime_nsec: i64::from(m.changed.nanos),
        __unused: [0; 3],
    }
}

fn linux_stat_to_statx(st: &LinuxStat) -> LinuxStatx {
    LinuxStatx {
        stx_mask: STATX_BASIC_STATS,
        stx_blksize: st.st_blksize as u32,
        stx_attributes: 0,
        stx_nlink: st.st_nlink as u32,
        stx_uid: st.st_uid,
        stx_gid: st.st_gid,
        stx_mode: st.st_mode as u16,
        __spare0: [0],
        stx_ino: st.st_ino,
        stx_size: st.st_size.max(0) as u64,
        stx_blocks: st.st_blocks.max(0) as u64,
        stx_attributes_mask: 0,
        stx_atime: LinuxStatxTimestamp {
            tv_sec: st.st_atime,
            tv_nsec: st.st_atime_nsec as u32,
            __reserved: 0,
        },
        stx_btime: LinuxStatxTimestamp {
            tv_sec: st.st_ctime,
            tv_nsec: st.st_ctime_nsec as u32,
            __reserved: 0,
        },
        stx_ctime: LinuxStatxTimestamp {
            tv_sec: st.st_ctime,
            tv_nsec: st.st_ctime_nsec as u32,
            __reserved: 0,
        },
        stx_mtime: LinuxStatxTimestamp {
            tv_sec: st.st_mtime,
            tv_nsec: st.st_mtime_nsec as u32,
            __reserved: 0,
        },
        stx_rdev_major: 0,
        stx_rdev_minor: 0,
        stx_dev_major: 0,
        stx_dev_minor: st.st_dev as u32,
        stx_mnt_id: 1,
        stx_dio_mem_align: 0,
        stx_dio_offset_align: 0,
        __spare3: [0; 12],
    }
}

fn synthetic_char_stat(ino: u64) -> LinuxStat {
    LinuxStat {
        st_dev: 2,
        st_ino: ino,
        st_nlink: 1,
        st_mode: S_IFCHR | 0o666,
        st_uid: LINUX_UID,
        st_gid: LINUX_GID,
        st_blksize: 4096,
        ..Default::default()
    }
}

fn synthetic_fifo_stat(ino: u64) -> LinuxStat {
    LinuxStat {
        st_dev: 3,
        st_ino: ino,
        st_nlink: 1,
        st_mode: S_IFIFO | 0o600,
        st_uid: LINUX_UID,
        st_gid: LINUX_GID,
        st_blksize: 4096,
        ..Default::default()
    }
}

fn synthetic_memfd_stat(ino: u64, len: usize) -> LinuxStat {
    LinuxStat {
        st_dev: 4,
        st_ino: ino,
        st_nlink: 1,
        st_mode: S_IFREG | 0o600,
        st_uid: LINUX_UID,
        st_gid: LINUX_GID,
        st_size: len as i64,
        st_blksize: 4096,
        ..Default::default()
    }
}

fn synthetic_virtual_reg_stat(ino: u64, len: usize) -> LinuxStat {
    LinuxStat {
        st_dev: 4,
        st_ino: ino,
        st_nlink: 1,
        st_mode: S_IFREG | 0o444,
        st_uid: LINUX_UID,
        st_gid: LINUX_GID,
        st_size: len as i64,
        st_blksize: 4096,
        ..Default::default()
    }
}

fn check_access_mode(st: &LinuxStat, mode: u32) -> i64 {
    if mode == F_OK {
        return 0;
    }
    let perm = if st.st_uid == LINUX_UID {
        (st.st_mode >> 6) & 7
    } else if st.st_gid == LINUX_GID {
        (st.st_mode >> 3) & 7
    } else {
        st.st_mode & 7
    };
    if (mode & R_OK) != 0 && (perm & 4) == 0 {
        return EACCES;
    }
    if (mode & W_OK) != 0 && (perm & 2) == 0 {
        return EACCES;
    }
    if (mode & X_OK) != 0 && (perm & 1) == 0 {
        return EACCES;
    }
    0
}

// --- ELF64 Loader ---

struct LoadedElf {
    mapped_base: u64,
    entry: u64,
    phdr: u64,
    phent: u64,
    phnum: u64,
}

fn open_elf_file(backend: &Backend, path: &str) -> Result<OwnedFile, i64> {
    let opts = OpenOptions {
        access: FileAccess::Read,
        create: false,
        exclusive: false,
        truncate: false,
        directory: false,
        follow_links: true,
        permissions: CreationPermissions::from(NativePermissions {
            read: true,
            write: false,
            execute: false,
        }),
    };
    match backend.open(path.as_bytes(), opts) {
        Ok(f) => Ok(f),
        Err(NativeError::Missing) => {
            if let Some(alt) = overlay_fallback(path) {
                backend.open(alt.as_bytes(), opts).map_err(map_native_err)
            } else {
                Err(ENOENT)
            }
        }
        Err(e) => Err(map_native_err(e)),
    }
}

fn load_elf_file_into_vm(
    env: &HostEnv,
    backend: &Backend,
    vm: &mut VmSpace,
    path: &str,
) -> Result<(ElfImage, LoadedElf), i64> {
    enum ElfSource {
        Ext4(Option<OwnedFile>, Option<Arc<SharedFileBacking>>),
        Tmpfs(Arc<crate::linux_tmpfs::TmpfsFile>),
    }
    let (src, file_len_u64) = if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(path) {
        let node = crate::linux_tmpfs::global().lookup(rel, true)?;
        match node.as_ref() {
            crate::linux_tmpfs::TmpfsNode::File(f) => {
                let len = f.len();
                (ElfSource::Tmpfs(f.clone()), len)
            }
            crate::linux_tmpfs::TmpfsNode::Dir(_) => return Err(EISDIR),
            crate::linux_tmpfs::TmpfsNode::Symlink(_) => return Err(ELOOP),
        }
    } else if let Some((_, cached)) = EXEC_ELF_PATH_CACHE.read().get(path).cloned() {
        let len = cached.file_len;
        (ElfSource::Ext4(None, Some(cached)), len)
    } else {
        let file = open_elf_file(backend, path)?;
        let meta = backend.metadata(&file).map_err(map_native_err)?;
        let shared = get_or_load_shared_file_backing(env, backend, path, &file, &meta);
        if let Some(ref sf) = shared {
            let mut cache = EXEC_ELF_PATH_CACHE.write();
            if cache.len() >= 128 {
                cache.clear();
            }
            cache.insert(String::from(path), (meta.object.max(1), sf.clone()));
        }
        (ElfSource::Ext4(Some(file), shared), meta.length)
    };
    let file_len = usize::try_from(file_len_u64).map_err(|_| ENOMEM)?;
    let img = if let ElfSource::Ext4(_, Some(ref shared)) = src {
        if let Some(ref cached_img) = shared.elf_image {
            cached_img.clone()
        } else {
            let hdr_len = file_len.min(65536);
            let mut hdr_buf = vec![0u8; hdr_len];
            shared.copy_range(0, &mut hdr_buf);
            if file_len <= hdr_buf.len() {
                ElfImage::parse(&hdr_buf).map_err(|_| ENOEXEC)?
            } else {
                ElfImage::parse_streaming(&hdr_buf, file_len_u64).map_err(|_| ENOEXEC)?
            }
        }
    } else {
        // Read only the ELF header + program headers (first 64 KiB) to parse ElfImage without
        // allocating a 150 MB temporary Vec on the kernel heap!
        let hdr_len = file_len.min(65536);
        let mut hdr_buf = vec![0u8; hdr_len];
        let mut got = 0usize;
        while got < hdr_len {
            let n = match &src {
                ElfSource::Ext4(Some(file), _) => backend
                    .read_at(file, got as u64, &mut hdr_buf[got..])
                    .map_err(map_native_err)?,
                ElfSource::Ext4(None, _) => return Err(EIO),
                ElfSource::Tmpfs(f) => crate::linux_tmpfs::Tmpfs::read_at(f, got as u64, &mut hdr_buf[got..]),
            };
            if n == 0 {
                hdr_buf.truncate(got);
                break;
            }
            got += n;
        }
        if file_len <= hdr_buf.len() {
            ElfImage::parse(&hdr_buf).map_err(|_| ENOEXEC)?
        } else {
            ElfImage::parse_streaming(&hdr_buf, file_len_u64).map_err(|_| ENOEXEC)?
        }
    };

    let fixed = !img.is_pie();
    let allow_huge = img.total_span >= HUGEPAGE_BYTES
        && (!fixed || (img.min_vaddr % HUGEPAGE_BYTES == 0));

    let page_count = (img.total_span / PAGE_BYTES) as usize;
    let mut page_flags = vec![0u32; page_count];
    for seg in &img.segments {
        let p_start = ((seg.map_start - img.min_vaddr) / PAGE_BYTES) as usize;
        let p_end = ((seg.map_end - img.min_vaddr) / PAGE_BYTES) as usize;
        for pf in &mut page_flags[p_start..p_end.min(page_count)] {
            *pf |= seg.flags;
        }
    }

    // Fast path: alias immutable RO/RX PT_LOAD pages directly from SharedFileBacking
    // (0 frame alloc, 0 zeroing, 0 memcpy, 2 MiB huge iTLB pages where aligned) and
    // allocate private RW pages only for writable .data/.bss segments.
    if let ElfSource::Ext4(_, Some(ref shared)) = src {
        let idx = vm.map_new_region_opts(
            env,
            if fixed { img.min_vaddr } else { 0 },
            img.total_span,
            PROT_NONE,
            fixed,
            allow_huge,
            false,
            false,
            false,
        )?;
        let mapped_base = vm.regions[idx].base;
        let bias = img.load_bias(mapped_base).ok_or(ENOMEM)?;
        // Determine which non-writable pages map 1:1 from a single clean PT_LOAD file range.
        let mut page_shared_foff: Vec<Option<u64>> = vec![None; page_count];
        for seg in &img.segments {
            if (seg.flags & PF_W) != 0 || seg.file_size == 0 {
                continue;
            }
            let seg_va_rel = seg.vaddr - img.min_vaddr;
            if (seg_va_rel & (PAGE_BYTES - 1)) != (seg.file_offset & (PAGE_BYTES - 1)) {
                continue;
            }
            let seg_file_end = seg.file_offset.saturating_add(seg.file_size);
            let p_start = ((seg.map_start - img.min_vaddr) / PAGE_BYTES) as usize;
            let p_end = ((seg.map_end - img.min_vaddr) / PAGE_BYTES) as usize;
            for p in p_start..p_end.min(page_count) {
                if (page_flags[p] & PF_W) != 0 {
                    continue;
                }
                let page_va_rel = (p as u64) * PAGE_BYTES;
                let Some(delta) = (page_va_rel + PAGE_BYTES).checked_sub(seg_va_rel) else {
                    continue;
                };
                if page_va_rel < align_down(seg_va_rel, PAGE_BYTES) {
                    continue;
                }
                let page_foff = align_down(seg.file_offset, PAGE_BYTES)
                    + (page_va_rel - align_down(seg_va_rel, PAGE_BYTES));
                // Require the entire 4 KiB page to lie cleanly inside [seg.file_offset, seg_file_end]
                // (or EOF-padded in SharedFileBacking when seg_file_end == file_len) with no BSS zeroing needed.
                let covers_full_page = page_va_rel >= seg_va_rel
                    && page_foff.saturating_add(PAGE_BYTES) <= seg_file_end.min(shared.file_len)
                    || (page_va_rel == align_down(seg_va_rel, PAGE_BYTES)
                        && seg_va_rel == page_va_rel
                        && seg_file_end == shared.file_len
                        && page_foff < shared.file_len
                        && seg.mem_size <= align_up(seg.file_size, PAGE_BYTES).unwrap_or(seg.file_size));
                if covers_full_page && delta >= PAGE_BYTES {
                    // Only allow aliasing if no other segment claims a different file offset for this page.
                    if page_shared_foff[p].is_none() {
                        page_shared_foff[p] = Some(page_foff);
                    } else {
                        page_shared_foff[p] = None;
                    }
                }
            }
        }
        // Invalidate any page touched by multiple segments so private copy handles boundary overlaps.
        let mut page_seg_hits = vec![0u8; page_count];
        for seg in &img.segments {
            let p_start = ((seg.map_start - img.min_vaddr) / PAGE_BYTES) as usize;
            let p_end = ((seg.map_end - img.min_vaddr) / PAGE_BYTES) as usize;
            for h in &mut page_seg_hits[p_start..p_end.min(page_count)] {
                *h = h.saturating_add(1);
            }
        }
        for p in 0..page_count {
            if page_seg_hits[p] > 1 {
                page_shared_foff[p] = None;
            }
        }

        let local_mask = crate::arch::runtime::current_cpu_index()
            .map(|c| 1u64 << c)
            .unwrap_or(u64::MAX);

        // Commit contiguous shared runs directly as RO/RX (batched in 1 HostMappings lock for small
        // binaries/ld.so <= 512 KiB to avoid 4 startup #PFs per posix_spawn!) and private runs as RW.
        let eager_shared = img.total_span <= 512 * 1024;
        let mut eager_shared_runs: Vec<(u64, u64, u64, ReservationAccess)> = Vec::new();
        let mut p = 0usize;
        while p < page_count {
            let f = page_flags[p];
            if f == 0 {
                p += 1;
                continue;
            }
            if let Some(foff0) = page_shared_foff[p] {
                let mut q = p + 1;
                while q < page_count
                    && page_flags[q] == f
                    && page_shared_foff[q] == Some(foff0 + ((q - p) as u64) * PAGE_BYTES)
                {
                    q += 1;
                }
                let access = if (f & PF_X) != 0 {
                    ReservationAccess::ReadExecute
                } else {
                    ReservationAccess::ReadOnly
                };
                let va_off = (p as u64) * PAGE_BYTES;
                let len = ((q - p) as u64) * PAGE_BYTES;
                if eager_shared {
                    eager_shared_runs.push((va_off, len, foff0, access));
                } else {
                    vm.regions[idx].add_lazy_file_slice(va_off, va_off + len, shared.clone(), foff0, access);
                }
                p = q;
                continue;
            }
            // Private run (writable .data/.bss or non-aligned/partial RO page).
            let mut q = p + 1;
            while q < page_count && page_flags[q] != 0 && page_shared_foff[q].is_none() {
                q += 1;
            }
            let va_off = (p as u64) * PAGE_BYTES;
            let len = ((q - p) as u64) * PAGE_BYTES;
            vm.regions[idx].ensure_committed_mode(env, va_off, len, allow_huge && len >= HUGEPAGE_BYTES, true)?;
            p = q;
        }
        if !eager_shared_runs.is_empty() {
            vm.regions[idx].commit_shared_runs_batch(env, shared, &eager_shared_runs)?;
        }

        // Copy file bytes only into private (non-shared) pages of each PT_LOAD segment.
        for seg in &img.segments {
            if seg.file_size == 0 {
                continue;
            }
            let p_start = ((seg.map_start - img.min_vaddr) / PAGE_BYTES) as usize;
            let p_end = ((seg.map_end - img.min_vaddr) / PAGE_BYTES) as usize;
            let seg_va_start = seg.vaddr;
            let seg_va_end = seg.vaddr.checked_add(seg.file_size).ok_or(ENOMEM)?;
            let mut cur_p = p_start;
            while cur_p < p_end.min(page_count) {
                if page_shared_foff[cur_p].is_some() {
                    cur_p += 1;
                    continue;
                }
                let mut run_end = cur_p + 1;
                while run_end < p_end.min(page_count) && page_shared_foff[run_end].is_none() {
                    run_end += 1;
                }
                let run_va_lo = img.min_vaddr + (cur_p as u64) * PAGE_BYTES;
                let run_va_hi = img.min_vaddr + (run_end as u64) * PAGE_BYTES;
                let cp_lo = seg_va_start.max(run_va_lo);
                let cp_hi = seg_va_end.min(run_va_hi);
                if cp_lo < cp_hi {
                    let foff = seg.file_offset + (cp_lo - seg_va_start);
                    let flen = (cp_hi - cp_lo) as usize;
                    let dst = user_slice_mut(cp_lo.checked_add(bias).ok_or(ENOMEM)?, flen)?;
                    shared.copy_range(foff, dst);
                }
                cur_p = run_end;
            }
        }

        // Apply RO/RX protection only to private pages that are non-writable.
        let mut p = 0usize;
        while p < page_count {
            let f = page_flags[p];
            if f == 0 || (f & PF_W) != 0 || page_shared_foff[p].is_some() {
                p += 1;
                continue;
            }
            let mut q = p + 1;
            while q < page_count && page_flags[q] == f && page_shared_foff[q].is_none() {
                q += 1;
            }
            let access = if (f & PF_X) != 0 {
                ReservationAccess::ReadExecute
            } else {
                ReservationAccess::ReadOnly
            };
            let off = (p as u64) * PAGE_BYTES;
            let len = ((q - p) as u64) * PAGE_BYTES;
            env.host
                .protect_reserved_masked(&mut vm.regions[idx].res, off, len, access, local_mask)
                .map_err(|_| ENOMEM)?;
            subtract_interval(&mut vm.regions[idx].rw_ranges, off, off + len);
            p = q;
        }

        let entry = img.runtime_entry(mapped_base).ok_or(EINVAL)?;
        let phdr = img.runtime_phdr(mapped_base).unwrap_or(mapped_base + img.header.e_phoff);
        let loaded = LoadedElf {
            mapped_base,
            entry,
            phdr,
            phent: u64::from(img.header.e_phentsize),
            phnum: u64::from(img.header.e_phnum),
        };
        return Ok((img, loaded));
    }

    let idx = vm.map_new_region(
        env,
        if fixed { img.min_vaddr } else { 0 },
        img.total_span,
        PROT_READ | PROT_WRITE,
        fixed,
        allow_huge,
        false,
    )?;
    let mapped_base = vm.regions[idx].base;
    let bias = img.load_bias(mapped_base).ok_or(ENOMEM)?;

    // Stream each PT_LOAD segment directly from ext4/page-cache/tmpfs into the mapped VA (zero double copy!).
    for seg in &img.segments {
        let dst_va = seg.vaddr.checked_add(bias).ok_or(ENOMEM)?;
        if seg.file_size > 0 {
            let flen = usize::try_from(seg.file_size).map_err(|_| EINVAL)?;
            let dst = user_slice_mut(dst_va, flen)?;
            let mut done = 0usize;
            while done < flen {
                let n = match &src {
                    ElfSource::Ext4(Some(file), _) => backend
                        .read_at(file, seg.file_offset + done as u64, &mut dst[done..])
                        .map_err(map_native_err)?,
                    ElfSource::Ext4(None, _) => return Err(EIO),
                    ElfSource::Tmpfs(f) => {
                        crate::linux_tmpfs::Tmpfs::read_at(f, seg.file_offset + done as u64, &mut dst[done..])
                    }
                };
                if n == 0 {
                    break;
                }
                done += n;
            }
        }
    }

    let mut p = 0usize;
    while p < page_count {
        let f = page_flags[p];
        let mut q = p + 1;
        while q < page_count && page_flags[q] == f {
            q += 1;
        }
        let access = if f == 0 {
            ReservationAccess::NoAccess
        } else if (f & PF_W) != 0 {
            ReservationAccess::ReadWrite
        } else if (f & PF_X) != 0 {
            ReservationAccess::ReadExecute
        } else {
            ReservationAccess::ReadOnly
        };
        if access != ReservationAccess::ReadWrite {
            let off = (p as u64) * PAGE_BYTES;
            let len = ((q - p) as u64) * PAGE_BYTES;
            // Fresh VM not yet exposed to any peer CPU: local-only TLB invalidation
            // avoids all-CPU NMI shootdowns on every process execve().
            let local_mask = crate::arch::runtime::current_cpu_index()
                .map(|c| 1u64 << c)
                .unwrap_or(u64::MAX);
            env.host
                .protect_reserved_masked(&mut vm.regions[idx].res, off, len, access, local_mask)
                .map_err(|_| ENOMEM)?;
            subtract_interval(&mut vm.regions[idx].rw_ranges, off, off + len);
        }
        p = q;
    }

    let entry = img.runtime_entry(mapped_base).ok_or(EINVAL)?;
    let phdr = img.runtime_phdr(mapped_base).unwrap_or(mapped_base + img.header.e_phoff);
    let loaded = LoadedElf {
        mapped_base,
        entry,
        phdr,
        phent: u64::from(img.header.e_phentsize),
        phnum: u64::from(img.header.e_phnum),
    };
    Ok((img, loaded))
}

fn prepare_fresh_vm_for_exec(
    env: &HostEnv,
    backend: &Backend,
    exe_path: &str,
    cmdline: &[String],
    env_strings: &[String],
) -> Result<(VmSpace, u64, u64, u64, u64), i64> {
    let mut vm = VmSpace::new();
    set_scheduler_vm_mask(Some(vm.used_cpus.clone()));
    let (elf_img, main_loaded) = match load_elf_file_into_vm(env, backend, &mut vm, exe_path) {
        Ok(v) => v,
        Err(e) => {
            vm.retire_all(env);
            return Err(e);
        }
    };
    let (exec_entry, interp_base) = if let Some(ref interp_path) = elf_img.interp {
        match load_elf_file_into_vm(env, backend, &mut vm, interp_path) {
            Ok((_, il)) => (il.entry, il.mapped_base),
            Err(e) => {
                vm.retire_all(env);
                return Err(e);
            }
        }
    } else {
        (main_loaded.entry, 0)
    };

    // Lazily back the 8 MiB stack via #PF demand paging and commit only the top 64 KiB
    // immediately for initial argv/envp/auxv + entry frames, recycling warm stacks via
    // EXEC_STACK_POOL to avoid reserve/alloc/commit/retire on every process spawn.
    let stack_lazy = is_supported() && LINUX_USER_STACK_BYTES > INITIAL_STACK_COMMIT;
    let stack_idx = if stack_lazy {
        let cur_cpu = crate::arch::runtime::current_cpu_index();
        let recycled_opt = cur_cpu
            .and_then(|c| EXEC_STACK_POOLS.get(c))
            .and_then(|slot| slot.0.lock().pop());
        if let Some(mut recycled) = recycled_opt {
            let commit_off = LINUX_USER_STACK_BYTES - INITIAL_STACK_COMMIT;
            let _ = zero_user_bytes(recycled.base + commit_off, INITIAL_STACK_COMMIT as usize);
            recycled.add_lazy_range(0, commit_off);
            let i = vm.regions.len();
            vm.regions.push(recycled);
            i
        } else {
            let i = match vm.map_new_region_opts(
                env,
                0,
                LINUX_USER_STACK_BYTES,
                PROT_READ | PROT_WRITE,
                false,
                false,
                true,
                true,
                true,
            ) {
                Ok(i) => i,
                Err(e) => {
                    vm.retire_all(env);
                    return Err(e);
                }
            };
            let commit_off = LINUX_USER_STACK_BYTES - INITIAL_STACK_COMMIT;
            if let Err(e) = vm.regions[i].ensure_committed(env, commit_off, INITIAL_STACK_COMMIT, false) {
                vm.retire_all(env);
                return Err(e);
            }
            vm.regions[i].is_exec_stack = true;
            i
        }
    } else {
        match vm.map_new_region_opts(
            env,
            0,
            LINUX_USER_STACK_BYTES,
            PROT_READ | PROT_WRITE,
            false,
            false,
            true,
            true,
            false,
        ) {
            Ok(i) => i,
            Err(e) => {
                vm.retire_all(env);
                return Err(e);
            }
        }
    };
    let s_lo = vm.regions[stack_idx].base;
    let s_hi = vm.regions[stack_idx].end();

    let argv_refs: Vec<&str> = cmdline.iter().map(String::as_str).collect();
    let envp_refs: Vec<&str> = env_strings.iter().map(String::as_str).collect();
    let mut rand_bytes = [0u8; 16];
    let _ = backend.entropy(&mut rand_bytes);
    let built = match auxv::build_initial_stack(&InitialStackSpec {
        stack_top: s_hi,
        argv: &argv_refs,
        envp: &envp_refs,
        execfn: exe_path,
        phdr: main_loaded.phdr,
        phent: main_loaded.phent,
        phnum: main_loaded.phnum,
        entry: main_loaded.entry,
        interp_base,
        random_bytes: rand_bytes,
        hwcap: 0x178bfbff,
    }) {
        Some(b) => b,
        None => {
            vm.retire_all(env);
            return Err(ENOMEM);
        }
    };
    if let Err(e) = write_user_bytes(built.initial_sp, &built.bytes) {
        vm.retire_all(env);
        return Err(e);
    }
    Ok((vm, exec_entry, built.initial_sp, s_lo, s_hi))
}

// --- Clock / Futex helpers ---

fn now_monotonic_ns(env: &HostEnv) -> u64 {
    env.host.now_ns()
}

fn now_wall_ts(env: &HostEnv) -> LinuxTimespec {
    let mono = env.host.now_ns();
    if let Some((secs, nanos)) =
        crate::application_runtime::services().and_then(|s| s.clock.read(mono))
    {
        return LinuxTimespec {
            tv_sec: secs as i64,
            tv_nsec: i64::from(nanos),
        };
    }
    let base_secs = 1_767_225_600i64 + (mono / 1_000_000_000) as i64;
    LinuxTimespec {
        tv_sec: base_secs,
        tv_nsec: (mono % 1_000_000_000) as i64,
    }
}

fn futex_wake_addr(addr: u64, max_wake: usize, bitset: u32) -> i64 {
    let mut woken_tokens = Vec::new();
    {
        let mut bucket = FUTEX_BUCKETS[futex_shard(addr)].lock();
        if let Some(queue) = bucket.get_mut(&addr) {
            let mut i = 0;
            while i < queue.len() && woken_tokens.len() < max_wake {
                if (queue[i].bitset & bitset) != 0 {
                    if let Some(w) = queue.remove(i) {
                        w.woken.store(true, Ordering::Release);
                        woken_tokens.push(w.token);
                    }
                } else {
                    i += 1;
                }
            }
            if queue.is_empty() {
                bucket.remove(&addr);
            }
        }
    }
    let count = woken_tokens.len() as i64;
    if let Ok(home) = crate::browser_smp::homes().current() {
        for tok in woken_tokens {
            let _ = home.wake(&tok, true);
        }
    }
    count
}

fn futex_wake_pid(pid: i32) {
    let mut tokens = Vec::new();
    for shard in &FUTEX_BUCKETS {
        let mut bucket = shard.lock();
        let mut empty_addrs = Vec::new();
        for (&addr, queue) in bucket.iter_mut() {
            let mut i = 0;
            while i < queue.len() {
                if queue[i].pid == pid {
                    if let Some(w) = queue.remove(i) {
                        w.woken.store(true, Ordering::Release);
                        tokens.push(w.token);
                    }
                } else {
                    i += 1;
                }
            }
            if queue.is_empty() {
                empty_addrs.push(addr);
            }
        }
        for addr in empty_addrs {
            bucket.remove(&addr);
        }
    }
    wake_wait_tokens(tokens);
}

fn futex_wake_all() {
    let mut tokens = Vec::new();
    for shard in &FUTEX_BUCKETS {
        let mut bucket = shard.lock();
        for (_, queue) in bucket.iter_mut() {
            while let Some(w) = queue.pop_front() {
                w.woken.store(true, Ordering::Release);
                tokens.push(w.token);
            }
        }
        bucket.clear();
    }
    wake_wait_tokens(tokens);
}

fn sleep_until_ns(proc_ref: &LinuxProcess, cur_slot: Option<usize>, env: &HostEnv, deadline_ns: u64) -> bool {
    let tok = WaitToken::new().ok().map(Arc::new);
    if let Some(ref t) = tok {
        SLEEP_WAITERS.lock().push((proc_ref.pid, t.clone()));
    }
    let mut interrupted = false;
    loop {
        if proc_ref.exiting.load(Ordering::Acquire) {
            break;
        }
        if take_thread_intr(cur_slot) {
            interrupted = true;
            break;
        }
        let now = env.host.now_ns();
        if now >= deadline_ns {
            break;
        }
        let rem = deadline_ns - now;
        if rem < 20_000 {
            core::hint::spin_loop();
            continue;
        }
        if let (Some(t), Ok(home)) = (&tok, crate::browser_smp::homes().current()) {
            let _wg = register_slot_wait_token(cur_slot, t);
            if is_thread_intr(cur_slot) {
                continue;
            }
            let _ = home.wait(t, Some(deadline_ns), &mut || {
                !proc_ref.exiting.load(Ordering::Acquire)
                    && !is_thread_intr(cur_slot)
                    && env.host.now_ns() < deadline_ns
            });
        } else {
            core::hint::spin_loop();
        }
    }
    if let Some(ref t) = tok {
        SLEEP_WAITERS
            .lock()
            .retain(|(_, cur)| !Arc::ptr_eq(cur, t));
    }
    interrupted
}

// --- Read / Write / Pipe / Open / Stat / Getdents / Mmap ---

fn read_from_pipe(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    pipe: &Arc<LinuxPipe>,
    nonblock: bool,
    dst_addr: u64,
    count: usize,
) -> i64 {
    loop {
        if take_thread_intr(cur_slot) {
            return EINTR;
        }
        let mut st = pipe.state.lock();
        if !st.buf.is_empty() {
            let n = st.buf.len().min(count);
            let mut stack_buf = [0u8; 4096];
            let write_res = if n <= stack_buf.len() {
                let (s1, s2) = st.buf.as_slices();
                let n1 = n.min(s1.len());
                stack_buf[..n1].copy_from_slice(&s1[..n1]);
                let n2 = n - n1;
                if n2 > 0 {
                    stack_buf[n1..n].copy_from_slice(&s2[..n2]);
                }
                st.buf.drain(..n);
                let toks = pipe.take_waiters_and_bump(&mut st);
                drop(st);
                wake_wait_signals(toks);
                write_user_bytes(dst_addr, &stack_buf[..n])
            } else {
                let mut tmp = Vec::with_capacity(n);
                for _ in 0..n {
                    if let Some(b) = st.buf.pop_front() {
                        tmp.push(b);
                    }
                }
                let toks = pipe.take_waiters_and_bump(&mut st);
                drop(st);
                wake_wait_signals(toks);
                write_user_bytes(dst_addr, &tmp)
            };
            if write_res.is_err() {
                return EFAULT;
            }
            return n as i64;
        }
        if st.writers == 0 || proc_ref.exiting.load(Ordering::Acquire) {
            return 0;
        }
        if nonblock {
            return EAGAIN;
        }
        let seq = pipe.seq.load(Ordering::SeqCst);
        drop(st);
        // Bounded adaptive spin (~2-3 us) avoids ~5 us scheduler park/IPI on active IPC pipes.
        let mut changed = false;
        for _ in 0..120u32 {
            if pipe.seq.load(Ordering::Acquire) != seq
                || proc_ref.exiting.load(Ordering::Acquire)
                || is_thread_intr(cur_slot)
            {
                changed = true;
                break;
            }
            core::hint::spin_loop();
        }
        if changed {
            continue;
        }
        let mut st = pipe.state.lock();
        if !st.buf.is_empty()
            || st.writers == 0
            || proc_ref.exiting.load(Ordering::Acquire)
            || is_thread_intr(cur_slot)
        {
            continue;
        }
        let (Ok(home), Some(sig)) = (crate::browser_smp::homes().current(), WaitSignal::new()) else {
            drop(st);
            core::hint::spin_loop();
            continue;
        };
        st.waiters.push(sig.clone());
        let seq = pipe.seq.load(Ordering::SeqCst);
        drop(st);
        let _wg = register_slot_wait_signal(cur_slot, &sig);
        if is_thread_intr(cur_slot) {
            continue;
        }
        let _ = home.wait(&sig.token, None, &mut || {
            pipe.seq.load(Ordering::SeqCst) == seq
                && !proc_ref.exiting.load(Ordering::Acquire)
                && !is_thread_intr(cur_slot)
        });
    }
}

fn write_to_pipe(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    pipe: &Arc<LinuxPipe>,
    nonblock: bool,
    slice: &[u8],
) -> i64 {
    loop {
        if take_thread_intr(cur_slot) {
            return EINTR;
        }
        let mut st = pipe.state.lock();
        if st.readers == 0 {
            return EPIPE;
        }
        let avail = PIPE_CAPACITY.saturating_sub(st.buf.len());
        if avail > 0 {
            let n = avail.min(slice.len());
            st.buf.extend(&slice[..n]);
            let toks = pipe.take_waiters_and_bump(&mut st);
            drop(st);
            wake_wait_signals(toks);
            return n as i64;
        }
        if nonblock {
            return EAGAIN;
        }
        if proc_ref.exiting.load(Ordering::Acquire) || take_thread_intr(cur_slot) {
            return EINTR;
        }
        let (Ok(home), Some(sig)) = (crate::browser_smp::homes().current(), WaitSignal::new()) else {
            drop(st);
            core::hint::spin_loop();
            continue;
        };
        st.waiters.push(sig.clone());
        let seq = pipe.seq.load(Ordering::SeqCst);
        drop(st);
        let _wg = register_slot_wait_signal(cur_slot, &sig);
        if is_thread_intr(cur_slot) {
            continue;
        }
        let _ = home.wait(&sig.token, None, &mut || {
            pipe.seq.load(Ordering::SeqCst) == seq
                && !proc_ref.exiting.load(Ordering::Acquire)
                && !is_thread_intr(cur_slot)
        });
    }
}

fn sys_read_desc(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    open: &Arc<OpenDesc>,
    dst_addr: u64,
    count: usize,
    explicit_off: Option<u64>,
) -> i64 {
    if count == 0 {
        return 0;
    }
    if !user_addr_ok(dst_addr, count) {
        return EFAULT;
    }
    let nonblock = (open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0;
    match &open.kind {
        DescKind::StdinNull => 0,
        DescKind::Console { .. } => EBADF,
        DescKind::Regular(reg) => {
            if reg.is_dir {
                return EISDIR;
            }
            let Ok(backend) = get_backend() else { return EIO };
            let off = explicit_off.unwrap_or_else(|| reg.offset.load(Ordering::Acquire));
            let take = count.min(4 * 1024 * 1024);
            let slice = match user_slice_mut(dst_addr, take) {
                Ok(s) => s,
                Err(e) => return e,
            };
            prefault_lazy_slice(slice);
            match backend.read_at(&reg.file.0, off, slice) {
                Ok(n) => {
                    if explicit_off.is_none() {
                        reg.offset.store(off + n as u64, Ordering::Release);
                    }
                    n as i64
                }
                Err(e) => map_native_err(e),
            }
        }
        DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
            crate::linux_tmpfs::TmpfsNode::Dir(_) => EISDIR,
            crate::linux_tmpfs::TmpfsNode::File(f) => {
                let off = explicit_off.unwrap_or_else(|| tmp.offset.load(Ordering::Acquire));
                let take = count.min(4 * 1024 * 1024);
                let slice = match user_slice_mut(dst_addr, take) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                prefault_lazy_slice(slice);
                let n = crate::linux_tmpfs::Tmpfs::read_at(f, off, slice);
                if explicit_off.is_none() {
                    tmp.offset.store(off + n as u64, Ordering::Release);
                }
                n as i64
            }
            crate::linux_tmpfs::TmpfsNode::Symlink(_) => EINVAL,
        },
        DescKind::MemFd(mf) => {
            let data = mf.data.lock();
            let off = explicit_off.unwrap_or_else(|| mf.offset.load(Ordering::Acquire)) as usize;
            if off >= data.len() {
                return 0;
            }
            let n = (data.len() - off).min(count);
            if write_user_bytes(dst_addr, &data[off..off + n]).is_err() {
                return EFAULT;
            }
            if explicit_off.is_none() {
                mf.offset.store((off + n) as u64, Ordering::Release);
            }
            n as i64
        }
        DescKind::Virtual { kind, data, offset } => match kind {
            VirtualPath::DevNull => 0,
            VirtualPath::DevZero => {
                if zero_user_bytes(dst_addr, count).is_err() {
                    return EFAULT;
                }
                count as i64
            }
            VirtualPath::DevUrandom => {
                let take = count.min(65536);
                let slice = unsafe { core::slice::from_raw_parts_mut(dst_addr as *mut u8, take) };
                if let Ok(backend) = get_backend() {
                    if backend.entropy(slice).is_ok() {
                        return take as i64;
                    }
                }
                for (i, b) in slice.iter_mut().enumerate() {
                    *b = ((i * 131 + 17) & 0xff) as u8;
                }
                take as i64
            }
            _ => {
                let off = explicit_off.unwrap_or_else(|| offset.load(Ordering::Acquire)) as usize;
                if off >= data.len() {
                    return 0;
                }
                let n = (data.len() - off).min(count);
                if write_user_bytes(dst_addr, &data[off..off + n]).is_err() {
                    return EFAULT;
                }
                if explicit_off.is_none() {
                    offset.store((off + n) as u64, Ordering::Release);
                }
                n as i64
            }
        },
        DescKind::PipeRead(pipe) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            read_from_pipe(proc_ref, cur_slot, pipe, nonblock, dst_addr, count)
        }
        DescKind::SocketPair { rx, .. } => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            read_from_pipe(proc_ref, cur_slot, rx, nonblock, dst_addr, count)
        }
        DescKind::NetTcp(sock) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            net_tcp_recv(proc_ref, sock, nonblock, dst_addr, count, 0)
        }
        DescKind::NetUdpDns(sock) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            net_udp_dns_recv(proc_ref, sock, nonblock, dst_addr, count, 0, 0)
        }
        DescKind::EventFd(ev) => {
            if count < 8 {
                return EINVAL;
            }
            loop {
                let mut st = ev.state.lock();
                if st.counter > 0 {
                    let val = if st.semaphore {
                        st.counter -= 1;
                        1u64
                    } else {
                        let v = st.counter;
                        st.counter = 0;
                        v
                    };
                    ev.seq.fetch_add(1, Ordering::SeqCst);
                    let tokens: Vec<Arc<WaitSignal>> = st.waiters.drain(..).collect();
                    drop(st);
                    wake_wait_signals(tokens);
                    if write_user_pod(dst_addr, val).is_err() {
                        return EFAULT;
                    }
                    return 8;
                }
                if nonblock {
                    return EAGAIN;
                }
                if proc_ref.exiting.load(Ordering::Acquire) || take_thread_intr(cur_slot) {
                    return EINTR;
                }
                let (Ok(home), Some(sig)) = (crate::browser_smp::homes().current(), WaitSignal::new()) else {
                    drop(st);
                    core::hint::spin_loop();
                    continue;
                };
                st.waiters.push(sig.clone());
                let seq = ev.seq.load(Ordering::SeqCst);
                drop(st);
                let _wg = register_slot_wait_signal(cur_slot, &sig);
                if is_thread_intr(cur_slot) {
                    continue;
                }
                let _ = home.wait(&sig.token, None, &mut || {
                    ev.seq.load(Ordering::SeqCst) == seq
                        && !proc_ref.exiting.load(Ordering::Acquire)
                        && !is_thread_intr(cur_slot)
                });
            }
        }
        DescKind::TimerFd(tf) => {
            if count < 8 {
                return EINVAL;
            }
            let Ok(env) = host_env() else { return EINVAL };
            loop {
                let mut st = tf.state.lock();
                if st.next_deadline_ns == 0 {
                    return if nonblock { EAGAIN } else { EINVAL };
                }
                let now = now_monotonic_ns(env);
                if now >= st.next_deadline_ns {
                    let expirations = if st.interval_ns > 0 {
                        let extra = (now - st.next_deadline_ns) / st.interval_ns;
                        st.next_deadline_ns = st.next_deadline_ns.saturating_add((extra + 1) * st.interval_ns);
                        extra + 1
                    } else {
                        st.next_deadline_ns = 0;
                        1
                    };
                    drop(st);
                    return write_user_pod(dst_addr, expirations).map_or(EFAULT, |_| 8);
                }
                if nonblock {
                    return EAGAIN;
                }
                let dl = st.next_deadline_ns;
                drop(st);
                if sleep_until_ns(proc_ref, cur_slot, env, dl) {
                    return EINTR;
                }
            }
        }
        DescKind::SignalFd => EAGAIN,
        DescKind::PipeWrite(_) | DescKind::Epoll(_) => EBADF,
    }
}

fn sys_write_desc(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    open: &Arc<OpenDesc>,
    src_addr: u64,
    count: usize,
    explicit_off: Option<u64>,
) -> i64 {
    if count == 0 {
        return 0;
    }
    if !user_addr_ok(src_addr, count) {
        return EFAULT;
    }
    let nonblock = (open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0;
    match &open.kind {
        DescKind::Console { is_stderr } => {
            let slice = unsafe { core::slice::from_raw_parts(src_addr as *const u8, count) };
            if *is_stderr {
                proc_ref.stderr_buf.lock().push("linux-stderr", slice);
            } else {
                proc_ref.stdout_buf.lock().push("linux-stdout", slice);
            }
            count as i64
        }
        DescKind::Virtual { kind: VirtualPath::DevNull | VirtualPath::DevZero, .. } => count as i64,
        DescKind::Regular(reg) => {
            if reg.is_dir {
                return EISDIR;
            }
            let Ok(backend) = get_backend() else { return EIO };
            let append = (open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
            let pos = if let Some(off) = explicit_off {
                WritePosition::At(off)
            } else if append {
                WritePosition::Append
            } else {
                WritePosition::At(reg.offset.load(Ordering::Acquire))
            };
            let take = count.min(4 * 1024 * 1024);
            let slice = match read_user_slice(src_addr, take) {
                Ok(s) => s,
                Err(e) => return e,
            };
            prefault_lazy_slice(slice);
            match backend.write(&reg.file.0, pos, slice) {
                Ok(res) => {
                    evict_shared_ro_for_file(backend, &reg.file.0);
                    if explicit_off.is_none() {
                        reg.offset.store(res.next, Ordering::Release);
                    }
                    res.bytes as i64
                }
                Err(e) => map_native_err(e),
            }
        }
        DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
            crate::linux_tmpfs::TmpfsNode::Dir(_) => EISDIR,
            crate::linux_tmpfs::TmpfsNode::File(f) => {
                let take = count.min(4 * 1024 * 1024);
                let slice = match read_user_slice(src_addr, take) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                prefault_lazy_slice(slice);
                let append = explicit_off.is_none()
                    && (open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
                let off = explicit_off.unwrap_or_else(|| tmp.offset.load(Ordering::Acquire));
                let now_ns = host_env().map_or(0, |e| {
                    let ts = now_wall_ts(e);
                    (ts.tv_sec.max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_add(ts.tv_nsec.max(0) as u64)
                });
                let (written, next_off) =
                    crate::linux_tmpfs::global().write_at(f, off, slice, append, now_ns);
                if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
                    evict_shared_ro_inode(f.ino | (1u64 << 63));
                }
                if explicit_off.is_none() {
                    tmp.offset.store(next_off, Ordering::Release);
                }
                written as i64
            }
            crate::linux_tmpfs::TmpfsNode::Symlink(_) => EINVAL,
        },
        DescKind::MemFd(mf) => {
            let slice = match read_user_slice(src_addr, count) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let mut data = mf.data.lock();
            let off = explicit_off.unwrap_or_else(|| mf.offset.load(Ordering::Acquire)) as usize;
            let end = off.saturating_add(slice.len());
            if end > data.len() {
                data.resize(end, 0);
            }
            data[off..end].copy_from_slice(slice);
            if explicit_off.is_none() {
                mf.offset.store(end as u64, Ordering::Release);
            }
            slice.len() as i64
        }
        DescKind::PipeWrite(pipe) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            let slice = match read_user_slice(src_addr, count) {
                Ok(s) => s,
                Err(e) => return e,
            };
            write_to_pipe(proc_ref, cur_slot, pipe, nonblock, slice)
        }
        DescKind::SocketPair { tx, .. } => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            let slice = unsafe { core::slice::from_raw_parts(src_addr as *const u8, count) };
            write_to_pipe(proc_ref, cur_slot, tx, nonblock, slice)
        }
        DescKind::NetTcp(sock) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            let slice = unsafe { core::slice::from_raw_parts(src_addr as *const u8, count) };
            net_tcp_send(proc_ref, sock, nonblock, slice)
        }
        DescKind::NetUdpDns(sock) => {
            if explicit_off.is_some() {
                return ESPIPE;
            }
            let slice = unsafe { core::slice::from_raw_parts(src_addr as *const u8, count) };
            net_udp_dns_send(sock, slice, None)
        }
        DescKind::EventFd(ev) => {
            if count < 8 {
                return EINVAL;
            }
            let Ok(add) = read_user_pod::<u64>(src_addr) else { return EFAULT };
            if add == u64::MAX {
                return EINVAL;
            }
            let tokens: Vec<Arc<WaitSignal>> = {
                let mut st = ev.state.lock();
                if add > (u64::MAX - 1).saturating_sub(st.counter) {
                    return EAGAIN;
                }
                st.counter += add;
                ev.seq.fetch_add(1, Ordering::SeqCst);
                st.waiters.drain(..).collect()
            };
            wake_wait_signals(tokens);
            8
        }
        _ => EBADF,
    }
}

fn sys_openat(proc_ref: &LinuxProcess, dir_num: i32, path_ptr: u64, flags: u32, mode: u32) -> i64 {
    let cloexec = (flags & O_CLOEXEC) != 0;
    // Support unnamed O_TMPFILE directly as an anonymous in-memory MemFd (fast, zero-unlink).
    if (flags & O_TMPFILE) == O_TMPFILE {
        let open = Arc::new(OpenDesc {
            kind: DescKind::MemFd(Arc::new(LinuxMemFd {
                data: spin::Mutex::new(Vec::new()),
                offset: AtomicU64::new(0),
            })),
            status_flags: AtomicU32::new(O_RDWR),
        });
        return proc_ref.alloc_desc(0, open, cloexec) as i64;
    }
    let raw_buf = match read_user_cstr_buf(path_ptr, 4096) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let norm_buf = match proc_ref.resolve_path_buf(dir_num, raw_buf) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let norm = norm_buf.as_str();

    if let Some(vpath) = classify_virtual_path(norm) {
        let cpu_count = crate::browser_smp::homes().cpu_count().clamp(1, 64) as u32;
        if let VirtualPath::SysCpuItemDir(c)
        | VirtualPath::SysCpuTopologyDir(c)
        | VirtualPath::SysCpuTopologyCoreId(c)
        | VirtualPath::SysCpuTopologyPackageId(c)
        | VirtualPath::SysCpuTopologyThreadSiblings(c)
        | VirtualPath::SysCpuTopologyCoreSiblings(c) = vpath
        {
            if c >= cpu_count {
                return ENOENT;
            }
        }
        if let VirtualPath::ProcSelfFd(target_num) = vpath {
            return match proc_ref.get_desc(target_num) {
                Ok(slot) => proc_ref.alloc_desc(0, slot.open, cloexec) as i64,
                Err(e) => e,
            };
        }
        if matches!(vpath, VirtualPath::DevTty) {
            let open = Arc::new(OpenDesc {
                kind: DescKind::Console { is_stderr: false },
                status_flags: AtomicU32::new(flags),
            });
            return proc_ref.alloc_desc(0, open, cloexec) as i64;
        }
        let data = proc_ref.build_virtual_bytes(&vpath);
        let open = Arc::new(OpenDesc {
            kind: DescKind::Virtual {
                kind: vpath,
                data,
                offset: AtomicU64::new(0),
            },
            status_flags: AtomicU32::new(flags),
        });
        return proc_ref.alloc_desc(0, open, cloexec) as i64;
    }

    if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
        let effective_mode = mode & !proc_ref.umask_val.load(Ordering::Relaxed);
        let now_ns = host_env().map_or(0, |e| {
            let ts = now_wall_ts(e);
            (ts.tv_sec.max(0) as u64)
                .saturating_mul(1_000_000_000)
                .saturating_add(ts.tv_nsec.max(0) as u64)
        });
        let node = match crate::linux_tmpfs::global().open(rel, flags, effective_mode, now_ns) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let open = Arc::new(OpenDesc {
            kind: DescKind::Tmpfs(OpenTmpfs {
                node,
                path: InlinePath::from_str(norm),
                offset: AtomicU64::new(0),
                dir_snap: spin::Mutex::new(None),
                dir_idx: AtomicUsize::new(0),
            }),
            status_flags: AtomicU32::new(flags & !O_CLOEXEC),
        });
        return proc_ref.alloc_desc(0, open, cloexec) as i64;
    }

    let Ok(backend) = get_backend() else { return EIO };
    let acc_bits = flags & O_ACCMODE;
    let access = match acc_bits {
        O_WRONLY => FileAccess::Write,
        O_RDWR => FileAccess::ReadWrite,
        _ => FileAccess::Read,
    };
    let effective_mode = mode & !proc_ref.umask_val.load(Ordering::Relaxed);
    let perms = CreationPermissions {
        owner: NativePermissions {
            read: (effective_mode & 0o400) != 0 || (flags & O_CREAT) == 0 || access.readable(),
            write: (effective_mode & 0o200) != 0 || access.writable(),
            execute: (effective_mode & 0o100) != 0,
        },
        group: NativePermissions {
            read: (effective_mode & 0o040) != 0,
            write: (effective_mode & 0o020) != 0,
            execute: (effective_mode & 0o010) != 0,
        },
        other: NativePermissions {
            read: (effective_mode & 0o004) != 0,
            write: (effective_mode & 0o002) != 0,
            execute: (effective_mode & 0o001) != 0,
        },
    };
    let opts = OpenOptions {
        access,
        create: (flags & O_CREAT) != 0,
        exclusive: (flags & O_EXCL) != 0,
        truncate: (flags & O_TRUNC) != 0,
        directory: (flags & O_DIRECTORY) != 0,
        follow_links: (flags & O_NOFOLLOW) == 0,
        permissions: perms,
    };
    let (file, actual_path) = match open_with_overlay(backend, &norm, opts) {
        Ok(v) => v,
        Err(e) => {
            if e != ENOENT && norm.starts_with("/native/linux/tmp/") {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-openat-err path={norm} flags={flags:#x} mode={mode:#o} err={e}"
                ));
            }
            return e;
        }
    };
    let is_dir = file
        .opened_is_dir()
        .unwrap_or_else(|| backend.file_kind(&file).map_or(false, |k| k == FileKind::Directory));
    if (flags & O_DIRECTORY) != 0 && !is_dir {
        return ENOTDIR;
    }
    let read_only = (flags & 3) == O_RDONLY && (flags & (O_CREAT | O_TRUNC | O_APPEND)) == 0;
    let open = Arc::new(OpenDesc {
        kind: DescKind::Regular(OpenRegular {
            file: SharedOwnedFile(file),
            path: actual_path,
            is_dir,
            read_only,
            shared_file: spin::Mutex::new(None),
            offset: AtomicU64::new(0),
            dir_snap: spin::Mutex::new(None),
            dir_idx: AtomicUsize::new(0),
        }),
        status_flags: AtomicU32::new(flags & !O_CLOEXEC),
    });
    proc_ref.alloc_desc(0, open, cloexec) as i64
}

fn stat_for_desc(proc_ref: &LinuxProcess, num: i32) -> Result<LinuxStat, i64> {
    let slot = proc_ref.get_desc(num)?;
    match &slot.open.kind {
        DescKind::StdinNull => Ok(synthetic_char_stat(10)),
        DescKind::Console { is_stderr } => Ok(synthetic_char_stat(if *is_stderr { 12 } else { 11 })),
        DescKind::PipeRead(_) | DescKind::PipeWrite(_) | DescKind::SocketPair { .. }
        | DescKind::NetTcp(_) | DescKind::NetUdpDns(_) => {
            Ok(synthetic_fifo_stat(20 + num as u64))
        }
        DescKind::EventFd(_) | DescKind::TimerFd(_) | DescKind::SignalFd | DescKind::Epoll(_) => {
            Ok(synthetic_char_stat(100 + num as u64))
        }
        DescKind::MemFd(mf) => Ok(synthetic_memfd_stat(200 + num as u64, mf.data.lock().len())),
        DescKind::Virtual { kind, data, .. } => match kind {
            VirtualPath::DevNull | VirtualPath::DevZero | VirtualPath::DevUrandom | VirtualPath::DevTty => {
                Ok(synthetic_char_stat(30))
            }
            VirtualPath::SysCpuDir
            | VirtualPath::SysCpuItemDir(_)
            | VirtualPath::SysCpuTopologyDir(_) => Ok(LinuxStat {
                st_dev: 2,
                st_ino: 45,
                st_nlink: 2,
                st_mode: S_IFDIR | 0o555,
                st_uid: LINUX_UID,
                st_gid: LINUX_GID,
                st_blksize: 4096,
                ..Default::default()
            }),
            _ => Ok(synthetic_virtual_reg_stat(40, data.len())),
        },
        DescKind::Regular(reg) => {
            let backend = get_backend()?;
            let m = backend.metadata(&reg.file.0).map_err(map_native_err)?;
            let mut st = native_meta_to_linux_stat(m);
            proc_ref.stabilize_stat_ino(reg.path.as_str(), &mut st);
            Ok(st)
        }
        DescKind::Tmpfs(tmp) => Ok(tmp.node.stat()),
    }
}

fn stat_for_at(proc_ref: &LinuxProcess, dir_num: i32, path_ptr: u64, at_flags: i32) -> Result<LinuxStat, i64> {
    if (at_flags & AT_EMPTY_PATH) != 0 {
        let empty = path_ptr == 0 || read_user_pod::<u8>(path_ptr).unwrap_or(1) == 0;
        if empty {
            return stat_for_desc(proc_ref, dir_num);
        }
    }
    let raw_buf = read_user_cstr_buf(path_ptr, 4096)?;
    if raw_buf.as_str().is_empty() && (at_flags & AT_EMPTY_PATH) != 0 {
        return stat_for_desc(proc_ref, dir_num);
    }
    let norm_buf = proc_ref.resolve_path_buf(dir_num, raw_buf)?;
    let norm = norm_buf.as_str();
    if let Some(vpath) = classify_virtual_path(norm) {
        let cpu_count = crate::browser_smp::homes().cpu_count().clamp(1, 64) as u32;
        if let VirtualPath::SysCpuItemDir(c)
        | VirtualPath::SysCpuTopologyDir(c)
        | VirtualPath::SysCpuTopologyCoreId(c)
        | VirtualPath::SysCpuTopologyPackageId(c)
        | VirtualPath::SysCpuTopologyThreadSiblings(c)
        | VirtualPath::SysCpuTopologyCoreSiblings(c) = vpath
        {
            if c >= cpu_count {
                return Err(ENOENT);
            }
        }
        return match vpath {
            VirtualPath::DevNull | VirtualPath::DevZero | VirtualPath::DevUrandom | VirtualPath::DevTty => {
                Ok(synthetic_char_stat(30))
            }
            VirtualPath::ProcSelfFd(n) => stat_for_desc(proc_ref, n),
            VirtualPath::SysCpuDir
            | VirtualPath::SysCpuItemDir(_)
            | VirtualPath::SysCpuTopologyDir(_) => Ok(LinuxStat {
                st_dev: 2,
                st_ino: 45,
                st_nlink: 2,
                st_mode: S_IFDIR | 0o555,
                st_uid: LINUX_UID,
                st_gid: LINUX_GID,
                st_blksize: 4096,
                ..Default::default()
            }),
            other => {
                let data = proc_ref.build_virtual_bytes(&other);
                Ok(synthetic_virtual_reg_stat(40, data.len()))
            }
        };
    }
    if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
        let follow = (at_flags & AT_SYMLINK_NOFOLLOW) == 0;
        return crate::linux_tmpfs::global().stat(rel, follow);
    }
    let backend = get_backend()?;
    let follow = (at_flags & AT_SYMLINK_NOFOLLOW) == 0;
    let m = path_metadata_with_overlay(backend, &norm, follow)?;
    let mut st = native_meta_to_linux_stat(m);
    proc_ref.stabilize_stat_ino(&norm, &mut st);
    Ok(st)
}

fn sys_getdents64(proc_ref: &LinuxProcess, num: i32, dirp: u64, count: usize) -> i64 {
    if count < 24 {
        return EINVAL;
    }
    if !user_addr_ok(dirp, count) {
        return EFAULT;
    }
    let slot = match proc_ref.get_desc(num) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if let DescKind::Virtual { kind, offset, .. } = &slot.open.kind {
        let cpus = crate::browser_smp::homes().cpu_count().clamp(1, 64);
        let entries: Vec<DirEntrySnap> = match kind {
            VirtualPath::SysCpuDir => {
                let mut v = Vec::with_capacity(cpus + 5);
                v.push(DirEntrySnap { ino: 45, d_type: DT_DIR, name: b".".to_vec() });
                v.push(DirEntrySnap { ino: 44, d_type: DT_DIR, name: b"..".to_vec() });
                v.push(DirEntrySnap { ino: 46, d_type: DT_REG, name: b"online".to_vec() });
                v.push(DirEntrySnap { ino: 47, d_type: DT_REG, name: b"possible".to_vec() });
                v.push(DirEntrySnap { ino: 48, d_type: DT_REG, name: b"present".to_vec() });
                for c in 0..cpus {
                    v.push(DirEntrySnap {
                        ino: 100 + c as u64,
                        d_type: DT_DIR,
                        name: format!("cpu{c}").into_bytes(),
                    });
                }
                v
            }
            VirtualPath::SysCpuItemDir(c) if (*c as usize) < cpus => vec![
                DirEntrySnap { ino: 100 + u64::from(*c), d_type: DT_DIR, name: b".".to_vec() },
                DirEntrySnap { ino: 45, d_type: DT_DIR, name: b"..".to_vec() },
                DirEntrySnap { ino: 200 + u64::from(*c), d_type: DT_DIR, name: b"topology".to_vec() },
            ],
            VirtualPath::SysCpuTopologyDir(c) if (*c as usize) < cpus => vec![
                DirEntrySnap { ino: 200 + u64::from(*c), d_type: DT_DIR, name: b".".to_vec() },
                DirEntrySnap { ino: 100 + u64::from(*c), d_type: DT_DIR, name: b"..".to_vec() },
                DirEntrySnap { ino: 300 + u64::from(*c), d_type: DT_REG, name: b"core_id".to_vec() },
                DirEntrySnap { ino: 400 + u64::from(*c), d_type: DT_REG, name: b"physical_package_id".to_vec() },
                DirEntrySnap { ino: 500 + u64::from(*c), d_type: DT_REG, name: b"thread_siblings_list".to_vec() },
                DirEntrySnap { ino: 600 + u64::from(*c), d_type: DT_REG, name: b"core_siblings_list".to_vec() },
            ],
            _ => return ENOTDIR,
        };
        let mut idx = offset.load(Ordering::Acquire) as usize;
        let mut written = 0usize;
        let out_slice = match user_slice_mut(dirp, count) {
            Ok(s) => s,
            Err(e) => return e,
        };
        while idx < entries.len() {
            let e = &entries[idx];
            match encode_dirent64(&mut out_slice[written..], e.ino, (idx + 1) as i64, e.d_type, &e.name) {
                Some(n) => {
                    written += n;
                    idx += 1;
                }
                None => {
                    if written == 0 {
                        return EINVAL;
                    }
                    break;
                }
            }
        }
        offset.store(idx as u64, Ordering::Release);
        return written as i64;
    }
    if let DescKind::Tmpfs(tmp) = &slot.open.kind {
        let crate::linux_tmpfs::TmpfsNode::Dir(ref dir) = *tmp.node else {
            return ENOTDIR;
        };
        let mut snap_guard = tmp.dir_snap.lock();
        if snap_guard.is_none() {
            let raw_entries = crate::linux_tmpfs::Tmpfs::readdir(dir);
            let entries = raw_entries
                .into_iter()
                .map(|(ino, d_type, name)| DirEntrySnap {
                    ino,
                    d_type,
                    name: name.into_bytes(),
                })
                .collect();
            *snap_guard = Some(entries);
        }
        let entries = snap_guard.as_ref().unwrap();
        let mut idx = tmp.dir_idx.load(Ordering::Acquire);
        let mut written = 0usize;
        let out_slice = match user_slice_mut(dirp, count) {
            Ok(s) => s,
            Err(e) => return e,
        };
        while idx < entries.len() {
            let e = &entries[idx];
            match encode_dirent64(&mut out_slice[written..], e.ino, (idx + 1) as i64, e.d_type, &e.name) {
                Some(n) => {
                    written += n;
                    idx += 1;
                }
                None => {
                    if written == 0 {
                        return EINVAL;
                    }
                    break;
                }
            }
        }
        tmp.dir_idx.store(idx, Ordering::Release);
        return written as i64;
    }
    let DescKind::Regular(reg) = &slot.open.kind else {
        return ENOTDIR;
    };
    if !reg.is_dir {
        return ENOTDIR;
    }
    let mut snap_guard = reg.dir_snap.lock();
    if snap_guard.is_none() {
        let cached = reg
            .file
            .0
            .opened_inode()
            .filter(|&ino| {
                !crate::file_cache::is_virtual_inode(ino)
                    && !crate::vfs_cache::has_virtual_children(crate::file_cache::ROOT_MOUNT, ino)
            })
            .and_then(|ino| crate::vfs_cache::get_dir(crate::file_cache::ROOT_MOUNT, ino));
        if let Some(arc) = cached {
            *snap_guard = Some(RegularDirSnap::Cached(arc));
        } else {
            let Ok(backend) = get_backend() else { return EIO };
            let snap = match backend.snapshot_directory(&reg.file.0) {
                Ok(s) => s,
                Err(e) => return map_native_err(e),
            };
            let after_cached = reg
                .file
                .0
                .opened_inode()
                .and_then(|ino| crate::vfs_cache::get_dir(crate::file_cache::ROOT_MOUNT, ino));
            if let Some(arc) = after_cached {
                *snap_guard = Some(RegularDirSnap::Cached(arc));
            } else {
                let mut entries = Vec::with_capacity(snap.len());
                for i in 0..snap.len() {
                    if let Some(e) = snap.entry(i) {
                        let d_type = match e.kind {
                            FileKind::Regular => DT_REG,
                            FileKind::Directory => DT_DIR,
                            FileKind::Symlink => DT_LNK,
                            FileKind::Diagnostic | FileKind::Null => DT_CHR,
                        };
                        entries.push(DirEntrySnap {
                            ino: e.object.max(1),
                            d_type,
                            name: e.name.to_vec(),
                        });
                    }
                }
                *snap_guard = Some(RegularDirSnap::Fallback(entries));
            }
        }
    }
    let snap = snap_guard.as_ref().unwrap();
    let mut idx = reg.dir_idx.load(Ordering::Acquire);
    let mut written = 0usize;
    let out_slice = match user_slice_mut(dirp, count) {
        Ok(s) => s,
        Err(e) => return e,
    };
    match snap {
        RegularDirSnap::Cached(entries) => {
            while idx < entries.len() {
                let e = &entries[idx];
                let d_type = match e.kind {
                    crate::vfs_cache::EntryKind::Regular => DT_REG,
                    crate::vfs_cache::EntryKind::Directory => DT_DIR,
                    crate::vfs_cache::EntryKind::Symlink => DT_LNK,
                };
                match encode_dirent64(
                    &mut out_slice[written..],
                    u64::from(e.inode.max(1)),
                    (idx + 1) as i64,
                    d_type,
                    e.name.as_bytes(),
                ) {
                    Some(n) => {
                        written += n;
                        idx += 1;
                    }
                    None => {
                        if written == 0 {
                            return EINVAL;
                        }
                        break;
                    }
                }
            }
        }
        RegularDirSnap::Fallback(entries) => {
            while idx < entries.len() {
                let e = &entries[idx];
                match encode_dirent64(&mut out_slice[written..], e.ino, (idx + 1) as i64, e.d_type, &e.name) {
                    Some(n) => {
                        written += n;
                        idx += 1;
                    }
                    None => {
                        if written == 0 {
                            return EINVAL;
                        }
                        break;
                    }
                }
            }
        }
    }
    reg.dir_idx.store(idx, Ordering::Release);
    written as i64
}

fn read_file_exact_at(
    backend: &Backend,
    reg: &OpenRegular,
    offset: u64,
    len: usize,
) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut done = 0usize;
    while done < len {
        match backend.read_at(&reg.file.0, offset + done as u64, &mut buf[done..]) {
            Ok(0) => return None,
            Ok(n) => done += n,
            Err(_) => return None,
        }
    }
    Some(buf)
}

struct LibcSymCacheEntry {
    path: String,
    environ_vaddr: Option<u64>,
    fork_pair: Option<(u64, u64)>,
}

static LIBC_SYM_CACHE: spin::Mutex<Option<LibcSymCacheEntry>> = spin::Mutex::new(None);

fn maybe_record_libc_environ(
    proc_ref: &LinuxProcess,
    backend: &Backend,
    reg: &OpenRegular,
    mapped_base: u64,
    skip_fork_redirect: bool,
) {
    if !reg.path.as_str().contains("/libc.so") {
        return;
    }
    let cached = {
        let g = LIBC_SYM_CACHE.lock();
        g.as_ref()
            .filter(|e| e.path == reg.path.as_str())
            .map(|e| (e.environ_vaddr, e.fork_pair))
    };
    let (environ_vaddr, fork_pair) = if let Some(hit) = cached {
        hit
    } else {
        let Some(ehdr) = read_file_exact_at(backend, reg, 0, 64) else {
            return;
        };
        let Some(info) = parse_section_table_info(&ehdr) else {
            return;
        };
        let sh_bytes = usize::from(info.e_shentsize).saturating_mul(usize::from(info.e_shnum));
        if sh_bytes == 0 || sh_bytes > 256 * 1024 {
            return;
        }
        let Some(shdrs) = read_file_exact_at(backend, reg, info.e_shoff, sh_bytes) else {
            return;
        };
        let Some(locs) = find_dynsym_sections(&shdrs, info) else {
            return;
        };
        let sym_len = usize::try_from(locs.sym_size).ok().filter(|&n| n <= 1024 * 1024);
        let str_len = usize::try_from(locs.str_size).ok().filter(|&n| n <= 1024 * 1024);
        let (Some(sym_len), Some(str_len)) = (sym_len, str_len) else {
            return;
        };
        let Some(dynsym) = read_file_exact_at(backend, reg, locs.sym_off, sym_len) else {
            return;
        };
        let Some(dynstr) = read_file_exact_at(backend, reg, locs.str_off, str_len) else {
            return;
        };
        let env_v = find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"__environ");
        let fork_v =
            find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"__fork")
                .or_else(|| find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"fork"));
        let raw_fork_v =
            find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"_Fork");
        let fpair = match (fork_v, raw_fork_v) {
            (Some(fv), Some(rfv)) if fv != rfv => Some((fv, rfv)),
            _ => None,
        };
        *LIBC_SYM_CACHE.lock() = Some(LibcSymCacheEntry {
            path: reg.path.to_string_owned(),
            environ_vaddr: env_v,
            fork_pair: fpair,
        });
        (env_v, fpair)
    };
    if let Some(vaddr) = environ_vaddr {
        if let Some(runtime_addr) = mapped_base.checked_add(vaddr) {
            let mut addrs = proc_ref.environ_addrs.lock();
            if !addrs.contains(&runtime_addr) {
                addrs.push(runtime_addr);
            }
        }
    }
    if !skip_fork_redirect {
        if let Some((fv, rfv)) = fork_pair {
            if let (Some(f_va), Some(rf_va)) = (mapped_base.checked_add(fv), mapped_base.checked_add(rfv)) {
                if f_va != rf_va {
                    *proc_ref.libc_fork_redirect.lock() = Some((f_va, rf_va));
                }
            }
        }
    }
}

fn flush_shared_ranges(ranges: &[(u64, u64, u64, SharedBacking)]) -> Result<(), i64> {
    if ranges.is_empty() {
        return Ok(());
    }
    let Ok(backend) = get_backend() else {
        return Err(EIO);
    };
    for (va_lo, va_hi, region_base, backing) in ranges {
        let len = va_hi.saturating_sub(*va_lo);
        if len == 0 {
            continue;
        }
        match backing {
            SharedBacking::Regular { file, file_offset, .. } => {
                let Some(file) = file.as_regular() else {
                    continue;
                };
                if file.is_dir {
                    continue;
                }
                let file_size = backend
                    .metadata(&file.file.0)
                    .map(|m| m.length)
                    .map_err(map_native_err)?;
                let f_start = file_offset.saturating_add(va_lo.saturating_sub(*region_base));
                if f_start >= file_size {
                    continue;
                }
                let total = len.min(file_size - f_start);
                let mut done = 0u64;
                while done < total {
                    let take = (total - done).min(4 * 1024 * 1024) as usize;
                    let slice = read_user_slice(va_lo.saturating_add(done), take)?;
                    let res = backend
                        .write(&file.file.0, WritePosition::At(f_start + done), slice)
                        .map_err(map_native_err)?;
                    if res.bytes == 0 {
                        break;
                    }
                    done = done.saturating_add(res.bytes as u64);
                }
            }
            SharedBacking::MemFd { memfd, file_offset, .. } => {
                let mut data = memfd.data.lock();
                let f_start = file_offset.saturating_add(va_lo.saturating_sub(*region_base)) as usize;
                if f_start >= data.len() {
                    continue;
                }
                let total = (len as usize).min(data.len() - f_start);
                let slice = read_user_slice(*va_lo, total)?;
                data[f_start..f_start + total].copy_from_slice(slice);
            }
            SharedBacking::Tmpfs { file, file_offset, .. } => {
                let file_len = file.len();
                let f_start = file_offset.saturating_add(va_lo.saturating_sub(*region_base));
                if f_start >= file_len {
                    continue;
                }
                let total = len.min(file_len - f_start) as usize;
                let slice = read_user_slice(*va_lo, total)?;
                let now_ns = host_env().map_or(0, |e| {
                    let ts = now_wall_ts(e);
                    (ts.tv_sec.max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_add(ts.tv_nsec.max(0) as u64)
                });
                let _ = crate::linux_tmpfs::global().write_at(file, f_start, slice, false, now_ns);
            }
        }
    }
    Ok(())
}

/// Attach a cross-process `SharedRoMapping` to `proc_ref`'s VM only if that VA
/// is not already attached to this process (POSIX requires two `mmap()` calls
/// in the same process to yield distinct addresses so unmapping one cannot
/// release the other's reference under a sibling thread).
#[inline]
fn attach_shared_ro_unique(proc_ref: &LinuxProcess, mapping: Arc<SharedRoMapping>) -> Option<i64> {
    let base = mapping.base;
    let end = base + mapping.len;
    let vm_arc = proc_ref.current_vm();
    let mut vm = vm_arc.write();
    if vm.shared_ro_regions.iter().any(|(s, e, _)| *s < end && *e > base) {
        return None;
    }
    vm.shared_ro_regions.push((base, end, mapping));
    Some(base as i64)
}

fn try_shared_ro_mmap(
    env: &HostEnv,
    proc_ref: &LinuxProcess,
    reg: &OpenRegular,
    offset: u64,
    aligned_len: u64,
) -> Option<i64> {
    if aligned_len > VA_CACHE_HUGE_ENTRY_MAX || reg.is_dir {
        return None;
    }
    let backend = get_backend().ok()?;
    let meta = backend.metadata(&reg.file.0).ok()?;
    let key = SharedRoKey {
        ino: meta.object.max(1),
        file_len: meta.length,
        mtime_sec: meta.modified.seconds,
        mtime_nsec: meta.modified.nanos,
        offset,
        aligned_len,
    };

    // Fast path: concurrent lock-free reader hit (0 alloc, 0 zero, 0 copy, 0 PTE write, 0 shootdown).
    if let Some(existing) = shared_ro_shard(key.ino).read().get(&key).cloned() {
        return attach_shared_ro_unique(proc_ref, existing);
    }

    // Cache miss: skip ELF ET_DYN shared libraries at offset 0 because ld.so immediately
    // overlays their .text/.data segments in-place with MAP_FIXED. Check SHARED_FILE_BACKINGS
    // first to avoid an ext4 read_at() on every hot .so load (libc.so, libLLVM.so, elf_so_load_32m).
    if offset == 0 && meta.length >= 20 {
        let sf_key = SharedFileKey {
            ino: key.ino,
            file_len: key.file_len,
            mtime_sec: key.mtime_sec,
            mtime_nsec: key.mtime_nsec,
        };
        let mut hdr = [0u8; 20];
        let mut got_hdr = false;
        let mut cached_sf: Option<Arc<SharedFileBacking>> = None;
        if let Some(sf) = shared_file_shard(sf_key.ino).read().get(&sf_key) {
            sf.copy_range(0, &mut hdr);
            got_hdr = true;
            cached_sf = Some(sf.clone());
        }
        if !got_hdr {
            if let Ok(n) = backend.read_at(&reg.file.0, 0, &mut hdr) {
                got_hdr = n >= 18;
            }
        }
        if got_hdr && &hdr[0..4] == b"\x7fELF" {
            let e_type = u16::from_le_bytes([hdr[16], hdr[17]]);
            if e_type == 3 {
                if reg.read_only {
                    if let Some(sf) = cached_sf {
                        *reg.shared_file.lock() = Some(Some(sf));
                    }
                }
                return None;
            }
        }
    }

    // Deduplicate concurrent cold loads of the exact same `.rlib` / read-only file
    // across parallel compiler workers (e.g. 16 `rustc`s mapping `libcore.rlib`).
    let _load_slot = SharedRoLoadSlot::new(key);
    let _load_guard = _load_slot.lock();
    if let Some(existing) = shared_ro_shard(key.ino).read().get(&key).cloned() {
        drop(_load_guard);
        drop(_load_slot);
        return attach_shared_ro_unique(proc_ref, existing);
    }

    let align = if aligned_len >= HUGEPAGE_BYTES {
        HUGEPAGE_BYTES
    } else {
        PAGE_BYTES
    };
    let res = env
        .host
        .reserve_owned(aligned_len, align)
        .or_else(|_| {
            let _ = reclaim_memory_on_pressure(env);
            env.host.reserve_owned(aligned_len, align)
        })
        .ok()?;
    let mut region = VmRegion::new(res, false);
    let allow_huge = aligned_len >= HUGEPAGE_BYTES;
    if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, false) {
        if e == ENOMEM && reclaim_memory_on_pressure(env) > 0 {
            if region.ensure_committed_mode(env, 0, aligned_len, allow_huge, false).is_err() {
                retire_region(env, region);
                return None;
            }
        } else {
            retire_region(env, region);
            return None;
        }
    }

    let base = region.base;
    let dst = match user_slice_mut(base, aligned_len as usize) {
        Ok(s) => s,
        Err(_) => {
            retire_region(env, region);
            return None;
        }
    };
    let mut done = 0usize;
    while done < dst.len() {
        match backend.read_at(&reg.file.0, offset + done as u64, &mut dst[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(_) => {
                retire_region(env, region);
                return None;
            }
        }
    }
    if done < dst.len() {
        dst[done..].fill(0);
    }

    // Brand-new VA not yet published to any other CPU: local-only TLB flush suffices.
    let local_mask = crate::arch::runtime::current_cpu_index()
        .map(|c| 1u64 << c)
        .unwrap_or(u64::MAX);
    if env
        .host
        .protect_reserved_masked(&mut region.res, 0, aligned_len, ReservationAccess::ReadOnly, local_mask)
        .is_err()
    {
        retire_region(env, region);
        return None;
    }

    let mapping = Arc::new(SharedRoMapping {
        base,
        len: aligned_len,
        res: spin::Mutex::new(Some(region.res)),
    });
    let chosen = if va_cache_has_headroom(env, aligned_len) {
        let mut evicted: Vec<Arc<SharedRoMapping>> = Vec::new();
        let shard_cap = (SHARED_RO_MAX_ENTRIES / SHARED_RO_SHARDS).max(32);
        let result = {
            let mut map = shared_ro_shard(key.ino).write();
            if let Some(prev) = map.get(&key) {
                evicted.push(mapping);
                prev.clone()
            } else {
                if map.len() >= shard_cap {
                    let stale: Vec<SharedRoKey> = map
                        .iter()
                        .filter_map(|(&k, v)| (Arc::strong_count(v) == 1).then_some(k))
                        .collect();
                    let mut removed = 0usize;
                    for k in stale {
                        if let Some(v) = map.remove(&k) {
                            evicted.push(v);
                            removed += 1;
                        }
                    }
                    if removed > 0 {
                        SHARED_RO_COUNT.fetch_sub(removed, Ordering::Relaxed);
                    }
                }
                map.insert(key, mapping.clone());
                SHARED_RO_COUNT.fetch_add(1, Ordering::Relaxed);
                mapping
            }
        };
        drop(_load_guard);
        drop(_load_slot);
        drop_shared_ro_batch(env, evicted);
        result
    } else {
        drop(_load_guard);
        drop(_load_slot);
        mapping
    };

    attach_shared_ro_unique(proc_ref, chosen)
}

fn try_shared_ro_mmap_tmpfs(
    env: &HostEnv,
    proc_ref: &LinuxProcess,
    file: &Arc<crate::linux_tmpfs::TmpfsFile>,
    offset: u64,
    aligned_len: u64,
) -> Option<i64> {
    if aligned_len < 64 * 1024 || aligned_len > VA_CACHE_HUGE_ENTRY_MAX {
        return None;
    }
    let file_len = file.len();
    let cgen = file.content_gen.load(Ordering::Acquire);
    let key = SharedRoKey {
        ino: file.ino | (1u64 << 63),
        file_len,
        mtime_sec: cgen as i64,
        mtime_nsec: 0,
        offset,
        aligned_len,
    };
    if let Some(existing) = shared_ro_shard(key.ino).read().get(&key).cloned() {
        return attach_shared_ro_unique(proc_ref, existing);
    }
    // Only promote tmpfs files into cross-process SHARED_RO_MAPPINGS once mapped at
    // least twice: single-use build artifacts (.rcgu.o) stay local without polluting
    // global SAS VA space, while shared .rlib/.rmeta archives promote automatically.
    if file.mmap_count.fetch_add(1, Ordering::Relaxed) == 0 {
        return None;
    }
    // Skip ELF ET_DYN libraries in /tmp (ld.so overlays them with MAP_FIXED).
    if offset == 0 && file_len >= 20 {
        let mut hdr = [0u8; 20];
        let n = crate::linux_tmpfs::Tmpfs::read_at(file, 0, &mut hdr);
        if n >= 18 && &hdr[0..4] == b"\x7fELF" && u16::from_le_bytes([hdr[16], hdr[17]]) == 3 {
            return None;
        }
    }
    let _load_slot = SharedRoLoadSlot::new(key);
    let _load_guard = _load_slot.lock();
    if let Some(existing) = shared_ro_shard(key.ino).read().get(&key).cloned() {
        drop(_load_guard);
        drop(_load_slot);
        return attach_shared_ro_unique(proc_ref, existing);
    }
    let align = if aligned_len >= HUGEPAGE_BYTES {
        HUGEPAGE_BYTES
    } else {
        PAGE_BYTES
    };
    let res = env
        .host
        .reserve_owned(aligned_len, align)
        .or_else(|_| {
            let _ = reclaim_memory_on_pressure(env);
            env.host.reserve_owned(aligned_len, align)
        })
        .ok()?;
    let mut region = VmRegion::new(res, false);
    let allow_huge = aligned_len >= HUGEPAGE_BYTES;
    if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, false) {
        if e == ENOMEM && reclaim_memory_on_pressure(env) > 0 {
            if region.ensure_committed_mode(env, 0, aligned_len, allow_huge, false).is_err() {
                retire_region(env, region);
                return None;
            }
        } else {
            retire_region(env, region);
            return None;
        }
    }
    let base = region.base;
    let dst = match user_slice_mut(base, aligned_len as usize) {
        Ok(s) => s,
        Err(_) => {
            retire_region(env, region);
            return None;
        }
    };
    let done = crate::linux_tmpfs::Tmpfs::read_at(file, offset, dst);
    if done < dst.len() {
        dst[done..].fill(0);
    }
    // Re-check content_gen after read so we never cache a torn write.
    if file.content_gen.load(Ordering::Acquire) != cgen {
        retire_region(env, region);
        return None;
    }
    let local_mask = crate::arch::runtime::current_cpu_index()
        .map(|c| 1u64 << c)
        .unwrap_or(u64::MAX);
    if env
        .host
        .protect_reserved_masked(&mut region.res, 0, aligned_len, ReservationAccess::ReadOnly, local_mask)
        .is_err()
    {
        retire_region(env, region);
        return None;
    }
    let mapping = Arc::new(SharedRoMapping {
        base,
        len: aligned_len,
        res: spin::Mutex::new(Some(region.res)),
    });
    let chosen = if va_cache_has_headroom(env, aligned_len) {
        let mut evicted: Vec<Arc<SharedRoMapping>> = Vec::new();
        let shard_cap = (SHARED_RO_MAX_ENTRIES / SHARED_RO_SHARDS).max(32);
        let result = {
            let mut map = shared_ro_shard(key.ino).write();
            if let Some(prev) = map.get(&key) {
                evicted.push(mapping);
                prev.clone()
            } else {
                if map.len() >= shard_cap {
                    let stale: Vec<SharedRoKey> = map
                        .iter()
                        .filter_map(|(&k, v)| (Arc::strong_count(v) == 1).then_some(k))
                        .collect();
                    let mut removed = 0usize;
                    for k in stale {
                        if let Some(v) = map.remove(&k) {
                            evicted.push(v);
                            removed += 1;
                        }
                    }
                    if removed > 0 {
                        SHARED_RO_COUNT.fetch_sub(removed, Ordering::Relaxed);
                    }
                }
                map.insert(key, mapping.clone());
                SHARED_RO_COUNT.fetch_add(1, Ordering::Relaxed);
                mapping
            }
        };
        drop(_load_guard);
        drop(_load_slot);
        drop_shared_ro_batch(env, evicted);
        result
    } else {
        drop(_load_guard);
        drop(_load_slot);
        mapping
    };
    attach_shared_ro_unique(proc_ref, chosen)
}

fn sys_mmap(
    proc_ref: &LinuxProcess,
    addr: u64,
    length: u64,
    prot: u32,
    flags: u32,
    num: i32,
    offset: u64,
) -> i64 {
    if length == 0 || (offset & (PAGE_BYTES - 1)) != 0 {
        return EINVAL;
    }
    let Ok(env) = host_env() else { return ENOMEM };
    let aligned_len = match align_up(length, PAGE_BYTES) {
        Some(v) => v,
        None => return ENOMEM,
    };
    let fixed = (flags & (MAP_FIXED | MAP_FIXED_NOREPLACE)) != 0;
    let anon = (flags & MAP_ANONYMOUS) != 0;

    enum MmapBacking {
        None,
        Regular(Arc<OpenDesc>),
        Tmpfs(Arc<crate::linux_tmpfs::TmpfsFile>),
        MemFd(Arc<LinuxMemFd>),
    }
    let (backing, open_status_flags) = if !anon {
        let slot = match proc_ref.get_desc(num) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let st_flags = slot.open.status_flags.load(Ordering::Relaxed);
        let b = match &slot.open.kind {
            DescKind::Regular(_) => MmapBacking::Regular(slot.open.clone()),
            DescKind::Tmpfs(t) => match t.node.as_ref() {
                crate::linux_tmpfs::TmpfsNode::File(f) => MmapBacking::Tmpfs(f.clone()),
                _ => return ENODEV,
            },
            DescKind::MemFd(m) => MmapBacking::MemFd(m.clone()),
            _ => return ENODEV,
        };
        (b, st_flags)
    } else {
        (MmapBacking::None, 0)
    };

    // Stage 2/4c: cross-process zero-copy RO file mapping cache in SAS (ext4 + tmpfs .rmeta/.rlib).
    if !fixed
        && !anon
        && prot == PROT_READ
        && ((flags & MAP_SHARED) == 0 || (open_status_flags & O_ACCMODE) == O_RDONLY)
    {
        match backing {
            MmapBacking::Regular(ref desc) => {
                if let Some(reg) = desc.as_regular() {
                    if let Some(mapped) = try_shared_ro_mmap(env, proc_ref, reg, offset, aligned_len) {
                        return mapped;
                    }
                }
            }
            MmapBacking::Tmpfs(ref f) => {
                if let Some(mapped) = try_shared_ro_mmap_tmpfs(env, proc_ref, f, offset, aligned_len) {
                    return mapped;
                }
            }
            _ => {}
        }
    }

    let regular_ino: Option<u64> = match &backing {
        MmapBacking::Regular(r) => Some(Arc::as_ptr(r) as u64),
        MmapBacking::Tmpfs(f) => Some(f.ino | (1u64 << 63)),
        _ => None,
    };
    let mmap_t0 = env.host.now_ns();
    prof_add(PROF_MMAP_CALLS, 1);
    // Stage 4/5: pre-resolve immutable SharedFileBacking for MAP_PRIVATE regular & tmpfs files >= 16 KiB
    // (covers libLLVM.so, librustc_driver.so, libc.so, proc-macro .so in /tmp, elf_so_load_32m) outside vm lock.
    let sf_t0 = env.host.now_ns();
    let shared_file: Option<Arc<SharedFileBacking>> = if !anon
        && (flags & MAP_SHARED) == 0
        && prot != PROT_NONE
        && is_supported()
    {
        match &backing {
            MmapBacking::Regular(desc) => {
                if let Some(reg) = desc.as_regular() {
                    if reg.read_only {
                        let cached = reg.shared_file.lock().clone();
                        if let Some(opt) = cached {
                            opt
                        } else if let Ok(backend) = get_backend() {
                            let loaded = backend
                                .metadata(&reg.file.0)
                                .ok()
                                .and_then(|meta| get_or_load_shared_file_backing(env, backend, reg.path.as_str(), &reg.file.0, &meta));
                            *reg.shared_file.lock() = Some(loaded.clone());
                            loaded
                        } else {
                            None
                        }
                    } else if let Ok(backend) = get_backend() {
                        backend
                            .metadata(&reg.file.0)
                            .ok()
                            .and_then(|meta| get_or_load_shared_file_backing(env, backend, reg.path.as_str(), &reg.file.0, &meta))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            MmapBacking::Tmpfs(file) => get_or_load_shared_file_backing_tmpfs(env, file),
            _ => None,
        }
    } else {
        None
    };
    prof_add(PROF_MMAP_SF_LOAD_NS, env.host.now_ns().saturating_sub(sf_t0));
    let shared_writable: Option<SharedBacking> =
        if !anon && (flags & MAP_SHARED) != 0 && (prot & PROT_WRITE) != 0 {
            match &backing {
                MmapBacking::Regular(r) => Some(SharedBacking::Regular {
                    file: r.clone(),
                    file_offset: offset,
                    mapped_len: length,
                }),
                MmapBacking::Tmpfs(f) => Some(SharedBacking::Tmpfs {
                    file: f.clone(),
                    file_offset: offset,
                    mapped_len: length,
                }),
                MmapBacking::MemFd(m) => Some(SharedBacking::MemFd {
                    memfd: m.clone(),
                    file_offset: offset,
                    mapped_len: length,
                }),
                MmapBacking::None => None,
            }
        } else {
            None
        };
    let mut skip_backing_read = false;
    let mut already_exec_protected = false;

    let vm_arc = proc_ref.current_vm();
    let mapped_va: u64 = {
        let mut vm = vm_arc.write();
        let used_cpus = vm.used_cpus.clone();
        if fixed && (addr & (PAGE_BYTES - 1)) != 0 {
            return EINVAL;
        }
        if fixed {
            if let Some(idx) = vm.find_containing_idx(addr, aligned_len) {
                let region = &mut vm.regions[idx];
                let off = addr - region.base;
                let same_file_reuse = prot != PROT_NONE
                    && regular_ino.is_some()
                    && region.source_file.is_some_and(|(src_ino, src_off)| {
                        Some(src_ino) == regular_ino && src_off.checked_add(off) == Some(offset)
                    })
                    && is_interval_covered(&region.committed, off, off + aligned_len);
                if prot != PROT_NONE && shared_file.is_some() {
                    // Stage 4 demand-paged MAP_FIXED file overlay (.text RX, .rodata RO, .data RW):
                    // O(1) metadata update when target range is uncommitted; if any subrange was
                    // already faulted in, decommit only those committed pages first (or reuse in-place
                    // if matching RO/RX offset).
                    let sf = shared_file.as_ref().unwrap();
                    let access = prot_to_access(prot);
                    let any_committed = region
                        .committed
                        .iter()
                        .any(|&(cs, ce)| ce > off && cs < off + aligned_len);
                    if !any_committed {
                        region.source_file = None;
                        region.add_lazy_file_slice(off, off + aligned_len, sf.clone(), offset, access);
                        skip_backing_read = true;
                        if access == ReservationAccess::ReadExecute {
                            already_exec_protected = true;
                        }
                    } else if same_file_reuse && (prot & PROT_WRITE) == 0 {
                        region.update_lazy_file_access(off, off + aligned_len, access);
                        skip_backing_read = true;
                    } else {
                        region.source_file = None;
                        if region.decommit_range_dynamic(env, off, off + aligned_len, &used_cpus).is_err() {
                            return ENOMEM;
                        }
                        region.add_lazy_file_slice(off, off + aligned_len, sf.clone(), offset, access);
                        skip_backing_read = true;
                        if access == ReservationAccess::ReadExecute {
                            already_exec_protected = true;
                        }
                    }
                } else if same_file_reuse {
                    skip_backing_read = true;
                    if (prot & PROT_WRITE) != 0 {
                        // Userland will relocate/write this slice; materialize private RW if shared.
                        region.source_file = None;
                        if region.has_shared_overlap(off, off + aligned_len) {
                            if region.materialize_private_rw(env, off, off + aligned_len, &used_cpus).is_err() {
                                return ENOMEM;
                            }
                        } else if !is_interval_covered(&region.rw_ranges, off, off + aligned_len) {
                            if env
                                .host
                                .protect_reserved_dynamic(&mut region.res, off, aligned_len, ReservationAccess::ReadWrite, &used_cpus)
                                .is_err()
                            {
                                return ENOMEM;
                            }
                            merge_interval(&mut region.rw_ranges, off, off + aligned_len);
                        }
                    }
                } else if prot != PROT_NONE
                    && anon
                    && (flags & MAP_SHARED) == 0
                    && (prot & PROT_EXEC) == 0
                    && aligned_len >= HUGEPAGE_BYTES
                    && is_supported()
                    && matches!(backing, MmapBacking::None)
                {
                    // Lazy demand-paged MAP_FIXED|MAP_ANONYMOUS commit (e.g. jemalloc /
                    // allocator arena commits over PROT_NONE reservations): decommit any
                    // prior committed subranges and arm lazy demand paging in O(1) instead
                    // of eagerly allocating and zeroing hundreds of MiB under vm.write().
                    region.source_file = None;
                    let any_committed = region
                        .committed
                        .iter()
                        .any(|&(cs, ce)| ce > off && cs < off + aligned_len);
                    if any_committed {
                        if region.decommit_range_dynamic(env, off, off + aligned_len, &used_cpus).is_err() {
                            return ENOMEM;
                        }
                    }
                    region.add_lazy_range(off, off + aligned_len);
                    skip_backing_read = true;
                } else if prot != PROT_NONE {
                    region.source_file = None;
                    if region.has_shared_overlap(off, off + aligned_len) {
                        if region.decommit_range_dynamic(env, off, off + aligned_len, &used_cpus).is_err() {
                            return ENOMEM;
                        }
                    }
                    region.clear_lazy_range(off, off + aligned_len);
                    let zero_before = matches!(backing, MmapBacking::None | MmapBacking::MemFd(_));
                    let allow_huge = aligned_len >= HUGEPAGE_BYTES;
                    if let Err(e) = region.ensure_committed_mode(env, off, aligned_len, allow_huge, zero_before) {
                        if e == ENOMEM {
                            let freed = vm
                                .drain_va_caches(env)
                                .saturating_add(reclaim_memory_on_pressure(env));
                            let region = &mut vm.regions[idx];
                            if freed == 0
                                || region
                                    .ensure_committed_mode(env, off, aligned_len, allow_huge, zero_before)
                                    .is_err()
                            {
                                return ENOMEM;
                            }
                        } else {
                            return e;
                        }
                    }
                    let region = &mut vm.regions[idx];
                    if !is_interval_covered(&region.rw_ranges, off, off + aligned_len) {
                        if env
                            .host
                            .protect_reserved_dynamic(&mut region.res, off, aligned_len, ReservationAccess::ReadWrite, &used_cpus)
                            .is_err()
                        {
                            return ENOMEM;
                        }
                        merge_interval(&mut region.rw_ranges, off, off + aligned_len);
                    }
                    if zero_before {
                        let _ = zero_user_bytes(addr, aligned_len as usize);
                    }
                } else {
                    region.source_file = None;
                    region.clear_lazy_range(off, off + aligned_len);
                    if anon && is_supported() {
                        // MAP_FIXED|MAP_ANONYMOUS|PROT_NONE (allocator decommit): release
                        // committed physical frames back to the frame pool cleanly.
                        let any_committed = region
                            .committed
                            .iter()
                            .any(|&(cs, ce)| ce > off && cs < off + aligned_len);
                        if any_committed {
                            if region.decommit_range_dynamic(env, off, off + aligned_len, &used_cpus).is_err() {
                                return ENOMEM;
                            }
                        }
                    } else {
                        let committed_copy = region.committed.clone();
                        for (cs, ce) in committed_copy {
                            let os = cs.max(off);
                            let oe = ce.min(off + aligned_len);
                            if os < oe {
                                let _ = env.host.protect_reserved_dynamic(
                                    &mut region.res,
                                    os,
                                    oe - os,
                                    ReservationAccess::NoAccess,
                                    &used_cpus,
                                );
                                subtract_interval(&mut region.rw_ranges, os, oe);
                            }
                        }
                    }
                }
                addr
            } else {
                if (flags & MAP_FIXED) != 0 {
                    let _ = vm.unmap(env, addr, aligned_len);
                }
                let init_prot = if prot == PROT_NONE { PROT_NONE } else { PROT_READ | PROT_WRITE };
                let zero_fill = !matches!(backing, MmapBacking::Regular(_) | MmapBacking::Tmpfs(_));
                let idx = match vm.map_new_region_mode(env, addr, aligned_len, init_prot, true, false, anon, zero_fill) {
                    Ok(i) => i,
                    Err(e) => return e,
                };
                if let Some(sb) = shared_writable {
                    vm.regions[idx].shared_backing = Some(sb);
                }
                vm.regions[idx].base
            }
        } else if prot != PROT_NONE
            && (prot & PROT_WRITE) == 0
            && shared_file.is_some()
            && shared_file.as_ref().is_some_and(|sf| offset < sf.file_len)
        {
            // Stage 4: demand-paged non-fixed RO/RX MAP_PRIVATE file mapping (e.g. ld.so initial
            // full-span mmap of libLLVM.so / librustc_driver.so): reserve 2 MiB-aligned VA span
            // in O(1) and fault in 2 MiB huge SharedPhysExtent chunks on first touch!
            drop(vm);
            let sf = shared_file.as_ref().unwrap();
            let allow_huge = aligned_len >= HUGEPAGE_BYTES;
            let align = if allow_huge { HUGEPAGE_BYTES } else { PAGE_BYTES };
            let res = match env.host.reserve_owned(aligned_len, align) {
                Ok(r) => r,
                Err(_) => {
                    let _ = vm_arc.write().drain_va_caches(env);
                    let _ = reclaim_memory_on_pressure(env);
                    match env.host.reserve_owned(aligned_len, align) {
                        Ok(r) => r,
                        Err(_) => return ENOMEM,
                    }
                }
            };
            let mut region = VmRegion::new(res, false);
            region.allow_huge = allow_huge;
            let access = prot_to_access(prot);
            region.add_lazy_file_slice(0, aligned_len, sf.clone(), offset, access);
            if let Some(ino) = regular_ino {
                region.source_file = Some((ino, offset));
            }
            skip_backing_read = true;
            if access == ReservationAccess::ReadExecute {
                already_exec_protected = true;
            }
            let base = region.base;
            vm_arc.write().regions.push(region);
            base
        } else {
            // Reserve 2 MiB-aligned VA even for PROT_NONE reservations (ld.so initial .so span
            // and jemalloc arenas) so subsequent MAP_FIXED / mprotect ranges get 2 MiB huge
            // iTLB and dTLB pages instead of 4 KiB page-table thrashing!
            // Keep MAP_STACK thread stacks on 64 KiB base-page chunks (never 2 MiB huge pages).
            let is_stack = (flags & MAP_STACK) != 0;
            let allow_huge = aligned_len >= HUGEPAGE_BYTES && !is_stack;
            let lazy_empty_shared_tmpfs = is_supported()
                && !anon
                && (flags & MAP_SHARED) != 0
                && prot != PROT_NONE
                && (prot & PROT_EXEC) == 0
                && aligned_len >= HUGEPAGE_BYTES
                && matches!(&backing, MmapBacking::Tmpfs(f) if f.is_empty_storage());
            let allow_lazy = lazy_empty_shared_tmpfs
                || (is_supported()
                    && anon
                    && (flags & MAP_SHARED) == 0
                    && prot != PROT_NONE
                    && (prot & PROT_EXEC) == 0
                    && aligned_len >= HUGEPAGE_BYTES
                    && matches!(backing, MmapBacking::None));
            if lazy_empty_shared_tmpfs {
                skip_backing_read = true;
            }
            let init_prot = if prot == PROT_NONE { PROT_NONE } else { PROT_READ | PROT_WRITE };
            let zero_fill = !matches!(backing, MmapBacking::Regular(_) | MmapBacking::Tmpfs(_));
            // Fast parallel VA-cache reuse AND off-lock anonymous allocation:
            // never hold vm_arc.write() across zero_user_bytes(), reserve_owned(),
            // or Frames::allocate() so multi-threaded processes (Geekbench 7, LLVM)
            // execute mmap/munmap in full 16-core parallel!
            if anon && prot != PROT_NONE && zero_fill && shared_writable.is_none() {
                if let Some(mut region) = vm.pop_va_cache(aligned_len, allow_huge) {
                    drop(vm);
                    region.id = NEXT_VM_REGION_ID.fetch_add(1, Ordering::Relaxed);
                    region.allow_huge = allow_huge;
                    region.source_file = None;
                    for &(cs, ce) in &region.committed {
                        let _ = zero_user_bytes(region.base + cs, (ce - cs) as usize);
                    }
                    let gaps = region.uncommitted_gaps(0, region.len);
                    if !gaps.is_empty() {
                        if allow_lazy {
                            for (gs, ge) in gaps {
                                region.add_lazy_range(gs, ge);
                            }
                        } else if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, true) {
                            retire_region(env, region);
                            return e;
                        }
                    }
                    let base = region.base;
                    vm_arc.write().regions.push(region);
                    base
                } else {
                    drop(vm);
                    let align = if allow_huge && aligned_len >= HUGEPAGE_BYTES {
                        HUGEPAGE_BYTES
                    } else {
                        PAGE_BYTES
                    };
                    let res = match env.host.reserve_owned(aligned_len, align) {
                        Ok(r) => r,
                        Err(_) => {
                            let _ = vm_arc.write().drain_va_caches(env);
                            let _ = reclaim_memory_on_pressure(env);
                            match env.host.reserve_owned(aligned_len, align) {
                                Ok(r) => r,
                                Err(_) => return ENOMEM,
                            }
                        }
                    };
                    let mut region = VmRegion::new(res, true);
                    region.allow_huge = allow_huge;
                    if allow_lazy {
                        region.add_lazy_range(0, aligned_len);
                    } else if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, allow_huge, true) {
                        if e == ENOMEM {
                            let freed = vm_arc.write().drain_va_caches(env)
                                .saturating_add(reclaim_memory_on_pressure(env));
                            if freed == 0 || region.ensure_committed_mode(env, 0, aligned_len, allow_huge, true).is_err() {
                                retire_region(env, region);
                                return ENOMEM;
                            }
                        } else {
                            retire_region(env, region);
                            return e;
                        }
                    }
                    let base = region.base;
                    vm_arc.write().regions.push(region);
                    base
                }
            } else {
                let idx = match vm.map_new_region_opts(
                    env,
                    0,
                    aligned_len,
                    init_prot,
                    false,
                    allow_huge,
                    anon,
                    zero_fill,
                    allow_lazy,
                ) {
                    Ok(i) => i,
                    Err(e) => return e,
                };
                if let Some(sb) = shared_writable {
                    vm.regions[idx].shared_backing = Some(sb);
                } else if prot != PROT_NONE && (prot & PROT_WRITE) == 0 {
                    if let Some(ino) = regular_ino {
                        vm.regions[idx].source_file = Some((ino, offset));
                    }
                }
                vm.regions[idx].base
            }
        }
    };

    if prot != PROT_NONE && skip_backing_read {
        if offset == 0 && (flags & MAP_FIXED) == 0 {
            if let MmapBacking::Regular(ref desc) = backing {
                if let (Some(reg), Ok(backend)) = (desc.as_regular(), get_backend()) {
                    let skip_fork_redirect = shared_file.as_ref().is_some_and(|sf| sf.libc_fork_patched);
                    maybe_record_libc_environ(proc_ref, backend, reg, mapped_va, skip_fork_redirect);
                }
            }
        }
    }

    if prot != PROT_NONE && !skip_backing_read {
        let fr_t0 = env.host.now_ns();
        match backing {
            MmapBacking::Regular(desc) => {
                let Some(reg) = desc.as_regular() else {
                    return EIO;
                };
                let dst = match user_slice_mut(mapped_va, aligned_len as usize) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                if let Some(ref sf) = shared_file {
                    sf.copy_range(offset, dst);
                } else {
                    let Ok(backend) = get_backend() else { return EIO };
                    let mut done = 0usize;
                    while done < dst.len() {
                        match backend.read_at(&reg.file.0, offset + done as u64, &mut dst[done..]) {
                            Ok(0) => break,
                            Ok(n) => done += n,
                            Err(e) => return map_native_err(e),
                        }
                    }
                    if done < dst.len() {
                        dst[done..].fill(0);
                    }
                }
                if offset == 0 && (flags & MAP_FIXED) == 0 {
                    if let Ok(backend) = get_backend() {
                        maybe_record_libc_environ(proc_ref, backend, reg, mapped_va, false);
                    }
                }
            }
            MmapBacking::Tmpfs(f) => {
                let dst = match user_slice_mut(mapped_va, aligned_len as usize) {
                    Ok(s) => s,
                    Err(e) => return e,
                };
                let done = crate::linux_tmpfs::Tmpfs::read_at(&f, offset, dst);
                if done < dst.len() {
                    dst[done..].fill(0);
                }
            }
            MmapBacking::MemFd(mf) => {
                let data = mf.data.lock();
                let start = offset as usize;
                if start < data.len() {
                    let n = (data.len() - start).min(aligned_len as usize);
                    let _ = write_user_bytes(mapped_va, &data[start..start + n]);
                }
            }
            MmapBacking::None => {}
        }
        prof_add(PROF_MMAP_FILE_READ_NS, env.host.now_ns().saturating_sub(fr_t0));
    }

    // Only issue a page-table protect_reserved shootdown when execute permission is
    // requested (`ReadExecute`); leaving plain `PROT_READ` MAP_PRIVATE file views
    // writable avoids thousands of 16-CPU TLB shootdowns in `rg` and `ld.so`.
    if prot != PROT_NONE && prot_to_access(prot) == ReservationAccess::ReadExecute {
        let redirect = {
            let mut guard = proc_ref.libc_fork_redirect.lock();
            match *guard {
                Some((f_va, rf_va))
                    if f_va >= mapped_va
                        && f_va.saturating_add(16) <= mapped_va.saturating_add(aligned_len) =>
                {
                    *guard = None;
                    Some((f_va, rf_va))
                }
                _ => None,
            }
        };
        let mut patched_page: Option<u64> = None;
        if let Some((f_va, rf_va)) = redirect {
            // Ensure the libc fork() target page(s) are faulted in before reading & patching!
            {
                let mut vm = vm_arc.write();
                let _ = vm.ensure_lazy_committed(env, f_va, 16);
            }
            if let Ok(head) = read_user_pod::<[u8; 4]>(f_va) {
                let patch_va = if head == [0xf3, 0x0f, 0x1e, 0xfa] {
                    f_va + 4
                } else {
                    f_va
                };
                if let Ok(rel) = i32::try_from((rf_va as i64).wrapping_sub(patch_va as i64 + 5)) {
                    let page_va = align_down(patch_va, PAGE_BYTES);
                    let page_span = if align_down(patch_va + 4, PAGE_BYTES) != page_va {
                        2 * PAGE_BYTES
                    } else {
                        PAGE_BYTES
                    };
                    let ok = {
                        let mut vm = vm_arc.write();
                        let _ = vm.ensure_lazy_committed(env, page_va, page_span);
                        vm.protect(env, page_va, page_span, PROT_READ | PROT_WRITE).is_ok()
                    };
                    if ok {
                        let b = rel.to_le_bytes();
                        let jmp = [0xe9u8, b[0], b[1], b[2], b[3]];
                        let _ = write_user_bytes(patch_va, &jmp);
                        patched_page = Some(page_va);
                    }
                }
            }
        }
        if !already_exec_protected {
            let mut vm = vm_arc.write();
            if let Err(e) = vm.protect(env, mapped_va, aligned_len, prot) {
                return e;
            }
        } else if let Some(page_va) = patched_page {
            let mut vm = vm_arc.write();
            let _ = vm.protect(env, page_va, PAGE_BYTES, prot);
            let next_va = page_va + PAGE_BYTES;
            if next_va < mapped_va + aligned_len {
                let _ = vm.protect(env, next_va, PAGE_BYTES, prot);
            }
        }
    }
    let mmap_dt = env.host.now_ns().saturating_sub(mmap_t0);
    if anon {
        prof_add(PROF_MMAP_ANON_NS, mmap_dt);
    }
    mapped_va as i64
}

fn sys_futex(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    uaddr: u64,
    op: u32,
    val: u32,
    timeout_or_val2: u64,
    uaddr2: u64,
    val3: u32,
) -> i64 {
    let cmd = op & FUTEX_CMD_MASK;
    let is_realtime = (op & FUTEX_CLOCK_REALTIME) != 0;
    match cmd {
        FUTEX_WAIT | FUTEX_WAIT_BITSET => {
            let bitset = if cmd == FUTEX_WAIT_BITSET { val3 } else { u32::MAX };
            if bitset == 0 {
                return EINVAL;
            }
            let Ok(env) = host_env() else { return EINVAL };
            let deadline_ns = if timeout_or_val2 != 0 {
                let Ok(ts) = read_user_pod::<LinuxTimespec>(timeout_or_val2) else {
                    return EFAULT;
                };
                if ts.tv_sec < 0 || ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
                    return EINVAL;
                }
                let dur_ns = (ts.tv_sec as u64)
                    .saturating_mul(1_000_000_000)
                    .saturating_add(ts.tv_nsec as u64);
                if cmd == FUTEX_WAIT_BITSET {
                    if is_realtime {
                        let wall = now_wall_ts(env);
                        let wall_ns = (wall.tv_sec.max(0) as u64)
                            .saturating_mul(1_000_000_000)
                            .saturating_add(wall.tv_nsec.max(0) as u64);
                        let rem = dur_ns.saturating_sub(wall_ns);
                        Some(now_monotonic_ns(env).saturating_add(rem))
                    } else {
                        Some(dur_ns)
                    }
                } else {
                    Some(now_monotonic_ns(env).saturating_add(dur_ns))
                }
            } else {
                None
            };

            for _ in 0..48 {
                let cur = match user_atomic_u32_load(uaddr) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                if cur != val {
                    return EAGAIN;
                }
                if proc_ref.exiting.load(Ordering::Acquire) || take_thread_intr(cur_slot) {
                    return EINTR;
                }
                core::hint::spin_loop();
            }

            let woken = Arc::new(AtomicBool::new(false));
            let (Ok(home), Ok(tok)) = (crate::browser_smp::homes().current(), WaitToken::new()) else {
                return EAGAIN;
            };
            let token = Arc::new(tok);
            {
                let mut bucket = FUTEX_BUCKETS[futex_shard(uaddr)].lock();
                let cur = match user_atomic_u32_load(uaddr) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                if cur != val {
                    return EAGAIN;
                }
                if proc_ref.exiting.load(Ordering::Acquire) || take_thread_intr(cur_slot) {
                    return EINTR;
                }
                bucket.entry(uaddr).or_default().push_back(FutexWaiter {
                    pid: proc_ref.pid,
                    token: token.clone(),
                    bitset,
                    woken: woken.clone(),
                });
            }
            {
                let _wg = register_slot_wait_token(cur_slot, &token);
                if !is_thread_intr(cur_slot) {
                    let _ = home.wait(&token, deadline_ns, &mut || {
                        !woken.load(Ordering::Acquire)
                            && !proc_ref.exiting.load(Ordering::Acquire)
                            && !is_thread_intr(cur_slot)
                    });
                }
            }
            if woken.load(Ordering::Acquire) {
                return 0;
            }
            {
                let mut bucket = FUTEX_BUCKETS[futex_shard(uaddr)].lock();
                if let Some(q) = bucket.get_mut(&uaddr) {
                    if let Some(pos) = q.iter().position(|w| Arc::ptr_eq(&w.woken, &woken)) {
                        q.remove(pos);
                    }
                    if q.is_empty() {
                        bucket.remove(&uaddr);
                    }
                }
            }
            if proc_ref.exiting.load(Ordering::Acquire) || take_thread_intr(cur_slot) {
                EINTR
            } else {
                ETIMEDOUT
            }
        }
        FUTEX_WAKE | FUTEX_WAKE_BITSET => {
            let bitset = if cmd == FUTEX_WAKE_BITSET { val3 } else { u32::MAX };
            if bitset == 0 {
                return EINVAL;
            }
            futex_wake_addr(uaddr, val as usize, bitset)
        }
        FUTEX_REQUEUE | FUTEX_CMP_REQUEUE => {
            let nr_wake = val as usize;
            let nr_requeue = timeout_or_val2 as usize;
            let mut woken_tokens = Vec::new();
            let mut moved = Vec::new();
            {
                let mut b1 = FUTEX_BUCKETS[futex_shard(uaddr)].lock();
                if cmd == FUTEX_CMP_REQUEUE {
                    let cur = match user_atomic_u32_load(uaddr) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    if cur != val3 {
                        return EAGAIN;
                    }
                }
                if let Some(q1) = b1.get_mut(&uaddr) {
                    while woken_tokens.len() < nr_wake {
                        if let Some(w) = q1.pop_front() {
                            w.woken.store(true, Ordering::Release);
                            woken_tokens.push(w.token);
                        } else {
                            break;
                        }
                    }
                    while moved.len() < nr_requeue {
                        if let Some(w) = q1.pop_front() {
                            moved.push(w);
                        } else {
                            break;
                        }
                    }
                    if q1.is_empty() {
                        b1.remove(&uaddr);
                    }
                }
            }
            let woken = woken_tokens.len() as i64;
            let moved_count = moved.len() as i64;
            if !moved.is_empty() {
                let mut b2 = FUTEX_BUCKETS[futex_shard(uaddr2)].lock();
                b2.entry(uaddr2).or_default().extend(moved);
            }
            wake_wait_tokens(woken_tokens);
            if cmd == FUTEX_CMP_REQUEUE { woken + moved_count } else { woken }
        }
        FUTEX_WAKE_OP => {
            let op_type = (val3 >> 28) & 0xf;
            let cmp_type = (val3 >> 24) & 0xf;
            let mut oparg = ((val3 >> 12) & 0xfff) as i32;
            if (oparg & 0x800) != 0 {
                oparg |= !0xfff;
            }
            let mut cmparg = (val3 & 0xfff) as i32;
            if (cmparg & 0x800) != 0 {
                cmparg |= !0xfff;
            }
            if (op_type & 8) != 0 {
                oparg = 1i32.wrapping_shl(oparg as u32);
            }
            let old = match user_atomic_u32_load(uaddr2) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let new_val = match op_type & 7 {
                0 => oparg as u32,
                1 => old.wrapping_add(oparg as u32),
                2 => old | (oparg as u32),
                3 => old & !(oparg as u32),
                4 => old ^ (oparg as u32),
                _ => return ENOSYS,
            };
            if let Err(e) = user_atomic_u32_store(uaddr2, new_val) {
                return e;
            }
            let mut total = futex_wake_addr(uaddr, val as usize, u32::MAX);
            let old_i = old as i32;
            let cond = match cmp_type {
                0 => old_i == cmparg,
                1 => old_i != cmparg,
                2 => old_i < cmparg,
                3 => old_i <= cmparg,
                4 => old_i > cmparg,
                5 => old_i >= cmparg,
                _ => false,
            };
            if cond {
                total += futex_wake_addr(uaddr2, timeout_or_val2 as usize, u32::MAX);
            }
            total
        }
        _ => ENOSYS,
    }
}

// --- Thread & Multi-Process Spawn (`clone` / `vfork` / `execve` / `wait4`) ---

struct CloneChildJob {
    proc_arc: Arc<LinuxProcess>,
    parent_proc: Option<Arc<LinuxProcess>>,
    frame: LinuxSyscallFrame,
    tid: i32,
    fs_base: u64,
    clear_child_tid: u64,
    stack_lo: u64,
    stack_hi: u64,
    is_vfork_child: bool,
}

const LINUX_WORKER_POOL_MAX: usize = 96;

struct PooledLinuxWorker {
    job: spin::Mutex<Option<CloneChildJob>>,
    ready: AtomicBool,
    token: WaitToken,
}

static LINUX_WORKER_POOL_IDLE: spin::Mutex<Vec<Arc<PooledLinuxWorker>>> =
    spin::Mutex::new(Vec::new());
static LINUX_WORKER_POOL_SHUTDOWN: AtomicBool = AtomicBool::new(false);
static LINUX_POOLED_ALIVE: AtomicUsize = AtomicUsize::new(0);
static LINUX_OS_SPAWN_BUSY: AtomicBool = AtomicBool::new(false);

fn acquire_os_spawn_gate() {
    while LINUX_OS_SPAWN_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
}

fn release_os_spawn_gate() {
    LINUX_OS_SPAWN_BUSY.store(false, Ordering::Release);
}

fn drain_linux_worker_pool() {
    LINUX_WORKER_POOL_SHUTDOWN.store(true, Ordering::SeqCst);
    let parked = core::mem::take(&mut *LINUX_WORKER_POOL_IDLE.lock());
    if let Ok(home) = crate::browser_smp::homes().current() {
        for slot in parked {
            slot.ready.store(true, Ordering::SeqCst);
            home.wake(&slot.token, true);
        }
    }
    if let Ok(env) = host_env() {
        let dl = env.host.now_ns().saturating_add(500_000_000);
        while LINUX_POOLED_ALIVE.load(Ordering::Acquire) > 0 && env.host.now_ns() < dl {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
    }
}

fn execute_clone_child_job(job: CloneChildJob, orig_fs: u64) {
    let Some(slot_idx) = alloc_thread_slot(
        &job.proc_arc,
        job.proc_arc.pid,
        job.tid,
        job.fs_base,
        orig_fs,
        job.stack_lo,
        job.stack_hi,
        job.clear_child_tid,
    ) else {
        if job.is_vfork_child {
            job.proc_arc.exit_code.store(127, Ordering::Release);
            job.proc_arc.exited.store(true, Ordering::Release);
            job.proc_arc.signal_vfork_done();
            if let Some(ref p) = job.parent_proc {
                p.wake_child_waiters();
            }
        } else {
            job.proc_arc.live_workers.fetch_sub(1, Ordering::AcqRel);
        }
        return;
    };

    set_scheduler_vm_mask(Some(job.proc_arc.current_vm().read().used_cpus.clone()));
    // SAFETY: frame.rcx and frame.rsp come from the live parent thread's clone/vfork syscall.
    let exit_code = unsafe {
        enter_clone_child(
            &job.frame,
            job.fs_base,
            &THREAD_SLOTS[slot_idx].enter_rsp,
        )
    };

    // Free this thread's ThreadSlot BEFORE clearing `clear_child_tid` and waking
    // `pthread_join()`, because glibc immediately caches and reuses the exited
    // thread's stack and TLS (`fs_base`) for the next `clone3()` worker!
    // Perform the `clear_child_tid` store and futex wake BEFORE decrementing
    // `live_workers` (and skip if the process is already tearing down), so the
    // main thread's `retire_all()` can never unmap `ctid` beneath our store.
    let ctid = THREAD_SLOTS[slot_idx].clear_child_tid.load(Ordering::Acquire);
    free_thread_slot(slot_idx);
    if ctid != 0 && !job.proc_arc.exiting.load(Ordering::Acquire) {
        let _ = user_atomic_u32_store(ctid, 0);
        futex_wake_addr(ctid, 1, u32::MAX);
    }
    set_scheduler_vm_mask(None);
    if !job.is_vfork_child {
        job.proc_arc.live_workers.fetch_sub(1, Ordering::AcqRel);
    }

    if job.is_vfork_child {
        // Child process finished (either after execve or direct _exit).
        job.proc_arc.exiting.store(true, Ordering::Release);
        if job.proc_arc.live_workers.load(Ordering::Acquire) > 0 {
            job.proc_arc.wake_all_desc_waiters();
            futex_wake_pid(job.proc_arc.pid);
            wake_sleepers_for_pid(job.proc_arc.pid);
            wake_all_thread_slots_for_pid(job.proc_arc.pid);
        }
        if let Ok(env) = host_env() {
            let drain_dl = env.host.now_ns().saturating_add(2_000_000_000);
            while job.proc_arc.live_workers.load(Ordering::Acquire) > 0 && env.host.now_ns() < drain_dl {
                job.proc_arc.wake_all_desc_waiters();
                futex_wake_pid(job.proc_arc.pid);
                wake_sleepers_for_pid(job.proc_arc.pid);
                wake_all_thread_slots_for_pid(job.proc_arc.pid);
                if let Ok(home) = crate::browser_smp::homes().current() {
                    home.yield_now();
                } else {
                    core::hint::spin_loop();
                }
            }
            let leftover = job.proc_arc.live_workers.load(Ordering::Acquire);
            if leftover > 0 {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-drain-timeout pid={} live_workers={}",
                    job.proc_arc.pid, leftover
                ));
            }
            job.proc_arc.close_all_descs();
            let vm_arc = job.proc_arc.current_vm();
            // Retire child's private VM ONLY if not still shared with parent and all workers exited!
            let shared_with_parent = job
                .parent_proc
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.current_vm(), &vm_arc));
            if !shared_with_parent && job.proc_arc.live_workers.load(Ordering::Acquire) == 0 {
                let flushes = vm_arc.read().collect_shared_flushes(0, u64::MAX);
                if !flushes.is_empty() {
                    let _ = flush_shared_ranges(&flushes);
                }
                vm_arc.write().retire_all(env);
            }
        } else {
            job.proc_arc.close_all_descs();
        }
        let code = job.proc_arc.exit_code.load(Ordering::Acquire);
        let final_code = if code != 0 { code } else { exit_code };
        job.proc_arc.exit_code.store(final_code, Ordering::Release);
        job.proc_arc.exited.store(true, Ordering::Release);
        job.proc_arc.signal_vfork_done();
        if let Some(ref p) = job.parent_proc {
            p.wake_child_waiters();
        }
    }
}

unsafe extern "C" fn linux_clone_thread_entry(arg: *mut c_void) -> *mut c_void {
    LINUX_POOLED_ALIVE.fetch_add(1, Ordering::AcqRel);
    // SAFETY: ownership transferred from Box::into_raw in spawn_linux_os_thread.
    let first_job = unsafe { Box::from_raw(arg.cast::<CloneChildJob>()) };
    let orig_fs = read_fs_base();
    execute_clone_child_job(*first_job, orig_fs);

    if let Ok(token) = WaitToken::new() {
        let slot = Arc::new(PooledLinuxWorker {
            job: spin::Mutex::new(None),
            ready: AtomicBool::new(false),
            token,
        });
        loop {
            if LINUX_WORKER_POOL_SHUTDOWN.load(Ordering::Acquire) {
                break;
            }
            slot.ready.store(false, Ordering::SeqCst);
            let parked = {
                let mut pool = LINUX_WORKER_POOL_IDLE.lock();
                if LINUX_WORKER_POOL_SHUTDOWN.load(Ordering::Acquire)
                    || pool.len() >= LINUX_WORKER_POOL_MAX
                {
                    false
                } else {
                    pool.push(slot.clone());
                    true
                }
            };
            if !parked {
                break;
            }
            if let Ok(home) = crate::browser_smp::homes().current() {
                if !slot.ready.load(Ordering::SeqCst)
                    && !LINUX_WORKER_POOL_SHUTDOWN.load(Ordering::Acquire)
                {
                    let _ = home.wait(&slot.token, None, &mut || {
                        !LINUX_WORKER_POOL_SHUTDOWN.load(Ordering::Acquire)
                            && !slot.ready.load(Ordering::Acquire)
                    });
                }
            } else {
                break;
            }
            let next = slot.job.lock().take();
            if let Some(next_job) = next {
                execute_clone_child_job(next_job, orig_fs);
            } else {
                let mut pool = LINUX_WORKER_POOL_IDLE.lock();
                pool.retain(|s| !Arc::ptr_eq(s, &slot));
                break;
            }
        }
    }
    LINUX_POOLED_ALIVE.fetch_sub(1, Ordering::AcqRel);
    ptr::null_mut()
}

fn spawn_linux_os_thread(
    orig_fs: u64,
    job: CloneChildJob,
) -> Result<(), i64> {
    if !LINUX_WORKER_POOL_SHUTDOWN.load(Ordering::Acquire) {
        if let Some(worker) = LINUX_WORKER_POOL_IDLE.lock().pop() {
            *worker.job.lock() = Some(job);
            worker.ready.store(true, Ordering::SeqCst);
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.wake_fork(&worker.token);
            }
            return Ok(());
        }
    }
    let raw_job = Box::into_raw(Box::new(job));
    acquire_os_spawn_gate();
    let cur_linux_fs = read_fs_base();
    if orig_fs != 0 {
        write_fs_base(orig_fs);
    }

    let mut handle = ptr::null_mut();
    let status = crate::browser_guest::with_win64_creation_migratable(
        None,
        linux_allowed_mask(),
        0,
        || unsafe {
            aluminos_libc_thread_create(
                LINUX_KERNEL_THREAD_STACK_BYTES,
                linux_clone_thread_entry,
                raw_job.cast(),
                &mut handle,
            )
        },
    );
    if status == 0 {
        unsafe {
            let _ = pthread_detach(handle);
        }
    }
    write_fs_base(cur_linux_fs);
    release_os_spawn_gate();

    if status != 0 {
        unsafe { drop(Box::from_raw(raw_job)) };
        return Err(EAGAIN);
    }
    Ok(())
}

fn sys_vfork_or_spawn(
    parent: &Arc<LinuxProcess>,
    frame: &LinuxSyscallFrame,
    child_stack: u64,
    clone_flags: u64,
    parent_tidptr: u64,
    child_tidptr: u64,
) -> i64 {
    // Serialize the brief shared-VM pre-execve window ONLY when child shares parent's
    // stack or lacks CLONE_VM (legacy fork()/vfork() where Rust Command::do_exec may
    // touch global `*__environ`). posix_spawn() passes CLONE_VM | CLONE_VFORK with a
    // dedicated `child_stack != 0` and invokes execve(path, argv, envp) directly, so
    // concurrent threads run in full parallel across all cores!
    let serialize_vfork = child_stack == 0 || (clone_flags & CLONE_VM) == 0;
    if serialize_vfork {
        while parent
            .vfork_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if parent.exiting.load(Ordering::Acquire) {
                return EINTR;
            }
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
    }

    let child_pid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    let child_descs = parent.descs.clone_for_fork();
    let child = Arc::new(LinuxProcess::new(
        child_pid,
        parent.pid,
        parent.exe_path.lock().clone(),
        parent.cmdline.lock().clone(),
        parent.cwd.read().clone(),
        parent.current_vm(),
        child_descs,
        parent.stdout_buf.clone(),
        parent.stderr_buf.clone(),
    ));
    PROCESSES.lock().insert(child_pid, child.clone());

    let mut child_frame = *frame;
    child_frame.rax = 0;

    // When child shares parent's stack (vfork / clone(SIGCHLD, 0)), snapshot the active
    // parent frame + red zone `[rsp - 128 .. min(rsp + 2048, stack_hi)]` so child calls
    // before execve cannot clobber the parent's syscall-wrapper return frame.
    let parent_slot = find_current_thread_slot(frame.rsp);
    let mut saved_stack: Option<(u64, Vec<u8>)> = None;
    let (stack_lo, stack_hi) = if child_stack != 0 {
        child_frame.rsp = child_stack;
        parent.current_vm().read().exact_stack_bounds(child_stack, 64 * 1024)
    } else {
        let (p_lo, p_hi) = parent_slot
            .map(|i| {
                (
                    THREAD_SLOTS[i].user_stack_lo.load(Ordering::Acquire),
                    THREAD_SLOTS[i].user_stack_hi.load(Ordering::Acquire),
                )
            })
            .unwrap_or((
                frame.rsp.saturating_sub(65536),
                frame.rsp.saturating_add(4096),
            ));
        let snap_lo = frame.rsp.saturating_sub(256).max(p_lo);
        let snap_hi = frame.rsp.saturating_add(4096).min(p_hi);
        if snap_hi > snap_lo && user_addr_ok(snap_lo, (snap_hi - snap_lo) as usize) {
            let len = (snap_hi - snap_lo) as usize;
            let mut buf = vec![0u8; len];
            // SAFETY: active user stack slice of the paused parent thread.
            unsafe { ptr::copy_nonoverlapping(snap_lo as *const u8, buf.as_mut_ptr(), len) };
            saved_stack = Some((snap_lo, buf));
        }
        (p_lo, p_hi)
    };

    // Preserve libc's global `__environ` pointer across BOTH `fork()` and `vfork()`/
    // `posix_spawn()` (with or without `CLONE_VM`), because Rust's `Command::do_exec`
    // overwrites `*environ = envp` before `execvp()` while the parent frees `envp`
    // immediately after the child completes execve/exit.
    let saved_environs: Vec<(u64, u64)> = if serialize_vfork {
        let addrs = parent.environ_addrs.lock().clone();
        addrs
            .into_iter()
            .filter_map(|addr| read_user_pod::<u64>(addr).ok().map(|v| (addr, v)))
            .collect()
    } else {
        Vec::new()
    };
    if !saved_environs.is_empty() {
        *child.vfork_saved_environs.lock() = saved_environs.clone();
    }

    // Preserve parent's TLS tid/robust_list window (`fs_base + 0x2d0..0x2f0`) across
    // `_Fork()` so child's `set_robust_list` / `CLONE_CHILD_SETTID` never mutates parent TLS.
    let parent_fs = read_fs_base();
    let saved_tcb_robust: Option<(u64, [u8; 32])> = if (clone_flags & CLONE_VM) == 0 && parent_fs != 0 {
        let addr = parent_fs.saturating_add(0x2d0);
        read_user_pod::<[u8; 32]>(addr).ok().map(|v| (addr, v))
    } else {
        None
    };

    // Preserve parent's TLS tid word if glibc requested CLONE_CHILD_SETTID on shared VM.
    let saved_child_tid: Option<(u64, i32)> =
        if (clone_flags & CLONE_CHILD_SETTID) != 0 && child_tidptr != 0 {
            let old = read_user_pod::<i32>(child_tidptr).ok();
            let _ = write_user_pod::<i32>(child_tidptr, child_pid);
            old.map(|v| (child_tidptr, v))
        } else {
            None
        };
    if (clone_flags & CLONE_PARENT_SETTID) != 0 && parent_tidptr != 0 {
        let _ = write_user_pod::<i32>(parent_tidptr, child_pid);
    }

    let Ok(tok) = WaitToken::new() else {
        if let Some((addr, old_v)) = saved_child_tid {
            let _ = write_user_pod::<i32>(addr, old_v);
        }
        PROCESSES.lock().remove(&child_pid);
        if serialize_vfork {
            parent.vfork_in_progress.store(false, Ordering::Release);
        }
        return EAGAIN;
    };
    let tok = Arc::new(tok);
    *child.vfork_waiter.lock() = Some(tok.clone());

    let job = CloneChildJob {
        proc_arc: child.clone(),
        parent_proc: Some(parent.clone()),
        frame: child_frame,
        tid: child_pid,
        fs_base: read_fs_base(),
        clear_child_tid: 0,
        stack_lo,
        stack_hi,
        is_vfork_child: true,
    };

    // Mark parent slot paused BEFORE spawning child so child syscalls on the shared
    // stack/FS_BASE never match parent's ThreadSlot or stomp parent's live kstack!
    let parent_orig_fs = parent_slot
        .map(|ps| THREAD_SLOTS[ps].orig_fs_base.load(Ordering::Acquire))
        .unwrap_or(0);
    if let Some(ps) = parent_slot {
        let p_fs = THREAD_SLOTS[ps].fs_base.load(Ordering::Acquire);
        let p_lo = THREAD_SLOTS[ps].user_stack_lo.load(Ordering::Acquire);
        THREAD_SLOTS[ps].paused.store(true, Ordering::Release);
        crate::arch::linux_syscall::invalidate_fast_cache(p_fs, p_lo);
    }
    if let Err(e) = spawn_linux_os_thread(parent_orig_fs, job) {
        if let Some(ps) = parent_slot {
            THREAD_SLOTS[ps].paused.store(false, Ordering::Release);
        }
        if let Some((addr, old_v)) = saved_child_tid {
            let _ = write_user_pod::<i32>(addr, old_v);
        }
        PROCESSES.lock().remove(&child_pid);
        if serialize_vfork {
            parent.vfork_in_progress.store(false, Ordering::Release);
        }
        return e;
    }

    // Suspend parent until child calls execve() or exits (exact Linux vfork semantics!).
    for _ in 0..120u32 {
        if child.vfork_done.load(Ordering::Acquire) || parent.exiting.load(Ordering::Acquire) {
            break;
        }
        core::hint::spin_loop();
    }
    while !child.vfork_done.load(Ordering::Acquire) && !parent.exiting.load(Ordering::Acquire) {
        if let Ok(home) = crate::browser_smp::homes().current() {
            let _ = home.wait(&tok, None, &mut || {
                !child.vfork_done.load(Ordering::Acquire) && !parent.exiting.load(Ordering::Acquire)
            });
        } else {
            core::hint::spin_loop();
        }
    }

    // Restore parent's active stack frame, libc __environ, TLS tid word, and unpause ThreadSlot!
    for &(addr, old_val) in &saved_environs {
        let _ = write_user_pod::<u64>(addr, old_val);
    }
    if let Some((snap_lo, ref buf)) = saved_stack {
        // SAFETY: parent owns this stack frame again after child switched VM or exited.
        unsafe { ptr::copy_nonoverlapping(buf.as_ptr(), snap_lo as *mut u8, buf.len()) };
    }
    if let Some((addr, old_v)) = saved_child_tid {
        let _ = write_user_pod::<i32>(addr, old_v);
    }
    if let Some((addr, old_tcb)) = saved_tcb_robust {
        let _ = write_user_pod::<[u8; 32]>(addr, old_tcb);
    }
    if let Some(ps) = parent_slot {
        THREAD_SLOTS[ps].paused.store(false, Ordering::Release);
    }
    if serialize_vfork {
        parent.vfork_in_progress.store(false, Ordering::Release);
    }

    child_pid as i64
}

fn net_tcp_send(proc_ref: &LinuxProcess, sock: &Arc<LinuxNetTcp>, nonblock: bool, slice: &[u8]) -> i64 {
    if slice.is_empty() {
        return 0;
    }
    let mut cached_sig: Option<Arc<WaitSignal>> = None;
    loop {
        let mut reg_sig: Option<Arc<WaitSignal>> = None;
        {
            let mut st = sock.state.lock();
            match st.phase {
                NetTcpPhase::Failed(err) => return err,
                NetTcpPhase::Closed => return EPIPE,
                NetTcpPhase::Unbound => return ENOTCONN,
                NetTcpPhase::Connecting => {
                    if nonblock {
                        return EAGAIN;
                    }
                }
                NetTcpPhase::Connected => {
                    let avail = LINUX_NET_BUF_CAP.saturating_sub(st.tx_queue.len());
                    if avail > 0 {
                        let n = avail.min(slice.len());
                        st.tx_queue.extend(&slice[..n]);
                        drop(st);
                        wake_linux_net_worker();
                        return n as i64;
                    }
                    if nonblock {
                        return EAGAIN;
                    }
                }
            }
            if cached_sig.is_none() {
                if let Ok(tok) = WaitToken::new() {
                    cached_sig = Some(Arc::new(WaitSignal {
                        token: tok,
                        signaled: AtomicBool::new(false),
                    }));
                }
            }
            if let Some(ref sig) = cached_sig {
                sig.signaled.store(false, Ordering::SeqCst);
                st.waiters.push(sig.clone());
                reg_sig = Some(sig.clone());
            }
        }
        if proc_ref.exiting.load(Ordering::Acquire) {
            return EINTR;
        }
        wake_linux_net_worker();
        if let (Some(sig), Ok(home)) = (reg_sig, crate::browser_smp::homes().current()) {
            let _ = home.wait(&sig.token, None, &mut || {
                !sig.signaled.load(Ordering::SeqCst) && !proc_ref.exiting.load(Ordering::Acquire)
            });
        } else {
            core::hint::spin_loop();
        }
    }
}

fn net_tcp_recv(
    proc_ref: &LinuxProcess,
    sock: &Arc<LinuxNetTcp>,
    nonblock: bool,
    dst_addr: u64,
    count: usize,
    msg_flags: u32,
) -> i64 {
    if count == 0 {
        return 0;
    }
    let peek = (msg_flags & MSG_PEEK) != 0;
    let nb = nonblock || (msg_flags & MSG_DONTWAIT) != 0;
    let Ok(dst_slice) = user_slice_mut(dst_addr, count) else {
        return EFAULT;
    };
    let mut cached_sig: Option<Arc<WaitSignal>> = None;
    loop {
        let mut reg_sig: Option<Arc<WaitSignal>> = None;
        {
            let mut st = sock.state.lock();
            if !st.rx_queue.is_empty() {
                let was_high = st.rx_queue.len() >= LINUX_NET_BUF_CAP / 2;
                let n = st.rx_queue.len().min(count);
                let (s1, s2) = st.rx_queue.as_slices();
                let n1 = n.min(s1.len());
                dst_slice[..n1].copy_from_slice(&s1[..n1]);
                if n > n1 {
                    dst_slice[n1..n].copy_from_slice(&s2[..n - n1]);
                }
                if !peek {
                    st.rx_queue.drain(..n);
                }
                drop(st);
                if !peek && was_high {
                    wake_linux_net_worker();
                }
                return n as i64;
            }
            if st.peer_eof || st.phase == NetTcpPhase::Closed {
                return 0;
            }
            if let NetTcpPhase::Failed(err) = st.phase {
                return err;
            }
            if st.phase == NetTcpPhase::Unbound {
                return ENOTCONN;
            }
            if nb {
                return EAGAIN;
            }
            if cached_sig.is_none() {
                if let Ok(tok) = WaitToken::new() {
                    cached_sig = Some(Arc::new(WaitSignal {
                        token: tok,
                        signaled: AtomicBool::new(false),
                    }));
                }
            }
            if let Some(ref sig) = cached_sig {
                sig.signaled.store(false, Ordering::SeqCst);
                st.waiters.push(sig.clone());
                reg_sig = Some(sig.clone());
            }
        }
        if proc_ref.exiting.load(Ordering::Acquire) {
            return EINTR;
        }
        wake_linux_net_worker();
        if let (Some(sig), Ok(home)) = (reg_sig, crate::browser_smp::homes().current()) {
            let _ = home.wait(&sig.token, None, &mut || {
                !sig.signaled.load(Ordering::SeqCst) && !proc_ref.exiting.load(Ordering::Acquire)
            });
        } else {
            core::hint::spin_loop();
        }
    }
}

fn net_udp_dns_send(sock: &Arc<LinuxNetUdpDns>, slice: &[u8], dest: Option<([u8; 4], u16)>) -> i64 {
    if let Some((ip, port)) = dest {
        let mut st = sock.state.lock();
        st.peer_ip = ip;
        st.peer_port = port;
    }
    if let Some((_txid, host, qtype, _qclass, q_end)) = parse_dns_query(slice) {
        // Immediate reply for localhost or non-A queries (AAAA -> empty NOERROR so glibc uses A!).
        if host.eq_ignore_ascii_case("localhost") {
            let pkt = build_dns_response(slice, q_end, qtype, &[[127, 0, 0, 1]], false);
            let mut st = sock.state.lock();
            let (pip, pport) = (st.peer_ip, st.peer_port);
            st.responses.push_back((pkt, pip, pport));
            return slice.len() as i64;
        }
        if qtype != 1 {
            // Return NOERROR with 0 answers for AAAA/HTTPS/SVCB so glibc immediately uses IPv4 A!
            let pkt = build_dns_response(slice, q_end, qtype, &[], false);
            let mut st = sock.state.lock();
            let (pip, pport) = (st.peer_ip, st.peer_port);
            st.responses.push_back((pkt, pip, pport));
            return slice.len() as i64;
        }
        let req_id = NEXT_NET_ID.fetch_add(1, Ordering::Relaxed);
        sock.state.lock().pending_ids.push(req_id);
        LINUX_NET_DNS.lock().insert(
            req_id,
            (
                LinuxDnsReq {
                    host,
                    raw_query: slice.to_vec(),
                    q_end,
                    qtype,
                    query: None,
                    done: false,
                    cancelled: false,
                },
                sock.clone(),
            ),
        );
        wake_linux_net_worker();
    }
    slice.len() as i64
}

fn net_udp_dns_recv(
    proc_ref: &LinuxProcess,
    sock: &Arc<LinuxNetUdpDns>,
    nonblock: bool,
    dst_addr: u64,
    count: usize,
    src_addr_ptr: u64,
    addrlen_ptr: u64,
) -> i64 {
    loop {
        if let Some((pkt, pip, pport)) = sock.state.lock().responses.pop_front() {
            let n = pkt.len().min(count);
            if write_user_bytes(dst_addr, &pkt[..n]).is_err() {
                return EFAULT;
            }
            if src_addr_ptr != 0 && addrlen_ptr != 0 {
                let sa = LinuxSockAddrIn {
                    sin_family: AF_INET as u16,
                    sin_port: pport.to_be(),
                    sin_addr: pip,
                    sin_zero: [0; 8],
                };
                let _ = write_user_pod(src_addr_ptr, sa);
                let _ = write_user_pod::<u32>(addrlen_ptr, size_of::<LinuxSockAddrIn>() as u32);
            }
            return n as i64;
        }
        if nonblock {
            return EAGAIN;
        }
        if proc_ref.exiting.load(Ordering::Acquire) {
            return EINTR;
        }
        wake_linux_net_worker();
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
}

fn sys_clone3(proc_ref: &Arc<LinuxProcess>, frame: &LinuxSyscallFrame) -> i64 {
    let args_ptr = frame.rdi;
    let args_size = frame.rsi as usize;
    if args_size < 64 {
        return EINVAL;
    }
    let Ok(args) = read_user_pod::<LinuxCloneArgs>(args_ptr) else {
        return EFAULT;
    };
    let flags = args.flags;
    let child_stack = if args.stack != 0 && args.stack_size != 0 {
        args.stack.saturating_add(args.stack_size)
    } else {
        0
    };

    if (flags & CLONE_THREAD) == 0 {
        return sys_vfork_or_spawn(
            proc_ref,
            frame,
            child_stack,
            flags,
            args.parent_tid,
            args.child_tid,
        );
    }

    if (flags & CLONE_VM) == 0 || child_stack == 0 {
        return ENOSYS;
    }

    let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    if (flags & CLONE_PARENT_SETTID) != 0 && args.parent_tid != 0 {
        let _ = write_user_pod(args.parent_tid, tid);
    }
    if (flags & CLONE_CHILD_SETTID) != 0 && args.child_tid != 0 {
        let _ = write_user_pod(args.child_tid, tid);
    }
    let clear_tid = if (flags & CLONE_CHILD_CLEARTID) != 0 {
        args.child_tid
    } else {
        0
    };

    let mut child_frame = *frame;
    child_frame.rax = 0;
    child_frame.rsp = child_stack;

    let fs_base = if (flags & CLONE_SETTLS) != 0 {
        args.tls
    } else {
        read_fs_base()
    };

    let (stack_lo, stack_hi) = (args.stack, child_stack);
    proc_ref.live_workers.fetch_add(1, Ordering::AcqRel);
    let job = CloneChildJob {
        proc_arc: proc_ref.clone(),
        parent_proc: None,
        frame: child_frame,
        tid,
        fs_base,
        clear_child_tid: clear_tid,
        stack_lo,
        stack_hi,
        is_vfork_child: false,
    };

    let caller_orig_fs = find_current_thread_slot(frame.rsp)
        .map(|i| THREAD_SLOTS[i].orig_fs_base.load(Ordering::Acquire))
        .unwrap_or(0);
    if let Err(e) = spawn_linux_os_thread(caller_orig_fs, job) {
        proc_ref.live_workers.fetch_sub(1, Ordering::AcqRel);
        return e;
    }
    tid as i64
}

fn sys_clone(proc_ref: &Arc<LinuxProcess>, frame: &LinuxSyscallFrame) -> i64 {
    let flags = frame.rdi;
    let child_stack = frame.rsi;
    let parent_tidptr = frame.rdx;
    let child_tidptr = frame.r10;
    let newtls = frame.r8;

    // Process creation: posix_spawn (CLONE_VM|CLONE_VFORK|SIGCHLD) and glibc spawn-exec
    // (SIGCHLD | CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID) both have CLONE_THREAD == 0.
    if (flags & CLONE_THREAD) == 0 {
        return sys_vfork_or_spawn(
            proc_ref,
            frame,
            child_stack,
            flags,
            parent_tidptr,
            child_tidptr,
        );
    }

    if (flags & CLONE_VM) == 0 || child_stack == 0 {
        return ENOSYS;
    }

    let tid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    if (flags & CLONE_PARENT_SETTID) != 0 && parent_tidptr != 0 {
        let _ = write_user_pod(parent_tidptr, tid);
    }
    if (flags & CLONE_CHILD_SETTID) != 0 && child_tidptr != 0 {
        let _ = write_user_pod(child_tidptr, tid);
    }
    let clear_tid = if (flags & CLONE_CHILD_CLEARTID) != 0 {
        child_tidptr
    } else {
        0
    };

    let mut child_frame = *frame;
    child_frame.rax = 0;
    child_frame.rsp = child_stack;

    let fs_base = if (flags & CLONE_SETTLS) != 0 {
        newtls
    } else {
        read_fs_base()
    };

    let (stack_lo, stack_hi) = proc_ref.current_vm().read().exact_stack_bounds(child_stack, 2 * 1024 * 1024);
    proc_ref.live_workers.fetch_add(1, Ordering::AcqRel);
    let job = CloneChildJob {
        proc_arc: proc_ref.clone(),
        parent_proc: None,
        frame: child_frame,
        tid,
        fs_base,
        clear_child_tid: clear_tid,
        stack_lo,
        stack_hi,
        is_vfork_child: false,
    };

    let caller_orig_fs = find_current_thread_slot(frame.rsp)
        .map(|i| THREAD_SLOTS[i].orig_fs_base.load(Ordering::Acquire))
        .unwrap_or(0);
    if let Err(e) = spawn_linux_os_thread(caller_orig_fs, job) {
        proc_ref.live_workers.fetch_sub(1, Ordering::AcqRel);
        return e;
    }
    tid as i64
}

static CANONICAL_EXE_CACHE: spin::RwLock<BTreeMap<String, String>> =
    spin::RwLock::new(BTreeMap::new());

fn canonicalize_exe_path(backend: &Backend, raw_path: &str) -> String {
    if crate::linux_tmpfs::strip_tmpfs_prefix(raw_path).is_none() {
        if let Some(hit) = CANONICAL_EXE_CACHE.read().get(raw_path) {
            return hit.clone();
        }
    }
    let mut cur = String::from(raw_path);
    let mut tmp = vec![0u8; 4096];
    for _ in 0..8 {
        if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&cur) {
            let Ok(link) = crate::linux_tmpfs::global().readlink(rel) else {
                break;
            };
            let parent = match cur.rfind('/') {
                Some(0) | None => "/",
                Some(i) => &cur[..i],
            };
            cur = normalize_posix_path(parent, &link);
            continue;
        }
        let target_len = match backend.readlink(cur.as_bytes(), &mut tmp) {
            Ok(n) => Some(n),
            Err(NativeError::Missing) => {
                if let Some(alt) = overlay_fallback(&cur) {
                    match backend.readlink(alt.as_bytes(), &mut tmp) {
                        Ok(n) => {
                            cur = alt;
                            Some(n)
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                }
            }
            Err(_) => None,
        };
        let Some(n) = target_len else { break };
        let Ok(link) = core::str::from_utf8(&tmp[..n]) else { break };
        let parent = match cur.rfind('/') {
            Some(0) | None => "/",
            Some(i) => &cur[..i],
        };
        cur = normalize_posix_path(parent, link);
    }
    if crate::linux_tmpfs::strip_tmpfs_prefix(raw_path).is_none() {
        let mut cache = CANONICAL_EXE_CACHE.write();
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(String::from(raw_path), cur.clone());
    }
    cur
}

fn sys_execve(proc_ref: &Arc<LinuxProcess>, frame: &mut LinuxSyscallFrame) -> i64 {
    let Ok(env) = host_env() else { return ENOMEM };
    let Ok(backend) = get_backend() else { return EIO };

    let raw_path = match read_user_cstr(frame.rdi, 4096) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let argv = match read_user_str_array(frame.rsi, 4096) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let envp = match read_user_str_array(frame.rdx, 4096) {
        Ok(v) => v,
        Err(e) => return e,
    };

    let exe_path = match proc_ref.resolve_path(AT_FDCWD, &raw_path) {
        Ok(p) => p,
        Err(e) => return e,
    };

    // Immediately restore parent's `*__environ` BEFORE the slow ELF/stack load so
    // sibling threads in a multi-threaded parent (`cargo`) never observe the child's
    // temporary `*__environ = envp` during `prepare_fresh_vm_for_exec`. If loading
    // fails (e.g. `ENOENT` during `execvp` PATH search), restore child's values.
    let saved_parent_env = proc_ref.vfork_saved_environs.lock().clone();
    let child_env_snapshot: Vec<(u64, u64)> = if !saved_parent_env.is_empty() {
        let snap: Vec<(u64, u64)> = saved_parent_env
            .iter()
            .filter_map(|&(addr, _)| read_user_pod::<u64>(addr).ok().map(|v| (addr, v)))
            .collect();
        for &(addr, old_val) in &saved_parent_env {
            let _ = write_user_pod::<u64>(addr, old_val);
        }
        snap
    } else {
        Vec::new()
    };

    let cmdline = if argv.is_empty() { vec![exe_path.clone()] } else { argv };
    // Dynamic Linux-style kernel heap growth on heavy concurrent workloads:
    // no spinlocks are held here and local IRQs are unmasked.
    let heap_free = crate::HEAP.capacity_bytes().saturating_sub(crate::HEAP.used_bytes());
    if heap_free < 128 * 1024 * 1024 {
        if crate::heap_growth::ensure_bytes(env.frames, 128 * 1024 * 1024).is_err() {
            let _ = crate::heap_growth::ensure_bytes(env.frames, 32 * 1024 * 1024);
        }
    }
    let prev_vm_mask = proc_ref.current_vm().read().used_cpus.clone();
    let (new_vm, new_entry, new_sp, s_lo, s_hi) =
        match prepare_fresh_vm_for_exec(env, backend, &exe_path, &cmdline, &envp) {
            Ok(v) => v,
            Err(e) => {
                set_scheduler_vm_mask(Some(prev_vm_mask));
                for &(addr, cur_val) in &child_env_snapshot {
                    let _ = write_user_pod::<u64>(addr, cur_val);
                }
                return e;
            }
        };
    proc_ref.vfork_saved_environs.lock().clear();

    // Replace process VM, retiring old VM ONLY if exclusively owned by this process!
    let old_vm = {
        let mut guard = proc_ref.vm.lock();
        core::mem::replace(&mut *guard, Arc::new(spin::RwLock::new(new_vm)))
    };
    if let Ok(exclusive_old) = Arc::try_unwrap(old_vm) {
        let mut old = exclusive_old.into_inner();
        old.note_current_cpu();
        let flushes = old.collect_shared_flushes(0, u64::MAX);
        if !flushes.is_empty() {
            let _ = flush_shared_ranges(&flushes);
        }
        old.retire_all(env);
    }
    if let Ok(home) = crate::browser_smp::homes().current() {
        home.reset_current_fork_util();
    }
    proc_ref.used_cpus.store(
        crate::arch::runtime::current_cpu_index()
            .map(|c| 1u64 << c)
            .unwrap_or(u64::MAX),
        Ordering::Release,
    );

    *proc_ref.exe_path.lock() = canonicalize_exe_path(backend, &exe_path);
    *proc_ref.cmdline.lock() = cmdline;
    proc_ref.environ_addrs.lock().clear();
    *proc_ref.libc_fork_redirect.lock() = None;
    proc_ref.close_cloexec_descs();

    // Look up current thread slot BEFORE zeroing FS_BASE so we always update THIS thread's slot!
    let exec_slot = find_current_thread_slot(frame.rsp);
    write_fs_base(0);
    if let Some(idx) = exec_slot {
        let old_fs = THREAD_SLOTS[idx].fs_base.load(Ordering::Acquire);
        let old_lo = THREAD_SLOTS[idx].user_stack_lo.load(Ordering::Acquire);
        crate::arch::linux_syscall::invalidate_fast_cache(old_fs, old_lo);
        THREAD_SLOTS[idx].fs_base.store(0, Ordering::Release);
        THREAD_SLOTS[idx].clear_child_tid.store(0, Ordering::Release);
        THREAD_SLOTS[idx].user_stack_lo.store(s_lo, Ordering::Release);
        THREAD_SLOTS[idx].user_stack_hi.store(s_hi, Ordering::Release);
    }

    // Wake vfork parent now that child has its own independent VM and stack!
    proc_ref.signal_vfork_done();

    // Overwrite syscall frame so aluminos_linux_return_from_frame jumps straight into new _start!
    *frame = LinuxSyscallFrame {
        rax: 0,
        rdi: 0,
        rsi: 0,
        rdx: 0,
        r10: 0,
        r8: 0,
        r9: 0,
        rcx: new_entry,
        r11: 0x202,
        rsp: new_sp,
        rbp: 0,
        rbx: 0,
        r12: 0,
        r13: 0,
        r14: 0,
        r15: 0,
        mxcsr: 0x1f80,
        _pad: 0,
        _pad2: 0,
        xmm: [[0; 2]; 16],
    };
    0
}

fn sys_wait4_inner(proc_ref: &Arc<LinuxProcess>, target_pid: i32, options: i32) -> Result<(i32, i32), i64> {
    let nohang = (options & WNOHANG) != 0;
    loop {
        let seq = proc_ref.child_exit_seq.load(Ordering::SeqCst);
        let mut has_matching_child = false;
        let mut exited_pid = None;
        let mut exited_code = 0i32;
        let mut reaped = None;
        {
            let mut map = PROCESSES.lock();
            for (&cid, cproc) in map.iter() {
                if cproc.ppid != proc_ref.pid {
                    continue;
                }
                if target_pid > 0 && cid != target_pid {
                    continue;
                }
                has_matching_child = true;
                if cproc.exited.load(Ordering::Acquire) {
                    exited_pid = Some(cid);
                    exited_code = cproc.exit_code.load(Ordering::Acquire);
                    break;
                }
            }
            if let Some(cid) = exited_pid {
                if map.remove(&cid).is_some() {
                    reaped = Some((cid, (exited_code & 0xff) << 8));
                }
            }
        }
        if let Some(res) = reaped {
            return Ok(res);
        }
        if !has_matching_child {
            return Err(ECHILD);
        }
        if nohang {
            return Ok((0, 0));
        }
        if proc_ref.exiting.load(Ordering::Acquire) {
            return Err(EINTR);
        }
        // Short adaptive spin before blocking so fast-exiting children (spawn_exec_exit)
        // avoid a scheduler sleep + IPI round-trip when exit arrives within ~2-3 us.
        let mut quick_wake = false;
        for _ in 0..120u32 {
            if proc_ref.child_exit_seq.load(Ordering::Acquire) != seq
                || proc_ref.exiting.load(Ordering::Acquire)
            {
                quick_wake = true;
                break;
            }
            core::hint::spin_loop();
        }
        if quick_wake {
            continue;
        }
        let (Ok(home), Ok(tok)) = (crate::browser_smp::homes().current(), WaitToken::new()) else {
            core::hint::spin_loop();
            continue;
        };
        let tok = Arc::new(tok);
        {
            let mut waiters = proc_ref.child_exit_waiters.lock();
            if proc_ref.child_exit_seq.load(Ordering::SeqCst) != seq {
                continue;
            }
            waiters.push(tok.clone());
        }
        let _ = home.wait(&tok, None, &mut || {
            proc_ref.child_exit_seq.load(Ordering::SeqCst) == seq
                && !proc_ref.exiting.load(Ordering::Acquire)
        });
    }
}

fn sys_wait4(proc_ref: &Arc<LinuxProcess>, target_pid: i32, wstatus_ptr: u64, options: i32, rusage_ptr: u64) -> i64 {
    match sys_wait4_inner(proc_ref, target_pid, options) {
        Ok((cid, wstatus)) => {
            if cid > 0 {
                if wstatus_ptr != 0 {
                    let _ = write_user_pod(wstatus_ptr, wstatus);
                }
                if rusage_ptr != 0 {
                    let _ = write_user_pod(rusage_ptr, LinuxRusage::default());
                }
            }
            cid as i64
        }
        Err(e) => e,
    }
}

fn check_desc_ready(proc_ref: &LinuxProcess, num: i32, want: i16) -> i16 {
    let Ok(slot) = proc_ref.get_desc(num) else {
        return POLLNVAL;
    };
    let mut rev: i16 = 0;
    match &slot.open.kind {
        DescKind::StdinNull => {
            if (want & POLLIN) != 0 {
                rev |= POLLIN | POLLHUP;
            }
        }
        DescKind::Console { .. } => {
            if (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
        }
        DescKind::Regular(_) | DescKind::Tmpfs(_) | DescKind::Virtual { .. } | DescKind::MemFd(_) => {
            if (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
        }
        DescKind::PipeRead(pipe) => {
            let st = pipe.state.lock();
            if !st.buf.is_empty() && (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if st.writers == 0 {
                rev |= POLLHUP;
            }
        }
        DescKind::PipeWrite(pipe) => {
            let st = pipe.state.lock();
            if st.readers == 0 {
                rev |= POLLERR;
            } else if st.buf.len() < PIPE_CAPACITY && (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
        }
        DescKind::SocketPair { rx, tx } => {
            {
                let st = rx.state.lock();
                if !st.buf.is_empty() && (want & POLLIN) != 0 {
                    rev |= POLLIN;
                }
                if st.writers == 0 {
                    rev |= POLLHUP;
                }
            }
            {
                let st = tx.state.lock();
                if st.readers == 0 {
                    rev |= POLLERR;
                } else if st.buf.len() < PIPE_CAPACITY && (want & POLLOUT) != 0 {
                    rev |= POLLOUT;
                }
            }
        }
        DescKind::EventFd(ev) => {
            let st = ev.state.lock();
            if st.counter > 0 && (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
        }
        DescKind::TimerFd(tf) => {
            if let Ok(env) = host_env() {
                let dl = tf.state.lock().next_deadline_ns;
                if dl != 0 && now_monotonic_ns(env) >= dl && (want & POLLIN) != 0 {
                    rev |= POLLIN;
                }
            }
        }
        DescKind::NetTcp(sock) => {
            let st = sock.state.lock();
            match st.phase {
                NetTcpPhase::Connecting => {}
                NetTcpPhase::Failed(_) => {
                    rev |= POLLERR | POLLHUP;
                    if (want & (POLLOUT | POLLWRNORM)) != 0 {
                        rev |= want & (POLLOUT | POLLWRNORM);
                    }
                }
                NetTcpPhase::Closed => {
                    rev |= POLLHUP;
                    if (want & (POLLIN | POLLRDNORM)) != 0 {
                        rev |= want & (POLLIN | POLLRDNORM);
                    }
                }
                NetTcpPhase::Connected => {
                    if (!st.rx_queue.is_empty() || st.peer_eof) && (want & (POLLIN | POLLRDNORM)) != 0 {
                        rev |= want & (POLLIN | POLLRDNORM);
                    }
                    if st.peer_eof {
                        rev |= POLLHUP;
                    }
                    if st.tx_writable && st.tx_queue.len() < 256 * 1024 && (want & (POLLOUT | POLLWRNORM)) != 0 {
                        rev |= want & (POLLOUT | POLLWRNORM);
                    }
                }
                NetTcpPhase::Unbound => {}
            }
        }
        DescKind::NetUdpDns(sock) => {
            let st = sock.state.lock();
            if !st.responses.is_empty() && (want & (POLLIN | POLLRDNORM)) != 0 {
                rev |= want & (POLLIN | POLLRDNORM);
            }
            if (want & (POLLOUT | POLLWRNORM)) != 0 {
                rev |= want & (POLLOUT | POLLWRNORM);
            }
        }
        DescKind::SignalFd | DescKind::Epoll(_) => {}
    }
    rev
}

/// Register `tok` on `target`'s waitqueue and simultaneously recheck readiness under the
/// same lock (eliminating lost-wakeup races). Returns `(revents, extra_deadline_ns, needs_net_poll)`.
fn register_desc_waiter(
    proc_ref: &LinuxProcess,
    target: i32,
    want: i16,
    tok: &Arc<WaitSignal>,
) -> (i16, Option<u64>, bool) {
    let Ok(slot) = proc_ref.get_desc(target) else {
        return (POLLNVAL, None, false);
    };
    let mut rev: i16 = 0;
    let mut extra_dl: Option<u64> = None;
    let mut needs_net = false;
    match &slot.open.kind {
        DescKind::StdinNull
        | DescKind::Console { .. }
        | DescKind::Regular(_)
        | DescKind::Tmpfs(_)
        | DescKind::Virtual { .. }
        | DescKind::MemFd(_) => {
            if (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
        }
        DescKind::PipeRead(pipe) => {
            let mut st = pipe.state.lock();
            if !st.buf.is_empty() && (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if st.writers == 0 {
                rev |= POLLHUP;
            }
            if rev == 0 {
                st.waiters.push(tok.clone());
            }
        }
        DescKind::PipeWrite(pipe) => {
            let mut st = pipe.state.lock();
            if st.readers == 0 {
                rev |= POLLERR;
            } else if st.buf.len() < PIPE_CAPACITY && (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
            if rev == 0 {
                st.waiters.push(tok.clone());
            }
        }
        DescKind::SocketPair { rx, tx } => {
            {
                let mut st = rx.state.lock();
                if !st.buf.is_empty() && (want & POLLIN) != 0 {
                    rev |= POLLIN;
                }
                if st.writers == 0 {
                    rev |= POLLHUP;
                }
                if rev == 0 && (want & POLLIN) != 0 {
                    st.waiters.push(tok.clone());
                }
            }
            {
                let mut st = tx.state.lock();
                let mut wrev = 0i16;
                if st.readers == 0 {
                    wrev |= POLLERR;
                } else if st.buf.len() < PIPE_CAPACITY && (want & POLLOUT) != 0 {
                    wrev |= POLLOUT;
                }
                rev |= wrev;
                if wrev == 0 && (want & POLLOUT) != 0 {
                    st.waiters.push(tok.clone());
                }
            }
        }
        DescKind::EventFd(ev) => {
            let mut st = ev.state.lock();
            if st.counter > 0 && (want & POLLIN) != 0 {
                rev |= POLLIN;
            }
            if (want & POLLOUT) != 0 {
                rev |= POLLOUT;
            }
            if rev == 0 {
                st.waiters.push(tok.clone());
            }
        }
        DescKind::TimerFd(tf) => {
            if let Ok(env) = host_env() {
                let dl = tf.state.lock().next_deadline_ns;
                if dl != 0 {
                    if now_monotonic_ns(env) >= dl && (want & POLLIN) != 0 {
                        rev |= POLLIN;
                    } else if (want & POLLIN) != 0 {
                        extra_dl = Some(dl);
                    }
                }
            }
        }
        DescKind::NetTcp(sock) => {
            let mut st = sock.state.lock();
            match st.phase {
                NetTcpPhase::Failed(_) => rev |= POLLERR | POLLHUP | (want & (POLLIN | POLLOUT)),
                NetTcpPhase::Closed => rev |= POLLHUP | (want & POLLIN),
                NetTcpPhase::Connected => {
                    if (!st.rx_queue.is_empty() || st.peer_eof) && (want & POLLIN) != 0 {
                        rev |= POLLIN;
                    }
                    if st.peer_eof && (want & (EPOLLRDHUP as i16)) != 0 {
                        rev |= EPOLLRDHUP as i16;
                    }
                    if (st.tx_writable || st.tx_queue.len() < LINUX_NET_BUF_CAP) && (want & POLLOUT) != 0 {
                        rev |= POLLOUT;
                    }
                }
                NetTcpPhase::Connecting | NetTcpPhase::Unbound => {}
            }
            if rev == 0 {
                st.waiters.push(tok.clone());
            }
        }
        DescKind::NetUdpDns(_) => {
            rev = check_desc_ready(proc_ref, target, want);
            if rev == 0 {
                needs_net = true;
            }
        }
        DescKind::SignalFd | DescKind::Epoll(_) => {}
    }
    (rev, extra_dl, needs_net)
}

// --- Master Linux x86_64 Syscall Dispatcher ---

fn dispatch_syscall_fallback(
    cur_slot: Option<usize>,
    frame: &mut LinuxSyscallFrame,
    exit_req: &mut Option<(i32, u64)>,
) -> i64 {
    let proc_arc = {
        let slot_pid = cur_slot
            .map(|i| THREAD_SLOTS[i].pid.load(Ordering::Acquire))
            .unwrap_or(0);
        let map = PROCESSES.lock();
        if slot_pid != 0 {
            map.get(&slot_pid).cloned()
        } else if map.len() == 1 {
            map.values().next().cloned()
        } else {
            None
        }
    };
    let Some(proc_arc) = proc_arc else {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: linux-slot-miss nr={} rsp={:#x} fs={:#x}",
            frame.rax,
            frame.rsp,
            read_fs_base()
        ));
        return ENOSYS;
    };
    dispatch_syscall_inner(&proc_arc, cur_slot, frame, exit_req)
}

extern "C" fn linux_syscall_dispatch(frame: &mut LinuxSyscallFrame) -> i64 {
    let cur_slot = find_current_thread_slot(frame.rsp);
    let mut exit_req: Option<(i32, u64)> = None;
    let nr = frame.rax;
    let res = if let Some(sidx) = cur_slot {
        if nr == SYS_GETPID {
            let sc = &THREAD_SLOTS[sidx].syscall_count;
            sc.store(sc.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
            return THREAD_SLOTS[sidx].pid.load(Ordering::Relaxed) as i64;
        }
        if nr == SYS_GETTID {
            let sc = &THREAD_SLOTS[sidx].syscall_count;
            sc.store(sc.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
            return THREAD_SLOTS[sidx].tid.load(Ordering::Relaxed) as i64;
        }
        if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
            prof_add_cpu_syscall(cpu);
        }
        let prof_idx: Option<usize> = match nr {
            SYS_MADVISE => {
                prof_add(PROF_MADVISE_CALLS, 1);
                Some(PROF_MADVISE_NS)
            }
            SYS_MMAP => Some(PROF_MMAP_NS),
            SYS_MUNMAP => Some(PROF_MUNMAP_NS),
            SYS_MPROTECT => Some(PROF_MPROTECT_NS),
            SYS_OPEN | SYS_OPENAT => Some(PROF_OPEN_NS),
            SYS_STAT | SYS_LSTAT | SYS_NEWFSTATAT | SYS_STATX => Some(PROF_STAT_NS),
            SYS_READ | SYS_PREAD64 | SYS_READV => Some(PROF_READ_NS),
            SYS_WRITE | SYS_PWRITE64 | SYS_WRITEV => Some(PROF_WRITE_NS),
            SYS_FUTEX => Some(PROF_FUTEX_NS),
            SYS_CLONE | SYS_CLONE3 | SYS_VFORK | SYS_FORK | SYS_EXECVE => Some(PROF_SPAWN_EXEC_NS),
            _ => None,
        };
        let t0 = if prof_idx.is_some() {
            host_env().map_or(0, |e| e.host.now_ns())
        } else {
            0
        };
        let guard = THREAD_SLOT_PROCS[sidx].0.read();
        let r = if let Some(ref proc_arc) = *guard {
            let r = dispatch_syscall_inner(proc_arc, Some(sidx), frame, &mut exit_req);
            drop(guard);
            r
        } else {
            drop(guard);
            dispatch_syscall_fallback(cur_slot, frame, &mut exit_req)
        };
        if let Some(idx) = prof_idx {
            if t0 != 0 {
                if let Ok(env) = host_env() {
                    prof_add(idx, env.host.now_ns().saturating_sub(t0));
                }
            }
        }
        r
    } else {
        dispatch_syscall_fallback(cur_slot, frame, &mut exit_req)
    };
    if let Some((code, ersp)) = exit_req {
        // SAFETY: all local locks and Arc guards have been dropped above before unwinding.
        unsafe { exit_thread(code, ersp) };
    }
    res
}

fn dispatch_syscall_inner(
    proc_arc: &Arc<LinuxProcess>,
    cur_slot: Option<usize>,
    frame: &mut LinuxSyscallFrame,
    exit_req: &mut Option<(i32, u64)>,
) -> i64 {
    proc_arc.note_current_cpu();
    if proc_arc.exiting.load(Ordering::Acquire) {
        if let Some(sidx) = cur_slot {
            let ersp = THREAD_SLOTS[sidx].enter_rsp.load(Ordering::Acquire);
            if ersp != 0 {
                let code = proc_arc.exit_code.load(Ordering::Acquire);
                *exit_req = Some((code, ersp));
                return 0;
            }
        }
    }
    if let Some(sidx) = cur_slot {
        let sc = &THREAD_SLOTS[sidx].syscall_count;
        sc.store(sc.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
        THREAD_SLOTS[sidx].last_nr.store(frame.rax, Ordering::Relaxed);
    } else {
        proc_arc.syscall_count.fetch_add(1, Ordering::Relaxed);
    }
    let nr = frame.rax;
    let a0 = frame.rdi;
    let a1 = frame.rsi;
    let a2 = frame.rdx;
    let a3 = frame.r10;
    let a4 = frame.r8;
    let a5 = frame.r9;

    let result = match nr {
        SYS_READ => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_read_desc(&proc_arc, cur_slot, &s.open, a1, a2 as usize, None),
            Err(e) => e,
        },
        SYS_PREAD64 => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_read_desc(&proc_arc, cur_slot, &s.open, a1, a2 as usize, Some(a3)),
            Err(e) => e,
        },
        SYS_WRITE => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_write_desc(&proc_arc, cur_slot, &s.open, a1, a2 as usize, None),
            Err(e) => e,
        },
        SYS_PWRITE64 => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_write_desc(&proc_arc, cur_slot, &s.open, a1, a2 as usize, Some(a3)),
            Err(e) => e,
        },
        SYS_READV | SYS_PREADV | SYS_PREADV2 => {
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let iovcnt = (a2 as i32).clamp(0, 1024) as usize;
            let mut off = if nr == SYS_READV { None } else { Some(a3) };
            let mut total = 0i64;
            for i in 0..iovcnt {
                let Ok(iov) = read_user_pod::<LinuxIovec>(a1 + (i * size_of::<LinuxIovec>()) as u64) else {
                    return EFAULT;
                };
                if iov.iov_len == 0 {
                    continue;
                }
                let n = sys_read_desc(&proc_arc, cur_slot, &slot.open, iov.iov_base, iov.iov_len as usize, off);
                if n < 0 {
                    return if total > 0 { total } else { n };
                }
                total += n;
                if let Some(o) = off.as_mut() {
                    *o += n as u64;
                }
                if (n as u64) < iov.iov_len {
                    break;
                }
            }
            total
        }
        SYS_WRITEV | SYS_PWRITEV | SYS_PWRITEV2 => {
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let iovcnt = (a2 as i32).clamp(0, 1024) as usize;
            let mut off = if nr == SYS_WRITEV { None } else { Some(a3) };
            let mut total = 0i64;
            for i in 0..iovcnt {
                let Ok(iov) = read_user_pod::<LinuxIovec>(a1 + (i * size_of::<LinuxIovec>()) as u64) else {
                    return EFAULT;
                };
                if iov.iov_len == 0 {
                    continue;
                }
                let n = sys_write_desc(&proc_arc, cur_slot, &slot.open, iov.iov_base, iov.iov_len as usize, off);
                if n < 0 {
                    return if total > 0 { total } else { n };
                }
                total += n;
                if let Some(o) = off.as_mut() {
                    *o += n as u64;
                }
            }
            total
        }
        SYS_OPEN => sys_openat(&proc_arc, AT_FDCWD, a0, a1 as u32, a2 as u32),
        SYS_CREAT => sys_openat(&proc_arc, AT_FDCWD, a0, O_CREAT | O_WRONLY | O_TRUNC, a1 as u32),
        SYS_OPENAT => sys_openat(&proc_arc, a0 as i32, a1, a2 as u32, a3 as u32),
        SYS_CLOSE => match proc_arc.close_desc(a0 as i32) {
            Ok(()) => 0,
            Err(e) => e,
        },
        SYS_CLOSE_RANGE => {
            let first = a0 as u32;
            let last = a1 as u32;
            if first > last {
                return EINVAL;
            }
            let to_close = proc_arc.descs.nums_in_range(first, last);
            for k in to_close {
                let _ = proc_arc.close_desc(k);
            }
            0
        }
        SYS_LSEEK => {
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let delta = a1 as i64;
            let whence = a2 as i32;
            match &slot.open.kind {
                DescKind::Regular(reg) => {
                    let cur = reg.offset.load(Ordering::Acquire) as i64;
                    let next = match whence {
                        SEEK_SET => delta,
                        SEEK_CUR => cur.saturating_add(delta),
                        SEEK_END => {
                            let end = get_backend()
                                .and_then(|b| b.metadata(&reg.file.0).map_err(map_native_err))
                                .map_or(0, |m| m.length as i64);
                            end.saturating_add(delta)
                        }
                        _ => return EINVAL,
                    };
                    if next < 0 {
                        return EINVAL;
                    }
                    reg.offset.store(next as u64, Ordering::Release);
                    if reg.is_dir && next == 0 {
                        *reg.dir_snap.lock() = None;
                        reg.dir_idx.store(0, Ordering::Release);
                    }
                    next
                }
                DescKind::Tmpfs(tmp) => {
                    let cur = tmp.offset.load(Ordering::Acquire) as i64;
                    let next = match whence {
                        SEEK_SET => delta,
                        SEEK_CUR => cur.saturating_add(delta),
                        SEEK_END => {
                            let end = match tmp.node.as_ref() {
                                crate::linux_tmpfs::TmpfsNode::File(f) => f.len() as i64,
                                _ => 0,
                            };
                            end.saturating_add(delta)
                        }
                        _ => return EINVAL,
                    };
                    if next < 0 {
                        return EINVAL;
                    }
                    tmp.offset.store(next as u64, Ordering::Release);
                    if tmp.node.is_dir() && next == 0 {
                        *tmp.dir_snap.lock() = None;
                        tmp.dir_idx.store(0, Ordering::Release);
                    }
                    next
                }
                DescKind::MemFd(mf) => {
                    let cur = mf.offset.load(Ordering::Acquire) as i64;
                    let end = mf.data.lock().len() as i64;
                    let next = match whence {
                        SEEK_SET => delta,
                        SEEK_CUR => cur.saturating_add(delta),
                        SEEK_END => end.saturating_add(delta),
                        _ => return EINVAL,
                    };
                    if next < 0 {
                        return EINVAL;
                    }
                    mf.offset.store(next as u64, Ordering::Release);
                    next
                }
                DescKind::Virtual { data, offset, .. } => {
                    let cur = offset.load(Ordering::Acquire) as i64;
                    let next = match whence {
                        SEEK_SET => delta,
                        SEEK_CUR => cur.saturating_add(delta),
                        SEEK_END => (data.len() as i64).saturating_add(delta),
                        _ => return EINVAL,
                    };
                    if next < 0 {
                        return EINVAL;
                    }
                    offset.store(next as u64, Ordering::Release);
                    next
                }
                _ => ESPIPE,
            }
        }
        SYS_STAT => match stat_for_at(&proc_arc, AT_FDCWD, a0, 0) {
            Ok(st) => write_user_pod(a1, st).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_LSTAT => match stat_for_at(&proc_arc, AT_FDCWD, a0, AT_SYMLINK_NOFOLLOW) {
            Ok(st) => write_user_pod(a1, st).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_FSTAT => match stat_for_desc(&proc_arc, a0 as i32) {
            Ok(st) => write_user_pod(a1, st).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_NEWFSTATAT => match stat_for_at(&proc_arc, a0 as i32, a1, a3 as i32) {
            Ok(st) => write_user_pod(a2, st).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_STATX => match stat_for_at(&proc_arc, a0 as i32, a1, a2 as i32) {
            Ok(st) => write_user_pod(a4, linux_stat_to_statx(&st)).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_ACCESS => match stat_for_at(&proc_arc, AT_FDCWD, a0, 0) {
            Ok(st) => check_access_mode(&st, a1 as u32),
            Err(e) => e,
        },
        SYS_FACCESSAT | SYS_FACCESSAT2 => match stat_for_at(&proc_arc, a0 as i32, a1, 0) {
            Ok(st) => check_access_mode(&st, a2 as u32),
            Err(e) => e,
        },
        SYS_GETDENTS64 => sys_getdents64(&proc_arc, a0 as i32, a1, a2 as usize),
        SYS_GETCWD => {
            let cwd = proc_arc.cwd.read();
            let need = cwd.len() + 1;
            if (a1 as usize) < need {
                return ERANGE;
            }
            let mut stack_buf = [0u8; 512];
            if need <= stack_buf.len() {
                stack_buf[..cwd.len()].copy_from_slice(cwd.as_bytes());
                stack_buf[cwd.len()] = 0;
                drop(cwd);
                return match write_user_bytes(a0, &stack_buf[..need]) {
                    Ok(()) => need as i64,
                    Err(e) => e,
                };
            }
            let mut bytes = cwd.clone().into_bytes();
            drop(cwd);
            bytes.push(0);
            match write_user_bytes(a0, &bytes) {
                Ok(()) => bytes.len() as i64,
                Err(e) => e,
            }
        }
        SYS_CHDIR => {
            let raw = match read_user_cstr(a0, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm = match proc_ref_resolve(&proc_arc, AT_FDCWD, &raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                return match crate::linux_tmpfs::global().lookup(rel, true) {
                    Ok(n) if n.is_dir() => {
                        *proc_arc.cwd.write() = norm;
                        0
                    }
                    Ok(_) => ENOTDIR,
                    Err(e) => e,
                };
            }
            let Ok(backend) = get_backend() else { return EIO };
            match path_metadata_with_overlay(backend, &norm, true) {
                Ok(m) if m.kind == FileKind::Directory => {
                    *proc_arc.cwd.write() = norm;
                    0
                }
                Ok(_) => ENOTDIR,
                Err(e) => e,
            }
        }
        SYS_FCHDIR => {
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            match &slot.open.kind {
                DescKind::Regular(reg) if reg.is_dir => {
                    *proc_arc.cwd.write() = reg.path.to_string_owned();
                    0
                }
                DescKind::Tmpfs(tmp) if tmp.node.is_dir() => {
                    *proc_arc.cwd.write() = tmp.path.to_string_owned();
                    0
                }
                _ => ENOTDIR,
            }
        }
        SYS_MKDIR | SYS_MKDIRAT => {
            let (dir_num, path_ptr, mode) = if nr == SYS_MKDIR {
                (AT_FDCWD, a0, a1 as u32)
            } else {
                (a0 as i32, a1, a2 as u32)
            };
            let raw = match read_user_cstr(path_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm = match proc_arc.resolve_path(dir_num, &raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let m = mode & !proc_arc.umask_val.load(Ordering::Relaxed);
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                let now_ns = host_env().map_or(0, |e| {
                    let ts = now_wall_ts(e);
                    (ts.tv_sec.max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_add(ts.tv_nsec.max(0) as u64)
                });
                return crate::linux_tmpfs::global().mkdir(rel, m, now_ns).map_or_else(|e| e, |_| 0);
            }
            let Ok(backend) = get_backend() else { return EIO };
            let perms = CreationPermissions {
                owner: NativePermissions { read: (m & 0o400) != 0, write: (m & 0o200) != 0, execute: (m & 0o100) != 0 },
                group: NativePermissions { read: (m & 0o040) != 0, write: (m & 0o020) != 0, execute: (m & 0o010) != 0 },
                other: NativePermissions { read: (m & 0o004) != 0, write: (m & 0o002) != 0, execute: (m & 0o001) != 0 },
            };
            backend.create_directory(norm.as_bytes(), perms).map_or_else(map_native_err, |_| 0)
        }
        SYS_UNLINK | SYS_RMDIR | SYS_UNLINKAT => {
            let (dir_num, path_ptr, is_dir) = match nr {
                SYS_UNLINK => (AT_FDCWD, a0, false),
                SYS_RMDIR => (AT_FDCWD, a0, true),
                _ => (a0 as i32, a1, (a2 as i32 & AT_REMOVEDIR) != 0),
            };
            let raw_buf = match read_user_cstr_buf(path_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm_buf = match proc_arc.resolve_path_buf(dir_num, raw_buf) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let norm = norm_buf.as_str();
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(norm) {
                let now_ns = host_env().map_or(0, |e| {
                    let ts = now_wall_ts(e);
                    (ts.tv_sec.max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_add(ts.tv_nsec.max(0) as u64)
                });
                let res = if is_dir {
                    crate::linux_tmpfs::global().rmdir(rel, now_ns)
                } else {
                    crate::linux_tmpfs::global().unlink(rel, now_ns)
                };
                return res.map_or_else(|e| e, |_| 0);
            }
            let Ok(backend) = get_backend() else { return EIO };
            evict_shared_ro_path(backend, &norm);
            proc_arc.forget_stable_ino(&norm);
            backend.remove(norm.as_bytes(), is_dir).map_or_else(map_native_err, |_| 0)
        }
        SYS_RENAME | SYS_RENAMEAT | SYS_RENAMEAT2 => {
            let (old_dir, old_ptr, new_dir, new_ptr) = if nr == SYS_RENAME {
                (AT_FDCWD, a0, AT_FDCWD, a1)
            } else {
                (a0 as i32, a1, a2 as i32, a3)
            };
            let old_raw = match read_user_cstr(old_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let new_raw = match read_user_cstr(new_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let old_norm = match proc_arc.resolve_path(old_dir, &old_raw) { Ok(p) => p, Err(e) => return e };
            let new_norm = match proc_arc.resolve_path(new_dir, &new_raw) { Ok(p) => p, Err(e) => return e };
            match (
                crate::linux_tmpfs::strip_tmpfs_prefix(&old_norm),
                crate::linux_tmpfs::strip_tmpfs_prefix(&new_norm),
            ) {
                (Some(old_rel), Some(new_rel)) => {
                    let now_ns = host_env().map_or(0, |e| {
                        let ts = now_wall_ts(e);
                        (ts.tv_sec.max(0) as u64)
                            .saturating_mul(1_000_000_000)
                            .saturating_add(ts.tv_nsec.max(0) as u64)
                    });
                    return crate::linux_tmpfs::global()
                        .rename(old_rel, new_rel, now_ns)
                        .map_or_else(|e| e, |_| 0);
                }
                (Some(_), None) | (None, Some(_)) => return EXDEV,
                (None, None) => {}
            }
            let Ok(backend) = get_backend() else { return EIO };
            evict_shared_ro_path(backend, &old_norm);
            evict_shared_ro_path(backend, &new_norm);
            proc_arc.forget_stable_ino(&old_norm);
            proc_arc.forget_stable_ino(&new_norm);
            backend
                .rename(None, old_norm.as_bytes(), None, new_norm.as_bytes())
                .map_or_else(map_native_err, |_| 0)
        }
        SYS_READLINK | SYS_READLINKAT => {
            let (dir_num, path_ptr, buf_ptr, bufsiz) = if nr == SYS_READLINK {
                (AT_FDCWD, a0, a1, a2 as usize)
            } else {
                (a0 as i32, a1, a2, a3 as usize)
            };
            if bufsiz == 0 {
                return 0;
            }
            let raw = match read_user_cstr_buf(path_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let norm_buf = match proc_arc.resolve_path_buf(dir_num, raw) { Ok(p) => p, Err(e) => return e };
            let norm = norm_buf.as_str();
            if let Some(VirtualPath::ProcSelfExe) = classify_virtual_path(norm) {
                let exe = proc_arc.exe_path.lock().clone();
                let bytes = exe.as_bytes();
                let n = bytes.len().min(bufsiz);
                return write_user_bytes(buf_ptr, &bytes[..n]).map_or(EFAULT, |_| n as i64);
            }
            if let Some(VirtualPath::ProcSelfFd(n)) = classify_virtual_path(norm) {
                let target = match proc_arc.get_desc(n) {
                    Ok(s) => match &s.open.kind {
                        DescKind::Regular(r) => r.path.to_string_owned(),
                        DescKind::Tmpfs(t) => t.path.to_string_owned(),
                        _ => format!("/dev/fd/{n}"),
                    },
                    Err(e) => return e,
                };
                let b = target.as_bytes();
                let take = b.len().min(bufsiz);
                return write_user_bytes(buf_ptr, &b[..take]).map_or(EFAULT, |_| take as i64);
            }
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(norm) {
                return match crate::linux_tmpfs::global().readlink(rel) {
                    Ok(target) => {
                        let b = target.as_bytes();
                        let take = b.len().min(bufsiz);
                        write_user_bytes(buf_ptr, &b[..take]).map_or(EFAULT, |_| take as i64)
                    }
                    Err(e) => e,
                };
            }
            let Ok(backend) = get_backend() else { return EIO };
            let mut stack_tmp = [0u8; 1024];
            let mut heap_tmp: Option<Vec<u8>> = None;
            let dst: &mut [u8] = if bufsiz <= stack_tmp.len() {
                &mut stack_tmp[..bufsiz]
            } else {
                let v = heap_tmp.insert(vec![0u8; bufsiz.min(4096)]);
                v.as_mut_slice()
            };
            match backend.readlink(norm.as_bytes(), dst) {
                Ok(n) => write_user_bytes(buf_ptr, &dst[..n]).map_or(EFAULT, |_| n as i64),
                Err(NativeError::Missing) => {
                    if let Some(alt) = overlay_fallback(norm) {
                        match backend.readlink(alt.as_bytes(), dst) {
                            Ok(n) => write_user_bytes(buf_ptr, &dst[..n]).map_or(EFAULT, |_| n as i64),
                            Err(e) => map_native_err(e),
                        }
                    } else {
                        ENOENT
                    }
                }
                Err(e) => map_native_err(e),
            }
        }
        SYS_FTRUNCATE => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            match &slot.open.kind {
                DescKind::Regular(reg) => {
                    let Ok(backend) = get_backend() else { return EIO };
                    evict_shared_ro_for_file(backend, &reg.file.0);
                    backend.truncate_file(&reg.file.0, a1).map_or_else(map_native_err, |_| 0)
                }
                DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                    crate::linux_tmpfs::TmpfsNode::File(f) => {
                        let now_ns = host_env().map_or(0, |e| {
                            let ts = now_wall_ts(e);
                            (ts.tv_sec.max(0) as u64)
                                .saturating_mul(1_000_000_000)
                                .saturating_add(ts.tv_nsec.max(0) as u64)
                        });
                        crate::linux_tmpfs::global().truncate_file(f, a1, now_ns);
                        if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
                            evict_shared_ro_inode(f.ino | (1u64 << 63));
                        }
                        0
                    }
                    _ => EINVAL,
                },
                DescKind::MemFd(mf) => {
                    mf.data.lock().resize(a1 as usize, 0);
                    0
                }
                _ => EINVAL,
            }
        }
        SYS_TRUNCATE => {
            let raw = match read_user_cstr(a0, 4096) { Ok(s) => s, Err(e) => return e };
            let norm = match proc_arc.resolve_path(AT_FDCWD, &raw) { Ok(p) => p, Err(e) => return e };
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                let node = match crate::linux_tmpfs::global().lookup(rel, true) {
                    Ok(n) => n,
                    Err(e) => return e,
                };
                return match node.as_ref() {
                    crate::linux_tmpfs::TmpfsNode::File(f) => {
                        let now_ns = host_env().map_or(0, |e| {
                            let ts = now_wall_ts(e);
                            (ts.tv_sec.max(0) as u64)
                                .saturating_mul(1_000_000_000)
                                .saturating_add(ts.tv_nsec.max(0) as u64)
                        });
                        crate::linux_tmpfs::global().truncate_file(f, a1, now_ns);
                        if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
                            evict_shared_ro_inode(f.ino | (1u64 << 63));
                        }
                        0
                    }
                    crate::linux_tmpfs::TmpfsNode::Dir(_) => EISDIR,
                    crate::linux_tmpfs::TmpfsNode::Symlink(_) => EINVAL,
                };
            }
            let Ok(backend) = get_backend() else { return EIO };
            evict_shared_ro_path(backend, &norm);
            let opts = OpenOptions {
                access: FileAccess::Write,
                create: false,
                exclusive: false,
                truncate: false,
                directory: false,
                follow_links: true,
                permissions: CreationPermissions::from(NativePermissions { read: true, write: true, execute: false }),
            };
            match backend.open(norm.as_bytes(), opts) {
                Ok(f) => backend.truncate_file(&f, a1).map_or_else(map_native_err, |_| 0),
                Err(e) => map_native_err(e),
            }
        }
        SYS_FSYNC | SYS_FDATASYNC => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let DescKind::Regular(reg) = &slot.open.kind else { return 0 };
            let Ok(backend) = get_backend() else { return EIO };
            backend
                .sync_file(&reg.file.0, nr == SYS_FDATASYNC)
                .map_or_else(map_native_err, |_| 0)
        }
        SYS_CHMOD | SYS_FCHMODAT => {
            let (dir_num, path_ptr, mode) = if nr == SYS_CHMOD {
                (AT_FDCWD, a0, a1 as u32)
            } else {
                (a0 as i32, a1, a2 as u32)
            };
            if let Ok(raw) = read_user_cstr(path_ptr, 4096) {
                if let Ok(norm) = proc_arc.resolve_path(dir_num, &raw) {
                    if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                        return crate::linux_tmpfs::global().chmod(rel, mode).map_or_else(|e| e, |_| 0);
                    }
                }
            }
            0
        }
        SYS_FCHMOD => {
            if let Ok(slot) = proc_arc.get_desc(a0 as i32) {
                if let DescKind::Tmpfs(tmp) = &slot.open.kind {
                    crate::linux_tmpfs::Tmpfs::chmod_node(&tmp.node, a1 as u32);
                }
            }
            0
        }
        SYS_SYNC | SYS_SYNCFS | SYS_FADVISE64 | SYS_READAHEAD | SYS_FLOCK | SYS_FALLOCATE
        | SYS_UTIMENSAT | SYS_CHOWN | SYS_FCHOWN | SYS_LCHOWN | SYS_FCHOWNAT => 0,
        SYS_UMASK => proc_arc.umask_val.swap((a0 as u32) & 0o777, Ordering::Relaxed) as i64,
        SYS_STATFS | SYS_FSTATFS => {
            let (total_bytes, free_bytes) = crate::ext4_mount::volume_space_bytes();
            let total_blocks = (total_bytes / 4096).max(1);
            let free_blocks = (free_bytes / 4096).min(total_blocks);
            let sf = LinuxStatfs {
                f_type: 0xef53,
                f_bsize: 4096,
                f_blocks: total_blocks,
                f_bfree: free_blocks,
                f_bavail: free_blocks,
                f_files: 32 * 1024 * 1024,
                f_ffree: 30 * 1024 * 1024,
                f_fsid: [1, 0],
                f_namelen: 255,
                f_frsize: 4096,
                f_flags: 0,
                f_spare: [0; 4],
            };
            write_user_pod(a1, sf).map_or(EFAULT, |_| 0)
        }
        SYS_MEMFD_CREATE => {
            let cloexec = (a1 as u32 & 1) != 0; // MFD_CLOEXEC
            let open = Arc::new(OpenDesc {
                kind: DescKind::MemFd(Arc::new(LinuxMemFd {
                    data: spin::Mutex::new(Vec::new()),
                    offset: AtomicU64::new(0),
                })),
                status_flags: AtomicU32::new(O_RDWR),
            });
            proc_arc.alloc_desc(0, open, cloexec) as i64
        }
        SYS_DUP => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            proc_arc.alloc_desc(0, slot.open, false) as i64
        }
        SYS_DUP2 | SYS_DUP3 => {
            let old_num = a0 as i32;
            let new_num = a1 as i32;
            let cloexec = nr == SYS_DUP3 && ((a2 as u32) & O_CLOEXEC) != 0;
            if new_num < 0 || new_num > 65535 {
                return EBADF;
            }
            let slot = match proc_arc.get_desc(old_num) { Ok(s) => s, Err(e) => return e };
            if old_num == new_num {
                return if nr == SYS_DUP3 { EINVAL } else { new_num as i64 };
            }
            if let Some(prev) = proc_arc.descs.insert_exact(new_num, DescSlot { open: slot.open, cloexec }) {
                drop_desc_cleanup(prev.open);
            }
            new_num as i64
        }
        SYS_PIPE | SYS_PIPE2 => {
            let flags = if nr == SYS_PIPE2 { a1 as u32 } else { 0 };
            let cloexec = (flags & O_CLOEXEC) != 0;
            let status = flags & O_NONBLOCK;
            let pipe = LinuxPipe::new();
            let r_num = proc_arc.alloc_desc(
                0,
                Arc::new(OpenDesc {
                    kind: DescKind::PipeRead(pipe.clone()),
                    status_flags: AtomicU32::new(O_RDONLY | status),
                }),
                cloexec,
            );
            let w_num = proc_arc.alloc_desc(
                0,
                Arc::new(OpenDesc {
                    kind: DescKind::PipeWrite(pipe),
                    status_flags: AtomicU32::new(O_WRONLY | status),
                }),
                cloexec,
            );
            write_user_pod(a0, [r_num, w_num]).map_or(EFAULT, |_| 0)
        }
        SYS_SOCKETPAIR => {
            let domain = a0 as u32;
            let sock_type = a1 as u32;
            if domain != AF_UNIX {
                return EAFNOSUPPORT;
            }
            let cloexec = (sock_type & SOCK_CLOEXEC) != 0;
            let nonblock = if (sock_type & SOCK_NONBLOCK) != 0 { O_NONBLOCK } else { 0 };
            let p1 = LinuxPipe::new();
            let p2 = LinuxPipe::new();
            let s0 = proc_arc.alloc_desc(
                0,
                Arc::new(OpenDesc {
                    kind: DescKind::SocketPair { rx: p1.clone(), tx: p2.clone() },
                    status_flags: AtomicU32::new(O_RDWR | nonblock),
                }),
                cloexec,
            );
            let s1 = proc_arc.alloc_desc(
                0,
                Arc::new(OpenDesc {
                    kind: DescKind::SocketPair { rx: p2, tx: p1 },
                    status_flags: AtomicU32::new(O_RDWR | nonblock),
                }),
                cloexec,
            );
            write_user_pod(a3, [s0, s1]).map_or(EFAULT, |_| 0)
        }
        SYS_SOCKET => {
            let domain = a0 as u32;
            let raw_type = a1 as u32;
            let sock_type = raw_type & SOCK_TYPE_MASK;
            let cloexec = (raw_type & SOCK_CLOEXEC) != 0;
            let nonblock = if (raw_type & SOCK_NONBLOCK) != 0 { O_NONBLOCK } else { 0 };
            if domain != AF_INET {
                return EAFNOSUPPORT;
            }
            match sock_type {
                SOCK_STREAM => {
                    let id = NEXT_NET_ID.fetch_add(1, Ordering::Relaxed);
                    let lport = 49152u16.wrapping_add((id as u16) & 0x3fff);
                    let sock = Arc::new(LinuxNetTcp {
                        id,
                        state: spin::Mutex::new(LinuxNetTcpState {
                            phase: NetTcpPhase::Unbound,
                            conn: None,
                            pending_connect: None,
                            pending_close: false,
                            peer_ip: [0; 4],
                            peer_port: 0,
                            local_ip: LINUX_LOCAL_IPV4.load(Ordering::Acquire).to_be_bytes(),
                            local_port: lport,
                            tx_queue: VecDeque::new(),
                            tx_writable: false,
                            rx_queue: VecDeque::new(),
                            peer_eof: false,
                            so_error: 0,
                            waiters: Vec::new(),
                        }),
                    });
                    LINUX_NET_TCP.lock().insert(id, sock.clone());
                    let open = Arc::new(OpenDesc {
                        kind: DescKind::NetTcp(sock),
                        status_flags: AtomicU32::new(O_RDWR | nonblock),
                    });
                    proc_arc.alloc_desc(0, open, cloexec) as i64
                }
                SOCK_DGRAM => {
                    let id = NEXT_NET_ID.fetch_add(1, Ordering::Relaxed);
                    let lport = 50000u16.wrapping_add((id as u16) & 0x3fff);
                    let sock = Arc::new(LinuxNetUdpDns {
                        state: spin::Mutex::new(LinuxNetUdpDnsState {
                            peer_ip: [127, 0, 0, 53],
                            peer_port: 53,
                            local_port: lport,
                            responses: VecDeque::new(),
                            pending_ids: Vec::new(),
                        }),
                    });
                    let open = Arc::new(OpenDesc {
                        kind: DescKind::NetUdpDns(sock),
                        status_flags: AtomicU32::new(O_RDWR | nonblock),
                    });
                    proc_arc.alloc_desc(0, open, cloexec) as i64
                }
                _ => EPROTONOSUPPORT,
            }
        }
        SYS_BIND => 0,
        SYS_CONNECT => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            if (a2 as usize) < size_of::<LinuxSockAddrIn>() {
                return EINVAL;
            }
            let Ok(sa) = read_user_pod::<LinuxSockAddrIn>(a1) else { return EFAULT };
            if u32::from(sa.sin_family) != AF_INET {
                return EAFNOSUPPORT;
            }
            let port = u16::from_be(sa.sin_port);
            let ip = sa.sin_addr;
            let nonblock = (slot.open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0;
            match &slot.open.kind {
                DescKind::NetUdpDns(sock) => {
                    let mut st = sock.state.lock();
                    st.peer_ip = ip;
                    st.peer_port = port;
                    0
                }
                DescKind::NetTcp(sock) => {
                    {
                        let mut st = sock.state.lock();
                        if st.phase == NetTcpPhase::Connected {
                            return EISCONN;
                        }
                        if st.phase == NetTcpPhase::Connecting {
                            return EAGAIN;
                        }
                        st.peer_ip = ip;
                        st.peer_port = port;
                        st.phase = NetTcpPhase::Connecting;
                        st.so_error = 0;
                        st.pending_connect = Some(NetEndpoint { address: ip, port });
                    }
                    wake_linux_net_worker();
                    if nonblock {
                        return EINPROGRESS;
                    }
                    let deadline = host_env()
                        .map_or(u64::MAX, |e| e.host.now_ns().saturating_add(15_000_000_000));
                    loop {
                        let phase = sock.state.lock().phase;
                        match phase {
                            NetTcpPhase::Connected => return 0,
                            NetTcpPhase::Failed(err) => return err,
                            NetTcpPhase::Closed => return ECONNREFUSED,
                            _ => {}
                        }
                        if proc_arc.exiting.load(Ordering::Acquire) {
                            return EINTR;
                        }
                        if host_env().is_ok_and(|e| e.host.now_ns() >= deadline) {
                            return ETIMEDOUT;
                        }
                        wake_linux_net_worker();
                        if let Ok(home) = crate::browser_smp::homes().current() {
                            home.yield_now();
                        } else {
                            core::hint::spin_loop();
                        }
                    }
                }
                _ => ENOTSOCK,
            }
        }
        SYS_GETSOCKNAME | SYS_GETPEERNAME => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let is_peer = nr == SYS_GETPEERNAME;
            let (ip, port) = match &slot.open.kind {
                DescKind::NetTcp(sock) => {
                    let st = sock.state.lock();
                    if is_peer {
                        if st.peer_port == 0 {
                            return ENOTCONN;
                        }
                        (st.peer_ip, st.peer_port)
                    } else {
                        let lip = if st.local_ip != [0; 4] {
                            st.local_ip
                        } else {
                            LINUX_LOCAL_IPV4.load(Ordering::Acquire).to_be_bytes()
                        };
                        (lip, st.local_port)
                    }
                }
                DescKind::NetUdpDns(sock) => {
                    let st = sock.state.lock();
                    if is_peer {
                        (st.peer_ip, st.peer_port)
                    } else {
                        ([127, 0, 0, 1], st.local_port)
                    }
                }
                _ => return ENOTSOCK,
            };
            let sa = LinuxSockAddrIn {
                sin_family: AF_INET as u16,
                sin_port: port.to_be(),
                sin_addr: ip,
                sin_zero: [0; 8],
            };
            if a1 != 0 && write_user_pod(a1, sa).is_err() {
                return EFAULT;
            }
            if a2 != 0 && write_user_pod::<u32>(a2, size_of::<LinuxSockAddrIn>() as u32).is_err() {
                return EFAULT;
            }
            0
        }
        SYS_SETSOCKOPT => 0,
        SYS_GETSOCKOPT => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let level = a1 as i32;
            let optname = a2 as i32;
            let val: i32 = if level == SOL_SOCKET && optname == SO_ERROR {
                match &slot.open.kind {
                    DescKind::NetTcp(sock) => {
                        let mut st = sock.state.lock();
                        let e = st.so_error;
                        st.so_error = 0;
                        e
                    }
                    _ => 0,
                }
            } else if level == SOL_SOCKET && optname == SO_TYPE {
                match &slot.open.kind {
                    DescKind::NetTcp(_) | DescKind::SocketPair { .. } => SOCK_STREAM as i32,
                    DescKind::NetUdpDns(_) => SOCK_DGRAM as i32,
                    _ => return ENOTSOCK,
                }
            } else {
                0
            };
            if a3 != 0 && write_user_pod::<i32>(a3, val).is_err() {
                return EFAULT;
            }
            if a4 != 0 && write_user_pod::<u32>(a4, 4).is_err() {
                return EFAULT;
            }
            0
        }
        SYS_SENDTO => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => {
                let len = a2 as usize;
                let flags = a3 as u32;
                let nb = (s.open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0
                    || (flags & MSG_DONTWAIT) != 0;
                match &s.open.kind {
                    DescKind::NetTcp(sock) => {
                        if !user_addr_ok(a1, len) {
                            return EFAULT;
                        }
                        let slice = unsafe { core::slice::from_raw_parts(a1 as *const u8, len) };
                        net_tcp_send(&proc_arc, sock, nb, slice)
                    }
                    DescKind::NetUdpDns(sock) => {
                        if !user_addr_ok(a1, len) {
                            return EFAULT;
                        }
                        let dest = if a4 != 0 && (a5 as usize) >= size_of::<LinuxSockAddrIn>() {
                            read_user_pod::<LinuxSockAddrIn>(a4)
                                .ok()
                                .map(|sa| (sa.sin_addr, u16::from_be(sa.sin_port)))
                        } else {
                            None
                        };
                        let slice = unsafe { core::slice::from_raw_parts(a1 as *const u8, len) };
                        net_udp_dns_send(sock, slice, dest)
                    }
                    _ => sys_write_desc(&proc_arc, cur_slot, &s.open, a1, len, None),
                }
            }
            Err(e) => e,
        },
        SYS_RECVFROM => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => {
                let len = a2 as usize;
                let flags = a3 as u32;
                let nb = (s.open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0
                    || (flags & MSG_DONTWAIT) != 0;
                match &s.open.kind {
                    DescKind::NetTcp(sock) => net_tcp_recv(&proc_arc, sock, nb, a1, len, flags),
                    DescKind::NetUdpDns(sock) => net_udp_dns_recv(&proc_arc, sock, nb, a1, len, a4, a5),
                    _ => sys_read_desc(&proc_arc, cur_slot, &s.open, a1, len, None),
                }
            }
            Err(e) => e,
        },
        SYS_SENDMSG => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let Ok(hdr) = read_user_pod::<LinuxMsgHdr>(a1) else { return EFAULT };
            let flags = a2 as u32;
            let nb = (slot.open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0
                || (flags & MSG_DONTWAIT) != 0;
            let iovcnt = (hdr.msg_iovlen as usize).min(64);
            let mut combined = Vec::new();
            for i in 0..iovcnt {
                let Ok(iov) = read_user_pod::<LinuxIovec>(hdr.msg_iov + (i * size_of::<LinuxIovec>()) as u64) else {
                    return EFAULT;
                };
                if iov.iov_len == 0 {
                    continue;
                }
                let n = (iov.iov_len as usize).min(256 * 1024);
                if !user_addr_ok(iov.iov_base, n) {
                    return EFAULT;
                }
                let slice = unsafe { core::slice::from_raw_parts(iov.iov_base as *const u8, n) };
                combined.extend_from_slice(slice);
            }
            match &slot.open.kind {
                DescKind::NetTcp(sock) => net_tcp_send(&proc_arc, sock, nb, &combined),
                DescKind::NetUdpDns(sock) => {
                    let dest = if hdr.msg_name != 0 && (hdr.msg_namelen as usize) >= size_of::<LinuxSockAddrIn>() {
                        read_user_pod::<LinuxSockAddrIn>(hdr.msg_name)
                            .ok()
                            .map(|sa| (sa.sin_addr, u16::from_be(sa.sin_port)))
                    } else {
                        None
                    };
                    net_udp_dns_send(sock, &combined, dest)
                }
                DescKind::SocketPair { tx, .. } => write_to_pipe(&proc_arc, cur_slot, tx, nb, &combined),
                _ => ENOTSOCK,
            }
        }
        SYS_RECVMSG => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let Ok(mut hdr) = read_user_pod::<LinuxMsgHdr>(a1) else { return EFAULT };
            let flags = a2 as u32;
            let nb = (slot.open.status_flags.load(Ordering::Acquire) & O_NONBLOCK) != 0
                || (flags & MSG_DONTWAIT) != 0;
            let iovcnt = (hdr.msg_iovlen as usize).min(64);
            if iovcnt == 0 {
                return 0;
            }
            let Ok(iov) = read_user_pod::<LinuxIovec>(hdr.msg_iov) else { return EFAULT };
            let len = (iov.iov_len as usize).min(256 * 1024);
            let n = match &slot.open.kind {
                DescKind::NetTcp(sock) => net_tcp_recv(&proc_arc, sock, nb, iov.iov_base, len, flags),
                DescKind::NetUdpDns(sock) => {
                    let mut namelen = hdr.msg_namelen;
                    let r = net_udp_dns_recv(
                        &proc_arc,
                        sock,
                        nb,
                        iov.iov_base,
                        len,
                        hdr.msg_name,
                        if hdr.msg_name != 0 {
                            // updated via write_user_pod below
                            0
                        } else {
                            0
                        },
                    );
                    if r >= 0 && hdr.msg_name != 0 && (namelen as usize) >= size_of::<LinuxSockAddrIn>() {
                        let st = sock.state.lock();
                        let sa = LinuxSockAddrIn {
                            sin_family: AF_INET as u16,
                            sin_port: st.peer_port.to_be(),
                            sin_addr: st.peer_ip,
                            sin_zero: [0; 8],
                        };
                        let _ = write_user_pod(hdr.msg_name, sa);
                        namelen = size_of::<LinuxSockAddrIn>() as u32;
                        hdr.msg_namelen = namelen;
                    }
                    r
                }
                DescKind::SocketPair { rx, .. } => read_from_pipe(&proc_arc, cur_slot, rx, nb, iov.iov_base, len),
                _ => ENOTSOCK,
            };
            if n >= 0 {
                hdr.msg_controllen = 0;
                hdr.msg_flags = 0;
                let _ = write_user_pod(a1, hdr);
            }
            n
        }
        SYS_SHUTDOWN => {
            if let Ok(slot) = proc_arc.get_desc(a0 as i32) {
                if let DescKind::NetTcp(sock) = &slot.open.kind {
                    let mut st = sock.state.lock();
                    st.pending_close = true;
                    drop(st);
                    wake_linux_net_worker();
                }
            }
            0
        }
        SYS_FCNTL => {
            let num = a0 as i32;
            let cmd = a1 as u32;
            match cmd {
                F_DUPFD | F_DUPFD_CLOEXEC => {
                    let slot = match proc_arc.get_desc(num) { Ok(s) => s, Err(e) => return e };
                    proc_arc.alloc_desc(a2 as i32, slot.open, cmd == F_DUPFD_CLOEXEC) as i64
                }
                F_GETFD => match proc_arc.get_desc(num) {
                    Ok(s) => i64::from(s.cloexec),
                    Err(e) => e,
                },
                F_SETFD => proc_arc
                    .descs
                    .set_cloexec(num, (a2 as u32 & FD_CLOEXEC) != 0)
                    .map_or_else(|e| e, |_| 0),
                F_GETFL => match proc_arc.get_desc(num) {
                    Ok(s) => s.open.status_flags.load(Ordering::Acquire) as i64,
                    Err(e) => e,
                },
                F_SETFL => match proc_arc.get_desc(num) {
                    Ok(s) => {
                        let old = s.open.status_flags.load(Ordering::Acquire);
                        let new_f = (old & O_ACCMODE) | ((a2 as u32) & (O_APPEND | O_NONBLOCK));
                        s.open.status_flags.store(new_f, Ordering::Release);
                        0
                    }
                    Err(e) => e,
                },
                F_GETLK | F_SETLK | F_SETLKW => {
                    let slot = match proc_arc.get_desc(num) { Ok(s) => s, Err(e) => return e };
                    let DescKind::Regular(reg) = &slot.open.kind else { return 0 };
                    let Ok(backend) = get_backend() else { return EIO };
                    let Ok(l_type) = read_user_pod::<i16>(a2) else { return EFAULT };
                    let Ok(l_start) = read_user_pod::<i64>(a2 + 8) else { return EFAULT };
                    let Ok(l_len) = read_user_pod::<i64>(a2 + 16) else { return EFAULT };
                    let start = l_start.max(0) as u64;
                    let len = l_len.max(0) as u64;
                    if cmd == F_GETLK {
                        let kind = if l_type == 1 { FileLockKind::Write } else { FileLockKind::Read };
                        match backend.query_file_lock(&reg.file.0, start, len, kind) {
                            Ok(None) | Err(NativeError::Unsupported) => {
                                let _ = write_user_pod::<i16>(a2, 2);
                                0
                            }
                            Ok(Some(lk)) => {
                                let _ = write_user_pod::<i16>(a2, match lk.kind { FileLockKind::Read => 0, FileLockKind::Write => 1 });
                                let _ = write_user_pod::<i64>(a2 + 8, lk.start as i64);
                                let _ = write_user_pod::<i64>(a2 + 16, lk.length as i64);
                                let _ = write_user_pod::<i32>(a2 + 24, lk.owner.get() as i32);
                                0
                            }
                            Err(e) => map_native_err(e),
                        }
                    } else {
                        let kind = match l_type {
                            0 => Some(FileLockKind::Read),
                            1 => Some(FileLockKind::Write),
                            2 => None,
                            _ => return EINVAL,
                        };
                        match backend.set_file_lock(&reg.file.0, start, len, kind) {
                            Ok(()) | Err(NativeError::Unsupported) => 0,
                            Err(e) => map_native_err(e),
                        }
                    }
                }
                F_GETPIPE_SZ | F_SETPIPE_SZ => PIPE_CAPACITY as i64,
                _ => 0,
            }
        }
        SYS_IOCTL => {
            let num = a0 as i32;
            let req = a1;
            match req {
                TCGETS | TIOCGWINSZ => ENOTTY,
                FIOCLEX | FIONCLEX => proc_arc
                    .descs
                    .set_cloexec(num, req == FIOCLEX)
                    .map_or_else(|e| e, |_| 0),
                FIONBIO => {
                    let Ok(v) = read_user_pod::<i32>(a2) else { return EFAULT };
                    match proc_arc.get_desc(num) {
                        Ok(s) => {
                            if v != 0 {
                                s.open.status_flags.fetch_or(O_NONBLOCK, Ordering::AcqRel);
                            } else {
                                s.open.status_flags.fetch_and(!O_NONBLOCK, Ordering::AcqRel);
                            }
                            0
                        }
                        Err(e) => e,
                    }
                }
                FIONREAD => {
                    let avail = match proc_arc.get_desc(num) {
                        Ok(s) => match &s.open.kind {
                            DescKind::PipeRead(p) => p.state.lock().buf.len() as i32,
                            DescKind::SocketPair { rx, .. } => rx.state.lock().buf.len() as i32,
                            _ => 0,
                        },
                        Err(e) => return e,
                    };
                    write_user_pod(a2, avail).map_or(EFAULT, |_| 0)
                }
                _ => ENOTTY,
            }
        }
        SYS_BRK => {
            let Ok(env) = host_env() else { return ENOMEM };
            let vm_arc = proc_arc.current_vm();
            let mut vm = vm_arc.write();
            vm.set_brk(env, a0) as i64
        }
        SYS_MMAP => sys_mmap(&proc_arc, a0, a1, a2 as u32, a3 as u32, a4 as i32, a5),
        SYS_MPROTECT => {
            let Ok(env) = host_env() else { return ENOMEM };
            let vm_arc = proc_arc.current_vm();
            let mut vm = vm_arc.write();
            vm.protect(env, a0, a1, a2 as u32).map_or_else(|e| e, |_| 0)
        }
        SYS_MUNMAP => {
            let Ok(env) = host_env() else { return ENOMEM };
            let vm_arc = proc_arc.current_vm();
            let flushes = {
                let vm = vm_arc.read();
                if a1 > 0 && (a0 & (PAGE_BYTES - 1)) == 0 {
                    align_up(a1, PAGE_BYTES)
                        .and_then(|al| a0.checked_add(al))
                        .map(|end| vm.collect_shared_flushes(a0, end))
                        .unwrap_or_default()
                } else {
                    Vec::new()
                }
            };
            if !flushes.is_empty() {
                let _ = flush_shared_ranges(&flushes);
            }
            let detached = {
                let mut vm = vm_arc.write();
                match vm.unmap_detach(env, a0, a1) {
                    Ok(v) => v,
                    Err(e) => return e,
                }
            };
            retire_regions_deferred(env, detached);
            0
        }
        SYS_MREMAP => {
            let old_addr = a0;
            let old_size = a1;
            let new_size = a2;
            let flags = a3 as u32;
            if new_size == 0 || (old_addr & (PAGE_BYTES - 1)) != 0 {
                return EINVAL;
            }
            if new_size <= old_size {
                return old_addr as i64;
            }
            if (flags & MREMAP_MAYMOVE) == 0 {
                return ENOMEM;
            }
            let new_va = sys_mmap(&proc_arc, 0, new_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
            if new_va < 0 {
                return new_va;
            }
            let copy_len = old_size.min(new_size);
            if user_addr_ok(old_addr, copy_len as usize) {
                let vm_arc = proc_arc.current_vm();
                let committed = vm_arc.read().collect_committed_subranges(old_addr, copy_len);
                for (lo, hi) in committed {
                    let off = lo - old_addr;
                    let n = hi - lo;
                    let dst = (new_va as u64).saturating_add(off);
                    if ensure_lazy_committed(&proc_arc, dst, n).is_ok() {
                        unsafe {
                            ptr::copy_nonoverlapping(lo as *const u8, dst as *mut u8, n as usize);
                        }
                    }
                }
            }
            let Ok(env) = host_env() else { return new_va };
            let vm_arc = proc_arc.current_vm();
            let detached = vm_arc.write().unmap_detach(env, old_addr, old_size).unwrap_or_default();
            retire_regions_deferred(env, detached);
            new_va
        }
        SYS_MADVISE => {
            if (a2 as u32) == MADV_DONTNEED {
                let vm_arc = proc_arc.current_vm();
                let large = {
                    let vm = vm_arc.read();
                    match vm.madvise_dontneed_read(a0, a1) {
                        Ok(v) => v,
                        Err(e) => return e,
                    }
                };
                if !large.is_empty() {
                    if let Ok(env) = host_env() {
                        vm_arc.write().madvise_dontneed_decommit(env, &large);
                    }
                }
                0
            } else {
                0
            }
        }
        SYS_MSYNC => {
            if (a0 & (PAGE_BYTES - 1)) != 0 {
                return EINVAL;
            }
            if a1 == 0 {
                return 0;
            }
            let Some(end) = align_up(a1, PAGE_BYTES).and_then(|al| a0.checked_add(al)) else {
                return EINVAL;
            };
            let vm_arc = proc_arc.current_vm();
            let flushes = vm_arc.read().collect_shared_flushes(a0, end);
            if flushes.is_empty() {
                0
            } else {
                flush_shared_ranges(&flushes).map_or_else(|e| e, |_| 0)
            }
        }
        SYS_MLOCK | SYS_MUNLOCK => 0,
        SYS_ARCH_PRCTL => match a0 {
            ARCH_SET_FS => {
                write_fs_base(a1);
                if let Some(idx) = cur_slot {
                    let old_fs = THREAD_SLOTS[idx].fs_base.load(Ordering::Acquire);
                    let old_lo = THREAD_SLOTS[idx].user_stack_lo.load(Ordering::Acquire);
                    crate::arch::linux_syscall::invalidate_fast_cache(old_fs, old_lo);
                    THREAD_SLOTS[idx].fs_base.store(a1, Ordering::Release);
                }
                0
            }
            ARCH_GET_FS => write_user_pod(a1, read_fs_base()).map_or(EFAULT, |_| 0),
            _ => EINVAL,
        },
        SYS_SET_TID_ADDRESS => {
            if let Some(idx) = cur_slot {
                THREAD_SLOTS[idx].clear_child_tid.store(a0, Ordering::Release);
                THREAD_SLOTS[idx].tid.load(Ordering::Acquire) as i64
            } else {
                proc_arc.pid as i64
            }
        }
        SYS_SET_ROBUST_LIST | SYS_GET_ROBUST_LIST => 0,
        SYS_RSEQ | SYS_IO_URING_SETUP | SYS_IO_URING_ENTER | SYS_IO_URING_REGISTER => ENOSYS,
        SYS_CLONE3 => sys_clone3(&proc_arc, frame),
        SYS_CLONE => sys_clone(&proc_arc, frame),
        SYS_FORK | SYS_VFORK => sys_vfork_or_spawn(&proc_arc, frame, 0, 0, 0, 0),
        SYS_EXECVE => sys_execve(&proc_arc, frame),
        SYS_WAIT4 => sys_wait4(&proc_arc, a0 as i32, a1, a2 as i32, a3),
        SYS_WAITID => {
            let target = if a0 == 1 { a1 as i32 } else { -1 };
            match sys_wait4_inner(&proc_arc, target, a3 as i32) {
                Ok((pid_res, wstatus_buf)) => {
                    if pid_res > 0 && a2 != 0 {
                        let _ = write_user_pod::<i32>(a2, 17);
                        let _ = write_user_pod::<i32>(a2 + 4, 0);
                        let _ = write_user_pod::<i32>(a2 + 8, 1);
                        let _ = write_user_pod::<i32>(a2 + 16, pid_res);
                        let _ = write_user_pod::<u32>(a2 + 20, LINUX_UID);
                        let _ = write_user_pod::<i32>(a2 + 24, (wstatus_buf >> 8) & 0xff);
                    } else if pid_res == 0 && a2 != 0 {
                        let _ = write_user_pod::<i32>(a2 + 16, 0);
                    }
                    0
                }
                Err(e) => e,
            }
        }
        SYS_FUTEX => sys_futex(&proc_arc, cur_slot, a0, a1 as u32, a2 as u32, a3, a4, a5 as u32),
        SYS_SCHED_YIELD => {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            }
            0
        }
        SYS_SCHED_GETAFFINITY => {
            let cpus = crate::browser_smp::homes().cpu_count().clamp(1, 64);
            let mask: u64 = if cpus == 64 { u64::MAX } else { (1u64 << cpus) - 1 };
            let bytes = (a1 as usize).min(8);
            if bytes < 8 {
                return EINVAL;
            }
            write_user_pod(a2, mask).map_or(EFAULT, |_| 8)
        }
        SYS_SCHED_SETAFFINITY => 0,
        SYS_GETCPU => {
            let cpu = crate::arch::runtime::current_cpu_index().unwrap_or(0) as u32;
            if a0 != 0 {
                let _ = write_user_pod(a0, cpu);
            }
            if a1 != 0 {
                let _ = write_user_pod(a1, 0u32);
            }
            0
        }
        SYS_GETPID | SYS_GETPGRP | SYS_GETPGID | SYS_GETSID => proc_arc.pid as i64,
        SYS_GETPPID => proc_arc.ppid as i64,
        SYS_GETTID => find_current_thread_slot(frame.rsp)
            .map_or(proc_arc.pid, |i| THREAD_SLOTS[i].tid.load(Ordering::Acquire)) as i64,
        SYS_GETUID | SYS_GETEUID => LINUX_UID as i64,
        SYS_GETGID | SYS_GETEGID => LINUX_GID as i64,
        SYS_SETUID | SYS_SETGID | SYS_SETPGID | SYS_SETSID | SYS_GETGROUPS => 0,
        SYS_GETRESUID => {
            if a0 != 0 { let _ = write_user_pod(a0, LINUX_UID); }
            if a1 != 0 { let _ = write_user_pod(a1, LINUX_UID); }
            if a2 != 0 { let _ = write_user_pod(a2, LINUX_UID); }
            0
        }
        SYS_GETRESGID => {
            if a0 != 0 { let _ = write_user_pod(a0, LINUX_GID); }
            if a1 != 0 { let _ = write_user_pod(a1, LINUX_GID); }
            if a2 != 0 { let _ = write_user_pod(a2, LINUX_GID); }
            0
        }
        SYS_UNAME => write_user_pod(a0, LinuxUtsname::aluminos()).map_or(EFAULT, |_| 0),
        SYS_CLOCK_GETTIME => {
            let Ok(env) = host_env() else { return EINVAL };
            let ts = match a0 as i32 {
                CLOCK_REALTIME | CLOCK_REALTIME_COARSE => now_wall_ts(env),
                CLOCK_MONOTONIC | CLOCK_MONOTONIC_RAW | CLOCK_MONOTONIC_COARSE | CLOCK_BOOTTIME
                | CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => {
                    let ns = now_monotonic_ns(env);
                    LinuxTimespec {
                        tv_sec: (ns / 1_000_000_000) as i64,
                        tv_nsec: (ns % 1_000_000_000) as i64,
                    }
                }
                _ => return EINVAL,
            };
            write_user_pod(a1, ts).map_or(EFAULT, |_| 0)
        }
        SYS_CLOCK_GETRES => {
            if a1 != 0 {
                let res = LinuxTimespec { tv_sec: 0, tv_nsec: 1 };
                if write_user_pod(a1, res).is_err() {
                    return EFAULT;
                }
            }
            0
        }
        SYS_GETTIMEOFDAY => {
            let Ok(env) = host_env() else { return EINVAL };
            if a0 != 0 {
                let ts = now_wall_ts(env);
                let tv = LinuxTimeval { tv_sec: ts.tv_sec, tv_usec: ts.tv_nsec / 1000 };
                if write_user_pod(a0, tv).is_err() {
                    return EFAULT;
                }
            }
            0
        }
        SYS_TIME => {
            let Ok(env) = host_env() else { return EINVAL };
            let secs = now_wall_ts(env).tv_sec;
            if a0 != 0 {
                let _ = write_user_pod(a0, secs);
            }
            secs
        }
        SYS_NANOSLEEP | SYS_CLOCK_NANOSLEEP => {
            let Ok(env) = host_env() else { return EINVAL };
            let (ts_ptr, flags) = if nr == SYS_NANOSLEEP { (a0, 0u32) } else { (a2, a1 as u32) };
            let Ok(ts) = read_user_pod::<LinuxTimespec>(ts_ptr) else { return EFAULT };
            if ts.tv_sec < 0 || ts.tv_nsec < 0 || ts.tv_nsec >= 1_000_000_000 {
                return EINVAL;
            }
            let ns = (ts.tv_sec as u64)
                .saturating_mul(1_000_000_000)
                .saturating_add(ts.tv_nsec as u64);
            let deadline = if (flags & 1) != 0 {
                ns
            } else {
                now_monotonic_ns(env).saturating_add(ns)
            };
            if sleep_until_ns(&proc_arc, cur_slot, env, deadline) {
                return EINTR;
            }
            0
        }
        SYS_GETRANDOM => {
            let len = (a1 as usize).min(65536);
            if !user_addr_ok(a0, len) {
                return EFAULT;
            }
            let slice = unsafe { core::slice::from_raw_parts_mut(a0 as *mut u8, len) };
            if let Ok(backend) = get_backend() {
                if backend.entropy(slice).is_ok() {
                    return len as i64;
                }
            }
            let seed = host_env().map_or(0x1234_5678, |e| e.host.now_ns());
            for (i, b) in slice.iter_mut().enumerate() {
                *b = ((seed.wrapping_mul(6364136223846793005).wrapping_add(i as u64)) >> 33) as u8;
            }
            len as i64
        }
        SYS_PRLIMIT64 => {
            let resource = a1 as u32;
            let old_ptr = a3;
            if old_ptr != 0 {
                let rlim = match resource {
                    RLIMIT_NOFILE => LinuxRlimit { rlim_cur: 65536, rlim_max: 65536 },
                    RLIMIT_STACK => LinuxRlimit { rlim_cur: LINUX_USER_STACK_BYTES, rlim_max: RLIM_INFINITY },
                    RLIMIT_AS => LinuxRlimit { rlim_cur: RLIM_INFINITY, rlim_max: RLIM_INFINITY },
                    _ => LinuxRlimit { rlim_cur: RLIM_INFINITY, rlim_max: RLIM_INFINITY },
                };
                if write_user_pod(old_ptr, rlim).is_err() {
                    return EFAULT;
                }
            }
            0
        }
        SYS_GETRLIMIT => {
            let rlim = match a0 as u32 {
                RLIMIT_NOFILE => LinuxRlimit { rlim_cur: 65536, rlim_max: 65536 },
                RLIMIT_STACK => LinuxRlimit { rlim_cur: LINUX_USER_STACK_BYTES, rlim_max: RLIM_INFINITY },
                _ => LinuxRlimit { rlim_cur: RLIM_INFINITY, rlim_max: RLIM_INFINITY },
            };
            write_user_pod(a1, rlim).map_or(EFAULT, |_| 0)
        }
        SYS_SETRLIMIT => 0,
        SYS_GETRUSAGE => write_user_pod(a1, LinuxRusage::default()).map_or(EFAULT, |_| 0),
        SYS_SYSINFO => {
            let info = LinuxSysinfo {
                uptime: host_env().map_or(1, |e| (e.host.now_ns() / 1_000_000_000) as i64),
                totalram: 32 * 1024 * 1024 * 1024,
                freeram: 24 * 1024 * 1024 * 1024,
                procs: PROCESSES.lock().len() as u16,
                mem_unit: 1,
                ..Default::default()
            };
            write_user_pod(a0, info).map_or(EFAULT, |_| 0)
        }
        SYS_PRCTL => match a0 {
            PR_SET_NAME | PR_SET_DUMPABLE => 0,
            PR_GET_NAME => write_user_bytes(a1, b"linux\0").map_or(EFAULT, |_| 0),
            PR_GET_DUMPABLE => 1,
            _ => 0,
        },
        SYS_RT_SIGACTION => {
            let sig = a0 as u32;
            let new_ptr = a1;
            let old_ptr = a2;
            let mut map = proc_arc.sig_actions.lock();
            if old_ptr != 0 {
                let prev = map.get(&sig).copied().unwrap_or_default();
                if write_user_pod(old_ptr, prev).is_err() {
                    return EFAULT;
                }
            }
            if new_ptr != 0 {
                let Ok(act) = read_user_pod::<LinuxSigAction>(new_ptr) else { return EFAULT };
                map.insert(sig, act);
                if (1..=64).contains(&sig) {
                    const SA_RESTART: u64 = 0x1000_0000;
                    let bit = 1u64 << (sig - 1);
                    if act.sa_handler > 1 && (act.sa_flags & SA_RESTART) == 0 {
                        proc_arc.sig_interrupt_mask.fetch_or(bit, Ordering::Release);
                    } else {
                        proc_arc.sig_interrupt_mask.fetch_and(!bit, Ordering::Release);
                    }
                }
            }
            0
        }
        SYS_RT_SIGPROCMASK => {
            let how = a0 as i32;
            let set_ptr = a1;
            let old_ptr = a2;
            let prev = proc_arc.sig_mask.load(Ordering::Acquire);
            if old_ptr != 0 && write_user_pod(old_ptr, prev).is_err() {
                return EFAULT;
            }
            if set_ptr != 0 {
                let Ok(mask) = read_user_pod::<u64>(set_ptr) else { return EFAULT };
                let next = match how {
                    0 => prev | mask,
                    1 => prev & !mask,
                    2 => mask,
                    _ => return EINVAL,
                };
                proc_arc.sig_mask.store(next, Ordering::Release);
            }
            0
        }
        SYS_SIGALTSTACK => {
            if a1 != 0 {
                let _ = write_user_pod::<u64>(a1, 0);
                let _ = write_user_pod::<i32>(a1 + 8, 2);
                let _ = write_user_pod::<u64>(a1 + 16, 0);
            }
            0
        }
        SYS_POLL | SYS_PPOLL => {
            let nfds = (a1 as usize).min(1024);
            let timeout_ms: i64 = if nr == SYS_POLL {
                a2 as i32 as i64
            } else if a2 == 0 {
                -1
            } else {
                let Ok(ts) = read_user_pod::<LinuxTimespec>(a2) else { return EFAULT };
                ts.tv_sec.saturating_mul(1000).saturating_add(ts.tv_nsec / 1_000_000)
            };
            let Ok(env) = host_env() else { return EINVAL };
            let deadline = if timeout_ms < 0 {
                None
            } else {
                Some(now_monotonic_ns(env).saturating_add((timeout_ms as u64).saturating_mul(1_000_000)))
            };
            let mut pfds: Vec<LinuxPollFd> = Vec::with_capacity(nfds);
            for i in 0..nfds {
                let p = a0 + (i * size_of::<LinuxPollFd>()) as u64;
                let Ok(pfd) = read_user_pod::<LinuxPollFd>(p) else { return EFAULT };
                pfds.push(pfd);
            }
            let mut wait_sig: Option<Arc<WaitSignal>> = None;
            loop {
                let mut ready = 0i64;
                for (i, pfd) in pfds.iter_mut().enumerate() {
                    let target = pfd.descriptor();
                    pfd.revents = if target < 0 { 0 } else { check_desc_ready(proc_arc, target, pfd.events) };
                    if pfd.revents != 0 {
                        ready += 1;
                    }
                    let p = a0 + (i * size_of::<LinuxPollFd>()) as u64;
                    let _ = write_user_pod(p, *pfd);
                }
                if ready > 0 || timeout_ms == 0 || proc_arc.exiting.load(Ordering::Acquire) {
                    return ready;
                }
                if take_thread_intr(cur_slot) {
                    return EINTR;
                }
                let now = now_monotonic_ns(env);
                if let Some(dl) = deadline {
                    if now >= dl {
                        return 0;
                    }
                }
                let sig = match wait_sig {
                    Some(ref s) => s.clone(),
                    None => {
                        let Some(s) = WaitSignal::new() else {
                            if let Ok(home) = crate::browser_smp::homes().current() {
                                home.yield_now();
                            }
                            continue;
                        };
                        wait_sig = Some(s.clone());
                        s
                    }
                };
                sig.reset();
                let mut eff_dl = deadline;
                let mut needs_net = false;
                let mut became_ready = false;
                for pfd in &pfds {
                    let target = pfd.descriptor();
                    if target < 0 {
                        continue;
                    }
                    let (rev, extra_dl, net) = register_desc_waiter(proc_arc, target, pfd.events, &sig);
                    if rev != 0 {
                        became_ready = true;
                        break;
                    }
                    if let Some(edl) = extra_dl {
                        eff_dl = Some(eff_dl.map_or(edl, |d| d.min(edl)));
                    }
                    if net {
                        needs_net = true;
                    }
                }
                if became_ready {
                    continue;
                }
                if needs_net {
                    wake_linux_net_worker();
                    let cap = now.saturating_add(1_000_000);
                    eff_dl = Some(eff_dl.map_or(cap, |d| d.min(cap)));
                } else {
                    // Bounded adaptive spin (~2-3 us) before parking for hot pipe/eventfd IPC.
                    let mut hit = false;
                    for _ in 0..120u32 {
                        if sig.is_signaled()
                            || proc_arc.exiting.load(Ordering::Acquire)
                            || is_thread_intr(cur_slot)
                        {
                            hit = true;
                            break;
                        }
                        core::hint::spin_loop();
                    }
                    if hit {
                        continue;
                    }
                }
                if let Ok(home) = crate::browser_smp::homes().current() {
                    let _wg = register_slot_wait_signal(cur_slot, &sig);
                    if is_thread_intr(cur_slot) {
                        continue;
                    }
                    let _ = home.wait(&sig.token, eff_dl, &mut || {
                        !sig.is_signaled()
                            && !proc_arc.exiting.load(Ordering::Acquire)
                            && !is_thread_intr(cur_slot)
                    });
                }
            }
        }
        SYS_EVENTFD | SYS_EVENTFD2 => {
            let initval = a0 as u32 as u64;
            let flags = if nr == SYS_EVENTFD2 { a1 as u32 } else { 0 };
            let cloexec = (flags & O_CLOEXEC) != 0;
            let semaphore = (flags & 1) != 0;
            let open = Arc::new(OpenDesc {
                kind: DescKind::EventFd(Arc::new(LinuxEventFd {
                    state: spin::Mutex::new(EventFdState {
                        counter: initval,
                        semaphore,
                        waiters: Vec::new(),
                    }),
                    seq: AtomicU64::new(0),
                })),
                status_flags: AtomicU32::new(flags & O_NONBLOCK),
            });
            proc_arc.alloc_desc(0, open, cloexec) as i64
        }
        SYS_TIMERFD_CREATE => {
            let flags = a1 as u32;
            let cloexec = (flags & O_CLOEXEC) != 0;
            let open = Arc::new(OpenDesc {
                kind: DescKind::TimerFd(Arc::new(LinuxTimerFd {
                    state: spin::Mutex::new(TimerFdState {
                        next_deadline_ns: 0,
                        interval_ns: 0,
                    }),
                })),
                status_flags: AtomicU32::new(flags & O_NONBLOCK),
            });
            proc_arc.alloc_desc(0, open, cloexec) as i64
        }
        SYS_TIMERFD_SETTIME => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let DescKind::TimerFd(tf) = &slot.open.kind else { return EINVAL };
            let Ok(env) = host_env() else { return EINVAL };
            // itimerspec: it_interval (16B) + it_value (16B)
            let Ok(interval) = read_user_pod::<LinuxTimespec>(a2) else { return EFAULT };
            let Ok(value) = read_user_pod::<LinuxTimespec>(a2 + 16) else { return EFAULT };
            let interval_ns = (interval.tv_sec.max(0) as u64)
                .saturating_mul(1_000_000_000)
                .saturating_add(interval.tv_nsec.max(0) as u64);
            let val_ns = (value.tv_sec.max(0) as u64)
                .saturating_mul(1_000_000_000)
                .saturating_add(value.tv_nsec.max(0) as u64);
            let mut st = tf.state.lock();
            st.interval_ns = interval_ns;
            st.next_deadline_ns = if val_ns == 0 {
                0
            } else if (a1 as u32 & 1) != 0 {
                val_ns
            } else {
                now_monotonic_ns(env).saturating_add(val_ns)
            };
            if a3 != 0 {
                let _ = write_user_pod(a3, [0u64; 4]);
            }
            0
        }
        SYS_TIMERFD_GETTIME => {
            if a1 != 0 {
                let _ = write_user_pod(a1, [0u64; 4]);
            }
            0
        }
        SYS_SIGNALFD | SYS_SIGNALFD4 => {
            let flags = if nr == SYS_SIGNALFD4 { a3 as u32 } else { 0 };
            let cloexec = (flags & O_CLOEXEC) != 0;
            let open = Arc::new(OpenDesc {
                kind: DescKind::SignalFd,
                status_flags: AtomicU32::new(flags & O_NONBLOCK),
            });
            proc_arc.alloc_desc(0, open, cloexec) as i64
        }
        SYS_EPOLL_CREATE | SYS_EPOLL_CREATE1 => {
            let cloexec = nr == SYS_EPOLL_CREATE1 && ((a0 as u32) & O_CLOEXEC) != 0;
            let open = Arc::new(OpenDesc {
                kind: DescKind::Epoll(Arc::new(LinuxEpoll {
                    entries: spin::Mutex::new(BTreeMap::new()),
                })),
                status_flags: AtomicU32::new(0),
            });
            proc_arc.alloc_desc(0, open, cloexec) as i64
        }
        SYS_EPOLL_CTL => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let DescKind::Epoll(ep) = &slot.open.kind else { return EINVAL };
            let op = a1 as i32;
            let target = a2 as i32;
            let mut map = ep.entries.lock();
            match op {
                EPOLL_CTL_ADD | EPOLL_CTL_MOD => {
                    let Ok(ev) = read_user_pod::<LinuxEpollEvent>(a3) else { return EFAULT };
                    map.insert(target, (ev.events, ev.data));
                    0
                }
                EPOLL_CTL_DEL => {
                    map.remove(&target);
                    0
                }
                _ => EINVAL,
            }
        }
        SYS_EPOLL_WAIT | SYS_EPOLL_PWAIT | SYS_EPOLL_PWAIT2 => {
            let slot = match proc_arc.get_desc(a0 as i32) { Ok(s) => s, Err(e) => return e };
            let DescKind::Epoll(ep) = &slot.open.kind else { return EINVAL };
            let max_ev = (a2 as i32).clamp(0, 1024) as usize;
            let timeout_ms = a3 as i32 as i64;
            let Ok(env) = host_env() else { return EINVAL };
            let deadline = if timeout_ms < 0 {
                None
            } else {
                Some(now_monotonic_ns(env).saturating_add((timeout_ms as u64).saturating_mul(1_000_000)))
            };
            let mut watched: Vec<(i32, u32, u64)> = Vec::new();
            let mut wait_sig: Option<Arc<WaitSignal>> = None;
            loop {
                watched.clear();
                {
                    let guard = ep.entries.lock();
                    for (&k, &(ev, data)) in guard.iter() {
                        watched.push((k, ev, data));
                    }
                }
                let mut count = 0usize;
                for &(target, events, data) in &watched {
                    if count >= max_ev {
                        break;
                    }
                    let want = (if (events & EPOLLIN) != 0 { POLLIN } else { 0 })
                        | (if (events & EPOLLOUT) != 0 { POLLOUT } else { 0 });
                    let rev = check_desc_ready(proc_arc, target, want);
                    if rev != 0 {
                        let out_ev = LinuxEpollEvent {
                            events: (if (rev & POLLIN) != 0 { EPOLLIN } else { 0 })
                                | (if (rev & POLLOUT) != 0 { EPOLLOUT } else { 0 })
                                | (if (rev & POLLHUP) != 0 { EPOLLHUP } else { 0 })
                                | (if (rev & POLLERR) != 0 { EPOLLERR } else { 0 }),
                            data,
                        };
                        let _ = write_user_pod(a1 + (count * size_of::<LinuxEpollEvent>()) as u64, out_ev);
                        count += 1;
                    }
                }
                if count > 0 || timeout_ms == 0 || proc_arc.exiting.load(Ordering::Acquire) {
                    return count as i64;
                }
                if take_thread_intr(cur_slot) {
                    return EINTR;
                }
                let now = now_monotonic_ns(env);
                if let Some(dl) = deadline {
                    if now >= dl {
                        return 0;
                    }
                }
                let sig = match wait_sig {
                    Some(ref s) => s.clone(),
                    None => {
                        let Some(s) = WaitSignal::new() else {
                            if let Ok(home) = crate::browser_smp::homes().current() {
                                home.yield_now();
                            }
                            continue;
                        };
                        wait_sig = Some(s.clone());
                        s
                    }
                };
                sig.reset();
                let mut eff_dl = deadline;
                let mut needs_net = false;
                let mut became_ready = false;
                for &(target, events, _) in &watched {
                    let want = (if (events & EPOLLIN) != 0 { POLLIN } else { 0 })
                        | (if (events & EPOLLOUT) != 0 { POLLOUT } else { 0 });
                    let (rev, extra_dl, net) = register_desc_waiter(proc_arc, target, want, &sig);
                    if rev != 0 {
                        became_ready = true;
                        break;
                    }
                    if let Some(edl) = extra_dl {
                        eff_dl = Some(eff_dl.map_or(edl, |d| d.min(edl)));
                    }
                    if net {
                        needs_net = true;
                    }
                }
                if became_ready {
                    continue;
                }
                if needs_net {
                    wake_linux_net_worker();
                    let cap = now.saturating_add(1_000_000);
                    eff_dl = Some(eff_dl.map_or(cap, |d| d.min(cap)));
                } else {
                    // Bounded adaptive spin (~2-3 us) before parking for hot pipe/eventfd IPC.
                    let mut hit = false;
                    for _ in 0..120u32 {
                        if sig.is_signaled()
                            || proc_arc.exiting.load(Ordering::Acquire)
                            || is_thread_intr(cur_slot)
                        {
                            hit = true;
                            break;
                        }
                        core::hint::spin_loop();
                    }
                    if hit {
                        continue;
                    }
                }
                if let Ok(home) = crate::browser_smp::homes().current() {
                    let _wg = register_slot_wait_signal(cur_slot, &sig);
                    if is_thread_intr(cur_slot) {
                        continue;
                    }
                    let _ = home.wait(&sig.token, eff_dl, &mut || {
                        !sig.is_signaled()
                            && !proc_arc.exiting.load(Ordering::Acquire)
                            && !is_thread_intr(cur_slot)
                    });
                }
            }
        }
        SYS_LINK | SYS_LINKAT => {
            let (old_dir, old_ptr, new_dir, new_ptr) = if nr == SYS_LINK {
                (AT_FDCWD, a0, AT_FDCWD, a1)
            } else {
                (a0 as i32, a1, a2 as i32, a3)
            };
            let old_raw = match read_user_cstr(old_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let new_raw = match read_user_cstr(new_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let old_norm = match proc_arc.resolve_path(old_dir, &old_raw) { Ok(p) => p, Err(e) => return e };
            let new_norm = match proc_arc.resolve_path(new_dir, &new_raw) { Ok(p) => p, Err(e) => return e };
            match (
                crate::linux_tmpfs::strip_tmpfs_prefix(&old_norm),
                crate::linux_tmpfs::strip_tmpfs_prefix(&new_norm),
            ) {
                (Some(old_rel), Some(new_rel)) => {
                    let now_ns = host_env().map_or(0, |e| {
                        let ts = now_wall_ts(e);
                        (ts.tv_sec.max(0) as u64)
                            .saturating_mul(1_000_000_000)
                            .saturating_add(ts.tv_nsec.max(0) as u64)
                    });
                    crate::linux_tmpfs::global()
                        .link(old_rel, new_rel, now_ns)
                        .map_or_else(|e| e, |_| 0)
                }
                (None, None) => {
                    let Ok(backend) = get_backend() else { return EIO };
                    backend
                        .link_path(old_norm.as_bytes(), new_norm.as_bytes())
                        .map_or_else(map_native_err, |_| 0)
                }
                _ => EXDEV,
            }
        }
        SYS_SYMLINK | SYS_SYMLINKAT => {
            let (target_ptr, dir_num, link_ptr) = if nr == SYS_SYMLINK {
                (a0, AT_FDCWD, a1)
            } else {
                (a0, a1 as i32, a2)
            };
            let target = match read_user_cstr(target_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let link_raw = match read_user_cstr(link_ptr, 4096) { Ok(s) => s, Err(e) => return e };
            let link_norm = match proc_arc.resolve_path(dir_num, &link_raw) { Ok(p) => p, Err(e) => return e };
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&link_norm) {
                let now_ns = host_env().map_or(0, |e| {
                    let ts = now_wall_ts(e);
                    (ts.tv_sec.max(0) as u64)
                        .saturating_mul(1_000_000_000)
                        .saturating_add(ts.tv_nsec.max(0) as u64)
                });
                return crate::linux_tmpfs::global()
                    .symlink(&target, rel, now_ns)
                    .map_or_else(|e| e, |_| 0);
            }
            ENOSYS
        }
        SYS_SENDFILE | SYS_COPY_FILE_RANGE => {
            let (in_num, in_off_ptr, out_num, out_off_ptr, count) = if nr == SYS_SENDFILE {
                (a1 as i32, a2, a0 as i32, 0u64, (a3 as usize).min(4 * 1024 * 1024))
            } else {
                (a0 as i32, a1, a2 as i32, a3, (a4 as usize).min(4 * 1024 * 1024))
            };
            if count == 0 {
                return 0;
            }
            let in_slot = match proc_arc.get_desc(in_num) { Ok(s) => s, Err(e) => return e };
            let out_slot = match proc_arc.get_desc(out_num) { Ok(s) => s, Err(e) => return e };
            let mut in_explicit = if in_off_ptr != 0 {
                match read_user_pod::<i64>(in_off_ptr) {
                    Ok(v) if v >= 0 => Some(v as u64),
                    Ok(_) => return EINVAL,
                    Err(e) => return e,
                }
            } else {
                None
            };
            let mut out_explicit = if out_off_ptr != 0 {
                match read_user_pod::<i64>(out_off_ptr) {
                    Ok(v) if v >= 0 => Some(v as u64),
                    Ok(_) => return EINVAL,
                    Err(e) => return e,
                }
            } else {
                None
            };
            let Ok(backend) = get_backend() else { return EIO };
            let mut buf = vec![0u8; count.min(65536)];
            let mut copied = 0usize;
            while copied < count {
                let want = (count - copied).min(buf.len());
                let nread = match &in_slot.open.kind {
                    DescKind::Regular(reg) => {
                        let off = in_explicit.unwrap_or_else(|| reg.offset.load(Ordering::Acquire));
                        match backend.read_at(&reg.file.0, off, &mut buf[..want]) {
                            Ok(n) => {
                                if let Some(ref mut eo) = in_explicit {
                                    *eo += n as u64;
                                } else {
                                    reg.offset.store(off + n as u64, Ordering::Release);
                                }
                                n
                            }
                            Err(e) => return if copied > 0 { copied as i64 } else { map_native_err(e) },
                        }
                    }
                    DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                        crate::linux_tmpfs::TmpfsNode::File(f) => {
                            let off = in_explicit.unwrap_or_else(|| tmp.offset.load(Ordering::Acquire));
                            let n = crate::linux_tmpfs::Tmpfs::read_at(f, off, &mut buf[..want]);
                            if let Some(ref mut eo) = in_explicit {
                                *eo += n as u64;
                            } else {
                                tmp.offset.store(off + n as u64, Ordering::Release);
                            }
                            n
                        }
                        _ => return EINVAL,
                    },
                    DescKind::MemFd(mf) => {
                        let data = mf.data.lock();
                        let off = in_explicit.unwrap_or_else(|| mf.offset.load(Ordering::Acquire)) as usize;
                        if off >= data.len() {
                            0
                        } else {
                            let n = (data.len() - off).min(want);
                            buf[..n].copy_from_slice(&data[off..off + n]);
                            if let Some(ref mut eo) = in_explicit {
                                *eo += n as u64;
                            } else {
                                mf.offset.store((off + n) as u64, Ordering::Release);
                            }
                            n
                        }
                    }
                    _ => return EINVAL,
                };
                if nread == 0 {
                    break;
                }
                let nwritten = match &out_slot.open.kind {
                    DescKind::Regular(reg) => {
                        let pos = if let Some(eo) = out_explicit {
                            WritePosition::At(eo)
                        } else if (out_slot.open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0 {
                            WritePosition::Append
                        } else {
                            WritePosition::At(reg.offset.load(Ordering::Acquire))
                        };
                        match backend.write(&reg.file.0, pos, &buf[..nread]) {
                            Ok(res) => {
                                evict_shared_ro_for_file(backend, &reg.file.0);
                                if let Some(ref mut eo) = out_explicit {
                                    *eo += res.bytes as u64;
                                } else {
                                    reg.offset.store(res.next, Ordering::Release);
                                }
                                res.bytes
                            }
                            Err(e) => return if copied > 0 { copied as i64 } else { map_native_err(e) },
                        }
                    }
                    DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                        crate::linux_tmpfs::TmpfsNode::File(f) => {
                            let append = out_explicit.is_none()
                                && (out_slot.open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
                            let off = out_explicit.unwrap_or_else(|| tmp.offset.load(Ordering::Acquire));
                            let now_ns = host_env().map_or(0, |e| {
                                let ts = now_wall_ts(e);
                                (ts.tv_sec.max(0) as u64)
                                    .saturating_mul(1_000_000_000)
                                    .saturating_add(ts.tv_nsec.max(0) as u64)
                            });
                            let (n, next_off) = crate::linux_tmpfs::global()
                                .write_at(f, off, &buf[..nread], append, now_ns);
                            if let Some(ref mut eo) = out_explicit {
                                *eo += n as u64;
                            } else {
                                tmp.offset.store(next_off, Ordering::Release);
                            }
                            n
                        }
                        _ => return EINVAL,
                    },
                    DescKind::MemFd(mf) => {
                        let mut data = mf.data.lock();
                        let off = out_explicit.unwrap_or_else(|| mf.offset.load(Ordering::Acquire)) as usize;
                        let end = off.saturating_add(nread);
                        if end > data.len() {
                            data.resize(end, 0);
                        }
                        data[off..end].copy_from_slice(&buf[..nread]);
                        if let Some(ref mut eo) = out_explicit {
                            *eo += nread as u64;
                        } else {
                            mf.offset.store(end as u64, Ordering::Release);
                        }
                        nread
                    }
                    DescKind::PipeWrite(p) => {
                        let r = write_to_pipe(&proc_arc, cur_slot, p, false, &buf[..nread]);
                        if r < 0 { return if copied > 0 { copied as i64 } else { r }; }
                        r as usize
                    }
                    _ => return EINVAL,
                };
                copied += nwritten;
                if nwritten < nread {
                    break;
                }
            }
            if let Some(eo) = in_explicit {
                let _ = write_user_pod::<i64>(in_off_ptr, eo as i64);
            }
            if let Some(eo) = out_explicit {
                let _ = write_user_pod::<i64>(out_off_ptr, eo as i64);
            }
            copied as i64
        }
        SYS_TGKILL | SYS_TKILL | SYS_KILL => {
            let (target_pid, target_tid, sig) = if nr == SYS_TGKILL {
                (a0 as i32, a1 as i32, a2 as i32)
            } else if nr == SYS_TKILL {
                (proc_arc.pid, a0 as i32, a1 as i32)
            } else {
                (a0 as i32, 0, a1 as i32)
            };
            let target_proc = if (nr == SYS_KILL || nr == SYS_TGKILL)
                && target_pid > 0
                && target_pid != proc_arc.pid
            {
                PROCESSES.lock().get(&target_pid).cloned()
            } else {
                Some(proc_arc.clone())
            };
            let Some(target) = target_proc else {
                return ESRCH;
            };
            if sig == 6 || sig == 9 || sig == 11 || sig == 15 {
                if sig == 6 || sig == 11 {
                    let exe = target.exe_path.lock().clone();
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: linux-signal fatal pid={} exe={exe} sig={sig} rip={:#x}",
                        target.pid, frame.rcx
                    ));
                }
                target.exit_code.store(128 + sig, Ordering::Release);
                target.exiting.store(true, Ordering::Release);
                target.wake_all_desc_waiters();
                futex_wake_pid(target.pid);
                wake_sleepers_for_pid(target.pid);
                wake_all_thread_slots_for_pid(target.pid);
                if target.pid == proc_arc.pid {
                    if let Some(idx) = cur_slot.or_else(|| find_current_thread_slot(frame.rsp)) {
                        let ersp = THREAD_SLOTS[idx].enter_rsp.load(Ordering::Acquire);
                        if ersp != 0 {
                            *exit_req = Some((128 + sig, ersp));
                            return 0;
                        }
                    }
                }
            } else if (1..=64).contains(&sig) {
                let bit = 1u64 << ((sig as u32) - 1);
                let is_intr = (target.sig_interrupt_mask.load(Ordering::Acquire) & bit) != 0
                    || matches!(sig, 10 | 12 | 14);
                if is_intr {
                    let _ = interrupt_thread(target.pid, target_tid);
                }
            }
            0
        }
        SYS_EXIT => {
            let code = a0 as i32;
            if let Some(idx) = cur_slot.or_else(|| find_current_thread_slot(frame.rsp)) {
                let ersp = THREAD_SLOTS[idx].enter_rsp.load(Ordering::Acquire);
                if ersp != 0 {
                    *exit_req = Some((code, ersp));
                    return 0;
                }
            }
            0
        }
        SYS_EXIT_GROUP => {
            let code = a0 as i32;
            proc_arc.exit_code.store(code, Ordering::Release);
            proc_arc.exiting.store(true, Ordering::Release);
            proc_arc.wake_all_desc_waiters();
            futex_wake_pid(proc_arc.pid);
            wake_sleepers_for_pid(proc_arc.pid);
            wake_all_thread_slots_for_pid(proc_arc.pid);
            if let Some(idx) = cur_slot.or_else(|| find_current_thread_slot(frame.rsp)) {
                let ersp = THREAD_SLOTS[idx].enter_rsp.load(Ordering::Acquire);
                if ersp != 0 {
                    *exit_req = Some((code, ersp));
                    return 0;
                }
            }
            0
        }
        _ => {
            let mut logged = proc_arc.unimpl_logged.lock();
            if !logged.contains(&nr) && logged.len() < 32 {
                logged.push(nr);
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-syscall-unimpl pid={} nr={nr} rip={:#x} a0={:#x} a1={:#x}",
                    proc_arc.pid, frame.rcx, a0, a1
                ));
            }
            ENOSYS
        }
    };
    if let Some(sidx) = cur_slot {
        THREAD_SLOTS[sidx].last_nr.store(u64::MAX, Ordering::Relaxed);
    }
    if proc_arc.exiting.load(Ordering::Acquire) {
        if let Some(sidx) = cur_slot {
            let ersp = THREAD_SLOTS[sidx].enter_rsp.load(Ordering::Acquire);
            if ersp != 0 {
                let code = proc_arc.exit_code.load(Ordering::Acquire);
                *exit_req = Some((code, ersp));
                return 0;
            }
        }
    }
    result
}

fn proc_ref_resolve(proc_ref: &LinuxProcess, dir_num: i32, raw: &str) -> Result<String, i64> {
    proc_ref.resolve_path(dir_num, raw)
}

// --- Process Launch & Lifecycle ---

struct LinuxLaunchJob {
    exe_path: String,
    args: Vec<String>,
    cwd: String,
    stdin_path: Option<String>,
    stdout_path: Option<String>,
    extra_env: Vec<String>,
}

fn run_linux_process(job: LinuxLaunchJob) {
    let Ok(env) = host_env() else {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=no-host"));
        return;
    };
    let Ok(backend) = get_backend() else {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=no-backend"));
        return;
    };
    crate::arch::boost_for_compute_entry();
    let start_ns = env.host.now_ns();

    let pid = NEXT_TID.fetch_add(1, Ordering::Relaxed);
    let mut cmdline = Vec::with_capacity(1 + job.args.len());
    cmdline.push(job.exe_path.clone());
    cmdline.extend(job.args.iter().cloned());

    let mut env_strings: Vec<String> = vec![
        String::from("PATH=/native/linux/bin:/usr/bin:/bin"),
        String::from("HOME=/native/linux/home"),
        String::from("TMPDIR=/native/linux/tmp"),
        String::from("TERM=xterm-256color"),
        String::from("LANG=C.UTF-8"),
        String::from("LC_ALL=C.UTF-8"),
        String::from("LD_LIBRARY_PATH=/native/linux/usr/lib:/native/linux/lib64"),
        String::from("GIT_PAGER=cat"),
        String::from("PAGER=cat"),
    ];
    for entry in &job.extra_env {
        if let Some((key, _)) = entry.split_once('=') {
            if let Some(pos) = env_strings
                .iter()
                .position(|e| e.split_once('=').is_some_and(|(k, _)| k == key))
            {
                env_strings[pos] = entry.clone();
                continue;
            }
        }
        env_strings.push(entry.clone());
    }

    let (vm, start_entry, user_sp, stack_lo, stack_hi) =
        match prepare_fresh_vm_for_exec(env, backend, &job.exe_path, &cmdline, &env_strings) {
            Ok(v) => v,
            Err(e) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-run path={} error=load-elf err={e}",
                    job.exe_path
                ));
                return;
            }
        };

    if let Ok(home) = crate::browser_smp::homes().current() {
        home.reset_current_fork_util();
    }
    let stdout_buf = Arc::new(spin::Mutex::new(ConsoleBuffer::new()));
    let stderr_buf = Arc::new(spin::Mutex::new(ConsoleBuffer::new()));
    let proc_arc = Arc::new(LinuxProcess::new(
        pid,
        1,
        canonicalize_exe_path(backend, &job.exe_path),
        cmdline,
        job.cwd.clone(),
        Arc::new(spin::RwLock::new(vm)),
        DescTable::from_map(LinuxProcess::default_descs()),
        stdout_buf.clone(),
        stderr_buf.clone(),
    ));

    if let Some(ref sp) = job.stdin_path {
        let opts = OpenOptions {
            access: FileAccess::Read,
            create: false,
            exclusive: false,
            truncate: false,
            directory: false,
            follow_links: true,
            permissions: CreationPermissions::from(NativePermissions {
                read: true,
                write: false,
                execute: false,
            }),
        };
        match open_with_overlay(backend, sp, opts) {
            Ok((f, actual)) => {
                let _ = proc_arc.descs.insert_exact(
                    0,
                    DescSlot {
                        open: Arc::new(OpenDesc {
                            kind: DescKind::Regular(OpenRegular {
                                file: SharedOwnedFile(f),
                                path: actual,
                                is_dir: false,
                                read_only: true,
                                shared_file: spin::Mutex::new(None),
                                offset: AtomicU64::new(0),
                                dir_snap: spin::Mutex::new(None),
                                dir_idx: AtomicUsize::new(0),
                            }),
                            status_flags: AtomicU32::new(O_RDONLY),
                        }),
                        cloexec: false,
                    },
                );
            }
            Err(e) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-run path={} error=stdin-open-{e}",
                    job.exe_path
                ));
                proc_arc.current_vm().write().retire_all(env);
                return;
            }
        }
    }
    if let Some(ref op) = job.stdout_path {
        let opts = OpenOptions {
            access: FileAccess::ReadWrite,
            create: true,
            exclusive: false,
            truncate: true,
            directory: false,
            follow_links: true,
            permissions: CreationPermissions::from(NativePermissions {
                read: true,
                write: true,
                execute: false,
            }),
        };
        match open_with_overlay(backend, op, opts) {
            Ok((f, actual)) => {
                let _ = proc_arc.descs.insert_exact(
                    1,
                    DescSlot {
                        open: Arc::new(OpenDesc {
                            kind: DescKind::Regular(OpenRegular {
                                file: SharedOwnedFile(f),
                                path: actual,
                                is_dir: false,
                                read_only: false,
                                shared_file: spin::Mutex::new(None),
                                offset: AtomicU64::new(0),
                                dir_snap: spin::Mutex::new(None),
                                dir_idx: AtomicUsize::new(0),
                            }),
                            status_flags: AtomicU32::new(O_RDWR),
                        }),
                        cloexec: false,
                    },
                );
            }
            Err(e) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-run path={} error=stdout-open-{e}",
                    job.exe_path
                ));
                proc_arc.current_vm().write().retire_all(env);
                return;
            }
        }
    }

    LINUX_WORKER_POOL_SHUTDOWN.store(false, Ordering::Release);
    prof_reset();
    let hm_start = env.host.mapping_metrics();
    let fc_start = crate::file_cache::stats();
    let vc_start = crate::vfs_cache::stats();
    let op_start = crate::ext4_native::open_stats_snapshot();
    let pf_huge_start = LINUX_PF_HUGE_COMMITS.load(Ordering::Relaxed);
    let pf_base_start = LINUX_PF_BASE_COMMITS.load(Ordering::Relaxed);
    let pf_retry_start = LINUX_PF_RETRIES.load(Ordering::Relaxed);
    PROCESSES.lock().insert(pid, proc_arc.clone());
    install_handlers(
        linux_syscall_dispatch,
        lookup_kstack_for_syscall,
        lookup_kstack_for_preempt,
    );
    install_pf_handler(linux_pf_handler);

    let orig_fs = read_fs_base();
    let Some(main_slot) = alloc_thread_slot(&proc_arc, pid, pid, 0, orig_fs, stack_lo, stack_hi, 0) else {
        clear_pf_handler();
        clear_handlers();
        PROCESSES.lock().remove(&pid);
        proc_arc.current_vm().write().retire_all(env);
        return;
    };

    set_scheduler_vm_mask(Some(proc_arc.current_vm().read().used_cpus.clone()));
    // SAFETY: start_entry and user_sp are valid mapped ELF/stack addresses in this address space.
    let exit_code = unsafe {
        enter_entry(
            start_entry,
            user_sp,
            0,
            &THREAD_SLOTS[main_slot].enter_rsp,
        )
    };
    set_scheduler_vm_mask(None);

    proc_arc.exiting.store(true, Ordering::Release);
    // Signal only descendants of this launched root process before tearing down.
    let descendants: Vec<Arc<LinuxProcess>> = {
        let map = PROCESSES.lock();
        let mut owned_pids = vec![pid];
        let mut changed = true;
        while changed {
            changed = false;
            for (&cid, p) in map.iter() {
                if !owned_pids.contains(&cid) && owned_pids.contains(&p.ppid) {
                    owned_pids.push(cid);
                    changed = true;
                }
            }
        }
        owned_pids
            .into_iter()
            .filter(|&cid| cid != pid)
            .filter_map(|cid| map.get(&cid).cloned())
            .collect()
    };
    for p in &descendants {
        p.exiting.store(true, Ordering::Release);
        p.wake_all_desc_waiters();
        p.signal_vfork_done();
        p.wake_child_waiters();
    }
    proc_arc.wake_all_desc_waiters();
    futex_wake_all();
    wake_all_sleepers();
    wake_all_thread_slots_for_pid(pid);
    for d in &descendants {
        wake_all_thread_slots_for_pid(d.pid);
    }
    let drain_deadline = env.host.now_ns().saturating_add(2_000_000_000);
    while env.host.now_ns() < drain_deadline {
        let busy_workers = proc_arc.live_workers.load(Ordering::Acquire) > 0
            || descendants.iter().any(|p| !p.exited.load(Ordering::Acquire));
        if !busy_workers {
            break;
        }
        proc_arc.wake_all_desc_waiters();
        for p in &descendants {
            p.wake_all_desc_waiters();
            wake_all_thread_slots_for_pid(p.pid);
        }
        futex_wake_all();
        wake_all_sleepers();
        wake_all_thread_slots_for_pid(pid);
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }

    let workers_left = proc_arc.live_workers.load(Ordering::Acquire);
    let children_left = descendants
        .iter()
        .filter(|p| !p.exited.load(Ordering::Acquire))
        .count();

    free_thread_slot(main_slot);
    if workers_left == 0 && children_left == 0 {
        let is_empty = {
            let mut map = PROCESSES.lock();
            map.remove(&pid);
            for d in &descendants {
                map.remove(&d.pid);
            }
            map.is_empty()
        };
        if is_empty {
            drain_linux_worker_pool();
            clear_pf_handler();
            clear_handlers();
        }
    }

    stdout_buf.lock().flush("linux-stdout");
    stderr_buf.lock().flush("linux-stderr");

    proc_arc.exited.store(true, Ordering::Release);
    proc_arc.close_all_descs();
    if workers_left == 0 && children_left == 0 {
        let vm_arc = proc_arc.current_vm();
        let flushes = vm_arc.read().collect_shared_flushes(0, u64::MAX);
        if !flushes.is_empty() {
            let _ = flush_shared_ranges(&flushes);
        }
        vm_arc.write().retire_all(env);
    } else {
        for slot in &THREAD_SLOTS {
            if slot.active.load(Ordering::Acquire) && slot.pid.load(Ordering::Acquire) == pid {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-teardown lingering tid={} last_nr={}",
                    slot.tid.load(Ordering::Acquire),
                    slot.last_nr.load(Ordering::Relaxed)
                ));
            }
        }
        crate::application_runtime::log_line(format_args!(
            "AluminOS: linux-teardown retained-vm workers={workers_left} children={children_left}"
        ));
    }

    let elapsed_us = env.host.now_ns().saturating_sub(start_ns) / 1000;
    let final_code = proc_arc.exit_code.load(Ordering::Acquire);
    let reported_code = if final_code != 0 { final_code } else { exit_code };
    let syscalls = proc_arc.syscall_count.load(Ordering::Relaxed);
    let pf_huge = LINUX_PF_HUGE_COMMITS.load(Ordering::Relaxed).saturating_sub(pf_huge_start);
    let pf_base = LINUX_PF_BASE_COMMITS.load(Ordering::Relaxed).saturating_sub(pf_base_start);
    let pf_retry = LINUX_PF_RETRIES.load(Ordering::Relaxed).saturating_sub(pf_retry_start);
    crate::application_runtime::log_line(format_args!(
        "AluminOS: linux-run path={} exit={} elapsed_us={} syscalls={} pf_huge={} pf_base={} pf_retry={}",
        job.exe_path, reported_code, elapsed_us, syscalls, pf_huge, pf_base, pf_retry
    ));
    let hm_end = env.host.mapping_metrics();
    let hm_hz = crate::arch::time::CounterReader::for_current()
        .map(|r| r.frequency())
        .unwrap_or(1_000_000_000) as f64;
    let hm_acq = hm_end[0].saturating_sub(hm_start[0]);
    let hm_cont = hm_end[1].saturating_sub(hm_start[1]);
    let hm_wait_ms = hm_end[2].saturating_sub(hm_start[2]) as f64 * 1e3 / hm_hz;
    let hm_held_ms = hm_end[3].saturating_sub(hm_start[3]) as f64 * 1e3 / hm_hz;
    let fc_end = crate::file_cache::stats();
    let vc_end = crate::vfs_cache::stats();
    let op_end = crate::ext4_native::open_stats_snapshot();
    crate::application_runtime::log_line(format_args!(
        "AluminOS: linux-prof madvise_ms={:.1}({}) mmap_ms={:.1}({}|sf={:.1}|fr={:.1}|an={:.1}) munmap_ms={:.1} mprot_ms={:.1} pf_ms={:.1}(al={:.1}|cm={:.1}|lk={:.1}|sf={:.1}|pr={:.1}) hm=({}/{}|w={:.1}|h={:.1}) open_ms={:.1} stat_ms={:.1} read_ms={:.1} write_ms={:.1} futex_ms={:.1} spawn_ms={:.1} fc=({}/{}|{}M) vc=(d={}/{}/{}|i={}/{}) op=({}/{}/{}) cpu=[{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}]",
        prof_sum(PROF_MADVISE_NS) as f64 / 1e6,
        prof_sum(PROF_MADVISE_CALLS),
        prof_sum(PROF_MMAP_NS) as f64 / 1e6,
        prof_sum(PROF_MMAP_CALLS),
        prof_sum(PROF_MMAP_SF_LOAD_NS) as f64 / 1e6,
        prof_sum(PROF_MMAP_FILE_READ_NS) as f64 / 1e6,
        prof_sum(PROF_MMAP_ANON_NS) as f64 / 1e6,
        prof_sum(PROF_MUNMAP_NS) as f64 / 1e6,
        prof_sum(PROF_MPROTECT_NS) as f64 / 1e6,
        prof_sum(PROF_PF_NS) as f64 / 1e6,
        prof_sum(PROF_PF_ALLOC_NS) as f64 / 1e6,
        prof_sum(PROF_PF_COMMIT_NS) as f64 / 1e6,
        prof_sum(PROF_PF_LOCK_NS) as f64 / 1e6,
        prof_sum(PROF_PF_SF_NS) as f64 / 1e6,
        prof_sum(PROF_PF_PRIV_NS) as f64 / 1e6,
        hm_acq,
        hm_cont,
        hm_wait_ms,
        hm_held_ms,
        prof_sum(PROF_OPEN_NS) as f64 / 1e6,
        prof_sum(PROF_STAT_NS) as f64 / 1e6,
        prof_sum(PROF_READ_NS) as f64 / 1e6,
        prof_sum(PROF_WRITE_NS) as f64 / 1e6,
        prof_sum(PROF_FUTEX_NS) as f64 / 1e6,
        prof_sum(PROF_SPAWN_EXEC_NS) as f64 / 1e6,
        fc_end.clean_hits.wrapping_sub(fc_start.clean_hits),
        fc_end.misses.wrapping_sub(fc_start.misses),
        fc_end.clean_bytes / (1024 * 1024),
        vc_end.dcache_hits.wrapping_sub(vc_start.dcache_hits),
        vc_end.dcache_neg_hits.wrapping_sub(vc_start.dcache_neg_hits),
        vc_end.dcache_misses.wrapping_sub(vc_start.dcache_misses),
        vc_end.icache_hits.wrapping_sub(vc_start.icache_hits),
        vc_end.icache_misses.wrapping_sub(vc_start.icache_misses),
        op_end.0.wrapping_sub(op_start.0),
        op_end.1.wrapping_sub(op_start.1),
        op_end.2.wrapping_sub(op_start.2),
        prof_cpu_hist(0),
        prof_cpu_hist(1),
        prof_cpu_hist(2),
        prof_cpu_hist(3),
        prof_cpu_hist(4),
        prof_cpu_hist(5),
        prof_cpu_hist(6),
        prof_cpu_hist(7),
        prof_cpu_hist(8),
        prof_cpu_hist(9),
        prof_cpu_hist(10),
        prof_cpu_hist(11),
        prof_cpu_hist(12),
        prof_cpu_hist(13),
        prof_cpu_hist(14),
        prof_cpu_hist(15),
    ));
}

unsafe extern "C" fn run_linux_process_thread(arg: *mut c_void) -> *mut c_void {
    // SAFETY: ownership transferred from Box::into_raw in launch().
    let job = unsafe { Box::from_raw(arg.cast::<LinuxLaunchJob>()) };
    run_linux_process(*job);
    LAUNCH_RUNNING.store(false, Ordering::Release);
    ptr::null_mut()
}

pub(crate) fn launch(arguments: &[u8]) -> bool {
    if !is_supported() {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=arch-unsupported"));
        return false;
    }
    if HOST_ENV.get().is_none() || BACKEND_PTR.load(Ordering::Acquire).is_null() {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=not-installed"));
        return false;
    }
    let mut tokens = Vec::new();
    for part in arguments.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let Ok(s) = core::str::from_utf8(part) else {
            crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=invalid-utf8"));
            return false;
        };
        tokens.push(String::from(s));
    }
    let mut cwd = String::from("/");
    let mut stdin_path = None;
    let mut stdout_path = None;
    let mut extra_env = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "--cwd" if i + 1 < tokens.len() => {
                cwd = tokens[i + 1].clone();
                i += 2;
            }
            "--stdin" if i + 1 < tokens.len() => {
                stdin_path = Some(tokens[i + 1].clone());
                i += 2;
            }
            "--stdout" if i + 1 < tokens.len() => {
                stdout_path = Some(tokens[i + 1].clone());
                i += 2;
            }
            "--env" if i + 1 < tokens.len() => {
                extra_env.push(tokens[i + 1].clone());
                i += 2;
            }
            _ => break,
        }
    }
    if i >= tokens.len() {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run error=missing-exe"));
        return false;
    }
    let exe_path = tokens[i].clone();
    let args = tokens[i + 1..].to_vec();

    if LAUNCH_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: linux-run path={exe_path} error=busy"
        ));
        return false;
    }

    let raw_job = Box::into_raw(Box::new(LinuxLaunchJob {
        exe_path: exe_path.clone(),
        args,
        cwd,
        stdin_path,
        stdout_path,
        extra_env,
    }));
    let mut handle = ptr::null_mut();
    let status = crate::browser_guest::with_win64_launch_migratable(
        linux_allowed_mask(),
        0,
        || unsafe {
            aluminos_libc_thread_create(
                LINUX_KERNEL_THREAD_STACK_BYTES,
                run_linux_process_thread,
                raw_job.cast(),
                &mut handle,
            )
        },
    );
    if status != 0 {
        unsafe { drop(Box::from_raw(raw_job)) };
        LAUNCH_RUNNING.store(false, Ordering::Release);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: linux-run path={exe_path} error=spawn-failed status={status}"
        ));
        return false;
    }
    unsafe {
        let _ = pthread_detach(handle);
    }
    true
}
