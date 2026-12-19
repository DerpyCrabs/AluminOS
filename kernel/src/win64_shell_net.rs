#![forbid(unsafe_code)]
#![allow(non_snake_case)]

//! Additional Win32/NT/Advapi32/Shlwapi/Rpcrt4/WinRT API implementations
//! required by desktop browsers (Firefox/Gecko/SpiderMonkey) and modern
//! Win64 applications.

use crate::arch::win64::win64_fn;
use crate::win64_extended::{
    ansi, copy, fail, get, kernel, put, read_bytes, wide, write_ansi, write_text,
};
use crate::win64_runtime::cp2077 as rt;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::api_tables as wat;
use aluminos_win64::derpl_ffi::winsock_net::*;
use aluminos_win64::extended_abi::ExtendedWin32Api;
use crate::win64_extended::{nt_record, with_api};

use aluminos_win64::teb::{TEB_DPI_CONTEXT, dpi_awareness, effective_dpi_context};


const POWER_BASE: u64 = 0x3700_0000;

pub(crate) fn power_operation(handle: u64, op: u32, kind: u32) -> u32 {
    if handle <= POWER_BASE || handle & 3 != 0 { return fail(6); }
    let r = with_api(|a| wat::wat_power_request(a, (handle - POWER_BASE) / 4, op, kind));
    if r.error == 0 { 1 } else { fail(r.error) }
}

fn computer_name(buf: u64, size: u64, wide: bool) -> u32 {
    let Some(cap) = get::<u32>(size) else { return fail(87) };
    let unit = if wide { 2 } else { 1 };
    let mut name = [0; 18];
    let len = if buf == 0 { 0 } else { name.len().min(cap as usize * unit) };
    let r = wws_computer_name(wide, &mut name[..len]);
    put(size, r.value as u32);
    if r.error != 0 { return fail(r.error); }
    u32::from(copy(buf, &name[..(r.value as usize + 1) * unit]))
}

fn sid_from_text(text: Option<String>, out: u64) -> u32 {
    let Some(bytes) = text.as_deref().and_then(aluminos_win64::sid::parse) else { return fail(1337) };
    let ptr = rt::alloc(bytes.len(), false);
    if ptr == 0 { return fail(14); }
    copy(ptr, &bytes);
    if !put(out, ptr) { rt::free(ptr); return fail(87); }
    1
}

fn sid_to_text(sid: u64, out: u64, wide: bool) -> u32 {
    if sid == 0 || out == 0 { return fail(87); }
    let Some(count @ 1..=15) = get::<u8>(sid.saturating_add(1)) else { return fail(1337) };
    let mut bytes = [0u8; 68];
    let bytes = &mut bytes[..8 + 4 * usize::from(count)];
    if !read_bytes(sid, bytes) { return fail(1337); }
    let Some(text) = aluminos_win64::sid::numeric(bytes) else { return fail(1337) };
    let len = text.len() + 1;
    let ptr = rt::alloc(if wide { len * 2 } else { len }, false);
    if ptr == 0 { return fail(14); }
    if wide { write_text(&text, ptr, len as u32); } else { write_ansi(&text, ptr, len as u32); }
    if !put(out, ptr) { rt::free(ptr); return fail(87); }
    1
}

pub(crate) fn process_dpi_context() -> i32 {
    let pid = rt::pid();
    kernel(|_| crate::win64_multiprocess::dpi_context(pid))
}

pub(crate) fn set_process_dpi_context(ctx: i32) -> bool {
    let pid = rt::pid();
    kernel(|_| crate::win64_multiprocess::set_dpi_context(pid, ctx))
}

pub(crate) fn init_apartment(multi: bool) -> i32 {
    with_api(|a| wat::wat_apartment(a, rt::full_tid(), 1, if multi { 0 } else { 2 }).error as i32)
}

pub(crate) fn uninit_apartment() {
    with_api(|a| wat::wat_apartment(a, rt::full_tid(), 2, 0));
}

fn pipe_process_id(pipe: u64, out_pid: u64, server: bool) -> u32 {
    match kernel(|_| crate::win64_multiprocess::named_pipe_pid(pipe, server)) {
        Ok(pid) if put(out_pid, pid) => 1,
        Ok(_) => fail(87),
        Err(code) => fail(code),
    }
}

