//! Additional builtin Win64 entry points used by Cyberpunk 2077.
#![allow(non_snake_case, dead_code)]
mod controls;
pub(crate) use controls::GetMenu;
use controls::*;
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
    string::{String, ToString},
    vec,
    vec::Vec,
};
use aluminos_win64::derpl_ffi::api_tables as wat;
use aluminos_win64::extended_abi::ExtendedWin32Api;
use aluminos_win64::derpl_ffi::fs_sysinfo::{self as fs, safe as wfs, WfsMeta, WfsTime};
use core::net::Ipv4Addr;
use core::sync::atomic::Ordering;

// Win64 supplies addresses in the active process's shared address space.
// ABI output structures may be packed, including FILETIME and WIN32_FIND_DATA.
pub(crate) fn put<T: Copy>(address: u64, value: T) -> bool {
    copy(address, core::slice::from_ref(&value))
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
    transfer(src.as_ptr().cast(), address as *mut u8, core::mem::size_of_val(src))
}

fn transfer(src: *const u8, dst: *mut u8, len: usize) -> bool {
    if len == 0 { return true; }
    if src.is_null() || dst.is_null() || (src as usize).checked_add(len).is_none()
        || (dst as usize).checked_add(len).is_none() {
        return false;
    }
    // Both spans are live for the ABI call, including packed and overlapping buffers.
    unsafe { core::ptr::copy(src, dst, len) };
    true
}

pub(crate) fn read_bytes(address: u64, dst: &mut [u8]) -> bool {
    transfer(address as *const u8, dst.as_mut_ptr(), dst.len())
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
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    if !copy(dst, &units) { return 0; }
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
    fs::wfs_numa_mask(count.min(u32::MAX as usize) as u32, 0).value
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
        let mut bytes = [0; 64];
        let r = wfs::wfs_memory_status(machine(), length == 64, &mut bytes);
        if r.error != 0 { return [0; 7]; }
        core::array::from_fn(|i| u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap()))
    })
}

pub(crate) fn system_info(dst: u64) {
    fixed::<48>(dst, |out| wfs::wfs_system_info(fs::WfsMachine {
        cpus: cpu_count() as u32, ..fs::WfsMachine::default()
    }, out));
}

fn calendar(ticks: u64) -> Option<[u16; 8]> {
    kernel(|_| {
        let mut bytes = [0; 16];
        checked(wfs::wfs_system_time(ticks, &mut bytes)).ok()?;
        Some(core::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]])))
    })
}

fn system_date([year, month, weekday, day, hour, minute, second, millis]: [u16; 8]) -> WfsTime {
    WfsTime { year, month, weekday, day, hour, minute, second, millis }
}

fn filetime(date: [u16; 8]) -> Option<u64> {
    checked(fs::wfs_filetime(system_date(date))).ok()
}

pub(crate) fn set_affinity(thread: u64, group: u16, mask: u64) -> u64 {
    kernel(|_| {
        let key = if thread == u64::MAX - 1 { u64::from(rt::tid()) } else { thread };
        let pid = rt::pid();
        let n = cpu_count();
        let r = fs::wfs_affinity(pid, key, group.into(), n as u32, mask, true);
        if r.error != 0 { return 0; }
        let active = cpu_mask(n);
        if rt::affinity(key, mask & active, active) == 0 {
            fs::wfs_affinity(pid, key, group.into(), n as u32, r.value, true);
            return 0;
        }
        r.value
    })
}
use aluminos_win64::derpl_ffi::runtime_core as core_rt;

const SLIST_SHARDS: usize = 64;
static SLIST_LOCKS: [spin::Mutex<()>; SLIST_SHARDS] =
    [const { spin::Mutex::new(()) }; SLIST_SHARDS];

fn slist_lock(head: u64) -> spin::MutexGuard<'static, ()> {
    SLIST_LOCKS[((head >> 4) as usize) & (SLIST_SHARDS - 1)].lock()
}

pub(crate) fn take_fls_callbacks_for_thread(tid: u32, teb_va: u64) -> Vec<(u64, u64)> {
    if teb_va == 0 { return Vec::new(); }
    let pid = get::<u32>(teb_va + 0x40).unwrap_or_default();
    let tid = get::<u64>(teb_va + 0x48).unwrap_or(tid.into());
    let mut callbacks = Vec::new();
    loop {
        let work = core_rt::wrc_fls_next(pid, tid);
        if work.value == 0 { break; }
        callbacks.push((work.value, work.extra));
    }
    callbacks
}

pub(crate) fn nt_record(
    dst: u64, len: usize, returned: u64, size_t: bool, pack: impl FnOnce(&mut [u8]) -> wat::WatResult,
) -> u32 {
    let mut bytes = [0; 64];
    let n = if dst == 0 { 0 } else { len.min(bytes.len()) };
    let r = pack(&mut bytes[..n]);
    if returned != 0 {
        if size_t { put(returned, r.value); } else { put(returned, r.value as u32); }
    }
    if r.error == 0 && !copy(dst, &bytes[..r.value as usize]) { return 0xc0000005; }
    r.error
}

fn make_bstr(a: u64, left: usize, b: u64, right: usize) -> u64 {
    kernel(|_| {
        let n = left + right;
        if n > u32::MAX as usize { return 0; }
        let base = rt::alloc(n + 6, false);
        if base == 0 { return 0; }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(n * 2 + 6).is_err() { rt::free(base); return 0; }
        bytes.resize(n * 2 + 6, 0);
        let (input, output) = bytes.split_at_mut(n);
        let (l, r) = input.split_at_mut(left);
        if (a != 0 && !read_bytes(a, l)) || (b != 0 && !read_bytes(b, r)) {
            rt::free(base);
            return 0;
        }
        let result = wat::wat_bstr(l, r, output);
        copy(base, output);
        base + result.aux
    })
}

fn known_folder(guid: &[u8], id: u32, out: u64) -> u32 {
    if out == 0 { return 0x80070057; }
    kernel(|_| {
        let mut bytes = [0; 520];
        let r = wat::wat_known_folder(guid, id, true, &mut bytes);
        if r.error != 0 { return r.error; }
        let data = &bytes[..r.value as usize * 2];
        let path = if guid.is_empty() { copy(out, data); out } else { alloc_copy(data) };
        if !guid.is_empty() { put(out, path); }
        if path == 0 { return 0x8007000e; }
        if let Some(name) = wide(path) {
            rt::ensure_directory(&name);
        }
        0
    })
}

pub(crate) fn display_mode(index: u32, dst: u64, wide: bool) -> u32 {
    kernel(|_| {
        let Some((w, h)) = aluminos_win64::window::display_mode_for_index(
            rt::physical_output_size(), crate::win64_runtime::primary_output_size(), index,
        ) else { return 0; };
        let mut b = [0; 220];
        let r = wat::wat_display_mode(w, h, 60, wide, &mut b);
        u32::from(r.error == 0 && copy(dst, &b[..r.value as usize]))
    })
}

fn update_slist(head: u64, op: u32, entry: u64) -> u64 {
    if head == 0 || head & 15 != 0 { return 0; }
    let _lock = slist_lock(head);
    let Some(mut words) = get::<[u64; 2]>(head) else { return 0; };
    let first = words[1] & !15;
    let link = if op == 2 && first != 0 { get::<u64>(first).unwrap_or(0) } else { entry };
    let result = wat::wat_slist(&mut words, op, link);
    if result.error != 0 { return 0; }
    if op == 1 { put(entry, result.value); }
    put(head, words);
    result.value
}

#[derive(Default)]
struct ApiState {
    arena: Vec<u64>,
    allocator: u64,
    malloc_id: u64,
}
static API_TABLES: spin::Mutex<BTreeMap<u32, ApiState>> = spin::Mutex::new(BTreeMap::new());

fn api_state<R>(call: impl FnOnce(&mut ApiState) -> R) -> R {
    kernel(|_| {
        let pid = rt::pid();
        let mut tables = API_TABLES.lock();
        let state = tables.entry(pid).or_default();
        if state.arena.is_empty() { state.arena.resize(1 + 8 * 256, 0); }
        call(state)
    })
}

