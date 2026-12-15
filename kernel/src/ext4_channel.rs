#![forbid(unsafe_code)]
//! Fixed-home filesystem calls. The scheduler/device owner outlives all clients.
//! Callers enter without a store lock or outer IRQ mask; results own their data.
use crate::acpi_host::BootstrapHost;
use alloc::{string::String, vec::Vec};
use aluminos_acpi::host::{Host, InterruptState};
use aluminos_block::BlockDevice;
use aluminos_ext4::{Error, FileId, Metadata, DirectoryCursor, DirectoryEntry, SessionEvent, mailbox::{Mailbox, Worker, Ticket}, owner::Request};
use aluminos_scheduler::{Thread, ThreadId, WaitToken};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};

const OWNER_ACTIVE: u8 = 0;
const OWNER_PARKED_REQUESTS: u8 = 1;
const OWNER_PARKED_EVENT: u8 = 2;

// Successful file data transfers at the client boundary, including cache hits.
static READ_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn record_written_bytes(bytes: usize) {
    WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
}

pub(crate) fn io_bytes() -> aluminos_native_services::IoBytes {
    aluminos_native_services::IoBytes {
        read: READ_BYTES.load(Ordering::Relaxed),
        written: WRITTEN_BYTES.load(Ordering::Relaxed),
    }
}

pub(crate) fn describe_io(out: &mut impl core::fmt::Write) -> core::fmt::Result {
    let bytes = io_bytes();
    writeln!(out, "ext4 client-read-bytes={} client-written-bytes={}",
        bytes.read, bytes.written)
}

// Bounded read envelopes: request ID, file offset and byte count, never file data.
// ux_trace's dropped counter must be checked before interpreting missing edges.
static READ_OBSERVATIONS: AtomicUsize = AtomicUsize::new(0);
fn read_observation() -> Option<u64> {
    READ_OBSERVATIONS.try_update(Ordering::Relaxed, Ordering::Relaxed,
        |n| (n < 1024).then_some(n + 1)).ok().map(|n| n as u64 + 1)
}

static METADATA_OBSERVATIONS:AtomicUsize=AtomicUsize::new(0);
struct MetadataObservation<'a>{host:&'a BootstrapHost,id:u64,kind:u64,completion:u64}
impl<'a> MetadataObservation<'a>{
    fn new(host:&'a BootstrapHost,request:&Request,same_home:bool)->Option<Self>{
        let kind=match request{
            Request::Open{..}|Request::OpenChecked{..}|Request::OpenRelative{..}|Request::OpenRelativeChecked{..}=>1,
            Request::PathMetadata{..}|Request::PathMetadataChecked{..}|Request::RelativeMetadata{..}|Request::RelativeMetadataChecked{..}=>2,
            Request::Metadata(_)=>3,
            _=>return None,
        };
        // The fixed observation ring bounds storage. Startup shader-cache
        // probes must not exhaust a quota before the measured workload starts.
        let id=METADATA_OBSERVATIONS.fetch_add(1,Ordering::Relaxed) as u64+1;
        crate::ux_trace::record(host.now_ns(),83,kind,id,u64::from(same_home));
        Some(Self{host,id,kind,completion:0})
    }
    fn edge(&self,kind:u64){crate::ux_trace::record(self.host.now_ns(),kind,self.kind,self.id,0);}
}
impl Drop for MetadataObservation<'_>{
    fn drop(&mut self){crate::ux_trace::record(self.host.now_ns(),86,self.kind,self.id,self.completion);}
}

