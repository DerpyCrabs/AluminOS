#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge;
use crate::local_lock::LocalLock;
use crate::win64_extended::{
    ansi, copy, cpu_count, cpu_mask, fail, get, kernel, put, ram_bytes, read_bytes, wide,
    write_ansi, write_text,
};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_overlapped::{CANCELLED, Completion, WakeList};
use alloc::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    format,
    string::String,
    vec::Vec,
};
use core::sync::atomic::{AtomicUsize, Ordering, fence};
use spin::Mutex;

const WINDOWS: &str = r"C:\Windows";
const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_LOCK_VIOLATION: u32 = 33;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_LOCKED: u32 = 158;

const FILE_BASIC_INFO: u32 = 0;
const FILE_RENAME_INFO: u32 = 3;
const FILE_DISPOSITION_INFO: u32 = 4;
const FILE_ALLOCATION_INFO: u32 = 5;
const FILE_END_OF_FILE_INFO: u32 = 6;
const FILE_IO_PRIORITY_HINT_INFO: u32 = 13;
const FILE_DISPOSITION_INFO_EX: u32 = 21;
const FILE_RENAME_INFO_EX: u32 = 22;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ByteRangeLock {
    path_key: String,
    handle: u64,
    start: u64,
    len: u64,
    exclusive: bool,
}

static FILE_LOCKS: Mutex<Vec<ByteRangeLock>> = Mutex::new(Vec::new());
static FILE_LOCKS_COUNT: AtomicUsize = AtomicUsize::new(0);
static DELETE_ON_CLOSE: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
static DELETE_ON_CLOSE_COUNT: AtomicUsize = AtomicUsize::new(0);

fn canonical_lock_key(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    if normalized.len() >= 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':'
    {
        normalized.drain(..2);
    }
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized.make_ascii_lowercase();
    normalized
}

fn ranges_overlap(start1: u64, len1: u64, start2: u64, len2: u64) -> bool {
    if len1 == 0 || len2 == 0 {
        return false;
    }
    let s1 = u128::from(start1);
    let e1 = s1 + u128::from(len1);
    let s2 = u128::from(start2);
    let e2 = s2 + u128::from(len2);
    s1 < e2 && s2 < e1
}

fn lock_conflicts(
    existing: &ByteRangeLock,
    path_key: &str,
    start: u64,
    len: u64,
    exclusive: bool,
) -> bool {
    existing.path_key == path_key
        && (existing.exclusive || exclusive)
        && ranges_overlap(existing.start, existing.len, start, len)
}

fn try_lock_range(
    locks: &mut Vec<ByteRangeLock>,
    path_key: &str,
    handle: u64,
    start: u64,
    len: u64,
    exclusive: bool,
) -> Result<(), u32> {
    if locks
        .iter()
        .any(|existing| lock_conflicts(existing, path_key, start, len, exclusive))
    {
        return Err(ERROR_LOCK_VIOLATION);
    }
    locks.push(ByteRangeLock {
        path_key: String::from(path_key),
        handle,
        start,
        len,
        exclusive,
    });
    Ok(())
}

