//! Additional builtin Win64 entry points used by Cyberpunk 2077.
#![allow(non_snake_case)]
use crate::{
    arch::win64::{call_win64_callback, win64_fn, with_kernel_gs},
    win64_runtime::cp2077 as rt,
};
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use aluminos_win64::cp2077_abi::Cp2077Api;
use core::net::Ipv4Addr;

// Win64 supplies addresses in the active process's shared address space.
// ABI output structures may be packed, including FILETIME and WIN32_FIND_DATA.
fn put<T: Copy>(address: u64, value: T) -> bool {
    if address == 0 {
        return false;
    }
    unsafe { (address as *mut T).write_unaligned(value) };
    true
}
fn get<T: Copy>(address: u64) -> Option<T> {
    if address == 0 {
        return None;
    }
    Some(unsafe { (address as *const T).read_unaligned() })
}
fn copy<T: Copy>(address: u64, src: &[T]) -> bool {
    if address == 0 {
        return false;
    }
    unsafe {
        core::ptr::copy(
            src.as_ptr().cast::<u8>(),
            address as *mut u8,
            core::mem::size_of_val(src),
        )
    };
    true
}
#[allow(unused_unsafe)]
pub(crate) fn kernel<R>(f: impl FnOnce(u64) -> R) -> R {
    unsafe { with_kernel_gs(f) }
}
#[allow(unused_unsafe)]
fn callback(proc: u64, args: [u64; 4], teb: u64) -> u64 {
    unsafe { call_win64_callback(proc, args[0], args[1], args[2], args[3], teb) }
}
fn wide(p: u64) -> Option<String> {
    unsafe { crate::win64_runtime::read_wide_string_pub(p as *const u16, 32768) }
}
fn ansi(p: u64) -> Option<String> {
    unsafe { crate::win64_runtime::read_ansi_string_pub(p as *const u8, 4096) }
}
fn write_text(text: &str, dst: u64, cap: u32) -> u32 {
    let count = text.encode_utf16().count() as u32 + 1;
    if cap == 0 {
        return count;
    }
    if cap < count || dst == 0 {
        return 0;
    }
    for (i, c) in text.encode_utf16().chain(core::iter::once(0)).enumerate() {
        put(dst + 2 * i as u64, c);
    }
    count
}
fn alloc_copy<T: Copy>(src: &[T]) -> u64 {
    let ptr = rt::alloc(core::mem::size_of_val(src), false);
    copy(ptr, src);
    ptr
}
fn fail(code: u32) -> u32 {
    rt::error(code);
    0
}
const SAVED_GAMES: &str = r"C:\Users\AluminOS\Saved Games";
fn cpu_count() -> usize {
    kernel(|_| crate::browser_smp::homes().cpu_count() as usize).max(1)
}
fn cpu_mask(count: usize) -> u64 {
    u64::MAX >> (64 - count.clamp(1, 64))
}
fn ram_bytes() -> u64 {
    use limine::memmap::*;
    crate::MAP.response().map_or(0, |map| {
        map.entries()
            .iter()
            .filter(|entry| {
                matches!(
                    entry.type_,
                    MEMMAP_USABLE
                        | MEMMAP_BOOTLOADER_RECLAIMABLE
                        | MEMMAP_EXECUTABLE_AND_MODULES
                        | MEMMAP_ACPI_RECLAIMABLE
                        | MEMMAP_ACPI_NVS
                )
            })
            .map(|entry| entry.length)
            .sum()
    })
}
pub(crate) fn memory_status(length: u32) -> [u64; 7] {
    kernel(|_| {
        let total = ram_bytes();
        let (free, reserved) = rt::memory_usage();
        let load = total.saturating_sub(free).saturating_mul(100).checked_div(total).unwrap_or(0);
        let virtual_space = 0x7fff_fffe_0000u64;
        [u64::from(length) | (load << 32), total, free, total, free, virtual_space,
            virtual_space.saturating_sub(reserved)]
    })
}

