//! Win64 registry handles, typed values and snapshot buffers.
#![forbid(unsafe_code)]

extern crate alloc;

use crate::derpl_ffi::registry_store::{safe as ffi, *};
use alloc::{
    string::{String, ToString},
    vec,
    vec::Vec,
};

// Predefined Win64 root HKEY constants.
pub const HKEY_CLASSES_ROOT: u64 = 0x8000_0000;
pub const HKEY_CURRENT_USER: u64 = 0x8000_0001;
pub const HKEY_LOCAL_MACHINE: u64 = 0x8000_0002;
pub const HKEY_USERS: u64 = 0x8000_0003;
pub const HKEY_CURRENT_CONFIG: u64 = 0x8000_0005;

// Registry value type constants (winnt.h).
pub const REG_NONE: u32 = 0;
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_DWORD_BIG_ENDIAN: u32 = 5;
pub const REG_LINK: u32 = 6;
pub const REG_MULTI_SZ: u32 = 7;
pub const REG_QWORD: u32 = 11;

// RegCreateKeyEx disposition constants.
pub const REG_CREATED_NEW_KEY: u32 = 1;
pub const REG_OPENED_EXISTING_KEY: u32 = 2;

// RegGetValue RRF_* restriction and behavior flags (winreg.h).
pub const RRF_RT_REG_NONE: u32 = 0x0000_0001;
pub const RRF_RT_REG_SZ: u32 = 0x0000_0002;
pub const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;
pub const RRF_RT_REG_BINARY: u32 = 0x0000_0008;
pub const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
pub const RRF_RT_REG_MULTI_SZ: u32 = 0x0000_0020;
pub const RRF_RT_REG_QWORD: u32 = 0x0000_0040;
pub const RRF_RT_DWORD: u32 = RRF_RT_REG_BINARY | RRF_RT_REG_DWORD;
pub const RRF_RT_QWORD: u32 = RRF_RT_REG_BINARY | RRF_RT_REG_QWORD;
pub const RRF_RT_ANY: u32 = 0x0000_FFFF;
pub const RRF_SUBKEY_WOW6464KEY: u32 = 0x0001_0000;
pub const RRF_SUBKEY_WOW6432KEY: u32 = 0x0002_0000;
pub const RRF_NOEXPAND: u32 = 0x1000_0000;
pub const RRF_ZEROONFAILURE: u32 = 0x2000_0000;

// Win32 LSTATUS error codes returned by Registry APIs.
pub const ERROR_SUCCESS: u32 = 0;
pub const ERROR_FILE_NOT_FOUND: u32 = 2;
pub const ERROR_ACCESS_DENIED: u32 = 5;
pub const ERROR_INVALID_HANDLE: u32 = 6;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub const ERROR_MORE_DATA: u32 = 234;
pub const ERROR_NO_MORE_ITEMS: u32 = 259;
pub const ERROR_UNSUPPORTED_TYPE: u32 = 1630;

/// Default FILETIME timestamp used for pre-populated keys (2023-01-01T00:00:00Z).
pub const DEFAULT_FILETIME: u64 = 0x01D9_1DA7_8E8C_0000;

/// Predefined Windows registry root hives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RootHive {
    ClassesRoot,
    CurrentUser,
    LocalMachine,
    Users,
    CurrentConfig,
}

impl RootHive {
    pub const ALL: [RootHive; 5] = [
        RootHive::ClassesRoot,
        RootHive::CurrentUser,
        RootHive::LocalMachine,
        RootHive::Users,
        RootHive::CurrentConfig,
    ];

    pub fn from_hkey(hkey: u64) -> Option<Self> {
        let normalized = normalize_predefined_hkey(hkey);
        match normalized {
            HKEY_CLASSES_ROOT => Some(Self::ClassesRoot),
            HKEY_CURRENT_USER => Some(Self::CurrentUser),
            HKEY_LOCAL_MACHINE => Some(Self::LocalMachine),
            HKEY_USERS => Some(Self::Users),
            HKEY_CURRENT_CONFIG => Some(Self::CurrentConfig),
            _ => None,
        }
    }

    pub fn to_hkey(self) -> u64 {
        match self {
            Self::ClassesRoot => HKEY_CLASSES_ROOT,
            Self::CurrentUser => HKEY_CURRENT_USER,
            Self::LocalMachine => HKEY_LOCAL_MACHINE,
            Self::Users => HKEY_USERS,
            Self::CurrentConfig => HKEY_CURRENT_CONFIG,
        }
    }
}

/// Normalizes sign-extended 64-bit predefined HKEYs (e.g. `0xFFFF_FFFF_8000_0002`,
/// which MSVC/MinGW produce from `(HKEY)(ULONG_PTR)(LONG)0x80000002`) into their
/// canonical 32-bit-range form (`0x8000_0002`).
pub fn normalize_predefined_hkey(hkey: u64) -> u64 {
    if (hkey >> 32) == 0xFFFF_FFFF && (hkey & 0xFFFF_FF00) == 0x8000_0000 {
        hkey & 0xFFFF_FFFF
    } else {
        hkey
    }
}

/// Returns `true` if `hkey` refers to a predefined root handle (in either
/// zero-extended or sign-extended 64-bit form).
pub fn is_predefined_hkey(hkey: u64) -> bool {
    RootHive::from_hkey(hkey).is_some()
}

/// Typed representation of a Windows Registry value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegValue {
    None(Vec<u8>),
    Sz(String),
    ExpandSz(String),
    Binary(Vec<u8>),
    Dword(u32),
    MultiSz(Vec<String>),
    Qword(u64),
    Other { kind: u32, data: Vec<u8> },
}

