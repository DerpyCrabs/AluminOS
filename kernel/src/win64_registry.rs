//! Registry handles and guest buffers for the Win64 entry points.
#![forbid(unsafe_code)]
#![allow(non_snake_case, dead_code)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{ansi, copy, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;
use alloc::{string::String, vec, vec::Vec};
use aluminos_win64::derpl_ffi::registry_store::{safe as ffi, *};
use aluminos_win64::registry::{
    DeserializeError, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA,
    ERROR_SUCCESS, RRF_ZEROONFAILURE, RegValue, RootHive,
};
use spin::Mutex;

const MAX_REG_DATA_BYTES: usize = 16 * 1024 * 1024;
const QUERY: u32 = 1;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;

fn status(code: u32) -> Result<(), u32> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(code)
    }
}

pub(crate) fn is_registry_handle(h: u64) -> bool {
    wrg_is_registry_handle(h)
}

fn bytes(name: Option<&str>) -> &[u8] {
    name.unwrap_or_default().as_bytes()
}

pub(super) struct Registry {
    store: u64,
    pid: u32,
}

impl Drop for Registry {
    fn drop(&mut self) {
        // Only idle sessions and unpublished restore candidates are dropped.
        let destroyed = wrg_destroy(self.store);
        debug_assert!(destroyed || self.store == 0);
    }
}

impl Registry {
    fn key(&self, hkey: u64) -> WrgKey {
        WrgKey {
            store: self.store,
            pid: self.pid,
            hkey,
        }
    }

    fn resolve(&self, h: u64, need: u32) -> Result<WrgOpen, u32> {
        let result = wrg_resolve(self.key(h), need);
        status(result.error)?;
        Ok(result)
    }

    pub(super) fn open_key(&mut self, h: u64, path: Option<&str>) -> Result<u64, u32> {
        self.open_key_access(h, path, MAXIMUM_ALLOWED)
    }

    pub(super) fn open_key_access(
        &mut self,
        h: u64,
        path: Option<&str>,
        access: u32,
    ) -> Result<u64, u32> {
        let opened = ffi::wrg_open_key(self.key(h), bytes(path), access);
        status(opened.error)?;
        Ok(opened.hkey)
    }

    pub(super) fn create_key(
        &mut self,
        h: u64,
        path: Option<&str>,
        class: Option<&str>,
        now: u64,
    ) -> Result<(u64, u32), u32> {
        self.create_key_access(h, path, class, now, MAXIMUM_ALLOWED)
    }

    pub(super) fn create_key_access(
        &mut self,
        h: u64,
        path: Option<&str>,
        class: Option<&str>,
        now: u64,
        access: u32,
    ) -> Result<(u64, u32), u32> {
        let opened = ffi::wrg_create_key(self.key(h), bytes(path), bytes(class), access, now);
        status(opened.error)?;
        Ok((opened.hkey, opened.disposition))
    }

    fn close_key(&self, h: u64) -> Result<(), u32> {
        status(wrg_close_key(self.key(h)))
    }

    pub(super) fn query_value(&mut self, h: u64, name: Option<&str>) -> Result<RegValue, u32> {
        let read =
            |out: Option<&mut [u8]>| ffi::wrg_query_value(self.key(h), bytes(name), true, out);
        let size = read(None);
        status(size.error)?;
        let mut data = vec![0; size.size];
        let value = read(Some(&mut data));
        status(value.error)?;
        Ok(RegValue::decode_utf16(value.kind, &data))
    }

    pub(super) fn set_value(
        &mut self,
        h: u64,
        name: Option<&str>,
        value: RegValue,
        now: u64,
    ) -> Result<(), u32> {
        status(ffi::wrg_set_value(
            self.key(h),
            bytes(name),
            value.kind(),
            &value.encode_utf16(),
            true,
            now,
        ))
    }

    pub(super) fn delete_open_key(&mut self, h: u64, now: u64) -> Result<(), u32> {
        status(wrg_delete_open_key(self.key(h), now))
    }

    fn delete_tree(&self, h: u64, path: Option<&str>, now: u64) -> Result<(), u32> {
        status(ffi::wrg_delete_tree(
            self.key(h),
            path.map(str::as_bytes),
            now,
        ))
    }

    fn snapshot(&self) -> Result<(Vec<u8>, u64), u32> {
        let size = ffi::wrg_snapshot(self.store, None);
        status(size.error)?;
        let mut bytes = vec![0; size.size];
        let snapshot = ffi::wrg_snapshot(self.store, Some(&mut bytes));
        status(snapshot.error)?;
        Ok((bytes, snapshot.epoch))
    }

