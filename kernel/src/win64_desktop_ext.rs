#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Additional Win32 desktop, shell, multimedia, registry, and system APIs for
//! 64-bit Windows applications.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::window_desktop::{self as wd, safe};
use aluminos_win64::extended_abi::ExtendedWin32Api;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use spin::Mutex;

use crate::arch::win64::win64_fn;
use crate::win64_extended::{
    ansi, copy, fail, get, kernel, put, read_bytes, wide, write_ansi,
};
use crate::win64_runtime::cp2077 as rt;

static NEXT_FONT_HANDLE: AtomicU64 = AtomicU64::new(0x5600_0001);
static NEXT_CERT_STORE: AtomicU64 = AtomicU64::new(0x5800_0001);
static NEXT_TEMP_SEQ: AtomicU32 = AtomicU32::new(1);

#[repr(C)]
struct Win32QueryServiceConfigW {
    service_type: u32,
    start_type: u32,
    error_control: u32,
    _pad0: u32,
    binary_path_name: u64,
    load_order_group: u64,
    tag_id: u32,
    _pad1: u32,
    dependencies: u64,
    service_start_name: u64,
    display_name: u64,
}

fn encode_query_service_config_w(
    binary_path: &str,
    display_name: &str,
    base_addr: u64,
    buf_size: u32,
) -> Result<Vec<u8>, (u32, u32)> {
    use core::mem::{offset_of, size_of};
    let strings = [
        (offset_of!(Win32QueryServiceConfigW, binary_path_name), binary_path),
        (offset_of!(Win32QueryServiceConfigW, service_start_name), "LocalSystem"),
        (offset_of!(Win32QueryServiceConfigW, display_name), display_name),
    ];
    let header = size_of::<Win32QueryServiceConfigW>();
    let bytes = header
        + strings
            .iter()
            .map(|(_, s)| 2 * (s.encode_utf16().count() + 1))
            .sum::<usize>();
    let needed = u32::try_from(bytes)
        .map_err(|_| (crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER, 0))?;
    if buf_size < needed {
        return Err((crate::derpl_bridge::WSCM_ERR_INSUFFICIENT_BUFFER, needed));
    }
    if base_addr == 0 || base_addr.checked_add(bytes as u64 - 1).is_none() {
        return Err((crate::derpl_bridge::WSCM_ERR_INVALID_PARAMETER, 0));
    }
    let mut out = alloc::vec![0u8; header];
    out.reserve(bytes - header);
    out[..4].copy_from_slice(&crate::derpl_bridge::WSCM_WIN32_OWN_PROCESS.to_le_bytes());
    out[4..8].copy_from_slice(&crate::derpl_bridge::WSCM_DEMAND_START.to_le_bytes());
    out[8..12].copy_from_slice(&crate::derpl_bridge::WSCM_ERROR_NORMAL.to_le_bytes());
    for (field, text) in strings {
        let ptr = base_addr + out.len() as u64;
        out[field..field + 8].copy_from_slice(&ptr.to_le_bytes());
        for unit in text.encode_utf16().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    Ok(out)
}

struct CertContextRecord {
    der: Vec<u8>,
    der_ptr: u64,
    der_len: u32,
    enc_type: u32,
    info_ptr: u64,
    refs: u32,
}

struct CertChainRecord {
    rgp_chain_ptr: u64,
    simple_ptr: u64,
    rgp_elem_ptr: u64,
    elem_ptrs: Vec<u64>,
    cert_ctxs: Vec<u64>,
    status: u32,
    leaf_der: Vec<u8>,
}

struct CertState {
    stores: BTreeMap<u64, Vec<u64>>,
    contexts: BTreeMap<u64, CertContextRecord>,
    chains: BTreeMap<u64, CertChainRecord>,
}

impl CertState {
    const fn new() -> Self {
        Self {
            stores: BTreeMap::new(),
            contexts: BTreeMap::new(),
            chains: BTreeMap::new(),
        }
    }
}

static CERT_STATE: Mutex<CertState> = Mutex::new(CertState::new());

pub(crate) fn reset_process_state() {
    let mut state = CERT_STATE.lock();
    state.stores.clear();
    state.contexts.clear();
    state.chains.clear();
}

fn cert_alloc_context(enc_type: u32, der: &[u8], store: u64) -> u64 {
    if der.is_empty() {
        return 0;
    }
    let copy_buf = rt::alloc(der.len(), false);
    if copy_buf == 0 {
        return 0;
    }
    copy(copy_buf, der);
    let info_ptr = rt::alloc(208, true);
    if info_ptr == 0 {
        rt::free(copy_buf);
        return 0;
    }
    let ctx = rt::alloc(48, true);
    if ctx == 0 {
        rt::free(info_ptr);
        rt::free(copy_buf);
        return 0;
    }
    put(ctx, enc_type);
    put(ctx + 8, copy_buf);
    put(ctx + 16, der.len() as u32);
    put(ctx + 24, info_ptr);
    put(ctx + 32, store);
    CERT_STATE.lock().contexts.insert(
        ctx,
        CertContextRecord {
            der: der.to_vec(),
            der_ptr: copy_buf,
            der_len: der.len() as u32,
            enc_type,
            info_ptr,
            refs: 1,
        },
    );
    ctx
}

fn cert_release_context(ctx: u64) {
    if ctx == 0 {
        return;
    }
    let free_ptrs = {
        let mut state = CERT_STATE.lock();
        if let Some(rec) = state.contexts.get_mut(&ctx) {
            if rec.refs > 1 {
                rec.refs -= 1;
                None
            } else {
                let removed = state.contexts.remove(&ctx).unwrap();
                Some((removed.der_ptr, removed.info_ptr))
            }
        } else {
            None
        }
    };
    if let Some((der_ptr, info_ptr)) = free_ptrs {
        rt::free(der_ptr);
        rt::free(info_ptr);
        rt::free(ctx);
    }
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NO_MORE_FILES: u32 = 18;
const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
const S_OK: i32 = 0;
const MMSYSERR_NODRIVER: u32 = 6;
const MMSYSERR_INVALHANDLE: u32 = 5;
const MMSYSERR_NOTSUPPORTED: u32 = 8;

fn write_ansi_capped(dst: u64, cap: usize, text: &str) -> u32 {
    if dst == 0 || cap == 0 {
        return 0;
    }
    let bytes = text.as_bytes();
    let n = bytes.len().min(cap - 1);
    if n > 0 {
        copy(dst, &bytes[..n]);
    }
    put(dst + n as u64, 0u8);
    n as u32
}

fn write_wide_capped(dst: u64, cap: usize, text: &str) -> u32 {
    if dst == 0 || cap == 0 {
        return 0;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let n = units.len().min(cap - 1);
    if n > 0 {
        copy(dst, &units[..n]);
    }
    put(dst + (n * 2) as u64, 0u16);
    n as u32
}

fn read_file_head(teb: u64, path: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let h = rt::open_file_win(teb, path, 0x8000_0000, 3);
    if h == 0 || h == u64::MAX {
        return None;
    }
    let sz = rt::file_size(h).unwrap_or(0).min(max_bytes as u64) as usize;
    let mut out = vec![0u8; sz];
    if sz > 0 {
        let got = rt::read_file_raw(h, out.as_mut_ptr() as u64, sz as u32, Some(0)).unwrap_or(0) as usize;
        out.truncate(got);
    }
    let _ = rt::close_handle(h);
    Some(out)
}

fn read_ini_value(teb: u64, path: &str, section: &str, key: &str) -> Option<String> {
    let bytes = read_file_head(teb, path, 256 * 1024)?;
    let text = core::str::from_utf8(&bytes).ok()?;
    let mut in_section = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            in_section = name.eq_ignore_ascii_case(section);
            continue;
        }
        if in_section {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    let val = v.trim().trim_matches('"');
                    return Some(String::from(val));
                }
            }
        }
    }
    None
}

fn desktop_read_access(pid: u32, desk: u64) -> u32 {
    let info = crate::derpl_bridge::wuo_query_handle(pid, desk);
    wd::wwd_desktop_read_access(desk, info.error == 0, info.desktop, info.granted)
}

#[test]
fn desktop_enumeration_checks_type_owner_and_read_rights() {
    use aluminos_win64::window::{INPUT_DESKTOP, WINDOW_STATION};
    let pid = 7501;
    let create = |desktop, name, rights| {
        let obj = crate::derpl_bridge::wuo_commit_create(
            pid, desktop, name, false, rights, 3, true, WINDOW_STATION,
        );
        assert_eq!(obj.error, 0);
        obj.handle
    };
    let allowed = create(true, 101, 3);
    let restricted = create(true, 102, 2);
    let station = create(false, 103, 3);
    for desk in [0, INPUT_DESKTOP, wd::wwd_open_desktop_a(), allowed] {
        assert_eq!(desktop_read_access(pid, desk), 0);
    }
    assert_eq!(desktop_read_access(pid, restricted), 5);
    assert_eq!(desktop_read_access(pid, station), 6);
    assert_eq!(desktop_read_access(pid + 1, allowed), 6);
    crate::derpl_bridge::wuo_retire_process(pid);
    assert_eq!(desktop_read_access(pid, allowed), 6);
}

fn variant(dst: u64, src: u64, change: bool, vt: u16) -> i32 {
    let Some(input) = get::<[u8; 24]>(src) else { return E_INVALIDARG };
    let mut output = [0; 24];
    let result = safe::wwd_variant_copy(&input, &mut output, change, vt);
    if result == 0 && !put(dst, output) { return E_INVALIDARG; }
    result as i32
}

fn change_display(mode: u64, flags: u32, wide: bool) -> i32 {
    let mut size = wd::Size::default();
    let mut fields = 0;
    if mode != 0 {
        let offset = if wide { 72 } else { 40 };
        let Some(address) = mode.checked_add(offset) else { return -2 };
        fields = get(address).unwrap_or(0);
        if fields & 0x180000 != 0 {
            let Some(address) = mode.checked_add(if wide { 172 } else { 108 }) else { return -2 };
            let Some(value) = get(address) else { return -2 };
            size = value;
        }
    }
    wd::wwd_change_display_settings(mode == 0, fields, size, flags)
}

