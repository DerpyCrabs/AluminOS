//! Additional Win32 entry points used by Geekbench 7.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{
    WSASetLastError, ansi, copy, cpu_count, fail, get, kernel, put, read_bytes, wide,
};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_sync_once::{CreateWaitableTimerExW, OpenEventW, SetWaitableTimer};
use crate::win64_sysinfo_fs::{
    LockFile, UnlockFile, checked, disk_space, expand_environment, find_next, fixed,
    name_result, output, text_result,
};
use crate::win64_winhttp;
use alloc::{string::String, vec::Vec};
use aluminos_win64::derpl_ffi::{api_tables as wat, runtime_core as core_rt};
use aluminos_win64::derpl_ffi::fs_sysinfo::{self as fs, safe as wfs};
use aluminos_win64::system_abi::SystemWin32Api;

fn set_descriptor_part(sd: u64, offset: u64, value: u64, mask: u16, flags: u16) -> u32 {
    if get::<u8>(sd) != Some(1) { return fail(1338); }
    let control = get::<u16>(sd + 2).unwrap_or(0);
    if control & 0x8000 != 0 { return fail(1338); }
    put(sd + offset, value);
    put(sd + 2, (control & !mask) | flags);
    1
}

pub(crate) fn descriptor_part(sd: u64, index: u64, present: u64, out: u64, defaulted: u64) -> u32 {
    if sd == 0 || get::<u8>(sd) != Some(1) || out == 0 || (index >= 2 && present == 0) {
        return fail(87);
    }
    let control = get::<u16>(sd + 2).unwrap_or(0);
    let (presence, default_mask) = match index {
        0 => (0, 1), 1 => (0, 2), 2 => (16, 32), 3 => (4, 8), _ => return fail(87),
    };
    let exists = presence == 0 || control & presence != 0;
    let addr = if !exists {
        0
    } else if control & 0x8000 != 0 {
        match get::<u32>(sd + 4 + index * 4).unwrap_or(0) {
            0 => 0,
            off if off >= 20 && off % 4 == 0 => sd.checked_add(u64::from(off)).unwrap_or(0),
            _ => return fail(1338),
        }
    } else {
        get::<u64>(sd + 8 + index * 8).unwrap_or(0)
    };
    put(present, u32::from(exists));
    put(defaulted, u32::from(control & default_mask != 0));
    put(out, addr);
    1
}

pub(crate) fn acl_info(acl: u64) -> Option<[u32; 3]> {
    let header = get::<[u8; 8]>(acl)?;
    let len = u16::from_le_bytes([header[2], header[3]]) as usize;
    let mut bytes = alloc::vec![0; len];
    if !read_bytes(acl, &mut bytes) { return None; }
    let r = wat::wat_acl(&bytes, u32::MAX);
    (r.error == 0).then_some([r.value as u32, r.aux as u32, (r.aux >> 32) as u32])
}

pub(crate) fn reset_process_state() {
    crate::win64_security::reset();
    crate::win64_jobs::reset();
}

fn fill_times(creation: u64, exit: u64, kernel_time: u64, user_time: u64) -> u32 {
    kernel(|_| {
        let mut times = [0; 32];
        checked(wfs::wfs_times(rt::pid(), rt::clock(), &mut times))?;
        for (addr, field) in [creation, exit, kernel_time, user_time].into_iter().zip(times.chunks_exact(8)) {
            copy(addr, field);
        }
        Ok(1)
    }).unwrap_or_else(fail)
}
fn read_wide_units_opt(ptr: u64, len: i32) -> Option<Vec<u16>> {
    if ptr == 0 {
        return if len == 0 { Some(Vec::new()) } else { None };
    }
    let mut out = Vec::new();
    if len < 0 {
        for i in 0..32768u64 {
            let ch = get::<u16>(ptr + i * 2)?;
            if ch == 0 {
                break;
            }
            out.push(ch);
        }
    } else {
        let count = (len as usize).min(32768);
        out.reserve(count);
        for i in 0..count {
            out.push(get::<u16>(ptr + (i * 2) as u64)?);
        }
    }
    Some(out)
}

fn fold_u16_ascii(ch: u16) -> u16 {
    if (b'a' as u16..=b'z' as u16).contains(&ch) {
        ch - 32
    } else {
        ch
    }
}

fn version_info(path: u64, unicode: bool, handle: u64, output: Option<(u64, u32)>) -> u32 {
    if handle != 0 { put(handle, 0u32); }
    kernel(|_| {
        let Some(name) = (if unicode { wide(path) } else { ansi(path) }) else { return fail(87); };
        let resource = match crate::win64_runtime::file_version_resource(&name) {
            Ok(bytes) => bytes,
            Err(error) => return fail(error),
        };
        // Reserve a second area for ANSI queries. W queries point directly
        // into the original resource and never see converted strings.
        let size = resource.len() * 2 + 4;
        let Some((data, capacity)) = output else { return size as u32; };
        if data == 0 || data.checked_add(size as u64).is_none() { return fail(87); }
        if (capacity as usize) < size { return fail(122); }
        copy(data, &resource);
        put(data + resource.len() as u64, *b"AWin");
        1
    })
}

fn query_version(block: u64, sub: u64, data: u64, length: u64, unicode: bool) -> u32 {
    if data == 0 || length == 0 || block == 0 { return fail(87); }
    kernel(|_| {
        let Some(path) = (if unicode { wide(sub) } else { ansi(sub) }) else { return fail(87); };
        let size = get::<u16>(block).unwrap_or_default() as usize;
        if size < 6 || block.checked_add((2*size+4) as u64).is_none() { return fail(13); }
        let mut bytes = alloc::vec![0; size];
        if !crate::win64_extended::read_bytes(block, &mut bytes) { return fail(13); }
        let Some(value) = aluminos_win64::version::query(&bytes, &path) else {
            put(length, 0u32);
            return fail(1813);
        };
        let mut address = block + value.range.start as u64;
        let mut count = value.range.len();
        if value.text && unicode {
            count /= 2;
        } else if value.text {
            if get::<[u8;4]>(block + size as u64) != Some(*b"AWin") { return fail(13); }
            let units: Vec<u16> = bytes[value.range].chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0],pair[1]])).collect();
            let text = aluminos_win64::registry::encode_ansi_raw(&String::from_utf16_lossy(&units));
            address += size as u64 + 4;
            count = text.len();
            copy(address, &text);
        }
        put(data, address);
        put(length, count as u32);
        1
    })
}

fn fill_version_info(info: u64, wide: bool) -> bool {
    let Some(size) = get::<u32>(info) else { return false };
    let mut bytes = [0; 284];
    let r = wat::wat_version(wide, size, &mut bytes);
    r.error == 0 && copy(info, &bytes[..r.value as usize])
}

pub(crate) fn verify_version_info(info:u64,types:u32,conditions:u64,wide:bool)->u32 {
    let size = if wide { 284 } else { 156 };
    if get::<u32>(info) != Some(size) { return fail(87); }
    let mut bytes = [0; 284];
    let data = &mut bytes[..size as usize];
    if !read_bytes(info, data) { return fail(87); }
    let r = wat::wat_verify_version(data, wide, types, conditions);
    if r.error != 0 { fail(r.error) } else { r.value as u32 }
}

