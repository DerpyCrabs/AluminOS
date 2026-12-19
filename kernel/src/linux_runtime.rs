//! Linux ELF execution, guest memory access and scheduler bindings.

pub(crate) mod wayland;
use aluminos_linux::derpl_ffi::{audio::*, fd_io::*, net_sockets::*, proc_threads::*, runtime_core::*, vm_space::*};

use alloc::{collections::BTreeMap, format, string::String, sync::Arc, vec, vec::Vec};
use aluminos_acpi::host::Host;
use aluminos_linux::{
    abi::*,
    elf::{
        ElfImage, PF_W, PF_X, align_down, align_up, find_defined_dynsym_vaddr, find_dynsym_sections, parse_section_table_info,
    },
};
use aluminos_native_services::{
    Access as FileAccess, CreationPermissions, DirectorySnapshot, Error as NativeError, FileKind, Metadata as NativeMetadata,
    NativeServices as _, OpenOptions, Permissions as NativePermissions, WritePosition,
};
use aluminos_network::{
    Connection as NetConnection, DnsQuery as NetDnsQuery, Endpoint as NetEndpoint, Error as NetError,
    Network as AluminosNetwork, ReceiveStatus as NetReceiveStatus, State as NetTcpState,
};
use aluminos_scheduler::{Thread as _, WaitToken};
use core::{
    mem::size_of,
    ptr,
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};

use crate::{
    acpi_host::BootstrapHost,
    arch::{
        linux_syscall::{
            LinuxSyscallFrame, clear_handlers, clear_pf_handler, enter_clone_child, enter_entry, exit_thread, install_handlers,
            install_pf_handler, is_supported, read_fs_base, write_fs_base,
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
const PIPE_CAPACITY: usize = 65536;
const LINUX_UID: u32 = 1000;
const LINUX_GID: u32 = 1000;
const FRAME_WORDS: usize = size_of::<LinuxSyscallFrame>() / size_of::<u64>();
type FrameWords = [u64; FRAME_WORDS];

struct HostEnv {
    host: &'static BootstrapHost,
    frames: &'static Frames,
}

static HOST_ENV: spin::Once<HostEnv> = spin::Once::new();
static BACKEND_PTR: AtomicPtr<Backend> = AtomicPtr::new(ptr::null_mut());
static LAUNCH_RUNNING: AtomicBool = AtomicBool::new(false);
static PROCESSES: spin::Mutex<BTreeMap<i32, Arc<LinuxProcess>>> = spin::Mutex::new(BTreeMap::new());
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
        Self { counters: [const { AtomicU64::new(0) }; PROF_COUNTERS], cpu_syscalls: AtomicU64::new(0) }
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
    pid: AtomicI32,
    tid: AtomicI32,
    fs_base: AtomicU64,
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
            pid: AtomicI32::new(0),
            tid: AtomicI32::new(0),
            fs_base: AtomicU64::new(0),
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
        Self { fs_base: AtomicU64::new(0), slot_idx: AtomicUsize::new(usize::MAX) }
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
fn slot_tid(slot: Option<usize>) -> i32 {
    slot.map_or(0, |i| THREAD_SLOTS[i].tid.load(Ordering::Acquire))
}

fn is_thread_intr(slot: Option<usize>) -> bool {
    lpt_interrupted(slot_tid(slot), false) == 1
}
// Scheduler keys are per ticket so a requeued futex keeps its wake target.
fn scheduler_key(ticket: u64) -> (usize, u64) {
    (1 + ticket as usize % 1023, ticket | (1 << 63))
}

fn deliver_wakes() {
    let mut event = [0; 2];
    loop {
        let tid = lpt_take_wake(&mut event);
        if tid <= 0 {
            break;
        }
        let mut info = [0; 18];
        if lpt_thread_info(tid as i32, &mut info) != 0 || info[13] != event[0] {
            continue;
        }
        if event[1] == 1 {
            let (shard, key) = scheduler_key(event[0]);
            crate::derpl_bridge::wait_wake(shard, 0, 0, key, false);
        }
        if let Some(idx) = THREAD_SLOTS.iter().position(|s| s.tid.load(Ordering::Acquire) == tid as i32) {
            let target = THREAD_SLOT_WAKE[idx].0.lock().clone();
            if let Some(w) = target {
                wake_slot_target(w);
            }
        }
    }
}
fn wake_slot_target(target: SlotWakeTarget) {
    let token = match &target {
        SlotWakeTarget::Signal(sig) => {
            sig.signaled.store(true, Ordering::SeqCst);
            &sig.token
        }
        SlotWakeTarget::Token(tok) => tok.as_ref(),
    };
    if let Ok(home) = crate::browser_smp::homes().current() {
        let _ = home.wake(token, true);
    }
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
        p.exit_group(0);
    }

    while LAUNCH_RUNNING.load(Ordering::Acquire) && host.now_ns() < deadline {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            core::hint::spin_loop();
        }
    }
    stop_audio();
    crate::linux_vulkan::shutdown();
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
    lrc_user_range(addr, len as u64)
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
    user_slice_mut(addr, src.len())?.copy_from_slice(src);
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

pub(crate) fn read_user_pod<T: Copy>(addr: u64) -> Result<T, i64> {
    if !user_addr_ok(addr, size_of::<T>()) {
        return Err(EFAULT);
    }
    // SAFETY: validated canonical address; unaligned read handles packed/unaligned user pointers.
    Ok(unsafe { ptr::read_unaligned(addr as *const T) })
}

pub(crate) fn write_user_pod<T: Copy>(addr: u64, val: T) -> Result<(), i64> {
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
            Self::Stack { buf, len } => String::from(core::str::from_utf8(&buf[..len]).unwrap_or("")),
            Self::Heap(s) => s,
        }
    }
}