pub(crate) fn with_api<R>(call: impl FnOnce(&mut [u64]) -> R) -> R {
    api_state(|state| call(&mut state.arena))
}

pub(crate) fn retire_api_thread(pid: u32, tid: u64) {
    if let Some(state) = API_TABLES.lock().get_mut(&pid) {
        wat::wat_apartment(&mut state.arena, tid, 3, 0);
        wat::wat_execution_state(&mut state.arena, tid, 0x80000000);
    }
}

pub(crate) fn retire_allocator(pid: u32) {
    if let Some(mut state) = API_TABLES.lock().remove(&pid) {
        wat::wat_retire(&mut state.arena);
    }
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
    let address = rt::alloc(size.max(1), flags & 0x40 != 0);
    if flags & 2 == 0 { return address; }
    let h = kernel(|_| wd::wwd_local(rt::pid(), 0, 0, address, size, flags).handle);
    if h == 0 { rt::free(address); }
    h
}
fn LocalReAlloc(mem: u64, size: usize, flags: u32) -> u64 {
    if mem == 0 {
        return 0;
    }
    let heap_flags = if (flags & 0x40) != 0 { 0x8 } else { 0 };
    let block = local(mem, 1);
    if block.handle == 0 { return rt::realloc(mem, size, heap_flags); }
    let p = rt::realloc(block.address, size.max(1), heap_flags | if block.locks != 0 { 0x10 } else { 0 });
    if p == 0 { return 0; }
    kernel(|_| wd::wwd_local(rt::pid(), 4, mem, p, size, flags).handle)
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
    let Some(bytes) = get::<[u8; 24]>(src) else { return 0x80070057u32 as i32; };
    let mut data = [0; 24];
    let hr = wat::wat_propvariant_copy(&bytes, &mut data);
    if copy(dst, &data) { hr as i32 } else { 0x80070057u32 as i32 }
}
fn PathCanonicalizeW(dst: u64, src: u64) -> u32 {
    u32::from(crate::win64_shell_net::path_write(dst, 260, 0, src, 2) == 0)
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
    let block = local(p, 5);
    if rt::free(if block.handle == 0 { p } else { block.address }) { 0 } else { p }
}
fn GlobalLock(p: u64) -> u64 {
    p
}
fn CoGetMalloc(context: u32, out: u64) -> u32 {
    if !put(out, 0u64) { return 0x80004003; }
    api_state(|state| {
        let result = wat::wat_malloc(&mut state.arena, context);
        if result.error != 0 { return result.error; }
        if state.allocator == 0 {
            let methods = [
                0, task_query as *const () as u64, task_addref as *const () as u64,
                task_release as *const () as u64, 0, 0, task_alloc as *const () as u64,
                task_realloc as *const () as u64, task_free as *const () as u64,
                task_size as *const () as u64, task_did_alloc as *const () as u64,
                task_minimize as *const () as u64,
            ];
            let mut object = [0u8; 80];
            let layout = wat::wat_vtable_pack(3, &methods, &mut object[8..]);
            let ptr = if layout.error == 0 { alloc_copy(&object) } else { 0 };
            if ptr == 0 {
                wat::wat_com_ref(&mut state.arena, result.value, false);
                return 0x8007000e;
            }
            put(ptr, ptr + 8);
            state.allocator = ptr;
            state.malloc_id = result.value;
        }
        put(out, state.allocator);
        0
    })
}
fn task_query(this: u64, iid: u64, out: u64) -> u32 {
    if !put(out, 0u64) { return 0x80004003; }
    let Some(id) = get::<[u8; 16]>(iid) else { return 0x80004003; };
    api_state(|state| {
        if this != state.allocator { return 0x80004003; }
        let r = wat::wat_com_query(&mut state.arena, state.malloc_id, wat::wat_guid_id(&id));
        if r.error == 0 { put(out, this); }
        r.error
    })
}
fn task_addref(this: u64) -> u32 {
    api_state(|s| if s.allocator == this { wat::wat_com_ref(&mut s.arena, s.malloc_id, true).value as u32 } else { 0 })
}
fn task_release(this: u64) -> u32 {
    api_state(|s| if s.allocator == this { wat::wat_com_ref(&mut s.arena, s.malloc_id, false).value as u32 } else { 0 })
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
    SysAllocStringByteLen(s, bytes)
}
fn SysAllocStringLen(src: u64, chars: u32) -> u64 {
    chars.checked_mul(2).map_or(0, |bytes| SysAllocStringByteLen(src, bytes))
}
fn VarBstrCat(a: u64, b: u64, out: u64) -> u32 {
    if out == 0 { return 0x80070057; }
    let result = make_bstr(a, SysStringLen(a) as usize * 2, b, SysStringLen(b) as usize * 2);
    put(out, result);
    if result == 0 { 0x8007000e } else { 0 }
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
    kernel(|_| {
        let Some(text) = wide(src) else { return 0x80070057; };
        let r = wat::wat_ui4(text.as_bytes());
        if r.error == 0 && !put(out, r.value as u32) { return 0x80070057; }
        r.error
    })
}
fn VariantTimeToSystemTime(value: f64, out: u64) -> u32 {
    let r = wat::wat_ole_date(value.to_bits());
    u32::from(r.error == 0 && calendar(r.value).is_some_and(|date| put(out, date)))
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
    make_bstr(s, len as usize, 0, 0)
}
fn VariantInit(p: u64) {
    let mut data = [0; 24];
    wat::wat_variant(0, 0, 0, &mut data);
    copy(p, &data);
}
fn VariantClear(p: u64) -> u32 {
    let Some(mut data) = get::<[u8; 24]>(p) else { return 0x80070057; };
    let r = wat::wat_variant_clear(&mut data);
    copy(p, &data);
    if r.aux == 0 { return r.error; }
    match r.value {
        1 => SysFreeString(r.aux),
        2 => {
            let Some(release) = get::<u64>(r.aux).filter(|v| *v != 0)
                .and_then(|v| v.checked_add(16)).and_then(get::<u64>) else { return 0x80070057; };
            kernel(|teb| callback(release, [r.aux], teb));
        }
        3 => CoTaskMemFree(r.aux),
        _ => {}
    }
    r.error
}
fn GetLogicalProcessorInformationEx(relation: u32, buf: u64, length: u64) -> u32 {
    let Some(cap) = get::<u32>(length) else { return fail(87) };
    kernel(|_| {
        let n = cpu_count();
        let ranks: Vec<_> = (0..n).flat_map(|i| [
            (crate::arch::runtime::cpu_performance_rank(i) >> 8) as u8,
            crate::arch::runtime::cpu_performance_tier(i),
        ]).collect();
        sized_record(buf, cap, length, |out| {
            let r = wat::wat_logical_processors(n as u32, relation, true, &ranks, out);
            fs::WfsResult { value: r.value, error: r.error, ..Default::default() }
        })
    })
}
fn GetSystemCpuSetInformation(buf: u64, size: u32, length: u64, _process: u64, _flags: u32) -> u32 {
    sized_record(buf, size, length, |out| wfs::wfs_cpu_sets(cpu_count() as u32, out))
}
fn SetThreadAffinityMask(thread: u64, mask: u64) -> u64 {
    if mask & !cpu_mask(cpu_count()) != 0 { return 0; }
    set_affinity(thread, 0, mask)
}
fn SleepEx(ms: u32, _alert: u32) -> u32 {
    if _alert != 0 {
        let result = alertable_wait(ms, |slice| {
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
    let r = kernel(|_| core_rt::wrc_slot_alloc(rt::pid(), true, proc));
    if r.error != 0 { fail(r.error); u32::MAX } else { r.value as u32 }
}
fn FlsSetValue(slot: u32, value: u64) -> i32 {
    let r = kernel(|_| core_rt::wrc_slot_set(rt::pid(), rt::full_tid(), slot, true, value));
    if r.error == 0 { 1 } else { fail(r.error) as i32 }
}
fn FlsGetValue(slot: u32) -> u64 {
    let r = kernel(|_| core_rt::wrc_slot_get(rt::pid(), rt::full_tid(), slot, true));
    rt::error(r.error);
    r.value
}
fn FlsFree(slot: u32) -> i32 {
    kernel(|teb| {
        let pid = rt::pid();
        let r = core_rt::wrc_slot_free(pid, slot, true);
        if r.error != 0 { return fail(r.error) as i32; }
        loop {
            let item = core_rt::wrc_fls_take(pid);
            if item.value == 0 { break; }
            callback(item.value, [item.extra, 0, 0, 0], teb);
        }
        1
    })
}
fn InterlockedPopEntrySList(head: u64) -> u64 { update_slist(head, 2, 0) }
fn InterlockedFlushSList(head: u64) -> u64 { update_slist(head, 3, 0) }
fn InitializeSListHead(head: u64) { update_slist(head, 0, 0); }
fn InterlockedPushEntrySList(head: u64, entry: u64) -> u64 { update_slist(head, 1, entry) }
fn GetPhysicallyInstalledSystemMemory(out: u64) -> u32 {
    let kb = kernel(|_| fs::wfs_installed_memory(fs::WfsMachine {
        total: ram_bytes(), ..fs::WfsMachine::default()
    }).value);
    u32::from(put(out, kb))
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
    wat::wat_condition_mask(mut_mask, types, cond.into())
}
pub(crate) fn GetEnvironmentStringsW() -> u64 {
    environment_block(true)
}
pub(crate) fn FreeEnvironmentStringsW(p: u64) -> u32 {
    rt::free(p) as u32
}
fn SetEnvironmentVariableW(name: u64, value: u64) -> u32 {
    kernel(|_| {
        let key = wide(name).ok_or(87u32)?;
        let val = if value == 0 { None } else { Some(wide(value).ok_or(87u32)?) };
        let bytes = val.as_deref().unwrap_or_default().as_bytes();
        checked(wfs::wfs_set_variable(rt::pid(), key.as_bytes(), bytes, val.is_none()))?;
        Ok(1)
    }).unwrap_or_else(fail)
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
    let Some(bytes) = get::<[u8; 8]>(src) else { return fail(87) };
    fixed::<8>(out, |dst| wfs::wfs_local_time(&bytes, dst))
}
fn GetTimeZoneInformation(out: u64) -> u32 {
    if fixed::<172>(out, |dst| wfs::wfs_time_zone(false, dst)) != 0 { 0 } else { u32::MAX }
}
fn GetDateFormatW(_locale: u32, _flags: u32, time: u64, fmt: u64, out: u64, size: u32) -> u32 {
    format_date_time(time, fmt, out, size, false)
}
fn GetTimeFormatW(_locale: u32, _flags: u32, time: u64, fmt: u64, out: u64, size: u32) -> u32 {
    format_date_time(time, fmt, out, size, true)
}
fn timeGetDevCaps(out: u64, size: u32) -> u32 {
    let mut bytes = [0; 8];
    let r = wat::wat_timer_caps(&mut bytes[..size.min(8) as usize]);
    if r == 0 && !copy(out, &bytes) { 97 } else { r }
}
}

pub(crate) fn matches_filename(pattern: &str, name: &str) -> bool {
    wfs::wfs_match(pattern.as_bytes(), name.as_bytes()).value != 0
}

fn format_date_time(time: u64, fmt: u64, out: u64, size: u32, clock: bool) -> u32 {
    kernel(|_| {
        let date = if time == 0 { calendar(rt::clock()) } else { get(time) };
        let Some(date) = date else { return fail(87) };
        let pattern = wide(fmt).unwrap_or_default();
        let count = text_result(out, size, true, |buf| {
            wfs::wfs_date_format(system_date(date), pattern.as_bytes(), clock, true, buf)
        });
        if size != 0 && (out == 0 || count > size) { fail(122) } else { count }
    })
}

fn user_name(dst: u64, len: u64, unicode: bool) -> u32 {
    name_result(dst, len, unicode, true, |out| wfs::wfs_user_name(unicode, out))
}
pub(crate) fn find_close_address() -> u64 {
    FindClose as *const () as u64
}
/// Shared prefix of WIN32_FILE_ATTRIBUTE_DATA and both WIN32_FIND_DATA layouts.
pub(crate) fn put_file_attributes(data: u64, attr: u32, len: u64, times: [u64; 3]) {
    let [created, accessed, modified] = times;
    let meta = WfsMeta { attrs: attr, size: len, created, accessed, modified, ..WfsMeta::default() };
    fixed::<36>(data, |out| wfs::wfs_attributes(meta, out));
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
    find_next(handle, data, true)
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
    text_result(out, size, false, |buf| wfs::wfs_temp_path(false, buf))
}
fn GetFinalPathNameByHandleA(handle: u64, out: u64, size: u32, _flags: u32) -> u32 {
    final_path(handle, _flags, out, size, false)
}
fn SHGetKnownFolderPath(id: u64, _flags: u32, _token: u64, out: u64) -> u32 {
    let Some(guid) = get::<[u8; 16]>(id) else { return 0x80070057; };
    known_folder(&guid, 0, out)
}
fn SHGetSpecialFolderPathW(_hwnd: u64, out: u64, id: u32, _create: u32) -> u32 {
    u32::from(known_folder(&[], id, out) == 0)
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
    new_file: u64,
    _backup: u64,
    _flags: u32,
    _exclude: u64,
    _reserved: u64,
) -> u32 {
    let (Some(dst), Some(src)) = (ansi(replaced), ansi(new_file)) else {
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
    kernel(|_| checked(fs::wfs_error_mode(rt::pid(), false, 0)))
        .map_or_else(fail, |v| v as u32)
}
fn SetErrorMode(mode: u32) -> u32 {
    kernel(|_| checked(fs::wfs_error_mode(rt::pid(), true, mode)))
        .map_or_else(fail, |v| v as u32)
}
pub(crate) fn SendMessageW(hwnd: u64, msg: u32, w: u64, l: u64) -> i64 {
    let info = kernel(|_| wd::wwd_control_info(hwnd, 0, 0, 0, 0));
    if info.proc != 0 {
        return kernel(|teb| callback(info.proc, [hwnd, msg as u64, w, l, info.key, info.data], teb)) as i64;
    }
    DefSubclassProc(hwnd, msg, w, l)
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
    if get::<u32>(out).unwrap_or(0) < 840 { return 0; }
    let mut b = [0; 840];
    u32::from(wat::wat_display_device(index, name != 0, true, &mut b).error == 0 && copy(out, &b))
}
fn SetStdHandle(kind: u32, handle: u64) -> u32 {
    kernel(|_| if rt::set_std_handle(kind, handle) { 1 } else { fail(6) })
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
        let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let r = core_rt::wrc_console_write(rt::pid(), &bytes);
        if r.error != 0 { return fail(r.error); }
        let text = String::from_utf16_lossy(&words);
        if rt::console(handle, text.as_bytes()) == 0 {
            return 0;
        }
        put(written, len);
        1
    })
}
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
    wat::wat_guid_v4(&mut bytes);
    put(out, bytes);
    0
}
fn StringFromGUID2(id: u64, out: u64, size: i32) -> i32 {
    let Some(bytes) = get::<[u8; 16]>(id) else { return 0; };
    let mut text = [0; 78];
    let r = wat::wat_guid_string(&bytes, true, true, &mut text);
    if size < r.value as i32 || !copy(out, &text) { 0 } else { r.value as i32 }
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
    let mut guid = [0; 16];
    wat::wat_hid_guid(&mut guid);
    copy(out, &guid);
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
    if info == 0 { return fail(87); }
    if cb < 104 { return fail(122); }
    fixed::<104>(info, |out| wfs::wfs_performance_info(machine(), out))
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
    display_mode(mode_num, devmode, false)
}
fn IsWow64Process(_proc: u64, wow64_out: u64) -> u32 {
    if !put(wow64_out, fs::wfs_wow64().value as u32) { return fail(87); }
    1
}
fn IsWow64Process2(_proc: u64, proc_machine: u64, native_machine: u64) -> u32 {
    let r = fs::wfs_wow64();
    if !put(proc_machine, r.value as u16) { return fail(87); }
    put(native_machine, r.aux as u16);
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
    u32::from(put(product_type, fs::wfs_product_info().value as u32))
}
fn RtlGetNtVersionNumbers(major: u64, minor: u64, build: u64) -> u64 {
    let version = fs::wfs_version().value as u32;
    put(major, version & 255);
    put(minor, (version >> 8) & 255);
    put(build, version >> 16);
    0
}
fn NtQuerySystemInformation(class: u32, buf: u64, len: u32, ret_len: u64) -> u32 {
    kernel(|_| {
        let machine = wat::WatMachine {
            total: ram_bytes(), cpus: cpu_count() as u32, now: rt::clock(), uptime_ns: rt::now_ns(),
            arch: 9, level: 6, revision: 0x5504, features: 0,
        };
        nt_record(buf, len as usize, ret_len, false, |b| wat::wat_nt_system(machine, class, b))
    })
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

fn resource_entry(base: u64, ty: &ResKey, name: &ResKey, lang: u16) -> Option<u64> {
    find_resource_entry(base, ty, name, lang).or_else(|| {
        let (mui, len) = rt::satellite(base)?;
        let entry = find_resource_entry(mui, ty, name, lang)?;
        let end = u64::from(get::<u32>(entry)?) + u64::from(get::<u32>(entry + 4)?);
        (end <= len).then_some(entry)
    })
}

fn resource_owner(base: u64, entry: u64) -> u64 {
    if let Some((start, len)) = pe_rsrc_root(base) && entry.wrapping_sub(start) < len { return base; }
    rt::satellite(base).filter(|(mui, len)| entry.wrapping_sub(*mui) < *len).map_or(base, |v| v.0)
}

fn find_resource_entry(base: u64, ty: &ResKey, name: &ResKey, lang: u16) -> Option<u64> {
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
        if lang != 0 && get::<u16>(ent)? != lang { continue; }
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
    let entry = resource_entry(base, &ResKey::Id(6), &ResKey::Id(block_id), 0)?;
    let base = resource_owner(base, entry);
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
    FindResourceExW(hmod, ty, name, 0)
}
fn FindResourceExW(hmod: u64, ty: u64, name: u64, lang: u16) -> u64 {
    kernel(|_| {
        let Some(base) = resolve_resource_base(hmod) else {
            fail(1812);
            return 0;
        };
        let (Some(ty_key), Some(name_key)) = (parse_res_key(ty, true), parse_res_key(name, true)) else {
            fail(1813);
            return 0;
        };
        match resource_entry(base, &ty_key, &name_key, lang) {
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
        match resource_entry(base, &ty_key, &name_key, 0) {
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
        resource_owner(base, hres).wrapping_add(u64::from(rva))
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
    let r = fs::wfs_console_read(handle);
    put(count, r.value as u32);
    if r.error == 0 { 1 } else { fail(r.error) }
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
    kernel(|_| {
        let Some(path) = ansi(long_path) else { return fail(87) };
        text_result(short_path, cch, false, |out| wfs::wfs_encode(path.as_bytes(), false, out))
    })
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
    let r = fs::wfs_time_adjustment();
    put(adj, r.value as u32);
    put(inc, r.aux as u32);
    put(disabled, r.flags);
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
    kernel(|_| core_rt::wrc_console_info(rt::pid()).output_cp)
}
fn GetOEMCP() -> u32 {
    fs::wfs_console_codepage(true).value as u32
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
    fn new(endpoint: u16, ip: [u8; 4]) -> Self {
        Self { family: 2, port_be: endpoint.to_be(), ip, padding: [0; 8] }
    }

    fn local_port(ptr: u64, size: i32) -> Result<u16, i32> {
        if size < 16 { return Err(10014); }
        let addr = get::<Self>(ptr).ok_or(10014)?;
        if addr.family != 2 { return Err(10047); }
        if addr.ip[0] != 127 && addr.ip != [0; 4] { return Err(10049); }
        Ok(u16::from_be(addr.port_be))
    }

    fn write(endpoint: u16, ptr: u64, size: u64) -> Result<(), i32> {
        if ptr == 0 || get::<i32>(size).unwrap_or(0) < 16 { return Err(10014); }
        put(ptr, Self::new(endpoint, [127, 0, 0, 1]));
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

    fn bind(&mut self, handle: u64, endpoint: u16) -> Result<u16, i32> {
        let socket = self.socket(handle)?;
        if socket.bound_port.is_some() { return Err(10022); }
        let ty = socket.sock_type;
        let occupied = |endpoint| self.sockets.values().any(|s| s.sock_type == ty && s.bound_port == Some(endpoint));
        let endpoint = if endpoint == 0 {
            let start = self.next_port;
            loop {
                let candidate = self.next_port;
                self.next_port = candidate.checked_add(1).unwrap_or(49152);
                if !occupied(candidate) { break candidate; }
                if self.next_port == start { return Err(10048); }
            }
        } else {
            if occupied(endpoint) { return Err(10048); }
            endpoint
        };
        self.socket(handle)?.bound_port = Some(endpoint);
        Ok(endpoint)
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
    API_TABLES.lock().clear();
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
        let endpoint = if to == 0 { s.peer.ok_or(10039)? } else { SocketAddress::local_port(to, tolen)? };
        let src = match s.bound_port { Some(endpoint) => endpoint, None => t.bind(sock, 0)? };
        if let Some(dest) = t.sockets.values_mut().find(|s| s.sock_type == 2 && s.bound_port == Some(endpoint)) {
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
        let endpoint = if service == 0 { 0 } else {
            let Some(endpoint) = ansi(service).and_then(|s| s.parse::<u16>().ok()) else { return 10109 };
            endpoint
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
            next: 0, address: SocketAddress::new(endpoint, ip),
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
    kernel(|_| {
        let path = wide(dir).ok_or(87u32)?;
        let pid = rt::pid();
        let cookie = crate::win64_runtime::add_dll_directory(pid, &path);
        if cookie == 0 { return Err(87); }
        if let Err(e) = checked(wfs::wfs_dll_change(pid, cookie, path.as_bytes(), false)) {
            crate::win64_runtime::remove_dll_directory(pid, cookie);
            return Err(e);
        }
        Ok(cookie)
    }).unwrap_or_else(|e| u64::from(fail(e)))
}
fn RemoveDllDirectory(cookie: u64) -> i32 {
    if cookie == 0 { return fail(87) as i32; }
    kernel(|_| {
        let pid = rt::pid();
        checked(wfs::wfs_dll_change(pid, cookie, &[], true))?;
        if !crate::win64_runtime::remove_dll_directory(pid, cookie) { return Err(87); }
        Ok(1)
    }).unwrap_or_else(|e| fail(e) as i32)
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
    kernel(|_| {
        let Some(s) = wide(path) else { return 0; };
        let pos = wat::wat_path_offset(s.as_bytes(), 3, &[]);
        u32::from(pos.value != 0 && (pos.value as usize) < s.len() && put(path + pos.aux * 2, 0u16))
    })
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
    disk_space(&[sectors, bytes, free, total], false)
}
fn GetDiskFreeSpaceExW(_path: u64, available: u64, total: u64, free: u64) -> u32 {
    disk_space(&[available, total, free], true)
}
fn GetDriveTypeW(_path: u64) -> u32 {
    wfs::wfs_drive_type(&[], true).value as u32
}
fn FindFirstFileW(pattern: u64, data: u64) -> u64 { FindFirstFileExW(pattern, 0, data, 0, 0, 0) }
fn GetStartupInfoA(info: u64) {
    fixed::<104>(info, wfs::wfs_startup_info);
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
    final_path(handle, flags, out, size, true)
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
    if handle != 4096 { return fail(6); }
    let pending = kernel(|_| core_rt::wrc_console_info(rt::pid()).pending);
    if put(out, pending) { 1 } else { fail(87) }
}
fn GetDynamicTimeZoneInformation(out: u64) -> u32 {
    if fixed::<432>(out, |dst| wfs::wfs_time_zone(true, dst)) != 0 { 0 } else { u32::MAX }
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
fn console_input(handle: u64, out: u64, cap: u64, count: u64, peek: bool, ansi: bool) -> u64 {
    if handle != 4096 { return fail(6) as u64; }
    if count == 0 || out == 0 { return fail(87) as u64; }
    kernel(|_| {
        let pid = rt::pid();
        let mut n = 0u32;
        let mut event = [0; 3];
        while n < cap as u32 && core_rt::wrc_console_take(pid, peek, &mut event).value != 0 {
            let at = out + 20 * u64::from(n);
            if ansi && event[0] as u16 == 1 { event[1] &= !(0xff << 56); }
            put(at, event[0]);
            put(at + 8, event[1]);
            put(at + 16, event[2] as u32);
            n += 1;
            if peek { break; }
        }
        put(count, n);
        1
    })
}

fn xinput(index: u64, op: u32, arg: u64, dst: u64) -> u64 {
    let mut data = [0; 20];
    let r = with_api(|a| wat::wat_xinput(a, index as u32, op, arg as u32, &mut data));
    if r.error != 0 { return r.error.into(); }
    if op <= 2 && !copy(dst, &data[..r.value as usize]) { return 87; }
    0
}

pub(crate) fn setup_devices(class: u64, flags: u32) -> u64 {
    let mut hid = [0; 16];
    wat::wat_hid_guid(&mut hid);
    let mask = if flags & 4 != 0 || get::<[u8; 16]>(class) == Some(hid) { 3 } else { 0 };
    let r = with_api(|a| wat::wat_setup(a, 0, 0, mask, &mut []));
    if r.error != 0 { fail(r.error); u64::MAX } else { r.value }
}

fn setup_select(set: u64, op: u32, index: u64, out: u64) -> u64 {
    let mut bytes = [0; 32];
    let r = with_api(|a| wat::wat_setup(a, set, op, index as u32, &mut bytes));
    if r.error != 0 { return fail(r.error).into(); }
    if op != 3 && (get::<u32>(out) != Some(32) || !copy(out, &bytes)) { return fail(1784).into(); }
    1
}

pub(crate) fn setup_detail(set: u64, data: u64, dst: u64, cap: u32, required: u64, info: u64, wide: bool) -> u32 {
    if get::<u32>(data) != Some(32) { return fail(87); }
    let dev = get::<u64>(data + 24).unwrap_or_default() as u32;
    let mut bytes = [0; 256];
    let n = if dst == 0 { 0 } else { cap.min(256) as usize };
    let r = with_api(|a| wat::wat_device_detail(a, set, dev, wide, &mut bytes[..n]));
    put(required, r.value as u32);
    if r.error != 0 { return fail(r.error); }
    if get::<u32>(dst) != Some(8) { return fail(1784); }
    if info != 0 && setup_select(set, 1, u64::from(dev - 1), info) == 0 { return 0; }
    u32::from(copy(dst, &bytes[..r.value as usize]))
}

fn add_function_table(table: u64, count: u32, base: u64) -> u64 {
    if table == 0 || count == 0 { return 0; }
    kernel(|_| {
        let mut data = Vec::new();
        let size = count as usize * 12;
        if table.checked_add(size as u64).is_none() || data.try_reserve_exact(size).is_err() { return 0; }
        data.resize(size, 0);
        u64::from(read_bytes(table, &mut data) && core_rt::wrc_function_add(rt::pid(), table, base, &data).error == 0)
    })
}

pub(crate) fn convert_thread_to_fiber(param: u64, flags: u32) -> u64 {
    if flags & !1 != 0 { return fail(87) as u64; }
    kernel(|teb| {
        let id = rt::alloc(8, false);
        if id == 0 { return fail(8) as u64; }
        let r = core_rt::wrc_fiber_convert(rt::pid(), rt::full_tid(), id, param, 0);
        if r.error != 0 {
            rt::free(id);
            return fail(r.error) as u64;
        }
        put(id, param);
        put(teb + 0x20, id);
        id
    })
}

fn convert_fiber_to_thread() -> u64 {
    kernel(|teb| {
        let r = core_rt::wrc_fiber_revert(rt::pid(), rt::full_tid());
        if r.error != 0 { return fail(r.error) as u64; }
        put(teb + 0x20, 0u64);
        rt::free(r.value);
        1
    })
}

win64_fn! {
fn QueueUserAPC(func: u64, thread: u64, data: u64) -> u32 {
    match kernel(|_| rt::queue_apc(thread, func, data)) {
        Ok(()) => crate::win64_sync_once::QueueUserAPC(func, thread, data),
        Err(error) => fail(error),
    }
}
}

pub(crate) fn alertable_wait(ms: u32, mut wait: impl FnMut(u32) -> u32) -> u32 {
    let (pid, tid, start) = kernel(|_| (rt::pid(), rt::full_tid(), rt::now_ns()));
    let mut remaining = ms;
    loop {
        let mut work = kernel(|_| core_rt::wrc_apc_wait(pid, tid, true));
        if work.value != 0 {
            while work.value != 0 {
                kernel(|teb| callback(work.value, [work.extra], teb));
                work = kernel(|_| core_rt::wrc_apc_wait(pid, tid, true));
            }
            kernel(|_| core_rt::wrc_apc_wait(pid, tid, false));
            return 0xc0;
        }
        // The I/O mailbox and object waits have distinct wake sources.
        let result = crate::win64_sysinfo_fs::alertable_wait(remaining.min(10), &mut wait);
        kernel(|_| core_rt::wrc_apc_wait(pid, tid, false));
        if result != 258 || remaining == 0 { return result; }
        if ms != u32::MAX {
            let elapsed = kernel(|_| rt::now_ns()).saturating_sub(start) / 1_000_000;
            remaining = ms.saturating_sub(elapsed.min(u32::MAX as u64) as u32);
        }
    }
}

macro_rules! define_fixed_exports {
    (@value ConvertThreadToFiber, $v:expr, $param:ident) => { convert_thread_to_fiber($param, 0) };
    (@value ConvertFiberToThread, $v:expr) => { convert_fiber_to_thread() };
    (@value RtlAddFunctionTable, $v:expr, $t:ident, $n:ident, $b:ident) => { add_function_table($t, $n as u32, $b) };
    (@value RtlDeleteFunctionTable, $v:expr, $t:ident) => { kernel(|_| u64::from(core_rt::wrc_function_delete(rt::pid(), $t))) };
    (@value SetUnhandledExceptionFilter, $v:expr, $f:ident) => { kernel(|_| core_rt::wrc_seh_filter(rt::pid(), $f, true)) };
    (@value UnhandledExceptionFilter, $v:expr, $info:ident) => {{
        kernel(|teb| {
            let filter = core_rt::wrc_seh_filter(rt::pid(), 0, false);
            if filter == 0 { 0 } else { callback(filter, [$info], teb) }
        })
    }};
    (@value SetConsoleMode, $v:expr, $h:ident, $m:ident) => {{
        let r = kernel(|_| core_rt::wrc_console_mode(rt::pid(), $h, true, $m as u32, 0));
        if r.error == 0 { 1 } else { fail(r.error) as u64 }
    }};
    (@value PeekConsoleInputA, $v:expr, $h:ident, $o:ident, $n:ident, $c:ident) => { console_input($h, $o, $n, $c, true, true) };
    (@value ReadConsoleInputA, $v:expr, $h:ident, $o:ident, $n:ident, $c:ident) => { console_input($h, $o, $n, $c, false, true) };
    (@value ReadConsoleInputW, $v:expr, $h:ident, $o:ident, $n:ident, $c:ident) => { console_input($h, $o, $n, $c, false, false) };
    (@value XInputGetState, $v:expr, $i:ident, $p:ident) => { xinput($i, 0, 0, $p) };
    (@value XInputGetCapabilities, $v:expr, $i:ident, $f:ident, $p:ident) => { xinput($i, 1, $f, $p) };
    (@value XInputGetBatteryInformation, $v:expr, $i:ident, $f:ident, $p:ident) => { xinput($i, 2, $f, $p) };
    (@value XInputSetState, $v:expr, $i:ident, $p:ident) => { xinput($i, 3, get::<u32>($p).unwrap_or(0).into(), 0) };
    (@value XInputEnable, $v:expr, $on:ident) => { xinput(0, 4, $on, 0) };
    (@value XInputGetKeystroke, $v:expr, $i:ident, $f:ident, $p:ident) => { xinput($i, 5, $f, $p) };
    (@value XInputGetDSoundAudioDeviceGuids, $v:expr, $i:ident, $a:ident, $b:ident) => { xinput($i, 6, 0, 0) };
    (@value SetupDiDestroyDeviceInfoList, $v:expr, $set:ident) => { setup_select($set, 3, 0, 0) };
    (@value SetupDiEnumDeviceInfo, $v:expr, $set:ident, $i:ident, $o:ident) => { setup_select($set, 1, $i, $o) };
    (@value SetupDiEnumDeviceInterfaces, $v:expr, $set:ident, $d:ident, $g:ident, $i:ident, $o:ident) => { setup_select($set, 2, $i, $o) };
    (@value SetupDiGetDeviceInterfaceDetailW, $v:expr, $set:ident, $d:ident, $o:ident, $n:ident, $r:ident, $i:ident) => {
        setup_detail($set, $d, $o, $n as u32, $r, $i, true) as u64
    };
    (@value GetLogicalDrives, $result:expr) => { fs::wfs_drive_mask().value };
    (@value $name:ident, $result:expr $(, $arg:ident)*) => { $result };
    ($(($result:expr; $( $name:ident($($arg:ident),*) ),+ $(,)? ))*) => {
        $(win64_fn! { $(pub(crate) fn $name($($arg:u64),*) -> u64 {
            static LAST: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
            trace_fixed_call(&LAST, stringify!($name));
            define_fixed_exports!(@value $name, $result $(, $arg)*)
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
    if ptr == 0 { return None; }
    let mut bytes = Vec::new();
    let mut addr = ptr;
    let width = if unicode { 2 } else { 1 };
    for _ in 0..2048 {
        let start = bytes.len();
        for _ in 0..32768 {
            let unit = if unicode {
                let v = get::<u16>(addr)?;
                bytes.extend_from_slice(&v.to_le_bytes());
                addr = addr.checked_add(2)?;
                v
            } else {
                let v = get::<u8>(addr)?;
                bytes.push(v);
                addr = addr.checked_add(1)?;
                u16::from(v)
            };
            if unit == 0 { break; }
        }
        if bytes.len() - start == width { return child_environment(&bytes, unicode); }
    }
    None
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

// Only native addresses live here. The API catalog selects the bank and slot.
macro_rules! thunk_bank {
    (@addr rt::rtl_unwind_address) => { rt::rtl_unwind_address() };
    (@addr $($path:ident)::+) => { $($path)::+ as *const () as u64 };
    ($($($name:ident)::+),+ $(,)?) => { [$(crate::win64_extended::thunk_bank!(@addr $($name)::+)),+] };
}
pub(crate) use thunk_bank;

pub(crate) fn resolve_cp2077_symbol(api: ExtendedWin32Api) -> u64 {
    match api {
        ExtendedWin32Api::LoadIconMetric => return LoadIconMetric as *const () as u64,
        ExtendedWin32Api::LoadIconWithScaleDown => return LoadIconWithScaleDown as *const () as u64,
        ExtendedWin32Api::SetWindowSubclass => return SetWindowSubclass as *const () as u64,
        ExtendedWin32Api::DefSubclassProc => return DefSubclassProc as *const () as u64,
        _ => {}
    }
    static BANK: spin::Once<[u64; 640]> = spin::Once::new();
    let addresses = BANK.call_once(|| crate::win64_extended::thunk_bank![
        AllocConsole, AreFileApisANSI, Beep, CloseThreadpool, CloseThreadpoolTimer,
        CloseThreadpoolWait, CloseThreadpoolWork, CompareStringEx, ConvertFiberToThread,
        ConvertThreadToFiber, CopyFileExW, create_directory_ex_w, CreateEventExW, CreateFiber,
        CreateHardLinkW, CreateIoCompletionPort, CreateMutexExW, CreateProcessA,
        CreateSemaphoreExW, CreateSymbolicLinkW, CreateThreadpool, CreateThreadpoolTimer,
        CreateThreadpoolWait, CreateThreadpoolWork, CreateWaitableTimerA, DeleteFiber,
        DeleteVolumeMountPointW, LocalReAlloc, SetThreadpoolThreadMaximum,
        SetThreadpoolThreadMinimum, crate::win64_sync_once::WaitForThreadpoolWorkCallbacks,
        DisableThreadLibraryCalls, ExpandEnvironmentStringsA, FindCloseChangeNotification,
        FindFirstChangeNotificationA, FindFirstChangeNotificationW, FindFirstFileW,
        FindNextChangeNotification, FlsFree, FlsGetValue, FlushInstructionCache,
        FlushProcessWriteBuffers, FreeEnvironmentStringsA, FreeLibraryWhenCallbackReturns,
        GetConsoleOutputCP, GetComputerNameExW, GetCurrencyFormatEx, GetCurrentProcessorNumber,
        GetDateFormatEx, GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetDriveTypeW,
        GetDynamicTimeZoneInformation, GetEnvironmentStrings, GetFileInformationByHandle,
        GetFileInformationByHandleEx, GetFileTime, GetFinalPathNameByHandleW, GetGeoInfoW,
        GetLocaleInfoA, GetLocaleInfoEx, GetLogicalDrives, GetLogicalProcessorInformation,
        GetNumberFormatEx, GetNumberOfConsoleInputEvents, GetQueuedCompletionStatus,
        GetStartupInfoA, GetStringTypeA, GetStringTypeExA, GetTimeFormatEx, GetUserGeoID,
        GetWindowsDirectoryA, GetWindowsDirectoryW, HeapCompact, HeapSetInformation,
        HeapValidate, HeapWalk, InitOnceBeginInitialize, InitOnceComplete, InterlockedFlushSList,
        InterlockedPopEntrySList, K32GetModuleFileNameExW, LCIDToLocaleName, LCMapStringA,
        LCMapStringEx, LocaleNameToLCID, LockFileEx, lstrlenW, OpenEventA, PeekConsoleInputA,
        PostQueuedCompletionStatus, QueryFullProcessImageNameA, QueueUserAPC, ReadConsoleA,
        ReadConsoleInputA, ReadConsoleInputW, ReadFileEx, ResolveLocaleName,
        RtlCaptureStackBackTrace, SetConsoleTextAttribute, SetConsoleTitleA,
        SetCurrentDirectoryW, SetFileInformationByHandle, SetHandleCount, SetLocalTime,
        SetThreadpoolTimer, SetThreadpoolWait, SetWaitableTimer, CancelWaitableTimer,
        SubmitThreadpoolWork, SwitchToFiber, SystemTimeToTzSpecificLocalTime,
        TzSpecificLocalTimeToSystemTime, UnlockFileEx, VerifyVersionInfoA,
        WaitForThreadpoolTimerCallbacks, WriteFileEx, CancelIo, CancelIoEx, CopyFileW,
        CreateEventExA, CreatePipe, CreateProcessW, CreateToolhelp32Snapshot, EnumSystemLocalesW,
        FileTimeToLocalFileTime, FileTimeToSystemTime, FindFirstFileExW, FindNextFileW, FlsAlloc,
        FlsSetValue, FreeEnvironmentStringsW, GetConsoleWindow, GetDateFormatW,
        GetEnvironmentStringsW, GetErrorMode, GetExitCodeProcess, GetFileAttributesExW,
        GetFinalPathNameByHandleA, GetSystemTime, GetLocaleInfoW,
        GetLogicalProcessorInformationEx, GetOEMCP, GetOverlappedResult, GetOverlappedResultEx,
        GetPhysicallyInstalledSystemMemory, GetProcessId, GetSystemCpuSetInformation,
        GetTempPathA, GetThreadUILanguage, GetTimeFormatW, GetTimeZoneInformation,
        GetUserDefaultLCID, GetUserDefaultLocaleName, LocalAlloc, GlobalFree, GlobalLock,
        GlobalMemoryStatus, GlobalUnlock, HeapQueryInformation, InitializeSListHead,
        InterlockedPushEntrySList, IsValidLocale, K32EnumProcessModules, K32EnumProcesses,
        K32GetModuleBaseNameA, K32GetModuleBaseNameW, K32GetModuleFileNameExA,
        K32GetModuleInformation, K32GetPerformanceInfo, K32GetProcessMemoryInfo,
        AppPolicyGetProcessTerminationMethod, GetProductInfo, GetThreadDescription,
        IsWow64Process, IsWow64Process2, SetSearchPathMode, move_file_ex_w, OpenFileMappingW,
        OpenThread, PeekNamedPipe, RaiseFailFastException, ReadConsoleW, ReadProcessMemory,
        RemoveDirectoryW, RtlPcToFileHeader, SetConsoleCtrlHandler, SetEnvironmentVariableW,
        SetErrorMode, SetFileAttributesW, SetFileTime, SetHandleInformation, SetStdHandle,
        SetThreadAffinityMask, SetThreadIdealProcessor, SetThreadInformation,
        SetThreadSelectedCpuSets, SetThreadStackGuarantee, SleepEx, SystemTimeToFileTime,
        TerminateProcess, TerminateThread, Thread32First, Thread32Next, VerSetConditionMask,
        VerifyVersionInfoW, WriteConsoleW, lstrcmpA, MapViewOfFileEx, OpenFileMappingA,
        RemoveDirectoryA, GetShortPathNameA, CreateHardLinkA, VirtualLock, VirtualUnlock,
        VirtualAllocEx, VirtualFreeEx, VirtualProtectEx, VirtualQueryEx, CreateFiberEx,
        CreateTimerQueue, CreateTimerQueueTimer, EnterSynchronizationBarrier,
        RtlAddFunctionTable, RtlDeleteFunctionTable, GetSystemTimeAdjustment, GetThreadLocale,
        IsDBCSLeadByteEx, EnumSystemLocalesA, EnumSystemLocalesEx,
        InitializeSynchronizationBarrier, GetNLSVersionEx, DisconnectNamedPipe, CallNamedPipeA,
        EnumResourceLanguagesA, SetSystemTime, EnumDisplayDevicesA, GetProcessWindowStation,
        GetTopWindow, GetUserObjectInformationW, GetWindow, GetWindowLongA, IntersectRect,
        IsWindowVisible, LoadStringA, MessageBoxIndirectA, WaitForInputIdle,
        crate::win64_gdi::BeginPaint, CallWindowProcW, CharNextW, CharUpperW, CharUpperBuffW,
        CharLowerBuffW, CloseClipboard, CopyRect, DisableProcessWindowsGhosting, EmptyClipboard,
        crate::win64_gdi::EndPaint, EnumDisplayDevicesW, EnumWindows, crate::win64_gdi::FillRect,
        GetClipboardData, GetDesktopWindow, GetKeyNameTextA, GetMessagePos, GetParent,
        GetWindowTextA, GetWindowThreadProcessId, crate::win64_gdi::InvalidateRect,
        IsClipboardFormatAvailable, LoadStringW, MapVirtualKeyW, OpenClipboard,
        RegisterClipboardFormatW, RegisterDeviceNotificationW, SendMessageW, SetClipboardData,
        SetForegroundWindow, SystemParametersInfoW, TrackMouseEvent,
        UnregisterDeviceNotification, crate::win64_gdi::ValidateRect, DialogBoxParamW,
        GetUserObjectInformationA, SendDlgItemMessageW, SetDlgItemTextW, SHGetFolderPathW,
        SHGetKnownFolderPath, SHGetSpecialFolderPathA, SHGetSpecialFolderPathW, ShellExecuteA,
        PathCanonicalizeW, PathFileExistsW, PathRemoveFileSpecW, MiniDumpWriteDump, SymCleanup,
        SymGetLineFromAddr64, SymGetSymFromAddr64, SymInitialize, SymSetOptions,
        EnumerateLoadedModules64, XInputEnable, XInputGetBatteryInformation,
        XInputGetCapabilities, XInputGetDSoundAudioDeviceGuids, XInputGetKeystroke,
        XInputGetState, XInputSetState, CloseServiceHandle, ControlService, CryptAcquireContextA,
        CryptAcquireContextW, CryptCreateHash, CryptDecrypt, CryptDestroyHash, CryptDestroyKey,
        CryptEncrypt, CryptEnumProvidersW, CryptExportKey, CryptGenRandom, CryptGetHashParam,
        CryptGetProvParam, CryptGetUserKey, CryptHashData, CryptImportKey, CryptReleaseContext,
        CryptSetHashParam, CryptSignHashW, DeregisterEventSource, EnumDynamicTimeZoneInformation,
        EnumerateTraceGuidsEx, EventActivityIdControl, EventEnabled, EventRegister,
        EventSetInformation, EventUnregister, EventWriteEx, EventWriteString, EventWriteTransfer,
        GetDynamicTimeZoneInformationEffectiveYears, OpenSCManagerA, OpenServiceA,
        QueryServiceStatus, crate::win64_registry::RegEnumKeyExA,
        crate::win64_registry::RegGetValueA, crate::win64_registry::RegGetValueW,
        crate::win64_registry::RegQueryInfoKeyA, RegisterEventSourceW, ReportEventW,
        StartServiceA, crate::win64_security::AccessCheck, ImpersonateSelf, RevertToSelf,
        GetFileSecurityW, GetUserNameA, GetUserNameW,
        crate::win64_security::AddAccessAllowedAceEx, crate::win64_security::AddAce,
        crate::win64_security::CheckTokenMembership, CreateProcessAsUserA,
        crate::win64_security::CreateRestrictedToken, GetAce, GetAclInformation,
        LookupAccountSidA, RegisterEventSourceA, ReportEventA,
        crate::win64_security::SetTokenInformation, CoCreateGuid, CoCreateInstance, CoGetMalloc,
        CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CoTaskMemAlloc, CoTaskMemFree,
        CoTaskMemRealloc, CoUninitialize, VariantClear, RegisterDragDrop, ReleaseStgMedium,
        GetRestrictedErrorInfo, PropVariantCopy, RoGetBufferMarshaler, RoSetErrorReportingFlags,
        StringFromGUID2, SetupGetInfDriverStoreLocationW, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInfo, SetupDiGetDeviceRegistryPropertyW, NtQuerySystemInformation,
        NtReadFile, NtWriteFile, RtlGetNtVersionNumbers, RtlRunOnceExecuteOnce,
        RtlUTF8ToUnicodeN, rt::rtl_unwind_address, CallNtPowerInformation,
        crate::win64_winsock::WSASetLastError, crate::win64_winsock::gethostname,
        crate::win64_winsock::WSAAddressToStringW, crate::win64_winsock::WSAIoctl,
        crate::win64_winsock::WSARecv, crate::win64_winsock::WSASend,
        crate::win64_winsock::WSASendDisconnect, crate::win64_winsock::WSAStringToAddressW,
        crate::win64_winsock::freeaddrinfo, crate::win64_winsock::getaddrinfo,
        crate::win64_winsock::getnameinfo, crate::win64_winsock::accept,
        crate::win64_winsock::bind, crate::win64_winsock::closesocket,
        crate::win64_winsock::connect, crate::win64_winsock::getpeername,
        crate::win64_winsock::getsockname, crate::win64_winsock::getsockopt,
        crate::win64_winsock::htonl, crate::win64_winsock::htons,
        crate::win64_winsock::ioctlsocket, crate::win64_winsock::inet_addr,
        crate::win64_winsock::inet_ntoa, crate::win64_winsock::listen,
        crate::win64_winsock::ntohl, crate::win64_winsock::ntohs, crate::win64_winsock::recv,
        crate::win64_winsock::recvfrom, crate::win64_winsock::select, crate::win64_winsock::send,
        crate::win64_winsock::sendto, crate::win64_winsock::setsockopt,
        crate::win64_winsock::shutdown, crate::win64_winsock::socket,
        crate::win64_winsock::gethostbyaddr, crate::win64_winsock::gethostbyname, getprotobyname,
        getprotobynumber, crate::win64_winsock::WSAGetLastError, WSAAsyncGetHostByName,
        WSACancelAsyncRequest, crate::win64_winsock::WSAStartup,
        crate::win64_winsock::WSACleanup, crate::win64_winsock::__WSAFDIsSet, FreeAddrInfoExW,
        GetAddrInfoExCancel, GetAddrInfoExW, crate::win64_winsock::WSARecvFrom,
        crate::win64_winsock::WSASendTo, crate::win64_winsock::WSASocketA,
        crate::win64_winsock::WSASocketW, crate::win64_winsock::inet_ntop,
        crate::win64_winsock::inet_pton, crate::win64_winsock::getservbyname,
        crate::win64_winsock::getservbyport, crate::win64_winsock::WSACreateEvent,
        crate::win64_winsock::WSACloseEvent, crate::win64_winsock::WSAEventSelect,
        crate::win64_winsock::WSAEnumNetworkEvents, crate::win64_winsock::WSAConnect,
        crate::win64_winsock::WSAAccept, crate::win64_winsock::WSADuplicateSocketA,
        timeGetDevCaps, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature,
        HidD_GetHidGuid, HidD_GetManufacturerString, HidD_GetPreparsedData,
        HidD_GetProductString, HidD_GetSerialNumberString, HidD_SetFeature, HidP_GetButtonCaps,
        HidP_GetCaps, HidP_GetData, HidP_GetValueCaps, HidP_MaxDataListLength,
        HidP_SetUsageValue, HidP_SetUsages, SysAllocString, SysAllocStringLen, SysFreeString,
        SysStringLen, VariantInit, SafeArrayCreate, SafeArrayDestroy, SafeArrayGetDim,
        SafeArrayGetUBound, SafeArrayGetLBound, SafeArrayAccessData, SafeArrayUnaccessData,
        SafeArrayPutElement, SafeArrayGetVartype, SysAllocStringByteLen, LoadTypeLib,
        LoadRegTypeLib, VariantTimeToSystemTime, GetErrorInfo, SetErrorInfo, VarUI4FromStr,
        VarBstrCat, VarBstrCmp, SafeArrayCreateVector, BCryptCloseAlgorithmProvider,
        BCryptCreateHash, crate::win64_crypto::BCryptDecrypt, BCryptDeriveKey, BCryptDestroyHash,
        crate::win64_crypto::BCryptDestroyKey, BCryptDestroySecret,
        crate::win64_crypto::BCryptEncrypt, BCryptExportKey, BCryptFinalizeKeyPair,
        BCryptFinishHash, BCryptGenerateKeyPair, crate::win64_crypto::BCryptGenerateSymmetricKey,
        BCryptGetProperty, BCryptHashData, BCryptImportKeyPair, BCryptOpenAlgorithmProvider,
        BCryptSecretAgreement, crate::win64_crypto::BCryptSetProperty, BCryptSignHash,
        BCryptVerifySignature, ProcessPrng, CM_Get_DevNode_PropertyW, CM_Get_Device_ID_ListW,
        CM_Get_Device_ID_List_SizeW, CM_Locate_DevNodeW, CM_MapCrToWin32Err,
        CertCreateSelfSignCertificate, CertCreateCertificateChainEngine,
        CertFindCertificateInStore, CertFindExtension, CertFreeCertificateChainEngine,
        CertGetCertificateContextProperty, CertGetEnhancedKeyUsage, CertGetIntendedKeyUsage,
        CertGetNameStringA, CertGetNameStringW, CertSetCertificateContextProperty,
        CertStrToNameA, CryptBinaryToStringA, CryptDecodeObjectEx, CryptEncodeObjectEx,
        CryptHashCertificate2, CryptMsgClose, CryptMsgGetParam,
        crate::win64_crypto::CryptProtectData, CryptQueryObject, CryptStringToBinaryA,
        CryptStringToBinaryW, crate::win64_crypto::CryptUnprotectData, PFXImportCertStore,
        IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, AcceptEx, GetAcceptExSockaddrs,
        IdnToAscii, InternetGetConnectedState, crate::win64_winhttp::InternetOpenW,
        crate::win64_winhttp::InternetConnectW, crate::win64_winhttp::HttpOpenRequestW,
        crate::win64_winhttp::HttpAddRequestHeadersW, crate::win64_winhttp::HttpSendRequestW,
        crate::win64_winhttp::HttpQueryInfoW, crate::win64_winhttp::InternetQueryDataAvailable,
        crate::win64_winhttp::InternetReadFile, crate::win64_winhttp::InternetCloseHandle,
        crate::win64_winhttp::InternetCrackUrlW, crate::win64_winhttp::InternetSetOptionW,
        ldap_init, ldap_memfree, ldap_set_option, ldap_sslinit, ldap_err2string,
        ldap_first_entry, ldap_next_entry, ldap_get_dn, ber_free, ldap_first_attribute,
        ldap_next_attribute, ldap_get_values_len, ldap_msgfree, ldap_bind_s, ldap_unbind_s,
        ldap_search_s, ldap_simple_bind_s, ldap_value_free_len, ldap_unbind, ldap_bind,
        ldap_result, ldap_search_st, ldap_start_tls_sA, ldap_get_option, ldap_sasl_bind_sA,
        AcceptSecurityContext, AcquireCredentialsHandleA, ApplyControlToken, DecryptMessage,
        DeleteSecurityContext, EncryptMessage, FreeContextBuffer, FreeCredentialsHandle,
        InitializeSecurityContextA, QueryContextAttributesA, QuerySecurityContextToken,
        SetContextAttributesA, TranslateNameA, DwmExtendFrameIntoClientArea, DwmFlush,
        DwmGetWindowAttribute, DwmIsCompositionEnabled, DwmSetWindowAttribute, GetDpiForMonitor,
        GetProcessDpiAwareness, GetScaleFactorForMonitor, SetProcessDpiAwareness,
        ImmAssociateContext, ImmAssociateContextEx, ImmGetCompositionStringW, ImmGetContext,
        ImmReleaseContext, ImmSetCompositionWindow, CloseThemeData, IsAppThemed, IsThemeActive,
        OpenThemeData, SetWindowTheme, DXCoreCreateAdapterFactory, WinVerifyTrust,
        WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationA,
        WTSQuerySessionInformationW, WTSRegisterSessionNotification,
        WTSUnRegisterSessionNotification, AvRevertMmThreadCharacteristics,
        AvSetMmThreadCharacteristicsA, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
        GetDefaultPrinterW,
    ]);
    match wat::wat_route(false, api as u32).value {
        1 => wat::wat_resolve(false, api as u32, addresses, &[], &[]),
        _ => crate::win64_shell_net::resolve(api).expect("unknown Win64 API") as u64,
    }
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
    fn system_records_preserve_short_buffers_and_report_lengths() {
        let mut dst = [0xffu8; 65];
        let ptr = dst.as_mut_ptr() as u64;
        let mut len = 0u32;
        let size = &raw mut len as u64;
        assert_eq!(NtQuerySystemInformation(0, ptr, 63, size), 0xc0000004);
        assert_eq!(len, 64);
        assert_eq!(dst, [0xff; 65]);
        assert_eq!(NtQuerySystemInformation(0, ptr, 64, size), 0);
        assert_eq!(get::<u32>(ptr + 8), Some(4096));
        assert_eq!(dst[64], 0xff);
        dst.fill(0xff);
        system_info(ptr);
        assert_eq!(get::<u16>(ptr), Some(9));
        assert_eq!(get::<u32>(ptr + 32), Some(cpu_count() as u32));
        assert_eq!(dst[48], 0xff);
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

pub(crate) fn menu_titles(menu: u64, dst: &mut [u16]) -> usize {
    let Some(base) = resolve_resource_base(0) else { return 0; };
    let owner = resource_owner(base, menu);
    let Some((start, len)) = pe_rsrc_root(owner) else { return 0; };
    if menu.wrapping_sub(start) >= len.saturating_sub(15) { return 0; }
    let size = SizeofResource(owner, menu).min(65536) as usize;
    let ptr = LoadResource(owner, menu);
    if ptr < start || ptr.saturating_add(size as u64) > start + len {return 0;}
    wd::wwd_menu_titles(&controls::words(ptr, size / 2), dst)
}
