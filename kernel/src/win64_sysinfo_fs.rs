#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_cp2077::{
    ansi, copy, cpu_count, cpu_mask, fail, get, kernel, put, ram_bytes, read_bytes, wide,
    write_ansi, write_text,
};
use crate::win64_runtime::cp2077 as rt;
use alloc::{
    collections::{BTreeMap, VecDeque},
    format,
    string::String,
    vec::Vec,
};
use core::sync::atomic::{Ordering, fence};
use spin::Mutex;

const WINDOWS: &str = r"C:\Windows";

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
    fn lookup(handle: u64) -> Option<Self> {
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
    // Keyed by process ID and the read end of each anonymous byte pipe.
    buffers: BTreeMap<(u32, u64), VecDeque<u8>>,
    // Tracks (read_closed, write_closed) per live pipe so EOF / broken-pipe
    // semantics work cleanly and the entry is removed once both ends close.
    closed: BTreeMap<(u32, u64), (bool, bool)>,
}

static PIPES: Mutex<PipeTable> = Mutex::new(PipeTable {
    next: 0x4300_0000,
    buffers: BTreeMap::new(),
    closed: BTreeMap::new(),
});

pub(crate) fn reset_process_state() {
    let mut table = PIPES.lock();
    table.buffers.clear();
    table.closed.clear();
}

pub(crate) fn is_pipe_handle(handle: u64) -> bool {
    let pid = rt::pid();
    let table = PIPES.lock();
    let read_end = handle & !1;
    let is_write = (handle & 1) != 0;
    if !table.buffers.contains_key(&(pid, read_end)) {
        return false;
    }
    let (read_closed, write_closed) = table.closed.get(&(pid, read_end)).copied().unwrap_or((false, false));
    if is_write { !write_closed } else { !read_closed }
}

pub(crate) fn pipe_write(handle: u64, data: &[u8]) -> Option<Result<usize, u32>> {
    let pid = rt::pid();
    let mut table = PIPES.lock();
    let read_end = handle & !1;
    if !table.buffers.contains_key(&(pid, read_end)) {
        return None;
    }
    if (handle & 1) == 0 {
        return Some(Err(5)); // ERROR_ACCESS_DENIED: write to read end
    }
    let (read_closed, write_closed) = table.closed.get(&(pid, read_end)).copied().unwrap_or((false, false));
    if write_closed {
        return Some(Err(6)); // ERROR_INVALID_HANDLE
    }
    if read_closed {
        return Some(Err(109)); // ERROR_BROKEN_PIPE
    }
    if let Some(buf) = table.buffers.get_mut(&(pid, read_end)) {
        buf.extend(data);
    }
    Some(Ok(data.len()))
}

