#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{
    ansi, copy, cpu_count, cpu_mask, fail, get, kernel, put, ram_bytes, read_bytes, wide,
    write_ansi, write_text,
};
use crate::win64_runtime::cp2077 as rt;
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

win64_fn! {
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
pub(crate) fn HeapValidate(_heap: u64, _flags: u32, _mem: u64) -> u32 { 1 }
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
    _completion_routine: u64,
) -> u32 {
    let offset = if overlapped != 0 {
        match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
            (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
            _ => None,
        }
    } else {
        None
    };
    match rt::read_file_raw(handle, buf, len, offset) {
        Ok(read) => {
            if overlapped != 0 {
                put(overlapped, 0u64);
                put(overlapped + 8, u64::from(read));
            }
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
    _completion_routine: u64,
) -> u32 {
    let offset = if overlapped != 0 {
        match (get::<u32>(overlapped + 16), get::<u32>(overlapped + 20)) {
            (Some(lo), Some(hi)) => Some(u64::from(lo) | (u64::from(hi) << 32)),
            _ => None,
        }
    } else {
        None
    };
    match rt::write_file_raw(handle, buf, len, offset) {
        Ok(written) => {
            if overlapped != 0 {
                put(overlapped, 0u64);
                put(overlapped + 8, u64::from(written));
            }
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
}