    fn drain_signals(&self) -> Vec<u64> {
        core::iter::from_fn(|| {
            let pin = wrg_pop_signal_event(self.store);
            (pin != 0).then_some(pin)
        })
        .collect()
    }
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);
static WRITER: Mutex<()> = Mutex::new(());
const SNAPSHOT: &str = "/native/win64/registry.bin";
const TEMP: &str = "/native/win64/registry.bin.tmp";

fn dns_server() -> String {
    let [a, b, c, d] = crate::browser_http::active_dns_server();
    alloc::format!("{a}.{b}.{c}.{d}")
}

fn session_pid() -> u32 {
    let pid = rt::pid();
    if pid != 0 {
        pid
    } else {
        crate::win64_multiprocess::primary_pid()
    }
}

fn deliver(pins: Vec<u64>) {
    for pin in pins {
        if !rt::set_event(pin) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: registry event delivery failed"
            ));
        }
        rt::close_handle(pin);
    }
}

pub(super) fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    let mut guard = REGISTRY.lock();
    let pid = rt::pid();
    let reg = guard.get_or_insert_with(|| Registry {
        store: ffi::wrg_new(1, false, dns_server().as_bytes()),
        pid,
    });
    reg.pid = pid;
    let result = f(reg);
    let pins = reg.drain_signals();
    if reg.store == 0 {
        *guard = None;
    }
    drop(guard);
    deliver(pins);
    result
}

pub(crate) fn retire_process(pid: u32) {
    let guard = REGISTRY.lock();
    let Some(reg) = guard.as_ref() else { return };
    wrg_retire_process(reg.store, pid);
    let pins = reg.drain_signals();
    drop(guard);
    deliver(pins);
}

pub(crate) fn reset_process() {
    retire_process(session_pid());
    let mut guard = REGISTRY.lock();
    if guard.as_ref().is_some_and(|r| wrg_clear_session(r.store)) {
        *guard = None;
    }
}

pub(crate) fn duplicate(
    src: u32,
    h: u64,
    dst: Option<u32>,
    access: u32,
    options: u32,
) -> Result<u64, u32> {
    with_registry(|reg| {
        let opened = wrg_duplicate(reg.key(h), src, dst.unwrap_or_default(), access, options);
        status(opened.error)?;
        Ok(opened.hkey)
    })
}

pub(crate) fn serialize_snapshot() -> Vec<u8> {
    with_registry(|reg| reg.snapshot().map(|(bytes, _)| bytes).unwrap_or_default())
}

pub(crate) fn restore_snapshot(bytes: &[u8]) -> Result<(), DeserializeError> {
    let _writer = WRITER.try_lock().ok_or(DeserializeError::InvalidRoot)?;
    let mut guard = REGISTRY.lock();
    let pid = session_pid();
    if pid == 0 {
        return Err(DeserializeError::InvalidRoot);
    }
    let restore = |reg: &Registry| match ffi::wrg_restore(reg.store, bytes, dns_server().as_bytes())
    {
        ERROR_SUCCESS => Ok(()),
        1009 => Err(DeserializeError::from_rejected_snapshot(bytes)),
        _ => Err(DeserializeError::InvalidRoot),
    };
    if let Some(reg) = guard.as_ref() {
        return restore(reg);
    }
    let fresh = Registry {
        store: ffi::wrg_new(0, false, b""),
        pid,
    };
    restore(&fresh)?;
    *guard = Some(fresh);
    Ok(())
}

pub(crate) fn flush_snapshot() -> Result<(), u32> {
    persist_snapshot(|bytes| {
        crate::win64_runtime::write_ext4_file_opt(TEMP, bytes)
            && rt::move_file(rt::callback_teb(), TEMP, SNAPSHOT, true) != 0
    })
}

fn persist_snapshot(publish: impl FnOnce(&[u8]) -> bool) -> Result<(), u32> {
    let _writer = WRITER.try_lock().ok_or(170u32)?;
    let snapshot = with_registry(|reg| {
        if reg.store == 0 {
            return Err(8);
        }
        wrg_dirty(reg.store)
            .then(|| reg.snapshot().map(|(data, epoch)| (reg.store, data, epoch)))
            .transpose()
    })?;
    if let Some((store, bytes, epoch)) = snapshot {
        if !publish(&bytes) {
            return Err(1016);
        }
        wrg_mark_persisted(store, epoch);
    }
    Ok(())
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

fn guest_string(ptr: u64, is_wide: bool) -> Option<String> {
    if ptr == 0 {
        None
    } else if is_wide {
        wide(ptr)
    } else {
        ansi(ptr)
    }
}

fn open_key_impl(access: u32, hkey: u64, subkey_ptr: u64, result_ptr: u64, is_wide: bool) -> u32 {
    if result_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let path = guest_string(subkey_ptr, is_wide);
        let opened = with_registry(|r| r.open_key_access(hkey, path.as_deref(), access));
        put(result_ptr, opened.unwrap_or_default());
        opened.err().unwrap_or(ERROR_SUCCESS)
    })
}

