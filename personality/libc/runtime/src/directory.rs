//! Pinned x86 mlibc dirent: ino@0, off@8, reclen(u16)@16,type@18,name@19.
use crate::native::*;
pub const NAME_MAX: usize = 255;
pub fn record_size(name: &[u8]) -> Result<usize> {
    if name.is_empty() || name.len() > NAME_MAX || name.contains(&0) || name.contains(&b'/') {
        return Err(Error::NameTooLong);
    }
    Ok((19 + name.len() + 1 + 7) & !7)
}
pub fn encode(e: DirectoryEntry<'_>, next: u64, out: &mut [u8]) -> Result<usize> {
    let n = record_size(e.name)?;
    if out.len() < n || next > i64::MAX as u64 {
        return Err(Error::Invalid);
    }
    out[..n].fill(0);
    out[0..8].copy_from_slice(&e.object.to_le_bytes());
    out[8..16].copy_from_slice(&next.to_le_bytes());
    out[16..18].copy_from_slice(&(n as u16).to_le_bytes());
    out[18] = match e.kind {
        FileKind::Regular => 8,
        FileKind::Directory => 4,
        FileKind::Diagnostic | FileKind::Null => 2,
        FileKind::Symlink => 10,
    };
    out[19..19 + e.name.len()].copy_from_slice(e.name);
    Ok(n)
}
