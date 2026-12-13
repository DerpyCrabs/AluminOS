//! VERSIONINFO nodes are DWORD-aligned. Text lengths count UTF-16 units,
//! including the terminator, while binary lengths count bytes.
use alloc::{format, string::String, vec::Vec};
use core::ops::Range;

const SIGNATURE: u32 = 0xfeef04bd;

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

pub struct Value {
    pub range: Range<usize>,
    pub text: bool,
}

struct Node {
    name: String,
    value: Value,
    end: usize,
}

impl Node {
    fn parse(data: &[u8], at: usize) -> Option<Self> {
        let end = at + word(data, at)?;
        let b = data.get(..end)?;
        let text = word(b, at + 4)? == 1;
        let size = word(b, at + 2)? * if text { 2 } else { 1 };
        let mut p = at + 6;
        let mut key = Vec::new();
        loop {
            let unit = word(b, p)?;
            p += 2;
            if unit == 0 {
                break;
            }
            key.push(unit as u16);
        }
        let start = p.next_multiple_of(4);
        let range = start..start + size;
        b.get(range.clone())?;
        Some(Self {
            name: String::from_utf16(&key).ok()?,
            value: Value { range, text },
            end,
        })
    }

    fn child(&self, bytes: &[u8], key: &str) -> Option<Self> {
        let mut at = self.value.range.end.next_multiple_of(4);
        while at < self.end {
            let node = Self::parse(&bytes[..self.end], at)?;
            if node.name.eq_ignore_ascii_case(key) {
                return Some(node);
            }
            at = node.end.next_multiple_of(4);
        }
        None
    }
}

pub fn query(data: &[u8], path: &str) -> Option<Value> {
    let mut node = Node::parse(data, 0)?;
    if node.name != "VS_VERSION_INFO" || node.value.text {
        return None;
    }
    for key in path.split('\\').filter(|s| !s.is_empty()) {
        node = node.child(data, key)?;
    }
    (!node.value.range.is_empty()).then_some(node.value)
}

pub fn resource(bytes: &[u8]) -> Option<&[u8]> {
    let size = word(bytes, 0)?;
    let bytes = bytes.get(..size)?;
    let fixed = &bytes[query(bytes, "\\")?.range];
    (fixed.len() >= 52 && fixed[..4] == SIGNATURE.to_le_bytes()).then_some(bytes)
}

fn node(
    b: &mut Vec<u8>,
    name: &str,
    text: bool,
    value: &[u8],
    children: impl FnOnce(&mut Vec<u8>),
) {
    b.resize(b.len().next_multiple_of(4), 0);
    let at = b.len();
    let len = value.len() / if text { 2 } else { 1 };
    b.extend(0u16.to_le_bytes());
    b.extend((len as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(crate::registry::encode_utf16_sz(name));
    b.resize(b.len().next_multiple_of(4), 0);
    b.extend(value);
    children(b);
    let size = (b.len() - at) as u16;
    b[at..at + 2].copy_from_slice(&size.to_le_bytes());
}

/// Built-in modules describe the same ABI level as RtlGetVersion.
pub fn builtin(name: &str) -> Vec<u8> {
    let [minor, major, build, ..] = crate::startup::VERSION;
    let ms = (major << 16) | minor;
    let ls = build << 16;
    let version = format!("{major}.{minor}.{build}.0");
    let fixed: Vec<_> = [
        SIGNATURE, 0x10000, ms, ls, ms, ls, 0x3f, 0, 0x40004, 2, 0, 0, 0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut bytes = Vec::new();
    node(&mut bytes, "VS_VERSION_INFO", false, &fixed, |b| {
        node(b, "StringFileInfo", true, &[], |b| {
            node(b, "040904b0", true, &[], |b| {
                for (field, value) in [
                    ("ProductName", "AluminOS Win64"),
                    ("FileDescription", name),
                    ("OriginalFilename", name),
                    ("FileVersion", &version),
                    ("ProductVersion", &version),
                ] {
                    node(
                        b,
                        field,
                        true,
                        &crate::registry::encode_utf16_sz(value),
                        |_| {},
                    );
                }
            });
        });
        node(b, "VarFileInfo", true, &[], |b| {
            node(b, "Translation", false, &[9, 4, 0xb0, 4], |_| {});
        });
    });
    bytes
}

#[test]
fn version_queries_preserve_byte_and_character_units() {
    let bytes = builtin("kernel32.dll");
    assert_eq!(resource(&bytes), Some(bytes.as_slice()));
    let root = query(&bytes, "\\").unwrap();
    assert_eq!(root.range.len(), 52);
    let fixed = &bytes[root.range];
    assert_eq!(
        u32::from_le_bytes(fixed[8..12].try_into().unwrap()),
        10 << 16
    );
    let lang = query(&bytes, r"\VarFileInfo\Translation").unwrap();
    assert!(!lang.text);
    assert_eq!(bytes[lang.range], [9, 4, 0xb0, 4]);
    let file = query(&bytes, r"\StringFileInfo\040904B0\originalfilename").unwrap();
    assert!(file.text);
    assert_eq!(
        bytes[file.range],
        crate::registry::encode_utf16_sz("kernel32.dll")
    );
    assert!(query(&bytes, r"\StringFileInfo\missing").is_none());
    for end in 0..bytes.len() {
        assert!(resource(&bytes[..end]).is_none());
    }
    let mut corrupt = bytes;
    corrupt[92..94].fill(0);
    assert!(query(&corrupt, r"\StringFileInfo\040904B0").is_none());
}
