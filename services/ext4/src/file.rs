extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{InspectLayout,ReservedRanges,ReadInode,Inode,Error};
unsafe extern "C" {
    fn aluminos_ext4_journal(superblock:*const c_void,slen:usize,capacity:u64,bytes:*const c_void,length:usize,journal_blocks:u32)->c_int;
    fn aluminos_ext4_extent_limit(bytes:*const c_void,size:usize,limit:u64)->c_int;
    fn aluminos_ext4_extent_step(bytes:*const c_void,size:usize,root_depth:u32,depth:u32,parent:u32,logical:u32,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,output:*mut u64)->c_int;
}
extern "C" fn valid(owner:*mut c_void,block:u64,count:u32)->c_int {
    // SAFETY: only called synchronously below with a live, shared ReservedRanges.
    i32::from(unsafe {&*owner.cast::<ReservedRanges>()}.permits_data(block,count))
}
#[derive(Debug)]
pub enum FileEvent { Chunk {offset:u64,bytes:Vec<u8>}, End }
enum State<D:BlockDevice> { Layout(InspectLayout<D>), Inode(ReadInode<D>,ReservedRanges,bool), Reading(Reading<D>), Header(D,ReservedRanges,u64,u32), Finished(D,ReservedRanges), Terminal }
/// Read-only qualification path for connecting Linux algorithms to native I/O.
/// This is NOT a mounted filesystem or a public NativeServices file capability:
/// journal format/recovery and directory resolution are still separate gates.
/// The same device owner moves through every stage; callers cannot mix a layout
/// from one volume with an inode from another.
pub struct InspectFile<D:BlockDevice> {state:State<D>,number:u32,superblock:Vec<u8>,directory:bool,context:Option<(u32,u32)>}
impl<D:BlockDevice> InspectFile<D> {
    pub fn start(device:D,number:u32)->Result<Self,Error> {Ok(Self{state:State::Layout(InspectLayout::start(device)?),number,superblock:Vec::new(),directory:false,context:None})}
    pub(crate) fn directory(device:D,number:u32)->Result<Self,Error> {
        let mut reader=Self::start(device,number)?;reader.directory=true;Ok(reader)
    }
    pub(crate) fn directory_context(&self)->Result<(u32,u32,u32),Error> {
        let (seed,flags)=self.context.ok_or(Error::State)?;
        let count=u32::from_le_bytes(self.superblock.get(..4).ok_or(Error::State)?.try_into().unwrap());
        Ok((seed,flags,count))
    }
    /// Continue only after the previous operation consumed every completion.
    /// Keep admitted journal/system ranges tied to the same exclusive device.
    pub(crate) fn next_file(self,number:u32)->Result<Self,Error> {self.next_inode(number,false)}
    pub(crate) fn next_inode(self,number:u32,directory:bool)->Result<Self,Error> {
        let State::Finished(device,ranges)=self.state else {return Err(Error::State);};
        if number==ranges.journal {return Err(Error::Unsupported);}
        Ok(Self{state:State::Inode(ReadInode::start(device,number)?,ranges,false),number,superblock:self.superblock,directory,context:None})
    }
    pub fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        let state=core::mem::replace(&mut self.state,State::Terminal);
        match state {
            State::Layout(mut op)=>match op.poll()? {
                None=>{self.state=State::Layout(op);Ok(None)},
                Some(ranges)=>{
                    if self.number==ranges.journal {return Err(Error::Unsupported);}
                    let (device,superblock)=op.into_parts();self.superblock=superblock;
                    self.state=State::Inode(ReadInode::start(device,ranges.journal)?,ranges,true);Ok(None)
                },
            },
            State::Inode(mut op,ranges,reserving)=>match op.poll()? {
                None=>{self.state=State::Inode(op,ranges,reserving);Ok(None)},
                Some(inode)=>{
                    let directory=self.directory && !reserving;
                    let mode=if directory {0x4000} else {0x8000};
                    if directory {
                        if inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0 {return Err(Error::Unsupported);}
                        if inode.size==0 || inode.size%4096!=0 {return Err(Error::Corrupt);}
                        self.context=Some((inode.seed,inode.flags));
                    }
                    if inode.flags&0x80000==0 || inode.mode&0xf000!=mode || inode.size.div_ceil(4096)>u64::from(u32::MAX) {return Err(Error::Unsupported);}
                    if reserving && (inode.size==0 || inode.size%4096!=0) {return Err(Error::Corrupt);}
                    let limit=if reserving {inode.size/4096} else {1u64<<32};
                    let root_depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    if root_depth>5 {return Err(Error::Corrupt);}
                    self.state=State::Reading(Reading{device:op.into_device(),inode,ranges,root_depth,depth:root_depth,parent:0,logical:0,limit,pending:None,cache:Vec::new(),reserving,journal_start:None,reserved:Vec::new(),nodes:Vec::new()});Ok(None)
                }
            },
            State::Reading(mut reader)=>{
                let result=reader.poll()?;
                if matches!(result,Some(FileEvent::End)) && reader.reserving {
                    let ranges=reader.ranges.include_journal(reader.reserved)?;
                    let physical=reader.journal_start.ok_or(Error::Corrupt)?;
                    reader.device.try_read(physical*8,8).map_err(Error::Io)?;
                    self.state=State::Header(reader.device,ranges,physical,(reader.inode.size/4096) as u32);
                    return Ok(None);
                }
                if matches!(result,Some(FileEvent::End)) {
                    debug_assert!(reader.pending.is_none());
                    self.state=State::Finished(reader.device,reader.ranges);
                } else {self.state=State::Reading(reader);}
                Ok(result)
            },
            State::Header(mut device,ranges,physical,journal_blocks)=>{
                let Some(done)=device.poll().map_err(Error::Io)? else {self.state=State::Header(device,ranges,physical,journal_blocks);return Ok(None);};
                let Completion::Read{sector,data}=done else {return Err(Error::Corrupt);};
                if sector!=physical*8 || data.len()!=4096 {return Err(Error::Corrupt);}
                let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
                // SAFETY: owned exact-size inputs; C copies them and retains no pointer.
                crate::status(unsafe {aluminos_ext4_journal(self.superblock.as_ptr().cast(),self.superblock.len(),capacity,data.as_ptr().cast(),data.len(),journal_blocks)})?;
                self.state=State::Inode(ReadInode::start(device,self.number)?,ranges,false);Ok(None)
            }
            State::Finished(device,ranges)=>{self.state=State::Finished(device,ranges);Err(Error::State)},
            State::Terminal=>Err(Error::State),
        }
    }
}
#[derive(Clone,Copy)]
enum Pending {Node(u64),Data(u64)}
struct Reading<D:BlockDevice> {
    device:D,inode:Inode,ranges:ReservedRanges,root_depth:u32,depth:u32,parent:u32,logical:u32,
    pending:Option<Pending>,cache:Vec<(u64,Vec<u8>)>,
    limit:u64,reserving:bool,journal_start:Option<u64>,reserved:Vec<(u64,u64)>,nodes:Vec<u64>,
}
impl<D:BlockDevice> Reading<D> {
    fn reserve(&mut self,first:u64,count:u64)->Result<(),Error> {
        if self.reserved.len()>=65536 {return Err(Error::Unsupported);}
        let end=first.checked_add(count).ok_or(Error::Corrupt)?;
        if count==0 {return Err(Error::Corrupt);}
        self.reserved.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        self.reserved.push((first,end));Ok(())
    }
    fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        let offset=u64::from(self.logical)*4096;
        if offset>=self.inode.size {return Ok(Some(FileEvent::End));}
        if let Some(pending)=self.pending {
            let Some(done)=self.device.poll().map_err(Error::Io)? else {return Ok(None);};
            let block=match pending {Pending::Node(b)|Pending::Data(b)=>b};
            let Completion::Read {sector,mut data}=done else {return Err(Error::Corrupt);};
            if sector!=block*8 || data.len()!=4096 {return Err(Error::Corrupt);}
            self.pending=None;
            match pending {
                Pending::Data(_)=>{
                    data.truncate((self.inode.size-offset).min(4096) as usize);
                    self.logical+=1;self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};
                    return Ok(Some(FileEvent::Chunk{offset,bytes:data}));
                }
                Pending::Node(block)=>{
                    // Bounded path cache: avoid rereading an external leaf for
                    // each data block, without caching a whole file in memory.
                    if self.cache.len()==5 {self.cache.remove(0);}
                    self.cache.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    self.cache.push((block,data));
                    return self.step_cached(block);
                }
            }
        }
        self.step(None)
    }
    fn step_cached(&mut self,block:u64)->Result<Option<FileEvent>,Error> { self.step(Some(block)) }
    fn step(&mut self,cached:Option<u64>)->Result<Option<FileEvent>,Error> {
        let input=if let Some(block)=cached {
            &self.cache.iter().find(|(b,_)|*b==block).ok_or(Error::State)?.1[..]
        } else {&self.inode.root[..]};
        let mut out=[0;3];
        // SAFETY: input is a complete owned root/node, callback context remains
        // shared and live, and C retains neither pointer. Output is exclusive.
        let kind=unsafe {aluminos_ext4_extent_step(input.as_ptr().cast(),input.len(),self.root_depth,self.depth,self.parent,self.logical,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),out.as_mut_ptr())};
        if kind<0 {return Err(Error::Corrupt);}
        // SAFETY: same bounded, live input as extent_step; this call retains nothing.
        crate::status(unsafe {aluminos_ext4_extent_limit(input.as_ptr().cast(),input.len(),self.limit)})?;
        match kind {
            0|3=>{
                if self.reserving {return Err(Error::Corrupt);}
                let offset=u64::from(self.logical)*4096;
                let len=(self.inode.size-offset).min(4096) as usize;
                let mut bytes=Vec::new();bytes.try_reserve_exact(len).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;bytes.resize(len,0);
                self.logical+=1;self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};
                Ok(Some(FileEvent::Chunk{offset,bytes}))
            }
            1=>{
                if self.reserving {
                    let remaining=out[1].checked_add(out[2]).and_then(|end|end.checked_sub(u64::from(self.logical))).ok_or(Error::Corrupt)?;
                    if remaining==0 || remaining>self.inode.size/4096-u64::from(self.logical) {return Err(Error::Corrupt);}
                    if self.logical==0 {self.journal_start=Some(out[0]);}
                    self.reserve(out[0],remaining)?;
                    self.logical=self.logical.checked_add(u32::try_from(remaining).map_err(|_|Error::Corrupt)?).ok_or(Error::Corrupt)?;
                    self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};return Ok(None);
                }
                self.device.try_read(out[0]*8,8).map_err(Error::Io)?;self.pending=Some(Pending::Data(out[0]));Ok(None)
            }
            2=>{
                if self.reserving && !self.nodes.contains(&out[0]) {
                    self.reserve(out[0],1)?;
                    self.nodes.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    self.nodes.push(out[0]);
                }
                self.depth=self.depth.checked_sub(1).ok_or(Error::Corrupt)?;
                self.parent=u32::try_from(out[1]).map_err(|_|Error::Corrupt)?;
                self.limit=self.limit.min(out[2]);
                if self.cache.iter().any(|(b,_)|*b==out[0]) {return self.step_cached(out[0]);}
                self.device.try_read(out[0]*8,8).map_err(Error::Io)?;self.pending=Some(Pending::Node(out[0]));Ok(None)
            }
            _=>Err(Error::Corrupt),
        }
    }
}
