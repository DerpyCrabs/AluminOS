//! Win64 ADVAPI32 Registry ABI bridge backed by `aluminos_win64::registry`.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]
#![allow(dead_code)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{ansi, copy, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;
use alloc::{vec, vec::Vec};
use aluminos_win64::registry::{
    check_buffer_size, encode_ansi_raw, DeserializeError, EncodedValue, RegValue, Registry,
    ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_SUCCESS,
    RRF_ZEROONFAILURE,
};
use spin::Mutex;

const MAX_REG_DATA_BYTES: usize = 16 * 1024 * 1024;

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

/// Resets per-process Win64 registry state to the default Windows 10 22H2 image.
pub(crate) fn reset_process() {
    *REGISTRY.lock() = None;
    let _ = crate::derpl_bridge::wreg_retire_process(rt::pid().max(1));
    while crate::derpl_bridge::wreg_pop_signal_event() != 0 {}
    let _ = crate::derpl_bridge::wreg_clear_session();
}

/// Serializes the active registry tree for persistence (e.g. to ext4).
pub(crate) fn serialize_snapshot() -> Vec<u8> {
    with_registry(|reg| reg.serialize())
}

/// Replaces the active registry tree from a previously serialized snapshot.
pub(crate) fn restore_snapshot(bytes: &[u8]) -> Result<(), DeserializeError> {
    let mut restored = Registry::deserialize(bytes)?;
    seed_dns(&mut restored);
    *REGISTRY.lock() = Some(restored);
    Ok(())
}

fn seed_dns(reg: &mut Registry) {
    let [a, b, c, d] = crate::browser_http::active_dns_server();
    reg.ensure_dns_defaults(&alloc::format!("{a}.{b}.{c}.{d}"));
}

pub(super) fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY.lock();
    let reg = guard.get_or_insert_with(|| {
        let mut reg = Registry::with_default_windows10();
        seed_dns(&mut reg);
        reg
    });
    let result = f(reg);
    let events = reg.take_notifications();
    drop(guard);
    for event in events {
        rt::set_event(event);
    }
    result
}

fn zero_guest_buffer(dst: u64, len: usize) {
    if dst == 0 || len == 0 {
        return;
    }
    let zeros = [0u8; 256];
    let mut remaining = len.min(MAX_REG_DATA_BYTES);
    let mut offset = 0usize;
    while remaining > 0 {
        let chunk = remaining.min(zeros.len());
        copy(dst.wrapping_add(offset as u64), &zeros[..chunk]);
        offset += chunk;
        remaining -= chunk;
    }
}

fn write_value_data(
    encoded: &EncodedValue,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    zero_on_fail: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if type_ptr != 0 {
        put(type_ptr, encoded.kind);
    }
    if data_ptr == 0 {
        if len_ptr != 0 {
            put(len_ptr, encoded.bytes.len() as u32);
        }
        return ERROR_SUCCESS;
    }
    let cap = get::<u32>(len_ptr).unwrap_or(0) as usize;
    put(len_ptr, encoded.bytes.len() as u32);
    match check_buffer_size(encoded.bytes.len(), Some(cap)) {
        Ok(_) => {
            if !encoded.bytes.is_empty() {
                copy(data_ptr, &encoded.bytes);
            }
            ERROR_SUCCESS
        }
        Err((code, _)) => {
            if zero_on_fail {
                zero_guest_buffer(data_ptr, cap);
            }
            code
        }
    }
}

fn write_wide_name(text: &str, dst: u64, len_ptr: u64) -> Result<(), u32> {
    let Some(cap) = get::<u32>(len_ptr) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    if (cap as usize) < units.len() + 1 {
        return Err(ERROR_MORE_DATA);
    }
    if !units.is_empty() {
        copy(dst, &units);
    }
    put(dst.wrapping_add((units.len() * 2) as u64), 0u16);
    put(len_ptr, units.len() as u32);
    Ok(())
}

fn write_ansi_name(text: &str, dst: u64, len_ptr: u64) -> Result<(), u32> {
    let Some(cap) = get::<u32>(len_ptr) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let raw = encode_ansi_raw(text);
    if (cap as usize) < raw.len() + 1 {
        return Err(ERROR_MORE_DATA);
    }
    if !raw.is_empty() {
        copy(dst, &raw);
    }
    put(dst.wrapping_add(raw.len() as u64), 0u8);
    put(len_ptr, raw.len() as u32);
    Ok(())
}