pub(crate) fn pipe_read(handle: u64, dst: &mut [u8]) -> Option<Result<usize, u32>> {
    let pid = rt::pid();
    let read_end = handle & !1;
    loop {
        {
            let mut table = PIPES.lock();
            if !table.buffers.contains_key(&(pid, read_end)) {
                return None;
            }
            if (handle & 1) != 0 {
                return Some(Err(5)); // ERROR_ACCESS_DENIED: read from write end
            }
            let (read_closed, write_closed) = table
                .closed
                .get(&(pid, read_end))
                .copied()
                .unwrap_or((false, false));
            if read_closed {
                return Some(Err(6)); // ERROR_INVALID_HANDLE
            }
            let buf = table.buffers.get_mut(&(pid, read_end)).unwrap();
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
            if write_closed {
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
    let pid = rt::pid();
    let mut table = PIPES.lock();
    let read_end = handle & !1;
    let is_write = (handle & 1) != 0;
    if !table.buffers.contains_key(&(pid, read_end)) {
        return false;
    }
    let state = table.closed.entry((pid, read_end)).or_insert((false, false));
    if is_write {
        if state.1 {
            return false;
        }
        state.1 = true;
    } else {
        if state.0 {
            return false;
        }
        state.0 = true;
    }
    if state.0 && state.1 {
        table.buffers.remove(&(pid, read_end));
        table.closed.remove(&(pid, read_end));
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

pub(crate) fn GetCurrentProcessorNumber() -> u32 { kernel(|_| rt::cpu_index()) }

pub(crate) fn GetFileInformationByHandle(handle: u64, info: u64) -> u32 {
    if info == 0 { return fail(87); }
    kernel(|_| {
        let Some(file) = FileInfo::lookup(handle) else { return Err(6) };
        let time = rt::clock();
        let lo = time as u32;
        let hi = (time >> 32) as u32;
        let index = file.path.as_deref().map_or(handle as u32, |path| {
            path.bytes().fold(0x811c_9dc5u32, |hash, b| (hash ^ u32::from(b)).wrapping_mul(0x0100_0193))
        });
        put(info, [file.attrs, lo, hi, lo, hi, lo, hi, 0x414c_554d,
                   (file.bytes >> 32) as u32, file.bytes as u32, 1, 0, index]);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn GetFileInformationByHandleEx(handle: u64, class: u32, info: u64, size: u32) -> u32 {
    if info == 0 { return fail(87); }
    kernel(|_| {
        let Some(file) = FileInfo::lookup(handle) else { return Err(6) };
        match class {
            0 if size >= 40 => {
                put(info, [rt::clock(); 4]);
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

pub(crate) fn SetFileInformationByHandle(handle: u64, _class: u32, info: u64, size: u32) -> u32 {
    if info == 0 || size == 0 { return fail(87); }
    if kernel(|_| rt::file_path(handle).is_none()) { return fail(6); }
    1
}

pub(crate) fn GetFileTime(handle: u64, created: u64, accessed: u64, written: u64) -> u32 {
    if !valid_file(handle) { return fail(6); }
    let time = rt::clock();
    for dst in [created, accessed, written] { put(dst, time); }
    1
}

pub(crate) fn SetFileTime(handle: u64, _created: u64, _accessed: u64, _written: u64) -> u32 {
    if valid_file(handle) { 1 } else { fail(6) }
}

pub(crate) fn SetFileAttributesW(path: u64, _attrs: u32) -> u32 {
    if kernel(|_| wide(path).is_some()) { 1 } else { fail(87) }
}

pub(crate) fn LockFileEx(_handle: u64, _flags: u32, reserved: u32, _low: u32, _high: u32, _overlapped: u64) -> u32 {
    if reserved == 0 { 1 } else { fail(87) }
}

pub(crate) fn UnlockFileEx(_handle: u64, reserved: u32, _low: u32, _high: u32, _overlapped: u64) -> u32 {
    if reserved == 0 { 1 } else { fail(87) }
}

pub(crate) fn SetHandleInformation(handle: u64, _mask: u32, _flags: u32) -> u32 {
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

pub(crate) fn QueryFullProcessImageNameA(_proc: u64, _flags: u32, dst: u64, size_ptr: u64) -> u32 {
    let Some(cap) = get::<u32>(size_ptr) else { return fail(87) };
    if dst == 0 { return fail(87); }
    kernel(|_| {
        let Some(path) = rt::module_path(0) else { return Err(6) };
        let path = path.replace('/', "\\");
        let text = if path.as_bytes().get(1) == Some(&b':') { path }
            else { format!("C:\\{}", path.trim_start_matches('\\')) };
        if cap as usize <= text.len() { return Err(122); }
        write_ansi(&text, dst, cap);
        put(size_ptr, text.len() as u32);
        Ok(1)
    }).unwrap_or_else(fail)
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
    let pid = rt::pid();
    kernel(|_| {
        let mut table = PIPES.lock();
        let read = table.next;
        let Some(next) = read.checked_add(2) else { return Err(8) };
        table.next = next;
        table.buffers.insert((pid, read), VecDeque::new());
        table.closed.remove(&(pid, read));
        put(read_out, read);
        put(write_out, read + 1);
        Ok(1)
    }).unwrap_or_else(fail)
}

pub(crate) fn PeekNamedPipe(pipe: u64, buf: u64, buf_size: u32, read_out: u64, avail_out: u64, left_out: u64) -> u32 {
    let pid = rt::pid();
    kernel(|_| {
        let table = PIPES.lock();
        if table.closed.get(&(pid, pipe)).is_some_and(|&(read_closed, _)| read_closed) {
            return Err(6);
        }
        let Some(bytes) = table.buffers.get(&(pid, pipe)) else { return Err(6) };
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
        PIPES.lock().buffers.remove(&key);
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
}