pub(super) struct Mask<'a>(&'a BootstrapHost, Option<InterruptState>);
impl<'a> Mask<'a> { pub(super) fn new(host: &'a BootstrapHost) -> Self { Self(host, Some(host.disable_interrupts())) } }
impl Drop for Mask<'_> { fn drop(&mut self) { self.0.restore_interrupts(self.1.take().unwrap()); } }


// Called only inside the channel allocator mask; validation precedes allocation.
fn entry_name(name: &str) -> Result<String, Error> {
    if name.is_empty() || name.len()>255 || matches!(name,"."|"..") || name.as_bytes().iter().any(|&b| b==0 || b==b'/') { return Err(Error::Unsupported) }
    let mut owned=String::new();owned.try_reserve_exact(name.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;owned.push_str(name);Ok(owned)
}

static NEXT_MATERIALIZE_GEN: core::sync::atomic::AtomicU32 =
    core::sync::atomic::AtomicU32::new(0x4000_0001);

pub(crate) fn next_materialize_generation() -> u32 {
    let g = NEXT_MATERIALIZE_GEN.fetch_add(1, Ordering::Relaxed);
    if g == 0 { 1 } else { g }
}

pub(crate) fn materialize_step_create_options(
    step: &crate::vfs_cache::MaterializeStep,
    generation: u32,
) -> aluminos_ext4::CreateOptions {
    aluminos_ext4::CreateOptions {
        mode: step.mode,
        uid: step.uid,
        gid: step.gid,
        generation,
        seconds: u64::try_from(step.ts.seconds).unwrap_or(1),
        nanoseconds: step.ts.nanoseconds,
    }
}

pub(crate) fn materialize_step_metadata(
    step: &crate::vfs_cache::MaterializeStep,
    real_inode: u32,
    generation: u32,
) -> Metadata {
    let ts = aluminos_ext4::Timestamp {
        seconds: step.ts.seconds,
        nanoseconds: step.ts.nanoseconds,
    };
    let is_dir = step.kind == crate::vfs_cache::EntryKind::Directory;
    Metadata {
        inode: real_inode,
        generation,
        mode: step.mode,
        uid: step.uid,
        gid: step.gid,
        links: if is_dir { 2 } else { 1 },
        size: if is_dir { 4096 } else { 0 },
        sectors: if is_dir { 8 } else { 0 },
        accessed: ts,
        modified: ts,
        changed: ts,
        created: Some(ts),
    }
}

#[derive(Clone, Copy)]
enum Lease { Vacant, Reserved, Live(FileId), Closing(FileId), Submitted(FileId, Ticket) }
struct Retirement { slots: alloc::vec::Vec<Lease>, error: Option<Error> }
const LAZY_INLINE_PATH_MAX: usize = 160;

enum LazyPath {
    Inline { buf: [u8; LAZY_INLINE_PATH_MAX], len: u8 },
    Heap(alloc::string::String),
}

impl LazyPath {
    fn as_str(&self) -> &str {
        match self {
            Self::Inline { buf, len } => {
                core::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or("")
            }
            Self::Heap(s) => s.as_str(),
        }
    }

    #[inline]
    fn needs_heap_drop(&self) -> bool {
        matches!(self, Self::Heap(_))
    }
}

enum LazyOpen {
    ReadOnlyPath {
        path: LazyPath,
        follow: bool,
        access: aluminos_ext4::OpenAccess,
        ns_gen: u64,
        ic_epoch: u64,
    },
    Virtual {
        vino: u32,
    },
}
/// Owns one open description. Drop queues close without allocation or waiting.
/// The scheduler reference names the fixed home, not the task that opened it.
/// A channel and its running owner must outlive every file.
pub struct File<'c, 'h> {
    channel: &'c Channel<'h>,
    thread: &'c dyn Thread,
    slot: core::cell::Cell<usize>,
    id: core::cell::Cell<Option<FileId>>,
    opened_metadata: Metadata,
    traversed_symlink: bool,
    lazy: Option<LazyOpen>,
}
impl<'c, 'h> File<'c, 'h> {
    fn ensure_id(&self) -> Result<FileId, Error> {
        if let Some(id) = self.id.get() {
            return Ok(id);
        }
        let Some(lazy) = self.lazy.as_ref() else {
            return Err(Error::State);
        };
        let (slot, id, _) = match lazy {
            LazyOpen::ReadOnlyPath { path, follow, access, ns_gen, ic_epoch } => {
                self.channel.own_open_slot(self.thread, || {
                    if crate::vfs_cache::namespace_gen() == *ns_gen
                        && crate::vfs_cache::icache_epoch() == *ic_epoch
                    {
                        if let Ok((fid, meta)) =
                            self.channel.open_inode_raw(self.thread, self.opened_metadata.inode)
                        {
                            if meta.generation == self.opened_metadata.generation
                                && meta.mode == self.opened_metadata.mode
                                && meta.uid == self.opened_metadata.uid
                                && meta.gid == self.opened_metadata.gid
                                && meta.links > 0
                            {
                                return Ok((fid, meta));
                            }
                            let _ = self.channel.close(self.thread, fid);
                        }
                    }
                    let open_kind = if (self.opened_metadata.mode & 0xf000) == 0x4000 {
                        aluminos_ext4::OpenKind::Directory
                    } else {
                        aluminos_ext4::OpenKind::Regular
                    };
                    self.channel.open_authorized(
                        self.thread,
                        path.as_str(),
                        open_kind,
                        *follow,
                        Some(*access),
                    )
                })?
            }
            LazyOpen::Virtual { vino } => {
                let real_ino = self.channel.materialize_virtual_inode(self.thread, *vino)?;
                self.channel.own_open_slot(self.thread, || {
                    self.channel.open_inode_raw(self.thread, real_ino)
                })?
            }
        };
        self.slot.set(slot);
        self.id.set(Some(id));
        Ok(id)
    }
    /// If this handle points at an unmaterialized virtual inode, materialize it
    /// to ext4 and return its real inode number.
    pub(crate) fn materialize_if_virtual(&self) -> Result<u32, Error> {
        match self.lazy.as_ref() {
            Some(LazyOpen::Virtual { vino }) => {
                self.channel.materialize_virtual_inode(self.thread, *vino)
            }
            _ => Ok(self.opened_metadata.inode),
        }
    }
    /// Materialize an arbitrary virtual inode on this handle's channel.
    pub(crate) fn materialize_virtual_inode(&self, vino: u32) -> Result<u32, Error> {
        self.channel.materialize_virtual_inode(self.thread, vino)
    }
    /// Snapshot from the authorized open, never a replacement for fresh stat.
    pub(crate) fn opened_metadata(&self)->Metadata { self.opened_metadata }
    pub(crate) fn traversed_symlink(&self) -> bool { self.traversed_symlink }
    pub fn scheduler_id(&self)->ThreadId { self.thread.scheduler_id() }
    pub(crate) fn host(&self) -> &'h BootstrapHost { self.channel.host }
    pub(crate) fn thread(&self) -> &'c dyn Thread { self.thread }
    pub(crate) fn mount_id(&self) -> u64 { self.channel.mount_id() }
    pub(crate) fn wait_writeback(&self, key: crate::file_cache::InodeKey) {
        self.notify_owner();
        self.thread.wait(&self.channel.writeback, None, &mut || {
            let _mask = Mask::new(self.channel.host);
            !self.channel.sealed.load(Ordering::Acquire) && crate::file_cache::is_writeback_in_flight(key)
        });
    }

    pub(crate) fn writeback_done(&self) { self.channel.writeback_done(self.thread); }

    pub(crate) fn notify_owner(&self) { self.channel.notify_owner(self.thread); }
    pub(super) fn with_locks<T>(&self,operation:impl FnOnce(&mut aluminos_filesystem::locks::Table<128>)->aluminos_native_services::Result<T>)->aluminos_native_services::Result<T>{
        let _mask=Mask::new(self.channel.host);
        let mut locks=self.channel.locks.lock();
        if !self.channel.admits(self.thread) || self.channel.sealed.load(Ordering::Acquire){return Err(aluminos_native_services::Error::BadHandle)}
        let result = operation(&mut locks);
        self.channel.has_locks.store(locks.entries().next().is_some(), Ordering::Release);
        result
    }
    pub(super) fn has_any_locks(&self) -> bool {
        self.channel.has_locks.load(Ordering::Acquire)
    }
    pub(super) fn is_admitted_and_open(&self) -> bool {
        self.channel.admits(self.thread) && !self.channel.sealed.load(Ordering::Acquire)
    }

    pub(crate) fn belongs_to(&self,channel:&Channel<'h>)->bool{core::ptr::eq(self.channel,channel)}
    pub fn create_open(&self, name: &str, options: aluminos_ext4::CreateOptions) -> Result<Self, Error> {
        self.create_open_authorized(name,options,None)
    }
    pub(crate) fn create_open_checked(&self,name:&str,options:aluminos_ext4::CreateOptions,access:aluminos_ext4::OpenAccess)->Result<Self,Error>{
        self.create_open_authorized(name,options,Some(access))
    }
    pub(crate) fn open_or_create_checked(&self,name:&str,create:Result<aluminos_ext4::CreateOptions,Error>,access:aluminos_ext4::OpenAccess,follow:bool)->Result<Self,Error>{
        let dir_id = self.ensure_id()?;
        self.channel.own_open(self.thread,||{
            let request={let _mask=Mask::new(self.channel.host);Request::OpenOrCreateChecked{directory:dir_id,name:entry_name(name)?,create,access,follow}};
            let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
            match result?{SessionEvent::Opened(id,stat)=>Ok((id,stat)),_=>Err(Error::Corrupt)}
        })
    }
    fn create_open_authorized(&self,name:&str,options:aluminos_ext4::CreateOptions,access:Option<aluminos_ext4::OpenAccess>)->Result<Self,Error>{
        let dir_id = self.ensure_id()?;
        self.channel.own_open(self.thread, || {
            let request={let _mask=Mask::new(self.channel.host);let name=entry_name(name)?;
                match access{Some(access)=>Request::CreateOpenChecked{directory:dir_id,name,options,access},None=>Request::CreateOpen{directory:dir_id,name,options}}};
            let result=self.channel.call(self.thread,request);
            let _mask=Mask::new(self.channel.host);
            match result?{SessionEvent::Opened(id,stat)=>Ok((id,stat)),_=>Err(Error::Corrupt)}
        })
    }
    pub fn create_checked(&self,name:&str,options:aluminos_ext4::CreateOptions,access:aluminos_ext4::OpenAccess)->Result<u32,Error>{
        let dir_id = self.ensure_id()?;
        let request={let _mask=Mask::new(self.channel.host);Request::CreateChecked{directory:dir_id,name:entry_name(name)?,options,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Created{directory,inode} if directory==dir_id=>Ok(inode),_=>Err(Error::Corrupt)}
    }
    pub fn create(&self, name: &str, options: aluminos_ext4::CreateOptions) -> Result<u32, Error> {
        let dir_id = self.ensure_id()?;
        let request = { let _mask = Mask::new(self.channel.host); Request::Create { directory: dir_id, name: entry_name(name)?, options } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Created { directory, inode } if directory == dir_id => Ok(inode), _ => Err(Error::Corrupt) }
    }
    pub fn symlink(&self, name: &str, target: &[u8], options: aluminos_ext4::CreateOptions) -> Result<u32, Error> {
        if target.is_empty() || target.len() > 4095 || target.contains(&0) { return Err(Error::Unsupported) }
        let dir_id = self.ensure_id()?;
        let request = { let _mask = Mask::new(self.channel.host); let name = entry_name(name)?;
            let mut bytes = Vec::new(); bytes.try_reserve_exact(target.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?; bytes.extend_from_slice(target);
            Request::Symlink { directory: dir_id, name, target: bytes, options } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Created { directory, inode } if directory == dir_id => Ok(inode), _ => Err(Error::Corrupt) }
    }
    pub fn readlink_checked(&self,name:&str,output:&mut[u8],access:aluminos_ext4::OpenAccess)->Result<usize,Error>{
        let dir_id = self.ensure_id()?;
        let request={let _mask=Mask::new(self.channel.host);Request::ReadLinkChecked{directory:dir_id,name:entry_name(name)?,access}};
        let result=self.channel.call(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::ReadLink(bytes)=>{let count=bytes.len().min(output.len());output[..count].copy_from_slice(&bytes[..count]);Ok(count)},_=>Err(Error::Corrupt)}
    }
    pub fn readlink(&self, name: &str, output: &mut [u8]) -> Result<usize, Error> {
        let dir_id = self.ensure_id()?;
        let request = { let _mask = Mask::new(self.channel.host); Request::ReadLink { directory: dir_id, name: entry_name(name)? } };
        let result = self.channel.call(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::ReadLink(bytes) => { let length=bytes.len().min(output.len()); output[..length].copy_from_slice(&bytes[..length]); Ok(length) }, _ => Err(Error::Corrupt) }
    }
    pub fn remove_checked(&self,name:&str,directory_entry:bool,seconds:u64,nanos:u32,access:aluminos_ext4::OpenAccess)->Result<u32,Error>{
        if directory_entry {
            self.channel.drain_pending_closes(self.thread);
        }
        let dir_id = self.ensure_id()?;
        let request={let _mask=Mask::new(self.channel.host);Request::RemoveChecked{directory:dir_id,name:entry_name(name)?,directory_entry,seconds,nanos,access}};
        let (result, meta)=self.channel.call_with_meta(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Unlinked{directory} if directory==dir_id=>Ok(meta.inodes[0]),_=>Err(Error::Corrupt)}
    }
    pub fn remove(&self, name: &str, directory_entry: bool, seconds: u64, nanos: u32) -> Result<u32, Error> {
        if directory_entry {
            self.channel.drain_pending_closes(self.thread);
        }
        let dir_id = self.ensure_id()?;
        let request = { let _mask = Mask::new(self.channel.host); Request::Remove { directory: dir_id, name: entry_name(name)?, directory_entry, seconds, nanos } };
        let (result, meta) = self.channel.call_with_meta(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match result? { SessionEvent::Unlinked { directory } if directory == dir_id => Ok(meta.inodes[0]), _ => Err(Error::Corrupt) }
    }
    pub fn rename_checked(&self,old:&str,destination:&Self,new:&str,seconds:u64,nanos:u32,access:aluminos_ext4::OpenAccess)->Result<[u32; 2],Error>{
        if !core::ptr::eq(self.channel,destination.channel){return Err(Error::Unsupported)}
        let src_id = self.ensure_id()?;
        let dst_id = destination.ensure_id()?;
        let request={let _mask=Mask::new(self.channel.host);Request::RenameChecked{source:src_id,old:entry_name(old)?,destination:dst_id,new:entry_name(new)?,seconds,nanos,access}};
        let (result, meta)=self.channel.call_with_meta(self.thread,request);let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Renamed{directory} if directory==src_id=>Ok(meta.inodes),_=>Err(Error::Corrupt)}
    }
    pub fn rename_noreplace(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32) -> Result<[u32; 2], Error> {
        self.transfer_name(old,destination,new,seconds,nanos,false)
    }
    pub fn link(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32) -> Result<u32, Error> {
        self.transfer_name(old,destination,new,seconds,nanos,true).map(|inodes| inodes[0])
    }
    fn transfer_name(&self, old: &str, destination: &Self, new: &str, seconds: u64, nanos: u32, link: bool) -> Result<[u32; 2], Error> {
        // A file ID is scoped to its owning volume. Never dispatch a foreign
        // destination through this owner's queue, even if numeric IDs coincide.
        if !core::ptr::eq(self.channel,destination.channel) { return Err(Error::Unsupported) }
        let src_id = self.ensure_id()?;
        let dst_id = destination.ensure_id()?;
        let request = { let _mask = Mask::new(self.channel.host); let old=entry_name(old)?; let new=entry_name(new)?;
            if link { Request::Link { source:src_id, old, destination:dst_id, new, seconds, nanos } }
            else { Request::RenameNoReplace { source:src_id, old, destination:dst_id, new, seconds, nanos } } };
        let (result, meta) = self.channel.call_with_meta(self.thread, request);
        let _mask = Mask::new(self.channel.host);
        match (link,result?) { (true,SessionEvent::Linked{directory}) if directory==dst_id => Ok(meta.inodes),
            (false,SessionEvent::Renamed{directory}) if directory==src_id => Ok(meta.inodes), _=>Err(Error::Corrupt) }
    }
    pub fn open_relative_checked(&self,path:&str,kind:aluminos_ext4::OpenKind,follow:bool,access:aluminos_ext4::OpenAccess)->Result<File<'c,'h>,Error>{
        let dir_id = self.ensure_id()?;
        self.channel.own_open_with_symlink(self.thread,||self.channel.open_relative_authorized_meta(self.thread,dir_id,path,kind,follow,Some(access)))
    }
    pub fn open_relative_kind(&self, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<File<'c, 'h>, Error> {
        let dir_id = self.ensure_id()?;
        self.channel.own_open(self.thread, || self.channel.open_relative_authorized(self.thread,dir_id,path,kind,follow,None))
    }
    pub fn open_relative_options(&self, path: &str, directory: bool, follow: bool) -> Result<File<'c, 'h>, Error> {
        let dir_id = self.ensure_id()?;
        self.channel.own_open(self.thread, || self.channel.open_relative_authorized(self.thread,dir_id,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow,None))
    }
    pub fn open_relative(&self, path: &str, directory: bool) -> Result<File<'c, 'h>, Error> {
        let dir_id = self.ensure_id()?;
        self.channel.open_owned_relative(self.thread, dir_id, path, directory)
    }
    pub fn snapshot_directory(&self) -> Result<DirectorySnapshot<'h>, Error> {
        // Directory cursors are invalidated when a concurrent namespace change
        // bumps the session directory version. Retry cleanly from the start so
        // callers scanning an actively modified directory get a consistent
        // snapshot instead of a spurious `Error::State`.
        'retry: for attempt in 0..128 {
            let mut snapshot = DirectorySnapshot { host: self.channel.host, pages: Vec::new(), length: 0 };
            let mut cursor = None;
            loop {
                // Bound both retained names and traversal of sparse/deleted leaves.
                if snapshot.pages.len() == 128 { return Err(Error::Io(aluminos_block::Error::Resources)) }
                let page = match self.read_directory(cursor) {
                    Ok(page) => page,
                    Err(Error::State) if cursor.is_some() && attempt + 1 < 128 => {
                        continue 'retry;
                    }
                    Err(error) => return Err(error),
                };
                cursor = page.next();
                snapshot.length += page.entries().len();
                {
                    let _mask = Mask::new(self.channel.host);
                    let pages = &mut snapshot.pages;
                    pages.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                    pages.push(page);
                }
                if cursor.is_none() { return Ok(snapshot) }
            }
        }
        Err(Error::State)
    }
    pub fn read_directory(&self, cursor: Option<DirectoryCursor>) -> Result<DirectoryPage<'h>, Error> { let id = self.ensure_id()?; self.channel.read_directory(self.thread, id, cursor) }
    pub fn read_at(&self, offset: u64, output: &mut [u8]) -> Result<usize, Error> { let id = self.ensure_id()?; self.channel.read_at(self.thread, id, offset, output) }
    pub fn read_at_owned(&self, offset: u64, length: usize) -> Result<aluminos_block::ReadBuffer, Error> { let id = self.ensure_id()?; self.channel.read_at_owned(self.thread, id, offset, length) }
    pub fn relative_metadata_checked_meta(&self,path:&str,follow:bool,access:aluminos_ext4::OpenAccess)->Result<(Metadata, bool),(Error, bool)>{
        let dir_id = self.ensure_id().map_err(|e| (e, false))?;
        self.channel.path_metadata_checked_meta(self.thread,Some(dir_id),path,follow,access)
    }
    pub fn batch_stat_inodes(
        &self,
        inodes: &[u32],
        access: aluminos_ext4::OpenAccess,
    ) -> Result<Vec<Metadata>, Error> {
        let dir_id = self.ensure_id()?;
        self.channel.batch_stat_inodes(self.thread, dir_id, inodes, access)
    }
    pub fn relative_metadata(&self, path: &str, follow: bool) -> Result<Metadata, Error> { let dir_id = self.ensure_id()?; self.channel.relative_metadata(self.thread, dir_id, path, follow) }
    /// Return required byte length. A short output is left unchanged.
    pub fn directory_path(&self,output:&mut[u8])->Result<usize,Error>{
        let id = self.ensure_id()?;
        let result=self.channel.call(self.thread,Request::DirectoryPath(id));
        let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::Path(bytes)=>{if bytes.len()<=output.len(){output[..bytes.len()].copy_from_slice(&bytes);}Ok(bytes.len())},_=>Err(Error::Corrupt)}
    }
    pub fn metadata(&self) -> Result<Metadata, Error> { let id = self.ensure_id()?; self.channel.metadata(self.thread, id) }
    pub fn chmod(&self,uid:u32,mode:u16,seconds:u64,nanos:u32)->Result<(),Error>{
        let id = self.ensure_id()?;
        let result=self.channel.call(self.thread,Request::Chmod{file:id,uid,mode,seconds,nanos});
        let _mask=Mask::new(self.channel.host);
        match result?{SessionEvent::ModeChanged(got) if got==id=>Ok(()),_=>Err(Error::Corrupt)}
    }
    pub fn sync(&self, data_only: bool) -> Result<(), Error> { let id = self.ensure_id()?; self.channel.sync(self.thread, id, data_only) }
    pub fn write(&self, offset: Option<u64>, input: &[u8], seconds: u64, nanos: u32) -> Result<(usize, u64), Error> { let id = self.ensure_id()?; self.channel.write(self.thread, id, offset, input, seconds, nanos) }
    pub fn write_batch(&self, runs: &[(u64, crate::file_cache::FolioBytes)], min_size: Option<u64>, seconds: u64, nanos: u32) -> Result<usize, Error> {
        let id = self.ensure_id()?;
        self.channel.write_batch(self.thread, id, runs, min_size, seconds, nanos)
    }
    pub fn truncate(&self, size: u64, seconds: u64, nanos: u32) -> Result<(), Error> { let id = self.ensure_id()?; self.channel.truncate(self.thread, id, size, seconds, nanos) }
    pub fn overwrite(&self, offset: u64, input: &[u8], seconds: u64, nanos: u32) -> Result<usize, Error> { let id = self.ensure_id()?; self.channel.overwrite(self.thread, id, offset, input, seconds, nanos) }
}
impl Drop for File<'_, '_> {
    fn drop(&mut self) {
        if let Some(lazy) = self.lazy.take() {
            if matches!(&lazy, LazyOpen::ReadOnlyPath { path, .. } if path.needs_heap_drop()) {
                let _mask = Mask::new(self.channel.host);
                drop(lazy);
            }
        }
        let Some(id) = self.id.get() else {
            return;
        };
        let slot = self.slot.get();
        {
            let _mask = Mask::new(self.channel.host);
            let mut retirement = self.channel.retirement.lock();
            assert!(matches!(retirement.slots[slot], Lease::Live(cur) if cur == id));
            if self.channel.sealed.load(Ordering::Acquire) {
                retirement.slots[slot] = Lease::Vacant;
                return;
            }
            retirement.slots[slot] = Lease::Closing(id);
            self.channel.pending_close_count.fetch_add(1, Ordering::AcqRel);
        }
        self.channel.notify_owner(self.thread);
    }
}

/// One bounded owned page. Both entry names and the vector allocation are
/// reclaimed with the same allocator IRQ discipline as channel request data.
pub struct DirectoryPage<'a> { host: &'a BootstrapHost, entries: Option<Vec<DirectoryEntry>>, next: Option<DirectoryCursor> }
impl DirectoryPage<'_> {
    pub fn entries(&self) -> &[DirectoryEntry] { self.entries.as_deref().unwrap_or(&[]) }
    pub fn next(&self) -> Option<DirectoryCursor> { self.next }
}
impl Drop for DirectoryPage<'_> {
    fn drop(&mut self) { let _mask = Mask::new(self.host); drop(self.entries.take()); }
}

/// Immutable owned pages; no copied names or borrowed inode/cache storage.
/// A mutation between pages invalidates the session cursor and fails the whole
/// snapshot instead of returning a mixture of directory generations.
pub struct DirectorySnapshot<'a> { host: &'a BootstrapHost, pages: Vec<DirectoryPage<'a>>, length: usize }
impl DirectorySnapshot<'_> {
    pub fn len(&self) -> usize { self.length }
    pub fn entry(&self, mut index: usize) -> Option<&DirectoryEntry> {
        for page in &self.pages {
            if index < page.entries().len() { return page.entries().get(index) }
            index -= page.entries().len();
        }
        None
    }
}
impl Drop for DirectorySnapshot<'_> {
    fn drop(&mut self) { let _mask = Mask::new(self.host); drop(core::mem::take(&mut self.pages)); }
}