fn path_bytes(mut f: impl FnMut(&mut [u8]) -> i64) -> Result<UserPathBuf, i64> {
    let mut buf = [0; 512];
    let n = f(&mut buf);
    if n != ERANGE {
        return Ok(UserPathBuf::Stack { buf, len: checked(n)? as usize });
    }
    let mut bytes = vec![0; 4096];
    let len = checked(f(&mut bytes))? as usize;
    bytes.truncate(len);
    String::from_utf8(bytes).map(UserPathBuf::Heap).map_err(|_| EINVAL)
}
fn overlay_fallback(path: &str) -> Option<String> {
    path_bytes(|buf| lrc_overlay(path.as_bytes(), true, false, buf)).ok().map(UserPathBuf::into_string)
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
        let b = read_user_pod::<u8>(p)?;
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

pub(crate) fn read_user_cstr(addr: u64, max_len: usize) -> Result<String, i64> {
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

fn with_user_word<T>(addr: u64, f: impl FnOnce(&AtomicU32) -> T) -> Result<T, i64> {
    if !user_addr_ok(addr, 4) || (addr & 3) != 0 {
        return Err(EFAULT);
    }
    // SAFETY: the aligned word belongs to the active address space and is only accessed atomically.
    Ok(f(unsafe { &*(addr as *const AtomicU32) }))
}

fn user_atomic_u32_load(addr: u64) -> Result<u32, i64> {
    with_user_word(addr, |a| a.load(Ordering::Acquire))
}

fn user_atomic_u32_store(addr: u64, val: u32) -> Result<(), i64> {
    with_user_word(addr, |a| a.store(val, Ordering::Release))
}

fn wake_op_word(dest: u64, bits: u32) -> Result<bool, i64> {
    with_user_word(dest, |atom| {
        let mut old = atom.load(Ordering::Acquire);
        loop {
            let mut word = [old as u64];
            let both = checked(lpt_futex_wake_op(dest, bits, &mut word))?;
            match atom.compare_exchange_weak(old, word[0] as u32, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Ok(both != 0),
                Err(actual) => old = actual,
            }
        }
    })?
}

// --- Thread slot registry & kstack lookup ---

fn alloc_thread_slot(
    proc_arc: &Arc<LinuxProcess>,
    pid: i32,
    tid: i32,
    fs_base: u64,
    user_stack_lo: u64,
    user_stack_hi: u64,
    clear_child_tid: u64,
) -> Option<usize> {
    for (idx, slot) in THREAD_SLOTS.iter().enumerate() {
        if slot.active.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            *THREAD_SLOT_PROCS[idx].0.write() = Some(proc_arc.clone());
            slot.pid.store(pid, Ordering::Release);
            slot.tid.store(tid, Ordering::Release);
            slot.paused.store(false, Ordering::Release);
            *THREAD_SLOT_WAKE[idx].0.lock() = None;
            slot.fs_base.store(fs_base, Ordering::Release);
            slot.enter_rsp.store(0, Ordering::Release);
            slot.clear_child_tid.store(clear_child_tid, Ordering::Release);
            slot.user_stack_lo.store(user_stack_lo, Ordering::Release);
            slot.user_stack_hi.store(user_stack_hi, Ordering::Release);
            slot.syscall_count.store(0, Ordering::Release);
            let need = idx + 1;
            let mut cur_hwm = THREAD_SLOT_HWM.load(Ordering::Acquire);
            while need > cur_hwm {
                match THREAD_SLOT_HWM.compare_exchange_weak(cur_hwm, need, Ordering::AcqRel, Ordering::Acquire) {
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
        *THREAD_SLOT_WAKE[idx].0.lock() = None;
        slot.fs_base.store(0, Ordering::Release);
        slot.enter_rsp.store(0, Ordering::Release);
        slot.user_stack_lo.store(0, Ordering::Release);
        slot.user_stack_hi.store(0, Ordering::Release);
        slot.clear_child_tid.store(0, Ordering::Release);
        slot.pid.store(0, Ordering::Release);
        slot.tid.store(0, Ordering::Release);
        let old = THREAD_SLOT_PROCS[idx].0.write().take();
        slot.active.store(false, Ordering::Release);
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
    if !slot.active.load(Ordering::Acquire) || slot.paused.load(Ordering::Acquire) || slot.fs_base.load(Ordering::Acquire) != fs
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
    let tid = lpt_lookup(fs, user_rsp, 0) as i32;
    if tid <= 0 {
        return None;
    }
    let idx = THREAD_SLOTS[..THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS)]
        .iter()
        .position(|s| s.active.load(Ordering::Acquire) && s.tid.load(Ordering::Acquire) == tid)?;
    record_cached_slot(fs, idx);
    Some(idx)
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
    Regular { file: Arc<OpenDesc>, file_offset: u64, mapped_len: u64 },
    MemFd { memfd: Arc<MemMapping>, file_offset: u64, mapped_len: u64 },
    Tmpfs { file: Arc<crate::linux_tmpfs::TmpfsFile>, file_offset: u64, mapped_len: u64 },
}

impl SharedBacking {
    fn mapped_len(&self) -> u64 {
        match self {
            Self::Regular { mapped_len, .. } | Self::MemFd { mapped_len, .. } | Self::Tmpfs { mapped_len, .. } => *mapped_len,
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

static SHARED_RO_MAPPINGS: [AlignedSharedRoShard; SHARED_RO_SHARDS] = [const { AlignedSharedRoShard::new() }; SHARED_RO_SHARDS];
static SHARED_RO_COUNT: AtomicUsize = AtomicUsize::new(0);
static SHARED_RO_INFLIGHT: spin::Mutex<BTreeMap<SharedRoKey, Arc<spin::Mutex<()>>>> = spin::Mutex::new(BTreeMap::new());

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
        Self { key, loader: Some(acquire_shared_ro_loader(key)) }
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
    let seg_file_end = align_up(seg_file_offset.saturating_add(seg_file_size), PAGE_BYTES)?.min(aligned_total);
    let rem_mod = seg_file_start.wrapping_add(delta_mod_2m) & (HUGEPAGE_BYTES - 1);
    let f0 = if rem_mod == 0 { seg_file_start } else { seg_file_start.saturating_add(HUGEPAGE_BYTES - rem_mod) };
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
    let lo = SharedFileKey { ino: ino_u64, file_len: 0, mtime_sec: i64::MIN, mtime_nsec: 0 };
    let hi = SharedFileKey { ino: ino_u64, file_len: u64::MAX, mtime_sec: i64::MAX, mtime_nsec: u32::MAX };
    shared_file_shard(ino_u64).try_read().is_some_and(|map| map.range(lo..=hi).next().is_some())
}
static SHARED_FILE_INFLIGHT: spin::Mutex<BTreeMap<SharedFileKey, Arc<spin::Mutex<()>>>> = spin::Mutex::new(BTreeMap::new());
static EXEC_ELF_PATH_CACHE: spin::RwLock<BTreeMap<String, (u64, Arc<SharedFileBacking>)>> = spin::RwLock::new(BTreeMap::new());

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

fn copy_from_shared_chunks(chunks: &[(u64, Arc<SharedPhysExtent>)], file_len: u64, file_off: u64, dst: &mut [u8]) {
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
        let Some((f0, f1, delta_mod_2m)) = aligned_huge_file_span(seg.vaddr, seg.file_offset, seg.file_size, aligned_total)
        else {
            continue;
        };
        if out
            .iter()
            .any(|existing| existing.va_minus_file_mod_2m == delta_mod_2m && existing.file_start < f1 && f0 < existing.file_end)
        {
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
    let fork_v = find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"__fork")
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
    if !is_supported() || meta.length < SHARED_FILE_MIN_BYTES || meta.length > SHARED_FILE_MAX_BYTES {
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
        elf_image.as_ref().is_some_and(|img| patch_libc_fork_in_raw_chunks(&mut raw_chunks, meta.length, img))
    } else {
        false
    };
    let chunks: Vec<(u64, Arc<SharedPhysExtent>)> =
        raw_chunks.into_iter().map(|(off, p)| (off, SharedPhysExtent::new(p))).collect();
    let aligned_segments =
        elf_image.as_ref().map(|img| build_aligned_segments(env, &chunks, meta.length, aligned_total, img)).unwrap_or_default();
    let backing = Arc::new(SharedFileBacking { file_len: meta.length, chunks, aligned_segments, elf_image, libc_fork_patched });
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
    if !is_supported() || file_len < SHARED_FILE_MIN_BYTES || file_len > SHARED_FILE_MAX_BYTES {
        return None;
    }
    let cgen = file.content_gen.load(Ordering::Acquire);
    let key = SharedFileKey { ino: file.ino | (1u64 << 63), file_len, mtime_sec: cgen as i64, mtime_nsec: 0 };
    if let Some(existing) = shared_file_shard(key.ino).read().get(&key).cloned() {
        return Some(existing);
    }
    // Always back ET_DYN (.so / PIE) tmpfs files immediately; skip single-use non-ET_DYN
    // scratch objects (.rcgu.o) so they do not bloat SHARED_FILE_BACKINGS.
    if file.mmap_count.load(Ordering::Relaxed) <= 1 {
        let mut hdr = [0u8; 20];
        let n = crate::linux_tmpfs::Tmpfs::read_at(file, 0, &mut hdr);
        let is_et_dyn = n >= 18 && &hdr[0..4] == b"\x7fELF" && u16::from_le_bytes([hdr[16], hdr[17]]) == 3;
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
        let done = if to_read > 0 { crate::linux_tmpfs::Tmpfs::read_at(file, cur, &mut dst[..to_read]) } else { 0 };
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
    let aligned_segments =
        elf_image.as_ref().map(|img| build_aligned_segments(env, &chunks, file_len, aligned_total, img)).unwrap_or_default();
    let backing = Arc::new(SharedFileBacking { file_len, chunks, aligned_segments, elf_image, libc_fork_patched: false });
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

    fn decommit_range_dynamic(&mut self, env: &HostEnv, start: u64, end: u64, _cpu_mask: &AtomicU64) -> Result<(), i64> {
        self.clear_lazy_range(start, end);
        let committed_copy = self.committed.clone();
        for (cs, ce) in committed_copy {
            let os = cs.max(start);
            let oe = ce.min(end);
            if os < oe {
                // Single-CR3 Intel SDM law: decommit frees physical frames and leaves
                // PTEs non-present; all CPUs must be flushed before frames/VAs reuse.
                let retired = env.host.decommit_owned(&mut self.res, os, oe - os).map_err(|_| ENOMEM)?;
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
            let use_huge = step >= HUGEPAGE_BYTES && (va_abs % HUGEPAGE_BYTES == 0) && (phys_abs % HUGEPAGE_BYTES == 0);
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
            env.host.commit_shared_owned_batch(&mut self.res, specs).map_err(|_| ENOMEM)?;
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
            env.host.commit_shared_owned_batch(&mut self.res, specs).map_err(|_| ENOMEM)?;
        }
        for &(va_off, len, file_off, _) in runs {
            self.record_shared_committed(va_off, va_off + len, backing.clone(), file_off);
        }
        Ok(())
    }

    fn materialize_private_rw(&mut self, env: &HostEnv, start: u64, end: u64, cpu_mask: &AtomicU64) -> Result<(), i64> {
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
        self.lazy_file_slices.push(LazyFileSlice { start, end, backing, file_off, access });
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
        self.lazy_ranges.iter().copied().find(|&(ls, le)| page_off >= ls && page_off < le)
    }

    fn lazy_file_containing(&self, page_off: u64) -> Option<&LazyFileSlice> {
        self.lazy_file_slices.iter().find(|sl| page_off >= sl.start && page_off < sl.end)
    }

    fn plan_lazy_fault(&self, vm: u64, addr: u64) -> LazyFaultPlan {
        let page_off = align_down(addr - self.base, PAGE_BYTES);
        if is_interval_covered(&self.committed, page_off, page_off + PAGE_BYTES) {
            return LazyFaultPlan::AlreadyCommitted;
        }
        let file = self.lazy_file_containing(page_off);
        let mut chunks = Vec::new();
        let (lo, hi) = if let Some(sl) = file {
            for (off, ext) in &sl.backing.chunks {
                chunks.extend([*off, ext.bytes(), ext.phys_start(), u64::MAX]);
            }
            for seg in &sl.backing.aligned_segments {
                for (off, ext) in &seg.chunks {
                    chunks.extend([*off, ext.bytes(), ext.phys_start(), seg.va_minus_file_mod_2m]);
                }
            }
            (sl.start, sl.end)
        } else if let Some(span) = self.lazy_interval_containing(page_off) {
            span
        } else {
            return LazyFaultPlan::Decline;
        };
        let mut f = LvmFault::default();
        let rc = lvm_fault(vm, addr, &chunks, u64::MAX, &mut f);
        if rc == EBUSY {
            return LazyFaultPlan::AlreadyCommitted;
        }
        if rc < 0 {
            return LazyFaultPlan::Decline;
        }
        // A concurrent page installation or a smaller allocation can change
        // residency. Only the reservation knows which pages actually landed.
        lvm_finish(vm, false);
        if rc == 0 {
            return LazyFaultPlan::Decline;
        }
        let Some((gs, ge)) = self.uncommitted_gaps(lo, hi).into_iter().find(|&(s, e)| s <= page_off && page_off < e) else {
            return LazyFaultPlan::AlreadyCommitted;
        };
        let (start, end) = if f.len != 0 {
            (gs.max(f.addr.saturating_sub(self.base)), ge.min((f.addr + f.len).saturating_sub(self.base)))
        } else {
            (page_off, page_off + PAGE_BYTES)
        };
        if let Some(sl) = file {
            let file_off = sl.file_off + (start - sl.start);
            let backing = sl.backing.clone();
            let access = sl.access;
            let len = end - start;
            if f.kind == 4 {
                return LazyFaultPlan::SharedFile { va_off: start, len, backing, file_off, access };
            }
            return LazyFaultPlan::PrivateFile { va_off: start, len, backing, file_off, access };
        }
        if f.huge && end - start == HUGEPAGE_BYTES && self.allow_huge {
            return LazyFaultPlan::Huge { chunk_off: start, page_off, gap_lo: start, gap_hi: end };
        }
        LazyFaultPlan::Base { page_off, gap_lo: start, gap_hi: end, small_chunk: f.small }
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
                    let alloc_res =
                        if zero_fill { env.frames.allocate(pages, 1) } else { env.frames.allocate_for_dma(pages, 1) };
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

// Edits remain tentative until the reservation operations succeed.
struct VmEdit(u64);
impl VmEdit {
    fn begin(id: u64, result: i64) -> Result<Self, i64> {
        checked(result)?;
        Ok(Self(id))
    }
    fn accept(mut self) -> Result<(), i64> {
        checked(lvm_finish(self.0, true))?;
        self.0 = 0;
        Ok(())
    }
}
impl Drop for VmEdit {
    fn drop(&mut self) {
        if self.0 != 0 {
            lvm_finish(self.0, false);
        }
    }
}
fn region_id() -> u64 {
    NEXT_VM_REGION_ID.fetch_add(1, Ordering::Relaxed)
}

struct VmSpace {
    id: u64,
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
}

impl VmSpace {
    fn new() -> Self {
        let init_mask = crate::arch::runtime::current_cpu_index().filter(|&c| c < 64).map(|c| 1u64 << c).unwrap_or(u64::MAX);
        Self {
            id: region_id(),
            regions: Vec::new(),
            shared_ro_regions: Vec::new(),
            used_cpus: Arc::new(AtomicU64::new(init_mask)),
            va_cache_huge: BTreeMap::new(),
            va_cache_huge_bytes: 0,
            va_cache_small: BTreeMap::new(),
            va_cache_small_bytes: 0,
            brk_region_idx: None,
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
                env.host.reserve_owned(LINUX_BRK_RESERVE_BYTES, HUGEPAGE_BYTES).map_err(|_| ENOMEM)?
            }
        };
        let base = res.address();
        let idx = self.regions.len();
        self.regions.push(VmRegion::new(res, true));
        self.brk_region_idx = Some(idx);
        let bounds = LvmBounds {
            low: PAGE_BYTES,
            high: 0x800000000000,
            heap: base,
            limit: base + LINUX_BRK_RESERVE_BYTES,
            heap_id: self.regions[idx].id,
        };
        checked(lvm_create(self.id, bounds, self.used_cpus.load(Ordering::Acquire)))?;
        for r in &self.regions[..idx] {
            if r.is_exec_stack {
                VmEdit::begin(self.id, lvm_stack(self.id, r.base, r.id, false))?.accept()?;
            } else {
                self.record_map(LvmMap {
                    addr: r.base,
                    len: r.len,
                    id: r.id,
                    flags: MAP_PRIVATE | MAP_ANONYMOUS,
                    prot: PROT_READ | PROT_WRITE,
                    ..Default::default()
                })?;
                for sl in &r.lazy_file_slices {
                    let prot = match sl.access {
                        ReservationAccess::ReadOnly => PROT_READ,
                        ReservationAccess::ReadWrite => PROT_READ | PROT_WRITE,
                        ReservationAccess::ReadExecute => PROT_READ | PROT_EXEC,
                        ReservationAccess::NoAccess => PROT_NONE,
                    };
                    self.record_map(LvmMap {
                        addr: r.base + sl.start,
                        len: sl.end - sl.start,
                        id: region_id(),
                        kind: 5,
                        object: r.id,
                        offset: sl.file_off,
                        file_len: sl.backing.file_len,
                        prot,
                        flags: MAP_PRIVATE,
                    })?;
                }
            }
        }
        Ok(())
    }

    fn record_map(&self, mut map: LvmMap) -> Result<(), i64> {
        map.flags |= MAP_FIXED;
        VmEdit::begin(self.id, lvm_mmap(self.id, map))?.accept()
    }

    fn set_brk(&mut self, env: &HostEnv, addr: u64) -> u64 {
        let old = lvm_break_value(self.id).max(0) as u64;
        let result = lvm_brk(self.id, addr);
        let Ok(edit) = VmEdit::begin(self.id, result) else {
            return old;
        };
        let Some(idx) = self.brk_region_idx else {
            return old;
        };
        let mut effect = LvmEffect::default();
        let mut i = 0;
        while lvm_effect(self.id, i, &mut effect) == 0 {
            let start = effect.addr - self.regions[idx].base;
            if self.regions[idx].ensure_committed(env, start, effect.len, true).is_err() {
                self.drain_va_caches(env);
                if self.regions[idx].ensure_committed(env, start, effect.len, true).is_err() {
                    return old;
                }
            }
            i += 1;
        }
        if edit.accept().is_ok() { result as u64 } else { old }
    }
    fn exact_stack_bounds(&self, sp: u64, fallback_size: u64) -> (u64, u64) {
        let mut out = [0; 2];
        if lvm_stack_bounds(self.id, sp, fallback_size, &mut out) < 0 {
            return (sp.saturating_sub(fallback_size), sp.saturating_add(PAGE_BYTES));
        }
        (out[0], out[1])
    }

    fn find_containing_idx(&self, start: u64, len: u64) -> Option<usize> {
        let end = start.checked_add(len)?;
        self.regions.iter().position(|r| start >= r.base && end <= r.end())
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
        self.map_new_region_opts(env, hint_addr, len, prot, fixed, allow_huge, is_anon, zero_fill, false)
    }

    fn pop_va_cache(&mut self, aligned_len: u64, allow_huge: bool) -> Option<VmRegion> {
        if allow_huge && aligned_len >= HUGEPAGE_BYTES && aligned_len <= VA_CACHE_ANON_HUGE_MAX {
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
                    env.host.reserve_owned_at(hint_addr, aligned_len).map_err(|_| ENOMEM)?
                }
            }
        } else {
            let align = if allow_huge && aligned_len >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { PAGE_BYTES };
            match env.host.reserve_owned(aligned_len, align) {
                Ok(r) => r,
                Err(_) => {
                    let _ = self.drain_va_caches(env);
                    let _ = reclaim_memory_on_pressure(env);
                    env.host.reserve_owned(aligned_len, align).map_err(|_| ENOMEM)?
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
                    let freed = self.drain_va_caches(env).saturating_add(reclaim_memory_on_pressure(env));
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
            if let Some((_, s_end, _)) =
                self.shared_ro_regions.iter().find(|(s_start, s_end, _)| covered >= *s_start && covered < *s_end)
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
                if region.is_anon && access == ReservationAccess::ReadWrite && (prot & PROT_EXEC) == 0 && is_supported() {
                    // Upgrade already-committed slices to RW and mark uncommitted gaps as lazy
                    // demand-zero ranges (so PROT_NONE -> mprotect(RW) arenas & small extents
                    // never eagerly allocate/zero or issue unnecessary TLB shootdowns).
                    let committed_copy = region.committed.clone();
                    for (cs, ce) in committed_copy {
                        let os = cs.max(off);
                        let oe = ce.min(off + bytes);
                        if os < oe && !is_interval_covered(&region.rw_ranges, os, oe) {
                            env.host
                                .protect_reserved_dynamic(
                                    &mut region.res,
                                    os,
                                    oe - os,
                                    ReservationAccess::ReadWrite,
                                    &used_cpus,
                                )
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
                                let sub_already_rw =
                                    access == ReservationAccess::ReadWrite && is_interval_covered(&region.rw_ranges, os, oe);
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
                        let already_rw =
                            access == ReservationAccess::ReadWrite && is_interval_covered(&region.rw_ranges, off, off + bytes);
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
            if !region.is_anon || region.end() <= addr || region.base >= end || region.committed.is_empty() {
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

    fn madvise_dontneed_decommit(&mut self, env: &HostEnv, decommits: &[(u64, u64, u64)]) {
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
                } else if fully_rw_anon && region.len < HUGEPAGE_BYTES && va_cache_has_headroom(env, region.len) {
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
        let n = lvm_reservations(self.id);
        if n >= 0 {
            lvm_note_cpus(self.id, self.used_cpus.load(Ordering::Acquire));
            let mut ids = vec![0; n as usize];
            let rc = lvm_destroy(self.id, 0, &mut ids);
            debug_assert_eq!(rc, n);
        }
        self.brk_region_idx = None;
        self.shared_ro_regions.clear();
        let stack_cpus = self.used_cpus.load(Ordering::Acquire);
        let mut to_retire: Vec<OwnedReservation> = Vec::with_capacity(self.regions.len());
        for mut region in self.regions.drain(..) {
            let recyclable_stack = region.is_exec_stack
                && region.len == LINUX_USER_STACK_BYTES
                && region.committed.len() == 1
                && region.committed[0] == (LINUX_USER_STACK_BYTES - INITIAL_STACK_COMMIT, LINUX_USER_STACK_BYTES)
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
                let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);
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
                        if h >= ls && (region.base + h) % HUGEPAGE_BYTES == 0 && (h + HUGEPAGE_BYTES) <= le { h } else { os }
                    };
                    let commit_hi = {
                        let h = align_up(oe, HUGEPAGE_BYTES).unwrap_or(oe);
                        if h <= le && (region.base + commit_lo) % HUGEPAGE_BYTES == 0 { h } else { oe }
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
    if end <= LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire) || addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire) {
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
    if end <= LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire) || addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire) {
        return Ok(());
    }
    let Ok(env) = host_env() else {
        return Err(ENOMEM);
    };
    let vm_arc = proc_ref.current_vm();
    let mut vm = vm_arc.write();
    vm.ensure_lazy_committed(env, addr, len)
}

// Resolve lazy pages before taking the read guard. Keep that guard across
// each consuming operation and copyout, never across a blocking wait.
fn pin_outputs<'a>(
    proc: &LinuxProcess,
    vm: &'a spin::RwLock<VmSpace>,
    ranges: &[(u64, usize)],
) -> Result<spin::RwLockReadGuard<'a, VmSpace>, i64> {
    for &(addr, len) in ranges {
        if len != 0 {
            if !user_addr_ok(addr, len) {
                return Err(EFAULT);
            }
            ensure_lazy_committed(proc, addr, len as u64)?;
        }
    }
    let guard = vm.read();
    for &(addr, len) in ranges {
        let mut cur = addr;
        let end = addr + len as u64;
        while cur < end {
            let region = guard.regions.iter().find(|r| r.base <= cur && cur < r.end()).ok_or(EFAULT)?;
            let next = end.min(region.end());
            if !is_interval_covered(&region.rw_ranges, cur - region.base, next - region.base) {
                return Err(EFAULT);
            }
            cur = next;
        }
    }
    Ok(guard)
}

fn find_pid_for_pf(fs_base: u64, old_rsp: u64) -> Option<i32> {
    let hwm = THREAD_SLOT_HWM.load(Ordering::Acquire).min(MAX_THREADS);
    let slots = &THREAD_SLOTS[..hwm];
    let kstack_span = LINUX_KERNEL_THREAD_STACK_BYTES as u64;
    for slot in slots {
        if slot.active.load(Ordering::Acquire) {
            let ersp = slot.enter_rsp.load(Ordering::Acquire);
            if ersp > kstack_span && old_rsp >= ersp.saturating_sub(kstack_span) && old_rsp <= ersp.saturating_add(8192) {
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
    Huge { chunk_off: u64, page_off: u64, gap_lo: u64, gap_hi: u64 },
    Base { page_off: u64, gap_lo: u64, gap_hi: u64, small_chunk: bool },
    SharedFile { va_off: u64, len: u64, backing: Arc<SharedFileBacking>, file_off: u64, access: ReservationAccess },
    PrivateFile { va_off: u64, len: u64, backing: Arc<SharedFileBacking>, file_off: u64, access: ReservationAccess },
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

fn allocate_lazy_backing(env: &HostEnv, plan: LazyFaultPlan) -> Option<(u64, crate::frame_owner::Pages<'static>, bool)> {
    let (page_off, gs, ge, max_chunk_bytes) = match plan {
        LazyFaultPlan::Huge { chunk_off, page_off, gap_lo, gap_hi } => {
            if let Ok(backing) = env.frames.allocate(HUGEPAGE_PAGES, HUGEPAGE_PAGES) {
                return Some((chunk_off, backing, true));
            }
            (page_off, gap_lo, gap_hi, 64 * PAGE_BYTES)
        }
        LazyFaultPlan::Base { page_off, gap_lo, gap_hi, small_chunk } => {
            (page_off, gap_lo, gap_hi, if small_chunk { 64 * PAGE_BYTES } else { 256 * PAGE_BYTES })
        }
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
        let Some(region) = vm.regions.iter().find(|r| fault_addr >= r.base && fault_addr < r.end()) else {
            return 0;
        };
        (region.id, region.plan_lazy_fault(vm.id, fault_addr))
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
            let Some(region) =
                vm.regions.iter_mut().find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end())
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
            let Some(region) =
                vm.regions.iter_mut().find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end())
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
                let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);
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
    let Some(region) = vm.regions.iter_mut().find(|r| r.id == region_id && fault_addr >= r.base && fault_addr < r.end()) else {
        if huge {
            crate::frame_owner::Frames::recycle_zeroed_2m(backing);
        }
        return 0;
    };
    if region.install_lazy_backing(env, fault_addr - region.base, chunk_off, backing, huge) { 1 } else { 0 }
}

/// Resolve guest translation faults only when the interrupted context allowed IRQs.
extern "C" fn linux_pf_handler(
    fault_addr: u64,
    error_code: u64,
    _pc: u64,
    old_rsp: u64,
    flags_or_tls: u64,
    tls_or_flags: u64,
) -> u64 {
    let (fs_base, allowed) = if CURRENT_ELF_MACHINE == 183 {
        // The abort entry has already selected translation faults. WnR can be either value.
        (flags_or_tls, tls_or_flags & (1 << 7) == 0)
    } else {
        (tls_or_flags, flags_or_tls & 0x200 != 0 && error_code & 1 == 0)
    };
    if !allowed || fault_addr < PAGE_BYTES || fault_addr >= 0x0000_8000_0000_0000 {
        return 0;
    }
    if LINUX_LAZY_REGIONS_COUNT.load(Ordering::Acquire) == 0 {
        return 0;
    }
    if fault_addr < LINUX_LAZY_RANGE_MIN.load(Ordering::Acquire) || fault_addr >= LINUX_LAZY_RANGE_MAX.load(Ordering::Acquire) {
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
        WaitToken::new().ok().map(|token| Arc::new(Self { token, signaled: AtomicBool::new(false) }))
    }
}

// A single epoch covers poll, epoll and counter waits. Snapshot before
// checking the predicate, then enqueue only if no transition intervened.
// The queue is drained before scheduler calls and timed-out waits unlink.
static IO_SEQ: AtomicU64 = AtomicU64::new(0);
static IO_WAITERS: spin::Mutex<Vec<Arc<WaitSignal>>> = spin::Mutex::new(Vec::new());

fn take_io_waiters() -> Vec<Arc<WaitSignal>> {
    let mut waiters = IO_WAITERS.lock();
    IO_SEQ.fetch_add(1, Ordering::SeqCst);
    core::mem::take(&mut *waiters)
}

pub(crate) fn notify_io() {
    wake_wait_signals(take_io_waiters());
}

fn wait_io(proc: &LinuxProcess, slot: Option<usize>, seq: u64, deadline: Option<u64>) -> Result<(), i64> {
    if proc.exiting.load(Ordering::Acquire) {
        return Err(EINTR);
    }
    let home = crate::browser_smp::homes().current().map_err(|_| EAGAIN)?;
    let sig = WaitSignal::new().ok_or(ENOMEM)?;
    let _guard = register_slot_wait_signal(slot, &sig);
    let tid = slot_tid(slot);
    let ticket = checked(lpt_park(tid, 3, seq))? as u64;
    let registered = {
        let mut waiters = IO_WAITERS.lock();
        if IO_SEQ.load(Ordering::SeqCst) == seq {
            waiters.push(sig.clone());
            true
        } else {
            false
        }
    };
    if registered {
        let _ = home
            .wait(&sig.token, deadline, &mut || IO_SEQ.load(Ordering::SeqCst) == seq && !sig.signaled.load(Ordering::SeqCst));
        IO_WAITERS.lock().retain(|other| !Arc::ptr_eq(other, &sig));
    }
    checked(lpt_finish_wait(tid, ticket, false, false, false))?;
    Ok(())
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

static NATIVE_TCP: spin::Mutex<BTreeMap<u64, (NetEndpoint, Option<NetConnection>)>> = spin::Mutex::new(BTreeMap::new());
static NATIVE_DNS: spin::Mutex<BTreeMap<(u64, u64), NetDnsQuery>> = spin::Mutex::new(BTreeMap::new());
static NET_DIRTY: AtomicBool = AtomicBool::new(false);
static NET_WAKES: spin::Mutex<Vec<Arc<WaitSignal>>> = spin::Mutex::new(Vec::new());

pub(crate) fn flush_network_wakes() {
    let wakes = core::mem::take(&mut *NET_WAKES.lock());
    wake_wait_signals(wakes);
}

// A poller may be suspended on this CPU. It refreshes descriptors on wake.
fn queue_network_wakes() -> bool {
    let Some(mut waiters) = IO_WAITERS.try_lock() else {
        NET_DIRTY.store(true, Ordering::Release);
        return false;
    };
    IO_SEQ.fetch_add(1, Ordering::SeqCst);
    NET_WAKES.lock().append(&mut waiters);
    true
}

fn wake_linux_net_worker() {
    NET_DIRTY.store(true, Ordering::Release);
    if let Some(ch) = crate::browser_http::global() {
        ch.irq_wake();
    }
}

pub(crate) fn has_pending_network_work() -> bool {
    NET_DIRTY.load(Ordering::Acquire) || !NATIVE_TCP.lock().is_empty() || !NATIVE_DNS.lock().is_empty()
}

fn refresh_sockets() {
    let mut sound = Vec::new();
    let state = DESCRIPTORS.lock();
    for b in state.files.values() {
        let (pid, number) = b.alias;
        if let DescKind::Socket(id) = b.open.kind {
            lfd_ready(pid, number, lns_poll(id).max(0) as u32);
        } else if let DescKind::Audio(id, _) = b.open.kind {
            sound.push((b.open.clone(), pid, number, id));
        } else if let DescKind::Event(e) = &b.open.kind {
            lfd_ready(pid, number, e.lock().ready());
        } else if let Some(r) = &b.lease {
            let mut entry = [0; 8];
            entry[4..6].copy_from_slice(&0x201fu16.to_ne_bytes());
            if lfd_poll(r.0 as i32, host_env().map_or(0, now_monotonic_ns), &mut entry) >= 0 {
                lfd_ready(pid, number, u16::from_ne_bytes([entry[6], entry[7]]) as u32);
            }
        }
    }
    drop(state);
    for (open, pid, number, id) in sound {
        let bits = if AUDIO_FAILED.load(Ordering::Acquire) { 8 } else { laud_poll(id, host_env().map_or(0, now_monotonic_ns)) };
        if DESCRIPTORS.lock().get(pid, number).is_ok_and(|s| Arc::ptr_eq(&s.open, &open)) {
            lfd_ready(pid, number, bits);
        }
    }
}

pub(crate) fn drive_network(net: &mut AluminosNetwork, now_ms: u64) -> Option<u64> {
    let dirty = NET_DIRTY.swap(false, Ordering::AcqRel);
    if !dirty && !has_pending_network_work() {
        return None;
    }
    if let Some(cfg) = net.ipv4_configuration() {
        lns_ipv4(u32::from_be_bytes(cfg.address));
    }
    let mut progress = false;
    let mut pending = false;
    {
        let mut queries = NATIVE_DNS.lock();
        queries.retain(|&(id, q), token| {
            if lns_dns_name(id, q, &mut []) < 0 {
                let _ = net.cancel_resolve(*token);
                return false;
            }
            let addresses = match net.resolve_destination(*token, now_ms) {
                Ok(None) => return true,
                Ok(Some(answer)) => answer.addresses.iter().flatten().copied().collect::<Vec<_>>(),
                Err(_) => Vec::new(),
            };
            lns_dns_answer(id, q, &addresses);
            progress = true;
            false
        });
        let mut after = 0;
        loop {
            let socket = lns_next(after);
            if socket <= 0 {
                break;
            }
            after = socket as u64;
            let mut query = 0;
            loop {
                let key = lns_dns_next(after, query);
                if key <= 0 {
                    break;
                }
                query = key as u64;
                if queries.contains_key(&(after, query)) {
                    continue;
                }
                let mut name = [0; 256];
                let len = lns_dns_name(after, query, &mut name);
                let Some(host) = name.get(..len as usize).and_then(|b| core::str::from_utf8(b).ok()) else {
                    lns_dns_answer(after, query, &[]);
                    continue;
                };
                let server = net.dns_server().unwrap_or_else(crate::browser_http::active_dns_server);
                match net.start_resolve_ipv4(server, host, now_ms) {
                    Ok(token) => {
                        queries.insert((after, query), token);
                    }
                    Err(NetError::WouldBlock) => {
                        pending = true;
                        NET_DIRTY.store(true, Ordering::Release);
                    }
                    Err(_) => {
                        lns_dns_answer(after, query, &[]);
                        progress = true;
                    }
                }
            }
        }
        pending |= !queries.is_empty();
    }
    let mut output = vec![0; 16384];
    NATIVE_TCP.lock().retain(|&id, (ep, conn)| {
        if lns_flags(id) < 0 {
            if let Some(c) = conn.take() {
                let _ = net.release(c);
            }
            return false;
        }
        let c = match *conn {
            Some(c) => c,
            None => match net.connect(*ep, now_ms) {
                Ok(c) => {
                    *conn = Some(c);
                    c
                }
                Err(NetError::WouldBlock) => {
                    pending = true;
                    return true;
                }
                Err(_) => {
                    lns_tcp_event(id, 5, false);
                    progress = true;
                    return false;
                }
            },
        };
        let before = lns_poll(id);
        match net.state(c) {
            Ok(NetTcpState::Connecting) => {
                lns_tcp_event(id, 1, false);
            }
            Ok(state @ (NetTcpState::Connected | NetTcpState::Closing)) => {
                if matches!(state, NetTcpState::Connected) {
                    loop {
                        let n = lns_tcp_output(id, 0, &mut output);
                        if n <= 0 {
                            break;
                        }
                        match net.write_some(c, &output[..n as usize]) {
                            Ok(0) | Err(NetError::WouldBlock) => break,
                            Ok(written) => {
                                lns_tcp_output(id, written, &mut []);
                                progress = true;
                            }
                            Err(_) => {
                                lns_tcp_event(id, 6, false);
                                progress = true;
                                break;
                            }
                        }
                    }
                    if lns_tcp_finish(id) == 1 {
                        let _ = net.close(c);
                    }
                    lns_tcp_event(id, 2, net.write_ready(c, 1).unwrap_or(false));
                }
                let room = lns_tcp_room(id);
                if room > 0 {
                    match net.receive_with(c, room as usize, |bytes| lns_tcp_input(id, bytes).max(0) as usize) {
                        Ok(NetReceiveStatus::Bytes(n)) => progress |= n > 0,
                        Ok(NetReceiveStatus::End) | Err(_) => {
                            lns_tcp_event(id, 7, false);
                        }
                        _ => {}
                    }
                }
            }
            _ => {
                lns_tcp_event(id, 4, false);
                let _ = net.release(c);
                progress = true;
                return false;
            }
        }
        progress |= before != lns_poll(id);
        pending = true;
        true
    });
    if dirty || progress {
        pending |= !queue_network_wakes();
    }
    if progress {
        Some(now_ms)
    } else if pending {
        Some(now_ms.saturating_add(5))
    } else {
        None
    }
}

pub(super) fn wake_socket_waiters() {
    drain_rights();
    refresh_sockets();
    notify_io();
}

type ThreadPtr = *mut core::ffi::c_void;
unsafe extern "C" {
    fn aluminos_libc_thread_create(
        stack: usize,
        entry: unsafe extern "C" fn(ThreadPtr) -> ThreadPtr,
        arg: ThreadPtr,
        out: *mut ThreadPtr,
    ) -> i32;
    fn pthread_join(thread: ThreadPtr, out: *mut ThreadPtr) -> i32;
}
static AUDIO_THREAD: AtomicUsize = AtomicUsize::new(0);
static AUDIO_WAIT: spin::Once<WaitToken> = spin::Once::new();
static AUDIO_STOP: AtomicBool = AtomicBool::new(false);
static AUDIO_FAILED: AtomicBool = AtomicBool::new(false);

fn start_audio() {
    use aluminos_libc_thread_runtime::NativeServices as _;
    if AUDIO_THREAD.load(Ordering::Acquire) != 0 {
        return;
    }
    let Some(cpu) = crate::audio_session::worker_home() else { return };
    let Ok(wait) = WaitToken::new() else { return };
    AUDIO_WAIT.call_once(|| wait);
    let threads = crate::application_runtime::THREADS.get();
    let Ok(old) = threads.exchange_creation_home(Some(cpu)) else { return };
    let mut handle = ptr::null_mut();
    // SAFETY: the foreground owner creates a registered child and retains its sole join handle.
    let rc = unsafe { aluminos_libc_thread_create(1 << 20, play_audio, ptr::null_mut(), &mut handle) };
    let _ = threads.exchange_creation_home(old);
    if rc == 0 {
        AUDIO_THREAD.store(handle as usize, Ordering::Release)
    }
}
fn wake_audio() {
    if let (Some(wait), Ok(home)) = (AUDIO_WAIT.get(), crate::browser_smp::homes().current()) {
        let _ = home.wake(wait, true);
    }
}
fn stop_audio() {
    let handle = AUDIO_THREAD.swap(0, Ordering::AcqRel);
    if handle != 0 {
        AUDIO_STOP.store(true, Ordering::Release);
        wake_audio();
        // SAFETY: the swap consumes the join handle exactly once after guest shutdown.
        unsafe {
            pthread_join(handle as ThreadPtr, ptr::null_mut());
        }
    }
}
extern "C" fn play_audio(_: ThreadPtr) -> ThreadPtr {
    let home = crate::browser_smp::homes().current().expect("audio CPU");
    let wait = AUDIO_WAIT.get().unwrap();
    let env = host_env().unwrap();
    let mut output = None;
    while !AUDIO_STOP.load(Ordering::Acquire) {
        if output.is_none() {
            if !laud_pending() || AUDIO_FAILED.load(Ordering::Acquire) {
                let _ = home.wait(wait, None, &mut || {
                    !AUDIO_STOP.load(Ordering::Acquire) && (!laud_pending() || AUDIO_FAILED.load(Ordering::Acquire))
                });
                continue;
            }
            output = crate::audio_session::linux::LinuxOutput::open(home.current_id().get());
        }
        match output.as_mut().ok_or(()).and_then(|o| o.service()) {
            Ok(true) => {
                let _ = home.wait(wait, Some(now_monotonic_ns(env).saturating_add(2_000_000)), &mut || {
                    !AUDIO_STOP.load(Ordering::Acquire)
                });
            }
            Ok(false) => output = None,
            Err(()) => {
                output = None;
                AUDIO_FAILED.store(true, Ordering::Release);
                audio_progress();
            }
        }
    }
    ptr::null_mut()
}
pub(crate) fn audio_progress() {
    pulse_pump();
    notify_io();
}
const PULSE_PATH: &str = "/run/user/0/pulse/native";
const PULSE_ADDR: &[u8] = b"\x01\0/run/user/0/pulse/native\0";
static PULSE: spin::Mutex<Option<(u64, Vec<PulseClient>)>> = spin::Mutex::new(None);
struct PulseClient {
    socket: u64,
    id: u32,
    input: Vec<u8>,
    output: Vec<u8>,
}
impl Drop for PulseClient {
    fn drop(&mut self) {
        laud_close(self.id);
        lns_close(self.socket);
    }
}
impl PulseClient {
    fn accept(socket: u64) -> Result<Self, i64> {
        let mut cred = [0; 12];
        if lns_getsockopt(socket, 1, 17, &mut cred) != 12 {
            return Err(EACCES);
        }
        let uid = u32::from_le_bytes(cred[4..8].try_into().unwrap());
        // Only the desktop owner maps to the private runtime directory's local UID zero.
        let local_uid = uid.checked_sub(LINUX_UID).ok_or(EACCES)?;
        let id = checked(laud_open(PULSE_PATH.as_bytes(), local_uid) as i64)? as u32;
        Ok(Self { socket, id, input: Vec::new(), output: Vec::new() })
    }
    fn service(&mut self) -> Result<(), i64> {
        let mut packet = [0; 128];
        let mut chunk = [0; 4096];
        loop {
            if !self.output.is_empty() {
                let n = lns_send(self.socket, &self.output);
                if n == EAGAIN {
                    return Ok(());
                }
                if n <= 0 {
                    return Err(EIO);
                }
                self.output.drain(..n as usize);
                continue;
            }
            let event = checked(laud_pulse_event(self.id, &mut packet) as i64)?;
            if event > 0 {
                self.output.extend_from_slice(&packet[..event as usize]);
                continue;
            }
            let size = checked(laud_pulse_size(&self.input) as i64)? as usize;
            if size == 0 || self.input.len() < size {
                let need = if size == 0 { 20 } else { size } - self.input.len();
                let n = lns_recv(self.socket, 0, &mut chunk[..need.min(4096)]);
                if n == EAGAIN {
                    return Ok(());
                }
                if n <= 0 {
                    return Err(EIO);
                }
                self.input.extend_from_slice(&chunk[..n as usize]);
                continue;
            }
            let n = laud_pulse_packet(self.id, &self.input, &mut packet, wall_ns() / 1000) as i64;
            if n == EAGAIN {
                return Ok(());
            }
            self.output.extend_from_slice(&packet[..checked(n)? as usize]);
            self.input.clear();
            if laud_pending() {
                if AUDIO_THREAD.load(Ordering::Acquire) == 0 {
                    return Err(EIO);
                }
                wake_audio()
            }
        }
    }
}
fn pulse_start() -> Result<(), i64> {
    AUDIO_FAILED.store(false, Ordering::Release);
    let who = Cred { pid: 1, uid: LINUX_UID, gid: LINUX_GID };
    let listener = checked(lns_socket(AF_UNIX, SOCK_STREAM | O_NONBLOCK, 0, who))? as u64;
    if let Err(e) = checked(lns_bind(listener, PULSE_ADDR)).and_then(|_| checked(lns_listen(listener, 16, who))) {
        lns_close(listener);
        return Err(e);
    }
    *PULSE.lock() = Some((listener, Vec::new()));
    Ok(())
}
fn pulse_pump() {
    let mut guard = PULSE.lock();
    let Some((listener, clients)) = guard.as_mut() else { return };
    loop {
        let socket = lns_accept4(*listener, O_NONBLOCK);
        if socket < 0 {
            break;
        }
        match PulseClient::accept(socket as u64) {
            Ok(client) => clients.push(client),
            Err(_) => {
                lns_close(socket as u64);
            }
        }
    }
    clients.retain_mut(|client| !AUDIO_FAILED.load(Ordering::Acquire) && client.service().is_ok());
}
fn pump_display() {
    pulse_pump();
    wayland::pump(host_env().map_or(0, |env| (now_monotonic_ns(env) / 1_000_000) as u32));
    drain_rights();
    refresh_sockets();
}

fn socket_fd(proc: &LinuxProcess, id: i64, flags: u32) -> Result<i64, i64> {
    let id = checked(id)? as u64;
    let open = Arc::new(OpenDesc { kind: DescKind::Socket(id), status_flags: AtomicU32::new(O_RDWR | (flags & O_NONBLOCK)) });
    checked(proc.descs.alloc(open, flags & O_CLOEXEC != 0) as i64)
}

fn needs_network_worker(id: u64) -> bool {
    lns_tcp_status(id) != -95 || lns_dns_next(id, 0) > 0
}

fn socket_call(proc: &LinuxProcess, slot: Option<usize>, id: u64, flags: u32, mut f: impl FnMut() -> i64) -> i64 {
    io_retry(proc, slot, |_| {
        let mut rc = f();
        if rc == EAGAIN && wayland::active() {
            pump_display();
            rc = f();
        }
        if rc == EAGAIN && lns_should_wait(id, flags) == 1 {
            return -512;
        }
        if rc >= 0 {
            pump_display();
            if needs_network_worker(id) {
                wake_linux_net_worker();
            }
        }
        rc
    })
}

fn send_message(pid: i32, id: u64, data: &[u8], name: &[u8], control: &[u8]) -> Result<i64, i64> {
    if control.is_empty() {
        return Ok(lns_sendto(id, data, name));
    }
    let mut fds = [0; 253];
    let n = checked(lns_rights(control, &mut fds))? as usize;
    let mut rights = Vec::new();
    let state = DESCRIPTORS.lock();
    for &number in fds.get(..n).ok_or(EINVAL)? {
        let file = state.get(pid, number as i32)?;
        let right = Right(retain_right(file.owner, file.number)?);
        rights.push((right, file.open));
    }
    let ids: Vec<_> = rights.iter().map(|(r, _)| r.0).collect();
    let mut queued = QUEUED.lock();
    let rc = lns_sendmsg(id, data, name, control, &ids);
    if rc >= 0 {
        for (r, open) in rights {
            if !matches!(open.kind, DescKind::Managed) {
                queued.insert(r.0, open);
            }
            core::mem::forget(r);
        }
    }
    Ok(rc)
}

fn receive_message(pid: i32, id: u64, flags: u32, data: &mut [u8], name: &mut [u8], control: &mut [u8]) -> Received {
    if control.is_empty() {
        return lns_recvfrom(id, flags, data, name);
    }
    let mut state = DESCRIPTORS.lock();
    let mut fds = Vec::new();
    let max = (control.len().saturating_sub(16) / 4).min(253).min(lns_rights_count().max(0) as usize);
    for _ in 0..max {
        let number = lfd_bind(pid, O_RDWR | if flags & 0x40000000 != 0 { O_CLOEXEC } else { 0 }, LfdStat::default(), true, 0);
        if number < 0 {
            break;
        }
        fds.push(number as u64);
    }
    let mut ids = [0; 253];
    let mut result = lns_recvmsg(id, flags, data, name, control, &fds, &mut ids);
    for (i, &number) in fds.iter().enumerate() {
        let number = number as i32;
        if i >= result.files {
            lfd_close(pid, number);
            continue;
        }
        let key = ids[i];
        let (owner, open) = if flags & MSG_PEEK != 0 {
            let Ok(copy) = retain_right(key as i32, 0) else {
                lfd_close(pid, number);
                result.flags |= 8;
                continue;
            };
            (copy, QUEUED.lock().get(&key).cloned())
        } else {
            (key, QUEUED.lock().remove(&key))
        };
        if open.is_none() && lfd_receive_gpu(pid, number, owner as i32) == 0 {
            release_right(owner);
            continue;
        }
        let info = fd_info(owner as i32, 0).unwrap_or_default();
        let open = open
            .unwrap_or_else(|| Arc::new(OpenDesc { kind: DescKind::Managed, status_flags: AtomicU32::new(info[2] as u32) }));
        if let Ok(local) = fd_info(pid, number) {
            state.files.insert(local[0], FileBinding { open, alias: (pid, number), lease: Some(Arc::new(Right(owner))) });
        } else {
            release_right(owner);
        }
    }
    result
}

fn input_bytes<'a>(addr: u64, len: u64) -> Result<&'a [u8], i64> {
    if len == 0 {
        return Ok(&[]);
    }
    let bytes = read_user_slice(addr, len as usize)?;
    prefault_lazy_slice(bytes);
    Ok(bytes)
}

fn socket_io(proc: &LinuxProcess, slot: Option<usize>, id: u64, nr: u64, args: [u64; 6]) -> Result<i64, i64> {
    let [_, ptr, len, flags, address, alen] = args;
    let msg = matches!(nr, SYS_SENDMSG | SYS_RECVMSG);
    let send = matches!(nr, SYS_SENDMSG | SYS_SENDTO);
    let mut hdr = if msg {
        read_user_pod::<LinuxMsgHdr>(ptr)?
    } else {
        let n = if address == 0 {
            0
        } else if send {
            alen as u32
        } else {
            read_user_pod::<u32>(alen)?
        };
        LinuxMsgHdr { msg_name: address, msg_namelen: n, ..Default::default() }
    };
    let flags = if msg { len as u32 } else { flags as u32 };
    if hdr.msg_iovlen > 1024 || hdr.msg_controllen > 65536 {
        return Err(EINVAL);
    }
    let mut iovs = Vec::new();
    if msg {
        for i in 0..hdr.msg_iovlen {
            iovs.push(read_user_pod::<LinuxIovec>(hdr.msg_iov.checked_add(i * 16).ok_or(EFAULT)?)?);
        }
    } else {
        iovs.push(LinuxIovec { iov_base: ptr, iov_len: len });
    }
    let mut buf = Vec::new();
    for iov in &iovs {
        let n = (iov.iov_len as usize).min(4 * 1024 * 1024 - buf.len());
        if send {
            buf.extend_from_slice(input_bytes(iov.iov_base, n as u64)?);
        } else {
            if n > 0 && !user_addr_ok(iov.iov_base, n) {
                return Err(EFAULT);
            }
            buf.resize(buf.len() + n, 0);
        }
    }
    let n = if hdr.msg_name == 0 { 0 } else { hdr.msg_namelen.min(128) as usize };
    if send {
        let name = input_bytes(hdr.msg_name, n as u64)?;
        let control = input_bytes(hdr.msg_control, hdr.msg_controllen)?;
        if !control.is_empty() || wayland_connected(id) {
            flush_socket_files(proc, control)?;
        }
        return Ok(socket_call(proc, slot, id, flags, || {
            send_message(proc.pid, id, &buf, name, control).unwrap_or_else(|e| e)
        }));
    }
    let mut name = vec![0; n];
    let mut control = vec![0; hdr.msg_controllen as usize];
    if (!control.is_empty() && !user_addr_ok(hdr.msg_control, control.len())) || (n > 0 && !user_addr_ok(hdr.msg_name, n)) {
        return Err(EFAULT);
    }
    let mut result = Received::default();
    let rc = checked(socket_call(proc, slot, id, flags, || {
        result = receive_message(proc.pid, id, flags, &mut buf, &mut name, &mut control);
        result.result
    }))?;
    let mut rest = &buf[..buf.len().min(rc as usize)];
    for iov in &iovs {
        let count = rest.len().min(iov.iov_len as usize);
        if count > 0 {
            write_user_bytes(iov.iov_base, &rest[..count])?;
            rest = &rest[count..];
        }
    }
    if n != 0 {
        write_user_bytes(hdr.msg_name, &name[..n.min(result.name_len)])?;
    }
    if msg {
        if result.control_len != 0 {
            write_user_bytes(hdr.msg_control, &control[..result.control_len])?;
        }
        hdr.msg_controllen = result.control_len as u64;
        hdr.msg_namelen = result.name_len as u32;
        hdr.msg_flags = result.flags as i32;
        write_user_pod(ptr, hdr)?;
    } else if address != 0 {
        write_user_pod(alen, result.name_len as u32)?;
    }
    Ok(rc)
}

fn wayland_connected(id: u64) -> bool {
    let mut addr = [0; 128];
    lns_getpeername(id, &mut addr) > 0 && addr.starts_with(wayland::ADDRESS)
}

fn flush_socket_files(proc: &LinuxProcess, control: &[u8]) -> Result<(), i64> {
    let mut files = Vec::new();
    if !control.is_empty() {
        let mut fds = [0; 253];
        let n = checked(lns_rights(control, &mut fds))? as usize;
        for &number in fds.get(..n).ok_or(EINVAL)? {
            files.push(proc.get_desc(number as i32)?.open);
        }
    }
    let vm = proc.current_vm();
    let guard = vm.read();
    let mut ranges = guard.collect_shared_flushes(0, u64::MAX);
    let queued = QUEUED.lock();
    ranges.retain(|r| match &r.3 {
        SharedBacking::MemFd { .. } => true,
        SharedBacking::Regular { file, .. } => files.iter().chain(queued.values()).any(|f| Arc::ptr_eq(f, file)),
        SharedBacking::Tmpfs { file, .. } => {
            files.iter().chain(queued.values()).any(|f| matches!(&f.kind, DescKind::Tmpfs(tmp) if tmp.node.ino() == file.ino))
        }
    });
    drop(queued);
    flush_shared_ranges(&ranges)
}

fn socket_syscall(proc: &LinuxProcess, slot: Option<usize>, nr: u64, args: [u64; 6]) -> Result<i64, i64> {
    let [number, a, b, c, d, _] = args;
    let who = proc.peer();
    if nr == SYS_SOCKET {
        return socket_fd(proc, lns_socket(number as u32, a as u32, b as u32, who), a as u32);
    }
    let file = proc.get_desc(number as i32)?;
    let DescKind::Socket(id) = file.open.kind else {
        return Err(ENOTSOCK);
    };
    let name = |peer: bool, ptr: u64, len: u64, socket: u64| -> Result<i64, i64> {
        let mut bytes = [0; 128];
        let cap = read_user_pod::<u32>(len)? as usize;
        let size = checked(if peer { lns_getpeername(socket, &mut bytes) } else { lns_getsockname(socket, &mut bytes) })?;
        if cap > 0 {
            write_user_bytes(ptr, &bytes[..cap.min(size as usize)])?;
        }
        write_user_pod(len, size as u32)?;
        Ok(0)
    };
    let rc = match nr {
        SYS_BIND => {
            let addr = input_bytes(a, b.min(128))?.to_vec();
            if addr.starts_with(&[1, 0]) && addr.get(2).is_some_and(|&c| c != 0) {
                let name = addr[2..].split(|&v| v == 0).next().unwrap();
                let path = proc.resolve_path(AT_FDCWD, core::str::from_utf8(name).map_err(|_| EINVAL)?)?;
                fs_check(proc, slot_tid(slot), parent_dir(&path), 512)?;
            }
            lns_bind(id, &addr)
        }
        SYS_LISTEN => lns_listen(id, a as i32, who),
        SYS_ACCEPT | SYS_ACCEPT4 => {
            let flags = if nr == SYS_ACCEPT4 { c as u32 } else { 0 };
            let child = checked(socket_call(proc, slot, id, 0, || lns_accept4(id, flags)))?;
            if a != 0 {
                if let Err(e) = name(true, a, b, child as u64) {
                    lns_close(child as u64);
                    return Err(e);
                }
            }
            return socket_fd(proc, child, flags);
        }
        SYS_CONNECT => {
            let addr = input_bytes(a, b.min(128))?;
            let result = lns_connect(id, addr, who);
            if result == EINPROGRESS {
                let mut target = Address { family: 0, service: 0, length: 0, flow: 0, scope: 0, bytes: [0; 109] };
                checked(lns_decode(addr, &mut target))?;
                let ep = NetEndpoint { address: target.bytes[..4].try_into().unwrap(), port: target.service };
                NATIVE_TCP.lock().insert(id, (ep, None));
                wake_linux_net_worker();
                let env = host_env()?;
                let start = now_monotonic_ns(env);
                loop {
                    let seq = IO_SEQ.load(Ordering::SeqCst);
                    let status = lns_connect_status(
                        id,
                        now_monotonic_ns(env).saturating_sub(start),
                        proc.exiting.load(Ordering::Acquire),
                    );
                    if status != EAGAIN {
                        return Ok(status);
                    }
                    wait_io(proc, slot, seq, Some(start.saturating_add(15_000_000_000)))?;
                }
            }
            result
        }
        SYS_GETSOCKNAME | SYS_GETPEERNAME => return name(nr == SYS_GETPEERNAME, a, b, id),
        SYS_SETSOCKOPT => lns_setsockopt(id, a as u32, b as u32, input_bytes(c, d.min(65536))?),
        SYS_GETSOCKOPT => {
            let mut bytes = [0; 256];
            let cap = read_user_pod::<u32>(d)? as usize;
            let n = checked(lns_getsockopt(id, a as u32, b as u32, &mut bytes))? as usize;
            let len = n.min(cap);
            if len != 0 {
                write_user_bytes(c, &bytes[..len])?;
            }
            write_user_pod(d, len as u32)?;
            0
        }
        SYS_SHUTDOWN => {
            let rc = lns_shutdown(id, a as u32);
            if rc == 0 && needs_network_worker(id) {
                wake_linux_net_worker();
            }
            rc
        }
        _ => return socket_io(proc, slot, id, nr, args),
    };
    pump_display();
    notify_io();
    Ok(rc)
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
        if s.len() <= INLINE_PATH_CAP { Self::from_str(&s) } else { Self::Heap(s) }
    }

    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Inline { buf, len } => core::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or(""),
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
    dir_snap: spin::Mutex<Option<RegularDirSnap>>,
}

struct OpenTmpfs {
    node: Arc<crate::linux_tmpfs::TmpfsNode>,
    path: InlinePath,
    dir_snap: spin::Mutex<Option<Vec<DirEntrySnap>>>,
}

enum DescKind {
    Regular(OpenRegular),
    Tmpfs(OpenTmpfs),
    Socket(u64),
    Audio(u32, u64),
    Snapshot(String, Vec<u8>),
    Event(spin::Mutex<Event>),
    Managed,
    VirtualDir(String),
    Path(String, LinuxStat),
    Rules(spin::Mutex<Vec<u64>>),
}
struct OpenDesc {
    kind: DescKind,
    status_flags: AtomicU32,
}

impl OpenDesc {
    fn file_len(&self) -> Result<u64, i64> {
        match &self.kind {
            DescKind::Regular(reg) if !reg.is_dir => Ok(get_backend()?.metadata(&reg.file.0).map_err(map_native_err)?.length),
            DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                crate::linux_tmpfs::TmpfsNode::File(f) => Ok(f.len()),
                _ => Err(EISDIR),
            },
            _ => Err(EISDIR),
        }
    }

    fn read_at(&self, off: u64, dst: &mut [u8]) -> Result<usize, i64> {
        match &self.kind {
            DescKind::Regular(reg) if !reg.is_dir => get_backend()?.read_at(&reg.file.0, off, dst).map_err(map_native_err),
            DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                crate::linux_tmpfs::TmpfsNode::File(f) => Ok(crate::linux_tmpfs::Tmpfs::read_at(f, off, dst)),
                crate::linux_tmpfs::TmpfsNode::Symlink(_) => Err(EINVAL),
                _ => Err(EISDIR),
            },
            _ => Err(EISDIR),
        }
    }

    #[inline]
    fn as_regular(&self) -> Option<&OpenRegular> {
        match &self.kind {
            DescKind::Regular(r) => Some(r),
            _ => None,
        }
    }
}

// A queued right owns slot zero in a private table. Unshare it before
// publication so closing or reusing the sending slot cannot change the file.
static NEXT_RIGHT: AtomicI32 = AtomicI32::new(i32::MAX - 1);

fn retain_right(pid: i32, number: i32) -> Result<u64, i64> {
    let owner =
        NEXT_RIGHT.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| (v > 1 << 30).then_some(v - 1)).map_err(|_| ENFILE)?;
    checked(lfd_fork(pid, owner, false))?;
    let result = (|| {
        checked(lfd_dup2(owner, number, 0))?;
        checked(lfd_fcntl(owner, 0, 2, 0))?;
        checked(lfd_close_range(owner, 1, u32::MAX, 0))?;
        // Drop inherited mappings while retaining the queued file.
        checked(lfd_exec(owner))?;
        Ok(owner as u64)
    })();
    if result.is_err() {
        lfd_exit(owner);
    }
    result
}

fn release_right(id: u64) {
    if id != 0 {
        QUEUED.lock().remove(&id);
        lfd_exit(id as i32);
        crate::linux_vulkan::reap_reclaimed();
    }
}

fn drain_rights() {
    let mut ids = [0; 32];
    loop {
        let n = lns_drain(&mut ids);
        if n <= 0 {
            break;
        }
        for &id in &ids[..n as usize] {
            release_right(id);
        }
    }
}

fn checked(rc: i64) -> Result<i64, i64> {
    if rc < 0 { Err(rc) } else { Ok(rc) }
}
struct MemMapping {
    identity: u64,
    owner: i32,
    id: i64,
    _lease: Option<Arc<Right>>,
}

impl MemMapping {
    fn share(&self, env: &HostEnv, region: &mut VmRegion, offset: u64, prot: u32) -> Result<bool, i64> {
        use alloc::sync::Weak;
        type Blocks = BTreeMap<(u64, u64), Weak<SharedPhysExtent>>;
        static BLOCKS: spin::Mutex<Blocks> = spin::Mutex::new(BTreeMap::new());
        const BLOCK: u64 = 65536;
        let mut spans = Vec::new();
        let mut pos = 0;
        while pos < region.len {
            let at = offset + pos;
            let base = align_down(at, BLOCK);
            let key = (self.identity, base);
            let existing = BLOCKS.lock().get(&key).and_then(Weak::upgrade);
            let extent = if let Some(extent) = existing {
                extent
            } else {
                let mut pages = env.frames.allocate(BLOCK / PAGE_BYTES, 1).map_err(|_| ENOMEM)?;
                checked(lfd_memfd_fill(self.owner, self.id, base as usize, pages.as_bytes_mut()))?;
                let Some(new) = SharedPhysExtent::new_data(pages) else {
                    return Ok(false);
                };
                let mut blocks = BLOCKS.lock();
                if pos == 0 {
                    blocks.retain(|_, v| v.strong_count() != 0);
                }
                let entry = blocks.entry(key).or_default();
                entry.upgrade().unwrap_or_else(|| {
                    *entry = Arc::downgrade(&new);
                    new
                })
            };
            let within = at - base;
            let len = (region.len - pos).min(BLOCK - within);
            spans.push((pos, extent, within, len, prot_to_access(prot), false));
            pos += len;
        }
        env.host.commit_shared_owned_batch(&mut region.res, spans).map_err(|_| ENOMEM)?;
        region.record_committed(0, region.len);
        if prot & PROT_WRITE == 0 {
            region.rw_ranges.clear();
        }
        Ok(true)
    }
}

impl Drop for MemMapping {
    fn drop(&mut self) {
        lfd_memfd_unmap(self.owner, self.id);
    }
}

struct Right(u64);
impl Drop for Right {
    fn drop(&mut self) {
        release_right(self.0);
    }
}

struct DescSlot {
    open: Arc<OpenDesc>,
    owner: i32,
    number: i32,
    kind: u64,
    identity: u64,
    initial_position: u64,
    lease: Option<Arc<Right>>,
}

impl DescSlot {
    fn position(&self) -> u64 {
        fd_info(self.owner, self.number)
            .ok()
            .filter(|info| info[0] == self.identity)
            .map_or(self.initial_position, |info| info[3])
    }
    fn advance(&self, next: u64) {
        lfd_complete(self.identity, next, LfdStat { mode: S_IFREG, ..Default::default() });
    }
}

struct FileBinding {
    open: Arc<OpenDesc>,
    alias: (i32, i32),
    lease: Option<Arc<Right>>,
}

struct DescriptorState {
    pids: Vec<i32>,
    files: BTreeMap<u64, FileBinding>,
}

static DESCRIPTORS: spin::Mutex<DescriptorState> =
    spin::Mutex::new(DescriptorState { pids: Vec::new(), files: BTreeMap::new() });
static QUEUED: spin::Mutex<BTreeMap<u64, Arc<OpenDesc>>> = spin::Mutex::new(BTreeMap::new());
const FD_LIMIT: usize = 256;

fn fd_info(pid: i32, number: i32) -> Result<[u64; 6], i64> {
    let mut info = [0; 6];
    checked(lfd_info(pid, number, &mut info))?;
    Ok(info)
}

impl DescriptorState {
    fn get(&self, pid: i32, number: i32) -> Result<DescSlot, i64> {
        let local = fd_info(pid, number)?;
        let binding = self.files.get(&local[0]);
        let lease = binding.and_then(|b| b.lease.clone());
        let (owner, number) = lease.as_ref().map_or((pid, number), |r| (r.0 as i32, 0));
        let info = if lease.is_some() { fd_info(owner, number)? } else { local };
        let open = binding
            .map(|b| b.open.clone())
            .unwrap_or_else(|| Arc::new(OpenDesc { kind: DescKind::Managed, status_flags: AtomicU32::new(info[2] as u32) }));
        Ok(DescSlot { open, owner, number, kind: info[1], identity: info[0], initial_position: info[3], lease })
    }

    fn bind(&mut self, pid: i32, open: Arc<OpenDesc>, clo: bool, lease: Option<Arc<Right>>) -> i64 {
        let flags = open.status_flags.load(Ordering::Acquire) | if clo { O_CLOEXEC } else { 0 };
        let dir = match &open.kind {
            DescKind::Regular(reg) => reg.is_dir,
            DescKind::Path(_, st) => st.st_mode & S_IFMT == S_IFDIR,
            DescKind::VirtualDir(_) => true,
            DescKind::Tmpfs(tmp) => tmp.node.is_dir(),
            _ => false,
        };
        let meta = LfdStat {
            dev: if matches!(open.kind, DescKind::Tmpfs(_)) { 0x20 } else { 2 },
            mode: if dir {
                S_IFDIR
            } else if matches!(open.kind, DescKind::Socket(_)) {
                S_IFSOCK
            } else {
                S_IFREG
            },
            ..Default::default()
        };
        let meta = match &open.kind {
            DescKind::Audio(_, rdev) => sound_meta(*rdev),
            DescKind::Snapshot(path, bytes) => virtual_meta(path, false, bytes.len()),
            DescKind::VirtualDir(path) => virtual_meta(path, true, 0),
            _ => meta,
        };
        let external = lease.is_some()
            || matches!(open.kind, DescKind::Socket(_) | DescKind::Managed | DescKind::Audio(..) | DescKind::Event(_));
        let ready = match open.kind {
            DescKind::Socket(id) => lns_poll(id).max(0) as u32,
            _ => 0,
        };
        let number = lfd_bind(pid, flags, meta, external, ready);
        if number >= 0 {
            let alias = (pid, number as i32);
            if let Ok(info) = fd_info(alias.0, alias.1) {
                self.files.insert(info[0], FileBinding { open, alias, lease });
            }
        }
        number
    }

    // Only native objects need host ownership. Validate the cached slot after
    // dup2, exec or close before relinquishing the last host reference.
    fn sweep(&mut self) -> Vec<FileBinding> {
        let mut dead = Vec::new();
        for (&key, b) in &mut self.files {
            let matches = |(p, f)| fd_info(p, f).is_ok_and(|info| info[0] == key);
            if matches(b.alias) {
                continue;
            }
            if let Some(alias) = self.pids.iter().flat_map(|&p| (0..FD_LIMIT as i32).map(move |f| (p, f))).find(|&a| matches(a))
            {
                b.alias = alias;
            } else {
                dead.push(key);
            }
        }
        dead.into_iter().filter_map(|k| self.files.remove(&k)).collect()
    }
}

fn update_table(mutator: impl FnOnce(&mut DescriptorState) -> i64) -> i64 {
    let mut state = DESCRIPTORS.lock();
    let rc = mutator(&mut state);
    let retired = state.sweep();
    drop(state);
    drop(retired);
    crate::linux_vulkan::reap_reclaimed();
    pump_display();
    notify_io();
    rc
}

struct DescTable(AtomicI32);
impl DescTable {
    fn new(pid: i32) -> Result<Self, i64> {
        let mut state = DESCRIPTORS.lock();
        checked(lfd_create(pid, FD_LIMIT as i32, true))?;
        state.pids.push(pid);
        Ok(Self(AtomicI32::new(pid)))
    }
    fn id(&self) -> i32 {
        self.0.load(Ordering::Acquire)
    }
    fn clone_table(&self, child: i32, share: bool) -> Result<Self, i64> {
        let mut state = DESCRIPTORS.lock();
        checked(lfd_fork(self.id(), child, share))?;
        state.pids.push(child);
        Ok(Self(AtomicI32::new(child)))
    }
    fn alloc(&self, open: Arc<OpenDesc>, clo: bool) -> i32 {
        let number = DESCRIPTORS.lock().bind(self.id(), open.clone(), clo, None);
        number as i32
    }
    fn get(&self, number: i32) -> Result<DescSlot, i64> {
        DESCRIPTORS.lock().get(self.id(), number)
    }
    fn exec(&self) -> Result<(), i64> {
        checked(update_table(|_| lfd_exec(self.id())))?;
        Ok(())
    }
    fn release(&self) {
        let pid = self.0.swap(0, Ordering::AcqRel);
        if pid != 0 {
            update_table(|state| {
                state.pids.retain(|&p| p != pid);
                lfd_exit(pid)
            });
        }
    }
}
impl Drop for DescTable {
    fn drop(&mut self) {
        self.release();
    }
}

impl Drop for OpenDesc {
    fn drop(&mut self) {
        if matches!(self.kind, DescKind::Regular(_) | DescKind::Tmpfs(_)) {
            unlock(self as *const Self as u64, false, None);
        }
        match &self.kind {
            DescKind::Regular(reg) => {
                if let Ok(backend) = get_backend() {
                    backend.descriptor_closed(&reg.file.0);
                }
            }
            DescKind::Audio(id, _) => {
                laud_close(*id);
            }
            DescKind::Socket(id) => {
                lns_close(*id);
                if has_pending_network_work() {
                    wake_linux_net_worker();
                }
            }
            _ => {}
        }
    }
}

fn drain_console(pid: i32, flush: bool) {
    let mut buf = [0; 4096];
    for (stderr, tag) in [(false, "linux-stdout"), (true, "linux-stderr")] {
        loop {
            let n = lfd_console(pid, stderr, flush, &mut buf);
            if n <= 0 {
                break;
            }
            for line in String::from_utf8_lossy(&buf[..n as usize]).lines() {
                crate::application_runtime::output(format!("AluminOS: {tag} {line}\n").as_bytes());
            }
        }
    }
}

fn timer_deadline(now: u64, deadline: Option<u64>) -> Option<u64> {
    let timer = DESCRIPTORS.lock().files.values().any(|b| matches!(b.open.kind, DescKind::Audio(_, 33)));
    let deadline = if timer {
        Some(now.saturating_add(1_000_000).min(deadline.unwrap_or(u64::MAX)))
    } else if wayland::active() {
        Some(now.saturating_add(16_000_000).min(deadline.unwrap_or(u64::MAX)))
    } else {
        deadline
    };
    let next = lfd_deadline(now);
    if next == 0 { deadline } else { Some(next.min(deadline.unwrap_or(u64::MAX))) }
}

fn io_retry(proc: &LinuxProcess, slot: Option<usize>, mut call: impl FnMut(u64) -> i64) -> i64 {
    let Ok(env) = host_env() else { return EIO };
    loop {
        let seq = IO_SEQ.load(Ordering::SeqCst);
        let now = now_monotonic_ns(env);
        let rc = call(now);
        if rc != -512 {
            if rc >= 0 {
                notify_io();
            }
            return rc;
        }
        if let Err(e) = wait_io(proc, slot, seq, timer_deadline(now, None)) {
            return e;
        }
    }
}

const SOUND: [(&str, u64); 3] = [("controlC0", 0), ("pcmC0D0p", 16), ("timer", 33)];
fn sound_meta(minor: u64) -> LfdStat {
    LfdStat {
        dev: 2,
        ino: 116 * 256 + minor,
        links: 1,
        mode: S_IFCHR | 0o660,
        rdev: 116 * 256 + minor,
        uid: LINUX_UID,
        gid: LINUX_GID,
        blksize: 4096,
        ..Default::default()
    }
}
fn virtual_meta(path: &str, dir: bool, len: usize) -> LfdStat {
    LfdStat {
        dev: 2,
        ino: lrc_ino_hash(path.as_bytes()),
        links: if dir { 2 } else { 1 },
        mode: if dir {
            S_IFDIR | 0o555
        } else if path == "/proc/self/oom_score_adj" {
            S_IFREG | 0o644
        } else {
            S_IFREG | 0o444
        },
        size: len as i64,
        uid: LINUX_UID,
        gid: LINUX_GID,
        blksize: 4096,
        ..Default::default()
    }
}
fn is_virtual(path: &str) -> bool {
    matches!(lrc_path_kind(path.as_bytes()), 1..=3)
        || matches!(path, PULSE_PATH | "/etc/passwd" | "/etc/group" | "/etc/hosts" | "/etc/resolv.conf" | "/etc/nsswitch.conf")
}
fn cpus() -> u32 {
    crate::browser_smp::homes().cpu_count().clamp(1, 64) as u32
}
fn snapshot(proc: &LinuxProcess, path: &str) -> Result<Vec<u8>, i64> {
    let info = process_info(proc.pid);
    let mut ctx = LrcProc {
        pid: proc.pid as u32,
        ppid: info[0] as u32,
        threads: info[2] as u32,
        cpus: cpus(),
        machine: CURRENT_ELF_MACHINE,
        uptime_ns: host_env().map_or(0, now_monotonic_ns),
        ..Default::default()
    };
    if matches!(path, "/proc/meminfo" | "/proc/loadavg" | "/proc/stat" | "/proc/self/status") {
        let mut info = [0; 14];
        checked(lpt_sysinfo(ctx.uptime_ns / 1_000_000_000, &mut info))?;
        ctx.total_kb = info[4] / 1024;
        ctx.free_kb = info[5] / 1024;
        ctx.tasks = info[10] as u32;
        ctx.load1 = info[1] as u32;
        ctx.load5 = info[2] as u32;
        ctx.load15 = info[3] as u32;
    }
    let mut maps = Vec::new();
    let payload = match path {
        "/proc/self/cmdline" => string_block(&proc.cmdline.lock()),
        "/proc/self/auxv" => proc.auxv.lock().clone(),
        "/proc/self/exe" => proc.exe_path.lock().as_bytes().to_vec(),
        "/proc/self/cwd" => proc.cwd.read().as_bytes().to_vec(),
        "/proc/self/root" => vec![b'/'],
        "/proc/self/maps" | "/proc/self/smaps" | "/proc/self/stat" | "/proc/self/status" => {
            let vm = proc.current_vm();
            let vm = vm.read();
            for r in &vm.regions {
                ctx.virtual_kb += r.len as u64 / 1024;
                maps.extend([
                    r.base,
                    r.end(),
                    if !r.rw_ranges.is_empty() {
                        0
                    } else if !r.committed.is_empty() {
                        1
                    } else {
                        4
                    },
                ]);
            }
            Vec::new()
        }
        _ if path.starts_with("/proc/self/fd/") || path.starts_with("/proc/self/fdinfo/") || path.starts_with("/dev/fd/") => {
            let number = path.rsplit('/').next().unwrap().parse().map_err(|_| ENOENT)?;
            let slot = proc.get_desc(number).map_err(|_| ENOENT)?;
            ctx.set_descriptor(number, slot.position(), slot.open.status_flags.load(Ordering::Acquire));
            if let Ok(st) = stat_for_slot(proc, &slot) {
                ctx.inode = st.st_ino;
                ctx.mount_id = st.st_dev;
            }
            match &slot.open.kind {
                DescKind::Regular(r) => r.path.to_string_owned(),
                DescKind::Tmpfs(t) => t.path.to_string_owned(),
                DescKind::VirtualDir(p) | DescKind::Snapshot(p, _) | DescKind::Path(p, _) => p.clone(),
                _ => format!("/dev/fd/{number}"),
            }
            .into_bytes()
        }
        _ => Vec::new(),
    };
    let state = *proc.credentials.lock();
    render(|out| lrc_virtual(path.as_bytes(), ctx, &state, &payload, &maps, out))
}
fn virtual_file(proc: &LinuxProcess, path: &str, flags: u32, stat: Option<&mut [u8]>) -> Result<i64, i64> {
    let kind = if path == PULSE_PATH {
        if PULSE.lock().is_none() {
            return Err(ENOENT);
        }
        if let Some(out) = stat {
            return checked(lfd_stat(LfdStat { mode: S_IFSOCK | 0o600, ..virtual_meta(path, false, 0) }, false, out));
        }
        return Err(ENXIO);
    } else if let Some(name) = path.strip_prefix("/dev/snd/") {
        let minor = SOUND.iter().find(|(n, _)| *n == name).ok_or(ENOENT)?.1;
        if let Some(out) = stat {
            return checked(lfd_stat(sound_meta(minor), false, out));
        }
        if flags & O_DIRECTORY != 0 {
            return Err(ENOTDIR);
        }
        let id = checked(laud_open(path.as_bytes(), LINUX_UID) as i64)?;
        DescKind::Audio(id as u32, minor)
    } else if path == "/dev/snd" || lrc_virtual_dents(path.as_bytes(), cpus(), &[], 0, &mut [0; 24]) > 0 {
        if let Some(out) = stat {
            return checked(lfd_stat(virtual_meta(path, true, 0), false, out));
        }
        if flags & 3 != 0 {
            return Err(EISDIR);
        }
        DescKind::VirtualDir(String::from(path))
    } else if matches!(
        path,
        "/dev/null"
            | "/dev/zero"
            | "/dev/random"
            | "/dev/urandom"
            | "/dev/tty"
            | "/dev/console"
            | "/dev/dri/renderD128"
            | "/dev/aluminos-vulkan"
    ) || path.starts_with("/proc/self/fd/")
        || path.starts_with("/dev/fd/")
    {
        return checked(match stat {
            Some(out) => lfd_stat_virtual(proc.pid, path.as_bytes(), LfdContext::default(), &[], &[], &[], 0, out),
            None => lfd_open_virtual(proc.pid, path.as_bytes(), flags, LfdContext::default(), &[], &[], &[]),
        });
    } else {
        let bytes = snapshot(proc, path)?;
        if let Some(out) = stat {
            return checked(lfd_stat(virtual_meta(path, false, bytes.len()), false, out));
        }
        if flags & O_DIRECTORY != 0 {
            return Err(ENOTDIR);
        }
        if flags & 3 != 0 && path != "/proc/self/oom_score_adj" {
            return Err(EACCES);
        }
        DescKind::Snapshot(path.into(), bytes)
    };
    Ok(proc.descs.alloc(Arc::new(OpenDesc { kind, status_flags: AtomicU32::new(flags) }), flags & O_CLOEXEC != 0) as i64)
}

fn credentials() -> [u64; 45] {
    let mut state = [0; 45];
    lrc_credentials(&mut state, LINUX_UID, LINUX_GID);
    state
}

struct LinuxProcess {
    pid: i32,
    launch_pid: i32,
    exe_path: spin::Mutex<String>,
    cmdline: spin::Mutex<Vec<String>>,
    cwd: spin::RwLock<String>,
    /// Shared handle to the active VmSpace (shared with parent during vfork until execve).
    vm: spin::Mutex<Arc<spin::RwLock<VmSpace>>>,
    descs: DescTable,
    seccomp_active: AtomicBool,
    exiting: AtomicBool,
    exited: AtomicBool,
    exit_code: AtomicI32,
    unimpl_logged: spin::Mutex<[u64; 33]>,
    syscall_count: AtomicU64,
    vfork_done: AtomicBool,
    vfork_waiter: spin::Mutex<Option<Arc<WaitToken>>>,
    child_exit_waiters: spin::Mutex<Vec<Arc<WaitToken>>>,
    child_exit_seq: AtomicU64,
    /// Bitmask of CPUs that have executed code inside this process's VM, enabling
    /// scoped TLB shootdowns on `mprotect`/`munmap`/`retire_all` instead of all-CPU NMIs.
    used_cpus: AtomicU64,
    /// Stable virtual-inode aliases for newly created ext4 files before materialization.
    stable_inos: spin::Mutex<Vec<u8>>,
    credentials: spin::Mutex<[u64; 45]>,
    auxv: spin::Mutex<Vec<u8>>,
    /// Runtime address(es) of glibc `__environ` in this process's loaded libc, saved and
    /// restored across `fork()` (without `CLONE_VM`) so a child overwriting `*environ = envp`
    /// before `execvp()` never leaves the parent's `__environ` pointing at freed heap memory.
    environ_addrs: spin::Mutex<Vec<u64>>,
    env_words: AtomicUsize,
    /// `(fork_va, _Fork_va)` in loaded `libc.so.6` so flat-space `fork()` routes to
    /// async-signal-safe `_Fork()` without running glibc's destructive child arena/rtld reset.
    libc_fork_redirect: spin::Mutex<Option<(u64, u64)>>,
}

impl LinuxProcess {
    fn new(
        pid: i32,
        launch_pid: i32,
        exe_path: String,
        cmdline: Vec<String>,
        cwd: String,
        vm: Arc<spin::RwLock<VmSpace>>,
        descs: DescTable,
    ) -> Self {
        Self {
            pid,
            launch_pid,
            exe_path: spin::Mutex::new(exe_path),
            cmdline: spin::Mutex::new(cmdline),
            cwd: spin::RwLock::new(cwd),
            vm: spin::Mutex::new(vm),
            descs,
            seccomp_active: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
            unimpl_logged: spin::Mutex::new([0; 33]),
            syscall_count: AtomicU64::new(0),
            vfork_done: AtomicBool::new(false),
            vfork_waiter: spin::Mutex::new(None),
            child_exit_waiters: spin::Mutex::new(Vec::new()),
            child_exit_seq: AtomicU64::new(0),
            used_cpus: AtomicU64::new(crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX)),
            stable_inos: spin::Mutex::new(vec![0; 16]),
            credentials: spin::Mutex::new(credentials()),
            auxv: spin::Mutex::new(Vec::new()),
            environ_addrs: spin::Mutex::new(Vec::new()),
            env_words: AtomicUsize::new(0),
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
        let mut table = self.stable_inos.lock();
        let mut ino = [st.st_ino];
        if lrc_stable_ino(&mut table, path.as_bytes(), st.st_ino, false, &mut ino) == ENOMEM {
            let len = table.len() * 2 + 24 + path.len();
            table.resize(len, 0);
            lrc_stable_ino(&mut table, path.as_bytes(), st.st_ino, false, &mut ino);
        }
        st.st_ino = ino[0];
    }
    fn forget_stable_ino(&self, path: &str) {
        lrc_stable_ino(&mut self.stable_inos.lock(), path.as_bytes(), 0, true, &mut [0]);
    }
    fn peer(&self) -> Cred {
        let state = self.credentials.lock();
        Cred { pid: self.pid as u32, uid: state[1] as u32, gid: state[4] as u32 }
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

    fn exit_group(&self, code: i32) {
        {
            let _family = PROCESSES.lock();
            if lpt_exit_group(self.pid, code) < 0 {
                return;
            }
            if !self.exiting.load(Ordering::Relaxed) {
                self.exit_code.store(code, Ordering::Relaxed);
                self.exiting.store(true, Ordering::Release);
            }
        }
        self.wake_child_waiters();
        deliver_wakes();

        wake_all_thread_slots_for_pid(self.pid);
    }
    fn wake_child_waiters(&self) {
        let tokens: Vec<Arc<WaitToken>> = {
            let mut waiters = self.child_exit_waiters.lock();
            self.child_exit_seq.fetch_add(1, Ordering::SeqCst);
            waiters.drain(..).collect()
        };
        wake_wait_tokens(tokens);
    }

    fn get_desc(&self, num: i32) -> Result<DescSlot, i64> {
        self.descs.get(num)
    }

    fn resolve_path_buf(&self, dir_num: i32, raw_buf: UserPathBuf) -> Result<UserPathBuf, i64> {
        let raw = raw_buf.as_str().as_bytes();
        let slot;
        let dir = if !raw.starts_with(b"/") && dir_num != AT_FDCWD {
            slot = self.get_desc(dir_num)?;
            match &slot.open.kind {
                DescKind::Regular(reg) if reg.is_dir => reg.path.as_str(),
                DescKind::Tmpfs(tmp) if tmp.node.is_dir() => tmp.path.as_str(),
                DescKind::VirtualDir(p) => p,
                DescKind::Path(p, st) if st.st_mode & S_IFMT == S_IFDIR => p,
                _ => return Err(ENOTDIR),
            }
        } else {
            ""
        };
        let norm =
            path_bytes(|buf| lrc_resolve(b"/", self.cwd.read().as_bytes(), dir_num, dir.as_bytes(), raw, &[], false, buf))?;
        let name = norm.as_str();
        let result = if matches!(name, "/dev/shm" | "/run/user/0") {
            UserPathBuf::Heap(format!("/native/linux/tmp{name}"))
        } else if lrc_path_kind(name.as_bytes()) == 4 && name != PULSE_PATH {
            path_bytes(|buf| lrc_overlay(name.as_bytes(), false, false, buf))?
        } else {
            norm
        };
        if lrc_directory_required(raw) && path_stat(self, result.as_str(), true)?.st_mode & S_IFMT != S_IFDIR {
            return Err(ENOTDIR);
        }
        Ok(result)
    }

    fn resolve_path(&self, dir_num: i32, raw: &str) -> Result<String, i64> {
        self.resolve_path_buf(dir_num, UserPathBuf::Heap(String::from(raw))).map(UserPathBuf::into_string)
    }
}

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

fn packed_stat(call: impl FnOnce(&mut [u8]) -> i64) -> Result<LinuxStat, i64> {
    let mut out = [0u8; size_of::<LinuxStat>()];
    checked(call(&mut out))?;
    // SAFETY: layout zero encodes a LinuxStat. All fields are integers.
    Ok(unsafe { ptr::read_unaligned(out.as_ptr().cast::<LinuxStat>()) })
}
fn core_meta(st: &LinuxStat) -> LrcStat {
    LrcStat {
        dev: st.st_dev,
        ino: st.st_ino,
        links: st.st_nlink,
        mode: st.st_mode,
        uid: st.st_uid,
        gid: st.st_gid,
        rdev: st.st_rdev,
        size: st.st_size,
        blksize: st.st_blksize as u64,
        blocks: st.st_blocks,
        atime: st.st_atime,
        ansec: st.st_atime_nsec as u32,
        mtime: st.st_mtime,
        mnsec: st.st_mtime_nsec as u32,
        ctime: st.st_ctime,
        cnsec: st.st_ctime_nsec as u32,
    }
}
fn file_meta(st: &LinuxStat) -> LfdStat {
    let m = core_meta(st);
    LfdStat {
        dev: m.dev,
        ino: m.ino,
        links: m.links,
        mode: m.mode,
        uid: m.uid,
        gid: m.gid,
        rdev: m.rdev,
        size: m.size,
        blksize: m.blksize,
        blocks: m.blocks,
        atime: m.atime,
        ansec: m.ansec,
        mtime: m.mtime,
        mnsec: m.mnsec,
        ctime: m.ctime,
        cnsec: m.cnsec,
    }
}
fn write_stat(addr: u64, st: LinuxStat, extended: bool) -> Result<(), i64> {
    let mut out = [0; 256];
    let meta = core_meta(&st);
    let len = if extended {
        checked(lrc_statx(meta, &mut out))?;
        size_of::<LinuxStatx>()
    } else {
        checked(lrc_stat(CURRENT_ELF_MACHINE, meta, &mut out))?;
        if CURRENT_ELF_MACHINE == 183 { 128 } else { 144 }
    };
    write_user_bytes(addr, &out[..len])
}

fn check_access_mode(st: &LinuxStat, mode: u32) -> i64 {
    lfd_access(file_meta(st), mode)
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
        permissions: CreationPermissions::from(NativePermissions { read: true, write: false, execute: false }),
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

fn load_elf_file_into_vm(env: &HostEnv, backend: &Backend, vm: &mut VmSpace, path: &str) -> Result<(ElfImage, LoadedElf), i64> {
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
                ElfSource::Ext4(Some(file), _) => {
                    backend.read_at(file, got as u64, &mut hdr_buf[got..]).map_err(map_native_err)?
                }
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

    if img.header.e_machine != CURRENT_ELF_MACHINE as u16 {
        return Err(ENOEXEC);
    }
    let fixed = !img.is_pie();
    let allow_huge = img.total_span >= HUGEPAGE_BYTES && (!fixed || (img.min_vaddr % HUGEPAGE_BYTES == 0));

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
        // Determine which non-writable pages map directly from a single clean PT_LOAD file range.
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
                let page_foff = align_down(seg.file_offset, PAGE_BYTES) + (page_va_rel - align_down(seg_va_rel, PAGE_BYTES));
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

        let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);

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
                while q < page_count && page_flags[q] == f && page_shared_foff[q] == Some(foff0 + ((q - p) as u64) * PAGE_BYTES)
                {
                    q += 1;
                }
                let access = if (f & PF_X) != 0 { ReservationAccess::ReadExecute } else { ReservationAccess::ReadOnly };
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
            let access = if (f & PF_X) != 0 { ReservationAccess::ReadExecute } else { ReservationAccess::ReadOnly };
            let off = (p as u64) * PAGE_BYTES;
            let len = ((q - p) as u64) * PAGE_BYTES;
            env.host.protect_reserved_masked(&mut vm.regions[idx].res, off, len, access, local_mask).map_err(|_| ENOMEM)?;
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
                    ElfSource::Ext4(Some(file), _) => {
                        backend.read_at(file, seg.file_offset + done as u64, &mut dst[done..]).map_err(map_native_err)?
                    }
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
            let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);
            env.host.protect_reserved_masked(&mut vm.regions[idx].res, off, len, access, local_mask).map_err(|_| ENOMEM)?;
            subtract_interval(&mut vm.regions[idx].rw_ranges, off, off + len);
        }
        p = q;
    }

    let entry = img.runtime_entry(mapped_base).ok_or(EINVAL)?;
    let phdr = img.runtime_phdr(mapped_base).unwrap_or(mapped_base + img.header.e_phoff);
    let loaded =
        LoadedElf { mapped_base, entry, phdr, phent: u64::from(img.header.e_phentsize), phnum: u64::from(img.header.e_phnum) };
    Ok((img, loaded))
}

fn string_block(strings: &[String]) -> Vec<u8> {
    strings.iter().flat_map(|s| s.bytes().chain(core::iter::once(0))).collect()
}
fn render(mut f: impl FnMut(&mut [u8]) -> i64) -> Result<Vec<u8>, i64> {
    let size = checked(f(&mut []))? as usize;
    let mut bytes = vec![0; size];
    let used = checked(f(&mut bytes))? as usize;
    bytes.truncate(used);
    Ok(bytes)
}
fn strings(bytes: Vec<u8>) -> Result<Vec<String>, i64> {
    let all = core::str::from_utf8(&bytes).map_err(|_| EINVAL)?;
    Ok(all.split_terminator('\0').map(String::from).collect())
}
fn arguments(exe: &str, args: &[String], launch: bool) -> Result<Vec<String>, i64> {
    let block = string_block(args);
    strings(render(|out| lrc_argv(exe.as_bytes(), &block, launch, out))?)
}
fn prepare_fresh_vm_for_exec(
    env: &HostEnv,
    backend: &Backend,
    exe_path: &str,
    cmdline: &[String],
    env_strings: &[String],
    ids: [u64; 45],
) -> Result<(VmSpace, u64, u64, u64, u64, Vec<u8>), i64> {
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
        let recycled_opt = cur_cpu.and_then(|c| EXEC_STACK_POOLS.get(c)).and_then(|slot| slot.0.lock().pop());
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
        match vm.map_new_region_opts(env, 0, LINUX_USER_STACK_BYTES, PROT_READ | PROT_WRITE, false, false, true, true, false) {
            Ok(i) => i,
            Err(e) => {
                vm.retire_all(env);
                return Err(e);
            }
        }
    };
    let vdso = match vm.map_new_region(env, 0, PAGE_BYTES, PROT_READ | PROT_WRITE, false, false, true).and_then(|i| {
        let addr = vm.regions[i].base;
        write_user_bytes(addr, aluminos_linux::auxv::VDSO)?;
        vm.protect(env, addr, PAGE_BYTES, PROT_READ | PROT_EXEC)?;
        Ok(addr)
    }) {
        Ok(addr) => addr,
        Err(e) => {
            vm.retire_all(env);
            return Err(e);
        }
    };
    let s_lo = vm.regions[stack_idx].base;
    let s_hi = vm.regions[stack_idx].end();

    let argv = string_block(cmdline);
    let envp = string_block(env_strings);
    let mut random = [0; 16];
    let spec = LrcExec {
        top: s_hi,
        machine: CURRENT_ELF_MACHINE,
        phdr: main_loaded.phdr,
        phent: main_loaded.phent as u64,
        phnum: main_loaded.phnum as u64,
        entry: main_loaded.entry,
        interp_base,
        vdso,
        hwcap: 0x178bfbff,
        uid: ids[0] as u32,
        euid: ids[1] as u32,
        gid: ids[3] as u32,
        egid: ids[4] as u32,
        secure: 0,
    };
    let mut layout = [0; 4];
    let stack = backend
        .entropy(&mut random)
        .map_err(map_native_err)
        .and_then(|_| render(|out| lrc_stack(spec, &argv, &envp, exe_path.as_bytes(), &random, out, &mut layout)))
        .and_then(|bytes| {
            if layout[0] < s_lo {
                return Err(E2BIG);
            }
            write_user_bytes(layout[0], &bytes)?;
            Ok(bytes[layout[1] as usize..(layout[1] + layout[2]) as usize].to_vec())
        });
    let auxv = match stack {
        Ok(v) => v,
        Err(e) => {
            vm.retire_all(env);
            return Err(e);
        }
    };

    if let Err(e) = vm.init_brk(env) {
        vm.retire_all(env);
        return Err(e);
    }
    Ok((vm, exec_entry, layout[0], s_lo, s_hi, auxv))
}

// --- Clock / Futex helpers ---

fn now_monotonic_ns(env: &HostEnv) -> u64 {
    env.host.now_ns()
}

fn wall_ns() -> u64 {
    host_env().map_or(0, |e| {
        let ts = now_wall_ts(e);
        (ts.tv_sec.max(0) as u64).saturating_mul(1_000_000_000).saturating_add(ts.tv_nsec.max(0) as u64)
    })
}

fn now_wall_ts(env: &HostEnv) -> LinuxTimespec {
    let mono = env.host.now_ns();
    if let Some((secs, nanos)) = crate::application_runtime::services().and_then(|s| s.clock.read(mono)) {
        return LinuxTimespec { tv_sec: secs as i64, tv_nsec: i64::from(nanos) };
    }
    let base_secs = 1_767_225_600i64 + (mono / 1_000_000_000) as i64;
    LinuxTimespec { tv_sec: base_secs, tv_nsec: (mono % 1_000_000_000) as i64 }
}

fn futex_wake_addr(addr: u64) {
    lpt_futex_wake(addr, 1, 1, 0);
    deliver_wakes();
}

fn sys_futex(
    tid: i32,
    slot: Option<usize>,
    addr: u64,
    op: u32,
    value: u32,
    arg: u64,
    dest: u64,
    bits: u32,
) -> Result<i64, i64> {
    let cmd = checked(lpt_futex_command(op))?;
    let rc = match cmd {
        0 | 9 => {
            let env = host_env()?;
            let deadline = if arg == 0 {
                None
            } else {
                let ts = read_user_pod::<LinuxTimespec>(arg)?;
                let mut out = [0];
                checked(lpt_deadline(
                    ts.tv_sec,
                    ts.tv_nsec,
                    cmd == 9,
                    op & FUTEX_CLOCK_REALTIME != 0,
                    now_monotonic_ns(env),
                    timespec_ns(now_wall_ts(env))?,
                    &mut out,
                ))?;
                Some(out[0])
            };
            let home = crate::browser_smp::homes().current().map_err(|_| EAGAIN)?;
            let signal = WaitSignal::new().ok_or(ENOMEM)?;
            let _guard = register_slot_wait_signal(slot, &signal);
            let ticket = checked(lpt_futex_wait(tid, addr, op, value, user_atomic_u32_load(addr)?, bits))? as u64;
            let (shard, key) = scheduler_key(ticket);
            let mut changed = user_atomic_u32_load(addr) != Ok(value);
            loop {
                let seen = crate::derpl_bridge::wait_epoch(shard);
                signal.signaled.store(false, Ordering::SeqCst);
                let result = lpt_finish_wait(tid, ticket, false, true, changed);
                if result != 1 {
                    return Ok(result);
                }
                changed = false;
                let mut park = || match home.wait(&signal.token, deadline, &mut || !signal.signaled.load(Ordering::SeqCst)) {
                    aluminos_scheduler::WaitResult::TimedOut => 5,
                    _ => 1,
                };
                let result = crate::derpl_bridge::wait_park(shard, key, 0, key, seen, false, &mut park);
                if result == 4 {
                    lpt_finish_wait(tid, ticket, false, false, false);
                    return Err(EAGAIN);
                }
                if result == 5 || (result == 3 && park() == 5) {
                    return Ok(lpt_finish_wait(tid, ticket, true, false, false));
                }
            }
        }
        1 | 10 => lpt_futex_wake(addr, op, value, bits),
        3 | 4 => {
            lpt_futex_requeue(addr, dest, op, value, arg as usize, if cmd == 4 { user_atomic_u32_load(addr)? } else { 0 }, bits)
        }
        5 => lpt_futex_wake_pair(addr, dest, value, arg as usize, wake_op_word(dest, bits)?),
        _ => ENOSYS,
    };
    deliver_wakes();
    Ok(rc)
}

fn sleep_until_ns(proc_ref: &LinuxProcess, cur_slot: Option<usize>, env: &HostEnv, deadline_ns: u64) -> bool {
    let tid = slot_tid(cur_slot);
    let Some(signal) = WaitSignal::new() else {
        return true;
    };
    let _guard = register_slot_wait_signal(cur_slot, &signal);
    let ticket = lpt_park(tid, 4, deadline_ns);
    if ticket <= 0 {
        return ticket < 0;
    }
    loop {
        signal.signaled.store(false, Ordering::SeqCst);
        let done = env.host.now_ns() >= deadline_ns || proc_ref.exiting.load(Ordering::Acquire);
        let rc = lpt_finish_wait(tid, ticket as u64, false, !done, done);
        if rc != 1 {
            return rc == EINTR;
        }
        if let Ok(home) = crate::browser_smp::homes().current() {
            let _ = home.wait(&signal.token, Some(deadline_ns), &mut || !signal.signaled.load(Ordering::SeqCst));
        }
    }
}

// --- Read / Write / Pipe / Open / Stat / Getdents / Mmap ---

fn audio_call(proc: &LinuxProcess, cur: Option<usize>, open: &OpenDesc, id: u32, mut f: impl FnMut(u64) -> i32) -> i64 {
    io_retry(proc, cur, |now| {
        if AUDIO_FAILED.load(Ordering::Acquire) {
            return EIO;
        }
        let pcm = laud_pcm(id);
        let rc = f(if pcm.frame_bytes != 0 && pcm.clock == 0 { wall_ns() } else { now }) as i64;
        if laud_pending() {
            if AUDIO_THREAD.load(Ordering::Acquire) == 0 {
                return EIO;
            }
            wake_audio();
        }
        if rc == EAGAIN && open.status_flags.load(Ordering::Acquire) & O_NONBLOCK == 0 { -512 } else { rc }
    })
}
fn sound_ioctl(proc: &LinuxProcess, cur: Option<usize>, open: &OpenDesc, id: u32, op: u32, addr: u64) -> Result<i64, i64> {
    let len = if op == 0x40044145 { 0 } else { (op >> 16) & 0x3fff };
    let mut arg = read_user_slice(addr, len as usize)?.to_vec();
    let word = |i: usize| u64::from_le_bytes(arg[i..i + 8].try_into().unwrap());
    let (ptr, n) = match op {
        0x40184150 => {
            let p = laud_pcm(id);
            (word(8), word(16).min(p.capacity as u64) as usize * p.frame_bytes as usize)
        }
        0xc0505510 if word(0) >> 32 != 0 && word(0) as u32 == 0 => (word(16), 64),
        _ => (0, 0),
    };
    let data = user_slice_mut(ptr, n)?;
    let rc = audio_call(proc, cur, open, id, |now| laud_ioctl(id, op, addr, &mut arg, data, now));
    if op & 0x80000000 != 0 || op == 0x40184150 {
        write_user_bytes(addr, &arg)?
    }
    Ok(rc)
}
fn sys_read_desc(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    slot: &DescSlot,
    dst_addr: u64,
    count: usize,
    explicit_off: Option<u64>,
) -> i64 {
    let open = &slot.open;
    if count != 0 && !user_addr_ok(dst_addr, count) {
        return EFAULT;
    }
    match &open.kind {
        DescKind::Socket(id) => {
            socket_io(proc_ref, cur_slot, *id, SYS_RECVFROM, [0, dst_addr, count as u64, 0, 0, 0]).unwrap_or_else(|e| e)
        }
        DescKind::VirtualDir(_) => EISDIR,
        DescKind::Audio(id, _) => match user_slice_mut(dst_addr, count) {
            Ok(data) => audio_call(proc_ref, cur_slot, open, *id, |now| laud_io(*id, true, data, now)),
            Err(e) => e,
        },
        DescKind::Event(event) => match user_slice_mut(dst_addr, count) {
            Ok(data) => io_retry(proc_ref, cur_slot, |_| {
                let rc = event.lock().read(data);
                if rc == EAGAIN && open.status_flags.load(Ordering::Acquire) & O_NONBLOCK == 0 { -512 } else { rc }
            }),
            Err(e) => e,
        },
        DescKind::Snapshot(_, data) => {
            let pos = explicit_off.unwrap_or_else(|| slot.position()).min(data.len() as u64) as usize;
            let n = count.min(data.len() - pos);
            if write_user_bytes(dst_addr, &data[pos..pos + n]).is_err() {
                return EFAULT;
            }
            if explicit_off.is_none() {
                lfd_lseek(slot.owner, slot.number, (pos + n) as i64, 0);
            }
            n as i64
        }
        DescKind::Path(..) | DescKind::Rules(_) => EBADF,
        DescKind::Managed => {
            let off = explicit_off.map_or(-1, |v| v as i64);
            let count = count.min(4 * 1024 * 1024);
            let mut bytes = vec![0; count];
            let mut entropy = Vec::new();
            if slot.kind == 15 {
                entropy.resize(count, 0);
                let Ok(backend) = get_backend() else {
                    return EIO;
                };
                if backend.entropy(&mut entropy).is_err() {
                    return EIO;
                }
            }
            let rc = io_retry(proc_ref, cur_slot, |now| lfd_read(slot.owner, slot.number, off, now, &entropy, &mut bytes));
            if rc > 0 && slot.kind == 4 {
                wayland::pump_clipboard();
            }
            if rc > 0 && write_user_bytes(dst_addr, &bytes[..rc as usize]).is_err() {
                return EFAULT;
            }
            rc
        }
        DescKind::Regular(_) | DescKind::Tmpfs(_) => {
            let off = explicit_off.unwrap_or_else(|| slot.position());
            let slice = match user_slice_mut(dst_addr, count.min(4 * 1024 * 1024)) {
                Ok(s) => s,
                Err(e) => return e,
            };
            prefault_lazy_slice(slice);
            match open.read_at(off, slice) {
                Ok(n) => {
                    if explicit_off.is_none() {
                        slot.advance(off + n as u64);
                    }
                    n as i64
                }
                Err(e) => e,
            }
        }
    }
}
fn sys_write_desc(
    proc_ref: &LinuxProcess,
    cur_slot: Option<usize>,
    slot: &DescSlot,
    src_addr: u64,
    count: usize,
    explicit_off: Option<u64>,
) -> i64 {
    let open = &slot.open;
    if count != 0 && !user_addr_ok(src_addr, count) {
        return EFAULT;
    }
    match &open.kind {
        DescKind::Socket(id) => {
            socket_io(proc_ref, cur_slot, *id, SYS_SENDTO, [0, src_addr, count as u64, 0, 0, 0]).unwrap_or_else(|e| e)
        }
        DescKind::VirtualDir(_) => EISDIR,
        DescKind::Audio(id, _) => match user_slice_mut(src_addr, count) {
            Ok(data) => audio_call(proc_ref, cur_slot, open, *id, |now| laud_io(*id, false, data, now)),
            Err(e) => e,
        },
        DescKind::Event(_) => EINVAL,
        DescKind::Snapshot(path, _) => {
            if path != "/proc/self/oom_score_adj" || open.status_flags.load(Ordering::Acquire) & 3 == 0 {
                return EBADF;
            }
            let Ok(data) = read_user_slice(src_addr, count) else { return EFAULT };
            let Some(score) = core::str::from_utf8(data).ok().and_then(|v| v.trim().parse().ok()) else { return EINVAL };
            let rc = lrc_oom_score_adj(&mut *proc_ref.credentials.lock(), score);
            if rc < 0 { rc } else { count as i64 }
        }
        DescKind::Path(..) | DescKind::Rules(_) => EBADF,
        DescKind::Managed => {
            let off = explicit_off.map_or(-1, |v| v as i64);
            let count = count.min(4 * 1024 * 1024);
            let bytes = match input_bytes(src_addr, count as u64) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let rc = io_retry(proc_ref, cur_slot, |_| lfd_write(slot.owner, slot.number, off, bytes));
            if rc > 0 && slot.kind == 5 {
                wayland::pump_clipboard();
            }
            if matches!(slot.kind, 2 | 3) {
                drain_console(slot.owner, false);
            }
            rc
        }
        DescKind::Regular(reg) => {
            if reg.is_dir {
                return EISDIR;
            }
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            let append = (open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
            let pos = if let Some(off) = explicit_off {
                WritePosition::At(off)
            } else if append {
                WritePosition::Append
            } else {
                WritePosition::At(slot.position())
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
                        slot.advance(res.next);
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
                let append = explicit_off.is_none() && (open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
                let off = explicit_off.unwrap_or_else(|| slot.position());
                let now_ns = wall_ns();
                let (written, next_off) = crate::linux_tmpfs::global().write_at(f, off, slice, append, now_ns);
                if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
                    evict_shared_ro_inode(f.ino | (1u64 << 63));
                }
                if explicit_off.is_none() {
                    slot.advance(next_off);
                }
                written as i64
            }
            crate::linux_tmpfs::TmpfsNode::Symlink(_) => EINVAL,
        },
    }
}
fn landlock(proc: &LinuxProcess, tid: i32, nr: u64, a: u64, b: u64, c: u64, d: u64) -> Result<i64, i64> {
    if nr == 444 {
        if b > PAGE_BYTES {
            return Err(E2BIG);
        }
        let mut rules = vec![0; 2];
        if b == 0 && a != 0 {
            return Err(EINVAL);
        }
        let result = checked(lrc_ruleset(input_bytes(a, b)?, c as u32, &mut rules))?;
        if result != 0 {
            return Ok(result);
        }
        return Ok(proc.descs.alloc(
            Arc::new(OpenDesc { kind: DescKind::Rules(spin::Mutex::new(rules)), status_flags: AtomicU32::new(O_RDWR) }),
            true,
        ) as i64);
    }
    let slot = proc.get_desc(a as i32)?;
    let DescKind::Rules(rules) = &slot.open.kind else {
        return Err(-77);
    };
    if nr == 446 {
        let rules = rules.lock();
        let mut policies = POLICIES.lock();
        let policy = policies.entry(tid).or_default();
        let mut layer = policy.domain.to_vec();
        layer.resize(layer.len().max(1) + rules.len(), 0);
        let nnp = lpt_prctl_task(tid, 39, 0, &mut []) == 1;
        checked(lrc_restrict_self(&mut layer, &rules, b as u32, nnp))?;
        policy.domain = layer.into();
        return Ok(0);
    }
    let rights = read_user_pod::<u64>(c)?;
    let st = stat_for_desc(proc, read_user_pod(c.checked_add(8).ok_or(EFAULT)?)?)?;
    let mut rules = rules.lock();
    let len = rules.len();
    rules.resize(len + 3, 0);
    let rc = lrc_add_rule(&mut rules, b as u32, d as u32, st.st_dev, st.st_ino, st.st_mode & S_IFMT == S_IFDIR, rights);
    if rc < 0 {
        rules.truncate(len)
    }
    checked(rc)
}
fn parent_dir(path: &str) -> &str {
    &path[..lrc_parent_len(path.as_bytes())]
}

fn fs_check(proc: &LinuxProcess, tid: i32, mut path: &str, rights: u64) -> Result<(), i64> {
    if policy(tid).domain.is_empty() {
        return Ok(());
    }
    let mut chain = Vec::new();
    loop {
        let st = path_stat(proc, path, false)?;
        if st.st_mode & S_IFMT == S_IFLNK {
            let target = path_stat(proc, path, true)?;
            chain.extend_from_slice(&[target.st_dev, target.st_ino]);
            break;
        }
        chain.extend_from_slice(&[st.st_dev, st.st_ino]);
        if path == "/" {
            break;
        }
        path = parent_dir(path);
    }
    checked(lrc_fs_access(&policy(tid).domain, rights, &chain))?;
    Ok(())
}

fn fs_open(proc: &LinuxProcess, tid: i32, path: &str, flags: u32) -> Result<(), i64> {
    if policy(tid).domain.is_empty() {
        return Ok(());
    }
    let (dir, missing) = match path_stat(proc, path, true) {
        Ok(st) => (st.st_mode & S_IFMT == S_IFDIR, false),
        Err(ENOENT) if flags & O_CREAT != 0 && path_stat(proc, path, false).is_err() => (false, true),
        Err(e) => return Err(e),
    };
    let rights = checked(lrc_open_rights(flags, dir, missing))?;
    fs_check(proc, tid, if missing { parent_dir(path) } else { path }, rights as u64)
}
fn fs_move(proc: &LinuxProcess, tid: i32, old: &str, new: &str, rename: bool) -> Result<(), i64> {
    if policy(tid).domain.is_empty() {
        return Ok(());
    }
    let rights = checked(lrc_move_rights(path_stat(proc, old, false)?.st_mode, rename, parent_dir(old) == parent_dir(new)))?;
    fs_check(proc, tid, parent_dir(new), rights as u64)
}

fn sys_openat(tid: i32, proc_ref: &LinuxProcess, dir_num: i32, path_ptr: u64, flags: u32, mode: u32) -> i64 {
    let cloexec = (flags & O_CLOEXEC) != 0;
    let raw_buf = match read_user_cstr_buf(path_ptr, 4096) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let norm_buf = match proc_ref.resolve_path_buf(dir_num, raw_buf) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let norm = norm_buf.as_str();

    if flags & O_PATH != 0 {
        let st = match path_stat(proc_ref, norm, flags & O_NOFOLLOW == 0) {
            Ok(st) => st,
            Err(e) => return e,
        };
        if flags & O_DIRECTORY != 0 && st.st_mode & S_IFMT != S_IFDIR {
            return ENOTDIR;
        }
        return proc_ref.descs.alloc(
            Arc::new(OpenDesc {
                kind: DescKind::Path(String::from(norm), st),
                status_flags: AtomicU32::new(flags & (O_PATH | O_DIRECTORY | O_NOFOLLOW)),
            }),
            cloexec,
        ) as i64;
    }
    if let Err(e) = fs_open(proc_ref, tid, norm, flags) {
        return e;
    }
    if flags & O_TMPFILE == O_TMPFILE {
        match path_stat(proc_ref, norm, true) {
            Ok(st) if st.st_mode & S_IFMT == S_IFDIR => {}
            Ok(_) => return ENOTDIR,
            Err(e) => return e,
        }
        return lfd_open_virtual(proc_ref.pid, norm.as_bytes(), flags, LfdContext::default(), &[], &[], &[]);
    }
    if is_virtual(norm) {
        return virtual_file(proc_ref, norm, flags, None).unwrap_or_else(|e| e);
    }
    let created = flags & O_CREAT != 0 && path_stat(proc_ref, norm, false).err() == Some(ENOENT);
    let publish = |open| {
        let number = proc_ref.descs.alloc(open, cloexec);
        if number >= 0 && created {
            file_event(norm, 256, 0);
        }
        number as i64
    };
    if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
        let effective_mode = mode & !(proc_ref.credentials.lock()[6] as u32);
        let now_ns = wall_ns();
        let node = match crate::linux_tmpfs::global().open(rel, flags, effective_mode, now_ns) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let open = Arc::new(OpenDesc {
            kind: DescKind::Tmpfs(OpenTmpfs { node, path: InlinePath::from_str(norm), dir_snap: spin::Mutex::new(None) }),
            status_flags: AtomicU32::new(flags & !O_CLOEXEC),
        });
        return publish(open);
    }

    let Ok(backend) = get_backend() else {
        return EIO;
    };
    let acc_bits = flags & O_ACCMODE;
    let access = match acc_bits {
        O_WRONLY => FileAccess::Write,
        O_RDWR => FileAccess::ReadWrite,
        _ => FileAccess::Read,
    };
    let effective_mode = mode & !(proc_ref.credentials.lock()[6] as u32);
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
    let is_dir = file.opened_is_dir().unwrap_or_else(|| backend.file_kind(&file).map_or(false, |k| k == FileKind::Directory));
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
            dir_snap: spin::Mutex::new(None),
        }),
        status_flags: AtomicU32::new(flags & !O_CLOEXEC),
    });
    publish(open)
}

fn stat_for_desc(proc_ref: &LinuxProcess, num: i32) -> Result<LinuxStat, i64> {
    stat_for_slot(proc_ref, &proc_ref.get_desc(num)?)
}

fn stat_for_slot(proc_ref: &LinuxProcess, slot: &DescSlot) -> Result<LinuxStat, i64> {
    match &slot.open.kind {
        DescKind::Socket(_)
        | DescKind::Managed
        | DescKind::VirtualDir(_)
        | DescKind::Audio(..)
        | DescKind::Event(_)
        | DescKind::Snapshot(..) => packed_stat(|out| lfd_fstat(slot.owner, slot.number, 0, out)),
        DescKind::Regular(reg) => {
            let backend = get_backend()?;
            let m = backend.metadata(&reg.file.0).map_err(map_native_err)?;
            let mut st = native_meta_to_linux_stat(m);
            proc_ref.stabilize_stat_ino(reg.path.as_str(), &mut st);
            Ok(st)
        }
        DescKind::Tmpfs(tmp) => Ok(tmp.node.stat()),
        DescKind::Path(_, st) => Ok(*st),
        DescKind::Rules(_) => Err(EINVAL),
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
    path_stat(proc_ref, norm_buf.as_str(), (at_flags & AT_SYMLINK_NOFOLLOW) == 0)
}

fn path_stat(proc_ref: &LinuxProcess, norm: &str, follow: bool) -> Result<LinuxStat, i64> {
    if is_virtual(norm) {
        return packed_stat(|out| virtual_file(proc_ref, norm, 0, Some(out)).unwrap_or_else(|e| e));
    }
    if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(norm) {
        return crate::linux_tmpfs::global().stat(rel, follow);
    }
    let backend = get_backend()?;
    let m = path_metadata_with_overlay(backend, norm, follow)?;
    let mut st = native_meta_to_linux_stat(m);
    proc_ref.stabilize_stat_ino(norm, &mut st);
    Ok(st)
}

fn virtual_dents(pid: i32, path: &str, start: usize, out: &mut [u8]) -> Result<i64, i64> {
    if path == "/dev/snd" {
        let mut used = 0;
        for (i, (name, minor)) in [(".", 0), ("..", 0)].into_iter().chain(SOUND).enumerate().skip(start) {
            let rc = lrc_dirent64(
                116 * 256 + minor,
                i as u64 + 1,
                if i < 2 { DT_DIR } else { DT_CHR },
                name.as_bytes(),
                &mut out[used..],
            );
            if rc == EINVAL && used > 0 {
                break;
            }
            used += checked(rc)? as usize;
        }
        return Ok(used as i64);
    }
    let mut ids = Vec::new();
    if matches!(path, "/proc/self/fd" | "/dev/fd" | "/proc/self/task" | "/proc/self/fdinfo") {
        let mut numbers = vec![0; MAX_THREADS];
        let n = checked(if path == "/proc/self/task" {
            lpt_list_tids(pid, &mut numbers)
        } else {
            lfd_list_fds(pid, &mut numbers)
        })?;
        ids.extend(numbers.into_iter().take(n as usize).map(|v| v as u64));
    }
    let n = checked(lrc_virtual_dents(path.as_bytes(), cpus(), &ids, start, out))?;
    if path == "/dev" && n == 0 && start > 0 && lrc_virtual_dents(b"/dev", cpus(), &[], start - 1, &mut [0; 64]) > 0 {
        return checked(lrc_dirent64(lrc_ino_hash(b"/dev/snd"), start as u64 + 1, DT_DIR, b"snd", out));
    }
    Ok(n)
}

fn sys_getdents64(proc_ref: &LinuxProcess, num: i32, dirp: u64, count: usize) -> i64 {
    if count < 24 {
        return EINVAL;
    }

    let slot = match proc_ref.get_desc(num) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let Ok(out) = user_slice_mut(dirp, count.min(4 * 1024 * 1024)) else { return EFAULT };
    let idx = slot.position() as usize;
    if let DescKind::VirtualDir(path) = &slot.open.kind {
        let n = match virtual_dents(proc_ref.pid, path, idx, out) {
            Ok(n) => n,
            Err(e) => return e,
        };
        let mut p = 0;
        let mut next = idx as u64;
        while p < n as usize {
            next = u64::from_le_bytes(out[p + 8..p + 16].try_into().unwrap());
            p += u16::from_le_bytes([out[p + 16], out[p + 17]]) as usize;
        }
        if n > 0 {
            let rc = lfd_lseek(slot.owner, slot.number, next as i64, 0);
            if rc < 0 {
                return rc;
            }
        }
        return n;
    }
    if !matches!(slot.open.kind, DescKind::Regular(_) | DescKind::Tmpfs(_)) {
        return ENOTDIR;
    }
    let mut next = idx;
    let mut used = 0;
    let mut add = |ino, ty, name: &[u8]| {
        let rc = lrc_dirent64(ino, next as u64 + 1, ty, name, &mut out[used..]);
        if rc > 0 {
            used += rc as usize;
            next += 1;
            Ok(true)
        } else if used != 0 {
            Ok(false)
        } else {
            Err(rc)
        }
    };
    if let DescKind::Tmpfs(tmp) = &slot.open.kind {
        let crate::linux_tmpfs::TmpfsNode::Dir(ref dir) = *tmp.node else {
            return ENOTDIR;
        };
        let mut snap_guard = tmp.dir_snap.lock();
        if snap_guard.is_none() {
            let raw_entries = crate::linux_tmpfs::Tmpfs::readdir(dir);
            let entries = raw_entries
                .into_iter()
                .map(|(ino, d_type, name)| DirEntrySnap { ino, d_type, name: name.into_bytes() })
                .collect();
            *snap_guard = Some(entries);
        }
        let entries = snap_guard.as_ref().unwrap();
        for e in entries.iter().skip(idx) {
            match add(e.ino, e.d_type, &e.name) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return e,
            }
        }
    }
    if let DescKind::Regular(reg) = &slot.open.kind {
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
                let Ok(backend) = get_backend() else {
                    return EIO;
                };
                let snap = match backend.snapshot_directory(&reg.file.0) {
                    Ok(s) => s,
                    Err(e) => return map_native_err(e),
                };
                let after_cached =
                    reg.file.0.opened_inode().and_then(|ino| crate::vfs_cache::get_dir(crate::file_cache::ROOT_MOUNT, ino));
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
                            entries.push(DirEntrySnap { ino: e.object.max(1), d_type, name: e.name.to_vec() });
                        }
                    }
                    *snap_guard = Some(RegularDirSnap::Fallback(entries));
                }
            }
        }
        let snap = snap_guard.as_ref().unwrap();

        match snap {
            RegularDirSnap::Cached(entries) => {
                for e in entries.iter().skip(idx) {
                    let d_type = match e.kind {
                        crate::vfs_cache::EntryKind::Regular => DT_REG,
                        crate::vfs_cache::EntryKind::Directory => DT_DIR,
                        crate::vfs_cache::EntryKind::Symlink => DT_LNK,
                    };

                    match add(u64::from(e.inode.max(1)), d_type, e.name.as_bytes()) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(e) => return e,
                    }
                }
            }
            RegularDirSnap::Fallback(entries) => {
                for e in entries.iter().skip(idx) {
                    match add(e.ino, e.d_type, &e.name) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(e) => return e,
                    }
                }
            }
        }
    }
    if used != 0 {
        let rc = lfd_lseek(slot.owner, slot.number, next as i64, 0);
        if rc < 0 {
            return rc;
        }
    }
    used as i64
}
fn read_file_exact_at(backend: &Backend, reg: &OpenRegular, offset: u64, len: usize) -> Option<Vec<u8>> {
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
        g.as_ref().filter(|e| e.path == reg.path.as_str()).map(|e| (e.environ_vaddr, e.fork_pair))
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
        let fork_v = find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"__fork")
            .or_else(|| find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"fork"));
        let raw_fork_v = find_defined_dynsym_vaddr(&dynsym, &dynstr, locs.sym_entsize as usize, b"_Fork");
        let fpair = match (fork_v, raw_fork_v) {
            (Some(fv), Some(rfv)) if fv != rfv => Some((fv, rfv)),
            _ => None,
        };
        *LIBC_SYM_CACHE.lock() =
            Some(LibcSymCacheEntry { path: reg.path.to_string_owned(), environ_vaddr: env_v, fork_pair: fpair });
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
                let backend = get_backend()?;
                let file_size = backend.metadata(&file.file.0).map(|m| m.length).map_err(map_native_err)?;
                let f_start = file_offset.saturating_add(va_lo.saturating_sub(*region_base));
                if f_start >= file_size {
                    continue;
                }
                let total = len.min(file_size - f_start);
                let mut done = 0u64;
                while done < total {
                    let take = (total - done).min(4 * 1024 * 1024) as usize;
                    let slice = read_user_slice(va_lo.saturating_add(done), take)?;
                    let res = backend.write(&file.file.0, WritePosition::At(f_start + done), slice).map_err(map_native_err)?;
                    if res.bytes == 0 {
                        break;
                    }
                    done = done.saturating_add(res.bytes as u64);
                }
            }
            SharedBacking::MemFd { memfd, file_offset, .. } => {
                let start = file_offset.saturating_add(va_lo.saturating_sub(*region_base)) as usize;
                checked(lfd_memfd_flush(memfd.owner, memfd.id, start, read_user_slice(*va_lo, len as usize)?))?;
            }
            SharedBacking::Tmpfs { file, file_offset, .. } => {
                let file_len = file.len();
                let f_start = file_offset.saturating_add(va_lo.saturating_sub(*region_base));
                if f_start >= file_len {
                    continue;
                }
                let total = len.min(file_len - f_start) as usize;
                let slice = read_user_slice(*va_lo, total)?;
                let now_ns = wall_ns();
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
    vm.record_map(LvmMap {
        addr: base,
        len: mapping.len,
        id: region_id(),
        flags: MAP_PRIVATE | MAP_FIXED_NOREPLACE,
        kind: 4,
        object: base,
        prot: PROT_READ,
        file_len: mapping.len,
        offset: 0,
    })
    .ok()?;
    vm.shared_ro_regions.push((base, end, mapping));

    Some(base as i64)
}