const STATUS_SUCCESS: i32 = 0;
const STATUS_NOT_IMPLEMENTED: i32 = 0xC000_0002u32 as i32;
const STATUS_INVALID_HANDLE: i32 = 0xC000_0008u32 as i32;
const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;
const STATUS_NO_MEMORY: i32 = 0xC000_0017u32 as i32;
const STATUS_OBJECT_NAME_NOT_FOUND: i32 = 0xC000_0034u32 as i32;
const STATUS_UNSUCCESSFUL: i32 = 0xC000_0001u32 as i32;
const STATUS_TIMEOUT: i32 = 0x0000_0102;
const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;
const E_FAIL: i32 = 0x8000_4005u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const REGDB_E_CLASSNOTREG: i32 = 0x8004_0154u32 as i32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct UnicodeString {
    length: u16,
    max_length: u16,
    _pad: u32,
    buffer: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AnsiString {
    length: u16,
    max_length: u16,
    _pad: u32,
    buffer: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ObjectAttributes {
    length: u32,
    _pad0: u32,
    root_directory: u64,
    object_name: u64,
    attributes: u32,
    _pad1: u32,
    security_descriptor: u64,
    security_qos: u64,
}

fn read_unicode_string(us_ptr: u64) -> Option<String> {
    let us = get::<UnicodeString>(us_ptr)?;
    if us.buffer == 0 || us.length == 0 {
        return Some(String::new());
    }
    let units = (us.length / 2) as usize;
    let mut buf = Vec::with_capacity(units);
    for i in 0..units {
        buf.push(get::<u16>(us.buffer + (i * 2) as u64).unwrap_or(0));
    }
    Some(String::from_utf16_lossy(&buf))
}

fn read_ansi_string_struct(as_ptr: u64) -> Option<String> {
    let astr = get::<AnsiString>(as_ptr)?;
    if astr.buffer == 0 || astr.length == 0 {
        return Some(String::new());
    }
    let mut bytes = alloc::vec![0u8; astr.length as usize];
    if !read_bytes(astr.buffer, &mut bytes) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn nt_path_to_win_path(nt: &str) -> String {
    let stripped = nt
        .strip_prefix(r"\??\")
        .or_else(|| nt.strip_prefix(r"\\?\"))
        .or_else(|| nt.strip_prefix(r"\Device\HarddiskVolume1"))
        .unwrap_or(nt);
    String::from(stripped)
}

fn guid_string(id: u64, out: u64, braces: bool) -> u32 {
    let invalid = if braces { 0x80070057 } else { 87 };
    let Some(bytes) = get::<[u8; 16]>(id) else { return invalid; };
    if out == 0 { return invalid; }
    let mut data = [0; 78];
    let r = wat::wat_guid_string(&bytes, braces, true, &mut data);
    let ptr = crate::win64_extended::alloc_copy(&data[..r.value as usize * 2]);
    put(out, ptr);
    if ptr != 0 { 0 } else if braces { 0x8007000e } else { 14 }
}

fn parse_guid(src: u64, out: u64) -> i32 {
    if out == 0 { return 0x80070057u32 as i32; }
    kernel(|_| {
        let mut bytes = [0; 16];
        if src != 0 {
            let Some(s) = wide(src) else { return 0x800401f3u32 as i32; };
            let hr = wat::wat_guid_parse(s.as_bytes(), &mut bytes);
            if hr != 0 { return hr as i32; }
        }
        put(out, bytes);
        0
    })
}

pub(crate) fn path_write(out: u64, cap: usize, dir: u64, file: u64, op: u32) -> i32 {
    if out == 0 || cap == 0 || (dir == 0 && file == 0) { return 0x80070057u32 as i32; }
    kernel(|_| {
        let d = wide(dir).unwrap_or_default();
        let f = wide(file).unwrap_or_default();
        let mut buf = alloc::vec![0; d.len() + f.len() + 2];
        let r = wat::wat_path(d.as_bytes(), f.as_bytes(), op, &mut buf);
        if r.error != 0 { return 0x80070057u32 as i32; }
        let Ok(text) = core::str::from_utf8(&buf[..r.value as usize - 1]) else { return 0x80070057u32 as i32; };
        if write_text(text, out, cap.min(u32::MAX as usize) as u32) == 0 { 0x8007007au32 as i32 } else { 0 }
    })
}

fn path_part(path: u64, op: u32) -> u64 {
    kernel(|_| wide(path).map_or(0, |s| path + 2 * wat::wat_path_offset(s.as_bytes(), op, &[]).aux))
}

#[inline]
fn to_lower_u16(c: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&c) {
        c + 32
    } else {
        c
    }
}

use crate::win64_registry::with_registry;
use aluminos_win64::registry::{native_key_path, RegValue, CURRENT_USER_PATH};

fn registry_status(code: u32) -> i32 {
    match code {
        2 => STATUS_OBJECT_NAME_NOT_FOUND,
        5 => 0xc0000022u32 as i32,
        6 => STATUS_INVALID_HANDLE,
        87 => STATUS_INVALID_PARAMETER,
        _ => STATUS_UNSUCCESSFUL,
    }
}

fn nt_key(out: u64, access: u32, attrs: u64, create: bool, disposition: u64) -> i32 {
    kernel(|_| {
        if out == 0 { return STATUS_INVALID_PARAMETER; }
        let Some(oa) = get::<ObjectAttributes>(attrs) else { return STATUS_INVALID_PARAMETER };
        if oa.length < size_of::<ObjectAttributes>() as u32 { return STATUS_INVALID_PARAMETER; }
        let Some(name) = read_unicode_string(oa.object_name) else { return STATUS_INVALID_PARAMETER };
        let Some((root, path)) = native_key_path(oa.root_directory, &name) else { return STATUS_OBJECT_NAME_NOT_FOUND };
        let result = if create {
            let now = rt::clock();
            with_registry(|r| r.create_key_access(root, Some(path), None, now, access))
        } else {
            with_registry(|r| r.open_key_access(root, Some(path), access).map(|k| (k, 2)))
        };
        match result {
            Ok((key, action)) => {
                put(out, key);
                if disposition != 0 { put(disposition, action); }
                STATUS_SUCCESS
            }
            Err(error) => registry_status(error),
        }
    })
}

win64_fn! {
pub(crate) fn NtOpenKeyEx(out: u64, access: u32, attrs: u64, options: u32) -> i32 {
    if options != 0 { return STATUS_NOT_IMPLEMENTED; }
    nt_key(out, access, attrs, false, 0)
}
pub(crate) fn NtCreateKey(out: u64, access: u32, attrs: u64, _title: u32, _class: u64, options: u32, disposition: u64) -> i32 {
    if options & !1 != 0 { return STATUS_NOT_IMPLEMENTED; }
    nt_key(out, access, attrs, true, disposition)
}
pub(crate) fn NtDeleteKey(key: u64) -> i32 {
    kernel(|_| {
        let now = rt::clock();
        with_registry(|r| r.delete_open_key(key, now)).map_or_else(registry_status, |()| STATUS_SUCCESS)
    })
}
pub(crate) fn NtSetValueKey(key: u64, name: u64, _title: u32, kind: u32, data: u64, len: u32) -> i32 {
    kernel(|_| {
        if len > 16 * 1024 * 1024 || (len != 0 && data == 0) { return STATUS_INVALID_PARAMETER; }
        let Some(name) = read_unicode_string(name) else { return STATUS_INVALID_PARAMETER };
        let mut bytes = alloc::vec![0; len as usize];
        if !read_bytes(data, &mut bytes) { return STATUS_INVALID_PARAMETER; }
        let value = RegValue::decode_utf16(kind, &bytes);
        let now = rt::clock();
        with_registry(|r| r.set_value(key, Some(&name), value, now)).map_or_else(registry_status, |()| STATUS_SUCCESS)
    })
}
pub(crate) fn NtQueryValueKey(key: u64, name: u64, class: u32, out: u64, len: u32, required: u64) -> i32 {
    kernel(|_| {
        if class != 2 { return STATUS_NOT_IMPLEMENTED; } // KeyValuePartialInformation
        let Some(name) = read_unicode_string(name) else { return STATUS_INVALID_PARAMETER };
        let value = match with_registry(|r| r.query_value(key, Some(&name))) {
            Ok(value) => value,
            Err(error) => return registry_status(error),
        };
        let bytes = value.encode_utf16();
        let size = 12 + bytes.len() as u32;
        put(required, size);
        if out == 0 || len < 12 { return 0xc0000023u32 as i32; }
        put(out, [0u32, value.kind(), size - 12]);
        copy(out + 12, &bytes[..bytes.len().min((len - 12) as usize)]);
        if len < size { 0x80000005u32 as i32 } else { STATUS_SUCCESS }
    })
}
pub(crate) fn RtlFormatCurrentUserKeyPath(out: u64) -> i32 {
    if out == 0 { return STATUS_INVALID_PARAMETER; }
    kernel(|_| {
        let units: Vec<u16> = CURRENT_USER_PATH.encode_utf16().chain(core::iter::once(0)).collect();
        let buffer = crate::win64_extended::alloc_copy(&units);
        if buffer == 0 { return STATUS_NO_MEMORY; }
        let max_length = (units.len() * 2) as u16;
        put(out, UnicodeString { length: max_length - 2, max_length, _pad: 0, buffer });
        STATUS_SUCCESS
    })
}
}

fn query_directory_file_impl(
    file: u64,
    event: u64,
    iosb: u64,
    buf: u64,
    len: u32,
    info_class: u32,
    single: bool,
    file_name: u64,
    restart: bool,
) -> i32 {
    const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
    const STATUS_INVALID_INFO_CLASS: i32 = 0xC000_0003u32 as i32;
    let probe = wat::wat_nt_directory(info_class, wat::WatFile::default(), &[], 0, 0, &mut []);
    if probe.error as i32 == STATUS_INVALID_INFO_CLASS { return STATUS_INVALID_INFO_CLASS; }
    if buf == 0 || u64::from(len) < probe.value { return STATUS_INFO_LENGTH_MISMATCH; }
    let pattern = if file_name != 0 { read_unicode_string(file_name) } else { None };
    let cap = len as usize;
    let mut written = 0usize;
    let mut prev_offset = 0usize;
    let mut scratch = Vec::new();
    let res = kernel(|_| {
        rt::query_directory_file(
            file,
            pattern.as_deref(),
            restart,
            single,
            |name, attr, size, times, inode| {
                let file = wat::WatFile {
                    created: times[0], accessed: times[1], written: times[2], size,
                    inode: u64::from(inode), attrs: attr,
                };
                let limit = cap.min(written + 111 + name.len() * 2);
                if scratch.try_reserve(limit - written).is_err() { return false; }
                scratch.resize(limit, 0);
                let r = wat::wat_nt_directory(info_class, file, name.as_bytes(), written, prev_offset, &mut scratch);
                if r.error != 0 { return false; }
                prev_offset = r.aux as usize;
                written = r.value as usize;
                true
            },
        )
    });
    copy(buf, &scratch[..written]);
    let status = match res {
        Ok(_) => STATUS_SUCCESS,
        Err(st) => st,
    };
    if iosb != 0 {
        put(iosb, status as u32 as u64);
        put(iosb + 8, written as u64);
    }
    if event != 0 {
        kernel(|_| {
            let _ = rt::set_event(event);
        });
    }
    status
}

struct CredPayload {
    target_w: Vec<u16>,
    user_w: Vec<u16>,
    blob: Vec<u8>,
    flags: u32,
    kind: u32,
    persist: u32,
}

static CRED_STORE: [spin::Mutex<Option<CredPayload>>; crate::derpl_bridge::WUE_MAX_CREDS] =
    [const { spin::Mutex::new(None) }; crate::derpl_bridge::WUE_MAX_CREDS];

pub(crate) fn reset_cred_store() {
    for slot in &CRED_STORE {
        *slot.lock() = None;
    }
}

fn cred_target_hash(target: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in target.bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if h == 0 { 1 } else { h }
}

win64_fn! {
// --- ntdll.dll ---
fn NtClose(handle: u64) -> i32 {
    if crate::win64_registry::RegCloseKey(handle) == 0 { return STATUS_SUCCESS; }
    if rt::close_handle(handle) { STATUS_SUCCESS } else { STATUS_INVALID_HANDLE }
}
fn NtCancelIoFileEx(_handle: u64, _iosb: u64, out_iosb: u64) -> i32 {
    if out_iosb != 0 {
        put(out_iosb, 0u64);
        put(out_iosb + 8, 0u64);
    }
    STATUS_SUCCESS
}
fn NtDeviceIoControlFile(
    _file: u64, _event: u64, _apc: u64, _apc_ctx: u64,
    _iosb: u64, _code: u32, _in_buf: u64, _in_len: u32, _out_buf: u64, _out_len: u32,
) -> i32 {
    STATUS_NOT_IMPLEMENTED
}
fn NtDuplicateObject(
    src_proc: u64, src_handle: u64, dst_proc: u64, dst_handle: u64,
    access: u32, _attrs: u32, options: u32,
) -> i32 {
    if dst_handle == 0 { return STATUS_INVALID_PARAMETER; }
    let mut out = 0u64;
    if rt::duplicate_handle(src_proc, src_handle, dst_proc, &mut out as *mut u64, access, 0, options) {
        put(dst_handle, out);
        STATUS_SUCCESS
    } else if rt::last_error() == 5 {
        0xc0000022u32 as i32
    } else {
        STATUS_INVALID_HANDLE
    }
}
fn NtMapViewOfSection(
    section: u64, _proc: u64, base_ptr: u64, _zero_bits: usize, _commit: usize,
    offset_ptr: u64, view_size_ptr: u64, _inherit: u32, _alloc_type: u32, _protect: u32,
) -> i32 {
    let off = if offset_ptr != 0 { get::<u64>(offset_ptr).unwrap_or(0) } else { 0 };
    let view_size = if view_size_ptr != 0 { get::<usize>(view_size_ptr).unwrap_or(0) } else { 0 };
    let access = match _protect & 0xff {
        2 => 4,
        4 => 2,
        8 => 1,
        _ => return 0xc0000045u32 as i32,
    };
    let view = rt::map_view_of_file(section, access, (off >> 32) as u32, off as u32, view_size);
    if view == 0 {
        return STATUS_UNSUCCESSFUL;
    }
    if base_ptr != 0 {
        put(base_ptr, view);
    }
    STATUS_SUCCESS
}
fn NtUnmapViewOfSection(_proc: u64, base: u64) -> i32 {
    if rt::unmap_view_of_file(base) { STATUS_SUCCESS } else { STATUS_INVALID_PARAMETER }
}
fn NtOpenDirectoryObject(_out_handle: u64, _access: u32, _attrs: u64) -> i32 {
    STATUS_OBJECT_NAME_NOT_FOUND
}
fn NtQueryDirectoryObject(
    _dir: u64, _buf: u64, _len: u32, _single: u8, _restart: u8, _ctx: u64, _ret_len: u64,
) -> i32 {
    STATUS_NOT_IMPLEMENTED
}
fn NtQueryDirectoryFile(
    file: u64, event: u64, _apc: u64, _apc_ctx: u64, iosb: u64,
    buf: u64, len: u32, info_class: u32, single: u8, file_name: u64, restart: u8,
) -> i32 {
    query_directory_file_impl(
        file, event, iosb, buf, len, info_class, single != 0, file_name, restart != 0,
    )
}
fn NtQueryDirectoryFileEx(
    file: u64, event: u64, _apc: u64, _apc_ctx: u64, iosb: u64,
    buf: u64, len: u32, info_class: u32, query_flags: u32, file_name: u64,
) -> i32 {
    query_directory_file_impl(
        file,
        event,
        iosb,
        buf,
        len,
        info_class,
        (query_flags & 0x02) != 0,
        file_name,
        (query_flags & 0x01) != 0,
    )
}
fn NtOpenFile(
    out_handle: u64, access: u32, obj_attrs: u64, iosb: u64, _share: u32, _options: u32,
) -> i32 {
    if out_handle == 0 || obj_attrs == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let Some(oa) = get::<ObjectAttributes>(obj_attrs) else {
        return STATUS_INVALID_PARAMETER;
    };
    let Some(raw_name) = read_unicode_string(oa.object_name) else {
        return STATUS_OBJECT_NAME_NOT_FOUND;
    };
    let win_path = nt_path_to_win_path(&raw_name);
    let h = kernel(|teb| rt::open_file_win(teb, &win_path, access, 3)); // OPEN_EXISTING
    if h == u64::MAX {
        return STATUS_OBJECT_NAME_NOT_FOUND;
    }
    put(out_handle, h);
    if iosb != 0 {
        put(iosb, 0u64);
        put(iosb + 8, 1u64); // FILE_OPENED
    }
    STATUS_SUCCESS
}
fn NtQueryObject(handle: u64, info_class: u32, buf: u64, len: u32, ret_len: u64) -> i32 {
    let info = kernel(|_| rt::object_basic_info(handle));
    let (attributes, access, handles) = info.unwrap_or_default();
    nt_record(buf, len as usize, ret_len, false, |b| {
        wat::wat_nt_object(info_class, info.is_some(), attributes, access, handles, b)
    }) as i32
}
fn NtQueryInformationThread(_handle: u64, info_class: u32, buf: u64, len: u32, ret_len: u64) -> i32 {
    let task = match kernel(|_| rt::thread_record(_handle)) {
        Ok(t) => t,
        Err(5) => return 0xc0000022u32 as i32,
        Err(_) => return 0xc0000008u32 as i32,
    };
    nt_record(buf, len as usize, ret_len, false, |b| wat::wat_nt_thread(task, info_class, b)) as i32
}
fn NtSetInformationThread(_handle: u64, _info_class: u32, _buf: u64, _len: u32) -> i32 {
    STATUS_SUCCESS
}
fn NtSetInformationProcess(_handle: u64, _info_class: u32, _buf: u64, _len: u32) -> i32 {
    STATUS_SUCCESS
}
fn NtYieldExecution() -> i32 {
    let _ = rt::yield_thread();
    STATUS_SUCCESS
}
fn NtFlushInstructionCache(_proc: u64, _base: u64, _size: usize) -> i32 {
    STATUS_SUCCESS
}
fn NtQueryPerformanceCounter(counter_ptr: u64, freq_ptr: u64) -> i32 {
    if counter_ptr == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let ticks = (rt::now_ns() / 100) as i64;
    if !put(counter_ptr, ticks) {
        return 0xC000_0005u32 as i32;
    }
    if freq_ptr != 0 {
        let _ = put(freq_ptr, 10_000_000i64);
    }
    STATUS_SUCCESS
}
fn NtAllocateVirtualMemory(
    _proc: u64, base_ptr: u64, _zero_bits: usize, size_ptr: u64, alloc_type: u32, protect: u32,
) -> i32 {
    let (Some(base), Some(size)) = (get::<u64>(base_ptr), get::<usize>(size_ptr)) else {
        return STATUS_INVALID_PARAMETER;
    };
    let allocated = rt::virtual_alloc(base, size, alloc_type, protect);
    if allocated == 0 {
        return 0xC000_0017u32 as i32; // STATUS_NO_MEMORY
    }
    let aligned_size = (size.max(1) + 4095) & !4095;
    let _ = put(base_ptr, allocated);
    let _ = put(size_ptr, aligned_size);
    STATUS_SUCCESS
}
fn NtFreeVirtualMemory(_proc: u64, base_ptr: u64, size_ptr: u64, free_type: u32) -> i32 {
    let (Some(base), Some(size)) = (get::<u64>(base_ptr), get::<usize>(size_ptr)) else {
        return STATUS_INVALID_PARAMETER;
    };
    if rt::virtual_free(base, size, free_type) != 0 {
        STATUS_SUCCESS
    } else {
        STATUS_INVALID_PARAMETER
    }
}
fn NtProtectVirtualMemory(
    _proc: u64, base_ptr: u64, size_ptr: u64, new_protect: u32, old_protect_ptr: u64,
) -> i32 {
    let (Some(base), Some(size)) = (get::<u64>(base_ptr), get::<usize>(size_ptr)) else {
        return STATUS_INVALID_PARAMETER;
    };
    let mut old = 0u32;
    if rt::virtual_protect(base, size, new_protect, &mut old) != 0 {
        if old_protect_ptr != 0 {
            let _ = put(old_protect_ptr, old);
        }
        STATUS_SUCCESS
    } else {
        STATUS_INVALID_PARAMETER
    }
}
fn NtQueryVirtualMemory(
    _proc: u64, base: u64, info_class: u32, buf: u64, len: usize, ret_len: u64,
) -> i32 {
    rt::exit_if_cancelled();
    let region = rt::region(base).unwrap_or_default();
    nt_record(buf, len, ret_len, true, |b| wat::wat_nt_virtual_memory(region, info_class, b)) as i32
}
fn NtReadVirtualMemory(
    _proc: u64, base: u64, dst: u64, size: usize, read_out: u64,
) -> i32 {
    if base == 0 || dst == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let mut tmp = alloc::vec![0u8; size];
    if !read_bytes(base, &mut tmp) {
        return STATUS_UNSUCCESSFUL;
    }
    copy(dst, &tmp);
    if read_out != 0 {
        put(read_out, size);
    }
    STATUS_SUCCESS
}
fn RtlAcquireSRWLockExclusive(lock: u64) { rt::acquire_srw_exclusive(lock); }
fn RtlAcquireSRWLockShared(lock: u64) { rt::acquire_srw_shared(lock); }
fn RtlReleaseSRWLockExclusive(lock: u64) { rt::release_srw_exclusive(lock); }
fn RtlReleaseSRWLockShared(lock: u64) { rt::release_srw_shared(lock); }
fn RtlSleepConditionVariableSRW(cv: u64, srw: u64, timeout_ptr: u64, flags: u32) -> i32 {
    let timeout_ms = if timeout_ptr == 0 {
        u32::MAX
    } else {
        let raw = get::<i64>(timeout_ptr).unwrap_or(0);
        if raw < 0 {
            ((-raw) as u64 / 10_000).min(u32::MAX as u64) as u32
        } else {
            0
        }
    };
    if rt::sleep_cv_srw(cv, srw, timeout_ms, flags) {
        STATUS_SUCCESS
    } else {
        STATUS_TIMEOUT
    }
}
fn RtlWakeAllConditionVariable(cv: u64) { rt::wake_cv_all(cv); }
fn RtlAllocateHeap(_heap: u64, flags: u32, size: usize) -> u64 {
    rt::alloc(size, (flags & 8) != 0)
}
fn RtlReAllocateHeap(_heap: u64, flags: u32, ptr: u64, size: usize) -> u64 {
    rt::realloc(ptr, size, flags)
}
fn RtlFreeHeap(_heap: u64, _flags: u32, ptr: u64) -> u8 {
    u8::from(rt::free(ptr))
}
fn RtlGetLastNtStatus() -> i32 { STATUS_SUCCESS }
fn RtlGetLastWin32Error() -> u32 { rt::last_error() }
fn RtlSetLastWin32Error(err: u32) { rt::error(err); }
fn RtlQueryPerformanceCounter(out: u64) -> u8 {
    if out == 0 { return 0; }
    put(out, rt::now_ns() / 100);
    1
}
fn RtlRunOnceInitialize(once: u64) {
    if once != 0 { put(once, 0u64); }
}
fn RtlAddGrowableFunctionTable(
    out_table: u64, _funcs: u64, _count: u32, _max: u32, _base: u64, _end: u64,
) -> i32 {
    if out_table != 0 { put(out_table, 0x7000_0001u64); }
    STATUS_SUCCESS
}
fn RtlCompareMemory(a: u64, b: u64, len: usize) -> usize {
    if a == 0 || b == 0 { return 0; }
    let mut matched = 0usize;
    while matched < len {
        let ba = get::<u8>(a + matched as u64).unwrap_or(0);
        let bb = get::<u8>(b + matched as u64).unwrap_or(0);
        if ba != bb { break; }
        matched += 1;
    }
    matched
}
fn RtlInitAnsiString(dst: u64, src: u64) {
    if dst == 0 { return; }
    let mut header = [0; 16];
    let bytes = ansi(src).map_or(0, |s| s.len());
    wat::wat_unicode_header(src, bytes as u64, false, &mut header);
    copy(dst, &header);
}
fn RtlInitUnicodeString(dst: u64, src: u64) {
    if dst == 0 { return; }
    let mut header = [0; 16];
    let bytes = wide(src).map_or(0, |s| s.encode_utf16().count() * 2);
    wat::wat_unicode_header(src, bytes as u64, true, &mut header);
    copy(dst, &header);
}
fn RtlAnsiStringToUnicodeString(dst: u64, src: u64, alloc_buf: u8) -> i32 {
    if dst == 0 || src == 0 { return STATUS_INVALID_PARAMETER; }
    let Some(text) = read_ansi_string_struct(src) else {
        return STATUS_INVALID_PARAMETER;
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let byte_len = (units.len() * 2).min(u16::MAX as usize - 2) as u16;
    let buf = if alloc_buf != 0 {
        let p = rt::alloc(usize::from(byte_len) + 2, true);
        if p == 0 { return STATUS_NO_MEMORY; }
        p
    } else {
        let existing = get::<UnicodeString>(dst).unwrap_or_default();
        if existing.buffer == 0 || existing.max_length < byte_len + 2 {
            return STATUS_NO_MEMORY;
        }
        existing.buffer
    };
    for (i, u) in units.iter().enumerate() {
        put(buf + (i * 2) as u64, *u);
    }
    put(buf + usize::from(byte_len) as u64, 0u16);
    put(dst, UnicodeString { length: byte_len, max_length: byte_len + 2, _pad: 0, buffer: buf });
    STATUS_SUCCESS
}
fn RtlCompareUnicodeString(a: u64, b: u64, case_insensitive: u8) -> i32 {
    let sa = read_unicode_string(a).unwrap_or_default();
    let sb = read_unicode_string(b).unwrap_or_default();
    let ord = if case_insensitive != 0 {
        sa.to_lowercase().cmp(&sb.to_lowercase())
    } else {
        sa.cmp(&sb)
    };
    match ord {
        core::cmp::Ordering::Less => -1,
        core::cmp::Ordering::Equal => 0,
        core::cmp::Ordering::Greater => 1,
    }
}
fn RtlEqualUnicodeString(a: u64, b: u64, case_insensitive: u8) -> u8 {
    u8::from(RtlCompareUnicodeString(a, b, case_insensitive) == 0)
}
fn RtlDuplicateUnicodeString(flags: u32, src: u64, dst: u64) -> i32 {
    if dst == 0 { return STATUS_INVALID_PARAMETER; }
    let s = if src == 0 { String::new() } else { read_unicode_string(src).unwrap_or_default() };
    let units: Vec<u16> = s.encode_utf16().collect();
    let byte_len = (units.len() * 2).min(u16::MAX as usize - 2) as u16;
    let extra = if (flags & 1) != 0 { 2usize } else { 0 };
    let alloc_len = usize::from(byte_len) + extra;
    let buf = if alloc_len == 0 { 0 } else { rt::alloc(alloc_len, true) };
    if alloc_len != 0 && buf == 0 { return STATUS_NO_MEMORY; }
    for (i, u) in units.iter().enumerate() {
        put(buf + (i * 2) as u64, *u);
    }
    if extra != 0 {
        put(buf + usize::from(byte_len) as u64, 0u16);
    }
    put(dst, UnicodeString { length: byte_len, max_length: alloc_len as u16, _pad: 0, buffer: buf });
    STATUS_SUCCESS
}
fn RtlFreeUnicodeString(us: u64) {
    if let Some(u) = get::<UnicodeString>(us) {
        if u.buffer != 0 {
            let _ = rt::free(u.buffer);
        }
        put(us, UnicodeString::default());
    }
}
fn RtlDosPathNameToNtPathName_U_WithStatus(
    dos_name: u64, nt_name: u64, _part_name: u64, _rel_name: u64,
) -> i32 {
    if dos_name == 0 || nt_name == 0 { return STATUS_INVALID_PARAMETER; }
    let Some(dos) = wide(dos_name) else { return STATUS_INVALID_PARAMETER; };
    let nt = if dos.starts_with(r"\??\") {
        dos
    } else {
        format!(r"\??\{}", dos)
    };
    let units: Vec<u16> = nt.encode_utf16().collect();
    let byte_len = (units.len() * 2).min(u16::MAX as usize - 2) as u16;
    let buf = rt::alloc(usize::from(byte_len) + 2, true);
    if buf == 0 { return STATUS_NO_MEMORY; }
    for (i, u) in units.iter().enumerate() {
        put(buf + (i * 2) as u64, *u);
    }
    put(buf + usize::from(byte_len) as u64, 0u16);
    put(nt_name, UnicodeString { length: byte_len, max_length: byte_len + 2, _pad: 0, buffer: buf });
    STATUS_SUCCESS
}
fn RtlNtStatusToDosError(status: i32) -> u32 {
    match status {
        0 => 0,
        STATUS_INVALID_HANDLE => 6,
        STATUS_INVALID_PARAMETER => 87,
        STATUS_NO_MEMORY => 14,
        STATUS_OBJECT_NAME_NOT_FOUND => 2,
        STATUS_NOT_IMPLEMENTED => 50,
        _ => 31, // ERROR_GEN_FAILURE
    }
}

// --- kernel32.dll ---
fn lstrcpyW(dst: u64, src: u64) -> u64 {
    if dst == 0 || src == 0 { return 0; }
    let mut i = 0u64;
    loop {
        let c = get::<u16>(src + i * 2).unwrap_or(0);
        put(dst + i * 2, c);
        if c == 0 { break; }
        i += 1;
    }
    dst
}
fn lstrcpynW(dst: u64, src: u64, max_chars: i32) -> u64 {
    if dst == 0 || src == 0 || max_chars <= 0 { return 0; }
    let limit = (max_chars as usize).saturating_sub(1);
    let mut i = 0usize;
    while i < limit {
        let c = get::<u16>(src + (i * 2) as u64).unwrap_or(0);
        put(dst + (i * 2) as u64, c);
        if c == 0 { return dst; }
        i += 1;
    }
    put(dst + (limit * 2) as u64, 0u16);
    dst
}
fn lstrcatW(dst: u64, src: u64) -> u64 {
    if dst == 0 || src == 0 { return 0; }
    let mut end = 0u64;
    while get::<u16>(dst + end * 2).unwrap_or(0) != 0 {
        end += 1;
    }
    let _ = lstrcpyW(dst + end * 2, src);
    dst
}
fn lstrcmpiW(a: u64, b: u64) -> i32 {
    let mut i = 0u64;
    loop {
        let ca = to_lower_u16(get::<u16>(a + i * 2).unwrap_or(0));
        let cb = to_lower_u16(get::<u16>(b + i * 2).unwrap_or(0));
        if ca != cb { return i32::from(ca) - i32::from(cb); }
        if ca == 0 { return 0; }
        i += 1;
    }
}
fn CompareFileTime(a: u64, b: u64) -> i32 {
    let fa = get::<u64>(a).unwrap_or(0);
    let fb = get::<u64>(b).unwrap_or(0);
    if fa < fb { -1 } else if fa > fb { 1 } else { 0 }
}
fn GlobalReAlloc(hmem: u64, bytes: usize, flags: u32) -> u64 {
    let zero = (flags & 0x40) != 0;
    if hmem == 0 {
        return rt::alloc(bytes.max(1), zero);
    }
    rt::realloc(hmem, bytes.max(1), if zero { 8 } else { 0 })
}
fn GlobalSize(hmem: u64) -> usize {
    if hmem == 0 { 0 } else { rt::heap_size(hmem) }
}
fn HeapLock(_heap: u64) -> u32 { 1 }
fn HeapUnlock(_heap: u64) -> u32 { 1 }
fn IsBadReadPtr(ptr: u64, size: usize) -> u32 {
    u32::from(size != 0 && ptr < 0x10000)
}
fn QueryUnbiasedInterruptTime(out: u64) -> u32 {
    if out == 0 { return fail(87); }
    put(out, rt::now_ns() / 100);
    1
}
fn QueryUnbiasedInterruptTimePrecise(out: u64) {
    if out != 0 { put(out, rt::now_ns() / 100); }
}
fn NtFlushBuffersFileEx(_file: u64, _flags: u32, _params: u64, _param_len: u32, io_status: u64) -> i32 {
    if io_status != 0 {
        put(io_status, [0u64; 2]);
    }
    0
}
fn PrefetchVirtualMemory(_proc: u64, _num: usize, _entries: u64, _flags: u32) -> u32 { 1 }
fn QueryProcessCycleTime(_proc: u64, out: u64) -> u32 {
    if out == 0 { return fail(87); }
    put(out, rt::now_ns().saturating_mul(3));
    1
}
fn QueryThreadCycleTime(_thread: u64, out: u64) -> u32 {
    if out == 0 { return fail(87); }
    put(out, rt::now_ns().saturating_mul(3));
    1
}
fn GetProcessHandleCount(_proc: u64, out: u64) -> u32 {
    if out == 0 { return fail(87); }
    put(out, 64u32);
    1
}
fn GetProcessHeaps(max_heaps: u32, out: u64) -> u32 {
    if max_heaps >= 1 && out != 0 {
        put(out, rt::process_heap());
    }
    1
}
fn GetProcessIdOfThread(_thread: u64) -> u32 { rt::pid() }
fn GetUserDefaultLangID() -> u16 { 0x0409 } // en-US
pub(crate) fn GetUserPreferredUILanguages(_flags: u32, out_num: u64, buf: u64, out_len: u64) -> u32 {
    let lang: [u16; 7] = [b'e' as u16, b'n' as u16, b'-' as u16, b'U' as u16, b'S' as u16, 0, 0];
    if out_num != 0 { put(out_num, 1u32); }
    if out_len == 0 { return fail(87); }
    let cap = get::<u32>(out_len).unwrap_or(0) as usize;
    put(out_len, lang.len() as u32);
    if buf == 0 {
        return 1;
    }
    if cap < lang.len() {
        return fail(122);
    }
    for (i, c) in lang.iter().enumerate() {
        put(buf + (i * 2) as u64, *c);
    }
    1
}
fn GetComputerNameW(buf: u64, size_ptr: u64) -> u32 { computer_name(buf, size_ptr, true) }
fn GetComputerNameExA(_fmt: u32, buf: u64, size_ptr: u64) -> u32 { computer_name(buf, size_ptr, false) }
fn GetSystemWindowsDirectoryW(buf: u64, cap: u32) -> u32 {
    let dir = r"C:\Windows";
    let len = dir.len() as u32;
    if buf == 0 || cap <= len {
        return len + 1;
    }
    let _ = write_text(dir, buf, cap);
    len
}
fn GetVolumeInformationA(
    _root: u64, vol_name: u64, vol_cap: u32, serial: u64, max_comp: u64, flags: u64,
    fs_name: u64, fs_cap: u32,
) -> u32 {
    if vol_name != 0 && vol_cap > 0 { let _ = write_ansi("AluminOS", vol_name, vol_cap); }
    if serial != 0 { put(serial, 0x414C_554Du32); }
    if max_comp != 0 { put(max_comp, 255u32); }
    if flags != 0 { put(flags, 0x0003_000Fu32); }
    if fs_name != 0 && fs_cap > 0 { let _ = write_ansi("NTFS", fs_name, fs_cap); }
    1
}
fn GetVolumeInformationW(
    _root: u64, vol_name: u64, vol_cap: u32, serial: u64, max_comp: u64, flags: u64,
    fs_name: u64, fs_cap: u32,
) -> u32 {
    if vol_name != 0 && vol_cap > 0 { let _ = write_text("AluminOS", vol_name, vol_cap); }
    if serial != 0 { put(serial, 0x414C_554Du32); }
    if max_comp != 0 { put(max_comp, 255u32); }
    if flags != 0 { put(flags, 0x0003_000Fu32); } // case-preserving + unicode + persistent ACLs
    if fs_name != 0 && fs_cap > 0 { let _ = write_text("NTFS", fs_name, fs_cap); }
    1
}
fn GetFileAttributesExA(path_ptr: u64, info_level: u32, out: u64) -> u32 {
    if info_level != 0 || out == 0 { return fail(87); }
    let Some(path) = ansi(path_ptr) else { return fail(87); };
    kernel(|_| crate::win64_extended::file_attributes_ex(&path, out))
}
fn GetDateFormatA(_lcid: u32, _flags: u32, _st: u64, _fmt: u64, out: u64, cap: i32) -> i32 {
    let text = "12/05/2026";
    if cap == 0 { return (text.len() + 1) as i32; }
    write_ansi(text, out, cap as u32) as i32
}
fn GetTimeFormatA(_lcid: u32, _flags: u32, _st: u64, _fmt: u64, out: u64, cap: i32) -> i32 {
    let text = "00:00:00";
    if cap == 0 { return (text.len() + 1) as i32; }
    write_ansi(text, out, cap as u32) as i32
}
fn GetTimeZoneInformationForYear(_year: u16, _dtzi: u64, out_tzi: u64) -> u32 {
    if out_tzi == 0 { return fail(87); }
    // 172 bytes zeroed -> UTC
    copy(out_tzi, &[0u8; 172]);
    let _ = write_text("UTC", out_tzi + 4, 32);
    let _ = write_text("UTC", out_tzi + 88, 32);
    1
}
fn GetQueuedCompletionStatusEx(
    queue: u64, entries: u64, count: u32, removed_out: u64, timeout_ms: u32, alertable: u32,
) -> u32 {
    if entries == 0 || count == 0 || removed_out == 0 { return fail(87); }
    put(removed_out,0u32);
    if alertable != 0 && crate::win64_sysinfo_fs::run_pending_apcs() {
        return fail(wws_completion_entries(&[], true, &mut [0; 32]).error);
    }
    let mut removed=0u32;
    while removed<count {
        let (mut bytes,mut key,mut ov)=(0u32,0u64,0u64);
        let ok=crate::win64_sync_once::GetQueuedCompletionStatus(
            queue, &raw mut bytes as u64, &raw mut key as u64, &raw mut ov as u64,
            if removed==0 {timeout_ms} else {0},
        );
        if ok==0 && ov==0 {break;}
        let status = if ok == 0 { get::<u64>(ov).unwrap_or(0) } else { 0 };
        let mut entry = [0; 32];
        let r = wws_completion_entries(&[key, ov, status, u64::from(bytes)], false, &mut entry);
        if r.error != 0 { return fail(r.error); }
        copy(entries + 32 * u64::from(removed), &entry);
        removed += r.value as u32;
    }
    put(removed_out,removed);
    u32::from(removed!=0)
}
fn TrySubmitThreadpoolCallback(pfn: u64, ctx: u64, env: u64) -> u32 {
    let work = crate::win64_sync_once::CreateThreadpoolWork(pfn, ctx, env);
    if work == 0 { return 0; }
    crate::win64_sync_once::SubmitThreadpoolWork(work);
    crate::win64_sync_once::CloseThreadpoolWork(work);
    1
}
fn WaitForThreadpoolWaitCallbacks(_wait: u64, _cancel: i32) {}
fn SignalObjectAndWait(to_signal: u64, to_wait: u64, timeout_ms: u32, _alertable: u32) -> u32 {
    let _ = rt::set_event(to_signal);
    rt::wait_single(to_wait, timeout_ms)
}
fn CreateWaitableTimerExA(sec: u64, name: u64, flags: u32, access: u32) -> u64 {
    // Pass 0 name for anonymous; named ANSI timers still create a valid timer handle.
    let _ = name;
    crate::win64_sync_once::CreateWaitableTimerExW(sec, 0, flags, access)
}
fn OpenSemaphoreW(_access: u32, _inherit: u32, name: u64) -> u64 {
    rt::open_sync(name, true, aluminos_win64::sync::SyncKind::Semaphore)
}
fn OpenSemaphoreA(_access: u32, _inherit: u32, name: u64) -> u64 {
    rt::open_sync(name, false, aluminos_win64::sync::SyncKind::Semaphore)
}
fn K32GetMappedFileNameW(_proc: u64, _lpv: u64, _out: u64, _cap: u32) -> u32 {
    fail(2)
}
fn GetSystemTimes(idle: u64, kernel_t: u64, user_t: u64) -> u32 {
    let ticks = rt::now_ns() / 100;
    if idle != 0 { put(idle, ticks / 2); }
    if kernel_t != 0 { put(kernel_t, ticks); }
    if user_t != 0 { put(user_t, ticks / 2); }
    1
}
fn K32GetProcessImageFileNameW(process: u64, out: u64, cap: u32) -> u32 {
    crate::win64_multiprocess::info::image_name(process,1,out,cap,true).unwrap_or_else(fail)
}
fn K32QueryWorkingSet(_proc: u64, _buf: u64, _size: u32) -> u32 { fail(50) }
fn WriteProcessMemory(_proc: u64, base: u64, src: u64, size: usize, written: u64) -> u32 {
    if base == 0 || src == 0 { return fail(87); }
    if size == 0 {
        if written != 0 { put(written, 0usize); }
        return 1;
    }
    kernel(|_| {
        if !rt::is_overlapped_writable(rt::pid(), base, size) {
            return fail(998); // ERROR_NOACCESS
        }
        let mut tmp = alloc::vec![0u8; size];
        if !read_bytes(src, &mut tmp) { return fail(998); }
        copy(base, &tmp);
        if written != 0 { put(written, size); }
        1
    })
}
fn QueryDosDeviceW(dev_name: u64, target: u64, cap: u32) -> u32 {
    let _ = dev_name;
    if target == 0 || cap < 32 { return fail(122); }
    let s = r"\Device\HarddiskVolume1";
    let w = write_text(s, target, cap);
    put(target + (w as u64) * 2, 0u16);
    w + 1
}
fn WTSGetActiveConsoleSessionId() -> u32 { 1 }
fn AttachConsole(_pid: u32) -> u32 { 1 }
fn CreateMemoryResourceNotification(_kind: u32) -> u64 { rt::event(0, 0, 1) }
fn CreateRemoteThread(_proc: u64, _sec: u64, _stack: usize, _start: u64, _param: u64, _flags: u32, _tid: u64) -> u64 {
    fail(5);
    0
}
fn GetApplicationRestartSettings(_proc: u64, _cmd: u64, _len: u64, _flags: u64) -> i32 { E_NOTIMPL }
fn GetCurrentApplicationUserModelId(_len: u64, _out: u64) -> u32 { 15703 } // APPMODEL_ERROR_NO_APPLICATION
fn GetCurrentPackageFamilyName(_len: u64, _out: u64) -> u32 { 15700 } // APPMODEL_ERROR_NO_PACKAGE
fn GetCurrentPackageFullName(_len: u64, _out: u64) -> u32 { 15700 } // APPMODEL_ERROR_NO_PACKAGE
fn GetNamedPipeServerProcessId(pipe: u64, out_pid: u64) -> u32 {
    pipe_process_id(pipe, out_pid, true)
}
fn GetNamedPipeClientProcessId(pipe: u64, out_pid: u64) -> u32 {
    pipe_process_id(pipe, out_pid, false)
}
fn GetProcessMitigationPolicy(process:u64,policy:u32,buf:u64,len:usize)->u32 {
    if buf==0 {return fail(87);}
    kernel(|_| {
        let pid=if process==u64::MAX {rt::pid()} else {
            let Some(pid)=crate::win64_multiprocess::process_handle_pid(process) else {return fail(6);};
            pid
        };
        let denied = policy == 13 && crate::win64_multiprocess::with_child(pid, |c| c.deny_children).unwrap_or(false);
        let mut bytes = [0; 16];
        let out = bytes.get_mut(..len).unwrap_or_default();
        let error = wat::wat_mitigation(policy, denied, out);
        if error == 0 { u32::from(copy(buf, out)) } else { fail(error) }
    })
}
fn SetProcessDEPPolicy(_flags:u32)->u32 {fail(50)}
fn SetProcessMitigationPolicy(_policy:u32,_buf:u64,_len:usize)->u32 {fail(50)}
fn SetDefaultDllDirectories(_flags: u32) -> u32 { 1 }
fn GetDllDirectoryW(cap: u32, out: u64) -> u32 {
    let pid = rt::pid();
    let Some(dir) = kernel(|_| crate::win64_runtime::get_dll_directory(pid)) else {
        if out != 0 && cap > 0 {
            put(out, 0u16);
        }
        return 0;
    };
    let win_dir = if dir.is_empty() {
        String::new()
    } else {
        format!("C:{}", dir.replace('/', "\\"))
    };
    let units: Vec<u16> = win_dir.encode_utf16().collect();
    if out == 0 || cap == 0 || (cap as usize) <= units.len() {
        return (units.len() + 1) as u32;
    }
    copy(out, &units);
    put(out + (units.len() * 2) as u64, 0u16);
    units.len() as u32
}
fn SetDllDirectoryW(path: u64) -> u32 {
    let dir = if path == 0 {
        None
    } else {
        match wide(path) {
            Some(s) => Some(s),
            None => return fail(87),
        }
    };
    let pid = rt::pid();
    u32::from(kernel(|_| crate::win64_runtime::set_dll_directory(pid, dir.as_deref())))
}
fn SetProcessShutdownParameters(_level: u32, _flags: u32) -> u32 { 1 }
fn SetThreadErrorMode(new_mode: u32, old_mode: u64) -> u32 {
    let _ = new_mode;
    if old_mode != 0 { put(old_mode, 0u32); }
    1
}
fn IsProcessInJob(process:u64,job:u64,out:u64)->u32 {
    if out==0{return fail(87);}
    kernel(|_|crate::win64_jobs::contains(process,job)).map_or_else(fail,|yes|put(out,u32::from(yes)) as u32)
}
fn QueryInformationJobObject(job:u64,class:u32,buf:u64,len:u32,ret_len:u64)->u32 {
    kernel(|_|crate::win64_jobs::query(job,class,buf,len,ret_len)).map_or_else(fail,|_|1)
}
fn TerminateJobObject(job:u64,code:u32)->u32 {
    kernel(|_|crate::win64_jobs::terminate(job,code)).map_or_else(fail,|_|1)
}
fn PowerCreateRequest(_ctx: u64) -> u64 {
    let r = with_api(|a| wat::wat_power_request(a, 0, 0, 0));
    if r.error != 0 { fail(r.error); u64::MAX } else { POWER_BASE + r.value * 4 }
}
fn PowerSetRequest(_req: u64, _kind: u32) -> u32 {
    power_operation(_req, 1, _kind)
}
fn PowerClearRequest(_req: u64, _kind: u32) -> u32 {
    power_operation(_req, 2, _kind)
}
fn RegisterApplicationRestart(_cmd: u64, _flags: u32) -> i32 { 0 }
fn UnregisterApplicationRestart() -> i32 { 0 }
fn WerRegisterRuntimeExceptionModule(_path: u64, _ctx: u64) -> i32 { 0 }
fn WerUnregisterRuntimeExceptionModule(_path: u64, _ctx: u64) -> i32 { 0 }
fn SetCommState(_h: u64, _dcb: u64) -> u32 { fail(50) }
fn SetCommTimeouts(_h: u64, _to: u64) -> u32 { fail(50) }
fn WaitNamedPipeA(_name: u64, _timeout: u32) -> u32 { fail(2) }
fn TransactNamedPipe(h: u64, input: u64, in_len: u32, out: u64, out_len: u32, read: u64, ov: u64) -> u32 {
    crate::win64_multiprocess::transact_named_pipe(h, input, in_len, out, out_len, read, ov)
}

// --- advapi32.dll ---
fn CreateWellKnownSid(kind: u32, domain: u64, out: u64, size: u64) -> u32 {
    let Some(cap) = get::<u32>(size) else { return fail(87); };
    if domain != 0 { return fail(50); }
    let Some(sid) = kernel(|_| aluminos_win64::sid::well_known(kind)) else { return fail(87); };
    put(size, sid.len() as u32);
    if out == 0 || (cap as usize) < sid.len() { return fail(122); }
    copy(out, &sid);
    1
}
fn CopySid(len: u32, dst: u64, src: u64) -> u32 {
    if dst == 0 { return fail(87); }
    kernel(|_| {
        let bytes = crate::win64_security::read_sid(src)?;
        if (len as usize) < bytes.len() { return Err(122); }
        copy(dst, &bytes);
        Ok(1)
    }).unwrap_or_else(fail)
}
fn EqualSid(a: u64, b: u64) -> u32 {
    kernel(|_| {
        let left = crate::win64_security::read_sid(a)?;
        let right = crate::win64_security::read_sid(b)?;
        Ok(u32::from(left == right))
    }).unwrap_or_else(fail)
}
fn ConvertStringSidToSidW(text: u64, out: u64) -> u32 {
    if text == 0 || out == 0 { return fail(87); }
    sid_from_text(wide(text), out)
}
fn ConvertStringSidToSidA(text: u64, out: u64) -> u32 {
    if text == 0 || out == 0 { return fail(87); }
    sid_from_text(ansi(text), out)
}
fn ConvertSidToStringSidA(sid: u64, out: u64) -> u32 {
    sid_to_text(sid, out, false)
}
fn ConvertSidToStringSidW(sid: u64, out: u64) -> u32 {
    sid_to_text(sid, out, true)
}
fn LsaNtStatusToWinError(status: i32) -> u32 { RtlNtStatusToDosError(status) }
fn SetThreadToken(thread: u64, tok: u64) -> u32 { if thread == 0 && tok == 0 { 1 } else { fail(50) } }
fn BuildTrusteeWithSidW(trustee: u64, sid: u64) {
    if trustee != 0 {
        copy(trustee, &[0u8; 32]);
        put(trustee + 12, 0u32); // TRUSTEE_IS_SID
        put(trustee + 24, sid);
    }
}
fn GetSecurityDescriptorDacl(sd: u64, present: u64, dacl: u64, defaulted: u64) -> u32 {
    crate::win64_sysapi::descriptor_part(sd, 3, present, dacl, defaulted)
}
fn SetEntriesInAclW(count:u32, list:u64, old:u64, out:u64) -> u32 {
    crate::win64_security::merge_acl(count,list,old,out)
}
fn CreatePrivateObjectSecurityEx(_p: u64, _c: u64, _new: u64, _ty: u64, _is_dir: u32, _auto: u32, _tok: u64, _map: u64) -> u32 { fail(50) }
fn DestroyPrivateObjectSecurity(_sd: u64) -> u32 { 1 }
fn LookupAccountNameW(_sys: u64, _acct: u64, _sid: u64, _cb_sid: u64, _dom: u64, _cch_dom: u64, _use: u64) -> u32 { fail(1332) }
fn LogonUserW(_u: u64, _d: u64, _p: u64, _lt: u32, _lp: u32, _tok: u64) -> u32 { fail(1326) }
fn CredReadA(_target: u64, _ty: u32, _flags: u32, _out: u64) -> u32 { fail(1168) }
fn CredWriteA(_cred: u64, _flags: u32) -> u32 { 1 }
fn CredDeleteA(_target: u64, _ty: u32, _flags: u32) -> u32 { 1 }
fn CredFree(buf: u64) { let _ = rt::free(buf); }
fn CredWriteW(cred_ptr: u64, _flags: u32) -> u32 {
    if cred_ptr == 0 {
        return fail(87);
    }
    // CREDENTIALW (80 bytes on x64):
    // 0: Flags(u32), 4: Type(u32), 8: TargetName(u64), 16: Comment(u64),
    // 24: LastWritten(u64), 32: CredentialBlobSize(u32), 40: CredentialBlob(u64),
    // 48: Persist(u32), 52: AttributeCount(u32), 56: Attributes(u64),
    // 64: TargetAlias(u64), 72: UserName(u64)
    let flags = get::<u32>(cred_ptr).unwrap_or(0);
    let kind = get::<u32>(cred_ptr + 4).unwrap_or(0);
    let target_ptr = get::<u64>(cred_ptr + 8).unwrap_or(0);
    let blob_len = get::<u32>(cred_ptr + 32).unwrap_or(0);
    let blob_ptr = get::<u64>(cred_ptr + 40).unwrap_or(0);
    let persist = get::<u32>(cred_ptr + 48).unwrap_or(0);
    let user_ptr = get::<u64>(cred_ptr + 72).unwrap_or(0);
    if target_ptr == 0 || blob_len > 65536 {
        return fail(87);
    }
    kernel(|_| {
        let Some(target) = wide(target_ptr) else { return fail(87); };
        if target.is_empty() {
            return fail(87);
        }
        let user = if user_ptr != 0 { wide(user_ptr).unwrap_or_default() } else { String::new() };
        let mut blob = alloc::vec![0u8; blob_len as usize];
        if blob_len > 0 && (blob_ptr == 0 || !read_bytes(blob_ptr, &mut blob)) {
            return fail(87);
        }
        let hash = cred_target_hash(&target);
        let res = crate::derpl_bridge::wue_cred_write(hash, kind, persist, blob_len);
        if !res.ok {
            return fail(8);
        }
        let target_w: Vec<u16> = target.encode_utf16().chain(core::iter::once(0)).collect();
        let user_w: Vec<u16> = user.encode_utf16().chain(core::iter::once(0)).collect();
        *CRED_STORE[res.slot as usize].lock() = Some(CredPayload {
            target_w,
            user_w,
            blob,
            flags,
            kind,
            persist,
        });
        1
    })
}
fn CredReadW(target_ptr: u64, kind: u32, _flags: u32, out_cred: u64) -> u32 {
    if target_ptr == 0 || out_cred == 0 {
        return fail(87);
    }
    kernel(|_| {
        let Some(target) = wide(target_ptr) else { return fail(87); };
        let hash = cred_target_hash(&target);
        let found = crate::derpl_bridge::wue_cred_find(hash, kind);
        if !found.ok {
            return fail(1168); // ERROR_NOT_FOUND
        }
        let guard = CRED_STORE[found.slot as usize].lock();
        let Some(entry) = guard.as_ref() else {
            return fail(1168);
        };
        let target_bytes = entry.target_w.len() * 2;
        let user_bytes = entry.user_w.len() * 2;
        let total = 80 + target_bytes + user_bytes + entry.blob.len();
        let buf = rt::alloc(total, true);
        if buf == 0 {
            return fail(8);
        }
        let t_off = buf + 80;
        let u_off = t_off + target_bytes as u64;
        let b_off = u_off + user_bytes as u64;
        copy(t_off, &entry.target_w);
        if entry.user_w.len() > 1 {
            copy(u_off, &entry.user_w);
        }
        if !entry.blob.is_empty() {
            copy(b_off, &entry.blob);
        }
        put(buf, entry.flags);
        put(buf + 4, entry.kind);
        put(buf + 8, t_off);
        put(buf + 32, entry.blob.len() as u32);
        put(buf + 40, if entry.blob.is_empty() { 0u64 } else { b_off });
        put(buf + 48, entry.persist);
        put(buf + 72, if entry.user_w.len() > 1 { u_off } else { 0u64 });
        put(out_cred, buf);
        1
    })
}
fn CredDeleteW(target_ptr: u64, kind: u32, _flags: u32) -> u32 {
    if target_ptr == 0 {
        return fail(87);
    }
    kernel(|_| {
        let Some(target) = wide(target_ptr) else { return fail(87); };
        let hash = cred_target_hash(&target);
        let res = crate::derpl_bridge::wue_cred_delete(hash, kind);
        if !res.ok {
            return fail(1168);
        }
        *CRED_STORE[res.slot as usize].lock() = None;
        1
    })
}
fn EventWrite(_reg: u64, _desc: u64, _count: u32, _data: u64) -> u32 { 0 }
fn RegisterTraceGuidsW(_req: u64, _ctx: u64, _ctrl: u64, _count: u32, _guids: u64, _img: u64, _res: u64, out_h: u64) -> u32 {
    if out_h != 0 { put(out_h, 0x4800_0001u64); }
    0
}
fn UnregisterTraceGuids(_h: u64) -> u32 { 0 }
fn TraceEvent(_h: u64, _ev: u64) -> u32 { 0 }
fn GetTraceLoggerHandle(_buf: u64) -> u64 { 0 }
fn OpenSCManagerW(_m: u64, _db: u64, _access: u32) -> u64 {
    kernel(|_| crate::derpl_bridge::wscm_open_manager())
}
fn OpenServiceW(scm: u64, name: u64, _access: u32) -> u64 {
    let result = kernel(|_| {
        let name = wide(name).ok_or(crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER)?;
        crate::win64_extended::scm_open_service(scm, &name)
    });
    match result {
        Ok(handle) => handle,
        Err(code) => {
            fail(code);
            0
        }
    }
}
fn RegCreateKeyTransactedW(
    hkey: u64, subkey: u64, res: u32, class: u64, opts: u32, sam: u32, sec: u64, out: u64, disp: u64, txn: u64, ext: u64,
) -> u32 {
    crate::win64_registry::RegCreateKeyTransactedW(hkey, subkey, res, class, opts, sam, sec, out, disp, txn, ext)
}
fn RegSetKeyValueW(hkey: u64, subkey: u64, val_name: u64, ty: u32, data: u64, len: u32) -> u32 {
    if subkey == 0 || wide(subkey).is_none_or(|s| s.is_empty()) {
        return crate::win64_registry::RegSetValueExW(hkey, val_name, 0, ty, data, len);
    }
    let mut opened = 0u64;
    let rc = crate::win64_registry::RegCreateKeyExW(
        hkey, subkey, 0, 0, 0, 0x20006, 0, &mut opened as *mut u64 as u64, 0,
    );
    if rc != 0 { return rc; }
    let r = crate::win64_registry::RegSetValueExW(opened, val_name, 0, ty, data, len);
    let _ = crate::win64_registry::RegCloseKey(opened);
    r
}
fn RegDeleteKeyValueW(hkey: u64, subkey: u64, val_name: u64) -> u32 {
    if subkey == 0 || wide(subkey).is_none_or(|s| s.is_empty()) {
        return crate::win64_registry::RegDeleteValueW(hkey, val_name);
    }
    let mut opened = 0u64;
    let rc = crate::win64_registry::RegOpenKeyExW(
        hkey, subkey, 0, 0x20006, &mut opened as *mut u64 as u64,
    );
    if rc != 0 { return rc; }
    let r = crate::win64_registry::RegDeleteValueW(opened, val_name);
    let _ = crate::win64_registry::RegCloseKey(opened);
    r
}
fn RegDeleteTreeW(hkey: u64, subkey: u64) -> u32 {
    crate::win64_registry::RegDeleteTreeW(hkey, subkey)
}
fn RegRenameKey(hkey: u64, subkey: u64, new_name: u64) -> u32 {
    crate::win64_registry::RegRenameKey(hkey, subkey, new_name)
}

// --- shlwapi.dll & api-ms-win-core-path ---
fn PathAppendW(path_buf: u64, more: u64) -> u32 {
    u32::from(more != 0 && path_write(path_buf, 260, path_buf, more, 1) == 0)
}
fn PathMatchSpecW(file_ptr: u64, spec_ptr: u64) -> u32 {
    kernel(|_| {
        let (Some(file), Some(spec)) = (wide(file_ptr), wide(spec_ptr)) else { return 0; };
        u32::from(wat::wat_match_spec(file.as_bytes(), spec.as_bytes()))
    })
}
fn PathCchCanonicalize(out: u64, cap: usize, src: u64) -> i32 {
    path_write(out, cap, 0, src, 2)
}

// --- rpcrt4.dll ---
fn UuidToStringW(uuid_ptr: u64, out_str: u64) -> u32 {
    guid_string(uuid_ptr, out_str, false)
}
fn UuidFromStringW(str_ptr: u64, out_uuid: u64) -> u32 {
    if out_uuid == 0 { return 87; }
    if parse_guid(str_ptr, out_uuid) == 0 { 0 } else { 1705 }
}
fn RpcStringFreeW(ptr_to_str: u64) -> u32 {
    if let Some(p) = get::<u64>(ptr_to_str) {
        if p != 0 {
            let _ = rt::free(p);
            put(ptr_to_str, 0u64);
        }
    }
    0
}

// --- ole32 / combase / winrt ---
fn CoCreateFreeThreadedMarshaler(_outer: u64, out_unk: u64) -> i32 {
    if out_unk != 0 { put(out_unk, 0u64); }
    E_NOINTERFACE
}
fn CoIncrementMTAUsage(out_cookie: u64) -> i32 {
    if out_cookie != 0 { put(out_cookie, 0x4900_0001u64); }
    0
}
fn RoInitialize(mode: u32) -> i32 {
    if mode > 1 { return 0x80070057u32 as i32; }
    init_apartment(mode == 1)
}
fn RoUninitialize() { uninit_apartment(); }
fn RoGetActivationFactory(_class_id: u64, _iid: u64, out_factory: u64) -> i32 {
    if out_factory != 0 { put(out_factory, 0u64); }
    REGDB_E_CLASSNOTREG
}
fn RoGetAgileReference(_opts: u32, _iid: u64, _unk: u64, out_ref: u64) -> i32 {
    if out_ref != 0 { put(out_ref, 0u64); }
    E_NOINTERFACE
}
fn WindowsCreateStringReference(src: u64, len: u32, header: u64, out_hstr: u64) -> i32 {
    if header == 0 || out_hstr == 0 { return 0x8007_0057u32 as i32; }
    // HSTRING_HEADER (24 bytes): flags=1 (reference), length=len, padding, ptr=src
    put(header, 1u32);
    put(header + 4, len);
    put(header + 8, 0u64);
    put(header + 16, src);
    put(out_hstr, header);
    0
}

// --- user32 DPI ---
pub(crate) fn SetProcessDPIAware() -> u32 {
    SetProcessDpiAwarenessContext((-2i64) as u64)
}
pub(crate) fn SetProcessDpiAwarenessContext(ctx: u64) -> u32 {
    if IsValidDpiAwarenessContext(ctx) == 0 { return fail(87); }
    if set_process_dpi_context(ctx as i32) { 1 } else { fail(5) }
}
fn GetThreadDpiAwarenessContext() -> u64 {
    let teb = rt::teb_va();
    let local = if teb == 0 { 0 } else { get::<i32>(teb + TEB_DPI_CONTEXT).unwrap_or(0) };
    effective_dpi_context(local, process_dpi_context()) as u64
}
fn AreDpiAwarenessContextsEqual(a: u64, b: u64) -> u32 {
    u32::from(a == b && IsValidDpiAwarenessContext(a) != 0)
}
fn IsValidDpiAwarenessContext(ctx: u64) -> u32 {
    u32::from(i32::try_from(ctx as i64).ok().and_then(dpi_awareness).is_some())
}
fn GetAwarenessFromDpiAwarenessContext(ctx: u64) -> i32 {
    i32::try_from(ctx as i64).ok().and_then(dpi_awareness).map_or(-1, |a| a as i32)
}
fn GetSystemMetricsForDpi(index:i32,dpi:u32)->i32 {
    kernel(|_|aluminos_win64::window::metric(index,dpi,crate::win64_runtime::primary_output_size()))
}
fn GetWindowDpiAwarenessContext(hwnd: u64) -> u64 {
    kernel(|_| rt::window_dpi_context(hwnd)).map_or_else(|| u64::from(fail(1400)), |v| v as u64)
}
fn GetDpiForWindow(hwnd: u64) -> u32 {
    kernel(|_| crate::win64_runtime::window_effective_dpi(hwnd))
}
fn EnableNonClientDpiScaling(_hwnd: u64) -> u32 { 1 }
fn SetThreadDpiAwarenessContext(ctx: u64) -> u64 {
    let teb = rt::teb_va();
    if teb == 0 || IsValidDpiAwarenessContext(ctx) == 0 { return u64::from(fail(87)); }
    let old = GetThreadDpiAwarenessContext();
    put(teb + TEB_DPI_CONTEXT, ctx as i32);
    old
}

// --- ole32 / combase / winrt extended ---
fn CoGetApartmentType(apt_type: u64, apt_qual: u64) -> i32 {
    if apt_type == 0 || apt_qual == 0 {
        return 0x8007_0057u32 as i32; // E_INVALIDARG
    }
    let r = with_api(|a| wat::wat_apartment(a, rt::full_tid(), 0, 0));
    if r.error != 0 { return r.error as i32; }
    put(apt_type, r.value as u32);
    put(apt_qual, 0u32); // APTTYPEQUALIFIER_NONE
    0
}
fn CoGetCallerTID(tid_out: u64) -> i32 {
    if tid_out != 0 { put(tid_out, rt::tid() as u32); }
    0
}
fn CLSIDFromString(_s: u64, out_clsid: u64) -> i32 {
    parse_guid(_s, out_clsid)
}
fn CoAllowSetForegroundWindow(_unk: u64, _res: u64) -> i32 { 0 }
fn CoRegisterChannelHook(_guid: u64, _hook: u64) -> i32 { 0 }
fn CoRegisterMessageFilter(_new_f: u64, old_f: u64) -> i32 {
    if old_f != 0 { put(old_f, 0u64); }
    0
}
fn CoMarshalInterThreadInterfaceInStream(_riid: u64, _unk: u64, out_stm: u64) -> i32 {
    if out_stm != 0 { put(out_stm, 0u64); }
    E_NOTIMPL
}
fn CoGetInterfaceAndReleaseStream(_stm: u64, _riid: u64, out_v: u64) -> i32 {
    if out_v != 0 { put(out_v, 0u64); }
    E_NOTIMPL
}
fn CreateBindCtx(_res: u32, out_bc: u64) -> i32 {
    if out_bc != 0 { put(out_bc, 0u64); }
    E_NOTIMPL
}
fn CreateStreamOnHGlobal(_hglob: u64, _del: u32, out_stm: u64) -> i32 {
    if out_stm != 0 { put(out_stm, 0u64); }
    E_NOTIMPL
}
fn DoDragDrop(_data: u64, _src: u64, _eff: u32, out_eff: u64) -> i32 {
    if out_eff != 0 { put(out_eff, 0u32); }
    0x0004_0101 // DRAGDROP_S_CANCEL
}
fn OleInitialize(res: u64) -> i32 {
    if res != 0 { return 0x80070057u32 as i32; }
    init_apartment(false)
}
fn OleUninitialize() { uninit_apartment(); }
fn RevokeDragDrop(_hwnd: u64) -> i32 { 0 }
fn OleFlushClipboard() -> i32 { 0 }
fn OleSetClipboard(_data: u64) -> i32 { 0 }
fn RoActivateInstance(_class_id: u64, out_inst: u64) -> i32 {
    if out_inst != 0 { put(out_inst, 0u64); }
    REGDB_E_CLASSNOTREG
}
fn WindowsCreateString(src: u64, len: u32, out_hstr: u64) -> i32 {
    if out_hstr == 0 { return 0x8007_0057u32 as i32; }
    if len == 0 {
        put(out_hstr, 0u64);
        return 0;
    }
    let bytes = 24 + (len as usize + 1) * 2;
    let mem = rt::alloc(bytes, true);
    if mem == 0 { return 0x8007_000Eu32 as i32; }
    let str_ptr = mem + 24;
    if src != 0 {
        let mut tmp = alloc::vec![0u8; (len as usize) * 2];
        if read_bytes(src, &mut tmp) {
            copy(str_ptr, &tmp);
        }
    }
    put(mem, 0u32); // heap-allocated HSTRING
    put(mem + 4, len);
    put(mem + 8, 0u64);
    put(mem + 16, str_ptr);
    put(out_hstr, mem);
    0
}
fn WindowsDeleteString(hstr: u64) -> i32 {
    if hstr != 0 && get::<u32>(hstr).unwrap_or(1) == 0 {
        rt::free(hstr);
    }
    0
}
fn WindowsDuplicateString(hstr: u64, out_hstr: u64) -> i32 {
    if out_hstr == 0 {
        return 0x8007_0057u32 as i32;
    }
    if hstr == 0 {
        put(out_hstr, 0u64);
        return 0;
    }
    let len = get::<u32>(hstr + 4).unwrap_or(0);
    let ptr = get::<u64>(hstr + 16).unwrap_or(0);
    WindowsCreateString(ptr, len, out_hstr)
}
fn WindowsGetStringRawBuffer(hstr: u64, out_len: u64) -> u64 {
    if hstr == 0 {
        if out_len != 0 { put(out_len, 0u32); }
        static EMPTY_W: [u16; 1] = [0];
        return EMPTY_W.as_ptr() as u64;
    }
    let len = get::<u32>(hstr + 4).unwrap_or(0);
    let ptr = get::<u64>(hstr + 16).unwrap_or(0);
    if out_len != 0 { put(out_len, len); }
    ptr
}
fn WindowsCompareStringOrdinal(a: u64, b: u64, out_res: u64) -> i32 {
    if out_res == 0 { return 0x8007_0057u32 as i32; }
    let sa = if a != 0 { wide(get::<u64>(a + 16).unwrap_or(0)).unwrap_or_default() } else { String::new() };
    let sb = if b != 0 { wide(get::<u64>(b + 16).unwrap_or(0)).unwrap_or_default() } else { String::new() };
    let cmp = match sa.cmp(&sb) {
        core::cmp::Ordering::Less => -1i32,
        core::cmp::Ordering::Equal => 0i32,
        core::cmp::Ordering::Greater => 1i32,
    };
    put(out_res, cmp);
    0
}

// --- shell32 extended ---
fn CommandLineToArgvW(cmd_line: u64, num_args: u64) -> u64 {
    if num_args == 0 { return fail(87) as u64; }
    kernel(|_| {
        let cmd: Vec<u8> = wide(cmd_line).unwrap_or_default().encode_utf16().flat_map(u16::to_le_bytes).collect();
        let need = wat::wat_argv(&cmd, 0, &mut []);
        if need.error != 122 { return fail(need.error) as u64; }
        let mut out = alloc::vec![0; need.value as usize];
        let mem = rt::alloc(out.len(), false);
        if mem == 0 { return fail(8) as u64; }
        let result = wat::wat_argv(&cmd, mem, &mut out);
        if result.error != 0 {
            rt::free(mem);
            return fail(result.error) as u64;
        }
        copy(mem, &out);
        put(num_args, result.aux as i32);
        mem
    })
}
fn DragQueryFileW(_hdrop: u64, _idx: u32, _buf: u64, _cch: u32) -> u32 { 0 }
fn GetCurrentProcessExplicitAppUserModelID(out_id: u64) -> i32 {
    if out_id != 0 { put(out_id, 0u64); }
    E_FAIL
}
fn SetCurrentProcessExplicitAppUserModelID(_id: u64) -> i32 { 0 }
fn ILCreateFromPathW(_path: u64) -> u64 { 0 }
fn ILFree(_pidl: u64) {}
fn SHAddToRecentDocs(_flags: u32, _pv: u64) {}
fn SHChangeNotify(_evt: i32, _flags: u32, _item1: u64, _item2: u64) {}
fn SHCreateItemFromParsingName(_path: u64, _pbc: u64, _riid: u64, out: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn SHGetFileInfoW(_path: u64, _attr: u32, psfi: u64, cb: u32, _flags: u32) -> u64 {
    if psfi == 0 || cb < 696 { return 0; }
    kernel(|_| {
        let Some(path) = wide(_path) else { return 0; };
        let mut buf = [0; 696];
        let r = wat::wat_file_info(path.as_bytes(), _attr, _flags, &mut buf);
        if r.error != 0 || !copy(psfi, &buf) { 0 } else { r.value }
    })
}
fn SHGetKnownFolderItem(_rfid: u64, _flags: u32, _tok: u64, _riid: u64, out: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn SHGetSpecialFolderLocation(_hwnd: u64, _csidl: i32, out_pidl: u64) -> i32 {
    if out_pidl != 0 { put(out_pidl, 0u64); }
    E_FAIL
}
fn SHGetPathFromIDListW(_pidl: u64, out_path: u64) -> u32 {
    if out_path != 0 { put(out_path, 0u16); }
    0
}
fn ShellExecuteW(_hwnd: u64, _op: u64, _file: u64, _params: u64, _dir: u64, _show: i32) -> u64 { 2 }
fn ShellExecuteExW(_info: u64) -> u32 { fail(2) }

// --- shlwapi extended ---
fn AssocQueryStringW(_flags: u32, _str: u32, _assoc: u64, _extra: u64, _out: u64, _cch: u64) -> i32 {
    let Some(cap) = get::<u32>(_cch) else { return 0x80070057u32 as i32; };
    kernel(|_| {
        let Some(ext) = wide(_assoc) else { return 0x80070057u32 as i32; };
        let mut data = [0; 520];
        let n = if _out == 0 { 0 } else { cap.min(260) as usize * 2 };
        let r = wat::wat_assoc(_str, ext.as_bytes(), &mut data[..n]);
        if r.value != 0 { put(_cch, r.value as u32); }
        if r.error == 0 { copy(_out, &data[..r.value as usize * 2]); }
        r.error as i32
    })
}
fn IsOS(feature: u32) -> u32 {
    // OS_NT, OS_WIN2000ORGREATER. The local workstation is not domain joined.
    u32::from(matches!(feature, 1 | 7))
}
fn PathCombineW(out: u64, dir: u64, file: u64) -> u64 {
    if path_write(out, 260, dir, file, 0) == 0 { out } else { 0 }
}
fn PathFindExtensionW(path:u64)->u64 {
    path_part(path, 2)
}
fn PathRemoveExtensionW(path:u64) {
    let ext=PathFindExtensionW(path);
    if ext!=0 {put(ext,0u16);}
}
fn PathFindFileNameW(path: u64) -> u64 {
    path_part(path, 1)
}
fn PathIsNetworkPathW(path: u64) -> u32 { kernel(|_| u32::from(wws_path_is_network(wide(path).unwrap_or_default().as_bytes()))) }
fn PathUnExpandEnvStringsW(src: u64, dst: u64, cap: u32) -> u32 {
    if dst == 0 || cap == 0 { return 0; }
    let s = wide(src).unwrap_or_default();
    let _ = write_text(&s, dst, cap);
    1
}
fn StrStrIW(first: u64, srch: u64) -> u64 {
    if first == 0 || srch == 0 { return 0; }
    let hay = wide(first).unwrap_or_default();
    let needle = wide(srch).unwrap_or_default();
    if needle.is_empty() { return first; }
    let hay_l = hay.to_ascii_lowercase();
    let needle_l = needle.to_ascii_lowercase();
    if let Some(byte_pos) = hay_l.find(&needle_l) {
        let utf16_off = hay[..byte_pos].encode_utf16().count() as u64;
        first + utf16_off * 2
    } else {
        0
    }
}

// --- iphlpapi / uxtheme / dwmapi / imm32 / secur32 / wininet / setupapi / wintrust / ole32 / shell32 extra ---
fn NotifyIpInterfaceChange(_fam: u16, _cb: u64, _ctx: u64, _init: u8, out_handle: u64) -> u32 {
    let r = wws_notify_ip_interface_change();
    put(out_handle, r.value);
    r.error
}
fn CancelMibChangeNotify2(_handle: u64) -> u32 { wws_cancel_mib_change_notify2().error }
fn FreeMibTable(mem: u64) {
    let address = wws_free_mib_table(mem);
    if address != 0 { rt::free(address); }
}
fn GetBestInterfaceEx(_dest: u64, out_idx: u64) -> u32 {
    let r = wws_get_best_interface_ex();
    put(out_idx, r.value as u32);
    r.error
}
fn GetIpInterfaceTable(_fam: u16, out_table: u64) -> u32 {
    if out_table == 0 { return 87; }
    let mut bytes = [0; 16];
    let r = wws_get_ip_interface_table(&mut bytes);
    if r.error != 0 { return r.error; }
    let mem = rt::alloc(r.value as usize, false);
    if mem == 0 { return 8; }
    copy(mem, &bytes);
    put(out_table, mem);
    0
}
fn if_indextoname(_idx: u32, name_buf: u64) -> u64 {
    let mut bytes = [0; 16];
    let r = wws_if_indextoname(&mut bytes);
    if r.error != 0 || !copy(name_buf, &bytes[..r.value as usize]) { return 0; }
    name_buf
}
fn BeginPanningFeedback(_hwnd: u64) -> u32 { 0 }
fn EndPanningFeedback(_hwnd: u64, _anim: u32) -> u32 { 0 }
fn UpdatePanningFeedback(_hwnd: u64, _dx: i32, _dy: i32, _inertia: u32) -> u32 { 0 }
fn GetThemeColor(_htheme: u64, _part: i32, _state: i32, _prop: i32, out_color: u64) -> i32 {
    if out_color != 0 { put(out_color, 0u32); }
    E_FAIL
}
fn DwmGetCompositionTimingInfo(_hwnd: u64, info: u64) -> i32 {
    if info != 0 {
        let cb = get::<u32>(info).unwrap_or(0) as usize;
        if cb >= 4 && cb <= 512 {
            let z = alloc::vec![0u8; cb - 4];
            copy(info + 4, &z);
        }
    }
    E_FAIL
}
fn DwmInvalidateIconicBitmaps(_hwnd: u64) -> i32 { 0 }
fn DwmSetIconicLivePreviewBitmap(_hwnd: u64, _hbmp: u64, _pt: u64, _flags: u32) -> i32 { 0 }
fn DwmSetIconicThumbnail(_hwnd: u64, _hbmp: u64, _flags: u32) -> i32 { 0 }
fn ImmGetCompositionFontW(_himc: u64, _lf: u64) -> u32 { 0 }
fn ImmGetCompositionStringA(_himc: u64, _idx: u32, _buf: u64, _len: u32) -> i32 { 0 }
fn ImmGetDefaultIMEWnd(_hwnd: u64) -> u64 { 0 }
fn ImmGetDescriptionW(_hkl: u64, _buf: u64, _len: u32) -> u32 { 0 }
fn ImmGetIMEFileNameW(_hkl: u64, _buf: u64, _len: u32) -> u32 { 0 }
fn ImmGetOpenStatus(_himc: u64) -> u32 { 0 }
fn ImmGetProperty(_hkl: u64, _idx: u32) -> u32 { 0 }
fn ImmNotifyIME(_himc: u64, _action: u32, _idx: u32, _val: u32) -> u32 { 1 }
fn ImmSetCandidateWindow(_himc: u64, _form: u64) -> u32 { 1 }
fn ImmSetCompositionFontW(_himc: u64, _lf: u64) -> u32 { 1 }
fn ImmSetOpenStatus(_himc: u64, _open: u32) -> u32 { 1 }
fn GetUserNameExW(_fmt: u32, buf: u64, size_ptr: u64) -> u32 {
    if size_ptr == 0 { return fail(87); }
    let name = "aluminos";
    let cap = get::<u32>(size_ptr).unwrap_or(0);
    if buf == 0 || (cap as usize) < name.len() + 1 {
        put(size_ptr, (name.len() + 1) as u32);
        return fail(234);
    }
    let _ = write_text(name, buf, cap);
    put(size_ptr, name.len() as u32);
    1
}
fn LsaConnectUntrusted(_out: u64) -> i32 { STATUS_NOT_IMPLEMENTED }
fn LsaDeregisterLogonProcess(_h: u64) -> i32 { 0 }
fn LsaFreeReturnBuffer(_buf: u64) -> i32 { 0 }
fn LsaLogonUser(
    _h: u64, _orig: u64, _ty: u32, _pkg: u32, _auth: u64, _alen: u32, _grp: u64, _src: u64,
    _prof: u64, _plen: u64, _luid: u64, _tok: u64, _quota: u64, _sub: u64,
) -> i32 { STATUS_NOT_IMPLEMENTED }
fn InternetGetConnectedStateExW(flags: u64, _name: u64, _cch: u32, _res: u32) -> u32 {
    let r = wws_internet_connected_state();
    put(flags, r.value as u32);
    u32::from(r.error == 0)
}
fn InternetQueryOptionW(_h: u64, _opt: u32, _buf: u64, _len: u64) -> u32 { fail(wws_internet_query_option().error) }
fn SetupDiGetDevicePropertyW(
    _set: u64, _dev: u64, _key: u64, _ty: u64, _buf: u64, _sz: u32, _req: u64, _flags: u32,
) -> u32 { fail(1168) }
fn WTHelperProvDataFromStateData(_state: u64) -> u64 { 0 }
fn IIDFromString(_s: u64, out_iid: u64) -> i32 {
    parse_guid(_s, out_iid)
}
fn OleDuplicateData(_hsrc: u64, _fmt: u32, _flags: u32) -> u64 { 0 }
fn OleGetClipboard(out_data: u64) -> i32 {
    if out_data != 0 { put(out_data, 0u64); }
    E_FAIL
}
fn OleQueryLinkFromData(_data: u64) -> i32 { 1 } // S_FALSE
fn StgCreateStorageEx(
    _name: u64, _mode: u32, _fmt: u32, _attrs: u32, _opts: u64, _res: u64, _riid: u64, out: u64,
) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn StringFromCLSID(_rclsid: u64, out_str: u64) -> i32 {
    guid_string(_rclsid, out_str, true) as i32
}
fn StringFromIID(riid: u64, out_str: u64) -> i32 { StringFromCLSID(riid, out_str) }
fn SHGetPropertyStoreForWindow(_hwnd: u64, _riid: u64, out: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn SHGetStockIconInfo(_id: u32, _flags: u32, _info: u64) -> i32 { E_NOTIMPL }
fn SHOpenFolderAndSelectItems(_folder: u64, _cidl: u32, _apidl: u64, _flags: u32) -> i32 { E_NOTIMPL }
fn SHParseDisplayName(_name: u64, _pbc: u64, out_pidl: u64, _sfgao: u32, _out_sfgao: u64) -> i32 {
    if out_pidl != 0 { put(out_pidl, 0u64); }
    E_FAIL
}
fn SHQueryUserNotificationState(out_state: u64) -> i32 {
    if out_state != 0 { put(out_state, 5u32); } // QUNS_ACCEPTS_NOTIFICATIONS
    0
}
fn Shell_NotifyIconW(_msg: u32, _data: u64) -> u32 { 0 }

// --- cfgmgr32 / dbghelp / ktmw32 / propsys / windowscodecs / ws2_32 ---
fn CM_Get_Device_Interface_List_SizeW(out_len: u64, _guid: u64, _dev: u64, _flags: u32) -> u32 {
    if out_len != 0 { put(out_len, 1u32); }
    0 // CR_SUCCESS
}
fn CM_Register_Notification(_filter: u64, _ctx: u64, _cb: u64, out_notify: u64) -> u32 {
    if out_notify != 0 { put(out_notify, 0x4A00_0001u64); }
    0
}
fn CM_Unregister_Notification(_notify: u64) -> u32 { 0 }
fn SymFromAddr(_proc: u64, _addr: u64, _disp: u64, _sym: u64) -> u32 { fail(487) }
fn CreateTransaction(_sa: u64, _uow: u64, _opts: u32, _iso: u32, _iso_flags: u32, _to: u32, _desc: u64) -> u64 {
    fail(50);
    u64::MAX
}
fn CommitTransaction(_txn: u64) -> u32 { fail(50) }
fn PSCreateMemoryPropertyStore(_iid: u64, out: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn PSStringFromPropertyKey(pkey: u64, out: u64, cap: u32) -> i32 {
    let Some(raw) = get::<[u8; 20]>(pkey) else { return 0x80070057u32 as i32; };
    if out == 0 { return 0x80070057u32 as i32; }
    let mut text = [0; 100];
    let r = wat::wat_property_key(&raw, &mut text[..cap.min(50) as usize * 2]);
    if r.error == 0 { copy(out, &text[..r.value as usize * 2]); }
    r.error as i32
}
fn SetupDiGetClassDevsExW(
    _guid: u64, _enumerator: u64, _hwnd: u64, _flags: u32,
    _dev_info: u64, _machine: u64, _reserved: u64,
) -> u64 {
    if _machine != 0 || _dev_info != 0 { fail(50); return u64::MAX; }
    crate::win64_extended::setup_devices(_guid, _flags)
}
fn PropVariantToString(_pv: u64, out: u64, cap: u32) -> i32 {
    if out != 0 && cap > 0 { put(out, 0u16); }
    E_NOTIMPL
}
fn VariantCompare(_a: u64, _b: u64) -> i32 { 0 }
fn WICConvertBitmapSource(_fmt: u64, _src: u64, out: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    E_NOTIMPL
}
fn WSASendMsg(_s: u64, _msg: u64, _flags: u32, _sent: u64, _ov: u64, _comp: u64) -> i32 { wws_shell_send_msg() }
fn WSCEnumProtocols(_protos: u64, _buf: u64, len_ptr: u64, err_ptr: u64) -> i32 {
    let r = wws_wsc_enum_protocols();
    put(len_ptr, r.value as u32);
    put(err_ptr, r.error);
    r.value as i32
}
fn WSCGetProviderInfo(_id: u64, _cat: u32, _info: u64, _len: u64, _flags: u32, err: u64) -> i32 {
    let r = wws_wsc_provider_info();
    put(err, r.error);
    if r.error == 0 { r.value as i32 } else { -1 }
}
fn WSCGetProviderPath(_id: u64, _path: u64, _len: u64, err: u64) -> i32 {
    let r = wws_wsc_provider_path();
    put(err, r.error);
    if r.error == 0 { r.value as i32 } else { -1 }
}
// --- dnsapi / dhcpcsvc / urlmon / netapi32 / oleacc / uiautomationcore / ncrypt / credui / winspool / comdlg32 ---
fn NtQuerySection(
    handle: u64,
    info_class: u32,
    info_buf: u64,
    info_len: u32,
    return_len: u64,
) -> i32 {
    let size = if info_class == 0 && info_buf != 0 && info_len >= 24 {
        match kernel(|_| rt::section_size(handle)) {
            Ok(size) => size,
            Err(status) => return status,
        }
    } else { 0 };
    nt_record(info_buf, info_len as usize, return_len, true, |b| wat::wat_nt_section(info_class, size, b)) as i32
}
fn DnsFree(_data: u64, _free_type: u32) { wws_dns_free(); }
fn DnsRecordListFree(_list: u64, _free_type: u32) { wws_dns_record_list_free(); }
fn DnsQuery_A(
    _name: u64, _type: u16, _options: u32, _extra: u64, out_results: u64, _reserved: u64,
) -> i32 {
    let r = wws_dns_query();
    put(out_results, r.value);
    r.error as i32
}
fn DnsQuery_W(
    _name: u64, _type: u16, _options: u32, _extra: u64, out_results: u64, _reserved: u64,
) -> i32 {
    let r = wws_dns_query();
    put(out_results, r.value);
    r.error as i32
}
fn DhcpRequestParams(
    _flags: u32, _reserved: u64, _adapter: u64, _class_id: u64, _send: u64, _recv: u64,
    _buf: u64, out_size: u64, _req_str: u64,
) -> u32 {
    let r = wws_dhcp_request_params();
    put(out_size, r.value as u32);
    r.error
}
fn CoInternetParseUrl(
    _url: u64, _action: u32, _flags: u32, _out: u64, _out_chars: u32, _written: u64, _reserved: u32,
) -> i32 {
    if !matches!(_action, 7 | 8 | 12 | 13) { return E_NOTIMPL; }
    kernel(|_| {
        let Some(url) = wide(_url) else { return 0x80070057u32 as i32; };
        let mut data = alloc::vec![0; url.len() * 3 + 1];
        let r = wat::wat_url_escape(url.as_bytes(), matches!(_action, 7 | 13), &mut data);
        if r.error != 0 { return 0x80070057u32 as i32; }
        let Ok(text) = core::str::from_utf8(&data[..r.value as usize - 1]) else { return 0x80070057u32 as i32; };
        let n = text.encode_utf16().count() as u32;
        if _out == 0 || n >= _out_chars { put(_written, n + 1); return 1; }
        put(_written, n);
        write_text(text, _out, _out_chars);
        0
    })
}
fn CreateUri(_uri: u64, _flags: u32, _reserved: u64, out_uri: u64) -> i32 {
    let r = wws_create_uri();
    put(out_uri, r.value);
    r.error as i32
}
fn NetApiBufferFree(_buf: u64) -> u32 { wws_net_api_buffer_free().error }
fn NetUserGetInfo(_server: u64, _user: u64, _level: u32, out_buf: u64) -> u32 {
    let r = wws_net_user_get_info();
    put(out_buf, r.value);
    r.error
}
fn CreateStdAccessibleObject(_hwnd: u64, _obj_id: i32, _riid: u64, out_obj: u64) -> i32 {
    if out_obj != 0 {
        put(out_obj, 0u64);
    }
    E_NOTIMPL
}
fn LresultFromObject(_riid: u64, _wparam: u64, _punk: u64) -> isize {
    0
}
fn UiaClientsAreListening() -> i32 {
    0
}
fn UiaGetReservedMixedAttributeValue(out_val: u64) -> i32 {
    if out_val != 0 {
        put(out_val, 0u64);
    }
    E_NOTIMPL
}
fn UiaGetReservedNotSupportedValue(out_val: u64) -> i32 {
    if out_val != 0 {
        put(out_val, 0u64);
    }
    E_NOTIMPL
}
fn UiaHostProviderFromHwnd(_hwnd: u64, out_prov: u64) -> i32 {
    if out_prov != 0 {
        put(out_prov, 0u64);
    }
    E_NOTIMPL
}
fn UiaRaiseAutomationEvent(_prov: u64, _id: i32) -> i32 {
    E_NOTIMPL
}
fn UiaRaiseAutomationPropertyChangedEvent(_prov: u64, _id: i32, _old: u64, _new: u64) -> i32 {
    E_NOTIMPL
}
fn UiaDisconnectAllProviders() -> i32 {
    0
}
fn UiaRaiseNotificationEvent(
    _prov: u64, _kind: i32, _proc: i32, _display: u64, _activity: u64,
) -> i32 {
    0
}
fn UiaRaiseStructureChangedEvent(_prov: u64, _ty: i32, _id: u64, _len: i32) -> i32 {
    0
}
fn UiaReturnRawElementProvider(_hwnd: u64, _wparam: u64, _lparam: u64, _el: u64) -> isize {
    0
}
fn NCryptFreeObject(_obj: u64) -> i32 {
    0
}
fn NCryptOpenStorageProvider(prov_out: u64, _name: u64, _flags: u32) -> i32 {
    if prov_out != 0 {
        put(prov_out, 0u64);
    }
    0x8009_0029u32 as i32 // NTE_NOT_SUPPORTED
}
fn NCryptCreatePersistedKey(
    _prov: u64, key_out: u64, _alg: u64, _name: u64, _spec: u32, _flags: u32,
) -> i32 {
    if key_out != 0 {
        put(key_out, 0u64);
    }
    0x8009_0029u32 as i32
}
fn NCryptDeleteKey(_key: u64, _flags: u32) -> i32 {
    0
}
fn NCryptExportKey(
    _key: u64, _export_key: u64, _blob_type: u64, _params: u64, _out: u64, _out_len: u32,
    res_len: u64, _flags: u32,
) -> i32 {
    if res_len != 0 {
        put(res_len, 0u32);
    }
    0x8009_0029u32 as i32
}
fn NCryptFinalizeKey(_key: u64, _flags: u32) -> i32 {
    0x8009_0029u32 as i32
}
fn NCryptImportKey(
    _prov: u64, _import_key: u64, _blob_type: u64, _params: u64, key_out: u64,
    _data: u64, _data_len: u32, _flags: u32,
) -> i32 {
    if key_out != 0 {
        put(key_out, 0u64);
    }
    0x8009_0029u32 as i32
}
fn NCryptSetProperty(_obj: u64, _prop: u64, _in: u64, _in_len: u32, _flags: u32) -> i32 {
    0x8009_0029u32 as i32
}
fn NCryptSignHash(
    _key: u64, _pad: u64, _hash: u64, _hash_len: u32, _sig: u64, _sig_len: u32,
    out_len: u64, _flags: u32,
) -> i32 {
    if out_len != 0 {
        put(out_len, 0u32);
    }
    0x8009_0029u32 as i32 // NTE_NOT_SUPPORTED
}
fn CredUIPromptForWindowsCredentialsW(
    _info: u64, _auth_err: u32, _pkg: u64, _in_buf: u64, _in_size: u32,
    out_buf: u64, out_size: u64, _save: u64, _flags: u32,
) -> u32 {
    if out_buf != 0 {
        put(out_buf, 0u64);
    }
    if out_size != 0 {
        put(out_size, 0u32);
    }
    1223 // ERROR_CANCELLED
}
fn ClosePrinter(_h: u64) -> i32 {
    1
}
fn DeviceCapabilitiesW(_dev: u64, _port: u64, _cap: u16, _out: u64, _dm: u64) -> i32 {
    -1
}
fn DocumentPropertiesW(
    _hwnd: u64, _hprinter: u64, _dev: u64, _dm_out: u64, _dm_in: u64, _mode: u32,
) -> i32 {
    -1
}
fn EnumPrintersW(
    _flags: u32, _name: u64, _level: u32, _buf: u64, _cb: u32, needed: u64, returned: u64,
) -> i32 {
    if needed != 0 {
        put(needed, 0u32);
    }
    if returned != 0 {
        put(returned, 0u32);
    }
    1
}
fn OpenPrinterW(_name: u64, out_h: u64, _defaults: u64) -> u32 {
    if out_h != 0 {
        put(out_h, 0u64);
    }
    fail(1801) // ERROR_INVALID_PRINTER_NAME
}
fn ChooseColorW(_cc: u64) -> i32 {
    0
}
fn PrintDlgExW(_pd: u64) -> i32 {
    E_FAIL
}
// --- dsound.dll ---
fn DirectSoundCreate(_guid: u64, out: u64, _unk: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    0x8878_0078u32 as i32 // DSERR_NODRIVER
}
fn DirectSoundEnumerateA(_cb: u64, _ctx: u64) -> i32 { 0 }
fn DirectSoundEnumerateW(_cb: u64, _ctx: u64) -> i32 { 0 }
fn DirectSoundCaptureCreate(_guid: u64, out: u64, _unk: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    0x8878_0078u32 as i32
}
fn DirectSoundCaptureEnumerateA(_cb: u64, _ctx: u64) -> i32 { 0 }
fn DirectSoundCaptureEnumerateW(_cb: u64, _ctx: u64) -> i32 { 0 }
fn GetDeviceID(_src: u64, dst: u64) -> i32 {
    if dst != 0 { copy(dst, &[0u8; 16]); }
    0x8878_0078u32 as i32
}
fn DirectSoundFullDuplexCreate(
    _cap_guid: u64, _ren_guid: u64, _cap_desc: u64, _buf_desc: u64, _hwnd: u64,
    _level: u32, out_fd: u64, out_cap: u64, out_buf: u64, _unk: u64,
) -> i32 {
    if out_fd != 0 { put(out_fd, 0u64); }
    if out_cap != 0 { put(out_cap, 0u64); }
    if out_buf != 0 { put(out_buf, 0u64); }
    0x8878_0078u32 as i32
}
fn DirectSoundCreate8(_guid: u64, out: u64, _unk: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    0x8878_0078u32 as i32
}
fn DirectSoundCaptureCreate8(_guid: u64, out: u64, _unk: u64) -> i32 {
    if out != 0 { put(out, 0u64); }
    0x8878_0078u32 as i32
}
}

pub(crate) fn resolve(api: ExtendedWin32Api) -> Option<*const ()> {
    static BANK: spin::Once<[u64; 342]> = spin::Once::new();
    let addresses = BANK.call_once(|| crate::win64_extended::thunk_bank![
        AttachConsole, CompareFileTime, CreateMemoryResourceNotification, CreateRemoteThread,
        CreateWaitableTimerExA, GetApplicationRestartSettings, GetComputerNameExA,
        GetComputerNameW, GetCurrentApplicationUserModelId, GetCurrentPackageFamilyName,
        GetCurrentPackageFullName, GetDateFormatA, GetFileAttributesExA,
        GetNamedPipeServerProcessId, GetNamedPipeClientProcessId, GetProcessHandleCount,
        GetProcessHeaps, GetProcessIdOfThread, GetProcessMitigationPolicy,
        GetQueuedCompletionStatusEx, GetSystemTimes, GetSystemWindowsDirectoryW, GetTimeFormatA,
        GetTimeZoneInformationForYear, GetUserDefaultLangID, GetUserPreferredUILanguages,
        GetVolumeInformationA, GetVolumeInformationW, GlobalReAlloc, GlobalSize, HeapLock,
        HeapUnlock, IsBadReadPtr, IsProcessInJob, K32GetMappedFileNameW,
        K32GetProcessImageFileNameW, K32QueryWorkingSet, OpenSemaphoreA, OpenSemaphoreW,
        PathCchCanonicalize, PowerClearRequest, PowerCreateRequest, PowerSetRequest,
        PrefetchVirtualMemory, QueryDosDeviceW, QueryInformationJobObject,
        QueryUnbiasedInterruptTimePrecise, QueryProcessCycleTime, QueryThreadCycleTime,
        QueryUnbiasedInterruptTime, RegisterApplicationRestart, SetCommState, SetCommTimeouts,
        SetDefaultDllDirectories, SetDllDirectoryW, SetProcessDEPPolicy,
        SetProcessMitigationPolicy, SetProcessShutdownParameters, SetThreadErrorMode,
        SignalObjectAndWait, TerminateJobObject, TransactNamedPipe, TrySubmitThreadpoolCallback,
        UnregisterApplicationRestart, WTSGetActiveConsoleSessionId,
        WaitForThreadpoolWaitCallbacks, WaitNamedPipeA, WerRegisterRuntimeExceptionModule,
        WerUnregisterRuntimeExceptionModule, WriteProcessMemory, lstrcatW, lstrcmpiW, lstrcpyW,
        lstrcpynW, GetDllDirectoryW, GetThreadDpiAwarenessContext, GetWindowDpiAwarenessContext,
        AreDpiAwarenessContextsEqual, IsValidDpiAwarenessContext,
        GetAwarenessFromDpiAwarenessContext, GetSystemMetricsForDpi, GetDpiForWindow,
        EnableNonClientDpiScaling, SetThreadDpiAwarenessContext, CommandLineToArgvW,
        DragQueryFileW, GetCurrentProcessExplicitAppUserModelID, ILCreateFromPathW, ILFree,
        SHAddToRecentDocs, SHChangeNotify, SHCreateItemFromParsingName, SHGetFileInfoW,
        SHGetKnownFolderItem, SHGetPathFromIDListW, SHGetPropertyStoreForWindow,
        SHGetSpecialFolderLocation, SHGetStockIconInfo, SHOpenFolderAndSelectItems,
        SHParseDisplayName, SHQueryUserNotificationState,
        SetCurrentProcessExplicitAppUserModelID, ShellExecuteExW, ShellExecuteW,
        Shell_NotifyIconW, AssocQueryStringW, IsOS, PathAppendW, PathCombineW, PathFindFileNameW,
        PathFindExtensionW, PathRemoveExtensionW, PathIsNetworkPathW, PathMatchSpecW,
        PathUnExpandEnvStringsW, StrStrIW, SymFromAddr, BuildTrusteeWithSidW,
        ConvertSidToStringSidA, ConvertSidToStringSidW, ConvertStringSidToSidA,
        ConvertStringSidToSidW, CopySid, CreatePrivateObjectSecurityEx, CreateWellKnownSid,
        CredDeleteA, CredFree, CredReadA, CredWriteA, DestroyPrivateObjectSecurity,
        crate::win64_security::DuplicateToken, EqualSid, EventWrite,
        crate::win64_security::GetNamedSecurityInfoW, GetSecurityDescriptorDacl,
        GetTraceLoggerHandle, LogonUserW, LookupAccountNameW, LsaNtStatusToWinError,
        OpenSCManagerW, OpenServiceW, RegCreateKeyTransactedW, RegDeleteKeyValueW,
        RegDeleteTreeW, RegRenameKey, RegSetKeyValueW, RegisterTraceGuidsW, SetEntriesInAclW,
        crate::win64_security::SetNamedSecurityInfoW, SetThreadToken, TraceEvent,
        UnregisterTraceGuids, CredDeleteW, CredReadW, CredWriteW, CLSIDFromString,
        CoAllowSetForegroundWindow, CoCreateFreeThreadedMarshaler, CoGetApartmentType,
        CoGetCallerTID, CoGetInterfaceAndReleaseStream, CoIncrementMTAUsage,
        CoMarshalInterThreadInterfaceInStream, CoRegisterChannelHook, CoRegisterMessageFilter,
        CreateBindCtx, CreateStreamOnHGlobal, DoDragDrop, IIDFromString, OleDuplicateData,
        OleFlushClipboard, OleGetClipboard, OleInitialize, OleQueryLinkFromData, OleSetClipboard,
        OleUninitialize, RevokeDragDrop, RoActivateInstance, RoInitialize, RoUninitialize,
        RoGetActivationFactory, RoGetAgileReference, StgCreateStorageEx, StringFromCLSID,
        StringFromIID, WindowsCompareStringOrdinal, WindowsCreateString,
        WindowsCreateStringReference, WindowsDeleteString, WindowsDuplicateString,
        WindowsGetStringRawBuffer, SetupDiGetDevicePropertyW, SetupDiGetClassDevsExW,
        NtAllocateVirtualMemory, NtCancelIoFileEx, NtClose, NtDeviceIoControlFile,
        NtDuplicateObject, NtFlushBuffersFileEx, NtFlushInstructionCache, NtFreeVirtualMemory,
        NtMapViewOfSection, NtOpenDirectoryObject, NtOpenFile, NtProtectVirtualMemory,
        NtQueryDirectoryFile, NtQueryDirectoryFileEx, NtQueryDirectoryObject,
        NtQueryInformationThread, NtQueryObject, NtQueryPerformanceCounter, NtQuerySection,
        NtQueryVirtualMemory, NtReadVirtualMemory, NtSetInformationProcess,
        NtSetInformationThread, NtUnmapViewOfSection, NtYieldExecution,
        RtlAcquireSRWLockExclusive, RtlAcquireSRWLockShared, RtlAddGrowableFunctionTable,
        RtlAllocateHeap, RtlAnsiStringToUnicodeString, RtlCompareMemory, RtlCompareUnicodeString,
        RtlDosPathNameToNtPathName_U_WithStatus, RtlDuplicateUnicodeString,
        RtlEqualUnicodeString, RtlFreeHeap, RtlFreeUnicodeString, RtlGetLastNtStatus,
        RtlGetLastWin32Error, RtlInitAnsiString, RtlInitUnicodeString,
        RtlQueryPerformanceCounter, RtlReAllocateHeap, RtlReleaseSRWLockExclusive,
        RtlReleaseSRWLockShared, RtlRunOnceInitialize, RtlSetLastWin32Error,
        RtlSleepConditionVariableSRW, RtlWakeAllConditionVariable, WSASendMsg, WSCEnumProtocols,
        WSCGetProviderInfo, WSCGetProviderPath, CM_Get_Device_Interface_List_SizeW,
        CM_Register_Notification, CM_Unregister_Notification, CancelMibChangeNotify2,
        FreeMibTable, GetBestInterfaceEx, GetIpInterfaceTable, NotifyIpInterfaceChange,
        if_indextoname, InternetGetConnectedStateExW, InternetQueryOptionW, GetUserNameExW,
        crate::win64_crypto::InitSecurityInterfaceW, LsaConnectUntrusted,
        LsaDeregisterLogonProcess, LsaFreeReturnBuffer, LsaLogonUser,
        DwmGetCompositionTimingInfo, DwmInvalidateIconicBitmaps, DwmSetIconicLivePreviewBitmap,
        DwmSetIconicThumbnail, ImmGetCompositionFontW, ImmGetCompositionStringA,
        ImmGetDefaultIMEWnd, ImmGetDescriptionW, ImmGetIMEFileNameW, ImmGetOpenStatus,
        ImmGetProperty, ImmNotifyIME, ImmSetCandidateWindow, ImmSetCompositionFontW,
        ImmSetOpenStatus, BeginPanningFeedback, EndPanningFeedback, GetThemeColor,
        UpdatePanningFeedback, crate::win64_dwrite::dwrite_create_factory_ptr,
        WTHelperProvDataFromStateData, RpcStringFreeW, UuidFromStringW, UuidToStringW,
        PSCreateMemoryPropertyStore, PropVariantToString, PSStringFromPropertyKey,
        VariantCompare, CommitTransaction, CreateTransaction, WICConvertBitmapSource, DnsFree,
        DnsQuery_A, DnsQuery_W, DnsRecordListFree, DhcpRequestParams, CoInternetParseUrl,
        CreateUri, NetApiBufferFree, NetUserGetInfo, CreateStdAccessibleObject,
        LresultFromObject, UiaClientsAreListening, UiaDisconnectAllProviders,
        UiaGetReservedMixedAttributeValue, UiaGetReservedNotSupportedValue,
        UiaHostProviderFromHwnd, UiaRaiseAutomationEvent, UiaRaiseAutomationPropertyChangedEvent,
        UiaRaiseNotificationEvent, UiaRaiseStructureChangedEvent, UiaReturnRawElementProvider,
        NCryptCreatePersistedKey, NCryptDeleteKey, NCryptExportKey, NCryptFinalizeKey,
        NCryptFreeObject, NCryptImportKey, NCryptOpenStorageProvider, NCryptSetProperty,
        NCryptSignHash, CredUIPromptForWindowsCredentialsW, ClosePrinter, DeviceCapabilitiesW,
        DocumentPropertiesW, EnumPrintersW, OpenPrinterW, ChooseColorW, PrintDlgExW,
        DirectSoundCreate, DirectSoundEnumerateA, DirectSoundEnumerateW,
        DirectSoundCaptureCreate, DirectSoundCaptureEnumerateA, DirectSoundCaptureEnumerateW,
        GetDeviceID, DirectSoundFullDuplexCreate, DirectSoundCreate8, DirectSoundCaptureCreate8,
    ]);
    match wat::wat_route(false, api as u32).value {
        2 => Some(wat::wat_resolve(false, api as u32, &[], addresses, &[]) as *const ()),
        0 => crate::win64_user_gdi_ext::resolve(api),
        _ => None,
    }
}
