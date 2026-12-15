//! Additional builtin Win64 entry points used by Cyberpunk 2077.
#![allow(non_snake_case, dead_code)]
use crate::{
    arch::win64::{call_win64_entry, win64_fn, with_kernel_gs},
    win64_crypto::*,
    win64_locale_ansi::*,
    win64_runtime::cp2077 as rt,
    win64_sync_once::*,
    win64_sysinfo_fs::*,
};
pub(crate) use crate::win64_registry::reg_notify_change_key_value as RegNotifyChangeKeyValue;
pub(crate) use crate::win64_sysinfo_fs::{FormatMessageA, FormatMessageW};
pub(crate) use crate::win64_user_gdi_ext::{GetWindow, MonitorFromPoint, MonitorFromWindow};
use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use aluminos_win64::extended_abi::ExtendedWin32Api;
use core::net::Ipv4Addr;
use core::sync::atomic::Ordering;

// Win64 supplies addresses in the active process's shared address space.
// ABI output structures may be packed, including FILETIME and WIN32_FIND_DATA.
pub(crate) fn put<T: Copy>(address: u64, value: T) -> bool {
    if address == 0 {
        return false;
    }
    unsafe { (address as *mut T).write_unaligned(value) };
    true
}
pub(crate) fn get<T: Copy>(address: u64) -> Option<T> {
    if address == 0 {
        return None;
    }
    Some(unsafe { (address as *const T).read_unaligned() })
}
pub(crate) fn copy<T: Copy>(address: u64, src: &[T]) -> bool {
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
pub(crate) fn read_bytes(address: u64, dst: &mut [u8]) -> bool {
    if dst.is_empty() {
        return true;
    }
    if address == 0 {
        return false;
    }
    for (i, slot) in dst.iter_mut().enumerate() {
        let Some(byte) = get::<u8>(address.wrapping_add(i as u64)) else {
            return false;
        };
        *slot = byte;
    }
    true
}
#[allow(unused_unsafe)]
pub(crate) fn kernel<R>(f: impl FnOnce(u64) -> R) -> R {
    unsafe { with_kernel_gs(f) }
}
#[allow(unused_unsafe)]
pub(crate) fn callback<const N: usize>(proc: u64, args: [u64; N], teb: u64) -> u64 {
    const { assert!(N <= 8); }
    let teb = if teb != 0 { teb } else { rt::callback_teb() };
    if proc == 0 || teb == 0 {
        return 0;
    }
    let mut call = [0; 8];
    call[..N].copy_from_slice(&args);
    unsafe { call_win64_entry(proc, call, teb) }
}
pub(crate) fn wide(p: u64) -> Option<String> {
    unsafe { crate::win64_runtime::read_wide_string_pub(p as *const u16, 32768) }
}
pub(crate) fn ansi(p: u64) -> Option<String> {
    unsafe { crate::win64_runtime::read_ansi_string_pub(p as *const u8, 4096) }
}
pub(crate) fn write_text(text: &str, dst: u64, cap: u32) -> u32 {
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
pub(crate) fn write_ansi(text: &str, dst: u64, cap: u32) -> u32 {
    let bytes = text.as_bytes();
    let count = bytes.len() as u32 + 1;
    if cap == 0 {
        return count;
    }
    if cap < count || dst == 0 {
        return 0;
    }
    copy(dst, bytes);
    put(dst + bytes.len() as u64, 0u8);
    count
}
pub(crate) fn alloc_copy<T: Copy>(src: &[T]) -> u64 {
    let ptr = rt::alloc(core::mem::size_of_val(src), false);
    copy(ptr, src);
    ptr
}
pub(crate) fn fail(code: u32) -> u32 {
    rt::error(code);
    0
}
pub(crate) fn cpu_count() -> usize {
    kernel(|_| crate::win64_runtime::win64_cpu_count()).max(1)
}
pub(crate) fn cpu_mask(count: usize) -> u64 {
    u64::MAX >> (64 - count.clamp(1, 64))
}
pub(crate) fn ram_bytes() -> u64 {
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
use crate::derpl_bridge::{
    WFLS_SLOTS, WflsCallbacks, wfls_alloc, wfls_clear_thread, wfls_fallback_get, wfls_fallback_set,
    wfls_free, wfls_reset, wfls_retire_process, wfls_slot_gen, wfls_snapshot_callbacks,
    wfls_take_fallback,
};
use aluminos_win64::teb::TEB_FLS_SLOTS;

const SLIST_SHARDS: usize = 64;
static SLIST_LOCKS: [spin::Mutex<()>; SLIST_SHARDS] =
    [const { spin::Mutex::new(()) }; SLIST_SHARDS];

#[inline]
fn fls_pid_or_default(pid: u32) -> u32 {
    if pid != 0 { pid } else { u32::MAX }
}

#[inline]
fn fls_pid_from_teb(teb: u64) -> u32 {
    let pid = if teb != 0 {
        get::<u32>(teb + 0x40).unwrap_or_default()
    } else {
        rt::pid()
    };
    fls_pid_or_default(pid)
}

fn slist_lock(head: u64) -> spin::MutexGuard<'static, ()> {
    SLIST_LOCKS[((head >> 4) as usize) & (SLIST_SHARDS - 1)].lock()
}

pub(crate) fn reset_fls() {
    wfls_reset();
}

pub(crate) fn retire_fls(pid: u32) {
    wfls_retire_process(fls_pid_or_default(pid));
}

pub(crate) fn take_fls_callbacks_for_thread(tid: u32, teb_va: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    if tid == 0 {
        return out;
    }
    let pid = fls_pid_from_teb(teb_va);
    let mut snap = WflsCallbacks {
        count: 0,
        slots: [0; WFLS_SLOTS],
        gens: [0; WFLS_SLOTS],
        callbacks: [0; WFLS_SLOTS],
    };
    wfls_snapshot_callbacks(pid, &mut snap);
    let count = (snap.count as usize).min(WFLS_SLOTS);
    for i in 0..count {
        let slot = snap.slots[i];
        let expected = snap.gens[i];
        let cb = snap.callbacks[i];
        if teb_va != 0 && (slot as usize) < TEB_FLS_SLOTS {
            let gen_addr =
                teb_va + aluminos_win64::teb::TEB_FLS_SLOT_GENS_OFFSET + u64::from(slot) * 4;
            if get::<u32>(gen_addr) == Some(expected) {
                let val_addr =
                    teb_va + aluminos_win64::teb::TEB_FLS_SLOTS_OFFSET + u64::from(slot) * 8;
                let val = get::<u64>(val_addr).unwrap_or(0);
                put(gen_addr, 0u32);
                put(val_addr, 0u64);
                if val != 0 && cb != 0 {
                    out.push((cb, val));
                }
            }
        }
        let mut fb_val = 0u64;
        if wfls_take_fallback(pid, tid, slot, &mut fb_val) && fb_val != 0 && cb != 0 {
            out.push((cb, fb_val));
        }
    }
    wfls_clear_thread(tid);
    out
}

pub(crate) fn clear_fls_for_thread(tid: u32, teb_va: u64) {
    if teb_va != 0 {
        for slot in 0..TEB_FLS_SLOTS {
            let gen_addr =
                teb_va + aluminos_win64::teb::TEB_FLS_SLOT_GENS_OFFSET + (slot as u64) * 4;
            if get::<u32>(gen_addr).unwrap_or(0) != 0 {
                put(gen_addr, 0u32);
                put(
                    teb_va + aluminos_win64::teb::TEB_FLS_SLOTS_OFFSET + (slot as u64) * 8,
                    0u64,
                );
            }
        }
    }
    if tid != 0 {
        wfls_clear_thread(tid);
    }
}

fn unlink_slist(head: u64, flush: bool) -> u64 {
    if head == 0 || head & 15 != 0 {
        return 0;
    }
    let _lock = slist_lock(head);
    let Some([counts, link]) = get::<[u64; 2]>(head) else {
        return 0;
    };
    let first = link & !15;
    if first == 0 {
        return 0;
    }
    let (next, depth) = if flush {
        (0, 0)
    } else {
        (
            get::<u64>(first).unwrap_or(0),
            (counts as u16).wrapping_sub(1),
        )
    };
    let sequence = counts.wrapping_add(1 << 16) & !0xffff;
    put(head, [sequence | u64::from(depth), next | 1]);
    first
}

// One task allocator identity per process. The process owns the final
// reference and the interface and vtable share one heap allocation.
static TASK_ALLOCATORS: spin::Mutex<BTreeMap<u32, (u64, u32)>> = spin::Mutex::new(BTreeMap::new());

pub(crate) fn retire_allocator(pid: u32) {
    TASK_ALLOCATORS.lock().remove(&pid);
}

fn cancel_io(handle: u64, over: u64, current_thread: bool) -> Result<(), u32> {
    if crate::win64_sysinfo_fs::cancel_directory_io(handle, over, current_thread) {
        return Ok(());
    }
    if crate::win64_multiprocess::is_named_pipe_handle_range(handle) {
        crate::win64_multiprocess::cancel_io(handle, over, current_thread)
    } else {
        crate::win64_winsock::overlapped::cancel(handle, over, current_thread)
    }
}

win64_fn! {
fn LocalAlloc(flags: u32, size: usize) -> u64 {
    rt::alloc(size, flags & 0x40 != 0)
}
fn LocalReAlloc(mem: u64, size: usize, flags: u32) -> u64 {
    if mem == 0 {
        return 0;
    }
    let heap_flags = if (flags & 0x40) != 0 { 0x8 } else { 0 };
    rt::realloc(mem, size, heap_flags)
}
fn CreateThreadpool(_reserved: u64) -> u64 {
    0x4200_FFFF
}
fn CreateMutexExW(_sec: u64, _name: u64, _flags: u32, _access: u32) -> u64 {
    // Direct runtime adapter in win64_runtime::resolve_native_symbol handles production calls.
    0
}
fn EventActivityIdControl(code: u32, activity_id: u64) -> u32 {
    if activity_id == 0 {
        return 87;
    }
    match code {
        1 | 3 | 4 | 5 => {
            // GET_ID / CREATE_ID / GET_SET_ID / CREATE_SET_ID
            let t = rt::now_ns();
            let mut guid = [0u8; 16];
            guid[..8].copy_from_slice(&t.to_le_bytes());
            guid[8..16].copy_from_slice(&rt::full_tid().to_le_bytes());
            put(activity_id, guid);
            0
        }
        2 => 0, // SET_ID
        _ => 87,
    }
}
fn GetErrorInfo(_reserved: u32, out_info: u64) -> i32 {
    if out_info != 0 {
        put(out_info, 0u64);
    }
    1 // S_FALSE
}
fn GetRestrictedErrorInfo(out_info: u64) -> i32 {
    if out_info != 0 {
        put(out_info, 0u64);
    }
    1 // S_FALSE
}
fn RoGetBufferMarshaler(out_marshaler: u64) -> i32 {
    if out_marshaler != 0 {
        put(out_marshaler, 0u64);
    }
    0x8000_4001u32 as i32 // E_NOTIMPL
}
fn PropVariantCopy(dst: u64, src: u64) -> i32 {
    if dst == 0 || src == 0 {
        return 0x8007_0057u32 as i32;
    }
    let Some(bytes) = get::<[u8; 24]>(src) else {
        return 0x8007_0057u32 as i32;
    };
    put(dst, bytes);
    0
}
fn PathCanonicalizeW(dst: u64, src: u64) -> u32 {
    if dst == 0 || src == 0 {
        return fail(87);
    }
    let Some(input) = wide(src) else {
        return fail(87);
    };
    let mut prefix = String::new();
    let rest = if input.len() >= 2 && input.as_bytes()[1] == b':' {
        prefix.push_str(&input[..2]);
        &input[2..]
    } else {
        input.as_str()
    };
    let rooted = rest.starts_with('\\') || rest.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split(['\\', '/']) {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && *parts.last().unwrap() != ".." {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let mut out = prefix;
    if rooted {
        out.push('\\');
    }
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('\\');
        }
        out.push_str(part);
    }
    if out.is_empty() {
        out.push('\\');
    }
    u32::from(write_text(&out, dst, 260) != 0)
}
fn GetAddrInfoExW(
    _name: u64, _service: u64, _ns: u32, _nsp: u64, _hints: u64,
    result: u64, _timeout: u64, _ov: u64, _cb: u64, _cancel: u64,
) -> i32 {
    if result != 0 {
        put(result, 0u64);
    }
    WSASetLastError(11001);
    11001 // WSAHOST_NOT_FOUND
}
fn FreeAddrInfoExW(ai: u64) {
    if ai != 0 {
        rt::free(ai);
    }
}
fn GetAddrInfoExCancel(_handle: u64) -> i32 {
    0
}
pub(crate) fn GlobalFree(p: u64) -> u64 {
    if rt::free(p) { 0 } else { p }
}
fn GlobalLock(p: u64) -> u64 {
    p
}
fn CoGetMalloc(context: u32, out: u64) -> u32 {
    if !put(out, 0u64) { return 0x80004003; }
    if context != 1 { return 0x80070057; }
    kernel(|_| {
        let mut allocators = TASK_ALLOCATORS.lock();
        let (obj, refs) = allocators.entry(rt::pid()).or_default();
        if *obj == 0 {
            let ptr = alloc_copy(&[
                0u64, task_query as *const () as u64, task_addref as *const () as u64,
                task_release as *const () as u64, task_alloc as *const () as u64,
                task_realloc as *const () as u64, task_free as *const () as u64,
                task_size as *const () as u64, task_did_alloc as *const () as u64,
                task_minimize as *const () as u64,
            ]);
            if ptr == 0 { return 0x8007000e; }
            put(ptr, ptr + 8);
            *obj = ptr;
            *refs = 1;
        }
        *refs = refs.saturating_add(1);
        put(out, *obj);
        0
    })
}
fn task_query(this: u64, iid: u64, out: u64) -> u32 {
    if !put(out, 0u64) || iid == 0 { return 0x80004003; }
    // IID_IUnknown and IID_IMalloc share the standard COM GUID tail.
    if !matches!(get::<[u64; 2]>(iid), Some([0 | 2, 0x4600_0000_0000_00c0])) {
        return 0x80004002;
    }
    task_addref(this);
    put(out, this);
    0
}
fn task_addref(this: u64) -> u32 {
    kernel(|_| {
        let mut table = TASK_ALLOCATORS.lock();
        let Some((_, refs)) = table.get_mut(&rt::pid()).filter(|v| v.0 == this) else { return 0 };
        *refs = refs.saturating_add(1);
        *refs
    })
}
fn task_release(this: u64) -> u32 {
    kernel(|_| {
        let mut table = TASK_ALLOCATORS.lock();
        let Some((_, refs)) = table.get_mut(&rt::pid()).filter(|v| v.0 == this) else { return 0 };
        *refs = refs.saturating_sub(1).max(1);
        *refs
    })
}
fn task_alloc(_this: u64, size: usize) -> u64 { CoTaskMemAlloc(size) }
fn task_realloc(_this: u64, p: u64, size: usize) -> u64 { CoTaskMemRealloc(p, size) }
fn task_free(_this: u64, p: u64) { CoTaskMemFree(p); }
fn task_size(_this: u64, p: u64) -> usize { rt::heap_size(p) }
// Task and non-COM allocations share a heap. IMalloc permits unknown ownership.
fn task_did_alloc(_this: u64, _p: u64) -> i32 { -1 }
fn task_minimize(_this: u64) { kernel(|teb| crate::win64_heap::flush_teb(teb)); }
fn CoTaskMemRealloc(p: u64, size: usize) -> u64 {
    if p == 0 { return CoTaskMemAlloc(size); }
    if size == 0 { CoTaskMemFree(p); return 0; }
    rt::realloc(p, size, 0)
}
fn CoTaskMemAlloc(size: usize) -> u64 {
    rt::alloc(size.max(1), false)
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
fn SysAllocStringLen(src: u64, chars: u32) -> u64 {
    chars.checked_mul(2).map_or(0, |bytes| SysAllocStringByteLen(src, bytes))
}
fn VarBstrCat(a: u64, b: u64, out: u64) -> u32 {
    if out == 0 { return 0x80070057; }
    let left = SysStringLen(a);
    let right = SysStringLen(b);
    let Some(total) = left.checked_add(right) else { return 0x8007000e };
    let result = SysAllocStringLen(0, total);
    put(out, result);
    if result == 0 { return 0x8007000e; }
    for (src, count, offset) in [(a, left, 0), (b, right, left)] {
        for i in 0..u64::from(count) {
            let ch = get::<u16>(src + 2 * i).unwrap_or(0);
            put(result + 2 * (u64::from(offset) + i), ch);
        }
    }
    0
}
fn VarBstrCmp(a: u64, b: u64, _locale: u32, flags: u32) -> u32 {
    let (na, nb) = (SysStringLen(a), SysStringLen(b));
    if na == 0 || nb == 0 {
        return if na == nb { 1 } else if na == 0 { 0 } else { 2 };
    }
    match CompareStringEx(0, flags, a, na as i32, b, nb as i32, 0, 0, 0) {
        0 => 0x80070057,
        result => result - 1,
    }
}
fn VarUI4FromStr(src: u64, _locale: u32, _flags: u32, out: u64) -> u32 {
    if src == 0 || out == 0 { return 0x80070057; }
    kernel(|_| {
        let Some(text) = wide(src) else { return 0x80020005 };
        match text.trim().parse::<u32>() {
            Ok(value) => { put(out, value); 0 }
            Err(err) if matches!(err.kind(), core::num::IntErrorKind::PosOverflow) => 0x8002000a,
            Err(_) => 0x80020005,
        }
    })
}
fn VariantTimeToSystemTime(value: f64, out: u64) -> u32 {
    // OLE DATE counts days from 1899-12-30. Its fraction is always a positive time of day.
    if !(-109206.0..2958466.0).contains(&value) || out == 0 { return 0; }
    let whole = value as i64;
    let ms = ((value - whole as f64).abs() * 86_400_000.0 + 0.5) as u64;
    let ticks = ((whole + 109205) as u64 * 86_400_000 + ms) * 10_000;
    u32::from(calendar(ticks).is_some_and(|date| put(out, date)))
}
fn LoadTypeLib(_file: u64, out: u64) -> u32 {
    if !put(out, 0u64) { return 0x80070057; }
    0x80029c4a // TYPE_E_CANTLOADLIBRARY
}
fn LoadRegTypeLib(_id: u64, _major: u16, _minor: u16, _lcid: u32, out: u64) -> u32 {
    if !put(out, 0u64) { return 0x80070057; }
    0x8002801d // TYPE_E_LIBNOTREGISTERED
}
fn GetDefaultPrinterW(_name: u64, _size: u64) -> u32 {
    fail(2) // No default printer configured.
}
fn SysFreeString(p: u64) {
    if p >= 4 {
        rt::free(p - 4);
    }
}
fn SysStringLen(p: u64) -> u32 {
    if p < 4 {
        return 0;
    }
    get::<u32>(p - 4).unwrap_or(0) / 2
}
fn SysAllocStringByteLen(s: u64, len: u32) -> u64 {
    let total = match (len as usize).checked_add(6) {
        Some(t) => t,
        None => return 0,
    };
    let base = rt::alloc(total, true);
    if !put(base, len) {
        return 0;
    }
    if s != 0 && len != 0 {
        for i in 0..u64::from(len) {
            if let Some(b) = get::<u8>(s + i) {
                put(base + 4 + i, b);
            }
        }
    }
    put(base + 4 + u64::from(len), 0u16);
    base + 4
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
    let numa = matches!(relation, 1 | 0xffff);
    let caches = matches!(relation, 2 | 0xffff);
    let packages = matches!(relation, 3 | 0xffff);
    let groups = matches!(relation, 4 | 0xffff);
    if !cores && !numa && !caches && !packages && !groups {
        return fail(87);
    }
    let n = cpu_count();
    let ng = n.div_ceil(64);
    let cache_records = 3 * n + 1;
    let required = usize::from(cores) * 48 * n
        + usize::from(numa) * 48
        + usize::from(caches) * 56 * cache_records
        + usize::from(packages) * 48
        + usize::from(groups) * (32 + 48 * ng);
    put(length, required as u32);
    if buf == 0 || (cap as usize) < required {
        return fail(122);
    }
    kernel(|_| copy(buf, &vec![0u8; required]));
    let mut p = buf;
    if cores {
        for i in 0..n {
            let eff = match crate::arch::runtime::cpu_performance_rank(i) >> 8 {
                3.. => 2u8,
                2 => 1u8,
                _ => 0u8,
            };
            put(p, 0u32);
            put(p + 4, 48u32);
            put(p + 9, eff);
            put(p + 30, 1u16);
            put(p + 32, 1u64 << (i % 64));
            put(p + 40, (i / 64) as u16);
            p += 48;
        }
    }
    if numa {
        put(p, 1u32);
        put(p + 4, 48u32);
        put(p + 8, 0u32);
        put(p + 30, 1u16);
        put(p + 32, cpu_mask(n.min(64)));
        put(p + 40, 0u16);
        p += 48;
    }
    if caches {
        let mut emit_cache = |level: u8, ways: u8, bytes: u32, kind: u32, mask: u64, group: u16| {
            put(p, 2u32);
            put(p + 4, 56u32);
            put(p + 8, level);
            put(p + 9, ways);
            put(p + 10, 64u16);
            put(p + 12, bytes);
            put(p + 16, kind);
            put(p + 38, 1u16);
            put(p + 40, mask);
            put(p + 48, group);
            p += 56;
        };
        for i in 0..n {
            let mask = 1u64 << (i % 64);
            let group = (i / 64) as u16;
            emit_cache(1, 8, 32 << 10, 2, mask, group);
            emit_cache(1, 8, 32 << 10, 1, mask, group);
            emit_cache(2, 16, 2 << 20, 0, mask, group);
        }
        let mut l3_mask = 0u64;
        for i in 0..n.min(64) {
            if crate::arch::runtime::cpu_performance_tier(i) >= 2 {
                l3_mask |= 1u64 << i;
            }
        }
        if l3_mask == 0 {
            l3_mask = cpu_mask(n.min(64));
        }
        emit_cache(3, 12, 24 << 20, 0, l3_mask, 0);
    }
    if packages {
        put(p, 3u32);
        put(p + 4, 48u32);
        put(p + 30, 1u16);
        put(p + 32, cpu_mask(n.min(64)));
        put(p + 40, 0u16);
        p += 48;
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
    if _alert != 0 {
        let result = crate::win64_sysinfo_fs::alertable_wait(ms, |slice| {
            rt::sleep(slice);
            258
        });
        return if result == 258 { 0 } else { result };
    }
    rt::sleep(ms);
    0
}
fn CreateEventExA(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
    rt::event(sec, name, flags)
}
fn FlsAlloc(proc: u64) -> u32 {
    let mut generation = 0u32;
    let slot = kernel(|teb| wfls_alloc(fls_pid_from_teb(teb), proc, &mut generation));
    if slot == u32::MAX {
        fail(8);
    }
    slot
}
fn FlsSetValue(slot: u32, value: u64) -> i32 {
    let teb = rt::teb_va();
    if teb != 0 && (slot as usize) < TEB_FLS_SLOTS {
        let expected = wfls_slot_gen(fls_pid_from_teb(teb), slot);
        if expected == 0 {
            return fail(87) as i32;
        }
        let gen_addr =
            teb + aluminos_win64::teb::TEB_FLS_SLOT_GENS_OFFSET + u64::from(slot) * 4;
        let val_addr =
            teb + aluminos_win64::teb::TEB_FLS_SLOTS_OFFSET + u64::from(slot) * 8;
        put(val_addr, value);
        put(gen_addr, expected);
        return 1;
    }
    let tid = rt::tid();
    let ok = kernel(|_| wfls_fallback_set(fls_pid_from_teb(0), tid, slot, value));
    if ok { 1 } else { fail(87) as i32 }
}
fn FlsGetValue(slot: u32) -> u64 {
    let teb = rt::teb_va();
    if teb != 0 && (slot as usize) < TEB_FLS_SLOTS {
        let expected = wfls_slot_gen(fls_pid_from_teb(teb), slot);
        if expected == 0 {
            rt::error(87);
            return 0;
        }
        let gen_addr =
            teb + aluminos_win64::teb::TEB_FLS_SLOT_GENS_OFFSET + u64::from(slot) * 4;
        rt::error(0);
        if get::<u32>(gen_addr) == Some(expected) {
            let val_addr =
                teb + aluminos_win64::teb::TEB_FLS_SLOTS_OFFSET + u64::from(slot) * 8;
            return get::<u64>(val_addr).unwrap_or(0);
        }
        return 0;
    }
    let tid = rt::tid();
    let pid = fls_pid_from_teb(0);
    if wfls_slot_gen(pid, slot) == 0 {
        rt::error(87);
        return 0;
    }
    let value = kernel(|_| wfls_fallback_get(pid, tid, slot));
    rt::error(0);
    value
}
fn FlsFree(slot: u32) -> i32 {
    let tid = rt::tid();
    let ok = kernel(|teb| {
        let pid = fls_pid_from_teb(teb);
        let mut fb_val = 0u64;
        let had_fb = wfls_take_fallback(pid, tid, slot, &mut fb_val);
        let mut old_gen = 0u32;
        let mut proc = 0u64;
        if !wfls_free(pid, slot, &mut old_gen, &mut proc) {
            return false;
        }
        let mut pending = Vec::new();
        if teb != 0 && (slot as usize) < TEB_FLS_SLOTS && old_gen != 0 {
            let gen_addr =
                teb + aluminos_win64::teb::TEB_FLS_SLOT_GENS_OFFSET + u64::from(slot) * 4;
            if get::<u32>(gen_addr) == Some(old_gen) {
                let val_addr =
                    teb + aluminos_win64::teb::TEB_FLS_SLOTS_OFFSET + u64::from(slot) * 8;
                let v = get::<u64>(val_addr).unwrap_or(0);
                put(gen_addr, 0u32);
                put(val_addr, 0u64);
                if v != 0 && proc != 0 {
                    pending.push(v);
                }
            }
        }
        if had_fb && fb_val != 0 && proc != 0 {
            pending.push(fb_val);
        }
        for value in pending {
            callback(proc, [value, 0, 0, 0], teb);
        }
        true
    });
    if ok { 1 } else { fail(87) as i32 }
}
fn InterlockedPopEntrySList(head: u64) -> u64 { unlink_slist(head, false) }
fn InterlockedFlushSList(head: u64) -> u64 { unlink_slist(head, true) }
fn InitializeSListHead(head: u64) {
    if head != 0 && head & 15 == 0 {
        let _lock = slist_lock(head);
        put(head, [0u64; 2]);
    }
}
fn InterlockedPushEntrySList(head: u64, entry: u64) -> u64 {
    if head == 0 || entry == 0 || (head | entry) & 15 != 0 {
        return 0;
    }
    let _lock = slist_lock(head);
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
fn VerifyVersionInfoW(info:u64,types:u32,conditions:u64)->u32 {
    crate::win64_sysapi::verify_version_info(info,types,conditions,true)
}
fn VerifyVersionInfoA(info:u64,types:u32,conditions:u64)->u32 {
    crate::win64_sysapi::verify_version_info(info,types,conditions,false)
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
pub(crate) fn GetEnvironmentStringsW() -> u64 {
    kernel(|_| rt::environment().map_or(0, |v| alloc_copy(&v)))
}
pub(crate) fn FreeEnvironmentStringsW(p: u64) -> u32 {
    rt::free(p) as u32
}
fn SetEnvironmentVariableW(name: u64, value: u64) -> u32 {
    kernel(|_| {
        let Some(key) = wide(name) else { return 0 };
        // Windows per-drive current directory variables start with '=' (e.g. "=C:").
        if key.is_empty() || key[1..].contains('=') {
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
pub(crate) fn GetLocaleInfoW(_locale: u32, kind: u32, buf: u64, size: u32) -> u32 {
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
        0x59 => "0",
        0xb => "437",
        0x1004 => "1252",
        9 => "0409",
        0x10 | 0x18 => "3;0",
        0x11 | 0x19 => "2",
        0x12 | 0x1010 => "1",
        0x15 => "USD",
        0x16 => ".",
        0x17 => ",",
        0x1b | 0x1c | 0x23 | 0x55 | 0x57 | 0x100d => "0",
        0x50 => "",
        0x51 => "-",
        0x58 => "3",
        0x1003 => "h:mm:ss tt",
        0x100c => "6",
        i @ 0x2a..=0x30 => ["Monday","Tuesday","Wednesday","Thursday","Friday","Saturday","Sunday"][(i-0x2a) as usize],
        i @ 0x31..=0x37 => ["Mon","Tue","Wed","Thu","Fri","Sat","Sun"][(i-0x31) as usize],
        i @ 0x38..=0x43 => ["January","February","March","April","May","June","July","August","September","October","November","December"][(i-0x38) as usize],
        i @ 0x44..=0x4f => ["Jan","Feb","Mar","Apr","May","Jun","Jul","Aug","Sep","Oct","Nov","Dec"][(i-0x44) as usize],
        0x5a => "US",
        _ => return fail(1004),
    };
    if kind & 0x2000_0000 != 0 {
        let radix = if matches!(kind & 0xffff, 1 | 9) { 16 } else { 10 };
        let Ok(value) = u32::from_str_radix(text, radix) else { return fail(1004) };
        if size == 0 { return 2; }
        if size < 2 { return fail(122); }
        return if put(buf, value) { 2 } else { fail(87) };
    }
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
pub(crate) fn FileTimeToLocalFileTime(src: u64, out: u64) -> u32 {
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
    if !(1..=12).contains(&m) || w > 6 || h >= 24 || min >= 60 || s >= 60 {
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
/// Shared prefix of WIN32_FILE_ATTRIBUTE_DATA and both WIN32_FIND_DATA layouts.
pub(crate) fn put_file_attributes(data: u64, attr: u32, len: u64, times: [u64; 3]) {
    put(data, attr);
    put(data + 4, times);
    put(data + 28, (len >> 32) as u32);
    put(data + 32, len as u32);
}

pub(crate) fn file_attributes_ex(path: &str, data: u64) -> u32 {
    let Some((attr, len)) = rt::file_metadata(path) else { return fail(2) };
    let [created, accessed, modified, _] = rt::file_times(path);
    put_file_attributes(data, attr, len, [created, accessed, modified]);
    1
}
win64_fn! {
fn PathFileExistsW(path: u64) -> u32 {
    kernel(|_| wide(path).and_then(|p| rt::file_metadata(&p)).is_some() as u32)
}
fn GetFileAttributesExW(path: u64, level: u32, data: u64) -> u32 {
    if level != 0 || data == 0 {
        return fail(87);
    }
    kernel(|_| wide(path).map_or_else(|| fail(87), |p| file_attributes_ex(&p, data)))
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
        let Some((name, attr, len, times)) = rt::find_next(handle) else {
            return false;
        };
        put(data, [0u8; 592]);
        put_file_attributes(data, attr, len, times);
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
fn SHGetKnownFolderPath(id: u64, _flags: u32, _token: u64, out: u64) -> u32 {
    if out == 0 {
        return 0x80070057;
    }
    let data1 = get::<u32>(id).unwrap_or(0);
    let folder = aluminos_win64::extended_abi::known_folder_for_guid_data1(data1);
    let p = kernel(|_| {
        rt::ensure_directory(folder);
        alloc_copy(
            &folder
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect::<Vec<_>>(),
        )
    });
    put(out, p);
    if p != 0 { 0 } else { 0x8007000e }
}
fn SHGetSpecialFolderPathW(_hwnd: u64, out: u64, id: u32, _create: u32) -> u32 {
    let folder = aluminos_win64::extended_abi::special_folder_for_csidl(id);
    kernel(|_| {
        rt::ensure_directory(folder);
    });
    (write_text(folder, out, 260) != 0) as u32
}
fn SHGetSpecialFolderPathA(hwnd: u64, out: u64, id: u32, _create: u32) -> u32 {
    u32::from(crate::win64_sysapi::SHGetFolderPathA(hwnd, id, 0, 0, out) == 0)
}
pub(crate) fn create_directory_a(path: u64, _sec: u64) -> u32 {
    let Some(s) = ansi(path) else {
        return fail(87);
    };
    kernel(|teb| rt::create_directory(teb, &s))
}
pub(crate) fn create_directory_w(path: u64, _sec: u64) -> u32 {
    let Some(s) = wide(path) else {
        return fail(87);
    };
    kernel(|teb| rt::create_directory(teb, &s))
}
fn create_directory_ex_w(_template: u64, path: u64, sec: u64) -> u32 {
    create_directory_w(path, sec)
}
pub(crate) fn delete_file_a(path: u64) -> u32 {
    let Some(s) = ansi(path) else {
        return fail(87);
    };
    kernel(|teb| rt::delete_file(teb, &s))
}
pub(crate) fn delete_file_w(path: u64) -> u32 {
    let Some(s) = wide(path) else {
        return fail(87);
    };
    kernel(|teb| rt::delete_file(teb, &s))
}
pub(crate) fn move_file_a(src: u64, dst: u64) -> u32 {
    let (Some(s), Some(d)) = (ansi(src), ansi(dst)) else {
        return fail(87);
    };
    kernel(|teb| rt::move_file(teb, &s, &d, false))
}
pub(crate) fn replace_file_a(
    replaced: u64,
    replacement: u64,
    _backup: u64,
    _flags: u32,
    _exclude: u64,
    _reserved: u64,
) -> u32 {
    let (Some(dst), Some(src)) = (ansi(replaced), ansi(replacement)) else {
        return fail(87);
    };
    kernel(|teb| rt::move_file(teb, &src, &dst, true))
}
pub(crate) fn move_file_w(src: u64, dst: u64) -> u32 {
    let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
        return fail(87);
    };
    kernel(|teb| rt::move_file(teb, &s, &d, false))
}
fn move_file_ex_w(src: u64, dst: u64, flags: u32) -> u32 {
    let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
        return fail(87);
    };
    kernel(|teb| rt::move_file(teb, &s, &d, (flags & 1) != 0))
}
pub(crate) fn change_display_settings_ex_w(
    _dev: u64,
    devmode: u64,
    _hwnd: u64,
    flags: u32,
    _lparam: u64,
) -> i32 {
    const CDS_TEST: u32 = 0x0000_0002;
    const DM_PELSWIDTH: u32 = 0x0008_0000;
    const DM_PELSHEIGHT: u32 = 0x0010_0000;
    if devmode == 0 {
        if flags & CDS_TEST == 0 {
            kernel(|_| rt::set_display_mode_override(None));
        }
        return 0; // DISP_CHANGE_SUCCESSFUL
    }
    let Some(fields) = get::<u32>(devmode + 72) else {
        return -2; // DISP_CHANGE_BADMODE
    };
    let (Some(w), Some(h)) = (get::<u32>(devmode + 172), get::<u32>(devmode + 176)) else {
        return -2;
    };
    if (fields & (DM_PELSWIDTH | DM_PELSHEIGHT)) != 0 {
        if w == 0 || h == 0 {
            return -2;
        }
        if flags & CDS_TEST == 0 {
            kernel(|_| rt::set_display_mode_override(Some((w, h))));
        }
    }
    0 // DISP_CHANGE_SUCCESSFUL
}
fn GetUserNameA(out: u64, size: u64) -> u32 {
    user_name(out, size, false)
}
fn GetUserNameW(out: u64, size: u64) -> u32 {
    user_name(out, size, true)
}
fn CancelIo(handle:u64)->u32 {
    kernel(|_|cancel_io(handle,0,true)).map_or_else(fail,|_|1)
}
fn CancelIoEx(handle:u64,over:u64)->u32 {
    kernel(|_|cancel_io(handle,over,false)).map_or_else(fail,|_|1)
}
fn GetOverlappedResult(handle: u64, over: u64, count: u64, wait: u32) -> u32 {
    GetOverlappedResultEx(handle, over, count, if wait==0 {0} else {u32::MAX}, 0)
}
fn GetOverlappedResultEx(handle: u64, over: u64, count: u64, ms: u32, alert: u32) -> u32 {
    if over==0 || count==0 {return fail(87);}
    let pipe = crate::win64_multiprocess::is_named_pipe_handle_range(handle);
    if !pipe && !kernel(|_| crate::win64_winsock::is_socket(handle)) {
        return put(count,get::<u64>(over+8).unwrap_or(0) as u32) as u32;
    }
    if alert!=0 {return fail(50);}
    let start=rt::clock();
    loop {
        match kernel(|_| if pipe {
            crate::win64_multiprocess::io_status_for(handle, over)
        } else {
            crate::win64_winsock::overlapped::status(handle, over).map_err(|e| e as u32)
        }) {
            Ok(n)=>return put(count,n) as u32,
            Err(996) if ms!=0=>{
                if ms!=u32::MAX && rt::clock().saturating_sub(start)>=u64::from(ms)*10000 {return fail(258);}
                rt::sleep(1);
            }
            Err(code)=>return fail(code),
        }
    }
}
fn RtlPcToFileHeader(pc: u64, out: u64) -> u64 {
    let base = kernel(|_| rt::module_base(pc));
    put(out, base);
    base
}
fn GetProcessId(handle: u64) -> u32 {
    if handle == u64::MAX {
        return rt::pid();
    }
    kernel(|_| crate::win64_multiprocess::process_handle_pid(handle).unwrap_or(0))
}
fn TerminateProcess(handle: u64, code: u32) -> u32 {
    if handle == u64::MAX {
        rt::exit(code)
    }
    let primary_term = kernel(|_| {
        if let Some((_pid, is_primary, ev)) =
            crate::win64_multiprocess::terminate_process_handle(handle, code)
        {
            if is_primary {
                return Some(true);
            }
            if ev != 0 {
                let _ = rt::set_event(ev);
            }
            return Some(false);
        }
        None
    });
    match primary_term {
        Some(true) => rt::exit(code),
        Some(false) => 1,
        None => fail(6),
    }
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
pub(crate) fn SendMessageW(hwnd: u64, msg: u32, w: u64, l: u64) -> i64 {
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
    let Some((tid, owner)) = kernel(|_| rt::window_process(hwnd)) else { return 0; };
    put(pid, owner);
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
    if !matches!(handle, 0x1001 | 0x1002) {
        return fail(6);
    }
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
fn CoCreateInstance(class: u64, _outer: u64, _ctx: u32, _iid: u64, out: u64) -> u32 {
    if out == 0 {
        return 0x8000_4003; // E_POINTER
    }
    if let Some(clsid) = get::<[u8; 16]>(class) {
        if clsid == crate::win64_sysapi::CLSID_WBEM_LOCATOR {
            let obj = crate::win64_sysapi::wbem_locator_object();
            if obj != 0 {
                put(out, obj);
                return 0; // S_OK
            }
        }
        if let Some(res) = crate::win64_audio::try_co_create_instance(clsid, get::<[u8; 16]>(_iid)) {
            match res {
                Ok(obj) => {
                    put(out, obj);
                    return 0;
                }
                Err(hr) => {
                    put(out, 0u64);
                    return hr;
                }
            }
        }
    }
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
pub(crate) fn WSASetLastError(err: i32) {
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
        let owner = match crate::win64_multiprocess::process_target(_process, 0x410) {
            Ok(pid) => pid, Err(e) => return fail(e),
        };
        for (mut name, base, len) in rt::modules(owner) {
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
fn GetExitCodeProcess(handle: u64, out: u64) -> u32 {
    if out == 0 {
        return fail(87);
    }
    if handle == u64::MAX {
        return put(out, 259u32) as u32;
    }
    kernel(|_| {
        if let Some(code) = crate::win64_multiprocess::get_exit_code(handle) {
            put(out, code) as u32
        } else {
            fail(6)
        }
    })
}
fn CreateToolhelp32Snapshot(flags: u32, _pid: u32) -> u64 {
    crate::win64_multiprocess::info::snapshot(flags)
}
fn K32EnumProcesses(buf: u64, size: u32, used: u64) -> u32 {
    crate::win64_multiprocess::info::enumerate(buf,size,used)
}
fn K32EnumProcessModules(process: u64, buf: u64, size: u32, needed: u64) -> u32 {
    crate::win64_sysapi::K32EnumProcessModulesEx(process,buf,size,needed,0)
}
fn K32GetModuleBaseNameA(process: u64, module: u64, dst: u64, size: u32) -> u32 {
    crate::win64_multiprocess::info::module_name(process,module,dst,size,false,true)
}
fn K32GetModuleBaseNameW(process: u64, module: u64, dst: u64, size: u32) -> u32 {
    crate::win64_multiprocess::info::module_name(process,module,dst,size,true,true)
}
fn K32GetModuleFileNameExA(process: u64, module: u64, dst: u64, size: u32) -> u32 {
    crate::win64_multiprocess::info::module_name(process,module,dst,size,false,false)
}
fn K32GetModuleInformation(_proc: u64, module: u64, info: u64, cb: u32) -> u32 {
    if info == 0 {
        return fail(87);
    }
    if cb < 24 {
        return fail(122);
    }
    kernel(|_| {
        let target = crate::win64_multiprocess::process_target(_proc, 0x410)?;
        let Some((base, size, entry)) = rt::module_info(target, module) else {
            return Err(6);
        };
        // MODULEINFO on x64 (24 bytes): lpBaseOfDll (u64), SizeOfImage (u32), pad (u32), EntryPoint (u64).
        put(info, base);
        put(info + 8, [size, 0u32]);
        put(info + 16, entry);
        Ok(1)
    })
    .unwrap_or_else(fail)
}
fn K32GetPerformanceInfo(info: u64, cb: u32) -> u32 {
    if info == 0 {
        return fail(87);
    }
    if cb < 104 {
        return fail(122);
    }
    let (total_pages, avail_pages, commit_pages) = kernel(|_| {
        let (free, reserved) = rt::memory_usage();
        let total = ram_bytes() / 4096;
        (total, free / 4096, reserved / 4096)
    });
    // PERFORMANCE_INFORMATION on x64 (104 bytes)
    put(info, [0u8; 104]);
    put(info, 104u32); // cb
    put(info + 8, commit_pages); // CommitTotal
    put(info + 16, total_pages); // CommitLimit
    put(info + 24, commit_pages); // CommitPeak
    put(info + 32, total_pages); // PhysicalTotal
    put(info + 40, avail_pages); // PhysicalAvailable
    put(info + 80, 4096u64); // PageSize
    put(info + 88, [64u32, 1u32, cpu_count().max(1) as u32]); // HandleCount, ProcessCount, ThreadCount
    1
}
fn CopyRect(dst: u64, src: u64) -> u32 {
    if dst == 0 || src == 0 {
        return 0;
    }
    match get::<[i32; 4]>(src) {
        Some(rect) => u32::from(put(dst, rect)),
        None => 0,
    }
}
fn CopyFileW(src: u64, dst: u64, fail_if_exists: u32) -> u32 {
    kernel(|teb| {
        let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
            return Err(87u32);
        };
        Ok(rt::copy_file(teb, &s, &d, fail_if_exists != 0))
    })
    .unwrap_or_else(fail)
}
fn CopyFileExW(
    src: u64,
    dst: u64,
    _progress: u64,
    _data: u64,
    cancel: u64,
    flags: u32,
) -> u32 {
    if cancel != 0 && get::<i32>(cancel).unwrap_or(0) != 0 {
        return fail(1235); // ERROR_REQUEST_ABORTED
    }
    kernel(|teb| {
        let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
            return Err(87u32);
        };
        // COPY_FILE_FAIL_IF_EXISTS = 0x00000001
        Ok(rt::copy_file(teb, &s, &d, (flags & 1) != 0))
    })
    .unwrap_or_else(fail)
}
pub(crate) fn LCMapStringW(
    _locale: u32,
    flags: u32,
    src: u64,
    length: i32,
    dst: u64,
    size: i32,
) -> u32 {
    LCMapStringEx(0, flags, src, length, dst, size, 0, 0, 0)
}
pub(crate) fn EnumDisplaySettingsA(_dev: u64, mode_num: u32, devmode: u64) -> u32 {
    if devmode == 0 {
        return 0;
    }
    kernel(|_| {
        let Some((w, h)) = aluminos_win64::window::display_mode_for_index(
            rt::physical_output_size(),
            crate::win64_runtime::primary_output_size(),
            mode_num,
        ) else {
            return 0;
        };
        // DEVMODEA layout on Win64 (156 bytes): dmSize @ 36 (u16), dmFields @ 40 (u32),
        // dmBitsPerPel @ 104 (u32), dmPelsWidth @ 108 (u32), dmPelsHeight @ 112 (u32),
        // dmDisplayFrequency @ 120 (u32).
        put(devmode, [0u8; 156]);
        put(devmode + 36, 156u16);
        put(devmode + 40, 0x005C_0000u32);
        put(devmode + 104, 32u32);
        put(devmode + 108, w);
        put(devmode + 112, h);
        put(devmode + 120, 60u32);
        1
    })
}
fn IsWow64Process(_proc: u64, wow64_out: u64) -> u32 {
    if wow64_out == 0 {
        return fail(87);
    }
    put(wow64_out, 0i32);
    1
}
fn IsWow64Process2(_proc: u64, proc_machine: u64, native_machine: u64) -> u32 {
    if proc_machine == 0 {
        return fail(87);
    }
    put(proc_machine, 0u16); // IMAGE_FILE_MACHINE_UNKNOWN (native 64-bit)
    if native_machine != 0 {
        put(native_machine, 0x8664u16); // IMAGE_FILE_MACHINE_AMD64
    }
    1
}
fn AppPolicyGetProcessTerminationMethod(_token: u64, policy: u64) -> u32 {
    if policy == 0 {
        return 87;
    }
    put(policy, 0u32); // AppPolicyProcessTerminationMethod_ExitProcess
    0
}
fn SetSearchPathMode(_flags: u32) -> u32 {
    1
}
fn GetThreadDescription(_thread: u64, desc_out: u64) -> u32 {
    if desc_out == 0 {
        return 0x8007_0057; // E_INVALIDARG
    }
    let ptr = kernel(|_| rt::alloc(2, true));
    if ptr == 0 {
        return 0x8007_000E; // E_OUTOFMEMORY
    }
    put(ptr, 0u16);
    put(desc_out, ptr);
    0 // S_OK
}
fn GetProductInfo(_major: u32, _minor: u32, _sp_major: u32, _sp_minor: u32, product_type: u64) -> u32 {
    if product_type == 0 {
        return 0;
    }
    put(product_type, 0x30u32); // PRODUCT_PROFESSIONAL
    1
}
fn RtlGetNtVersionNumbers(major: u64, minor: u64, build: u64) -> u64 {
    if major != 0 {
        put(major, 10u32);
    }
    if minor != 0 {
        put(minor, 0u32);
    }
    if build != 0 {
        put(build, 19045u32);
    }
    0
}
fn NtQuerySystemInformation(class: u32, buf: u64, len: u32, ret_len: u64) -> u32 {
    match class {
        0 => {
            // SystemBasicInformation (64 bytes on x64)
            put(ret_len, 64u32);
            if buf == 0 || len < 64 {
                return 0xC000_0004; // STATUS_INFO_LENGTH_MISMATCH
            }
            let pages = (ram_bytes() / 4096).min(u32::MAX as u64) as u32;
            let n = cpu_count().min(64);
            put(buf, [0u8; 64]);
            put(buf + 4, 156_250u32); // TimerResolution (15.625ms)
            put(buf + 8, 4096u32); // PageSize
            put(buf + 12, pages); // NumberOfPhysicalPages
            put(buf + 16, 1u32); // LowestPhysicalPageNumber
            put(buf + 20, pages); // HighestPhysicalPageNumber
            put(buf + 24, 65536u32); // AllocationGranularity
            put(buf + 32, 0x0001_0000u64); // MinimumUserModeAddress
            put(buf + 40, 0x0000_7FFF_FFFE_FFFFu64); // MaximumUserModeAddress
            put(buf + 48, cpu_mask(n)); // ActiveProcessorsAffinityMask
            put(buf + 56, n.min(127) as u8); // NumberOfProcessors
            0
        }
        1 => {
            // SystemProcessorInformation (12 bytes)
            put(ret_len, 12u32);
            if buf == 0 || len < 12 {
                return 0xC000_0004;
            }
            put(buf, [9u16, 6u16, 0x5504u16, cpu_count().min(64) as u16]);
            put(buf + 8, 0u32);
            0
        }
        3 => {
            // SystemTimeOfDayInformation (48 bytes)
            put(ret_len, 48u32);
            if buf == 0 || len < 48 {
                return 0xC000_0004;
            }
            let (now_ft, uptime_100ns) = kernel(|_| (rt::clock(), rt::now_ns() / 100));
            let boot_ft = now_ft.saturating_sub(uptime_100ns);
            put(buf, [0u8; 48]);
            put(buf, boot_ft);
            put(buf + 8, now_ft);
            0
        }
        _ => 0xC000_0003, // STATUS_INVALID_INFO_CLASS
    }
}
fn CryptMsgClose(_msg: u64) -> u32 {
    1
}
fn CryptMsgGetParam(_msg: u64, _param_type: u32, _index: u32, _data: u64, len_ptr: u64) -> u32 {
    if len_ptr != 0 {
        put(len_ptr, 0u32);
    }
    fail(0x8009_1004) // CRYPT_E_INVALID_MSG_TYPE
}
fn CertGetEnhancedKeyUsage(_cert: u64, _flags: u32, _usage: u64, size_ptr: u64) -> u32 {
    if size_ptr != 0 {
        put(size_ptr, 0u32);
    }
    fail(0x8009_2004) // CRYPT_E_NOT_FOUND
}
fn CertGetIntendedKeyUsage(_enc: u32, _info: u64, bytes_out: u64, size: u32) -> u32 {
    if bytes_out != 0 && size > 0 {
        put(bytes_out, 0u8);
    }
    0
}
fn DwmExtendFrameIntoClientArea(hwnd: u64, margins: u64) -> u32 {
    if margins == 0 {
        return 0x8007_0057;
    }
    let Some(m) = get::<[i32; 4]>(margins) else {
        return 0x8007_0057;
    };
    let extended = m.iter().any(|&v| v != 0);
    kernel(|_| crate::win64_runtime::set_dwm_frame_extended(hwnd, extended));
    0
}
fn DwmGetWindowAttribute(hwnd: u64, attr: u32, out: u64, size: u32) -> u32 {
    if out == 0 {
        return 0x8007_0057;
    }
    match attr {
        1 => {
            // DWMWA_NCRENDERING_ENABLED
            if size < 4 { return 0x8007_0057; }
            if put(out, 1u32) { 0 } else { 0x8007_0057 }
        }
        9 => {
            // DWMWA_EXTENDED_FRAME_BOUNDS
            if size < 16 { return 0x8007_0057; }
            let Some(rect) = kernel(|_| crate::win64_runtime::window_screen_rect(hwnd)) else {
                return 0x8007_0006;
            };
            if put(out, rect) { 0 } else { 0x8007_0057 }
        }
        14 => {
            // DWMWA_CLOAKED
            if size < 4 { return 0x8007_0057; }
            if put(out, 0u32) { 0 } else { 0x8007_0057 }
        }
        _ => 0x8007_0057,
    }
}
fn DwmIsCompositionEnabled(enabled: u64) -> u32 {
    if enabled == 0 {
        return 0x8007_0057;
    }
    put(enabled, 1i32);
    0
}
fn GetDpiForMonitor(_monitor: u64, _dpi_type: u32, dpi_x: u64, dpi_y: u64) -> u32 {
    let dpi = crate::desktop_window::desktop_dpi();
    if dpi_x != 0 {
        put(dpi_x, dpi);
    }
    if dpi_y != 0 {
        put(dpi_y, dpi);
    }
    0
}
fn SetProcessDpiAwareness(value: u32) -> u32 {
    if value > 2 { return 0x8007_0057; }
    if crate::win64_shell_net::set_process_dpi_context(-1 - value as i32) { 0 } else { 0x8007_0005 }
}
fn GetProcessDpiAwareness(handle: u64, value: u64) -> u32 {
    let ctx = if handle == 0 || handle == u64::MAX {
        crate::win64_shell_net::process_dpi_context()
    } else {
        let Some(ctx) = kernel(|_| crate::win64_multiprocess::process_handle_pid(handle)
            .map(crate::win64_multiprocess::dpi_context)) else { return 0x8007_0006 };
        ctx
    };
    if put(value, aluminos_win64::teb::dpi_awareness(ctx).unwrap_or(0)) { 0 } else { 0x8007_0057 }
}
fn GetScaleFactorForMonitor(_monitor: u64, scale: u64) -> u32 {
    if scale == 0 {
        return 0x8007_0057;
    }
    put(scale, crate::desktop_window::ui_scale_percent());
    0
}
fn AvSetMmThreadCharacteristicsW(_task_name: u64, task_index: u64) -> u64 {
    if task_index != 0 {
        put(task_index, 1u32);
    }
    1
}
fn AvSetMmThreadCharacteristicsA(task_name: u64, task_index: u64) -> u64 {
    AvSetMmThreadCharacteristicsW(task_name, task_index)
}
fn SystemParametersInfoW(action: u32, _param: u32, out: u64, _flags: u32) -> u32 {
    match action {
        0x30 => kernel(|teb| {
            let (width, height) = crate::win64_runtime::thread_output_size(teb);
            put(out, [0, 0, width as i32, height as i32]) as u32
        }),
        0x1000 | 0x100a | 0x1042 => put(out, 0u32) as u32,
        _ => fail(50),
    }
}
}
pub(crate) fn extra_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_extended_exports!(native_address, aluminos_win64::extended_abi::canonical_system_dll(dll), name)
}
fn resolve_resource_base(hmod: u64) -> Option<u64> {
    let base = if hmod == 0 {
        rt::image_base()
    } else {
        hmod & !3
    };
    if base < 0x10000 {
        return None;
    }
    if get::<u16>(base)? != 0x5A4D {
        return None;
    }
    Some(base)
}

enum ResKey {
    Id(u16),
    Name(String),
}

fn parse_res_key(raw: u64, unicode: bool) -> Option<ResKey> {
    if raw == 0 {
        return None;
    }
    if (raw >> 16) == 0 {
        return Some(ResKey::Id(raw as u16));
    }
    let s = if unicode { wide(raw)? } else { ansi(raw)? };
    if let Some(rest) = s.strip_prefix('#') {
        if let Ok(id) = rest.parse::<u16>() {
            return Some(ResKey::Id(id));
        }
    }
    Some(ResKey::Name(s))
}

fn pe_rsrc_root(base: u64) -> Option<(u64, u64)> {
    let lfanew = u64::from(get::<u32>(base.checked_add(0x3C)?)?);
    if lfanew == 0 || lfanew > 0x10_0000 {
        return None;
    }
    let pe = base.checked_add(lfanew)?;
    if get::<u32>(pe)? != 0x0000_4550 {
        return None;
    }
    let opt = pe.checked_add(24)?;
    let magic = get::<u16>(opt)?;
    let dd_off = match magic {
        0x020B => 112u64, // PE32+
        0x010B => 96u64,  // PE32
        _ => return None,
    };
    let num_rvas = get::<u32>(opt.checked_add(dd_off - 4)?)?;
    if num_rvas <= 2 {
        return None;
    }
    let rsrc_entry = opt.checked_add(dd_off + 2 * 8)?;
    let rsrc_rva = u64::from(get::<u32>(rsrc_entry)?);
    let rsrc_size = u64::from(get::<u32>(rsrc_entry.checked_add(4)?)?);
    if rsrc_rva == 0 || rsrc_size < 16 {
        return None;
    }
    Some((base.checked_add(rsrc_rva)?, rsrc_size))
}

fn rsrc_lookup_dir(rsrc_base: u64, rsrc_size: u64, dir_off: u64, key: &ResKey) -> Option<(bool, u64)> {
    if dir_off.checked_add(16)? > rsrc_size {
        return None;
    }
    let dir = rsrc_base.checked_add(dir_off)?;
    let named_count = usize::from(get::<u16>(dir.checked_add(12)?)?);
    let id_count = usize::from(get::<u16>(dir.checked_add(14)?)?);
    let total = named_count.checked_add(id_count)?;
    if dir_off.checked_add(16 + (total as u64) * 8)? > rsrc_size {
        return None;
    }
    match key {
        ResKey::Id(target) => {
            for i in named_count..total {
                let ent = dir.checked_add(16 + (i as u64) * 8)?;
                let name_or_id = get::<u32>(ent)?;
                if (name_or_id & 0x8000_0000) == 0 && (name_or_id as u16) == *target {
                    let data = get::<u32>(ent.checked_add(4)?)?;
                    return Some(((data & 0x8000_0000) != 0, u64::from(data & 0x7FFF_FFFF)));
                }
            }
        }
        ResKey::Name(target) => {
            for i in 0..named_count {
                let ent = dir.checked_add(16 + (i as u64) * 8)?;
                let name_or_id = get::<u32>(ent)?;
                if (name_or_id & 0x8000_0000) != 0 {
                    let str_off = u64::from(name_or_id & 0x7FFF_FFFF);
                    if str_off.checked_add(2)? > rsrc_size {
                        continue;
                    }
                    let str_ptr = rsrc_base.checked_add(str_off)?;
                    let len = usize::from(get::<u16>(str_ptr)?);
                    if str_off.checked_add(2 + (len as u64) * 2)? > rsrc_size {
                        continue;
                    }
                    let mut units = Vec::with_capacity(len);
                    for j in 0..len {
                        units.push(get::<u16>(str_ptr.checked_add(2 + (j as u64) * 2)?)?);
                    }
                    let name = String::from_utf16_lossy(&units);
                    if name.eq_ignore_ascii_case(target) {
                        let data = get::<u32>(ent.checked_add(4)?)?;
                        return Some(((data & 0x8000_0000) != 0, u64::from(data & 0x7FFF_FFFF)));
                    }
                }
            }
        }
    }
    None
}

fn find_resource_entry(base: u64, ty: &ResKey, name: &ResKey) -> Option<u64> {
    let (rsrc_base, rsrc_size) = pe_rsrc_root(base)?;
    let (is_dir, type_off) = rsrc_lookup_dir(rsrc_base, rsrc_size, 0, ty)?;
    if !is_dir {
        return None;
    }
    let (is_dir2, name_off) = rsrc_lookup_dir(rsrc_base, rsrc_size, type_off, name)?;
    if !is_dir2 {
        return None;
    }
    // Level 3: pick first available language leaf entry.
    if name_off.checked_add(16)? > rsrc_size {
        return None;
    }
    let lang_dir = rsrc_base.checked_add(name_off)?;
    let count = usize::from(get::<u16>(lang_dir.checked_add(12)?)?)
        + usize::from(get::<u16>(lang_dir.checked_add(14)?)?);
    if count == 0 || name_off.checked_add(16 + (count as u64) * 8)? > rsrc_size {
        return None;
    }
    for i in 0..count {
        let ent = lang_dir.checked_add(16 + (i as u64) * 8)?;
        let data = get::<u32>(ent.checked_add(4)?)?;
        if (data & 0x8000_0000) == 0 {
            let entry_off = u64::from(data);
            if entry_off.checked_add(16)? <= rsrc_size {
                return rsrc_base.checked_add(entry_off);
            }
        }
    }
    None
}

fn lookup_string_resource(base: u64, id: u32) -> Option<(u64, usize)> {
    let block_id = ((id >> 4) + 1) as u16;
    let index = (id & 0xF) as usize;
    let entry = find_resource_entry(base, &ResKey::Id(6), &ResKey::Id(block_id))?;
    let rva = u64::from(get::<u32>(entry)?);
    let size = usize::from(u16::try_from(get::<u32>(entry.checked_add(4)?)?.min(65535)).ok()?);
    let mut cur = base.checked_add(rva)?;
    let end = cur.checked_add(size as u64)?;
    for i in 0..=index {
        if cur.checked_add(2)? > end {
            return None;
        }
        let len = usize::from(get::<u16>(cur)?);
        cur = cur.checked_add(2)?;
        let bytes = (len as u64) * 2;
        if cur.checked_add(bytes)? > end {
            return None;
        }
        if i == index {
            return Some((cur, len));
        }
        cur = cur.checked_add(bytes)?;
    }
    None
}

win64_fn! {
pub(crate) fn FindResourceW(hmod: u64, name: u64, ty: u64) -> u64 {
    kernel(|_| {
        let Some(base) = resolve_resource_base(hmod) else {
            fail(1812);
            return 0;
        };
        let (Some(ty_key), Some(name_key)) = (parse_res_key(ty, true), parse_res_key(name, true)) else {
            fail(1813);
            return 0;
        };
        match find_resource_entry(base, &ty_key, &name_key) {
            Some(entry) => entry,
            None => {
                fail(1814); // ERROR_RESOURCE_NAME_NOT_FOUND
                0
            }
        }
    })
}
pub(crate) fn FindResourceA(hmod: u64, name: u64, ty: u64) -> u64 {
    kernel(|_| {
        let Some(base) = resolve_resource_base(hmod) else {
            fail(1812);
            return 0;
        };
        let (Some(ty_key), Some(name_key)) = (parse_res_key(ty, false), parse_res_key(name, false)) else {
            fail(1813);
            return 0;
        };
        match find_resource_entry(base, &ty_key, &name_key) {
            Some(entry) => entry,
            None => {
                fail(1814);
                0
            }
        }
    })
}
pub(crate) fn SizeofResource(_hmod: u64, hres: u64) -> u32 {
    if hres < 0x10000 {
        return 0;
    }
    get::<u32>(hres.wrapping_add(4)).unwrap_or(0)
}
pub(crate) fn LoadResource(hmod: u64, hres: u64) -> u64 {
    if hres < 0x10000 {
        return 0;
    }
    kernel(|_| {
        let Some(base) = resolve_resource_base(hmod) else {
            return 0;
        };
        let Some(rva) = get::<u32>(hres) else {
            return 0;
        };
        base.wrapping_add(u64::from(rva))
    })
}
pub(crate) fn LockResource(hglobal: u64) -> u64 {
    hglobal
}
fn GetDesktopWindow() -> u64 {
    aluminos_win64::window::DESKTOP_WINDOW
}
fn GetParent(hwnd: u64) -> u64 {
    kernel(|_| rt::window_owner(hwnd).map_or(0, |(_, parent)| parent))
}
fn LoadStringW(module: u64, id: u32, out: u64, size: i32) -> i32 {
    kernel(|_| {
        if out == 0 {
            fail(87);
            return 0;
        }
        let Some(base) = resolve_resource_base(module) else {
            if size > 0 { put(out, 0u16); }
            fail(1814);
            return 0;
        };
        let Some((ptr, len)) = lookup_string_resource(base, id) else {
            if size > 0 { put(out, 0u16); }
            fail(1814);
            return 0;
        };
        if size == 0 {
            put(out, ptr);
            return len as i32;
        }
        if size < 0 {
            fail(87);
            return 0;
        }
        let copy_len = len.min((size as usize).saturating_sub(1));
        for i in 0..copy_len {
            let u = get::<u16>(ptr + (i as u64) * 2).unwrap_or(0);
            put(out + (i as u64) * 2, u);
        }
        put(out + (copy_len as u64) * 2, 0u16);
        copy_len as i32
    })
}
fn LoadStringA(module: u64, id: u32, out: u64, size: i32) -> i32 {
    kernel(|_| {
        if out == 0 || size <= 0 {
            fail(87);
            return 0;
        }
        let Some(base) = resolve_resource_base(module) else {
            put(out, 0u8);
            fail(1814);
            return 0;
        };
        let Some((ptr, len)) = lookup_string_resource(base, id) else {
            put(out, 0u8);
            fail(1814);
            return 0;
        };
        let mut units = Vec::with_capacity(len);
        for i in 0..len {
            units.push(get::<u16>(ptr + (i as u64) * 2).unwrap_or(0));
        }
        let text = String::from_utf16_lossy(&units);
        let bytes = text.as_bytes();
        let copy_len = bytes.len().min((size as usize).saturating_sub(1));
        for (i, &b) in bytes[..copy_len].iter().enumerate() {
            put(out + i as u64, b);
        }
        put(out + copy_len as u64, 0u8);
        copy_len as i32
    })
}
fn GetConsoleWindow() -> u64 {
    0
}
fn ReadConsoleW(handle: u64, _buf: u64, _size: u32, count: u64, _control: u64) -> u32 {
    put(count, 0u32);
    if handle == 0x1000 {
        return 1;
    }
    fail(6)
}
fn OpenFileMappingW(access: u32, inherit: u32, name: u64) -> u64 {
    kernel(|_| wide(name).ok_or(87u32)
        .and_then(|n| rt::open_file_mapping(&n, access, inherit != 0)))
        .unwrap_or_else(|err| u64::from(fail(err)))
}
fn OpenFileMappingA(access: u32, inherit: u32, name: u64) -> u64 {
    kernel(|_| ansi(name).ok_or(87u32)
        .and_then(|n| rt::open_file_mapping(&n, access, inherit != 0)))
        .unwrap_or_else(|err| u64::from(fail(err)))
}
fn MapViewOfFileEx(handle: u64, access: u32, off_hi: u32, off_lo: u32, bytes: usize, _base: u64) -> u64 {
    rt::map_view_of_file(handle, access, off_hi, off_lo, bytes)
}
fn RemoveDirectoryA(path: u64) -> u32 {
    if kernel(|_| ansi(path).is_some_and(|p| rt::remove_directory(&p))) {
        1
    } else {
        fail(5)
    }
}
fn GetShortPathNameA(long_path: u64, short_path: u64, cch: u32) -> u32 {
    let Some(text) = kernel(|_| ansi(long_path)) else {
        return fail(87);
    };
    let len = text.len() as u32;
    if short_path == 0 || cch <= len {
        return len + 1;
    }
    write_ansi(&text, short_path, cch);
    len
}
fn VirtualAllocEx(_proc: u64, addr: u64, size: usize, alloc_type: u32, protect: u32) -> u64 {
    rt::virtual_alloc(addr, size, alloc_type, protect)
}
fn VirtualFreeEx(_proc: u64, addr: u64, size: usize, free_type: u32) -> u32 {
    rt::virtual_free(addr, size, free_type) as u32
}
fn VirtualProtectEx(_proc: u64, addr: u64, size: usize, new_protect: u32, old_protect: u64) -> u32 {
    rt::virtual_protect(addr, size, new_protect, old_protect as *mut u32) as u32
}
fn VirtualQueryEx(_proc: u64, addr: u64, out: u64, len: usize) -> usize {
    rt::virtual_query(addr, out, len)
}
fn GetSystemTimeAdjustment(adj: u64, inc: u64, disabled: u64) -> u32 {
    put(adj, 156_250u32);
    put(inc, 156_250u32);
    put(disabled, 1u32);
    1
}
fn GetThreadLocale() -> u32 {
    0x0409
}
fn IsDBCSLeadByteEx(_codepage: u32, _ch: u8) -> u32 {
    0
}
fn GetAce(acl: u64, index: u32, out: u64) -> u32 {
    let Some([count, _, _]) = crate::win64_sysapi::acl_info(acl) else { return fail(1336) };
    if index >= count || out == 0 { return fail(87); }
    let mut ace = acl + 8;
    for _ in 0..index { ace += u64::from(get::<u16>(ace + 2).unwrap_or(0)); }
    put(out, ace);
    1
}

fn GetAclInformation(acl: u64, info: u64, len: u32, class: u32) -> u32 {
    let Some(sizes) = crate::win64_sysapi::acl_info(acl) else { return fail(1336) };
    if info == 0 {
        return fail(87);
    }
    if class == 2 && len >= 12 {
        put(info, sizes);
        1
    } else if class == 1 && len >= 4 {
        put(info, u32::from(get::<u8>(acl).unwrap_or(0)));
        1
    } else {
        fail(87)
    }
}
fn CreateHardLinkA(dst: u64, src: u64, _sec: u64) -> u32 {
    kernel(|teb| {
        let (Some(s), Some(d)) = (ansi(src), ansi(dst)) else {
            return fail(87);
        };
        rt::create_hard_link(teb, &d, &s)
    })
}
fn CreateHardLinkW(dst: u64, src: u64, _sec: u64) -> u32 {
    kernel(|teb| {
        let (Some(s), Some(d)) = (wide(src), wide(dst)) else {
            return fail(87);
        };
        rt::create_hard_link(teb, &d, &s)
    })
}
fn LookupAccountSidA(
    _sys: u64,
    _sid: u64,
    name: u64,
    cch_name: u64,
    domain: u64,
    cch_domain: u64,
    pe_use: u64,
) -> u32 {
    let want_name = "aluminos";
    let want_dom = "ALUMINOS";
    let cap_n = get::<u32>(cch_name).unwrap_or(0);
    let cap_d = get::<u32>(cch_domain).unwrap_or(0);
    if cap_n <= want_name.len() as u32 || cap_d <= want_dom.len() as u32 {
        put(cch_name, (want_name.len() + 1) as u32);
        put(cch_domain, (want_dom.len() + 1) as u32);
        return fail(122);
    }
    write_ansi(want_name, name, cap_n);
    write_ansi(want_dom, domain, cap_d);
    put(cch_name, want_name.len() as u32);
    put(cch_domain, want_dom.len() as u32);
    put(pe_use, 1u32); // SidTypeUser
    1
}
fn OpenThread(access: u32, inherit: u32, tid: u32) -> u64 {
    if inherit != 0 { return u64::from(fail(50)); }
    let pid = rt::pid();
    kernel(|_| rt::open_thread(pid, tid, access)).unwrap_or_else(|code| u64::from(fail(code)))
}
fn GetConsoleOutputCP() -> u32 {
    65001
}
fn GetOEMCP() -> u32 {
    437
}
pub(crate) fn GetUserDefaultLCID() -> u32 {
    0x0409
}
pub(crate) fn GetThreadUILanguage() -> u16 {
    0x0409
}
fn TrackMouseEvent(info: u64) -> u32 {
    if get::<u32>(info) != Some(24) {
        return fail(87);
    }
    rt::window_exists(get(info + 8).unwrap_or(0)) as u32
}
fn CoInitializeEx(reserved: u64, mode: u32) -> i32 {
    if reserved != 0 || mode & !14 != 0 { return 0x80070057u32 as i32; }
    crate::win64_shell_net::init_apartment(mode & 2 == 0)
}
fn CoUninitialize() { crate::win64_shell_net::uninit_apartment(); }
fn DisableProcessWindowsGhosting() {}
fn ReleaseStgMedium(_medium: u64) {}
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SocketAddress {
    family: u16,
    port_be: u16,
    ip: [u8; 4],
    padding: [u8; 8],
}

impl SocketAddress {
    fn new(port: u16, ip: [u8; 4]) -> Self {
        Self { family: 2, port_be: port.to_be(), ip, padding: [0; 8] }
    }

    fn local_port(ptr: u64, size: i32) -> Result<u16, i32> {
        if size < 16 { return Err(10014); }
        let addr = get::<Self>(ptr).ok_or(10014)?;
        if addr.family != 2 { return Err(10047); }
        if addr.ip[0] != 127 && addr.ip != [0; 4] { return Err(10049); }
        Ok(u16::from_be(addr.port_be))
    }

    fn write(port: u16, ptr: u64, size: u64) -> Result<(), i32> {
        if ptr == 0 || get::<i32>(size).unwrap_or(0) < 16 { return Err(10014); }
        put(ptr, Self::new(port, [127, 0, 0, 1]));
        put(size, 16i32);
        Ok(())
    }
}

#[repr(C)]
struct AddrInfoBlock {
    flags: i32,
    family: i32,
    sock_type: i32,
    protocol: i32,
    addr_len: usize,
    canon_name: u64,
    addr: u64,
    next: u64,
    address: SocketAddress,
}

struct LoopbackSocket {
    sock_type: i32,
    non_blocking: bool,
    bound_port: Option<u16>,
    peer: Option<u16>,
    rx: VecDeque<(u16, Vec<u8>)>,
}

struct LoopbackSockets {
    pid: u32,
    next_handle: u64,
    next_port: u16,
    sockets: BTreeMap<u64, LoopbackSocket>,
    addresses: BTreeMap<u64, Box<AddrInfoBlock>>,
}

impl LoopbackSockets {
    const fn new(pid: u32) -> Self {
        Self { pid, next_handle: 0x2000, next_port: 49152, sockets: BTreeMap::new(), addresses: BTreeMap::new() }
    }

    fn socket(&mut self, handle: u64) -> Result<&mut LoopbackSocket, i32> {
        self.sockets.get_mut(&handle).ok_or(10038)
    }

    fn bind(&mut self, handle: u64, port: u16) -> Result<u16, i32> {
        let socket = self.socket(handle)?;
        if socket.bound_port.is_some() { return Err(10022); }
        let ty = socket.sock_type;
        let occupied = |port| self.sockets.values().any(|s| s.sock_type == ty && s.bound_port == Some(port));
        let port = if port == 0 {
            let start = self.next_port;
            loop {
                let candidate = self.next_port;
                self.next_port = candidate.checked_add(1).unwrap_or(49152);
                if !occupied(candidate) { break candidate; }
                if self.next_port == start { return Err(10048); }
            }
        } else {
            if occupied(port) { return Err(10048); }
            port
        };
        self.socket(handle)?.bound_port = Some(port);
        Ok(port)
    }
}

static LOOPBACK: spin::Mutex<LoopbackSockets> = spin::Mutex::new(LoopbackSockets::new(0));

pub(crate) const STEAM_SERVICE_NAME: &str = "Steam Client Service";
pub(crate) const STEAM_SERVICE_BINARY: &str =
    r"C:\Program Files (x86)\Common Files\Steam\SteamService.exe";

pub(crate) fn scm_open_service(manager: u64, name: &str) -> Result<u64, u32> {
    let service_id = if name.eq_ignore_ascii_case(STEAM_SERVICE_NAME) {
        crate::derpl_bridge::WSCM_STEAM_SERVICE_ID
    } else {
        0
    };
    let mut handle = 0u64;
    let err = crate::derpl_bridge::wscm_open_service(manager, service_id, &mut handle);
    if err == 0 { Ok(handle) } else { Err(err) }
}

pub(crate) fn scm_service_meta(handle: u64) -> Option<(&'static str, &'static str)> {
    match crate::derpl_bridge::wscm_service_id(handle) {
        crate::derpl_bridge::WSCM_STEAM_SERVICE_ID => {
            Some((STEAM_SERVICE_BINARY, STEAM_SERVICE_NAME))
        }
        _ => None,
    }
}

pub(crate) fn reset_process_state() {
    TASK_ALLOCATORS.lock().clear();
    *LOOPBACK.lock() = LoopbackSockets::new(0);
    *CLIPBOARD.lock() = ClipboardState::new();
    crate::derpl_bridge::wscm_reset();
}

fn with_sockets<R>(f: impl FnOnce(&mut LoopbackSockets) -> R) -> R {
    let pid = rt::pid();
    kernel(|_| {
        let mut table = LOOPBACK.lock();
        if table.pid != pid { *table = LoopbackSockets::new(pid); }
        f(&mut table)
    })
}

fn socket_failure(code: i32) -> i32 {
    WSASetLastError(code);
    -1
}

// Snapshot before checking readiness, so a send between the check and park
// cannot be lost. Short deadlines also revisit the runtime's process-exit check.
type SocketEvent = alloc::sync::Arc<crate::completion_event::Event>;
static SOCKET_EVENT: spin::Once<Option<SocketEvent>> = spin::Once::new();

fn socket_epoch() -> Option<u64> {
    kernel(|_| {
        if crate::application_runtime::services().is_none() || !crate::smp_runtime::admitted() { return None; }
        SOCKET_EVENT.call_once(crate::completion_event::Event::new).as_ref().map(|event| event.snapshot())
    })
}

fn notify_sockets() {
    kernel(|_| {
        if let Some(Some(event)) = SOCKET_EVENT.get() { event.notify(); }
    });
}

fn socket_wait(epoch: Option<u64>, remaining_ticks: u64) {
    let parked = kernel(|_| {
        let (Some(epoch), Some(Some(event)), Some(services)) =
            (epoch, SOCKET_EVENT.get(), crate::application_runtime::services()) else { return false; };
        let now = aluminos_acpi::host::Host::now_ns(services.host);
        event.wait(epoch, now.saturating_add(remaining_ticks.min(100_000) * 100));
        true
    });
    rt::sleep(if parked { 0 } else { 1 });
}

fn read_fd_set(ptr: u64) -> Result<([u64; 64], usize), i32> {
    let count = get::<u32>(ptr).unwrap_or(0) as usize;
    if count > 64 { return Err(10022); }
    let mut handles = [0; 64];
    for (i, handle) in handles[..count].iter_mut().enumerate() {
        *handle = get(ptr + 8 + i as u64 * 8).ok_or(10014)?;
    }
    Ok((handles, count))
}

win64_fn! {
fn socket(af: i32, ty: i32, _proto: i32) -> u64 {
    if af != 2 || !matches!(ty, 1 | 2) {
        WSASetLastError(if af != 2 { 10047 } else { 10044 });
        return u64::MAX;
    }
    with_sockets(|table| {
        let handle = table.next_handle;
        table.next_handle += 1;
        table.sockets.insert(handle, LoopbackSocket {
            sock_type: ty, non_blocking: false, bound_port: None, peer: None, rx: VecDeque::new(),
        });
        handle
    })
}
fn WSASocketW(af: i32, ty: i32, proto: i32, _info: u64, _group: u32, _flags: u32) -> u64 {
    socket(af, ty, proto)
}
fn bind(sock: u64, addr: u64, len: i32) -> i32 {
    with_sockets(|t| t.bind(sock, SocketAddress::local_port(addr, len)?).map(|_| 0)).unwrap_or_else(socket_failure)
}
fn getsockname(sock: u64, addr: u64, size: u64) -> i32 {
    with_sockets(|t| SocketAddress::write(t.socket(sock)?.bound_port.ok_or(10022)?, addr, size))
        .map(|_| 0).unwrap_or_else(socket_failure)
}
fn getpeername(sock: u64, addr: u64, size: u64) -> i32 {
    with_sockets(|t| SocketAddress::write(t.socket(sock)?.peer.ok_or(10057)?, addr, size))
        .map(|_| 0).unwrap_or_else(socket_failure)
}
fn ioctlsocket(sock: u64, cmd: i32, arg: u64) -> i32 {
    with_sockets(|t| {
        let s = t.socket(sock)?;
        match cmd as u32 {
            0x8004667e => s.non_blocking = get::<u32>(arg).ok_or(10014)? != 0,
            0x4004667f => {
                let len = s.rx.front().map_or(0, |(_, bytes)| bytes.len() as u32);
                if !put(arg, len) { return Err(10014); }
            }
            _ => return Err(10022),
        }
        Ok(0)
    }).unwrap_or_else(socket_failure)
}
fn setsockopt(sock: u64, _level: i32, _opt: i32, _val: u64, _len: i32) -> i32 {
    with_sockets(|t| t.socket(sock).map(|_| 0)).unwrap_or_else(socket_failure)
}
fn getsockopt(sock: u64, _level: i32, _opt: i32, val: u64, len: u64) -> i32 {
    with_sockets(|t| {
        t.socket(sock)?;
        if val != 0 && get::<i32>(len).unwrap_or(0) >= 4 { put(val, 0u32); put(len, 4i32); }
        Ok(0)
    }).unwrap_or_else(socket_failure)
}
fn connect(sock: u64, addr: u64, len: i32) -> i32 {
    with_sockets(|t| {
        let s = t.socket(sock)?;
        if s.sock_type != 2 { return Err(10061); }
        s.peer = Some(SocketAddress::local_port(addr, len).map_err(|e| if e == 10049 { 10061 } else { e })?);
        Ok(0)
    }).unwrap_or_else(socket_failure)
}
pub(crate) fn sendto(sock: u64, buf: u64, len: i32, _flags: i32, to: u64, tolen: i32) -> i32 {
    let result = with_sockets(|t| {
        let s = t.socket(sock)?;
        if s.sock_type != 2 { return Err(10057); }
        if len < 0 || (len > 0 && buf == 0) { return Err(10014); }
        if len > 65536 { return Err(10040); }
        let port = if to == 0 { s.peer.ok_or(10039)? } else { SocketAddress::local_port(to, tolen)? };
        let src = match s.bound_port { Some(port) => port, None => t.bind(sock, 0)? };
        if let Some(dest) = t.sockets.values_mut().find(|s| s.sock_type == 2 && s.bound_port == Some(port)) {
            if dest.rx.len() < 64 && dest.peer.is_none_or(|peer| peer == src) {
                let mut payload = vec![0u8; len as usize];
                for (i, byte) in payload.iter_mut().enumerate() {
                    *byte = get(buf + i as u64).ok_or(10014)?;
                }
                dest.rx.push_back((src, payload));
                return Ok(true);
            }
        }
        Ok(false)
    });
    match result {
        Ok(delivered) => { if delivered { notify_sockets(); } len }
        Err(e) => socket_failure(e),
    }
}
fn send(sock: u64, buf: u64, len: i32, flags: i32) -> i32 {
    sendto(sock, buf, len, flags, 0, 0)
}
pub(crate) fn recvfrom(sock: u64, buf: u64, len: i32, _flags: i32, from: u64, fromlen: u64) -> i32 {
    let deadline = rt::clock() + 500_000;
    loop {
        let epoch = socket_epoch();
        let result = with_sockets(|t| {
            let s = t.socket(sock)?;
            if s.sock_type != 2 { return Err(10057); }
            if len < 0 || (len > 0 && buf == 0) { return Err(10014); }
            let Some((src, data)) = s.rx.front() else {
                return if s.non_blocking { Err(10035) } else { Ok(None) };
            };
            if from != 0 { SocketAddress::write(*src, from, fromlen)?; }
            let count = data.len().min(len as usize);
            if count > 0 { copy(buf, &data[..count]); }
            s.rx.pop_front();
            Ok(Some(count as i32))
        });
        match result {
            Ok(Some(count)) => return count,
            Err(e) => return socket_failure(e),
            Ok(None) => {
                let left = deadline.saturating_sub(rt::clock());
                if left == 0 { break; }
                socket_wait(epoch, left);
            }
        }
    }
    socket_failure(10035)
}
fn recv(sock: u64, buf: u64, len: i32, flags: i32) -> i32 {
    recvfrom(sock, buf, len, flags, 0, 0)
}
fn __WSAFDIsSet(sock: u64, set: u64) -> i32 {
    read_fd_set(set).is_ok_and(|(handles, n)| handles[..n].contains(&sock)) as i32
}
fn select(_nfds: i32, read: u64, write: u64, except: u64, timeout: u64) -> i32 {
    let pointers = [read, write, except];
    let [Ok(r), Ok(w), Ok(e)] = pointers.map(read_fd_set) else { return socket_failure(10022) };
    let sets = [r,w,e];
    let micros = match get::<[i32; 2]>(timeout) {
        None => 50_000,
        Some([sec, us]) if sec >= 0 && (0..1_000_000).contains(&us) => sec as u64 * 1_000_000 + us as u64,
        _ => return socket_failure(10022),
    };
    let deadline = rt::clock() + micros * 10;
    loop {
        let epoch = socket_epoch();
        let expired = rt::clock() >= deadline;
        let result = with_sockets(|table| {
            let mut ready = [[0u64; 64]; 3];
            let mut counts = [0usize; 3];
            for (index, (handles, n)) in sets.iter().enumerate() {
                for &h in &handles[..*n] {
                    let s = table.socket(h)?;
                    if index == 1 || (index == 0 && !s.rx.is_empty()) {
                        ready[index][counts[index]] = h;
                        counts[index] += 1;
                    }
                }
            }
            let total = counts.iter().sum::<usize>();
            if total == 0 && !expired { return Ok(None); }
            for (i, &ptr) in pointers.iter().enumerate() {
                if ptr != 0 {
                    copy(ptr + 8, &ready[i][..counts[i]]);
                    put(ptr, counts[i] as u32);
                }
            }
            Ok(Some(total as i32))
        });
        match result {
            Ok(Some(count)) => return count,
            Err(e) => return socket_failure(e),
            Ok(None) => socket_wait(epoch, deadline.saturating_sub(rt::clock())),
        }
    }
}
fn closesocket(sock: u64) -> i32 {
    if with_sockets(|t| t.sockets.remove(&sock).is_some()) { notify_sockets(); 0 } else { socket_failure(10038) }
}
fn shutdown(sock: u64, _how: i32) -> i32 {
    closesocket(sock)
}
fn getaddrinfo(node: u64, service: u64, hints: u64, res: u64) -> i32 {
    if !put(res, 0u64) { return 10014; }
    with_sockets(|t| {
        let ip = match ansi(node).as_deref() {
            None if node == 0 => [127,0,0,1],
            Some("0.0.0.0") => [0; 4],
            Some(host) if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") => [127,0,0,1],
            _ => return 11001,
        };
        let port = if service == 0 { 0 } else {
            let Some(port) = ansi(service).and_then(|s| s.parse::<u16>().ok()) else { return 10109 };
            port
        };
        let [flags, family, ty, protocol] = get::<[i32; 4]>(hints).unwrap_or([0;4]);
        if !matches!(family, 0 | 2) { return 10047; }
        let (sock_type, protocol) = match (ty, protocol) {
            (0 | 1, 6) | (1, 0) => (1, 6),
            (0 | 2, 0 | 17) => (2, 17),
            _ => return 10044,
        };
        let mut block = Box::new(AddrInfoBlock {
            flags, family: 2, sock_type, protocol, addr_len: 16, canon_name: 0, addr: 0,
            next: 0, address: SocketAddress::new(port, ip),
        });
        block.addr = &raw mut block.address as u64;
        let ptr = &raw mut *block as u64;
        t.addresses.insert(ptr, block);
        put(res, ptr);
        0
    })
}
fn freeaddrinfo(ai: u64) {
    with_sockets(|t| { t.addresses.remove(&ai); });
}
}

fn locale_text(address: u64, length: i32) -> Option<String> {
    if length == -1 {
        return wide(address);
    }
    if address == 0 || length < 0 {
        return None;
    }
    let units = (0..length)
        .map(|i| get::<u16>(address + i as u64 * 2))
        .collect::<Option<Vec<_>>>()?;
    String::from_utf16(&units).ok()
}

win64_fn! {
fn CryptGenRandom(_provider: u64, len: u32, dst: u64) -> u32 {
    if len != 0 && (dst == 0 || dst.checked_add(u64::from(len)).is_none()) { return fail(87); }
    let ok = kernel(|_| {
        let mut bytes = [0u8; 64];
        let mut written = 0;
        while written < len {
            let count = (len - written).min(bytes.len() as u32);
            let block = &mut bytes[..count as usize];
            if crate::arch::entropy::fill(block).is_err() { return false; }
            copy(dst + u64::from(written), block);
            written += count;
        }
        true
    });
    if ok { 1 } else { fail(31) }
}
fn CM_MapCrToWin32Err(result: u32, default: u32) -> u32 {
    if result == 0 { 0 } else { default }
}
fn LCIDToLocaleName(id: u32, out: u64, size: i32, _flags: u32) -> u32 {
    if size < 0 || !matches!(id, 0x409 | 0x400 | 0x800) { return fail(87); }
    write_text("en-US", out, size as u32)
}
fn LocaleNameToLCID(name: u64, _flags: u32) -> u32 {
    if name == 0 || kernel(|_| wide(name).is_some_and(|s| s.eq_ignore_ascii_case("en-US") || s.eq_ignore_ascii_case("en"))) {
        0x409
    } else { fail(87) }
}
fn ResolveLocaleName(name: u64, out: u64, size: i32) -> u32 {
    if size < 0 || LocaleNameToLCID(name, 0) == 0 { return fail(87); }
    write_text("en-US", out, size as u32)
}
fn CompareStringEx(_locale: u64, flags: u32, first: u64, nfirst: i32, second: u64, nsecond: i32,
                   _version: u64, _reserved: u64, _param: u64) -> u32 {
    kernel(|_| {
        let Some(mut left) = locale_text(first, nfirst) else { return Err(87) };
        let Some(mut right) = locale_text(second, nsecond) else { return Err(87) };
        if flags & !0x1800101f != 0 { return Err(1004); }
        if flags & 0x11 != 0 { left = left.to_lowercase(); right = right.to_lowercase(); }
        Ok(match left.encode_utf16().cmp(right.encode_utf16()) {
            core::cmp::Ordering::Less => 1,
            core::cmp::Ordering::Equal => 2,
            core::cmp::Ordering::Greater => 3,
        })
    }).unwrap_or_else(fail)
}
fn LCMapStringEx(_locale: u64, flags: u32, src: u64, length: i32, dst: u64, size: i32,
                 _version: u64, _reserved: u64, _param: u64) -> u32 {
    if size < 0 || length == 0 { return fail(87); }
    kernel(|_| {
        let Some(text) = locale_text(src, length) else { return Err(87) };
        let operation = flags & !(0x0100_0000 | 0x1000_0000 | 0x1000 | 1);
        if operation == 0x400 {
            let text = if flags & 1 != 0 { text.to_lowercase() } else { text };
            // Encode UTF-16 ordinal weights as nonzero bytes, reserving zero for the terminator.
            let mut key = Vec::new();
            for unit in text.encode_utf16() {
                key.extend([(unit / 65025 + 1) as u8, (unit / 255 % 255 + 1) as u8, (unit % 255 + 1) as u8]);
            }
            key.push(0);
            if size > 0 {
                if (size as usize) < key.len() { return Err(122); }
                if !copy(dst, &key) { return Err(87); }
            }
            return Ok(key.len() as u32);
        }
        let text = match operation {
            0x100 => text.to_lowercase(),
            0x200 => text.to_uppercase(),
            _ => return Err(1004),
        };
        let mut units: Vec<_> = text.encode_utf16().collect();
        if length == -1 { units.push(0); }
        if size > 0 {
            if (size as usize) < units.len() { return Err(122); }
            if !copy(dst, &units) { return Err(87); }
        }
        Ok(units.len() as u32)
    }).unwrap_or_else(fail)
}
fn GetCurrentPackageId(_length: u64, _buffer: u64) -> u32 {
    15700 // APPMODEL_ERROR_NO_PACKAGE
}
fn AppPolicyGetThreadInitializationType(_token: u64, policy: u64) -> u32 {
    if policy == 0 { return 87; }
    let _ = put(policy, 0u32);
    0
}
fn SetDefaultDllDirectories(_flags: u32) -> i32 {
    1
}
fn AddDllDirectory(dir: u64) -> u64 {
    let Some(path) = wide(dir) else {
        return fail(87) as u64;
    };
    let pid = rt::pid();
    let cookie = kernel(|_| crate::win64_runtime::add_dll_directory(pid, &path));
    if cookie == 0 {
        fail(87) as u64
    } else {
        cookie
    }
}
fn RemoveDllDirectory(cookie: u64) -> i32 {
    if cookie == 0 {
        return fail(87) as i32;
    }
    let pid = rt::pid();
    if kernel(|_| crate::win64_runtime::remove_dll_directory(pid, cookie)) {
        1
    } else {
        fail(87) as i32
    }
}
fn if_nametoindex(name: u64) -> u32 {
    if name == 0 { 0 } else { 1 }
}
fn IsValidLocaleName(name: u64) -> i32 {
    let mut name = name;
    // LOCALE_NAME_MAX_LENGTH includes the terminating NUL.
    for _ in 0..85 {
        let Some(unit) = get::<u16>(name) else { return 0 };
        if unit == 0 { return 1; }
        let Ok(ch) = u8::try_from(unit) else { return 0 };
        if !ch.is_ascii_alphanumeric() && !matches!(ch, b'-' | b'_') { return 0; }
        let Some(next) = name.checked_add(2) else { return 0 };
        name = next;
    }
    0
}
fn EnumSystemLocalesEx(proc: u64, _flags: u32, param: isize, _reserved: u64) -> i32 {
    static EN_US: [u16; 6] = [101, 110, 45, 85, 83, 0];
    if proc == 0 { return fail(87) as i32; }
    kernel(|teb| callback(proc, [EN_US.as_ptr() as u64, 1, param as u64, 0], teb));
    1
}
fn GetLocaleInfoEx(_locale: u64, kind: u32, out: u64, size: i32) -> u32 {
    if size < 0 { return fail(87); }
    GetLocaleInfoW(0x409, kind, out, size as u32)
}
fn GetDateFormatEx(_locale: u64, _flags: u32, time: u64, fmt: u64, out: u64, size: i32, _calendar: u64) -> u32 {
    if size < 0 { return fail(87); }
    format_date_time(time, fmt, out, size as u32, false)
}
fn GetTimeFormatEx(_locale: u64, _flags: u32, time: u64, fmt: u64, out: u64, size: i32) -> u32 {
    if size < 0 { return fail(87); }
    format_date_time(time, fmt, out, size as u32, true)
}
fn K32GetModuleFileNameExW(process: u64, module: u64, dst: u64, size: u32) -> u32 {
    crate::win64_multiprocess::info::module_name(process,module,dst,size,true,false)
}
fn PathRemoveFileSpecW(path: u64) -> u32 {
    if path == 0 { return 0; }
    let mut last = None;
    for i in 0..32768 {
        match get::<u16>(path + i * 2) {
            Some(0) => {
                let Some(index) = last else { return 0 };
                let root = index == 0 || (index == 2 && get::<u16>(path + 2) == Some(58));
                let end = index + u64::from(root);
                return (end < i && put(path + end * 2, 0u16)) as u32;
            }
            Some(47 | 92) => last = Some(i),
            _ => {}
        }
    }
    0
}
fn GetTopWindow(parent: u64) -> u64 {
    if parent != 0 && parent != GetDesktopWindow() { return 0; }
    kernel(|_| rt::window_handles().first().copied().unwrap_or(0))
}
fn IsWindowVisible(hwnd: u64) -> i32 {
    if hwnd == GetDesktopWindow() { 1 } else { kernel(|_| i32::from(rt::window_visible(hwnd))) }
}
fn GetWindowLongA(hwnd:u64,index:i32)->i32 { rt::window_long(hwnd,index) as i32 }

fn GetDiskFreeSpaceW(_path: u64, sectors: u64, bytes: u64, free: u64, total: u64) -> u32 {
    let (total_bytes, free_bytes) = crate::ext4_mount::volume_space_bytes();
    let cluster = 4096u64;
    let total_clusters = (total_bytes / cluster).min(u64::from(u32::MAX)) as u32;
    let free_clusters = (free_bytes / cluster).min(u64::from(u32::MAX)) as u32;
    put(sectors, 8u32);
    put(bytes, 512u32);
    put(free, free_clusters);
    put(total, total_clusters);
    1
}
fn GetDiskFreeSpaceExW(_path: u64, available: u64, total: u64, free: u64) -> u32 {
    let (total_bytes, free_bytes) = crate::ext4_mount::volume_space_bytes();
    put(available, free_bytes);
    put(total, total_bytes);
    put(free, free_bytes);
    1
}
fn GetDriveTypeW(_path: u64) -> u32 { 3 }
fn FindFirstFileW(pattern: u64, data: u64) -> u64 { FindFirstFileExW(pattern, 0, data, 0, 0, 0) }
fn GetStartupInfoA(info: u64) {
    if put(info, [0u8; 104]) { put(info, 104u32); }
}
fn GetAcceptExSockaddrs(_buf: u64, _recvlen: u32, _local_len: u32, _remote_len: u32,
    local: u64, local_size: u64, remote: u64, remote_size: u64) {
    put(local, 0u64);
    put(local_size, 0u32);
    put(remote, 0u64);
    put(remote_size, 0u32);
}
fn FlushProcessWriteBuffers() { core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst); }
}

win64_fn! {
fn GetFinalPathNameByHandleW(handle: u64, out: u64, size: u32, flags: u32) -> u32 {
    if flags & !0x0f != 0 { return fail(50); }
    kernel(|_| {
        let Some(path) = rt::file_path(handle) else { return Err(6) };
        let win_rel = path.replace('/', r"\");
        let path = if (flags & 0x07) == 4 {
            win_rel
        } else {
            format!(r"\\?\C:{win_rel}")
        };
        let needed = path.encode_utf16().count() as u32 + 1;
        if out == 0 || size < needed { return Ok(needed); }
        Ok(write_text(&path, out, size).saturating_sub(1))
    }).unwrap_or_else(fail)
}
fn IntersectRect(dst: u64, lhs: u64, rhs: u64) -> u32 {
    let (Some(a), Some(b)) = (get::<[i32; 4]>(lhs), get::<[i32; 4]>(rhs)) else { return 0 };
    let rect = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    if rect[0] >= rect[2] || rect[1] >= rect[3] { put(dst, [0i32; 4]); return 0; }
    put(dst, rect) as u32
}
fn CreateEventExW(sec: u64, name: u64, flags: u32, _access: u32) -> u64 {
    rt::event_w(sec, name, flags)
}
fn SHGetFolderPathW(hwnd: u64, folder: u32, _token: u64, _flags: u32, out: u64) -> u32 {
    if SHGetSpecialFolderPathW(hwnd, out, folder, 0) != 0 { 0 } else { 0x80070057 }
}
fn GetNumberOfConsoleInputEvents(handle: u64, out: u64) -> u32 {
    if handle != 0x1000 {
        return fail(6); // ERROR_INVALID_HANDLE
    }
    if out == 0 {
        return fail(87);
    }
    put(out, 0u32);
    1
}
fn GetDynamicTimeZoneInformation(out: u64) -> u32 {
    if !put(out, [0u8; 432]) { return u32::MAX; }
    write_text("UTC", out + 172, 128);
    GetTimeZoneInformation(out)
}
fn SymSetOptions(options: u32) -> u32 { options }
fn RtlUTF8ToUnicodeN(dst: u64, capacity: u32, used: u64, src: u64, length: u32) -> u32 {
    if src == 0 || used == 0 { return 0xc000000d; }
    kernel(|_| {
        let bytes: Vec<_> = (0..length).map(|i| get::<u8>(src + u64::from(i)).unwrap_or(0)).collect();
        let Ok(text) = core::str::from_utf8(&bytes) else { return 0xc0000161 };
        let mut written = 0u32;
        for unit in text.encode_utf16() {
            if dst != 0 {
                if capacity - written < 2 { put(used, written); return 0x80000005; }
                put(dst + u64::from(written), unit);
            }
            let Some(next) = written.checked_add(2) else { return 0xc000000d };
            written = next;
        }
        put(used, written);
        0
    })
}
}

// These entry points have fixed results on this host. Keep each export's
// Win64 argument count explicit, including parameters passed on the stack.
#[inline]
pub(crate) fn trace_api_error(dll:&str,name:&str,selector:u64,error:u32) {
    if crate::browser_guest::wait_tracing::enabled() {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-api-error dll={dll} name={name} selector={selector} error={error}"));
    }
}

fn trace_fixed_call(last: &core::sync::atomic::AtomicU64, name: &'static str) {
    let generation = crate::browser_guest::wait_tracing::generation();
    if generation != 0 && last.load(Ordering::Relaxed) != generation
        && last.swap(generation, Ordering::Relaxed) != generation {
        kernel(|_| {
            if crate::browser_guest::wait_tracing::enabled() {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: win64-fixed-call name={name} pid={}", rt::pid()));
            }
        });
    }
}
macro_rules! define_fixed_exports {
    ($(($result:expr; $( $name:ident($($arg:ident),*) ),+ $(,)? ))*) => {
        $(win64_fn! { $(pub(crate) fn $name($($arg:u64),*) -> u64 {
            static LAST: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
            trace_fixed_call(&LAST, stringify!($name));
            $result
        })+ })*
    };
}
aluminos_win64::win64_fixed_exports!(define_fixed_exports);

fn case_buffer(buf:u64,len:u32,upper:bool,terminated:bool)->u32 {
    if buf==0 || buf.checked_add(u64::from(len)*2).is_none() {return 0;}
    for i in 0..len {
        let address=buf+2*u64::from(i);
        let unit=get::<u16>(address).unwrap_or(0);
        if unit==0 && terminated {return i;}
        let converted=aluminos_win64::abi::case_unit(unit,upper);
        if converted!=unit {put(address,converted);}
    }
    len
}
pub(crate) fn case_string(buf:u64,upper:bool)->u64 {
    if buf<=65535 {return u64::from(aluminos_win64::abi::case_unit(buf as u16,upper));}
    case_buffer(buf,65536,upper,true);
    buf
}

fn read_env_block(ptr: u64, unicode: bool) -> Option<BTreeMap<String, String>> {
    if ptr == 0 {
        return None;
    }
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    let mut cur = ptr;
    const MAX_ENTRIES: usize = 2048;
    const MAX_CHARS: usize = 32768;
    for _ in 0..MAX_ENTRIES {
        let entry = if unicode {
            let mut units = Vec::new();
            for _ in 0..MAX_CHARS {
                let u = get::<u16>(cur)?;
                cur = cur.wrapping_add(2);
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            if units.is_empty() {
                break;
            }
            String::from_utf16_lossy(&units)
        } else {
            let mut bytes = Vec::new();
            for _ in 0..MAX_CHARS {
                let b = get::<u8>(cur)?;
                cur = cur.wrapping_add(1);
                if b == 0 {
                    break;
                }
                bytes.push(b);
            }
            if bytes.is_empty() {
                break;
            }
            String::from_utf8_lossy(&bytes).into_owned()
        };
        if let Some(eq) = entry.find('=').filter(|&i| i > 0) {
            let key = String::from(&entry[..eq]);
            let val = String::from(&entry[eq + 1..]);
            if let Some(existing) = map
                .keys()
                .find(|k| k.eq_ignore_ascii_case(&key))
                .cloned()
            {
                map.remove(&existing);
            }
            map.insert(key, val);
        }
    }
    Some(map)
}

pub(crate) fn create_as_user(
    token: u64, app: u64, cmd: u64, inherit: bool, flags: u32, env: u64,
    cwd: u64, startup: u64, info: u64, unicode: bool,
) -> u32 {
    kernel(|_| {
        let api = if unicode { "CreateProcessAsUserW" } else { "CreateProcessAsUserA" };
        let identity = match crate::win64_security::check_primary(token, startup, api) {
            Ok(identity) => identity,
            Err(error) => return fail(error),
        };
        let text = if unicode {wide} else {ansi};
        let env_block = read_env_block(env, (flags & 0x0000_0400) != 0);
        create_process_common(Some(api), identity, inherit, text(app), text(cmd), flags, env_block, text(cwd), startup, info)
    })
}

fn create_process_common(
    api: Option<&str>,
    identity: Option<aluminos_win64::security::Token>,
    inherit: bool,
    app: Option<String>,
    cmd: Option<String>,
    flags: u32,
    env_block: Option<BTreeMap<String, String>>,
    cwd: Option<String>,
    si: u64,
    pi: u64,
) -> u32 {
    const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
    if pi == 0 {
        return fail(87);
    }
    // Child startup only supports the interactive default desktop.
    if si != 0 && get::<u64>(si + 16).unwrap_or(0) != 0 {
        return fail(50);
    }
    let std_handles = if si != 0 {
        let si_flags = get::<u32>(si + 60).unwrap_or(0);
        if (si_flags & STARTF_USESTDHANDLES) != 0 {
            Some([
                get::<u64>(si + 80).unwrap_or(0),
                get::<u64>(si + 88).unwrap_or(0),
                get::<u64>(si + 96).unwrap_or(0),
            ])
        } else {
            None
        }
    } else {
        None
    };
    let mut handles = None;
    let mut deny_children = false;
    let mut jobs=Vec::new();
    if flags & 0x80000 != 0 {
        if si == 0 || get::<u32>(si).unwrap_or(0) < 112 { return fail(87); }
        let list = get::<u64>(si + 104).unwrap_or(0);
        if let Some(attrs)=get::<aluminos_win64::startup::Attributes>(list) {
            let (array,restricted)=match attrs.launch(inherit) {
                Ok(pair)=>pair,
                Err(code)=>return fail(code),
            };
            deny_children=restricted;
            let addresses=match attrs.jobs(){Ok(a)=>a,Err(e)=>return fail(e)};
            for p in addresses {
                let Some(h)=get::<u64>(p) else {return fail(6);};
                jobs.push(h);
            }
            if let Some((ptr,count))=array {
                let mut selected=Vec::new();
                for i in 0..u64::from(count) {
                    let Some(h)=get::<u64>(ptr+i*8) else {return fail(87);};
                    if matches!(h,0|u64::MAX) {return fail(6);}
                    selected.push(h);
                }
                handles=Some(selected);
            }
        }
    }
    match rt::spawn_child_process(
        identity,
        app.as_deref(),
        cmd.as_deref(),
        cwd.as_deref(),
        env_block,
        std_handles,
        flags,
        inherit,
        handles.as_deref(),
        deny_children,
        &jobs,
    ) {
        Ok((h_proc, h_thread, pid, tid)) => {
            put(pi, h_proc);
            put(pi + 8, h_thread);
            put(pi + 16, pid);
            put(pi + 20, tid);
            1
        }
        Err(code) => {
            if let Some(api) = api {trace_api_error("advapi32.dll", api, 0, code);}
            fail(code)
        }
    }
}
win64_fn! {
fn DisconnectNamedPipe(pipe: u64) -> u64 {
    kernel(|_| {
        match crate::win64_multiprocess::disconnect_named_pipe(pipe) {
            Ok(()) => 1,
            Err(code) => u64::from(fail(code)),
        }
    })
}
pub(crate) fn CreateProcessW(app: u64, cmd: u64, _pa: u64, _ta: u64, inh: u32, flags: u32, env: u64, cwd: u64, si: u64, pi: u64) -> u32 {
    kernel(|_| {
        let a = wide(app);
        let c = wide(cmd);
        let d = wide(cwd);
        let e = read_env_block(env, (flags & 0x0000_0400) != 0);
        create_process_common(None, None, inh != 0, a, c, flags, e, d, si, pi)
    })
}
fn CreateProcessA(app: u64, cmd: u64, _pa: u64, _ta: u64, inh: u32, flags: u32, env: u64, cwd: u64, si: u64, pi: u64) -> u32 {
    kernel(|_| {
        let a = ansi(app);
        let c = ansi(cmd);
        let d = ansi(cwd);
        let e = read_env_block(env, (flags & 0x0000_0400) != 0);
        create_process_common(None, None, inh != 0, a, c, flags, e, d, si, pi)
    })
}
fn CreateProcessAsUserA(token: u64, app: u64, cmd: u64, _pa: u64, _ta: u64, inh: u32, flags: u32, env: u64, cwd: u64, si: u64, pi: u64) -> u32 {
    create_as_user(token, app, cmd, inh != 0, flags, env, cwd, si, pi, false)
}
}

struct ClipboardState {
    open: bool,
    formats: BTreeMap<u32, u64>,
    registered: BTreeMap<String, u32>,
    next_format: u32,
}
impl ClipboardState {
    const fn new() -> Self {
        Self {
            open: false,
            formats: BTreeMap::new(),
            registered: BTreeMap::new(),
            next_format: 0xC000,
        }
    }
}
static CLIPBOARD: spin::Mutex<ClipboardState> = spin::Mutex::new(ClipboardState::new());

win64_fn! {
fn OpenClipboard(_hwnd: u64) -> u64 {
    kernel(|_| {
        CLIPBOARD.lock().open = true;
        1
    })
}
fn CloseClipboard() -> u64 {
    kernel(|_| {
        CLIPBOARD.lock().open = false;
        1
    })
}
fn CharLowerBuffW(buf:u64,len:u32)->u32 { case_buffer(buf,len,false,false) }
fn CharUpperBuffW(buf:u64,len:u32)->u32 { case_buffer(buf,len,true,false) }
fn CharUpperW(s:u64)->u64 { case_string(s,true) }
fn CharNextW(s:u64)->u64 {
    if get::<u16>(s).unwrap_or(0) == 0 { s } else { s.saturating_add(2) }
}
fn EmptyClipboard() -> u64 {
    kernel(|_| {
        let mut cb = CLIPBOARD.lock();
        if !cb.open {
            return fail(1418) as u64; // ERROR_CLIPBOARD_NOT_OPEN
        }
        cb.formats.clear();
        drop(cb);
        crate::desktop_window::clipboard_set(None);
        1
    })
}
fn SetClipboardData(format: u32, hmem: u64) -> u64 {
    kernel(|_| {
        let mut cb = CLIPBOARD.lock();
        if !cb.open {
            return fail(1418) as u64;
        }
        if hmem != 0 {
            cb.formats.insert(format, hmem);
        }
        drop(cb);
        if hmem != 0 {
            if format == 13 {
                // CF_UNICODETEXT -> mirror UTF-8 into system desktop clipboard
                if let Some(text) = wide(hmem) {
                    crate::desktop_window::clipboard_set(Some(text));
                }
            } else if format == 1 {
                // CF_TEXT -> mirror ANSI into system desktop clipboard
                if let Some(text) = ansi(hmem) {
                    crate::desktop_window::clipboard_set(Some(text));
                }
            }
        }
        hmem
    })
}
fn GetClipboardData(format: u32) -> u64 {
    kernel(|_| {
        if format == 13 || format == 1 {
            if let Some(text) = crate::desktop_window::clipboard_get() {
                if format == 13 {
                    let mut units: Vec<u16> = text.encode_utf16().collect();
                    units.push(0);
                    let bytes = units.len() * 2;
                    let ptr = rt::alloc(bytes, true);
                    if ptr != 0 {
                        copy(ptr, &units);
                        CLIPBOARD.lock().formats.insert(13, ptr);
                        return ptr;
                    }
                } else {
                    let mut bytes = text.into_bytes();
                    bytes.push(0);
                    let ptr = rt::alloc(bytes.len(), true);
                    if ptr != 0 {
                        copy(ptr, &bytes);
                        CLIPBOARD.lock().formats.insert(1, ptr);
                        return ptr;
                    }
                }
            }
        }
        let cb = CLIPBOARD.lock();
        cb.formats.get(&format).copied().unwrap_or(0)
    })
}
fn IsClipboardFormatAvailable(format: u32) -> u64 {
    kernel(|_| {
        if (format == 13 || format == 1) && crate::desktop_window::clipboard_get().is_some() {
            return 1;
        }
        u64::from(CLIPBOARD.lock().formats.contains_key(&format))
    })
}
fn RegisterClipboardFormatW(name: u64) -> u64 {
    kernel(|_| {
        let Some(text) = wide(name) else {
            return fail(87) as u64;
        };
        if text.is_empty() {
            return fail(87) as u64;
        }
        let key = text.to_ascii_lowercase();
        let mut cb = CLIPBOARD.lock();
        if let Some(&id) = cb.registered.get(&key) {
            return u64::from(id);
        }
        let id = cb.next_format;
        cb.next_format = cb.next_format.saturating_add(1).min(0xFFFF);
        cb.registered.insert(key, id);
        u64::from(id)
    })
}
fn OpenSCManagerA(_machine: u64, _database: u64, _access: u32) -> u64 {
    kernel(|_| crate::derpl_bridge::wscm_open_manager())
}
fn OpenServiceA(manager: u64, name: u64, _access: u32) -> u64 {
    let result = kernel(|_| {
        let name = ansi(name).ok_or(crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER)?;
        scm_open_service(manager, &name)
    });
    match result {
        Ok(handle) => handle,
        Err(code) => {
            fail(code);
            0
        }
    }
}
fn CloseServiceHandle(handle: u64) -> u32 {
    match kernel(|_| crate::derpl_bridge::wscm_close_handle(handle)) {
        0 => 1,
        code => fail(code),
    }
}
fn ControlService(handle: u64, control: u32, status_ptr: u64) -> u32 {
    if status_ptr == 0 {
        return fail(crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER);
    }
    let mut status = crate::derpl_bridge::WscmStatus {
        service_type: 0,
        current_state: 0,
        controls_accepted: 0,
        win32_exit_code: 0,
        service_specific_exit_code: 0,
        check_point: 0,
        wait_hint: 0,
    };
    match kernel(|_| crate::derpl_bridge::wscm_control_service(handle, control, &mut status)) {
        0 => {
            put(status_ptr, status);
            1
        }
        code => fail(code),
    }
}
fn QueryServiceStatus(handle: u64, status_ptr: u64) -> u32 {
    if status_ptr == 0 {
        return fail(crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER);
    }
    let mut status = crate::derpl_bridge::WscmStatus {
        service_type: 0,
        current_state: 0,
        controls_accepted: 0,
        win32_exit_code: 0,
        service_specific_exit_code: 0,
        check_point: 0,
        wait_hint: 0,
    };
    match kernel(|_| crate::derpl_bridge::wscm_query_status(handle, &mut status)) {
        0 => {
            put(status_ptr, status);
            1
        }
        code => fail(code),
    }
}
fn StartServiceA(handle: u64, _argc: u32, _argv: u64) -> u32 {
    match kernel(|_| crate::derpl_bridge::wscm_start_service(handle)) {
        0 => 1,
        code => fail(code),
    }
}
}

pub(crate) fn resolve_cp2077_symbol(api: ExtendedWin32Api) -> u64 {
    let handler = match api {
        ExtendedWin32Api::CloseServiceHandle => CloseServiceHandle as *const (),
        ExtendedWin32Api::ControlService => ControlService as *const (),
        ExtendedWin32Api::CryptAcquireContextA => CryptAcquireContextA as *const (),
        ExtendedWin32Api::CryptAcquireContextW => CryptAcquireContextW as *const (),
        ExtendedWin32Api::CryptCreateHash => CryptCreateHash as *const (),
        ExtendedWin32Api::CryptDecrypt => CryptDecrypt as *const (),
        ExtendedWin32Api::CryptDestroyHash => CryptDestroyHash as *const (),
        ExtendedWin32Api::CryptDestroyKey => CryptDestroyKey as *const (),
        ExtendedWin32Api::CryptEncrypt => CryptEncrypt as *const (),
        ExtendedWin32Api::CryptEnumProvidersW => CryptEnumProvidersW as *const (),
        ExtendedWin32Api::CryptExportKey => CryptExportKey as *const (),
        ExtendedWin32Api::CryptGenRandom => CryptGenRandom as *const (),
        ExtendedWin32Api::CryptGetHashParam => CryptGetHashParam as *const (),
        ExtendedWin32Api::CryptGetProvParam => CryptGetProvParam as *const (),
        ExtendedWin32Api::CryptGetUserKey => CryptGetUserKey as *const (),
        ExtendedWin32Api::CryptHashData => CryptHashData as *const (),
        ExtendedWin32Api::CryptImportKey => CryptImportKey as *const (),
        ExtendedWin32Api::CryptReleaseContext => CryptReleaseContext as *const (),
        ExtendedWin32Api::CryptSetHashParam => CryptSetHashParam as *const (),
        ExtendedWin32Api::CryptSignHashW => CryptSignHashW as *const (),
        ExtendedWin32Api::DeregisterEventSource => DeregisterEventSource as *const (),
        ExtendedWin32Api::EventRegister => EventRegister as *const (),
        ExtendedWin32Api::EventSetInformation => EventSetInformation as *const (),
        ExtendedWin32Api::EventUnregister => EventUnregister as *const (),
        ExtendedWin32Api::EventWriteTransfer => EventWriteTransfer as *const (),
        ExtendedWin32Api::OpenSCManagerA => OpenSCManagerA as *const (),
        ExtendedWin32Api::OpenServiceA => OpenServiceA as *const (),
        ExtendedWin32Api::QueryServiceStatus => QueryServiceStatus as *const (),
        ExtendedWin32Api::RegEnumKeyExA => crate::win64_registry::RegEnumKeyExA as *const (),
        ExtendedWin32Api::RegGetValueA => crate::win64_registry::RegGetValueA as *const (),
        ExtendedWin32Api::RegGetValueW => crate::win64_registry::RegGetValueW as *const (),
        ExtendedWin32Api::RegQueryInfoKeyA => crate::win64_registry::RegQueryInfoKeyA as *const (),
        ExtendedWin32Api::RegisterEventSourceW => RegisterEventSourceW as *const (),
        ExtendedWin32Api::ReportEventW => ReportEventW as *const (),
        ExtendedWin32Api::StartServiceA => StartServiceA as *const (),
        ExtendedWin32Api::AccessCheck => crate::win64_security::AccessCheck as *const (),
        ExtendedWin32Api::ImpersonateSelf => ImpersonateSelf as *const (),
        ExtendedWin32Api::RevertToSelf => RevertToSelf as *const (),
        ExtendedWin32Api::GetFileSecurityW => GetFileSecurityW as *const (),
        ExtendedWin32Api::BCryptCloseAlgorithmProvider => BCryptCloseAlgorithmProvider as *const (),
        ExtendedWin32Api::BCryptCreateHash => BCryptCreateHash as *const (),
        ExtendedWin32Api::BCryptDecrypt => crate::win64_crypto::BCryptDecrypt as *const (),
        ExtendedWin32Api::BCryptDeriveKey => BCryptDeriveKey as *const (),
        ExtendedWin32Api::BCryptDestroyHash => BCryptDestroyHash as *const (),
        ExtendedWin32Api::BCryptDestroyKey => crate::win64_crypto::BCryptDestroyKey as *const (),
        ExtendedWin32Api::BCryptDestroySecret => BCryptDestroySecret as *const (),
        ExtendedWin32Api::BCryptEncrypt => crate::win64_crypto::BCryptEncrypt as *const (),
        ExtendedWin32Api::BCryptExportKey => BCryptExportKey as *const (),
        ExtendedWin32Api::BCryptFinalizeKeyPair => BCryptFinalizeKeyPair as *const (),
        ExtendedWin32Api::BCryptFinishHash => BCryptFinishHash as *const (),
        ExtendedWin32Api::BCryptGenerateKeyPair => BCryptGenerateKeyPair as *const (),
        ExtendedWin32Api::BCryptGenerateSymmetricKey => {
            crate::win64_crypto::BCryptGenerateSymmetricKey as *const ()
        }
        ExtendedWin32Api::BCryptGetProperty => BCryptGetProperty as *const (),
        ExtendedWin32Api::BCryptHashData => BCryptHashData as *const (),
        ExtendedWin32Api::BCryptImportKeyPair => BCryptImportKeyPair as *const (),
        ExtendedWin32Api::BCryptOpenAlgorithmProvider => BCryptOpenAlgorithmProvider as *const (),
        ExtendedWin32Api::BCryptSecretAgreement => BCryptSecretAgreement as *const (),
        ExtendedWin32Api::BCryptSetProperty => crate::win64_crypto::BCryptSetProperty as *const (),
        ExtendedWin32Api::BCryptSignHash => BCryptSignHash as *const (),
        ExtendedWin32Api::BCryptVerifySignature => BCryptVerifySignature as *const (),
        ExtendedWin32Api::CM_Get_DevNode_PropertyW => CM_Get_DevNode_PropertyW as *const (),
        ExtendedWin32Api::CM_Get_Device_ID_ListW => CM_Get_Device_ID_ListW as *const (),
        ExtendedWin32Api::CM_Get_Device_ID_List_SizeW => CM_Get_Device_ID_List_SizeW as *const (),
        ExtendedWin32Api::CM_Locate_DevNodeW => CM_Locate_DevNodeW as *const (),
        ExtendedWin32Api::CM_MapCrToWin32Err => CM_MapCrToWin32Err as *const (),
        ExtendedWin32Api::CertCreateCertificateChainEngine => {
            CertCreateCertificateChainEngine as *const ()
        }
        ExtendedWin32Api::CertFindCertificateInStore => CertFindCertificateInStore as *const (),
        ExtendedWin32Api::CertFindExtension => CertFindExtension as *const (),
        ExtendedWin32Api::CertFreeCertificateChainEngine => CertFreeCertificateChainEngine as *const (),
        ExtendedWin32Api::CertGetCertificateContextProperty => {
            CertGetCertificateContextProperty as *const ()
        }
        ExtendedWin32Api::CertGetEnhancedKeyUsage => CertGetEnhancedKeyUsage as *const (),
        ExtendedWin32Api::CertGetIntendedKeyUsage => CertGetIntendedKeyUsage as *const (),
        ExtendedWin32Api::CertGetNameStringA => CertGetNameStringA as *const (),
        ExtendedWin32Api::CertGetNameStringW => CertGetNameStringW as *const (),
        ExtendedWin32Api::CertCreateSelfSignCertificate => {
            CertCreateSelfSignCertificate as *const ()
        }
        ExtendedWin32Api::CertSetCertificateContextProperty => {
            CertSetCertificateContextProperty as *const ()
        }
        ExtendedWin32Api::CertStrToNameA => CertStrToNameA as *const (),
        ExtendedWin32Api::CryptBinaryToStringA => CryptBinaryToStringA as *const (),
        ExtendedWin32Api::CryptDecodeObjectEx => CryptDecodeObjectEx as *const (),
        ExtendedWin32Api::CryptEncodeObjectEx => CryptEncodeObjectEx as *const (),
        ExtendedWin32Api::CryptHashCertificate2 => CryptHashCertificate2 as *const (),
        ExtendedWin32Api::CryptProtectData => crate::win64_crypto::CryptProtectData as *const (),
        ExtendedWin32Api::CryptQueryObject => CryptQueryObject as *const (),
        ExtendedWin32Api::CryptStringToBinaryA => CryptStringToBinaryA as *const (),
        ExtendedWin32Api::CryptStringToBinaryW => CryptStringToBinaryW as *const (),
        ExtendedWin32Api::CryptUnprotectData => crate::win64_crypto::CryptUnprotectData as *const (),
        ExtendedWin32Api::PFXImportCertStore => PFXImportCertStore as *const (),
        ExtendedWin32Api::MiniDumpWriteDump => MiniDumpWriteDump as *const (),
        ExtendedWin32Api::SymCleanup => SymCleanup as *const (),
        ExtendedWin32Api::SymGetLineFromAddr64 => SymGetLineFromAddr64 as *const (),
        ExtendedWin32Api::SymGetSymFromAddr64 => SymGetSymFromAddr64 as *const (),
        ExtendedWin32Api::SymInitialize => SymInitialize as *const (),
        ExtendedWin32Api::SymSetOptions => SymSetOptions as *const (),
        ExtendedWin32Api::IcmpCreateFile => IcmpCreateFile as *const (),
        ExtendedWin32Api::IcmpSendEcho => IcmpSendEcho as *const (),
        ExtendedWin32Api::AllocConsole => AllocConsole as *const (),
        ExtendedWin32Api::AreFileApisANSI => AreFileApisANSI as *const (),
        ExtendedWin32Api::Beep => Beep as *const (),
        ExtendedWin32Api::CloseThreadpoolTimer => CloseThreadpoolTimer as *const (),
        ExtendedWin32Api::CloseThreadpoolWait => CloseThreadpoolWait as *const (),
        ExtendedWin32Api::CloseThreadpoolWork => CloseThreadpoolWork as *const (),
        ExtendedWin32Api::CompareStringEx => CompareStringEx as *const (),
        ExtendedWin32Api::ConvertFiberToThread => ConvertFiberToThread as *const (),
        ExtendedWin32Api::ConvertThreadToFiber => ConvertThreadToFiber as *const (),
        ExtendedWin32Api::CopyFileExW => CopyFileExW as *const (),
        ExtendedWin32Api::CreateDirectoryExW => create_directory_ex_w as *const (),
        ExtendedWin32Api::CreateEventExW => CreateEventExW as *const (),
        ExtendedWin32Api::CreateMutexExW => CreateMutexExW as *const (),
        ExtendedWin32Api::CreateThreadpool => CreateThreadpool as *const (),
        ExtendedWin32Api::CloseThreadpool => CloseThreadpool as *const (),
        ExtendedWin32Api::SetThreadpoolThreadMaximum => SetThreadpoolThreadMaximum as *const (),
        ExtendedWin32Api::SetThreadpoolThreadMinimum => SetThreadpoolThreadMinimum as *const (),
        ExtendedWin32Api::WaitForThreadpoolWorkCallbacks => {
            crate::win64_sync_once::WaitForThreadpoolWorkCallbacks as *const ()
        }
        ExtendedWin32Api::LocalReAlloc => LocalReAlloc as *const (),
        ExtendedWin32Api::DeleteVolumeMountPointW => DeleteVolumeMountPointW as *const (),
        ExtendedWin32Api::EnumDynamicTimeZoneInformation => {
            EnumDynamicTimeZoneInformation as *const ()
        }
        ExtendedWin32Api::GetDynamicTimeZoneInformationEffectiveYears => {
            GetDynamicTimeZoneInformationEffectiveYears as *const ()
        }
        ExtendedWin32Api::EnumerateTraceGuidsEx => EnumerateTraceGuidsEx as *const (),
        ExtendedWin32Api::EventActivityIdControl => EventActivityIdControl as *const (),
        ExtendedWin32Api::EventEnabled => EventEnabled as *const (),
        ExtendedWin32Api::EventWriteEx => EventWriteEx as *const (),
        ExtendedWin32Api::EventWriteString => EventWriteString as *const (),
        ExtendedWin32Api::GetRestrictedErrorInfo => GetRestrictedErrorInfo as *const (),
        ExtendedWin32Api::RoSetErrorReportingFlags => RoSetErrorReportingFlags as *const (),
        ExtendedWin32Api::RoGetBufferMarshaler => RoGetBufferMarshaler as *const (),
        ExtendedWin32Api::PropVariantCopy => PropVariantCopy as *const (),
        ExtendedWin32Api::PathCanonicalizeW => PathCanonicalizeW as *const (),
        ExtendedWin32Api::IcmpCloseHandle => IcmpCloseHandle as *const (),
        ExtendedWin32Api::GetUserObjectInformationA => GetUserObjectInformationA as *const (),
        ExtendedWin32Api::DialogBoxParamW => DialogBoxParamW as *const (),
        ExtendedWin32Api::SendDlgItemMessageW => SendDlgItemMessageW as *const (),
        ExtendedWin32Api::SetDlgItemTextW => SetDlgItemTextW as *const (),
        ExtendedWin32Api::FreeAddrInfoExW => FreeAddrInfoExW as *const (),
        ExtendedWin32Api::GetAddrInfoExCancel => GetAddrInfoExCancel as *const (),
        ExtendedWin32Api::GetAddrInfoExW => GetAddrInfoExW as *const (),
        ExtendedWin32Api::WSAAsyncGetHostByName => WSAAsyncGetHostByName as *const (),
        ExtendedWin32Api::WSACancelAsyncRequest => WSACancelAsyncRequest as *const (),
        ExtendedWin32Api::HidP_GetButtonCaps => HidP_GetButtonCaps as *const (),
        ExtendedWin32Api::HidP_GetData => HidP_GetData as *const (),
        ExtendedWin32Api::HidP_MaxDataListLength => HidP_MaxDataListLength as *const (),
        ExtendedWin32Api::HidP_SetUsageValue => HidP_SetUsageValue as *const (),
        ExtendedWin32Api::HidP_SetUsages => HidP_SetUsages as *const (),
        ExtendedWin32Api::SafeArrayCreate => SafeArrayCreate as *const (),
        ExtendedWin32Api::GetErrorInfo => GetErrorInfo as *const (),
        ExtendedWin32Api::SetErrorInfo => SetErrorInfo as *const (),
        ExtendedWin32Api::CreateFiber => CreateFiber as *const (),
        ExtendedWin32Api::CreateHardLinkW => CreateHardLinkW as *const (),
        ExtendedWin32Api::CreateIoCompletionPort => CreateIoCompletionPort as *const (),
        ExtendedWin32Api::CreateProcessA => CreateProcessA as *const (),
        ExtendedWin32Api::CreateSemaphoreExW => CreateSemaphoreExW as *const (),
        ExtendedWin32Api::CreateSymbolicLinkW => CreateSymbolicLinkW as *const (),
        ExtendedWin32Api::CreateThreadpoolTimer => CreateThreadpoolTimer as *const (),
        ExtendedWin32Api::CreateThreadpoolWait => CreateThreadpoolWait as *const (),
        ExtendedWin32Api::CreateThreadpoolWork => CreateThreadpoolWork as *const (),
        ExtendedWin32Api::CreateWaitableTimerA => CreateWaitableTimerA as *const (),
        ExtendedWin32Api::DeleteFiber => DeleteFiber as *const (),
        ExtendedWin32Api::DisableThreadLibraryCalls => DisableThreadLibraryCalls as *const (),
        ExtendedWin32Api::ExpandEnvironmentStringsA => ExpandEnvironmentStringsA as *const (),
        ExtendedWin32Api::FindCloseChangeNotification => FindCloseChangeNotification as *const (),
        ExtendedWin32Api::FindFirstChangeNotificationA => FindFirstChangeNotificationA as *const (),
        ExtendedWin32Api::FindFirstChangeNotificationW => FindFirstChangeNotificationW as *const (),
        ExtendedWin32Api::FindFirstFileW => FindFirstFileW as *const (),
        ExtendedWin32Api::FindNextChangeNotification => FindNextChangeNotification as *const (),
        ExtendedWin32Api::FlsFree => FlsFree as *const (),
        ExtendedWin32Api::FlsGetValue | ExtendedWin32Api::FlsGetValue2 => FlsGetValue as *const (),
        ExtendedWin32Api::FlushInstructionCache => FlushInstructionCache as *const (),
        ExtendedWin32Api::FlushProcessWriteBuffers => FlushProcessWriteBuffers as *const (),
        ExtendedWin32Api::FreeEnvironmentStringsA => FreeEnvironmentStringsA as *const (),
        ExtendedWin32Api::FreeLibraryWhenCallbackReturns => FreeLibraryWhenCallbackReturns as *const (),
        ExtendedWin32Api::GetConsoleCP => GetConsoleOutputCP as *const (),
        ExtendedWin32Api::GetComputerNameExW => GetComputerNameExW as *const (),
        ExtendedWin32Api::GetCurrencyFormatEx => GetCurrencyFormatEx as *const (),
        ExtendedWin32Api::GetCurrentProcessorNumber => GetCurrentProcessorNumber as *const (),
        ExtendedWin32Api::GetDateFormatEx => GetDateFormatEx as *const (),
        ExtendedWin32Api::GetDiskFreeSpaceExW => GetDiskFreeSpaceExW as *const (),
        ExtendedWin32Api::GetDiskFreeSpaceW => GetDiskFreeSpaceW as *const (),
        ExtendedWin32Api::GetDriveTypeW => GetDriveTypeW as *const (),
        ExtendedWin32Api::GetDynamicTimeZoneInformation => GetDynamicTimeZoneInformation as *const (),
        ExtendedWin32Api::GetEnvironmentStrings => GetEnvironmentStrings as *const (),
        ExtendedWin32Api::GetFileInformationByHandle => GetFileInformationByHandle as *const (),
        ExtendedWin32Api::GetFileInformationByHandleEx => GetFileInformationByHandleEx as *const (),
        ExtendedWin32Api::GetFileTime => GetFileTime as *const (),
        ExtendedWin32Api::GetFinalPathNameByHandleW => GetFinalPathNameByHandleW as *const (),
        ExtendedWin32Api::GetGeoInfoW => GetGeoInfoW as *const (),
        ExtendedWin32Api::GetLocaleInfoA => GetLocaleInfoA as *const (),
        ExtendedWin32Api::GetLocaleInfoEx => GetLocaleInfoEx as *const (),
        ExtendedWin32Api::GetLogicalDrives => GetLogicalDrives as *const (),
        ExtendedWin32Api::GetLogicalProcessorInformation => GetLogicalProcessorInformation as *const (),
        ExtendedWin32Api::GetNumberFormatEx => GetNumberFormatEx as *const (),
        ExtendedWin32Api::GetNumberOfConsoleInputEvents => GetNumberOfConsoleInputEvents as *const (),
        ExtendedWin32Api::GetQueuedCompletionStatus => GetQueuedCompletionStatus as *const (),
        ExtendedWin32Api::GetStartupInfoA => GetStartupInfoA as *const (),
        ExtendedWin32Api::GetStringTypeA => GetStringTypeA as *const (),
        ExtendedWin32Api::GetStringTypeExA => GetStringTypeExA as *const (),
        ExtendedWin32Api::GetTimeFormatEx => GetTimeFormatEx as *const (),
        ExtendedWin32Api::GetUserGeoID => GetUserGeoID as *const (),
        ExtendedWin32Api::GetWindowsDirectoryA => GetWindowsDirectoryA as *const (),
        ExtendedWin32Api::GetWindowsDirectoryW => GetWindowsDirectoryW as *const (),
        ExtendedWin32Api::HeapCompact => HeapCompact as *const (),
        ExtendedWin32Api::HeapSetInformation => HeapSetInformation as *const (),
        ExtendedWin32Api::HeapValidate => HeapValidate as *const (),
        ExtendedWin32Api::HeapWalk => HeapWalk as *const (),
        ExtendedWin32Api::InitOnceBeginInitialize => InitOnceBeginInitialize as *const (),
        ExtendedWin32Api::InitOnceComplete => InitOnceComplete as *const (),
        ExtendedWin32Api::InterlockedFlushSList => InterlockedFlushSList as *const (),
        ExtendedWin32Api::InterlockedPopEntrySList => InterlockedPopEntrySList as *const (),
        ExtendedWin32Api::K32GetModuleFileNameExW => K32GetModuleFileNameExW as *const (),
        ExtendedWin32Api::LCIDToLocaleName => LCIDToLocaleName as *const (),
        ExtendedWin32Api::LCMapStringA => LCMapStringA as *const (),
        ExtendedWin32Api::LCMapStringEx => LCMapStringEx as *const (),
        ExtendedWin32Api::LocaleNameToLCID => LocaleNameToLCID as *const (),
        ExtendedWin32Api::LockFileEx => LockFileEx as *const (),
        ExtendedWin32Api::lstrlenW => lstrlenW as *const (),
        ExtendedWin32Api::OpenEventA => OpenEventA as *const (),
        ExtendedWin32Api::PeekConsoleInputA => PeekConsoleInputA as *const (),
        ExtendedWin32Api::PostQueuedCompletionStatus => PostQueuedCompletionStatus as *const (),
        ExtendedWin32Api::QueryFullProcessImageNameA => QueryFullProcessImageNameA as *const (),
        ExtendedWin32Api::QueueUserAPC => QueueUserAPC as *const (),
        ExtendedWin32Api::ReadConsoleA => ReadConsoleA as *const (),
        ExtendedWin32Api::ReadConsoleInputA => ReadConsoleInputA as *const (),
        ExtendedWin32Api::ReadConsoleInputW => ReadConsoleInputW as *const (),
        ExtendedWin32Api::ReadFileEx => ReadFileEx as *const (),
        ExtendedWin32Api::ResolveLocaleName => ResolveLocaleName as *const (),
        ExtendedWin32Api::RtlCaptureStackBackTrace => RtlCaptureStackBackTrace as *const (),
        ExtendedWin32Api::SetConsoleTextAttribute => SetConsoleTextAttribute as *const (),
        ExtendedWin32Api::SetConsoleTitleA => SetConsoleTitleA as *const (),
        ExtendedWin32Api::SetCurrentDirectoryW => SetCurrentDirectoryW as *const (),
        ExtendedWin32Api::SetFileInformationByHandle => SetFileInformationByHandle as *const (),
        ExtendedWin32Api::SetHandleCount => SetHandleCount as *const (),
        ExtendedWin32Api::SetLocalTime => SetLocalTime as *const (),
        ExtendedWin32Api::SetThreadpoolTimer => SetThreadpoolTimer as *const (),
        ExtendedWin32Api::SetThreadpoolWait => SetThreadpoolWait as *const (),
        ExtendedWin32Api::CancelWaitableTimer => CancelWaitableTimer as *const (),
        ExtendedWin32Api::SetWaitableTimer => SetWaitableTimer as *const (),
        ExtendedWin32Api::SubmitThreadpoolWork => SubmitThreadpoolWork as *const (),
        ExtendedWin32Api::SwitchToFiber => SwitchToFiber as *const (),
        ExtendedWin32Api::SystemTimeToTzSpecificLocalTime => SystemTimeToTzSpecificLocalTime as *const (),
        ExtendedWin32Api::TzSpecificLocalTimeToSystemTime => TzSpecificLocalTimeToSystemTime as *const (),
        ExtendedWin32Api::UnlockFileEx => UnlockFileEx as *const (),
        ExtendedWin32Api::VerifyVersionInfoA => VerifyVersionInfoA as *const (),
        ExtendedWin32Api::WaitForThreadpoolTimerCallbacks => WaitForThreadpoolTimerCallbacks as *const (),
        ExtendedWin32Api::WriteFileEx => WriteFileEx as *const (),
        ExtendedWin32Api::AcceptEx => AcceptEx as *const (),
        ExtendedWin32Api::GetAcceptExSockaddrs => GetAcceptExSockaddrs as *const (),
        ExtendedWin32Api::IdnToAscii => IdnToAscii as *const (),
        ExtendedWin32Api::RtlRunOnceExecuteOnce => RtlRunOnceExecuteOnce as *const (),
        ExtendedWin32Api::RtlUTF8ToUnicodeN => RtlUTF8ToUnicodeN as *const (),
        ExtendedWin32Api::SetupGetInfDriverStoreLocationW => SetupGetInfDriverStoreLocationW as *const (),
        ExtendedWin32Api::SHGetFolderPathW => SHGetFolderPathW as *const (),
        ExtendedWin32Api::PathRemoveFileSpecW => PathRemoveFileSpecW as *const (),
        ExtendedWin32Api::EnumDisplayDevicesA => EnumDisplayDevicesA as *const (),
        ExtendedWin32Api::GetProcessWindowStation => GetProcessWindowStation as *const (),
        ExtendedWin32Api::GetTopWindow => GetTopWindow as *const (),
        ExtendedWin32Api::GetUserObjectInformationW => GetUserObjectInformationW as *const (),
        ExtendedWin32Api::GetWindow => GetWindow as *const (),
        ExtendedWin32Api::GetWindowLongA => GetWindowLongA as *const (),
        ExtendedWin32Api::IntersectRect => IntersectRect as *const (),
        ExtendedWin32Api::IsWindowVisible => IsWindowVisible as *const (),
        ExtendedWin32Api::LoadStringA => LoadStringA as *const (),
        ExtendedWin32Api::MessageBoxIndirectA => MessageBoxIndirectA as *const (),
        ExtendedWin32Api::WaitForInputIdle => WaitForInputIdle as *const (),
        ExtendedWin32Api::InternetGetConnectedState => InternetGetConnectedState as *const (),
        ExtendedWin32Api::InternetOpenW => crate::win64_winhttp::InternetOpenW as *const (),
        ExtendedWin32Api::InternetConnectW => crate::win64_winhttp::InternetConnectW as *const (),
        ExtendedWin32Api::HttpOpenRequestW => crate::win64_winhttp::HttpOpenRequestW as *const (),
        ExtendedWin32Api::HttpAddRequestHeadersW => crate::win64_winhttp::HttpAddRequestHeadersW as *const (),
        ExtendedWin32Api::HttpSendRequestW => crate::win64_winhttp::HttpSendRequestW as *const (),
        ExtendedWin32Api::HttpQueryInfoW => crate::win64_winhttp::HttpQueryInfoW as *const (),
        ExtendedWin32Api::InternetQueryDataAvailable => crate::win64_winhttp::InternetQueryDataAvailable as *const (),
        ExtendedWin32Api::InternetReadFile => crate::win64_winhttp::InternetReadFile as *const (),
        ExtendedWin32Api::InternetCloseHandle => crate::win64_winhttp::InternetCloseHandle as *const (),
        ExtendedWin32Api::InternetCrackUrlW => crate::win64_winhttp::InternetCrackUrlW as *const (),
        ExtendedWin32Api::InternetSetOptionW => crate::win64_winhttp::InternetSetOptionW as *const (),
        ExtendedWin32Api::ldap_init => ldap_init as *const (),
        ExtendedWin32Api::ldap_memfree => ldap_memfree as *const (),
        ExtendedWin32Api::ldap_set_option => ldap_set_option as *const (),
        ExtendedWin32Api::ldap_sslinit => ldap_sslinit as *const (),
        ExtendedWin32Api::ldap_err2string => ldap_err2string as *const (),
        ExtendedWin32Api::ldap_first_entry => ldap_first_entry as *const (),
        ExtendedWin32Api::ldap_next_entry => ldap_next_entry as *const (),
        ExtendedWin32Api::ldap_get_dn => ldap_get_dn as *const (),
        ExtendedWin32Api::ber_free => ber_free as *const (),
        ExtendedWin32Api::ldap_first_attribute => ldap_first_attribute as *const (),
        ExtendedWin32Api::ldap_next_attribute => ldap_next_attribute as *const (),
        ExtendedWin32Api::ldap_get_values_len => ldap_get_values_len as *const (),
        ExtendedWin32Api::ldap_msgfree => ldap_msgfree as *const (),
        ExtendedWin32Api::ldap_bind_s => ldap_bind_s as *const (),
        ExtendedWin32Api::ldap_unbind_s => ldap_unbind_s as *const (),
        ExtendedWin32Api::ldap_search_s => ldap_search_s as *const (),
        ExtendedWin32Api::ldap_simple_bind_s => ldap_simple_bind_s as *const (),
        ExtendedWin32Api::ldap_value_free_len => ldap_value_free_len as *const (),
        ExtendedWin32Api::ldap_unbind => ldap_unbind as *const (),
        ExtendedWin32Api::ldap_bind => ldap_bind as *const (),
        ExtendedWin32Api::ldap_result => ldap_result as *const (),
        ExtendedWin32Api::ldap_search_st => ldap_search_st as *const (),
        ExtendedWin32Api::ldap_start_tls_sA => ldap_start_tls_sA as *const (),
        ExtendedWin32Api::ldap_get_option => ldap_get_option as *const (),
        ExtendedWin32Api::ldap_sasl_bind_sA => ldap_sasl_bind_sA as *const (),
        ExtendedWin32Api::AcceptSecurityContext => AcceptSecurityContext as *const (),
        ExtendedWin32Api::AcquireCredentialsHandleA => AcquireCredentialsHandleA as *const (),
        ExtendedWin32Api::ApplyControlToken => ApplyControlToken as *const (),
        ExtendedWin32Api::DecryptMessage => DecryptMessage as *const (),
        ExtendedWin32Api::DeleteSecurityContext => DeleteSecurityContext as *const (),
        ExtendedWin32Api::EncryptMessage => EncryptMessage as *const (),
        ExtendedWin32Api::FreeContextBuffer => FreeContextBuffer as *const (),
        ExtendedWin32Api::FreeCredentialsHandle => FreeCredentialsHandle as *const (),
        ExtendedWin32Api::InitializeSecurityContextA => InitializeSecurityContextA as *const (),
        ExtendedWin32Api::QueryContextAttributesA => QueryContextAttributesA as *const (),
        ExtendedWin32Api::QuerySecurityContextToken => QuerySecurityContextToken as *const (),
        ExtendedWin32Api::SetContextAttributesA => SetContextAttributesA as *const (),
        ExtendedWin32Api::TranslateNameA => TranslateNameA as *const (),
        ExtendedWin32Api::CreateTimerQueue => CreateTimerQueue as *const (),
        ExtendedWin32Api::CreateTimerQueueTimer => CreateTimerQueueTimer as *const (),
        ExtendedWin32Api::EnumSystemLocalesEx => EnumSystemLocalesEx as *const (),
        ExtendedWin32Api::InitializeSynchronizationBarrier => InitializeSynchronizationBarrier as *const (),
        ExtendedWin32Api::EnterSynchronizationBarrier => EnterSynchronizationBarrier as *const (),
        ExtendedWin32Api::MapViewOfFileEx => MapViewOfFileEx as *const (),
        ExtendedWin32Api::OpenFileMappingA => OpenFileMappingA as *const (),
        ExtendedWin32Api::RemoveDirectoryA => RemoveDirectoryA as *const (),
        ExtendedWin32Api::GetShortPathNameA => GetShortPathNameA as *const (),
        ExtendedWin32Api::CreateHardLinkA => CreateHardLinkA as *const (),
        ExtendedWin32Api::VirtualLock => VirtualLock as *const (),
        ExtendedWin32Api::VirtualUnlock => VirtualUnlock as *const (),
        ExtendedWin32Api::VirtualAllocEx => VirtualAllocEx as *const (),
        ExtendedWin32Api::VirtualFreeEx => VirtualFreeEx as *const (),
        ExtendedWin32Api::VirtualProtectEx => VirtualProtectEx as *const (),
        ExtendedWin32Api::VirtualQueryEx => VirtualQueryEx as *const (),
        ExtendedWin32Api::CreateFiberEx => CreateFiberEx as *const (),
        ExtendedWin32Api::RtlDeleteFunctionTable => RtlDeleteFunctionTable as *const (),
        ExtendedWin32Api::RtlAddFunctionTable => RtlAddFunctionTable as *const (),
        ExtendedWin32Api::GetSystemTimeAdjustment => GetSystemTimeAdjustment as *const (),
        ExtendedWin32Api::GetThreadLocale => GetThreadLocale as *const (),
        ExtendedWin32Api::IsDBCSLeadByteEx => IsDBCSLeadByteEx as *const (),
        ExtendedWin32Api::EnumSystemLocalesA => EnumSystemLocalesA as *const (),
        ExtendedWin32Api::GetNLSVersionEx => GetNLSVersionEx as *const (),
        ExtendedWin32Api::DisconnectNamedPipe => DisconnectNamedPipe as *const (),
        ExtendedWin32Api::CallNamedPipeA => CallNamedPipeA as *const (),
        ExtendedWin32Api::EnumResourceLanguagesA => EnumResourceLanguagesA as *const (),
        ExtendedWin32Api::SetSystemTime => SetSystemTime as *const (),
        ExtendedWin32Api::AddAccessAllowedAceEx => crate::win64_security::AddAccessAllowedAceEx as *const (),
        ExtendedWin32Api::AddAce => crate::win64_security::AddAce as *const (),
        ExtendedWin32Api::CheckTokenMembership => crate::win64_security::CheckTokenMembership as *const (),
        ExtendedWin32Api::CreateProcessAsUserA => CreateProcessAsUserA as *const (),
        ExtendedWin32Api::CreateRestrictedToken => crate::win64_security::CreateRestrictedToken as *const (),
        ExtendedWin32Api::GetAce => GetAce as *const (),
        ExtendedWin32Api::GetAclInformation => GetAclInformation as *const (),
        ExtendedWin32Api::LookupAccountSidA => LookupAccountSidA as *const (),
        ExtendedWin32Api::RegisterEventSourceA => RegisterEventSourceA as *const (),
        ExtendedWin32Api::ReportEventA => ReportEventA as *const (),
        ExtendedWin32Api::SetTokenInformation => crate::win64_security::SetTokenInformation as *const (),
        ExtendedWin32Api::getservbyname => crate::win64_winsock::getservbyname as *const (),
        ExtendedWin32Api::getservbyport => crate::win64_winsock::getservbyport as *const (),
        ExtendedWin32Api::WSACreateEvent => crate::win64_winsock::WSACreateEvent as *const (),
        ExtendedWin32Api::WSACloseEvent => crate::win64_winsock::WSACloseEvent as *const (),
        ExtendedWin32Api::WSAEventSelect => crate::win64_winsock::WSAEventSelect as *const (),
        ExtendedWin32Api::WSAEnumNetworkEvents => crate::win64_winsock::WSAEnumNetworkEvents as *const (),
        ExtendedWin32Api::WSAConnect => crate::win64_winsock::WSAConnect as *const (),
        ExtendedWin32Api::WSAAccept => crate::win64_winsock::WSAAccept as *const (),
        ExtendedWin32Api::WSADuplicateSocketA => crate::win64_winsock::WSADuplicateSocketA as *const (),
        ExtendedWin32Api::WSASetLastError => crate::win64_winsock::WSASetLastError as *const (),
        ExtendedWin32Api::gethostname => crate::win64_winsock::gethostname as *const (),
        ExtendedWin32Api::WSAAddressToStringW => crate::win64_winsock::WSAAddressToStringW as *const (),
        ExtendedWin32Api::WSAIoctl => crate::win64_winsock::WSAIoctl as *const (),
        ExtendedWin32Api::WSARecv => crate::win64_winsock::WSARecv as *const (),
        ExtendedWin32Api::WSASend => crate::win64_winsock::WSASend as *const (),
        ExtendedWin32Api::WSASendDisconnect => crate::win64_winsock::WSASendDisconnect as *const (),
        ExtendedWin32Api::WSAStringToAddressW => crate::win64_winsock::WSAStringToAddressW as *const (),
        ExtendedWin32Api::freeaddrinfo => crate::win64_winsock::freeaddrinfo as *const (),
        ExtendedWin32Api::getaddrinfo => crate::win64_winsock::getaddrinfo as *const (),
        ExtendedWin32Api::getnameinfo => crate::win64_winsock::getnameinfo as *const (),
        ExtendedWin32Api::CancelIo => CancelIo as *const (),
        ExtendedWin32Api::CancelIoEx => CancelIoEx as *const (),
        ExtendedWin32Api::CopyFileW => CopyFileW as *const (),
        ExtendedWin32Api::CreateEventExA => CreateEventExA as *const (),
        ExtendedWin32Api::CreatePipe => CreatePipe as *const (),
        ExtendedWin32Api::CreateProcessW => CreateProcessW as *const (),
        ExtendedWin32Api::CreateToolhelp32Snapshot => CreateToolhelp32Snapshot as *const (),
        ExtendedWin32Api::EnumSystemLocalesW => EnumSystemLocalesW as *const (),
        ExtendedWin32Api::FileTimeToLocalFileTime => FileTimeToLocalFileTime as *const (),
        ExtendedWin32Api::FileTimeToSystemTime => FileTimeToSystemTime as *const (),
        ExtendedWin32Api::FindFirstFileExW => FindFirstFileExW as *const (),
        ExtendedWin32Api::FindNextFileW => FindNextFileW as *const (),
        ExtendedWin32Api::FlsAlloc => FlsAlloc as *const (),
        ExtendedWin32Api::FlsSetValue => FlsSetValue as *const (),
        ExtendedWin32Api::FreeEnvironmentStringsW => FreeEnvironmentStringsW as *const (),
        ExtendedWin32Api::GetConsoleOutputCP => GetConsoleOutputCP as *const (),
        ExtendedWin32Api::GetConsoleWindow => GetConsoleWindow as *const (),
        ExtendedWin32Api::GetDateFormatW => GetDateFormatW as *const (),
        ExtendedWin32Api::GetEnvironmentStringsW => GetEnvironmentStringsW as *const (),
        ExtendedWin32Api::GetErrorMode => GetErrorMode as *const (),
        ExtendedWin32Api::GetExitCodeProcess => GetExitCodeProcess as *const (),
        ExtendedWin32Api::GetFileAttributesExW => GetFileAttributesExW as *const (),
        ExtendedWin32Api::GetFinalPathNameByHandleA => GetFinalPathNameByHandleA as *const (),
        ExtendedWin32Api::GetLocalTime => GetSystemTime as *const (),
        ExtendedWin32Api::GetLocaleInfoW => GetLocaleInfoW as *const (),
        ExtendedWin32Api::GetLogicalProcessorInformationEx => {
            GetLogicalProcessorInformationEx as *const ()
        }
        ExtendedWin32Api::GetOEMCP => GetOEMCP as *const (),
        ExtendedWin32Api::GetOverlappedResult => GetOverlappedResult as *const (),
        ExtendedWin32Api::GetOverlappedResultEx => GetOverlappedResultEx as *const (),
        ExtendedWin32Api::GetPhysicallyInstalledSystemMemory => {
            GetPhysicallyInstalledSystemMemory as *const ()
        }
        ExtendedWin32Api::GetProcessId => GetProcessId as *const (),
        ExtendedWin32Api::GetSystemCpuSetInformation => GetSystemCpuSetInformation as *const (),
        ExtendedWin32Api::GetSystemTime => GetSystemTime as *const (),
        ExtendedWin32Api::GetTempPathA => GetTempPathA as *const (),
        ExtendedWin32Api::GetThreadUILanguage => GetThreadUILanguage as *const (),
        ExtendedWin32Api::GetTimeFormatW => GetTimeFormatW as *const (),
        ExtendedWin32Api::GetTimeZoneInformation => GetTimeZoneInformation as *const (),
        ExtendedWin32Api::GetUserDefaultLCID => GetUserDefaultLCID as *const (),
        ExtendedWin32Api::GetUserDefaultLocaleName => GetUserDefaultLocaleName as *const (),
        ExtendedWin32Api::GlobalAlloc => LocalAlloc as *const (),
        ExtendedWin32Api::GlobalFree => GlobalFree as *const (),
        ExtendedWin32Api::GlobalLock => GlobalLock as *const (),
        ExtendedWin32Api::GlobalMemoryStatus => GlobalMemoryStatus as *const (),
        ExtendedWin32Api::GlobalUnlock => GlobalUnlock as *const (),
        ExtendedWin32Api::HeapQueryInformation => HeapQueryInformation as *const (),
        ExtendedWin32Api::InitializeSListHead => InitializeSListHead as *const (),
        ExtendedWin32Api::InterlockedPushEntrySList => InterlockedPushEntrySList as *const (),
        ExtendedWin32Api::IsValidLocale => IsValidLocale as *const (),
        ExtendedWin32Api::K32EnumProcessModules => K32EnumProcessModules as *const (),
        ExtendedWin32Api::K32EnumProcesses => K32EnumProcesses as *const (),
        ExtendedWin32Api::K32GetModuleBaseNameA => K32GetModuleBaseNameA as *const (),
        ExtendedWin32Api::K32GetModuleBaseNameW => K32GetModuleBaseNameW as *const (),
        ExtendedWin32Api::K32GetModuleFileNameExA => K32GetModuleFileNameExA as *const (),
        ExtendedWin32Api::K32GetModuleInformation => K32GetModuleInformation as *const (),
        ExtendedWin32Api::K32GetPerformanceInfo | ExtendedWin32Api::GetPerformanceInfo => {
            K32GetPerformanceInfo as *const ()
        }
        ExtendedWin32Api::K32GetProcessMemoryInfo => K32GetProcessMemoryInfo as *const (),
        ExtendedWin32Api::AppPolicyGetProcessTerminationMethod => {
            AppPolicyGetProcessTerminationMethod as *const ()
        }
        ExtendedWin32Api::GetProductInfo => GetProductInfo as *const (),
        ExtendedWin32Api::GetThreadDescription => GetThreadDescription as *const (),
        ExtendedWin32Api::IsWow64Process => IsWow64Process as *const (),
        ExtendedWin32Api::IsWow64Process2 => IsWow64Process2 as *const (),
        ExtendedWin32Api::SetSearchPathMode => SetSearchPathMode as *const (),
        ExtendedWin32Api::LocalAlloc => LocalAlloc as *const (),
        ExtendedWin32Api::MoveFileExW => move_file_ex_w as *const (),
        ExtendedWin32Api::OpenFileMappingW => OpenFileMappingW as *const (),
        ExtendedWin32Api::OpenThread => OpenThread as *const (),
        ExtendedWin32Api::PeekNamedPipe => PeekNamedPipe as *const (),
        ExtendedWin32Api::RaiseFailFastException => RaiseFailFastException as *const (),
        ExtendedWin32Api::ReadConsoleW => ReadConsoleW as *const (),
        ExtendedWin32Api::ReadProcessMemory => ReadProcessMemory as *const (),
        ExtendedWin32Api::RemoveDirectoryW => RemoveDirectoryW as *const (),
        ExtendedWin32Api::RtlPcToFileHeader => RtlPcToFileHeader as *const (),
        ExtendedWin32Api::SetConsoleCtrlHandler => SetConsoleCtrlHandler as *const (),
        ExtendedWin32Api::SetEnvironmentVariableW => SetEnvironmentVariableW as *const (),
        ExtendedWin32Api::SetErrorMode => SetErrorMode as *const (),
        ExtendedWin32Api::SetFileAttributesW => SetFileAttributesW as *const (),
        ExtendedWin32Api::SetFileTime => SetFileTime as *const (),
        ExtendedWin32Api::SetHandleInformation => SetHandleInformation as *const (),
        ExtendedWin32Api::SetStdHandle => SetStdHandle as *const (),
        ExtendedWin32Api::SetThreadAffinityMask => SetThreadAffinityMask as *const (),
        ExtendedWin32Api::SetThreadIdealProcessor => SetThreadIdealProcessor as *const (),
        ExtendedWin32Api::SetThreadInformation => SetThreadInformation as *const (),
        ExtendedWin32Api::SetThreadSelectedCpuSets => SetThreadSelectedCpuSets as *const (),
        ExtendedWin32Api::SetThreadStackGuarantee => SetThreadStackGuarantee as *const (),
        ExtendedWin32Api::SleepEx => SleepEx as *const (),
        ExtendedWin32Api::SystemTimeToFileTime => SystemTimeToFileTime as *const (),
        ExtendedWin32Api::TerminateProcess => TerminateProcess as *const (),
        ExtendedWin32Api::TerminateThread => TerminateThread as *const (),
        ExtendedWin32Api::Thread32First => Thread32First as *const (),
        ExtendedWin32Api::Thread32Next => Thread32Next as *const (),
        ExtendedWin32Api::VerSetConditionMask => VerSetConditionMask as *const (),
        ExtendedWin32Api::VerifyVersionInfoW => VerifyVersionInfoW as *const (),
        ExtendedWin32Api::WriteConsoleW => WriteConsoleW as *const (),
        ExtendedWin32Api::lstrcmpA => lstrcmpA as *const (),
        ExtendedWin32Api::BeginPaint => crate::win64_gdi::BeginPaint as *const (),
        ExtendedWin32Api::CallWindowProcW | ExtendedWin32Api::CallWindowProcA => CallWindowProcW as *const (),
        ExtendedWin32Api::CharUpperBuffW => CharUpperBuffW as *const (),
        ExtendedWin32Api::CharUpperW => CharUpperW as *const (),
        ExtendedWin32Api::CharNextW => CharNextW as *const (),
        ExtendedWin32Api::CharLowerBuffW => CharLowerBuffW as *const (),
        ExtendedWin32Api::CloseClipboard => CloseClipboard as *const (),
        ExtendedWin32Api::CopyRect => CopyRect as *const (),
        ExtendedWin32Api::DisableProcessWindowsGhosting => DisableProcessWindowsGhosting as *const (),
        ExtendedWin32Api::EmptyClipboard => EmptyClipboard as *const (),
        ExtendedWin32Api::EndPaint => crate::win64_gdi::EndPaint as *const (),
        ExtendedWin32Api::EnumDisplayDevicesW => EnumDisplayDevicesW as *const (),
        ExtendedWin32Api::EnumWindows => EnumWindows as *const (),
        ExtendedWin32Api::FillRect => crate::win64_gdi::FillRect as *const (),
        ExtendedWin32Api::GetClipboardData => GetClipboardData as *const (),
        ExtendedWin32Api::GetDesktopWindow => GetDesktopWindow as *const (),
        ExtendedWin32Api::GetKeyNameTextA => GetKeyNameTextA as *const (),
        ExtendedWin32Api::GetMessagePos => GetMessagePos as *const (),
        ExtendedWin32Api::GetParent => GetParent as *const (),
        ExtendedWin32Api::GetWindowTextA => GetWindowTextA as *const (),
        ExtendedWin32Api::GetWindowThreadProcessId => GetWindowThreadProcessId as *const (),
        ExtendedWin32Api::InvalidateRect => crate::win64_gdi::InvalidateRect as *const (),
        ExtendedWin32Api::IsClipboardFormatAvailable => IsClipboardFormatAvailable as *const (),
        ExtendedWin32Api::LoadStringW => LoadStringW as *const (),
        ExtendedWin32Api::MapVirtualKeyW => MapVirtualKeyW as *const (),
        ExtendedWin32Api::OpenClipboard => OpenClipboard as *const (),
        ExtendedWin32Api::RegisterClipboardFormatW => RegisterClipboardFormatW as *const (),
        ExtendedWin32Api::RegisterDeviceNotificationW => RegisterDeviceNotificationW as *const (),
        ExtendedWin32Api::SendMessageW => SendMessageW as *const (),
        ExtendedWin32Api::SetClipboardData => SetClipboardData as *const (),
        ExtendedWin32Api::SetForegroundWindow => SetForegroundWindow as *const (),
        ExtendedWin32Api::SystemParametersInfoW => SystemParametersInfoW as *const (),
        ExtendedWin32Api::TrackMouseEvent => TrackMouseEvent as *const (),
        ExtendedWin32Api::UnregisterDeviceNotification => UnregisterDeviceNotification as *const (),
        ExtendedWin32Api::ValidateRect => crate::win64_gdi::ValidateRect as *const (),
        ExtendedWin32Api::SHGetKnownFolderPath => SHGetKnownFolderPath as *const (),
        ExtendedWin32Api::SHGetSpecialFolderPathA => SHGetSpecialFolderPathA as *const (),
        ExtendedWin32Api::SHGetSpecialFolderPathW => SHGetSpecialFolderPathW as *const (),
        ExtendedWin32Api::ShellExecuteA => ShellExecuteA as *const (),
        ExtendedWin32Api::PathFileExistsW => PathFileExistsW as *const (),
        ExtendedWin32Api::EnumerateLoadedModules64 => EnumerateLoadedModules64 as *const (),
        ExtendedWin32Api::XInputEnable => XInputEnable as *const (),
        ExtendedWin32Api::XInputGetBatteryInformation => XInputGetBatteryInformation as *const (),
        ExtendedWin32Api::XInputGetCapabilities => XInputGetCapabilities as *const (),
        ExtendedWin32Api::XInputGetDSoundAudioDeviceGuids => XInputGetDSoundAudioDeviceGuids as *const (),
        ExtendedWin32Api::XInputGetKeystroke => XInputGetKeystroke as *const (),
        ExtendedWin32Api::XInputGetState => XInputGetState as *const (),
        ExtendedWin32Api::XInputSetState => XInputSetState as *const (),
        ExtendedWin32Api::GetUserNameA => GetUserNameA as *const (),
        ExtendedWin32Api::GetUserNameW => GetUserNameW as *const (),
        ExtendedWin32Api::CoCreateGuid => CoCreateGuid as *const (),
        ExtendedWin32Api::CoCreateInstance => CoCreateInstance as *const (),
        ExtendedWin32Api::CoInitializeEx => CoInitializeEx as *const (),
        ExtendedWin32Api::CoInitializeSecurity => CoInitializeSecurity as *const (),
        ExtendedWin32Api::CoSetProxyBlanket => CoSetProxyBlanket as *const (),
        ExtendedWin32Api::CoGetMalloc => CoGetMalloc as *const (),
        ExtendedWin32Api::CoTaskMemRealloc => CoTaskMemRealloc as *const (),
        ExtendedWin32Api::VarBstrCat => VarBstrCat as *const (),
        ExtendedWin32Api::CoTaskMemAlloc => CoTaskMemAlloc as *const (),
        ExtendedWin32Api::CoTaskMemFree => CoTaskMemFree as *const (),
        ExtendedWin32Api::CoUninitialize => CoUninitialize as *const (),
        ExtendedWin32Api::PropVariantClear => VariantClear as *const (),
        ExtendedWin32Api::RegisterDragDrop => RegisterDragDrop as *const (),
        ExtendedWin32Api::ReleaseStgMedium => ReleaseStgMedium as *const (),
        ExtendedWin32Api::StringFromGUID2 => StringFromGUID2 as *const (),
        ExtendedWin32Api::SetupDiDestroyDeviceInfoList => SetupDiDestroyDeviceInfoList as *const (),
        ExtendedWin32Api::SetupDiEnumDeviceInfo => SetupDiEnumDeviceInfo as *const (),
        ExtendedWin32Api::SetupDiGetDeviceRegistryPropertyW => {
            SetupDiGetDeviceRegistryPropertyW as *const ()
        }
        ExtendedWin32Api::NtQuerySystemInformation => NtQuerySystemInformation as *const (),
        ExtendedWin32Api::NtReadFile => NtReadFile as *const (),
        ExtendedWin32Api::NtWriteFile => NtWriteFile as *const (),
        ExtendedWin32Api::RtlGetNtVersionNumbers => RtlGetNtVersionNumbers as *const (),
        ExtendedWin32Api::RtlUnwind => rt::rtl_unwind_address() as *const (),
        ExtendedWin32Api::CallNtPowerInformation => CallNtPowerInformation as *const (),
        ExtendedWin32Api::accept => crate::win64_winsock::accept as *const (),
        ExtendedWin32Api::bind => crate::win64_winsock::bind as *const (),
        ExtendedWin32Api::closesocket => crate::win64_winsock::closesocket as *const (),
        ExtendedWin32Api::connect => crate::win64_winsock::connect as *const (),
        ExtendedWin32Api::getpeername => crate::win64_winsock::getpeername as *const (),
        ExtendedWin32Api::getsockname => crate::win64_winsock::getsockname as *const (),
        ExtendedWin32Api::getsockopt => crate::win64_winsock::getsockopt as *const (),
        ExtendedWin32Api::htonl => crate::win64_winsock::htonl as *const (),
        ExtendedWin32Api::htons => crate::win64_winsock::htons as *const (),
        ExtendedWin32Api::ioctlsocket => crate::win64_winsock::ioctlsocket as *const (),
        ExtendedWin32Api::inet_addr => crate::win64_winsock::inet_addr as *const (),
        ExtendedWin32Api::inet_ntoa => crate::win64_winsock::inet_ntoa as *const (),
        ExtendedWin32Api::listen => crate::win64_winsock::listen as *const (),
        ExtendedWin32Api::ntohl => crate::win64_winsock::ntohl as *const (),
        ExtendedWin32Api::ntohs => crate::win64_winsock::ntohs as *const (),
        ExtendedWin32Api::recv => crate::win64_winsock::recv as *const (),
        ExtendedWin32Api::recvfrom => crate::win64_winsock::recvfrom as *const (),
        ExtendedWin32Api::select => crate::win64_winsock::select as *const (),
        ExtendedWin32Api::send => crate::win64_winsock::send as *const (),
        ExtendedWin32Api::sendto => crate::win64_winsock::sendto as *const (),
        ExtendedWin32Api::setsockopt => crate::win64_winsock::setsockopt as *const (),
        ExtendedWin32Api::shutdown => crate::win64_winsock::shutdown as *const (),
        ExtendedWin32Api::socket => crate::win64_winsock::socket as *const (),
        ExtendedWin32Api::gethostbyaddr => crate::win64_winsock::gethostbyaddr as *const (),
        ExtendedWin32Api::gethostbyname => crate::win64_winsock::gethostbyname as *const (),
        ExtendedWin32Api::getprotobyname => getprotobyname as *const (),
        ExtendedWin32Api::getprotobynumber => getprotobynumber as *const (),
        ExtendedWin32Api::WSAGetLastError => crate::win64_winsock::WSAGetLastError as *const (),
        ExtendedWin32Api::WSAStartup => crate::win64_winsock::WSAStartup as *const (),
        ExtendedWin32Api::WSACleanup => crate::win64_winsock::WSACleanup as *const (),
        ExtendedWin32Api::__WSAFDIsSet => crate::win64_winsock::__WSAFDIsSet as *const (),
        ExtendedWin32Api::WSARecvFrom => crate::win64_winsock::WSARecvFrom as *const (),
        ExtendedWin32Api::WSASendTo => crate::win64_winsock::WSASendTo as *const (),
        ExtendedWin32Api::WSASocketA => crate::win64_winsock::WSASocketA as *const (),
        ExtendedWin32Api::WSASocketW => crate::win64_winsock::WSASocketW as *const (),
        ExtendedWin32Api::inet_ntop => crate::win64_winsock::inet_ntop as *const (),
        ExtendedWin32Api::inet_pton => crate::win64_winsock::inet_pton as *const (),
        ExtendedWin32Api::timeGetDevCaps => timeGetDevCaps as *const (),
        ExtendedWin32Api::HidD_FreePreparsedData => HidD_FreePreparsedData as *const (),
        ExtendedWin32Api::HidD_GetAttributes => HidD_GetAttributes as *const (),
        ExtendedWin32Api::HidD_GetFeature => HidD_GetFeature as *const (),
        ExtendedWin32Api::HidD_GetHidGuid => HidD_GetHidGuid as *const (),
        ExtendedWin32Api::HidD_GetManufacturerString => HidD_GetManufacturerString as *const (),
        ExtendedWin32Api::HidD_GetPreparsedData => HidD_GetPreparsedData as *const (),
        ExtendedWin32Api::HidD_GetProductString => HidD_GetProductString as *const (),
        ExtendedWin32Api::HidD_GetSerialNumberString => HidD_GetSerialNumberString as *const (),
        ExtendedWin32Api::HidD_SetFeature => HidD_SetFeature as *const (),
        ExtendedWin32Api::HidP_GetCaps => HidP_GetCaps as *const (),
        ExtendedWin32Api::HidP_GetValueCaps => HidP_GetValueCaps as *const (),
        ExtendedWin32Api::SysAllocStringLen => SysAllocStringLen as *const (),
        ExtendedWin32Api::SafeArrayDestroy => SafeArrayDestroy as *const (),
        ExtendedWin32Api::SafeArrayGetDim => SafeArrayGetDim as *const (),
        ExtendedWin32Api::SafeArrayGetUBound => SafeArrayGetUBound as *const (),
        ExtendedWin32Api::SafeArrayGetLBound => SafeArrayGetLBound as *const (),
        ExtendedWin32Api::SafeArrayAccessData => SafeArrayAccessData as *const (),
        ExtendedWin32Api::SafeArrayUnaccessData => SafeArrayUnaccessData as *const (),
        ExtendedWin32Api::SafeArrayPutElement => SafeArrayPutElement as *const (),
        ExtendedWin32Api::SafeArrayGetVartype => SafeArrayGetVartype as *const (),
        ExtendedWin32Api::LoadTypeLib => LoadTypeLib as *const (),
        ExtendedWin32Api::LoadRegTypeLib => LoadRegTypeLib as *const (),
        ExtendedWin32Api::VariantTimeToSystemTime => VariantTimeToSystemTime as *const (),
        ExtendedWin32Api::VarUI4FromStr => VarUI4FromStr as *const (),
        ExtendedWin32Api::VarBstrCmp => VarBstrCmp as *const (),
        ExtendedWin32Api::SafeArrayCreateVector => SafeArrayCreateVector as *const (),
        ExtendedWin32Api::GetDefaultPrinterW => GetDefaultPrinterW as *const (),
        ExtendedWin32Api::SysAllocString => SysAllocString as *const (),
        ExtendedWin32Api::SysFreeString => SysFreeString as *const (),
        ExtendedWin32Api::SysStringLen => SysStringLen as *const (),
        ExtendedWin32Api::SysAllocStringByteLen => SysAllocStringByteLen as *const (),
        ExtendedWin32Api::VariantInit => VariantInit as *const (),
        ExtendedWin32Api::VariantClear => VariantClear as *const (),
        ExtendedWin32Api::CryptMsgClose => CryptMsgClose as *const (),
        ExtendedWin32Api::CryptMsgGetParam => CryptMsgGetParam as *const (),
        ExtendedWin32Api::DwmExtendFrameIntoClientArea => DwmExtendFrameIntoClientArea as *const (),
        ExtendedWin32Api::DwmFlush => DwmFlush as *const (),
        ExtendedWin32Api::DwmGetWindowAttribute => DwmGetWindowAttribute as *const (),
        ExtendedWin32Api::DwmIsCompositionEnabled => DwmIsCompositionEnabled as *const (),
        ExtendedWin32Api::DwmSetWindowAttribute => DwmSetWindowAttribute as *const (),
        ExtendedWin32Api::GetDpiForMonitor => GetDpiForMonitor as *const (),
        ExtendedWin32Api::GetProcessDpiAwareness => GetProcessDpiAwareness as *const (),
        ExtendedWin32Api::GetScaleFactorForMonitor => GetScaleFactorForMonitor as *const (),
        ExtendedWin32Api::SetProcessDpiAwareness => SetProcessDpiAwareness as *const (),
        ExtendedWin32Api::ImmAssociateContext => ImmAssociateContext as *const (),
        ExtendedWin32Api::ImmAssociateContextEx => ImmAssociateContextEx as *const (),
        ExtendedWin32Api::ImmGetCompositionStringW => ImmGetCompositionStringW as *const (),
        ExtendedWin32Api::ImmGetContext => ImmGetContext as *const (),
        ExtendedWin32Api::ImmReleaseContext => ImmReleaseContext as *const (),
        ExtendedWin32Api::ImmSetCompositionWindow => ImmSetCompositionWindow as *const (),
        ExtendedWin32Api::CloseThemeData => CloseThemeData as *const (),
        ExtendedWin32Api::IsAppThemed => IsAppThemed as *const (),
        ExtendedWin32Api::IsThemeActive => IsThemeActive as *const (),
        ExtendedWin32Api::OpenThemeData => OpenThemeData as *const (),
        ExtendedWin32Api::SetWindowTheme => SetWindowTheme as *const (),
        ExtendedWin32Api::DXCoreCreateAdapterFactory => DXCoreCreateAdapterFactory as *const (),
        ExtendedWin32Api::WinVerifyTrust => WinVerifyTrust as *const (),
        ExtendedWin32Api::WTSEnumerateSessionsW => WTSEnumerateSessionsW as *const (),
        ExtendedWin32Api::WTSFreeMemory => WTSFreeMemory as *const (),
        ExtendedWin32Api::WTSQuerySessionInformationA => WTSQuerySessionInformationA as *const (),
        ExtendedWin32Api::WTSQuerySessionInformationW => WTSQuerySessionInformationW as *const (),
        ExtendedWin32Api::WTSRegisterSessionNotification => WTSRegisterSessionNotification as *const (),
        ExtendedWin32Api::WTSUnRegisterSessionNotification => WTSUnRegisterSessionNotification as *const (),
        ExtendedWin32Api::AvRevertMmThreadCharacteristics => AvRevertMmThreadCharacteristics as *const (),
        ExtendedWin32Api::AvSetMmThreadCharacteristicsA => AvSetMmThreadCharacteristicsA as *const (),
        ExtendedWin32Api::AvSetMmThreadCharacteristicsW => AvSetMmThreadCharacteristicsW as *const (),
        ExtendedWin32Api::AvSetMmThreadPriority => AvSetMmThreadPriority as *const (),
        ExtendedWin32Api::ProcessPrng => ProcessPrng as *const (),
        other => match crate::win64_shell_net::resolve(other) {
            Some(ptr) => ptr,
            None => unreachable!("unhandled ExtendedWin32Api variant: {other:?}"),
        },
    };
    handler as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_udp_pingpong_uses_win64_socket_layouts() {
        let mut ai = 0u64;
        assert_eq!(getaddrinfo(c"localhost".as_ptr() as u64, c"0".as_ptr() as u64, 0, &raw mut ai as u64), 0);
        let address = get::<u64>(ai + 32).unwrap();
        assert_eq!(get::<u64>(ai + 16), Some(16));
        assert_eq!(get::<[i32; 4]>(ai), Some([0, 2, 2, 17]));
        let listener = socket(2, 2, 17);
        let sender = WSASocketW(2, 2, 17, 0, 0, 0);
        assert_ne!(listener, u64::MAX);
        assert_ne!(sender, listener);
        assert_eq!(bind(listener, address, 16), 0);
        freeaddrinfo(ai);
        assert!(with_sockets(|t| !t.addresses.contains_key(&ai)));

        let mut local = [0u8; 16];
        let mut size = 16;
        let local_ptr = local.as_mut_ptr() as u64;
        let size_ptr = &raw mut size as u64;
        assert_eq!(getsockname(listener, local_ptr, size_ptr), 0);
        assert_eq!(size, 16);
        assert!(u16::from_be_bytes([local[2], local[3]]) >= 49152);
        assert_eq!(local[4..8], [127, 0, 0, 1]);
        let mut available = 1u32;
        let arg = &raw mut available as u64;
        assert_eq!(ioctlsocket(listener, 0x8004667eu32 as i32, arg), 0);
        let mut buffer = [0u8; 4];
        let buf = buffer.as_mut_ptr() as u64;
        assert_eq!(recv(listener, buf, 4, 0), -1);
        assert_eq!(sendto(sender, b"PING".as_ptr() as u64, 4, 0, local_ptr, 16), 4);
        assert_eq!(ioctlsocket(listener, 0x4004667f, arg), 0);
        assert_eq!(available, 4);
        let mut read = [2u64, sender, listener];
        let read_ptr = read.as_mut_ptr() as u64;
        let poll = [0i32; 2];
        assert_eq!(select(0, read_ptr, 0, 0, poll.as_ptr() as u64), 1);
        assert_eq!(&read[..2], &[1, listener]);
        assert_eq!(__WSAFDIsSet(listener, read_ptr), 1);
        let mut source = [0u8; 16];
        let src = source.as_mut_ptr() as u64;
        assert_eq!(recvfrom(listener, buf, 4, 0, src, size_ptr), 4);
        assert_eq!(buffer, *b"PING");
        assert_eq!(select(0, read_ptr, 0, 0, poll.as_ptr() as u64), 0);
        assert_eq!(connect(listener, src, 16), 0);
        assert_eq!(send(listener, b"PONG".as_ptr() as u64, 4, 0), 4);
        assert_eq!(recv(sender, buf, 4, 0), 4);
        assert_eq!(buffer, *b"PONG");
        assert_eq!(closesocket(listener), 0);
        assert_eq!(closesocket(sender), 0);
    }

    #[test]
    fn numeric_locale_and_sort_key_use_their_abi_buffer_units() {
        let mut number = u32::MAX;
        let ptr = &raw mut number as u64;
        assert_eq!(GetLocaleInfoW(0x409, 0x20001004, 0, 0), 2);
        assert_eq!(GetLocaleInfoW(0x409, 0x20001004, ptr, 1), 0);
        assert_eq!(number, u32::MAX);
        assert_eq!(GetLocaleInfoW(0x409, 0x20001004, ptr, 2), 2);
        assert_eq!(number, 1252);

        let text = [65u16, 233, 0];
        let src = text.as_ptr() as u64;
        let key = |dst, cap| LCMapStringEx(0, 0x401, src, -1, dst, cap, 0, 0, 0);
        let required = key(0, 0) as usize;
        assert!(required > 1);
        let mut bytes = vec![0xccu8; required + 1];
        let dst = bytes.as_mut_ptr() as u64;
        assert_eq!(key(dst, required as i32 - 1), 0);
        assert!(bytes.iter().all(|&b| b == 0xcc));
        assert_eq!(key(dst, required as i32), required as u32);
        assert!(bytes[..required-1].iter().all(|&b| b != 0));
        assert_eq!(&bytes[required-1..], &[0, 0xcc]);
    }

    #[test]
    fn slist_returns_the_previous_head_and_flushes_the_remaining_chain() {
        #[repr(align(16))]
        struct Aligned([u64; 2]);
        let mut header = Aligned([u64::MAX; 2]);
        let mut first = Aligned([0; 2]);
        let mut second = Aligned([0; 2]);
        let head = header.0.as_mut_ptr() as u64;
        let a = first.0.as_mut_ptr() as u64;
        let b = second.0.as_mut_ptr() as u64;
        InitializeSListHead(head);
        assert_eq!(InterlockedPopEntrySList(head), 0);
        assert_eq!(InterlockedPushEntrySList(head, a), 0);
        assert_eq!(InterlockedPushEntrySList(head, b), a);
        assert_eq!(second.0[0], a);
        assert_eq!(header.0[0] as u16, 2);
        assert_eq!(InterlockedPopEntrySList(head), b);
        assert_eq!(InterlockedFlushSList(head), a);
        assert_eq!(header.0[0] as u16, 0);
        assert_eq!(InterlockedFlushSList(head), 0);
    }

    #[test]
    fn freeing_fls_invalidates_the_slot_and_clears_its_value_before_reuse() {
        let slot = FlsAlloc(0);
        assert_ne!(slot, u32::MAX);
        assert_eq!(FlsGetValue(slot), 0);
        assert_eq!(FlsSetValue(slot, 0x1234), 1);
        assert_eq!(FlsGetValue(slot), 0x1234);
        assert_eq!(FlsFree(slot), 1);
        assert_eq!(FlsSetValue(slot, 1), 0);
        assert_eq!(FlsFree(slot), 0);
        assert_eq!(FlsAlloc(0), slot);
        assert_eq!(FlsGetValue(slot), 0);
        assert_eq!(FlsFree(slot), 1);
    }

    #[test]
    fn removing_utf16_file_spec_preserves_drive_root_and_surrogate_pairs() {
        for (path, expected, changed) in [
            (r"C:\🎮\game.dll", r"C:\🎮", 1),
            (r"C:\game.dll", r"C:\", 1),
            (r"C:\", r"C:\", 0),
            ("dir/game.dll", "dir", 1),
            ("game.dll", "game.dll", 0),
        ] {
            let mut units: Vec<_> = path.encode_utf16().chain(core::iter::once(0)).collect();
            assert_eq!(PathRemoveFileSpecW(units.as_mut_ptr() as u64), changed);
            let end = units.iter().position(|&u| u == 0).unwrap();
            assert_eq!(String::from_utf16(&units[..end]).unwrap(), expected);
        }
    }

    #[test]
    fn locale_buffers_report_utf16_lengths_and_preserve_short_destinations() {
        let mut dst = [0xfeedu16; 6];
        let address = dst.as_mut_ptr() as u64;
        assert_eq!(LCIDToLocaleName(0x409, 0, 0, 0), 6);
        assert_eq!(LCIDToLocaleName(0x409, address, 5, 0), 0);
        assert_eq!(dst, [0xfeed; 6]);
        assert_eq!(LCIDToLocaleName(0x409, address, 6, 0), 6);
        assert_eq!(LocaleNameToLCID(address, 0), 0x409);
        let mut upper = [0u16; 6];
        let out = upper.as_mut_ptr() as u64;
        assert_eq!(LCMapStringEx(0, 0x200, address, -1, out, 6, 0, 0, 0), 6);
        assert_eq!(CompareStringEx(0, 1, address, 5, out, 5, 0, 0, 0), 2);
    }

    #[test]
    fn locale_name_accepts_unaligned_utf16_input() {
        #[repr(align(2))]
        struct Buffer([u8; 13]);
        let mut bytes = Buffer([0; 13]);
        let name = bytes.0.as_mut_ptr() as u64 + 1;
        assert_eq!(write_text("en-US", name, 6), 6);
        assert_eq!(LocaleNameToLCID(name, 0), 0x409);
    }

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