fn try_shared_ro_mmap(env: &HostEnv, proc_ref: &LinuxProcess, reg: &OpenRegular, offset: u64, aligned_len: u64) -> Option<i64> {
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
        let sf_key =
            SharedFileKey { ino: key.ino, file_len: key.file_len, mtime_sec: key.mtime_sec, mtime_nsec: key.mtime_nsec };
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

    let align = if aligned_len >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { PAGE_BYTES };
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
    let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);
    if env.host.protect_reserved_masked(&mut region.res, 0, aligned_len, ReservationAccess::ReadOnly, local_mask).is_err() {
        retire_region(env, region);
        return None;
    }

    let mapping = Arc::new(SharedRoMapping { base, len: aligned_len, res: spin::Mutex::new(Some(region.res)) });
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
                    let stale: Vec<SharedRoKey> =
                        map.iter().filter_map(|(&k, v)| (Arc::strong_count(v) == 1).then_some(k)).collect();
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
    let key =
        SharedRoKey { ino: file.ino | (1u64 << 63), file_len, mtime_sec: cgen as i64, mtime_nsec: 0, offset, aligned_len };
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
    let align = if aligned_len >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { PAGE_BYTES };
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
    let local_mask = crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX);
    if env.host.protect_reserved_masked(&mut region.res, 0, aligned_len, ReservationAccess::ReadOnly, local_mask).is_err() {
        retire_region(env, region);
        return None;
    }
    let mapping = Arc::new(SharedRoMapping { base, len: aligned_len, res: spin::Mutex::new(Some(region.res)) });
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
                    let stale: Vec<SharedRoKey> =
                        map.iter().filter_map(|(&k, v)| (Arc::strong_count(v) == 1).then_some(k)).collect();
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
fn remap(proc: &LinuxProcess, addr: u64, old: u64, size: u64, flags: u32, dest: u64) -> Result<i64, i64> {
    let env = host_env()?;
    let vm_arc = proc.current_vm();
    let mut vm = vm_arc.write();
    let id = vm.id;
    let before = align_up(old, PAGE_BYTES).ok_or(EINVAL)?;
    let len = align_up(size, PAGE_BYTES).ok_or(ENOMEM)?;
    if len == 0 || before == 0 || flags > 3 || addr % PAGE_BYTES != 0 {
        return Err(EINVAL);
    }
    let mut source = LvmRun::default();
    checked(lvm_find(id, addr, &mut source)).map_err(|_| EFAULT)?;
    let fixed = flags & 2 != 0;
    let new_id = region_id();
    if !fixed && len <= before {
        let edit = VmEdit::begin(id, lvm_mremap(id, addr, old, size, flags, dest, new_id))?;
        let detached = if before > len { vm.unmap_detach(env, addr + len, before - len)? } else { Vec::new() };
        edit.accept()?;
        drop(vm);
        retire_regions_deferred(env, detached);
        return Ok(addr as i64);
    }
    if fixed && flags & MREMAP_MAYMOVE == 0 {
        return Err(EINVAL);
    }
    let grow = flags & MREMAP_MAYMOVE == 0;
    let base = if grow { addr.checked_add(before).ok_or(EINVAL)? } else { dest };
    let bytes = if grow { len - before } else { len };
    let index = vm.map_new_region_opts(
        env,
        base,
        bytes,
        PROT_READ | PROT_WRITE,
        grow || fixed,
        source.huge,
        source.kind == 0,
        true,
        false,
    )?;
    let va = vm.regions[index].base;
    let target = if grow { addr } else { va };
    let mut apply = || {
        let planned = checked(lvm_mremap(id, addr, old, size, if grow { 0 } else { 3 }, target, new_id))?;
        let edit = VmEdit(id);
        if planned as u64 != target {
            return Err(ENOMEM);
        }
        if !grow {
            let count = old.min(size);
            if source.kind != 0 {
                vm.ensure_lazy_committed(env, addr, count)?;
            }
            for (lo, hi) in vm.collect_committed_subranges(addr, count) {
                write_user_bytes(va + (lo - addr), read_user_slice(lo, (hi - lo) as usize)?)?;
            }
            if let Some(i) = vm.find_containing_idx(addr, before) {
                vm.regions[index].shared_backing = vm.regions[i].shared_backing.clone();
            }
        }
        if source.prot != PROT_READ | PROT_WRITE {
            vm.protect(env, va, bytes, source.prot)?;
        }
        let detached = if grow { Vec::new() } else { vm.unmap_detach(env, addr, before)? };
        edit.accept()?;
        Ok(detached)
    };
    let (rc, detached) = match apply() {
        Ok(retired) => (Ok(target as i64), retired),
        Err(e) => (Err(e), vm.unmap_detach(env, va, bytes).unwrap_or_default()),
    };
    drop(vm);
    retire_regions_deferred(env, detached);
    rc
}

