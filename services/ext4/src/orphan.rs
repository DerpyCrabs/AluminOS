//! Read-only orphan-chain admission after journal replay. No ordinary mount or
//! clean-state transition is authorized by this result. Extent ownership and
//! reclamation remain the transaction owner's responsibility.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,Inode,status};
unsafe extern "C" {
    fn aluminos_ext4_orphan_metadata(s:*const c_void,n:usize,capacity:u64,out:*mut c_void)->c_int;
    fn aluminos_ext4_inode_location(s:*const c_void,n:usize,capacity:u64,number:u32,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_group(s:*const c_void,n:usize,capacity:u64,number:u32,desc:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_allocated(s:*const c_void,n:usize,capacity:u64,number:u32,desc:*const c_void,b:*const c_void,len:usize)->c_int;
    fn aluminos_ext4_orphan_view(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*const c_void,len:usize,out:*mut u64,root:*mut c_void)->c_int;
}
#[derive(Clone,Copy)]
enum Phase {Super,Locate,Group,Bitmap,Inode,Terminal}
pub struct InspectOrphans<D:BlockDevice> {
    device:Option<D>,capacity:u64,limit:usize,phase:Phase,expected:(u64,usize),
    original:Vec<u8>,view:[u8;1024],descriptor:[u8;64],number:u32,group:u32,index:u32,table:u64,
    inodes:Vec<Inode>,
}
pub struct OrphanChain<D:BlockDevice> {device:D,superblock:Vec<u8>,inodes:Vec<Inode>}
impl<D:BlockDevice> OrphanChain<D> {
    pub fn inodes(&self)->&[Inode]{&self.inodes}
    /// Actual on-disk superblock, including recovery marker and orphan head.
    pub fn superblock(&self)->&[u8]{&self.superblock}
    /// Inspection has not reclaimed anything or made the filesystem clean.
    pub fn into_device(self)->D{self.device}
}
impl<D:BlockDevice> InspectOrphans<D> {
    /// `limit` bounds retained chain metadata (1..4096 inodes). A longer chain
    /// returns Unsupported without modifying storage or publishing a prefix.
    pub fn start(mut device:D,limit:usize)->Result<Self,Error>{
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        if limit==0||limit>4096||capacity<2048||device.max_transfer_sectors()<8{return Err(Error::Unsupported)}
        device.try_read(2,2).map_err(Error::Io)?;
        Ok(Self{device:Some(device),capacity,limit,phase:Phase::Super,expected:(2,1024),original:Vec::new(),view:[0;1024],descriptor:[0;64],number:0,group:0,index:0,table:0,inodes:Vec::new()})
    }
    fn submit(&mut self,block:u64,phase:Phase)->Result<(),Error>{
        let sector=block.checked_mul(8).ok_or(Error::Corrupt)?;
        if sector.checked_add(8).is_none_or(|n|n>self.capacity/512){return Err(Error::Corrupt)}
        self.device.as_mut().ok_or(Error::State)?.try_read(sector,8).map_err(Error::Io)?;
        self.expected=(sector,4096);self.phase=phase;Ok(())
    }
    pub fn poll(&mut self)->Result<Option<OrphanChain<D>>,Error>{
        let result=self.step();if result.is_err()||matches!(result,Ok(Some(_))){self.phase=Phase::Terminal;self.device.take();}result
    }
    fn step(&mut self)->Result<Option<OrphanChain<D>>,Error>{
        if matches!(self.phase,Phase::Terminal){return Err(Error::State)}
        if matches!(self.phase,Phase::Locate){
            if self.number==0{return Ok(Some(OrphanChain{device:self.device.take().ok_or(Error::State)?,superblock:core::mem::take(&mut self.original),inodes:core::mem::take(&mut self.inodes)}))}
            if self.inodes.iter().any(|inode|inode.number==self.number){return Err(Error::Corrupt)}
            if self.inodes.len()==self.limit{return Err(Error::Unsupported)}
            let mut location=[0;3];status(unsafe{aluminos_ext4_inode_location(self.view.as_ptr().cast(),1024,self.capacity,self.number,location.as_mut_ptr())})?;
            self.group=location[0] as u32;self.index=location[2] as u32;self.submit(location[1],Phase::Group)?;return Ok(None)
        }
        let Some(done)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)?else{return Ok(None)};
        let Completion::Read{sector,data}=done else{return Err(Error::Corrupt)};
        if (sector,data.len())!=self.expected{return Err(Error::Corrupt)}
        // SAFETY: every C call borrows exact live buffers, with disjoint outputs;
        // pointers are never retained and no I/O is hidden in those routines.
        match self.phase {
            Phase::Super=>{
                status(unsafe{aluminos_ext4_orphan_metadata(data.as_ptr().cast(),data.len(),self.capacity,self.view.as_mut_ptr().cast())})?;
                self.number=u32::from_le_bytes(data[232..236].try_into().unwrap());self.original=data.into_vec().map_err(Error::Io)?;self.phase=Phase::Locate;
            },
            Phase::Group=>{
                let offset=(self.group as usize%64)*64;self.descriptor.copy_from_slice(&data[offset..offset+64]);
                let mut out=[0;2];let rc=unsafe{aluminos_ext4_inode_group(self.view.as_ptr().cast(),1024,self.capacity,self.number,self.descriptor.as_ptr().cast(),out.as_mut_ptr())};if rc==-2{return Err(Error::Corrupt)}status(rc)?;
                self.table=out[0];self.submit(out[1],Phase::Bitmap)?;
            },
            Phase::Bitmap=>{
                let rc=unsafe{aluminos_ext4_inode_allocated(self.view.as_ptr().cast(),1024,self.capacity,self.number,self.descriptor.as_ptr().cast(),data.as_ptr().cast(),data.len())};if rc==-2{return Err(Error::Corrupt)}status(rc)?;
                self.submit(self.table,Phase::Inode)?;
            },
            Phase::Inode=>{
                let offset=(self.index as usize%16)*256;let raw=&data[offset..offset+256];let mut out=[0;5];let mut root=[0u8;60];
                status(unsafe{aluminos_ext4_orphan_view(self.original.as_ptr().cast(),1024,self.capacity,self.number,raw.as_ptr().cast(),256,out.as_mut_ptr(),root.as_mut_ptr().cast())})?;
                if out[1].div_ceil(4096)>u64::from(u32::MAX)||u16::from_le_bytes(root[6..8].try_into().unwrap())>5{return Err(Error::Unsupported)}
                self.inodes.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                self.inodes.push(Inode{metadata:crate::metadata::decode(&self.view,self.capacity,self.number,raw)?,number:self.number,mode:out[0] as u16,size:out[1],flags:out[2] as u32,seed:out[3] as u32,root,disk_block:self.table,disk_offset:offset,raw:raw.try_into().unwrap()});
                self.number=out[4] as u32;self.phase=Phase::Locate;
            },
            Phase::Locate|Phase::Terminal=>return Err(Error::State),
        }Ok(None)
    }
}

// Move the authenticated journal owner through existing asynchronous readers
// without duplicating the device or rebuilding/capturing its journal mapping.
struct CheckpointDevice<D:BlockDevice>(crate::DirtyCheckpoint<D>);
impl<D:BlockDevice> BlockDevice for CheckpointDevice<D> {
    fn geometry(&self)->aluminos_block::Geometry{self.0.image.device.geometry()}
    fn queue_depth(&self)->usize{self.0.image.device.queue_depth()}
    fn max_transfer_sectors(&self)->u32{self.0.image.device.max_transfer_sectors()}
    fn supports_flush(&self)->bool{self.0.image.device.supports_flush()}
    fn try_read(&mut self,s:u64,n:u32)->Result<(),aluminos_block::Error>{self.0.image.device.try_read(s,n)}
    fn try_write(&mut self,s:u64,b:&[u8])->Result<(),aluminos_block::Error>{self.0.image.device.try_write(s,b)}
    fn try_flush(&mut self)->Result<(),aluminos_block::Error>{self.0.image.device.try_flush()}
    fn poll(&mut self)->Result<Option<Completion>,aluminos_block::Error>{self.0.image.device.poll()}
}
enum ReclaimState<D:BlockDevice>{
    Inspect(InspectOrphans<CheckpointDevice<D>>),Prepare(crate::Truncate<CheckpointDevice<D>>),Commit(crate::Commit<D>),Terminal,
}
/// Journal one complete orphan reclamation after validating the chain.
/// The default entry selects its head; selected() accepts a specific member.
/// This recovery operation requires an exclusive device, with no live file
/// handles. It returns durable commit authority; checkpoint/finalization remain
/// explicit. An over-limit tree or chain is rejected without partial cleanup.
pub struct ReclaimOrphan<D:BlockDevice>{state:ReclaimState<D>,target:Option<u32>,previous:u32,seconds:u64,ns:u32,allow_partial:bool,partial_remaining:bool}
impl<D:BlockDevice> ReclaimOrphan<D>{
    pub fn start(owner:crate::DirtyCheckpoint<D>,limit:usize,seconds:u64,ns:u32)->Result<Self,Error>{
        if seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported)}
        Ok(Self{state:ReclaimState::Inspect(InspectOrphans::start(CheckpointDevice(owner),limit)?),target:None,previous:0,seconds,ns,allow_partial:false,partial_remaining:false})
    }
    pub(crate) fn with_partial(mut self)->Self{self.allow_partial=true;self}
    pub(crate) fn has_more_work(&self)->bool{self.partial_remaining}
    pub(crate) fn predecessor(&self)->u32{self.previous}
    /// Reclaim one selected member after validating the complete chain. The
    /// caller must hold exclusive ownership and have no live handles for this
    /// inode; surviving predecessors must be refreshed after checkpoint.
    pub fn selected(owner:crate::DirtyCheckpoint<D>,number:u32,limit:usize,seconds:u64,ns:u32)->Result<Self,Error>{
        if number==0{return Err(Error::Unsupported)}
        let mut op=Self::start(owner,limit,seconds,ns)?;op.target=Some(number);Ok(op)
    }
    pub fn poll(&mut self)->Result<Option<crate::Committed<D>>,Error>{
        match core::mem::replace(&mut self.state,ReclaimState::Terminal){
            ReclaimState::Inspect(mut scan)=>match scan.poll()? {
                None=>{self.state=ReclaimState::Inspect(scan);Ok(None)},
                Some(mut chain)=>{
                    if chain.superblock!=chain.device.0.superblock(){return Err(Error::Corrupt)}
                    if chain.inodes.is_empty(){return Err(Error::Unsupported)}
                    let index=if let Some(number)=self.target{chain.inodes.iter().position(|i|i.number==number).ok_or(Error::NotFound)?}else{0};
                    let predecessor=index.checked_sub(1).map(|i|chain.inodes[i].clone());self.previous=predecessor.as_ref().map_or(0,|i|i.number);
                    let head=chain.inodes.remove(index);let ranges=chain.device.0.image.ranges.try_copy()?;
                    let mut op=crate::Truncate::orphan(chain.device,head,ranges,predecessor,self.seconds,self.ns)?;
                    if self.allow_partial{op=op.with_partial();}
                    self.state=ReclaimState::Prepare(op);Ok(None)
                },
            },
            ReclaimState::Prepare(mut op)=>match op.poll_orphan()?{
                None=>{self.state=ReclaimState::Prepare(op);Ok(None)},
                Some((device,blocks))=>{
                    self.partial_remaining=op.has_more_work();
                    let commit=if op.is_partial_mode() {
                        device.0.commit_durable(&blocks,self.seconds,self.ns)?
                    } else {
                        device.0.commit(&blocks,self.seconds,self.ns)?
                    };
                    self.state=ReclaimState::Commit(commit);Ok(None)
                },
            },
            ReclaimState::Commit(mut op)=>match op.poll()?{
                None=>{self.state=ReclaimState::Commit(op);Ok(None)},Some(done)=>Ok(Some(done)),
            },
            ReclaimState::Terminal=>Err(Error::State),
        }
    }
}