impl RegValue {
    pub fn kind(&self) -> u32 {
        match self {
            Self::None(_) => REG_NONE,
            Self::Sz(_) => REG_SZ,
            Self::ExpandSz(_) => REG_EXPAND_SZ,
            Self::Binary(_) => REG_BINARY,
            Self::Dword(_) => REG_DWORD,
            Self::MultiSz(_) => REG_MULTI_SZ,
            Self::Qword(_) => REG_QWORD,
            Self::Other { kind, .. } => *kind,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Sz(s) | Self::ExpandSz(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_dword(&self) -> Option<u32> {
        match self {
            Self::Dword(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_qword(&self) -> Option<u64> {
        match self {
            Self::Qword(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Binary(b) | Self::None(b) | Self::Other { data: b, .. } => Some(b.as_slice()),
            _ => None,
        }
    }

    /// Encodes the value into the Win64 UTF-16 (`*W`) byte representation.
    pub fn encode_utf16(&self) -> Vec<u8> {
        match self {
            Self::None(b) | Self::Binary(b) | Self::Other { data: b, .. } => b.clone(),
            Self::Sz(s) | Self::ExpandSz(s) => encode_utf16_sz(s),
            Self::MultiSz(items) => encode_utf16_multi_sz(items),
            Self::Dword(v) => v.to_le_bytes().to_vec(),
            Self::Qword(v) => v.to_le_bytes().to_vec(),
        }
    }

    /// Encodes the value into the Win64 ANSI (`*A`) byte representation.
    pub fn encode_ansi(&self) -> Vec<u8> {
        match self {
            Self::None(b) | Self::Binary(b) | Self::Other { data: b, .. } => b.clone(),
            Self::Sz(s) | Self::ExpandSz(s) => encode_ansi_sz(s),
            Self::MultiSz(items) => encode_ansi_multi_sz(items),
            Self::Dword(v) => v.to_le_bytes().to_vec(),
            Self::Qword(v) => v.to_le_bytes().to_vec(),
        }
    }

    /// Decodes raw Win64 UTF-16 (`*W`) bytes according to `kind`.
    pub fn decode_utf16(kind: u32, bytes: &[u8]) -> Self {
        match kind {
            REG_NONE => Self::None(bytes.to_vec()),
            REG_SZ => Self::Sz(decode_utf16_sz(bytes)),
            REG_EXPAND_SZ => Self::ExpandSz(decode_utf16_sz(bytes)),
            REG_BINARY => Self::Binary(bytes.to_vec()),
            REG_DWORD => {
                if bytes.len() == 4 {
                    Self::Dword(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                } else {
                    Self::Other {
                        kind,
                        data: bytes.to_vec(),
                    }
                }
            }
            REG_MULTI_SZ => Self::MultiSz(decode_utf16_multi_sz(bytes)),
            REG_QWORD => {
                if bytes.len() == 8 {
                    Self::Qword(u64::from_le_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ]))
                } else {
                    Self::Other {
                        kind,
                        data: bytes.to_vec(),
                    }
                }
            }
            _ => Self::Other {
                kind,
                data: bytes.to_vec(),
            },
        }
    }

    /// Decodes raw Win64 ANSI (`*A`) bytes according to `kind`.
    pub fn decode_ansi(kind: u32, bytes: &[u8]) -> Self {
        match kind {
            REG_NONE => Self::None(bytes.to_vec()),
            REG_SZ => Self::Sz(decode_ansi_sz(bytes)),
            REG_EXPAND_SZ => Self::ExpandSz(decode_ansi_sz(bytes)),
            REG_BINARY => Self::Binary(bytes.to_vec()),
            REG_DWORD => {
                if bytes.len() == 4 {
                    Self::Dword(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                } else {
                    Self::Other {
                        kind,
                        data: bytes.to_vec(),
                    }
                }
            }
            REG_MULTI_SZ => Self::MultiSz(decode_ansi_multi_sz(bytes)),
            REG_QWORD => {
                if bytes.len() == 8 {
                    Self::Qword(u64::from_le_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6],
                        bytes[7],
                    ]))
                } else {
                    Self::Other {
                        kind,
                        data: bytes.to_vec(),
                    }
                }
            }
            _ => Self::Other {
                kind,
                data: bytes.to_vec(),
            },
        }
    }

    /// Byte length when encoded as UTF-16 (`*W`).
    pub fn encoded_len_utf16(&self) -> usize {
        match self {
            Self::None(b) | Self::Binary(b) | Self::Other { data: b, .. } => b.len(),
            Self::Sz(s) | Self::ExpandSz(s) => (s.encode_utf16().count() + 1) * 2,
            Self::MultiSz(items) => {
                if items.is_empty() {
                    2
                } else {
                    let units: usize = items
                        .iter()
                        .map(|item| item.encode_utf16().count() + 1)
                        .sum::<usize>()
                        + 1;
                    units * 2
                }
            }
            Self::Dword(_) => 4,
            Self::Qword(_) => 8,
        }
    }

    /// Byte length when encoded as ANSI (`*A`).
    pub fn encoded_len_ansi(&self) -> usize {
        match self {
            Self::None(b) | Self::Binary(b) | Self::Other { data: b, .. } => b.len(),
            Self::Sz(s) | Self::ExpandSz(s) => ansi_char_len(s) + 1,
            Self::MultiSz(items) => {
                if items.is_empty() {
                    1
                } else {
                    items
                        .iter()
                        .map(|item| ansi_char_len(item) + 1)
                        .sum::<usize>()
                        + 1
                }
            }
            Self::Dword(_) => 4,
            Self::Qword(_) => 8,
        }
    }
}

/// Encodes a Rust `&str` as a NUL-terminated UTF-16LE byte vector.
pub fn encode_utf16_sz(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Decodes a UTF-16LE byte slice (optionally NUL-terminated) into a `String`.
pub fn decode_utf16_sz(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

/// Encodes a slice of strings as a Windows `REG_MULTI_SZ` UTF-16LE byte vector
/// (NUL-separated, double-NUL terminated; empty list encodes as a single NUL `u16`).
pub fn encode_utf16_multi_sz(items: &[String]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0, 0];
    }
    let mut out = Vec::new();
    for item in items {
        for unit in item.encode_utf16() {
            if unit != 0 {
                out.extend_from_slice(&unit.to_le_bytes());
            }
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Decodes a Windows `REG_MULTI_SZ` UTF-16LE byte slice into a `Vec<String>`.
pub fn decode_utf16_multi_sz(bytes: &[u8]) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = Vec::new();
    for chunk in bytes.chunks_exact(2) {
        let unit = u16::from_le_bytes([chunk[0], chunk[1]]);
        if unit == 0 {
            if current.is_empty() {
                break;
            }
            items.push(String::from_utf16_lossy(&current));
            current.clear();
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        items.push(String::from_utf16_lossy(&current));
    }
    items
}

/// Encodes a Rust `&str` as single-byte ANSI (Latin-1/ASCII, `'?'` fallback)
/// without a trailing NUL terminator.
pub fn encode_ansi_raw(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let cp = ch as u32;
        if cp <= 0xFF {
            out.push(cp as u8);
        } else {
            out.push(b'?');
        }
    }
    out
}

/// Encodes a Rust `&str` as a NUL-terminated ANSI byte vector.
pub fn encode_ansi_sz(text: &str) -> Vec<u8> {
    let mut out = encode_ansi_raw(text);
    out.push(0);
    out
}

/// Decodes a NUL-terminated (or raw) ANSI byte slice into a `String`.
pub fn decode_ansi_sz(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let slice = &bytes[..end];
    match core::str::from_utf8(slice) {
        Ok(s) => s.to_string(),
        Err(_) => slice.iter().map(|&b| b as char).collect(),
    }
}

/// Encodes a slice of strings as a Windows `REG_MULTI_SZ` ANSI byte vector.
pub fn encode_ansi_multi_sz(items: &[String]) -> Vec<u8> {
    if items.is_empty() {
        return vec![0];
    }
    let mut out = Vec::new();
    for item in items {
        for b in encode_ansi_raw(item) {
            if b != 0 {
                out.push(b);
            }
        }
        out.push(0);
    }
    out.push(0);
    out
}

/// Decodes a Windows `REG_MULTI_SZ` ANSI byte slice into a `Vec<String>`.
pub fn decode_ansi_multi_sz(bytes: &[u8]) -> Vec<String> {
    let mut items = Vec::new();
    let mut start = 0usize;
    while start < bytes.len() {
        let end = bytes[start..]
            .iter()
            .position(|&b| b == 0)
            .map_or(bytes.len(), |off| start + off);
        if end == start {
            break;
        }
        items.push(decode_ansi_sz(&bytes[start..end]));
        if end >= bytes.len() {
            break;
        }
        start = end + 1;
    }
    items
}

fn ansi_char_len(text: &str) -> usize {
    text.chars().count()
}

/// Checks whether `encoded` fits in a caller buffer of `cap` bytes.
///
/// - If `cap` is `None` (caller passed `lpData == NULL` to query size), returns
///   `Ok(encoded.len())`.
/// - If `cap` is `Some(c)` and `c >= encoded.len()`, returns `Ok(encoded.len())`.
/// - Otherwise returns `Err((ERROR_MORE_DATA, encoded.len()))`.
pub fn check_buffer_size(encoded_len: usize, cap: Option<usize>) -> Result<usize, (u32, usize)> {
    match cap {
        None => Ok(encoded_len),
        Some(c) if c >= encoded_len => Ok(encoded_len),
        Some(_) => Err((ERROR_MORE_DATA, encoded_len)),
    }
}

/// Metadata returned by `Registry::query_info_key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
    pub class_name: String,
    pub subkey_count: u32,
    pub max_subkey_len_utf16: u32,
    pub max_subkey_len_ansi: u32,
    pub max_class_len_utf16: u32,
    pub max_class_len_ansi: u32,
    pub value_count: u32,
    pub max_value_name_len_utf16: u32,
    pub max_value_name_len_ansi: u32,
    pub max_value_len_utf16: u32,
    pub max_value_len_ansi: u32,
    pub last_write: u64,
}

/// Result entry returned by `Registry::enum_key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumKeyEntry {
    pub name: String,
    pub class_name: String,
    pub last_write: u64,
}

/// Result entry returned by `Registry::enum_value`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnumValueEntry {
    pub name: String,
    pub value: RegValue,
}

/// Encoded value payload returned by `query_value_encoded` / `get_value_encoded`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedValue {
    pub kind: u32,
    pub bytes: Vec<u8>,
}

/// Errors produced when deserializing a persisted registry image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeserializeError {
    InvalidMagic,
    UnsupportedVersion,
    UnexpectedEof,
    InvalidUtf8,
    InvalidRoot,
    InvalidValueKind,
    NestingTooDeep,
    TrailingData,
}

const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const PID: u32 = 1;
const ERROR_KEY_DELETED: u32 = 1018;

fn status(error: u32) -> Result<(), u32> {
    match error {
        ERROR_SUCCESS => Ok(()),
        ERROR_KEY_DELETED => Err(ERROR_FILE_NOT_FOUND),
        code => Err(code),
    }
}

fn bytes(name: Option<&str>) -> &[u8] {
    name.unwrap_or_default().as_bytes()
}

fn read_value(read: impl Fn(Option<&mut [u8]>) -> WrgData) -> Result<EncodedValue, u32> {
    let size = read(None);
    status(size.error)?;
    let mut bytes = vec![0; size.size];
    let data = read(Some(&mut bytes));
    status(data.error)?;
    Ok(EncodedValue {
        kind: data.kind,
        bytes,
    })
}

fn wide_buffer(units: usize) -> Vec<u8> {
    vec![0; (units + 1) * 2]
}

#[derive(Debug)]
pub struct Registry {
    store: u64,
    handles: usize,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Registry {
    fn clone(&self) -> Self {
        Self::deserialize(&self.serialize()).expect("registry snapshot")
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        wrg_retire_process(self.store, PID);
        while wrg_pop_signal_event(self.store) != 0 {}
        let destroyed = wrg_destroy(self.store);
        debug_assert!(destroyed);
    }
}

impl Registry {
    fn profile(profile: u32) -> Self {
        let store = ffi::wrg_new(profile, false, b"");
        assert_ne!(store, 0, "registry allocation failed");
        Self { store, handles: 0 }
    }