fn search_path(path: u64, file_name: u64, ext: u64, cap: u32, dst: u64, part: u64, unicode: bool) -> u32 {
    kernel(|_| {
        let read = if unicode { wide } else { ansi };
        let name = read(file_name).ok_or(87u32)?;
        let dirs = read(path).unwrap_or_default();
        let ext = read(ext).unwrap_or_default();
        let pid = rt::pid();
        for i in 0.. {
            let candidate = |wide, out: &mut [u8]| wfs::wfs_search_candidate(
                pid, dirs.as_bytes(), name.as_bytes(), ext.as_bytes(), i, wide, out,
            );
            let (bytes, r) = output(1, |out| candidate(false, out))?;
            let path = core::str::from_utf8(&bytes[..r.value as usize]).map_err(|_| 87u32)?;
            if rt::file_metadata(path).is_none() { continue; }
            let (bytes, r) = if unicode { output(2, |out| candidate(true, out))? } else { (bytes, r) };
            if dst == 0 || u64::from(cap) <= r.value { return Ok(r.value as u32 + 1); }
            copy(dst, &bytes);
            put(part, dst.checked_add(r.aux).unwrap_or(0));
            return Ok(r.value as u32);
        }
        Err(2)
    }).unwrap_or_else(fail)
}
win64_fn! {
// --- CPU / Topology / Threading ---
fn GetActiveProcessorCount(group_number: u16) -> u32 {
    checked(fs::wfs_processor_count(cpu_count() as u32, group_number.into())).map_or_else(fail, |v| v as u32)
}

fn GetActiveProcessorGroupCount() -> u16 {
    fs::wfs_processor_count(cpu_count() as u32, 0xffff).aux as u16
}

fn GetMaximumProcessorCount(group_number: u16) -> u32 {
    GetActiveProcessorCount(group_number)
}

fn GetMaximumProcessorGroupCount() -> u16 {
    GetActiveProcessorGroupCount()
}

fn GetProcessGroupAffinity(_proc: u64, group_count_ptr: u64, group_array: u64) -> u32 {
    let Some(cap) = get::<u16>(group_count_ptr) else { return fail(87) };
    kernel(|_| {
        let n = cpu_count() as u32;
        let groups = fs::wfs_processor_count(n, 0xffff).aux as u16;
        put(group_count_ptr, groups);
        if cap < groups || group_array == 0 { return fail(122); }
        let mut data = alloc::vec![0; groups as usize * 2];
        checked(wfs::wfs_group_affinity(n, &mut data)).map_or_else(fail, |_| u32::from(copy(group_array, &data)))
    })
}

fn GetThreadGroupAffinity(thread: u64, affinity_ptr: u64) -> u32 {
    if affinity_ptr == 0 { return fail(87); }
    kernel(|_| {
        let key = if thread == u64::MAX - 1 { u64::from(rt::tid()) } else { thread };
        let n = cpu_count();
        let mask = checked(fs::wfs_affinity(rt::pid(), key, 0, n as u32, 0, false))?;
        put(affinity_ptr, [mask, 0]);
        Ok(1)
    }).unwrap_or_else(fail)
}

fn SetThreadGroupAffinity(thread: u64, group_affinity: u64, prev_group_affinity: u64) -> u32 {
    let Some([mask, group]) = get::<[u64; 2]>(group_affinity) else { return fail(87) };
    let prev = crate::win64_extended::set_affinity(thread, group as u16, mask);
    if prev == 0 { return fail(87); }
    put(prev_group_affinity, [prev, 0]);
    1
}

fn GetNumaHighestNodeNumber(highest_node: u64) -> u32 {
    if highest_node == 0 {
        return fail(87);
    }
    put(highest_node, 0u32);
    1
}

fn GetNumaNodeProcessorMask(node: u8, mask_ptr: u64) -> u32 {
    if mask_ptr == 0 { return fail(87); }
    checked(fs::wfs_numa_mask(cpu_count() as u32, node.into())).map_or_else(fail, |mask| u32::from(put(mask_ptr, mask)))
}

fn GetThreadId(thread: u64) -> u32 {
    if thread == u64::MAX - 1 {
        return rt::tid();
    }
    match kernel(|_| rt::thread_id_for_handle(thread)) {
        Some(tid) => tid,
        None => fail(6),
    }
}

fn GetThreadTimes(
    _thread: u64,
    creation: u64,
    exit: u64,
    kernel_time: u64,
    user_time: u64,
) -> u32 {
    fill_times(creation, exit, kernel_time, user_time)
}

fn GetProcessTimes(
    _proc: u64,
    creation: u64,
    exit: u64,
    kernel_time: u64,
    user_time: u64,
) -> u32 {
    fill_times(creation, exit, kernel_time, user_time)
}

fn GetProcessIoCounters(_proc: u64, counters: u64) -> u32 {
    fixed::<48>(counters, wfs::wfs_io_counters)
}

fn GetLargePageMinimum() -> usize {
    0
}

fn GetCurrentThreadStackLimits(low_limit: u64, high_limit: u64) {
    kernel(|teb| {
        let bytes = get::<[u8; 24]>(teb).unwrap_or_default();
        let limits = wfs::wfs_stack_limits(&bytes);
        put(low_limit, limits.value);
        put(high_limit, limits.aux);
    });
}

fn SetPriorityClass(_proc: u64, _class: u32) -> u32 {
    1
}

fn GetPriorityClass(_proc: u64) -> u32 {
    fs::wfs_priority_class().value as u32
}

fn SetProcessInformation(_proc: u64, _class: u32, _info: u64, _size: u32) -> u32 {
    1
}

fn SetThreadExecutionState(flags: u32) -> u32 {
    let r = crate::win64_extended::with_api(|a| wat::wat_execution_state(a, rt::full_tid(), flags));
    if r.error != 0 { fail(r.error) } else { r.value as u32 }
}

fn SetWaitableTimerEx(
    handle: u64,
    due_time: u64,
    period: i32,
    completion: u64,
    arg: u64,
    _wake_context: u64,
    _tolerable_delay: u32,
) -> u32 {
    SetWaitableTimer(handle, due_time, period, completion, arg, 0)
}

fn CreateSemaphoreExA(
    sec: u64,
    initial: i32,
    max: i32,
    name: u64,
    _flags: u32,
    _access: u32,
) -> u64 {
    rt::semaphore(sec, initial, max, name)
}

fn OpenMutexW(_access: u32, _inherit: i32, name: u64) -> u64 {
    rt::open_sync(name, true, aluminos_win64::sync::SyncKind::Mutex)
}

fn QueueUserWorkItem(func: u64, ctx: u64, _flags: u32) -> u32 {
    if func == 0 {
        return fail(87);
    }
    let handle = kernel(|_| rt::spawn_thread(func, ctx));
    if handle != 0 {
        1
    } else {
        fail(8)
    }
}

fn IsThreadAFiber() -> u32 {
    kernel(|_| u32::from(core_rt::wrc_thread_info(rt::pid(), rt::full_tid()).fiber != 0))
}

fn ConvertThreadToFiberEx(_param: u64, _flags: u32) -> u64 {
    crate::win64_extended::convert_thread_to_fiber(_param, _flags)
}

fn DebugBreak() {}

// --- Filesystem / Path / Environment / Console ---
fn ExpandEnvironmentStringsW(src: u64, dst: u64, size: u32) -> u32 {
    expand_environment(src, dst, size, true)
}

fn CreateFile2(name: u64, access: u32, _share: u32, disp: u32, _ext_params: u64) -> u64 {
    match kernel(|teb| {
        let Some(path) = wide(name) else {
            return Err(87u32);
        };
        Ok(rt::open_win32_file_path(teb, &path, access, disp))
    }) {
        Ok(handle) => handle,
        Err(code) => {
            fail(code);
            u64::MAX
        }
    }
}

fn ReOpenFile(orig: u64, access: u32, _share: u32, _flags: u32) -> u64 {
    match kernel(|teb| {
        let Some(path) = rt::file_path(orig) else {
            return Err(6u32);
        };
        Ok(rt::open_win32_file_path(teb, &path, access, 3))
    }) {
        Ok(handle) => handle,
        Err(code) => {
            fail(code);
            u64::MAX
        }
    }
}

fn CopyFileA(src: u64, dst: u64, fail_if_exists: u32) -> u32 {
    kernel(|teb| {
        let (Some(s), Some(d)) = (ansi(src), ansi(dst)) else {
            return Err(87u32);
        };
        Ok(rt::copy_file(teb, &s, &d, fail_if_exists != 0))
    })
    .unwrap_or_else(fail)
}

fn CopyFile2(src: u64, dst: u64, params: u64) -> i32 {
    let flags = if params != 0 {
        get::<u32>(params + 4).unwrap_or(0)
    } else {
        0
    };
    let ok = kernel(|teb| {
        let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
            return Err(-2147024809i32);
        };
        Ok(rt::copy_file(teb, &s, &d, (flags & 1) != 0))
    });
    match ok {
        Ok(v) if v != 0 => 0,
        Ok(_) => (0x8007_0000u32 | 2u32) as i32,
        Err(hr) => hr,
    }
}

fn MoveFileExA(src: u64, dst: u64, flags: u32) -> u32 {
    kernel(|teb| {
        let (Some(s), Some(d)) = (ansi(src), ansi(dst)) else {
            return Err(87u32);
        };
        Ok(rt::move_file(teb, &s, &d, (flags & 1) != 0))
    })
    .unwrap_or_else(fail)
}

pub(crate) fn FindFirstFileA(pattern: u64, data: u64) -> u64 {
    FindFirstFileExA(pattern, 0, data, 0, 0, 0)
}

fn FindFirstFileExA(
    path: u64,
    level: u32,
    data: u64,
    op: u32,
    _filter: u64,
    _flags: u32,
) -> u64 {
    if data == 0 || level > 1 || op != 0 {
        fail(87);
        return u64::MAX;
    }
    let Some(handle) = kernel(|_| ansi(path).and_then(|p| rt::find_files(&p))) else {
        fail(2);
        return u64::MAX;
    };
    if FindNextFileA(handle, data) == 0 {
        kernel(|_| rt::find_close(handle));
        return u64::MAX;
    }
    handle
}

pub(crate) fn FindNextFileA(handle: u64, data: u64) -> u32 {
    find_next(handle, data, false)
}

fn GetLongPathNameW(short_path: u64, long_path: u64, cch: u32) -> u32 {
    kernel(|_| {
        let Some(path) = wide(short_path).filter(|s| !s.is_empty()) else { return fail(87) };
        text_result(long_path, cch, true, |out| wfs::wfs_encode(path.as_bytes(), true, out))
    })
}

fn GetShortPathNameW(long_path: u64, short_path: u64, cch: u32) -> u32 {
    GetLongPathNameW(long_path, short_path, cch)
}

fn GetDiskFreeSpaceA(_path: u64, sectors: u64, bytes: u64, free: u64, total: u64) -> u32 {
    disk_space(&[sectors, bytes, free, total], false)
}

fn GetDiskFreeSpaceExA(_path: u64, available: u64, total: u64, free: u64) -> u32 {
    disk_space(&[available, total, free], true)
}

fn GetVolumePathNameW(file_name: u64, volume_path: u64, cch: u32) -> u32 {
    if file_name == 0 || volume_path == 0 { return fail(87); }
    kernel(|_| {
        let mut data = [0; 8];
        let cap = data.len().min(cch as usize * 2);
        checked(wfs::wfs_volume_path(true, &mut data[..cap]))
            .map_or_else(fail, |_| u32::from(copy(volume_path, &data)))
    })
}

fn GetLogicalDriveStringsW(buf_len: u32, buf: u64) -> u32 {
    text_result(buf, buf_len, true, |out| wfs::wfs_drives(true, out))
}

fn FindFirstVolumeW(_buf: u64, _len: u32) -> u64 {
    fail(fs::wfs_volume_enum(false, false).error);
    u64::MAX
}

fn FindNextVolumeW(_h: u64, _buf: u64, _len: u32) -> u32 {
    fail(fs::wfs_volume_enum(false, false).error)
}

fn FindVolumeClose(_h: u64) -> u32 {
    fs::wfs_volume_enum(true, false).value as u32
}

fn GetVolumePathNamesForVolumeNameW(
    _vol: u64,
    _buf: u64,
    _len: u32,
    ret_len: u64,
) -> u32 {
    put(ret_len, 0u32);
    fail(fs::wfs_volume_enum(false, true).error)
}

