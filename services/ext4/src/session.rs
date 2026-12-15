#![forbid(unsafe_code)]
//! Single device owner and bounded open-inode table. No lock or I/O wait.
//! Canonical path lookup and explicitly enabled synchronous durable mutations.
//! `Mux<D>` permanently owns the real block device so non-conflicting demand
//! and speculative read lanes execute concurrently alongside an active mutation.
extern crate alloc;
#[path="mux.rs"]
pub(crate) mod mux;
#[path="readahead.rs"]
mod readahead;
use super::{ReadHandle,Reading};
use super::namespace::Kind;
use crate::{OpenKind,Error,Inode,ReadInode,ReservedRanges,InspectDirectory,InspectFile};
use aluminos_block::{BlockDevice,Completion};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64,Ordering};
use mux::{Mux,MuxPort,PumpResult};
pub const MAX_OPEN_FILES: usize = 4096;
/// Maximum distinct inodes coalesced into a single JBD2 group-commit transaction.
pub const MAX_GROUP_INODES: usize = 16;
/// Maximum inodes queried in a single batched directory-entry metadata request.
pub const MAX_BATCH_STAT_INODES: usize = 256;
static NEXT_SESSION:AtomicU64=AtomicU64::new(1);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct FileId {session:u64,id:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum FileKind {Regular,Directory}
struct Parked {inode:Inode,depth:u32,cache:Vec<(u64,aluminos_block::ReadBuffer)>}
impl Parked {
    fn read_snapshot(&mut self)->Result<Self,Error>{
        let mut cache=Vec::new();cache.try_reserve_exact(self.cache.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for (block,bytes) in &mut self.cache{cache.push((*block,bytes.share().map_err(Error::Io)?));}
        Ok(Self{inode:self.inode.clone(),depth:self.depth,cache})
    }
}
struct Entry {id:u64,file:Option<Parked>,sequential:readahead::Sequential,dir_version:u64}
struct RefreshSet {numbers:[u32;MAX_GROUP_INODES],next:usize,event:SessionEvent}
impl RefreshSet {
    fn one(number:u32,event:SessionEvent)->Self {
        let mut numbers=[0;MAX_GROUP_INODES];numbers[0]=number;
        Self{numbers,next:0,event}
    }
    fn pair(a:u32,b:u32,event:SessionEvent)->Self {
        let mut numbers=[0;MAX_GROUP_INODES];numbers[0]=a;numbers[1]=b;
        Self{numbers,next:0,event}
    }
    fn quad(a:u32,b:u32,c:u32,d:u32,event:SessionEvent)->Self {
        let mut numbers=[0;MAX_GROUP_INODES];numbers[0]=a;numbers[1]=b;numbers[2]=c;numbers[3]=d;
        Self{numbers,next:0,event}
    }
    fn write(number:u32,bytes:usize,file:FileId,next:u64)->Self {
        Self::one(number,SessionEvent::Written{file,bytes,next})
    }
    fn batch(numbers:[u32;MAX_GROUP_INODES],bytes:usize)->Self {
        Self{numbers,next:0,event:SessionEvent::WrittenBatch{bytes}}
    }
    fn mutates_directory(&self)->bool {
        matches!(
            self.event,
            SessionEvent::Created { .. }
                | SessionEvent::Renamed { .. }
                | SessionEvent::Linked { .. }
                | SessionEvent::Unlinked { .. }
        )
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ActiveConflict {
    None,
    Inode(u32),
    Inodes([u32;MAX_GROUP_INODES],usize),
    JournalFlush,
    Namespace,
    All,
}
impl ActiveConflict {
    pub(crate) fn blocks_inode(&self,inode:u32)->bool {
        match self {
            Self::None|Self::JournalFlush=>false,
            Self::Inode(n)=>*n==inode,
            Self::Inodes(list,count)=>list[..*count].contains(&inode),
            Self::Namespace|Self::All=>true,
        }
    }
}
#[derive(Clone,Copy)]
enum PendingFlushFollowup {
    Idle,
    Sync(FileId),
    Checkpoint(bool),
}
struct BatchStat {
    inodes: Vec<u32>,
    next: usize,
    results: Vec<crate::Metadata>,
    reader: ReadInode<MuxPort>,
}
struct ContinueTruncate {
    inode: u32,
    target_size: u64,
    file: FileId,
    seconds: u64,
    ns: u32,
}
struct PendingOrphanDrain {
    inode: u32,
    seconds: u64,
    ns: u32,
    close_file: Option<FileId>,
    final_refresh: Option<RefreshSet>,
}
enum State {
    Sync(MuxPort,FileId,u32,bool),
    Reclaiming(crate::ReclaimOrphan<MuxPort>,Option<FileId>),
    DirtyFinishing(crate::FinishCheckpoint<MuxPort>,Option<RefreshSet>),
    FlushingPending(crate::Commit<MuxPort>,PendingFlushFollowup),
    AsyncFlushHome(crate::AsyncHomeWrite<MuxPort>,PendingFlushFollowup),
    Idle,
    Opening(ReadInode<MuxPort>),
    BatchStat(BatchStat),
    Creating(crate::Create<MuxPort>,u32,FileId),
    LinkLookup(InspectDirectory<MuxPort>),
    LinkRead(super::readlink::ReadLink<MuxPort>),
    Truncating(crate::Truncate<MuxPort>,u32,u64,FileId,u64,u32),
    ChangingMode(super::chmod::Chmod<MuxPort>,u32,FileId),
    Appending(crate::Append<MuxPort>,u32,usize,FileId,u64),
    WritingBatch(crate::Append<MuxPort>,[u32;MAX_GROUP_INODES],usize),
    Renaming(crate::Rename<MuxPort>,[u32;2],FileId),
    Linking(crate::Link<MuxPort>,[u32;2],FileId),
    Unlinking(crate::Unlink<MuxPort>,u32,FileId),
    Checkpoint(crate::ReplayWrite<MuxPort>,RefreshSet),
    AsyncCheckpoint(crate::AsyncHomeWrite<MuxPort>,RefreshSet),
    FlushRing(crate::JournalImage<MuxPort>,bool,Option<RefreshSet>,bool),
    Finishing(crate::FinishRecovery<MuxPort>,Option<RefreshSet>),
    Refresh(ReadInode<MuxPort>,RefreshSet),
    DirectoryReady(SessionEvent),
    DirectoryRead(ReadHandle<MuxPort>,FileId,u64),
    Stat(super::resolve::Resolve<MuxPort>),
    Reading(ReadHandle<MuxPort>,FileId),
    Resolving(super::resolve::Resolve<MuxPort>),
    Failed,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplyMeta {
    pub traversed_symlink: bool,
    pub inodes: [u32; 2],
    /// Regular file which lost its last link in this committed transaction.
    pub last_unlinked: Option<(u32, u32)>,
}
pub enum SessionEvent {ModeChanged(FileId),Path(alloc::vec::Vec<u8>),Metadata(crate::Metadata),BatchMetadata(Vec<crate::Metadata>),Directory{file:FileId,entries:Vec<crate::DirectoryEntry>,next:Option<crate::DirectoryCursor>},ReadLink(Vec<u8>),Created{directory:FileId,inode:u32},Closed(FileId),Truncated{file:FileId,size:u64},Opened(FileId,crate::Metadata),Read(aluminos_block::ReadBuffer),Written{file:FileId,bytes:usize,next:u64},WrittenBatch{bytes:usize},Synced(FileId),Renamed{directory:FileId},Linked{directory:FileId},Unlinked{directory:FileId}}
pub struct ReadSession<D:BlockDevice> {
    mux:Mux<D>,
    read_ahead:readahead::History,
    lookup_cache:super::lookup_cache::LookupCache,
    directory_cache:Option<(u32,u64,aluminos_block::ReadBuffer)>,
    version:u64,
    state:State,
    active_conflict:ActiveConflict,
    files:Vec<Entry>,
    identity:u64,
    next:u64,
    journal:Option<super::JournalLease>,
    orphans:Vec<(u32,u64,u32)>,
    continue_truncate:Option<ContinueTruncate>,
    orphan_drain:Option<PendingOrphanDrain>,
    alloc_group_hint:u32,
    inode_group_hint:u32,
    lazy_checkpoint:bool,
    compound_tx:bool,
    metadata_readahead:bool,
    prefetched_inode_chunks:Vec<(u32,u32)>,
    tx_flushes:u64,
    last_meta:ReplyMeta,
}
/// Explicit write capability over the same bounded open-handle table. One
/// mutation is active at a time while non-conflicting read lanes run
/// concurrently through `Mux<D>`.
pub struct WriteSession<D:BlockDevice> {session:ReadSession<D>}
impl<D:BlockDevice> core::ops::Deref for WriteSession<D> {
    type Target=ReadSession<D>;
    fn deref(&self)->&Self::Target {&self.session}
}
impl<D:BlockDevice> core::ops::DerefMut for WriteSession<D> {
    fn deref_mut(&mut self)->&mut Self::Target {&mut self.session}
}
impl<D:BlockDevice> WriteSession<D> {
    pub fn release(self)->Result<D,Self> {self.session.release().map_err(|session|Self{session})}
    /// Install once on the serialized volume owner before its first mutation.
    pub fn install_journal_hooks(&mut self, hooks: &'static crate::JournalExtentHooks) -> Result<(), Error> {
        if !self.idle() || self.journal.is_some() || self.mux.ranges.hooks.is_some() {
            return Err(Error::State);
        }
        self.mux.ranges.hooks = Some(hooks);
        Ok(())
    }
    /// Enable lazy checkpointing and active-ring journal reuse. Home blocks
    /// are written asynchronously into the block cache and flushed lazily on
    /// ring high-watermark (>75%), idle timeout, or explicit clean checkpoint.
    pub fn enable_lazy_checkpoint(&mut self) {
        self.session.lazy_checkpoint = true;
    }
    /// Enable POSIX buffered compound JBD2 metadata transactions (accumulating
    /// up to 64 unique dirty metadata blocks per JBD2 `FLUSH + FUA` commit,
    /// flushed durably on `fsync`/`fdatasync`, capacity threshold, idle
    /// checkpoint, or clean unmount).
    pub fn enable_compound_transactions(&mut self) {
        self.session.lazy_checkpoint = true;
        self.session.compound_tx = true;
    }
    /// Enable speculative inode-table (32 blocks / 128 KiB) and readdir-ahead
    /// metadata prefetching into the block cache.
    pub fn enable_metadata_readahead(&mut self) {
        self.session.metadata_readahead = true;
    }
    /// Flush buffered home writes and empty the active journal ring. When
    /// `clean` is true and no live orphan inodes remain, clears `INCOMPAT_RECOVER`
    /// and releases the journal lease so the volume can unmount cleanly.
    /// Returns `Ok(true)` if an async checkpoint started, `Ok(false)` if already clean/empty.
    pub fn checkpoint_journal(&mut self, clean: bool) -> Result<bool, Error> {
        let s = &mut self.session;
        if !matches!(s.state, State::Idle) {
            return Err(Error::State);
        }
        let clean = clean && s.orphans.is_empty();
        let Some(lease) = s.journal.as_ref() else {
            return Ok(false);
        };
        if !clean && lease.active_ring.is_none() && !lease.has_pending_tx() {
            return Ok(false);
        }
        if clean && s.mux.has_demand_reads() {
            return Err(Error::State);
        }
        if clean {
            s.mux.cancel_background_reads();
        }
        let (port, _) = s.mux.open_foreground()?;
        let journal = s.journal.take().ok_or(Error::State)?;
        let has_pending = journal.has_pending_tx();
        let image = journal.bind(port).image;
        s.active_conflict = if clean {
            ActiveConflict::All
        } else {
            ActiveConflict::JournalFlush
        };
        if has_pending {
            let commit = match crate::WriteJournal::flush_pending(image) {
                Ok(c) => c,
                Err(e) => {
                    s.mux.close_foreground();
                    s.state = State::Failed;
                    s.abort_journal();
                    s.mux.mark_failed(e);
                    return Err(e);
                }
            };
            s.state = State::FlushingPending(commit, PendingFlushFollowup::Checkpoint(clean));
        } else {
            s.state = State::FlushRing(image, clean, None, false);
        }
        Ok(true)
    }
    pub(crate) fn has_pending_tx(&self) -> bool {
        self.session.journal.as_ref().is_some_and(|j| j.has_pending_tx())
    }
    /// True if a deferred compound metadata transaction must commit durably
    /// before executing `request` (capacity, ring high-watermark, freed-block
    /// reuse, truncate, multi-inode write batch, or orphan close).
    pub(crate) fn needs_tx_flush_for(&self, request: &crate::owner::Request) -> bool {
        let Some(j) = self.session.journal.as_ref() else {
            return false;
        };
        if !j.has_pending_tx() {
            return false;
        }
        if j.ring_needs_checkpoint() || j.active_ring.is_none() {
            return true;
        }
        match request {
            crate::owner::Request::Truncate { .. } => {
                j.pending_has_freed || j.pending_tx_len() >= 64
            }
            crate::owner::Request::Close(f) if self.session.is_final_orphan_close(*f) => true,
            crate::owner::Request::WriteBatch { entries, .. } => {
                // Leave room for the incoming runs, split metadata, and distinct block groups.
                let runs=entries.iter().map(|e|e.runs.len()).sum::<usize>();
                j.pending_has_freed || j.pending_tx_len() >= 64
                    || j.claims.needs_flush(runs+6, (runs+2).min(16))
            }
            crate::owner::Request::Write { .. } => {
                j.pending_has_freed || j.pending_tx_len() >= 64 || j.claims.needs_flush(1+6, 4)
            }
            crate::owner::Request::Remove { .. }
            | crate::owner::Request::RemoveChecked { .. }
            | crate::owner::Request::RemovePathChecked { .. }
            | crate::owner::Request::RenameChecked { .. } => j.pending_tx_len() >= 64,
            crate::owner::Request::Create { .. }
            | crate::owner::Request::CreateChecked { .. }
            | crate::owner::Request::CreatePathChecked { .. }
            | crate::owner::Request::CreateOpen { .. }
            | crate::owner::Request::CreateOpenChecked { .. }
            | crate::owner::Request::OpenOrCreateChecked { .. }
            | crate::owner::Request::OpenOrCreatePathChecked { .. }
            | crate::owner::Request::Symlink { .. } => {
                // A delete may have freed an inode still reserved by this
                // batch. Retire that ticket before reusing the bitmap bit.
                j.pending_tx_len() >= 200 || j.claims.needs_flush(4, 4)
                    || (self.mux.ranges.hooks.is_some() && j.pending_has_freed)
            }
            crate::owner::Request::RenameNoReplace { .. }
            | crate::owner::Request::Link { .. }
            | crate::owner::Request::Chmod { .. } => j.pending_tx_len() >= 200,
            _ => false,
        }
    }
    /// Begin durably committing any deferred compound metadata transaction.
    pub(crate) fn begin_tx_flush(&mut self) -> Result<bool, Error> {
        let s = &mut self.session;
        if !matches!(s.state, State::Idle) {
            return Ok(false);
        }
        if s.journal.as_ref().is_none_or(|j| !j.has_pending_tx()) {
            return Ok(false);
        }
        let (port, _) = s.mux.open_foreground()?;
        let journal = s.journal.take().ok_or(Error::State)?;
        let image = journal.bind(port).image;
        let commit = match crate::WriteJournal::flush_pending(image) {
            Ok(c) => c,
            Err(e) => {
                s.mux.close_foreground();
                s.state = State::Failed;
                s.abort_journal();
                s.mux.mark_failed(e);
                return Err(e);
            }
        };
        s.active_conflict = ActiveConflict::JournalFlush;
        s.tx_flushes = s.tx_flushes.saturating_add(1);
        s.state = State::FlushingPending(commit, PendingFlushFollowup::Idle);
        Ok(true)
    }
    /// Activate hardware interrupts on the underlying block device while idle.
    pub fn activate_interrupts(&mut self)->Result<(),Error> {
        if !matches!(self.session.state,State::Idle) { return Err(Error::State); }
        self.session.mux.activate_interrupts()
    }
    pub fn append(&mut self,id:FileId,input:&[u8],seconds:u64,ns:u32)->Result<(),Error> {
        self.mutate(id,None,input,seconds,ns)
    }
    /// Persist ordinary access bits for the actual owner; no privileged bypass.
    pub fn chmod(&mut self,id:FileId,uid:u32,mode:u16,seconds:u64,ns:u32)->Result<(),Error>{
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State)}
        let inode=s.files[s.index(id)?].file.as_ref().ok_or(Error::State)?.inode.clone();
        super::chmod::validate(&inode,uid,mode,seconds,ns)?;
        let number=inode.number;
        if s.mux.demand_read_on_inode(number){return Err(Error::State)}
        let (port,ranges)=s.mux.open_foreground()?;
        s.invalidate_data_write(number);
        s.state=State::ChangingMode(super::chmod::Chmod::new(port,inode,ranges,s.journal.take(),uid,mode,seconds,ns),number,id);
        s.active_conflict=ActiveConflict::Inode(number);
        Ok(())
    }
    pub fn truncate(&mut self,id:FileId,size:u64,seconds:u64,ns:u32)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State);}
        if s.kind(id)?!=FileKind::Regular||size>u64::from(u32::MAX)*4096||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let index=s.index(id)?;let file=s.files[index].file.as_ref().ok_or(Error::State)?;
        if file.inode.raw[104..108]!=[0;4]||file.inode.raw[118..120]!=[0;2]{return Err(Error::Unsupported);}
        let number=file.inode.number;
        if s.mux.demand_read_on_inode(number){return Err(Error::State);}
        let (port,ranges)=s.mux.open_foreground()?;
        let snapshot=match s.files[index].file.as_mut().ok_or(Error::State)?.read_snapshot() {
            Ok(snap)=>snap,
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        let op=match resume(port,ranges,snapshot).truncate(size,seconds,ns) {
            Ok(op)=>op.with_partial(),
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        s.invalidate_data_write(number);
        let op=if let Some(journal)=s.journal.take(){op.with_journal(journal,s.orphans.iter().any(|&(n,_,_)|n==number))}else{op};
        s.state=State::Truncating(op,number,size,id,seconds,ns);
        s.active_conflict=ActiveConflict::Inode(number);
        Ok(())
    }
    pub fn create(&mut self,directory:FileId,name:&str,options:crate::CreateOptions)->Result<(),Error>{
        options.validate()?;super::namespace::validate_name(name.as_bytes())?;
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State)}
        if s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let parent_inode=s.files[s.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.clone();
        let number=parent_inode.number;
        let (port,ranges)=s.mux.open_foreground()?;
        let journal=s.journal.take();
        let created = if let Some(j) = journal {
            crate::Create::admitted_with_parent(port,ranges,parent_inode,name.as_bytes(),options,j)
        } else {
            crate::Create::admitted(port,ranges,number,name.as_bytes(),options,None)
        };
        let op=match created {
            Ok(op)=>op.with_group_hints(s.inode_group_hint,s.alloc_group_hint),
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        s.invalidate_directory_entry(number, name.as_bytes());
        s.state=State::Creating(op,number,directory);
        s.active_conflict=ActiveConflict::Namespace;
        Ok(())
    }
    pub fn symlink(&mut self,directory:FileId,name:&str,target:&[u8],options:crate::CreateOptions)->Result<(),Error>{
        options.validate()?;super::namespace::validate_name(name.as_bytes())?;let target=super::readlink::target(target)?;
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State)}
        if s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let parent_inode=s.files[s.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.clone();
        let number=parent_inode.number;
        let (port,ranges)=s.mux.open_foreground()?;
        let journal=s.journal.take();
        let created = if let Some(j) = journal {
            crate::Create::symlink_admitted_with_parent(port,ranges,parent_inode,name.as_bytes(),options,j,target)
        } else {
            crate::Create::symlink_admitted(port,ranges,number,name.as_bytes(),options,None,target)
        };
        let op=match created {
            Ok(op)=>op.with_group_hints(s.inode_group_hint,s.alloc_group_hint),
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        s.invalidate_directory_entry(number, name.as_bytes());
        s.state=State::Creating(op,number,directory);
        s.active_conflict=ActiveConflict::Namespace;
        Ok(())
    }
    pub fn overwrite_at(&mut self,id:FileId,offset:u64,input:&[u8],seconds:u64,ns:u32)->Result<(),Error> {
        self.mutate(id,Some(offset),input,seconds,ns)
    }
    /// Rename a file, symlink or directory within this directory; never replace an
    /// existing destination. The event follows checkpoint and inode refresh.
    pub fn rename_noreplace(&mut self,directory:FileId,old:&str,new:&str,seconds:u64,ns:u32)->Result<(),Error> {
        self.rename_to_noreplace(directory,old,directory,new,seconds,ns)
    }
    pub fn rename_to_noreplace(&mut self,directory:FileId,old:&str,destination:FileId,new:&str,seconds:u64,ns:u32)->Result<(),Error> {
        self.namespace_change(directory,old,destination,new,seconds,ns,Kind::Rename)
    }
    /// Atomic regular-file/symlink replacement; distinct directory replacement
    /// is rejected before writes. Same-inode rename is a successful no-op.
    /// Open victims survive until close.
    pub fn rename_to(&mut self,directory:FileId,old:&str,destination:FileId,new:&str,seconds:u64,ns:u32)->Result<(),Error>{
        self.namespace_change(directory,old,destination,new,seconds,ns,Kind::Replace)
    }
    pub fn link(&mut self,source:FileId,old:&str,destination:FileId,new:&str,seconds:u64,ns:u32)->Result<(),Error> {
        self.namespace_change(source,old,destination,new,seconds,ns,Kind::Link)
    }
    pub fn unlink(&mut self,directory:FileId,name:&str,seconds:u64,ns:u32)->Result<(),Error> {
        self.namespace_change(directory,name,directory,name,seconds,ns,Kind::Unlink)
    }
    /// Atomically reclaim a closed, empty linear directory. Open directory
    /// handles and unsupported directory layouts are rejected without writes.
    pub fn rmdir(&mut self,directory:FileId,name:&str,seconds:u64,ns:u32)->Result<(),Error>{self.namespace_change(directory,name,directory,name,seconds,ns,Kind::Rmdir)}
    fn namespace_change(&mut self,directory:FileId,old:&str,destination:FileId,new:&str,seconds:u64,ns:u32,kind:Kind)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State);}
        if s.kind(destination)?!=FileKind::Directory||s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported);}
        super::namespace::validate_name(old.as_bytes())?;super::namespace::validate_name(new.as_bytes())?;
        if seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let index=s.index(directory)?;let parent_inode=s.files[index].file.as_ref().ok_or(Error::State)?.inode.clone();let number=parent_inode.number;
        let dest=s.files[s.index(destination)?].file.as_ref().ok_or(Error::State)?.inode.number;let parents=[number,dest];
        let mut open_inodes=Vec::new();
        if kind.removes()||kind==Kind::Replace {
            s.orphans.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            open_inodes.try_reserve_exact(s.files.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            for entry in &s.files{open_inodes.push(entry.file.as_ref().ok_or(Error::State)?.inode.number);}
        }
        let (port,ranges)=s.mux.open_foreground()?;
        let journal=s.journal.take();
        let next_state=match kind {
            Kind::Link=>{
                let op=if let Some(j)=journal{crate::Link::owned(port,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns,j)}else{crate::Link::admitted(port,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns)};
                op.map(|op|State::Linking(op,parents,destination))
            },
            Kind::Rename|Kind::Replace=>{
                let op=if let Some(j)=journal{crate::Rename::owned(port,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns,j)}else{crate::Rename::admitted(port,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns)};
                op.map(|op|State::Renaming(if kind==Kind::Replace{op.replacing(open_inodes).allow_orphan_fallback()}else{op},parents,directory))
            },
            Kind::Unlink|Kind::Rmdir=>{
                let op=if let Some(j)=journal{crate::Unlink::owned_with_parent(port,ranges,parent_inode,old.as_bytes(),seconds,ns,open_inodes,j)}else{crate::Unlink::admitted(port,ranges,number,old.as_bytes(),seconds,ns,open_inodes)};
                op.map(|op|State::Unlinking(if kind==Kind::Rmdir{op.directory()}else{op.allow_orphan_fallback()},number,directory))
            },
        };
        let next_state=match next_state {
            Ok(st)=>st,
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        match kind {
            Kind::Unlink | Kind::Rmdir => {
                s.invalidate_directory_entry(number, old.as_bytes());
            }
            Kind::Link => {
                s.invalidate_directory_entry(dest, new.as_bytes());
            }
            Kind::Rename | Kind::Replace => {
                s.invalidate_directory_entry(number, old.as_bytes());
                s.invalidate_directory_entry(dest, new.as_bytes());
            }
        }
        s.last_meta=ReplyMeta::default();
        s.state=next_state;
        s.active_conflict=ActiveConflict::Namespace;
        Ok(())
    }
    /// Flush any deferred compound metadata transaction durably (`FLUSH + FUA`)
    /// or submit a real device barrier when already committed.
    pub fn fsync(&mut self,id:FileId)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State);}
        let index=s.index(id)?;
        let number=s.files[index].file.as_ref().ok_or(Error::State)?.inode.number;
        let (port,_)=s.mux.open_foreground()?;
        if s.journal.as_ref().is_some_and(|j| j.has_pending_tx()) {
            let journal = s.journal.take().ok_or(Error::State)?;
            let image = journal.bind(port).image;
            let commit = match crate::WriteJournal::flush_pending(image) {
                Ok(c) => c,
                Err(e) => {
                    s.mux.close_foreground();
                    s.state = State::Failed;
                    s.abort_journal();
                    s.mux.mark_failed(e);
                    return Err(e);
                }
            };
            s.state = State::FlushingPending(commit, PendingFlushFollowup::Sync(id));
            s.active_conflict = ActiveConflict::JournalFlush;
            return Ok(());
        }
        s.state=State::Sync(port,id,number,false);
        s.active_conflict=ActiveConflict::Inode(number);
        Ok(())
    }
    /// With full data journaling this includes metadata needed to retrieve the
    /// data (and currently also timestamps), a stronger guarantee than required.
    pub fn fdatasync(&mut self,id:FileId)->Result<(),Error> {self.fsync(id)}
    fn mutate(&mut self,id:FileId,offset:Option<u64>,input:&[u8],seconds:u64,ns:u32)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle){return Err(Error::State);}
        let index=s.index(id)?;
        if s.kind(id)?!=FileKind::Regular{return Err(Error::Unsupported);}
        if input.is_empty()||input.len()>crate::MAX_WRITE_BYTES||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let length=s.len(id)?;
        let start=offset.unwrap_or(length);
        let next=start.checked_add(input.len() as u64).ok_or(Error::Unsupported)?;
        if next>u64::from(u32::MAX)*4096{return Err(Error::Unsupported);}
        let number=s.files[index].file.as_ref().ok_or(Error::State)?.inode.number;
        if s.mux.demand_read_on_inode(number){return Err(Error::State);}
        let (port,ranges)=s.mux.open_foreground()?;
        let snapshot=match s.files[index].file.as_mut().ok_or(Error::State)?.read_snapshot() {
            Ok(snap)=>snap,
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        let handle=resume(port,ranges,snapshot);
        let op=match handle.write_allocating_at(start,input,seconds,ns) {
            Ok(op)=>op.with_group_hint(s.alloc_group_hint),
            Err(e)=>{s.mux.close_foreground();return Err(e);}
        };
        s.invalidate_data_write(number);
        let op=if let Some(journal)=s.journal.take(){op.with_journal(journal,s.orphans.iter().any(|&(n,_,_)|n==number))}else{op};
        s.state=State::Appending(op,number,input.len(),id,next);
        s.active_conflict=ActiveConflict::Inode(number);
        Ok(())
    }
    /// Stage and commit multi-run writes across one or more open regular files
    /// in a single JBD2 transaction (`1 FLUSH + 1 FUA` on NVMe, `2 FLUSH` non-FUA).
    pub fn write_batch(
        &mut self,
        entries: Vec<crate::owner::WriteBatchEntry>,
        seconds: u64,
        ns: u32,
    ) -> Result<(), Error> {
        let s = &mut self.session;
        if !matches!(s.state, State::Idle) {
            return Err(Error::State);
        }
        if entries.is_empty() || seconds > 0x7fffffff || ns >= 1_000_000_000 {
            return Err(Error::Unsupported);
        }
        let max_file_size = u64::from(u32::MAX) * 4096;
        let mut total_bytes = 0usize;
        let mut distinct: Vec<(u32, usize, Vec<(u64, crate::owner::WriteBytes)>, Option<u64>)> = Vec::new();
        for entry in entries {
            let index = s.index(entry.file)?;
            if s.kind(entry.file)? != FileKind::Regular || entry.runs.is_empty() {
                return Err(Error::Unsupported);
            }
            if entry.min_size.is_some_and(|sz| sz > max_file_size) {
                return Err(Error::Unsupported);
            }
            let ino = s.files[index].file.as_ref().ok_or(Error::State)?.inode.number;
            if s.mux.demand_read_on_inode(ino) {
                return Err(Error::State);
            }
            let pos = if let Some(p) = distinct.iter().position(|(n, _, _, _)| *n == ino) {
                p
            } else {
                if distinct.len() >= MAX_GROUP_INODES {
                    return Err(Error::Unsupported);
                }
                distinct
                    .try_reserve(1)
                    .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
                distinct.push((ino, index, Vec::new(), None));
                distinct.len() - 1
            };
            if let Some(min_sz) = entry.min_size {
                distinct[pos].3 = Some(distinct[pos].3.map_or(min_sz, |cur| cur.max(min_sz)));
            }
            distinct[pos]
                .2
                .try_reserve(entry.runs.len())
                .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
            for run in entry.runs {
                if run.bytes.is_empty() {
                    return Err(Error::Unsupported);
                }
                let end = run
                    .offset
                    .checked_add(run.bytes.len() as u64)
                    .ok_or(Error::Unsupported)?;
                if end > max_file_size {
                    return Err(Error::Unsupported);
                }
                total_bytes = total_bytes
                    .checked_add(run.bytes.len())
                    .ok_or(Error::Unsupported)?;
                if total_bytes > crate::MAX_WRITE_BYTES {
                    return Err(Error::Unsupported);
                }
                distinct[pos].2.push((run.offset, run.bytes));
            }
        }
        if total_bytes == 0 || distinct.is_empty() {
            return Err(Error::Unsupported);
        }
        let mut items = Vec::new();
        items
            .try_reserve_exact(distinct.len())
            .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        let mut refresh_numbers = [0u32; MAX_GROUP_INODES];
        let distinct_count = distinct.len();
        for (slot, (ino, index, runs, min_size)) in distinct.into_iter().enumerate() {
            let parked = s.files[index].file.as_ref().ok_or(Error::State)?;
            let mut target_size = parked.inode.size.max(min_size.unwrap_or(0));
            for (off, bytes) in &runs {
                target_size = target_size.max(off.saturating_add(bytes.len() as u64));
            }
            let orphan = s.orphans.iter().any(|&(n, _, _)| n == ino);
            refresh_numbers[slot] = ino;
            items.push(super::append::BatchItem {
                inode: parked.inode.clone(),
                root_depth: parked.depth,
                orphan,
                runs,
                target_size,
            });
        }
        let (port, ranges) = s.mux.open_foreground()?;
        let op = match crate::Append::write_group(port, ranges, items, seconds, ns) {
            Ok(op) => op.with_group_hint(s.alloc_group_hint),
            Err(e) => {
                s.mux.close_foreground();
                return Err(e);
            }
        };
        for &ino in &refresh_numbers[..distinct_count] {
            s.invalidate_data_write(ino);
        }
        let op = if let Some(journal) = s.journal.take() {
            op.with_group_journal(journal)
        } else {
            op
        };
        s.state = State::WritingBatch(op, refresh_numbers, total_bytes);
        s.active_conflict = if distinct_count == 1 {
            ActiveConflict::Inode(refresh_numbers[0])
        } else {
            ActiveConflict::Inodes(refresh_numbers, distinct_count)
        };
        Ok(())
    }
}
/// Admit a clean internal-journal volume and its root inode. No recovery writes
/// are implicit in a read-only mount; dirty images must pass explicit recovery.
pub struct ReadMount<D:BlockDevice> {reader:InspectFile<D>}
impl<D:BlockDevice> ReadMount<D> {
    pub fn start(device:D)->Result<Self,Error> {Ok(Self{reader:InspectFile::directory(device,2)?})}
    pub fn poll(&mut self)->Result<Option<ReadSession<D>>,Error> {
        match self.reader.poll_mount()? {
            None=>Ok(None),Some((device,ranges))=>Ok(Some(ReadSession::empty(device,ranges)?)),
        }
    }
}
fn park<D:BlockDevice>(handle:ReadHandle<D>)->Result<(D,ReservedRanges,Parked),Error> {
    if handle.failed||handle.request.is_some()||handle.reader.pending.is_some()||!handle.reader.data_pipeline.is_empty(){return Err(Error::State);}
    let r=handle.reader;
    Ok((r.device,r.ranges,Parked{inode:r.inode,depth:r.root_depth,cache:r.cache}))
}
fn resume<D:BlockDevice>(device:D,ranges:ReservedRanges,file:Parked)->ReadHandle<D> {
    ReadHandle{reader:Reading{device,ranges,inode:file.inode,root_depth:file.depth,
        depth:file.depth,parent:0,logical:0,pending:None,data_pipeline:Vec::new(),last_data:None,full_blocks:false,batch_blocks:1,cache:file.cache,limit:1u64<<32,
        reserving:false,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()},
        request:None,failed:false}
}
impl<D:BlockDevice> ReadSession<D> {
    pub fn is_idle(&self)->bool{self.idle()}
    pub fn has_uncheckpointed_journal(&self)->bool{self.journal.is_some()}
    pub(crate) fn idle(&self)->bool{matches!(self.state,State::Idle)&&self.mux.lanes_empty()}
    pub(crate) fn foreground_phase(&self) -> &'static str {
        match &self.state {
            State::Sync(..) => "Sync",
            State::Reclaiming(..) => "Reclaiming",
            State::DirtyFinishing(..) => "DirtyFinishing",
            State::FlushingPending(..) => "FlushingPending",
            State::AsyncFlushHome(..) => "AsyncFlushHome",
            State::Idle => "Idle",
            State::Opening(..) => "Opening",
            State::BatchStat(..) => "BatchStat",
            State::Creating(..) => "Creating",
            State::LinkLookup(..) => "LinkLookup",
            State::LinkRead(..) => "LinkRead",
            State::Truncating(..) => "Truncating",
            State::ChangingMode(..) => "ChangingMode",
            State::Appending(..) => "Appending",
            State::WritingBatch(..) => "WritingBatch",
            State::Renaming(..) => "Renaming",
            State::Linking(..) => "Linking",
            State::Unlinking(..) => "Unlinking",
            State::Checkpoint(..) => "Checkpoint",
            State::AsyncCheckpoint(..) => "AsyncCheckpoint",
            State::FlushRing(..) => "FlushRing",
            State::Finishing(..) => "Finishing",
            State::Refresh(..) => "Refresh",
            State::DirectoryReady(..) => "DirectoryReady",
            State::DirectoryRead(..) => "DirectoryRead",
            State::Stat(..) => "Stat",
            State::Reading(..) => "Reading",
            State::Resolving(..) => "Resolving",
            State::Failed => "Failed",
        }
    }
    pub(crate) fn fg_idle(&self)->bool{matches!(self.state,State::Idle)}
    pub(crate) fn active_conflict(&self)->ActiveConflict{self.active_conflict}
    pub(crate) fn file_inode(&self,id:FileId)->Option<u32>{
        let idx=self.index(id).ok()?;
        self.files[idx].file.as_ref().map(|p|p.inode.number)
    }
    pub(crate) fn has_cached_child(&self,dir:FileId,name:&str)->bool{
        self.file_inode(dir)
            .and_then(|parent|self.lookup_cache.get(parent,name.as_bytes()))
            .flatten()
            .is_some()
    }
    pub(crate) fn is_final_orphan_close(&self,id:FileId)->bool{
        self.index(id).ok().and_then(|i|self.final_orphan(i)).is_some()
    }
    pub(crate) fn demand_read_on_inode(&self,inode:u32)->bool{self.mux.demand_read_on_inode(inode)}
    pub(crate) fn demand_read_on_file(&self,id:FileId)->bool{self.mux.demand_read_on_file(id)}
    pub(crate) fn has_demand_reads(&self)->bool{self.mux.has_demand_reads()}
    pub(crate) fn abort_journal(&mut self) {
        if let Some(hooks)=self.mux.ranges.hooks.take() {
            (hooks.journal_abort)();
        }
    }
    pub(crate) fn mux_pump(&mut self)->Result<PumpResult,Error>{
        self.mux.pump().inspect_err(|_| self.abort_journal())
    }
    pub(crate) fn ra_stats(&self)->(u64,u64){(self.read_ahead.total_issued_pages,self.read_ahead.total_consumed_pages)}

    fn prefetch_inode_chunk(&mut self, inode: u32) {
        if !self.metadata_readahead {
            return;
        }
        let Some((group, chunk_idx, start_block, count)) = self.mux.ranges.inode_table_chunk(inode) else {
            return;
        };
        if self.prefetched_inode_chunks.contains(&(group, chunk_idx)) {
            return;
        }
        if self.prefetched_inode_chunks.len() >= 64 {
            self.prefetched_inode_chunks.remove(0);
        }
        if self.prefetched_inode_chunks.try_reserve(1).is_err() {
            return;
        }
        self.prefetched_inode_chunks.push((group, chunk_idx));
        let max_blocks = (self.mux.device.max_transfer_sectors() / 8).max(1);
        let mut block = start_block;
        let mut rem = count;
        while rem > 0 {
            let take = rem.min(max_blocks);
            self.mux.enqueue_meta_prefetch(block * 8, take * 8);
            block += u64::from(take);
            rem -= take;
        }
    }

    pub(crate) fn begin_read_lane(&mut self,token:u64,id:FileId,offset:u64,length:usize)->Result<(),Error>{
        if matches!(self.state,State::Failed){return Err(Error::State)}
        let index=self.index(id)?;
        let file=self.files[index].file.as_ref().ok_or(Error::State)?;
        if file.inode.mode&0xf000!=0x8000||length>crate::MAX_READ_BYTES{return Err(Error::Unsupported)}
        // Validate the offset before transferring any ownership.
        if offset<file.inode.size&&length!=0&&offset/4096>u64::from(u32::MAX){return Err(Error::Unsupported)}
        // Enforce C5: do not start a read lane on an inode being mutated.
        if self.active_conflict.blocks_inode(file.inode.number) {
            return Err(Error::Io(aluminos_block::Error::Busy));
        }
        let ranges=self.mux.prepare_read_lane()?;
        let file=self.files[index].file.as_mut().ok_or(Error::State)?.read_snapshot()?;
        let inode=file.inode.number;
        let size=file.inode.size;
        self.read_ahead.record_demand(inode,offset,length);
        let mut sequential=self.files[index].sequential;
        let max=readahead::maximum(
            self.mux.device.max_transfer_sectors(),
            self.mux.device.read_queue_depth(),
            sequential.consumed_bytes(),
        );
        let (stream, random_miss) = sequential.admit(offset,length,size,max);
        let ahead = if self.read_ahead.is_disabled(inode) {
            None
        } else {
            let from_history = self.read_ahead.admit(inode,offset,length,size,max);
            if from_history.is_some() {
                from_history
            } else if random_miss {
                self.mux.cancel_background_reads_for_inode(inode);
                self.read_ahead.cancel_inode(inode);
                None
            } else if self.read_ahead.has_window_for(inode) {
                // An active pipelined readahead window is already scheduled for
                // this inode; wait until demand reaches its marker rather than
                // re-issuing duplicate overlapping tails on every intermediate read.
                None
            } else {
                stream.map(|w| {
                    let demand_end = offset.saturating_add(length as u64).min(size).div_ceil(4096) * 4096;
                    w.scale(self.read_ahead.scale_shift(inode), demand_end)
                })
            }
        };
        let tail = ahead.and_then(|w| w.tail(offset,length,size));
        if self.mux.insert_read_lane(token,id,file,ranges,offset,length,tail)? {
            self.read_ahead.consume(inode,offset,length);
            if let Some(window)=ahead{self.read_ahead.remember(inode,window);}
            if let Some((tail_start,tail_len))=tail{self.read_ahead.record_issued(inode,tail_start,tail_len);}
        }
        self.files[index].sequential=sequential;
        Ok(())
    }

    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        use crate::ProgressState::Ready;
        match &self.state {
            State::Failed=>Err(Error::State),
            State::DirectoryReady(..)=>Ok(Ready),
            State::Idle if self.mux.lanes_empty()=>Ok(Ready),
            _=>self.mux.prepare_progress(),
        }
    }
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if matches!(self.state,State::Failed){return Err(Error::State)}
        if matches!(self.state,State::Idle) && self.mux.lanes_empty() {return Ok(true)}
        self.mux.prepare_read_wait()
    }
    fn invalidate_directory_entry(&mut self, parent: u32, name: &[u8]) {
        self.lookup_cache.invalidate_entry(parent, name);
        if self.directory_cache.as_ref().is_some_and(|(ino, _, _)| *ino == parent) {
            self.directory_cache = None;
        }
    }
    fn invalidate_namespace_caches(&mut self){
        self.lookup_cache.clear();
        self.directory_cache=None;
        // Cancel speculative background reads cleanly while preserving active
        // demand reads on unrelated open regular files.
        self.mux.cancel_background_reads();
        self.read_ahead.clear();
    }
    fn invalidate_data_write(&mut self,written_inode:u32){
        self.lookup_cache.invalidate_inode(written_inode);
        self.mux.cancel_background_reads_for_inode(written_inode);
        self.read_ahead.cancel_inode(written_inode);
        for entry in &mut self.files {
            if let Some(file)=&mut entry.file {
                if file.inode.number==written_inode {
                    file.cache.clear();
                    entry.sequential=readahead::Sequential::default();
                }
            }
        }
    }
    pub fn has_background_reads(&self)->bool{self.mux.has_background_reads()}
    pub fn cancel_background_reads(&mut self){self.mux.cancel_background_reads();}
    pub(crate) fn cancel_background_reads_for_inode(&mut self,inode:u32){self.mux.cancel_background_reads_for_inode(inode);}

    /// Advance read lanes without polling the real device (owner drives `mux_pump`).
    pub(crate) fn advance_read_lanes(&mut self)->Result<Option<(u64,aluminos_block::ReadBuffer)>,Error>{
        let result=self.mux.advance_lanes()?;
        let result=if let Some((token,file_id,file,bytes))=result{
            if let Ok(index)=self.index(file_id) {
                // Only refresh the parked extent cache if no mutation is currently
                // targeting this inode.
                let mutated = self.active_conflict.blocks_inode(file.inode.number);
                if !mutated {
                    self.files[index].file=Some(file);
                }
            }
            Some((token,bytes))
        }else{None};
        Ok(result)
    }

    /// Upgrade only an idle session whose transport can honor durability.
    /// Rejection returns the intact read session, including all open handles.
    pub fn into_writable(self)->Result<WriteSession<D>,Self> {
        if matches!(self.state,State::Idle) && self.mux.lanes_empty()
            && !self.mux.device.geometry().read_only && self.mux.device.supports_flush()
        {
            Ok(WriteSession{session:self})
        } else {
            Err(self)
        }
    }
    /// Adopt a fully admitted idle handle. Device and range map remain unique;
    /// parked handles retain only inode identity and their bounded extent cache.
    pub fn from_handle(handle:ReadHandle<D>)->Result<(Self,FileId),Error> {
        let (device,ranges,file)=park(handle)?;
        let mut session=Self::empty(device,ranges)?;
        let id=FileId{session:session.identity,id:session.next};session.next+=1;
        session.files.try_reserve_exact(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        session.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(file),dir_version:0});
        Ok((session,id))
    }
    fn empty(device:D,ranges:ReservedRanges)->Result<Self,Error> {
        let identity=NEXT_SESSION.try_update(Ordering::Relaxed,Ordering::Relaxed,|id|id.checked_add(1)).map_err(|_|Error::State)?;
        Ok(Self{
            mux:Mux::new(device,ranges),
            read_ahead:Default::default(),
            lookup_cache:Default::default(),
            directory_cache:None,
            version:0,
            state:State::Idle,
            active_conflict:ActiveConflict::None,
            files:Vec::new(),
            identity,
            next:1,
            journal:None,
            orphans:Vec::new(),
            continue_truncate:None,
            orphan_drain:None,
            alloc_group_hint:0,
            inode_group_hint:0,
            lazy_checkpoint:false,
            compound_tx:false,
            metadata_readahead:false,
            prefetched_inode_chunks:Vec::new(),
            tx_flushes:0,
            last_meta:ReplyMeta::default(),
        })
    }
    pub fn device(&self)->&D{&self.mux.device}
    pub fn tx_flushes(&self)->u64{self.tx_flushes}
    pub fn last_reply_meta(&self)->ReplyMeta{self.last_meta}
    pub fn volume_space_bytes(&self)->(u64,u64){
        let total_blocks = self.mux.ranges.blocks;
        let free_blocks = if let Some(journal) = &self.journal {
            if journal.superblock.len() >= 348 {
                let lo = u32::from_le_bytes(journal.superblock[12..16].try_into().unwrap());
                let hi = u32::from_le_bytes(journal.superblock[344..348].try_into().unwrap());
                (u64::from(lo) | (u64::from(hi) << 32)).min(total_blocks)
            } else {
                self.mux.ranges.initial_free_blocks
            }
        } else {
            self.mux.ranges.initial_free_blocks
        };
        (total_blocks.saturating_mul(4096), free_blocks.saturating_mul(4096))
    }
    /// Return the device only when every handle is closed and no I/O is owned.
    /// On rejection the caller gets the intact session back.
    pub fn release(self)->Result<D,Self> {
        if self.journal.is_some()||!self.files.is_empty()||!matches!(self.state,State::Idle)||!self.mux.lanes_empty(){return Err(self);}
        match self.mux.into_device() {
            Ok(device)=>Ok(device),
            Err(mux)=>Err(Self{mux,..self}),
        }
    }
    fn index(&self,id:FileId)->Result<usize,Error> {
        if id.session!=self.identity{return Err(Error::State);}
        self.files.iter().position(|entry|entry.id==id.id).ok_or(Error::State)
    }
    /// Cached checksum-verified inode metadata. Durable mutations refresh all
    /// aliases before their completion event. No disk I/O or atime write here.
    pub fn metadata(&self,id:FileId)->Result<crate::Metadata,Error>{
        if matches!(self.state,State::Failed){return Err(Error::State)}
        let file=self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?;
        if self.active_conflict.blocks_inode(file.inode.number) {
            return Err(Error::State);
        }
        Ok(file.inode.metadata())
    }
    pub fn len(&self,id:FileId)->Result<u64,Error> {
        let index=self.index(id)?;
        if let Some(file)=&self.files[index].file {return Ok(file.inode.size);}
        if let State::Reading(handle,active)|State::DirectoryRead(handle,active,_)=&self.state {if *active==id{return Ok(handle.len());}}
        Err(Error::State)
    }
    pub fn kind(&self,id:FileId)->Result<FileKind,Error> {
        let index=self.index(id)?;
        let mode=if let Some(file)=&self.files[index].file{file.inode.mode}
            else if let State::Reading(handle,active)|State::DirectoryRead(handle,active,_)=&self.state {if *active!=id{return Err(Error::State);}handle.reader.inode.mode}
            else{return Err(Error::State);};
        match mode&0xf000 {0x8000=>Ok(FileKind::Regular),0x4000=>Ok(FileKind::Directory),_=>Err(Error::Corrupt)}
    }
    /// Reserve a descriptor slot's storage before a serialized create/open.
    /// The owner must not interleave requests before consuming this capacity.
    pub(crate) fn reserve_open_slot(&mut self)->Result<(),Error>{
        if !self.fg_idle(){return Err(Error::State)}
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources))}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))
    }
    /// Internal inode opening: caller resolves namespace/permissions separately.
    /// Allocation, checksum and file type are verified before publishing an ID.
    pub fn open_inode(&mut self,number:u32)->Result<(),Error> {
        if self.orphans.iter().any(|&(n,_,_)|n==number){return Err(Error::NotFound)}
        if !matches!(self.state,State::Idle){return Err(Error::State);}
        if number==0{return Err(Error::NotFound);}
        if number==self.mux.ranges.journal{return Err(Error::Unsupported);}
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources));}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let (port,_)=self.mux.open_foreground()?;
        let reader=if let Some(journal)=&self.journal{ReadInode::start_owned(port,number,&journal.superblock,false)}else{ReadInode::start(port,number)};
        match reader {
            Ok(reader)=>{self.state=State::Opening(reader);self.active_conflict=ActiveConflict::None;Ok(())},
            Err(e)=>{self.mux.close_foreground();Err(e)}
        }
    }
    pub fn path_metadata(&mut self,path:&str,follow:bool)->Result<(),Error>{
        self.path_metadata_authorized(path,follow,None)
    }
    pub fn path_metadata_checked(&mut self,path:&str,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.path_metadata_authorized(path,follow,Some(crate::OpenAccess{requested:0,..access}))
    }
    fn path_metadata_authorized(&mut self,path:&str,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle){return Err(Error::State)}
        let path=if path=="/"{Vec::new()}else{crate::path::prepare(path)?};
        let (port,ranges)=self.mux.open_foreground()?;
        let op=match super::resolve::Resolve::start(port,ranges,path,false,self.journal.as_ref(),&self.lookup_cache) {
            Ok(op)=>op.for_metadata(follow).access(access),
            Err(e)=>{self.mux.close_foreground();return Err(e);}
        };
        self.last_meta=ReplyMeta::default();
        self.state=State::Stat(op);self.active_conflict=ActiveConflict::None;Ok(())
    }
    pub fn relative_metadata(&mut self,parent:FileId,path:&str,follow:bool)->Result<(),Error>{
        self.relative_metadata_authorized(parent,path,follow,None)
    }
    pub fn relative_metadata_checked(&mut self,parent:FileId,path:&str,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.relative_metadata_authorized(parent,path,follow,Some(crate::OpenAccess{requested:0,..access}))
    }
    fn relative_metadata_authorized(&mut self,parent:FileId,path:&str,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle){return Err(Error::State)}
        if self.kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        let number=self.files[self.index(parent)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let path=crate::path::prepare_relative(path)?;
        let (port,ranges)=self.mux.open_foreground()?;
        let op=match super::resolve::Resolve::start_at(port,ranges,number,path,false,self.journal.as_ref(),&self.lookup_cache) {
            Ok(op)=>op.for_metadata(follow).access(access),
            Err(e)=>{self.mux.close_foreground();return Err(e);}
        };
        self.last_meta=ReplyMeta::default();
        self.state=State::Stat(op);self.active_conflict=ActiveConflict::None;Ok(())
    }
    pub(crate) fn authorize_directory(&self,id:FileId,access:crate::OpenAccess)->Result<(),Error>{
        if matches!(self.state,State::Failed){return Err(Error::State)}
        if self.kind(id)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        access.check(&self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode)
    }
    fn next_batch_stat_inode(&self, inodes: &[u32], start: usize) -> Option<(usize, u32)> {
        for (idx, &ino) in inodes.iter().enumerate().skip(start) {
            if ino == 0
                || ino > self.mux.ranges.inodes
                || ino == self.mux.ranges.journal
                || self.orphans.iter().any(|&(n, _, _)| n == ino)
            {
                continue;
            }
            return Some((idx, ino));
        }
        None
    }
    fn start_batch_stat_reader(&self, port: MuxPort, number: u32) -> Result<ReadInode<MuxPort>, Error> {
        if let Some(journal) = &self.journal {
            ReadInode::start_admitted(port, number, &journal.superblock, false)
        } else {
            ReadInode::start(port, number)
        }
    }
    /// Read verified inode metadata for a bounded list of inodes under an
    /// authorized directory handle in a single owner request. Missing or
    /// unsupported entries are omitted rather than aborting the batch.
    pub fn batch_stat_inodes(
        &mut self,
        dir: FileId,
        inodes: Vec<u32>,
        access: Option<crate::OpenAccess>,
    ) -> Result<(), Error> {
        if !matches!(self.state, State::Idle) {
            return Err(Error::State);
        }
        if self.kind(dir)? != FileKind::Directory {
            return Err(Error::NotDirectory);
        }
        if let Some(acc) = access {
            acc.validate()?;
            self.authorize_directory(dir, crate::OpenAccess { requested: 1, ..acc })?;
        }
        if inodes.len() > MAX_BATCH_STAT_INODES {
            return Err(Error::Unsupported);
        }
        for &ino in &inodes {
            if ino != 0 && ino <= self.mux.ranges.inodes && ino != self.mux.ranges.journal {
                self.prefetch_inode_chunk(ino);
            }
        }
        let mut results = Vec::new();
        results
            .try_reserve_exact(inodes.len())
            .map_err(|_| Error::Io(aluminos_block::Error::Resources))?;
        let Some((idx, number)) = self.next_batch_stat_inode(&inodes, 0) else {
            self.state = State::DirectoryReady(SessionEvent::BatchMetadata(results));
            self.active_conflict = ActiveConflict::None;
            return Ok(());
        };
        let (port, _) = self.mux.open_foreground()?;
        match self.start_batch_stat_reader(port, number) {
            Ok(reader) => {
                self.state = State::BatchStat(BatchStat {
                    inodes,
                    next: idx + 1,
                    results,
                    reader,
                });
                self.active_conflict = ActiveConflict::None;
                Ok(())
            }
            Err(error) => {
                self.mux.close_foreground();
                Err(error)
            }
        }
    }
    pub fn open_path(&mut self,path:&str)->Result<(),Error> {self.open_path_options(path,OpenKind::Regular,true)}
    pub fn open_directory(&mut self,path:&str)->Result<(),Error> {self.open_path_options(path,OpenKind::Directory,true)}
    pub fn open_path_options(&mut self,path:&str,kind:OpenKind,follow:bool)->Result<(),Error> {
        self.open_path_authorized(path,kind,follow,None)
    }
    pub fn open_path_checked(&mut self,path:&str,kind:OpenKind,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.open_path_authorized(path,kind,follow,Some(access))
    }
    fn open_path_authorized(&mut self,path:&str,kind:OpenKind,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle){return Err(Error::State);}
        let root=kind!=OpenKind::Regular&&path=="/";
        let path=if root{Vec::new()}else{crate::path::prepare(path)?};
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources));}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let (port,ranges)=self.mux.open_foreground()?;
        let op=match super::resolve::Resolve::start(port,ranges,path,kind==OpenKind::Directory,self.journal.as_ref(),&self.lookup_cache) {
            Ok(op)=>op.kind(kind).follow_final(follow).access(access),
            Err(e)=>{self.mux.close_foreground();return Err(e);}
        };
        self.last_meta=ReplyMeta::default();
        self.state=State::Resolving(op);self.active_conflict=ActiveConflict::None;Ok(())
    }
    pub fn open_relative(&mut self,parent:FileId,path:&str,directory:bool)->Result<(),Error>{self.open_relative_options(parent,path,if directory{OpenKind::Directory}else{OpenKind::Regular},true)}
    pub fn open_relative_options(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool)->Result<(),Error>{
        self.open_relative_authorized(parent,path,kind,follow,None)
    }
    pub fn open_relative_checked(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.open_relative_authorized(parent,path,kind,follow,Some(access))
    }
    fn open_relative_authorized(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle){return Err(Error::State)}
        if self.kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        let number=self.files[self.index(parent)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let path=crate::path::prepare_relative(path)?;
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources))}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let (port,ranges)=self.mux.open_foreground()?;
        let op=match super::resolve::Resolve::start_at(port,ranges,number,path,kind==OpenKind::Directory,self.journal.as_ref(),&self.lookup_cache) {
            Ok(op)=>op.kind(kind).follow_final(follow).access(access),
            Err(e)=>{self.mux.close_foreground();return Err(e);}
        };
        self.last_meta=ReplyMeta::default();
        self.state=State::Resolving(op);self.active_conflict=ActiveConflict::None;Ok(())
    }
    pub fn readlink(&mut self,directory:FileId,name:&str)->Result<(),Error>{
        super::namespace::validate_name(name.as_bytes())?;
        if !matches!(self.state,State::Idle){return Err(Error::State)}
        if self.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let number=self.files[self.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let (port,ranges)=self.mux.open_foreground()?;
        let reader=if let Some(j)=&self.journal{InspectFile::owned_directory(port,ranges,number,j)}else{InspectFile::admitted_directory(port,ranges,number)};
        let op=reader.and_then(|r|InspectDirectory::with_reader(r,name.as_bytes()));
        match op {
            Ok(op)=>{self.state=State::LinkLookup(op);self.active_conflict=ActiveConflict::None;Ok(())},
            Err(e)=>{self.mux.close_foreground();Err(e)}
        }
    }
    pub fn read_directory(&mut self,id:FileId,cursor:Option<crate::DirectoryCursor>)->Result<(),Error>{
        if !matches!(self.state,State::Idle){return Err(Error::State)}
        let index=self.index(id)?;if self.kind(id)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let dir_version=self.files[index].dir_version;
        let offset=if let Some(cursor)=cursor{if cursor.file!=id||cursor.version!=dir_version{return Err(Error::State)}cursor.offset}else{0};
        let file=self.files[index].file.as_ref().ok_or(Error::State)?;
        if offset>=file.inode.size||file.inode.size%4096!=0{return Err(Error::Corrupt)}
        if let Some((number,block,bytes))=&self.directory_cache{if *number==file.inode.number&&*block==offset/4096{
            let (entries,next)=crate::listing::page(bytes,&file.inode,self.mux.ranges.inodes,(offset%4096) as u32)?;
            let next=offset/4096*4096+u64::from(next);
            let event=SessionEvent::Directory{file:id,entries,next:if next<file.inode.size{Some(crate::DirectoryCursor{file:id,version:dir_version,offset:next})}else{None}};
            self.state=State::DirectoryReady(event);self.active_conflict=ActiveConflict::None;return Ok(())
        }}
        let (port,ranges)=self.mux.open_foreground()?;
        let file=self.files[index].file.take().ok_or(Error::State)?;
        let mut handle=resume(port,ranges,file);
        if let Err(error)=handle.read_at(offset/4096*4096,4096){
            let (_,_,file)=park(handle)?;self.files[index].file=Some(file);
            self.mux.close_foreground();return Err(error)
        }
        self.state=State::DirectoryRead(handle,id,offset);self.active_conflict=ActiveConflict::None;Ok(())
    }
    pub fn read_at(&mut self,id:FileId,offset:u64,length:usize)->Result<(),Error> {
        if !matches!(self.state,State::Idle){return Err(Error::State);}
        let index=self.index(id)?;
        if self.kind(id)?!=FileKind::Regular{return Err(Error::Unsupported);}
        if length>crate::MAX_READ_BYTES{return Err(Error::Unsupported);}
        let (port,ranges)=self.mux.open_foreground()?;
        let file=self.files[index].file.take().ok_or(Error::State)?;
        let mut handle=resume(port,ranges,file);
        if let Err(error)=handle.read_at(offset,length) {
            let (_,_,file)=park(handle)?;self.files[index].file=Some(file);
            self.mux.close_foreground();return Err(error);
        }
        self.state=State::Reading(handle,id);self.active_conflict=ActiveConflict::None;Ok(())
    }
    fn final_orphan(&self,index:usize)->Option<(u32,u64,u32)>{
        let number=self.files[index].file.as_ref()?.inode.number;
        let orphan=self.orphans.iter().find(|&&(n,_,_)|n==number).copied()?;
        if self.files.iter().enumerate().any(|(i,e)|i!=index&&e.file.as_ref().is_some_and(|p|p.inode.number==number)){return None}
        Some(orphan)
    }
    /// Ordinary closes complete immediately if no demand read lane targets `id`.
    /// Closing the final orphan alias starts journaled reclamation; poll until
    /// Closed before releasing the session.
    pub fn close(&mut self,id:FileId)->Result<(),Error> {
        if !matches!(self.state,State::Idle){return Err(Error::State);}
        if self.mux.demand_read_on_file(id){return Err(Error::State);}
        let index=self.index(id)?;
        if let Some((number,seconds,ns))=self.final_orphan(index){
            if self.mux.has_demand_reads(){return Err(Error::State);}
            self.invalidate_namespace_caches();
            let (port,_)=self.mux.open_foreground()?;
            let owner=match self.journal.take() {
                Some(j)=>j.bind(port),
                None=>{self.mux.close_foreground();return Err(Error::State);}
            };
            let limit=(self.orphans.len()+2).clamp(64,4096);
            let op=match crate::ReclaimOrphan::selected(owner,number,limit,seconds,ns) {
                Ok(op)=>op.with_partial(),
                Err(e)=>{self.mux.close_foreground();return Err(e);}
            };
            self.state=State::Reclaiming(op,Some(id));
            self.active_conflict=ActiveConflict::All;
            return Ok(())
        }
        self.files.swap_remove(index);Ok(())
    }

    fn bump_directory_versions(&mut self, refresh: &RefreshSet) -> Result<(), Error> {
        if !refresh.mutates_directory() {
            return Ok(());
        }
        self.version = self.version.checked_add(1).ok_or(Error::State)?;
        for entry in &mut self.files {
            if let Some(ref parked) = entry.file {
                let ino = parked.inode.number;
                if ino != 0 && refresh.numbers.contains(&ino) {
                    entry.dir_version = entry.dir_version.wrapping_add(1);
                }
            }
        }
        Ok(())
    }

    fn after_commit(&mut self, done: crate::Committed<MuxPort>, refresh: RefreshSet, freed_blocks: bool) -> Result<Option<SessionEvent>, Error> {
        if done.is_deferred() {
            let (mut image, blocks) = done.into_deferred();
            if freed_blocks {
                image.pending_has_freed = true;
            }
            self.mux.update_overlay(&blocks);
            self.bump_directory_versions(&refresh)?;
            let (port, mut journal) = image.lease();
            journal.compound_tx = self.compound_tx;
            if refresh.numbers[0] == 0 {
                let SessionEvent::Closed(id) = refresh.event else { return Err(Error::State); };
                let index = self.index(id)?;
                self.files.swap_remove(index);
                self.journal = Some(journal);
                drop(port);
                self.return_idle();
                return Ok(Some(SessionEvent::Closed(id)));
            }
            let orphan = self.orphans.iter().any(|&(n, _, _)| n == refresh.numbers[0]);
            let reader = ReadInode::start_owned(port, refresh.numbers[0], &journal.superblock, orphan)?;
            self.journal = Some(journal);
            self.state = State::Refresh(reader, refresh);
            return Ok(None);
        }
        if self.lazy_checkpoint {
            self.state = State::AsyncCheckpoint(done.async_checkpoint()?, refresh);
        } else {
            self.state = State::Checkpoint(done.checkpoint()?, refresh);
        }
        Ok(None)
    }

    fn return_idle(&mut self) {
        self.mux.close_foreground();
        self.state=State::Idle;
        self.active_conflict=ActiveConflict::None;
    }

    fn start_orphan_drain(&mut self, port: MuxPort, journal: super::JournalLease) -> Result<(), Error> {
        let drain = self.orphan_drain.as_ref().ok_or(Error::State)?;
        let limit = (self.orphans.len() + 2).clamp(64, 4096);
        let op = crate::ReclaimOrphan::selected(
            journal.bind(port),
            drain.inode,
            limit,
            drain.seconds,
            drain.ns,
        )?.with_partial();
        self.state = State::Reclaiming(op, drain.close_file);
        self.active_conflict = ActiveConflict::All;
        Ok(())
    }

    /// Advance the active foreground state machine once without calling `mux.pump()`.
    pub(crate) fn poll_foreground(&mut self)->Result<Option<SessionEvent>,Error> {
        let res=self.poll_foreground_inner();
        if let Err(e)=&res {
            if matches!(self.state,State::Failed) {
                self.abort_journal();
                self.mux.mark_failed(*e);
            }
        }
        res
    }

    fn poll_foreground_inner(&mut self)->Result<Option<SessionEvent>,Error> {
        match core::mem::replace(&mut self.state,State::Failed) {
            State::Reclaiming(mut op,close_file)=>match op.poll()?{
                None=>{self.state=State::Reclaiming(op,close_file);Ok(None)},
                Some(done)=>{
                    if op.has_more_work() {
                        if self.orphan_drain.is_none() {
                            let id=close_file.ok_or(Error::State)?;
                            let number=self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode.number;
                            let &(_,seconds,ns)=self.orphans.iter().find(|&&(n,_,_)|n==number).ok_or(Error::State)?;
                            self.orphan_drain=Some(PendingOrphanDrain{inode:number,seconds,ns,close_file:Some(id),final_refresh:None});
                        }
                        let dummy=SessionEvent::Closed(close_file.unwrap_or(FileId{session:0,id:0}));
                        return self.after_commit(done,RefreshSet::one(0,dummy),true);
                    }
                    let drain=self.orphan_drain.take();
                    if let Some(id)=close_file {
                        let number=self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode.number;
                        self.orphans.retain(|&(n,_,_)|n!=number);
                        self.lookup_cache.invalidate_inode(number);
                        self.after_commit(done,RefreshSet::one(op.predecessor(),SessionEvent::Closed(id)),true)
                    } else {
                        let mut refresh=drain.and_then(|d|d.final_refresh).ok_or(Error::State)?;
                        let pred=op.predecessor();
                        if pred!=0&&!refresh.numbers.contains(&pred) {
                            if let Some(slot)=refresh.numbers.iter_mut().find(|n|**n==0) { *slot=pred; }
                        }
                        self.after_commit(done,refresh,true)
                    }
                },
            },
            State::FlushingPending(mut commit, followup)=>match commit.poll()? {
                None=>{self.state=State::FlushingPending(commit,followup);Ok(None)},
                Some(done)=>{
                    self.state=State::AsyncFlushHome(done.async_checkpoint()?,followup);
                    Ok(None)
                },
            },
            State::AsyncFlushHome(mut op, followup)=>match op.poll()? {
                None=>{self.state=State::AsyncFlushHome(op,followup);Ok(None)},
                Some(mut image)=>{
                    self.mux.clear_overlay();
                    image.compound_tx = self.compound_tx;
                    match followup {
                        PendingFlushFollowup::Checkpoint(clean)=>{
                            self.state=State::FlushRing(image,clean,None,false);
                            Ok(None)
                        },
                        PendingFlushFollowup::Sync(id)=>{
                            let (port, journal)=image.lease();
                            self.journal=Some(journal);
                            drop(port);self.return_idle();
                            Ok(Some(SessionEvent::Synced(id)))
                        },
                        PendingFlushFollowup::Idle=>{
                            if image.ring_needs_checkpoint() {
                                self.active_conflict=ActiveConflict::JournalFlush;
                                self.state=State::FlushRing(image,false,None,false);
                                return Ok(None);
                            }
                            let (port, journal)=image.lease();
                            self.journal=Some(journal);
                            drop(port);self.return_idle();
                            Ok(None)
                        },
                    }
                },
            },
            State::DirtyFinishing(mut op,refresh)=>match op.poll()?{
                None=>{self.state=State::DirtyFinishing(op,refresh);Ok(None)},
                Some(done)=>{
                    let (port,mut journal)=done.image.lease();
                    journal.compound_tx=self.compound_tx;
                    if self.orphan_drain.is_some() {
                        self.start_orphan_drain(port,journal)?;
                        return Ok(None);
                    }
                    let Some(refresh)=refresh else {
                        self.journal=Some(journal);
                        drop(port);self.return_idle();
                        return Ok(None);
                    };
                    if refresh.numbers[0]==0{
                        let SessionEvent::Closed(id)=refresh.event else{return Err(Error::State)};
                        let index=self.index(id)?;self.files.swap_remove(index);self.journal=Some(journal);
                        drop(port);self.return_idle();
                        return Ok(Some(SessionEvent::Closed(id)))
                    }
                    let orphan=self.orphans.iter().any(|&(n,_,_)|n==refresh.numbers[0]);
                    let reader=ReadInode::start_owned(port,refresh.numbers[0],&journal.superblock,orphan)?;
                    self.journal=Some(journal);self.state=State::Refresh(reader,refresh);Ok(None)
                },
            },
            State::FlushRing(mut image,clean,refresh,submitted)=>{
                if !submitted {
                    image.device.set_io_class(aluminos_block::IoClass::Sync);
                    image.device.try_flush().map_err(Error::Io)?;
                    self.state=State::FlushRing(image,clean,refresh,true);
                    Ok(None)
                } else {
                    match image.device.poll().map_err(Error::Io)? {
                        None=>{self.state=State::FlushRing(image,clean,refresh,true);Ok(None)},
                        Some(Completion::Flush)=>{
                            let resume=if let Some(ring)=image.active_ring {
                                [ring.last_seq.wrapping_add(2),ring.next_block as u32]
                            } else {
                                [image.parameters[4] as u32,image.parameters[2] as u32]
                            };
                            let durable=crate::ReplayDurable::from_flushed(image,resume);
                            self.state=if clean {
                                State::Finishing(durable.finish()?,refresh)
                            } else {
                                State::DirtyFinishing(durable.keep_dirty()?,refresh)
                            };
                            Ok(None)
                        },
                        _=>Err(Error::Corrupt),
                    }
                }
            },
            State::AsyncCheckpoint(mut op,refresh)=>match op.poll()? {
                None=>{self.state=State::AsyncCheckpoint(op,refresh);Ok(None)},
                Some(mut image)=>{
                    if image.pending_tx.is_empty() {
                        self.mux.clear_overlay();
                    }
                    image.compound_tx=self.compound_tx;
                    self.bump_directory_versions(&refresh)?;
                    if image.pending_tx.is_empty() && image.ring_needs_checkpoint() {
                        self.active_conflict=ActiveConflict::JournalFlush;
                        self.state=State::FlushRing(image,false,Some(refresh),false);
                        return Ok(None);
                    }
                    let (port,journal)=image.lease();
                    if self.orphan_drain.is_some() {
                        self.start_orphan_drain(port,journal)?;
                        return Ok(None);
                    }
                    if refresh.numbers[0]==0 {
                        let SessionEvent::Closed(id)=refresh.event else{return Err(Error::State)};
                        let index=self.index(id)?;self.files.swap_remove(index);self.journal=Some(journal);
                        drop(port);self.return_idle();
                        return Ok(Some(SessionEvent::Closed(id)));
                    }
                    let orphan=self.orphans.iter().any(|&(n,_,_)|n==refresh.numbers[0]);
                    let reader=ReadInode::start_owned(port,refresh.numbers[0],&journal.superblock,orphan)?;
                    self.journal=Some(journal);self.state=State::Refresh(reader,refresh);Ok(None)
                },
            },
            State::Sync(mut port,id,number,submitted)=>{
                if !submitted {
                    port.set_io_class(aluminos_block::IoClass::Sync);
                    port.try_flush().map_err(Error::Io)?;self.state=State::Sync(port,id,number,true);Ok(None)
                }else{match port.poll().map_err(Error::Io)? {
                    None=>{self.state=State::Sync(port,id,number,true);Ok(None)},
                    Some(Completion::Flush)=>{drop(port);self.return_idle();Ok(Some(SessionEvent::Synced(id)))},
                    _=>Err(Error::Corrupt),
                }}
            },
            State::LinkLookup(mut lookup)=>match lookup.poll(){
                Ok(None)=>{self.state=State::LinkLookup(lookup);Ok(None)},
                Ok(Some(number))=>{let (port,ranges)=lookup.into_admitted()?;self.state=State::LinkRead(super::readlink::ReadLink::start(port,ranges,number,self.journal.as_ref())?);Ok(None)},
                Err(Error::NotFound)=>{let (port,_)=lookup.into_admitted()?;drop(port);self.return_idle();Err(Error::NotFound)},
                Err(e)=>Err(e),
            },
            State::LinkRead(mut op)=>match op.poll(){
                Ok(None)=>{self.state=State::LinkRead(op);Ok(None)},
                Ok(Some(bytes))=>{let (port,_)=op.into_parts()?;drop(port);self.return_idle();Ok(Some(SessionEvent::ReadLink(bytes)))},
                Err(e @ (Error::Unsupported|Error::NotSymlink))=>{let (port,_)=op.into_parts()?;drop(port);self.return_idle();Err(e)},
                Err(e)=>Err(e),
            },
            State::Creating(mut op,parent,directory)=>match op.poll(){
                Ok(None)=>{self.state=State::Creating(op,parent,directory);Ok(None)},
                Ok(Some(done))=>{
                    if let Some(g)=op.allocated_inode_group(){self.inode_group_hint=g;}
                    if let Some(g)=op.allocated_block_group(){self.alloc_group_hint=g;}
                    let created_inode = op.inode();
                    self.lookup_cache.invalidate_inode(created_inode);
                    self.after_commit(done,RefreshSet::one(parent,SessionEvent::Created{directory,inode:created_inode}),false)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)}
            },
            State::ChangingMode(mut op,number,id)=>match op.poll(){
                Ok(None)=>{self.state=State::ChangingMode(op,number,id);Ok(None)},
                Ok(Some(done))=>self.after_commit(done,RefreshSet::one(number,SessionEvent::ModeChanged(id)),false),
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)},
            },
            State::Truncating(mut op,number,size,id,seconds,ns)=>match op.poll() {
                Ok(None)=>{self.state=State::Truncating(op,number,size,id,seconds,ns);Ok(None)},
                Ok(Some(done))=>{
                    if op.has_more_work() {
                        self.continue_truncate=Some(ContinueTruncate{inode:number,target_size:size,file:id,seconds,ns});
                    }
                    self.after_commit(done,RefreshSet::one(number,SessionEvent::Truncated{file:id,size}),true)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)},
            },
            State::Appending(mut op,number,bytes,id,next)=>match op.poll() {
                Ok(None)=>{self.state=State::Appending(op,number,bytes,id,next);Ok(None)},
                Ok(Some(done))=>{
                    if let Some(group)=op.allocated_group(){self.alloc_group_hint=group;}
                    self.after_commit(done,RefreshSet::write(number,bytes,id,next),false)
                },
                Err(error)=>{
                    let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}
                    Err(error)
                },
            },
            State::WritingBatch(mut op,numbers,bytes)=>match op.poll() {
                Ok(None)=>{self.state=State::WritingBatch(op,numbers,bytes);Ok(None)},
                Ok(Some(done))=>{
                    if let Some(group)=op.allocated_group(){self.alloc_group_hint=group;}
                    self.after_commit(done,RefreshSet::batch(numbers,bytes),false)
                },
                Err(error)=>{
                    let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}
                    Err(error)
                },
            },
            State::Unlinking(mut op,parent,directory)=>match op.poll() {
                Ok(None)=>{self.state=State::Unlinking(op,parent,directory);Ok(None)},
                Ok(Some(done))=>{
                    self.last_meta.last_unlinked = op.last_unlinked();
                    if let Some((orphan_ino,seconds,ns))=op.orphan_reclaim_pending() {
                        self.lookup_cache.invalidate_inode(orphan_ino);
                        self.last_meta.inodes=[orphan_ino,0];
                        let final_refresh=RefreshSet::pair(parent,0,SessionEvent::Unlinked{directory});
                        self.orphan_drain=Some(PendingOrphanDrain{inode:orphan_ino,seconds,ns,close_file:None,final_refresh:Some(final_refresh)});
                        return self.after_commit(done,RefreshSet::one(parent,SessionEvent::Unlinked{directory}),false);
                    }
                    if let Some(orphan)=op.retained(){self.orphans.push(orphan);}
                    let removed = op.removed_inode().unwrap_or(0);
                    if removed != 0 {self.lookup_cache.invalidate_inode(removed);}
                    let target = op.target()?;
                    self.last_meta.inodes = [removed, 0];
                    let refresh=RefreshSet::pair(parent,target,SessionEvent::Unlinked{directory});
                    self.after_commit(done,refresh,true)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)},
            },
            State::Linking(mut op,parents,directory)=>match op.poll() {
                Ok(None)=>{self.state=State::Linking(op,parents,directory);Ok(None)},
                Ok(Some(done))=>{
                    let target = op.target()?;
                    self.last_meta.inodes = [target, 0];
                    let refresh=RefreshSet::pair(parents[1],target,SessionEvent::Linked{directory});
                    self.after_commit(done,refresh,false)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)},
            },
            State::Renaming(mut op,parent,directory)=>match op.poll() {
                Ok(None)=>{
                    if op.noop(){
                        self.last_meta.inodes = [op.target().unwrap_or(0), 0];
                        self.journal=op.take_journal();let (port,_)=op.into_unmodified()?;
                        drop(port);self.return_idle();Ok(Some(SessionEvent::Renamed{directory}))
                    }else{self.state=State::Renaming(op,parent,directory);Ok(None)}
                },
                Ok(Some(done))=>{
                    self.last_meta.last_unlinked = op.last_unlinked();
                    if let Some((orphan_ino,seconds,ns))=op.orphan_reclaim_pending() {
                        let moved=op.target()?;
                        self.lookup_cache.invalidate_inode(orphan_ino);
                        self.last_meta.inodes=[moved,orphan_ino];
                        let final_refresh=RefreshSet::quad(parent[0],moved,if parent[1]!=parent[0]{parent[1]}else{0},0,SessionEvent::Renamed{directory});
                        self.orphan_drain=Some(PendingOrphanDrain{inode:orphan_ino,seconds,ns,close_file:None,final_refresh:Some(final_refresh)});
                        let step_refresh=RefreshSet::pair(parent[0],if parent[1]!=parent[0]{parent[1]}else{0},SessionEvent::Renamed{directory});
                        return self.after_commit(done,step_refresh,false);
                    }
                    if let Some(orphan)=op.retained(){self.orphans.push(orphan);}
                    let moved = op.target()?;
                    let victim_ino = op.victim_inode();
                    let freed = op.freed_blocks();
                    if victim_ino != 0 {
                        self.lookup_cache.invalidate_inode(victim_ino);
                    }
                    self.last_meta.inodes = [moved, victim_ino];
                    let refresh=RefreshSet::quad(parent[0],moved,if parent[1]!=parent[0]{parent[1]}else{0},op.victim(),SessionEvent::Renamed{directory});
                    self.after_commit(done,refresh,freed)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((port,_))=op.into_unmodified(){self.journal=journal;drop(port);self.return_idle();}Err(error)},
            },
            State::Checkpoint(mut op,refresh)=>match op.poll()? {
                None=>{self.state=State::Checkpoint(op,refresh);Ok(None)},
                Some(done)=>{
                    self.bump_directory_versions(&refresh)?;
                    self.state=if !self.orphans.is_empty()||self.orphan_drain.is_some(){State::DirtyFinishing(done.keep_dirty()?,Some(refresh))}else{State::Finishing(done.finish()?,Some(refresh))};Ok(None)
                },
            },
            State::Finishing(mut op,refresh)=>match op.poll()? {
                None=>{self.state=State::Finishing(op,refresh);Ok(None)},
                Some(done)=>{let (port,_)=done.into_admitted();
                    let Some(refresh)=refresh else {
                        drop(port);self.return_idle();return Ok(None);
                    };
                    if let SessionEvent::Closed(id)=refresh.event {let index=self.index(id)?;self.files.swap_remove(index);drop(port);self.return_idle();return Ok(Some(SessionEvent::Closed(id)))}
                    self.state=State::Refresh(ReadInode::start(port,refresh.numbers[0])?,refresh);Ok(None)},
            },
            State::Refresh(mut op,mut refresh)=>match op.poll()? {
                None=>{self.state=State::Refresh(op,refresh);Ok(None)},
                Some(inode)=>{
                    let (port, view) = op.into_parts();
                    self.lookup_cache.set_authority(&view);
                    self.lookup_cache.remember(&inode);
                    let active=match &refresh.event{SessionEvent::Written{file,..}=>Some(self.index(*file)?),_=>None};
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    for (i,entry) in self.files.iter_mut().enumerate() {
                        if Some(i)==active||entry.file.as_ref().is_some_and(|p|p.inode.number==inode.number) {
                            entry.file=Some(Parked{inode:inode.clone(),depth,cache:Vec::new()});
                        }
                    }
                    refresh.next+=1;while refresh.next<refresh.numbers.len()&&refresh.numbers[refresh.next]==0{refresh.next+=1;}
                    if refresh.next<refresh.numbers.len()&&refresh.numbers[refresh.next]!=0 {
                        let number=refresh.numbers[refresh.next];let reader=if let Some(journal)=&self.journal{
                            ReadInode::start_owned(port,number,&journal.superblock,self.orphans.iter().any(|&(n,_,_)|n==number))?
                        }else{ReadInode::start(port,number)?};
                        self.state=State::Refresh(reader,refresh);Ok(None)
                    }else{
                        if let Some(cont)=self.continue_truncate.take() {
                            let index=self.index(cont.file)?;
                            let snapshot=self.files[index].file.as_mut().ok_or(Error::State)?.read_snapshot()?;
                            let ranges=self.mux.ranges.try_copy()?;
                            let op=resume(port,ranges,snapshot).truncate(cont.target_size,cont.seconds,cont.ns)?.with_partial();
                            let op=if let Some(journal)=self.journal.take(){op.with_journal(journal,self.orphans.iter().any(|&(n,_,_)|n==cont.inode))}else{op};
                            self.state=State::Truncating(op,cont.inode,cont.target_size,cont.file,cont.seconds,cont.ns);
                            self.active_conflict=ActiveConflict::Inode(cont.inode);
                            return Ok(None);
                        }
                        if let SessionEvent::Closed(id)=refresh.event{let index=self.index(id)?;self.files.swap_remove(index);}
                        drop(port);self.return_idle();Ok(Some(refresh.event))
                    }
                },
            },
            State::Stat(mut op)=>match op.poll(self.journal.as_ref(),&mut self.lookup_cache){
                Ok(None)=>{self.state=State::Stat(op);Ok(None)},
                Ok(Some((port,_,inode)))=>{
                    self.last_meta.traversed_symlink = op.traversed_symlink();
                    let number=inode.number;
                    drop(port);self.return_idle();
                    self.prefetch_inode_chunk(number);
                    Ok(Some(SessionEvent::Metadata(inode.metadata())))
                },
                Err(e @ (Error::Denied|Error::NotFound|Error::NotDirectory|Error::Unsupported|Error::SymlinkLoop))=>{
                    self.last_meta.traversed_symlink = op.traversed_symlink();
                    let (port,_)=op.into_idle()?;drop(port);self.return_idle();Err(e)
                },
                Err(e)=>Err(e),
            },
            State::Resolving(mut op)=>match op.poll(self.journal.as_ref(),&mut self.lookup_cache){
                Ok(None)=>{self.state=State::Resolving(op);Ok(None)},
                Ok(Some((port,_,inode)))=>{
                    self.last_meta.traversed_symlink = op.traversed_symlink();
                    let number=inode.number;
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let id=FileId{session:self.identity,id:self.next};self.next+=1;
                    let metadata=inode.metadata();
                    self.read_ahead.reset_inode_on_open(number);
                    self.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(Parked{inode,depth,cache:Vec::new()}),dir_version:0});
                    drop(port);self.return_idle();
                    self.prefetch_inode_chunk(number);
                    Ok(Some(SessionEvent::Opened(id,metadata)))
                },
                Err(e @ (Error::Denied|Error::NotFound|Error::NotDirectory|Error::Unsupported|Error::SymlinkLoop))=>{
                    self.last_meta.traversed_symlink = op.traversed_symlink();
                    let (port,_)=op.into_idle()?;drop(port);self.return_idle();Err(e)
                },
                Err(e)=>Err(e),
            },
            State::Opening(mut op)=>match op.poll() {
                Ok(None)=>{self.state=State::Opening(op);Ok(None)},
                Ok(Some(inode))=>{
                    let number=inode.number;
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let port=op.into_device();
                    if inode.flags&0x80000==0||!matches!(inode.mode&0xf000,0x8000|0x4000)||inode.size.div_ceil(4096)>u64::from(u32::MAX)||depth>5 {
                        drop(port);self.return_idle();return Err(Error::Unsupported);
                    }
                    let id=FileId{session:self.identity,id:self.next};self.next+=1;
                    let metadata=inode.metadata();
                    self.read_ahead.reset_inode_on_open(number);
                    self.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(Parked{inode,depth,cache:Vec::new()}),dir_version:0});
                    drop(port);self.return_idle();
                    self.prefetch_inode_chunk(number);
                    Ok(Some(SessionEvent::Opened(id,metadata)))
                },
                Err(Error::NotFound)=>{let port=op.into_device();drop(port);self.return_idle();Err(Error::NotFound)},
                Err(error)=>Err(error),
            },
            State::BatchStat(mut batch) => {
                loop {
                    match batch.reader.poll() {
                        Ok(None) => {
                            self.state = State::BatchStat(batch);
                            return Ok(None);
                        }
                        Ok(Some(inode)) => {
                            batch.results.push(inode.metadata());
                        }
                        Err(Error::NotFound | Error::Unsupported) => {}
                        Err(error) => return Err(error),
                    }
                    let port = batch.reader.into_device();
                    let Some((idx, number)) = self.next_batch_stat_inode(&batch.inodes, batch.next) else {
                        drop(port);
                        self.return_idle();
                        return Ok(Some(SessionEvent::BatchMetadata(batch.results)));
                    };
                    batch.next = idx + 1;
                    match self.start_batch_stat_reader(port, number) {
                        Ok(reader) => {
                            batch.reader = reader;
                        }
                        Err(error) => return Err(error),
                    }
                }
            },
            State::DirectoryReady(event)=>{
                self.state=State::Idle;self.active_conflict=ActiveConflict::None;
                if let SessionEvent::Directory{ref entries,..}=event {
                    for entry in entries {
                        if entry.name.as_slice()!=b"."&&entry.name.as_slice()!=b".." {
                            self.prefetch_inode_chunk(entry.inode);
                        }
                    }
                }
                Ok(Some(event))
            },
            State::DirectoryRead(mut handle,id,offset)=>match handle.poll_read()?{
                None=>{self.state=State::DirectoryRead(handle,id,offset);Ok(None)},
                Some(bytes)=>{
                    // The device read completed. Return its handle and foreground
                    // lane before propagating a directory format error, just as
                    // for a cached page. A failed poll_read above remains fatal.
                    let (port,_,file)=park(handle)?;
                    let index=self.index(id)?;
                    let dir_version=self.files[index].dir_version;
                    self.files[index].file=Some(file);
                    drop(port);
                    self.return_idle();
                    let inode=&self.files[index].file.as_ref().ok_or(Error::State)?.inode;
                    let (entries,next)=crate::listing::page(&bytes,inode,self.mux.ranges.inodes,(offset%4096) as u32)?;
                    let next=offset/4096*4096+u64::from(next);
                    let size=inode.size;
                    self.directory_cache=Some((inode.number,offset/4096,bytes));
                    for entry in &entries {
                        if entry.name.as_slice()!=b"."&&entry.name.as_slice()!=b".." {
                            self.prefetch_inode_chunk(entry.inode);
                        }
                    }
                    Ok(Some(SessionEvent::Directory{file:id,entries,next:if next<size{Some(crate::DirectoryCursor{file:id,version:dir_version,offset:next})}else{None}}))
                },
            },
            State::Reading(mut handle,id)=>match handle.poll_read()? {
                None=>{self.state=State::Reading(handle,id);Ok(None)},
                Some(bytes)=>{
                    let (port,_,file)=park(handle)?;
                    let index=self.index(id)?;self.files[index].file=Some(file);
                    drop(port);self.return_idle();
                    Ok(Some(SessionEvent::Read(bytes)))
                },
            },
            State::Idle=>{self.state=State::Idle;Err(Error::State)},
            State::Failed=>Err(Error::State),
        }
    }

    pub fn poll(&mut self)->Result<Option<SessionEvent>,Error> {
        if matches!(self.state, State::Sync(_, _, _, false)) {
            let _ = self.poll_foreground()?;
            if let Err(e) = self.mux.submit_pending() {
                self.abort_journal();
                self.state = State::Failed;
                return Err(e);
            }
            return Ok(None);
        }
        let max_steps = if matches!(
            self.state,
            State::Stat(..)
                | State::Resolving(..)
                | State::Opening(..)
                | State::Reading(..)
                | State::DirectoryRead(..)
                | State::LinkLookup(..)
                | State::LinkRead(..)
                | State::Creating(..)
                | State::Unlinking(..)
                | State::WritingBatch(..)
                | State::Appending(..)
                | State::Truncating(..)
                | State::Refresh(..)
                | State::FlushingPending(..)
                | State::AsyncFlushHome(..)
        ) {
            32
        } else {
            1
        };
        for _ in 0..max_steps {
            if let Some(ev)=self.poll_foreground()? {return Ok(Some(ev))}
            if matches!(self.state,State::Idle|State::Failed) {return Ok(None)}
            match self.mux_pump() {
                Ok(PumpResult::Foreground) => {
                    if max_steps == 1 {
                        return self.poll_foreground();
                    }
                }
                Ok(_) => return Ok(None),
                Err(e) => {
                    self.state = State::Failed;
                    return Err(e);
                }
            }
        }
        Ok(None)
    }
}