    fn key(&self, hkey: u64) -> WrgKey {
        WrgKey {
            store: self.store,
            pid: PID,
            hkey,
        }
    }

    pub fn new() -> Self {
        Self::profile(0)
    }

    pub fn with_default_windows10() -> Self {
        Self::profile(1)
    }

    pub fn ensure_dns_defaults(&mut self, server: &str) {
        let _ = ffi::wrg_ensure_dns(self.store, server.as_bytes());
    }

    pub fn watch_key(
        &mut self,
        handle: u64,
        subtree: bool,
        filter: u32,
        event: u64,
    ) -> Result<(), u32> {
        status(wrg_watch(self.key(handle), subtree, filter, event))
    }

    pub fn take_notifications(&mut self) -> Vec<u64> {
        core::iter::from_fn(|| {
            let pin = wrg_pop_signal_event(self.store);
            (pin != 0).then_some(pin)
        })
        .collect()
    }

    pub fn open_handle_count(&self) -> usize {
        self.handles
    }

    pub fn is_valid_handle(&self, handle: u64) -> bool {
        matches!(
            wrg_resolve(self.key(handle), 0).error,
            ERROR_SUCCESS | ERROR_KEY_DELETED
        )
    }

    pub fn open_key(&mut self, parent: u64, subkey: Option<&str>) -> Result<u64, u32> {
        let opened = ffi::wrg_open_key(self.key(parent), bytes(subkey), MAXIMUM_ALLOWED);
        status(opened.error)?;
        self.handles += 1;
        Ok(opened.hkey)
    }

    pub fn create_key(
        &mut self,
        parent: u64,
        subkey: Option<&str>,
        class_name: Option<&str>,
        now: u64,
    ) -> Result<(u64, u32), u32> {
        let opened = ffi::wrg_create_key(
            self.key(parent),
            bytes(subkey),
            bytes(class_name),
            MAXIMUM_ALLOWED,
            now,
        );
        status(opened.error)?;
        self.handles += 1;
        Ok((opened.hkey, opened.disposition))
    }

    pub fn close_key(&mut self, handle: u64) -> Result<(), u32> {
        status(wrg_close_key(self.key(handle)))?;
        if wrg_is_registry_handle(handle) {
            self.handles -= 1;
        }
        Ok(())
    }

    pub fn query_value(&self, handle: u64, name: Option<&str>) -> Result<RegValue, u32> {
        let value = self.query_value_encoded(handle, name, true)?;
        Ok(RegValue::decode_utf16(value.kind, &value.bytes))
    }

    pub fn query_value_encoded(
        &self,
        handle: u64,
        name: Option<&str>,
        wide: bool,
    ) -> Result<EncodedValue, u32> {
        read_value(|out| ffi::wrg_query_value(self.key(handle), bytes(name), wide, out))
    }

