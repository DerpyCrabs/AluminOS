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

/// Trusted mount binding. The runtime supplies volume identity, caller identity
/// and maximum grants; path resolution stays serialized in the volume owner.
/// This does not install a mount or authorize arbitrary callers to choose IDs.
pub struct Mount<'c,'h>{
    channel:&'c crate::ext4_channel::Channel<'h>,thread:&'c dyn aluminos_scheduler::Thread,
    storage:u64,uid:u32,gid:u32,maximum:Permissions,
}
impl<'c,'h> Mount<'c,'h>{
    pub fn new(channel:&'c crate::ext4_channel::Channel<'h>,thread:&'c dyn aluminos_scheduler::Thread,
        storage:u64,uid:u32,gid:u32,maximum:Permissions)->Self{Self{channel,thread,storage,uid,gid,maximum}}
    fn access(&self,options:native::OpenOptions)->native::Result<aluminos_ext4::OpenAccess>{
        if options.truncate&&!options.access.writable()||options.access.readable()&&!self.maximum.read||options.access.writable()&&!self.maximum.write{return Err(Error::Denied)}
        Ok(aluminos_ext4::OpenAccess{uid:self.uid,gid:self.gid,requested:if options.access.readable(){4}else{0}|if options.access.writable(){2}else{0}})
    }
    fn finish(&self,result:Result<crate::ext4_channel::File<'c,'h>,aluminos_ext4::Error>,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        let inner=match result{Ok(file)=>file,Err(aluminos_ext4::Error::NotFound) if options.create=>return Err(Error::Unsupported),Err(e)=>return Err(error(e))};
        let stat=inner.metadata().map_err(error)?;
        let shift=if self.uid==stat.uid{6}else if self.gid==stat.gid{3}else{0};let mode=(stat.mode>>shift)&7;
        let grants=Permissions{read:self.maximum.read&&mode&4!=0,write:self.maximum.write&&mode&2!=0,execute:self.maximum.execute&&mode&1!=0};
        File::open_existing(inner,self.storage,options,grants,now)
    }
    /// Existing inode open, including atomic path traversal and final DAC checks.
    /// Missing O_CREAT is explicitly unsupported until owner-side path creation
    /// can publish the new handle without a lookup/create race.
    pub fn open(&self,path:&str,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        let access=self.access(options)?;
        self.finish(self.channel.open_owned_checked(self.thread,path,aluminos_ext4::OpenKind::Any,options.follow_links,access),options,now)
    }
    pub fn open_relative(&self,parent:&File<'c,'h>,path:&str,options:native::OpenOptions,now:Timestamp)->native::Result<File<'c,'h>>{
        if parent.storage!=self.storage||!parent.inner.belongs_to(self.channel){return Err(Error::Denied)}
        let access=self.access(options)?;parent.directory_authority(false)?;
        self.finish(parent.inner.open_relative_checked(path,aluminos_ext4::OpenKind::Any,options.follow_links,access),options,now)
    }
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
    /// Complete an existing-inode open after the mount authority resolved the
    /// path with options.follow_links and checked traversal/effective grants.
    /// Missing-file creation belongs to the serialized namespace owner, never
    /// a lookup/create retry here. Creation permissions do not change an
    /// existing inode's grants. No mutation precedes access/type validation.
    pub fn open_existing(inner: crate::ext4_channel::File<'c, 'h>, storage: u64,
        options: native::OpenOptions, permissions: Permissions, now: Timestamp) -> native::Result<Self> {
        if options.truncate && !options.access.writable() { return Err(Error::Denied) }
        if options.create && options.exclusive { return Err(Error::AlreadyExists) }
        let file=Self::adopt(inner,storage,options.access,permissions)?;
        let kind=file.metadata()?.kind;
        if options.directory && kind!=FileKind::Directory { return Err(Error::NotDirectory) }
        if kind==FileKind::Directory && (options.access.writable() || options.truncate) { return Err(Error::IsDirectory) }
        if options.truncate { file.truncate(0,now)?; }
        Ok(file)
    }
    fn directory_authority(&self, write: bool) -> native::Result<()> {
        if !self.permissions.execute || write && !self.permissions.write { return Err(Error::Denied) }
        if self.metadata()?.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        Ok(())
    }
    /// Exclusive creation; mount authority supplies identity and effective grants.
    pub fn create_open(&self, name:&str, options:aluminos_ext4::CreateOptions,
        access:native::Access, permissions:Permissions)->native::Result<Self>{
        self.directory_authority(true)?;
        if access.readable()&&!permissions.read || access.writable()&&!permissions.write{return Err(Error::Denied)}
        let inner=self.inner.create_open(name,options).map_err(error)?;
        Self::adopt(inner,self.storage,access,permissions)
    }
    /// Creation identity/generation is supplied by the trusted mount authority.
    pub fn create(&self, name: &str, options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?; self.inner.create(name,options).map_err(error)
    }
    pub fn symlink(&self, name: &str, target: &[u8], options: aluminos_ext4::CreateOptions) -> native::Result<u32> {
        self.directory_authority(true)?; self.inner.symlink(name,target,options).map_err(error)
    }
    pub fn readlink(&self, name: &str, output: &mut [u8]) -> native::Result<usize> {
        self.directory_authority(false)?; self.inner.readlink(name,output).map_err(error)
    }
    pub fn remove(&self, name: &str, directory: bool, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        self.inner.remove(name,directory,seconds,nanos).map_err(error)
    }
    pub fn rename_noreplace(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(true)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        self.inner.rename_noreplace(old,&destination.inner,new,seconds,nanos).map_err(error)
    }
    pub fn link(&self, old: &str, destination: &Self, new: &str, now: Timestamp) -> native::Result<()> {
        self.directory_authority(false)?; destination.directory_authority(true)?; let (seconds,nanos)=mutation_time(now)?;
        self.inner.link(old,&destination.inner,new,seconds,nanos).map_err(error)
    }
    pub fn metadata(&self) -> native::Result<Metadata> { metadata(self.inner.metadata().map_err(error)?, self.storage, self.permissions) }
    pub fn snapshot_directory(&self) -> native::Result<Directory<'h>> {
        if !self.access.readable() { return Err(Error::Denied) }
        if self.metadata()?.kind != FileKind::Directory { return Err(Error::NotDirectory) }
        let snapshot = self.inner.snapshot_directory().map_err(error)?;
        for index in 0..snapshot.len() {
            directory_kind(snapshot.entry(index).ok_or(Error::Io)?.file_type)?;
        }
        Ok(Directory(snapshot))
    }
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
fn mutation_time(now: Timestamp) -> native::Result<(u64,u32)> {
    if now.seconds<0 || now.nanos>=1_000_000_000 { return Err(Error::Invalid) }
    Ok((now.seconds as u64,now.nanos))
}
fn error(source: aluminos_ext4::Error) -> Error {
    use aluminos_ext4::Error as Ext4;
    match source {
        Ext4::Denied => Error::Denied, Ext4::NotDirectory => Error::NotDirectory, Ext4::NotFound => Error::Missing, Ext4::Exists => Error::AlreadyExists,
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

/// Names and inode identities remain owned after closing the source directory.
pub struct Directory<'h>(crate::ext4_channel::DirectorySnapshot<'h>);
fn directory_kind(kind: u8) -> native::Result<FileKind> {
    match kind { 1 => Ok(FileKind::Regular), 2 => Ok(FileKind::Directory), 7 => Ok(FileKind::Symlink), _ => Err(Error::Unsupported) }
}
impl native::DirectorySnapshot for Directory<'_> {
    fn len(&self) -> usize { self.0.len() }
    fn entry(&self, index: usize) -> Option<native::DirectoryEntry<'_>> {
        let entry = self.0.entry(index)?;
        Some(native::DirectoryEntry { object: u64::from(entry.inode), kind: directory_kind(entry.file_type).ok()?, name: &entry.name })
    }
}
