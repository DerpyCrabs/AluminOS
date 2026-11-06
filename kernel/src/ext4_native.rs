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

/// Native file capability. The mount authority supplies effective grants after
/// checking traversal and access; adopting a channel file does not grant rights.
/// The inner owner retains the bounded, non-waiting deferred-close protocol.
pub struct File<'c, 'h> {
    inner: crate::ext4_channel::File<'c, 'h>,
    storage: u64,
    access: native::Access,
    permissions: Permissions,
}
impl<'c, 'h> File<'c, 'h> {
    pub fn adopt(inner: crate::ext4_channel::File<'c, 'h>, storage: u64, access: native::Access, permissions: Permissions) -> native::Result<Self> {
        if access.readable() && !permissions.read || access.writable() && !permissions.write { return Err(Error::Denied) }
        Ok(Self { inner, storage, access, permissions })
    }
    pub fn metadata(&self) -> native::Result<Metadata> { metadata(self.inner.metadata().map_err(error)?, self.storage, self.permissions) }
    pub fn read_at(&self, offset: u64, output: &mut [u8]) -> native::Result<usize> {
        if !self.access.readable() { return Err(Error::Denied) }
        self.inner.read_at(offset, output).map_err(error)
    }
    pub fn write(&self, position: native::WritePosition, input: &[u8], now: Timestamp) -> native::Result<native::WriteResult> {
        if !self.access.writable() { return Err(Error::Denied) }
        let offset = match position { native::WritePosition::At(offset) => Some(offset), native::WritePosition::Append => None };
        if now.seconds < 0 || now.nanos >= 1_000_000_000 { return Err(Error::Invalid) }
        let count = input.len().min(65536);
        if let Some(offset) = offset {
            offset.checked_add(count as u64).filter(|&n| n <= i64::MAX as u64).ok_or(Error::Overflow)?;
        }
        if count == 0 {
            let next = match offset { Some(offset) => offset, None => self.metadata()?.length };
            if next > i64::MAX as u64 { return Err(Error::Overflow) }
            return Ok(native::WriteResult { bytes: 0, next })
        }
        let (bytes, next) = self.inner.write(offset, &input[..count], now.seconds as u64, now.nanos).map_err(error)?;
        if bytes != count || next > i64::MAX as u64 { return Err(Error::Io) }
        Ok(native::WriteResult { bytes, next })
    }
    pub fn truncate(&self, size: u64, now: Timestamp) -> native::Result<()> {
        if !self.access.writable() { return Err(Error::Denied) }
        if now.seconds < 0 || now.nanos >= 1_000_000_000 { return Err(Error::Invalid) }
        self.inner.truncate(size, now.seconds as u64, now.nanos).map_err(error)
    }
    pub fn sync(&self, data_only: bool) -> native::Result<()> { self.inner.sync(data_only).map_err(error) }
}
fn error(source: aluminos_ext4::Error) -> Error {
    use aluminos_ext4::Error as Ext4;
    match source {
        Ext4::NotFound => Error::Missing, Ext4::Exists => Error::AlreadyExists,
        Ext4::NotEmpty => Error::DirectoryNotEmpty, Ext4::NoSpace => Error::NoSpace,
        Ext4::TooManyLinks => Error::TooManyLinks, Ext4::SymlinkLoop => Error::SymlinkLoop,
        Ext4::Unsupported => Error::Unsupported,
        Ext4::Io(aluminos_block::Error::Resources) => Error::Exhausted,
        Ext4::Io(aluminos_block::Error::ReadOnly) => Error::ReadOnly,
        Ext4::Io(aluminos_block::Error::Busy) => Error::Busy,
        // A failed durability operation is not a safely retryable timeout.
        Ext4::Io(_) | Ext4::Corrupt | Ext4::State | Ext4::RecoveryRequired => Error::Io,
    }
}
