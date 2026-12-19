use crate::derpl_ffi::pe_loader::{WpeValue, safe::*};
use alloc::vec::Vec;
use core::ops::Range;

pub struct Value {
    pub range: Range<usize>,
    pub text: bool,
}

pub fn query(data: &[u8], path: &str) -> Option<Value> {
    let mut v = WpeValue::default();
    (wpe_query(data, path.as_bytes(), &mut v) == 0).then(|| Value {
        range: v.start..v.start + v.size,
        text: v.text,
    })
}

pub fn resource(bytes: &[u8]) -> Option<&[u8]> {
    let mut size = 0;
    (wpe_version_resource(bytes, &mut size) == 0).then(|| &bytes[..size])
}

pub fn builtin(name: &str) -> Vec<u8> {
    let mut bytes = alloc::vec![0; 1024];
    let (mut status, size) = wpe_version(name.as_bytes(), &mut bytes);
    if size > bytes.len() {
        bytes.resize(size, 0);
        status = wpe_version(name.as_bytes(), &mut bytes).0;
    }
    bytes.truncate(if status == 0 { size } else { 0 });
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