pub(super) trait LocalProgress {
    fn ready_step(&self,thread:&dyn Thread)->bool;
    fn quiescent(&self,thread:&dyn Thread)->bool;
}

static NEXT_MOUNT_ID: AtomicU64 = AtomicU64::new(1);

pub struct Channel<'a> {
    mount_id: u64,
    local_progress:spin::Once<crate::ext4_local::HomeProgress<'a>>,
    local_steps:AtomicUsize,
    local_replies:AtomicUsize,
    home: ThreadId,
    clients: Option<&'static aluminos_scheduler::home::Homes<crate::thread_runtime::ClockIrq<'static>>>,
    sealed: AtomicBool,
    host: &'a BootstrapHost,
    mailbox: spin::Mutex<Mailbox>,
    retirement: spin::Mutex<Retirement>,
    locks: spin::Mutex<aluminos_filesystem::locks::Table<128>>,
    has_locks: AtomicBool,
    requests: WaitToken,
    writeback: WaitToken,
    completion:Option<alloc::sync::Arc<crate::completion_event::Event>>,
    reply_lanes: [WaitToken; 8],
    reply_lane_waiters: [AtomicUsize; 8],
    owner_wait_state: AtomicU8,
    capacity: WaitToken,
    capacity_waiters: AtomicUsize,
    pending_close_count: AtomicUsize,
    local_outstanding: AtomicUsize,
    request_epoch: AtomicU64,
    reply_epoch: AtomicU64,
    waits: AtomicUsize,
    wakes: AtomicUsize,
}
impl<'a> Channel<'a> {
    pub fn new(host: &'a BootstrapHost, home: ThreadId) -> Result<Self, Error> {
        let mount_id = NEXT_MOUNT_ID.fetch_add(1, Ordering::Relaxed);
        let reply_lanes = [
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
            WaitToken::new().map_err(|_| Error::State)?,
        ];
        Ok(Self { mount_id, local_progress:spin::Once::new(),local_steps:AtomicUsize::new(0),local_replies:AtomicUsize::new(0),host, home, clients:None, sealed: AtomicBool::new(false), mailbox: spin::Mutex::new(Mailbox::new()?),
            retirement: spin::Mutex::new(Retirement { slots: alloc::vec::Vec::new(), error: None }),
            locks: spin::Mutex::new(Default::default()),
            has_locks: AtomicBool::new(false),
            completion:None,
            writeback: WaitToken::new().map_err(|_| Error::State)?,
            requests: WaitToken::new().map_err(|_| Error::State)?,
            reply_lanes,
            reply_lane_waiters: core::array::from_fn(|_| AtomicUsize::new(0)),
            owner_wait_state: AtomicU8::new(OWNER_ACTIVE),
            capacity: WaitToken::new().map_err(|_| Error::State)?, capacity_waiters: AtomicUsize::new(0),
            pending_close_count: AtomicUsize::new(0),
            local_outstanding: AtomicUsize::new(0),
            request_epoch: AtomicU64::new(0), reply_epoch: AtomicU64::new(0),
            waits: AtomicUsize::new(0), wakes: AtomicUsize::new(0) })
    }
    #[inline]
    pub(crate) fn request_epoch(&self) -> u64 { self.request_epoch.load(Ordering::Acquire) }
    #[inline]
    pub(crate) fn has_local_outstanding(&self) -> bool { self.local_outstanding.load(Ordering::Acquire) != 0 }
    pub(crate) fn mount_id(&self) -> u64 { self.mount_id }
    pub(crate) fn host(&self) -> &'a BootstrapHost { self.host }
    pub(crate) fn is_open_for(&self, thread: &dyn Thread) -> bool {
        !self.sealed.load(Ordering::Acquire) && self.admits(thread)
    }
    fn wake_capacity(&self, thread: &dyn Thread) {
        if self.capacity_waiters.load(Ordering::Acquire) != 0 {
            self.wakes.fetch_add(thread.wake(&self.capacity, true), Ordering::Relaxed);
        }
    }
    pub(super) fn set_local_progress(&self,owner:&'a dyn LocalProgress){self.local_progress.call_once(||crate::ext4_local::HomeProgress::new(owner));}
    pub(crate) fn local_counts(&self)->(usize,usize){(self.local_steps.load(Ordering::Relaxed),self.local_replies.load(Ordering::Relaxed))}
    /// Configure before publication. All clients must resolve their own CPU in
    /// the same scheduler registry as the fixed device owner.
    pub fn share(&mut self,clients:&'static crate::personality_backend::NativeSchedulerAccess)->Result<(),Error>{
        if clients.current().map(|s|s.scheduler_id()).ok()!=Some(self.home){return Err(Error::State)}
        self.clients=match clients {aluminos_scheduler::home::Access::Homes(homes)=>Some(*homes),aluminos_scheduler::home::Access::Local(_)=>None};Ok(())
    }
    fn admits(&self,thread:&dyn Thread)->bool{
        match self.clients {
            Some(access)=>crate::arch::runtime::with_local_interrupts_masked(|| {
                access.current().map(|s|s.scheduler_id()).ok()==Some(thread.scheduler_id())
            }),
            None=>thread.scheduler_id()==self.home,
        }
    }
    #[inline]
    fn close_backpressure(&self, mailbox: &Mailbox) -> bool {
        self.pending_close_count.load(Ordering::Acquire) >= 512
            && mailbox.outstanding() >= aluminos_ext4::owner::MAX_REQUESTS.saturating_sub(16)
    }
    /// Admission errors have no effect. Once admitted, wait for the terminal
    /// result: a timeout must not silently discard a possibly committed write.
    #[track_caller]
    pub fn call(&self, thread: &dyn Thread, request: Request) -> Result<SessionEvent, Error> {
        self.call_with_meta(thread, request).0
    }
    #[track_caller]
    pub fn call_with_meta(&self, thread: &dyn Thread, request: Request) -> (Result<SessionEvent, Error>, aluminos_ext4::ReplyMeta) {
        let _trace = crate::browser_guest::wait_tracing::enter_wait(
            "ext4", thread.id().get(), core::panic::Location::caller(),
        );
        let (reply, meta) = self.submit_with_meta(thread, request);
        if matches!(reply, Ok(SessionEvent::Unlinked { .. } | SessionEvent::Renamed { .. })) {
            if let Some((inode, generation)) = meta.last_unlinked {
                let _mask = Mask::new(self.host);
                let key = crate::file_cache::InodeKey::new(self.mount_id, inode);
                crate::file_cache::mark_unlinked_if_gen(key, generation);
                if crate::file_cache::is_unlinked(key) || crate::file_cache::known_logical_size(key).is_none() {
                    crate::ext4_service::last_unlinked(self.mount_id, inode, generation);
                }
            }
        }
        (reply, meta)
    }

    fn submit_with_meta(&self, thread: &dyn Thread, mut request: Request) -> (Result<SessionEvent, Error>, aluminos_ext4::ReplyMeta) {
        let _pin = aluminos_scheduler::MigrationGuard::new(thread);
        let is_local = thread.scheduler_id() == self.home;
        struct LocalGuard<'c>(&'c AtomicUsize, bool);
        impl Drop for LocalGuard<'_> {
            fn drop(&mut self) {
                if self.1 {
                    self.0.fetch_sub(1, Ordering::AcqRel);
                }
            }
        }
        if is_local {
            self.local_outstanding.fetch_add(1, Ordering::AcqRel);
        }
        let _local_guard = LocalGuard(&self.local_outstanding, is_local);
        let mut observation=MetadataObservation::new(self.host,&request,is_local);
        let ticket = loop {
            let outcome = {
                let _mask = Mask::new(self.host);
                if !self.admits(thread) { drop(request); return (Err(Error::State), Default::default()) }
                let mut mailbox=self.mailbox.lock();
                if self.sealed.load(Ordering::Acquire){drop(mailbox);drop(request);return (Err(Error::State), Default::default())}
                if self.close_backpressure(&mailbox) {
                    Err(request)
                } else {
                    match mailbox.submit(request) {
                        Ok(ticket) => Ok(ticket),
                        Err((Error::Io(aluminos_block::Error::Resources), req))
                            if mailbox.temporarily_full(&req) => Err(req),
                        Err((error, req)) => { drop(mailbox); drop(req); return (Err(error), Default::default()) }
                    }
                }
            };
            match outcome {
                Ok(ticket) => break ticket,
                Err(req) => {
                    request = req;
                    struct CapacityWait<'c>(&'c AtomicUsize);
                    impl Drop for CapacityWait<'_> {
                        fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); }
                    }
                    self.capacity_waiters.fetch_add(1, Ordering::AcqRel);
                    let _guard = CapacityWait(&self.capacity_waiters);
                    self.notify_owner(thread);
                    self.waits.fetch_add(1, Ordering::Relaxed);
                    thread.wait(&self.capacity, None, &mut || {
                        let mb = self.mailbox.lock();
                        if self.sealed.load(Ordering::Acquire) { return false; }
                        mb.temporarily_full(&request) || self.close_backpressure(&mb)
                    });
                }
            }
        };
        if let Some(observation)=&observation{observation.edge(84);}
        let mut completed=false;
        if let Some(owner)=self.local_progress.get(){
            let mut ticket_error = None;
            completed=aluminos_ext4::service_progress::inline_ready(thread.scheduler_id()==self.home,
                || {
                    let _mask = Mask::new(self.host);
                    match self.mailbox.lock().ready(ticket) {
                        Ok(ready) => ready,
                        Err(error) => { ticket_error = Some(error); true }
                    }
                },
                ||{let progressed=owner.ready_step(thread);if progressed{self.local_steps.fetch_add(1,Ordering::Relaxed);}progressed});
            if let Some(error) = ticket_error { return (Err(error), Default::default()); }
            if completed{self.local_replies.fetch_add(1,Ordering::Relaxed);}
            if completed{if let Some(observation)=&mut observation{observation.completion=2;}}
        }
        if let Some(observation)=&observation{observation.edge(85);}
        // Waking first can preempt this caller and perform the entire request
        // on the service task before inline progress even gets a chance.
        let mut seen_reply_epoch = self.reply_epoch.load(Ordering::Acquire);
        if !completed{self.notify_owner(thread);}
        let remote_client = thread.scheduler_id() != self.home;
        let spin_deadline = if remote_client && !completed {
            self.host.now_ns().saturating_add(40_000)
        } else {
            0
        };
        loop {
            let taken = {
                let _mask = Mask::new(self.host);
                match self.mailbox.lock().take_with_meta(ticket) {
                    Ok(v) => v,
                    Err(e) => return (Err(e), Default::default()),
                }
            };
            if let Some((result, meta)) = taken {
                self.wake_capacity(thread);
                // Take the reply before testing quiescence: our own completed
                // ticket is no longer outstanding. Other clients notify on
                // admission; background reads/deferred closes still need the
                // owner task even when this caller needed no handoff.
                if completed&&!self.local_progress.get().is_some_and(|owner|owner.quiescent(thread)){
                    self.notify_owner(thread);
                }
                if let Some(observation)=&mut observation{if observation.completion==0{observation.completion=1;}}
                return (result, meta)
            }
            if spin_deadline != 0 && self.host.now_ns() < spin_deadline {
                // Lock-free bounded adaptive spin on remote CPUs so fast in-RAM
                // metadata/cache RPCs avoid an MWAIT C-state exit round-trip.
                let mut now_epoch = self.reply_epoch.load(Ordering::Acquire);
                while now_epoch == seen_reply_epoch && self.host.now_ns() < spin_deadline {
                    core::hint::spin_loop();
                    now_epoch = self.reply_epoch.load(Ordering::Acquire);
                }
                if now_epoch != seen_reply_epoch {
                    seen_reply_epoch = now_epoch;
                    continue;
                }
            }
            self.waits.fetch_add(1, Ordering::Relaxed);
            // wait() masks compare+registration. Never consume a result in the
            // predicate; an early publication makes the condition false.
            // An invalid ticket must also leave the wait; take() reports its error.
            let lane = ticket.lane_hint();
            self.reply_lane_waiters[lane].fetch_add(1, Ordering::SeqCst);
            thread.wait(&self.reply_lanes[lane], None, &mut || matches!(self.mailbox.lock().ready(ticket), Ok(false)));
            self.reply_lane_waiters[lane].fetch_sub(1, Ordering::Release);
            seen_reply_epoch = self.reply_epoch.load(Ordering::Acquire);
        }
    }
    /// Sole device owner calls this outside all filesystem locks.
    pub fn step<D: BlockDevice>(&self, thread: &dyn Thread, worker: &mut Worker<D>) -> bool {
        self.admit_requests(thread, worker);
        const INNER_READY_STEPS: usize = 32;
        for step in 0..INNER_READY_STEPS {
            if self.poll_owner(thread, worker) {
                return true;
            }
            if step + 1 < INNER_READY_STEPS {
                let ready = {
                    let _mask = Mask::new(self.host);
                    worker.prepare_progress() == Ok(aluminos_ext4::ProgressState::Ready)
                };
                if !ready {
                    break;
                }
            }
        }
        false
    }
    pub(super) fn ready_step<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>)->bool {
        self.admit_requests(thread,worker);
        if worker.prepare_progress()!=Ok(aluminos_ext4::ProgressState::Ready){return false}
        self.poll_owner(thread,worker);
        true
    }
    fn admit_requests<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>){
        assert_eq!(thread.scheduler_id(),self.home);
        // Lock order is retirement then mailbox, never the reverse. Queue
        // pressure leaves Closing reserved; no close operation can be lost.
        // Drain all pending closes that fit so rapid open/close bursts never
        // exhaust MAX_OPEN_FILES while new opens overtake deferred closes.
        {
            let _mask = Mask::new(self.host);
            let mut retirement = self.retirement.lock();
            let mut mailbox = self.mailbox.lock();
            for slot in retirement.slots.iter_mut() {
                if let Lease::Closing(file) = *slot {
                    match mailbox.submit(Request::Close(file)) {
                        Ok(ticket) => {
                            *slot = Lease::Submitted(file, ticket);
                            self.pending_close_count.fetch_sub(1, Ordering::AcqRel);
                        }
                        Err(_) => break,
                    }
                }
            }
        }
        // Admit a bounded prefix before polling so independent readers can
        // reach the device together instead of paying one scheduler turn each.
        // FIFO/barrier decisions stay in the owner, outside the mailbox lock.
        for _ in 0..aluminos_ext4::MAX_PARALLEL_READS {
            let submission = { let _mask = Mask::new(self.host); self.mailbox.lock().dispatch() };
            let Some(submission)=submission else{break};
            let _mask = Mask::new(self.host);
            if worker.accept(submission).is_err() { crate::component_runtime::fatal("ext4 worker admission"); }
        }
    }
    fn poll_owner<D:BlockDevice>(&self,thread:&dyn Thread,worker:&mut Worker<D>)->bool {
        let reply = {
            let _mask = Mask::new(self.host);
            // No mailbox guard is held by this owner. A remote client may
            // legitimately hold it concurrently while preparing another call.
            worker.poll()
        };
        if let Some(reply) = reply {
            let ticket = reply.ticket();
            let mut freed_capacity = false;
            {
                let _mask = Mask::new(self.host);
                let mut retirement = self.retirement.lock();
                let mut mailbox = self.mailbox.lock();
                if mailbox.publish(reply).is_err() { crate::component_runtime::fatal("ext4 reply identity"); }
                if let Some(index) = retirement.slots.iter().position(|s| matches!(s, Lease::Submitted(_, id) if *id == ticket)) {
                    let Lease::Submitted(file, _) = retirement.slots[index] else { unreachable!() };
                    let error = match mailbox.take(ticket) {
                        Ok(Some(Ok(SessionEvent::Closed(actual)))) if actual == file => None,
                        Err(error) | Ok(Some(Err(error))) => Some(error),
                        _ => Some(Error::Corrupt),
                    };
                    freed_capacity = true;
                    if retirement.error.is_none() { retirement.error = error; }
                    retirement.slots[index] = Lease::Vacant;
                }
            }
            self.reply_epoch.fetch_add(1, Ordering::SeqCst);
            let lane = ticket.lane_hint();
            if self.reply_lane_waiters[lane].load(Ordering::SeqCst) != 0 {
                self.wakes.fetch_add(thread.wake(&self.reply_lanes[lane], true), Ordering::Relaxed);
            }
            if freed_capacity { self.wake_capacity(thread); }
            return true
        }
        false
    }
    fn pending_closes(&self) -> bool { self.retirement.lock().slots.iter().any(|s| matches!(s, Lease::Closing(_) | Lease::Submitted(..))) }
    fn drain_pending_closes(&self, thread: &dyn Thread) {
        let deadline = self.host.now_ns().saturating_add(500_000_000);
        while self.host.now_ns() < deadline {
            let busy = {
                let _mask = Mask::new(self.host);
                self.pending_closes()
            };
            if !busy {
                break;
            }
            self.notify_owner(thread);
            thread.yield_now();
        }
    }
    pub fn idle(&self) -> bool { let _mask = Mask::new(self.host); !self.pending_closes() && self.mailbox.lock().outstanding() == 0 }
    /// The owner task is exiting permanently. Stop admission under the
    /// mailbox lock before releasing any parked clients on other CPUs.
    pub(super) fn owner_failed(&self, thread: &dyn Thread, error: Error) {
        {
            let _mask = Mask::new(self.host);
            let mut retirement = self.retirement.lock();
            let _mailbox = self.mailbox.lock();
            self.sealed.store(true, Ordering::Release);
            retirement.error.get_or_insert(error);
        }
        loop {
            let _mask = Mask::new(self.host);
            let failed = self.mailbox.lock().fail_next(error);
            if failed.is_none() { break; }
        }
        {
            let _mask = Mask::new(self.host);
            let mut retirement = self.retirement.lock();
            let mut mailbox = self.mailbox.lock();
            for slot in &mut retirement.slots {
                if let Lease::Submitted(_, ticket) = *slot {
                    let _ = mailbox.take(ticket);
                }
                if matches!(slot, Lease::Closing(_) | Lease::Submitted(..)) {
                    *slot = Lease::Vacant;
                }
            }
            self.pending_close_count.store(0, Ordering::Release);
        }
        self.reply_epoch.fetch_add(1, Ordering::SeqCst);
        for lane in &self.reply_lanes { thread.wake(lane, true); }
        thread.wake(&self.capacity, true);
        self.writeback_done(thread);
    }

    /// Permanently close admission before the caller joins the device owner.
    /// Idle alone is insufficient: a live file can submit more I/O or queue a
    /// deferred close. Failure leaves admission open and ownership unchanged.
    /// The fixed-home caller cannot switch during this bounded transaction.
    pub fn seal(&self,thread:&dyn Thread)->Result<(),Error>{
        if thread.scheduler_id()!=self.home{return Err(Error::State)}
        {
            let _mask=Mask::new(self.host);
            let retirement=self.retirement.lock();
            let mailbox=self.mailbox.lock();
            let locks=self.locks.lock();
            if retirement.slots.iter().any(|slot| !matches!(slot, Lease::Vacant))||mailbox.outstanding()!=0||locks.entries().next().is_some(){return Err(Error::State)}
            if let Some(error)=retirement.error{return Err(error)}
            self.sealed.store(true,Ordering::Release);
        }
        self.wake_capacity(thread);
        Ok(())
    }
    pub fn retirement_status(&self) -> (usize, Option<Error>) {
        let _mask = Mask::new(self.host); let retirement = self.retirement.lock();
        (retirement.slots.iter().filter(|slot| !matches!(slot, Lease::Vacant)).count(), retirement.error)
    }
    pub fn open_owned_kind<'c>(&'c self, thread: &'c dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,kind,follow,None))
    }
    pub fn open_owned_options<'c>(&'c self, thread: &'c dyn Thread, path: &str, directory: bool, follow: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow,None))
    }
    pub fn open_owned<'c>(&'c self, thread: &'c dyn Thread, path: &str, directory: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_authorized(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},true,None))
    }
    pub fn open_owned_relative<'c>(&'c self, thread: &'c dyn Thread, parent: FileId, path: &str, directory: bool) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_relative_authorized(thread,parent,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},true,None))
    }
    pub(crate) fn open_lazy_readonly<'c>(
        &'c self,
        thread: &'c dyn Thread,
        path: &str,
        follow: bool,
        access: aluminos_ext4::OpenAccess,
        opened_metadata: Metadata,
        ns_gen: u64,
        ic_epoch: u64,
    ) -> Result<File<'c, 'a>, Error> {
        if !self.admits(thread) || self.sealed.load(Ordering::Acquire) {
            return Err(Error::State);
        }
        let owned_path = if path.len() <= LAZY_INLINE_PATH_MAX {
            let mut buf = [0u8; LAZY_INLINE_PATH_MAX];
            buf[..path.len()].copy_from_slice(path.as_bytes());
            LazyPath::Inline { buf, len: path.len() as u8 }
        } else {
            let _mask = Mask::new(self.host);
            let mut s = alloc::string::String::new();
            s.try_reserve_exact(path.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            s.push_str(path);
            LazyPath::Heap(s)
        };
        Ok(File {
            channel: self,
            thread,
            slot: core::cell::Cell::new(usize::MAX),
            id: core::cell::Cell::new(None),
            opened_metadata,
            traversed_symlink: false,
            lazy: Some(LazyOpen::ReadOnlyPath {
                path: owned_path,
                follow,
                access,
                ns_gen,
                ic_epoch,
            }),
        })
    }
    /// Open an already-authorized regular inode directly by inode number,
    /// skipping path traversal on `ext4_owner`. Callers must verify inode
    /// generation, DAC mode/uid/gid, and link count before publishing.
    pub(crate) fn open_inode_owned<'c>(
        &'c self,
        thread: &'c dyn Thread,
        inode: u32,
    ) -> Result<File<'c, 'a>, Error> {
        self.own_open(thread, || self.open_inode_raw(thread, inode))
    }
    /// Construct a zero-IPC virtual file or directory handle backed by the VFS
    /// write-back namespace cache and `file_cache`. Materializes on demand only
    /// if an operation requires an on-disk `FileId`.
    pub(crate) fn open_lazy_virtual<'c>(
        &'c self,
        thread: &'c dyn Thread,
        opened_metadata: Metadata,
    ) -> Result<File<'c, 'a>, Error> {
        if !self.admits(thread) || self.sealed.load(Ordering::Acquire) {
            return Err(Error::State);
        }
        Ok(File {
            channel: self,
            thread,
            slot: core::cell::Cell::new(usize::MAX),
            id: core::cell::Cell::new(None),
            opened_metadata,
            traversed_symlink: false,
            lazy: Some(LazyOpen::Virtual {
                vino: opened_metadata.inode,
            }),
        })
    }
    fn open_inode_raw(&self, thread: &dyn Thread, inode: u32) -> Result<(FileId, Metadata), Error> {
        let result = self.call(thread, Request::OpenInode(inode));
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Opened(file, stat) => Ok((file, stat)),
            _ => Err(Error::Corrupt),
        }
    }
    fn execute_materialize_step(
        &self,
        thread: &dyn Thread,
        step: &crate::vfs_cache::MaterializeStep,
    ) -> Result<u32, Error> {
        let claim = match crate::ext4_service::MaterializeClaim::new(step) {
            Ok(claim) => claim,
            Err(err) => {
                let _mask = Mask::new(self.host);
                crate::vfs_cache::abort_materializing(self.mount_id, step.vino);
                return Err(err);
            }
        };
        let generation = next_materialize_generation();
        let created = (|| {
            let name_str = core::str::from_utf8(step.name.as_bytes()).map_err(|_| Error::Unsupported)?;
            let opts = materialize_step_create_options(step, generation);
            let parent = self.own_open(thread, || self.open_inode_raw(thread, step.parent_real_ino))?;
            let res = parent.create(name_str, opts);
            drop(parent);
            res
        })();
        match created {
            Ok(real_ino) => {
                let real_meta = materialize_step_metadata(step, real_ino, generation);
                let _mask = Mask::new(self.host);
                let old_key = crate::file_cache::InodeKey::new(self.mount_id, step.vino);
                let new_key = crate::file_cache::InodeKey::new(self.mount_id, real_ino);
                crate::file_cache::rekey_inode(old_key, new_key, generation);
                claim.complete(real_ino, generation)?;
                let fc_gen = if step.kind == crate::vfs_cache::EntryKind::Regular {
                    crate::file_cache::inode_generation(new_key)
                } else {
                    0
                };
                crate::vfs_cache::commit_materialized(self.mount_id, step.vino, real_meta, fc_gen);
                Ok(real_ino)
            }
            Err(err) => {
                drop(claim);
                let _mask = Mask::new(self.host);
                crate::vfs_cache::abort_materializing(self.mount_id, step.vino);
                Err(err)
            }
        }
    }
    /// Materialize `target_vino` and any unmaterialized ancestor directories
    /// top-down into ext4, returning the resulting real on-disk inode number.
    pub(crate) fn materialize_virtual_inode(
        &self,
        thread: &dyn Thread,
        target_vino: u32,
    ) -> Result<u32, Error> {
        if !crate::file_cache::is_virtual_inode(target_vino) {
            return Ok(target_vino);
        }
        loop {
            let target = {
                let _mask = Mask::new(self.host);
                crate::vfs_cache::begin_materialize_step_for_target(self.mount_id, target_vino)
            };
            match target {
                crate::vfs_cache::MaterializeTarget::AlreadyMaterialized(real_ino) => {
                    return Ok(real_ino);
                }
                crate::vfs_cache::MaterializeTarget::UnlinkedOrMissing => {
                    return crate::ext4_service::pinned_redirect(self.mount_id, target_vino)
                        .ok_or(Error::NotFound);
                }
                crate::vfs_cache::MaterializeTarget::BusyWait => {
                    thread.yield_now();
                }
                crate::vfs_cache::MaterializeTarget::Step(step) => {
                    let real_ino = self.execute_materialize_step(thread, &step)?;
                    if step.vino == target_vino {
                        return Ok(real_ino);
                    }
                }
            }
        }
    }
    /// Materialize all pending virtual nodes on this mount (used only as a
    /// rare fallback when a path uses `..` or symlinks while virtual nodes exist).
    pub(crate) fn materialize_all_pending(&self, thread: &dyn Thread) -> Result<(), Error> {
        loop {
            let step_opt = {
                let _mask = Mask::new(self.host);
                crate::vfs_cache::begin_next_eligible_materialize_step(self.mount_id, 0, 0, true)
            };
            match step_opt {
                Some(step) => {
                    self.execute_materialize_step(thread, &step)?;
                }
                None => {
                    let still_has = {
                        let _mask = Mask::new(self.host);
                        crate::vfs_cache::has_linked_pending_nodes(Some(self.mount_id))
                    };
                    if still_has {
                        thread.yield_now();
                    } else {
                        return Ok(());
                    }
                }
            }
        }
    }
    fn own_open_slot(
        &self,
        thread: &dyn Thread,
        open: impl FnOnce() -> Result<(FileId, Metadata), Error>,
    ) -> Result<(usize, FileId, Metadata), Error> {
        if !self.admits(thread) { return Err(Error::State) }
        let slot = {
            let _mask = Mask::new(self.host); let mut retirement = self.retirement.lock();
            if self.sealed.load(Ordering::Acquire){return Err(Error::State)}
            if let Some(error) = retirement.error { return Err(error) }
            if let Some(index) = retirement.slots.iter().position(|slot| matches!(slot, Lease::Vacant)) {
                retirement.slots[index] = Lease::Reserved;
                index
            } else {
                retirement.slots.try_reserve(1).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                let index = retirement.slots.len();
                retirement.slots.push(Lease::Reserved);
                index
            }
        };
        let result = open();
        let _mask = Mask::new(self.host);
        let mut retirement = self.retirement.lock();
        match result {
            Ok((id,opened_metadata)) => { retirement.slots[slot] = Lease::Live(id); Ok((slot, id, opened_metadata)) },
            Err(error) => { retirement.slots[slot] = Lease::Vacant; Err(error) },
        }
    }
    fn own_open<'c>(&'c self, thread: &'c dyn Thread, open: impl FnOnce() -> Result<(FileId,Metadata), Error>) -> Result<File<'c, 'a>, Error> {
        let (slot, id, opened_metadata) = self.own_open_slot(thread, open)?;
        Ok(File {
            channel: self,
            thread,
            slot: core::cell::Cell::new(slot),
            id: core::cell::Cell::new(Some(id)),
            opened_metadata,
            traversed_symlink: false,
            lazy: None,
        })
    }
    fn own_open_with_symlink<'c>(
        &'c self,
        thread: &'c dyn Thread,
        open: impl FnOnce() -> Result<(FileId, Metadata, bool), Error>,
    ) -> Result<File<'c, 'a>, Error> {
        let mut sym = false;
        let (slot, id, opened_metadata) = self.own_open_slot(thread, || {
            let (fid, meta, traversed) = open()?;
            sym = traversed;
            Ok((fid, meta))
        })?;
        Ok(File {
            channel: self,
            thread,
            slot: core::cell::Cell::new(slot),
            id: core::cell::Cell::new(Some(id)),
            opened_metadata,
            traversed_symlink: sym,
            lazy: None,
        })
    }
    pub fn wait_for_work_until(&self, thread: &dyn Thread, deadline: Option<u64>, stopping: &mut dyn FnMut() -> bool) {
        assert_eq!(thread.scheduler_id(),self.home);
        self.owner_wait_state.store(OWNER_PARKED_REQUESTS, Ordering::SeqCst);
        thread.wait(&self.requests, deadline, &mut || !stopping() && !self.pending_closes() && self.mailbox.lock().outstanding() == 0);
        self.owner_wait_state.store(OWNER_ACTIVE, Ordering::Release);
    }
    #[inline]
    pub(crate) fn mark_owner_parked_event(&self) {
        self.owner_wait_state.store(OWNER_PARKED_EVENT, Ordering::SeqCst);
    }
    #[inline]
    pub(crate) fn mark_owner_active(&self) {
        self.owner_wait_state.store(OWNER_ACTIVE, Ordering::Release);
    }
    pub(crate) fn set_completion_event(&mut self,event:alloc::sync::Arc<crate::completion_event::Event>){self.completion=Some(event);}
    pub(crate) fn completion_event(&self)->Option<&alloc::sync::Arc<crate::completion_event::Event>>{self.completion.as_ref()}
    pub fn notify_owner(&self, thread: &dyn Thread) {
        assert!(self.admits(thread));
        self.request_epoch.fetch_add(1, Ordering::SeqCst);
        match self.owner_wait_state.load(Ordering::SeqCst) {
            OWNER_PARKED_REQUESTS => {
                let _ = self.owner_wait_state.compare_exchange(
                    OWNER_PARKED_REQUESTS,
                    OWNER_ACTIVE,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                thread.wake(&self.requests, false);
            }
            OWNER_PARKED_EVENT => {
                let _ = self.owner_wait_state.compare_exchange(
                    OWNER_PARKED_EVENT,
                    OWNER_ACTIVE,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
                if let Some(event) = &self.completion {
                    event.notify();
                }
            }
            _ => {}
        }
    }
    pub(crate) fn writeback_done(&self, thread: &dyn Thread) {
        thread.wake(&self.writeback, true);
    }

    pub fn wait_counts(&self) -> (usize, usize) { (self.waits.load(Ordering::Relaxed), self.wakes.load(Ordering::Relaxed)) }

    pub fn open(&self, thread: &dyn Thread, path: &str, directory: bool) -> Result<FileId, Error> { self.open_options(thread, path, directory, true) }
    pub fn open_options(&self, thread: &dyn Thread, path: &str, directory: bool, follow: bool) -> Result<FileId, Error> { self.open_kind(thread,path,if directory{aluminos_ext4::OpenKind::Directory}else{aluminos_ext4::OpenKind::Regular},follow) }
    pub fn open_owned_checked<'c>(&'c self,thread:&'c dyn Thread,path:&str,kind:aluminos_ext4::OpenKind,follow:bool,access:aluminos_ext4::OpenAccess)->Result<File<'c,'a>,Error>{
        self.own_open_with_symlink(thread,||self.open_authorized_meta(thread,path,kind,follow,Some(access)))
    }
    pub fn open_or_create_path_checked<'c>(
        &'c self,
        thread: &'c dyn Thread,
        parent: &str,
        name: &str,
        create: Result<aluminos_ext4::CreateOptions, Error>,
        access: aluminos_ext4::OpenAccess,
        follow: bool,
    ) -> Result<File<'c, 'a>, Error> {
        if parent.len() > 4096 {
            return Err(Error::Unsupported);
        }
        self.own_open(thread, || {
            let request = {
                let _mask = Mask::new(self.host);
                let mut owned_parent = String::new();
                owned_parent
                    .try_reserve_exact(parent.len())
                    .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                owned_parent.push_str(parent);
                Request::OpenOrCreatePathChecked {
                    parent: owned_parent,
                    name: entry_name(name)?,
                    create,
                    access,
                    follow,
                }
            };
            let result = self.call(thread, request);
            let _mask = Mask::new(self.host);
            match result? {
                SessionEvent::Opened(file, stat) => Ok((file, stat)),
                _ => Err(Error::Corrupt),
            }
        })
    }
    pub fn create_directory_path_checked(
        &self,
        thread: &dyn Thread,
        parent: &str,
        name: &str,
        options: aluminos_ext4::CreateOptions,
        access: aluminos_ext4::OpenAccess,
    ) -> Result<u32, Error> {
        if parent.len() > 4096 {
            return Err(Error::Unsupported);
        }
        let request = {
            let _mask = Mask::new(self.host);
            let mut owned_parent = String::new();
            owned_parent
                .try_reserve_exact(parent.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned_parent.push_str(parent);
            Request::CreatePathChecked {
                parent: owned_parent,
                name: entry_name(name)?,
                options,
                access,
            }
        };
        let result = self.call(thread, request);
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Created { inode, .. } => Ok(inode),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn remove_path_checked(
        &self,
        thread: &dyn Thread,
        parent: &str,
        name: &str,
        directory_entry: bool,
        seconds: u64,
        nanos: u32,
        access: aluminos_ext4::OpenAccess,
    ) -> Result<u32, Error> {
        if parent.len() > 4096 {
            return Err(Error::Unsupported);
        }
        if directory_entry {
            self.drain_pending_closes(thread);
        }
        let request = {
            let _mask = Mask::new(self.host);
            let mut owned_parent = String::new();
            owned_parent
                .try_reserve_exact(parent.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned_parent.push_str(parent);
            Request::RemovePathChecked {
                parent: owned_parent,
                name: entry_name(name)?,
                directory_entry,
                seconds,
                nanos,
                access,
            }
        };
        let (result, meta) = self.call_with_meta(thread, request);
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Unlinked { .. } => Ok(meta.inodes[0]),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn open_kind(&self, thread: &dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool) -> Result<FileId, Error> {
        self.open_authorized(thread,path,kind,follow,None).map(|(id,_)|id)
    }
    fn open_authorized(&self, thread: &dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool, access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata), Error> {
        self.open_authorized_meta(thread, path, kind, follow, access).map(|(id, stat, _)| (id, stat))
    }
    fn open_authorized_meta(&self, thread: &dyn Thread, path: &str, kind: aluminos_ext4::OpenKind, follow: bool, access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata,bool), Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let request=match access{Some(access)=>Request::OpenChecked{path,kind,follow,access},None=>Request::Open{path,kind,follow}};
        let (result, meta) = self.call_with_meta(thread, request);
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Opened(file,stat) => Ok((file,stat,meta.traversed_symlink)), _ => Err(Error::Corrupt) }
    }
    fn open_relative_authorized(&self, thread: &dyn Thread, parent: FileId, path: &str, kind: aluminos_ext4::OpenKind, follow: bool,access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata), Error> {
        self.open_relative_authorized_meta(thread, parent, path, kind, follow, access).map(|(id, stat, _)| (id, stat))
    }
    fn open_relative_authorized_meta(&self, thread: &dyn Thread, parent: FileId, path: &str, kind: aluminos_ext4::OpenKind, follow: bool,access:Option<aluminos_ext4::OpenAccess>) -> Result<(FileId,Metadata,bool), Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let request=match access{Some(access)=>Request::OpenRelativeChecked{parent,path,kind,follow,access},None=>Request::OpenRelative{parent,path,kind,follow}};
        let (result, meta) = self.call_with_meta(thread, request);
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Opened(file,stat) => Ok((file,stat,meta.traversed_symlink)), _ => Err(Error::Corrupt) }
    }
    pub fn read_at(&self, thread: &dyn Thread, file: FileId, offset: u64, output: &mut [u8]) -> Result<usize, Error> {
        // One bounded transfer; native callers may retry a short read. An empty
        // read still validates its handle through the owner.
        let observation = read_observation();
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 80, offset, id, output.len().min(aluminos_ext4::MAX_READ_BYTES) as u64); }
        let result = self.call(thread, Request::Read { file, offset, length: output.len().min(aluminos_ext4::MAX_READ_BYTES) });
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 81, offset, id, 0); }
        let result = match result {
            Ok(SessionEvent::Read(bytes)) if bytes.len() <= output.len() => {
                let len = bytes.len();
                output[..len].copy_from_slice(&bytes);
                let _mask = Mask::new(self.host);
                drop(bytes);
                READ_BYTES.fetch_add(len as u64, Ordering::Relaxed);
                Ok(len)
            }
            Err(error) => Err(error),
            _ => Err(Error::Corrupt),
        };
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 82, offset, id, u64::from(result.is_ok())); }
        result
    }
    pub fn read_at_owned(&self, thread: &dyn Thread, file: FileId, offset: u64, length: usize) -> Result<aluminos_block::ReadBuffer, Error> {
        let bounded = length.min(aluminos_ext4::MAX_READ_BYTES);
        let observation = read_observation();
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 80, offset, id, bounded as u64); }
        let result = self.call(thread, Request::Read { file, offset, length: bounded });
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 81, offset, id, 0); }
        let result = match result {
            Ok(SessionEvent::Read(bytes)) if bytes.len() <= bounded => {
                READ_BYTES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                Ok(bytes)
            }
            Err(error) => Err(error),
            _ => Err(Error::Corrupt),
        };
        if let Some(id) = observation { crate::ux_trace::record(self.host.now_ns(), 82, offset, id, u64::from(result.is_ok())); }
        result
    }

    pub fn overwrite(&self, thread: &dyn Thread, file: FileId, offset: u64, input: &[u8], seconds: u64, nanos: u32) -> Result<usize, Error> {
        self.write(thread, file, Some(offset), input, seconds, nanos).map(|(bytes, _)| bytes)
    }
    pub fn write(&self, thread: &dyn Thread, file: FileId, offset: Option<u64>, input: &[u8], seconds: u64, nanos: u32) -> Result<(usize, u64), Error> {
        if input.len() > aluminos_ext4::MAX_WRITE_BYTES { return Err(Error::Unsupported) }
        let bytes = { let _mask = Mask::new(self.host); let mut bytes = Vec::new();
            bytes.try_reserve_exact(input.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            bytes.extend_from_slice(input); bytes };
        let result = self.call(thread, Request::Write { file, offset, bytes, seconds, nanos });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Written { file: actual, bytes, next } if actual == file && bytes == input.len() => { WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed); Ok((bytes, next)) }, _ => Err(Error::Corrupt) }
    }
    pub fn write_batch(
        &self,
        thread: &dyn Thread,
        file: FileId,
        runs: &[(u64, crate::file_cache::FolioBytes)],
        min_size: Option<u64>,
        seconds: u64,
        nanos: u32,
    ) -> Result<usize, Error> {
        if runs.is_empty() {
            return Err(Error::Unsupported);
        }
        let mut total = 0usize;
        for (_, buf) in runs {
            if buf.is_empty() {
                return Err(Error::Unsupported);
            }
            total = total.checked_add(buf.len()).ok_or(Error::Unsupported)?;
            if total > aluminos_ext4::MAX_WRITE_BYTES {
                return Err(Error::Unsupported);
            }
        }
        let request = {
            let _mask = Mask::new(self.host);
            let mut owned_runs = Vec::new();
            owned_runs
                .try_reserve_exact(runs.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            for (offset, buf) in runs {
                owned_runs.push(aluminos_ext4::owner::WriteRun {
                    offset: *offset,
                    bytes: crate::folio_pool::folio_bytes_to_write_bytes(buf),
                });
            }
            let mut entries = Vec::new();
            entries
                .try_reserve_exact(1)
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            entries.push(aluminos_ext4::owner::WriteBatchEntry {
                file,
                runs: owned_runs,
                min_size,
            });
            Request::WriteBatch {
                entries,
                seconds,
                nanos,
            }
        };
        let result = self.call(thread, request);
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::WrittenBatch { bytes } if bytes == total => Ok(bytes),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn metadata(&self, thread: &dyn Thread, file: FileId) -> Result<Metadata, Error> {
        let result = self.call(thread, Request::Metadata(file));
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Metadata(metadata) => Ok(metadata), _ => Err(Error::Corrupt) }
    }
    /// Metadata queries own no file/retirement slot, including when all slots are occupied.
    pub fn path_metadata_checked(&self,thread:&dyn Thread,parent:Option<FileId>,path:&str,follow:bool,access:aluminos_ext4::OpenAccess)->Result<Metadata,Error>{
        self.path_metadata_checked_meta(thread, parent, path, follow, access)
            .map(|(m, _)| m)
            .map_err(|(e, _)| e)
    }
    pub fn path_metadata_checked_meta(&self,thread:&dyn Thread,parent:Option<FileId>,path:&str,follow:bool,access:aluminos_ext4::OpenAccess)->Result<(Metadata, bool),(Error, bool)>{
        if path.len()>4096{return Err((Error::Unsupported, false))}
        let path={let _mask=Mask::new(self.host);let mut owned=String::new();
            owned.try_reserve_exact(path.len()).map_err(|_|(Error::Io(aluminos_block::Error::Resources), false))?;
            owned.push_str(path);owned};
        let request=match parent{Some(parent)=>Request::RelativeMetadataChecked{parent,path,follow,access},None=>Request::PathMetadataChecked{path,follow,access}};
        let (result, meta)=self.call_with_meta(thread,request);let _mask=Mask::new(self.host);
        match result{
            Ok(SessionEvent::Metadata(metadata))=>Ok((metadata, meta.traversed_symlink)),
            Ok(_)=>Err((Error::Corrupt, meta.traversed_symlink)),
            Err(e)=>Err((e, meta.traversed_symlink)),
        }
    }
    pub fn relative_metadata(&self, thread: &dyn Thread, parent: FileId, path: &str, follow: bool) -> Result<Metadata, Error> {
        if path.len() > 4096 { return Err(Error::Unsupported) }
        let path = { let _mask = Mask::new(self.host); let mut owned = String::new();
            owned.try_reserve_exact(path.len()).map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            owned.push_str(path); owned };
        let result = self.call(thread, Request::RelativeMetadata { parent, path, follow });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Metadata(metadata) => Ok(metadata), _ => Err(Error::Corrupt) }
    }
    pub fn read_directory(&self, thread: &dyn Thread, file: FileId, cursor: Option<DirectoryCursor>) -> Result<DirectoryPage<'a>, Error> {
        let result = self.call(thread, Request::ReadDirectory { file, cursor });
        let _mask = Mask::new(self.host);
        match result? {
            SessionEvent::Directory { file: actual, entries, next } if actual == file && entries.len() <= 32 =>
                Ok(DirectoryPage { host: self.host, entries: Some(entries), next }),
            _ => Err(Error::Corrupt),
        }
    }
    pub fn batch_stat_inodes(
        &self,
        thread: &dyn Thread,
        file: FileId,
        inodes: &[u32],
        access: aluminos_ext4::OpenAccess,
    ) -> Result<Vec<Metadata>, Error> {
        let mut all = {
            let _mask = Mask::new(self.host);
            let mut v = Vec::new();
            v.try_reserve_exact(inodes.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            v
        };
        for chunk in inodes.chunks(aluminos_ext4::MAX_BATCH_STAT_INODES) {
            let owned = {
                let _mask = Mask::new(self.host);
                let mut v = Vec::new();
                v.try_reserve_exact(chunk.len())
                    .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                v.extend_from_slice(chunk);
                v
            };
            let result = self.call(
                thread,
                Request::BatchStatInodes {
                    file,
                    inodes: owned,
                    access: Some(access),
                },
            );
            let _mask = Mask::new(self.host);
            match result? {
                SessionEvent::BatchMetadata(metas) => {
                    all.extend(metas);
                }
                _ => return Err(Error::Corrupt),
            }
        }
        Ok(all)
    }
    pub fn truncate(&self, thread: &dyn Thread, file: FileId, size: u64, seconds: u64, nanos: u32) -> Result<(), Error> {
        let result = self.call(thread, Request::Truncate { file, size, seconds, nanos });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Truncated { file: actual, size: actual_size } if actual == file && actual_size == size => Ok(()), _ => Err(Error::Corrupt) }
    }
    pub fn sync(&self, thread: &dyn Thread, file: FileId, data_only: bool) -> Result<(), Error> {
        let result = self.call(thread, Request::Sync { file, data_only });
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Synced(actual) if actual == file => Ok(()), _ => Err(Error::Corrupt) }
    }
    pub fn close(&self, thread: &dyn Thread, file: FileId) -> Result<(), Error> {
        let result = self.call(thread, Request::Close(file));
        let _mask = Mask::new(self.host);
        match result? { SessionEvent::Closed(actual) if actual == file => Ok(()), _ => Err(Error::Corrupt) }
    }
}