    pub fn get_value(
        &self,
        handle: u64,
        subkey: Option<&str>,
        name: Option<&str>,
        flags: u32,
    ) -> Result<RegValue, u32> {
        let value = self.get_value_encoded(handle, subkey, name, flags, true)?;
        Ok(RegValue::decode_utf16(value.kind, &value.bytes))
    }

    pub fn get_value_encoded(
        &self,
        handle: u64,
        subkey: Option<&str>,
        name: Option<&str>,
        flags: u32,
        wide: bool,
    ) -> Result<EncodedValue, u32> {
        read_value(|out| {
            ffi::wrg_get_value(
                self.key(handle),
                bytes(subkey),
                bytes(name),
                flags,
                wide,
                out,
            )
        })
    }

    pub fn set_value(
        &mut self,
        handle: u64,
        name: Option<&str>,
        value: RegValue,
        now: u64,
    ) -> Result<(), u32> {
        status(ffi::wrg_set_value(
            self.key(handle),
            bytes(name),
            value.kind(),
            &value.encode_utf16(),
            true,
            now,
        ))
    }

    pub fn delete_value(&mut self, handle: u64, name: Option<&str>, now: u64) -> Result<(), u32> {
        status(ffi::wrg_delete_value(self.key(handle), bytes(name), now))
    }

    pub fn delete_key(&mut self, handle: u64, subkey: &str, now: u64) -> Result<(), u32> {
        status(ffi::wrg_delete_key(
            self.key(handle),
            subkey.as_bytes(),
            0,
            0,
            now,
        ))
    }

    pub fn delete_open_key(&mut self, handle: u64, now: u64) -> Result<(), u32> {
        status(wrg_delete_open_key(self.key(handle), now))
    }

    pub fn enum_key(&self, handle: u64, index: u32) -> Result<EnumKeyEntry, u32> {
        let key = self.key(handle);
        let size = ffi::wrg_enum_key(key, index, true, Some(&mut []), None);
        if size.error != ERROR_MORE_DATA {
            status(size.error)?;
        }
        let mut name = wide_buffer(size.name_len);
        let mut class = wide_buffer(size.class_len);
        let info = ffi::wrg_enum_key(key, index, true, Some(&mut name), Some(&mut class));
        status(info.error)?;
        Ok(EnumKeyEntry {
            name: decode_utf16_sz(&name),
            class_name: decode_utf16_sz(&class),
            last_write: info.last_write,
        })
    }

    pub fn enum_value(&self, handle: u64, index: u32) -> Result<EnumValueEntry, u32> {
        let key = self.key(handle);
        let size = ffi::wrg_enum_value(key, index, true, Some(&mut []), None);
        if size.error != ERROR_MORE_DATA {
            status(size.error)?;
        }
        let mut name = wide_buffer(size.name_len);
        let mut data = vec![0; size.size];
        let value = ffi::wrg_enum_value(key, index, true, Some(&mut name), Some(&mut data));
        status(value.error)?;
        Ok(EnumValueEntry {
            name: decode_utf16_sz(&name),
            value: RegValue::decode_utf16(value.kind, &data),
        })
    }

    pub fn query_info_key(&self, handle: u64) -> Result<KeyInfo, u32> {
        let key = self.key(handle);
        let ansi = ffi::wrg_query_info_key(key, false, None);
        status(ansi.error)?;
        let mut class = wide_buffer(ansi.class_len * 2);
        let wide = ffi::wrg_query_info_key(key, true, Some(&mut class));
        status(wide.error)?;
        Ok(KeyInfo {
            class_name: decode_utf16_sz(&class),
            subkey_count: wide.subkeys as u32,
            max_subkey_len_utf16: wide.max_subkey as u32,
            max_subkey_len_ansi: ansi.max_subkey as u32,
            max_class_len_utf16: wide.max_class as u32,
            max_class_len_ansi: ansi.max_class as u32,
            value_count: wide.values as u32,
            max_value_name_len_utf16: wide.max_value_name as u32,
            max_value_name_len_ansi: ansi.max_value_name as u32,
            max_value_len_utf16: wide.max_value_len as u32,
            max_value_len_ansi: ansi.max_value_len as u32,
            last_write: wide.last_write,
        })
    }

    pub fn expand_env_vars(&self, input: &str) -> String {
        read_value(|out| ffi::wrg_expand_env(self.store, input.as_bytes(), out))
            .ok()
            .and_then(|v| String::from_utf8(v.bytes).ok())
            .unwrap_or_else(|| input.to_string())
    }

    pub fn serialize(&self) -> Vec<u8> {
        let size = ffi::wrg_snapshot(self.store, None);
        assert_eq!(size.error, ERROR_SUCCESS);
        let mut data = vec![0; size.size];
        let snapshot = ffi::wrg_snapshot(self.store, Some(&mut data));
        assert_eq!(snapshot.error, ERROR_SUCCESS);
        data
    }

