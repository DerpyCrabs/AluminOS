//! Single device owner and bounded open-inode table. No lock or I/O wait.
//! Namespace mounting and journaled mutation are separate integrations.
extern crate alloc;
use super::{ReadHandle,Reading};
use crate::{Error,Inode,ReadInode,ReservedRanges};
use aluminos_block::BlockDevice;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64,Ordering};
static NEXT_SESSION:AtomicU64=AtomicU64::new(1);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct FileId {session:u64,id:u64}
struct Parked {inode:Inode,depth:u32,cache:Vec<(u64,Vec<u8>)>}
struct Entry {id:u64,file:Option<Parked>}
enum State<D:BlockDevice> {
    Idle(D,ReservedRanges),Opening(ReadInode<D>,ReservedRanges),
    Reading(ReadHandle<D>,usize),Failed,
}
pub enum SessionEvent {Opened(FileId),Read(Vec<u8>)}
pub struct ReadSession<D:BlockDevice> {state:State<D>,files:Vec<Entry>,identity:u64,next:u64}
fn park<D:BlockDevice>(handle:ReadHandle<D>)->Result<(D,ReservedRanges,Parked),Error> {
    if handle.failed||handle.request.is_some()||handle.reader.pending.is_some(){return Err(Error::State);}
    let r=handle.reader;
    Ok((r.device,r.ranges,Parked{inode:r.inode,depth:r.root_depth,cache:r.cache}))
}
fn resume<D:BlockDevice>(device:D,ranges:ReservedRanges,file:Parked)->ReadHandle<D> {
    ReadHandle{reader:Reading{device,ranges,inode:file.inode,root_depth:file.depth,
        depth:file.depth,parent:0,logical:0,pending:None,cache:file.cache,limit:1u64<<32,
        reserving:false,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()},
        request:None,failed:false}
}
impl<D:BlockDevice> ReadSession<D> {
    /// Adopt a fully admitted idle handle. Device and range map remain unique;
    /// parked handles retain only inode identity and their bounded extent cache.
    pub fn from_handle(handle:ReadHandle<D>)->Result<(Self,FileId),Error> {
        let (device,ranges,file)=park(handle)?;
        let identity=NEXT_SESSION.try_update(Ordering::Relaxed,Ordering::Relaxed,|id|id.checked_add(1)).map_err(|_|Error::State)?;
        let id=FileId{session:identity,id:1};
        let mut files=Vec::new();files.try_reserve_exact(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        files.push(Entry{id:1,file:Some(file)});
        Ok((Self{state:State::Idle(device,ranges),files,identity,next:2},id))
    }
    /// Return the device only when every handle is closed and no I/O is owned.
    /// On rejection the caller gets the intact session back.
    pub fn release(self)->Result<D,Self> {
        if !self.files.is_empty()||!matches!(self.state,State::Idle(..)){return Err(self);}
        let State::Idle(device,_)=self.state else {unreachable!()};Ok(device)
    }
    fn index(&self,id:FileId)->Result<usize,Error> {
        if id.session!=self.identity{return Err(Error::State);}
        self.files.iter().position(|entry|entry.id==id.id).ok_or(Error::State)
    }
    pub fn len(&self,id:FileId)->Result<u64,Error> {
        let index=self.index(id)?;
        if let Some(file)=&self.files[index].file {return Ok(file.inode.size);}
        if let State::Reading(handle,active)=&self.state {if *active==index{return Ok(handle.len());}}
        Err(Error::State)
    }
    /// Internal inode opening: caller resolves namespace/permissions separately.
    /// Allocation, checksum and file type are verified before publishing an ID.
    pub fn open_inode(&mut self,number:u32)->Result<(),Error> {
        let State::Idle(_,ranges)=&self.state else {return Err(Error::State);};
        if number==0{return Err(Error::NotFound);}
        if number==ranges.journal{return Err(Error::Unsupported);}
        if self.files.len()>=64||self.next==u64::MAX{return Err(Error::Io(aluminos_block::Error::Resources));}
        self.files.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed) else {unreachable!()};
        self.state=State::Opening(ReadInode::start(device,number)?,ranges);Ok(())
    }
    pub fn read_at(&mut self,id:FileId,offset:u64,length:usize)->Result<(),Error> {
        if !matches!(self.state,State::Idle(..)){return Err(Error::State);}
        let index=self.index(id)?;
        if length>65536{return Err(Error::Unsupported);}
        let State::Idle(device,ranges)=core::mem::replace(&mut self.state,State::Failed) else {unreachable!()};
        let file=self.files[index].file.take().ok_or(Error::State)?;
        let mut handle=resume(device,ranges,file);
        if let Err(error)=handle.read_at(offset,length) {
            let (device,ranges,file)=park(handle)?;self.files[index].file=Some(file);
            self.state=State::Idle(device,ranges);return Err(error);
        }
        self.state=State::Reading(handle,index);Ok(())
    }
    pub fn close(&mut self,id:FileId)->Result<(),Error> {
        if !matches!(self.state,State::Idle(..)){return Err(Error::State);}
        let index=self.index(id)?;self.files.swap_remove(index);Ok(())
    }
    pub fn poll(&mut self)->Result<Option<SessionEvent>,Error> {
        match core::mem::replace(&mut self.state,State::Failed) {
            State::Opening(mut op,ranges)=>match op.poll() {
                Ok(None)=>{self.state=State::Opening(op,ranges);Ok(None)},
                Ok(Some(inode))=>{
                    let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let device=op.into_device();
                    if inode.flags&0x80000==0||inode.mode&0xf000!=0x8000||inode.size.div_ceil(4096)>u64::from(u32::MAX)||depth>5 {
                        self.state=State::Idle(device,ranges);return Err(Error::Unsupported);
                    }
                    let id=FileId{session:self.identity,id:self.next};self.next+=1;
                    self.files.push(Entry{id:id.id,file:Some(Parked{inode,depth,cache:Vec::new()})});
                    self.state=State::Idle(device,ranges);Ok(Some(SessionEvent::Opened(id)))
                },
                Err(Error::NotFound)=>{self.state=State::Idle(op.into_device(),ranges);Err(Error::NotFound)},
                Err(error)=>Err(error),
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
            State::Failed=>Err(Error::State),
        }
    }
}