fn SearchPathA(
    path: u64,
    file_name: u64,
    ext: u64,
    buf_len: u32,
    buf: u64,
    file_part: u64,
) -> u32 {
    search_path(path, file_name, ext, buf_len, buf, file_part, false)
}

fn SearchPathW(
    path: u64,
    file_name: u64,
    ext: u64,
    buf_len: u32,
    buf: u64,
    file_part: u64,
) -> u32 {
    search_path(path, file_name, ext, buf_len, buf, file_part, true)
}

fn CompareStringOrdinal(s1: u64, len1: i32, s2: u64, len2: i32, ignore_case: u32) -> i32 {
    let Some(res) = kernel(|_| {
        let a = read_wide_units_opt(s1, len1)?;
        let b = read_wide_units_opt(s2, len2)?;
        let fold = ignore_case != 0;
        for (&x, &y) in a.iter().zip(b.iter()) {
            let lx = if fold { fold_u16_ascii(x) } else { x };
            let ly = if fold { fold_u16_ascii(y) } else { y };
            if lx < ly {
                return Some(1); // CSTR_LESS_THAN
            }
            if lx > ly {
                return Some(3); // CSTR_GREATER_THAN
            }
        }
        Some(if a.len() < b.len() {
            1
        } else if a.len() > b.len() {
            3
        } else {
            2 // CSTR_EQUAL
        })
    }) else {
        fail(87);
        return 0;
    };
    res
}

fn PathCchSkipRoot(path: u64, root_end_out: u64) -> i32 {
    if root_end_out == 0 || path == 0 { return 0x80070057u32 as i32; }
    kernel(|_| {
        let r = wat::wat_path_offset(wide(path).unwrap_or_default().as_bytes(), 0, &[]);
        put(root_end_out, if r.error == 0 { path + r.aux * 2 } else { 0 });
        r.error as i32
    })
}

fn GetComputerNameA(buf: u64, size_ptr: u64) -> u32 {
    name_result(buf, size_ptr, false, false, |out| wfs::wfs_computer_name(false, false, out))
}

fn FlushViewOfFile(base: u64, bytes: usize) -> u32 {
    kernel(|_| u32::from(rt::flush_mapped_view(base, bytes)))
}

fn NeedCurrentDirectoryForExePathW(_exe: u64) -> u32 {
    1
}

fn SetFileCompletionNotificationModes(handle: u64, flags: u8) -> u32 {
    kernel(|_| {
        if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
            crate::win64_multiprocess::notification_modes(handle, flags)
        } else {
            crate::win64_winsock::notification_modes(handle, flags)
        }
    }).map_or_else(fail, |_| 1)
}

fn CancelSynchronousIo(_thread: u64) -> u32 {
    fail(1168) // ERROR_NOT_FOUND
}

// --- Console ---
fn GetConsoleScreenBufferInfo(h: u64, info: u64) -> u32 {
    if !matches!(h, 4097 | 4098) { return fail(6); }
    let c = kernel(|_| core_rt::wrc_console_info(rt::pid()));
    if c.width == 0 { return fail(6); }
    let (w, h) = (c.width as u16, c.height as u16);
    let xy = [(c.cursor % c.width) as u16, (c.cursor / c.width) as u16];
    u32::from(copy(info, &[w, h, xy[0], xy[1], c.attr as u16, 0, 0, w - 1, h - 1, w, h]))
}

fn GetConsoleCursorInfo(_h: u64, info: u64) -> u32 {
    fixed::<8>(info, |out| wfs::wfs_console_info(_h, true, out))
}

fn SetConsoleCursorInfo(_h: u64, _info: u64) -> u32 {
    1
}

fn SetConsoleCursorPosition(_h: u64, _coord: u32) -> u32 {
    if !matches!(_h, 4097 | 4098) { return fail(6); }
    kernel(|_| {
        let pid = rt::pid();
        let attr = core_rt::wrc_console_info(pid).attr;
        if core_rt::wrc_console_cursor(pid, _coord & 65535, _coord >> 16, attr) { 1 } else { fail(87) }
    })
}

fn FillConsoleOutputCharacterW(_h: u64, _ch: u16, len: u32, _coord: u32, written: u64) -> u32 {
    put(written, len);
    1
}

fn FillConsoleOutputAttribute(_h: u64, _attr: u16, len: u32, _coord: u32, written: u64) -> u32 {
    put(written, len);
    1
}

fn GetConsoleTitleW(buf: u64, size: u32) -> u32 {
    if buf == 0 { return 0; }
    let n = text_result(buf, size, true, wfs::wfs_console_title);
    if n > size { 0 } else { n }
}

fn SetConsoleTitleW(_title: u64) -> u32 {
    1
}

fn WriteConsoleInputW(_h: u64, _buf: u64, len: u32, written: u64) -> u32 {
    if _h != 4096 { return fail(6); }
    if _buf == 0 || written == 0 { return fail(87); }
    kernel(|_| {
        let pid = rt::pid();
        for i in 0..len {
            let at = _buf + 20 * u64::from(i);
            let event = [get::<u64>(at).unwrap(), get::<u64>(at + 8).unwrap(), get::<u32>(at + 16).unwrap() as u64];
            let r = core_rt::wrc_console_post(pid, &event);
            if r.error != 0 { put(written, i); return fail(r.error); }
        }
        put(written, len);
        1
    })
}

fn GenerateConsoleCtrlEvent(_event: u32, _group: u32) -> u32 {
    1
}

// --- Version / System / Power ---
fn GetVersion() -> u32 {
    fs::wfs_version().value as u32
}

fn GetVersionExA(info:u64)->u32 {
    if fill_version_info(info,false) {1} else {fail(87)}
}

fn GetVersionExW(info: u64) -> u32 {
    if fill_version_info(info,true) {
        1
    } else {
        fail(87)
    }
}

fn RtlGetVersion(info: u64) -> u32 {
    if fill_version_info(info,true) {
        0 // STATUS_SUCCESS
    } else {
        0xc000_000d // STATUS_INVALID_PARAMETER
    }
}

fn RtlNtStatusToDosError(status: u32) -> u32 {
    fs::wfs_dos_error(status).value as u32
}

fn GetSystemPowerStatus(status: u64) -> u32 {
    let mut bytes = [0; 12];
    wat::wat_power_status(&mut bytes);
    if copy(status, &bytes) { 1 } else { fail(87) }
}

// --- Process / Job / Modules / Snapshot / Pipes / Wait ---
pub(crate) fn K32EnumProcessModulesEx(
    _proc: u64,
    modules_out: u64,
    cb: u32,
    needed_out: u64,
    _filter: u32,
) -> u32 {
    if needed_out == 0 {
        return fail(87);
    }
    kernel(|_| {
        let owner = match crate::win64_multiprocess::process_target(_proc, 0x410) {
            Ok(pid) => pid, Err(e) => return fail(e),
        };
        let mods = rt::modules(owner);
        let needed = (mods.len() * 8) as u32;
        put(needed_out, needed);
        if modules_out != 0 {
            let max_slots = (cb as usize) / 8;
            for (i, (_, base, _)) in mods.into_iter().take(max_slots).enumerate() {
                put(modules_out + (i * 8) as u64, base);
            }
        }
        1
    })
}

fn Process32First(h: u64, dst: u64) -> u32 {
    crate::win64_multiprocess::info::next(h, dst, true, false)
}
fn Process32Next(h: u64, dst: u64) -> u32 {
    crate::win64_multiprocess::info::next(h, dst, false, false)
}
fn Process32FirstW(h: u64, dst: u64) -> u32 {
    crate::win64_multiprocess::info::next(h, dst, true, true)
}
fn Process32NextW(h: u64, dst: u64) -> u32 {
    crate::win64_multiprocess::info::next(h, dst, false, true)
}

fn PssCaptureSnapshot(_proc: u64, _flags: u32, _ctx_flags: u32, out: u64) -> u32 {
    put(out, 0u64);
    50
}

fn PssQuerySnapshot(_snap: u64, _class: u32, _buf: u64, _len: u32) -> u32 {
    50
}

fn PssFreeSnapshot(_proc: u64, _snap: u64) -> u32 {
    0
}

pub(crate) fn CreateJobObjectW(sec:u64,name:u64)->u64 {
    kernel(|_|crate::win64_jobs::create(sec,name)).unwrap_or_else(|e|u64::from(fail(e)))
}
fn SetInformationJobObject(h:u64,class:u32,info:u64,len:u32)->u32 {
    kernel(|_|{
        let result=crate::win64_jobs::set(h,class,info,len);
        if let Err(code)=result {crate::win64_extended::trace_api_error("kernel32.dll","SetInformationJobObject",class as u64,code);}
        result
    }).map_or_else(fail,|_|1)
}
fn AssignProcessToJobObject(h:u64,process:u64)->u32 {
    kernel(|_|crate::win64_jobs::assign(h,process)).map_or_else(fail,|_|1)
}

fn InitializeProcThreadAttributeList(list:u64,count:u32,flags:u32,size:u64)->u32 {
    use aluminos_win64::startup::Attributes;
    if size==0 || flags!=0 {return fail(87);}
    let attrs=match Attributes::new(count) {Ok(v)=>v,Err(code)=>return fail(code)};
    let capacity=get::<usize>(size).unwrap_or(0);
    let needed=core::mem::size_of::<Attributes>();
    put(size,needed);
    if list==0 || capacity<needed {return fail(122);}
    put(list,attrs) as u32
}

