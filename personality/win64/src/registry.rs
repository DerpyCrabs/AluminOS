//! Pure-Rust Win64 hierarchical read/write Registry engine.
//!
//! Provides a `#![no_std]` + `alloc` in-memory Windows Registry tree supporting
//! predefined root hives, case-insensitive hierarchical keys and values, open
//! handle tracking, UTF-16LE and ANSI value encoding/decoding, `RegGetValue`
//! `RRF_RT_*` filtering with `REG_EXPAND_SZ` environment expansion, and
//! deterministic binary serialization for ext4 persistence.
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{
    collections::BTreeMap,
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

const FIRST_DYNAMIC_HANDLE: u64 = 0x4400_0001;
const SERIALIZE_MAGIC: &[u8; 4] = b"ALRG";
const SERIALIZE_VERSION: u32 = 1;
const MAX_SERIALIZE_DEPTH: usize = 128;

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct KeyNode {
    name: String,
    class_name: String,
    last_write: u64,
    subkeys: BTreeMap<String, KeyNode>,
    values: BTreeMap<String, (String, RegValue)>,
}

impl KeyNode {
    fn new(name: String, class_name: String, last_write: u64) -> Self {
        Self {
            name,
            class_name,
            last_write,
            subkeys: BTreeMap::new(),
            values: BTreeMap::new(),
        }
    }

    fn get_descendant(&self, path: &[String]) -> Option<&KeyNode> {
        let mut cur = self;
        for seg in path {
            cur = cur.subkeys.get(seg)?;
        }
        Some(cur)
    }

    fn get_descendant_mut(&mut self, path: &[String]) -> Option<&mut KeyNode> {
        let mut cur = self;
        for seg in path {
            cur = cur.subkeys.get_mut(seg)?;
        }
        Some(cur)
    }
}

#[derive(Clone, Debug)]
struct OpenHandle {
    root: RootHive,
    /// Lowercased normalized path components from `root`.
    path: Vec<String>,
}

#[derive(Clone, Debug)]
struct Watch {
    handle: u64,
    hive: RootHive,
    path: Vec<String>,
    subtree: bool,
    filter: u32,
    event: u64,
}

/// Hierarchical read/write Windows Registry engine.
#[derive(Clone, Debug)]
pub struct Registry {
    roots: BTreeMap<RootHive, KeyNode>,
    handles: BTreeMap<u64, OpenHandle>,
    next_handle: u64,
    watches: Vec<Watch>,
    ready: Vec<u64>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    /// Creates an empty registry containing the five predefined root hives.
    pub fn new() -> Self {
        let mut roots = BTreeMap::new();
        for hive in RootHive::ALL {
            roots.insert(
                hive,
                KeyNode::new(String::new(), String::new(), DEFAULT_FILETIME),
            );
        }
        Self {
            roots,
            handles: BTreeMap::new(),
            next_handle: FIRST_DYNAMIC_HANDLE,
            watches: Vec::new(),
            ready: Vec::new(),
        }
    }

    /// Creates a registry pre-populated with realistic Windows 10 22H2
    /// (build 19045) keys and values.
    pub fn with_default_windows10() -> Self {
        let mut reg = Self::new();
        reg.populate_windows10_defaults(DEFAULT_FILETIME);
        reg
    }

    /// Also used when loading snapshots created before DNS keys were seeded.
    pub fn ensure_dns_defaults(&mut self, server: &str) {
        let path = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters";
        let Ok((key, _)) = self.create_key(HKEY_LOCAL_MACHINE, Some(path), None, DEFAULT_FILETIME) else { return };
        for (name, value) in [
            ("NameServer", server), ("DhcpNameServer", server),
            ("Domain", ""), ("SearchList", ""),
            ("DataBasePath", r"C:\Windows\System32\drivers\etc"),
        ] {
            if self.query_value(key, Some(name)).is_err() {
                let _ = self.set_value(key, Some(name), RegValue::Sz(value.to_string()), DEFAULT_FILETIME);
            }
        }
        let _ = self.close_key(key);
        for path in [
            r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces",
            r"SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters",
            r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters",
            r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient",
        ] {
            if let Ok((key, _)) = self.create_key(HKEY_LOCAL_MACHINE, Some(path), None, DEFAULT_FILETIME) {
                let _ = self.close_key(key);
            }
        }
    }

    pub fn watch_key(&mut self, handle: u64, subtree: bool, filter: u32, event: u64) -> Result<(), u32> {
        if filter & 15 == 0 || filter & !0x1000_000f != 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        self.get_node(handle)?;
        let (hive, path) = self.resolve_handle(handle)?;
        self.watches.push(Watch { handle, hive, path, subtree, filter, event });
        Ok(())
    }

    pub fn take_notifications(&mut self) -> Vec<u64> {
        core::mem::take(&mut self.ready)
    }

    fn notify(&mut self, hive: RootHive, path: &[String], filter: u32) {
        self.watches.retain(|w| {
            if w.hive == hive && (w.path == path || (w.subtree && path.starts_with(&w.path)))
                && w.filter & filter != 0 {
                self.ready.push(w.event);
                return false;
            }
            true
        });
    }

    fn notify_write(&mut self, handle: u64) {
        if !self.watches.is_empty() && let Ok((hive, path)) = self.resolve_handle(handle) {
            self.notify(hive, &path, 4);
        }
    }

    fn populate_windows10_defaults(&mut self, now: u64) {
        // HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion
        self.seed_values(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            now,
            &[
                ("ProductName", RegValue::Sz("Windows 10 Pro".to_string())),
                ("CurrentVersion", RegValue::Sz("6.3".to_string())),
                ("CurrentMajorVersionNumber", RegValue::Dword(10)),
                ("CurrentMinorVersionNumber", RegValue::Dword(0)),
                ("CurrentBuild", RegValue::Sz("19045".to_string())),
                ("CurrentBuildNumber", RegValue::Sz("19045".to_string())),
                ("ReleaseId", RegValue::Sz("2009".to_string())),
                ("DisplayVersion", RegValue::Sz("22H2".to_string())),
                ("EditionID", RegValue::Sz("Professional".to_string())),
                ("SystemRoot", RegValue::Sz(r"C:\Windows".to_string())),
                ("PathName", RegValue::Sz(r"C:\Windows".to_string())),
                ("InstallationType", RegValue::Sz("Client".to_string())),
                ("RegisteredOwner", RegValue::Sz("AluminOS".to_string())),
                ("UBR", RegValue::Dword(4529)),
            ],
        );

        // HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0
        self.seed_values(
            HKEY_LOCAL_MACHINE,
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            now,
            &[
                (
                    "ProcessorNameString",
                    RegValue::Sz("Intel(R) Core(TM) Ultra Processor".to_string()),
                ),
                (
                    "VendorIdentifier",
                    RegValue::Sz("GenuineIntel".to_string()),
                ),
                ("~MHz", RegValue::Dword(3600)),
                (
                    "Identifier",
                    RegValue::Sz("Intel64 Family 6 Model 170 Stepping 4".to_string()),
                ),
            ],
        );

        // HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment
        self.seed_values(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            now,
            &[
                ("TEMP", RegValue::ExpandSz(r"C:\Windows\Temp".to_string())),
                ("TMP", RegValue::ExpandSz(r"C:\Windows\Temp".to_string())),
                (
                    "PATH",
                    RegValue::ExpandSz(
                        r"C:\Windows\system32;C:\Windows;C:\Windows\System32\Wbem".to_string(),
                    ),
                ),
                (
                    "ComSpec",
                    RegValue::ExpandSz(r"C:\Windows\system32\cmd.exe".to_string()),
                ),
                ("OS", RegValue::Sz("Windows_NT".to_string())),
                (
                    "PATHEXT",
                    RegValue::Sz(".COM;.EXE;.BAT;.CMD;.VBS;.VBE;.JS;.JSE;.WSF;.WSH;.MSC".to_string()),
                ),
                ("SystemRoot", RegValue::Sz(r"C:\Windows".to_string())),
                ("windir", RegValue::ExpandSz(r"C:\Windows".to_string())),
            ],
        );

        // HKCU\Environment
        self.seed_values(
            HKEY_CURRENT_USER,
            "Environment",
            now,
            &[
                (
                    "TEMP",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\AppData\Local\Temp".to_string()),
                ),
                (
                    "TMP",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\AppData\Local\Temp".to_string()),
                ),
                (
                    "PATH",
                    RegValue::ExpandSz(
                        r"C:\Users\AluminOS\AppData\Local\Microsoft\WindowsApps".to_string(),
                    ),
                ),
            ],
        );

        // HKLM\SOFTWARE\Microsoft\DirectX
        self.seed_values(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\DirectX",
            now,
            &[
                ("Version", RegValue::Sz("4.09.00.0904".to_string())),
                (
                    "InstalledVersion",
                    RegValue::Binary(vec![0x00, 0x00, 0x00, 0x09, 0x00, 0x00, 0x00, 0x00]),
                ),
            ],
        );

        // HKLM\SOFTWARE\Khronos\Vulkan\Drivers
        self.seed_values(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Khronos\Vulkan\Drivers",
            now,
            &[(r"C:\Windows\System32\aluminos_icd.json", RegValue::Dword(0))],
        );

        // HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders
        self.seed_values(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders",
            now,
            &[
                (
                    "Personal",
                    RegValue::Sz(r"C:\Users\AluminOS\Documents".to_string()),
                ),
                (
                    "AppData",
                    RegValue::Sz(r"C:\Users\AluminOS\AppData\Roaming".to_string()),
                ),
                (
                    "Local AppData",
                    RegValue::Sz(r"C:\Users\AluminOS\AppData\Local".to_string()),
                ),
                (
                    "Desktop",
                    RegValue::Sz(r"C:\Users\AluminOS\Desktop".to_string()),
                ),
            ],
        );

        // HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders
        self.seed_values(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders",
            now,
            &[
                (
                    "Personal",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\Documents".to_string()),
                ),
                (
                    "AppData",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\AppData\Roaming".to_string()),
                ),
                (
                    "Local AppData",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\AppData\Local".to_string()),
                ),
                (
                    "Desktop",
                    RegValue::ExpandSz(r"C:\Users\AluminOS\Desktop".to_string()),
                ),
            ],
        );
    }

    fn seed_values(&mut self, root_hkey: u64, subkey: &str, now: u64, values: &[(&str, RegValue)]) {
        if let Ok((hkey, _)) = self.create_key(root_hkey, Some(subkey), None, now) {
            for (name, val) in values {
                let _ = self.set_value(hkey, Some(name), val.clone(), now);
            }
            let _ = self.close_key(hkey);
        }
    }

    /// Number of currently open dynamic handles (excludes predefined roots).
    pub fn open_handle_count(&self) -> usize {
        self.handles.len()
    }

    /// Returns `true` if `handle` is either a predefined root or an open dynamic handle.
    pub fn is_valid_handle(&self, handle: u64) -> bool {
        RootHive::from_hkey(handle).is_some() || self.handles.contains_key(&handle)
    }

    fn resolve_handle(&self, handle: u64) -> Result<(RootHive, Vec<String>), u32> {
        if let Some(hive) = RootHive::from_hkey(handle) {
            return Ok((hive, Vec::new()));
        }
        self.handles
            .get(&handle)
            .map(|entry| (entry.root, entry.path.clone()))
            .ok_or(ERROR_INVALID_HANDLE)
    }

    fn get_node(&self, handle: u64) -> Result<&KeyNode, u32> {
        let (hive, path) = self.resolve_handle(handle)?;
        let root = self.roots.get(&hive).ok_or(ERROR_INVALID_HANDLE)?;
        root.get_descendant(&path).ok_or(ERROR_FILE_NOT_FOUND)
    }

    fn get_node_mut(&mut self, handle: u64) -> Result<&mut KeyNode, u32> {
        let (hive, path) = self.resolve_handle(handle)?;
        let root = self.roots.get_mut(&hive).ok_or(ERROR_INVALID_HANDLE)?;
        root.get_descendant_mut(&path).ok_or(ERROR_FILE_NOT_FOUND)
    }

    fn allocate_handle(&mut self, root: RootHive, path: Vec<String>) -> u64 {
        let mut candidate = self.next_handle;
        while candidate == 0
            || is_predefined_hkey(candidate)
            || self.handles.contains_key(&candidate)
        {
            candidate = candidate.wrapping_add(1);
            if candidate < FIRST_DYNAMIC_HANDLE {
                candidate = FIRST_DYNAMIC_HANDLE;
            }
        }
        self.next_handle = candidate.wrapping_add(1);
        if self.next_handle < FIRST_DYNAMIC_HANDLE {
            self.next_handle = FIRST_DYNAMIC_HANDLE;
        }
        self.handles.insert(candidate, OpenHandle { root, path });
        candidate
    }

    /// Opens an existing key (or reopens `parent` if `subkey` is `None` or empty).
    pub fn open_key(&mut self, parent: u64, subkey: Option<&str>) -> Result<u64, u32> {
        let (hive, mut full_path) = self.resolve_handle(parent)?;
        if let Some(sub) = subkey {
            for seg in split_subkey_segments(sub) {
                full_path.push(seg.to_ascii_lowercase());
            }
        }
        let exists = self
            .roots
            .get(&hive)
            .and_then(|root| root.get_descendant(&full_path))
            .is_some();
        if !exists {
            return Err(ERROR_FILE_NOT_FOUND);
        }
        Ok(self.allocate_handle(hive, full_path))
    }

    /// Opens an existing key or creates it (along with any missing intermediate
    /// subkeys). Returns `(handle, disposition)` where `disposition` is
    /// `REG_CREATED_NEW_KEY` or `REG_OPENED_EXISTING_KEY`.
    pub fn create_key(
        &mut self,
        parent: u64,
        subkey: Option<&str>,
        class_name: Option<&str>,
        now: u64,
    ) -> Result<(u64, u32), u32> {
        let (hive, mut full_path) = self.resolve_handle(parent)?;
        let root = self.roots.get_mut(&hive).ok_or(ERROR_INVALID_HANDLE)?;
        let mut cur = root
            .get_descendant_mut(&full_path)
            .ok_or(ERROR_FILE_NOT_FOUND)?;

        let segments: Vec<&str> = subkey.map(split_subkey_segments).unwrap_or_default();
        let mut first_created = None;
        let seg_count = segments.len();

        for (idx, raw_seg) in segments.into_iter().enumerate() {
            let key_lower = raw_seg.to_ascii_lowercase();
            full_path.push(key_lower.clone());
            if !cur.subkeys.contains_key(&key_lower) {
                let cls = if idx + 1 == seg_count {
                    class_name.unwrap_or("").to_string()
                } else {
                    String::new()
                };
                cur.last_write = now;
                cur.subkeys
                    .insert(key_lower.clone(), KeyNode::new(raw_seg.to_string(), cls, now));
                first_created.get_or_insert(full_path.len() - 1);
            }
            cur = cur.subkeys.get_mut(&key_lower).ok_or(ERROR_FILE_NOT_FOUND)?;
        }

        if let Some(depth) = first_created {
            self.notify(hive, &full_path[..depth], 1);
        }
        let handle = self.allocate_handle(hive, full_path);
        let disposition = if first_created.is_some() {
            REG_CREATED_NEW_KEY
        } else {
            REG_OPENED_EXISTING_KEY
        };
        Ok((handle, disposition))
    }

    /// Closes an open key handle. Closing a predefined root handle succeeds as a no-op.
    pub fn close_key(&mut self, handle: u64) -> Result<(), u32> {
        if handle == 0 {
            return Err(ERROR_INVALID_HANDLE);
        }
        if is_predefined_hkey(handle) {
            return Ok(());
        }
        if self.handles.remove(&handle).is_some() {
            self.watches.retain(|w| {
                if w.handle == handle { self.ready.push(w.event); }
                w.handle != handle
            });
            Ok(())
        } else {
            Err(ERROR_INVALID_HANDLE)
        }
    }

    /// Queries a value directly on `handle`. `None` or `Some("")` queries the default value.
    pub fn query_value(&self, handle: u64, name: Option<&str>) -> Result<RegValue, u32> {
        let node = self.get_node(handle)?;
        let lookup = normalize_value_name(name);
        node.values
            .get(&lookup)
            .map(|(_, value)| value.clone())
            .ok_or(ERROR_FILE_NOT_FOUND)
    }

    /// Queries a value and encodes it into Win64 UTF-16 (`wide = true`) or ANSI
    /// (`wide = false`) bytes.
    pub fn query_value_encoded(
        &self,
        handle: u64,
        name: Option<&str>,
        wide: bool,
    ) -> Result<EncodedValue, u32> {
        let value = self.query_value(handle, name)?;
        let kind = value.kind();
        let bytes = if wide {
            value.encode_utf16()
        } else {
            value.encode_ansi()
        };
        Ok(EncodedValue { kind, bytes })
    }

    /// Implements `RegGetValue` semantics: optional subkey navigation, `RRF_RT_*`
    /// type restriction filtering, and automatic `%VAR%` expansion for
    /// `REG_EXPAND_SZ` unless `RRF_NOEXPAND` is set.
    pub fn get_value(
        &self,
        handle: u64,
        subkey: Option<&str>,
        name: Option<&str>,
        flags: u32,
    ) -> Result<RegValue, u32> {
        let (hive, mut full_path) = self.resolve_handle(handle)?;
        if let Some(sub) = subkey {
            for seg in split_subkey_segments(sub) {
                full_path.push(seg.to_ascii_lowercase());
            }
        }
        let node = self
            .roots
            .get(&hive)
            .and_then(|root| root.get_descendant(&full_path))
            .ok_or(ERROR_FILE_NOT_FOUND)?;
        let lookup = normalize_value_name(name);
        let (_, value) = node.values.get(&lookup).ok_or(ERROR_FILE_NOT_FOUND)?;

        let rt_mask = flags & RRF_RT_ANY;
        let effective_mask = if rt_mask == 0 { RRF_RT_ANY } else { rt_mask };
        let no_expand = (flags & RRF_NOEXPAND) != 0;

        match value {
            RegValue::None(_) => {
                if (effective_mask & RRF_RT_REG_NONE) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::Sz(_) => {
                if (effective_mask & RRF_RT_REG_SZ) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::ExpandSz(raw) => {
                if no_expand {
                    if (effective_mask & RRF_RT_REG_EXPAND_SZ) != 0 {
                        Ok(value.clone())
                    } else {
                        Err(ERROR_UNSUPPORTED_TYPE)
                    }
                } else if (effective_mask & RRF_RT_REG_SZ) != 0 {
                    let expanded = self.expand_env_vars(raw);
                    Ok(RegValue::Sz(expanded))
                } else if (effective_mask & RRF_RT_REG_EXPAND_SZ) != 0 {
                    // Windows rejects RRF_RT_REG_EXPAND_SZ without RRF_NOEXPAND
                    // when RRF_RT_REG_SZ is not also permitted.
                    Err(ERROR_INVALID_PARAMETER)
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::Binary(bytes) => {
                if effective_mask == RRF_RT_DWORD {
                    if bytes.len() == 4 {
                        Ok(value.clone())
                    } else {
                        Err(ERROR_UNSUPPORTED_TYPE)
                    }
                } else if effective_mask == RRF_RT_QWORD {
                    if bytes.len() == 8 {
                        Ok(value.clone())
                    } else {
                        Err(ERROR_UNSUPPORTED_TYPE)
                    }
                } else if (effective_mask & RRF_RT_REG_BINARY) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::Dword(_) => {
                if (effective_mask & RRF_RT_REG_DWORD) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::MultiSz(_) => {
                if (effective_mask & RRF_RT_REG_MULTI_SZ) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::Qword(_) => {
                if (effective_mask & RRF_RT_REG_QWORD) != 0 {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
            RegValue::Other { .. } => {
                if effective_mask == RRF_RT_ANY {
                    Ok(value.clone())
                } else {
                    Err(ERROR_UNSUPPORTED_TYPE)
                }
            }
        }
    }

    /// Combines `get_value` with UTF-16 (`wide = true`) or ANSI (`wide = false`)
    /// byte encoding.
    pub fn get_value_encoded(
        &self,
        handle: u64,
        subkey: Option<&str>,
        name: Option<&str>,
        flags: u32,
        wide: bool,
    ) -> Result<EncodedValue, u32> {
        let value = self.get_value(handle, subkey, name, flags)?;
        let kind = value.kind();
        let bytes = if wide {
            value.encode_utf16()
        } else {
            value.encode_ansi()
        };
        Ok(EncodedValue { kind, bytes })
    }

    /// Sets (inserts or overwrites) a value on `handle`.
    pub fn set_value(
        &mut self,
        handle: u64,
        name: Option<&str>,
        value: RegValue,
        now: u64,
    ) -> Result<(), u32> {
        let node = self.get_node_mut(handle)?;
        let orig = name.unwrap_or("").to_string();
        let lookup = orig.to_ascii_lowercase();
        node.values.insert(lookup, (orig, value));
        node.last_write = now;
        self.notify_write(handle);
        Ok(())
    }

    /// Deletes a named (or default) value from `handle`.
    pub fn delete_value(
        &mut self,
        handle: u64,
        name: Option<&str>,
        now: u64,
    ) -> Result<(), u32> {
        let node = self.get_node_mut(handle)?;
        let lookup = normalize_value_name(name);
        if node.values.remove(&lookup).is_some() {
            node.last_write = now;
            self.notify_write(handle);
            Ok(())
        } else {
            Err(ERROR_FILE_NOT_FOUND)
        }
    }

    /// Deletes a leaf subkey relative to `handle`. Matches Windows `RegDeleteKey`
    /// semantics: returns `ERROR_ACCESS_DENIED` if the target key has subkeys.
    pub fn delete_key(&mut self, handle: u64, subkey: &str, now: u64) -> Result<(), u32> {
        let segments = split_subkey_segments(subkey);
        if segments.is_empty() {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let (hive, mut parent_path) = self.resolve_handle(handle)?;
        for seg in &segments[..segments.len() - 1] {
            parent_path.push(seg.to_ascii_lowercase());
        }
        let target_key = segments[segments.len() - 1].to_ascii_lowercase();
        let root = self.roots.get_mut(&hive).ok_or(ERROR_INVALID_HANDLE)?;
        let parent_node = root
            .get_descendant_mut(&parent_path)
            .ok_or(ERROR_FILE_NOT_FOUND)?;
        let Some(target_node) = parent_node.subkeys.get(&target_key) else {
            return Err(ERROR_FILE_NOT_FOUND);
        };
        if !target_node.subkeys.is_empty() {
            return Err(ERROR_ACCESS_DENIED);
        }
        parent_node.subkeys.remove(&target_key);
        parent_node.last_write = now;
        self.notify(hive, &parent_path, 1);
        parent_path.push(target_key);
        self.watches.retain(|w| {
            if w.hive == hive && w.path == parent_path {
                self.ready.push(w.event);
                return false;
            }
            true
        });
        Ok(())
    }

    pub fn delete_open_key(&mut self, handle: u64, now: u64) -> Result<(), u32> {
        let (root, path) = self.resolve_handle(handle)?;
        if path.is_empty() { return Err(ERROR_ACCESS_DENIED); }
        self.delete_key(root.to_hkey(), &path.join("\\"), now)
    }

    /// Enumerates the `index`-th subkey of `handle`.
    pub fn enum_key(&self, handle: u64, index: u32) -> Result<EnumKeyEntry, u32> {
        let node = self.get_node(handle)?;
        let (_, child) = node
            .subkeys
            .iter()
            .nth(index as usize)
            .ok_or(ERROR_NO_MORE_ITEMS)?;
        Ok(EnumKeyEntry {
            name: child.name.clone(),
            class_name: child.class_name.clone(),
            last_write: child.last_write,
        })
    }

    /// Enumerates the `index`-th value of `handle`.
    pub fn enum_value(&self, handle: u64, index: u32) -> Result<EnumValueEntry, u32> {
        let node = self.get_node(handle)?;
        let (_, (orig_name, value)) = node
            .values
            .iter()
            .nth(index as usize)
            .ok_or(ERROR_NO_MORE_ITEMS)?;
        Ok(EnumValueEntry {
            name: orig_name.clone(),
            value: value.clone(),
        })
    }

    /// Returns summary metadata for `handle` (backing `RegQueryInfoKeyA/W`).
    pub fn query_info_key(&self, handle: u64) -> Result<KeyInfo, u32> {
        let node = self.get_node(handle)?;
        let mut max_subkey_len_utf16 = 0u32;
        let mut max_subkey_len_ansi = 0u32;
        let mut max_class_len_utf16 = 0u32;
        let mut max_class_len_ansi = 0u32;
        for child in node.subkeys.values() {
            max_subkey_len_utf16 =
                max_subkey_len_utf16.max(child.name.encode_utf16().count() as u32);
            max_subkey_len_ansi = max_subkey_len_ansi.max(ansi_char_len(&child.name) as u32);
            max_class_len_utf16 =
                max_class_len_utf16.max(child.class_name.encode_utf16().count() as u32);
            max_class_len_ansi = max_class_len_ansi.max(ansi_char_len(&child.class_name) as u32);
        }

        let mut max_value_name_len_utf16 = 0u32;
        let mut max_value_name_len_ansi = 0u32;
        let mut max_value_len_utf16 = 0u32;
        let mut max_value_len_ansi = 0u32;
        for (orig_name, value) in node.values.values() {
            max_value_name_len_utf16 =
                max_value_name_len_utf16.max(orig_name.encode_utf16().count() as u32);
            max_value_name_len_ansi =
                max_value_name_len_ansi.max(ansi_char_len(orig_name) as u32);
            max_value_len_utf16 = max_value_len_utf16.max(value.encoded_len_utf16() as u32);
            max_value_len_ansi = max_value_len_ansi.max(value.encoded_len_ansi() as u32);
        }

        Ok(KeyInfo {
            class_name: node.class_name.clone(),
            subkey_count: node.subkeys.len() as u32,
            max_subkey_len_utf16,
            max_subkey_len_ansi,
            max_class_len_utf16,
            max_class_len_ansi,
            value_count: node.values.len() as u32,
            max_value_name_len_utf16,
            max_value_name_len_ansi,
            max_value_len_utf16,
            max_value_len_ansi,
            last_write: node.last_write,
        })
    }

    /// Expands `%VAR%` placeholders using `HKCU\Environment` first and then
    /// `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`.
    /// Unknown `%VAR%` sequences are preserved verbatim.
    pub fn expand_env_vars(&self, input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out = String::with_capacity(input.len());
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                if let Some(rel_end) = input[i + 1..].find('%') {
                    let var_name = &input[i + 1..i + 1 + rel_end];
                    if !var_name.is_empty() {
                        if let Some(val) = self.lookup_env_var(var_name) {
                            out.push_str(val);
                            i += rel_end + 2;
                            continue;
                        }
                    }
                    out.push('%');
                    out.push_str(var_name);
                    out.push('%');
                    i += rel_end + 2;
                    continue;
                }
            }
            if let Some(ch) = input[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        out
    }

    fn lookup_env_var(&self, name: &str) -> Option<&str> {
        let key = name.to_ascii_lowercase();
        let hkcu_env = [String::from("environment")];
        if let Some(node) = self
            .roots
            .get(&RootHive::CurrentUser)
            .and_then(|r| r.get_descendant(&hkcu_env))
        {
            if let Some((_, val)) = node.values.get(&key) {
                if let Some(text) = val.as_str() {
                    return Some(text);
                }
            }
        }
        let hklm_env = [
            String::from("system"),
            String::from("currentcontrolset"),
            String::from("control"),
            String::from("session manager"),
            String::from("environment"),
        ];
        if let Some(node) = self
            .roots
            .get(&RootHive::LocalMachine)
            .and_then(|r| r.get_descendant(&hklm_env))
        {
            if let Some((_, val)) = node.values.get(&key) {
                if let Some(text) = val.as_str() {
                    return Some(text);
                }
            }
        }
        None
    }

    /// Serializes the entire registry key/value tree into a deterministic binary
    /// representation suitable for persistence to ext4. Open handle state is
    /// process-ephemeral and is not serialized.
    pub fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(SERIALIZE_MAGIC);
        write_u32(&mut out, SERIALIZE_VERSION);
        write_u32(&mut out, self.roots.len() as u32);
        for (&hive, node) in &self.roots {
            write_u32(&mut out, hive.to_hkey() as u32);
            serialize_node(&mut out, node);
        }
        out
    }

    /// Deserializes a registry tree previously produced by `Registry::serialize`.
    pub fn deserialize(bytes: &[u8]) -> Result<Self, DeserializeError> {
        let mut reader = SliceReader::new(bytes);
        let magic = reader.read_bytes(4)?;
        if magic != SERIALIZE_MAGIC {
            return Err(DeserializeError::InvalidMagic);
        }
        let version = reader.read_u32()?;
        if version != SERIALIZE_VERSION {
            return Err(DeserializeError::UnsupportedVersion);
        }
        let root_count = reader.read_u32()? as usize;
        let mut reg = Self::new();
        for _ in 0..root_count {
            let root_id = reader.read_u32()? as u64;
            let hive = RootHive::from_hkey(root_id).ok_or(DeserializeError::InvalidRoot)?;
            let node = deserialize_node(&mut reader, 0)?;
            reg.roots.insert(hive, node);
        }
        if !reader.is_empty() {
            return Err(DeserializeError::TrailingData);
        }
        Ok(reg)
    }
}

fn split_subkey_segments(subkey: &str) -> Vec<&str> {
    subkey
        .split('\\')
        .filter(|seg| !seg.is_empty())
        .collect()
}

fn normalize_value_name(name: Option<&str>) -> String {
    name.unwrap_or("").to_ascii_lowercase()
}

// Binary serialization helpers (deterministic, little-endian, 0 unsafe).

const TAG_NONE: u8 = 0;
const TAG_SZ: u8 = 1;
const TAG_EXPAND_SZ: u8 = 2;
const TAG_BINARY: u8 = 3;
const TAG_DWORD: u8 = 4;
const TAG_MULTI_SZ: u8 = 5;
const TAG_QWORD: u8 = 6;
const TAG_OTHER: u8 = 7;

fn write_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    write_u32(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

fn write_str(out: &mut Vec<u8>, text: &str) {
    write_bytes(out, text.as_bytes());
}

fn serialize_value(out: &mut Vec<u8>, value: &RegValue) {
    match value {
        RegValue::None(b) => {
            out.push(TAG_NONE);
            write_bytes(out, b);
        }
        RegValue::Sz(s) => {
            out.push(TAG_SZ);
            write_str(out, s);
        }
        RegValue::ExpandSz(s) => {
            out.push(TAG_EXPAND_SZ);
            write_str(out, s);
        }
        RegValue::Binary(b) => {
            out.push(TAG_BINARY);
            write_bytes(out, b);
        }
        RegValue::Dword(v) => {
            out.push(TAG_DWORD);
            write_u32(out, *v);
        }
        RegValue::MultiSz(items) => {
            out.push(TAG_MULTI_SZ);
            write_u32(out, items.len() as u32);
            for item in items {
                write_str(out, item);
            }
        }
        RegValue::Qword(v) => {
            out.push(TAG_QWORD);
            write_u64(out, *v);
        }
        RegValue::Other { kind, data } => {
            out.push(TAG_OTHER);
            write_u32(out, *kind);
            write_bytes(out, data);
        }
    }
}

fn serialize_node(out: &mut Vec<u8>, node: &KeyNode) {
    write_str(out, &node.name);
    write_str(out, &node.class_name);
    write_u64(out, node.last_write);
    write_u32(out, node.values.len() as u32);
    for (orig_name, value) in node.values.values() {
        write_str(out, orig_name);
        serialize_value(out, value);
    }
    write_u32(out, node.subkeys.len() as u32);
    for child in node.subkeys.values() {
        serialize_node(out, child);
    }
}

struct SliceReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> SliceReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos == self.data.len()
    }

    fn read_u8(&mut self) -> Result<u8, DeserializeError> {
        let byte = *self.data.get(self.pos).ok_or(DeserializeError::UnexpectedEof)?;
        self.pos += 1;
        Ok(byte)
    }

    fn read_u32(&mut self) -> Result<u32, DeserializeError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, DeserializeError> {
        let bytes = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], DeserializeError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(DeserializeError::UnexpectedEof)?;
        if end > self.data.len() {
            return Err(DeserializeError::UnexpectedEof);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_len_bytes(&mut self) -> Result<Vec<u8>, DeserializeError> {
        let len = self.read_u32()? as usize;
        Ok(self.read_bytes(len)?.to_vec())
    }

    fn read_string(&mut self) -> Result<String, DeserializeError> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_bytes(len)?;
        let text = core::str::from_utf8(bytes).map_err(|_| DeserializeError::InvalidUtf8)?;
        Ok(text.to_string())
    }
}

fn deserialize_value(reader: &mut SliceReader<'_>) -> Result<RegValue, DeserializeError> {
    let tag = reader.read_u8()?;
    match tag {
        TAG_NONE => Ok(RegValue::None(reader.read_len_bytes()?)),
        TAG_SZ => Ok(RegValue::Sz(reader.read_string()?)),
        TAG_EXPAND_SZ => Ok(RegValue::ExpandSz(reader.read_string()?)),
        TAG_BINARY => Ok(RegValue::Binary(reader.read_len_bytes()?)),
        TAG_DWORD => Ok(RegValue::Dword(reader.read_u32()?)),
        TAG_MULTI_SZ => {
            let count = reader.read_u32()? as usize;
            let mut items = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                items.push(reader.read_string()?);
            }
            Ok(RegValue::MultiSz(items))
        }
        TAG_QWORD => Ok(RegValue::Qword(reader.read_u64()?)),
        TAG_OTHER => {
            let kind = reader.read_u32()?;
            let data = reader.read_len_bytes()?;
            Ok(RegValue::Other { kind, data })
        }
        _ => Err(DeserializeError::InvalidValueKind),
    }
}

fn deserialize_node(
    reader: &mut SliceReader<'_>,
    depth: usize,
) -> Result<KeyNode, DeserializeError> {
    if depth > MAX_SERIALIZE_DEPTH {
        return Err(DeserializeError::NestingTooDeep);
    }
    let name = reader.read_string()?;
    let class_name = reader.read_string()?;
    let last_write = reader.read_u64()?;
    let value_count = reader.read_u32()? as usize;
    let mut values = BTreeMap::new();
    for _ in 0..value_count {
        let orig_name = reader.read_string()?;
        let val = deserialize_value(reader)?;
        values.insert(orig_name.to_ascii_lowercase(), (orig_name, val));
    }
    let subkey_count = reader.read_u32()? as usize;
    let mut subkeys = BTreeMap::new();
    for _ in 0..subkey_count {
        let child = deserialize_node(reader, depth + 1)?;
        subkeys.insert(child.name.to_ascii_lowercase(), child);
    }
    Ok(KeyNode {
        name,
        class_name,
        last_write,
        subkeys,
        values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_defaults_upgrade_snapshots_without_overwriting_configuration() {
        let mut r = Registry::new();
        r.ensure_dns_defaults("10.0.2.3");
        let mut r = Registry::deserialize(&r.serialize()).unwrap();
        r.ensure_dns_defaults("192.0.2.1");
        assert_eq!(r.open_handle_count(), 0);
        let key = r.open_key(HKEY_LOCAL_MACHINE, Some(r"System\CurrentControlSet\Services\Tcpip\Parameters")).unwrap();
        assert_eq!(r.query_value(key, Some("NameServer")).unwrap().as_str(), Some("10.0.2.3"));
        assert!(r.open_key(key, Some("Interfaces")).is_ok());
    }

    #[test]
    fn watches_follow_key_identity_filters_subtrees_and_close_once() {
        let mut r = Registry::new();
        let (key, _) = r.create_key(HKEY_CURRENT_USER, Some("Test"), None, 1).unwrap();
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
        assert!(reg
            .get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"),
                Some("PATH"),
                RRF_RT_ANY,
            )
            .is_ok());
        assert!(reg
            .get_value(HKEY_CURRENT_USER, Some("Environment"), Some("TEMP"), RRF_RT_ANY)
            .is_ok());
        assert!(reg
            .get_value(
                HKEY_LOCAL_MACHINE,
                Some(r"SOFTWARE\Microsoft\DirectX"),
                Some("Version"),
                RRF_RT_REG_SZ,
            )
            .is_ok());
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
        let (c1, _) = reg.create_key(h_app, Some("Alpha"), Some("ClsA"), 1020).unwrap();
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
        reg.set_value(h, Some("displayversion"), RegValue::Sz("23H2".to_string()), 2000)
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
        assert_eq!(reg.open_key(0xDEAD_BEEF, Some("Sub")), Err(ERROR_INVALID_HANDLE));
        assert_eq!(reg.query_value(0xDEAD_BEEF, Some("V")), Err(ERROR_INVALID_HANDLE));
        assert_eq!(reg.close_key(0), Err(ERROR_INVALID_HANDLE));
        assert_eq!(reg.expand_env_vars("%UNKNOWN_VAR%\\bin"), "%UNKNOWN_VAR%\\bin");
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
        if let Some(first) = name.get(..prefix.len()) && first.eq_ignore_ascii_case(prefix) {
            let tail = &name[prefix.len()..];
            if tail.is_empty() { return Some((hive, "")); }
            if let Some(subkey) = tail.strip_prefix('\\') { return Some((hive, subkey)); }
        }
    }
    None
}

#[test]
fn native_and_win32_registry_handles_share_the_same_tree() {
    let mut reg = Registry::with_default_windows10();
    let (root, path) = native_key_path(0, r"\REGISTRY\Machine\Software\Example").unwrap();
    let (created, _) = reg.create_key(root, Some(path), None, 1).unwrap();
    let opened = reg.open_key(HKEY_LOCAL_MACHINE, Some(r"Software\Example")).unwrap();
    assert_eq!(native_key_path(0, CURRENT_USER_PATH), Some((HKEY_CURRENT_USER, "")));
    assert_eq!(native_key_path(0, r"\Registry\MachineExtra"), None);
    assert_eq!(native_key_path(opened, "Child"), Some((opened, "Child")));
    assert_eq!(native_key_path(opened, r"\Child"), None);
    assert_eq!(reg.delete_open_key(HKEY_LOCAL_MACHINE, 2), Err(ERROR_ACCESS_DENIED));
    reg.delete_open_key(created, 3).unwrap();
    assert!(reg.open_key(root, Some(path)).is_err());
    reg.close_key(created).unwrap();
    reg.close_key(opened).unwrap();
}
