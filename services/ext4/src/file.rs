extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{InspectLayout,ReservedRanges,ReadInode,Inode,Error};
unsafe extern "C" {
    fn aluminos_ext4_extent_step(bytes:*const c_void,size:usize,root_depth:u32,depth:u32,parent:u32,logical:u32,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,output:*mut u64)->c_int;
}
extern "C" fn valid(owner:*mut c_void,block:u64,count:u32)->c_int {
    // SAFETY: only called synchronously below with a live, shared ReservedRanges.
    i32::from(unsafe {&*owner.cast::<ReservedRanges>()}.permits_data(block,count))
}
#[derive(Debug)]
pub enum FileEvent { Chunk {offset:u64,bytes:Vec<u8>}, End }
enum State<D:BlockDevice> { Layout(InspectLayout<D>), Inode(ReadInode<D>,ReservedRanges), Reading(Reading<D>), Terminal }
/// Read-only qualification path for connecting Linux algorithms to native I/O.
/// This is NOT a mounted filesystem or a public NativeServices file capability:
/// journal ownership/recovery and directory resolution are still separate gates.
/// The same device owner moves through every stage; callers cannot mix a layout
/// from one volume with an inode from another.
pub struct InspectFile<D:BlockDevice> {state:State<D>,number:u32}
impl<D:BlockDevice> InspectFile<D> {
    pub fn start(device:D,number:u32)->Result<Self,Error> {Ok(Self{state:State::Layout(InspectLayout::start(device)?),number})}
    pub fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        let state=core::mem::replace(&mut self.state,State::Terminal);
        match state {
            State::Layout(mut op)=>match op.poll()? {
                None=>{self.state=State::Layout(op);Ok(None)},
                Some(ranges)=>{self.state=State::Inode(ReadInode::start(op.into_device(),self.number)?,ranges);Ok(None)},
            },
            State::Inode(mut op,ranges)=>match op.poll()? {
                None=>{self.state=State::Inode(op,ranges);Ok(None)},
                Some(inode)=>{
                    if inode.flags&0x80000==0 || inode.mode&0xf000!=0x8000 || inode.size.div_ceil(4096)>u64::from(u32::MAX) {return Err(Error::Unsupported);}
                    let root_depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    if root_depth>5 {return Err(Error::Corrupt);}
                    self.state=State::Reading(Reading{device:op.into_device(),inode,ranges,root_depth,depth:root_depth,parent:0,logical:0,pending:None,cache:Vec::new()});Ok(None)
                }
            },
            State::Reading(mut reader)=>{
                let result=reader.poll()?;
                if !matches!(result,Some(FileEvent::End)) {self.state=State::Reading(reader);}
                Ok(result)
            },
            State::Terminal=>Err(Error::State),
        }
    }
}
#[derive(Clone,Copy)]
enum Pending {Node(u64),Data(u64)}
struct Reading<D:BlockDevice> {
    device:D,inode:Inode,ranges:ReservedRanges,root_depth:u32,depth:u32,parent:u32,logical:u32,
    pending:Option<Pending>,cache:Vec<(u64,Vec<u8>)>,
}
impl<D:BlockDevice> Reading<D> {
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
                    self.logical+=1;self.depth=self.root_depth;self.parent=0;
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
        match kind {
            0|3=>{
                let offset=u64::from(self.logical)*4096;
                let len=(self.inode.size-offset).min(4096) as usize;
                let mut bytes=Vec::new();bytes.try_reserve_exact(len).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;bytes.resize(len,0);
                self.logical+=1;self.depth=self.root_depth;self.parent=0;
                Ok(Some(FileEvent::Chunk{offset,bytes}))
            }
            1=>{self.device.try_read(out[0]*8,8).map_err(Error::Io)?;self.pending=Some(Pending::Data(out[0]));Ok(None)}
            2=>{
                self.depth=self.depth.checked_sub(1).ok_or(Error::Corrupt)?;
                self.parent=u32::try_from(out[1]).map_err(|_|Error::Corrupt)?;
                if self.cache.iter().any(|(b,_)|*b==out[0]) {return self.step_cached(out[0]);}
                self.device.try_read(out[0]*8,8).map_err(Error::Io)?;self.pending=Some(Pending::Node(out[0]));Ok(None)
            }
            _=>Err(Error::Corrupt),
        }
    }
}
