#![forbid(unsafe_code)]
//! Single device owner and bounded open-inode table. No lock or I/O wait.
//! Canonical path lookup and explicitly enabled synchronous durable mutations.
extern crate alloc;
#[path="parallel_read.rs"]
mod parallel_read;
#[path="readahead.rs"]
mod readahead;
use super::{ReadHandle,Reading};
use super::namespace::Kind;
use crate::{OpenKind,Error,Inode,ReadInode,ReservedRanges,InspectDirectory,InspectFile};
use aluminos_block::{BlockDevice,Completion};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64,Ordering};
pub const MAX_OPEN_FILES: usize = 1024;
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
struct Entry {id:u64,file:Option<Parked>,sequential:readahead::Sequential}
struct RefreshSet {numbers:[u32;4],next:usize,event:SessionEvent}
impl RefreshSet {
    fn write(number:u32,bytes:usize,file:FileId,next:u64)->Self {Self{numbers:[number,0,0,0],next:0,event:SessionEvent::Written{file,bytes,next}}}
}
enum State<D:BlockDevice> {
    Sync(D,ReservedRanges,FileId,bool),
    Reclaiming(crate::ReclaimOrphan<D>,FileId),DirtyFinishing(crate::FinishCheckpoint<D>,RefreshSet),
    Parallel(parallel_read::Batch<D>),
    Idle(D,ReservedRanges),Opening(ReadInode<D>,ReservedRanges),
    Creating(crate::Create<D>,u32,FileId),
    LinkLookup(InspectDirectory<D>),LinkRead(super::readlink::ReadLink<D>),
    Truncating(crate::Truncate<D>,u32,u64,FileId),
    ChangingMode(super::chmod::Chmod<D>,u32,FileId),
    Appending(crate::Append<D>,u32,usize,FileId,u64),
    Renaming(crate::Rename<D>,[u32;2],FileId),Linking(crate::Link<D>,[u32;2],FileId),Unlinking(crate::Unlink<D>,u32,FileId),
    Checkpoint(crate::ReplayWrite<D>,RefreshSet),Finishing(crate::FinishRecovery<D>,RefreshSet),
    Refresh(ReadInode<D>,ReservedRanges,RefreshSet),
    DirectoryReady(D,ReservedRanges,SessionEvent),
    DirectoryRead(ReadHandle<D>,usize,u64),
    Stat(super::resolve::Resolve<D>),
    Reading(ReadHandle<D>,usize),Resolving(super::resolve::Resolve<D>),Failed,
}
pub enum SessionEvent {ModeChanged(FileId),Path(alloc::vec::Vec<u8>),Metadata(crate::Metadata),Directory{file:FileId,entries:Vec<crate::DirectoryEntry>,next:Option<crate::DirectoryCursor>},ReadLink(Vec<u8>),Created{directory:FileId,inode:u32},Closed(FileId),Truncated{file:FileId,size:u64},Opened(FileId,crate::Metadata),Read(aluminos_block::ReadBuffer),Written{file:FileId,bytes:usize,next:u64},Synced(FileId),Renamed{directory:FileId},Linked{directory:FileId},Unlinked{directory:FileId}}
pub struct ReadSession<D:BlockDevice> {read_ahead:readahead::History,lookup_cache:super::lookup_cache::LookupCache,directory_cache:Option<(u32,u64,aluminos_block::ReadBuffer)>,version:u64,state:State<D>,files:Vec<Entry>,identity:u64,next:u64,journal:Option<super::JournalLease>,orphans:Vec<(u32,u64,u32)>,alloc_group_hint:u32}
/// Explicit write capability over the same bounded open-handle table. One
/// operation owns the device at a time; Written is published only after commit,
/// checkpoint barriers and checksum-validated inode refresh. Retained unlink
/// keeps the volume dirty until the last descriptor closes. While an orphan
/// is live, reads, opens, in-place writes, bounded append/shrink, sync and close
/// remain available, as do rename, hardlink and unlink of other files.
/// This conservative write policy is synchronous, not a writeback cache.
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
    /// Activate hardware interrupts on the underlying block device while idle.
    pub fn activate_interrupts(&mut self)->Result<(),Error> {
        let State::Idle(device,_) = &mut self.session.state else { return Err(Error::State) };
        device.activate_interrupts().map_err(Error::Io)
    }
    pub fn append(&mut self,id:FileId,input:&[u8],seconds:u64,ns:u32)->Result<(),Error> {
        self.mutate(id,None,input,seconds,ns)
    }
    /// Persist ordinary access bits for the actual owner; no privileged bypass.
    pub fn chmod(&mut self,id:FileId,uid:u32,mode:u16,seconds:u64,ns:u32)->Result<(),Error>{
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State)}
        let inode=s.files[s.index(id)?].file.as_ref().ok_or(Error::State)?.inode.clone();
        super::chmod::validate(&inode,uid,mode,seconds,ns)?;
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed)else{unreachable!()};
        let number=inode.number;
        s.state=State::ChangingMode(super::chmod::Chmod::new(device,inode,ranges,s.journal.take(),uid,mode,seconds,ns),number,id);Ok(())
    }
    pub fn truncate(&mut self,id:FileId,size:u64,seconds:u64,ns:u32)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State);}
        if s.kind(id)?!=FileKind::Regular||size>u64::from(u32::MAX)*4096||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let index=s.index(id)?;let file=s.files[index].file.as_ref().ok_or(Error::State)?;
        if file.inode.raw[104..108]!=[0;4]||file.inode.raw[118..120]!=[0;2]{return Err(Error::Unsupported);}
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed) else{unreachable!()};
        let file=s.files[index].file.take().ok_or(Error::State)?;let number=file.inode.number;
        s.files[index].file=Some(Parked{inode:file.inode.clone(),depth:file.depth,cache:Vec::new()});
        let op=resume(device,ranges,file).truncate(size,seconds,ns)?;
        let op=if let Some(journal)=s.journal.take(){op.with_journal(journal,s.orphans.iter().any(|&(n,_,_)|n==number))}else{op};
        s.state=State::Truncating(op,number,size,id);Ok(())
    }
    pub fn create(&mut self,directory:FileId,name:&str,options:crate::CreateOptions)->Result<(),Error>{
        options.validate()?;super::namespace::validate_name(name.as_bytes())?;
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State)}
        if s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let number=s.files[s.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.number;
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed)else{unreachable!()};
        s.state=State::Creating(crate::Create::admitted(device,ranges,number,name.as_bytes(),options,s.journal.take())?,number,directory);Ok(())
    }
    pub fn symlink(&mut self,directory:FileId,name:&str,target:&[u8],options:crate::CreateOptions)->Result<(),Error>{
        options.validate()?;super::namespace::validate_name(name.as_bytes())?;let target=super::readlink::target(target)?;
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State)}
        if s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let number=s.files[s.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.number;
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed)else{unreachable!()};
        s.state=State::Creating(crate::Create::symlink_admitted(device,ranges,number,name.as_bytes(),options,s.journal.take(),target)?,number,directory);Ok(())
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
        if !matches!(s.state,State::Idle(..)){return Err(Error::State);}
        if s.kind(destination)?!=FileKind::Directory||s.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported);}
        super::namespace::validate_name(old.as_bytes())?;super::namespace::validate_name(new.as_bytes())?;
        if seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let index=s.index(directory)?;let number=s.files[index].file.as_ref().ok_or(Error::State)?.inode.number;
        let dest=s.files[s.index(destination)?].file.as_ref().ok_or(Error::State)?.inode.number;let parents=[number,dest];
        let mut open_inodes=Vec::new();
        if kind.removes()||kind==Kind::Replace {
            s.orphans.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            open_inodes.try_reserve_exact(s.files.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            for entry in &s.files{open_inodes.push(entry.file.as_ref().ok_or(Error::State)?.inode.number);}
        }
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed) else{unreachable!()};
        s.state=match kind {
            Kind::Link=>State::Linking(if let Some(journal)=s.journal.take(){crate::Link::owned(device,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns,journal)?}else{crate::Link::admitted(device,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns)?},parents,destination),
            Kind::Rename|Kind::Replace=>State::Renaming({let op=if let Some(journal)=s.journal.take(){crate::Rename::owned(device,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns,journal)?}else{crate::Rename::admitted(device,ranges,parents,old.as_bytes(),new.as_bytes(),seconds,ns)?};if kind==Kind::Replace{op.replacing(open_inodes)}else{op}},parents,directory),
            Kind::Unlink|Kind::Rmdir=>State::Unlinking({let op=if let Some(journal)=s.journal.take(){crate::Unlink::owned(device,ranges,number,old.as_bytes(),seconds,ns,open_inodes,journal)?}else{crate::Unlink::admitted(device,ranges,number,old.as_bytes(),seconds,ns,open_inodes)?};if kind==Kind::Rmdir{op.directory()}else{op}},number,directory),
        };Ok(())
    }
    /// All current writes are synchronous. Still submit a real device barrier;
    /// publishing Synced requires its completion, never just queue submission.
    pub fn fsync(&mut self,id:FileId)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State);}
        s.index(id)?;
        s.invalidate_namespace_caches();
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed) else {unreachable!()};
        s.state=State::Sync(device,ranges,id,false);Ok(())
    }
    /// With full data journaling this includes metadata needed to retrieve the
    /// data (and currently also timestamps), a stronger guarantee than required.
    pub fn fdatasync(&mut self,id:FileId)->Result<(),Error> {self.fsync(id)}
    fn mutate(&mut self,id:FileId,offset:Option<u64>,input:&[u8],seconds:u64,ns:u32)->Result<(),Error> {
        let s=&mut self.session;
        if !matches!(s.state,State::Idle(..)){return Err(Error::State);}
        let index=s.index(id)?;
        if s.kind(id)?!=FileKind::Regular{return Err(Error::Unsupported);}
        if input.is_empty()||input.len()>crate::MAX_WRITE_BYTES||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let length=s.len(id)?;
        let start=offset.unwrap_or(length);
        let next=start.checked_add(input.len() as u64).ok_or(Error::Unsupported)?;
        if next>u64::from(u32::MAX)*4096{return Err(Error::Unsupported);}
        let number=s.files[index].file.as_ref().ok_or(Error::State)?.inode.number;
        s.invalidate_data_write(number);
        let State::Idle(device,ranges)=core::mem::replace(&mut s.state,State::Failed) else {unreachable!()};
        let file=s.files[index].file.take().ok_or(Error::State)?;
        s.files[index].file=Some(Parked{inode:file.inode.clone(),depth:file.depth,cache:Vec::new()});
        let handle=resume(device,ranges,file);
        let op=handle.write_allocating_at(start,input,seconds,ns)?.with_group_hint(s.alloc_group_hint);
        let op=if let Some(journal)=s.journal.take(){op.with_journal(journal,s.orphans.iter().any(|&(n,_,_)|n==number))}else{op};
        s.state=State::Appending(op,number,input.len(),id,next);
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
    if handle.failed||handle.request.is_some()||handle.reader.pending.is_some(){return Err(Error::State);}
    let r=handle.reader;
    Ok((r.device,r.ranges,Parked{inode:r.inode,depth:r.root_depth,cache:r.cache}))
}
fn resume<D:BlockDevice>(device:D,ranges:ReservedRanges,file:Parked)->ReadHandle<D> {
    ReadHandle{reader:Reading{device,ranges,inode:file.inode,root_depth:file.depth,
        depth:file.depth,parent:0,logical:0,pending:None,last_data:None,full_blocks:false,batch_blocks:1,cache:file.cache,limit:1u64<<32,
        reserving:false,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()},
        request:None,failed:false}
}
impl<D:BlockDevice> ReadSession<D> {
    pub(crate) fn idle(&self)->bool{matches!(self.state,State::Idle(..))}
    pub(crate) fn begin_read_lane(&mut self,token:u64,id:FileId,offset:u64,length:usize)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)|State::Parallel(..)){return Err(Error::State)}
        let index=self.index(id)?;
        let file=self.files[index].file.as_ref().ok_or(Error::State)?;
        if file.inode.mode&0xf000!=0x8000||length>crate::MAX_READ_BYTES{return Err(Error::Unsupported)}
        // Validate the offset before transferring any ownership.
        if offset<file.inode.size&&length!=0&&offset/4096>u64::from(u32::MAX){return Err(Error::Unsupported)}
        if matches!(self.state,State::Idle(..)){
            let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
            self.state=State::Parallel(parallel_read::Batch::new(device,ranges));
        }
        let result=(||{
            let State::Parallel(batch)=&mut self.state else{unreachable!()};
            let ranges=batch.prepare()?;
            let file=self.files[index].file.as_mut().ok_or(Error::State)?.read_snapshot()?;
            let mut sequential=self.files[index].sequential;
            let max=readahead::maximum(batch.device.max_transfer_sectors());
            let stream=sequential.admit(offset,length,file.inode.size,max);
            let ahead=self.read_ahead.admit(file.inode.number,offset,length,file.inode.size,max).or(stream);
            let inode=file.inode.number;
            let size=file.inode.size;
            if batch.insert(token,index,file,ranges,offset,length,ahead.and_then(|w|w.tail(offset,length,size)))? {
                self.read_ahead.consume(inode,offset,length);
                if let Some(window)=ahead{self.read_ahead.remember(inode,window);}
            }
            self.files[index].sequential=sequential;
            Ok(())
        })();
        self.finish_read_batch();result
    }
    fn finish_read_batch(&mut self){
        if matches!(&self.state,State::Parallel(batch) if batch.empty()){
            let State::Parallel(batch)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
            self.state=State::Idle(batch.device,batch.ranges);
        }
    }
    /// Classify only states whose next poll has known software or I/O work.
    /// Mutating operations without a readiness contract remain cooperative.
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        use crate::ProgressState::{Ready,Cooperative};
        match &mut self.state {
            State::Idle(..)|State::DirectoryReady(..)=>Ok(Ready),
            State::Parallel(batch)=>batch.prepare_progress(),
            State::Reading(handle,_)|State::DirectoryRead(handle,..)=>crate::ProgressState::from_read_wait(handle.prepare_read_wait()),
            State::Opening(op,_)|State::Refresh(op,..)=>op.prepare_progress(),
            State::LinkLookup(op)=>op.prepare_progress(),
            State::LinkRead(op)=>op.prepare_progress(),
            State::Stat(op)|State::Resolving(op)=>op.prepare_progress(),
            State::Failed=>Err(Error::State),
            _=>Ok(Cooperative),
        }
    }
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        match &mut self.state {
            State::Parallel(batch)=>batch.prepare_read_wait(),
            State::Reading(handle,_)=>handle.prepare_read_wait(),
            State::Failed=>Err(Error::State),
            _=>Ok(true),
        }
    }
    // Mutations invalidate both namespace snapshots and sequential predictions.
    // The owner has drained speculative DMA before entering any mutation.
    fn invalidate_namespace_caches(&mut self){
        self.lookup_cache.clear();
        self.directory_cache=None;
        self.read_ahead.clear();
        for entry in &mut self.files {
            if let Some(file)=&mut entry.file {file.cache.clear();}
            entry.sequential=readahead::Sequential::default();
        }
    }
    fn invalidate_data_write(&mut self,written_inode:u32){
        // LookupCache holds inode metadata and admission authority as one epoch.
        self.lookup_cache.clear();
        // History holds at most 64 markers. Each consume removes one matching
        // marker across the entire file address range on our 64-bit targets.
        for _ in 0..64 {
            self.read_ahead.consume(written_inode,0,usize::MAX);
        }
        for entry in &mut self.files {
            if let Some(file)=&mut entry.file {
                if file.inode.number==written_inode {
                    file.cache.clear();
                    entry.sequential=readahead::Sequential::default();
                }
            }
        }
    }
    pub fn has_background_reads(&self)->bool{matches!(&self.state,State::Parallel(batch) if batch.has_background_reads())}
    pub fn cancel_background_reads(&mut self){
        if let State::Parallel(batch)=&mut self.state{batch.cancel_background_reads();}
        self.finish_read_batch();
    }
    pub(crate) fn poll_read_lanes(&mut self)->Result<Option<(u64,aluminos_block::ReadBuffer)>,Error>{
        let State::Parallel(batch)=&mut self.state else{return Err(Error::State)};
        let result=batch.poll()?;
        let result=if let Some((token,index,file,bytes))=result{
            let entry=self.files.get_mut(index).ok_or(Error::Corrupt)?;
            entry.file=Some(file);
            Some((token,bytes))
        }else{None};
        self.finish_read_batch();Ok(result)
    }

    /// Upgrade only an idle session whose transport can honor durability.
    /// Rejection returns the intact read session, including all open handles.
    pub fn into_writable(self)->Result<WriteSession<D>,Self> {
        match &self.state {
            State::Idle(device,_) if !device.geometry().read_only&&device.supports_flush()=>Ok(WriteSession{session:self}),
            _=>Err(self),
        }
    }
    /// Adopt a fully admitted idle handle. Device and range map remain unique;
    /// parked handles retain only inode identity and their bounded extent cache.
    pub fn from_handle(handle:ReadHandle<D>)->Result<(Self,FileId),Error> {
        let (device,ranges,file)=park(handle)?;
        let mut session=Self::empty(device,ranges)?;
        let id=FileId{session:session.identity,id:session.next};session.next+=1;
        session.files.try_reserve_exact(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        session.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(file)});
        Ok((session,id))
    }
    fn empty(device:D,ranges:ReservedRanges)->Result<Self,Error> {
        let identity=NEXT_SESSION.try_update(Ordering::Relaxed,Ordering::Relaxed,|id|id.checked_add(1)).map_err(|_|Error::State)?;
        Ok(Self{read_ahead:Default::default(),lookup_cache:Default::default(),directory_cache:None,version:0,state:State::Idle(device,ranges),files:Vec::new(),identity,next:1,journal:None,orphans:Vec::new(),alloc_group_hint:0})
    }
    /// Return the device only when every handle is closed and no I/O is owned.
    /// On rejection the caller gets the intact session back.
    pub fn release(self)->Result<D,Self> {
        if self.journal.is_some()||!self.files.is_empty()||!matches!(self.state,State::Idle(..)){return Err(self);}
        let State::Idle(device,_)=self.state else {unreachable!()};Ok(device)
    }
    fn index(&self,id:FileId)->Result<usize,Error> {
        if id.session!=self.identity{return Err(Error::State);}
        self.files.iter().position(|entry|entry.id==id.id).ok_or(Error::State)
    }
    /// Cached checksum-verified inode metadata. Durable mutations refresh all
    /// aliases before their completion event. No disk I/O or atime write here.
    pub fn metadata(&self,id:FileId)->Result<crate::Metadata,Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        Ok(self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode.metadata())
    }
    pub fn len(&self,id:FileId)->Result<u64,Error> {
        let index=self.index(id)?;
        if let Some(file)=&self.files[index].file {return Ok(file.inode.size);}
        if let State::Reading(handle,active)|State::DirectoryRead(handle,active,_)=&self.state {if *active==index{return Ok(handle.len());}}
        Err(Error::State)
    }
    pub fn kind(&self,id:FileId)->Result<FileKind,Error> {
        let index=self.index(id)?;
        let mode=if let Some(file)=&self.files[index].file{file.inode.mode}
            else if let State::Reading(handle,active)|State::DirectoryRead(handle,active,_)=&self.state {if *active!=index{return Err(Error::State);}handle.reader.inode.mode}
            else{return Err(Error::State);};
        match mode&0xf000 {0x8000=>Ok(FileKind::Regular),0x4000=>Ok(FileKind::Directory),_=>Err(Error::Corrupt)}
    }
    /// Reserve a descriptor slot's storage before a serialized create/open.
    /// The owner must not interleave requests before consuming this capacity.
    pub(crate) fn reserve_open_slot(&mut self)->Result<(),Error>{
        if !self.idle(){return Err(Error::State)}
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources))}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))
    }
    /// Internal inode opening: caller resolves namespace/permissions separately.
    /// Allocation, checksum and file type are verified before publishing an ID.
    pub fn open_inode(&mut self,number:u32)->Result<(),Error> {
        if self.orphans.iter().any(|&(n,_,_)|n==number){return Err(Error::NotFound)}
        let State::Idle(_,ranges)=&self.state else {return Err(Error::State);};
        if number==0{return Err(Error::NotFound);}
        if number==ranges.journal{return Err(Error::Unsupported);}
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources));}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed) else {unreachable!()};
        let reader=if let Some(journal)=&self.journal{ReadInode::start_owned(device,number,&journal.superblock,false)?}else{ReadInode::start(device,number)?};
        self.state=State::Opening(reader,ranges);Ok(())
    }
    /// Resolve metadata without consuming a descriptor slot. Intermediate
    /// symlinks are followed; follow=false preserves the final symlink itself.
    /// The caller retains responsibility for namespace permission checks.
    pub fn path_metadata(&mut self,path:&str,follow:bool)->Result<(),Error>{
        self.path_metadata_authorized(path,follow,None)
    }
    /// Check directory search rights without requiring final-inode read access.
    pub fn path_metadata_checked(&mut self,path:&str,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.path_metadata_authorized(path,follow,Some(crate::OpenAccess{requested:0,..access}))
    }
    fn path_metadata_authorized(&mut self,path:&str,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        let path=if path=="/"{Vec::new()}else{crate::path::prepare(path)?};
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
        self.state=State::Stat(super::resolve::Resolve::start(device,ranges,path,false,self.journal.as_ref(),&self.lookup_cache)?.for_metadata(follow).access(access));Ok(())
    }
    /// Stat/lstat relative to a retained directory inode; no open slot is used.
    pub fn relative_metadata(&mut self,parent:FileId,path:&str,follow:bool)->Result<(),Error>{
        self.relative_metadata_authorized(parent,path,follow,None)
    }
    /// Check directory search rights without requiring final-inode read access.
    pub fn relative_metadata_checked(&mut self,parent:FileId,path:&str,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.relative_metadata_authorized(parent,path,follow,Some(crate::OpenAccess{requested:0,..access}))
    }
    fn relative_metadata_authorized(&mut self,parent:FileId,path:&str,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        if self.kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        let number=self.files[self.index(parent)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let path=crate::path::prepare_relative(path)?;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
        self.state=State::Stat(super::resolve::Resolve::start_at(device,ranges,number,path,false,self.journal.as_ref(),&self.lookup_cache)?.for_metadata(follow).access(access));Ok(())
    }
    pub(crate) fn authorize_directory(&self,id:FileId,access:crate::OpenAccess)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        if self.kind(id)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        access.check(&self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode)
    }
    pub fn open_path(&mut self,path:&str)->Result<(),Error> {self.open_path_options(path,OpenKind::Regular,true)}
    /// Open a directory capability for namespace operations and synchronization.
    /// Raw directory blocks are not exposed through the regular-file read API.
    pub fn open_directory(&mut self,path:&str)->Result<(),Error> {self.open_path_options(path,OpenKind::Directory,true)}
    /// With follow=false a final symlink is rejected before reading its target.
    /// Intermediate symlinks still resolve; rejection preserves the idle owner.
    pub fn open_path_options(&mut self,path:&str,kind:OpenKind,follow:bool)->Result<(),Error> {
        self.open_path_authorized(path,kind,follow,None)
    }
    pub fn open_path_checked(&mut self,path:&str,kind:OpenKind,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.open_path_authorized(path,kind,follow,Some(access))
    }
    fn open_path_authorized(&mut self,path:&str,kind:OpenKind,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State);}
        let root=kind!=OpenKind::Regular&&path=="/";
        let path=if root{Vec::new()}else{crate::path::prepare(path)?};
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources));}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed) else {unreachable!()};
        self.state=State::Resolving(super::resolve::Resolve::start(device,ranges,path,kind==OpenKind::Directory,self.journal.as_ref(),&self.lookup_cache)?.kind(kind).follow_final(follow).access(access));Ok(())
    }
    /// Resolve from the inode retained by an open directory, even after rename.
    /// The volume owner serializes resolution against namespace mutations.
    pub fn open_relative(&mut self,parent:FileId,path:&str,directory:bool)->Result<(),Error>{self.open_relative_options(parent,path,if directory{OpenKind::Directory}else{OpenKind::Regular},true)}
    pub fn open_relative_options(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool)->Result<(),Error>{
        self.open_relative_authorized(parent,path,kind,follow,None)
    }
    pub fn open_relative_checked(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool,access:crate::OpenAccess)->Result<(),Error>{
        access.validate()?;self.open_relative_authorized(parent,path,kind,follow,Some(access))
    }
    fn open_relative_authorized(&mut self,parent:FileId,path:&str,kind:OpenKind,follow:bool,access:Option<crate::OpenAccess>)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        if self.kind(parent)?!=FileKind::Directory{return Err(Error::NotDirectory)}
        let number=self.files[self.index(parent)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let path=crate::path::prepare_relative(path)?;
        if self.files.len() >= MAX_OPEN_FILES||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources))}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
        self.state=State::Resolving(super::resolve::Resolve::start_at(device,ranges,number,path,kind==OpenKind::Directory,self.journal.as_ref(),&self.lookup_cache)?.kind(kind).follow_final(follow).access(access));Ok(())
    }
    pub fn readlink(&mut self,directory:FileId,name:&str)->Result<(),Error>{
        super::namespace::validate_name(name.as_bytes())?;
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        if self.kind(directory)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let number=self.files[self.index(directory)?].file.as_ref().ok_or(Error::State)?.inode.number;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
        let reader=if let Some(j)=&self.journal{InspectFile::owned_directory(device,ranges,number,j)?}else{InspectFile::admitted_directory(device,ranges,number)?};
        self.state=State::LinkLookup(InspectDirectory::with_reader(reader,name.as_bytes())?);Ok(())
    }
    /// Return at most 32 entries from one checked 4-KiB leaf, including dot
    /// entries. None starts a new enumeration; the event's None means EOF.
    /// Names retain arbitrary bytes. A cursor is bound to this descriptor and
    /// invalidated by any committed mutation in this session. Empty pages may
    /// have a continuation when deleted records occupy a directory block.
    pub fn read_directory(&mut self,id:FileId,cursor:Option<crate::DirectoryCursor>)->Result<(),Error>{
        if !matches!(self.state,State::Idle(..)){return Err(Error::State)}
        let index=self.index(id)?;if self.kind(id)?!=FileKind::Directory{return Err(Error::Unsupported)}
        let offset=if let Some(cursor)=cursor{if cursor.file!=id||cursor.version!=self.version{return Err(Error::State)}cursor.offset}else{0};
        let file=self.files[index].file.as_ref().ok_or(Error::State)?;
        if offset>=file.inode.size||file.inode.size%4096!=0{return Err(Error::Corrupt)}
        if let Some((number,block,bytes))=&self.directory_cache{if *number==file.inode.number&&*block==offset/4096{
            let State::Idle(_,ranges)=&self.state else{unreachable!()};
            let (entries,next)=crate::listing::page(bytes,&file.inode,ranges.inodes,(offset%4096) as u32)?;
            let next=offset/4096*4096+u64::from(next);
            let event=SessionEvent::Directory{file:id,entries,next:if next<file.inode.size{Some(crate::DirectoryCursor{file:id,version:self.version,offset:next})}else{None}};
            let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};self.state=State::DirectoryReady(device,ranges,event);return Ok(())
        }}

        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed)else{unreachable!()};
        let mut handle=resume(device,ranges,self.files[index].file.take().ok_or(Error::State)?);
        if let Err(error)=handle.read_at(offset/4096*4096,4096){let (device,ranges,file)=park(handle)?;self.files[index].file=Some(file);self.state=State::Idle(device,ranges);return Err(error)}
        self.state=State::DirectoryRead(handle,index,offset);Ok(())
    }
    pub fn read_at(&mut self,id:FileId,offset:u64,length:usize)->Result<(),Error> {
        if !matches!(self.state,State::Idle(..)){return Err(Error::State);}
        let index=self.index(id)?;
        if self.kind(id)?!=FileKind::Regular{return Err(Error::Unsupported);}
        if length>crate::MAX_READ_BYTES{return Err(Error::Unsupported);}
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed) else {unreachable!()};
        let file=self.files[index].file.take().ok_or(Error::State)?;
        let mut handle=resume(device,ranges,file);
        if let Err(error)=handle.read_at(offset,length) {
            let (device,ranges,file)=park(handle)?;self.files[index].file=Some(file);
            self.state=State::Idle(device,ranges);return Err(error);
        }
        self.state=State::Reading(handle,index);Ok(())
    }
    fn final_orphan(&self,index:usize)->Option<(u32,u64,u32)>{
        let number=self.files[index].file.as_ref()?.inode.number;
        let orphan=self.orphans.iter().find(|&&(n,_,_)|n==number).copied()?;
        if self.files.iter().enumerate().any(|(i,e)|i!=index&&e.file.as_ref().is_some_and(|p|p.inode.number==number)){return None}
        Some(orphan)
    }
    /// Speculation owns its inode/ranges snapshot independently of descriptor
    /// lifetime. With no demand indices live, ordinary close can retire a file
    /// while those reads continue. Final orphan close still needs the device.
    pub(crate) fn can_close_while_background(&self,id:FileId)->Result<bool,Error>{
        if !matches!(&self.state,State::Parallel(batch) if batch.only_background_reads()){return Ok(false)}
        Ok(self.final_orphan(self.index(id)?).is_none())
    }
    pub(crate) fn close_while_background(&mut self,id:FileId)->Result<bool,Error>{
        if !self.can_close_while_background(id)?{return Ok(false)}
        let index=self.index(id)?;
        self.files.swap_remove(index);Ok(true)
    }
    /// Ordinary closes complete immediately. Closing the final orphan alias
    /// starts journaled reclamation; poll until Closed before releasing the
    /// session. Errors poison the owner and never publish clean completion.
    pub fn close(&mut self,id:FileId)->Result<(),Error> {
        if !matches!(self.state,State::Idle(..)){return Err(Error::State);}
        let index=self.index(id)?;
        if let Some((number,seconds,ns))=self.final_orphan(index){
            self.invalidate_namespace_caches();
            let State::Idle(device,_)=core::mem::replace(&mut self.state,State::Failed) else{unreachable!()};
            let owner=self.journal.take().ok_or(Error::State)?.bind(device);
            self.state=State::Reclaiming(crate::ReclaimOrphan::selected(owner,number,64,seconds,ns)?,id);return Ok(())
        }
        self.files.swap_remove(index);Ok(())
    }
    pub fn poll(&mut self)->Result<Option<SessionEvent>,Error> {
        match core::mem::replace(&mut self.state,State::Failed) {
            State::Reclaiming(mut op,id)=>match op.poll()?{
                None=>{self.state=State::Reclaiming(op,id);Ok(None)},
                Some(done)=>{
                    let number=self.files[self.index(id)?].file.as_ref().ok_or(Error::State)?.inode.number;
                    self.orphans.retain(|&(n,_,_)|n!=number);
                    self.state=State::Checkpoint(done.checkpoint()?,RefreshSet{numbers:[op.predecessor(),0,0,0],next:0,event:SessionEvent::Closed(id)});Ok(None)
                },
            },
            State::DirtyFinishing(mut op,refresh)=>match op.poll()?{
                None=>{self.state=State::DirtyFinishing(op,refresh);Ok(None)},
                Some(done)=>{
                    let ranges=done.image.ranges.try_copy()?;let (device,journal)=done.image.lease();
                    if refresh.numbers[0]==0{
                        let SessionEvent::Closed(id)=refresh.event else{return Err(Error::State)};
                        let index=self.index(id)?;self.files.swap_remove(index);self.journal=Some(journal);self.state=State::Idle(device,ranges);return Ok(Some(SessionEvent::Closed(id)))
                    }
                    let orphan=self.orphans.iter().any(|&(n,_,_)|n==refresh.numbers[0]);
                    let reader=ReadInode::start_owned(device,refresh.numbers[0],&journal.superblock,orphan)?;
                    self.journal=Some(journal);self.state=State::Refresh(reader,ranges,refresh);Ok(None)
                },
            },
            State::Sync(mut device,ranges,id,submitted)=>{
                if !submitted {
                    device.try_flush().map_err(Error::Io)?;self.state=State::Sync(device,ranges,id,true);Ok(None)
                }else{match device.poll().map_err(Error::Io)? {
                    None=>{self.state=State::Sync(device,ranges,id,true);Ok(None)},
                    Some(Completion::Flush)=>{self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Synced(id)))},
                    _=>Err(Error::Corrupt),
                }}
            },
            State::LinkLookup(mut lookup)=>match lookup.poll(){
                Ok(None)=>{self.state=State::LinkLookup(lookup);Ok(None)},
                Ok(Some(number))=>{let (device,ranges)=lookup.into_admitted()?;self.state=State::LinkRead(super::readlink::ReadLink::start(device,ranges,number,self.journal.as_ref())?);Ok(None)},
                Err(Error::NotFound)=>{let (device,ranges)=lookup.into_admitted()?;self.state=State::Idle(device,ranges);Err(Error::NotFound)},
                Err(e)=>Err(e),
            },
            State::LinkRead(mut op)=>match op.poll(){
                Ok(None)=>{self.state=State::LinkRead(op);Ok(None)},
                Ok(Some(bytes))=>{let (device,ranges)=op.into_parts()?;self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::ReadLink(bytes)))},
                Err(e @ (Error::Unsupported|Error::NotSymlink))=>{let (device,ranges)=op.into_parts()?;self.state=State::Idle(device,ranges);Err(e)},
                Err(e)=>Err(e),
            },
            State::Creating(mut op,parent,directory)=>match op.poll(){
                Ok(None)=>{self.state=State::Creating(op,parent,directory);Ok(None)},
                Ok(Some(done))=>{self.state=State::Checkpoint(done.checkpoint()?,RefreshSet{numbers:[parent,0,0,0],next:0,event:SessionEvent::Created{directory,inode:op.inode()}});Ok(None)},
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}Err(error)}
            },
            State::ChangingMode(mut op,number,id)=>match op.poll(){
                Ok(None)=>{self.state=State::ChangingMode(op,number,id);Ok(None)},
                Ok(Some(done))=>{self.state=State::Checkpoint(done.checkpoint()?,RefreshSet{numbers:[number,0,0,0],next:0,event:SessionEvent::ModeChanged(id)});Ok(None)},
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges)}Err(error)},
            },
            State::Truncating(mut op,number,size,id)=>match op.poll() {
                Ok(None)=>{self.state=State::Truncating(op,number,size,id);Ok(None)},
                Ok(Some(done))=>{self.state=State::Checkpoint(done.checkpoint()?,RefreshSet{numbers:[number,0,0,0],next:0,event:SessionEvent::Truncated{file:id,size}});Ok(None)},
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}Err(error)},
            },
            State::Appending(mut op,number,bytes,id,next)=>match op.poll() {
                Ok(None)=>{self.state=State::Appending(op,number,bytes,id,next);Ok(None)},
                Ok(Some(done))=>{
                    if let Some(group)=op.allocated_group(){self.alloc_group_hint=group;}
                    self.state=State::Checkpoint(done.checkpoint()?,RefreshSet::write(number,bytes,id,next));Ok(None)
                },
                Err(error)=>{
                    let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}
                    Err(error)
                },
            },
            State::Unlinking(mut op,parent,directory)=>match op.poll() {
                Ok(None)=>{self.state=State::Unlinking(op,parent,directory);Ok(None)},
                Ok(Some(done))=>{
                    if let Some(orphan)=op.retained(){self.orphans.push(orphan);}
                    let refresh=RefreshSet{numbers:[parent,op.target()?,0,0],next:0,event:SessionEvent::Unlinked{directory}};
                    self.state=State::Checkpoint(done.checkpoint()?,refresh);Ok(None)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}Err(error)},
            },
            State::Linking(mut op,parents,directory)=>match op.poll() {
                Ok(None)=>{self.state=State::Linking(op,parents,directory);Ok(None)},
                Ok(Some(done))=>{
                    let refresh=RefreshSet{numbers:[parents[1],op.target()?,0,0],next:0,event:SessionEvent::Linked{directory}};
                    self.state=State::Checkpoint(done.checkpoint()?,refresh);Ok(None)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}Err(error)},
            },
            State::Renaming(mut op,parent,directory)=>match op.poll() {
                Ok(None)=>{
                    if op.noop(){
                        self.journal=op.take_journal();let (device,ranges)=op.into_unmodified()?;
                        self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Renamed{directory}))
                    }else{self.state=State::Renaming(op,parent,directory);Ok(None)}
                },
                Ok(Some(done))=>{
                    if let Some(orphan)=op.retained(){self.orphans.push(orphan);}
                    let refresh=RefreshSet{numbers:[parent[0],op.target()?,if parent[1]!=parent[0]{parent[1]}else{0},op.victim()],next:0,event:SessionEvent::Renamed{directory}};
                    self.state=State::Checkpoint(done.checkpoint()?,refresh);Ok(None)
                },
                Err(error)=>{let journal=op.take_journal();if let Ok((device,ranges))=op.into_unmodified(){self.journal=journal;self.state=State::Idle(device,ranges);}Err(error)},
            },
            State::Checkpoint(mut op,refresh)=>match op.poll()? {
                None=>{self.state=State::Checkpoint(op,refresh);Ok(None)},
                Some(done)=>{
                    self.version=self.version.checked_add(1).ok_or(Error::State)?;
                    self.state=if !self.orphans.is_empty(){State::DirtyFinishing(done.keep_dirty()?,refresh)}else{State::Finishing(done.finish()?,refresh)};Ok(None)
                },
            },
            State::Finishing(mut op,refresh)=>match op.poll()? {
                None=>{self.state=State::Finishing(op,refresh);Ok(None)},
                Some(done)=>{let (device,ranges)=done.into_admitted();
                    if let SessionEvent::Closed(id)=refresh.event {let index=self.index(id)?;self.files.swap_remove(index);self.state=State::Idle(device,ranges);return Ok(Some(SessionEvent::Closed(id)))}
                    self.state=State::Refresh(ReadInode::start(device,refresh.numbers[0])?,ranges,refresh);Ok(None)},
            },
            State::Refresh(mut op,ranges,mut refresh)=>match op.poll()? {
                None=>{self.state=State::Refresh(op,ranges,refresh);Ok(None)},
                Some(inode)=>{
                    let active=match &refresh.event{SessionEvent::Written{file,..}=>Some(self.index(*file)?),_=>None};
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    // Refresh every alias. Namespace changes preserve IDs while
                    // invalidating checksum snapshots and extent caches.
                    for (i,entry) in self.files.iter_mut().enumerate() {
                        if Some(i)==active||entry.file.as_ref().is_some_and(|p|p.inode.number==inode.number) {
                            entry.file=Some(Parked{inode:inode.clone(),depth,cache:Vec::new()});
                        }
                    }
                    refresh.next+=1;while refresh.next<refresh.numbers.len()&&refresh.numbers[refresh.next]==0{refresh.next+=1;}let device=op.into_device();
                    if refresh.next<refresh.numbers.len()&&refresh.numbers[refresh.next]!=0 {
                        let number=refresh.numbers[refresh.next];let reader=if let Some(journal)=&self.journal{
                            ReadInode::start_owned(device,number,&journal.superblock,self.orphans.iter().any(|&(n,_,_)|n==number))?
                        }else{ReadInode::start(device,number)?};
                        self.state=State::Refresh(reader,ranges,refresh);Ok(None)
                    }else{if let SessionEvent::Closed(id)=refresh.event{let index=self.index(id)?;self.files.swap_remove(index);}self.state=State::Idle(device,ranges);Ok(Some(refresh.event))}
                },
            },
            State::Stat(mut op)=>match op.poll(self.journal.as_ref(),&mut self.lookup_cache){
                Ok(None)=>{self.state=State::Stat(op);Ok(None)},
                Ok(Some((device,ranges,inode)))=>{self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Metadata(inode.metadata())))},
                Err(e @ (Error::Denied|Error::NotFound|Error::NotDirectory|Error::Unsupported|Error::SymlinkLoop))=>{let (device,ranges)=op.into_idle()?;self.state=State::Idle(device,ranges);Err(e)},
                Err(e)=>Err(e),
            },
            State::Resolving(mut op)=>match op.poll(self.journal.as_ref(),&mut self.lookup_cache){
                Ok(None)=>{self.state=State::Resolving(op);Ok(None)},
                Ok(Some((device,ranges,inode)))=>{
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let id=FileId{session:self.identity,id:self.next};self.next+=1;
                    let metadata=inode.metadata();
                    self.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(Parked{inode,depth,cache:Vec::new()})});
                    self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Opened(id,metadata)))
                },
                Err(e @ (Error::Denied|Error::NotFound|Error::NotDirectory|Error::Unsupported|Error::SymlinkLoop))=>{let (d,r)=op.into_idle()?;self.state=State::Idle(d,r);Err(e)},
                Err(e)=>Err(e),
            },
            State::Opening(mut op,ranges)=>match op.poll() {
                Ok(None)=>{self.state=State::Opening(op,ranges);Ok(None)},
                Ok(Some(inode))=>{
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let device=op.into_device();
                    if inode.flags&0x80000==0||inode.mode&0xf000!=0x8000||inode.size.div_ceil(4096)>u64::from(u32::MAX)||depth>5 {
                        self.state=State::Idle(device,ranges);return Err(Error::Unsupported);
                    }
                    let id=FileId{session:self.identity,id:self.next};self.next+=1;
                    let metadata=inode.metadata();
                    self.files.push(Entry{id:id.id,sequential:readahead::Sequential::default(),file:Some(Parked{inode,depth,cache:Vec::new()})});
                    self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Opened(id,metadata)))
                },
                Err(Error::NotFound)=>{self.state=State::Idle(op.into_device(),ranges);Err(Error::NotFound)},
                Err(error)=>Err(error),
            },
            State::DirectoryReady(device,ranges,event)=>{self.state=State::Idle(device,ranges);Ok(Some(event))},
            State::DirectoryRead(mut handle,index,offset)=>match handle.poll_read()?{
                None=>{self.state=State::DirectoryRead(handle,index,offset);Ok(None)},
                Some(bytes)=>{
                    let (entries,next)=crate::listing::page(&bytes,&handle.reader.inode,handle.reader.ranges.inodes,(offset%4096) as u32)?;
                    let next=offset/4096*4096+u64::from(next);let size=handle.len();
                    self.directory_cache=Some((handle.reader.inode.number,offset/4096,bytes));
                    let (device,ranges,file)=park(handle)?;self.files[index].file=Some(file);self.state=State::Idle(device,ranges);
                    let id=FileId{session:self.identity,id:self.files[index].id};
                    Ok(Some(SessionEvent::Directory{file:id,entries,next:if next<size{Some(crate::DirectoryCursor{file:id,version:self.version,offset:next})}else{None}}))
                },
            },
            State::Reading(mut handle,index)=>match handle.poll_read()? {
                None=>{self.state=State::Reading(handle,index);Ok(None)},
                Some(bytes)=>{
                    let (device,ranges,file)=park(handle)?;
                    self.files[index].file=Some(file);self.state=State::Idle(device,ranges);
                    Ok(Some(SessionEvent::Read(bytes)))
                },
            },
            State::Idle(device,ranges)=>{self.state=State::Idle(device,ranges);Err(Error::State)},
            State::Parallel(batch)=>{self.state=State::Parallel(batch);Err(Error::State)},
            State::Failed=>Err(Error::State),
        }
    }
}