impl Channel<'_> {
    pub(super) fn qualify_close_pressure(&self, thread: &dyn Thread) {
        // This fixture fills every mailbox slot itself. Drain earlier deferred
        // closes first; a pending close legitimately occupies a slot.
        while self.retirement_status().0 != 0 { thread.yield_now(); }
        assert_eq!(self.retirement_status(), (0, None));
        let file = self.open_owned(thread, "/native/soft", false).expect("pressure open");
        let slot = file.slot.get();
        let file_id = file.id.get().expect("live pressure file");
        let mut tickets = [None; aluminos_ext4::owner::MAX_REQUESTS];
        {
            let _mask = Mask::new(self.host);
            let mut mailbox = self.mailbox.lock();
            for ticket in &mut tickets { *ticket = Some(mailbox.submit(Request::Metadata(file_id)).ok().expect("pressure submit")); }
        }
        drop(file); // No allocation, waiting, or free mailbox slot is required.
        thread.yield_now();
        {
            let _mask = Mask::new(self.host);
            assert!(matches!(self.retirement.lock().slots[slot], Lease::Closing(_)));
            assert_eq!(self.mailbox.lock().outstanding(), aluminos_ext4::owner::MAX_REQUESTS);
        }
        for ticket in tickets.into_iter().flatten() {
            loop {
                let result = { let _mask = Mask::new(self.host); self.mailbox.lock().take(ticket).unwrap() };
                if let Some(result) = result { let _mask = Mask::new(self.host); assert!(matches!(result, Ok(SessionEvent::Metadata(_)))); break }
                let lane = ticket.lane_hint();
                self.reply_lane_waiters[lane].fetch_add(1, Ordering::SeqCst);
                thread.wait(&self.reply_lanes[lane], None, &mut || !self.mailbox.lock().ready(ticket).unwrap());
                self.reply_lane_waiters[lane].fetch_sub(1, Ordering::Release);
            }
        }
        // The reserved close must eventually execute after capacity is released.
        while self.retirement_status().0 != 0 { thread.yield_now(); }
        assert_eq!(self.retirement_status(), (0, None));
    }
}