fn open_key_impl(hkey: u64, subkey_ptr: u64, result_ptr: u64, is_wide: bool) -> u32 {
    if result_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| reg.open_key(hkey, subkey.as_deref())) {
            Ok(handle) => {
                put(result_ptr, handle);
                ERROR_SUCCESS
            }
            Err(code) => {
                put(result_ptr, 0u64);
                code
            }
        }
    })
}

fn create_key_impl(
    hkey: u64,
    subkey_ptr: u64,
    class_ptr: u64,
    result_ptr: u64,
    disp_ptr: u64,
    is_wide: bool,
) -> u32 {
    if result_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        let class_name = if class_ptr != 0 {
            if is_wide {
                wide(class_ptr)
            } else {
                ansi(class_ptr)
            }
        } else {
            None
        };
        let now = rt::clock();
        match with_registry(|reg| {
            reg.create_key(hkey, subkey.as_deref(), class_name.as_deref(), now)
        }) {
            Ok((handle, disp)) => {
                put(result_ptr, handle);
                if disp_ptr != 0 {
                    put(disp_ptr, disp);
                }
                ERROR_SUCCESS
            }
            Err(code) => {
                put(result_ptr, 0u64);
                code
            }
        }
    })
}

fn query_value_impl(
    hkey: u64,
    name_ptr: u64,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| reg.query_value_encoded(hkey, name.as_deref(), is_wide)) {
            Ok(encoded) => write_value_data(&encoded, type_ptr, data_ptr, len_ptr, false),
            Err(code) => code,
        }
    })
}

fn get_value_impl(
    hkey: u64,
    subkey_ptr: u64,
    value_ptr: u64,
    flags: u32,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let zero_on_fail = (flags & RRF_ZEROONFAILURE) != 0;
    let orig_cap = if data_ptr != 0 {
        get::<u32>(len_ptr).unwrap_or(0) as usize
    } else {
        0
    };
    kernel(|_| {
        let subkey = if subkey_ptr != 0 {
            if is_wide {
                wide(subkey_ptr)
            } else {
                ansi(subkey_ptr)
            }
        } else {
            None
        };
        let value = if value_ptr != 0 {
            if is_wide {
                wide(value_ptr)
            } else {
                ansi(value_ptr)
            }
        } else {
            None
        };
        match with_registry(|reg| {
            reg.get_value_encoded(hkey, subkey.as_deref(), value.as_deref(), flags, is_wide)
        }) {
            Ok(encoded) => write_value_data(&encoded, type_ptr, data_ptr, len_ptr, zero_on_fail),
            Err(code) => {
                if zero_on_fail && data_ptr != 0 {
                    zero_guest_buffer(data_ptr, orig_cap);
                }
                code
            }
        }
    })
}