fn create_key_impl(
    access: u32,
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
        let path = guest_string(subkey_ptr, is_wide);
        let class = guest_string(class_ptr, is_wide);
        let now = rt::clock();
        let opened = with_registry(|r| {
            r.create_key_access(hkey, path.as_deref(), class.as_deref(), now, access)
        });
        put(result_ptr, opened.unwrap_or_default().0);
        if let Ok((_, disposition)) = opened {
            put(disp_ptr, disposition);
        }
        opened.err().unwrap_or(ERROR_SUCCESS)
    })
}

fn read_value_impl(
    hkey: u64,
    subkey_ptr: u64,
    name_ptr: u64,
    flags: Option<u32>,
    type_ptr: u64,
    data_ptr: u64,
    len_ptr: u64,
    is_wide: bool,
) -> u32 {
    if data_ptr != 0 && len_ptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    kernel(|_| {
        let path = guest_string(subkey_ptr, is_wide);
        let name = guest_string(name_ptr, is_wide);
        let cap = if data_ptr == 0 {
            0
        } else {
            get::<u32>(len_ptr).unwrap_or_default() as usize
        };
        let mut data = Vec::new();
        let result = with_registry(|r| {
            let key = r.key(hkey);
            let name = bytes(name.as_deref());
            let read = |out: Option<&mut [u8]>| match flags {
                Some(flags) => {
                    ffi::wrg_get_value(key, bytes(path.as_deref()), name, flags, is_wide, out)
                }
                None => ffi::wrg_query_value(key, name, is_wide, out),
            };
            let size = read(None);
            if size.error != 0 || data_ptr == 0 {
                return size;
            }
            if cap >= size.size {
                data.resize(size.size, 0);
            }
            read(Some(&mut data))
        });
        if matches!(result.error, ERROR_SUCCESS | ERROR_MORE_DATA) {
            put(type_ptr, result.kind);
            put(len_ptr, result.size as u32);
        }
        if result.error == ERROR_SUCCESS {
            if !data.is_empty() {
                copy(data_ptr, &data);
            }
        } else if flags.unwrap_or_default() & RRF_ZEROONFAILURE != 0 {
            zero_guest_buffer(data_ptr, cap);
        }
        result.error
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
        let name = guest_string(name_ptr, is_wide);
        let mut raw = vec![0; len];
        if !read_bytes(data_ptr, &mut raw) {
            return ERROR_INVALID_PARAMETER;
        }
        let now = rt::clock();
        with_registry(|r| {
            ffi::wrg_set_value(
                r.key(hkey),
                bytes(name.as_deref()),
                kind,
                &raw,
                is_wide,
                now,
            )
        })
    })
}

fn delete_value_impl(hkey: u64, name_ptr: u64, is_wide: bool) -> u32 {
    kernel(|_| {
        let name = guest_string(name_ptr, is_wide);
        let now = rt::clock();
        with_registry(|r| ffi::wrg_delete_value(r.key(hkey), bytes(name.as_deref()), now))
    })
}

fn delete_key_impl(hkey: u64, subkey_ptr: u64, is_wide: bool, view: u32, reserved: u32) -> u32 {
    kernel(|_| {
        let Some(subkey) = guest_string(subkey_ptr, is_wide) else {
            return ERROR_INVALID_PARAMETER;
        };
        let now = rt::clock();
        with_registry(|r| ffi::wrg_delete_key(r.key(hkey), subkey.as_bytes(), view, reserved, now))
    })
}

// Guest capacities count characters for names and bytes for data. Bound each
// allocation by the measured output, including the terminator for names.
fn output(ptr: u64, len_ptr: u64, units: usize, wide: bool) -> Option<Vec<u8>> {
    if ptr == 0 {
        return None;
    }
    let cap = get::<u32>(len_ptr).unwrap_or_default() as usize;
    Some(if cap < units {
        Vec::new()
    } else {
        vec![0; units * if wide { 2 } else { 1 }]
    })
}

