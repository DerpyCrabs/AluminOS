#![forbid(unsafe_code)]
//! Lossless reporting across the filesystem/native boundary. Effective grants
//! come from the provider's authorization check, not from these stat attributes.
use aluminos_native_services::{self as native, Error, FileKind, Metadata, Permissions, StoredMetadata, Timestamp};
pub fn metadata(source: aluminos_ext4::Metadata, storage: u64, permissions: Permissions) -> native::Result<Metadata> {
    let kind = match source.mode & 0xf000 { 0x8000 => FileKind::Regular, 0x4000 => FileKind::Directory, 0xa000 => FileKind::Symlink, _ => return Err(Error::Unsupported) };
    let time = |value: aluminos_ext4::Timestamp| {
        if value.nanoseconds >= 1_000_000_000 { return Err(Error::Io) }
        Ok(Timestamp { seconds: value.seconds, nanos: value.nanoseconds })
    };
    Ok(Metadata { object: u64::from(source.inode), storage, kind, length: source.size, links: u64::from(source.links), permissions,
        stored: Some(StoredMetadata { owner: source.uid, group: source.gid, mode: source.mode & 0o7777, allocated_sectors: source.sectors }),
        accessed: time(source.accessed)?, modified: time(source.modified)?, changed: time(source.changed)? })
}