fn set_value_impl(
    hkey: u64,
    name_ptr: u64,
    kind: u32,
    data_ptr: u64,
    cb_data: u32,
    is_wide: bool,
) -> u32 {
    let len = cb_data as usize;
    if len > MAX_REG_DATA_BYTES || (len > 0 && data_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        let mut raw = vec![0u8; len];
        if len > 0 && !read_bytes(data_ptr, &mut raw) {
            return ERROR_INVALID_PARAMETER;
        }
        let value = if is_wide {
            RegValue::decode_utf16(kind, &raw)
        } else {
            RegValue::decode_ansi(kind, &raw)
        };
        let now = rt::clock();
        match with_registry(|reg| reg.set_value(hkey, name.as_deref(), value, now)) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn delete_value_impl(hkey: u64, name_ptr: u64, is_wide: bool) -> u32 {
    kernel(|_| {
        let name = if name_ptr != 0 {
            if is_wide {
                wide(name_ptr)
            } else {
                ansi(name_ptr)
            }
        } else {
            None
        };
        let now = rt::clock();
        match with_registry(|reg| reg.delete_value(hkey, name.as_deref(), now)) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn delete_key_impl(hkey: u64, subkey_ptr: u64, is_wide: bool) -> u32 {
    if subkey_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let Some(subkey) = (if is_wide {
            wide(subkey_ptr)
        } else {
            ansi(subkey_ptr)
        }) else {
            return ERROR_INVALID_PARAMETER;
        };
        let now = rt::clock();
        match with_registry(|reg| reg.delete_key(hkey, &subkey, now)) {
            Ok(()) => ERROR_SUCCESS,
            Err(code) => code,
        }
    })
}

fn enum_key_impl(
    hkey: u64,
    index: u32,
    name_ptr: u64,
    name_len_ptr: u64,
    class_ptr: u64,
    class_len_ptr: u64,
    last_write_ptr: u64,
    is_wide: bool,
) -> u32 {
    if name_ptr == 0 || name_len_ptr == 0 || (class_ptr != 0 && class_len_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let entry = match with_registry(|reg| reg.enum_key(hkey, index)) {
            Ok(e) => e,
            Err(code) => return code,
        };
        let name_res = if is_wide {
            write_wide_name(&entry.name, name_ptr, name_len_ptr)
        } else {
            write_ansi_name(&entry.name, name_ptr, name_len_ptr)
        };
        if let Err(code) = name_res {
            return code;
        }
        if class_ptr != 0 {
            let cls_res = if is_wide {
                write_wide_name(&entry.class_name, class_ptr, class_len_ptr)
            } else {
                write_ansi_name(&entry.class_name, class_ptr, class_len_ptr)
            };
            if let Err(code) = cls_res {
                return code;
            }
        } else if class_len_ptr != 0 {
            let cls_len = if is_wide {
                entry.class_name.encode_utf16().count() as u32
            } else {
                encode_ansi_raw(&entry.class_name).len() as u32
            };
            put(class_len_ptr, cls_len);
        }
        if last_write_ptr != 0 {
            put(last_write_ptr, entry.last_write);
        }
        ERROR_SUCCESS
    })
}

fn enum_value_impl(
    hkey: u64,
    index: u32,
    name_ptr: u64,
    name_len_ptr: u64,
    type_ptr: u64,
    data_ptr: u64,
    data_len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if name_ptr == 0 || name_len_ptr == 0 || (data_ptr != 0 && data_len_ptr == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let entry = match with_registry(|reg| reg.enum_value(hkey, index)) {
            Ok(e) => e,
            Err(code) => return code,
        };
        let encoded = EncodedValue {
            kind: entry.value.kind(),
            bytes: if is_wide {
                entry.value.encode_utf16()
            } else {
                entry.value.encode_ansi()
            },
        };
        if type_ptr != 0 {
            put(type_ptr, encoded.kind);
        }
        let name_res = if is_wide {
            write_wide_name(&entry.name, name_ptr, name_len_ptr)
        } else {
            write_ansi_name(&entry.name, name_ptr, name_len_ptr)
        };
        if let Err(code) = name_res {
            if data_len_ptr != 0 {
                put(data_len_ptr, encoded.bytes.len() as u32);
            }
            return code;
        }
        write_value_data(&encoded, 0, data_ptr, data_len_ptr, false)
    })
}

fn query_info_key_impl(
    hkey: u64,
    class_ptr: u64,
    class_len_ptr: u64,
    subkeys_ptr: u64,
    max_subkey_ptr: u64,
    max_class_ptr: u64,
    values_ptr: u64,
    max_value_name_ptr: u64,
    max_value_len_ptr: u64,
    sec_desc_ptr: u64,
    last_write_ptr: u64,
    is_wide: bool,
) -> u32 {
    if class_ptr != 0 && class_len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let info = match with_registry(|reg| reg.query_info_key(hkey)) {
            Ok(i) => i,
            Err(code) => return code,
        };
        if class_ptr != 0 {
            let cls_res = if is_wide {
                write_wide_name(&info.class_name, class_ptr, class_len_ptr)
            } else {
                write_ansi_name(&info.class_name, class_ptr, class_len_ptr)
            };
            if let Err(code) = cls_res {
                return code;
            }
        } else if class_len_ptr != 0 {
            let cls_len = if is_wide {
                info.class_name.encode_utf16().count() as u32
            } else {
                encode_ansi_raw(&info.class_name).len() as u32
            };
            put(class_len_ptr, cls_len);
        }
        if subkeys_ptr != 0 {
            put(subkeys_ptr, info.subkey_count);
        }
        if max_subkey_ptr != 0 {
            put(
                max_subkey_ptr,
                if is_wide {
                    info.max_subkey_len_utf16
                } else {
                    info.max_subkey_len_ansi
                },
            );
        }
        if max_class_ptr != 0 {
            put(
                max_class_ptr,
                if is_wide {
                    info.max_class_len_utf16
                } else {
                    info.max_class_len_ansi
                },
            );
        }
        if values_ptr != 0 {
            put(values_ptr, info.value_count);
        }
        if max_value_name_ptr != 0 {
            put(
                max_value_name_ptr,
                if is_wide {
                    info.max_value_name_len_utf16
                } else {
                    info.max_value_name_len_ansi
                },
            );
        }
        if max_value_len_ptr != 0 {
            put(
                max_value_len_ptr,
                if is_wide {
                    info.max_value_len_utf16
                } else {
                    info.max_value_len_ansi
                },
            );
        }
        if sec_desc_ptr != 0 {
            put(sec_desc_ptr, 0u32);
        }
        if last_write_ptr != 0 {
            put(last_write_ptr, info.last_write);
        }
        ERROR_SUCCESS
    })
}