    pub fn deserialize(bytes: &[u8]) -> Result<Self, DeserializeError> {
        let reg = Self::new();
        match ffi::wrg_restore(reg.store, bytes, b"") {
            ERROR_SUCCESS => Ok(reg),
            1009 => Err(DeserializeError::from_rejected_snapshot(bytes)),
            _ => Err(DeserializeError::InvalidRoot),
        }
    }
}

// ERROR_BADDB covers several distinct errors in the public snapshot API.
// Only inspect rejected input, without constructing keys or decoding values.
impl DeserializeError {
    pub fn from_rejected_snapshot(mut input: &[u8]) -> Self {
        use DeserializeError::*;
        fn word(input: &mut &[u8]) -> Result<u32, DeserializeError> {
            Ok(u32::from_le_bytes(
                input
                    .split_off(..4)
                    .ok_or(UnexpectedEof)?
                    .try_into()
                    .unwrap(),
            ))
        }
        fn blob(input: &mut &[u8], text: bool) -> Result<(), DeserializeError> {
            let n = word(input)? as usize;
            let bytes = input.split_off(..n).ok_or(UnexpectedEof)?;
            if text && core::str::from_utf8(bytes).is_err() {
                return Err(InvalidUtf8);
            }
            Ok(())
        }
        let mut inspect = || -> Result<(), DeserializeError> {
            if input.split_off(..4).ok_or(UnexpectedEof)? != b"ALRG" {
                return Err(InvalidMagic);
            }
            if word(&mut input)? != 1 {
                return Err(UnsupportedVersion);
            }
            for _ in 0..word(&mut input)? {
                if !is_predefined_hkey(word(&mut input)? as u64) {
                    return Err(InvalidRoot);
                }
                let mut remaining = 1u64;
                while remaining != 0 {
                    blob(&mut input, true)?;
                    blob(&mut input, true)?;
                    input.split_off(..8).ok_or(UnexpectedEof)?;
                    for _ in 0..word(&mut input)? {
                        blob(&mut input, true)?;
                        let tag = *input.split_off_first().ok_or(UnexpectedEof)?;
                        match tag {
                            0..=3 | 7 => {
                                if tag == 7 {
                                    word(&mut input)?;
                                }
                                blob(&mut input, matches!(tag, 1 | 2))?;
                            }
                            4 | 6 => {
                                input
                                    .split_off(..if tag == 4 { 4 } else { 8 })
                                    .ok_or(UnexpectedEof)?;
                            }
                            5 => {
                                for _ in 0..word(&mut input)? {
                                    blob(&mut input, true)?;
                                }
                            }
                            _ => return Err(InvalidValueKind),
                        }
                    }
                    remaining = remaining - 1 + u64::from(word(&mut input)?);
                }
            }
            if !input.is_empty() {
                return Err(TrailingData);
            }
            Ok(())
        };
        inspect().err().unwrap_or(InvalidRoot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_isolate_handles_and_watches() {
        let mut original = Registry::new();
        let (h, _) = original
            .create_key(HKEY_CURRENT_USER, Some("Saved"), None, 1)
            .unwrap();
        original.watch_key(h, false, 4, 17).unwrap();
        let mut other = original.clone();
        assert_eq!(other.open_handle_count(), 0);
        assert_eq!(other.query_value(h, None), Err(ERROR_INVALID_HANDLE));
        let copy = other.open_key(HKEY_CURRENT_USER, Some("Saved")).unwrap();
        other.set_value(copy, None, RegValue::Dword(5), 2).unwrap();
        assert!(original.take_notifications().is_empty());
        assert_eq!(original.query_value(h, None), Err(ERROR_FILE_NOT_FOUND));
        let store = original.store;
        drop(original);
        assert!(!wrg_destroy(store));
        assert_eq!(other.query_value(copy, None), Ok(RegValue::Dword(5)));
    }

    #[test]
    fn dns_defaults_upgrade_snapshots_without_overwriting_configuration() {
        let mut r = Registry::new();
        r.ensure_dns_defaults("10.0.2.3");
        let mut r = Registry::deserialize(&r.serialize()).unwrap();
        r.ensure_dns_defaults("192.0.2.1");
        assert_eq!(r.open_handle_count(), 0);
        let key = r
            .open_key(
                HKEY_LOCAL_MACHINE,
                Some(r"System\CurrentControlSet\Services\Tcpip\Parameters"),
            )
            .unwrap();
        assert_eq!(
            r.query_value(key, Some("NameServer")).unwrap().as_str(),
            Some("10.0.2.3")
        );
        assert!(r.open_key(key, Some("Interfaces")).is_ok());
    }

    #[test]
    fn watches_follow_key_identity_filters_subtrees_and_close_once() {
        let mut r = Registry::new();
        let (key, _) = r
            .create_key(HKEY_CURRENT_USER, Some("Test"), None, 1)
            .unwrap();
        let alias = r.open_key(HKEY_CURRENT_USER, Some("test")).unwrap();
        assert_eq!(r.watch_key(key, false, 16, 1), Err(ERROR_INVALID_PARAMETER));
        r.watch_key(key, false, 1, 10).unwrap();
        r.watch_key(key, false, 4, 20).unwrap();
        r.watch_key(alias, true, 0x1000_0004, 30).unwrap();
        let (child, _) = r.create_key(alias, Some(r"Child\Leaf"), None, 1).unwrap();
        assert_eq!(r.take_notifications(), [10]);
        r.set_value(child, None, RegValue::Dword(1), 2).unwrap();
        assert_eq!(r.take_notifications(), [30]);
        r.set_value(alias, None, RegValue::Dword(2), 3).unwrap();
        r.delete_value(alias, None, 4).unwrap();
        assert_eq!(r.take_notifications(), [20]);
        r.watch_key(key, false, 4, 40).unwrap();
        r.close_key(alias).unwrap();
        assert!(r.take_notifications().is_empty());
        r.close_key(key).unwrap();
        assert_eq!(r.take_notifications(), [40]);
        assert_eq!(r.watch_key(key, false, 4, 1), Err(ERROR_INVALID_HANDLE));
    }

    #[test]
    fn windows10_prepopulated_keys_and_values() {
        let mut reg = Registry::with_default_windows10();

        let cv = reg
            .open_key(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            )
            .expect("CurrentVersion key should exist");
        assert_eq!(
            reg.query_value(cv, Some("ProductName")),
            Ok(RegValue::Sz("Windows 10 Pro".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("CurrentVersion")),
            Ok(RegValue::Sz("6.3".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("CurrentMajorVersionNumber")),
            Ok(RegValue::Dword(10))
        );
        assert_eq!(
            reg.query_value(cv, Some("CurrentMinorVersionNumber")),
            Ok(RegValue::Dword(0))
        );
        assert_eq!(
            reg.query_value(cv, Some("CurrentBuild")),
            Ok(RegValue::Sz("19045".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("CurrentBuildNumber")),
            Ok(RegValue::Sz("19045".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("ReleaseId")),
            Ok(RegValue::Sz("2009".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("DisplayVersion")),
            Ok(RegValue::Sz("22H2".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("EditionID")),
            Ok(RegValue::Sz("Professional".to_string()))
        );
        assert_eq!(
            reg.query_value(cv, Some("SystemRoot")),
            Ok(RegValue::Sz(r"C:\Windows".to_string()))
        );
        assert_eq!(reg.close_key(cv), Ok(()));

        // CentralProcessor\0
        assert_eq!(
            reg.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
                Some("VendorIdentifier"),
                RRF_RT_REG_SZ,
            ),
            Ok(RegValue::Sz("GenuineIntel".to_string()))
        );
        assert_eq!(
            reg.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
                Some("~MHz"),
                RRF_RT_REG_DWORD,
            ),
            Ok(RegValue::Dword(3600))
        );

        // Environment, DirectX, Vulkan, Shell Folders
        assert!(
            reg.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
                Some("PATH"),
                RRF_RT_ANY,
            )
            .is_ok()
        );
        assert!(
            reg.get_value(
                HKEY_CURRENT_USER,
                Some("Environment"),
                Some("TEMP"),
                RRF_RT_ANY
            )
            .is_ok()
        );
        assert!(
            reg.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Microsoft\DirectX"),
                Some("Version"),
                RRF_RT_REG_SZ,
            )
            .is_ok()
        );
        assert_eq!(
            reg.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Khronos\Vulkan\Drivers"),
                Some(r"C:\Windows\System32\aluminos_icd.json"),
                RRF_RT_REG_DWORD,
            ),
            Ok(RegValue::Dword(0))
        );
        for folder in ["Personal", "AppData", "Local AppData", "Desktop"] {
            assert!(
                reg.get_value(
                    HKEY_CURRENT_USER,
                    Some(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders"),
                    Some(folder),
                    RRF_RT_REG_SZ,
                )
                .is_ok(),
                "missing shell folder {folder}"
            );
        }
    }

    #[test]
    fn nested_create_open_query_set_enum_delete() {
        let mut reg = Registry::new();

        // Create nested path in one call
        let (h_app, disp) = reg
            .create_key(
                HKEY_CURRENT_USER,
                Some(r"Software\AluminOS\TestApp\Settings"),
                Some("ConfigClass"),
                1000,
            )
            .expect("create nested key");
        assert_eq!(disp, REG_CREATED_NEW_KEY);
        assert_eq!(reg.open_handle_count(), 1);

        // Second create opens existing key
        let (h_app2, disp2) = reg
            .create_key(
                HKEY_CURRENT_USER,
                Some(r"Software\AluminOS\TestApp\Settings"),
                None,
                1001,
            )
            .expect("reopen existing key");
        assert_eq!(disp2, REG_OPENED_EXISTING_KEY);
        assert_ne!(h_app, h_app2);
        assert_eq!(reg.close_key(h_app2), Ok(()));

        // Set values of all core types, including default value ("")
        reg.set_value(h_app, None, RegValue::Sz("default-val".to_string()), 1010)
            .unwrap();
        reg.set_value(h_app, Some("Width"), RegValue::Dword(1920), 1011)
            .unwrap();
        reg.set_value(
            h_app,
            Some("BigNum"),
            RegValue::Qword(0x0123_4567_89AB_CDEF),
            1012,
        )
        .unwrap();
        reg.set_value(
            h_app,
            Some("Blob"),
            RegValue::Binary(vec![0xDE, 0xAD, 0xBE, 0xEF]),
            1013,
        )
        .unwrap();
        reg.set_value(
            h_app,
            Some("Paths"),
            RegValue::MultiSz(vec!["C:\\A".to_string(), "D:\\B".to_string()]),
            1014,
        )
        .unwrap();

        // Create two child subkeys
        let (c1, _) = reg
            .create_key(h_app, Some("Alpha"), Some("ClsA"), 1020)
            .unwrap();
        let (c2, _) = reg.create_key(h_app, Some("Beta"), None, 1021).unwrap();
        reg.close_key(c1).unwrap();
        reg.close_key(c2).unwrap();

        // Query info
        let info = reg.query_info_key(h_app).unwrap();
        assert_eq!(info.class_name, "ConfigClass");
        assert_eq!(info.subkey_count, 2);
        assert_eq!(info.value_count, 5);
        assert_eq!(info.max_subkey_len_utf16, 5); // "Alpha"
        assert_eq!(info.max_class_len_utf16, 4); // "ClsA"
        assert_eq!(info.max_value_name_len_utf16, 6); // "BigNum"

        // Enumerate subkeys (deterministic sorted order)
        let e0 = reg.enum_key(h_app, 0).unwrap();
        let e1 = reg.enum_key(h_app, 1).unwrap();
        assert_eq!(e0.name, "Alpha");
        assert_eq!(e0.class_name, "ClsA");
        assert_eq!(e1.name, "Beta");
        assert_eq!(reg.enum_key(h_app, 2), Err(ERROR_NO_MORE_ITEMS));

        // Enumerate values
        let mut seen = Vec::new();
        for idx in 0.. {
            match reg.enum_value(h_app, idx) {
                Ok(entry) => seen.push(entry.name),
                Err(ERROR_NO_MORE_ITEMS) => break,
                Err(other) => panic!("unexpected enum_value error {other}"),
            }
        }
        assert_eq!(seen, vec!["", "BigNum", "Blob", "Paths", "Width"]);

        // Delete value
        assert_eq!(reg.delete_value(h_app, Some("Width"), 1030), Ok(()));
        assert_eq!(
            reg.query_value(h_app, Some("Width")),
            Err(ERROR_FILE_NOT_FOUND)
        );
        assert_eq!(
            reg.delete_value(h_app, Some("Width"), 1031),
            Err(ERROR_FILE_NOT_FOUND)
        );

        // Cannot delete non-leaf key ("Settings" still has Alpha and Beta)
        let h_parent = reg
            .open_key(HKEY_CURRENT_USER, Some(r"Software\AluminOS\TestApp"))
            .unwrap();
        assert_eq!(
            reg.delete_key(h_parent, "Settings", 1040),
            Err(ERROR_ACCESS_DENIED)
        );

        // Delete leaf subkeys, then delete Settings
        assert_eq!(reg.delete_key(h_app, "Alpha", 1041), Ok(()));
        assert_eq!(reg.delete_key(h_app, "Beta", 1042), Ok(()));
        assert_eq!(reg.delete_key(h_parent, "Settings", 1043), Ok(()));
        assert_eq!(
            reg.open_key(h_parent, Some("Settings")),
            Err(ERROR_FILE_NOT_FOUND)
        );

        reg.close_key(h_app).unwrap();
        reg.close_key(h_parent).unwrap();
        assert_eq!(reg.open_handle_count(), 0);
        // Closing already-closed handle fails; closing predefined root succeeds
        assert_eq!(reg.close_key(h_app), Err(ERROR_INVALID_HANDLE));
        assert_eq!(reg.close_key(HKEY_LOCAL_MACHINE), Ok(()));
    }

    #[test]
    fn case_insensitivity_and_sign_extended_predefined_roots() {
        let mut reg = Registry::with_default_windows10();

        // Sign-extended 64-bit HKEY_LOCAL_MACHINE from MSVC/MinGW Win64 headers
        let hklm_sign_ext = 0xFFFF_FFFF_8000_0002u64;
        assert!(is_predefined_hkey(hklm_sign_ext));
        assert_eq!(reg.close_key(hklm_sign_ext), Ok(()));

        // Mixed-case path and value name lookup
        let h = reg
            .open_key(
                hklm_sign_ext,
                Some(r"\software\MICROSOFT\windows nt\CURRENTVERSION\"),
            )
            .expect("case-insensitive open");
        assert_eq!(
            reg.query_value(h, Some("displayversion")),
            Ok(RegValue::Sz("22H2".to_string()))
        );
        assert_eq!(
            reg.query_value(h, Some("DISPLAYVERSION")),
            Ok(RegValue::Sz("22H2".to_string()))
        );

        // Overwrite value with different casing updates existing entry (no duplicate)
        reg.set_value(
            h,
            Some("displayversion"),
            RegValue::Sz("23H2".to_string()),
            2000,
        )
        .unwrap();
        assert_eq!(
            reg.query_value(h, Some("DisplayVersion")),
            Ok(RegValue::Sz("23H2".to_string()))
        );

        // Reopen with empty subkey duplicates handle to same key
        let h_dup = reg.open_key(h, Some("")).unwrap();
        assert_eq!(
            reg.query_value(h_dup, Some("DisplayVersion")),
            Ok(RegValue::Sz("23H2".to_string()))
        );
        reg.close_key(h_dup).unwrap();
        reg.close_key(h).unwrap();
    }

    #[test]
    fn buffer_sizing_and_utf16_ansi_encoding() {
        let mut reg = Registry::with_default_windows10();
        let h = reg
            .open_key(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            )
            .unwrap();

        // "22H2" -> 5 UTF-16 code units (10 bytes), 5 ANSI bytes
        let enc_w = reg
            .query_value_encoded(h, Some("DisplayVersion"), true)
            .unwrap();
        assert_eq!(enc_w.kind, REG_SZ);
        assert_eq!(enc_w.bytes.len(), 10);
        assert_eq!(decode_utf16_sz(&enc_w.bytes), "22H2");
        assert_eq!(check_buffer_size(enc_w.bytes.len(), None), Ok(10));
        assert_eq!(
            check_buffer_size(enc_w.bytes.len(), Some(8)),
            Err((ERROR_MORE_DATA, 10))
        );
        assert_eq!(check_buffer_size(enc_w.bytes.len(), Some(10)), Ok(10));

        let enc_a = reg
            .query_value_encoded(h, Some("DisplayVersion"), false)
            .unwrap();
        assert_eq!(enc_a.kind, REG_SZ);
        assert_eq!(enc_a.bytes, b"22H2\0");
        assert_eq!(
            check_buffer_size(enc_a.bytes.len(), Some(4)),
            Err((ERROR_MORE_DATA, 5))
        );
        assert_eq!(check_buffer_size(enc_a.bytes.len(), Some(5)), Ok(5));

        // Roundtrip REG_MULTI_SZ in both UTF-16 and ANSI
        let multi = RegValue::MultiSz(vec!["one".to_string(), "two".to_string()]);
        let w_bytes = multi.encode_utf16();
        assert_eq!(RegValue::decode_utf16(REG_MULTI_SZ, &w_bytes), multi);
        let a_bytes = multi.encode_ansi();
        assert_eq!(RegValue::decode_ansi(REG_MULTI_SZ, &a_bytes), multi);

        // Empty REG_MULTI_SZ roundtrip
        let empty_multi = RegValue::MultiSz(Vec::new());
        assert_eq!(
            RegValue::decode_utf16(REG_MULTI_SZ, &empty_multi.encode_utf16()),
            empty_multi
        );
        assert_eq!(
            RegValue::decode_ansi(REG_MULTI_SZ, &empty_multi.encode_ansi()),
            empty_multi
        );

        reg.close_key(h).unwrap();
    }

    #[test]
    fn reg_get_value_rrf_type_filtering_and_expand() {
        let mut reg = Registry::with_default_windows10();
        let (h, _) = reg
            .create_key(HKEY_CURRENT_USER, Some(r"Software\FilterTest"), None, 500)
            .unwrap();
        reg.set_value(h, Some("Str"), RegValue::Sz("hello".to_string()), 501)
            .unwrap();
        reg.set_value(
            h,
            Some("Exp"),
            RegValue::ExpandSz(r"%TEMP%\app.log".to_string()),
            502,
        )
        .unwrap();
        reg.set_value(h, Some("Num"), RegValue::Dword(42), 503)
            .unwrap();
        reg.set_value(h, Some("Big"), RegValue::Qword(99), 504)
            .unwrap();
        reg.set_value(h, Some("Bin4"), RegValue::Binary(vec![1, 2, 3, 4]), 505)
            .unwrap();
        reg.set_value(h, Some("Bin2"), RegValue::Binary(vec![1, 2]), 506)
            .unwrap();

        // Matching vs mismatching types
        assert_eq!(
            reg.get_value(h, None, Some("Str"), RRF_RT_REG_SZ),
            Ok(RegValue::Sz("hello".to_string()))
        );
        assert_eq!(
            reg.get_value(h, None, Some("Str"), RRF_RT_REG_DWORD),
            Err(ERROR_UNSUPPORTED_TYPE)
        );
        assert_eq!(
            reg.get_value(h, None, Some("Num"), RRF_RT_REG_DWORD),
            Ok(RegValue::Dword(42))
        );
        assert_eq!(
            reg.get_value(h, None, Some("Num"), RRF_RT_REG_QWORD),
            Err(ERROR_UNSUPPORTED_TYPE)
        );
        assert_eq!(
            reg.get_value(h, None, Some("Big"), RRF_RT_REG_QWORD),
            Ok(RegValue::Qword(99))
        );

        // RRF_RT_DWORD accepts 4-byte REG_BINARY, rejects 2-byte REG_BINARY
        assert_eq!(
            reg.get_value(h, None, Some("Bin4"), RRF_RT_DWORD),
            Ok(RegValue::Binary(vec![1, 2, 3, 4]))
        );
        assert_eq!(
            reg.get_value(h, None, Some("Bin2"), RRF_RT_DWORD),
            Err(ERROR_UNSUPPORTED_TYPE)
        );

        // REG_EXPAND_SZ expands %TEMP% from HKCU\Environment and becomes REG_SZ
        assert_eq!(
            reg.get_value(h, None, Some("Exp"), RRF_RT_REG_SZ),
            Ok(RegValue::Sz(
                r"C:\Users\AluminOS\AppData\Local\Temp\app.log".to_string()
            ))
        );
        // With RRF_NOEXPAND, returns raw REG_EXPAND_SZ
        assert_eq!(
            reg.get_value(h, None, Some("Exp"), RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND),
            Ok(RegValue::ExpandSz(r"%TEMP%\app.log".to_string()))
        );
        // Without RRF_NOEXPAND and only RRF_RT_REG_EXPAND_SZ -> ERROR_INVALID_PARAMETER
        assert_eq!(
            reg.get_value(h, None, Some("Exp"), RRF_RT_REG_EXPAND_SZ),
            Err(ERROR_INVALID_PARAMETER)
        );

        reg.close_key(h).unwrap();
    }

    #[test]
    fn serialize_deserialize_roundtrip_and_corruption_guards() {
        let mut reg = Registry::with_default_windows10();
        let (h, _) = reg
            .create_key(
                HKEY_CURRENT_USER,
                Some(r"Software\Persist\Sub"),
                Some("MyClass"),
                7777,
            )
            .unwrap();
        reg.set_value(h, Some("S"), RegValue::Sz("abc".to_string()), 7778)
            .unwrap();
        reg.set_value(h, Some("E"), RegValue::ExpandSz("%OS%".to_string()), 7779)
            .unwrap();
        reg.set_value(h, Some("B"), RegValue::Binary(vec![9, 8, 7]), 7780)
            .unwrap();
        reg.set_value(h, Some("D"), RegValue::Dword(0xCAFE_BABE), 7781)
            .unwrap();
        reg.set_value(h, Some("Q"), RegValue::Qword(0xDEAD_BEEF_1234_5678), 7782)
            .unwrap();
        reg.set_value(
            h,
            Some("M"),
            RegValue::MultiSz(vec!["x".to_string(), "y".to_string()]),
            7783,
        )
        .unwrap();
        reg.set_value(h, Some("N"), RegValue::None(vec![1]), 7784)
            .unwrap();
        reg.set_value(
            h,
            Some("O"),
            RegValue::Other {
                kind: REG_DWORD_BIG_ENDIAN,
                data: vec![0, 0, 0, 1],
            },
            7785,
        )
        .unwrap();
        reg.close_key(h).unwrap();

        let bytes1 = reg.serialize();
        let restored = Registry::deserialize(&bytes1).expect("deserialize should succeed");
        let bytes2 = restored.serialize();
        assert_eq!(bytes1, bytes2, "serialization must be deterministic");

        // Spot-check restored values and class metadata
        let mut restored = restored;
        let hr = restored
            .open_key(HKEY_CURRENT_USER, Some(r"Software\Persist\Sub"))
            .unwrap();
        assert_eq!(restored.query_info_key(hr).unwrap().class_name, "MyClass");
        assert_eq!(
            restored.query_value(hr, Some("D")),
            Ok(RegValue::Dword(0xCAFE_BABE))
        );
        assert_eq!(
            restored.query_value(hr, Some("Q")),
            Ok(RegValue::Qword(0xDEAD_BEEF_1234_5678))
        );
        assert_eq!(
            restored.query_value(hr, Some("M")),
            Ok(RegValue::MultiSz(vec!["x".to_string(), "y".to_string()]))
        );
        assert_eq!(
            restored.get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
                Some("CurrentBuild"),
                RRF_RT_REG_SZ,
            ),
            Ok(RegValue::Sz("19045".to_string()))
        );
        restored.close_key(hr).unwrap();

        // Corrupt input handling
        assert_eq!(
            Registry::deserialize(b"NOPE").unwrap_err(),
            DeserializeError::InvalidMagic
        );
        assert_eq!(
            Registry::deserialize(&bytes1[..bytes1.len() - 3]).unwrap_err(),
            DeserializeError::UnexpectedEof
        );
        let mut with_trailing = bytes1.clone();
        with_trailing.push(0xFF);
        assert_eq!(
            Registry::deserialize(&with_trailing).unwrap_err(),
            DeserializeError::TrailingData
        );
    }

    #[test]
    fn all_five_predefined_roots_and_deleted_handle_safety() {
        let mut reg = Registry::new();
        for (idx, root) in [
            HKEY_CLASSES_ROOT,
            HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE,
            HKEY_USERS,
            HKEY_CURRENT_CONFIG,
        ]
        .into_iter()
        .enumerate()
        {
            let (h, disp) = reg
                .create_key(root, Some("Probe"), None, 100 + idx as u64)
                .unwrap();
            assert_eq!(disp, REG_CREATED_NEW_KEY);
            reg.set_value(h, Some("RootIdx"), RegValue::Dword(idx as u32), 200)
                .unwrap();
            assert_eq!(
                reg.query_value(h, Some("RootIdx")),
                Ok(RegValue::Dword(idx as u32))
            );
            // Delete the key while `h` is still open; subsequent operations on `h`
            // must return ERROR_FILE_NOT_FOUND cleanly instead of panicking.
            assert_eq!(reg.delete_key(root, "Probe", 300), Ok(()));
            assert_eq!(
                reg.query_value(h, Some("RootIdx")),
                Err(ERROR_FILE_NOT_FOUND)
            );
            assert_eq!(reg.query_info_key(h), Err(ERROR_FILE_NOT_FOUND));
            assert_eq!(reg.close_key(h), Ok(()));
        }

        // Invalid handles and unknown env var preservation
        assert_eq!(
            reg.open_key(0xDEAD_BEEF, Some("Sub")),
            Err(ERROR_INVALID_HANDLE)
        );
        assert_eq!(
            reg.query_value(0xDEAD_BEEF, Some("V")),
            Err(ERROR_INVALID_HANDLE)
        );
        assert_eq!(reg.close_key(0), Err(ERROR_INVALID_HANDLE));
        assert_eq!(
            reg.expand_env_vars("%UNKNOWN_VAR%\\bin"),
            "%UNKNOWN_VAR%\\bin"
        );
    }

    #[test]
    fn decode_edge_cases() {
        // Non-4-byte REG_DWORD and non-8-byte REG_QWORD preserve raw bytes via Other
        let raw_dw = RegValue::decode_utf16(REG_DWORD, &[1, 2]);
        assert_eq!(raw_dw.kind(), REG_DWORD);
        assert_eq!(raw_dw.encode_utf16(), vec![1, 2]);

        let raw_qw = RegValue::decode_ansi(REG_QWORD, &[1, 2, 3]);
        assert_eq!(raw_qw.kind(), REG_QWORD);
        assert_eq!(raw_qw.encode_ansi(), vec![1, 2, 3]);

        // UTF-16 string without trailing NUL still decodes cleanly
        assert_eq!(decode_utf16_sz(&[b'A', 0, b'B', 0]), "AB");
        // ANSI string without trailing NUL decodes cleanly
        assert_eq!(decode_ansi_sz(b"XY"), "XY");
    }
}

pub const CURRENT_USER_PATH: &str = r"\Registry\User\S-1-5-21-1000-1000-1001";

pub fn native_key_path(root: u64, name: &str) -> Option<(u64, &str)> {
    if root != 0 {
        return (!name.starts_with('\\')).then_some((root, name));
    }
    for (prefix, hive) in [
        (CURRENT_USER_PATH, HKEY_CURRENT_USER),
        (r"\Registry\Machine", HKEY_LOCAL_MACHINE),
        (r"\Registry\User", HKEY_USERS),
    ] {
        if let Some(first) = name.get(..prefix.len())
            && first.eq_ignore_ascii_case(prefix)
        {
            let tail = &name[prefix.len()..];
            if tail.is_empty() {
                return Some((hive, ""));
            }
            if let Some(subkey) = tail.strip_prefix('\\') {
                return Some((hive, subkey));
            }
        }
    }
    None
}

#[test]
fn native_and_win32_registry_handles_share_the_same_tree() {
    let mut reg = Registry::with_default_windows10();
    let (root, path) = native_key_path(0, r"\REGISTRY\Machine\Software\Example").unwrap();
    let (created, _) = reg.create_key(root, Some(path), None, 1).unwrap();
    let opened = reg
        .open_key(HKEY_LOCAL_MACHINE, Some(r"Software\Example"))
        .unwrap();
    assert_eq!(
        native_key_path(0, CURRENT_USER_PATH),
        Some((HKEY_CURRENT_USER, ""))
    );
    assert_eq!(native_key_path(0, r"\Registry\MachineExtra"), None);
    assert_eq!(native_key_path(opened, "Child"), Some((opened, "Child")));
    assert_eq!(native_key_path(opened, r"\Child"), None);
    assert_eq!(
        reg.delete_open_key(HKEY_LOCAL_MACHINE, 2),
        Err(ERROR_ACCESS_DENIED)
    );
    reg.delete_open_key(created, 3).unwrap();
    assert!(reg.open_key(root, Some(path)).is_err());
    reg.close_key(created).unwrap();
    reg.close_key(opened).unwrap();
}
