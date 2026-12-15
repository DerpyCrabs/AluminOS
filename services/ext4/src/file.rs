extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion,ReadBuffer};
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
pub enum FileEvent { Chunk {offset:u64,bytes:ReadBuffer}, End }
enum State<D:BlockDevice> { Layout(InspectLayout<D>), Inode(ReadInode<D>,ReservedRanges,bool), Reading(Reading<D>), Header(D,ReservedRanges,u64,u32), Finished(D,ReservedRanges), Terminal }
/// Read-only qualification path for connecting Linux algorithms to native I/O.
/// This is NOT a mounted filesystem or a public NativeServices file capability:
/// journal format/recovery and directory resolution are still separate gates.
/// The same device owner moves through every stage; callers cannot mix a layout
/// from one volume with an inode from another.
pub struct InspectFile<D:BlockDevice> {state:State<D>,number:u32,superblock:ReadBuffer,directory:bool,context:Option<(u32,u32)>,owned:Option<Vec<u8>>}
impl<D:BlockDevice> InspectFile<D> {
    pub(crate) fn from_inode(device:D,ranges:ReservedRanges,inode:Inode,superblock:impl Into<ReadBuffer>)->Result<Self,Error>{Self::resolved(device,ranges,inode,superblock,true)}
    pub(crate) fn resolved(device:D,ranges:ReservedRanges,inode:Inode,superblock:impl Into<ReadBuffer>,directory:bool)->Result<Self,Error>{
        let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
        if inode.mode&0xf000!=if directory{0x4000}else{0x8000}||inode.flags&0x80000==0||directory&&inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||depth>5{return Err(Error::Unsupported)}
        if directory&&(inode.size==0||inode.size%4096!=0){return Err(Error::Corrupt)}
        let number=inode.number;let context=Some((inode.seed,inode.flags));
        let reader=Reading{device,inode,ranges,root_depth:depth,depth,parent:0,logical:0,limit:1u64<<32,pending:None,data_pipeline:Vec::new(),last_data:None,full_blocks:false,batch_blocks:1,cache:Vec::new(),reserving:false,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()};
        Ok(Self{state:State::Reading(reader),number,superblock:superblock.into(),directory,context,owned:None})
    }
    pub fn start(device:D,number:u32)->Result<Self,Error> {Ok(Self{state:State::Layout(InspectLayout::start(device)?),number,superblock:Vec::new().into(),directory:false,context:None,owned:None})}
    pub(crate) fn directory(device:D,number:u32)->Result<Self,Error> {
        let mut reader=Self::start(device,number)?;reader.directory=true;Ok(reader)
    }
    pub(crate) fn admitted_directory(device:D,ranges:ReservedRanges,number:u32)->Result<Self,Error> {
        if number==ranges.journal{return Err(Error::Unsupported);}
        Ok(Self{state:State::Inode(ReadInode::start(device,number)?,ranges,false),number,
            superblock:Vec::new().into(),directory:true,context:None,owned:None})
    }
    /// Read namespace metadata under the session's durable journal authority.
    /// No dirty image is admitted by the public clean mount entry points.
    pub(crate) fn owned_directory(device:D,ranges:ReservedRanges,number:u32,journal:&JournalLease)->Result<Self,Error>{
        if number==ranges.journal{return Err(Error::Unsupported)}
        let mut actual=Vec::new();actual.try_reserve_exact(journal.superblock.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;actual.extend_from_slice(&journal.superblock);
        let reader=ReadInode::start_owned(device,number,&actual,false)?;
        Ok(Self{state:State::Inode(reader,ranges,false),number,superblock:Vec::new().into(),directory:true,context:None,owned:Some(actual)})
    }
    pub(crate) fn into_admitted(self)->Result<(D,ReservedRanges),Error> {
        let State::Finished(device,ranges)=self.state else {return Err(Error::State);};
        Ok((device,ranges))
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
        let reader=if let Some(actual)=&self.owned{ReadInode::start_owned(device,number,actual,false)?}else{ReadInode::start(device,number)?};
        Ok(Self{state:State::Inode(reader,ranges,false),number,superblock:self.superblock,directory,context:None,owned:self.owned})
    }
    pub(crate) fn poll_resolve_root(&mut self)->Result<Option<(D,ReservedRanges,Inode,ReadBuffer)>,Error>{
        if !self.directory{return Err(Error::State)}
        if matches!(&self.state,State::Reading(reader) if !reader.reserving){
            let State::Reading(reader)=core::mem::replace(&mut self.state,State::Terminal)else{unreachable!()};
            return Ok(Some((reader.device,reader.ranges,reader.inode,core::mem::replace(&mut self.superblock,Vec::new().into()))))
        }
        if self.poll()?.is_some(){return Err(Error::State)}Ok(None)
    }
    pub(crate) fn poll_mount(&mut self)->Result<Option<(D,ReservedRanges)>,Error> {
        if !self.directory {return Err(Error::State);}
        if matches!(&self.state,State::Reading(reader) if !reader.reserving) {
            let State::Reading(reader)=core::mem::replace(&mut self.state,State::Terminal) else {unreachable!()};
            return Ok(Some((reader.device,reader.ranges)));
        }
        if self.poll()?.is_some(){return Err(Error::State);}
        Ok(None)
    }
    pub(crate) fn poll_open(&mut self)->Result<Option<ReadHandle<D>>,Error> {self.poll_open_kind(false)}
    pub(crate) fn poll_open_kind(&mut self,directory:bool)->Result<Option<ReadHandle<D>>,Error> {
        if self.directory!=directory{return Err(Error::Unsupported);}
        if matches!(&self.state,State::Reading(reader) if !reader.reserving) {
            let State::Reading(reader)=core::mem::replace(&mut self.state,State::Terminal) else {unreachable!()};
            return Ok(Some(ReadHandle{reader,request:None,failed:false}));
        }
        if self.poll()?.is_some() {return Err(Error::State);}
        Ok(None)
    }
    /// Classify the next step without polling or consuming a completion.
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        match &mut self.state {
            State::Layout(reader)=>reader.prepare_progress(),
            State::Inode(reader,_,_)=>reader.prepare_progress(),
            State::Reading(reader)=>reader.prepare_progress(),
            State::Header(device,_,_,_)=>crate::prepare_device_progress(device),
            State::Finished(..)|State::Terminal=>Err(Error::State),
        }
    }
    pub fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        let state=core::mem::replace(&mut self.state,State::Terminal);
        match state {
            State::Layout(mut op)=>match op.poll()? {
                None=>{self.state=State::Layout(op);Ok(None)},
                Some(ranges)=>{
                    if self.number==ranges.journal {return Err(Error::Unsupported);}
                    let (device,superblock)=op.into_parts();self.superblock=superblock.into();
                    self.state=State::Inode(ReadInode::start(device,ranges.journal)?,ranges,true);Ok(None)
                },
            },
            State::Inode(mut op,ranges,reserving)=>match op.poll()? {
                None=>{self.state=State::Inode(op,ranges,reserving);Ok(None)},
                Some(inode)=>{
                    let directory=self.directory && !reserving;
                    let mode=if directory {0x4000} else {0x8000};
                    let root_depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    let error=if directory && inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0 {
                        Some(Error::Unsupported)
                    } else if inode.flags&0x80000==0||inode.mode&0xf000!=mode||inode.size.div_ceil(4096)>u64::from(u32::MAX) {
                        Some(Error::Unsupported)
                    } else if directory && (inode.size==0||inode.size%4096!=0) {
                        Some(Error::Corrupt)
                    } else if reserving && (inode.size==0||inode.size%4096!=0)||root_depth>5 {
                        Some(Error::Corrupt)
                    } else {None};
                    if let Some(error)=error {self.state=State::Finished(op.into_device(),ranges);return Err(error);}
                    if directory {self.context=Some((inode.seed,inode.flags));}
                    let limit=if reserving {inode.size/4096} else {1u64<<32};
                    let (device,superblock)=op.into_parts();
                    if self.superblock.is_empty(){self.superblock=superblock.into();}
                    self.state=State::Reading(Reading{device,inode,ranges,root_depth,depth:root_depth,parent:0,logical:0,limit,pending:None,data_pipeline:Vec::new(),last_data:None,full_blocks:false,batch_blocks:1,cache:Vec::new(),reserving,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()});Ok(None)
                }
            },
            State::Reading(mut reader)=>{
                let result=reader.poll()?;
                if matches!(result,Some(FileEvent::End)) && reader.reserving {
                    let ranges=reader.ranges.include_journal(&reader.reserved)?;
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
#[derive(Clone,Copy,PartialEq,Eq)]
enum Pending {Node(u64),Data(u64,u32)}
struct PipelineChunk {
    block: u64,
    blocks: u32,
    data: Option<ReadBuffer>,
}
struct Reading<D:BlockDevice> {
    device:D,inode:Inode,ranges:ReservedRanges,root_depth:u32,depth:u32,parent:u32,logical:u32,
    pending:Option<Pending>,data_pipeline:Vec<PipelineChunk>,last_data:Option<u64>,full_blocks:bool,batch_blocks:u32,cache:Vec<(u64,ReadBuffer)>,
    limit:u64,reserving:bool,journal_start:Option<u64>,reserved:Vec<(u64,u64)>,nodes:Vec<u64>,journal_map:Vec<(u64,u64,u64)>,
}
impl<D:BlockDevice> Reading<D> {
    fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if u64::from(self.logical)*4096>=self.inode.size
            || (self.pending.is_none() && self.data_pipeline.is_empty())
            || self.data_pipeline.first().is_some_and(|c| c.data.is_some())
        {
            return Ok(crate::ProgressState::Ready)
        }
        crate::prepare_device_progress(&mut self.device)
    }

    fn reserve(&mut self,first:u64,count:u64)->Result<(),Error> {
        if self.reserved.len()>=65536 {return Err(Error::Unsupported);}
        let end=first.checked_add(count).ok_or(Error::Corrupt)?;
        if count==0 {return Err(Error::Corrupt);}
        self.reserved.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        self.reserved.push((first,end));Ok(())
    }
    fn poll(&mut self)->Result<Option<FileEvent>,Error> {
        // A submitted read may already be in the block cache. Advance its
        // completion without forcing a scheduler turn, but never poll an
        // unchanged pending operation twice.
        for _ in 0..16 {
            let ready_chunks = self.data_pipeline.iter().filter(|c| c.data.is_some()).count();
            let before=(self.pending,self.data_pipeline.len(),ready_chunks,self.depth,self.logical);
            let result=self.advance()?;
            if result.is_some() {return Ok(result)}
            let ready_after = self.data_pipeline.iter().filter(|c| c.data.is_some()).count();
            if before==(self.pending,self.data_pipeline.len(),ready_after,self.depth,self.logical) {return Ok(None)}
        }
        Ok(None)
    }
    fn advance(&mut self)->Result<Option<FileEvent>,Error> {
        let offset=u64::from(self.logical)*4096;
        if offset>=self.inode.size {return Ok(Some(FileEvent::End));}
        if !self.data_pipeline.is_empty() {
            if self.data_pipeline[0].data.is_none() {
                let Some(done)=self.device.poll().map_err(Error::Io)? else {return Ok(None);};
                let Completion::Read {sector,data}=done else {return Err(Error::Corrupt);};
                let Some(slot)=self.data_pipeline.iter_mut().find(|c| c.data.is_none() && c.block*8 == sector) else {
                    return Err(Error::Corrupt);
                };
                if data.len()!=slot.blocks as usize*4096 {return Err(Error::Corrupt);}
                slot.data=Some(data);
            }
            if self.data_pipeline[0].data.is_some() {
                let chunk=self.data_pipeline.remove(0);
                let mut data=chunk.data.unwrap();
                self.last_data=Some(chunk.block);
                if !self.full_blocks {data.truncate((self.inode.size-offset).min(u64::from(chunk.blocks)*4096) as usize);}
                self.logical=self.logical.checked_add(chunk.blocks).ok_or(Error::Corrupt)?;
                self.depth=self.root_depth;self.parent=0;
                self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};
                return Ok(Some(FileEvent::Chunk{offset,bytes:data}));
            }
            return Ok(None);
        }
        if let Some(pending)=self.pending {
            let Some(done)=self.device.poll().map_err(Error::Io)? else {return Ok(None);};
            let (block,blocks)=match pending {Pending::Node(b)=>(b,1),Pending::Data(b,n)=>(b,n)};
            let Completion::Read {sector,mut data}=done else {return Err(Error::Corrupt);};
            if sector!=block*8 || data.len()!=blocks as usize*4096 {return Err(Error::Corrupt);}
            self.pending=None;
            match pending {
                Pending::Data(block,blocks)=>{
                    self.last_data=Some(block);
                    if !self.full_blocks {data.truncate((self.inode.size-offset).min(u64::from(blocks)*4096) as usize);}
                    self.logical=self.logical.checked_add(blocks).ok_or(Error::Corrupt)?;self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};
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
                self.last_data=None;
                if self.reserving {return Err(Error::Corrupt);}
                let offset=u64::from(self.logical)*4096;
                let len=(self.inode.size-offset).min(4096) as usize;
                let mut bytes=Vec::new();bytes.try_reserve_exact(len).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;bytes.resize(len,0);
                self.logical+=1;self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};
                Ok(Some(FileEvent::Chunk{offset,bytes:bytes.into()}))
            }
            1=>{
                if self.reserving {
                    let remaining=out[1].checked_add(out[2]).and_then(|end|end.checked_sub(u64::from(self.logical))).ok_or(Error::Corrupt)?;
                    if remaining==0 || remaining>self.inode.size/4096-u64::from(self.logical) {return Err(Error::Corrupt);}
                    if self.logical==0 {self.journal_start=Some(out[0]);}
                    self.reserve(out[0],remaining)?;
                    self.journal_map.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    self.journal_map.push((u64::from(self.logical),out[0],remaining));
                    self.logical=self.logical.checked_add(u32::try_from(remaining).map_err(|_|Error::Corrupt)?).ok_or(Error::Corrupt)?;
                    self.depth=self.root_depth;self.parent=0;self.limit=if self.reserving {self.inode.size/4096} else {1u64<<32};return Ok(None);
                }
                // The extent callback has validated this physical run. Never cross its
                // logical boundary, EOF, the caller's bounded read, or device DMA limit.
                let extent_end=out[1].checked_add(out[2]).ok_or(Error::Corrupt)?;
                let remaining=extent_end.checked_sub(u64::from(self.logical)).ok_or(Error::Corrupt)?;
                let file_blocks=self.inode.size.div_ceil(4096)-u64::from(self.logical);
                let total_blocks=remaining.min(file_blocks).min(u64::from(self.batch_blocks))
                    .min((MAX_READ_BYTES/4096) as u64);
                let max_xfer=u64::from(self.device.max_transfer_sectors()/8);
                if total_blocks==0||max_xfer==0 {return Err(Error::Corrupt);}
                let read_qd=self.device.read_queue_depth().min(16);
                if total_blocks>max_xfer && read_qd>1 {
                    let mut issued=0u64;
                    let mut submitted=0usize;
                    while issued<total_blocks && submitted<read_qd {
                        let chunk=(total_blocks-issued).min(max_xfer) as u32;
                        let phys=out[0].checked_add(issued).ok_or(Error::Corrupt)?;
                        let sectors=u32::try_from(u64::from(chunk)*8).map_err(|_|Error::Corrupt)?;
                        if self.data_pipeline.try_reserve(1).is_err() {
                            // Reserve completion tracking BEFORE submitting to the device
                            // so a read can never be issued without a matching pipeline slot.
                            if submitted==0 {return Err(Error::Io(aluminos_block::Error::Resources));}
                            break;
                        }
                        match self.device.try_read(phys*8,sectors) {
                            Ok(())=>{
                                self.data_pipeline.push(PipelineChunk{block:phys,blocks:chunk,data:None});
                                issued+=u64::from(chunk);
                                submitted+=1;
                            }
                            Err(aluminos_block::Error::Busy) if submitted>0 => break,
                            Err(e)=>return Err(Error::Io(e)),
                        }
                    }
                    return Ok(None);
                }
                let blocks=total_blocks.min(max_xfer);
                let sectors=u32::try_from(blocks*8).map_err(|_|Error::Corrupt)?;
                self.device.try_read(out[0]*8,sectors).map_err(Error::Io)?;
                self.pending=Some(Pending::Data(out[0],blocks as u32));Ok(None)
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

unsafe extern "C" {
    fn aluminos_ext4_journal_writer(superblock:*const c_void,slen:usize,capacity:u64,bytes:*const c_void,length:usize,journal_blocks:u32,output:*mut u64)->c_int;
    fn aluminos_ext4_journal_recovery(superblock:*const c_void,slen:usize,capacity:u64,bytes:*const c_void,length:usize,journal_blocks:u32,output:*mut u64)->c_int;
}
/// Active journal ring cursor retained across lazy-checkpointed transactions.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct ActiveRing {
    pub(crate) next_block:u64,
    pub(crate) last_seq:u32,
    pub(crate) used_blocks:u64,
}
/// Owns the original dirty metadata and device. This is not a clean volume or
/// permission to write replay output; recovery must retain this ownership.
pub struct JournalImage<D:BlockDevice> {
    pub(crate) tid:Option<u64>,pub(crate) claims:crate::ledger::Claims,
    pub(crate) device:D,pub(crate) superblock:Vec<u8>,pub(crate) disk_superblock:Vec<u8>,pub(crate) ranges:ReservedRanges,map:Vec<(u64,u64,u64)>,pub(crate) bytes:Vec<u8>,pub(crate) parameters:[u64;7],inode_blocks:u32,pub(crate) journal_reserved:Vec<(u64,u64)>,pub(crate) active_ring:Option<ActiveRing>,pub(crate) journaled_blocks:Vec<u64>,
    pub(crate) compound_tx:bool,pub(crate) pending_tx:Vec<crate::journal::JournalBlock>,pub(crate) pending_ts:(u64,u32),pub(crate) pending_has_freed:bool,
}
// A session temporarily lends its sole device to a read operation while
// retaining authenticated journal state. Neither half is publicly constructible.
pub(crate) struct JournalLease {
    pub(crate) claims:crate::ledger::Claims,
    pub(crate) superblock:Vec<u8>,pub(crate) disk_superblock:Vec<u8>,ranges:ReservedRanges,map:Vec<(u64,u64,u64)>,bytes:Vec<u8>,parameters:[u64;7],inode_blocks:u32,journal_reserved:Vec<(u64,u64)>,pub(crate) active_ring:Option<ActiveRing>,pub(crate) journaled_blocks:Vec<u64>,
    pub(crate) compound_tx:bool,pub(crate) pending_tx:Vec<crate::journal::JournalBlock>,pub(crate) pending_ts:(u64,u32),pub(crate) pending_has_freed:bool,
}
impl JournalLease {
    pub(crate) fn bind<D:BlockDevice>(self,device:D)->crate::DirtyCheckpoint<D>{
        crate::DirtyCheckpoint{image:JournalImage{tid:None,claims:self.claims,device,superblock:self.superblock,disk_superblock:self.disk_superblock,ranges:self.ranges,map:self.map,bytes:self.bytes,parameters:self.parameters,inode_blocks:self.inode_blocks,journal_reserved:self.journal_reserved,active_ring:self.active_ring,journaled_blocks:self.journaled_blocks,compound_tx:self.compound_tx,pending_tx:self.pending_tx,pending_ts:self.pending_ts,pending_has_freed:self.pending_has_freed}}
    }
    pub(crate) fn has_pending_tx(&self)->bool{!self.pending_tx.is_empty()}
    pub(crate) fn pending_tx_len(&self)->usize{self.pending_tx.len()}
    pub(crate) fn ring_needs_checkpoint(&self)->bool {
        let Some(ring)=self.active_ring else {return false;};
        let span=self.parameters[1].saturating_sub(self.parameters[2]);
        ring.used_blocks.saturating_add(242)>span.saturating_mul(3)/4 || self.journaled_blocks.len()>1024
    }
}
impl<D:BlockDevice> JournalImage<D> {
    pub(crate) fn home_durable(&mut self)->Result<(),Error>{
        if let Some(tid)=self.tid {
            (self.ranges.hooks.ok_or(Error::State)?.journal_checkpoint)(tid)?;
            self.tid=None;
        }
        Ok(())
    }
    pub(crate) fn lease(self)->(D,JournalLease){
        (self.device,JournalLease{claims:self.claims,superblock:self.superblock,disk_superblock:self.disk_superblock,ranges:self.ranges,map:self.map,bytes:self.bytes,parameters:self.parameters,inode_blocks:self.inode_blocks,journal_reserved:self.journal_reserved,active_ring:self.active_ring,journaled_blocks:self.journaled_blocks,compound_tx:self.compound_tx,pending_tx:self.pending_tx,pending_ts:self.pending_ts,pending_has_freed:self.pending_has_freed})
    }
    pub(crate) fn can_merge_pending(&self,blocks:&[crate::journal::JournalBlock])->bool {
        let mut extra=0usize;
        for b in blocks {
            if !self.pending_tx.iter().any(|p|p.block==b.block) {
                extra+=1;
            }
        }
        self.pending_tx.len()+extra<=240
    }
    pub(crate) fn merge_pending(&mut self,blocks:&[crate::journal::JournalBlock],seconds:u64,nanos:u32)->Result<(),Error> {
        for b in blocks {
            if let Some(existing)=self.pending_tx.iter_mut().find(|p|p.block==b.block) {
                existing.bytes=b.bytes;
            } else {
                if self.pending_tx.len()>=240{return Err(Error::Unsupported);}
                self.pending_tx.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                self.pending_tx.push(crate::journal::JournalBlock{block:b.block,bytes:b.bytes});
            }
            if !self.journaled_blocks.contains(&b.block) && self.journaled_blocks.try_reserve(1).is_ok() {
                self.journaled_blocks.push(b.block);
            }
        }
        self.pending_ts=(seconds,nanos);
        Ok(())
    }
    /// True when the active journal ring exceeds 75% occupancy (leaving headroom
    /// for a maximum 242-block transaction) and should flush home writes + advance tail.
    pub(crate) fn ring_needs_checkpoint(&self)->bool {
        let Some(ring)=self.active_ring else {return false;};
        let span=self.parameters[1].saturating_sub(self.parameters[2]);
        ring.used_blocks.saturating_add(242)>span.saturating_mul(3)/4 || self.journaled_blocks.len()>1024
    }
    pub fn bytes(&self)->&[u8] {&self.bytes}
    /// filesystem blocks, journal blocks, first, start, sequence, features, seed.
    pub fn parameters(&self)->[u64;7] {self.parameters}
    pub(crate) fn header_sector(&self)->Result<u64,Error> {
        self.map.iter().find(|&&(logical,_,count)|logical==0&&count>0).map(|&(_,physical,_)|physical*8).ok_or(Error::Corrupt)
    }
    pub(crate) fn sector(&self,logical:u64)->Result<u64,Error> {
        if logical>=self.parameters[1]{return Err(Error::Corrupt);}
        let &(first,base,_)=self.map.iter().find(|&&(first,_,count)|logical>=first&&logical-first<count).ok_or(Error::Corrupt)?;
        Ok((base+logical-first)*8)
    }
    pub fn original_superblock(&self)->&[u8] {&self.superblock}
    pub fn permits_file_data(&self,block:u64,count:u32)->bool {self.ranges.permits_data(block,count)}
}
enum JournalState<D:BlockDevice> {
    Layout(InspectLayout<D>),Inode(ReadInode<D>,ReservedRanges),Map(Reading<D>),
    Read(JournalImage<D>,u64,u64,u32),Terminal,
}
/// Bounded asynchronous capture of an internal journal, including dirty-volume
/// admission. The journal's complete extent map is checked before reading its
/// contents. Each poll acquires at most one native device completion.
pub struct InspectJournal<D:BlockDevice> {state:JournalState<D>,superblock:Vec<u8>,clean:bool}
impl<D:BlockDevice> InspectJournal<D> {
    pub fn start(device:D)->Result<Self,Error> {Ok(Self{state:JournalState::Layout(InspectLayout::start_recovery(device)?),superblock:Vec::new(),clean:false})}
    pub(crate) fn start_writer(device:D)->Result<Self,Error> {
        if device.geometry().read_only{return Err(Error::Io(aluminos_block::Error::ReadOnly));}
        if !device.supports_flush(){return Err(Error::Unsupported);}
        Ok(Self{state:JournalState::Layout(InspectLayout::start(device)?),superblock:Vec::new(),clean:true})
    }
    pub fn poll(&mut self)->Result<Option<JournalImage<D>>,Error> {
        match core::mem::replace(&mut self.state,JournalState::Terminal) {
            JournalState::Layout(mut op)=>match op.poll()? {
                None=>{self.state=JournalState::Layout(op);Ok(None)},
                Some(ranges)=>{
                    let (device,superblock)=op.into_parts();self.superblock=superblock;
                    self.state=JournalState::Inode(if self.clean {ReadInode::start(device,ranges.journal)?}else{ReadInode::start_recovery(device,ranges.journal)?},ranges);Ok(None)
                },
            },
            JournalState::Inode(mut op,ranges)=>match op.poll()? {
                None=>{self.state=JournalState::Inode(op,ranges);Ok(None)},
                Some(inode)=>{
                    if inode.flags&0x80000==0||inode.mode&0xf000!=0x8000 {return Err(Error::Unsupported);}
                    if inode.size%4096!=0||inode.size<1024*4096||inode.size>262144*4096 {return Err(Error::Unsupported);}
                    let root_depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap()) as u32;
                    if root_depth>5 {return Err(Error::Corrupt);}
                    let limit=inode.size/4096;
                    self.state=JournalState::Map(Reading{device:op.into_device(),inode,ranges,root_depth,depth:root_depth,parent:0,logical:0,limit,pending:None,data_pipeline:Vec::new(),last_data:None,full_blocks:false,batch_blocks:1,cache:Vec::new(),reserving:true,journal_start:None,reserved:Vec::new(),nodes:Vec::new(),journal_map:Vec::new()});Ok(None)
                },
            },
            JournalState::Map(mut reader)=>{
                if !matches!(reader.poll()?,Some(FileEvent::End)) {self.state=JournalState::Map(reader);return Ok(None);}
                let physical=reader.journal_start.ok_or(Error::Corrupt)?;
                let ranges=reader.ranges.include_journal(&reader.reserved)?;
                reader.device.try_read(physical*8,8).map_err(Error::Io)?;
                let image=JournalImage{tid:None,claims:Default::default(),device:reader.device,superblock:core::mem::take(&mut self.superblock),disk_superblock:Vec::new(),ranges,map:reader.journal_map,bytes:Vec::new(),parameters:[0;7],inode_blocks:(reader.inode.size/4096) as u32,journal_reserved:reader.reserved,active_ring:None,journaled_blocks:Vec::new(),compound_tx:false,pending_tx:Vec::new(),pending_ts:(0,0),pending_has_freed:false};
                self.state=JournalState::Read(image,0,physical,8);Ok(None)
            },
            JournalState::Read(mut image,logical,physical,sectors)=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {self.state=JournalState::Read(image,logical,physical,sectors);return Ok(None);};
                let Completion::Read{sector,data}=done else {return Err(Error::Corrupt);};
                if sector!=physical*8||data.len()!=sectors as usize*512||image.bytes.len() as u64!=logical*4096 {return Err(Error::Corrupt);}
                if logical==0 {
                    let capacity=image.device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
                    // SAFETY: exact owned buffers and exclusive seven-u64 output.
                    let admit=if self.clean {aluminos_ext4_journal_writer}else{aluminos_ext4_journal_recovery};
                    crate::status(unsafe {admit(image.superblock.as_ptr().cast(),image.superblock.len(),capacity,data.as_ptr().cast(),data.len(),image.inode_blocks,image.parameters.as_mut_ptr())})?;
                    if self.clean {image.bytes=data.into_vec().map_err(Error::Io)?;return Ok(Some(image));}
                    if !(1024..=262144).contains(&image.parameters[1]) {return Err(Error::Unsupported);}
                    image.bytes.try_reserve_exact(image.parameters[1] as usize*4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                }
                image.bytes.extend_from_slice(&data);
                let next=logical+u64::from(sectors)/8;
                if next==image.parameters[1] {return Ok(Some(image));}
                if next>image.parameters[1] {return Err(Error::Corrupt);}
                let &(first,base,length)=image.map.iter().find(|&&(first,_,length)|next>=first&&next-first<length).ok_or(Error::Corrupt)?;
                let count=(length-(next-first)).min(image.parameters[1]-next).min(u64::from(image.device.max_transfer_sectors()/8));
                if count==0 {return Err(Error::Unsupported);}
                let block=base+next-first;
                image.device.try_read(block*8,count as u32*8).map_err(Error::Io)?;
                self.state=JournalState::Read(image,next,block,count as u32*8);Ok(None)
            },
            JournalState::Terminal=>Err(Error::State),
        }
    }
}

/// Maximum owned read result; independent of the device DMA transfer limit.
pub const MAX_READ_BYTES: usize = 1024 * 1024;
/// Maximum single write request size; large writes use data=ordered with
/// coalesced multi-block data transfers before a single metadata journal commit.
pub const MAX_WRITE_BYTES: usize = 64 * 1024 * 1024;

// Reserve the complete block span a single completion may retain, capped by
// the existing per-read DMA/result limit. Larger cached backing must be copied.
// Use the caller's original request even when EOF shortens the result.
pub(crate) fn read_capacity(offset:u64,length:usize)->usize {
    if length==0 {return 0}
    ((offset%4096) as usize+length).div_ceil(4096).saturating_mul(4096).min(MAX_READ_BYTES)
}

/// Exclusive open inode with bounded async positional reads. No inode lookup,
/// journal admission, or whole-file copy is repeated for successive reads.
/// The device remains owned until close/drop; write sharing is not enabled.
pub struct ReadHandle<D:BlockDevice> {reader:Reading<D>,request:Option<ReadRequest>,failed:bool}
struct ReadRequest {offset:u64,length:usize,capacity:usize,done:usize,discard:bool,bytes:Vec<u8>}
impl<D:BlockDevice> ReadHandle<D> {
    /// Arm only a real outstanding read; chunk assembly needs a software turn.
    pub fn prepare_read_wait(&mut self)->Result<bool,Error>{
        if self.failed || self.request.is_none(){return Err(Error::State)}
        if (self.reader.pending.is_none() && self.reader.data_pipeline.is_empty())
            || self.reader.data_pipeline.first().is_some_and(|c| c.data.is_some())
        {
            return Ok(true)
        }
        self.reader.device.prepare_wait().map_err(Error::Io)
    }
    pub fn inode_number(&self)->u32 {self.reader.inode.number}
    pub fn len(&self)->u64 {self.reader.inode.size}
    pub fn is_empty(&self)->bool {self.len()==0}
    /// At most MAX_READ_BYTES per operation, with independently bounded DMA.
    /// Busy/oversized requests preserve the
    /// current operation. No submitted DMA buffer is borrowed from a caller.
    pub fn read_at(&mut self,offset:u64,length:usize)->Result<(),Error> {
        self.start_read(offset,length,false)
    }
    /// Speculative readahead into the underlying block cache without allocating
    /// or copying an owned response buffer.
    pub(crate) fn prefetch_at(&mut self,offset:u64,length:usize)->Result<(),Error> {
        self.start_read(offset,length,true)
    }
    fn start_read(&mut self,offset:u64,length:usize,discard:bool)->Result<(),Error> {
        if self.failed || self.request.is_some(){return Err(Error::State);}
        if length>MAX_READ_BYTES {return Err(Error::Unsupported);}
        let capacity=read_capacity(offset,length);
        let length=length.min(self.len().saturating_sub(offset).min(MAX_READ_BYTES as u64) as usize);
        let bytes=Vec::new();
        if length!=0 {
            self.reader.logical=u32::try_from(offset/4096).map_err(|_|Error::Unsupported)?;
            self.reader.depth=self.reader.root_depth;self.reader.parent=0;self.reader.limit=1u64<<32;
        }
        self.request=Some(ReadRequest{offset,length,capacity,done:0,discard,bytes});Ok(())
    }
    pub fn poll_read(&mut self)->Result<Option<ReadBuffer>,Error> {
        if self.failed{return Err(Error::State);}
        if self.request.is_none(){return Err(Error::State);}
        let result=self.step_read();
        if result.is_err(){self.failed=true;self.request.take();}
        result
    }
    fn step_read(&mut self)->Result<Option<ReadBuffer>,Error> {
        let request=self.request.as_mut().ok_or(Error::State)?;
        if request.done==request.length {return Ok(Some(self.request.take().ok_or(Error::State)?.bytes.into()));}
        let end=request.offset.checked_add(request.length as u64).ok_or(Error::Corrupt)?;
        let unread=end.checked_sub(u64::from(self.reader.logical)*4096).ok_or(Error::Corrupt)?;
        self.reader.batch_blocks=if self.reader.inode.mode&0xf000==0x8000 {unread.div_ceil(4096).min((MAX_READ_BYTES/4096) as u64) as u32} else {1};
        match self.reader.poll()? {
            None=>Ok(None),
            Some(FileEvent::End)=>Err(Error::Corrupt),
            Some(FileEvent::Chunk{offset,bytes})=>{
                let wanted=request.offset.checked_add(request.done as u64).ok_or(Error::Corrupt)?;
                let start=usize::try_from(wanted.checked_sub(offset).ok_or(Error::Corrupt)?).map_err(|_|Error::Corrupt)?;
                if start>=bytes.len(){return Err(Error::Corrupt);}
                let count=(bytes.len()-start).min(request.length-request.done);
                if request.discard {
                    request.done+=count;
                    return if request.done==request.length {
                        self.request.take();
                        Ok(Some(Vec::new().into()))
                    } else {
                        Ok(None)
                    };
                }
                // A single immutable completion often covers the entire request.
                // Transfer its owned/shared view instead of allocating and copying a
                // second response. Retained capacity must fit the request
                // backing-capacity charge; larger cached slices keep the copy path.
                if request.done==0 && count==request.length && bytes.capacity()<=request.capacity {
                    let bytes=bytes.view(start..start+count).map_err(Error::Io)?;
                    self.request.take();
                    return Ok(Some(bytes));
                }
                request.bytes.try_reserve_exact(request.length-request.bytes.len())
                    .map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                if request.bytes.capacity()>request.length{return Err(Error::Io(aluminos_block::Error::Resources));}
                request.bytes.extend_from_slice(&bytes[start..start+count]);
                request.done=request.bytes.len();
                if request.done==request.length {Ok(Some(self.request.take().ok_or(Error::State)?.bytes.into()))} else {Ok(None)}
            },
        }
    }
}

#[path="session.rs"]
pub(crate) mod session;
pub use session::{MAX_BATCH_STAT_INODES,MAX_GROUP_INODES,ReadMount,ReadSession,WriteSession,FileId,FileKind,ReplyMeta,SessionEvent};

#[path="overwrite.rs"]
mod overwrite;
pub use overwrite::Overwrite;

#[path="append.rs"]
pub(crate) mod append;
pub use append::Append;

#[path="namespace.rs"]
pub(crate) mod namespace;
pub use namespace::{Rename,Link,Unlink};

#[path="chmod.rs"]
pub(crate) mod chmod;

#[path="truncate.rs"]
mod truncate;
pub use truncate::Truncate;

#[path="create.rs"]
mod create;
pub use create::{Create,CreateOptions};

#[path="readlink.rs"]
mod readlink;

#[path="resolve.rs"]
pub(crate) mod resolve;
#[path="lookup_cache.rs"]
pub(crate) mod lookup_cache;

#[cfg(test)]
mod read_capacity_tests {
    #[test]
    fn backing_reservations_are_block_spans_with_existing_per_read_limit(){
        use super::{read_capacity,MAX_READ_BYTES};
        for (offset,length,expected) in [(0,0,0),(0,1,4096),(4095,2,8192),
            (0,413116,413696),(u64::MAX,1,4096),(1,MAX_READ_BYTES,MAX_READ_BYTES)] {
            assert_eq!(read_capacity(offset,length),expected);
        }
    }
}