win64_fn! {
pub(crate) fn reg_notify_change_key_value(key: u64, subtree: u32, filter: u32, event: u64, asynchronous: u32) -> u32 {
    kernel(|_| {
        let sync = asynchronous == 0;
        let event = if sync { rt::event(0, 0, 0) } else { event };
        if event == 0 { return ERROR_INVALID_HANDLE; }
        let status = with_registry(|reg| {
            if !reg.is_valid_handle(key) { return Err(ERROR_INVALID_HANDLE); }
            let core_filter = filter & !0x1000_0000;
            if core_filter == 0 || (core_filter & !0x0f) != 0 {
                return Err(ERROR_INVALID_PARAMETER);
            }
            if !sync && !rt::reset_event(event) { return Err(ERROR_INVALID_HANDLE); }
            reg.watch_key(key, subtree != 0, filter, event)
        });
        if sync {
            let failed = status.is_ok() && rt::wait_single(event, u32::MAX) != 0;
            rt::close_handle(event);
            if failed { return ERROR_INVALID_HANDLE; }
        }
        status.err().unwrap_or(ERROR_SUCCESS)
    })
}

pub(crate) fn RegOpenKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegOpenKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    _samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    _samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegCreateKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(hKey, lpSubKey, 0, phkResult, 0, false)
}

pub(crate) fn RegCreateKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(hKey, lpSubKey, 0, phkResult, 0, true)
}

pub(crate) fn RegCreateKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    _samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, false)
}

pub(crate) fn RegCreateKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    _samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, true)
}

pub(crate) fn RegQueryValueExA(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    query_value_impl(hKey, lpValueName, lpType, lpData, lpcbData, false)
}

pub(crate) fn RegQueryValueExW(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    query_value_impl(hKey, lpValueName, lpType, lpData, lpcbData, true)
}

pub(crate) fn RegGetValueA(
    hKey: u64,
    lpSubKey: u64,
    lpValue: u64,
    dwFlags: u32,
    pdwType: u64,
    pvData: u64,
    pcbData: u64,
) -> u32 {
    get_value_impl(hKey, lpSubKey, lpValue, dwFlags, pdwType, pvData, pcbData, false)
}

pub(crate) fn RegGetValueW(
    hKey: u64,
    lpSubKey: u64,
    lpValue: u64,
    dwFlags: u32,
    pdwType: u64,
    pvData: u64,
    pcbData: u64,
) -> u32 {
    get_value_impl(hKey, lpSubKey, lpValue, dwFlags, pdwType, pvData, pcbData, true)
}

pub(crate) fn RegSetValueExA(
    hKey: u64,
    lpValueName: u64,
    _reserved: u32,
    dwType: u32,
    lpData: u64,
    cbData: u32,
) -> u32 {
    set_value_impl(hKey, lpValueName, dwType, lpData, cbData, false)
}