fn write_name(ptr: u64, len_ptr: u64, data: Option<&[u8]>, units: usize) {
    if let Some(data) = data {
        if data.is_empty() {
            return;
        }
        copy(ptr, data);
    }
    put(len_ptr, units as u32);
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
        let (info, name, class) = with_registry(|r| {
            let key = r.key(hkey);
            let size = ffi::wrg_enum_key(key, index, is_wide, Some(&mut []), None);
            if size.error != ERROR_MORE_DATA {
                return (size, None, None);
            }
            let mut name = output(name_ptr, name_len_ptr, size.name_len + 1, is_wide);
            let mut class = output(class_ptr, class_len_ptr, size.class_len + 1, is_wide);
            let info = ffi::wrg_enum_key(
                key,
                index,
                is_wide,
                name.as_deref_mut(),
                class.as_deref_mut(),
            );
            (info, name, class)
        });
        if matches!(info.error, ERROR_SUCCESS | ERROR_MORE_DATA) {
            write_name(name_ptr, name_len_ptr, name.as_deref(), info.name_len);
        }
        if info.error == ERROR_SUCCESS {
            write_name(class_ptr, class_len_ptr, class.as_deref(), info.class_len);
            put(last_write_ptr, info.last_write);
        }
        info.error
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
        let (value, name, data) = with_registry(|r| {
            let key = r.key(hkey);
            let size = ffi::wrg_enum_value(key, index, is_wide, Some(&mut []), None);
            if size.error != ERROR_MORE_DATA {
                return (size, None, None);
            }
            let mut name = output(name_ptr, name_len_ptr, size.name_len + 1, is_wide);
            let mut data = output(data_ptr, data_len_ptr, size.size, false);
            let value = ffi::wrg_enum_value(
                key,
                index,
                is_wide,
                name.as_deref_mut(),
                data.as_deref_mut(),
            );
            (value, name, data)
        });
        if matches!(value.error, ERROR_SUCCESS | ERROR_MORE_DATA) {
            put(type_ptr, value.kind);
            put(data_len_ptr, value.size as u32);
            write_name(name_ptr, name_len_ptr, name.as_deref(), value.name_len);
        }
        if value.error == ERROR_SUCCESS
            && let Some(data) = data
        {
            copy(data_ptr, &data);
        }
        value.error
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
        let (info, class) = with_registry(|r| {
            let key = r.key(hkey);
            let size = ffi::wrg_query_info_key(key, is_wide, None);
            if size.error != 0 || class_ptr == 0 {
                return (size, None);
            }
            let mut class = output(class_ptr, class_len_ptr, size.class_len + 1, is_wide);
            let info = ffi::wrg_query_info_key(key, is_wide, class.as_deref_mut());
            (info, class)
        });
        if info.error != 0 {
            return info.error;
        }
        write_name(class_ptr, class_len_ptr, class.as_deref(), info.class_len);
        put(subkeys_ptr, info.subkeys as u32);
        put(max_subkey_ptr, info.max_subkey as u32);
        put(max_class_ptr, info.max_class as u32);
        put(values_ptr, info.values as u32);
        put(max_value_name_ptr, info.max_value_name as u32);
        put(max_value_len_ptr, info.max_value_len as u32);
        put(sec_desc_ptr, info.security_size);
        put(last_write_ptr, info.last_write);
        ERROR_SUCCESS
    })
}

fn delete_tree_impl(h: u64, sub: u64, is_wide: bool) -> u32 {
    kernel(|_| {
        let path = if sub == 0 {
            None
        } else {
            let Some(name) = guest_string(sub, is_wide) else {
                return ERROR_INVALID_PARAMETER;
            };
            Some(name)
        };
        let now = rt::clock();
        with_registry(|r| r.delete_tree(h, path.as_deref(), now))
            .err()
            .unwrap_or(ERROR_SUCCESS)
    })
}

fn watch(h: u64, subtree: bool, filter: u32, event: u64) -> Result<(), u32> {
    if event == 0 || rt::security_sync_id(event).is_none() {
        return Err(ERROR_INVALID_HANDLE);
    }
    let mut pin = 0;
    if !rt::duplicate_handle(u64::MAX, event, u64::MAX, &mut pin, 0, 0, 2) {
        return Err(ERROR_INVALID_HANDLE);
    }
    let mut adopted = false;
    let result = with_registry(|reg| {
        status(wrg_watch(reg.key(h), subtree, filter, pin))?;
        // The core now owns this duplicate until pop, even if a non-event
        // synchronization object fails the runtime's type check below.
        adopted = true;
        if !rt::reset_event(pin) {
            return Err(ERROR_INVALID_HANDLE);
        }
        Ok(())
    });
    if !adopted {
        rt::close_handle(pin);
    }
    result
}

win64_fn! {
pub(crate) fn reg_notify_change_key_value(key: u64, subtree: u32, filter: u32, event: u64, asynchronous: u32) -> u32 {
    kernel(|_| {
        let sync = asynchronous == 0;
        let event = if sync { rt::event(0, 0, 0) } else { event };
        let status = watch(key, subtree != 0, filter, event);
        if sync && event != 0 {
            let failed = status.is_ok() && rt::wait_single(event, u32::MAX) != 0;
            rt::close_handle(event);
            if failed { return ERROR_INVALID_HANDLE; }
        }
        status.err().unwrap_or(ERROR_SUCCESS)
    })
}

pub(crate) fn RegOpenKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    open_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegOpenKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(samDesired, hKey, lpSubKey, phkResult, false)
}