win64_fn! {
// ---------------------------------------------------------------------------
// kernel32.dll
// ---------------------------------------------------------------------------

fn MulDiv(n_number: i32, n_numerator: i32, n_denominator: i32) -> i32 {
    if n_denominator == 0 {
        return -1;
    }
    let prod = i64::from(n_number) * i64::from(n_numerator);
    let den = i64::from(n_denominator);
    let half = (den.abs()) / 2;
    let adjusted = if (prod >= 0) == (den >= 0) {
        prod.saturating_add(if den > 0 { half } else { -half })
    } else {
        prod.saturating_sub(if den > 0 { half } else { -half })
    };
    let q = adjusted / den;
    i32::try_from(q).unwrap_or(-1)
}

fn IsBadWritePtr(lp: u64, ucb: usize) -> i32 {
    if ucb == 0 {
        return 0;
    }
    i32::from(lp < 0x10000)
}

fn FoldStringW(
    _flags: u32,
    src_ptr: u64,
    src_len: i32,
    dst_ptr: u64,
    dst_len: i32,
) -> i32 {
    if src_ptr == 0 || dst_len < 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|_| {
        let mut units = Vec::new();
        if src_len < 0 {
            let mut off = 0u64;
            while off < 65536 {
                let u = get::<u16>(src_ptr + off * 2).unwrap_or(0);
                units.push(u);
                if u == 0 {
                    break;
                }
                off += 1;
            }
        } else {
            let n = (src_len as usize).min(65536);
            for i in 0..n {
                units.push(get::<u16>(src_ptr + (i * 2) as u64).unwrap_or(0));
            }
        }
        let needed = units.len() as i32;
        if dst_len == 0 {
            return needed;
        }
        if dst_ptr == 0 || dst_len < needed {
            fail(ERROR_INSUFFICIENT_BUFFER);
            return 0;
        }
        copy(dst_ptr, &units);
        needed
    })
}

fn GetDriveTypeA(root_ptr: u64) -> u32 {
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_FIXED: u32 = 3;
    if root_ptr == 0 {
        return DRIVE_FIXED;
    }
    kernel(|_| {
        let Some(s) = ansi(root_ptr) else {
            return DRIVE_NO_ROOT_DIR;
        };
        let b = s.as_bytes();
        if b.is_empty() || b[0].eq_ignore_ascii_case(&b'c') || b[0] == b'/' || b[0] == b'\\' {
            DRIVE_FIXED
        } else {
            DRIVE_NO_ROOT_DIR
        }
    })
}

fn GetLogicalDriveStringsA(buf_len: u32, buf_ptr: u64) -> u32 {
    const DRIVES: &[u8] = b"C:\\\0\0";
    if buf_ptr == 0 || (buf_len as usize) < DRIVES.len() {
        return DRIVES.len() as u32;
    }
    copy(buf_ptr, DRIVES);
    (DRIVES.len() - 1) as u32
}

fn GetVolumeNameForVolumeMountPointW(
    _mount_ptr: u64,
    vol_ptr: u64,
    vol_cch: u32,
) -> i32 {
    const VOL: &str = r"\\?\Volume{00000000-0000-0000-0000-000000000001}\";
    if vol_ptr == 0 || (vol_cch as usize) <= VOL.len() {
        fail(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    kernel(|_| {
        let _ = write_wide_capped(vol_ptr, vol_cch as usize, VOL);
        1
    })
}

fn GetTempFileNameA(
    path_ptr: u64,
    prefix_ptr: u64,
    unique: u32,
    out_ptr: u64,
) -> u32 {
    if path_ptr == 0 || out_ptr == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|_| {
        let dir = ansi(path_ptr).unwrap_or_else(|| String::from(r"C:\tmp"));
        let pfx = if prefix_ptr != 0 {
            ansi(prefix_ptr).unwrap_or_else(|| String::from("tmp"))
        } else {
            String::from("tmp")
        };
        let pfx3: String = pfx.chars().take(3).collect();
        let id = if unique != 0 {
            unique & 0xFFFF
        } else {
            (NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed) & 0xFFFF).max(1)
        };
        let sep = if dir.ends_with('\\') || dir.ends_with('/') { "" } else { "\\" };
        let full = format!("{dir}{sep}{pfx3}{id:04X}.TMP");
        let _ = write_ansi(&full, out_ptr, 260);
        id
    })
}

fn GetPrivateProfileStringA(
    app_ptr: u64,
    key_ptr: u64,
    default_ptr: u64,
    out_ptr: u64,
    out_size: u32,
    file_ptr: u64,
) -> u32 {
    if out_ptr == 0 || out_size == 0 {
        return 0;
    }
    kernel(|teb| {
        let default = if default_ptr != 0 {
            ansi(default_ptr).unwrap_or_default()
        } else {
            String::new()
        };
        let val = if app_ptr != 0 && key_ptr != 0 && file_ptr != 0 {
            if let (Some(sec), Some(k), Some(path)) = (ansi(app_ptr), ansi(key_ptr), ansi(file_ptr)) {
                read_ini_value(teb, &path, &sec, &k).unwrap_or(default)
            } else {
                default
            }
        } else {
            default
        };
        write_ansi_capped(out_ptr, out_size as usize, &val)
    })
}

fn GetPrivateProfileStringW(
    app_ptr: u64,
    key_ptr: u64,
    default_ptr: u64,
    out_ptr: u64,
    out_size: u32,
    file_ptr: u64,
) -> u32 {
    if out_ptr == 0 || out_size == 0 {
        return 0;
    }
    kernel(|teb| {
        let default = if default_ptr != 0 {
            wide(default_ptr).unwrap_or_default()
        } else {
            String::new()
        };
        let val = if app_ptr != 0 && key_ptr != 0 && file_ptr != 0 {
            if let (Some(sec), Some(k), Some(path)) = (wide(app_ptr), wide(key_ptr), wide(file_ptr)) {
                read_ini_value(teb, &path, &sec, &k).unwrap_or(default)
            } else {
                default
            }
        } else {
            default
        };
        write_wide_capped(out_ptr, out_size as usize, &val)
    })
}

fn GetPrivateProfileIntW(app_ptr: u64, key_ptr: u64, default: i32, file_ptr: u64) -> u32 {
    kernel(|teb| {
        let Some(sec) = (app_ptr != 0).then(|| wide(app_ptr)).flatten() else {
            return default as u32;
        };
        let Some(key) = (key_ptr != 0).then(|| wide(key_ptr)).flatten() else {
            return default as u32;
        };
        let Some(path) = (file_ptr != 0).then(|| wide(file_ptr)).flatten() else {
            return default as u32;
        };
        let Some(raw) = read_ini_value(teb, &path, &sec, &key) else {
            return default as u32;
        };
        let trimmed = raw.trim();
        let parsed = if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
            i32::from_str_radix(hex, 16).ok()
        } else {
            trimmed.parse::<i32>().ok()
        };
        parsed.unwrap_or(default) as u32
    })
}

fn WritePrivateProfileStringW(app_ptr: u64, key_ptr: u64, val_ptr: u64, file_ptr: u64) -> i32 {
    if file_ptr == 0 {
        return 1;
    }
    kernel(|teb| {
        let Some(path) = wide(file_ptr) else { return 0; };
        let Some(sec) = (app_ptr != 0).then(|| wide(app_ptr)).flatten() else { return 1; };
        let key = (key_ptr != 0).then(|| wide(key_ptr)).flatten();
        let val = (val_ptr != 0).then(|| wide(val_ptr)).flatten();
        let existing = read_file_head(teb, &path, 1024 * 1024)
            .map(|buf| String::from_utf8_lossy(&buf).into_owned())
            .unwrap_or_default();
        let mut out = String::new();
        let mut in_sec = false;
        let mut sec_found = false;
        let mut key_written = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                if in_sec && !key_written {
                    if let (Some(k), Some(v)) = (key.as_deref(), val.as_deref()) {
                        out.push_str(k);
                        out.push('=');
                        out.push_str(v);
                        out.push_str("\r\n");
                        key_written = true;
                    }
                }
                let name = &trimmed[1..trimmed.len() - 1];
                in_sec = name.eq_ignore_ascii_case(&sec);
                if in_sec { sec_found = true; }
                if in_sec && key.is_none() {
                    continue;
                }
            } else if in_sec {
                if key.is_none() { continue; }
                if let Some((k, _)) = trimmed.split_once('=')
                    && let Some(target_k) = key.as_deref()
                    && k.trim().eq_ignore_ascii_case(target_k)
                {
                    if let Some(v) = val.as_deref() {
                        out.push_str(target_k);
                        out.push('=');
                        out.push_str(v);
                        out.push_str("\r\n");
                    }
                    key_written = true;
                    continue;
                }
            }
            out.push_str(line);
            out.push_str("\r\n");
        }
        if !key_written && let (Some(k), Some(v)) = (key.as_deref(), val.as_deref()) {
            if !sec_found {
                out.push('[');
                out.push_str(&sec);
                out.push_str("]\r\n");
            }
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push_str("\r\n");
        }
        let h = rt::open_file_win(teb, &path, 0x4000_0000, 2); // CREATE_ALWAYS
        if h == u64::MAX {
            return 0;
        }
        let bytes = out.as_bytes();
        let _ = rt::write_file_raw(h, bytes.as_ptr() as u64, bytes.len() as u32, None);
        let _ = rt::close_handle(h);
        1
    })
}

fn GetNumaNodeProcessorMaskEx(node: u16, mask_out: u64) -> i32 {
    if mask_out == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if node != 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let cpus = crate::arch::smp::cpu_count().clamp(1, 64);
    let mask = if cpus >= 64 { u64::MAX } else { (1u64 << cpus) - 1 };
    // GROUP_AFFINITY: u64 Mask, u16 Group, [u16; 3] Reserved (16 bytes)
    put(mask_out, mask);
    put(mask_out + 8, 0u16);
    put(mask_out + 10, [0u16; 3]);
    1
}

fn GetNumaProcessorNode(_processor: u8, node_out: u64) -> i32 {
    if node_out == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    put(node_out, 0u8);
    1
}

fn GetNumaProcessorNodeEx(_proc_num: u64, node_out: u64) -> i32 {
    if node_out == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    put(node_out, 0u16);
    1
}

fn GetThreadIdealProcessorEx(_thread: u64, ideal_out: u64) -> i32 {
    if ideal_out == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    // PROCESSOR_NUMBER: u16 Group, u8 Number, u8 Reserved (4 bytes)
    put(ideal_out, 0u32);
    1
}

fn QueryMemoryResourceNotification(_handle: u64, state_out: u64) -> i32 {
    if state_out == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    put(state_out, 0i32); // Not low-memory
    1
}