fn unlock_range(locks: &mut Vec<ByteRangeLock>, handle: u64, start: u64, len: u64) -> Result<(), u32> {
    let Some(pos) = locks
        .iter()
        .position(|lock| lock.handle == handle && lock.start == start && lock.len == len)
    else {
        return Err(ERROR_NOT_LOCKED);
    };
    locks.swap_remove(pos);
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn release_file_locks(handle: u64) {
    if FILE_LOCKS_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut locks = FILE_LOCKS.lock();
    locks.retain(|lock| lock.handle != handle);
    FILE_LOCKS_COUNT.store(locks.len(), Ordering::Release);
}

#[allow(dead_code)]
pub(crate) fn on_file_handle_close(handle: u64, path: &str) {
    cancel_directory_io(handle, 0, false);
    release_file_locks(handle);
    if DELETE_ON_CLOSE_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let should_delete = {
        let mut pending = DELETE_ON_CLOSE.lock();
        let removed = pending.remove(&handle);
        DELETE_ON_CLOSE_COUNT.store(pending.len(), Ordering::Release);
        removed
    };
    if should_delete && !path.is_empty() {
        kernel(|_| {
            let _ = rt::delete_file(0, path);
        });
    }
}

fn lock_file_range(
    handle: u64,
    start: u64,
    len: u64,
    exclusive: bool,
    fail_immediately: bool,
) -> u32 {
    let Some(path_key) = kernel(|_| rt::file_path(handle).map(|p| canonical_lock_key(&p))) else {
        return fail(ERROR_INVALID_HANDLE);
    };
    {
        let mut locks = FILE_LOCKS.lock();
        if try_lock_range(&mut locks, &path_key, handle, start, len, exclusive).is_ok() {
            FILE_LOCKS_COUNT.store(locks.len(), Ordering::Release);
            return 1;
        }
    }
    if fail_immediately {
        return fail(ERROR_LOCK_VIOLATION);
    }
    #[cfg(not(test))]
    {
        let start_ns = rt::now_ns();
        let deadline_ns = start_ns.saturating_add(5_000_000_000);
        for _ in 0..500 {
            rt::sleep(1);
            let now = rt::now_ns();
            if start_ns != 0 && now >= deadline_ns {
                break;
            }
            if kernel(|_| rt::file_path(handle).is_none()) {
                return fail(ERROR_INVALID_HANDLE);
            }
            let mut locks = FILE_LOCKS.lock();
            if try_lock_range(&mut locks, &path_key, handle, start, len, exclusive).is_ok() {
                FILE_LOCKS_COUNT.store(locks.len(), Ordering::Release);
                return 1;
            }
        }
    }
    fail(ERROR_LOCK_VIOLATION)
}

fn unlock_file_range(handle: u64, start: u64, len: u64) -> u32 {
    if kernel(|_| rt::file_path(handle).is_none()) {
        return fail(ERROR_INVALID_HANDLE);
    }
    let res = {
        let mut locks = FILE_LOCKS.lock();
        let r = unlock_range(&mut locks, handle, start, len);
        FILE_LOCKS_COUNT.store(locks.len(), Ordering::Release);
        r
    };
    match res {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

struct RenameRequest {
    replace_if_exists: bool,
    root_dir: u64,
    file_name: String,
}

fn parse_rename_info(info: u64, size: u32, is_ex: bool) -> Result<RenameRequest, u32> {
    if size < 20 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let replace_if_exists = if is_ex {
        let flags = get::<u32>(info).ok_or(ERROR_INVALID_PARAMETER)?;
        (flags & 1) != 0
    } else {
        get::<u8>(info).ok_or(ERROR_INVALID_PARAMETER)? != 0
    };
    let root_dir = get::<u64>(info + 8).ok_or(ERROR_INVALID_PARAMETER)?;
    let name_bytes = get::<u32>(info + 16).ok_or(ERROR_INVALID_PARAMETER)? as usize;
    if name_bytes == 0
        || name_bytes % 2 != 0
        || 20usize.saturating_add(name_bytes) > size as usize
    {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let unit_count = name_bytes / 2;
    let mut units = Vec::with_capacity(unit_count);
    for i in 0..unit_count {
        units.push(get::<u16>(info + 20 + (i as u64) * 2).ok_or(ERROR_INVALID_PARAMETER)?);
    }
    while units.last() == Some(&0) {
        units.pop();
    }
    if units.is_empty() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(RenameRequest {
        replace_if_exists,
        root_dir,
        file_name: String::from_utf16_lossy(&units),
    })
}

fn join_win_path(base: &str, child: &str) -> String {
    let trimmed_base = base.trim_end_matches(|c| c == '\\' || c == '/');
    let trimmed_child = child.trim_start_matches(|c| c == '\\' || c == '/');
    if trimmed_base.is_empty() {
        format!("/{trimmed_child}")
    } else {
        let sep = if trimmed_base.contains('\\') { '\\' } else { '/' };
        format!("{trimmed_base}{sep}{trimmed_child}")
    }
}

fn resolve_rename_destination(
    src_path: &str,
    root_dir_path: Option<&str>,
    raw_name: &str,
    current_dir: &str,
) -> String {
    let cleaned = raw_name
        .strip_prefix(r"\??\")
        .or_else(|| raw_name.strip_prefix(r"\\?\"))
        .unwrap_or(raw_name);
    let is_drive_abs = cleaned.len() >= 2
        && cleaned.as_bytes()[0].is_ascii_alphabetic()
        && cleaned.as_bytes()[1] == b':';
    if is_drive_abs || cleaned.starts_with('\\') || cleaned.starts_with('/') {
        return String::from(cleaned);
    }
    if let Some(root) = root_dir_path {
        return join_win_path(root, cleaned);
    }
    if !cleaned.contains('\\') && !cleaned.contains('/') {
        if let Some(idx) = src_path.rfind(|c| c == '/' || c == '\\') {
            return join_win_path(&src_path[..idx], cleaned);
        }
    }
    join_win_path(current_dir, cleaned)
}

fn update_lock_keys_on_rename(old_path: &str, new_path: &str) {
    let old_key = canonical_lock_key(old_path);
    let new_key = canonical_lock_key(new_path);
    if old_key == new_key {
        return;
    }
    let mut locks = FILE_LOCKS.lock();
    for lock in locks.iter_mut() {
        if lock.path_key == old_key {
            lock.path_key = new_key.clone();
        }
    }
}

fn topology_record(mask: u64, relationship: u32) -> [u8; 32] {
    let mut record = [0; 32];
    record[..8].copy_from_slice(&mask.to_le_bytes());
    record[8..12].copy_from_slice(&relationship.to_le_bytes());
    record
}

fn cache(mask: u64, level: u8, ways: u8, bytes: u32, kind: u32) -> [u8; 32] {
    let mut record = topology_record(mask, 2);
    record[16] = level;
    record[17] = ways;
    record[18..20].copy_from_slice(&64u16.to_le_bytes());
    record[20..24].copy_from_slice(&bytes.to_le_bytes());
    record[24..28].copy_from_slice(&kind.to_le_bytes());
    record
}

struct FileInfo {
    path: Option<String>,
    attrs: u32,
    bytes: u64,
}

impl FileInfo {
    fn times(&self) -> [u64; 4] {
        self.path.as_deref().map_or([0; 4], rt::file_times)
    }

    fn lookup(handle: u64) -> Option<Self> {
        if let Some((path, attrs, bytes)) = rt::file_handle_info(handle) {
            return Some(Self {
                path: Some(path),
                attrs,
                bytes,
            });
        }
        let path = rt::file_path(handle);
        let size = rt::file_size(handle);
        if path.is_none() && size.is_none() {
            return None;
        }
        let (attrs, fallback) = path
            .as_deref()
            .and_then(rt::file_metadata)
            .unwrap_or((128, 0));
        Some(Self {
            path,
            attrs,
            bytes: size.unwrap_or(fallback),
        })
    }
}

fn valid_file(handle: u64) -> bool {
    kernel(|_| rt::file_path(handle).is_some() || rt::file_size(handle).is_some())
}

fn system_time(src: u64, dst: u64) -> u32 {
    match get::<[u16; 8]>(src) {
        Some(time) if put(dst, time) => 1,
        _ => fail(87),
    }
}

struct PipeTable {
    next: u64,
    // Keyed globally by the read end handle so parent/child processes sharing
    // inherited/duplicated anonymous pipes can communicate across PIDs.
    buffers: BTreeMap<u64, VecDeque<u8>>,
    // Tracks (read_refs, write_refs) per live pipe so EOF / broken-pipe and
    // cross-process DuplicateHandle refcounting work cleanly.
    refs: BTreeMap<u64, (u32, u32)>,
}

static PIPES: Mutex<PipeTable> = Mutex::new(PipeTable {
    next: 0x4300_0000,
    buffers: BTreeMap::new(),
    refs: BTreeMap::new(),
});
static PIPE_COUNT: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn is_pipe_handle_range(handle: u64) -> bool {
    (0x4300_0000..0x4400_0000).contains(&handle)
}

pub(crate) fn reset_process_state() {
    WATCHES.lock().clear();
    APC_MAILBOXES.with(retire_all_mailboxes);
    {
        let mut table = PIPES.lock();
        table.buffers.clear();
        table.refs.clear();
        PIPE_COUNT.store(0, Ordering::Release);
    }
    {
        let mut locks = FILE_LOCKS.lock();
        locks.clear();
        FILE_LOCKS_COUNT.store(0, Ordering::Release);
    }
    {
        let mut pending = DELETE_ON_CLOSE.lock();
        pending.clear();
        DELETE_ON_CLOSE_COUNT.store(0, Ordering::Release);
    }
}

pub(crate) fn is_pipe_handle(handle: u64) -> bool {
    if PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_pipe_handle_range(handle) {
        return false;
    }
    let table = PIPES.lock();
    let read_end = handle & !1;
    let is_write = (handle & 1) != 0;
    let Some(&(r, w)) = table.refs.get(&read_end) else {
        return false;
    };
    if is_write { w > 0 } else { r > 0 }
}

pub(crate) fn pipe_duplicate(handle: u64) -> Option<u64> {
    if PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_pipe_handle_range(handle) {
        return None;
    }
    let mut table = PIPES.lock();
    let read_end = handle & !1;
    let is_write = (handle & 1) != 0;
    let entry = table.refs.get_mut(&read_end)?;
    if is_write {
        if entry.1 == 0 {
            return None;
        }
        entry.1 = entry.1.saturating_add(1);
    } else {
        if entry.0 == 0 {
            return None;
        }
        entry.0 = entry.0.saturating_add(1);
    }
    Some(handle)
}

pub(crate) fn pipe_write(handle: u64, data: &[u8]) -> Option<Result<usize, u32>> {
    if PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_pipe_handle_range(handle) {
        return None;
    }
    let mut table = PIPES.lock();
    let read_end = handle & !1;
    if !table.buffers.contains_key(&read_end) {
        return None;
    }
    if (handle & 1) == 0 {
        return Some(Err(5)); // ERROR_ACCESS_DENIED: write to read end
    }
    let (r, w) = table.refs.get(&read_end).copied().unwrap_or((0, 0));
    if w == 0 {
        return Some(Err(6)); // ERROR_INVALID_HANDLE
    }
    if r == 0 {
        return Some(Err(109)); // ERROR_BROKEN_PIPE
    }
    if let Some(buf) = table.buffers.get_mut(&read_end) {
        buf.extend(data);
    }
    Some(Ok(data.len()))
}

pub(crate) fn pipe_read(handle: u64, dst: &mut [u8]) -> Option<Result<usize, u32>> {
    if PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_pipe_handle_range(handle) {
        return None;
    }
    let read_end = handle & !1;
    loop {
        {
            let mut table = PIPES.lock();
            if !table.buffers.contains_key(&read_end) {
                return None;
            }
            if (handle & 1) != 0 {
                return Some(Err(5)); // ERROR_ACCESS_DENIED: read from write end
            }
            let (r, w) = table.refs.get(&read_end).copied().unwrap_or((0, 0));
            if r == 0 {
                return Some(Err(6)); // ERROR_INVALID_HANDLE
            }
            let buf = table.buffers.get_mut(&read_end).unwrap();
            if dst.is_empty() {
                return Some(Ok(0));
            }
            let avail = buf.len().min(dst.len());
            if avail > 0 {
                for slot in &mut dst[..avail] {
                    *slot = buf.pop_front().unwrap();
                }
                return Some(Ok(avail));
            }
            if w == 0 {
                return Some(Err(109)); // ERROR_BROKEN_PIPE (EOF)
            }
        }
        #[cfg(test)]
        {
            return Some(Ok(0));
        }
        #[cfg(not(test))]
        {
            if rt::is_process_exiting() {
                return Some(Err(109));
            }
            rt::sleep(1);
        }
    }
}

pub(crate) fn pipe_close(handle: u64) -> bool {
    if PIPE_COUNT.load(Ordering::Acquire) == 0 || !is_pipe_handle_range(handle) {
        return false;
    }
    let mut table = PIPES.lock();
    let read_end = handle & !1;
    let is_write = (handle & 1) != 0;
    let Some(state) = table.refs.get_mut(&read_end) else {
        return false;
    };
    if is_write {
        if state.1 == 0 {
            return false;
        }
        state.1 -= 1;
    } else {
        if state.0 == 0 {
            return false;
        }
        state.0 -= 1;
    }
    if state.0 == 0 && state.1 == 0 {
        table.buffers.remove(&read_end);
        table.refs.remove(&read_end);
        PIPE_COUNT.store(table.buffers.len(), Ordering::Release);
    }
    true
}

const HOSTS_DIR: &str = r"C:\Windows\System32\drivers\etc";
const HOSTS: &str = r"C:\Windows\System32\drivers\etc\hosts";

pub(crate) fn ensure_hosts_file() -> bool {
    if rt::file_metadata(HOSTS).is_some() { return true; }
    rt::ensure_directory(HOSTS_DIR) && crate::win64_runtime::write_ext4_file_opt(
        HOSTS, b"127.0.0.1 localhost\r\n::1 localhost\r\n",
    )
}

struct DirectoryWatch {
    path: String,
    subtree: bool,
    filter: u32,
    handle: u64,
    request: Option<DirectoryRead>,
}

struct DirectoryRead {
    tid: u32,
    buf: u64,
    len: usize,
    over: u64,
    completion: DirectoryCompletion,
}

enum DirectoryCompletion {
    Overlapped(Completion),
    Routine(u64),
}

const APC_SLOTS: usize = 512;

#[derive(Clone, Copy)]
struct ApcSlot {
    tid: u32,
    owner: u64,
    retiring: bool,
}

struct ApcMailboxTable {
    next_owner: u64,
    slots: [Option<ApcSlot>; APC_SLOTS],
}

impl ApcMailboxTable {
    const fn new() -> Self {
        Self {
            next_owner: 0,
            slots: [None; APC_SLOTS],
        }
    }
}

static APC_MAILBOXES: LocalLock<ApcMailboxTable> = LocalLock::new(ApcMailboxTable::new());
static APC_QUEUE_DROPPED: AtomicUsize = AtomicUsize::new(0);

fn sweep_retiring_mailboxes(table: &mut ApcMailboxTable) {
    for (idx, entry) in table.slots.iter_mut().enumerate() {
        if let Some(slot) = *entry
            && slot.retiring
            && derpl_bridge::apc_retire(idx, slot.owner)
        {
            *entry = None;
        }
    }
}

fn retire_all_mailboxes(table: &mut ApcMailboxTable) {
    for (idx, entry) in table.slots.iter_mut().enumerate() {
        if let Some(slot) = entry.as_mut() {
            if derpl_bridge::apc_retire(idx, slot.owner) {
                *entry = None;
            } else {
                slot.retiring = true;
                slot.tid = 0;
            }
        }
    }
}

fn ensure_apc_mailbox(tid: u32) -> Option<(usize, u64)> {
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter().enumerate() {
            if let Some(slot) = *entry
                && !slot.retiring
                && slot.tid == tid
            {
                return Some((idx, slot.owner));
            }
        }
        sweep_retiring_mailboxes(table);
        let free_idx = table.slots.iter().position(|e| e.is_none())?;
        table.next_owner = table.next_owner.saturating_add(1).max(1);
        let owner = table.next_owner;
        if derpl_bridge::apc_attach(free_idx, owner) {
            table.slots[free_idx] = Some(ApcSlot {
                tid,
                owner,
                retiring: false,
            });
            Some((free_idx, owner))
        } else {
            None
        }
    })
}

fn lookup_apc_mailbox(tid: u32) -> Option<(usize, u64)> {
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter().enumerate() {
            if let Some(slot) = *entry
                && !slot.retiring
                && slot.tid == tid
            {
                return Some((idx, slot.owner));
            }
        }
        None
    })
}

fn read_file_ex_completion_status(requested: u32, read: u32) -> (u32, u64) {
    if requested > 0 && read == 0 {
        (38, 0xc000_0011u64) // ERROR_HANDLE_EOF / STATUS_END_OF_FILE
    } else {
        (0, 0)
    }
}

fn queue_io_apc(tid: u32, routine: u64, error: u32, bytes: u64, over: u64) {
    if routine == 0 {
        return;
    }
    let Some((slot, owner)) = ensure_apc_mailbox(tid) else {
        let count = APC_QUEUE_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 8 {
            crate::boot_journal::record_reason(format_args!(
                "win64: derpl apc mailbox full tid={tid} dropped={count}"
            ));
        }
        return;
    };
    let ok = derpl_bridge::apc_queue(
        slot,
        owner,
        derpl_bridge::Apc {
            routine,
            error,
            bytes,
            over,
        },
    );
    if !ok {
        let count = APC_QUEUE_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
        if count <= 8 {
            crate::boot_journal::record_reason(format_args!(
                "win64: derpl apc queue full tid={tid} slot={slot} dropped={count}"
            ));
        }
    }
}

pub(crate) fn run_pending_apcs() -> bool {
    let Some((slot, owner)) = kernel(|_| lookup_apc_mailbox(rt::tid())) else {
        return false;
    };
    let mut park = || 0u32;
    let mut invoke = |routine, error, bytes, over| {
        kernel(|teb| crate::win64_extended::callback(routine, [u64::from(error), bytes, over], teb));
        0u32
    };
    let rc = derpl_bridge::alertable_wait(slot, owner, &mut park, &mut invoke);
    kernel(|_| APC_MAILBOXES.with(sweep_retiring_mailboxes));
    rc == 0xc0
}

impl DirectoryRead {
    fn finish(self, result: Result<usize, u32>, wake: &mut WakeList) {
        match self.completion {
            DirectoryCompletion::Overlapped(io) => io.finish(result, false, wake),
            DirectoryCompletion::Routine(routine) => {
                let bytes = result.unwrap_or(0) as u64;
                let error = result.err().unwrap_or(0);
                put(self.over + 8, bytes);
                put(
                    self.over,
                    if error == CANCELLED { 0xc0000120u64 } else { 0 },
                );
                queue_io_apc(self.tid, routine, error, bytes, self.over);
            }
        }
    }
}

pub(crate) fn retire_directory_thread(tid: u32) {
    WATCHES.lock().retain(|w| {
        !w.request.as_ref().is_some_and(|r| {
            r.tid == tid && matches!(r.completion, DirectoryCompletion::Routine(_))
        })
    });
    APC_MAILBOXES.with(|table| {
        for (idx, entry) in table.slots.iter_mut().enumerate() {
            if let Some(slot) = entry.as_mut()
                && !slot.retiring
                && slot.tid == tid
            {
                if derpl_bridge::apc_retire(idx, slot.owner) {
                    *entry = None;
                } else {
                    slot.retiring = true;
                    slot.tid = 0;
                }
            }
        }
        sweep_retiring_mailboxes(table);
    });
}

// A completion routine runs on the issuing thread, only in an alertable wait.
// Bound wait slices only while that thread actually has a pending directory APC.
pub(crate) fn alertable_wait(ms: u32, mut wait: impl FnMut(u32) -> u32) -> u32 {
    let (tid, start, mailbox) = kernel(|_| {
        let tid = rt::tid();
        (tid, rt::now_ns(), ensure_apc_mailbox(tid))
    });
    let Some((slot, owner)) = mailbox else {
        return wait(ms);
    };
    loop {
        let pending = kernel(|_| {
            let watches = WATCHES.lock();
            watches.iter().any(|w| {
                w.request.as_ref().is_some_and(|r| {
                    r.tid == tid && matches!(r.completion, DirectoryCompletion::Routine(_))
                })
            })
        });
        let remaining = if ms == u32::MAX {
            ms
        } else {
            let elapsed = kernel(|_| rt::now_ns()).saturating_sub(start) / 1_000_000;
            ms.saturating_sub(elapsed.min(u32::MAX as u64) as u32)
        };
        let slice = if pending {
            remaining.min(10)
        } else {
            remaining
        };
        let mut parked = false;
        let mut park = || {
            parked = true;
            wait(slice)
        };
        let mut invoke = |routine, error, bytes, over| {
            kernel(|teb| crate::win64_extended::callback(routine, [u64::from(error), bytes, over], teb));
            0u32
        };
        let result = derpl_bridge::alertable_wait(slot, owner, &mut park, &mut invoke);
        kernel(|_| APC_MAILBOXES.with(sweep_retiring_mailboxes));
        if result == 0xc0 {
            return 0xc0; // WAIT_IO_COMPLETION
        }
        // Nested alertable wait while draining returns 258 immediately without parking.
        if result == 258 && !parked {
            return 258;
        }
        if result != 258 || !pending || remaining == 0 {
            return result;
        }
    }
}

static WATCHES: Mutex<Vec<DirectoryWatch>> = Mutex::new(Vec::new());

fn valid_filter(filter: u32) -> bool {
    filter != 0 && filter & !0x17f == 0
}

fn first_change(path: Option<String>, subtree: u32, filter: u32) -> Result<u64, u32> {
    let path = path.filter(|s| !s.is_empty()).ok_or(87u32)?;
    if !valid_filter(filter) { return Err(87); }
    let key = canonical_lock_key(path.strip_prefix(r"\\?\").unwrap_or(&path));
    let key = if key.starts_with('/') { key } else {
        canonical_lock_key(&format!("{}/{}", rt::current_dir(), key))
    };
    if key == canonical_lock_key(HOSTS_DIR) { ensure_hosts_file(); }
    let (attrs, _) = rt::file_metadata(&path).ok_or(3u32)?;
    if attrs & 16 == 0 { return Err(267); }
    let event = rt::event(0, 0, 1);
    if event == 0 { return Err(8); }
    WATCHES.lock().push(DirectoryWatch {
        path: key, subtree: subtree != 0, filter, handle: event, request: None,
    });
    Ok(event)
}

fn relative_change<'a>(directory: &str, path: &'a str, subtree: bool) -> Option<&'a str> {
    let name = path.strip_prefix(directory.trim_end_matches('/'))?.strip_prefix('/')?;
    (!name.is_empty() && (subtree || !name.contains('/'))).then_some(name)
}

fn write_change(buf: u64, len: usize, action: u32, name: &str) -> usize {
    let name: Vec<u16> = name.replace('/', "\\").encode_utf16().collect();
    let size = (12 + name.len() * 2 + 3) & !3;
    if size > len { return 0; } // Overflow requests a directory rescan.
    put(buf, [0u32, action, (name.len() * 2) as u32]);
    copy(buf + 12, &name);
    size
}

pub(crate) fn notify_file_write(handle: u64) {
    if !WATCHES.lock().is_empty() && let Some(path) = rt::file_path(handle) {
        notify_directory_change(&path, 3, 0x18);
    }
}

/// Called after successful mutations, with FILE_ACTION_* and FILE_NOTIFY_CHANGE_*.
pub(crate) fn notify_directory_change(path: &str, action: u32, filter: u32) {
    let mut wake = WakeList::default();
    let mut watches = WATCHES.lock();
    if watches.is_empty() { return; }
    let path = path.trim_end_matches(['/', '\\']);
    let key = canonical_lock_key(path);
    watches.retain_mut(|watch| {
        if watch.filter & filter == 0 { return true; }
        let Some(name) = relative_change(&watch.path, &key, watch.subtree) else { return true };
        let Some(request) = watch.request.take() else {
            rt::set_event(watch.handle);
            return true;
        };
        let name = &path[path.len() - name.len()..];
        let count = write_change(request.buf, request.len, action, name);
        request.finish(Ok(count), &mut wake);
        false
    });
}

pub(crate) fn cancel_directory_io(handle: u64, over: u64, current_thread: bool) -> bool {
    let mut wake = WakeList::default();
    let mut found = false;
    WATCHES.lock().retain_mut(|watch| {
        if watch.handle != handle { return true; }
        let Some(req) = watch.request.as_ref() else { return true };
        if (over != 0 && req.over != over) || (current_thread && req.tid != rt::tid()) {
            return true;
        }
        let req = watch.request.take().unwrap();
        req.finish(Err(CANCELLED), &mut wake);
        found = true;
        false
    });
    found
}

// Chromium deliberately requests one DWORD and rescans on a zero-byte completion.
fn valid_change_buffer(buf: u64, len: u32) -> bool {
    buf >= 65536 && buf & 3 == 0 && len != 0 && buf.checked_add(u64::from(len)).is_some()
}

fn read_changes(
    dir: u64,
    buf: u64,
    len: u32,
    subtree: u32,
    filter: u32,
    bytes: u64,
    over: u64,
    callback: u64,
) -> Result<u32, u32> {
    if !valid_change_buffer(buf, len)
        || !valid_filter(filter)
        || (over == 0 && (bytes == 0 || callback != 0))
    {
        return Err(87);
    }
    let sync = over == 0;
    let event = if sync { rt::event(0, 0, 1) } else { 0 };
    if sync && event == 0 {
        return Err(8);
    }
    // A private synchronous request must not post to the directory's IOCP.
    let mut local = [0u64, 0, 0, event | 1];
    let over = if sync {
        local.as_mut_ptr() as u64
    } else {
        over
    };
    let result = (|| {
        let mut watches = WATCHES.lock();
        let (path, attrs, _) = rt::file_handle_info(dir).ok_or(6u32)?;
        if attrs & 16 == 0 {
            return Err(267);
        }
        let completion = if callback == 0 {
            DirectoryCompletion::Overlapped(Completion::begin(rt::pid(), dir, 0, over)?)
        } else {
            // hEvent is application-owned for completion routines.
            if over < 65536
                || over.checked_add(32).is_none()
                || callback < 65536
                || crate::win64_sync_once::association(rt::pid(), dir).is_some()
            {
                return Err(87);
            }
            put(over + 8, 0u64);
            put(over, crate::win64_overlapped::PENDING);
            DirectoryCompletion::Routine(callback)
        };
        watches.push(DirectoryWatch {
            path: canonical_lock_key(&path),
            subtree: subtree != 0,
            filter,
            handle: dir,
            request: Some(DirectoryRead {
                tid: rt::tid(),
                buf,
                len: len as usize,
                over,
                completion,
            }),
        });
        drop(watches);
        if sync {
            if rt::wait_single(event, u32::MAX) != 0 {
                cancel_directory_io(dir, over, false);
                return Err(6);
            }
            if local[0] != 0 {
                return Err(CANCELLED);
            }
            put(bytes, local[1] as u32);
        }
        Ok(1)
    })();
    if sync {
        rt::close_handle(event);
    }
    result
}

fn system_message(id: u32) -> Option<&'static str> {
    let code = if id >> 16 == 0x8007 { id & 0xffff } else { id };
    Some(match code {
        0 => "The operation completed successfully.",
        2 => "The system cannot find the file specified.",
        3 => "The system cannot find the path specified.",
        5 => "Access is denied.",
        6 => "The handle is invalid.",
        8 => "Not enough memory resources are available to process this command.",
        13 => "The data is invalid.",
        14 => "Not enough storage is available to complete this operation.",
        18 => "There are no more files.",
        32 => "The process cannot access the file because it is being used by another process.",
        33 => "The process cannot access the file because another process has locked a portion of the file.",
        38 => "Reached the end of the file.",
        50 => "The request is not supported.",
        80 => "The file exists.",
        87 => "The parameter is incorrect.",
        109 => "The pipe has been ended.",
        112 => "There is not enough space on the disk.",
        120 => "This function is not supported on this system.",
        122 => "The data area passed to a system call is too small.",
        123 => "The filename, directory name, or volume label syntax is incorrect.",
        126 => "The specified module could not be found.",
        127 => "The specified procedure could not be found.",
        183 => "Cannot create a file when that file already exists.",
        203 => "The system could not find the environment option that was entered.",
        234 => "More data is available.",
        258 => "The wait operation timed out.",
        259 => "No more data is available.",
        267 => "The directory name is invalid.",
        995 => "The I/O operation has been aborted because of either a thread exit or an application request.",
        996 => "Overlapped I/O event is not in a signaled state.",
        997 => "Overlapped I/O operation is in progress.",
        1168 => "Element not found.",
        1400 => "Invalid window handle.",
        1460 => "This operation returned because the timeout period expired.",
        10054 => "An existing connection was forcibly closed by the remote host.",
        10060 => "A connection attempt failed because the connected party did not properly respond after a period of time, or established connection failed because connected host has failed to respond.",
        10061 => "No connection could be made because the target machine actively refused it.",
        11001 => "No such host is known.",
        _ => return None,
    })
}

fn message_string(template: &str, unicode: bool, args: u64) -> Result<String, u32> {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' { out.push(ch); continue; }
        match chars.next().ok_or(87u32)? {
            '0' => break,
            'n' => out.push_str("\r\n"),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'b' => out.push(' '),
            digit @ '1'..='9' => {
                if args == 0 { return Err(87); }
                let mut index = digit as u64 - '0' as u64;
                if let Some(second) = chars.next_if(char::is_ascii_digit) {
                    index = index * 10 + second as u64 - '0' as u64;
                }
                let arg = get::<u64>(args.checked_add((index - 1) * 8).ok_or(87u32)?).ok_or(87u32)?;
                let mut spec = String::new();
                if chars.next_if_eq(&'!').is_some() {
                    loop {
                        let c = chars.next().ok_or(87u32)?;
                        if c == '!' { break; }
                        spec.push(c);
                    }
                }
                let value = match spec.as_str() {
                    "d" | "i" | "ld" => format!("{}", arg as i32),
                    "u" | "lu" => format!("{}", arg as u32),
                    "x" => format!("{:x}", arg as u32),
                    "X" => format!("{:X}", arg as u32),
                    "" | "s" | "S" | "hs" | "ls" | "ws" => {
                        let utf16 = match spec.as_str() {
                            "ls" | "ws" => true, "hs" => false, "S" => !unicode, _ => unicode,
                        };
                        (if utf16 { wide(arg) } else { ansi(arg) }).ok_or(87u32)?
                    }
                    _ => return Err(87),
                };
                out.push_str(&value);
                if out.len() > 131072 { return Err(234); }
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn format_message(unicode: bool, flags: u32, src: u64, id: u32, dst: u64, size: u32, args: u64) -> u32 {
    let allocate = flags & 0x100 != 0;
    if dst == 0 { return fail(87); }
    if allocate { put(dst, 0u64); }
    let text = if flags & 0x400 != 0 {
        if flags & 0x1800 != 0 { return fail(87); }
        let Some(template) = (if unicode { wide(src) } else { ansi(src) }) else { return fail(87) };
        if flags & 0x200 != 0 { template } else {
            match message_string(&template, unicode, args) {
                Ok(text) => text, Err(e) => return fail(e),
            }
        }
    } else if flags & 0x1000 != 0 {
        let Some(msg) = system_message(id) else { return fail(317) };
        if flags & 0xff == 0 { format!("{msg}\r\n") } else { String::from(msg) }
    } else { return fail(87); };
    let units = if unicode { text.encode_utf16().count() } else { text.len() };
    let width = if unicode { 2 } else { 1 };
    if (units + 1) * width > 65536 { return fail(234); }
    let count = units as u32 + 1;
    let buf = if allocate {
        let cap = size.max(count) as usize;
        if cap * width > 65536 { return fail(234); }
        let ptr = rt::alloc(cap * width, false);
        if ptr == 0 { return fail(8); }
        put(dst, ptr);
        ptr
    } else {
        if size < count { return fail(122); }
        dst
    };
    if unicode { write_text(&text, buf, count); } else { write_ansi(&text, buf, count); }
    count - 1
}

win64_fn! {
pub(crate) fn FindFirstChangeNotificationW(path: u64, subtree: u32, filter: u32) -> u64 {
    kernel(|_| first_change(wide(path), subtree, filter)).unwrap_or_else(|e| { fail(e); u64::MAX })
}
pub(crate) fn FindFirstChangeNotificationA(path: u64, subtree: u32, filter: u32) -> u64 {
    kernel(|_| first_change(ansi(path), subtree, filter)).unwrap_or_else(|e| { fail(e); u64::MAX })
}
pub(crate) fn FindNextChangeNotification(handle: u64) -> u32 {
    kernel(|_| {
        let watches = WATCHES.lock();
        if watches.iter().any(|w| w.handle == handle && w.request.is_none())
            && rt::reset_event(handle) { 1 } else { fail(6) }
    })
}
pub(crate) fn FindCloseChangeNotification(handle: u64) -> u32 {
    kernel(|_| {
        let mut watches = WATCHES.lock();
        let Some(pos) = watches.iter().position(|w| w.handle == handle && w.request.is_none()) else { return fail(6) };
        watches.swap_remove(pos);
        drop(watches);
        if rt::close_handle(handle) { 1 } else { fail(6) }
    })
}
pub(crate) fn ReadDirectoryChangesW(dir: u64, buf: u64, len: u32, subtree: u32, filter: u32, bytes: u64, over: u64, callback: u64) -> u32 {
    kernel(|_| read_changes(dir, buf, len, subtree, filter, bytes, over, callback)).unwrap_or_else(fail)
}

pub(crate) fn FormatMessageW(flags: u32, src: u64, id: u32, _lang: u32, dst: u64, size: u32, args: u64) -> u32 {
    kernel(|_| format_message(true, flags, src, id, dst, size, args))
}
pub(crate) fn FormatMessageA(flags: u32, src: u64, id: u32, _lang: u32, dst: u64, size: u32, args: u64) -> u32 {
    kernel(|_| format_message(false, flags, src, id, dst, size, args))
}

pub(crate) fn GetLogicalProcessorInformation(buf: u64, len_ptr: u64) -> u32 {
    let Some(cap) = get::<u32>(len_ptr) else { return fail(87) };
    let n = cpu_count().min(64);
    let required = ((4 * n + 3) * 32) as u32;
    put(len_ptr, required);
    if buf == 0 || cap < required { return fail(122); }

    let mut dst = buf;
    let mut emit = |record| {
        put(dst, record);
        dst += 32;
    };
    let all = cpu_mask(n);
    for i in 0..n { emit(topology_record(1 << i, 0)); }
    emit(topology_record(all, 1));
    for i in 0..n {
        let mask = 1 << i;
        emit(cache(mask, 1, 8, 32 << 10, 2));
        emit(cache(mask, 1, 8, 32 << 10, 1));
        emit(cache(mask, 2, 16, 2 << 20, 0));
    }
    emit(cache(all, 3, 12, 24 << 20, 0));
    emit(topology_record(all, 3));
    1
}

pub(crate) fn GetCurrentProcessorNumber() -> u32 {
    rt::cpu_index_fast().unwrap_or_else(|| kernel(|_| rt::cpu_index()))
}

pub(crate) fn GetFileInformationByHandle(handle: u64, info: u64) -> u32 {
    if info == 0 { return fail(87); }
    kernel(|_| {
        let Some(file) = FileInfo::lookup(handle) else { return Err(6) };
        let [created, accessed, modified, _] = file.times();
        let index = file.path.as_deref().map_or(handle as u32, |path| {
            path.bytes().fold(0x811c_9dc5u32, |hash, b| (hash ^ u32::from(b)).wrapping_mul(0x0100_0193))
        });
        put(info, file.attrs);
        put(info + 4, [created, accessed, modified]);
        put(info + 28, [0x414c_554d, (file.bytes >> 32) as u32, file.bytes as u32, 1, 0, index]);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetFileInformationByHandleEx(handle: u64, class: u32, info: u64, size: u32) -> u32 {
    if info == 0 { return fail(87); }
    kernel(|_| {
        let Some(file) = FileInfo::lookup(handle) else { return Err(6) };
        match class {
            0 if size >= 40 => {
                put(info, file.times());
                put(info + 32, [file.attrs, 0]);
            }
            1 if size >= 24 => {
                put(info, [file.bytes.saturating_add(4095) & !4095, file.bytes]);
                put(info + 16, 1u32);
                put(info + 20, [0, u8::from(file.attrs & 16 != 0), 0, 0]);
            }
            2 => {
                let Some(path) = file.path else { return Err(6) };
                let name = path.replace('/', "\\");
                let relative = name.strip_prefix("C:").or_else(|| name.strip_prefix("c:")).unwrap_or(&name);
                let units: Vec<u16> = core::iter::once(b'\\' as u16)
                    .chain(relative.trim_start_matches('\\').encode_utf16()).collect();
                let bytes = units.len() * 2;
                if (size as usize) < 4 + bytes { return Err(234); }
                put(info, bytes as u32);
                copy(info + 4, &units);
            }
            9 if size >= 8 => { put(info, [file.attrs, 0]); }
            0 | 1 | 9 => return Err(122),
            _ => return Err(50),
        }
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn SetFileInformationByHandle(handle: u64, class: u32, info: u64, size: u32) -> u32 {
    if info == 0 || size == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    kernel(|teb| {
        let Some(src_path) = rt::file_path(handle) else {
            return Err(ERROR_INVALID_HANDLE);
        };
        match class {
            FILE_BASIC_INFO => {
                if size < 40 || get::<[u8; 40]>(info).is_none() {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                Ok(1)
            }
            FILE_RENAME_INFO | FILE_RENAME_INFO_EX => {
                let req = parse_rename_info(info, size, class == FILE_RENAME_INFO_EX)?;
                let root_path = if req.root_dir != 0 {
                    Some(rt::file_path(req.root_dir).ok_or(ERROR_INVALID_HANDLE)?)
                } else {
                    None
                };
                let cwd = rt::current_dir();
                let dst_path =
                    resolve_rename_destination(&src_path, root_path.as_deref(), &req.file_name, &cwd);
                if canonical_lock_key(&src_path) == canonical_lock_key(&dst_path) {
                    return Ok(1);
                }
                if rt::move_file(teb, &src_path, &dst_path, req.replace_if_exists) != 0 {
                    update_lock_keys_on_rename(&src_path, &dst_path);
                    rt::update_file_path(handle, &dst_path);
                    return Ok(1);
                }
                if req.replace_if_exists
                    && rt::copy_file(teb, &src_path, &dst_path, false) != 0
                    && rt::delete_file(teb, &src_path) != 0
                {
                    update_lock_keys_on_rename(&src_path, &dst_path);
                    rt::update_file_path(handle, &dst_path);
                    return Ok(1);
                }
                // rt::move_file / rt::copy_file already set the Win32 last error.
                Ok(0)
            }
            FILE_DISPOSITION_INFO => {
                let delete = get::<u8>(info).ok_or(ERROR_INVALID_PARAMETER)? != 0;
                let mut pending = DELETE_ON_CLOSE.lock();
                if delete {
                    pending.insert(handle);
                } else {
                    pending.remove(&handle);
                }
                DELETE_ON_CLOSE_COUNT.store(pending.len(), Ordering::Release);
                Ok(1)
            }
            FILE_DISPOSITION_INFO_EX => {
                if size < 4 {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                let flags = get::<u32>(info).ok_or(ERROR_INVALID_PARAMETER)?;
                let delete = (flags & 1) != 0;
                let mut pending = DELETE_ON_CLOSE.lock();
                if delete {
                    pending.insert(handle);
                } else {
                    pending.remove(&handle);
                }
                DELETE_ON_CLOSE_COUNT.store(pending.len(), Ordering::Release);
                Ok(1)
            }
            FILE_ALLOCATION_INFO | FILE_END_OF_FILE_INFO => {
                if size < 8 {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                let new_len = get::<i64>(info).ok_or(ERROR_INVALID_PARAMETER)?;
                if new_len < 0 {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                rt::resize_file(handle, new_len as u64)?;
                notify_file_write(handle);
                Ok(1)
            }
            FILE_IO_PRIORITY_HINT_INFO => {
                if size < 4 || get::<u32>(info).is_none() {
                    return Err(ERROR_INVALID_PARAMETER);
                }
                Ok(1)
            }
            _ => Err(ERROR_NOT_SUPPORTED),
        }
    })
    .unwrap_or_else(fail)
}

pub(crate) fn GetFileTime(handle: u64, created: u64, accessed: u64, written: u64) -> u32 {
    let Some([birth, access, write, _]) = kernel(|_| FileInfo::lookup(handle).map(|file| file.times())) else {
        return fail(6);
    };
    put(created, birth);
    put(accessed, access);
    put(written, write);
    1
}

pub(crate) fn SetFileTime(handle: u64, _created: u64, _accessed: u64, _written: u64) -> u32 {
    if valid_file(handle) { 1 } else { fail(6) }
}

pub(crate) fn SetFileAttributesW(path: u64, _attrs: u32) -> u32 {
    if kernel(|_| wide(path).is_some()) { 1 } else { fail(87) }
}

pub(crate) fn LockFile(handle: u64, off_lo: u32, off_hi: u32, len_lo: u32, len_hi: u32) -> u32 {
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(len_lo) | (u64::from(len_hi) << 32);
    lock_file_range(handle, start, len, true, true)
}

pub(crate) fn UnlockFile(handle: u64, off_lo: u32, off_hi: u32, len_lo: u32, len_hi: u32) -> u32 {
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(len_lo) | (u64::from(len_hi) << 32);
    unlock_file_range(handle, start, len)
}

pub(crate) fn LockFileEx(
    handle: u64,
    flags: u32,
    reserved: u32,
    low: u32,
    high: u32,
    overlapped: u64,
) -> u32 {
    if reserved != 0 || overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let (Some(off_lo), Some(off_hi)) = (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20))
    else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(low) | (u64::from(high) << 32);
    let exclusive = (flags & LOCKFILE_EXCLUSIVE_LOCK) != 0;
    let fail_immediately = (flags & LOCKFILE_FAIL_IMMEDIATELY) != 0;
    lock_file_range(handle, start, len, exclusive, fail_immediately)
}

pub(crate) fn UnlockFileEx(
    handle: u64,
    reserved: u32,
    low: u32,
    high: u32,
    overlapped: u64,
) -> u32 {
    if reserved != 0 || overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let (Some(off_lo), Some(off_hi)) = (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20))
    else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let start = u64::from(off_lo) | (u64::from(off_hi) << 32);
    let len = u64::from(low) | (u64::from(high) << 32);
    unlock_file_range(handle, start, len)
}

pub(crate) fn SetHandleInformation(handle: u64, mask: u32, flags: u32) -> u32 {
    if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
        return kernel(|_|crate::win64_multiprocess::pipe_flags(handle,mask,flags)).map_or_else(fail,|_|1);
    }
    if let Some(result) = kernel(|_| rt::set_mapping_flags(handle, mask, flags)) {
        return result.map(|_| 1).unwrap_or_else(fail);
    }
    if handle == 0 || handle == u64::MAX { fail(6) } else { 1 }
}

pub(crate) fn SetCurrentDirectoryW(path: u64) -> u32 {
    kernel(|_| {
        let Some(path) = wide(path).filter(|p| !p.is_empty()) else { return Err(87) };
        rt::set_current_dir(path);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetWindowsDirectoryA(buf: u64, size: u32) -> u32 {
    if buf == 0 || size < 11 { return 11; }
    write_ansi(WINDOWS, buf, size) - 1
}

pub(crate) fn GetWindowsDirectoryW(buf: u64, size: u32) -> u32 {
    if buf == 0 || size < 11 { return 11; }
    write_text(WINDOWS, buf, size) - 1
}

pub(crate) fn ExpandEnvironmentStringsA(src: u64, dst: u64, size: u32) -> u32 {
    kernel(|_| {
        let Some(source) = ansi(src) else { return Err(87) };
        let vars = rt::env_map();
        let mut text = String::new();
        let mut tail = source.as_str();
        while let Some((prefix, token)) = tail.split_once('%') {
            text.push_str(prefix);
            let Some((key, rest)) = token.split_once('%') else {
                text.push('%');
                tail = token;
                break;
            };
            if let Some((_, value)) = vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                text.push_str(value);
            } else {
                text.push('%');
                text.push_str(key);
                text.push('%');
            }
            tail = rest;
        }
        text.push_str(tail);
        write_ansi(&text, dst, size);
        Ok(text.len() as u32 + 1)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetEnvironmentStrings() -> u64 {
    kernel(|_| {
        let mut bytes = Vec::new();
        for (key, value) in rt::env_map() {
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(b'=');
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
        }
        if bytes.is_empty() { bytes.push(0); }
        bytes.push(0);
        let dst = rt::alloc(bytes.len(), false);
        copy(dst, &bytes);
        dst
    })
}

pub(crate) fn FreeEnvironmentStringsA(ptr: u64) -> u32 { rt::free(ptr) as u32 }

pub(crate) fn QueryFullProcessImageNameA(process: u64, flags: u32, dst: u64, size: u64) -> u32 {
    crate::win64_multiprocess::info::query_image(process,flags,dst,size,false)
}

pub(crate) fn K32GetProcessMemoryInfo(_proc: u64, counters: u64, cb: u32) -> u32 {
    if counters == 0 || cb < 72 { return fail(122); }
    let (used, reserved) = kernel(|_| {
        let (free, reserved) = rt::memory_usage();
        (ram_bytes().saturating_sub(free), reserved)
    });
    put(counters, [72u32, 0]);
    put(counters + 8, [used, used, 0, 0, 0, 0, reserved, reserved]);
    1
}

pub(crate) fn HeapSetInformation(_heap: u64, _class: u32, _info: u64, _len: usize) -> u32 { 1 }
pub(crate) fn HeapValidate(_heap: u64, _flags: u32, mem: u64) -> u32 {
    if mem == 0 {
        return 1;
    }
    if crate::derpl_bridge::wh_chunk_lookup(mem) != 0 {
        return u32::from(crate::win64_heap::size(mem).is_some());
    }
    1
}
pub(crate) fn HeapCompact(_heap: u64, _flags: u32) -> usize { 4096 }
pub(crate) fn FlushInstructionCache(_proc: u64, _base: u64, _size: usize) -> u32 {
    fence(Ordering::SeqCst);
    1
}

pub(crate) fn ReadProcessMemory(_proc: u64, base: u64, buf: u64, size: usize, read_out: u64) -> u32 {
    if size == 0 { put(read_out, 0usize); return 1; }
    if base == 0 || buf == 0 || base.checked_add(size as u64).is_none() || buf.checked_add(size as u64).is_none() {
        return fail(299);
    }
    let mut scratch = [0u8; 256];
    let backward = buf > base && buf - base < size as u64;
    let mut transferred = 0;
    while transferred < size {
        let count = scratch.len().min(size - transferred);
        let offset = if backward { size - transferred - count } else { transferred };
        let chunk = &mut scratch[..count];
        if !read_bytes(base + offset as u64, chunk) || !copy(buf + offset as u64, chunk) {
            put(read_out, transferred);
            return fail(299);
        }
        transferred += count;
    }
    put(read_out, size);
    1
}

pub(crate) fn SystemTimeToTzSpecificLocalTime(_tz: u64, utc: u64, local: u64) -> u32 { system_time(utc, local) }
pub(crate) fn TzSpecificLocalTimeToSystemTime(_tz: u64, local: u64, utc: u64) -> u32 { system_time(local, utc) }

pub(crate) fn CreatePipe(read_out: u64, write_out: u64, _sec: u64, _size: u32) -> u32 {
    if read_out == 0 || write_out == 0 { return fail(87); }
    kernel(|_| {
        let mut table = PIPES.lock();
        let read = table.next;
        let Some(next) = read.checked_add(2) else { return Err(8) };
        table.next = next;
        table.buffers.insert(read, VecDeque::new());
        table.refs.insert(read, (1, 1));
        PIPE_COUNT.store(table.buffers.len(), Ordering::Release);
        put(read_out, read);
        put(write_out, read + 1);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn PeekNamedPipe(pipe: u64, buf: u64, buf_size: u32, read_out: u64, avail_out: u64, left_out: u64) -> u32 {
    kernel(|_| {
        if crate::win64_multiprocess::is_named_pipe_handle(pipe) {
            let cap = if buf == 0 { 0 } else { (buf_size as usize).min(64 * 1024) };
            let mut tmp = alloc::vec![0u8; cap];
            let Some(res) = crate::win64_multiprocess::named_pipe_peek(pipe, &mut tmp) else {
                return Err(6);
            };
            let (copied, avail) = res?;
            if copied > 0 && buf != 0 {
                copy(buf, &tmp[..copied]);
            }
            put(read_out, copied as u32);
            put(avail_out, avail.min(u32::MAX as usize) as u32);
            put(left_out, 0u32);
            return Ok(1);
        }
        let table = PIPES.lock();
        if table.refs.get(&pipe).is_none_or(|&(r, _)| r == 0) {
            return Err(6);
        }
        let Some(bytes) = table.buffers.get(&pipe) else { return Err(6) };
        let count = if buf == 0 { 0 } else { bytes.len().min(buf_size as usize) };
        let (front, back) = bytes.as_slices();
        let first = front.len().min(count);
        if first > 0 { copy(buf, &front[..first]); }
        if count > first { copy(buf + first as u64, &back[..count - first]); }
        put(read_out, count as u32);
        put(avail_out, bytes.len().min(u32::MAX as usize) as u32);
        put(left_out, 0u32);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn ProcessPrng(buf: u64, len: usize) -> u32 {
    if len == 0 {
        return 1;
    }
    if buf == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let mut off = 0usize;
    while off < len {
        let chunk = (len - off).min(u32::MAX as usize) as u32;
        if !rt::fill_random(buf.wrapping_add(off as u64), chunk) {
            return 0;
        }
        off += chunk as usize;
    }
    1
}

pub(crate) fn GetTempFileNameW(
    path_name: u64,
    prefix: u64,
    unique: u32,
    out_buf: u64,
) -> u32 {
    static TEMP_SEQ: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);
    if path_name == 0 || out_buf == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    kernel(|teb| {
        let Some(dir_raw) = wide(path_name) else {
            return fail(ERROR_INVALID_PARAMETER);
        };
        let pfx_raw = wide(prefix).unwrap_or_default();
        let pfx: String = pfx_raw.chars().take(3).collect();
        let dir = dir_raw.trim_end_matches(['\\', '/']);
        let id = if unique != 0 {
            unique & 0xffff
        } else {
            let mut n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed) & 0xffff;
            if n == 0 {
                n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed) & 0xffff;
            }
            n.max(1)
        };
        let full = if dir.is_empty() {
            format!(r"C:\tmp\{pfx}{id:04X}.tmp")
        } else {
            format!(r"{dir}\{pfx}{id:04X}.tmp")
        };
        if unique == 0 {
            let _ = rt::ensure_directory(if dir.is_empty() { r"C:\tmp" } else { dir });
            if !rt::create_empty_file(teb, &full) {
                return 0;
            }
        }
        let units: Vec<u16> = full.encode_utf16().chain(core::iter::once(0)).collect();
        copy(out_buf, &units);
        rt::error(0);
        id
    })
}

pub(crate) fn GetComputerNameExW(_name_type: u32, buf: u64, size_ptr: u64) -> u32 {
    const NAME: &[u16] = &[b'A' as u16, b'L' as u16, b'U' as u16, b'M' as u16, b'I' as u16, b'N' as u16, b'O' as u16, b'S' as u16];
    let Some(cap) = get::<u32>(size_ptr) else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let needed = (NAME.len() + 1) as u32;
    if buf == 0 || cap < needed {
        put(size_ptr, needed);
        return fail(234); // ERROR_MORE_DATA
    }
    copy(buf, NAME);
    put(buf + (NAME.len() * 2) as u64, 0u16);
    put(size_ptr, NAME.len() as u32);
    1
}

pub(crate) fn lstrlenW(s: u64) -> i32 {
    if s == 0 {
        return 0;
    }
    let mut len = 0i32;
    while len < 1 << 20 {
        match get::<u16>(s.wrapping_add((len as u64) * 2)) {
            Some(0) | None => break,
            Some(_) => len += 1,
        }
    }
    len
}

pub(crate) fn ReadFileEx(
    handle: u64,
    buf: u64,
    len: u32,
    overlapped: u64,
    completion_routine: u64,
) -> u32 {
    if overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let offset = match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
        (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
        _ => return fail(ERROR_INVALID_PARAMETER),
    };
    match rt::read_file_raw(handle, buf, len, offset) {
        Ok(read) => {
            let (error, status) = read_file_ex_completion_status(len, read);
            put(overlapped, status);
            put(overlapped + 8, u64::from(read));
            if completion_routine != 0 {
                kernel(|_| queue_io_apc(rt::tid(), completion_routine, error, u64::from(read), overlapped));
            }
            rt::error(0);
            1
        }
        Err(err) => fail(err),
    }
}

pub(crate) fn WriteFileEx(
    handle: u64,
    buf: u64,
    len: u32,
    overlapped: u64,
    completion_routine: u64,
) -> u32 {
    if overlapped == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let offset = match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
        (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
        _ => return fail(ERROR_INVALID_PARAMETER),
    };
    match rt::write_file_raw(handle, buf, len, offset) {
        Ok(written) => {
            put(overlapped, 0u64);
            put(overlapped + 8, u64::from(written));
            if completion_routine != 0 {
                kernel(|_| queue_io_apc(rt::tid(), completion_routine, 0, u64::from(written), overlapped));
            }
            rt::error(0);
            1
        }
        Err(err) => fail(err),
    }
}

fn win32_error_to_ntstatus(err: u32) -> i32 {
    match err {
        0 => 0,
        5 => -1073741790i32,   // STATUS_ACCESS_DENIED (0xC0000022)
        6 => -1073741816i32,   // STATUS_INVALID_HANDLE (0xC0000008)
        38 => -1073741807i32,  // STATUS_END_OF_FILE (0xC0000011)
        87 => -1073741811i32,  // STATUS_INVALID_PARAMETER (0xC000000D)
        109 => -1073741493i32, // STATUS_PIPE_BROKEN (0xC000014B)
        _ => -1073741823i32,   // STATUS_UNSUCCESSFUL (0xC0000001)
    }
}

pub(crate) fn NtReadFile(
    handle: u64,
    event: u64,
    _apc_routine: u64,
    _apc_context: u64,
    io_status_block: u64,
    buf: u64,
    len: u32,
    byte_offset_ptr: u64,
    _key: u64,
) -> i32 {
    if io_status_block == 0 {
        return -1073741811i32; // STATUS_INVALID_PARAMETER
    }
    let offset = get::<i64>(byte_offset_ptr).and_then(|v| (v >= 0).then_some(v as u64));
    let (status, info) = match rt::read_file_raw(handle, buf, len, offset) {
        Ok(0) if len > 0 => (-1073741807i32, 0u64), // STATUS_END_OF_FILE
        Ok(n) => (0i32, u64::from(n)),
        Err(err) => (win32_error_to_ntstatus(err), 0u64),
    };
    put(io_status_block, status as u32 as u64);
    put(io_status_block + 8, info);
    if event != 0 {
        let _ = rt::set_event(event);
    }
    status
}

pub(crate) fn NtWriteFile(
    handle: u64,
    event: u64,
    _apc_routine: u64,
    _apc_context: u64,
    io_status_block: u64,
    buf: u64,
    len: u32,
    byte_offset_ptr: u64,
    _key: u64,
) -> i32 {
    if io_status_block == 0 {
        return -1073741811i32; // STATUS_INVALID_PARAMETER
    }
    let offset = get::<i64>(byte_offset_ptr).and_then(|v| (v >= 0).then_some(v as u64));
    let (status, info) = match rt::write_file_raw(handle, buf, len, offset) {
        Ok(n) => (0i32, u64::from(n)),
        Err(err) => (win32_error_to_ntstatus(err), 0u64),
    };
    put(io_status_block, status as u32 as u64);
    put(io_status_block + 8, info);
    if event != 0 {
        let _ = rt::set_event(event);
    }
    status
}
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn chromium_hosts_watch_accepts_signal_only_buffer_and_reports_overflow() {
        let mut word = 0x12345678u32;
        let ptr = &raw mut word as u64;
        assert!(valid_change_buffer(ptr, 4));
        assert!(!valid_change_buffer(ptr, 0));
        assert!(!valid_change_buffer(ptr + 1, 4));
        assert!(valid_filter(0x11f));
        assert!(valid_filter(0x140));
        assert!(!valid_filter(0x80));
        let path = canonical_lock_key(HOSTS);
        let name = relative_change(&canonical_lock_key(HOSTS_DIR), &path, true).unwrap();
        assert_eq!(name, "hosts");
        assert_eq!(write_change(ptr, 4, 3, name), 0);
        assert_eq!(word, 0x12345678);
    }

    #[test]
    fn directory_changes_match_components_and_preserve_utf16_names() {
        assert_eq!(relative_change("/etc", "/etc2/hosts", true), None);
        assert_eq!(relative_change("/etc", "/etc/sub/hosts", false), None);
        assert_eq!(relative_change("/etc", "/etc/sub/hosts", true), Some("sub/hosts"));
        let mut data = [0u32; 10];
        let ptr = data.as_mut_ptr() as u64;
        assert_eq!(write_change(ptr, 12, 3, "Dir/名"), 0);
        assert_eq!(write_change(ptr, 40, 3, "Dir/名"), 24);
        assert_eq!(data[..3], [0, 3, 10]);
        assert_eq!(get::<[u16; 5]>(ptr + 12).unwrap(), [68, 105, 114, 92, 0x540d]);
    }

    #[test]
    fn format_message_lengths_inserts_and_system_codes() {
        let mut buf = [0u16; 32];
        let ptr = buf.as_mut_ptr() as u64;
        let msg = "Access is denied.\r\n";
        assert_eq!(format_message(true, 0x1200, 0, 5, ptr, 32, 0), msg.len() as u32);
        assert_eq!(String::from_utf16(&buf[..msg.len()]).unwrap(), msg);
        assert_eq!(buf[msg.len()], 0);
        let args = [42u64];
        assert_eq!(message_string("%1!u!%%%n%0end", false, args.as_ptr() as u64).unwrap(), "42%\r\n");
        assert_eq!(system_message(0x80070005), system_message(5));
        assert_eq!(system_message(0xffff), None);
    }

    #[test]
    fn windows_directory_counts_terminator_only_for_sizing() {
        let mut ansi = [0xffu8; 12];
        let mut wide = [0xffffu16; 12];
        assert_eq!(GetWindowsDirectoryA(0, 20), 11);
        assert_eq!(GetWindowsDirectoryW(0, 20), 11);
        for size in [0, 10] {
            assert_eq!(GetWindowsDirectoryA(ansi.as_mut_ptr() as u64, size), 11);
            assert_eq!(GetWindowsDirectoryW(wide.as_mut_ptr() as u64, size), 11);
        }
        assert_eq!(ansi, [0xff; 12]);
        assert_eq!(wide, [0xffff; 12]);
        assert_eq!(GetWindowsDirectoryA(ansi.as_mut_ptr() as u64, 11), 10);
        assert_eq!(GetWindowsDirectoryW(wide.as_mut_ptr() as u64, 11), 10);
        assert_eq!(&ansi[..11], b"C:\\Windows\0");
        assert!(
            wide[..11]
                .iter()
                .copied()
                .eq("C:\\Windows\0".encode_utf16())
        );
        assert_eq!((ansi[11], wide[11]), (0xff, 0xffff));
    }

    #[test]
    fn processor_information_encodes_masks_and_cache_descriptors() {
        let mut length = 0u32;
        let ptr = &raw mut length as u64;
        assert_eq!(GetLogicalProcessorInformation(0, ptr), 0);
        let n = cpu_count().min(64);
        assert_eq!(length as usize, 32 * (4 * n + 3));
        let mut records = vec![[0xffu8; 32]; length as usize / 32];
        assert_eq!(
            GetLogicalProcessorInformation(records.as_mut_ptr() as u64, ptr),
            1
        );
        for (i, record) in records[..n].iter().enumerate() {
            assert_eq!(record[..8], (1u64 << i).to_le_bytes());
            assert_eq!(record[8..], [0; 24]);
        }
        assert_eq!(records[n][..8], cpu_mask(n).to_le_bytes());
        assert_eq!(records[n][8], 1);
        assert_eq!(records[n][9..], [0; 23]);
        for i in 0..n {
            for (record, (level, ways, bytes, kind)) in records[n + 1 + 3 * i..].iter().zip([
                (1, 8, 32768u32, 2u32),
                (1, 8, 32768, 1),
                (2, 16, 2097152, 0),
            ]) {
                assert_eq!(record[..8], (1u64 << i).to_le_bytes());
                assert_eq!(record[8..16], 2u64.to_le_bytes());
                assert_eq!(record[16..20], [level, ways, 64, 0]);
                assert_eq!(record[20..24], bytes.to_le_bytes());
                assert_eq!(record[24..28], kind.to_le_bytes());
                assert_eq!(record[28..], [0; 4]);
            }
        }
        let shared = records[records.len() - 2];
        assert_eq!(shared[..8], cpu_mask(n).to_le_bytes());
        assert_eq!(shared[16..20], [3, 12, 64, 0]);
        assert_eq!(shared[20..24], (24u32 << 20).to_le_bytes());
        let package = records.last().unwrap();
        assert_eq!(package[..8], cpu_mask(n).to_le_bytes());
        assert_eq!(package[8..12], 3u32.to_le_bytes());
        assert_eq!(package[12..], [0; 20]);
    }

    #[test]
    fn process_memory_copies_multiple_chunks_and_reports_size() {
        let src: [u8; 579] = core::array::from_fn(|i| (i % 251) as u8);
        let mut dst = [0; 579];
        let mut count = usize::MAX;
        let out = &raw mut count as u64;
        assert_eq!(ReadProcessMemory(0, 0, 0, 0, out), 1);
        assert_eq!(count, 0);
        assert_eq!(ReadProcessMemory(0, 0, dst.as_mut_ptr() as u64, 1, out), 0);
        assert_eq!(
            ReadProcessMemory(
                0,
                src.as_ptr() as u64,
                dst.as_mut_ptr() as u64,
                src.len(),
                out
            ),
            1
        );
        assert_eq!(dst, src);
        assert_eq!(count, src.len());
    }

    #[test]
    fn utc_identity_preserves_all_system_time_fields() {
        let utc = [2026u16, 12, 4, 3, 7, 45, 54, 321];
        let mut local = [0u16; 8];
        let mut roundtrip = [0u16; 8];
        let local_ptr = local.as_mut_ptr() as u64;
        assert_eq!(SystemTimeToTzSpecificLocalTime(0, 0, local_ptr), 0);
        assert_eq!(
            SystemTimeToTzSpecificLocalTime(0, utc.as_ptr() as u64, local_ptr),
            1
        );
        assert_eq!(local, utc);
        assert_eq!(
            TzSpecificLocalTimeToSystemTime(0, local_ptr, roundtrip.as_mut_ptr() as u64),
            1
        );
        assert_eq!(roundtrip, utc);
    }

    #[test]
    fn anonymous_pipe_peeks_preserve_bytes_and_validate_endpoint() {
        let mut read = 0u64;
        let mut write = 0u64;
        assert_eq!(
            CreatePipe(&raw mut read as u64, &raw mut write as u64, 0, 0),
            1
        );
        assert_eq!(write, read + 1);
        assert_eq!(PeekNamedPipe(write, 0, 0, 0, 0, 0), 0);
        let key = (rt::pid(), read);
        PIPES.lock().buffers.get_mut(&key).unwrap().extend(b"hello");
        for _ in 0..2 {
            let mut out = [0u8; 2];
            let mut counts = [u32::MAX; 3];
            let ptr = counts.as_mut_ptr() as u64;
            assert_eq!(
                PeekNamedPipe(read, out.as_mut_ptr() as u64, 2, ptr, ptr + 4, ptr + 8),
                1
            );
            assert_eq!(out, *b"he");
            assert_eq!(counts, [2, 5, 0]);
        }
        {
            let mut table = PIPES.lock();
            table.buffers.remove(&key);
            PIPE_COUNT.store(table.buffers.len(), Ordering::Release);
        }
    }

    #[test]
    fn anonymous_pipe_supports_write_read_eof_and_close_cleanup() {
        let mut read = 0u64;
        let mut write = 0u64;
        assert_eq!(
            CreatePipe(&raw mut read as u64, &raw mut write as u64, 0, 0),
            1
        );
        assert!(is_pipe_handle(read));
        assert!(is_pipe_handle(write));
        assert_eq!(pipe_write(read, b"no"), Some(Err(5)));
        assert_eq!(pipe_write(write, b"hello world"), Some(Ok(11)));
        let mut buf = [0u8; 5];
        assert_eq!(pipe_read(write, &mut buf), Some(Err(5)));
        assert_eq!(pipe_read(read, &mut buf), Some(Ok(5)));
        assert_eq!(&buf, b"hello");
        assert!(pipe_close(write));
        assert!(!is_pipe_handle(write));
        assert!(!pipe_close(write));
        let mut rest = [0u8; 16];
        assert_eq!(pipe_read(read, &mut rest), Some(Ok(6)));
        assert_eq!(&rest[..6], b" world");
        assert_eq!(pipe_read(read, &mut rest), Some(Err(109)));
        assert!(pipe_close(read));
        assert!(!is_pipe_handle(read));
        assert!(!PIPES.lock().buffers.contains_key(&(rt::pid(), read)));
    }

    #[test]
    fn byte_range_locks_enforce_windows_shared_exclusive_and_overlap_rules() {
        let mut locks = Vec::new();
        let path_a = canonical_lock_key(r"C:\Data\test.db");
        let path_b = canonical_lock_key("/data/other.db");
        assert_eq!(path_a, "/data/test.db");
        assert_eq!(canonical_lock_key("/DATA/TEST.DB/"), path_a);

        // Two shared locks on overlapping ranges succeed (same and different handles).
        assert_eq!(try_lock_range(&mut locks, &path_a, 10, 0, 100, false), Ok(()));
        assert_eq!(try_lock_range(&mut locks, &path_a, 11, 50, 100, false), Ok(()));
        assert_eq!(try_lock_range(&mut locks, &path_a, 10, 25, 25, false), Ok(()));

        // Exclusive lock overlapping shared lock fails even for the same handle.
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 10, 0, 10, true),
            Err(ERROR_LOCK_VIOLATION)
        );
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 12, 149, 10, true),
            Err(ERROR_LOCK_VIOLATION)
        );

        // Adjacent non-overlapping exclusive lock succeeds.
        assert_eq!(try_lock_range(&mut locks, &path_a, 12, 150, 50, true), Ok(()));

        // Shared or exclusive overlapping an existing exclusive lock fails.
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 13, 199, 1, false),
            Err(ERROR_LOCK_VIOLATION)
        );
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 12, 150, 1, true),
            Err(ERROR_LOCK_VIOLATION)
        );

        // Different file path never conflicts.
        assert_eq!(try_lock_range(&mut locks, &path_b, 20, 0, 200, true), Ok(()));

        // High-offset u64::MAX range overlap uses u128 without overflow.
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 14, u64::MAX - 10, 100, true),
            Ok(())
        );
        assert_eq!(
            try_lock_range(&mut locks, &path_a, 15, u64::MAX - 5, 20, false),
            Err(ERROR_LOCK_VIOLATION)
        );
        // Zero-length range never conflicts.
        assert_eq!(try_lock_range(&mut locks, &path_a, 15, 160, 0, true), Ok(()));

        // Unlock requires exact (handle, start, len).
        assert_eq!(unlock_range(&mut locks, 12, 150, 49), Err(ERROR_NOT_LOCKED));
        assert_eq!(unlock_range(&mut locks, 13, 150, 50), Err(ERROR_NOT_LOCKED));
        assert_eq!(unlock_range(&mut locks, 12, 150, 50), Ok(()));
        assert_eq!(unlock_range(&mut locks, 12, 150, 50), Err(ERROR_NOT_LOCKED));

        // After unlocking exclusive [150, 200), another handle can lock it.
        assert_eq!(try_lock_range(&mut locks, &path_a, 13, 150, 50, true), Ok(()));
    }

    #[test]
    fn release_file_locks_and_delete_on_close_cleanup_handle_state() {
        let h1 = 0x7010_0001u64;
        let h2 = 0x7010_0002u64;
        {
            let mut guard = FILE_LOCKS.lock();
            assert_eq!(try_lock_range(&mut guard, "/tmp/close_test_f", h1, 0, 64, true), Ok(()));
            assert_eq!(try_lock_range(&mut guard, "/tmp/close_test_f", h2, 64, 64, true), Ok(()));
            FILE_LOCKS_COUNT.store(guard.len(), Ordering::Release);
        }

        {
            let mut pending = DELETE_ON_CLOSE.lock();
            pending.insert(h1);
            DELETE_ON_CLOSE_COUNT.store(pending.len(), Ordering::Release);
        }
        on_file_handle_close(h1, "");
        assert!(!DELETE_ON_CLOSE.lock().contains(&h1));

        {
            let locks = FILE_LOCKS.lock();
            assert!(!locks.iter().any(|l| l.handle == h1));
            assert!(locks.iter().any(|l| l.handle == h2));
        }

        release_file_locks(h2);
        assert!(!FILE_LOCKS.lock().iter().any(|l| l.handle == h2));
    }

    #[test]
    fn rename_info_parsing_and_destination_resolution_match_win32_layout() {
        let target_wide: Vec<u16> = r"\??\C:\Work\next.dat".encode_utf16().collect();
        let name_bytes = (target_wide.len() * 2) as u32;
        let mut buf = vec![0u8; 20 + name_bytes as usize];
        buf[0] = 1; // ReplaceIfExists = TRUE
        buf[8..16].copy_from_slice(&0u64.to_le_bytes()); // RootDirectory = NULL
        buf[16..20].copy_from_slice(&name_bytes.to_le_bytes());
        for (i, unit) in target_wide.iter().enumerate() {
            buf[20 + i * 2..20 + (i + 1) * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let req = parse_rename_info(buf.as_ptr() as u64, buf.len() as u32, false).unwrap();
        assert!(req.replace_if_exists);
        assert_eq!(req.root_dir, 0);
        assert_eq!(req.file_name, r"\??\C:\Work\next.dat");
        assert_eq!(
            resolve_rename_destination("/home/old.dat", None, &req.file_name, r"C:\App"),
            r"C:\Work\next.dat"
        );
        assert_eq!(
            resolve_rename_destination("/home/dir/old.dat", None, "new.dat", r"C:\App"),
            "/home/dir/new.dat"
        );
        assert_eq!(
            resolve_rename_destination("/home/dir/old.dat", Some("/mnt/sub"), "a/b.dat", r"C:\App"),
            "/mnt/sub/a/b.dat"
        );
        assert_eq!(
            resolve_rename_destination("/home/dir/old.dat", None, r"sub\c.dat", r"C:\App"),
            r"C:\App\sub\c.dat"
        );
        // Undersized buffer rejected.
        assert_eq!(
            parse_rename_info(buf.as_ptr() as u64, 19, false).err(),
            Some(ERROR_INVALID_PARAMETER)
        );
        // FileRenameInfoEx checks bit 0 of u32 Flags.
        buf[0..4].copy_from_slice(&2u32.to_le_bytes());
        let req_ex = parse_rename_info(buf.as_ptr() as u64, buf.len() as u32, true).unwrap();
        assert!(!req_ex.replace_if_exists);
        buf[0..4].copy_from_slice(&3u32.to_le_bytes());
        let req_ex2 = parse_rename_info(buf.as_ptr() as u64, buf.len() as u32, true).unwrap();
        assert!(req_ex2.replace_if_exists);
    }

    #[test]
    fn lock_file_ex_validates_reserved_and_overlapped_arguments() {
        assert_eq!(LockFileEx(1, 0, 1, 10, 0, 0x1000), 0);
        assert_eq!(LockFileEx(1, 0, 0, 10, 0, 0), 0);
        assert_eq!(UnlockFileEx(1, 1, 10, 0, 0x1000), 0);
        assert_eq!(UnlockFileEx(1, 0, 10, 0, 0), 0);
    }

    #[test]
    fn read_file_ex_eof_status_mapping() {
        assert_eq!(read_file_ex_completion_status(4096, 4096), (0, 0));
        assert_eq!(read_file_ex_completion_status(0, 0), (0, 0));
        assert_eq!(read_file_ex_completion_status(4096, 0), (38, 0xc000_0011));
    }
}