pub(crate) fn RegOpenKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _ulOptions: u32,
    samDesired: u32,
    phkResult: u64,
) -> u32 {
    open_key_impl(samDesired, hKey, lpSubKey, phkResult, true)
}

pub(crate) fn RegCreateKeyA(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, 0, phkResult, 0, false)
}

pub(crate) fn RegCreateKeyW(hKey: u64, lpSubKey: u64, phkResult: u64) -> u32 {
    create_key_impl(MAXIMUM_ALLOWED, hKey, lpSubKey, 0, phkResult, 0, true)
}

pub(crate) fn RegCreateKeyExA(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(samDesired, hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, false)
}

pub(crate) fn RegCreateKeyExW(
    hKey: u64,
    lpSubKey: u64,
    _reserved: u32,
    lpClass: u64,
    _dwOptions: u32,
    samDesired: u32,
    _lpSecurityAttributes: u64,
    phkResult: u64,
    lpdwDisposition: u64,
) -> u32 {
    create_key_impl(samDesired, hKey, lpSubKey, lpClass, phkResult, lpdwDisposition, true)
}

// No transaction commit or rollback exists in the registry ABI. Never
// publish an uncommitted create or a NAME notification on this path.
pub(crate) fn RegCreateKeyTransactedW(
    _hKey: u64, _subKey: u64, _reserved: u32, _class: u64, _options: u32,
    _access: u32, _security: u64, _out: u64, _disp: u64, _txn: u64, _ext: u64,
) -> u32 {
    wrg_create_transacted()
}

pub(crate) fn RegQueryValueExA(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    read_value_impl(hKey, 0, lpValueName, None, lpType, lpData, lpcbData, false)
}

pub(crate) fn RegQueryValueExW(
    hKey: u64,
    lpValueName: u64,
    _lpReserved: u64,
    lpType: u64,
    lpData: u64,
    lpcbData: u64,
) -> u32 {
    read_value_impl(hKey, 0, lpValueName, None, lpType, lpData, lpcbData, true)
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
    read_value_impl(hKey, lpSubKey, lpValue, Some(dwFlags), pdwType, pvData, pcbData, false)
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
    read_value_impl(hKey, lpSubKey, lpValue, Some(dwFlags), pdwType, pvData, pcbData, true)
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
    delete_key_impl(hKey, lpSubKey, false, 0, 0)
}

pub(crate) fn RegDeleteKeyW(hKey: u64, lpSubKey: u64) -> u32 {
    delete_key_impl(hKey, lpSubKey, true, 0, 0)
}

pub(crate) fn RegDeleteKeyExA(hKey: u64, lpSubKey: u64, samDesired: u32, reserved: u32) -> u32 {
    delete_key_impl(hKey, lpSubKey, false, samDesired, reserved)
}

pub(crate) fn RegDeleteKeyExW(hKey: u64, lpSubKey: u64, samDesired: u32, reserved: u32) -> u32 {
    delete_key_impl(hKey, lpSubKey, true, samDesired, reserved)
}

pub(crate) fn RegDeleteTreeA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, false)
}

pub(crate) fn SHDeleteKeyA(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, false)
}

pub(crate) fn RegDeleteTreeW(hKey: u64, lpSubKey: u64) -> u32 {
    delete_tree_impl(hKey, lpSubKey, true)
}

pub(crate) fn RegRenameKey(hKey: u64, lpSubKey: u64, lpNewName: u64)->u32 {
    kernel(|_| {
        let Some(name) = wide(lpNewName) else { return ERROR_INVALID_PARAMETER; };
        let sub = if lpSubKey == 0 { None } else {
            let Some(path) = wide(lpSubKey) else { return ERROR_INVALID_PARAMETER; };
            Some(path)
        };
        let now = rt::clock();
        with_registry(|r| ffi::wrg_rename_key(r.key(hKey), bytes(sub.as_deref()), name.as_bytes(), now))
    })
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
    if !is_registry_handle(hKey) && RootHive::from_hkey(hKey).is_none() {
        return ERROR_INVALID_HANDLE;
    }
    kernel(|_| match with_registry(|reg| reg.close_key(hKey)) {
        Ok(()) => ERROR_SUCCESS,
        Err(code) => code,
    })
}