fn SetConsoleScreenBufferSize(_console: u64, _size: u32) -> i32 { 1 }
fn SetConsoleWindowInfo(_console: u64, _absolute: i32, _rect: u64) -> i32 { 1 }

fn SetCriticalSectionSpinCount(cs: u64, spin_count: u32) -> u32 {
    if cs == 0 {
        return 0;
    }
    let prev = get::<u64>(cs + 32).unwrap_or(0) as u32;
    put(cs + 32, u64::from(spin_count));
    prev
}

fn ReplaceFileW(
    replaced_ptr: u64,
    replacement_ptr: u64,
    backup_ptr: u64,
    _flags: u32,
    _exclude: u64,
    _reserved: u64,
) -> i32 {
    if replaced_ptr == 0 || replacement_ptr == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|teb| {
        let (Some(dst), Some(src)) = (wide(replaced_ptr), wide(replacement_ptr)) else {
            fail(ERROR_INVALID_PARAMETER);
            return 0;
        };
        if backup_ptr != 0 {
            if let Some(backup) = wide(backup_ptr) {
                if !backup.is_empty() {
                    let _ = rt::move_file(teb, &dst, &backup, true);
                }
            }
        }
        rt::move_file(teb, &src, &dst, true) as i32
    })
}

fn MoveFileTransactedW(
    existing_ptr: u64,
    new_ptr: u64,
    _progress: u64,
    _data: u64,
    flags: u32,
    _tx: u64,
) -> i32 {
    if existing_ptr == 0 || new_ptr == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|teb| {
        let (Some(src), Some(dst)) = (wide(existing_ptr), wide(new_ptr)) else {
            fail(ERROR_INVALID_PARAMETER);
            return 0;
        };
        rt::move_file(teb, &src, &dst, (flags & 1) != 0) as i32
    })
}

fn DeleteFileTransactedW(path_ptr: u64, _tx: u64) -> i32 {
    if path_ptr == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|teb| {
        let Some(path) = wide(path_ptr) else {
            fail(ERROR_INVALID_PARAMETER);
            return 0;
        };
        rt::delete_file(teb, &path) as i32
    })
}

fn SetFileAttributesA(path_ptr: u64, _attrs: u32) -> i32 {
    if path_ptr == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|_| {
        if ansi(path_ptr).is_some() {
            rt::error(0);
            1
        } else {
            fail(ERROR_INVALID_PARAMETER);
            0
        }
    })
}

fn GetBinaryTypeW(app_ptr: u64, out_type: u64) -> i32 {
    if app_ptr == 0 || out_type == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    kernel(|teb| {
        let Some(path) = wide(app_ptr) else {
            fail(ERROR_INVALID_PARAMETER);
            return 0;
        };
        let Some(bytes) = read_file_head(teb, &path, 4096) else {
            fail(ERROR_FILE_NOT_FOUND);
            return 0;
        };
        if bytes.len() >= 0x40 && &bytes[0..2] == b"MZ" {
            let pe_off = u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
            if pe_off + 26 <= bytes.len() && &bytes[pe_off..pe_off + 4] == b"PE\0\0" {
                let magic = u16::from_le_bytes([bytes[pe_off + 24], bytes[pe_off + 25]]);
                let btype = if magic == 0x20b { 6u32 } else { 0u32 }; // SCS_64BIT_BINARY / SCS_32BIT_BINARY
                put(out_type, btype);
                rt::error(0);
                return 1;
            }
        }
        fail(193); // ERROR_BAD_EXE_FORMAT
        0
    })
}

fn CreateJobObjectA(_sec: u64, _name: u64) -> u64 {
    crate::win64_sysapi::CreateJobObjectW(_sec,_name)
}

fn DebugActiveProcess(_pid: u32) -> i32 {
    fail(ERROR_ACCESS_DENIED);
    0
}

fn DebugActiveProcessStop(_pid: u32) -> i32 {
    fail(ERROR_ACCESS_DENIED);
    0
}

fn EnumResourceNamesW(_module: u64, _res_type: u64, _cb: u64, _param: u64) -> i32 {
    fail(1813); // ERROR_RESOURCE_TYPE_NOT_FOUND
    0
}

fn Module32First(_snap: u64, _entry: u64) -> i32 {
    fail(ERROR_NO_MORE_FILES);
    0
}

fn Module32Next(_snap: u64, _entry: u64) -> i32 {
    fail(ERROR_NO_MORE_FILES);
    0
}

fn SetSystemPowerState(_suspend: i32, _force: i32) -> i32 {
    fail(ERROR_ACCESS_DENIED);
    0
}

// ---------------------------------------------------------------------------
// advapi32.dll / secur32.dll / crypt32.dll / ntdll.dll
// ---------------------------------------------------------------------------

fn OpenEventLogA(_unc: u64, _source: u64) -> u64 {
    fail(ERROR_ACCESS_DENIED);
    0
}

fn CloseEventLog(_handle: u64) -> i32 {
    1
}

fn ReadEventLogW(
    _handle: u64,
    _flags: u32,
    _offset: u32,
    _buf: u64,
    _to_read: u32,
    read_out: u64,
    min_needed: u64,
) -> i32 {
    if read_out != 0 { put(read_out, 0u32); }
    if min_needed != 0 { put(min_needed, 0u32); }
    fail(38); // ERROR_HANDLE_EOF
    0
}

fn CreateProcessAsUserW(
    token: u64, app: u64, cmd: u64, _proc_attr: u64, _thread_attr: u64,
    inherit: i32, flags: u32, env: u64, cwd: u64, startup: u64, proc_info: u64,
) -> i32 {
    crate::win64_extended::create_as_user(
        token, app, cmd, inherit != 0, flags, env, cwd, startup, proc_info, true,
    ) as i32
}

fn IsValidSid(sid_ptr: u64) -> i32 {
    kernel(|_| i32::from(crate::win64_security::read_sid(sid_ptr).is_ok()))
}

fn QueryServiceConfigW(svc: u64, cfg: u64, size: u32, needed: u64) -> i32 {
    if needed == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    match kernel(|_| {
        let Some((binary_path, display_name)) = crate::win64_extended::scm_service_meta(svc) else {
            return Err((crate::derpl_bridge::WSCM_ERR_INVALID_HANDLE, 0));
        };
        encode_query_service_config_w(binary_path, display_name, cfg, size)
    }) {
        Ok(bytes) => {
            copy(cfg, &bytes);
            put(needed, bytes.len() as u32);
            1
        }
        Err((code, req)) => {
            put(needed, req);
            fail(code);
            0
        }
    }
}

fn QueryServiceStatusEx(
    svc: u64,
    level: u32,
    buf: u64,
    size: u32,
    needed: u64,
) -> i32 {
    if needed == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let res = kernel(|_| crate::derpl_bridge::wscm_query_status_ex(svc, level, size));
    if res.error == 0 {
        if buf == 0 {
            put(needed, 0u32);
            fail(ERROR_INVALID_PARAMETER);
            return 0;
        }
        put(buf, res.status);
        put(
            needed,
            core::mem::size_of::<crate::derpl_bridge::WscmStatusProcess>() as u32,
        );
        1
    } else {
        put(needed, res.needed);
        fail(res.error);
        0
    }
}

fn StartServiceW(svc: u64, _argc: u32, _argv: u64) -> i32 {
    match kernel(|_| crate::derpl_bridge::wscm_start_service(svc)) {
        0 => 1,
        code => {
            fail(code);
            0
        }
    }
}

fn CompleteAuthToken(_ctx: u64, _buf: u64) -> i32 {
    S_OK
}