fn sys_mmap(proc_ref: &LinuxProcess, addr: u64, length: u64, prot: u32, flags: u32, num: i32, offset: u64) -> i64 {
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
    if prot > 7 || !matches!(flags & 3, MAP_PRIVATE | MAP_SHARED) {
        return EINVAL;
    }
    if !anon && offset.checked_add(aligned_len).is_none() {
        return EOVERFLOW;
    }

    enum MmapBacking {
        None,
        Regular(Arc<OpenDesc>),
        Tmpfs(Arc<crate::linux_tmpfs::TmpfsFile>),
        MemFd(Arc<MemMapping>),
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
            DescKind::Managed if slot.kind == 10 => {
                let id = lfd_memfd_map(slot.owner, slot.number, flags & MAP_SHARED != 0 && prot & PROT_WRITE != 0);
                if id < 0 {
                    return id;
                }
                MmapBacking::MemFd(Arc::new(MemMapping {
                    identity: slot.identity,
                    owner: slot.owner,
                    id,
                    _lease: slot.lease.clone(),
                }))
            }
            _ => return ENODEV,
        };
        (b, st_flags)
    } else {
        (MmapBacking::None, 0)
    };

    // Stage 2/4c: cross-process zero-copy RO file mapping cache in SAS (ext4 + tmpfs .rmeta/.rlib).
    if !fixed && !anon && prot == PROT_READ && ((flags & MAP_SHARED) == 0 || (open_status_flags & O_ACCMODE) == O_RDONLY) {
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
    let shared_file: Option<Arc<SharedFileBacking>> =
        if !anon && (flags & MAP_SHARED) == 0 && prot != PROT_NONE && is_supported() {
            match &backing {
                MmapBacking::Regular(desc) => {
                    if let Some(reg) = desc.as_regular() {
                        if reg.read_only {
                            let cached = reg.shared_file.lock().clone();
                            if let Some(opt) = cached {
                                opt
                            } else if let Ok(backend) = get_backend() {
                                let loaded = backend.metadata(&reg.file.0).ok().and_then(|meta| {
                                    get_or_load_shared_file_backing(env, backend, reg.path.as_str(), &reg.file.0, &meta)
                                });
                                *reg.shared_file.lock() = Some(loaded.clone());
                                loaded
                            } else {
                                None
                            }
                        } else if let Ok(backend) = get_backend() {
                            backend.metadata(&reg.file.0).ok().and_then(|meta| {
                                get_or_load_shared_file_backing(env, backend, reg.path.as_str(), &reg.file.0, &meta)
                            })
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
    let shared_writable: Option<SharedBacking> = if !anon && (flags & MAP_SHARED) != 0 && (prot & PROT_WRITE) != 0 {
        match &backing {
            MmapBacking::Regular(r) => {
                Some(SharedBacking::Regular { file: r.clone(), file_offset: offset, mapped_len: length })
            }
            MmapBacking::Tmpfs(f) => Some(SharedBacking::Tmpfs { file: f.clone(), file_offset: offset, mapped_len: length }),
            MmapBacking::MemFd(m) => Some(SharedBacking::MemFd { memfd: m.clone(), file_offset: offset, mapped_len: length }),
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
        if fixed {
            // Validate the entire target before replacing any existing pages.
            let probe = LvmMap { addr, len: length, id: region_id(), flags: flags | MAP_ANONYMOUS, prot, ..Default::default() };
            match VmEdit::begin(vm.id, lvm_mmap(vm.id, probe)) {
                Ok(edit) => drop(edit),
                Err(e) => return e,
            }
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
                    let any_committed = region.committed.iter().any(|&(cs, ce)| ce > off && cs < off + aligned_len);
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
                                .protect_reserved_dynamic(
                                    &mut region.res,
                                    off,
                                    aligned_len,
                                    ReservationAccess::ReadWrite,
                                    &used_cpus,
                                )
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
                    let any_committed = region.committed.iter().any(|&(cs, ce)| ce > off && cs < off + aligned_len);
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
                            let freed = vm.drain_va_caches(env).saturating_add(reclaim_memory_on_pressure(env));
                            let region = &mut vm.regions[idx];
                            if freed == 0
                                || region.ensure_committed_mode(env, off, aligned_len, allow_huge, zero_before).is_err()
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
                            .protect_reserved_dynamic(
                                &mut region.res,
                                off,
                                aligned_len,
                                ReservationAccess::ReadWrite,
                                &used_cpus,
                            )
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
                        let any_committed = region.committed.iter().any(|&(cs, ce)| ce > off && cs < off + aligned_len);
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
        } else if let MmapBacking::MemFd(m) = &backing
            && flags & MAP_SHARED != 0
            && prot != PROT_NONE
            && prot & PROT_EXEC == 0
        {
            drop(vm);
            let Ok(res) = env.host.reserve_owned(aligned_len, PAGE_BYTES) else {
                return ENOMEM;
            };
            let mut region = VmRegion::new(res, false);
            match m.share(env, &mut region, offset, prot) {
                Ok(true) => skip_backing_read = true,
                Ok(false) => {
                    if let Err(e) = region.ensure_committed_mode(env, 0, aligned_len, false, true) {
                        retire_region(env, region);
                        return e;
                    }
                }
                Err(e) => {
                    retire_region(env, region);
                    return e;
                }
            }
            region.shared_backing = shared_writable;
            let base = region.base;
            vm_arc.write().regions.push(region);
            base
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
                    let align = if allow_huge && aligned_len >= HUGEPAGE_BYTES { HUGEPAGE_BYTES } else { PAGE_BYTES };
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
                            let freed = vm_arc.write().drain_va_caches(env).saturating_add(reclaim_memory_on_pressure(env));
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
    let (kind, object, file_len) = match &backing {
        MmapBacking::None => (0, 0, 0),
        MmapBacking::MemFd(m) => (3, m.id as u64, stat_for_desc(proc_ref, num).map_or(0, |s| s.st_size.max(0) as u64)),
        _ if shared_file.is_some() && skip_backing_read => {
            (5, regular_ino.unwrap_or(1), shared_file.as_ref().unwrap().file_len)
        }
        MmapBacking::Regular(_) => {
            (1, regular_ino.unwrap_or(1), stat_for_desc(proc_ref, num).map_or(0, |s| s.st_size.max(0) as u64))
        }
        MmapBacking::Tmpfs(f) => (if skip_backing_read { 6 } else { 2 }, regular_ino.unwrap_or(1), f.len()),
    };
    let map = LvmMap { addr: mapped_va, len: length, id: region_id(), flags, kind, object, prot, offset, file_len };
    {
        let mut vm = vm_arc.write();
        if let Err(e) = vm.record_map(map) {
            if !fixed {
                let _ = vm.unmap(env, mapped_va, aligned_len);
            }
            return e;
        }
    }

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
                    let Ok(backend) = get_backend() else {
                        return EIO;
                    };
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
                let dst = match user_slice_mut(mapped_va, aligned_len as usize) {
                    Ok(d) => d,
                    Err(e) => return e,
                };
                let n = lfd_memfd_fill(mf.owner, mf.id, offset as usize, dst);
                if n < 0 {
                    let mut vm = vm_arc.write();
                    let id = vm.id;
                    if let Ok(edit) = VmEdit::begin(id, lvm_munmap(id, mapped_va, aligned_len)) {
                        if vm.unmap(env, mapped_va, aligned_len).is_ok() {
                            let _ = edit.accept();
                        }
                    }
                    return n;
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
                    if f_va >= mapped_va && f_va.saturating_add(16) <= mapped_va.saturating_add(aligned_len) =>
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
                let patch_va = if head == [0xf3, 0x0f, 0x1e, 0xfa] { f_va + 4 } else { f_va };
                if let Ok(rel) = i32::try_from((rf_va as i64).wrapping_sub(patch_va as i64 + 5)) {
                    let page_va = align_down(patch_va, PAGE_BYTES);
                    let page_span = if align_down(patch_va + 4, PAGE_BYTES) != page_va { 2 * PAGE_BYTES } else { PAGE_BYTES };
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

struct CloneChildJob {
    proc_arc: Arc<LinuxProcess>,
    frame: LinuxSyscallFrame,
    tid: i32,
}

struct PooledLinuxWorker {
    job: spin::Mutex<Option<CloneChildJob>>,
    token: WaitToken,
    stop: AtomicBool,
}

static WORKERS: spin::Mutex<BTreeMap<u64, Arc<PooledLinuxWorker>>> = spin::Mutex::new(BTreeMap::new());

fn drain_linux_worker_pool() {
    lpt_worker_drain();
    let workers: Vec<_> = WORKERS.lock().values().cloned().collect();
    for worker in workers {
        worker.stop.store(true, Ordering::Release);
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.wake(&worker.token, true);
        }
    }
    while !WORKERS.lock().is_empty() {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        }
    }
}

fn retire_linux_thread(proc: &LinuxProcess, tid: i32, code: i32) {
    POLICIES.lock().remove(&tid);
    let last = lpt_retire(tid, code);
    if last <= 0 {
        return;
    }
    if last == 2 {
        if let Ok(env) = host_env() {
            let vm = proc.current_vm();
            let flushes = vm.read().collect_shared_flushes(0, u64::MAX);
            let _ = flush_shared_ranges(&flushes);
            vm.write().retire_all(env);
        }
    }
    unlock(proc.pid as u64, true, None);
    drain_console(proc.pid, true);
    proc.descs.release();
    let parent = {
        let mut map = PROCESSES.lock();
        let parent = lpt_complete(proc.pid) as i32;
        proc.exited.store(true, Ordering::Release);
        if proc.pid != proc.launch_pid {
            map.remove(&proc.pid);
        }
        map.get(&parent).cloned()
    };
    for_events(|_, event| {
        if let Event::Process(state, target) = event
            && core::ptr::eq(target.as_ptr(), proc)
        {
            lrc_pidfd_event(state, target.as_ptr() as u64, 1, proc.exit_code.load(Ordering::Acquire) as u32);
        }
    });
    notify_io();
    proc.signal_vfork_done();
    if let Some(p) = parent {
        signal_event(p.pid, 17, proc.pid);
        p.wake_child_waiters();
    }
    deliver_wakes();
}

fn detach_thread(proc: &LinuxProcess, tid: i32, slot: Option<usize>, code: i32) {
    let mut output = [0; 3];
    let rc = lpt_detach(tid, &mut output);
    debug_assert_eq!(rc, 0);
    if let Some(i) = slot {
        free_thread_slot(i);
    }
    if output[0] != 0 {
        let _ = user_atomic_u32_store(output[0], 0);
        futex_wake_addr(output[0]);
    }
    retire_linux_thread(proc, tid, code);
}

fn execute_clone_child_job(job: CloneChildJob) {
    let mut info = [0; 18];
    if lpt_thread_info(job.tid, &mut info) != 0 || lpt_exiting(job.tid, &mut []) != 0 {
        detach_thread(&job.proc_arc, job.tid, None, 0);
        return;
    }
    let Some(slot_idx) = alloc_thread_slot(&job.proc_arc, job.proc_arc.pid, job.tid, info[2], info[5], info[6], info[7]) else {
        detach_thread(&job.proc_arc, job.tid, None, 127);
        return;
    };
    set_scheduler_vm_mask(Some(job.proc_arc.current_vm().read().used_cpus.clone()));
    // SAFETY: clone inherited the caller's validated instruction and stack pointers.
    let code = unsafe { enter_clone_child(&job.frame, info[2], &THREAD_SLOTS[slot_idx].enter_rsp) };
    set_scheduler_vm_mask(None);
    detach_thread(&job.proc_arc, job.tid, Some(slot_idx), code);
}

fn linux_clone_thread_entry(arg: usize) {
    let id = arg as u64;
    let worker = WORKERS.lock()[&id].clone();
    loop {
        let next = worker.job.lock().take();
        if let Some(job) = next {
            let claimed = lpt_worker_claim(id, 0, 0);
            debug_assert_eq!(claimed, job.tid as i64);
            execute_clone_child_job(job);
            if lpt_worker_idle(id, true) != 1 {
                break;
            }
        } else if worker.stop.load(Ordering::Acquire) {
            break;
        } else if let Ok(home) = crate::browser_smp::homes().current() {
            let _ = home.wait(&worker.token, None, &mut || worker.job.lock().is_none() && !worker.stop.load(Ordering::Acquire));
        }
    }
    lpt_worker_leave(id);
    WORKERS.lock().remove(&id);
}

fn reserve_linux_worker(id: u64, fresh: bool) -> Result<Arc<PooledLinuxWorker>, i64> {
    if !fresh {
        return WORKERS.lock().get(&id).cloned().ok_or(EAGAIN);
    }
    let worker = Arc::new(PooledLinuxWorker {
        job: spin::Mutex::new(None),
        token: WaitToken::new().map_err(|_| EAGAIN)?,
        stop: AtomicBool::new(false),
    });
    WORKERS.lock().insert(id, worker.clone());
    if crate::native_threads::spawn_migratable(
        linux_allowed_mask(),
        LINUX_KERNEL_THREAD_STACK_BYTES,
        linux_clone_thread_entry,
        id as usize,
    )
    .is_err()
    {
        WORKERS.lock().remove(&id);
        return Err(EAGAIN);
    }
    Ok(worker)
}

fn spawn(parent: &Arc<LinuxProcess>, slot: Option<usize>, frame: &LinuxSyscallFrame) -> Result<i64, i64> {
    let caller = slot_tid(slot);
    let mut args = [0; 11];
    let size = frame.rsi as usize;
    if frame.rax == SYS_CLONE3 {
        for (i, w) in args.iter_mut().take(size / 8).enumerate() {
            *w = read_user_pod(frame.rdi.checked_add(i as u64 * 8).ok_or(EFAULT)?)?;
        }
    } else {
        args[..5].copy_from_slice(&[frame.rdi, frame.rsi, frame.rdx, frame.r10, frame.r8]);
    }
    let mut plan = [0; 12];
    let tid = checked(lpt_clone_prepare(caller, CURRENT_ELF_MACHINE, frame.rax, &args, size, frame.rsp, &mut plan))? as i32;
    let thread = plan[11] & CLONE_THREAD != 0;
    let vm = parent.current_vm();
    let mut saved = Vec::new();
    let mut pairs = Vec::new();
    let mut spans = Vec::new();
    let mut prepare = || {
        let child = if thread {
            parent.clone()
        } else {
            let child = Arc::new(LinuxProcess::new(
                tid,
                parent.launch_pid,
                parent.exe_path.lock().clone(),
                parent.cmdline.lock().clone(),
                parent.cwd.read().clone(),
                vm.clone(),
                parent.descs.clone_table(tid, plan[5] != 0)?,
            ));
            *child.credentials.lock() = *parent.credentials.lock();
            *child.auxv.lock() = parent.auxv.lock().clone();
            *child.vfork_waiter.lock() = Some(Arc::new(WaitToken::new().map_err(|_| EAGAIN)?));
            for (addr, len) in [(plan[7], plan[8] as usize), (plan[4], 4), (plan[9], 32)] {
                if addr != 0 && len != 0 {
                    let bytes = read_user_slice(addr, len)?;
                    spans.push((addr, saved.len(), len));
                    saved.extend_from_slice(bytes);
                }
            }
            if plan[6] != 0 {
                for &addr in parent.environ_addrs.lock().iter() {
                    if let Ok(value) = read_user_pod::<u64>(addr) {
                        pairs.extend([addr, value]);
                    }
                }
            }
            checked(lpt_vfork_save(tid, &saved, &pairs))?;
            child.env_words.store(pairs.len(), Ordering::Release);
            child
        };
        let bounds = vm.read().exact_stack_bounds(plan[2], if thread { 2 * 1024 * 1024 } else { 65536 });
        let outputs = [(plan[3], if plan[3] == 0 { 0 } else { 4 }), (plan[4], if plan[4] == 0 { 0 } else { 4 })];
        let pin = pin_outputs(parent, &vm, &outputs)?;
        let worker = reserve_linux_worker(plan[0], plan[1] != 0)?;
        Ok::<_, i64>((child, bounds, worker, pin))
    };
    let (child, (lo, hi), worker, pin) = match prepare() {
        Ok(v) => v,
        Err(e) => {
            lpt_clone_commit(tid, false, e, 0, 0);
            return Err(e);
        }
    };
    {
        let mut policies = POLICIES.lock();
        checked(lpt_clone_commit(tid, true, 0, lo, hi))?;
        if let Some(policy) = policies.get(&caller).cloned() {
            policies.insert(tid, policy);
        }
    }
    if !thread && parent.seccomp_active.load(Ordering::Acquire) {
        child.seccomp_active.store(true, Ordering::Release);
    }
    for &addr in &plan[3..5] {
        if addr != 0 {
            let _ = write_user_pod(addr, tid);
        }
    }
    drop(pin);
    let child_frame = LinuxSyscallFrame {
        rsp: if plan[2] == 0 { frame.rsp } else { plan[2] },
        rax: if CURRENT_ELF_MACHINE == 183 { frame.rax } else { 0 },
        ..*frame
    };
    let waiter = child.vfork_waiter.lock().clone();
    if !thread {
        PROCESSES.lock().insert(tid, child.clone());
        if let Some(i) = slot {
            let s = &THREAD_SLOTS[i];
            s.paused.store(true, Ordering::Release);
            crate::arch::linux_syscall::invalidate_fast_cache(
                s.fs_base.load(Ordering::Acquire),
                s.user_stack_lo.load(Ordering::Acquire),
            );
        }
    }
    checked(lpt_clone_publish(tid))?;
    *worker.job.lock() = Some(CloneChildJob { proc_arc: child.clone(), frame: child_frame, tid });
    if let Ok(home) = crate::browser_smp::homes().current() {
        home.wake_fork(&worker.token);
    }
    if thread {
        return Ok(tid as i64);
    }
    while !child.vfork_done.load(Ordering::Acquire) {
        if let (Ok(home), Some(tok)) = (crate::browser_smp::homes().current(), &waiter) {
            let _ = home.wait(tok, None, &mut || !child.vfork_done.load(Ordering::Acquire));
        }
    }
    let restored = lpt_vfork_restore(caller, tid, &mut saved, &mut pairs);
    if restored >= 0 {
        for pair in pairs.chunks_exact(2) {
            let _ = write_user_pod(pair[0], pair[1]);
        }
        for (addr, at, len) in spans {
            let _ = write_user_bytes(addr, &saved[at..at + len]);
        }
    }
    if let Some(i) = slot {
        THREAD_SLOTS[i].paused.store(false, Ordering::Release);
    }
    let resumed = lpt_vfork_resume(caller, tid);
    checked(restored)?;
    checked(resumed)
}

fn canonicalize_exe_path(backend: &Backend, raw: &str) -> String {
    let mut cur = String::from(raw);
    let mut links = Vec::new();
    let mut bytes = vec![0; 4096];
    for _ in 0..40 {
        let target = if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&cur) {
            let Ok(link) = crate::linux_tmpfs::global().readlink(rel) else { break };
            link.into_bytes()
        } else {
            let n = match backend.readlink(cur.as_bytes(), &mut bytes) {
                Ok(n) => n,
                Err(NativeError::Missing) => {
                    let Some(alt) = overlay_fallback(&cur) else { break };
                    let Ok(n) = backend.readlink(alt.as_bytes(), &mut bytes) else { break };
                    n
                }
                _ => break,
            };
            bytes[..n].to_vec()
        };
        links.extend_from_slice(cur.as_bytes());
        links.push(0);
        links.extend_from_slice(&target);
        links.push(0);
        let Ok(next) = path_bytes(|buf| lrc_resolve(b"/", b"/", AT_FDCWD, b"", raw.as_bytes(), &links, true, buf)) else {
            break;
        };
        cur = next.into_string();
    }
    cur
}

fn sys_execve(tid: i32, exec_slot: Option<usize>, proc_ref: &Arc<LinuxProcess>, frame: &mut LinuxSyscallFrame) -> i64 {
    let Ok(env) = host_env() else { return ENOMEM };
    let Ok(backend) = get_backend() else {
        return EIO;
    };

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

    if let Err(e) = fs_check(proc_ref, tid, &exe_path, 1) {
        return e;
    }
    // Immediately restore parent's `*__environ` BEFORE the slow ELF/stack load so
    // sibling threads in a multi-threaded parent (`cargo`) never observe the child's
    // temporary `*__environ = envp` during `prepare_fresh_vm_for_exec`. If loading
    // fails (e.g. `ENOENT` during `execvp` PATH search), restore child's values.
    let mut envp = envp;
    wayland::environment(&mut envp);
    let rc = lpt_exec_begin(tid);
    if rc < 0 {
        return rc;
    }
    let mut words = vec![0; proc_ref.env_words.load(Ordering::Acquire)];
    let count = lpt_exec_environ(tid, &mut words);
    if count < 0 {
        return lpt_exec_finish(tid, count, 0, 0, 0, 0);
    }
    let saved_parent_env: Vec<_> = words[..count as usize].chunks_exact(2).map(|p| (p[0], p[1])).collect();
    let child_env_snapshot: Vec<(u64, u64)> = if !saved_parent_env.is_empty() {
        let snap: Vec<(u64, u64)> =
            saved_parent_env.iter().filter_map(|&(addr, _)| read_user_pod::<u64>(addr).ok().map(|v| (addr, v))).collect();
        for &(addr, old_val) in &saved_parent_env {
            let _ = write_user_pod::<u64>(addr, old_val);
        }
        snap
    } else {
        Vec::new()
    };

    let cmdline = match arguments(&exe_path, &argv, false) {
        Ok(v) => v,
        Err(e) => return lpt_exec_finish(tid, e, 0, 0, 0, 0),
    };
    // Dynamic Linux-style kernel heap growth on heavy concurrent workloads:
    // no spinlocks are held here and local IRQs are unmasked.
    let heap_free = crate::HEAP.capacity_bytes().saturating_sub(crate::HEAP.used_bytes());
    if heap_free < 128 * 1024 * 1024 {
        if crate::heap_growth::ensure_bytes(env.frames, 128 * 1024 * 1024).is_err() {
            let _ = crate::heap_growth::ensure_bytes(env.frames, 32 * 1024 * 1024);
        }
    }
    let prev_vm_mask = proc_ref.current_vm().read().used_cpus.clone();
    let ids = *proc_ref.credentials.lock();
    let (mut new_vm, new_entry, new_sp, s_lo, s_hi, auxv) =
        match prepare_fresh_vm_for_exec(env, backend, &exe_path, &cmdline, &envp, ids) {
            Ok(v) => v,
            Err(e) => {
                set_scheduler_vm_mask(Some(prev_vm_mask));
                for &(addr, cur_val) in &child_env_snapshot {
                    let _ = write_user_pod::<u64>(addr, cur_val);
                }
                return lpt_exec_finish(tid, e, 0, 0, 0, 0);
            }
        };
    if let Err(e) = flush_socket_files(proc_ref, &[]).and_then(|_| proc_ref.descs.exec()) {
        set_scheduler_vm_mask(Some(prev_vm_mask));
        new_vm.retire_all(env);
        for &(addr, cur_val) in &child_env_snapshot {
            let _ = write_user_pod::<u64>(addr, cur_val);
        }
        return lpt_exec_finish(tid, e, 0, 0, 0, 0);
    }
    *proc_ref.auxv.lock() = auxv;
    proc_ref.env_words.store(0, Ordering::Release);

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
    proc_ref
        .used_cpus
        .store(crate::arch::runtime::current_cpu_index().map(|c| 1u64 << c).unwrap_or(u64::MAX), Ordering::Release);

    *proc_ref.exe_path.lock() = canonicalize_exe_path(backend, &exe_path);
    *proc_ref.cmdline.lock() = cmdline;
    proc_ref.environ_addrs.lock().clear();
    *proc_ref.libc_fork_redirect.lock() = None;

    // Look up current thread slot BEFORE zeroing FS_BASE so we always update THIS thread's slot!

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

    lpt_exec_finish(tid, 0, new_entry, s_lo, s_hi, proc_ref.used_cpus.load(Ordering::Acquire));
    proc_ref.signal_vfork_done();

    // SAFETY: all fields are integers. The register array covers the full x86 frame.
    *frame = unsafe {
        if CURRENT_ELF_MACHINE == 183 {
            LinuxSyscallFrame {
                rcx: new_entry,
                rsp: new_sp,
                r11: 4, // EL1t, IRQs enabled
                ..core::mem::zeroed()
            }
        } else {
            let mut regs = [0; FRAME_WORDS];
            let rc = lpt_exec_frame(new_entry, new_sp, &mut regs);
            if rc != 0 {
                return rc;
            }
            core::mem::transmute::<FrameWords, LinuxSyscallFrame>(regs)
        }
    };
    0
}

fn sys_wait4(
    proc: &LinuxProcess,
    cur_slot: Option<usize>,
    target: i32,
    options: u32,
    out: u64,
    usage: u64,
    waitid: bool,
) -> Result<i64, i64> {
    let output_len = if out == 0 {
        0
    } else if waitid {
        128
    } else {
        size_of::<i32>()
    };
    let usage_len = if usage == 0 { 0 } else { size_of::<LinuxRusage>() };
    let vm = proc.current_vm();
    loop {
        let seq = proc.child_exit_seq.load(Ordering::SeqCst);
        let pin = pin_outputs(proc, &vm, &[(out, output_len), (usage, usage_len)])?;
        let tid = slot_tid(cur_slot);
        let mut status = [0; 128];
        let mut rusage = [0; 144];
        let rc = if waitid {
            lpt_waitid(tid, u32::from(target > 0), target, options | 4, &mut status, &mut rusage)
        } else {
            lpt_wait4(tid, target, options, &mut status, &mut rusage)
        };
        if rc >= 0 {
            if output_len != 0 && (waitid || rc > 0) {
                write_user_bytes(out, &status[..output_len])?;
            }
            if usage_len != 0 && (rc > 0 || (waitid && status[0] != 0)) {
                write_user_bytes(usage, &rusage)?;
            }
            let reaped = if waitid && options & 0x01000000 == 0 {
                u32::from_le_bytes(status[16..20].try_into().unwrap()) as u64
            } else if !waitid {
                rc as u64
            } else {
                0
            };
            if reaped != 0 {
                for_events(|_, e| {
                    if let Event::Process(state, _) = e
                        && state[0] == reaped
                    {
                        let generation = state[1];
                        lrc_pidfd_event(state, generation, 2, 0);
                    }
                });
            }
            return Ok(rc);
        }
        drop(pin);
        if rc != EAGAIN {
            return Err(rc);
        }
        let (Ok(home), Ok(tok)) = (crate::browser_smp::homes().current(), WaitToken::new()) else {
            core::hint::spin_loop();
            continue;
        };
        let tok = Arc::new(tok);
        {
            let mut waiters = proc.child_exit_waiters.lock();
            if proc.child_exit_seq.load(Ordering::SeqCst) != seq {
                continue;
            }
            waiters.push(tok.clone());
        }
        let _wg = register_slot_wait_token(cur_slot, &tok);
        let _ = home.wait(&tok, None, &mut || {
            proc.child_exit_seq.load(Ordering::SeqCst) == seq
                && !proc.exiting.load(Ordering::Acquire)
                && !is_thread_intr(cur_slot)
        });
        proc.child_exit_waiters.lock().retain(|t| !Arc::ptr_eq(t, &tok));
    }
}

fn timespec_ns(ts: LinuxTimespec) -> Result<u64, i64> {
    if ts.tv_sec < 0 || !(0..1_000_000_000).contains(&ts.tv_nsec) {
        return Err(EINVAL);
    }
    (ts.tv_sec as u64).checked_mul(1_000_000_000).and_then(|ns| ns.checked_add(ts.tv_nsec as u64)).ok_or(EOVERFLOW)
}

fn ns_to_timespec(ns: u64) -> LinuxTimespec {
    LinuxTimespec { tv_sec: (ns / 1_000_000_000) as i64, tv_nsec: (ns % 1_000_000_000) as i64 }
}
fn process_info(pid: i32) -> [u64; 12] {
    let mut info = [0; 12];
    lpt_process_info(pid, &mut info);
    info
}

fn process_control(proc: &LinuxProcess, tid: i32, nr: u64, a: u64, b: u64, c: u64, d: u64) -> Result<i64, i64> {
    match nr {
        SYS_RT_SIGACTION => {
            let input = if b != 0 { read_user_pod::<[u64; 4]>(b)? } else { [0; 4] };
            let mut old = [0; 4];
            checked(lpt_sigaction(tid, a as u32, b != 0, &input, &mut old))?;
            if c != 0 {
                let mut bytes = [0; 32];
                checked(lrc_sigaction(old[0], old[1], old[2], old[3], &mut bytes))?;
                write_user_bytes(c, &bytes)?;
            }
        }
        SYS_RT_SIGPROCMASK => {
            let input = if b != 0 { read_user_pod::<u64>(b)? } else { 0 };
            let mut old = [0];
            checked(lpt_sigprocmask(tid, a as i32, b != 0, &[input], &mut old))?;
            if c != 0 {
                write_user_pod(c, old)?;
            }
        }
        SYS_SYSINFO => {
            let mut out = [0; 14];
            checked(lpt_sysinfo(now_monotonic_ns(host_env()?) / 1_000_000_000, &mut out))?;
            let mut bytes = [0; 112];
            checked(lrc_sysinfo(out[0], &out[1..4], out[4], out[5], out[10] as u32, &mut bytes))?;
            write_user_bytes(a, &bytes)?;
        }
        SYS_SETRLIMIT | SYS_GETRLIMIT | SYS_PRLIMIT64 => {
            let (resource, input, old) = match nr {
                SYS_SETRLIMIT => (a, b, 0),
                SYS_GETRLIMIT => (a, 0, b),
                _ if a == 0 || a as i32 == proc.pid => (b, c, d),
                _ => return Err(ESRCH),
            };
            let pair = if input != 0 { Some(read_user_pod::<[u64; 2]>(input)?) } else { None };
            let mut prev = [0; 2];
            checked(lrc_prlimit(&mut *proc.credentials.lock(), resource as u32, pair.as_slice().as_flattened(), &mut prev))?;
            if old != 0 {
                write_user_pod(old, prev)?;
            }
        }
        SYS_PRCTL => {
            let mut buf = [0; 16];
            if !matches!(a, 1..=4 | PR_SET_NAME | PR_GET_NAME | 38 | 39) {
                return Ok(lpt_prctl(a, &mut buf));
            }
            if a == PR_SET_NAME {
                for (i, byte) in buf[..15].iter_mut().enumerate() {
                    *byte = read_user_pod(b.checked_add(i as u64).ok_or(EFAULT)?)?;
                    if *byte == 0 {
                        break;
                    }
                }
            }
            let rc = if matches!(a, 3 | 4) {
                checked(lrc_prctl(&mut *proc.credentials.lock(), a as u32, b, &mut buf))?
            } else {
                let rc = checked(lpt_prctl_task(tid, a, b, &mut buf))?;
                if a == PR_SET_NAME && tid == proc.pid {
                    checked(lrc_prctl(&mut *proc.credentials.lock(), a as u32, b, &mut buf))?;
                }
                rc
            };
            match a {
                2 => write_user_bytes(b, &buf[..4])?,
                PR_GET_NAME => write_user_bytes(b, &buf)?,
                _ => {}
            }
            return Ok(rc);
        }
        _ => {
            let mut out = [0; 18];
            checked(lpt_control(tid, nr, a, b, &mut out))?;
            if nr == SYS_SIGALTSTACK {
                if b != 0 {
                    let mut buf = [0; 24];
                    checked(lrc_sigaltstack(out[0], out[1] as u32, out[2], &mut buf))?;
                    write_user_bytes(b, &buf)?;
                }
            } else {
                let mut buf = [0; 144];
                checked(lrc_rusage(
                    out[0] * 1_000_000_000 + out[1] * 1000,
                    out[2] * 1_000_000_000 + out[3] * 1000,
                    &out[4..],
                    &mut buf,
                ))?;
                write_user_bytes(b, &buf)?;
            }
        }
    }
    Ok(0)
}
fn statfs(proc: &LinuxProcess, nr: u64, arg: u64, dst: u64) -> Result<i64, i64> {
    let mut buf = [0; 120];
    let magic = |path: &str| match lrc_path_kind(path.as_bytes()) {
        1 => 0x9fa0,
        2 => 0x62656572,
        3 | 4 => 0x01021994,
        _ => 0xef53,
    };
    let fs = if nr == SYS_STATFS {
        let path = proc.resolve_path_buf(AT_FDCWD, read_user_cstr_buf(arg, 4096)?)?;
        magic(path.as_str())
    } else {
        let slot = proc.get_desc(arg as i32)?;
        match &slot.open.kind {
            DescKind::VirtualDir(p) | DescKind::Path(p, _) | DescKind::Snapshot(p, _) => magic(p),
            DescKind::Audio(..) => 0x01021994,
            DescKind::Tmpfs(_) => 0x01021994,
            DescKind::Regular(_) => 0xef53,
            _ => {
                checked(lfd_statfs(slot.owner, slot.number, &[], &mut buf))?;
                u64::from_le_bytes(buf[..8].try_into().unwrap())
            }
        }
    };
    checked(lrc_statfs(fs, &mut buf))?;
    write_user_bytes(dst, &buf)?;
    Ok(0)
}

fn truncate_tmpfs(node: &crate::linux_tmpfs::TmpfsNode, len: u64) -> i64 {
    use crate::linux_tmpfs::TmpfsNode;
    let TmpfsNode::File(f) = node else {
        return if node.is_dir() { EISDIR } else { EINVAL };
    };
    crate::linux_tmpfs::global().truncate_file(f, len, wall_ns());
    if SHARED_RO_COUNT.load(Ordering::Relaxed) != 0 {
        evict_shared_ro_inode(f.ino | (1u64 << 63));
    }
    if f.len() == len { 0 } else { EFBIG }
}

type LockKey = (u64, u64, bool);
static LOCKS: spin::Mutex<BTreeMap<LockKey, Vec<u64>>> = spin::Mutex::new(BTreeMap::new());
fn unlock(owner: u64, records: bool, inode: Option<(u64, u64)>) {
    LOCKS.lock().retain(|&(dev, ino, kind), table| {
        if kind == records && inode.is_none_or(|key| key == (dev, ino)) {
            lrc_unlock_owner(table, owner);
        }
        table.chunks_exact(4).any(|p| p[0] != 0)
    });
}
fn native_record(reg: &OpenRegular, cmd: u32, pos: u64, size: u64, record: &mut [u8; 32]) -> i64 {
    use aluminos_native_services::FileLockKind::{Read, Write};
    let Ok(backend) = get_backend() else { return EIO };
    let mut range = [0; 4];
    let mut normalized = *record;
    let kind = i16::from_le_bytes([record[0], record[1]]);
    if kind == 2 && cmd == F_GETLK {
        return EINVAL;
    }
    if kind == 2 {
        normalized[..2].copy_from_slice(&0i16.to_le_bytes());
    }
    let rc = lrc_fcntl_lock(&mut range, 1, F_SETLK, pos, size, &mut normalized);
    if rc < 0 {
        return rc;
    }
    let start = range[1];
    let len = if range[2] == u64::MAX { 0 } else { range[2] - start };
    let mode = if kind == 1 { Write } else { Read };
    let result = if cmd == F_GETLK {
        backend.query_file_lock(&reg.file.0, start, len, mode).map(|hit| {
            if let Some(lock) = hit {
                record.fill(0);
                record[0] = match lock.kind {
                    Read => 0,
                    Write => 1,
                };
                record[8..16].copy_from_slice(&lock.start.to_le_bytes());
                record[16..24].copy_from_slice(&lock.length.to_le_bytes());
                record[24..28].copy_from_slice(&(lock.owner.get() as i32).to_le_bytes());
            } else {
                record[..2].copy_from_slice(&2i16.to_le_bytes());
            }
        })
    } else {
        backend.set_file_lock(&reg.file.0, start, len, (kind != 2).then_some(mode))
    };
    result.map_or_else(map_native_err, |_| 0)
}
fn file_lock(proc: &LinuxProcess, cur: Option<usize>, number: i32, cmd: u32, arg: u64) -> Result<i64, i64> {
    let slot = proc.get_desc(number)?;
    let st = stat_for_slot(proc, &slot)?;
    let key = (st.st_dev, st.st_ino, cmd != 0);
    let mut record = if cmd == 0 { [0; 32] } else { read_user_pod::<[u8; 32]>(arg)? };
    let rc = io_retry(proc, cur, |_| {
        let pos = slot.position();
        if cmd != 0
            && let DescKind::Regular(reg) = &slot.open.kind
        {
            let rc = native_record(reg, cmd, pos, st.st_size.max(0) as u64, &mut record);
            if rc != map_native_err(NativeError::Unsupported) {
                return if rc == EAGAIN && cmd == F_SETLKW { -512 } else { rc };
            }
        }
        let mut locks = LOCKS.lock();
        let table = locks.entry(key).or_default();
        if table.chunks_exact(4).filter(|r| r[0] == 0).take(2).count() < 2 {
            table.resize(table.len() + 16, 0)
        }
        let rc = if cmd == 0 {
            lrc_flock(table, Arc::as_ptr(&slot.open) as u64, arg as u32)
        } else {
            lrc_fcntl_lock(table, proc.pid as u64, cmd, pos, st.st_size.max(0) as u64, &mut record)
        };
        if table.chunks_exact(4).all(|p| p[0] == 0) {
            locks.remove(&key);
        }
        if rc == EAGAIN && (cmd == F_SETLKW || cmd == 0 && arg & 4 == 0) { -512 } else { rc }
    });
    if rc == 0 && cmd == F_GETLK {
        write_user_bytes(arg, &record)?
    }
    Ok(rc)
}
fn file_operation(proc: &LinuxProcess, nr: u64, number: i32, a: u64, b: u64, c: u64) -> Result<i64, i64> {
    let slot = proc.get_desc(number)?;
    let (owner, number) = (slot.owner, slot.number);
    if nr == SYS_LSEEK {
        if slot.kind == 17 && matches!(b as i32, SEEK_END | 3 | 4) {
            let st = stat_for_slot(proc, &slot)?;
            checked(lfd_complete(slot.identity, slot.position(), file_meta(&st)))?;
        }
        return Ok(lfd_lseek(owner, number, a as i64, b as u32));
    }
    let len = if nr == SYS_FALLOCATE {
        let rc = lfd_fallocate(owner, number, a as u32, b as i64, c as i64);
        if rc != EOPNOTSUPP || slot.kind != 17 || a != 0 {
            return Ok(rc);
        }
        let end = checked(lrc_fallocate_end(b as i64, c as i64, slot.open.file_len()?))?;
        if end == 0 {
            return Ok(0);
        }
        end as u64
    } else {
        a
    };
    Ok(match &slot.open.kind {
        DescKind::Regular(reg) => {
            let backend = get_backend()?;
            evict_shared_ro_for_file(backend, &reg.file.0);
            backend.truncate_file(&reg.file.0, len).map_or_else(map_native_err, |_| 0)
        }
        DescKind::Tmpfs(tmp) => truncate_tmpfs(&tmp.node, len),
        DescKind::Managed => lfd_ftruncate(owner, number, len),
        _ => EINVAL,
    })
}

fn file_control(proc: &LinuxProcess, number: i32, cmd: u32, arg: u64) -> i64 {
    let slot = match proc.get_desc(number) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let rc = lfd_fcntl(slot.owner, slot.number, cmd, arg);
    if rc >= 0 && cmd == F_SETFL {
        let flags = lfd_fcntl(slot.owner, slot.number, F_GETFL, 0) as u32;
        slot.open.status_flags.store(flags, Ordering::Release);
        if let DescKind::Socket(id) = slot.open.kind {
            lns_nonblock(id, flags & O_NONBLOCK != 0);
        }
        notify_io();
    }
    rc
}

enum Event {
    Watch(Vec<u64>, alloc::collections::VecDeque<Vec<u8>>),
    Signals(Vec<u64>),
    Process([u64; 4], alloc::sync::Weak<LinuxProcess>),
}
impl Event {
    fn bytes_available(&self) -> Result<i32, i64> {
        // inotify reports complete records including name padding. The queue
        // holds at most 16384 entries of at most 288 bytes each.
        match self {
            Self::Watch(_, queue) => Ok(queue.iter().map(|record| record.len() as i32).sum()),
            _ => Err(ENOTTY),
        }
    }

    fn ready(&mut self) -> u32 {
        match self {
            Self::Watch(_, queue) => (!queue.is_empty()) as u32,
            Self::Signals(s) => s[1..].chunks_exact(4).enumerate().any(|(i, r)| r[0] != 0 && s[0] & (1 << i) != 0) as u32,
            Self::Process(s, _) => lrc_pidfd_event(s, 0, 0, 0) as u32,
        }
    }
    fn read(&mut self, data: &mut [u8]) -> i64 {
        match self {
            Self::Watch(_, queue) => {
                if queue.is_empty() {
                    return EAGAIN;
                }
                let mut pos = 0;
                while let Some(record) = queue.front() {
                    if pos + record.len() > data.len() {
                        break;
                    }
                    data[pos..pos + record.len()].copy_from_slice(record);
                    pos += record.len();
                    queue.pop_front();
                }
                if pos == 0 { EINVAL } else { pos as i64 }
            }
            Self::Signals(s) => lrc_signalfd_read(s, data),
            _ => EINVAL,
        }
    }
    fn watched(&mut self, wd: u32, mask: u32, cookie: u32, name: &[u8]) -> i64 {
        let Self::Watch(table, q) = self else { return EINVAL };
        let mut bytes = [0; 288];
        let n = lrc_inotify_event(table, wd, mask, cookie, name, &mut bytes);
        if n < 0 {
            return n;
        }
        if n > 0 && q.len() < 16384 {
            q.push_back(bytes[..n as usize].to_vec())
        }
        0
    }
}
fn for_events(mut visit: impl FnMut(i32, &mut Event)) {
    let state = DESCRIPTORS.lock();
    for b in state.files.values() {
        if let DescKind::Event(e) = &b.open.kind {
            visit(b.alias.0, &mut e.lock());
        }
    }
}
fn file_event(path: &str, mask: u32, cookie: u32) {
    let parent = lrc_ino_hash(parent_dir(path).as_bytes());
    let object = lrc_ino_hash(path.as_bytes());
    for_events(|_, e| {
        if let Event::Watch(table, _) = e {
            let wd = |id| table.chunks_exact(2).position(|p| p[0] == id).map(|i| i as u32 + 1);
            let (dir, file) = (wd(parent), wd(object));
            if let Some(i) = dir {
                e.watched(i, mask, cookie, path.rsplit('/').next().unwrap().as_bytes());
            }
            if let Some(i) = file {
                e.watched(
                    i,
                    match mask & 4095 {
                        512 => 1024,
                        64 => 2048,
                        n => n,
                    },
                    cookie,
                    &[],
                );
            }
        }
    });
    notify_io();
}
fn signal_event(target: i32, sig: u32, pid: i32) {
    for_events(|owner, event| {
        if owner == target
            && let Event::Signals(s) = event
        {
            lrc_signal_pending(s, sig, pid as u32, LINUX_UID, 0, 0);
        }
    });
    notify_io();
}
fn event_fd(proc: &LinuxProcess, nr: u64, args: [u64; 6]) -> Result<i64, i64> {
    let [a, b, c, d, ..] = args;
    let mut flags = 0;
    let event = match nr {
        253 | 294 => {
            if nr == 294 {
                flags = a as u32;
                if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 {
                    return Err(EINVAL);
                }
            }
            Event::Watch(vec![0; 512], Default::default())
        }
        254 | 255 => {
            let slot = proc.get_desc(a as i32)?;
            let DescKind::Event(e) = &slot.open.kind else { return Err(EINVAL) };
            if nr == 255 {
                let rc = e.lock().watched(b as u32, 0x8000, 0, &[]);
                notify_io();
                return checked(rc);
            }
            let path = proc.resolve_path_buf(AT_FDCWD, read_user_cstr_buf(b, 4096)?)?;
            let path = path.as_str();
            let st = path_stat(proc, path, true)?;
            let mut guard = e.lock();
            let Event::Watch(table, _) = &mut *guard else { return Err(EINVAL) };
            return checked(lrc_inotify_watch(table, lrc_ino_hash(path.as_bytes()), c as u32, st.st_mode & S_IFMT == S_IFDIR));
        }
        282 | 289 => {
            if nr == 289 {
                flags = d as u32
            }
            let mask = read_user_pod(b)?;
            if a as i32 != -1 {
                let slot = proc.get_desc(a as i32)?;
                let DescKind::Event(e) = &slot.open.kind else { return Err(EINVAL) };
                let mut guard = e.lock();
                let Event::Signals(state) = &mut *guard else { return Err(EINVAL) };
                checked(lrc_signalfd(state, mask, c as usize, flags))?;
                return Ok(a as i64);
            }
            let mut state = vec![0; 257];
            checked(lrc_signalfd(&mut state, mask, c as usize, flags))?;
            Event::Signals(state)
        }
        434 => {
            let mut state = [0; 4];
            let map = PROCESSES.lock();
            let target = map.get(&(a as i32)).ok_or(ESRCH)?;
            checked(lrc_pidfd_open(&mut state, a as i32, Arc::as_ptr(target) as u64, b as u32))?;
            if target.exited.load(Ordering::Acquire) {
                lrc_pidfd_event(&mut state, Arc::as_ptr(target) as u64, 1, target.exit_code.load(Ordering::Acquire) as u32);
            }
            flags = b as u32 | O_CLOEXEC;
            Event::Process(state, Arc::downgrade(target))
        }
        _ => return Err(ENOSYS),
    };
    Ok(proc.descs.alloc(
        Arc::new(OpenDesc { kind: DescKind::Event(spin::Mutex::new(event)), status_flags: AtomicU32::new(flags) }),
        flags & O_CLOEXEC != 0,
    ) as i64)
}
fn readiness(pid: i32, now: u64, interests: &mut [u8], bits: &mut [u64]) -> i64 {
    let rc = lfd_poll(pid, now, interests);
    if rc < 0 {
        return rc;
    }
    for entry in interests.chunks_exact(8) {
        let number = i32::from_ne_bytes(entry[..4].try_into().unwrap()) as usize;
        let ready = u16::from_ne_bytes([entry[6], entry[7]]);
        if let Some(mask) = bits.get_mut(number) {
            *mask = if ready & 32 != 0 { u64::MAX } else { ready as u64 };
        }
    }
    0
}
fn poll_interests(fds: impl Iterator<Item = i32>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for number in fds {
        bytes.extend_from_slice(&number.to_ne_bytes());
        bytes.extend_from_slice(&0x201fu32.to_ne_bytes());
    }
    bytes
}
fn event_syscall(proc: &LinuxProcess, slot: Option<usize>, nr: u64, args: [u64; 6]) -> Result<i64, i64> {
    let [a, b, c, d, e, _] = args;
    let pid = proc.pid;
    let number = a as i32;
    let env = host_env()?;
    let timeout = |v: u64| -> Result<Option<u64>, i64> {
        let ts = if v != 0 && matches!(nr, SYS_PPOLL | SYS_SELECT | SYS_PSELECT6 | SYS_EPOLL_PWAIT2) {
            read_user_slice(v, 16)?
        } else {
            &[]
        };
        let mut ns = [0];
        checked(lrc_deadline(nr, 0, v as i32, ts, 0, &mut ns))?;
        Ok((ns[0] != u64::MAX).then_some(ns[0]))
    };
    let wait = |duration: Option<u64>, call: &mut dyn FnMut(u64) -> i64| -> Result<i64, i64> {
        let end = duration.map(|n| now_monotonic_ns(env).saturating_add(n));
        loop {
            let seq = IO_SEQ.load(Ordering::SeqCst);
            pump_display();
            let now = now_monotonic_ns(env);
            let result = checked(call(now))?;
            if result != 0 || end.is_some_and(|t| t <= now) {
                return Ok(result);
            }
            wait_io(proc, slot, seq, timer_deadline(now, end))?;
        }
    };
    let rc = match nr {
        SYS_POLL | SYS_PPOLL => {
            if b > FD_LIMIT as u64 {
                return Err(EINVAL);
            }
            let mut entries = input_bytes(a, b * 8)?.to_vec();
            let mut interests = poll_interests(entries.chunks_exact(8).map(|p| i32::from_ne_bytes(p[..4].try_into().unwrap())));
            let mut bits = [u64::MAX; FD_LIMIT];
            let rc = wait(timeout(c)?, &mut |now| {
                let rc = readiness(pid, now, &mut interests, &mut bits);
                if rc < 0 {
                    return rc;
                }
                lrc_poll(&mut entries, &bits, FD_LIMIT)
            })?;
            if b != 0 {
                write_user_bytes(a, &entries)?;
            }
            return Ok(rc);
        }
        SYS_SELECT | SYS_PSELECT6 => {
            if a > FD_LIMIT as u64 {
                return Err(EINVAL);
            }
            let get = |addr: u64| -> Result<Vec<u64>, i64> {
                let mut set = Vec::new();
                if addr != 0 {
                    for i in 0..a.div_ceil(64) {
                        set.push(read_user_pod(addr.checked_add(8 * i).ok_or(EFAULT)?)?);
                    }
                }
                Ok(set)
            };
            let (read, write, except) = (get(b)?, get(c)?, get(d)?);
            let (mut r, mut w, mut x) = (read.clone(), write.clone(), except.clone());
            let mut interests = poll_interests((0..number).filter(|number| {
                let i = *number as usize;
                [&read, &write, &except].iter().any(|set| set.get(i / 64).is_some_and(|v| v & (1u64 << (i % 64)) != 0))
            }));
            let mut bits = [u64::MAX; FD_LIMIT];
            let rc = wait(timeout(e)?, &mut |now| {
                let rc = readiness(pid, now, &mut interests, &mut bits);
                if rc < 0 {
                    return rc;
                }
                r.copy_from_slice(&read);
                w.copy_from_slice(&write);
                x.copy_from_slice(&except);
                lrc_select(number as usize, FD_LIMIT, &bits, &mut r, &mut w, &mut x)
            })?;
            for (addr, set) in [(b, r), (c, w), (d, x)] {
                for (i, word) in set.into_iter().enumerate() {
                    write_user_pod(addr + i as u64 * 8, word)?;
                }
            }
            return Ok(rc);
        }
        SYS_TIMERFD_CREATE => lfd_timerfd_create(pid, number, b as u32),
        SYS_TIMERFD_SETTIME | SYS_TIMERFD_GETTIME => {
            let timer = proc.get_desc(number)?;
            let set = nr == SYS_TIMERFD_SETTIME;
            let (flags, value, interval, out) = if set {
                let [interval, value] = read_user_pod::<[LinuxTimespec; 2]>(c)?;
                (b as u32, timespec_ns(value)?, timespec_ns(interval)?, d)
            } else {
                (0, 0, 0, b)
            };
            let vm = proc.current_vm();
            let _pin = pin_outputs(proc, &vm, &[(out, if set && out == 0 { 0 } else { 32 })])?;
            let mut old = [0; 2];
            checked(lfd_timerfd_time(
                timer.owner,
                timer.number,
                set,
                flags,
                value,
                interval,
                now_monotonic_ns(env),
                timespec_ns(now_wall_ts(env))?,
                &mut old,
            ))?;
            if out != 0 {
                write_user_pod(out, old.map(ns_to_timespec))?;
            }
            0
        }
        SYS_EVENTFD | SYS_EVENTFD2 => lfd_eventfd(pid, a as u32, if nr == SYS_EVENTFD2 { b as u32 } else { 0 }),
        SYS_EPOLL_CREATE if number <= 0 => return Err(EINVAL),
        SYS_EPOLL_CREATE | SYS_EPOLL_CREATE1 => lfd_epoll_create1(pid, if nr == SYS_EPOLL_CREATE1 { a as u32 } else { 0 }),
        SYS_EPOLL_CTL => {
            let ep = proc.get_desc(number)?;
            let mut ev = [0; 2];
            if b as i32 != EPOLL_CTL_DEL {
                checked(lrc_epoll_event(
                    CURRENT_ELF_MACHINE,
                    read_user_slice(d, if CURRENT_ELF_MACHINE == 183 { 16 } else { 12 })?,
                    &mut ev,
                ))?;
            }
            lfd_epoll_ctl(ep.owner, ep.number, b as u32, c as i32, ev[0] as u32, ev[1])
        }
        _ => {
            if c as i32 <= 0 {
                return Err(EINVAL);
            }
            let ep = proc.get_desc(number)?;
            let stride = if CURRENT_ELF_MACHINE == 183 { 16 } else { 12 };
            let mut bytes = vec![0; stride * (c as usize).min(FD_LIMIT)];
            if !user_addr_ok(b, bytes.len()) {
                return Err(EFAULT);
            }
            let timeout = timeout(d)?;
            let rc = wait(timeout, &mut |now| lfd_epoll_wait(ep.owner, ep.number, now, stride == 16, &mut bytes))?;
            if rc > 0 {
                write_user_bytes(b, &bytes[..stride * rc as usize])?;
            }
            return Ok(rc);
        }
    };
    if rc >= 0 {
        notify_io();
    }
    Ok(rc)
}

const CURRENT_ELF_MACHINE: u32 = match crate::BOOT_ARCH_NAME.as_bytes() {
    b"aarch64" => 183,
    b"x86_64" => 62,
    _ => panic!("unknown Linux ELF machine"),
};

const SYS_SECCOMP: u64 = 317;
#[derive(Clone, Default)]
struct Policy {
    filters: Arc<[u8]>,
    domain: Arc<[u64]>,
}
static POLICIES: spin::Mutex<BTreeMap<i32, Policy>> = spin::Mutex::new(BTreeMap::new());
fn policy(tid: i32) -> Policy {
    POLICIES.lock().get(&tid).cloned().unwrap_or_default()
}
fn install_seccomp(active: &AtomicBool, tid: i32, op: u32, flags: u32, addr: u64) -> Result<i64, i64> {
    let prog = match op {
        0 if addr == 0 => &[][..],
        1 => {
            let mut addr_out = [0];
            let n = checked(lrc_seccomp_size(read_user_slice(addr, 16)?, &mut addr_out))?;
            read_user_slice(addr_out[0], n as usize)?
        }
        2 => read_user_slice(addr, 4)?,
        _ => return Err(EINVAL),
    };
    let mut policies = POLICIES.lock();
    let mut store = policies.get(&tid).map(|p| p.filters.to_vec()).unwrap_or_default();
    store.resize(store.len().max(8) + 8 + prog.len(), 0);
    let nnp = lpt_prctl_task(tid, 39, 0, &mut []) == 1;
    checked(lrc_seccomp_install(&mut store, op, if op == 1 { flags & !1 } else { flags }, nnp, prog))?;
    if op == 2 {
        return Ok(0);
    }
    // The task owner validates thread group synchronization before publication.
    let mut info = [0; 18];
    checked(lpt_thread_info(tid, &mut info))?;
    let rc = lpt_seccomp_install(tid, op, flags, prog);
    if rc != 0 {
        return Ok(rc);
    }
    let store: Arc<[u8]> = store.into();
    policies.entry(tid).or_default().filters = store.clone();
    if flags & 1 != 0 {
        let mut tids = vec![0; MAX_THREADS];
        let n = checked(lpt_list_tids(info[0] as i32, &mut tids))?;
        for t in tids.into_iter().take(n as usize) {
            policies.entry(t).or_default().filters = store.clone();
        }
    }
    active.store(true, Ordering::Release);
    Ok(0)
}

fn dispatch_syscall_fallback(
    op: LrcSyscallOp,
    cur_slot: Option<usize>,
    frame: &mut LinuxSyscallFrame,
    exit_req: &mut Option<(i32, u64)>,
) -> i64 {
    let proc_arc = {
        let slot_pid = cur_slot.map(|i| THREAD_SLOTS[i].pid.load(Ordering::Acquire)).unwrap_or(0);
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
    dispatch_syscall_inner(&proc_arc, cur_slot, op, frame, exit_req)
}

extern "C" fn linux_syscall_dispatch(frame: &mut LinuxSyscallFrame) -> i64 {
    let cur_slot = find_current_thread_slot(frame.rsp);
    let mut exit_req: Option<(i32, u64)> = None;
    let op = lrc_dispatch(CURRENT_ELF_MACHINE, frame.rax);
    let res = if let Some(sidx) = cur_slot {
        if let Some(cpu) = crate::arch::runtime::current_cpu_index() {
            prof_add_cpu_syscall(cpu);
        }
        if op.nr == SYS_MADVISE as i64 {
            prof_add(PROF_MADVISE_CALLS, 1);
        }
        let prof_idx = usize::try_from(op.profile).ok();
        let t0 = if prof_idx.is_some() { host_env().map_or(0, |e| e.host.now_ns()) } else { 0 };
        let guard = THREAD_SLOT_PROCS[sidx].0.read();
        let r = if let Some(ref proc_arc) = *guard {
            let r = dispatch_syscall_inner(proc_arc, Some(sidx), op, frame, &mut exit_req);
            drop(guard);
            r
        } else {
            drop(guard);
            dispatch_syscall_fallback(op, cur_slot, frame, &mut exit_req)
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
        dispatch_syscall_fallback(op, cur_slot, frame, &mut exit_req)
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
    op: LrcSyscallOp,
    frame: &mut LinuxSyscallFrame,
    exit_req: &mut Option<(i32, u64)>,
) -> i64 {
    proc_arc.note_current_cpu();
    let tid = slot_tid(cur_slot);
    let pid = proc_arc.pid;
    if let Some(i) = cur_slot {
        lpt_enter(tid, THREAD_SLOTS[i].enter_rsp.load(Ordering::Acquire));
    }
    lpt_trace(tid, frame.rax, proc_arc.used_cpus.load(Ordering::Acquire));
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
    let a0 = frame.rdi;
    let a1 = frame.rsi;
    let a2 = frame.rdx;
    let a3 = frame.r10;
    let a4 = frame.r8;
    let a5 = frame.r9;
    let mut args = [a0, a1, a2, a3, a4, a5];
    let mut nr = if op.route == 0 { u64::MAX } else { op.nr as u64 };
    if proc_arc.seccomp_active.load(Ordering::Acquire) {
        let policy = policy(tid);
        let action = if policy.filters.is_empty() {
            0x7fff0000
        } else {
            lrc_seccomp_check(&policy.filters, op.audit_arch, frame.rax, frame.rcx, &args)
        };
        let mut value = [0];
        match lrc_seccomp_action(action, &mut value) {
            0 => {}
            1 => return value[0] as i64,
            rc => {
                nr = if rc == 2 { SYS_EXIT } else { SYS_EXIT_GROUP };
                args[0] = value[0];
            }
        }
    }
    if nr == 424 {
        let descriptor = match proc_arc.get_desc(args[0] as i32) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let DescKind::Event(event) = &descriptor.open.kind else { return EBADF };
        if args[2] != 0 || args[3] != 0 {
            return EINVAL;
        }
        let mut event = event.lock();
        let Event::Process(state, target) = &mut *event else { return EBADF };
        let Some(process) = target.upgrade() else { return ESRCH };
        let target = lrc_pidfd_event(state, Arc::as_ptr(&process) as u64, 3, args[1] as u32);
        if target < 0 {
            return target;
        }
        args[0] = target as u64;
        nr = SYS_KILL;
    }
    if op.route == 2 && nr == op.nr as u64 {
        let mut decoded = [0; 6];
        let code = lrc_at_args(nr, &args, &mut decoded);
        if code >= 0 {
            nr = code as u64;
            args = decoded;
        }
    }
    let [a0, a1, a2, a3, a4, a5] = args;
    let result = match nr {
        253..=255 | SYS_SIGNALFD | SYS_SIGNALFD4 | 294 | 434 => event_fd(proc_arc, nr, args).unwrap_or_else(|e| e),
        SYS_READ => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_read_desc(&proc_arc, cur_slot, &s, a1, a2 as usize, None),
            Err(e) => e,
        },
        SYS_PREAD64 => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_read_desc(&proc_arc, cur_slot, &s, a1, a2 as usize, Some(a3)),
            Err(e) => e,
        },
        SYS_WRITE => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_write_desc(&proc_arc, cur_slot, &s, a1, a2 as usize, None),
            Err(e) => e,
        },
        SYS_PWRITE64 => match proc_arc.get_desc(a0 as i32) {
            Ok(s) => sys_write_desc(&proc_arc, cur_slot, &s, a1, a2 as usize, Some(a3)),
            Err(e) => e,
        },
        SYS_READV | SYS_PREADV | SYS_PREADV2 | SYS_WRITEV | SYS_PWRITEV | SYS_PWRITEV2 => {
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let io = if matches!(nr, SYS_READV | SYS_PREADV | SYS_PREADV2) { sys_read_desc } else { sys_write_desc };
            let mut off = (!matches!(nr, SYS_READV | SYS_WRITEV)
                && !(matches!(nr, SYS_PREADV2 | SYS_PWRITEV2) && a3 == u64::MAX))
                .then_some(a3);
            let n = lrc_iov_count(a2, a2.saturating_mul(16));
            if n < 0 {
                return n;
            }
            let mut total = 0;
            for i in 0..n as u64 {
                let Ok(iov) = read_user_pod::<LinuxIovec>(a1.saturating_add(i * 16)) else { return lrc_partial(total, EFAULT) };
                if iov.iov_len == 0 {
                    continue;
                }
                let rc = io(proc_arc, cur_slot, &slot, iov.iov_base, iov.iov_len as usize, off);
                total = lrc_partial(total, rc);
                if rc < 0 || total < 0 || (rc as u64) < iov.iov_len {
                    break;
                }
                off = off.map(|v| v.saturating_add(rc as u64));
            }
            total
        }
        SYS_OPENAT => sys_openat(tid, &proc_arc, a0 as i32, a1, a2 as u32, a3 as u32),
        SYS_CLOSE => {
            if !LOCKS.lock().is_empty()
                && let Ok(st) = stat_for_desc(proc_arc, a0 as i32)
            {
                unlock(pid as u64, true, Some((st.st_dev, st.st_ino)));
            }
            update_table(|_| lfd_close(pid, a0 as i32))
        }
        SYS_CLOSE_RANGE => update_table(|_| lfd_close_range(pid, a0 as u32, a1 as u32, a2 as u32)),
        SYS_FLOCK => file_lock(proc_arc, cur_slot, a0 as i32, 0, a1).unwrap_or_else(|e| e),
        SYS_LSEEK | SYS_FTRUNCATE | SYS_FALLOCATE => file_operation(proc_arc, nr, a0 as i32, a1, a2, a3).unwrap_or_else(|e| e),
        SYS_FSTAT => match stat_for_desc(&proc_arc, a0 as i32) {
            Ok(st) => write_stat(a1, st, false).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_NEWFSTATAT => match stat_for_at(&proc_arc, a0 as i32, a1, a3 as i32) {
            Ok(st) => write_stat(a2, st, false).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },
        SYS_STATX => match stat_for_at(&proc_arc, a0 as i32, a1, a2 as i32) {
            Ok(st) => write_stat(a4, st, true).map_or(EFAULT, |_| 0),
            Err(e) => e,
        },

        SYS_FACCESSAT2 => match stat_for_at(proc_arc, a0 as i32, a1, a3 as i32) {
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
            let norm = match proc_arc.resolve_path(AT_FDCWD, &raw) {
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
            let Ok(backend) = get_backend() else {
                return EIO;
            };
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
        SYS_MKDIRAT => {
            let (dir_num, path_ptr, mode) = (a0 as i32, a1, a2 as u32);
            let raw = match read_user_cstr(path_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm = match proc_arc.resolve_path(dir_num, &raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Err(e) = fs_check(&proc_arc, tid, parent_dir(&norm), 128) {
                return e;
            }
            let m = mode & !(proc_arc.credentials.lock()[6] as u32);
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                let now_ns = wall_ns();
                return crate::linux_tmpfs::global().mkdir(rel, m, now_ns).map_or_else(
                    |e| e,
                    |_| {
                        file_event(&norm, 0x40000100, 0);
                        0
                    },
                );
            }
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            let perms = CreationPermissions {
                owner: NativePermissions { read: (m & 0o400) != 0, write: (m & 0o200) != 0, execute: (m & 0o100) != 0 },
                group: NativePermissions { read: (m & 0o040) != 0, write: (m & 0o020) != 0, execute: (m & 0o010) != 0 },
                other: NativePermissions { read: (m & 0o004) != 0, write: (m & 0o002) != 0, execute: (m & 0o001) != 0 },
            };
            backend.create_directory(norm.as_bytes(), perms).map_or_else(map_native_err, |_| {
                file_event(&norm, 0x40000100, 0);
                0
            })
        }
        SYS_UNLINKAT => {
            let (dir_num, path_ptr, is_dir) = (a0 as i32, a1, a2 as i32 & AT_REMOVEDIR != 0);
            let raw_buf = match read_user_cstr_buf(path_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm_buf = match proc_arc.resolve_path_buf(dir_num, raw_buf) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let norm = norm_buf.as_str();
            if let Err(e) = fs_check(&proc_arc, tid, parent_dir(norm), if is_dir { 16 } else { 32 }) {
                return e;
            }
            if norm.len() < 108 {
                let mut address = vec![1, 0];
                address.extend_from_slice(norm.as_bytes());
                address.push(0);
                if lns_unlink(&address) == 0 {
                    return 0;
                }
            }
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(norm) {
                let now_ns = wall_ns();
                let res = if is_dir {
                    crate::linux_tmpfs::global().rmdir(rel, now_ns)
                } else {
                    crate::linux_tmpfs::global().unlink(rel, now_ns)
                };
                return res.map_or_else(
                    |e| e,
                    |_| {
                        file_event(norm, if is_dir { 0x40000200 } else { 512 }, 0);
                        0
                    },
                );
            }
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            evict_shared_ro_path(backend, &norm);
            proc_arc.forget_stable_ino(&norm);
            backend.remove(norm.as_bytes(), is_dir).map_or_else(map_native_err, |_| {
                file_event(norm, if is_dir { 0x40000200 } else { 512 }, 0);
                0
            })
        }
        SYS_RENAMEAT2 => {
            let (old_dir, old_ptr, new_dir, new_ptr) = (a0 as i32, a1, a2 as i32, a3);
            let old_raw = match read_user_cstr(old_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let new_raw = match read_user_cstr(new_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let old_norm = match proc_arc.resolve_path(old_dir, &old_raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let new_norm = match proc_arc.resolve_path(new_dir, &new_raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Err(e) = fs_move(&proc_arc, tid, &old_norm, &new_norm, true) {
                return e;
            }
            match (crate::linux_tmpfs::strip_tmpfs_prefix(&old_norm), crate::linux_tmpfs::strip_tmpfs_prefix(&new_norm)) {
                (Some(old_rel), Some(new_rel)) => {
                    let now_ns = wall_ns();
                    return crate::linux_tmpfs::global().rename(old_rel, new_rel, now_ns).map_or_else(
                        |e| e,
                        |_| {
                            let cookie = IO_SEQ.load(Ordering::Acquire) as u32 | 1;
                            file_event(&old_norm, 64, cookie);
                            file_event(&new_norm, 128, cookie);
                            0
                        },
                    );
                }
                (Some(_), None) | (None, Some(_)) => return EXDEV,
                (None, None) => {}
            }
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            evict_shared_ro_path(backend, &old_norm);
            evict_shared_ro_path(backend, &new_norm);
            proc_arc.forget_stable_ino(&old_norm);
            proc_arc.forget_stable_ino(&new_norm);
            backend.rename(None, old_norm.as_bytes(), None, new_norm.as_bytes()).map_or_else(map_native_err, |_| {
                let cookie = IO_SEQ.load(Ordering::Acquire) as u32 | 1;
                file_event(&old_norm, 64, cookie);
                file_event(&new_norm, 128, cookie);
                0
            })
        }
        SYS_READLINKAT => {
            let (dir_num, path_ptr, buf_ptr, bufsiz) = (a0 as i32, a1, a2, a3 as usize);
            if bufsiz == 0 {
                return 0;
            }
            let raw = match read_user_cstr_buf(path_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm_buf = match proc_arc.resolve_path_buf(dir_num, raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let norm = norm_buf.as_str();
            if matches!(
                norm,
                "/proc/self/exe" | "/proc/self/root" | "/proc/self/cwd" | "/dev/stdin" | "/dev/stdout" | "/dev/stderr"
            ) || norm.starts_with("/proc/self/fd/")
                || norm.starts_with("/dev/fd/")
            {
                let bytes = match snapshot(proc_arc, norm) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let n = bytes.len().min(bufsiz);
                return write_user_bytes(buf_ptr, &bytes[..n]).map_or(EFAULT, |_| n as i64);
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
            let Ok(backend) = get_backend() else {
                return EIO;
            };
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
        SYS_TRUNCATE => {
            let raw = match read_user_cstr(a0, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let norm = match proc_arc.resolve_path(AT_FDCWD, &raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&norm) {
                let node = match crate::linux_tmpfs::global().lookup(rel, true) {
                    Ok(n) => n,
                    Err(e) => return e,
                };
                return truncate_tmpfs(&node, a1);
            }
            let Ok(backend) = get_backend() else {
                return EIO;
            };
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
            let slot = match proc_arc.get_desc(a0 as i32) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let DescKind::Regular(reg) = &slot.open.kind else {
                return 0;
            };
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            backend.sync_file(&reg.file.0, nr == SYS_FDATASYNC).map_or_else(map_native_err, |_| 0)
        }
        SYS_FCHMODAT => {
            let (dir_num, path_ptr, mode) = (a0 as i32, a1, a2 as u32);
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
        SYS_SYNC | SYS_SYNCFS | SYS_FADVISE64 | SYS_READAHEAD | SYS_UTIMENSAT | SYS_CHOWN | SYS_FCHOWN | SYS_LCHOWN
        | SYS_FCHOWNAT => 0,

        SYS_STATFS | SYS_FSTATFS => statfs(proc_arc, nr, a0, a1).unwrap_or_else(|e| e),
        SYS_MEMFD_CREATE => match read_user_cstr_buf(a0, 250) {
            Ok(_) => lfd_memfd_create(pid, a1 as u32),
            Err(e) => e,
        },
        SYS_DUP => update_table(|_| lfd_dup(pid, a0 as i32)),
        SYS_DUP2 => update_table(|_| lfd_dup2(pid, a0 as i32, a1 as i32)),
        SYS_DUP3 => update_table(|_| lfd_dup3(pid, a0 as i32, a1 as i32, a2 as u32)),
        SYS_PIPE | SYS_PIPE2 | SYS_SOCKETPAIR => {
            let mut pair = [0; 2];
            let ptr = if nr == SYS_SOCKETPAIR { a3 } else { a0 };
            if !user_addr_ok(ptr, 8) {
                return EFAULT;
            }
            if nr == SYS_SOCKETPAIR {
                let who = proc_arc.peer();
                let rc = lns_socketpair(a0 as u32, a1 as u32, who, &mut pair);
                if rc < 0 {
                    return rc;
                }
                for i in 0..2 {
                    match socket_fd(proc_arc, pair[i] as i64, a1 as u32) {
                        Ok(number) => pair[i] = number as u64,
                        Err(e) => {
                            if i == 0 {
                                lns_close(pair[1]);
                            } else {
                                update_table(|_| lfd_close(pid, pair[0] as i32));
                            }
                            return e;
                        }
                    }
                }
                refresh_sockets();
            } else {
                let rc = lfd_pipe2(pid, if nr == SYS_PIPE2 { a1 as u32 } else { 0 }, PIPE_CAPACITY, &mut pair);
                if rc < 0 {
                    return rc;
                }
            }
            write_user_pod(ptr, [pair[0] as i32, pair[1] as i32]).map_or(EFAULT, |_| 0)
        }
        SYS_SOCKET | SYS_CONNECT | SYS_BIND | SYS_LISTEN | SYS_ACCEPT | SYS_ACCEPT4 | SYS_GETSOCKNAME | SYS_GETPEERNAME
        | SYS_SENDTO | SYS_RECVFROM | SYS_SENDMSG | SYS_RECVMSG | SYS_SETSOCKOPT | SYS_GETSOCKOPT | SYS_SHUTDOWN => {
            socket_syscall(proc_arc, cur_slot, nr, [a0, a1, a2, a3, a4, a5]).unwrap_or_else(|e| e)
        }
        SYS_FCNTL => {
            let num = a0 as i32;
            let cmd = a1 as u32;
            match cmd {
                F_GETLK | F_SETLK | F_SETLKW => file_lock(proc_arc, cur_slot, num, cmd, a2).unwrap_or_else(|e| e),
                F_DUPFD | F_DUPFD_CLOEXEC | F_GETFD | F_SETFD => update_table(|_| lfd_fcntl(pid, num, cmd, a2)),
                _ => file_control(proc_arc, num, cmd, a2),
            }
        }
        SYS_IOCTL => {
            let num = a0 as i32;
            let req = a1;
            if !matches!(req, FIOCLEX | FIONCLEX | FIONBIO | FIONREAD)
                && let Ok(s) = proc_arc.get_desc(num)
                && let DescKind::Audio(id, _) = s.open.kind
            {
                return sound_ioctl(proc_arc, cur_slot, &s.open, id, req as u32, a2).unwrap_or_else(|e| e);
            }
            match req {
                crate::linux_vulkan::INFO | crate::linux_vulkan::CALL | crate::linux_vulkan::HAS_PROC => {
                    match stat_for_desc(proc_arc, num) {
                        Ok(st) if st.st_dev == 2 && st.st_ino == 55 && st.st_mode & S_IFMT == S_IFCHR => {
                            crate::linux_vulkan::control(pid, req, a2)
                        }
                        Ok(_) => ENOTTY,
                        Err(e) => e,
                    }
                }
                TCGETS | TIOCGWINSZ => {
                    let slot = match proc_arc.get_desc(num) {
                        Ok(s) => s,
                        Err(e) => return e,
                    };
                    if !matches!(slot.kind, 1..=3) {
                        return ENOTTY;
                    }
                    let mut bytes = [0; 36];
                    let n = if req == TCGETS {
                        lrc_termios(
                            0x500,
                            5,
                            0xbf,
                            0x8a3b,
                            0,
                            &[3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0],
                            &mut bytes,
                        )
                    } else {
                        lrc_winsize(24, 80, 0, 0, &mut bytes)
                    };
                    if n < 0 {
                        return n;
                    }
                    write_user_bytes(a2, &bytes[..if req == TCGETS { 36 } else { 8 }]).map_or(EFAULT, |_| 0)
                }
                FIOCLEX | FIONCLEX => lfd_fcntl(pid, num, F_SETFD, lrc_ioctl(req, 0, 0, &mut []) as u64),
                FIONBIO => {
                    let Ok(v) = read_user_pod::<i32>(a2) else { return EFAULT };
                    let old = file_control(proc_arc, num, F_GETFL, 0);
                    if old < 0 {
                        return old;
                    }
                    file_control(proc_arc, num, F_SETFL, lrc_ioctl(req, old as u32, v, &mut []) as u64)
                }
                FIONREAD => {
                    let s = match proc_arc.get_desc(num) {
                        Ok(s) => s,
                        Err(e) => return e,
                    };
                    let avail = match &s.open.kind {
                        DescKind::Socket(id) => lns_available(*id),
                        DescKind::Event(event) => match event.lock().bytes_available() {
                            Ok(n) => i64::from(n),
                            Err(e) => return e,
                        },
                        _ => packed_stat(|out| lfd_fstat(s.owner, s.number, 0, out)).map_or(0, |st| st.st_size),
                    };
                    write_user_pod(a2, avail as i32).map_or(EFAULT, |_| 0)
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
            let id = vm.id;
            let edit = match VmEdit::begin(id, lvm_mprotect(id, a0, a1, a2 as u32)) {
                Ok(v) => v,
                Err(e) => return e,
            };
            vm.protect(env, a0, a1, a2 as u32).and_then(|_| edit.accept()).map_or_else(|e| e, |_| 0)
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
                if let Err(e) = flush_shared_ranges(&flushes) {
                    return e;
                }
            }
            let detached = {
                let mut vm = vm_arc.write();
                let id = vm.id;
                let edit = match VmEdit::begin(id, lvm_munmap(id, a0, a1)) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let v = match vm.unmap_detach(env, a0, a1) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                if let Err(e) = edit.accept() {
                    return e;
                }
                v
            };
            retire_regions_deferred(env, detached);
            0
        }
        SYS_MREMAP => remap(proc_arc, a0, a1, a2, a3 as u32, a4).unwrap_or_else(|e| e),
        SYS_MADVISE => {
            let Ok(env) = host_env() else { return ENOMEM };
            let vm_arc = proc_arc.current_vm();
            let mut vm = vm_arc.write();
            let id = vm.id;
            let edit = match VmEdit::begin(id, lvm_madvise(id, a0, a1, a2 as u32)) {
                Ok(v) => v,
                Err(e) => return e,
            };
            if a2 as u32 == MADV_DONTNEED {
                let large = match vm.madvise_dontneed_read(a0, a1) {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                vm.madvise_dontneed_decommit(env, &large);
            }
            edit.accept().map_or_else(|e| e, |_| 0)
        }
        SYS_MSYNC => {
            let vm_arc = proc_arc.current_vm();
            let vm = vm_arc.read();
            let id = vm.id;
            let edit = match VmEdit::begin(id, lvm_msync(id, a0, a1)) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let mut effects = Vec::new();
            let mut effect = LvmEffect::default();
            let mut i = 0;
            while lvm_effect(id, i, &mut effect) == 0 {
                effects.extend(vm.collect_shared_flushes(effect.addr, effect.addr.saturating_add(effect.len)));
                i += 1;
            }
            drop(vm);
            flush_shared_ranges(&effects).and_then(|_| edit.accept()).map_or_else(|e| e, |_| 0)
        }
        SYS_MLOCK | SYS_MUNLOCK => 0,
        SYS_ARCH_PRCTL => match a0 {
            ARCH_SET_FS => {
                lpt_control(tid, nr, a0, a1, &mut []);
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
        SYS_GET_ROBUST_LIST => {
            let mut info = [0; 18];
            let rc = lpt_thread_info(if a0 == 0 { tid } else { a0 as i32 }, &mut info);
            if rc < 0 {
                rc
            } else {
                write_user_pod(a1, info[14]).and_then(|_| write_user_pod(a2, info[15])).map_or(EFAULT, |_| 0)
            }
        }
        SYS_SET_TID_ADDRESS | SYS_SET_ROBUST_LIST => lpt_control(tid, nr, a0, a1, &mut []),
        SYS_RSEQ | SYS_IO_URING_SETUP | SYS_IO_URING_ENTER | SYS_IO_URING_REGISTER => ENOSYS,
        SYS_CLONE3 | SYS_CLONE | SYS_FORK | SYS_VFORK => spawn(proc_arc, cur_slot, frame).unwrap_or_else(|e| e),
        SYS_EXECVE => sys_execve(tid, cur_slot, proc_arc, frame),
        SYS_WAIT4 => sys_wait4(proc_arc, cur_slot, a0 as i32, a2 as u32, a1, a3, false).unwrap_or_else(|e| e),
        SYS_WAITID => {
            const WEXITED: u32 = 4;
            let opts = a3 as u32;
            let target = match a0 as u32 {
                0 => -1,
                1 if a1 as i32 > 0 => a1 as i32,
                _ => return EINVAL,
            };
            // The core only supports consuming waits for exited children.
            if opts & WEXITED == 0 || opts & !(WEXITED | WNOHANG as u32) != 0 {
                return EINVAL;
            }
            sys_wait4(proc_arc, cur_slot, target, opts & !WEXITED, a2, a4, true).unwrap_or_else(|e| e)
        }
        SYS_FUTEX => sys_futex(tid, cur_slot, a0, a1 as u32, a2 as u32, a3, a4, a5 as u32).unwrap_or_else(|e| e),
        SYS_SCHED_YIELD => {
            if let Ok(home) = crate::browser_smp::homes().current() {
                home.yield_now();
            }
            0
        }
        SYS_SCHED_GETAFFINITY => {
            let mut mask = [0];
            let rc = lpt_affinity(a1 as usize, crate::browser_smp::homes().cpu_count() as u32, &mut mask);
            if rc < 0 { rc } else { write_user_pod(a2, mask).map_or(EFAULT, |_| rc) }
        }
        SYS_GETCPU => {
            let mut out = [0; 2];
            lpt_getcpu(crate::arch::runtime::current_cpu_index().unwrap_or(0) as u32, &mut out);
            if (a0 != 0 && write_user_pod(a0, out[0] as u32).is_err())
                || (a1 != 0 && write_user_pod(a1, out[1] as u32).is_err())
            {
                EFAULT
            } else {
                0
            }
        }
        444..=446 => landlock(&proc_arc, tid, nr, a0, a1, a2, a3).unwrap_or_else(|e| e),
        SYS_SECCOMP => install_seccomp(&proc_arc.seccomp_active, tid, a0 as u32, a1 as u32, a2).unwrap_or_else(|e| e),
        SYS_SETPGID => lpt_setpgid(tid, a0 as i32, a1 as i32),
        SYS_GETPGID => lpt_getpgid(tid, a0 as i32),
        SYS_GETPGRP => lpt_getpgid(tid, 0),
        SYS_SETSID => lpt_setsid(tid),
        SYS_GETSID => lpt_getsid(tid, a0 as i32),
        SYS_SCHED_SETAFFINITY | SYS_GETPID | SYS_GETPPID | SYS_GETTID => lpt_control(tid, nr, a0, a1, &mut []),
        SYS_UMASK | SYS_GETUID | SYS_GETGID | SYS_GETEUID | SYS_GETEGID | SYS_SETUID | SYS_SETGID | SYS_GETGROUPS
        | SYS_GETRESUID | SYS_GETRESGID | 113 | 114 | 117 | 119 => {
            let mut ids = [0; 3];
            let rc = lrc_ids(&mut *proc_arc.credentials.lock(), nr, a0 as u32, a1 as u32, a2 as u32, &mut ids);
            if rc == 0 && matches!(nr, SYS_GETRESUID | SYS_GETRESGID) {
                for (addr, v) in [a0, a1, a2].into_iter().zip(ids) {
                    if write_user_pod(addr, v as u32).is_err() {
                        return EFAULT;
                    }
                }
            }
            rc
        }
        SYS_UNAME => {
            let mut buf = [0; 390];
            checked(lrc_uname(CURRENT_ELF_MACHINE, &mut buf)).and_then(|_| write_user_bytes(a0, &buf)).map_or_else(|e| e, |_| 0)
        }
        SYS_CLOCK_GETTIME | SYS_CLOCK_GETRES | SYS_GETTIMEOFDAY => {
            let addr = if nr == SYS_GETTIMEOFDAY { a0 } else { a1 };
            if addr == 0 && nr != SYS_CLOCK_GETTIME {
                return 0;
            }
            let ns = if nr == SYS_CLOCK_GETRES {
                1
            } else if nr == SYS_GETTIMEOFDAY {
                wall_ns()
            } else {
                match a0 as i32 {
                    CLOCK_REALTIME | CLOCK_REALTIME_COARSE => wall_ns(),
                    CLOCK_MONOTONIC
                    | CLOCK_MONOTONIC_RAW
                    | CLOCK_MONOTONIC_COARSE
                    | CLOCK_BOOTTIME
                    | CLOCK_PROCESS_CPUTIME_ID
                    | CLOCK_THREAD_CPUTIME_ID => host_env().map_or(0, now_monotonic_ns),
                    _ => return EINVAL,
                }
            };
            let mut out = [0; 16];
            checked(lrc_time(ns, nr == SYS_GETTIMEOFDAY, &mut out))
                .and_then(|_| write_user_bytes(addr, &out))
                .map_or_else(|e| e, |_| 0)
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
            let Ok(bytes) = read_user_slice(ts_ptr, 16) else { return EFAULT };
            let mut duration = [0];
            let rc = lrc_timeout(bytes, false, &mut duration);
            if rc < 0 {
                return rc;
            }
            let ns = duration[0];
            let deadline = if (flags & 1) != 0 { ns } else { now_monotonic_ns(env).saturating_add(ns) };
            if sleep_until_ns(&proc_arc, cur_slot, env, deadline) {
                return EINTR;
            }
            0
        }
        SYS_GETRANDOM => {
            let len = (a1 as usize).min(65536);
            let Ok(slice) = user_slice_mut(a0, len) else { return EFAULT };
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
        SYS_SETRLIMIT | SYS_PRLIMIT64 | SYS_GETRLIMIT | SYS_GETRUSAGE | SYS_SIGALTSTACK | SYS_SYSINFO | SYS_PRCTL
        | SYS_RT_SIGACTION | SYS_RT_SIGPROCMASK => process_control(proc_arc, tid, nr, a0, a1, a2, a3).unwrap_or_else(|e| e),
        SYS_POLL | SYS_PPOLL | SYS_SELECT | SYS_PSELECT6 | SYS_TIMERFD_CREATE | SYS_TIMERFD_SETTIME | SYS_TIMERFD_GETTIME
        | SYS_EVENTFD | SYS_EVENTFD2 | SYS_EPOLL_CREATE | SYS_EPOLL_CREATE1 | SYS_EPOLL_CTL | SYS_EPOLL_WAIT
        | SYS_EPOLL_PWAIT | SYS_EPOLL_PWAIT2 => {
            event_syscall(proc_arc, cur_slot, nr, [a0, a1, a2, a3, a4, a5]).unwrap_or_else(|e| e)
        }
        SYS_LINKAT => {
            let (old_dir, old_ptr, new_dir, new_ptr) = (a0 as i32, a1, a2 as i32, a3);
            let old_raw = match read_user_cstr(old_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let new_raw = match read_user_cstr(new_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let old_norm = match proc_arc.resolve_path(old_dir, &old_raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let new_norm = match proc_arc.resolve_path(new_dir, &new_raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Err(e) = fs_move(&proc_arc, tid, &old_norm, &new_norm, false) {
                return e;
            }
            match (crate::linux_tmpfs::strip_tmpfs_prefix(&old_norm), crate::linux_tmpfs::strip_tmpfs_prefix(&new_norm)) {
                (Some(old_rel), Some(new_rel)) => {
                    let now_ns = wall_ns();
                    crate::linux_tmpfs::global().link(old_rel, new_rel, now_ns).map_or_else(
                        |e| e,
                        |_| {
                            file_event(&new_norm, 256, 0);
                            0
                        },
                    )
                }
                (None, None) => {
                    let Ok(backend) = get_backend() else {
                        return EIO;
                    };
                    backend.link_path(old_norm.as_bytes(), new_norm.as_bytes()).map_or_else(map_native_err, |_| {
                        file_event(&new_norm, 256, 0);
                        0
                    })
                }
                _ => EXDEV,
            }
        }
        SYS_SYMLINKAT => {
            let (target_ptr, dir_num, link_ptr) = (a0, a1 as i32, a2);
            let target = match read_user_cstr(target_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let link_raw = match read_user_cstr(link_ptr, 4096) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let link_norm = match proc_arc.resolve_path(dir_num, &link_raw) {
                Ok(p) => p,
                Err(e) => return e,
            };
            if let Err(e) = fs_check(&proc_arc, tid, parent_dir(&link_norm), 4096) {
                return e;
            }
            if let Some(rel) = crate::linux_tmpfs::strip_tmpfs_prefix(&link_norm) {
                let now_ns = wall_ns();
                return crate::linux_tmpfs::global().symlink(&target, rel, now_ns).map_or_else(
                    |e| e,
                    |_| {
                        file_event(&link_norm, 256, 0);
                        0
                    },
                );
            }
            ENOSYS
        }
        SYS_SENDFILE | SYS_COPY_FILE_RANGE => {
            let mut copy = [0; 5];
            let rc = lrc_copy_args(nr, &args, &mut copy);
            if rc < 0 {
                return rc;
            }
            let [input, in_off_ptr, output, out_off_ptr, len] = copy;
            let (in_num, out_num, count) = (input as i32, output as i32, len as usize);
            if count == 0 {
                return 0;
            }
            let in_slot = match proc_arc.get_desc(in_num) {
                Ok(s) => s,
                Err(e) => return e,
            };
            let out_slot = match proc_arc.get_desc(out_num) {
                Ok(s) => s,
                Err(e) => return e,
            };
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
            let Ok(backend) = get_backend() else {
                return EIO;
            };
            let mut buf = vec![0u8; count.min(65536)];
            let mut copied = 0usize;
            while copied < count {
                let want = (count - copied).min(buf.len());
                let nread = match &in_slot.open.kind {
                    DescKind::Regular(_) | DescKind::Tmpfs(_) => {
                        let off = in_explicit.unwrap_or_else(|| in_slot.position());
                        let n = match in_slot.open.read_at(off, &mut buf[..want]) {
                            Ok(n) => n,
                            Err(e) => return lrc_partial(copied as i64, e),
                        };
                        if let Some(ref mut pos) = in_explicit {
                            *pos += n as u64;
                        } else {
                            in_slot.advance(off + n as u64);
                        }
                        n
                    }
                    DescKind::Managed => {
                        let off = in_explicit.map_or(-1, |v| v as i64);
                        let r = io_retry(proc_arc, cur_slot, |_| {
                            lfd_read(in_slot.owner, in_slot.number, off, 0, &[], &mut buf[..want])
                        });
                        if r < 0 {
                            return if copied > 0 { copied as i64 } else { r };
                        }
                        if let Some(ref mut pos) = in_explicit {
                            *pos += r as u64;
                        }
                        r as usize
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
                            WritePosition::At(out_slot.position())
                        };
                        match backend.write(&reg.file.0, pos, &buf[..nread]) {
                            Ok(res) => {
                                evict_shared_ro_for_file(backend, &reg.file.0);
                                if let Some(ref mut eo) = out_explicit {
                                    *eo += res.bytes as u64;
                                } else {
                                    out_slot.advance(res.next);
                                }
                                res.bytes
                            }
                            Err(e) => {
                                return if copied > 0 { copied as i64 } else { map_native_err(e) };
                            }
                        }
                    }
                    DescKind::Tmpfs(tmp) => match tmp.node.as_ref() {
                        crate::linux_tmpfs::TmpfsNode::File(f) => {
                            let append =
                                out_explicit.is_none() && (out_slot.open.status_flags.load(Ordering::Acquire) & O_APPEND) != 0;
                            let off = out_explicit.unwrap_or_else(|| out_slot.position());
                            let now_ns = wall_ns();
                            let (n, next_off) = crate::linux_tmpfs::global().write_at(f, off, &buf[..nread], append, now_ns);
                            if let Some(ref mut eo) = out_explicit {
                                *eo += n as u64;
                            } else {
                                out_slot.advance(next_off);
                            }
                            n
                        }
                        _ => return EINVAL,
                    },
                    DescKind::Managed => {
                        let off = out_explicit.map_or(-1, |v| v as i64);
                        let r =
                            io_retry(proc_arc, cur_slot, |_| lfd_write(out_slot.owner, out_slot.number, off, &buf[..nread]));
                        if r < 0 {
                            return if copied > 0 { copied as i64 } else { r };
                        }
                        if let Some(ref mut pos) = out_explicit {
                            *pos += r as u64;
                        }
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
            let rc = lpt_kill(tid, nr, a0 as i32, a1 as i32, a2 as i32);
            let target = if nr == SYS_TKILL || a0 as i32 <= 0 { pid } else { a0 as i32 };
            if rc == 0 {
                signal_event(target, if nr == SYS_TGKILL { a2 } else { a1 } as u32, pid);
            }
            let p = PROCESSES.lock().get(&target).cloned();
            if let Some(p) = p {
                let info = process_info(target);
                if info[3] != 0 {
                    p.exit_group(info[5] as i32);
                }
                wake_all_thread_slots_for_pid(target);
            }
            deliver_wakes();
            rc
        }
        SYS_EXIT | SYS_EXIT_GROUP => {
            let code = a0 as i32;
            if nr == SYS_EXIT_GROUP {
                proc_arc.exit_group(code);
            }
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
            let nr = frame.rax;
            if lrc_note_unimplemented(&mut *logged, nr) {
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

    let Ok(cmdline) = arguments(&job.exe_path, &job.args, true) else { return };
    let mut extra = b"PULSE_SERVER=unix:/run/user/0/pulse/native\0".to_vec();
    extra.extend_from_slice(&string_block(&job.extra_env));
    let Ok(mut env_strings) = render(|out| lrc_launch_env(&extra, out)).and_then(strings) else { return };

    let now = wall_ns();
    for dir in ["dev", "dev/shm", "run", "run/user", "run/user/0", "run/user/0/pulse"] {
        let _ = crate::linux_tmpfs::global().mkdir(dir, if dir == "dev/shm" { 0o1777 } else { 0o700 }, now);
    }
    wayland::environment(&mut env_strings);
    let (mut vm, start_entry, user_sp, stack_lo, stack_hi, auxv) =
        match prepare_fresh_vm_for_exec(env, backend, &job.exe_path, &cmdline, &env_strings, credentials()) {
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
    let mut initial = BTreeMap::new();
    struct Initial {
        open: Arc<OpenDesc>,
    }
    if let Some(ref sp) = job.stdin_path {
        let opts = OpenOptions {
            access: FileAccess::Read,
            create: false,
            exclusive: false,
            truncate: false,
            directory: false,
            follow_links: true,
            permissions: CreationPermissions::from(NativePermissions { read: true, write: false, execute: false }),
        };
        match open_with_overlay(backend, sp, opts) {
            Ok((f, actual)) => {
                initial.insert(
                    0,
                    Initial {
                        open: Arc::new(OpenDesc {
                            kind: DescKind::Regular(OpenRegular {
                                file: SharedOwnedFile(f),
                                path: actual,
                                is_dir: false,
                                read_only: true,
                                shared_file: spin::Mutex::new(None),
                                dir_snap: spin::Mutex::new(None),
                            }),
                            status_flags: AtomicU32::new(O_RDONLY),
                        }),
                    },
                );
            }
            Err(e) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-run path={} error=stdin-open-{e}",
                    job.exe_path
                ));
                vm.retire_all(env);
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
            permissions: CreationPermissions::from(NativePermissions { read: true, write: true, execute: false }),
        };
        match open_with_overlay(backend, op, opts) {
            Ok((f, actual)) => {
                initial.insert(
                    1,
                    Initial {
                        open: Arc::new(OpenDesc {
                            kind: DescKind::Regular(OpenRegular {
                                file: SharedOwnedFile(f),
                                path: actual,
                                is_dir: false,
                                read_only: false,
                                shared_file: spin::Mutex::new(None),
                                dir_snap: spin::Mutex::new(None),
                            }),
                            status_flags: AtomicU32::new(O_RDWR),
                        }),
                    },
                );
            }
            Err(e) => {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: linux-run path={} error=stdout-open-{e}",
                    job.exe_path
                ));
                vm.retire_all(env);
                return;
            }
        }
    }

    let pid = lpt_launch(read_fs_base(), 0, stack_lo, stack_hi, start_entry, vm.used_cpus.load(Ordering::Acquire)) as i32;
    if pid <= 0 {
        vm.retire_all(env);
        return;
    }
    struct Session;
    impl Drop for Session {
        fn drop(&mut self) {
            wayland::stop();
            if let Some((listener, clients)) = PULSE.lock().take() {
                drop(clients);
                lns_close(listener);
                lns_unlink(PULSE_ADDR);
            }
            let mut ids = vec![0; lns_rights_count().max(0) as usize];
            if lns_teardown(&mut ids) >= 0 {
                for id in ids {
                    release_right(id);
                }
            }
            lpt_shutdown();
        }
    }
    let _session = Session;
    if let Err(e) = pulse_start() {
        crate::application_runtime::log_line(format_args!("AluminOS: PulseAudio listen error={e}"));
    }
    if let Err(e) = wayland::start() {
        crate::application_runtime::log_line(format_args!("AluminOS: wayland listen error={e}"));
        vm.retire_all(env);
        return;
    }
    let Ok(descs) = DescTable::new(pid) else {
        vm.retire_all(env);
        return;
    };
    for (num, slot) in initial {
        let number = descs.alloc(slot.open, false);
        if number < 0 || lfd_dup2(pid, number, num) < 0 {
            vm.retire_all(env);
            return;
        }
        lfd_close(pid, number);
    }
    let proc_arc = Arc::new(LinuxProcess::new(
        pid,
        pid,
        canonicalize_exe_path(backend, &job.exe_path),
        cmdline,
        job.cwd.clone(),
        Arc::new(spin::RwLock::new(vm)),
        descs,
    ));

    *proc_arc.auxv.lock() = auxv;
    prof_reset();
    let hm_start = env.host.mapping_metrics();
    let fc_start = crate::file_cache::stats();
    let vc_start = crate::vfs_cache::stats();
    let op_start = crate::ext4_native::open_stats_snapshot();
    let pf_huge_start = LINUX_PF_HUGE_COMMITS.load(Ordering::Relaxed);
    let pf_base_start = LINUX_PF_BASE_COMMITS.load(Ordering::Relaxed);
    let pf_retry_start = LINUX_PF_RETRIES.load(Ordering::Relaxed);
    install_handlers(linux_syscall_dispatch, lookup_kstack_for_syscall, lookup_kstack_for_preempt);
    install_pf_handler(linux_pf_handler);

    let Some(main_slot) = alloc_thread_slot(&proc_arc, pid, pid, 0, stack_lo, stack_hi, 0) else {
        clear_pf_handler();
        clear_handlers();
        proc_arc.current_vm().write().retire_all(env);
        return;
    };

    {
        let mut map = PROCESSES.lock();
        map.insert(pid, proc_arc.clone());
    }
    set_scheduler_vm_mask(Some(proc_arc.current_vm().read().used_cpus.clone()));
    // SAFETY: start_entry and user_sp are valid mapped ELF/stack addresses in this address space.
    let exit_code = unsafe { enter_entry(start_entry, user_sp, 0, &THREAD_SLOTS[main_slot].enter_rsp) };
    set_scheduler_vm_mask(None);

    detach_thread(&proc_arc, pid, Some(main_slot), exit_code);
    // A leader's SYS_EXIT leaves siblings running. Never retire their VM or
    // publish a result just because a wall-clock drain timeout elapsed.
    while !proc_arc.exited.load(Ordering::Acquire) {
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        }
    }
    // Children may already have been reparented to init. Preserve launch
    // ownership independently, including clones racing the first snapshot.
    loop {
        let descendants: Vec<_> = PROCESSES.lock().values().filter(|p| p.launch_pid == pid && p.pid != pid).cloned().collect();
        if descendants.is_empty() {
            break;
        }
        for child in descendants {
            if !child.exiting.load(Ordering::Acquire) {
                child.exit_group(0);
            }
        }
        if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        }
    }
    let mut bytes = [0; 4];
    let reaped = lpt_wait4(1, pid, 0, &mut bytes, &mut []);
    debug_assert_eq!(reaped, pid as i64);
    PROCESSES.lock().remove(&pid);
    let status = u32::from_le_bytes(bytes);
    drain_linux_worker_pool();
    clear_pf_handler();
    clear_handlers();

    let elapsed_us = env.host.now_ns().saturating_sub(start_ns) / 1000;
    let reported_code = status >> 8;
    let syscalls = proc_arc.syscall_count.load(Ordering::Relaxed);
    let pf_huge = LINUX_PF_HUGE_COMMITS.load(Ordering::Relaxed).saturating_sub(pf_huge_start);
    let pf_base = LINUX_PF_BASE_COMMITS.load(Ordering::Relaxed).saturating_sub(pf_base_start);
    let pf_retry = LINUX_PF_RETRIES.load(Ordering::Relaxed).saturating_sub(pf_retry_start);
    crate::application_runtime::output(
        format!(
            "AluminOS: linux-run path={} exit={} elapsed_us={} syscalls={} pf_huge={} pf_base={} pf_retry={}\n",
            job.exe_path, reported_code, elapsed_us, syscalls, pf_huge, pf_base, pf_retry
        )
        .as_bytes(),
    );
    let hm_end = env.host.mapping_metrics();
    let hm_hz = crate::arch::time::CounterReader::for_current().map(|r| r.frequency()).unwrap_or(1_000_000_000) as f64;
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

static LAUNCH_JOB: spin::Mutex<Option<LinuxLaunchJob>> = spin::Mutex::new(None);

fn run_linux_process_thread(_: usize) {
    let job = LAUNCH_JOB.lock().take().expect("pending Linux launch");
    run_linux_process(job);
    LAUNCH_RUNNING.store(false, Ordering::Release);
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

    if LAUNCH_RUNNING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        crate::application_runtime::log_line(format_args!("AluminOS: linux-run path={exe_path} error=busy"));
        return false;
    }

    start_audio();
    *LAUNCH_JOB.lock() = Some(LinuxLaunchJob { exe_path: exe_path.clone(), args, cwd, stdin_path, stdout_path, extra_env });
    if let Err(status) = crate::native_threads::spawn_migratable(
        linux_allowed_mask(),
        LINUX_KERNEL_THREAD_STACK_BYTES,
        run_linux_process_thread,
        0,
    ) {
        LAUNCH_JOB.lock().take();
        LAUNCH_RUNNING.store(false, Ordering::Release);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: linux-run path={exe_path} error=spawn-failed status={status}"
        ));
        return false;
    }
    true
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inotify_fionread_tracks_padded_records() {
        let mut table = vec![0; 2];
        assert_eq!(lrc_inotify_watch(&mut table, 1, 0x100, true), 1);
        let mut watch = Event::Watch(table, Default::default());
        assert_eq!(watch.bytes_available(), Ok(0));
        assert_eq!(watch.watched(1, 0x100, 0, b"a"), 0);
        assert_eq!(watch.watched(1, 0x100, 0, b"0123456789abcdef"), 0);
        assert_eq!(watch.ready(), 1);
        assert_eq!(watch.bytes_available(), Ok(80));
        let mut data = [0; 48];
        assert_eq!(watch.read(&mut data[..31]), EINVAL);
        assert_eq!(watch.bytes_available(), Ok(80));
        assert_eq!(watch.read(&mut data), 32);
        assert_eq!(watch.bytes_available(), Ok(48));
        assert_eq!(watch.read(&mut data), 48);
        assert_eq!(watch.bytes_available(), Ok(0));
        assert_eq!(watch.ready(), 0);
    }

    #[test]
    fn linux_syscall_numbers_follow_the_guest_abi() {
        for (arm, canonical) in [
            (63, SYS_READ),
            (64, SYS_WRITE),
            (56, SYS_OPENAT),
            (222, SYS_MMAP),
            (220, SYS_CLONE),
            (94, SYS_EXIT_GROUP),
            (198, SYS_SOCKET),
            (203, SYS_CONNECT),
            (22, SYS_EPOLL_PWAIT),
            (279, SYS_MEMFD_CREATE),
            (277, SYS_SECCOMP),
        ] {
            assert_eq!(lrc_normalize(183, arm) as u64, canonical);
        }
        assert_eq!(lrc_normalize(183, 0), 206);
    }

    #[test]
    fn pulse_authenticates_fragmented_unix_stream() {
        let who = Cred { pid: 77, uid: LINUX_UID, gid: LINUX_GID };
        let mut pair = [0; 2];
        assert_eq!(lns_socketpair(AF_UNIX, SOCK_STREAM, who, &mut pair), 0);
        let mut client = PulseClient::accept(pair[1]).unwrap();
        let mut auth = [0; 296];
        auth[..4].copy_from_slice(&276u32.to_be_bytes());
        auth[4..8].fill(255);
        auth[20..40].copy_from_slice(&[76, 0, 0, 0, 8, 76, 0, 0, 0, 77, 76, 192, 0, 0, 35, 120, 0, 0, 1, 0]);
        let mut reply = [0; 128];
        for bytes in auth.chunks(7) {
            assert_eq!(lns_send(pair[0], bytes), bytes.len() as i64);
            assert_eq!(client.service(), Ok(()));
        }
        assert_eq!(lns_recv(pair[0], 0, &mut reply), 35);
        assert_eq!((reply[24], reply[29], reply[34]), (2, 77, 13));
        assert_eq!(lns_close(pair[0]), 0);
        assert!(client.service().is_err());
    }

    #[test]
    fn local_shutdown_keeps_network_worker_idle() {
        let mut pair = [0; 2];
        assert_eq!(lns_socketpair(AF_UNIX, SOCK_STREAM, Cred::default(), &mut pair), 0);
        assert_eq!(lns_shutdown(pair[0], 2), 0);
        assert!(!needs_network_worker(pair[0]));
        for id in pair {
            lns_close(id);
        }
    }

    #[test]
    fn network_wake_defers_while_poller_registers() {
        let guard = IO_WAITERS.lock();
        assert!(!queue_network_wakes());
        assert!(NET_DIRTY.swap(false, Ordering::AcqRel));
        drop(guard);
        assert!(queue_network_wakes());
    }

    #[test]
    fn queued_rights_keep_memfd_contents_across_close_and_reuse() {
        let pid = 43210;
        assert_eq!(lfd_create(pid, 8, false), 0);
        let mut pair = [0; 2];
        assert_eq!(lns_socketpair(AF_UNIX, SOCK_STREAM, Cred { pid: pid as u32, ..Default::default() }, &mut pair), 0);
        let original = lfd_memfd_create(pid, 2) as i32;
        for len in [65536, 65537] {
            assert_eq!(lfd_fallocate(pid, original, 0, 0, len), 0);
            assert_eq!(lfd_lseek(pid, original, len - 1, 3), len - 1);
            assert_eq!(lfd_lseek(pid, original, len - 1, 4), len);
            assert_eq!(lfd_lseek(pid, original, len, 3), ENXIO);
        }
        assert_eq!(lfd_write(pid, original, 0, b"frame"), 5);
        let mut control = [0; 24];
        control[0] = 20;
        control[8] = 1;
        control[12] = 1;
        control[16] = original as u8;
        assert_eq!(send_message(pid, pair[0], b"x", &[], &control), Ok(1));
        assert_eq!(lfd_close(pid, original), 0);
        assert_eq!(lfd_memfd_create(pid, 0), original as i64);
        let mut peek = [0; 24];
        let r = receive_message(pid, pair[1], MSG_PEEK, &mut [0], &mut [], &mut peek);
        assert_eq!((r.result, r.files), (1, 1));
        let r = receive_message(pid, pair[1], 0x40000000, &mut [0], &mut [], &mut control);
        assert_eq!((r.result, r.files), (1, 1));
        assert_ne!(peek[16], control[16]);
        assert_eq!(lfd_fcntl(pid, control[16] as i32, F_GETFD, 0), 1);
        for number in [peek[16], control[16]] {
            let slot = DESCRIPTORS.lock().get(pid, number as i32).unwrap();
            let mut out = [0; 5];
            assert_eq!(lfd_read(slot.owner, slot.number, 0, 0, &[], &mut out), 5);
            assert_eq!(&out, b"frame");
            assert_eq!(lfd_close(pid, number as i32), 0);
        }
        let retired = DESCRIPTORS.lock().sweep();
        drop(retired);
        for id in pair {
            assert_eq!(lns_close(id), 0);
        }
        assert_eq!(lfd_exit(pid), 0);
    }

    #[test]
    fn rejected_memory_edits_keep_prior_permissions_and_break() {
        let id = 43111;
        let bounds = LvmBounds { low: 4096, high: 0x40000000, heap: 0x2000000, limit: 0x4000000, heap_id: 1 };
        assert_eq!(lvm_create(id, bounds, 1), 0);
        let map = LvmMap {
            addr: 0x200000,
            len: 0x400000,
            id: 2,
            prot: 3,
            flags: MAP_FIXED | MAP_PRIVATE | MAP_ANONYMOUS,
            ..Default::default()
        };
        VmEdit::begin(id, lvm_mmap(id, map)).unwrap().accept().unwrap();
        let overlap = LvmMap {
            addr: map.addr - 4096,
            len: 8192,
            flags: MAP_FIXED_NOREPLACE | MAP_ANONYMOUS | MAP_PRIVATE,
            id: 9,
            ..Default::default()
        };
        assert_eq!(lvm_mmap(id, overlap), EEXIST);
        drop(VmEdit::begin(id, lvm_mprotect(id, map.addr, map.len, PROT_NONE)).unwrap());
        drop(VmEdit::begin(id, lvm_brk(id, bounds.heap + 4096)).unwrap());
        assert_eq!(lvm_break_value(id), bounds.heap as i64);
        let mut f = LvmFault::default();
        VmEdit::begin(id, lvm_fault(id, map.addr, &[], 512, &mut f)).unwrap().accept().unwrap();
        assert_eq!((f.kind, f.len), (2, 2097152));
        VmEdit::begin(id, lvm_madvise(id, map.addr, map.len, MADV_DONTNEED as u32)).unwrap().accept().unwrap();
        VmEdit::begin(id, lvm_mremap(id, map.addr, map.len, 0x200000, 0, 0, 3)).unwrap().accept().unwrap();
        VmEdit::begin(id, lvm_munmap(id, map.addr, 0x200000)).unwrap().accept().unwrap();
        assert_eq!(lvm_destroy(id, 0, &mut [0; 2]), 1);
    }

    #[test]
    fn timer_rearm_and_forked_pipe_edges() {
        let pid = 43212;
        assert_eq!(lfd_create(pid, 16, false), 0);
        let mut fds = [0; 2];
        assert_eq!(lfd_pipe2(pid, 0, 4096, &mut fds), 0);
        let ep = lfd_epoll_create1(pid, 0) as i32;
        assert_eq!(lfd_epoll_ctl(pid, ep, 1, fds[0] as i32, 0x80000001, 51), 0);
        assert_eq!(lfd_fork(pid, pid + 1, false), 0);
        assert_eq!(lfd_close(pid, fds[1] as i32), 0);
        assert_eq!(lfd_write(pid + 1, fds[1] as i32, -1, b"x"), 1);
        assert_eq!(lfd_epoll_wait(pid, ep, 0, false, &mut [0; 12]), 1);
        assert_eq!(lfd_epoll_wait(pid, ep, 0, false, &mut [0; 12]), 0);
        let number = lfd_timerfd_create(pid, 1, 0) as i32;
        assert_eq!(lfd_timerfd_time(pid, number, true, 0, 10, 5, 20, 0, &mut [0; 2]), 0);
        let mut data = [0; 8];
        assert_eq!(lfd_read(pid, number, -1, 42, &[], &mut data), 8);
        assert_eq!(u64::from_le_bytes(data), 3);
        assert_eq!(lfd_exit(pid + 1), 0);
        assert_eq!(lfd_exit(pid), 0);
    }
    #[test]
    fn thread_requeue_and_interrupt() {
        let p = lpt_launch(0, 0x800000, 0x10000, 0x40000, 1, 1) as i32;
        let mut plan = [0; 12];
        let flags = CLONE_THREAD | CLONE_VM | CLONE_CHILD_CLEARTID;
        let args = [flags, 0x80000, 0, 0x60000, 0];
        let tid = lpt_clone_prepare(p, 62, SYS_CLONE, &args, 0, 0x20000, &mut plan) as i32;
        assert!(tid > p);
        assert_eq!(lpt_clone_commit(tid, true, 0, 0x60000, 0x80000), tid as i64);
        assert_eq!(lpt_clone_publish(tid), 0);
        assert_eq!(lpt_worker_claim(plan[0], 0, 0x100000), tid as i64);
        let mut tids = [0; 2];
        assert_eq!(lpt_list_tids(p, &mut tids), 2);
        assert_eq!(tids, [p, tid]);
        assert_eq!(lpt_prctl_task(p, 38, 1, &mut []), 0);
        let code = [6u32, 0x0005_000d];
        let header = [1u64, code.as_ptr() as u64];
        let active = AtomicBool::new(false);
        assert_eq!(install_seccomp(&active, p, 1, 1, header.as_ptr() as u64), Ok(0));
        assert!(active.load(Ordering::Acquire));
        assert_eq!(
            lrc_seccomp_check(&policy(tid).filters, lrc_dispatch(CURRENT_ELF_MACHINE, 0).audit_arch, 0, 0, &[0; 6]),
            code[1]
        );
        let t = lpt_futex_wait(tid, 0x61000, 9, 1, 1, 0x20);
        assert!(t > 0);
        assert_eq!(lpt_futex_requeue(0x61000, 0x64000, 3, 0, 1, 0, 0), 0);
        assert_eq!(lpt_futex_wake(0x64000, 10, 1, 1), 0);
        assert_eq!(lpt_futex_wake(0x64000, 10, 1, 0x20), 1);
        let mut event = [0; 2];
        assert_eq!(lpt_take_wake(&mut event), tid as i64);
        assert_eq!(event, [t as u64, 1]);
        assert_eq!(lpt_finish_wait(tid, t as u64, false, true, false), 0);
        let ticket = lpt_park(tid, 3, 12);
        assert!(ticket > 0);
        assert_eq!(lpt_kill(p, SYS_TGKILL, p, tid, 10), 0);
        assert_eq!(lpt_finish_wait(tid, ticket as u64, false, false, false), EINTR);
        assert_eq!(lpt_detach(p, &mut [0; 3]), 0);
        assert_eq!(lpt_retire(p, 17), 0);
        let mut cleared = [0; 3];
        assert_eq!(lpt_detach(tid, &mut cleared), 0);
        assert_eq!(cleared[0], 0x60000);
        assert_eq!(lpt_retire(tid, 0), 2);
        assert_eq!(lpt_complete(p), 1);
        let mut status = [0; 4];
        assert_eq!(lpt_wait4(1, p, 0, &mut status, &mut []), p as i64);
        assert_eq!(status[1], 17);
        lpt_shutdown();
    }

    #[test]
    fn shared_file_position_and_exec_unshare() {
        let pid = 43231;
        assert_eq!(lfd_create(pid, 4, false), 0);
        assert_eq!(lfd_bind(pid, O_RDWR, LfdStat { mode: S_IFREG, ..Default::default() }, false, 0), 0);
        assert_eq!(lfd_dup3(pid, 0, 1, O_CLOEXEC), 1);
        let s = DESCRIPTORS.lock().get(pid, 0).unwrap();
        s.advance(33);
        assert_eq!(lfd_fork(pid, pid + 1, true), 0);
        assert_eq!(lfd_exec(pid + 1), 0);
        assert_eq!(lfd_lseek(pid + 1, 1, 0, 1), EBADF);
        assert_eq!(lfd_lseek(pid, 1, 9, 1), 42);
        assert_eq!(s.position(), 42);
        assert_eq!(lfd_lseek(pid + 1, 0, 0, 1), 42);
        assert_eq!(lfd_exit(pid + 1), 0);
        assert_eq!(lfd_exit(pid), 0);
    }
    #[test]
    fn wake_op_compares_previous_value() {
        let v = AtomicU32::new(4);
        let addr = ptr::from_ref(&v) as u64;
        assert_eq!(wake_op_word(addr, 0x10003004), Ok(true));
        assert_eq!(user_atomic_u32_load(addr), Ok(7));
        assert_eq!(wake_op_word(addr, 0x10003004), Ok(false));
        assert_eq!(user_atomic_u32_load(addr), Ok(10));
        assert_eq!(user_atomic_u32_store(addr, 4), Ok(()));
        assert_eq!(wake_op_word(addr + 1, 0), Err(EFAULT));
    }
}