fn calendar(ticks: u64) -> Option<[u16; 8]> {
    if ticks > i64::MAX as u64 {
        return None;
    }
    let ms = ticks / 10000;
    let days = (ms / 86400000) as i64;
    let z = days - 134774 + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    Some([
        (era * 400 + yoe + i64::from(month <= 2)) as u16,
        month as u16,
        ((days + 1) % 7) as u16,
        day as u16,
        (ms / 3600000 % 24) as u16,
        (ms / 60000 % 60) as u16,
        (ms / 1000 % 60) as u16,
        (ms % 1000) as u16,
    ])
}
fn filetime(date: [u16; 8]) -> Option<u64> {
    let [year, month, _, day, h, m, s, ms] = date;
    if year < 1601
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || h >= 24
        || m >= 60
        || s >= 60
        || ms >= 1000
    {
        return None;
    }
    let y = i64::from(year) - i64::from(month <= 2);
    let mp = i64::from(month) + if month <= 2 { 9 } else { -3 };
    let yoe = y % 400;
    let days =
        y / 400 * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + i64::from(day)
            - 1
            - 719468
            + 134774;
    let millis = (((u64::try_from(days).ok()? * 24 + u64::from(h)) * 60 + u64::from(m)) * 60
        + u64::from(s))
        * 1000
        + u64::from(ms);
    let ticks = millis.checked_mul(10000)?;
    (calendar(ticks)?[3] == day).then_some(ticks)
}
win64_fn! {
fn LocalAlloc(flags: u32, size: usize) -> u64 {
    rt::alloc(size, flags & 0x40 != 0)
}
fn GlobalFree(p: u64) -> u64 {
    if rt::free(p) { 0 } else { p }
}
fn GlobalLock(p: u64) -> u64 {
    p
}
fn CoTaskMemAlloc(size: usize) -> u64 {
    rt::alloc(size, false)
}
fn CoTaskMemFree(p: u64) {
    rt::free(p);
}
fn SysAllocString(s: u64) -> u64 {
    if s == 0 {
        return 0;
    }
    let mut bytes = 0u32;
    while get::<u16>(s + u64::from(bytes)) != Some(0) {
        let Some(next) = bytes.checked_add(2) else {
            return 0;
        };
        bytes = next;
    }
    let base = rt::alloc(bytes as usize + 6, false);
    if !put(base, bytes) {
        return 0;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(s as *const u8, (base + 4) as *mut u8, bytes as usize + 2)
    };
    base + 4
}
fn SysFreeString(p: u64) {
    if p >= 4 {
        rt::free(p - 4);
    }
}
fn VariantInit(p: u64) {
    put(p, 0u16);
}
fn VariantClear(p: u64) -> u32 {
    if put(p, 0u16) { 0 } else { 0x80070057 }
}
fn GetLogicalProcessorInformationEx(relation: u32, buf: u64, length: u64) -> u32 {
    let Some(cap) = get::<u32>(length) else {
        return fail(87);
    };
    let cores = matches!(relation, 0 | 0xffff);
    let groups = matches!(relation, 4 | 0xffff);
    if !cores && !groups {
        return fail(87);
    }
    let n = cpu_count();
    let ng = n.div_ceil(64);
    let required = usize::from(cores) * 48 * n + usize::from(groups) * (32 + 48 * ng);
    put(length, required as u32);
    if buf == 0 || (cap as usize) < required {
        return fail(122);
    }
    kernel(|_| copy(buf, &vec![0u8; required]));
    let mut p = buf;
    if cores {
        for i in 0..n {
            put(p, 0u32);
            put(p + 4, 48u32);
            put(p + 30, 1u16);
            put(p + 32, 1u64 << (i % 64));
            put(p + 40, (i / 64) as u16);
            p += 48;
        }
    }
    if groups {
        put(p, 4u32);
        put(p + 4, (32 + 48 * ng) as u32);
        put(p + 8, ng as u16);
        put(p + 10, ng as u16);
        for i in 0..ng {
            let count = (n - 64 * i).min(64);
            let q = p + 32 + 48 * i as u64;
            put(q, count as u8);
            put(q + 1, count as u8);
            put(q + 40, cpu_mask(count));
        }
    }
    1
}
fn GetSystemCpuSetInformation(buf: u64, size: u32, length: u64, _process: u64, _flags: u32) -> u32 {
    let n = cpu_count();
    if !put(length, (32 * n) as u32) {
        return fail(87);
    }
    if buf == 0 || (size as usize) < 32 * n {
        return fail(122);
    }
    for i in 0..n {
        let p = buf + 32 * i as u64;
        put(p, [0u8; 32]);
        put(p, 32u32);
        put(p + 8, i as u32);
        put(p + 12, (i / 64) as u16);
        put(p + 14, (i % 64) as u8);
        put(p + 15, (i % 64) as u8);
    }
    1
}
fn SetThreadAffinityMask(thread: u64, mask: u64) -> u64 {
    let key = if thread == u64::MAX - 1 {
        u64::from(rt::tid())
    } else {
        thread
    };
    let active = cpu_mask(cpu_count());
    kernel(|_| rt::affinity(key, mask, active))
}
fn SleepEx(ms: u32, _alert: u32) -> u32 {
    rt::sleep(ms);
    0
}
fn CreateEventExA(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
    rt::event(sec, name, flags)
}
fn FlsAlloc(_callback: u64) -> u32 {
    rt::tls_alloc()
}
fn FlsSetValue(slot: u32, value: u64) -> i32 {
    rt::tls_set(slot, value)
}
fn InitializeSListHead(head: u64) {
    put(head, [0u64; 2]);
}
fn InterlockedPushEntrySList(head: u64, entry: u64) -> u64 {
    static LOCK: spin::Mutex<()> = spin::Mutex::new(());
    if head == 0 || entry == 0 || (head | entry) & 15 != 0 {
        return 0;
    }
    kernel(|_| {
        let _lock = LOCK.lock();
        let [counts, link] = get::<[u64; 2]>(head).unwrap();
        let prev = link & !15;
        put(entry, prev);
        put(
            head,
            [
                counts.wrapping_add(1 << 16) & !0xffff | u64::from((counts as u16).wrapping_add(1)),
                entry | 1,
            ],
        );
        prev
    })
}
fn GetPhysicallyInstalledSystemMemory(out: u64) -> u32 {
    put(out, kernel(|_| ram_bytes()) / 1024) as u32
}
fn GlobalMemoryStatus(out: u64) {
    if out == 0 {
        return;
    }
    put(out, memory_status(56));
}
fn VerSetConditionMask(mut_mask: u64, types: u32, cond: u8) -> u64 {
    let mut mask = mut_mask;
    for i in 0..8 {
        if types & (1 << i) != 0 {
            mask |= u64::from(cond & 7) << (3 * i);
        }
    }
    mask
}
fn GetEnvironmentStringsW() -> u64 {
    kernel(|_| rt::environment().map_or(0, |v| alloc_copy(&v)))
}
fn FreeEnvironmentStringsW(p: u64) -> u32 {
    rt::free(p) as u32
}
fn SetEnvironmentVariableW(name: u64, value: u64) -> u32 {
    kernel(|_| {
        let Some(key) = wide(name) else { return 0 };
        if key.is_empty() || key.contains('=') {
            return 0;
        }
        let val = if value == 0 {
            None
        } else {
            let Some(v) = wide(value) else { return 0 };
            Some(v)
        };
        rt::set_environment(key, val) as u32
    })
}
fn GetUserDefaultLocaleName(buf: u64, size: u32) -> u32 {
    write_text("en-US", buf, size)
}
fn GetLocaleInfoW(_locale: u32, kind: u32, buf: u64, size: u32) -> u32 {
    let text = match kind & 0xffff {
        1 => "0409",
        2 => "English (United States)",
        3 => "ENU",
        4 => "English",
        0xe => ".",
        0xf => ",",
        0x14 => "$",
        0x1d => "/",
        0x1e => ":",
        0x1f => "M/d/yyyy",
        0x20 => "dddd, MMMM d, yyyy",
        0x28 => "AM",
        0x29 => "PM",
        0x5c => "en-US",
        0x59 => "en",
        0x5a => "US",
        _ => return fail(1004),
    };
    write_text(text, buf, size)
}
fn lstrcmpA(a: u64, b: u64) -> i32 {
    let mut i = 0;
    loop {
        let x = get::<u8>(a + i).unwrap_or(0);
        let y = get::<u8>(b + i).unwrap_or(0);
        if x != y || x == 0 {
            return i32::from(x) - i32::from(y);
        }
        i += 1;
    }
}
fn GetSystemTime(out: u64) {
    if let Some(date) = calendar(rt::clock()) {
        put(out, date);
    }
}
fn FileTimeToSystemTime(src: u64, out: u64) -> u32 {
    get(src)
        .and_then(calendar)
        .is_some_and(|date| put(out, date)) as u32
}
fn SystemTimeToFileTime(src: u64, out: u64) -> u32 {
    get(src)
        .and_then(filetime)
        .is_some_and(|ticks| put(out, ticks)) as u32
}
fn FileTimeToLocalFileTime(src: u64, out: u64) -> u32 {
    get::<u64>(src).is_some_and(|v| put(out, v)) as u32
}
fn GetTimeZoneInformation(out: u64) -> u32 {
    if !put(out, [0u8; 172]) {
        return u32::MAX;
    }
    write_text("UTC", out + 4, 32);
    write_text("UTC", out + 88, 32);
    0
}
fn GetDateFormatW(_locale: u32, _flags: u32, time: u64, fmt: u64, out: u64, size: u32) -> u32 {
    format_date_time(time, fmt, out, size, false)
}
fn GetTimeFormatW(_locale: u32, _flags: u32, time: u64, fmt: u64, out: u64, size: u32) -> u32 {
    format_date_time(time, fmt, out, size, true)
}
fn timeGetDevCaps(out: u64, size: u32) -> u32 {
    if size >= 8 && put(out, [1u32, 1_000_000]) {
        0
    } else {
        97
    }
}
}