fn CertCreateCertificateContext(enc_type: u32, encoded_ptr: u64, encoded_len: u32) -> u64 {
    if encoded_ptr == 0 || encoded_len == 0 || encoded_len > 1024 * 1024 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let mut tmp = vec![0u8; encoded_len as usize];
    if !read_bytes(encoded_ptr, &mut tmp) {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let ctx = cert_alloc_context(enc_type, &tmp, 0);
    if ctx == 0 {
        fail(8);
        return 0;
    }
    rt::error(0);
    ctx
}

fn CertDuplicateCertificateContext(ctx: u64) -> u64 {
    if ctx == 0 {
        return 0;
    }
    let mut state = CERT_STATE.lock();
    if let Some(rec) = state.contexts.get_mut(&ctx) {
        rec.refs = rec.refs.saturating_add(1);
    }
    ctx
}

fn CertFreeCertificateContext(ctx: u64) -> i32 {
    cert_release_context(ctx);
    1
}

fn CertOpenStore(
    provider: u64,
    _enc_type: u32,
    _crypt_prov: u64,
    _flags: u32,
    para: u64,
) -> u64 {
    let roots = match crate::win64_crypto::system_store_roots(provider, para) {
        Ok(roots) => roots,
        Err(code) => {
            fail(code);
            return 0;
        }
    };
    let handle = NEXT_CERT_STORE.fetch_add(1, Ordering::Relaxed);
    CERT_STATE.lock().stores.insert(handle, Vec::new());
    if !roots.is_empty() {
        let mut ctxs = Vec::with_capacity(roots.len());
        for der in roots {
            let ctx = cert_alloc_context(1, der, handle);
            if ctx != 0 {
                ctxs.push(ctx);
            }
        }
        if let Some(list) = CERT_STATE.lock().stores.get_mut(&handle) {
            list.extend(ctxs);
        }
    }
    rt::error(0);
    handle
}

fn CertOpenSystemStoreA(_prov: u64, subsystem: u64) -> u64 {
    CertOpenStore(9, 0, 0, 0, subsystem)
}

fn CertOpenSystemStoreW(_prov: u64, subsystem: u64) -> u64 {
    CertOpenStore(10, 0, 0, 0, subsystem)
}

fn CertCloseStore(store: u64, _flags: u32) -> i32 {
    if store == 0 {
        return 1;
    }
    let removed = CERT_STATE.lock().stores.remove(&store);
    if let Some(ctxs) = removed {
        crate::win64_crypto::cert_store_closed(store);
        for ctx in ctxs {
            cert_release_context(ctx);
        }
    }
    rt::error(0);
    1
}

pub(crate) fn CertControlStore(
    store: u64,
    _flags: u32,
    control: u32,
    parameter: u64,
) -> u32 {
    kernel(|_| {
        let valid = CERT_STATE.lock().stores.contains_key(&store);
        crate::win64_crypto::cert_control_store(store, valid, control, parameter)
    })
}

fn CertAddCertificateContextToStore(
    store: u64,
    src_ctx: u64,
    _disposition: u32,
    out_store_ctx: u64,
) -> i32 {
    if store == 0 || src_ctx == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let meta = {
        let state = CERT_STATE.lock();
        if !state.stores.contains_key(&store) {
            None
        } else if let Some(rec) = state.contexts.get(&src_ctx) {
            Some((rec.enc_type, rec.der_ptr, rec.der_len))
        } else {
            let enc = get::<u32>(src_ctx).unwrap_or(1);
            let ptr = get::<u64>(src_ctx + 8).unwrap_or(0);
            let len = get::<u32>(src_ctx + 16).unwrap_or(0);
            (ptr != 0 && len > 0 && len <= 1024 * 1024).then_some((enc, ptr, len))
        }
    };
    let Some((enc_type, der_ptr, der_len)) = meta else {
        fail(ERROR_INVALID_HANDLE);
        return 0;
    };
    let mut der = vec![0u8; der_len as usize];
    if !read_bytes(der_ptr, &mut der) {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let stored_ctx = cert_alloc_context(enc_type, &der, store);
    if stored_ctx == 0 {
        fail(8);
        return 0;
    }
    {
        let mut state = CERT_STATE.lock();
        if let Some(list) = state.stores.get_mut(&store) {
            list.push(stored_ctx);
        } else {
            drop(state);
            cert_release_context(stored_ctx);
            fail(ERROR_INVALID_HANDLE);
            return 0;
        }
        if out_store_ctx != 0 {
            if let Some(rec) = state.contexts.get_mut(&stored_ctx) {
                rec.refs = rec.refs.saturating_add(1);
            }
        }
    }
    crate::win64_crypto::cert_store_changed(store);
    if out_store_ctx != 0 {
        put(out_store_ctx, stored_ctx);
    }
    rt::error(0);
    1
}

fn CertEnumCertificatesInStore(store: u64, prev_ctx: u64) -> u64 {
    if store == 0 {
        fail(ERROR_INVALID_HANDLE);
        return 0;
    }
    let next = {
        let mut state = CERT_STATE.lock();
        let next_ctx = if let Some(list) = state.stores.get(&store) {
            if prev_ctx == 0 {
                list.first().copied()
            } else if let Some(pos) = list.iter().position(|&c| c == prev_ctx) {
                list.get(pos + 1).copied()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(c) = next_ctx {
            if let Some(rec) = state.contexts.get_mut(&c) {
                rec.refs = rec.refs.saturating_add(1);
            }
        }
        next_ctx
    };
    if prev_ctx != 0 {
        cert_release_context(prev_ctx);
    }
    if let Some(c) = next {
        rt::error(0);
        c
    } else {
        fail(0x8009_2004); // CRYPT_E_NOT_FOUND
        0
    }
}

fn CertGetCertificateChain(
    _engine: u64,
    leaf_ctx: u64,
    _time: u64,
    additional_store: u64,
    _para: u64,
    _flags: u32,
    _reserved: u64,
    out_chain: u64,
) -> i32 {
    if leaf_ctx == 0 || out_chain == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let (leaf_der, issuers, chain_ctxs) = {
        let mut state = CERT_STATE.lock();
        let leaf = state
            .contexts
            .get(&leaf_ctx)
            .map(|rec| rec.der.clone())
            .unwrap_or_default();
        let mut list = vec![leaf_ctx];
        let mut extra_ders = Vec::new();
        if additional_store != 0
            && let Some(extra) = state.stores.get(&additional_store)
        {
            for &c in extra {
                if c != leaf_ctx && !list.contains(&c) {
                    list.push(c);
                }
            }
        }
        for &c in &list[1..] {
            if let Some(rec) = state.contexts.get(&c) {
                extra_ders.push(rec.der.clone());
            }
        }
        for &c in &list {
            if let Some(rec) = state.contexts.get_mut(&c) {
                rec.refs = rec.refs.saturating_add(1);
            }
        }
        (leaf, extra_ders, list)
    };
    let unix_seconds = rt::clock().saturating_sub(116_444_736_000_000_000) / 10_000_000;
    let err_status: u32 = crate::win64_crypto::server_chain_status(
        &leaf_der,
        &issuers,
        unix_seconds,
        aluminos_tls::verification_algorithms(),
    );
    let n = chain_ctxs.len();
    let chain_ptr = rt::alloc(72, true);
    let rgp_chain_ptr = rt::alloc(8, true);
    let simple_ptr = rt::alloc(40, true);
    let rgp_elem_ptr = rt::alloc(n * 8, true);
    if chain_ptr == 0 || rgp_chain_ptr == 0 || simple_ptr == 0 || rgp_elem_ptr == 0 {
        if chain_ptr != 0 { rt::free(chain_ptr); }
        if rgp_chain_ptr != 0 { rt::free(rgp_chain_ptr); }
        if simple_ptr != 0 { rt::free(simple_ptr); }
        if rgp_elem_ptr != 0 { rt::free(rgp_elem_ptr); }
        for c in chain_ctxs {
            cert_release_context(c);
        }
        fail(8);
        return 0;
    }
    let mut elem_ptrs = Vec::with_capacity(n);
    for (idx, &ctx) in chain_ctxs.iter().enumerate() {
        let elem = rt::alloc(56, true);
        if elem == 0 {
            for e in elem_ptrs {
                rt::free(e);
            }
            rt::free(rgp_elem_ptr);
            rt::free(simple_ptr);
            rt::free(rgp_chain_ptr);
            rt::free(chain_ptr);
            for c in chain_ctxs {
                cert_release_context(c);
            }
            fail(8);
            return 0;
        }
        put(elem, 56u32);
        put(elem + 8, ctx);
        put(elem + 16, err_status);
        put(elem + 20, 0u32);
        put(rgp_elem_ptr + (idx as u64) * 8, elem);
        elem_ptrs.push(elem);
    }
    // CERT_SIMPLE_CHAIN (x64)
    put(simple_ptr, 40u32);
    put(simple_ptr + 4, err_status);
    put(simple_ptr + 8, 0u32);
    put(simple_ptr + 12, n as u32);
    put(simple_ptr + 16, rgp_elem_ptr);
    // rgpChain[0] = simple_ptr
    put(rgp_chain_ptr, simple_ptr);
    // CERT_CHAIN_CONTEXT (x64)
    put(chain_ptr, 72u32);
    put(chain_ptr + 4, err_status);
    put(chain_ptr + 8, 0u32);
    put(chain_ptr + 12, 1u32);
    put(chain_ptr + 16, rgp_chain_ptr);
    CERT_STATE.lock().chains.insert(
        chain_ptr,
        CertChainRecord {
            rgp_chain_ptr,
            simple_ptr,
            rgp_elem_ptr,
            elem_ptrs,
            cert_ctxs: chain_ctxs,
            status: err_status,
            leaf_der,
        },
    );
    put(out_chain, chain_ptr);
    rt::error(0);
    1
}

fn CertVerifyCertificateChainPolicy(
    policy_oid: u64,
    chain_ctx: u64,
    policy_para: u64,
    policy_status: u64,
) -> i32 {
    if chain_ctx == 0 || policy_status == 0 {
        fail(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some((status, leaf_der)) = CERT_STATE
        .lock()
        .chains
        .get(&chain_ctx)
        .map(|rec| (rec.status, rec.leaf_der.clone()))
    else {
        fail(ERROR_INVALID_HANDLE);
        return 0;
    };
    // CERT_CHAIN_POLICY_SSL = 4: pvExtraPolicyPara (+8 in CERT_CHAIN_POLICY_PARA) points to
    // SSL_EXTRA_CERT_CHAIN_POLICY_PARA whose pwszServerName is at +16 on x64.
    let hostname = if policy_oid == 4 && policy_para != 0 {
        get::<u64>(policy_para + 8)
            .filter(|&extra| extra != 0)
            .and_then(|extra| get::<u64>(extra + 16))
            .filter(|&name_ptr| name_ptr != 0)
            .and_then(wide)
    } else {
        None
    };
    let err = crate::win64_crypto::chain_policy_error(status, &leaf_der, hostname.as_deref());
    put(policy_status + 4, err);
    put(policy_status + 8, if err == 0 { -1i32 } else { 0i32 });
    put(policy_status + 12, if err == 0 { -1i32 } else { 0i32 });
    rt::error(0);
    1
}

fn CertFreeCertificateChain(chain_ptr: u64) {
    if chain_ptr == 0 {
        return;
    }
    let removed = CERT_STATE.lock().chains.remove(&chain_ptr);
    if let Some(rec) = removed {
        for c in rec.cert_ctxs {
            cert_release_context(c);
        }
        for e in rec.elem_ptrs {
            rt::free(e);
        }
        rt::free(rec.rgp_elem_ptr);
        rt::free(rec.simple_ptr);
        rt::free(rec.rgp_chain_ptr);
        rt::free(chain_ptr);
    }
}

fn RtlGetUnloadEventTraceEx(element_size: u64, element_count: u64, event_trace: u64) {
    if element_size != 0 { put(element_size, 0u64); }
    if element_count != 0 { put(element_count, 0u64); }
    if event_trace != 0 { put(event_trace, 0u64); }
}

// ---------------------------------------------------------------------------
// shell32.dll / oleaut32.dll / comctl32.dll / imagehlp.dll / iphlpapi.dll / setupapi.dll
// ---------------------------------------------------------------------------

fn IsUserAnAdmin() -> i32 { wd::wwd_is_user_an_admin() }

fn DragAcceptFiles(_hwnd: u64, _accept: i32) {}

fn DragFinish(_hdrop: u64) {}

fn ExtractIconExA(
    _file: u64,
    _index: i32,
    large_out: u64,
    small_out: u64,
    _count: u32,
) -> u32 {
    if large_out != 0 { put(large_out, 0u64); }
    if small_out != 0 { put(small_out, 0u64); }
    0
}

fn SHGetMalloc(out_ptr: u64) -> i32 {
    let mut object = 0;
    let result = wd::wwd_sh_get_malloc(&mut object);
    put(out_ptr, object);
    result as i32
}

fn ShellExecuteExA(_info: u64) -> i32 {
    let mut error = 0;
    let ok = wd::wwd_shell_execute_ex(false, &mut error);
    if !ok { fail(error); }
    i32::from(ok)
}

fn VariantCopy(dst: u64, src: u64) -> i32 { variant(dst, src, false, 0) }

fn VariantChangeType(dst: u64, src: u64, _flags: u16, vt: u16) -> i32 { variant(dst, src, true, vt) }

fn SysStringByteLen(bstr: u64) -> u32 {
    if bstr < 4 {
        return 0;
    }
    get::<u32>(bstr - 4).unwrap_or(0)
}

fn InitCommonControlsEx(_icc: u64) -> i32 { wd::wwd_init_common_controls_ex() }

fn ImageAddCertificate(_file: u64, _cert: u64, _idx: u64) -> i32 {
    fail(ERROR_NOT_SUPPORTED);
    0
}

fn ImageEnumerateCertificates(
    _file: u64,
    _filter: u16,
    count_out: u64,
    _indices: u64,
    _index_count: u32,
) -> i32 {
    if count_out != 0 { put(count_out, 0u32); }
    rt::error(0);
    1
}

fn ImageRemoveCertificate(_file: u64, _idx: u32) -> i32 {
    fail(ERROR_NOT_SUPPORTED);
    0
}

fn ConvertInterfaceGuidToLuid(_guid: u64, luid_out: u64) -> u32 {
    if luid_out == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    put(luid_out, 0x0006_0000_0000_0001u64); // IF_TYPE_ETHERNET_CSMACD | index 1
    0
}

fn GetBestInterface(_dest_addr: u32, idx_out: u64) -> u32 {
    if idx_out == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    put(idx_out, 1u32);
    0
}

fn GetExtendedTcpTable(
    table_ptr: u64,
    size_ptr: u64,
    order: i32,
    af: u32,
    class: u32,
    reserved: u32,
) -> u32 {
    if size_ptr == 0 || reserved != 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let bytes = match crate::win64_winsock::tcp_table(af as i32, class, order != 0) {
            Ok(bytes) => bytes,
            Err(error) => return error,
        };
        let cap = get::<u32>(size_ptr).unwrap_or(0) as usize;
        put(size_ptr, bytes.len() as u32);
        if table_ptr == 0 || cap < bytes.len() {
            return ERROR_INSUFFICIENT_BUFFER;
        }
        copy(table_ptr, &bytes);
        0
    })
}

fn GetIfEntry2(row_ptr: u64) -> u32 {
    if row_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    // Zero-init MIB_IF_ROW2 minimal fields; return not found for unknown adapters.
    ERROR_FILE_NOT_FOUND
}

fn CM_Locate_DevNodeA(devinst_out: u64, _id: u64, _flags: u32) -> u32 {
    if devinst_out != 0 { put(devinst_out, 0u32); }
    13 // CR_NO_SUCH_DEVNODE
}

fn SetupDiClassGuidsFromNameA(
    _name: u64,
    _list: u64,
    _size: u32,
    req_out: u64,
) -> i32 {
    if req_out != 0 { put(req_out, 0u32); }
    rt::error(0);
    1
}

fn SetupDiGetDeviceInstanceIdA(
    _info: u64,
    _data: u64,
    _buf: u64,
    _size: u32,
    req_out: u64,
) -> i32 {
    if req_out != 0 { put(req_out, 0u32); }
    fail(ERROR_INVALID_HANDLE);
    0
}

fn SetupDiGetDeviceRegistryPropertyA(
    _info: u64,
    _data: u64,
    _prop: u32,
    _reg_type: u64,
    _buf: u64,
    _size: u32,
    req_out: u64,
) -> i32 {
    if req_out != 0 { put(req_out, 0u32); }
    fail(ERROR_INVALID_HANDLE);
    0
}

// ---------------------------------------------------------------------------
// user32.dll
// ---------------------------------------------------------------------------

fn AllowSetForegroundWindow(_pid: u32) -> i32 { wd::wwd_allow_set_foreground_window() }
fn AttachThreadInput(_attach: u32, _attach_to: u32, _flag: i32) -> i32 { wd::wwd_attach_thread_input() }
fn ChangeDisplaySettingsExA(_dev: u64, _mode: u64, _hwnd: u64, _flags: u32, _param: u64) -> i32 { kernel(|_| change_display(_mode, _flags, false)) }
fn ChangeDisplaySettingsW(_mode: u64, _flags: u32) -> i32 { kernel(|_| change_display(_mode, _flags, true)) }
fn CreateDialogParamW(_inst: u64, _tmpl: u64, _parent: u64, _proc: u64, _param: u64) -> u64 { wd::wwd_create_dialog_param_w() }
fn IsDialogMessageW(_dlg: u64, _msg: u64) -> i32 { wd::wwd_is_dialog_message_w() }
fn GetDlgItemTextW(_dlg: u64, _id: i32, out: u64, max: i32) -> u32 {
    let mut first = 0;
    let result = wd::wwd_get_dlg_item_text(&mut first);
    if max > 0 { put(out, first); }
    result
}
fn InsertMenuItemW(_menu: u64, _item: u32, _by_pos: i32, _info: u64) -> i32 { wd::wwd_insert_menu_item_w() }
fn DrawStateW(
    _hdc: u64, _hbr: u64, _cb: u64, _ldata: i64, _wdata: u64,
    _x: i32, _y: i32, _cx: i32, _cy: i32, _flags: u32,
) -> i32 { wd::wwd_draw_state_w() }
fn GetSysColorBrush(index: i32) -> u64 { wd::wwd_sys_color_brush(index) }
fn LoadCursorFromFileW(_path: u64) -> u64 { wd::wwd_load_cursor_from_file_w() }
fn LoadAcceleratorsW(_inst: u64, _name: u64) -> u64 {
    let resource = crate::win64_extended::FindResourceW(_inst, _name, 9);
    if resource != 0 { return resource; }
    kernel(|_| wd::wwd_load_accelerators(rt::pid()))
}
fn DestroyAcceleratorTable(haccel: u64) -> i32 { kernel(|_| i32::from(wd::wwd_destroy_accelerator_table(rt::pid(), haccel))) }
fn TranslateAcceleratorW(_hwnd: u64, _haccel: u64, _msg: u64) -> i32 { wd::wwd_translate_accelerator_w() }
fn RegisterHotKey(hwnd: u64, id: i32, mods: u32, vk: u32) -> i32 { kernel(|_| match wd::wwd_hotkey(rt::pid(), hwnd, id, mods, vk, true) { 0 => 1, e => fail(e) as i32 }) }
fn UnregisterHotKey(hwnd: u64, id: i32) -> i32 { kernel(|_| match wd::wwd_hotkey(rt::pid(), hwnd, id, 0, 0, false) { 0 => 1, e => fail(e) as i32 }) }
fn AddClipboardFormatListener(hwnd: u64) -> i32 { kernel(|_| if wd::wwd_clipboard_listener(hwnd, true) { 1 } else { fail(87) as i32 }) }
fn RemoveClipboardFormatListener(hwnd: u64) -> i32 { kernel(|_| if wd::wwd_clipboard_listener(hwnd, false) { 1 } else { fail(87) as i32 }) }
fn SetWindowDisplayAffinity(hwnd: u64, affinity: u32) -> i32 { kernel(|_| if wd::wwd_set_display_affinity(hwnd, affinity) { 1 } else { fail(87) as i32 }) }
fn GetWindowDisplayAffinity(hwnd: u64, out_affinity: u64) -> i32 {
    kernel(|_| {
        let info = wd::wwd_info(hwnd);
        if info.hwnd == 0 || !put(out_affinity, info.affinity) { return fail(87) as i32; }
        1
    })
}
fn CheckMenuItem(_menu: u64, _id: u32, _check: u32) -> u32 { wd::wwd_check_menu_item() }
fn CreateDialogIndirectParamA(_inst: u64, _tmpl: u64, _parent: u64, _proc: u64, _param: u64) -> u64 { wd::wwd_create_dialog_indirect_param_a() }
fn CreateIconFromResource(_bits: u64, _size: u32, _icon: i32, _ver: u32) -> u64 { wd::wwd_create_icon_from_resource() }
fn CreateIconFromResourceEx(_bits: u64, _size: u32, _icon: i32, _ver: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 { wd::wwd_create_icon_from_resource_ex() }
fn LookupIconIdFromDirectoryEx(_bits: u64, _icon: i32, _cx: i32, _cy: i32, _flags: u32) -> i32 { wd::wwd_lookup_icon_id_from_directory_ex() }
fn CreatePopupMenu() -> u64 { kernel(|_| wd::wwd_create_popup_menu(rt::pid())) }
fn DeleteMenu(_menu: u64, _pos: u32, _flags: u32) -> i32 { wd::wwd_delete_menu() }
fn DestroyCursor(_cur: u64) -> i32 { wd::wwd_destroy_cursor() }
fn DestroyMenu(_menu: u64) -> i32 { kernel(|_| i32::from(wd::wwd_destroy_menu(rt::pid(), _menu))) }
fn DialogBoxIndirectParamA(_inst: u64, _tmpl: u64, _parent: u64, _proc: u64, _param: u64) -> i64 { wd::wwd_dialog_box_indirect_param_a() }
fn DialogBoxIndirectParamW(_inst: u64, _tmpl: u64, _parent: u64, _proc: u64, _param: u64) -> i64 { wd::wwd_dialog_box_indirect_param_w() }
fn DialogBoxParamA(_inst: u64, _tmpl: u64, _parent: u64, _proc: u64, _param: u64) -> i64 { wd::wwd_dialog_box_param_a() }
fn DisplayConfigSetDeviceInfo(_pkt: u64) -> i32 { wd::wwd_display_config_set_device_info() }

fn DrawTextW(hdc: u64, text: u64, count: i32, rect: u64, format: u32) -> i32 {
    kernel(|_| crate::win64_gdi::text::draw_text(hdc, text, count, rect, format))
}

fn EnableMenuItem(_menu: u64, _id: u32, _enable: u32) -> i32 { wd::wwd_enable_menu_item() }
fn EndDialog(_dlg: u64, _res: i64) -> i32 { wd::wwd_end_dialog() }
fn EnumClipboardFormats(_fmt: u32) -> u32 { wd::wwd_enum_clipboard_formats() }
fn EnumDesktopWindows(desk: u64, _cb: u64, _lparam: u64) -> i32 {
    kernel(|_| {
        let error = desktop_read_access(rt::pid(), desk);
        if error != 0 { return fail(error) as i32; }
        crate::win64_user_gdi_ext::enumerate(0, 0, _cb, _lparam) as i32
    })
}
fn ExitWindowsEx(_flags: u32, _reason: u32) -> i32 { wd::wwd_exit_windows_ex() }

fn GetClassInfoExW(_inst: u64, class_name: u64, out_wc: u64) -> i32 { kernel(|_| crate::win64_user_gdi_ext::class_record(class_name, out_wc, true) as i32) }

fn GetClassLongPtrA(hwnd: u64, idx: i32) -> u64 { kernel(|_| wd::wwd_class_long(hwnd, idx, false, 0)) }

fn SetClassLongPtrA(hwnd: u64, idx: i32, val: u64) -> u64 { kernel(|_| wd::wwd_class_long(hwnd, idx, true, val)) }

fn GetClassNameA(hwnd:u64, out:u64, cap:i32)->i32 {
    if cap <= 0 || out == 0 { return 0; }
    kernel(|_| {
        let count = safe::wwd_window_text(hwnd, true, &mut []);
        let mut name = vec![0; (count + 1).min(cap as usize)];
        let n = safe::wwd_window_text(hwnd, true, &mut name);
        if copy(out, &name[..=n]) { n as i32 } else { 0 }
    })
}

fn GetClipCursor(rect_ptr: u64) -> i32 { kernel(|_| i32::from(put(rect_ptr, wd::wwd_cursor().clip))) }

fn GetClipboardFormatNameA(_fmt: u32, _out: u64, _max: i32) -> i32 { wd::wwd_get_clipboard_format_name_a() }

fn GetDlgItemInt(_dlg: u64, _id: i32, translated: u64, _signed: i32) -> u32 {
    let mut value = 0;
    let result = wd::wwd_get_dlg_item_int(&mut value);
    put(translated, value);
    result
}

fn GetMenuItemInfoW(_menu: u64, _item: u32, _by_pos: i32, _info: u64) -> i32 { wd::wwd_get_menu_item_info_w() }
fn GetRawInputBuffer(data: u64, size_ptr: u64, hdr_size: u32) -> u32 {
    rt::raw_input_buffer(data, size_ptr, hdr_size)
}
fn GetShellWindow() -> u64 { wd::wwd_get_shell_window() }

fn GetWindowInfo(hwnd: u64, info_ptr: u64) -> i32 {
    kernel(|_| {
        let mut info = [0; 60];
        i32::from(safe::wwd_get_window_info(rt::full_tid(), hwnd, &mut info) && put(info_ptr, info))
    })
}

fn GetWindowTextLengthA(hwnd:u64)->i32 { kernel(|_| safe::wwd_window_text(hwnd, false, &mut []) as i32) }
fn InitializeTouchInjection(_max: u32, _mode: u32) -> i32 { wd::wwd_initialize_touch_injection() }
fn InjectTouchInput(_count: u32, _contacts: u64) -> i32 { wd::wwd_inject_touch_input() }
fn InsertMenuW(_menu: u64, _pos: u32, _flags: u32, _id: u64, _item: u64) -> i32 { wd::wwd_insert_menu_w() }
fn IsProcessDPIAware() -> i32 { i32::from(wd::wwd_dpi_awareness(crate::win64_shell_net::process_dpi_context()) > 0) }
fn IsWindowUnicode(_hwnd: u64) -> i32 { wd::wwd_is_window_unicode() }
fn IsZoomed(_hwnd: u64) -> i32 { wd::wwd_is_zoomed() }
fn MapDialogRect(_dlg: u64, _rect: u64) -> i32 { wd::wwd_map_dialog_rect() }

fn MapVirtualKeyA(code: u32, map_type: u32) -> u32 { wd::wwd_map_virtual_key_a(code, map_type) }

fn MapVirtualKeyExA(code: u32, map_type: u32, _hkl: u64) -> u32 {
    MapVirtualKeyA(code, map_type)
}

fn OpenDesktopA(_name: u64, _flags: u32, _inherit: i32, _access: u32) -> u64 { wd::wwd_open_desktop_a() }
fn PostThreadMessageA(tid: u32, msg: u32, wp: u64, lp: u64) -> i32 {
    rt::post_thread_message(tid, msg, wp, lp)
}
fn PostThreadMessageW(tid: u32, msg: u32, wp: u64, lp: u64) -> i32 {
    rt::post_thread_message(tid, msg, wp, lp)
}
fn RegisterWindowMessageA(name: u64) -> u32 {
    kernel(|_| crate::win64_user_gdi_ext::register_message(ansi(name)))
}
fn SendMessageA(hwnd: u64, msg: u32, wp: u64, lp: u64) -> i64 {
    crate::win64_extended::SendMessageW(hwnd, msg, wp, lp)
}

fn SendMessageTimeoutA(
    _hwnd: u64,
    _msg: u32,
    _wp: u64,
    _lp: u64,
    _flags: u32,
    _timeout: u32,
    result_out: u64,
) -> i64 {
    let mut result = 0;
    let ok = wd::wwd_send_message_timeout(&mut result);
    put(result_out, result);
    i64::from(ok)
}

fn SendNotifyMessageA(_hwnd: u64, _msg: u32, _wp: u64, _lp: u64) -> i32 { i32::from(wd::wwd_send_notify_message()) }
fn SetActiveWindow(hwnd: u64) -> u64 { kernel(|_| wd::wwd_set_active_window(hwnd)) }
fn SetDlgItemInt(_dlg: u64, _id: i32, _val: u32, _signed: i32) -> i32 { wd::wwd_set_dlg_item_int() }
fn SetDlgItemTextA(_dlg: u64, _id: i32, _text: u64) -> i32 { wd::wwd_set_dlg_item_text_a() }
fn SetLayeredWindowAttributes(_hwnd: u64, _key: u32, _alpha: u8, _flags: u32) -> i32 { wd::wwd_set_layered_window_attributes() }
fn SetWindowRgn(_hwnd: u64, _rgn: u64, _redraw: i32) -> i32 { wd::wwd_set_window_rgn() }

fn ToUnicode(
    vkey: u32,
    _scan: u32,
    _key_state: u64,
    out_buf: u64,
    out_cch: i32,
    _flags: u32,
) -> i32 {
    let ch = wd::wwd_to_unicode(vkey);
    i32::from(out_cch > 0 && ch != 0 && put(out_buf, ch))
}

fn UnionRect(dst_ptr: u64, src1_ptr: u64, src2_ptr: u64) -> i32 {
    let (Some(a), Some(b)) = (get(src1_ptr), get(src2_ptr)) else { return 0 };
    let area = wd::wwd_union_rect(a, b);
    i32::from(put(dst_ptr, area) && !wd::wwd_empty_rect(area))
}

fn VkKeyScanExA(ch: u8, _hkl: u64) -> i16 { wd::wwd_vk_key_scan_a(ch) }

fn keybd_event(_vk: u8, _scan: u8, _flags: u32, _extra: u64) { kernel(|_| wd::wwd_keybd_event(_vk, _flags)) }

// ---------------------------------------------------------------------------
// gdi32.dll
// ---------------------------------------------------------------------------

fn AddFontMemResourceEx(_pb: u64, _cb: u32, _res: u64, num_fonts: u64) -> u64 {
    if num_fonts != 0 { put(num_fonts, 1u32); }
    NEXT_FONT_HANDLE.fetch_add(1, Ordering::Relaxed)
}

fn RemoveFontMemResourceEx(_fh: u64) -> i32 { 1 }

fn CreateFontW(
    h: i32,
    _w: i32,
    _esc: i32,
    _ori: i32,
    weight: i32,
    italic: u32,
    underline: u32,
    strike: u32,
    charset: u32,
    _out_prec: u32,
    _clip_prec: u32,
    _quality: u32,
    _pitch: u32,
    face: u64,
) -> u64 {
    kernel(|_| {
        let name = if face != 0 {
            crate::win64_extended::wide(face).unwrap_or_default()
        } else {
            alloc::string::String::new()
        };
        crate::win64_gdi::text::create_font_info(
            h,
            weight,
            italic != 0,
            underline != 0,
            strike != 0,
            charset as u8,
            &name,
        )
    })
}

fn DescribePixelFormat(_hdc: u64, _idx: i32, bytes: u32, pfd: u64) -> i32 {
    if pfd != 0 && bytes >= 40 {
        put(pfd, [0u8; 40]);
        put(pfd, 40u16); // nSize
        put(pfd + 2, 1u16); // nVersion
        put(pfd + 4, 0x25u32); // PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER
        put(pfd + 9, 32u8); // cColorBits
    }
    1
}

fn GetPixelFormat(_hdc: u64) -> i32 { 1 }

fn GetBitmapBits(_hbmp: u64, _count: i32, _bits: u64) -> i32 { 0 }

fn GetTextExtentPoint32A(hdc: u64, text: u64, count: i32, size_out: u64) -> i32 {
    kernel(|_| crate::win64_gdi::text::extent(hdc, text, count, size_out, false))
}
fn GetTextExtentPoint32W(hdc: u64, text: u64, count: i32, size_out: u64) -> i32 {
    kernel(|_| crate::win64_gdi::text::extent(hdc, text, count, size_out, true))
}
fn TextOutW(hdc: u64, x: i32, y: i32, text: u64, count: i32) -> i32 {
    kernel(|_| crate::win64_gdi::text::out(hdc, x, y, 0, 0, text, count as u32, 0, true))
}

// ---------------------------------------------------------------------------
// imm32.dll
// ---------------------------------------------------------------------------

fn ImmGetCandidateListW(_himc: u64, _idx: u32, _buf: u64, _len: u32) -> u32 { wd::wwd_imm_get_candidate_list_w() }

fn ImmGetIMEFileNameA(_hkl: u64, out_ptr: u64, len: u32) -> u32 {
    if len > 0 { put(out_ptr, 0u8); }
    wd::wwd_imm_get_ime_file_name_a()
}

fn ImmSetCompositionStringW(_himc: u64, _idx: u32, _comp: u64, _comp_len: u32, _read: u64, _read_len: u32) -> i32 { wd::wwd_imm_set_composition_string_w() }

// ---------------------------------------------------------------------------
// winmm.dll (mixer* / waveIn* / waveOutMessage)
// ---------------------------------------------------------------------------

fn mixerClose(_hmx: u64) -> u32 { 0 }
fn mixerGetControlDetailsA(_hmx: u64, _details: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn mixerGetDevCapsA(_id: u64, _caps: u64, _size: u32) -> u32 { MMSYSERR_NODRIVER }
fn mixerGetID(_hmx: u64, id_out: u64, _flags: u32) -> u32 {
    if id_out != 0 { put(id_out, 0u32); }
    MMSYSERR_NODRIVER
}
fn mixerGetLineControlsA(_hmx: u64, _ctrls: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn mixerGetLineInfoA(_hmx: u64, _info: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn mixerOpen(_out: u64, _id: u32, _cb: u64, _inst: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn mixerSetControlDetails(_hmx: u64, _details: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn waveInAddBuffer(_hwi: u64, _hdr: u64, _size: u32) -> u32 { MMSYSERR_INVALHANDLE }
fn waveInClose(_hwi: u64) -> u32 { MMSYSERR_INVALHANDLE }
fn waveInGetDevCapsA(_id: u64, _caps: u64, _size: u32) -> u32 { MMSYSERR_NODRIVER }
fn waveInGetDevCapsW(_id: u64, _caps: u64, _size: u32) -> u32 { MMSYSERR_NODRIVER }
fn waveInMessage(_hwi: u64, _msg: u32, _dw1: u64, _dw2: u64) -> u32 { MMSYSERR_NOTSUPPORTED }
fn waveInOpen(_out: u64, _id: u32, _fmt: u64, _cb: u64, _inst: u64, _flags: u32) -> u32 { MMSYSERR_NODRIVER }
fn waveInPrepareHeader(_hwi: u64, _hdr: u64, _size: u32) -> u32 { MMSYSERR_INVALHANDLE }
fn waveInReset(_hwi: u64) -> u32 { MMSYSERR_INVALHANDLE }
fn waveInStart(_hwi: u64) -> u32 { MMSYSERR_INVALHANDLE }
fn waveInUnprepareHeader(_hwi: u64, _hdr: u64, _size: u32) -> u32 { MMSYSERR_INVALHANDLE }
fn waveOutMessage(_hwo: u64, _msg: u32, _dw1: u64, _dw2: u64) -> u32 { MMSYSERR_NOTSUPPORTED }
}

pub(crate) fn resolve(api: ExtendedWin32Api) -> Option<*const ()> {
    Some(match api {
        // kernel32
        ExtendedWin32Api::CreateJobObjectA => CreateJobObjectA as *const (),
        ExtendedWin32Api::DebugActiveProcess => DebugActiveProcess as *const (),
        ExtendedWin32Api::DebugActiveProcessStop => DebugActiveProcessStop as *const (),
        ExtendedWin32Api::DeleteFileTransactedW => DeleteFileTransactedW as *const (),
        ExtendedWin32Api::EnumResourceNamesW => EnumResourceNamesW as *const (),
        ExtendedWin32Api::FoldStringW => FoldStringW as *const (),
        ExtendedWin32Api::GetBinaryTypeW => GetBinaryTypeW as *const (),
        ExtendedWin32Api::GetDriveTypeA => GetDriveTypeA as *const (),
        ExtendedWin32Api::GetLogicalDriveStringsA => GetLogicalDriveStringsA as *const (),
        ExtendedWin32Api::GetPrivateProfileStringA => GetPrivateProfileStringA as *const (),
        ExtendedWin32Api::GetPrivateProfileStringW => GetPrivateProfileStringW as *const (),
        ExtendedWin32Api::GetPrivateProfileIntW => GetPrivateProfileIntW as *const (),
        ExtendedWin32Api::WritePrivateProfileStringW => WritePrivateProfileStringW as *const (),
        ExtendedWin32Api::GetNumaNodeProcessorMaskEx => GetNumaNodeProcessorMaskEx as *const (),
        ExtendedWin32Api::GetNumaProcessorNode => GetNumaProcessorNode as *const (),
        ExtendedWin32Api::GetNumaProcessorNodeEx => GetNumaProcessorNodeEx as *const (),
        ExtendedWin32Api::GetThreadIdealProcessorEx => GetThreadIdealProcessorEx as *const (),
        ExtendedWin32Api::QueryMemoryResourceNotification => QueryMemoryResourceNotification as *const (),
        ExtendedWin32Api::SetConsoleScreenBufferSize => SetConsoleScreenBufferSize as *const (),
        ExtendedWin32Api::SetConsoleWindowInfo => SetConsoleWindowInfo as *const (),
        ExtendedWin32Api::SetCriticalSectionSpinCount => SetCriticalSectionSpinCount as *const (),
        ExtendedWin32Api::GetTempFileNameA => GetTempFileNameA as *const (),
        ExtendedWin32Api::GetVolumeNameForVolumeMountPointW => GetVolumeNameForVolumeMountPointW as *const (),
        ExtendedWin32Api::IsBadWritePtr => IsBadWritePtr as *const (),
        ExtendedWin32Api::Module32First => Module32First as *const (),
        ExtendedWin32Api::Module32Next => Module32Next as *const (),
        ExtendedWin32Api::MoveFileTransactedW => MoveFileTransactedW as *const (),
        ExtendedWin32Api::MulDiv => MulDiv as *const (),
        ExtendedWin32Api::ReplaceFileW => ReplaceFileW as *const (),
        ExtendedWin32Api::SetFileAttributesA => SetFileAttributesA as *const (),
        ExtendedWin32Api::SetSystemPowerState => SetSystemPowerState as *const (),
        // advapi32 / shlwapi registry + service/token
        ExtendedWin32Api::RegCreateKeyA => crate::win64_registry::RegCreateKeyA as *const (),
        ExtendedWin32Api::RegDeleteValueA => crate::win64_registry::RegDeleteValueA as *const (),
        ExtendedWin32Api::RegDeleteTreeA => crate::win64_registry::RegDeleteTreeA as *const (),
        ExtendedWin32Api::SHDeleteKeyA => crate::win64_registry::SHDeleteKeyA as *const (),
        ExtendedWin32Api::SHDeleteKeyW => crate::win64_registry::RegDeleteTreeW as *const (),
        ExtendedWin32Api::CloseEventLog => CloseEventLog as *const (),
        ExtendedWin32Api::CreateProcessAsUserW => CreateProcessAsUserW as *const (),
        ExtendedWin32Api::DuplicateTokenEx => crate::win64_security::DuplicateTokenEx as *const (),
        ExtendedWin32Api::IsValidSid => IsValidSid as *const (),
        ExtendedWin32Api::OpenEventLogA => OpenEventLogA as *const (),
        ExtendedWin32Api::QueryServiceConfigW => QueryServiceConfigW as *const (),
        ExtendedWin32Api::QueryServiceStatusEx => QueryServiceStatusEx as *const (),
        ExtendedWin32Api::ReadEventLogW => ReadEventLogW as *const (),
        ExtendedWin32Api::StartServiceW => StartServiceW as *const (),
        ExtendedWin32Api::CompleteAuthToken => CompleteAuthToken as *const (),
        ExtendedWin32Api::CertCreateCertificateContext => CertCreateCertificateContext as *const (),
        ExtendedWin32Api::CertDuplicateCertificateContext => CertDuplicateCertificateContext as *const (),
        ExtendedWin32Api::CertFreeCertificateContext => CertFreeCertificateContext as *const (),
        ExtendedWin32Api::CertOpenStore => CertOpenStore as *const (),
        ExtendedWin32Api::CertOpenSystemStoreA => CertOpenSystemStoreA as *const (),
        ExtendedWin32Api::CertOpenSystemStoreW => CertOpenSystemStoreW as *const (),
        ExtendedWin32Api::CertVerifyCertificateChainPolicy => CertVerifyCertificateChainPolicy as *const (),
        ExtendedWin32Api::CertCloseStore => CertCloseStore as *const (),
        ExtendedWin32Api::CertAddCertificateContextToStore => CertAddCertificateContextToStore as *const (),
        ExtendedWin32Api::CertEnumCertificatesInStore => CertEnumCertificatesInStore as *const (),
        ExtendedWin32Api::CertGetCertificateChain => CertGetCertificateChain as *const (),
        ExtendedWin32Api::CertFreeCertificateChain => CertFreeCertificateChain as *const (),
        ExtendedWin32Api::RtlGetUnloadEventTraceEx => RtlGetUnloadEventTraceEx as *const (),
        // shell32 / oleaut32 / comctl32 / imagehlp / iphlpapi / setupapi
        ExtendedWin32Api::IsUserAnAdmin => IsUserAnAdmin as *const (),
        ExtendedWin32Api::DragAcceptFiles => DragAcceptFiles as *const (),
        ExtendedWin32Api::DragFinish => DragFinish as *const (),
        ExtendedWin32Api::ExtractIconExA => ExtractIconExA as *const (),
        ExtendedWin32Api::SHGetMalloc => SHGetMalloc as *const (),
        ExtendedWin32Api::ShellExecuteExA => ShellExecuteExA as *const (),
        ExtendedWin32Api::VariantCopy => VariantCopy as *const (),
        ExtendedWin32Api::VariantChangeType => VariantChangeType as *const (),
        ExtendedWin32Api::SysStringByteLen => SysStringByteLen as *const (),
        ExtendedWin32Api::InitCommonControlsEx => InitCommonControlsEx as *const (),
        ExtendedWin32Api::ImageAddCertificate => ImageAddCertificate as *const (),
        ExtendedWin32Api::ImageEnumerateCertificates => ImageEnumerateCertificates as *const (),
        ExtendedWin32Api::ImageRemoveCertificate => ImageRemoveCertificate as *const (),
        ExtendedWin32Api::ConvertInterfaceGuidToLuid => ConvertInterfaceGuidToLuid as *const (),
        ExtendedWin32Api::GetBestInterface => GetBestInterface as *const (),
        ExtendedWin32Api::GetExtendedTcpTable => GetExtendedTcpTable as *const (),
        ExtendedWin32Api::GetIfEntry2 => GetIfEntry2 as *const (),
        ExtendedWin32Api::NotifyAddrChange => crate::win64_winsock::NotifyAddrChange as *const (),
        ExtendedWin32Api::CM_Locate_DevNodeA => CM_Locate_DevNodeA as *const (),
        ExtendedWin32Api::SetupDiClassGuidsFromNameA => SetupDiClassGuidsFromNameA as *const (),
        ExtendedWin32Api::SetupDiGetDeviceInstanceIdA => SetupDiGetDeviceInstanceIdA as *const (),
        ExtendedWin32Api::SetupDiGetDeviceRegistryPropertyA => SetupDiGetDeviceRegistryPropertyA as *const (),
        // user32
        ExtendedWin32Api::AllowSetForegroundWindow => AllowSetForegroundWindow as *const (),
        ExtendedWin32Api::AttachThreadInput => AttachThreadInput as *const (),
        ExtendedWin32Api::ChangeDisplaySettingsExA => ChangeDisplaySettingsExA as *const (),
        ExtendedWin32Api::ChangeDisplaySettingsW => ChangeDisplaySettingsW as *const (),
        ExtendedWin32Api::CreateDialogParamW => CreateDialogParamW as *const (),
        ExtendedWin32Api::IsDialogMessageW => IsDialogMessageW as *const (),
        ExtendedWin32Api::GetDlgItemTextW => GetDlgItemTextW as *const (),
        ExtendedWin32Api::InsertMenuItemW => InsertMenuItemW as *const (),
        ExtendedWin32Api::DrawStateW => DrawStateW as *const (),
        ExtendedWin32Api::GetSysColorBrush => GetSysColorBrush as *const (),
        ExtendedWin32Api::LoadCursorFromFileW => LoadCursorFromFileW as *const (),
        ExtendedWin32Api::LoadAcceleratorsW => LoadAcceleratorsW as *const (),
        ExtendedWin32Api::DestroyAcceleratorTable => DestroyAcceleratorTable as *const (),
        ExtendedWin32Api::TranslateAcceleratorW => TranslateAcceleratorW as *const (),
        ExtendedWin32Api::RegisterHotKey => RegisterHotKey as *const (),
        ExtendedWin32Api::UnregisterHotKey => UnregisterHotKey as *const (),
        ExtendedWin32Api::AddClipboardFormatListener => AddClipboardFormatListener as *const (),
        ExtendedWin32Api::RemoveClipboardFormatListener => RemoveClipboardFormatListener as *const (),
        ExtendedWin32Api::SetWindowDisplayAffinity => SetWindowDisplayAffinity as *const (),
        ExtendedWin32Api::GetWindowDisplayAffinity => GetWindowDisplayAffinity as *const (),
        ExtendedWin32Api::CheckMenuItem => CheckMenuItem as *const (),
        ExtendedWin32Api::CreateDialogIndirectParamA => CreateDialogIndirectParamA as *const (),
        ExtendedWin32Api::CreateIconFromResource => CreateIconFromResource as *const (),
        ExtendedWin32Api::CreateIconFromResourceEx => CreateIconFromResourceEx as *const (),
        ExtendedWin32Api::LookupIconIdFromDirectoryEx => LookupIconIdFromDirectoryEx as *const (),
        ExtendedWin32Api::CreatePopupMenu => CreatePopupMenu as *const (),
        ExtendedWin32Api::DeleteMenu => DeleteMenu as *const (),
        ExtendedWin32Api::DestroyCursor => DestroyCursor as *const (),
        ExtendedWin32Api::DestroyMenu => DestroyMenu as *const (),
        ExtendedWin32Api::DialogBoxIndirectParamA => DialogBoxIndirectParamA as *const (),
        ExtendedWin32Api::DialogBoxIndirectParamW => DialogBoxIndirectParamW as *const (),
        ExtendedWin32Api::DialogBoxParamA => DialogBoxParamA as *const (),
        ExtendedWin32Api::DisplayConfigSetDeviceInfo => DisplayConfigSetDeviceInfo as *const (),
        ExtendedWin32Api::DrawTextW => DrawTextW as *const (),
        ExtendedWin32Api::EnableMenuItem => EnableMenuItem as *const (),
        ExtendedWin32Api::EndDialog => EndDialog as *const (),
        ExtendedWin32Api::EnumClipboardFormats => EnumClipboardFormats as *const (),
        ExtendedWin32Api::EnumDesktopWindows => EnumDesktopWindows as *const (),
        ExtendedWin32Api::ExitWindowsEx => ExitWindowsEx as *const (),
        ExtendedWin32Api::GetClassInfoExW => GetClassInfoExW as *const (),
        ExtendedWin32Api::GetClassLongPtrA => GetClassLongPtrA as *const (),
        ExtendedWin32Api::GetClassNameA => GetClassNameA as *const (),
        ExtendedWin32Api::GetClipCursor => GetClipCursor as *const (),
        ExtendedWin32Api::GetClipboardFormatNameA => GetClipboardFormatNameA as *const (),
        ExtendedWin32Api::GetDlgItemInt => GetDlgItemInt as *const (),
        ExtendedWin32Api::GetMenuItemInfoW => GetMenuItemInfoW as *const (),
        ExtendedWin32Api::GetRawInputBuffer => GetRawInputBuffer as *const (),
        ExtendedWin32Api::GetShellWindow => GetShellWindow as *const (),
        ExtendedWin32Api::GetWindowInfo => GetWindowInfo as *const (),
        ExtendedWin32Api::GetWindowTextLengthA => GetWindowTextLengthA as *const (),
        ExtendedWin32Api::InitializeTouchInjection => InitializeTouchInjection as *const (),
        ExtendedWin32Api::InjectTouchInput => InjectTouchInput as *const (),
        ExtendedWin32Api::InsertMenuW => InsertMenuW as *const (),
        ExtendedWin32Api::IsProcessDPIAware => IsProcessDPIAware as *const (),
        ExtendedWin32Api::IsWindowUnicode => IsWindowUnicode as *const (),
        ExtendedWin32Api::IsZoomed => IsZoomed as *const (),
        ExtendedWin32Api::MapDialogRect => MapDialogRect as *const (),
        ExtendedWin32Api::MapVirtualKeyA => MapVirtualKeyA as *const (),
        ExtendedWin32Api::MapVirtualKeyExA => MapVirtualKeyExA as *const (),
        ExtendedWin32Api::OpenDesktopA => OpenDesktopA as *const (),
        ExtendedWin32Api::PostThreadMessageA => PostThreadMessageA as *const (),
        ExtendedWin32Api::PostThreadMessageW => PostThreadMessageW as *const (),
        ExtendedWin32Api::RegisterWindowMessageA => RegisterWindowMessageA as *const (),
        ExtendedWin32Api::SendMessageA => SendMessageA as *const (),
        ExtendedWin32Api::SendMessageTimeoutA => SendMessageTimeoutA as *const (),
        ExtendedWin32Api::SendNotifyMessageA => SendNotifyMessageA as *const (),
        ExtendedWin32Api::SetActiveWindow => SetActiveWindow as *const (),
        ExtendedWin32Api::SetClassLongPtrA => SetClassLongPtrA as *const (),
        ExtendedWin32Api::SetDlgItemInt => SetDlgItemInt as *const (),
        ExtendedWin32Api::SetDlgItemTextA => SetDlgItemTextA as *const (),
        ExtendedWin32Api::SetLayeredWindowAttributes => SetLayeredWindowAttributes as *const (),
        ExtendedWin32Api::SetWindowRgn => SetWindowRgn as *const (),
        ExtendedWin32Api::ToUnicode => ToUnicode as *const (),
        ExtendedWin32Api::UnionRect => UnionRect as *const (),
        ExtendedWin32Api::VkKeyScanExA => VkKeyScanExA as *const (),
        ExtendedWin32Api::keybd_event => keybd_event as *const (),
        // gdi32
        ExtendedWin32Api::AddFontMemResourceEx => AddFontMemResourceEx as *const (),
        ExtendedWin32Api::CombineRgn => crate::win64_gdi::region::CombineRgn as *const (),
        ExtendedWin32Api::CreateFontW => CreateFontW as *const (),
        ExtendedWin32Api::DescribePixelFormat => DescribePixelFormat as *const (),
        ExtendedWin32Api::GetBitmapBits => GetBitmapBits as *const (),
        ExtendedWin32Api::GetPixelFormat => GetPixelFormat as *const (),
        ExtendedWin32Api::GetTextExtentPoint32A => GetTextExtentPoint32A as *const (),
        ExtendedWin32Api::GetTextExtentPoint32W => GetTextExtentPoint32W as *const (),
        ExtendedWin32Api::RemoveFontMemResourceEx => RemoveFontMemResourceEx as *const (),
        ExtendedWin32Api::TextOutW => TextOutW as *const (),
        // imm32
        ExtendedWin32Api::ImmGetCandidateListW => ImmGetCandidateListW as *const (),
        ExtendedWin32Api::ImmGetIMEFileNameA => ImmGetIMEFileNameA as *const (),
        ExtendedWin32Api::ImmSetCompositionStringW => ImmSetCompositionStringW as *const (),
        // winmm
        ExtendedWin32Api::mixerClose => mixerClose as *const (),
        ExtendedWin32Api::mixerGetControlDetailsA => mixerGetControlDetailsA as *const (),
        ExtendedWin32Api::mixerGetDevCapsA => mixerGetDevCapsA as *const (),
        ExtendedWin32Api::mixerGetID => mixerGetID as *const (),
        ExtendedWin32Api::mixerGetLineControlsA => mixerGetLineControlsA as *const (),
        ExtendedWin32Api::mixerGetLineInfoA => mixerGetLineInfoA as *const (),
        ExtendedWin32Api::mixerOpen => mixerOpen as *const (),
        ExtendedWin32Api::mixerSetControlDetails => mixerSetControlDetails as *const (),
        ExtendedWin32Api::waveInAddBuffer => waveInAddBuffer as *const (),
        ExtendedWin32Api::waveInClose => waveInClose as *const (),
        ExtendedWin32Api::waveInGetDevCapsA => waveInGetDevCapsA as *const (),
        ExtendedWin32Api::waveInGetDevCapsW => waveInGetDevCapsW as *const (),
        ExtendedWin32Api::waveInMessage => waveInMessage as *const (),
        ExtendedWin32Api::waveInOpen => waveInOpen as *const (),
        ExtendedWin32Api::waveInPrepareHeader => waveInPrepareHeader as *const (),
        ExtendedWin32Api::waveInReset => waveInReset as *const (),
        ExtendedWin32Api::waveInStart => waveInStart as *const (),
        ExtendedWin32Api::waveInUnprepareHeader => waveInUnprepareHeader as *const (),
        ExtendedWin32Api::waveOutMessage => waveOutMessage as *const (),
        _ => return crate::win64_gui_compat::resolve(api),
    })
}