fn UpdateProcThreadAttribute(
    list: u64, flags: u32, attr: usize, val: u64, cb: usize, prev: u64, ret: u64,
) -> u32 {
    use aluminos_win64::startup::{Attributes,HANDLE_LIST,JOB_LIST};
    if list == 0 || flags != 0 || val == 0 || prev != 0 || ret != 0 || val.checked_add(cb as u64).is_none() {
        return fail(87);
    }
    let Some(mut attrs)=get::<Attributes>(list) else {return fail(87);};
    let value=match (attr,cb) {
        (HANDLE_LIST|JOB_LIST,_)=>[val,0],
        (_,4)=>match get::<u32>(val) {Some(n)=>[u64::from(n),0],None=>return fail(87)},
        (_,8)=>match get::<u64>(val) {Some(n)=>[n,0],None=>return fail(87)},
        (_,16)=>match get::<[u64;2]>(val) {Some(pair)=>pair,None=>return fail(87)},
        _=>[0;2],
    };
    let result=attrs.update(attr,cb,value);
    kernel(|_| {
        if let Err(code)=result {crate::win64_extended::trace_api_error("kernel32.dll","UpdateProcThreadAttribute",attr as u64,code);}
        if crate::browser_guest::wait_tracing::enabled() {
            if attr==aluminos_win64::startup::MITIGATION {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-mitigation pid={} options={:#x}/{:#x}",rt::pid(),value[0],value[1]));
            }
            crate::application_runtime::log_line(format_args!("AluminOS: win64-process-attribute pid={} type={attr:#x} size={cb} error={}",rt::pid(),result.err().unwrap_or(0)));
        }
    });
    result.map_or_else(fail,|_|put(list,attrs) as u32)
}

fn DeleteProcThreadAttributeList(list:u64) {
    put(list,aluminos_win64::startup::Attributes::default());
}

fn CreateNamedPipeA(
    name: u64,
    _open_mode: u32,
    pipe_mode: u32,
    max_inst: u32,
    out_buf: u32,
    in_buf: u32,
    _timeout: u32,
    _sec: u64,
) -> u64 {
    kernel(|_| {
        let Some(pipe_name) = ansi(name) else {
            fail(123);
            return u64::MAX;
        };
        let pid = rt::pid();
        match crate::win64_multiprocess::create_named_pipe(
            &pipe_name, pid, _open_mode, _sec!=0 && get::<u32>(_sec+16).is_some_and(|v| v != 0), pipe_mode, max_inst, out_buf, in_buf,
        ) {
            Ok(h) => h,
            Err(code) => {
                fail(code);
                u64::MAX
            }
        }
    })
}

fn CreateNamedPipeW(
    name: u64,
    _open_mode: u32,
    pipe_mode: u32,
    max_inst: u32,
    out_buf: u32,
    in_buf: u32,
    _timeout: u32,
    _sec: u64,
) -> u64 {
    kernel(|_| {
        let Some(pipe_name) = wide(name) else {
            fail(123);
            return u64::MAX;
        };
        let pid = rt::pid();
        match crate::win64_multiprocess::create_named_pipe(
            &pipe_name, pid, _open_mode, _sec!=0 && get::<u32>(_sec+16).is_some_and(|v| v != 0), pipe_mode, max_inst, out_buf, in_buf,
        ) {
            Ok(h) => h,
            Err(code) => {
                fail(code);
                u64::MAX
            }
        }
    })
}

fn ConnectNamedPipe(pipe: u64, overlapped: u64) -> u32 {
    if pipe == 0 || pipe == u64::MAX {
        return fail(6); // ERROR_INVALID_HANDLE
    }
    kernel(|_| {
        match crate::win64_multiprocess::connect_named_pipe(pipe,overlapped,rt::sleep) {
            Ok(()) => 1,
            Err(code) => fail(code),
        }
    })
}

fn GetNamedPipeHandleStateA(
    pipe: u64,
    state: u64,
    cur: u64,
    max_count: u64,
    collect_time: u64,
    user: u64,
    max_user: u32,
) -> u32 {
    GetNamedPipeHandleStateW(pipe, state, cur, max_count, collect_time, user, max_user)
}

fn GetNamedPipeHandleStateW(
    pipe: u64,
    state: u64,
    cur: u64,
    _max_count: u64,
    _collect_time: u64,
    user: u64,
    max_user: u32,
) -> u32 {
    kernel(|_| {
        let Some((mode, instances)) = crate::win64_multiprocess::named_pipe_get_state(pipe) else {
            return fail(6);
        };
        if state != 0 {
            put(state, mode);
        }
        if cur != 0 {
            put(cur, instances);
        }
        if user != 0 && max_user > 0 {
            put(user, 0u16);
        }
        1
    })
}

fn SetNamedPipeHandleState(pipe: u64, mode_ptr: u64, _max_count: u64, _collect_time: u64) -> u32 {
    kernel(|_| {
        let mode = if mode_ptr != 0 { get::<u32>(mode_ptr) } else { None };
        if crate::win64_multiprocess::named_pipe_set_state(pipe, mode) {
            1
        } else {
            fail(6)
        }
    })
}

fn WaitNamedPipeW(name: u64, timeout: u32) -> u32 {
    kernel(|_| {
        let Some(pipe_name) = wide(name) else {
            return fail(123);
        };
        match crate::win64_multiprocess::wait_named_pipe(
            &pipe_name,
            timeout,
            || rt::now_ns() / 1_000_000,
            |ms| rt::sleep(ms),
        ) {
            Ok(()) => 1,
            Err(code) => fail(code),
        }
    })
}

fn RegisterWaitForSingleObject(
    out: u64, object: u64, cb: u64, ctx: u64, ms: u32, flags: u32,
) -> u32 {
    kernel(|_| crate::win64_runtime::registered_wait::register(out, object, cb, ctx, ms, flags))
        .map_or_else(fail, |_| 1)
}

fn UnregisterWait(handle: u64) -> u32 {
    UnregisterWaitEx(handle, 0)
}

fn UnregisterWaitEx(handle: u64, completion: u64) -> u32 {
    kernel(|_| crate::win64_runtime::registered_wait::unregister(handle, completion))
        .map_or_else(fail, |_| 1)
}

// --- ADVAPI32: Registry & Security ---
fn RegConnectRegistryW(_machine: u64, _key: u64, result: u64) -> u32 {
    put(result, 0u64);
    2
}

fn RegLoadKeyW(_key: u64, _sub: u64, _file: u64) -> u32 {
    5
}

fn RegSaveKeyW(_key: u64, _file: u64, _sec: u64) -> u32 {
    5
}

fn LookupPrivilegeValueA(_sys: u64, _name: u64, luid_out: u64) -> u32 {
    if luid_out == 0 {
        return fail(87);
    }
    put(luid_out, 1u64);
    1
}

fn LookupPrivilegeValueW(_sys: u64, _name: u64, luid_out: u64) -> u32 {
    if luid_out == 0 {
        return fail(87);
    }
    put(luid_out, 1u64);
    1
}

fn AdjustTokenPrivileges(
    _token: u64,
    _disable: u32,
    _new_state: u64,
    _buf_len: u32,
    _prev: u64,
    ret_len: u64,
) -> u32 {
    put(ret_len, 0u32);
    rt::error(0);
    1
}

fn AllocateAndInitializeSid(
    auth: u64,
    count: u8,
    s0: u32,
    s1: u32,
    s2: u32,
    s3: u32,
    s4: u32,
    s5: u32,
    s6: u32,
    s7: u32,
    sid_out: u64,
) -> u32 {
    if sid_out == 0 || auth == 0 || count > 8 { return fail(87); }
    let authority = if auth < 0x10000 { [0, 0, 0, 0, 0, 5] } else { get::<[u8; 6]>(auth).unwrap() };
    let subs = [s0, s1, s2, s3, s4, s5, s6, s7].map(u64::from);
    let mut bytes = [0; 40];
    let r = wat::wat_sid(&authority, &subs[..count as usize], &mut bytes);
    if r.error != 0 { return fail(r.error); }
    let ptr = rt::alloc(r.value as usize, false);
    if ptr == 0 { return fail(8); }
    copy(ptr, &bytes[..r.value as usize]);
    put(sid_out, ptr);
    1
}

fn FreeSid(sid: u64) -> u64 {
    rt::free(sid);
    0
}

fn GetSecurityInfo(
    handle: u64, obj_type: u32, fields: u32, owner: u64, group: u64,
    dacl: u64, sacl: u64, sd: u64,
) -> u32 {
    for out in [owner, group, dacl, sacl, sd] { put(out, 0u64); }
    if matches!(obj_type, 1 | 6) {
        let id = kernel(|_| rt::security_sync_id(handle));
        return crate::win64_security::get_security(
            crate::win64_security::Target::Handle(handle, id),
            obj_type, fields, owner, group, dacl, sacl, sd,
        );
    }
    if obj_type != 7 {
        kernel(|_| {
            if crate::browser_guest::wait_tracing::enabled() {
                crate::application_runtime::log_line(format_args!("AluminOS: win64-security pid={} op=object class={obj_type} fields={fields:#x} error=50",rt::pid()));
            }
        });
        return 50;
    } // SE_WINDOW_OBJECT
    let descriptor = kernel(|_| crate::win64_user_gdi_ext::user_object_descriptor(rt::pid(), handle, fields));
    kernel(|_| crate::browser_guest::wait_tracing::win64_event(format_args!(
        "user-object query handle={handle:#x} fields={fields:#x} error={}",
        descriptor.as_ref().err().copied().unwrap_or(0)
    )));
    let bytes = match descriptor { Ok(bytes) => bytes, Err(code) => return code };
    if sd == 0 && owner == 0 && group == 0 && dacl == 0 { return 87; }
    let base = rt::alloc(bytes.len(), false);
    if base == 0 { return 8; }
    copy(base, &bytes);
    put(sd, base);
    for (out, index) in [(owner, 4), (group, 8), (dacl, 16)] {
        if bytes[index] != 0 { put(out, base + u64::from(bytes[index])); }
    }
    0
}

fn GetSecurityDescriptorControl(sd: u64, control: u64, revision: u64) -> u32 {
    if IsValidSecurityDescriptor(sd) == 0 || control == 0 || revision == 0 { return fail(87); }
    put(control, get::<u16>(sd + 2).unwrap_or(0));
    put(revision, 1u32);
    1
}
fn GetSecurityDescriptorOwner(sd: u64, out: u64, defaulted: u64) -> u32 {
    descriptor_part(sd, 0, 0, out, defaulted)
}
fn GetSecurityDescriptorGroup(sd: u64, out: u64, defaulted: u64) -> u32 {
    descriptor_part(sd, 1, 0, out, defaulted)
}
fn GetSecurityDescriptorSacl(sd: u64, present: u64, out: u64, defaulted: u64) -> u32 {
    descriptor_part(sd, 2, present, out, defaulted)
}
fn IsValidAcl(acl: u64) -> u32 {
    u32::from(acl_info(acl).is_some())
}

fn SetSecurityInfo(
    handle: u64, obj_type: u32, fields: u32, owner: u64, _group: u64, dacl: u64, _sacl: u64,
) -> u32 {
    if matches!(obj_type, 1 | 6) {
        let id = kernel(|_| rt::security_sync_id(handle));
        return crate::win64_security::set_security(
            crate::win64_security::Target::Handle(handle, id),
            obj_type, fields, owner, _group, dacl, _sacl,
        );
    }
    if obj_type != 7 {
        kernel(|_| {
            if crate::browser_guest::wait_tracing::enabled() {
                crate::application_runtime::log_line(format_args!("AluminOS: win64-security pid={} op=object class={obj_type} fields={fields:#x} error=50",rt::pid()));
            }
        });
        return 50;
    }
    let result = (|| {
        if fields == 0 || fields & !5 != 0 { return Err(50u32); }
        let sid = if fields & 1 != 0 { Some(get::<[u8; 12]>(owner).ok_or(1337u32)?) } else { None };
        kernel(|_| {
            let acl = if fields & 4 != 0 { Some(crate::win64_security::read_acl(dacl)?) } else { None };
            crate::win64_user_gdi_ext::user_object_set_security(rt::pid(), handle, sid, acl)
        })
    })();
    kernel(|_| crate::browser_guest::wait_tracing::win64_event(format_args!(
        "user-object set handle={handle:#x} fields={fields:#x} result={result:?}"
    )));
    result.err().unwrap_or(0)
}

fn SetEntriesInAclA(count:u32, list:u64, old:u64, out:u64) -> u32 {
    crate::win64_security::merge_acl(count,list,old,out)
}

// --- POWRPROF.dll ---
fn PowerGetActiveScheme(_user_root: u64, active_policy_guid_out: u64) -> u32 {
    if active_policy_guid_out == 0 {
        return 87;
    }
    let ptr = rt::alloc(16, false);
    if ptr == 0 {
        return 8;
    }
    if fixed::<16>(ptr, wfs::wfs_power_scheme) == 0 {
        rt::free(ptr);
        return 8;
    }
    put(active_policy_guid_out, ptr);
    0
}

fn PowerReadFriendlyName(
    _root: u64,
    _scheme: u64,
    _subgroup: u64,
    _setting: u64,
    buffer: u64,
    buffer_size_ptr: u64,
) -> u32 {
    let Some(cap) = get::<u32>(buffer_size_ptr) else { return 87 };
    kernel(|_| {
        let mut data = [0; 34];
        let limit = data.len().min(cap as usize);
        let r = wfs::wfs_power_name(&mut data[..limit]);
        put(buffer_size_ptr, r.value as u32);
        if buffer == 0 { return 0; }
        if r.error == 0 { copy(buffer, &data[..r.value as usize]); }
        r.error
    })
}

// --- RPCRT4.dll ---
fn UuidCreate(uuid_out: u64) -> u32 {
    if uuid_out == 0 {
        return 87;
    }
    let mut bytes = [0u8; 16];
    if !kernel(|_| crate::arch::entropy::fill(&mut bytes).is_ok()) {
        let now = rt::clock();
        bytes[..8].copy_from_slice(&now.to_le_bytes());
        bytes[8..].copy_from_slice(&now.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes());
    }
    bytes[7] = (bytes[7] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    put(uuid_out, bytes);
    0
}

fn UuidToStringA(uuid_ptr: u64, string_out: u64) -> u32 {
    let Some(id) = get::<[u8; 16]>(uuid_ptr) else {
        return 87;
    };
    if string_out == 0 {
        return 87;
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 37];
    let mut pos = 0usize;
    let push_byte = |buf: &mut [u8; 37], pos: &mut usize, b: u8| {
        buf[*pos] = HEX[(b >> 4) as usize];
        buf[*pos + 1] = HEX[(b & 0x0f) as usize];
        *pos += 2;
    };
    for idx in [3, 2, 1, 0] {
        push_byte(&mut buf, &mut pos, id[idx]);
    }
    buf[pos] = b'-';
    pos += 1;
    for idx in [5, 4] {
        push_byte(&mut buf, &mut pos, id[idx]);
    }
    buf[pos] = b'-';
    pos += 1;
    for idx in [7, 6] {
        push_byte(&mut buf, &mut pos, id[idx]);
    }
    buf[pos] = b'-';
    pos += 1;
    for idx in [8, 9] {
        push_byte(&mut buf, &mut pos, id[idx]);
    }
    buf[pos] = b'-';
    pos += 1;
    for idx in 10..16 {
        push_byte(&mut buf, &mut pos, id[idx]);
    }
    let ptr = rt::alloc(buf.len(), false);
    if ptr == 0 {
        return 14; // RPC_S_OUT_OF_MEMORY
    }
    copy(ptr, &buf);
    put(string_out, ptr);
    0
}

fn RpcStringFreeA(string_ptr_ptr: u64) -> u32 {
    if let Some(ptr) = get::<u64>(string_ptr_ptr) {
        rt::free(ptr);
        put(string_ptr_ptr, 0u64);
    }
    0
}

// --- USERENV.dll ---
fn GetProfileType(flags_out: u64) -> u32 {
    put(flags_out, 0u32);
    1
}

fn GetUserProfileDirectoryW(_token: u64, buf: u64, size_ptr: u64) -> u32 {
    let ok = name_result(buf, size_ptr, true, true, |out| wfs::wfs_user_profile(true, out));
    if ok != 0 { kernel(|_| { if let Some(path) = wide(buf) { rt::ensure_directory(&path); } }); }
    ok
}

// --- SHELL32.dll ---
pub(crate) fn SHGetFolderPathA(_hwnd: u64, csidl: u32, _token: u64, _flags: u32, out: u64) -> u32 {
    if crate::win64_sysinfo_fs::folder_path(csidl, false, false, out) != 0 { 0 } else { 0x8007_0057 }
}

fn SHFileOperationW(_op: u64) -> i32 {
    50
}

// --- IPHLPAPI.DLL ---
fn GetAdaptersAddresses(family: u32, flags: u32, reserved: u64, buf: u64, size_ptr: u64) -> u32 {
    use aluminos_win64::winsock::adapters;
    if size_ptr == 0 || reserved != 0 || !matches!(family, 0 | 2 | 23) { return 87; }
    if family == 23 && flags & 0x100 == 0 { return 232; }
    kernel(|_| {
        let config = crate::win64_winsock::adapter();
        let size = adapters::required(config) as u32;
        let capacity = get::<u32>(size_ptr).unwrap_or(0);
        put(size_ptr, size);
        if buf == 0 || capacity < size { return 111; }
        let Some(bytes) = adapters::encode(config, buf, flags) else { return 87; };
        crate::win64_extended::copy(buf, &bytes);
        0
    })
}

// --- VERSION.dll ---
fn GetFileVersionInfoSizeW(path: u64, handle: u64) -> u32 {
    version_info(path, true, handle, None)
}

pub(crate) fn GetFileVersionInfoSizeA(path: u64, handle: u64) -> u32 {
    version_info(path, false, handle, None)
}

fn GetFileVersionInfoW(path: u64, _handle: u32, len: u32, data: u64) -> u32 {
    version_info(path, true, 0, Some((data, len)))
}

pub(crate) fn GetFileVersionInfoA(path: u64, _handle: u32, len: u32, data: u64) -> u32 {
    version_info(path, false, 0, Some((data, len)))
}

pub(crate) fn VerQueryValueW(block: u64, sub: u64, data: u64, length: u64) -> u32 {
    query_version(block, sub, data, length, true)
}

pub(crate) fn VerQueryValueA(block: u64, sub: u64, data: u64, length: u64) -> u32 {
    query_version(block, sub, data, length, false)
}

// --- SETUPAPI.dll ---
fn SetupDiGetClassDevsA(_guid: u64, _enumerator: u64, _hwnd: u64, _flags: u32) -> u64 {
    crate::win64_extended::setup_devices(_guid, _flags)
}

fn SetupDiGetDeviceInterfaceDetailA(
    _set: u64,
    _data: u64,
    _detail: u64,
    _size: u32,
    req_size: u64,
    _dev_info: u64,
) -> u32 {
    crate::win64_extended::setup_detail(_set, _data, _detail, _size, req_size, _dev_info, false)
}

// --- ole32.dll ---
fn CoInitialize(reserved: u64) -> u32 {
    if reserved != 0 { return 0x80070057; }
    crate::win64_shell_net::init_apartment(false) as u32
}

fn OleRun(_unknown: u64) -> u32 {
    0
}

// --- WS2_32.dll ---
fn WSAGetOverlappedResult(
    _sock: u64,
    overlapped: u64,
    transferred: u64,
    _wait: u32,
    flags_out: u64,
) -> u32 {
    if overlapped == 0 {
        WSASetLastError(10014);
        return 0;
    }
    put(transferred, get::<u64>(overlapped + 8).unwrap_or(0) as u32);
    put(flags_out, 0u32);
    1
}

fn WSADuplicateSocketW(_sock: u64, _pid: u32, _info: u64) -> i32 {
    WSASetLastError(10045);
    -1
}

// --- cpuidsdk64.dll / pl_opencl_x86_64.dll companion Win32 APIs ---
fn lstrlenA(s: u64) -> i32 {
    if s == 0 {
        return 0;
    }
    let mut n = 0usize;
    while n < 0x10_0000 && get::<u8>(s + n as u64).unwrap_or(0) != 0 {
        n += 1;
    }
    n as i32
}

fn lstrcmpiA(a: u64, b: u64) -> i32 {
    if a == b {
        return 0;
    }
    if a == 0 {
        return -1;
    }
    if b == 0 {
        return 1;
    }
    let mut i = 0u64;
    while i < 0x10_0000 {
        let ca = get::<u8>(a + i).unwrap_or(0).to_ascii_lowercase();
        let cb = get::<u8>(b + i).unwrap_or(0).to_ascii_lowercase();
        if ca != cb {
            return i32::from(ca) - i32::from(cb);
        }
        if ca == 0 {
            return 0;
        }
        i += 1;
    }
    0
}

fn CompareStringA(_locale: u32, flags: u32, s1: u64, c1: i32, s2: u64, c2: i32) -> i32 {
    if s1 == 0 || s2 == 0 {
        return fail(87) as i32;
    }
    let ignore_case = (flags & 1) != 0;
    let len1 = if c1 < 0 { lstrlenA(s1).max(0) as usize } else { c1 as usize };
    let len2 = if c2 < 0 { lstrlenA(s2).max(0) as usize } else { c2 as usize };
    let common = len1.min(len2);
    for i in 0..common {
        let mut a = get::<u8>(s1 + i as u64).unwrap_or(0);
        let mut b = get::<u8>(s2 + i as u64).unwrap_or(0);
        if ignore_case {
            a = a.to_ascii_lowercase();
            b = b.to_ascii_lowercase();
        }
        if a < b {
            return 1; // CSTR_LESS_THAN
        }
        if a > b {
            return 3; // CSTR_GREATER_THAN
        }
    }
    if len1 < len2 { 1 } else if len1 > len2 { 3 } else { 2 }
}

fn OpenMutexA(_access: u32, _inherit: u32, name: u64) -> u64 {
    rt::open_sync(name, false, aluminos_win64::sync::SyncKind::Mutex)
}

fn SetDllDirectoryA(path: u64) -> u32 {
    kernel(|_| {
        let dir = if path == 0 { None } else { Some(ansi(path).ok_or(87u32)?) };
        let pid = rt::pid();
        let name = dir.as_deref().unwrap_or_default();
        checked(wfs::wfs_dll_change(pid, 0, name.as_bytes(), dir.is_none()))?;
        Ok(u32::from(crate::win64_runtime::set_dll_directory(pid, dir.as_deref())))
    }).unwrap_or_else(fail)
}

fn GetCommState(_h: u64, _dcb: u64) -> u32 {
    fail(1)
}

fn GetCommTimeouts(_h: u64, _timeouts: u64) -> u32 {
    fail(1)
}

fn PurgeComm(_h: u64, _flags: u32) -> u32 {
    fail(1)
}

fn FindResourceA(hmod: u64, name: u64, ty: u64) -> u64 {
    crate::win64_extended::FindResourceA(hmod, name, ty)
}

fn SizeofResource(hmod: u64, hres: u64) -> u32 {
    crate::win64_extended::SizeofResource(hmod, hres)
}

fn CreateServiceW(
    _scm: u64, _name: u64, _disp: u64, _acc: u32, _stype: u32, _start: u32, _err: u32,
    _bin: u64, _grp: u64, _tag: u64, _dep: u64, _usr: u64, _pwd: u64,
) -> u64 {
    fail(5); // ERROR_ACCESS_DENIED
    0
}

fn DeleteService(_svc: u64) -> u32 {
    fail(5)
}

fn OpenThreadToken(_thread: u64, _access: u32, _as_self: u32, out: u64) -> u32 {
    put(out, 0u64);
    fail(1008) // ERROR_NO_TOKEN
}

fn InitializeSecurityDescriptor(sd: u64, rev: u32) -> u32 {
    if sd == 0 || rev != 1 {
        return fail(87);
    }
    copy(sd, &[0u8; 40]);
    put(sd, 1u8);
    1
}

fn IsValidSecurityDescriptor(sd: u64) -> u32 {
    u32::from(sd != 0 && get::<u8>(sd) == Some(1))
}

fn SetSecurityDescriptorDacl(sd: u64, present: u32, dacl: u64, defaulted: u32) -> u32 {
    if present != 0 && dacl != 0 && acl_info(dacl).is_none() { return fail(1336); }
    let flags = if present == 0 { 0 } else { 4 | (u16::from(defaulted != 0) << 3) };
    set_descriptor_part(sd, 32, if present == 0 { 0 } else { dacl }, 12, flags)
}
fn SetSecurityDescriptorGroup(sd: u64, group: u64, defaulted: u32) -> u32 {
    set_descriptor_part(sd, 16, group, 2, u16::from(defaulted != 0) << 1)
}
fn SetSecurityDescriptorOwner(sd: u64, owner: u64, defaulted: u32) -> u32 {
    set_descriptor_part(sd, 8, owner, 1, u16::from(defaulted != 0))
}

fn GetLengthSid(sid: u64) -> u32 {
    if sid < 0x10000 {
        return 0;
    }
    let count = u32::from(get::<u8>(sid + 1).unwrap_or(1).min(15));
    8 + 4 * count
}

fn GetSidSubAuthorityCount(sid: u64) -> u64 {
    if sid < 0x10000 { 0 } else { sid + 1 }
}

fn GetSidSubAuthority(sid: u64, idx: u32) -> u64 {
    if sid < 0x10000 { 0 } else { sid + 8 + 4 * u64::from(idx) }
}

fn InitializeAcl(acl: u64, len: u32, rev: u32) -> u32 {
    if acl == 0 || !(8..=65535).contains(&len) || len % 4 != 0 || !matches!(rev, 2..=4) {
        return fail(87);
    }
    put(acl, rev as u8);
    put(acl + 1, 0u8);
    put(acl + 2, len as u16);
    put(acl + 4, 0u32);
    1
}

fn CreateDCA(_driver: u64, _device: u64, _port: u64, _devmode: u64) -> u64 {
    0
}

fn GetIfEntry(_row: u64) -> u32 {
    1168 // ERROR_NOT_FOUND
}

fn CM_Get_Child(_child: u64, _devinst: u32, _flags: u32) -> u32 {
    13 // CR_NO_SUCH_DEVNODE
}

fn CM_Get_Sibling(_sib: u64, _devinst: u32, _flags: u32) -> u32 {
    13
}

fn CM_Get_DevNode_Status(_status: u64, _problem: u64, _devinst: u32, _flags: u32) -> u32 {
    13
}

fn CM_Get_DevNode_Registry_PropertyW(
    _devinst: u32, _prop: u32, _reg_type: u64, _buf: u64, _len: u64, _flags: u32,
) -> u32 {
    13
}

fn CM_Open_DevNode_Key(
    _devinst: u32, _access: u32, _profile: u32, _disp: u32, _hkey: u64, _flags: u32,
) -> u32 {
    13
}

fn CM_Get_Device_IDW(_devinst: u32, _buf: u64, _len: u32, _flags: u32) -> u32 {
    13
}

fn PathAppendA(dst: u64, more: u64) -> u32 {
    kernel(|_| {
        let (Some(base), Some(part)) = (ansi(dst), ansi(more)) else { return 0 };
        let mut data = [0; 260];
        let r = wat::wat_path(base.as_bytes(), part.as_bytes(), 1, &mut data);
        u32::from(r.error == 0 && copy(dst, &data[..r.value as usize]))
    })
}

fn wsprintfA(out: u64, fmt_ptr: u64, a0: u64, a1: u64, a2: u64, a3: u64, a4: u64, a5: u64) -> i32 {
    kernel(|_| {
        let Some(fmt) = ansi(fmt_ptr) else { return 0 };
        if out == 0 { return 0; }
        let args = [a0, a1, a2, a3, a4, a5];
        let reads = wat::wat_format_args(fmt.as_bytes());
        let mut strings = Vec::new();
        for (i, &ptr) in args.iter().enumerate() {
            if reads & (1 << i) != 0 {
                strings.extend_from_slice(ansi(ptr).unwrap_or_default().as_bytes());
                strings.push(0);
            }
        }
        let mut bytes = [0; 1025];
        let r = wat::wat_wsprintf(fmt.as_bytes(), &args, &strings, &mut bytes);
        if r.error != 0 { return 0; }
        copy(out, &bytes[..=r.value as usize]);
        r.value as i32
    })
}
}

// Minimal COM WMI stub (CLSID_WbemLocator -> IWbemLocator -> IWbemServices -> IEnumWbemClassObject)
// so Geekbench 7's WMI queries complete cleanly with zero rows instead of dereferencing a null pointer.
pub(crate) const CLSID_WBEM_LOCATOR: [u8; 16] = [
    0x11, 0xf8, 0x90, 0x45, 0x3a, 0x1d, 0xd0, 0x11,
    0x89, 0x1f, 0x00, 0xaa, 0x00, 0x4b, 0x2e, 0x24,
];

mod wbem_com {
    use crate::arch::win64::{win64_fn, win64_fn_ty};
    use crate::win64_extended::put;

    const S_OK: u32 = 0;
    const WBEM_S_FALSE: u32 = 1;
    const E_NOTIMPL: u32 = 0x8000_4001;
    const E_NOINTERFACE: u32 = 0x8000_4002;

    win64_fn! {
        fn query_interface(_this: u64, _riid: u64, ppv: u64) -> u32 {
            put(ppv, 0u64);
            E_NOINTERFACE
        }
        fn add_ref(_this: u64) -> u32 {
            1
        }
        fn release(_this: u64) -> u32 {
            0
        }
        fn not_impl(_this: u64) -> u32 {
            E_NOTIMPL
        }
        fn enum_reset(_this: u64) -> u32 {
            S_OK
        }
        fn enum_next(
            _this: u64,
            _timeout: i32,
            _count: u32,
            _objects: u64,
            pu_returned: u64,
        ) -> u32 {
            put(pu_returned, 0u32);
            WBEM_S_FALSE
        }
        fn services_exec_query(
            _this: u64,
            _lang: u64,
            _query: u64,
            _flags: u32,
            _ctx: u64,
            pp_enum: u64,
        ) -> u32 {
            put(pp_enum, core::ptr::addr_of!(WBEM_ENUM_OBJ) as u64);
            S_OK
        }
        fn locator_connect_server(
            _this: u64,
            _resource: u64,
            _user: u64,
            _password: u64,
            _locale: u64,
            _flags: u32,
            _authority: u64,
            _ctx: u64,
            pp_namespace: u64,
        ) -> u32 {
            put(pp_namespace, core::ptr::addr_of!(WBEM_SERVICES_OBJ) as u64);
            S_OK
        }
    }

    #[repr(C)]
    struct WbemEnumVtable {
        qi: win64_fn_ty!((u64, u64, u64) -> u32),
        add_ref: win64_fn_ty!((u64) -> u32),
        release: win64_fn_ty!((u64) -> u32),
        reset: win64_fn_ty!((u64) -> u32),
        next: win64_fn_ty!((u64, i32, u32, u64, u64) -> u32),
        rest: [win64_fn_ty!((u64) -> u32); 3],
    }
    #[repr(C)]
    struct WbemEnumObj {
        vtable: &'static WbemEnumVtable,
    }
    static WBEM_ENUM_VTABLE: WbemEnumVtable = WbemEnumVtable {
        qi: query_interface,
        add_ref,
        release,
        reset: enum_reset,
        next: enum_next,
        rest: [not_impl; 3],
    };
    static WBEM_ENUM_OBJ: WbemEnumObj = WbemEnumObj {
        vtable: &WBEM_ENUM_VTABLE,
    };

    #[repr(C)]
    struct WbemServicesVtable {
        qi: win64_fn_ty!((u64, u64, u64) -> u32),
        add_ref: win64_fn_ty!((u64) -> u32),
        release: win64_fn_ty!((u64) -> u32),
        pad_before: [win64_fn_ty!((u64) -> u32); 17],
        exec_query: win64_fn_ty!((u64, u64, u64, u32, u64, u64) -> u32),
        pad_after: [win64_fn_ty!((u64) -> u32); 5],
    }
    #[repr(C)]
    struct WbemServicesObj {
        vtable: &'static WbemServicesVtable,
    }
    static WBEM_SERVICES_VTABLE: WbemServicesVtable = WbemServicesVtable {
        qi: query_interface,
        add_ref,
        release,
        pad_before: [not_impl; 17],
        exec_query: services_exec_query,
        pad_after: [not_impl; 5],
    };
    static WBEM_SERVICES_OBJ: WbemServicesObj = WbemServicesObj {
        vtable: &WBEM_SERVICES_VTABLE,
    };

    #[repr(C)]
    struct WbemLocatorVtable {
        qi: win64_fn_ty!((u64, u64, u64) -> u32),
        add_ref: win64_fn_ty!((u64) -> u32),
        release: win64_fn_ty!((u64) -> u32),
        connect_server: win64_fn_ty!((u64, u64, u64, u64, u64, u32, u64, u64, u64) -> u32),
    }
    #[repr(C)]
    struct WbemLocatorObj {
        vtable: &'static WbemLocatorVtable,
    }
    static WBEM_LOCATOR_VTABLE: WbemLocatorVtable = WbemLocatorVtable {
        qi: query_interface,
        add_ref,
        release,
        connect_server: locator_connect_server,
    };
    static WBEM_LOCATOR_OBJ: WbemLocatorObj = WbemLocatorObj {
        vtable: &WBEM_LOCATOR_VTABLE,
    };

    pub(crate) fn locator_object() -> u64 {
        core::ptr::addr_of!(WBEM_LOCATOR_OBJ) as u64
    }
}

pub(crate) fn wbem_locator_object() -> u64 {
    wbem_com::locator_object()
}

win64_fn! {
fn GetFirmwareType(out: u64) -> u32 {
    if !put(out, fs::wfs_firmware_type().value as u32) { return fail(87); }
    1
}
fn RegDisablePredefinedCache() -> u32 {
    // Predefined hives are resolved on every access in the in-memory registry.
    0
}
fn MapGenericMask(access: u64, mapping: u64) {
    if let (Some(mask), Some(grants)) = (get::<u32>(access), get::<[u8; 16]>(mapping)) {
        put(access, wat::wat_map_generic(mask, &grants));
    }
}
fn CertVerifyTimeValidity(time: u64, info: u64) -> i32 {
    let Some(info) = get::<[u8; 80]>(info) else { return -1 };
    wat::wat_cert_time(get::<u64>(time).unwrap_or_else(rt::clock), &info)
}
fn CreateEnvironmentBlock(out: u64, token: u64, _inherit: u32) -> u32 {
    if out == 0 { return fail(87); }
    if token != 0 { return fail(50); }
    let block = crate::win64_extended::GetEnvironmentStringsW();
    if block == 0 { return fail(8); }
    put(out, block);
    1
}
fn DestroyEnvironmentBlock(block: u64) -> u32 {
    crate::win64_extended::FreeEnvironmentStringsW(block)
}

}

use aluminos_win64::system_abi::Unavailable;

fn unavailable_result(kind: Unavailable) -> u64 {
    let r = wat::wat_unavailable(kind as u32);
    if r.aux == 1 { WSASetLastError(r.error as i32); }
    else if r.error != 0 { fail(r.error); }
    r.value
}

macro_rules! unavailable_entries {
    ($($kind:ident),+) => {
        pub(crate) fn unavailable_entry(kind: Unavailable) -> u64 {
            win64_fn! { $(fn $kind() -> u64 { unavailable_result(Unavailable::$kind) })+ }
            match kind { $(Unavailable::$kind => $kind as *const () as u64,)+ }
        }
    };
}

unavailable_entries!(
    Win32, NoMoreFiles, NotSupported, NoDevices, BadDevice, BadDeviceHandle, NoNetworkData,
    AppContainer, SecurityPackage, NamespaceProvider, NoProxyCallback, NoResult,
    NoDebugSymbols, UnspecifiedRole
);

pub(crate) fn resolve_geekbench_symbol(api: SystemWin32Api) -> u64 {
    static BANK: spin::Once<[u64; 216]> = spin::Once::new();
    let addresses = BANK.call_once(|| crate::win64_extended::thunk_bank![
        crate::win64_desktop_ext::CertControlStore, CertVerifyTimeValidity,
        crate::win64_extended::FileTimeToLocalFileTime,
        crate::win64_shell_net::GetUserPreferredUILanguages,
        crate::win64_extended::GetUserDefaultLCID, crate::win64_extended::GetThreadUILanguage,
        GetFirmwareType, AssignProcessToJobObject, CancelSynchronousIo, CompareStringA,
        CompareStringOrdinal, ConnectNamedPipe, ConvertThreadToFiberEx, CopyFile2, CopyFileA,
        CreateFile2, CreateJobObjectW, CreateNamedPipeA, CreateNamedPipeW, CreateSemaphoreExA,
        CreateWaitableTimerExW, DebugBreak, DeleteProcThreadAttributeList,
        ExpandEnvironmentStringsW, FillConsoleOutputAttribute, FillConsoleOutputCharacterW,
        FindFirstFileExA, FindFirstVolumeW, FindNextVolumeW, FindResourceA, FindVolumeClose,
        FlushViewOfFile, GenerateConsoleCtrlEvent, GetActiveProcessorCount,
        GetActiveProcessorGroupCount, GetCommState, GetCommTimeouts, GetComputerNameA,
        GetConsoleCursorInfo, GetConsoleScreenBufferInfo, GetConsoleTitleW,
        GetCurrentThreadStackLimits, GetDiskFreeSpaceA, GetDiskFreeSpaceExA, GetLargePageMinimum,
        GetLogicalDriveStringsW, GetLongPathNameW, GetMaximumProcessorCount,
        GetMaximumProcessorGroupCount, GetNamedPipeHandleStateA, GetNamedPipeHandleStateW,
        GetNumaHighestNodeNumber, GetNumaNodeProcessorMask, GetPriorityClass,
        GetProcessGroupAffinity, GetProcessIoCounters, GetProcessTimes, GetShortPathNameW,
        GetSystemPowerStatus, GetThreadGroupAffinity, GetThreadId, GetThreadTimes, GetVersion,
        GetVersionExA, GetVersionExW, GetVolumePathNameW, GetVolumePathNamesForVolumeNameW,
        InitializeProcThreadAttributeList, IsThreadAFiber, K32EnumProcessModulesEx, LockFile,
        MoveFileExA, NeedCurrentDirectoryForExePathW, OpenEventW, OpenMutexA, OpenMutexW,
        PathCchSkipRoot, Process32First, Process32Next, Process32FirstW, Process32NextW,
        PssCaptureSnapshot, PssFreeSnapshot, PssQuerySnapshot, PurgeComm, QueueUserWorkItem,
        ReOpenFile, crate::win64_sysinfo_fs::ReadDirectoryChangesW, RegisterWaitForSingleObject,
        SearchPathA, SearchPathW, SetConsoleCursorInfo, SetConsoleCursorPosition,
        SetConsoleTitleW, SetDllDirectoryA, SetFileCompletionNotificationModes,
        SetInformationJobObject, SetNamedPipeHandleState, SetPriorityClass,
        SetProcessInformation, SetThreadExecutionState, SetThreadGroupAffinity,
        SetWaitableTimerEx, SizeofResource, UnlockFile, UnregisterWait, UnregisterWaitEx,
        UpdateProcThreadAttribute, WaitNamedPipeW, WriteConsoleInputW, lstrcmpiA, lstrlenA,
        crate::win64_shell_net::NtCreateKey, crate::win64_shell_net::NtOpenKeyEx,
        crate::win64_shell_net::NtSetValueKey, crate::win64_shell_net::NtQueryValueKey,
        crate::win64_shell_net::NtDeleteKey, crate::win64_shell_net::RtlFormatCurrentUserKeyPath,
        RtlGetVersion, RtlNtStatusToDosError, RegDisablePredefinedCache, MapGenericMask,
        crate::win64_security::AddAccessAllowedAce, crate::win64_security::AddMandatoryAce,
        AdjustTokenPrivileges, AllocateAndInitializeSid,
        crate::win64_security::ConvertStringSecurityDescriptorToSecurityDescriptorW,
        CreateServiceW, DeleteService, FreeSid, GetLengthSid, GetSecurityInfo,
        GetSecurityDescriptorControl, GetSecurityDescriptorOwner, GetSecurityDescriptorGroup,
        GetSecurityDescriptorSacl, IsValidAcl, GetSidSubAuthority, GetSidSubAuthorityCount,
        crate::win64_security::GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor,
        IsValidSecurityDescriptor, LookupPrivilegeValueA, LookupPrivilegeValueW,
        crate::win64_security::OpenProcessToken, OpenThreadToken, RegConnectRegistryW,
        crate::win64_registry::RegCreateKeyExA, crate::win64_registry::RegCreateKeyExW,
        crate::win64_registry::RegCreateKeyW, crate::win64_registry::RegDeleteKeyExW,
        crate::win64_registry::RegDeleteKeyW, crate::win64_registry::RegDeleteValueW,
        crate::win64_registry::RegEnumKeyExW, crate::win64_registry::RegEnumValueA,
        crate::win64_registry::RegEnumValueW, crate::win64_registry::RegFlushKey, RegLoadKeyW,
        crate::win64_registry::RegQueryInfoKeyW, RegSaveKeyW,
        crate::win64_registry::RegSetValueExA, crate::win64_registry::RegSetValueExW,
        SetEntriesInAclA, SetSecurityDescriptorDacl, SetSecurityDescriptorGroup,
        SetSecurityDescriptorOwner, SetSecurityInfo, CreateDCA, GetAdaptersAddresses,
        crate::win64_winsock::GetAdaptersInfo, GetIfEntry, CoInitialize, OleRun,
        PowerGetActiveScheme, PowerReadFriendlyName, RpcStringFreeA, UuidCreate, UuidToStringA,
        CM_Get_Child, CM_Get_DevNode_Registry_PropertyW, CM_Get_DevNode_Status,
        CM_Get_Device_IDW, CM_Get_Sibling, CM_Open_DevNode_Key, SetupDiGetClassDevsA,
        SetupDiGetDeviceInterfaceDetailA, SHFileOperationW, SHGetFolderPathA, PathAppendA,
        wsprintfA, CreateEnvironmentBlock, DestroyEnvironmentBlock, GetUserProfileDirectoryW,
        GetProfileType, GetFileVersionInfoSizeW, GetFileVersionInfoW,
        win64_winhttp::WinHttpAddRequestHeaders, win64_winhttp::WinHttpCloseHandle,
        win64_winhttp::WinHttpConnect, win64_winhttp::WinHttpCrackUrl,
        win64_winhttp::WinHttpDetectAutoProxyConfigUrl,
        win64_winhttp::WinHttpGetDefaultProxyConfiguration,
        win64_winhttp::WinHttpGetIEProxyConfigForCurrentUser,
        win64_winhttp::WinHttpGetProxyForUrl, win64_winhttp::WinHttpOpen,
        win64_winhttp::WinHttpOpenRequest, win64_winhttp::WinHttpQueryDataAvailable,
        win64_winhttp::WinHttpQueryHeaders, win64_winhttp::WinHttpReadData,
        win64_winhttp::WinHttpReceiveResponse, win64_winhttp::WinHttpSendRequest,
        win64_winhttp::WinHttpSetOption, win64_winhttp::WinHttpWriteData, WSADuplicateSocketW,
        WSAGetOverlappedResult,
    ]);
    wat::wat_resolve(true, api as u32, &[], &[], addresses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_string_ordinal_handles_case_and_lengths() {
        let a: Vec<u16> = "Geekbench\0".encode_utf16().collect();
        let b: Vec<u16> = "geekbench\0".encode_utf16().collect();
        let c: Vec<u16> = "geekbench7\0".encode_utf16().collect();
        assert_eq!(CompareStringOrdinal(a.as_ptr() as u64, -1, b.as_ptr() as u64, -1, 1), 2);
        assert_eq!(CompareStringOrdinal(a.as_ptr() as u64, -1, b.as_ptr() as u64, -1, 0), 1);
        assert_eq!(CompareStringOrdinal(b.as_ptr() as u64, -1, c.as_ptr() as u64, -1, 1), 1);
        assert_eq!(CompareStringOrdinal(c.as_ptr() as u64, -1, b.as_ptr() as u64, -1, 1), 3);
        assert_eq!(CompareStringOrdinal(b.as_ptr() as u64, 9, c.as_ptr() as u64, 9, 1), 2);
    }

    #[test]
    fn volume_root_and_drive_list_respect_utf16_capacity() {
        let mut units = [0xffffu16; 6];
        let dst = units.as_mut_ptr() as u64;
        assert_eq!(GetVolumePathNameW(dst, dst, 3), 0);
        assert_eq!(units, [0xffff; 6]);
        assert_eq!(GetVolumePathNameW(dst, dst, 4), 1);
        assert_eq!(units, [67, 58, 92, 0, 0xffff, 0xffff]);
        assert_eq!(GetLogicalDriveStringsW(0, 0), 5);
        assert_eq!(GetLogicalDriveStringsW(5, dst), 4);
        assert_eq!(units, [67, 58, 92, 0, 0, 0xffff]);
    }

    #[test]
    fn path_cch_skip_root_handles_drive_unc_and_relative_paths() {
        let drive: Vec<u16> = "C:\\geekbench\\gb.exe\0".encode_utf16().collect();
        let mut out = 0u64;
        assert_eq!(PathCchSkipRoot(drive.as_ptr() as u64, &raw mut out as u64), 0);
        assert_eq!(out, drive.as_ptr() as u64 + 6);

        let unc: Vec<u16> = "\\\\server\\share\\file.bin\0".encode_utf16().collect();
        out = 0;
        assert_eq!(PathCchSkipRoot(unc.as_ptr() as u64, &raw mut out as u64), 0);
        assert_eq!(out, unc.as_ptr() as u64 + 15 * 2);

        let rel: Vec<u16> = "relative\\file.bin\0".encode_utf16().collect();
        out = 123;
        assert_ne!(PathCchSkipRoot(rel.as_ptr() as u64, &raw mut out as u64), 0);
        assert_eq!(out, 0);
    }

    #[test]
    fn version_power_and_computer_name_populate_valid_structures() {
        assert_eq!(GetVersion() & 0xffff, 10);
        assert_eq!(GetVersion() >> 16, 19045);

        let mut ver = [0u8; 284];
        ver[..4].copy_from_slice(&284u32.to_le_bytes());
        assert_eq!(RtlGetVersion(ver.as_mut_ptr() as u64), 0);
        assert_eq!(u32::from_le_bytes(ver[4..8].try_into().unwrap()), 10);
        assert_eq!(u32::from_le_bytes(ver[12..16].try_into().unwrap()), 19045);
        assert_eq!(ver[282], 1);

        let mut power = [0u8; 12];
        assert_eq!(GetSystemPowerStatus(power.as_mut_ptr() as u64), 1);
        assert_eq!(power[0], 1);
        assert_eq!(power[1], 128);

        let mut plan_size = 0u32;
        assert_eq!(
            PowerReadFriendlyName(0, 0, 0, 0, 0, &raw mut plan_size as u64),
            0
        );
        assert_eq!(plan_size, 34);
        let mut plan_buf = [0u16; 32];
        assert_eq!(
            PowerReadFriendlyName(
                0,
                0,
                0,
                0,
                plan_buf.as_mut_ptr() as u64,
                &raw mut plan_size as u64
            ),
            0
        );
        assert!(
            plan_buf[..17]
                .iter()
                .copied()
                .eq("High performance\0".encode_utf16())
        );

        let mut name = [0u8; 16];
        let mut name_len = 16u32;
        assert_eq!(
            GetComputerNameA(name.as_mut_ptr() as u64, &raw mut name_len as u64),
            1
        );
        assert_eq!(name_len, 8);
        assert_eq!(&name[..9], b"ALUMINOS\0");
    }

    #[test]
    fn processor_group_and_numa_queries_match_cpu_count() {
        let n = cpu_count();
        assert_eq!(GetActiveProcessorCount(0xffff), n as u32);
        assert_eq!(GetActiveProcessorCount(0), n.min(64) as u32);
        assert_eq!(GetActiveProcessorCount(7), 0);
        assert_eq!(GetActiveProcessorGroupCount(), n.div_ceil(64).max(1) as u16);

        let mut highest = u32::MAX;
        assert_eq!(GetNumaHighestNodeNumber(&raw mut highest as u64), 1);
        assert_eq!(highest, 0);

        let mut mask = 0u64;
        assert_eq!(GetNumaNodeProcessorMask(0, &raw mut mask as u64), 1);
        assert_eq!(mask, crate::win64_extended::cpu_mask(n.min(64)));
        assert_eq!(GetNumaNodeProcessorMask(1, &raw mut mask as u64), 0);
    }
}