pub(crate) fn matches_filename(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.as_bytes(), name.as_bytes());
    if pattern == "*.*" {
        return true;
    }
    let (mut i, mut j, mut star, mut retry) = (0, 0, None, 0);
    while j < n.len() {
        if i < p.len() && (p[i] == b'?' || p[i].eq_ignore_ascii_case(&n[j])) {
            i += 1;
            j += 1;
        } else if p.get(i) == Some(&b'*') {
            star = Some(i);
            retry = j;
            i += 1;
        } else if let Some(last) = star {
            retry += 1;
            j = retry;
            i = last + 1;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == b'*')
}

fn format_date_time(time: u64, fmt: u64, out: u64, size: u32, clock: bool) -> u32 {
    let date = if time == 0 {
        calendar(rt::clock())
    } else {
        get(time)
    };
    let Some([y, m, w, d, h, min, s, _]) = date else {
        return fail(87);
    };
    if !(1..=12).contains(&m) || w > 6 {
        return fail(87);
    }
    kernel(|_| {
        let pattern = wide(fmt)
            .unwrap_or_else(|| String::from(if clock { "h:mm:ss tt" } else { "M/d/yyyy" }));
        let months = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let days = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        let mut result = String::new();
        let mut chars = pattern.chars().peekable();
        let mut quoted = false;
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&c) {
                    chars.next();
                    result.push(c);
                } else {
                    quoted = !quoted;
                }
                continue;
            }
            if quoted {
                result.push(c);
                continue;
            }
            let mut width = 1;
            while chars.peek() == Some(&c) {
                chars.next();
                width += 1;
            }
            let n = match c {
                'M' if width >= 3 => {
                    let name = months[m as usize - 1];
                    result.push_str(if width == 3 { &name[..3] } else { name });
                    continue;
                }
                'd' if width >= 3 => {
                    let name = days[w as usize];
                    result.push_str(if width == 3 { &name[..3] } else { name });
                    continue;
                }
                't' => {
                    let marker = if h < 12 { "AM" } else { "PM" };
                    result.push_str(if width == 1 { &marker[..1] } else { marker });
                    continue;
                }
                'M' => m,
                'd' => d,
                'y' if width <= 2 => y % 100,
                'y' => y,
                'H' => h,
                'h' => (h + 11) % 12 + 1,
                'm' => min,
                's' => s,
                _ => {
                    for _ in 0..width {
                        result.push(c);
                    }
                    continue;
                }
            };
            result.push_str(&format!("{n:0width$}"));
        }
        write_text(&result, out, size)
    })
}
fn user_name(dst: u64, len: u64, unicode: bool) -> u32 {
    let Some(cap) = get::<u32>(len) else {
        return fail(87);
    };
    put(len, 9u32);
    if cap < 9 || dst == 0 {
        return fail(122);
    }
    if unicode {
        write_text("AluminOS", dst, cap);
    } else {
        copy(dst, b"AluminOS\0");
    }
    1
}
fn path_a(path: &str, out: u64, size: u32) -> u32 {
    if size as usize <= path.len() || out == 0 {
        return path.len() as u32 + 1;
    }
    copy(out, path.as_bytes());
    put(out + path.len() as u64, 0u8);
    path.len() as u32
}
pub(crate) fn find_close_address() -> u64 {
    FindClose as *const () as u64
}
win64_fn! {
fn PathFileExistsW(path: u64) -> u32 {
    kernel(|_| wide(path).and_then(|p| rt::file_metadata(&p)).is_some() as u32)
}
fn GetFileAttributesExW(path: u64, level: u32, data: u64) -> u32 {
    if level != 0 || data == 0 {
        return fail(87);
    }
    let Some((attr, len)) = kernel(|_| wide(path).and_then(|p| rt::file_metadata(&p))) else {
        return fail(2);
    };
    put(data, [0u32; 9]);
    put(data, attr);
    put(data + 28, (len >> 32) as u32);
    put(data + 32, len as u32);
    1
}
fn FindFirstFileExW(path: u64, level: u32, data: u64, op: u32, _filter: u64, _flags: u32) -> u64 {
    if data == 0 || level > 1 || op != 0 {
        fail(87);
        return u64::MAX;
    }
    let Some(handle) = kernel(|_| wide(path).and_then(|p| rt::find_files(&p))) else {
        fail(2);
        return u64::MAX;
    };
    if FindNextFileW(handle, data) == 0 {
        FindClose(handle);
        return u64::MAX;
    }
    handle
}
fn FindNextFileW(handle: u64, data: u64) -> u32 {
    if data == 0 {
        return fail(87);
    }
    let ok = kernel(|_| {
        let Some((name, attr, len)) = rt::find_next(handle) else {
            return false;
        };
        put(data, [0u8; 592]);
        put(data, attr);
        put(data + 28, (len >> 32) as u32);
        put(data + 32, len as u32);
        write_text(&name, data + 44, 260) != 0
    });
    if ok { 1 } else { fail(18) }
}
fn FindClose(handle: u64) -> u32 {
    kernel(|_| rt::find_close(handle) as u32)
}
fn RemoveDirectoryW(path: u64) -> u32 {
    if kernel(|_| wide(path).is_some_and(|p| rt::remove_directory(&p))) {
        1
    } else {
        fail(5)
    }
}
fn GetTempPathA(size: u32, out: u64) -> u32 {
    path_a("C:\\tmp\\", out, size)
}
fn GetFinalPathNameByHandleA(handle: u64, out: u64, size: u32, _flags: u32) -> u32 {
    kernel(|_| {
        rt::file_path(handle).map_or(0, |p| {
            path_a(&format!(r"\\?\C:{}", p.replace('/', r"\")), out, size)
        })
    })
}
fn SHGetKnownFolderPath(_id: u64, _flags: u32, _token: u64, out: u64) -> u32 {
    if out == 0 {
        return 0x80070057;
    }
    let p = kernel(|_| {
        alloc_copy(
            &SAVED_GAMES
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect::<Vec<_>>(),
        )
    });
    put(out, p);
    if p != 0 { 0 } else { 0x8007000e }
}
fn SHGetSpecialFolderPathW(_hwnd: u64, out: u64, _id: u32, _create: u32) -> u32 {
    (write_text(SAVED_GAMES, out, 260) != 0) as u32
}
fn GetUserNameA(out: u64, size: u64) -> u32 {
    user_name(out, size, false)
}
fn GetUserNameW(out: u64, size: u64) -> u32 {
    user_name(out, size, true)
}
fn GetOverlappedResult(_handle: u64, over: u64, count: u64, _wait: u32) -> u32 {
    if over == 0 {
        return fail(87);
    }
    put(count, get::<u64>(over + 8).unwrap_or(0) as u32) as u32
}
fn GetOverlappedResultEx(handle: u64, over: u64, count: u64, ms: u32, _alert: u32) -> u32 {
    GetOverlappedResult(handle, over, count, ms)
}
fn RtlPcToFileHeader(pc: u64, out: u64) -> u64 {
    let base = kernel(|_| rt::module_base(pc));
    put(out, base);
    base
}
fn GetProcessId(_handle: u64) -> u32 {
    rt::pid()
}
fn TerminateProcess(_handle: u64, code: u32) -> u32 {
    rt::exit(code)
}
fn RaiseFailFastException(_record: u64, _context: u64, _flags: u32) {
    rt::exit(1)
}
fn GetErrorMode() -> u32 {
    kernel(|_| rt::error_mode(None))
}
fn SetErrorMode(mode: u32) -> u32 {
    kernel(|_| rt::error_mode(Some(mode)))
}
fn SendMessageW(hwnd: u64, msg: u32, w: u64, l: u64) -> i64 {
    let proc = kernel(|_| rt::wndproc(hwnd));
    CallWindowProcW(proc, hwnd, msg, w, l)
}
fn CallWindowProcW(proc: u64, hwnd: u64, msg: u32, w: u64, l: u64) -> i64 {
    if proc == 0 {
        return rt::default_proc(hwnd, msg, w, l);
    }
    kernel(|teb| callback(proc, [hwnd, u64::from(msg), w, l], teb)) as i64
}
fn EnumWindows(proc: u64, param: u64) -> u32 {
    if proc == 0 {
        return fail(87);
    }
    kernel(|teb| {
        rt::window_handles()
            .into_iter()
            .all(|hwnd| callback(proc, [hwnd, param, 0, 0], teb) != 0) as u32
    })
}
fn SetForegroundWindow(hwnd: u64) -> i32 {
    kernel(|_| rt::focus(hwnd))
}
fn GetWindowThreadProcessId(hwnd: u64, pid: u64) -> u32 {
    let Some((tid, _)) = kernel(|_| rt::window_owner(hwnd)) else { return 0; };
    put(pid, rt::pid());
    tid
}
fn GetWindowTextA(hwnd: u64, out: u64, size: i32) -> i32 {
    if out == 0 || size <= 0 {
        return 0;
    }
    kernel(|_| {
        let title = rt::window_title(hwnd).unwrap_or_default();
        let n = title.len().min(size as usize - 1);
        copy(out, &title.as_bytes()[..n]);
        put(out + n as u64, 0u8);
        n as i32
    })
}
fn GetMessagePos() -> u32 {
    let pos = rt::cursor();
    (pos.x as u16 as u32) | ((pos.y as u16 as u32) << 16)
}
fn BeginPaint(hwnd: u64, out: u64) -> u64 {
    if out == 0 || rt::window_exists(hwnd) == 0 {
        return 0;
    }
    put(out, [0u8; 72]);
    put(out, hwnd);
    rt::rect(hwnd, (out + 12) as *mut _);
    hwnd
}
fn MapVirtualKeyW(code: u32, mode: u32) -> u32 {
    const KEYS: &[u8] =
        b"\0\x1b1234567890-=\x08\tQWERTYUIOP[]\r\x11ASDFGHJKL;'\x60\x10\\ZXCVBNM,./\x10*\x12 ";
    match mode {
        0 | 4 => KEYS.iter().position(|k| u32::from(*k) == code).unwrap_or(0) as u32,
        1 | 3 => KEYS.get(code as usize & 255).copied().unwrap_or(0) as u32,
        2 if (48..=90).contains(&code) => code,
        _ => 0,
    }
}
fn GetKeyNameTextA(param: u32, out: u64, size: i32) -> i32 {
    if size < 2 || out == 0 {
        return 0;
    }
    let key = MapVirtualKeyW(param >> 16, 1) as u8;
    if !key.is_ascii_graphic() {
        put(out, 0u8);
        return 0;
    }
    put(out, [key, 0]);
    1
}
fn EnumDisplayDevicesW(name: u64, index: u32, out: u64, _flags: u32) -> u32 {
    if name != 0 || index != 0 || get::<u32>(out).unwrap_or(0) < 840 {
        return 0;
    }
    put(out, [0u8; 840]);
    put(out, 840u32);
    write_text(r"\\.\DISPLAY1", out + 4, 32);
    write_text("AluminOS Display", out + 68, 128);
    put(out + 324, 5u32);
    1
}
fn SetStdHandle(kind: u32, handle: u64) -> u32 {
    kernel(|_| rt::set_std_handle(kind, handle) as u32)
}
fn WriteConsoleW(handle: u64, buf: u64, len: u32, written: u64, _reserved: u64) -> u32 {
    if buf == 0 && len != 0 {
        return fail(87);
    }
    kernel(|_| {
        let words = (0..len)
            .map(|i| get::<u16>(buf + 2 * u64::from(i)).unwrap_or(0))
            .collect::<Vec<_>>();
        let text = String::from_utf16_lossy(&words);
        if rt::console(handle, text.as_bytes()) == 0 {
            return 0;
        }
        put(written, len);
        1
    })
}
}

fn guid_text(id: [u8; 16]) -> String {
    let a = u32::from_le_bytes(id[0..4].try_into().unwrap());
    let b = u16::from_le_bytes([id[4], id[5]]);
    let c = u16::from_le_bytes([id[6], id[7]]);
    format!(
        "{{{a:08X}-{b:04X}-{c:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        id[8], id[9], id[10], id[11], id[12], id[13], id[14], id[15]
    )
}
win64_fn! {
fn CoCreateGuid(out: u64) -> u32 {
    let mut bytes = [0u8; 16];
    if out == 0 {
        return 0x80070057;
    }
    if !kernel(|_| crate::arch::entropy::fill(&mut bytes).is_ok()) {
        return 0x80004005;
    }
    bytes[7] = bytes[7] & 15 | 64;
    bytes[8] = bytes[8] & 63 | 128;
    put(out, bytes);
    0
}
fn StringFromGUID2(id: u64, out: u64, size: i32) -> i32 {
    if size < 39 || out == 0 {
        return 0;
    }
    kernel(|_| {
        get(id).map_or(0, |bytes| {
            write_text(&guid_text(bytes), out, size as u32) as i32
        })
    })
}
fn CoCreateInstance(_class: u64, _outer: u64, _ctx: u32, _iid: u64, out: u64) -> u32 {
    put(out, 0u64);
    0x80040111
}
fn WSAStartup(version: u16, out: u64) -> i32 {
    if out == 0 {
        return 10014;
    }
    if version as u8 == 0 || version as u8 > 2 {
        return 10092;
    }
    put(out, [0u8; 408]);
    put(out, version);
    put(out + 2, 0x0202u16);
    copy(out + 16, b"AluminOS Winsock\0");
    copy(out + 273, b"Network unavailable\0");
    0
}
fn WSAGetLastError() -> i32 {
    let tid = rt::tid();
    kernel(|_| rt::socket_error(tid, None))
}
fn WSASetLastError(err: i32) {
    let tid = rt::tid();
    kernel(|_| rt::socket_error(tid, Some(err)));
}
fn htons(n: u16) -> u16 {
    n.to_be()
}
fn htonl(n: u32) -> u32 {
    n.to_be()
}
fn inet_addr(src: u64) -> u32 {
    kernel(|_| {
        ansi(src)
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .map_or(u32::MAX, |ip| u32::from_ne_bytes(ip.octets()))
    })
}
fn inet_ntoa(ip: u32) -> u64 {
    let tid = rt::tid();
    kernel(|_| rt::address_string(tid, &Ipv4Addr::from(ip.to_ne_bytes()).to_string()))
}
fn inet_pton(family: i32, src: u64, out: u64) -> i32 {
    if family != 2 {
        WSASetLastError(10047);
        return -1;
    }
    if src == 0 || out == 0 {
        WSASetLastError(10014);
        return -1;
    }
    kernel(|_| {
        ansi(src)
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .is_some_and(|ip| put(out, ip.octets())) as i32
    })
}
fn inet_ntop(family: i32, src: u64, out: u64, size: usize) -> u64 {
    if family != 2 {
        WSASetLastError(10047);
        return 0;
    }
    if src == 0 || out == 0 {
        WSASetLastError(10014);
        return 0;
    }
    let ok = kernel(|_| {
        let text = Ipv4Addr::from(get::<[u8; 4]>(src).unwrap()).to_string();
        if size <= text.len() {
            return false;
        }
        copy(out, text.as_bytes());
        put(out + text.len() as u64, 0u8);
        true
    });
    if ok {
        out
    } else {
        WSASetLastError(10014);
        0
    }
}
fn gethostname(out: u64, size: i32) -> i32 {
    if size >= 9 && copy(out, b"AluminOS\0") {
        0
    } else {
        WSASetLastError(10014);
        -1
    }
}
fn HidD_GetHidGuid(out: u64) {
    put(
        out,
        [
            0xb2u8, 0x55, 0x1e, 0x4d, 0x6f, 0xf1, 0xcf, 0x11, 0x88, 0xcb, 0, 0x11, 0x11, 0, 0, 0x30,
        ],
    );
}
fn EnumerateLoadedModules64(_process: u64, proc: u64, ctx: u64) -> u32 {
    if proc == 0 {
        return fail(87);
    }
    kernel(|teb| {
        for (mut name, base, len) in rt::modules() {
            name.push('\0');
            if callback(proc, [name.as_ptr() as u64, base, len, ctx], teb) == 0 {
                break;
            }
        }
        1
    })
}
fn EnumSystemLocalesW(proc: u64, _flags: u32) -> u32 {
    if proc == 0 {
        return fail(87);
    }
    let id = [48u16, 48, 48, 48, 48, 52, 48, 57, 0];
    kernel(|teb| callback(proc, [id.as_ptr() as u64, 0, 0, 0], teb));
    1
}
fn HeapQueryInformation(_heap: u64, class: u32, out: u64, size: usize, len: u64) -> u32 {
    if class != 0 {
        return fail(50);
    }
    put(len, 4usize);
    if size < 4 || !put(out, 0u32) {
        return fail(122);
    }
    1
}
fn GetExitCodeProcess(_handle: u64, out: u64) -> u32 {
    put(out, 259u32) as u32
}
fn K32EnumProcesses(buf: u64, size: u32, used: u64) -> u32 {
    if size < 4 || !put(buf, rt::pid()) {
        return fail(122);
    }
    put(used, 4u32) as u32
}
fn K32EnumProcessModules(_proc: u64, buf: u64, size: u32, needed: u64) -> u32 {
    kernel(|_| {
        let modules = rt::modules();
        if !put(needed, (modules.len() * 8) as u32) {
            return 0;
        }
        for (i, (_, base, _)) in modules.into_iter().take((size / 8) as usize).enumerate() {
            if buf == 0 {
                return 0;
            }
            put(buf + 8 * i as u64, base);
        }
        1
    })
}
fn K32GetModuleBaseNameA(_proc: u64, module: u64, buf: u64, size: u32) -> u32 {
    kernel(|_| {
        rt::modules()
            .into_iter()
            .find(|(_, base, _)| *base == module)
            .map_or(0, |(name, _, _)| {
                if buf == 0 || size == 0 {
                    return 0;
                }
                let n = name.len().min(size as usize - 1);
                copy(buf, &name.as_bytes()[..n]);
                put(buf + n as u64, 0u8);
                n as u32
            })
    })
}
fn SystemParametersInfoW(action: u32, _param: u32, out: u64, _flags: u32) -> u32 {
    match action {
        0x30 => kernel(|_| {
            let (width, height) = crate::win64_runtime::primary_output_size();
            put(out, [0, 0, width as i32, height as i32]) as u32
        }),
        0x1000 | 0x100a | 0x1042 => put(out, 0u32) as u32,
        _ => fail(50),
    }
}
}
pub(crate) fn extra_symbol(dll: &str, name: &str) -> Option<u64> {
    if !dll.eq_ignore_ascii_case("ws2_32") && !dll.eq_ignore_ascii_case("ws2_32.dll") {
        return None;
    }
    match name {
        "WSASetLastError" => Some(WSASetLastError as *const () as u64),
        "gethostname" => Some(gethostname as *const () as u64),
        _ => None,
    }
}
win64_fn! {
fn GetDesktopWindow() -> u64 {
    0x7fff_0000_0001
}
fn GetParent(hwnd: u64) -> u64 {
    kernel(|_| rt::window_owner(hwnd).map_or(0, |(_, parent)| parent))
}
fn LoadStringW(_module: u64, _id: u32, out: u64, size: i32) -> i32 {
    if size > 0 {
        put(out, 0u16);
    }
    0
}
fn GetConsoleWindow() -> u64 {
    0
}
fn ReadConsoleW(_handle: u64, _buf: u64, _size: u32, count: u64, _control: u64) -> u32 {
    put(count, 0u32);
    fail(6)
}
fn OpenFileMappingW(_access: u32, _inherit: u32, _name: u64) -> u64 {
    fail(2);
    0
}
fn OpenThread(_access: u32, _inherit: u32, _tid: u32) -> u64 {
    fail(50);
    0
}
fn GetConsoleOutputCP() -> u32 {
    65001
}
fn GetOEMCP() -> u32 {
    437
}
fn GetUserDefaultLCID() -> u32 {
    0x0409
}
fn GetThreadUILanguage() -> u16 {
    0x0409
}
fn TrackMouseEvent(info: u64) -> u32 {
    if get::<u32>(info) != Some(24) {
        return fail(87);
    }
    rt::window_exists(get(info + 8).unwrap_or(0)) as u32
}
fn EndPaint(hwnd: u64, _paint: u64) -> i32 {
    rt::window_exists(hwnd)
}
fn InvalidateRect(hwnd: u64, _rect: u64, _erase: u32) -> i32 {
    rt::window_exists(hwnd)
}
fn ValidateRect(hwnd: u64, _rect: u64) -> i32 {
    rt::window_exists(hwnd)
}
fn FillRect(_hdc: u64, _rect: u64, _brush: u64) -> i32 {
    fail(50) as i32
}
fn CoUninitialize() {}
fn DisableProcessWindowsGhosting() {}
fn ReleaseStgMedium(_medium: u64) {}
fn RtlUnwind(_frame: u64, _ip: u64, _record: u64, _value: u64) {}
}

// These entry points have fixed results on this host. Keep each export's
// Win64 argument count explicit, including parameters passed on the stack.
macro_rules! fixed_result {
    ($result:expr; $( $name:ident($($arg:ident),*) ),+ $(,)?) => {
        win64_fn! { $(fn $name($($arg:u64),*) -> u64 { $result })+ }
    };
}
fixed_result!(1;
    CancelIo(_a),
    CancelIoEx(_a, _b),
    SetConsoleCtrlHandler(_a, _b),
    SetThreadIdealProcessor(_a, _b),
    SetThreadInformation(_a, _b, _c, _d),
    SetThreadSelectedCpuSets(_a, _b, _c),
    SetThreadStackGuarantee(_a),
    TerminateThread(_a, _b),
    VerifyVersionInfoW(_a, _b, _c),
    IsValidLocale(_a, _b),
    SetupDiDestroyDeviceInfoList(_a),
);
fixed_result!(0;
    GlobalUnlock(_a),
    CoInitializeEx(_a, _b),
    CoInitializeSecurity(_a, _b, _c, _d, _e, _f, _g, _h, _i),
    CoSetProxyBlanket(_a, _b, _c, _d, _e, _f, _g, _h),
    RegisterDragDrop(_a, _b),
    WSACleanup(),
    __WSAFDIsSet(_a, _b),
    HidD_FreePreparsedData(_a),
    HidD_GetAttributes(_a, _b),
    HidD_GetFeature(_a, _b, _c),
    HidD_GetManufacturerString(_a, _b, _c),
    HidD_GetPreparsedData(_a, _b),
    HidD_GetProductString(_a, _b, _c),
    HidD_GetSerialNumberString(_a, _b, _c),
    HidD_SetFeature(_a, _b, _c),
    IsClipboardFormatAvailable(_a),
    GetClipboardData(_a),
    SetClipboardData(_a, _b),
);
fixed_result!(fail(50) as u64;
    CopyFileW(_a, _b, _c),
    CreatePipe(_a, _b, _c, _d),
    CreateProcessW(_a, _b, _c, _d, _e, _f, _g, _h, _i, _j),
    K32GetProcessMemoryInfo(_a, _b, _c),
    MoveFileExW(_a, _b, _c),
    PeekNamedPipe(_a, _b, _c, _d, _e, _f),
    ReadProcessMemory(_a, _b, _c, _d, _e),
    SetFileAttributesW(_a, _b),
    SetFileTime(_a, _b, _c, _d),
    SetHandleInformation(_a, _b, _c),
    OpenClipboard(_a),
    EmptyClipboard(),
    CloseClipboard(),
    RegisterClipboardFormatW(_a),
    RegisterDeviceNotificationW(_a, _b, _c),
    UnregisterDeviceNotification(_a),
);
fixed_result!({fail(50); u64::MAX};
    CreateToolhelp32Snapshot(_a, _b),
);
fixed_result!(fail(259) as u64;
    SetupDiEnumDeviceInfo(_a, _b, _c),
    SetupDiGetDeviceRegistryPropertyW(_a, _b, _c, _d, _e, _f, _g),
);
fixed_result!(fail(18) as u64;
    Thread32First(_a, _b),
    Thread32Next(_a, _b),
);
fixed_result!(31;
    ShellExecuteA(_a, _b, _c, _d, _e, _f),
);
fixed_result!(1167;
    XInputGetState(_a, _b),
);
fixed_result!(0xc0110001;
    HidP_GetCaps(_a, _b),
    HidP_GetValueCaps(_a, _b, _c, _d),
);
fixed_result!(0xc0000002;
    CallNtPowerInformation(_a, _b, _c, _d, _e),
);
fixed_result!({WSASetLastError(10050);u64::MAX};
    accept(_a, _b, _c),
    bind(_a, _b, _c),
    closesocket(_a),
    connect(_a, _b, _c),
    getpeername(_a, _b, _c),
    getsockname(_a, _b, _c),
    getsockopt(_a, _b, _c, _d, _e),
    ioctlsocket(_a, _b, _c),
    listen(_a, _b),
    recv(_a, _b, _c, _d),
    recvfrom(_a, _b, _c, _d, _e, _f),
    select(_a, _b, _c, _d, _e),
    send(_a, _b, _c, _d),
    sendto(_a, _b, _c, _d, _e, _f),
    setsockopt(_a, _b, _c, _d, _e),
    shutdown(_a, _b),
    socket(_a, _b, _c),
    WSARecvFrom(_a, _b, _c, _d, _e, _f, _g, _h, _i),
    WSASendTo(_a, _b, _c, _d, _e, _f, _g, _h, _i),
    WSASocketW(_a, _b, _c, _d, _e, _f),
);
fixed_result!({WSASetLastError(10050);0};
    gethostbyaddr(_a, _b, _c),
    gethostbyname(_a),
);

pub(crate) fn resolve_cp2077_symbol(api: Cp2077Api) -> u64 {
    let handler = match api {
        Cp2077Api::CancelIo => CancelIo as *const (),
        Cp2077Api::CancelIoEx => CancelIoEx as *const (),
        Cp2077Api::CopyFileW => CopyFileW as *const (),
        Cp2077Api::CreateEventExA => CreateEventExA as *const (),
        Cp2077Api::CreatePipe => CreatePipe as *const (),
        Cp2077Api::CreateProcessW => CreateProcessW as *const (),
        Cp2077Api::CreateToolhelp32Snapshot => CreateToolhelp32Snapshot as *const (),
        Cp2077Api::EnumSystemLocalesW => EnumSystemLocalesW as *const (),
        Cp2077Api::FileTimeToLocalFileTime => FileTimeToLocalFileTime as *const (),
        Cp2077Api::FileTimeToSystemTime => FileTimeToSystemTime as *const (),
        Cp2077Api::FindFirstFileExW => FindFirstFileExW as *const (),
        Cp2077Api::FindNextFileW => FindNextFileW as *const (),
        Cp2077Api::FlsAlloc => FlsAlloc as *const (),
        Cp2077Api::FlsSetValue => FlsSetValue as *const (),
        Cp2077Api::FreeEnvironmentStringsW => FreeEnvironmentStringsW as *const (),
        Cp2077Api::GetConsoleOutputCP => GetConsoleOutputCP as *const (),
        Cp2077Api::GetConsoleWindow => GetConsoleWindow as *const (),
        Cp2077Api::GetDateFormatW => GetDateFormatW as *const (),
        Cp2077Api::GetEnvironmentStringsW => GetEnvironmentStringsW as *const (),
        Cp2077Api::GetErrorMode => GetErrorMode as *const (),
        Cp2077Api::GetExitCodeProcess => GetExitCodeProcess as *const (),
        Cp2077Api::GetFileAttributesExW => GetFileAttributesExW as *const (),
        Cp2077Api::GetFinalPathNameByHandleA => GetFinalPathNameByHandleA as *const (),
        Cp2077Api::GetLocalTime => GetSystemTime as *const (),
        Cp2077Api::GetLocaleInfoW => GetLocaleInfoW as *const (),
        Cp2077Api::GetLogicalProcessorInformationEx => {
            GetLogicalProcessorInformationEx as *const ()
        }
        Cp2077Api::GetOEMCP => GetOEMCP as *const (),
        Cp2077Api::GetOverlappedResult => GetOverlappedResult as *const (),
        Cp2077Api::GetOverlappedResultEx => GetOverlappedResultEx as *const (),
        Cp2077Api::GetPhysicallyInstalledSystemMemory => {
            GetPhysicallyInstalledSystemMemory as *const ()
        }
        Cp2077Api::GetProcessId => GetProcessId as *const (),
        Cp2077Api::GetSystemCpuSetInformation => GetSystemCpuSetInformation as *const (),
        Cp2077Api::GetSystemTime => GetSystemTime as *const (),
        Cp2077Api::GetTempPathA => GetTempPathA as *const (),
        Cp2077Api::GetThreadUILanguage => GetThreadUILanguage as *const (),
        Cp2077Api::GetTimeFormatW => GetTimeFormatW as *const (),
        Cp2077Api::GetTimeZoneInformation => GetTimeZoneInformation as *const (),
        Cp2077Api::GetUserDefaultLCID => GetUserDefaultLCID as *const (),
        Cp2077Api::GetUserDefaultLocaleName => GetUserDefaultLocaleName as *const (),
        Cp2077Api::GlobalAlloc => LocalAlloc as *const (),
        Cp2077Api::GlobalFree => GlobalFree as *const (),
        Cp2077Api::GlobalLock => GlobalLock as *const (),
        Cp2077Api::GlobalMemoryStatus => GlobalMemoryStatus as *const (),
        Cp2077Api::GlobalUnlock => GlobalUnlock as *const (),
        Cp2077Api::HeapQueryInformation => HeapQueryInformation as *const (),
        Cp2077Api::InitializeSListHead => InitializeSListHead as *const (),
        Cp2077Api::InterlockedPushEntrySList => InterlockedPushEntrySList as *const (),
        Cp2077Api::IsValidLocale => IsValidLocale as *const (),
        Cp2077Api::K32EnumProcessModules => K32EnumProcessModules as *const (),
        Cp2077Api::K32EnumProcesses => K32EnumProcesses as *const (),
        Cp2077Api::K32GetModuleBaseNameA => K32GetModuleBaseNameA as *const (),
        Cp2077Api::K32GetProcessMemoryInfo => K32GetProcessMemoryInfo as *const (),
        Cp2077Api::LocalAlloc => LocalAlloc as *const (),
        Cp2077Api::MoveFileExW => MoveFileExW as *const (),
        Cp2077Api::OpenFileMappingW => OpenFileMappingW as *const (),
        Cp2077Api::OpenThread => OpenThread as *const (),
        Cp2077Api::PeekNamedPipe => PeekNamedPipe as *const (),
        Cp2077Api::RaiseFailFastException => RaiseFailFastException as *const (),
        Cp2077Api::ReadConsoleW => ReadConsoleW as *const (),
        Cp2077Api::ReadProcessMemory => ReadProcessMemory as *const (),
        Cp2077Api::RemoveDirectoryW => RemoveDirectoryW as *const (),
        Cp2077Api::RtlPcToFileHeader => RtlPcToFileHeader as *const (),
        Cp2077Api::SetConsoleCtrlHandler => SetConsoleCtrlHandler as *const (),
        Cp2077Api::SetEnvironmentVariableW => SetEnvironmentVariableW as *const (),
        Cp2077Api::SetErrorMode => SetErrorMode as *const (),
        Cp2077Api::SetFileAttributesW => SetFileAttributesW as *const (),
        Cp2077Api::SetFileTime => SetFileTime as *const (),
        Cp2077Api::SetHandleInformation => SetHandleInformation as *const (),
        Cp2077Api::SetStdHandle => SetStdHandle as *const (),
        Cp2077Api::SetThreadAffinityMask => SetThreadAffinityMask as *const (),
        Cp2077Api::SetThreadIdealProcessor => SetThreadIdealProcessor as *const (),
        Cp2077Api::SetThreadInformation => SetThreadInformation as *const (),
        Cp2077Api::SetThreadSelectedCpuSets => SetThreadSelectedCpuSets as *const (),
        Cp2077Api::SetThreadStackGuarantee => SetThreadStackGuarantee as *const (),
        Cp2077Api::SleepEx => SleepEx as *const (),
        Cp2077Api::SystemTimeToFileTime => SystemTimeToFileTime as *const (),
        Cp2077Api::TerminateProcess => TerminateProcess as *const (),
        Cp2077Api::TerminateThread => TerminateThread as *const (),
        Cp2077Api::Thread32First => Thread32First as *const (),
        Cp2077Api::Thread32Next => Thread32Next as *const (),
        Cp2077Api::VerSetConditionMask => VerSetConditionMask as *const (),
        Cp2077Api::VerifyVersionInfoW => VerifyVersionInfoW as *const (),
        Cp2077Api::WriteConsoleW => WriteConsoleW as *const (),
        Cp2077Api::lstrcmpA => lstrcmpA as *const (),
        Cp2077Api::BeginPaint => BeginPaint as *const (),
        Cp2077Api::CallWindowProcW => CallWindowProcW as *const (),
        Cp2077Api::CloseClipboard => CloseClipboard as *const (),
        Cp2077Api::DisableProcessWindowsGhosting => DisableProcessWindowsGhosting as *const (),
        Cp2077Api::EmptyClipboard => EmptyClipboard as *const (),
        Cp2077Api::EndPaint => EndPaint as *const (),
        Cp2077Api::EnumDisplayDevicesW => EnumDisplayDevicesW as *const (),
        Cp2077Api::EnumWindows => EnumWindows as *const (),
        Cp2077Api::FillRect => FillRect as *const (),
        Cp2077Api::GetClipboardData => GetClipboardData as *const (),
        Cp2077Api::GetDesktopWindow => GetDesktopWindow as *const (),
        Cp2077Api::GetKeyNameTextA => GetKeyNameTextA as *const (),
        Cp2077Api::GetMessagePos => GetMessagePos as *const (),
        Cp2077Api::GetParent => GetParent as *const (),
        Cp2077Api::GetWindowTextA => GetWindowTextA as *const (),
        Cp2077Api::GetWindowThreadProcessId => GetWindowThreadProcessId as *const (),
        Cp2077Api::InvalidateRect => InvalidateRect as *const (),
        Cp2077Api::IsClipboardFormatAvailable => IsClipboardFormatAvailable as *const (),
        Cp2077Api::LoadStringW => LoadStringW as *const (),
        Cp2077Api::MapVirtualKeyW => MapVirtualKeyW as *const (),
        Cp2077Api::OpenClipboard => OpenClipboard as *const (),
        Cp2077Api::RegisterClipboardFormatW => RegisterClipboardFormatW as *const (),
        Cp2077Api::RegisterDeviceNotificationW => RegisterDeviceNotificationW as *const (),
        Cp2077Api::SendMessageW => SendMessageW as *const (),
        Cp2077Api::SetClipboardData => SetClipboardData as *const (),
        Cp2077Api::SetForegroundWindow => SetForegroundWindow as *const (),
        Cp2077Api::SystemParametersInfoW => SystemParametersInfoW as *const (),
        Cp2077Api::TrackMouseEvent => TrackMouseEvent as *const (),
        Cp2077Api::UnregisterDeviceNotification => UnregisterDeviceNotification as *const (),
        Cp2077Api::ValidateRect => ValidateRect as *const (),
        Cp2077Api::SHGetKnownFolderPath => SHGetKnownFolderPath as *const (),
        Cp2077Api::SHGetSpecialFolderPathW => SHGetSpecialFolderPathW as *const (),
        Cp2077Api::ShellExecuteA => ShellExecuteA as *const (),
        Cp2077Api::PathFileExistsW => PathFileExistsW as *const (),
        Cp2077Api::EnumerateLoadedModules64 => EnumerateLoadedModules64 as *const (),
        Cp2077Api::XInputGetState => XInputGetState as *const (),
        Cp2077Api::GetUserNameA => GetUserNameA as *const (),
        Cp2077Api::GetUserNameW => GetUserNameW as *const (),
        Cp2077Api::CoCreateGuid => CoCreateGuid as *const (),
        Cp2077Api::CoCreateInstance => CoCreateInstance as *const (),
        Cp2077Api::CoInitializeEx => CoInitializeEx as *const (),
        Cp2077Api::CoInitializeSecurity => CoInitializeSecurity as *const (),
        Cp2077Api::CoSetProxyBlanket => CoSetProxyBlanket as *const (),
        Cp2077Api::CoTaskMemAlloc => CoTaskMemAlloc as *const (),
        Cp2077Api::CoTaskMemFree => CoTaskMemFree as *const (),
        Cp2077Api::CoUninitialize => CoUninitialize as *const (),
        Cp2077Api::PropVariantClear => VariantClear as *const (),
        Cp2077Api::RegisterDragDrop => RegisterDragDrop as *const (),
        Cp2077Api::ReleaseStgMedium => ReleaseStgMedium as *const (),
        Cp2077Api::StringFromGUID2 => StringFromGUID2 as *const (),
        Cp2077Api::SetupDiDestroyDeviceInfoList => SetupDiDestroyDeviceInfoList as *const (),
        Cp2077Api::SetupDiEnumDeviceInfo => SetupDiEnumDeviceInfo as *const (),
        Cp2077Api::SetupDiGetDeviceRegistryPropertyW => {
            SetupDiGetDeviceRegistryPropertyW as *const ()
        }
        Cp2077Api::RtlUnwind => RtlUnwind as *const (),
        Cp2077Api::CallNtPowerInformation => CallNtPowerInformation as *const (),
        Cp2077Api::accept => accept as *const (),
        Cp2077Api::bind => bind as *const (),
        Cp2077Api::closesocket => closesocket as *const (),
        Cp2077Api::connect => connect as *const (),
        Cp2077Api::getpeername => getpeername as *const (),
        Cp2077Api::getsockname => getsockname as *const (),
        Cp2077Api::getsockopt => getsockopt as *const (),
        Cp2077Api::htonl => htonl as *const (),
        Cp2077Api::htons => htons as *const (),
        Cp2077Api::ioctlsocket => ioctlsocket as *const (),
        Cp2077Api::inet_addr => inet_addr as *const (),
        Cp2077Api::inet_ntoa => inet_ntoa as *const (),
        Cp2077Api::listen => listen as *const (),
        Cp2077Api::ntohl => htonl as *const (),
        Cp2077Api::ntohs => htons as *const (),
        Cp2077Api::recv => recv as *const (),
        Cp2077Api::recvfrom => recvfrom as *const (),
        Cp2077Api::select => select as *const (),
        Cp2077Api::send => send as *const (),
        Cp2077Api::sendto => sendto as *const (),
        Cp2077Api::setsockopt => setsockopt as *const (),
        Cp2077Api::shutdown => shutdown as *const (),
        Cp2077Api::socket => socket as *const (),
        Cp2077Api::gethostbyaddr => gethostbyaddr as *const (),
        Cp2077Api::gethostbyname => gethostbyname as *const (),
        Cp2077Api::WSAGetLastError => WSAGetLastError as *const (),
        Cp2077Api::WSAStartup => WSAStartup as *const (),
        Cp2077Api::WSACleanup => WSACleanup as *const (),
        Cp2077Api::__WSAFDIsSet => __WSAFDIsSet as *const (),
        Cp2077Api::WSARecvFrom => WSARecvFrom as *const (),
        Cp2077Api::WSASendTo => WSASendTo as *const (),
        Cp2077Api::WSASocketW => WSASocketW as *const (),
        Cp2077Api::inet_ntop => inet_ntop as *const (),
        Cp2077Api::inet_pton => inet_pton as *const (),
        Cp2077Api::timeGetDevCaps => timeGetDevCaps as *const (),
        Cp2077Api::HidD_FreePreparsedData => HidD_FreePreparsedData as *const (),
        Cp2077Api::HidD_GetAttributes => HidD_GetAttributes as *const (),
        Cp2077Api::HidD_GetFeature => HidD_GetFeature as *const (),
        Cp2077Api::HidD_GetHidGuid => HidD_GetHidGuid as *const (),
        Cp2077Api::HidD_GetManufacturerString => HidD_GetManufacturerString as *const (),
        Cp2077Api::HidD_GetPreparsedData => HidD_GetPreparsedData as *const (),
        Cp2077Api::HidD_GetProductString => HidD_GetProductString as *const (),
        Cp2077Api::HidD_GetSerialNumberString => HidD_GetSerialNumberString as *const (),
        Cp2077Api::HidD_SetFeature => HidD_SetFeature as *const (),
        Cp2077Api::HidP_GetCaps => HidP_GetCaps as *const (),
        Cp2077Api::HidP_GetValueCaps => HidP_GetValueCaps as *const (),
        Cp2077Api::SysAllocString => SysAllocString as *const (),
        Cp2077Api::SysFreeString => SysFreeString as *const (),
        Cp2077Api::VariantInit => VariantInit as *const (),
        Cp2077Api::VariantClear => VariantClear as *const (),
    };
    handler as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_epochs_and_invalid_dates() {
        assert_eq!(calendar(0), Some([1601, 1, 1, 1, 0, 0, 0, 0]));
        let unix_epoch = [1970, 1, 4, 1, 0, 0, 0, 0];
        assert_eq!(filetime(unix_epoch), Some(116444736000000000));
        assert_eq!(calendar(116444736000000000), Some(unix_epoch));
        let leap_day = [2000, 2, 2, 29, 23, 59, 59, 999];
        assert_eq!(filetime(leap_day).and_then(calendar), Some(leap_day));
        assert_eq!(filetime([1900, 2, 0, 29, 0, 0, 0, 0]), None);
    }

    #[test]
    fn find_patterns_match_complete_filenames() {
        assert!(matches_filename("*.DLL", "Plugin.dll"));
        assert!(matches_filename("*.*", "LICENSE"));
        assert!(matches_filename("x?z*", "xyz"));
        assert!(!matches_filename("x?z", "xzz.dll"));
    }
}