pub(crate) fn RegFlushKey(hKey: u64) -> u32 {
    kernel(|_| {
        with_registry(|reg| reg.resolve(hKey, QUERY))
            .and_then(|_| flush_snapshot())
            .err().unwrap_or(ERROR_SUCCESS)
    })
}
}

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_win64::registry::{
        ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, HKEY_CURRENT_USER as HKCU, REG_CREATED_NEW_KEY,
    };
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const KEY_ALL: u32 = 0xf003f;
    const LAST_SET: u32 = 4;
    const ERROR_KEY_DELETED: u32 = 1018;

    // The FFI core has a single process-wide session.
    static TEST: Mutex<()> = Mutex::new(());

    fn session(test: impl FnOnce()) {
        let _lock = TEST.lock();
        test();
        retire_process(rt::pid());
        with_registry(|r| assert!(wrg_mark_persisted(r.store, wrg_epoch(r.store))));
        reset_process();
        assert!(REGISTRY.lock().is_none());
    }

    #[test]
    fn win32_ex_grants_and_transaction_rejection() {
        session(|| {
            let path = b"Demo\0".as_ptr() as u64;
            let mut handle = 0u64;
            let out = core::ptr::addr_of_mut!(handle) as u64;
            let value = 17u32;
            let data = core::ptr::addr_of!(value) as u64;
            let before = serialize_snapshot();
            assert_eq!(
                RegCreateKeyTransactedW(HKCU, path, 0, 0, 0, KEY_ALL, 0, out, 0, 1, 0),
                50
            );
            assert_eq!(before, serialize_snapshot());
            assert_eq!(
                RegCreateKeyExA(HKCU, path, 0, 0, 0, KEY_WRITE, 0, out, 0),
                0
            );
            assert!(is_registry_handle(handle));
            assert_eq!(RegSetValueExA(handle, 0, 0, 4, data, 4), 0);
            assert_eq!(RegQueryValueExA(handle, 0, 0, 0, 0, 0), ERROR_ACCESS_DENIED);
            assert_eq!(RegCloseKey(handle), 0);
            assert_eq!(RegOpenKeyExA(HKCU, path, 0, KEY_READ, out), 0);
            assert_eq!(
                RegSetValueExA(handle, 0, 0, 4, data, 4),
                ERROR_ACCESS_DENIED
            );
            let mut read = 0u32;
            let mut size = 4u32;
            assert_eq!(
                RegQueryValueExA(
                    handle,
                    0,
                    0,
                    0,
                    core::ptr::addr_of_mut!(read) as u64,
                    core::ptr::addr_of_mut!(size) as u64
                ),
                0
            );
            assert_eq!((read, size), (17, 4));
            assert_eq!(RegDeleteTreeA(HKCU, path), 0);
            assert_eq!(RegQueryValueExA(handle, 0, 0, 0, 0, 0), ERROR_KEY_DELETED);
            assert_eq!(RegCloseKey(handle), 0);
        })
    }

    #[test]
    fn deleted_aliases_do_not_follow_recreation_or_restore() {
        session(|| {
            let old = with_registry(|r| {
                for hive in RootHive::ALL {
                    let h = r
                        .open_key(hive.to_hkey() | 0xffff_ffff_0000_0000, None)
                        .unwrap();
                    assert!(is_registry_handle(h));
                    r.close_key(h).unwrap();
                }
                assert_eq!(r.open_key(0x80000004, None), Err(ERROR_INVALID_HANDLE));
                let (h, _) = r.create_key(HKCU, Some(r"Test\A"), None, 1).unwrap();
                r.delete_open_key(h, 2).unwrap();
                let (fresh, disp) = r.create_key(HKCU, Some(r"test\a"), None, 3).unwrap();
                assert_eq!(disp, REG_CREATED_NEW_KEY);
                assert_ne!(fresh, h);
                assert_eq!(r.open_key(h, None), Err(ERROR_KEY_DELETED));
                assert_eq!(
                    r.set_value(h, None, RegValue::Dword(17), 4),
                    Err(ERROR_KEY_DELETED)
                );
                assert_eq!(r.query_value(fresh, None), Err(ERROR_FILE_NOT_FOUND));
                r.close_key(h).unwrap();
                assert_eq!(r.close_key(h), Err(ERROR_INVALID_HANDLE));
                r.close_key(fresh).unwrap();
                fresh
            });
            let bytes = serialize_snapshot();
            assert!(with_registry(|r| wrg_dirty(r.store)));
            persist_snapshot(|data| data == bytes).unwrap();
            reset_process();
            restore_snapshot(&bytes).unwrap();
            assert!(!with_registry(|r| wrg_dirty(r.store)));
            with_registry(|r| {
                let key = r.open_key(HKCU, Some(r"test\a")).unwrap();
                assert_ne!(old, key);
                assert_eq!(r.query_value(old, None), Err(ERROR_INVALID_HANDLE));
            });
        })
    }

    #[test]
    fn grants_ownership_and_pending_subtree_identity() {
        session(|| {
            let (h, child) = with_registry(|r| {
                let (h, _) = r.create_key(HKCU, Some("Tree"), Some("test"), 1).unwrap();
                let (child, _) = r.create_key(h, Some(r"nested\leaf"), None, 2).unwrap();
                r.set_value(child, None, RegValue::Dword(12), 3).unwrap();
                let read = r
                    .open_key_access(HKCU, Some(r"TREE\nested\leaf"), 0x8000_0100)
                    .unwrap();
                assert_eq!(r.resolve(read, 0).unwrap().access, KEY_READ);
                assert_eq!(
                    r.set_value(read, None, RegValue::Dword(0), 4),
                    Err(ERROR_ACCESS_DENIED)
                );
                assert_eq!(
                    r.open_key_access(read, None, KEY_WRITE),
                    Err(ERROR_ACCESS_DENIED)
                );
                r.pid += 1;
                assert_eq!(r.query_value(read, None), Err(ERROR_INVALID_HANDLE));
                assert_eq!(r.close_key(read), Err(ERROR_INVALID_HANDLE));
                (h, child)
            });
            let dup = duplicate(rt::pid(), child, Some(rt::pid()), KEY_WRITE, 0).unwrap();
            with_registry(|r| {
                assert_eq!(r.query_value(dup, None), Err(ERROR_ACCESS_DENIED));
                assert_eq!(r.delete_open_key(h, 4), Err(ERROR_ACCESS_DENIED));
                assert_eq!(ffi::wrg_rename_key(r.key(h), b"", b"Moved", 5), 0);
                assert_eq!(r.open_key(HKCU, Some("Tree")), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(r.query_value(child, None), Ok(RegValue::Dword(12)));
                r.set_value(dup, None, RegValue::Dword(77), 6).unwrap();
                r.delete_tree(HKCU, Some("moved"), 7).unwrap();
                assert_eq!(r.query_value(child, None), Err(ERROR_KEY_DELETED));
                assert_eq!(r.open_key(dup, None), Err(ERROR_KEY_DELETED));
                assert_eq!(r.open_key(HKCU, Some("Moved")), Err(ERROR_FILE_NOT_FOUND));
                let (live, _) = r.create_key(HKCU, Some("Moved"), None, 8).unwrap();
                r.create_key(live, Some("Child"), None, 9).unwrap();
                r.set_value(live, None, RegValue::Dword(1), 10).unwrap();
                r.delete_tree(live, None, 11).unwrap();
                assert_eq!(r.open_key(live, Some("Child")), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(r.query_value(live, None), Err(ERROR_FILE_NOT_FOUND));
                assert_eq!(wrg_retire_process(r.store, r.pid), 6);
            });
        })
    }

    #[test]
    fn failed_and_stale_publication_leave_dirty_epoch() {
        session(|| {
            let mutate =
                || with_registry(|r| r.set_value(HKCU, None, RegValue::Dword(1), 1)).unwrap();
            mutate();
            assert_eq!(persist_snapshot(|_| false), Err(1016));
            assert!(with_registry(|r| wrg_dirty(r.store)));
            reset_process();
            assert!(with_registry(|r| wrg_dirty(r.store)));
            persist_snapshot(|_| {
                mutate();
                true
            })
            .unwrap();
            assert!(with_registry(|r| wrg_dirty(r.store)));
            persist_snapshot(|_| true).unwrap();
            assert!(!with_registry(|r| wrg_dirty(r.store)));
        })
    }

    #[test]
    fn close_and_mutation_deliver_one_shot_watches() {
        session(|| {
            let event = rt::event(0, 0, 3);
            assert_eq!(
                reg_notify_change_key_value(HKCU, 0, 0, event, 1),
                ERROR_INVALID_PARAMETER
            );
            assert_eq!(rt::wait_single(event, 0), 0);
            assert_eq!(reg_notify_change_key_value(HKCU, 0, LAST_SET, event, 1), 0);
            assert_ne!(rt::wait_single(event, 0), 0);
            assert_eq!(RegCloseKey(HKCU), 0);
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::reset_event(event);
            let h = with_registry(|r| r.open_key(HKCU, None)).unwrap();
            assert_eq!(reg_notify_change_key_value(h, 0, LAST_SET, event, 1), 0);
            let mutate = || with_registry(|r| r.set_value(h, None, RegValue::Dword(1), 1)).unwrap();
            mutate();
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::reset_event(event);
            mutate();
            assert_ne!(rt::wait_single(event, 0), 0);
            assert_eq!(reg_notify_change_key_value(h, 0, LAST_SET, event, 1), 0);
            assert_eq!(RegCloseKey(h), 0);
            assert_eq!(rt::wait_single(event, 0), 0);
            rt::close_handle(event);
        })
    }

    fn ptr<T>(v: &mut T) -> u64 {
        core::ptr::from_mut(v) as u64
    }

    #[test]
    fn guest_value_sizes_and_short_buffers() {
        session(|| {
            let (h, _) = with_registry(|r| r.create_key(HKCU, Some("Data"), None, 1)).unwrap();
            let text = [0xe9u8, 0];
            assert_eq!(RegSetValueExA(h, 0, 0, 1, text.as_ptr() as u64, 2), 0);
            let mut size = 0u32;
            let mut kind = 0u32;
            assert_eq!(
                RegQueryValueExW(h, 0, 0, ptr(&mut kind), 0, ptr(&mut size)),
                0
            );
            assert_eq!((kind, size), (1, 4));
            let mut data = [0xffu8; 5];
            let mut name = [1u16; 2];
            let mut units = 1u32;
            assert_eq!(
                RegEnumValueW(
                    h,
                    0,
                    ptr(&mut name),
                    ptr(&mut units),
                    0,
                    0,
                    ptr(&mut data),
                    ptr(&mut size)
                ),
                0
            );
            assert_eq!(
                (units, name, size, data),
                (0, [0, 1], 4, [0xe9, 0, 0, 0, 0xff])
            );
            size = 2;
            data.fill(0xff);
            assert_eq!(
                RegGetValueW(
                    h,
                    0,
                    0,
                    RRF_ZEROONFAILURE,
                    0,
                    ptr(&mut data),
                    ptr(&mut size)
                ),
                ERROR_MORE_DATA
            );
            assert_eq!((size, data), (4, [0, 0, 0xff, 0xff, 0xff]));
            assert_eq!(RegDeleteValueW(h, 0), 0);
            assert_eq!(
                RegGetValueA(
                    h,
                    0,
                    0,
                    RRF_ZEROONFAILURE,
                    0,
                    ptr(&mut data),
                    ptr(&mut size)
                ),
                ERROR_FILE_NOT_FOUND
            );
            assert_eq!(data, [0, 0, 0, 0, 0xff]);
            assert_eq!(RegCloseKey(h), 0);
        })
    }

    #[test]
    fn guest_name_and_class_lengths_exclude_terminators() {
        session(|| {
            let parent = with_registry(|r| {
                let (h, _) = r.create_key(HKCU, Some("Enum"), None, 1).unwrap();
                let (c, _) = r.create_key(h, Some("A🚀"), Some("Class"), 123).unwrap();
                r.close_key(c).unwrap();
                h
            });
            let mut name = [0u16; 4];
            let mut class = [0u16; 6];
            let mut units = 4u32;
            let mut cls = 6u32;
            let mut time = 0u64;
            assert_eq!(
                RegEnumKeyExW(
                    parent,
                    0,
                    ptr(&mut name),
                    ptr(&mut units),
                    0,
                    ptr(&mut class),
                    ptr(&mut cls),
                    ptr(&mut time)
                ),
                0
            );
            assert_eq!((units, cls, time), (3, 5, 123));
            assert_eq!(name, [65, 0xd83d, 0xde80, 0]);
            assert_eq!(class, [67, 108, 97, 115, 115, 0]);
            let mut ansi = [0xffu8; 3];
            units = 2;
            assert_eq!(
                RegEnumKeyExA(parent, 0, ptr(&mut ansi), ptr(&mut units), 0, 0, 0, 0),
                ERROR_MORE_DATA
            );
            assert_eq!(ansi, [0xff; 3]);
            units = 3;
            assert_eq!(
                RegEnumKeyExA(parent, 0, ptr(&mut ansi), ptr(&mut units), 0, 0, 0, 0),
                0
            );
            assert_eq!((units, ansi), (2, *b"A?\0"));
            let mut count = 0u32;
            assert_eq!(
                RegQueryInfoKeyW(
                    parent,
                    0,
                    0,
                    0,
                    ptr(&mut count),
                    ptr(&mut units),
                    ptr(&mut cls),
                    0,
                    0,
                    0,
                    0,
                    0
                ),
                0
            );
            assert_eq!((count, units, cls), (1, 3, 5));
            assert_eq!(
                RegDeleteTreeA(parent, b"\0".as_ptr() as u64),
                ERROR_INVALID_PARAMETER
            );
            assert_eq!(RegDeleteTreeA(parent, 0), 0);
            assert_eq!(RegCloseKey(parent), 0);
        })
    }

    #[test]
    fn deep_keys_and_dynamic_handles_survive_snapshot() {
        session(|| {
            let path = "a\\".repeat(1100);
            let image = with_registry(|r| {
                let (h, _) = r.create_key(HKCU, Some(&path), None, 1).unwrap();
                r.set_value(h, None, RegValue::Dword(17), 2).unwrap();
                for _ in 0..513 {
                    r.open_key(HKCU, None).unwrap();
                }
                assert_eq!(wrg_retire_process(r.store, r.pid), 514);
                r.snapshot().unwrap().0
            });
            persist_snapshot(|bytes| bytes == image).unwrap();
            reset_process();
            restore_snapshot(&image).unwrap();
            with_registry(|r| {
                let h = r.open_key(HKCU, Some(&path)).unwrap();
                assert_eq!(r.query_value(h, None), Ok(RegValue::Dword(17)));
                r.close_key(h).unwrap();
            });
        })
    }
}