pub(crate) fn RegSetValueExW(
    hKey: u64,
    lpValueName: u64,
    _reserved: u32,
    dwType: u32,
    lpData: u64,
    cbData: u32,
) -> u32 {
    set_value_impl(hKey, lpValueName, dwType, lpData, cbData, true)
}

pub(crate) fn RegDeleteValueA(hKey: u64, lpValueName: u64) -> u32 {
    delete_value_impl(hKey, lpValueName, false)
}

pub(crate) fn RegDeleteValueW(hKey: u64, lpValueName: u64) -> u32 {
    delete_value_impl(hKey, lpValueName, true)
}

pub(crate) fn RegDeleteKeyA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteKeyW(hKey: u64, lpSubKey: u64) -> u32 {
    delete_key_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegDeleteKeyExA(hKey: u64, lpSubKey: u64, _samDesired: u32, _reserved: u32) -> u32 {
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteKeyExW(hKey: u64, lpSubKey: u64, _samDesired: u32, _reserved: u32) -> u32 {
    delete_key_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegDeleteTreeA(hKey: u64, lpSubKey: u64) -> u32 {
    if lpSubKey == 0 {
        return ERROR_SUCCESS;
    }
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn SHDeleteKeyA(hKey: u64, lpSubKey: u64) -> u32 {
    if lpSubKey == 0 {
        return ERROR_SUCCESS;
    }
    delete_key_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegEnumKeyExA(
    hKey: u64,
    dwIndex: u32,
    lpName: u64,
    lpcchName: u64,
    _lpReserved: u64,
    lpClass: u64,
    lpcchClass: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    enum_key_impl(
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        false,
    )
}

pub(crate) fn RegEnumKeyExW(
    hKey: u64,
    dwIndex: u32,
    lpName: u64,
    lpcchName: u64,
    _lpReserved: u64,
    lpClass: u64,
    lpcchClass: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    enum_key_impl(
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        true,
    )
}

pub(crate) fn RegEnumValueA(
    hKey: u64,
    dwIndex: u32,
    lpValueName: u64,
    lpcchValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    enum_value_impl(
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpType,
        lpData,
        lpcbData,
        false,
    )
}

pub(crate) fn RegEnumValueW(
    hKey: u64,
    dwIndex: u32,
    lpValueName: u64,
    lpcchValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    enum_value_impl(
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpType,
        lpData,
        lpcbData,
        true,
    )
}

pub(crate) fn RegQueryInfoKeyA(
    hKey: u64,
    lpClass: u64,
    lpcchClass: u64,
    _lpReserved: u64,
    lpcSubKeys: u64,
    lpcbMaxSubKeyLen: u64,
    lpcbMaxClassLen: u64,
    lpcValues: u64,
    lpcbMaxValueNameLen: u64,
    lpcbMaxValueLen: u64,
    lpcbSecurityDescriptor: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    query_info_key_impl(
        hKey,
        lpClass,
        lpcchClass,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        false,
    )
}

pub(crate) fn RegQueryInfoKeyW(
    hKey: u64,
    lpClass: u64,
    lpcchClass: u64,
    _lpReserved: u64,
    lpcSubKeys: u64,
    lpcbMaxSubKeyLen: u64,
    lpcbMaxClassLen: u64,
    lpcValues: u64,
    lpcbMaxValueNameLen: u64,
    lpcbMaxValueLen: u64,
    lpcbSecurityDescriptor: u64,
    lpftLastWriteTime: u64,
) -> u32 {
    query_info_key_impl(
        hKey,
        lpClass,
        lpcchClass,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        true,
    )
}

pub(crate) fn RegCloseKey(hKey: u64) -> u32 {
    kernel(|_| match with_registry(|reg| reg.close_key(hKey)) {
        Ok(()) => ERROR_SUCCESS,
        Err(code) => code,
    })
}

pub(crate) fn RegFlushKey(hKey: u64) -> u32 {
    kernel(|_| {
        if with_registry(|reg| reg.is_valid_handle(hKey)) {
            ERROR_SUCCESS
        } else {
            ERROR_INVALID_HANDLE
        }
    })
}
}
