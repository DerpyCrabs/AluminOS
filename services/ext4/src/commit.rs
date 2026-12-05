//! Single-owner JBD2 commit with explicit stable-storage barriers.
//! This is a block-transaction primitive; filesystem mutations must supply
//! allocated, checked destination blocks under their own metadata ownership.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,InspectJournal,JournalImage,ReplayPlan,ReplayWrite,status};
use crate::journal::{EncodedTransaction,JournalBlock};
unsafe extern "C" {
    fn aluminos_ext4_directory_parent(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_directory_parent_remove(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_orphan_add(s:*mut c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,seconds:u64,ns:u32)->c_int;
    fn aluminos_ext4_replayed_super(before:*const c_void,after:*const c_void,capacity:u64)->c_int;
    fn aluminos_ext4_inode_links_change(input:*const c_void,length:usize,capacity:u64,number:u32,raw:*mut c_void,len:usize,seconds:u64,nanoseconds:u32,delta:c_int)->c_int;
    fn aluminos_ext4_namespace_touch(input:*const c_void,length:usize,capacity:u64,number:u32,raw:*mut c_void,len:usize,seconds:u64,nanoseconds:u32,directory:c_int)->c_int;
    fn aluminos_ext4_begin_write(input:*const c_void,length:usize,capacity:u64,output:*mut c_void)->c_int;
    fn aluminos_jbd2_activate(input:*const c_void,length:usize,sequence:u32,start:u32,output:*mut c_void)->c_int;
}
pub struct OpenJournal<D:BlockDevice> {capture:InspectJournal<D>}
pub struct WriteJournal<D:BlockDevice> {image:JournalImage<D>}
impl<D:BlockDevice> OpenJournal<D> {
    pub fn start(device:D)->Result<Self,Error>{Ok(Self{capture:InspectJournal::start_writer(device)?})}
    pub fn poll(&mut self)->Result<Option<WriteJournal<D>>,Error> {
        Ok(self.capture.poll()?.map(|image|WriteJournal{image}))
    }
}
pub struct Commit<D:BlockDevice> {
    image:Option<JournalImage<D>>,encoded:EncodedTransaction,blocks:Vec<JournalBlock>,
    primary_before:Option<Vec<u8>>,primary_after:Option<Vec<u8>>,
    pending:Vec<u64>,next:usize,depth:usize,stage:u8,start:u64,resume:[u32;2],already_dirty:bool,
}
/// Commit record and all its referenced data are durable. Home blocks have not
/// been checkpointed; the dirty marker and active journal remain on disk.
pub struct Committed<D:BlockDevice> {image:JournalImage<D>,blocks:Vec<JournalBlock>,resume:[u32;2]}
impl<D:BlockDevice> Committed<D> {
    pub fn checkpoint(self)->Result<ReplayWrite<D>,Error> {
        ReplayPlan{image:self.image,blocks:self.blocks,resume:self.resume}.apply()
    }
}
fn buffer(length:usize)->Result<Vec<u8>,Error> {
    let mut bytes=Vec::new();bytes.try_reserve_exact(length).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;bytes.resize(length,0);Ok(bytes)
}
impl<D:BlockDevice> WriteJournal<D> {
    pub(crate) fn chmod_inode(&self,inode:&crate::Inode,raw:&mut[u8],uid:u32,mode:u16,seconds:u64,ns:u32)->Result<(),Error>{
        crate::file::chmod::stage(&self.image.superblock,self.image.device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?,inode,raw,uid,mode,seconds,ns)
    }
    pub(crate) fn orphan_inode(&self,superblock:&mut [u8],inode:&crate::Inode,raw:&mut [u8],seconds:u64,ns:u32)->Result<(),Error>{
        if superblock!=self.image.superblock{return Err(Error::Corrupt)}
        status(unsafe{aluminos_ext4_orphan_add(superblock.as_mut_ptr().cast(),superblock.len(),self.image.device.geometry().sectors*512,inode.number,raw.as_mut_ptr().cast(),raw.len(),seconds,ns)})
    }
    pub(crate) fn commit_orphan(self,blocks:&[JournalBlock],seconds:u64,ns:u32)->Result<Commit<D>,Error>{
        if !blocks.iter().any(|b|b.block==0&&u32::from_le_bytes(b.bytes[1256..1260].try_into().unwrap())!=0){return Err(Error::State)}
        self.prepare(blocks,seconds,ns,false,true)
    }
    pub(crate) fn into_unmodified(self)->(D,crate::ReservedRanges){(self.image.device,self.image.ranges)}
    pub(crate) fn change_links(&self,inode:&crate::Inode,raw:&mut [u8],seconds:u64,ns:u32,delta:i32)->Result<(),Error> {
        // SAFETY: exact owned inode slice and admitted superblock; no retained pointers.
        status(unsafe{aluminos_ext4_inode_links_change(self.image.superblock.as_ptr().cast(),self.image.superblock.len(),self.image.device.geometry().sectors*512,inode.number,raw.as_mut_ptr().cast(),raw.len(),seconds,ns,delta)})
    }
    pub(crate) fn move_directory_parent(&self,inode:&crate::Inode,raw:&mut [u8],seconds:u64,ns:u32,add:bool)->Result<(),Error>{
        let change=if add{aluminos_ext4_directory_parent}else{aluminos_ext4_directory_parent_remove};
        status(unsafe{change(self.image.superblock.as_ptr().cast(),self.image.superblock.len(),self.image.device.geometry().sectors*512,inode.number,raw.as_mut_ptr().cast(),raw.len(),seconds,ns)})
    }
    pub(crate) fn touch_namespace(&self,inode:&crate::Inode,raw:&mut [u8],seconds:u64,ns:u32,directory:bool)->Result<(),Error> {
        // SAFETY: exact owned inode slice and admitted superblock, no retained pointers.
        status(unsafe{aluminos_ext4_namespace_touch(self.image.superblock.as_ptr().cast(),self.image.superblock.len(),self.image.device.geometry().sectors*512,inode.number,raw.as_mut_ptr().cast(),raw.len(),seconds,ns,i32::from(directory))})
    }
    /// Block zero, when present, must contain a checksummed CLEAN replacement
    /// superblock and unchanged surrounding bytes. The transaction makes its
    /// recovery-bit transition privately; geometry/journal identity cannot
    /// change. Original counters stay on disk until checkpoint/recovery.
    pub fn commit(self,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32)->Result<Commit<D>,Error> {
        self.prepare(blocks,seconds,nanoseconds,false,false)
    }
    // Only the post-FLUSH DirtyCheckpoint owner may supply an already dirty
    // image. An arbitrary dirty disk or captured active journal cannot enter.
    pub(crate) fn from_checkpoint(image:JournalImage<D>,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32)->Result<Commit<D>,Error>{
        Self{image}.prepare(blocks,seconds,nanoseconds,true,true)
    }
    fn prepare(mut self,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32,already_dirty:bool,dirty_primary:bool)->Result<Commit<D>,Error> {
        let parameters=self.image.parameters;
        if parameters[3]!=0{return Err(Error::State)}
        let start=parameters[2];let sequence=(parameters[4] as u32).wrapping_add(1);
        if blocks.is_empty()||blocks.len()>64{return Err(Error::Unsupported);}
        for block in blocks {
            if block.block>=parameters[0]||self.image.journal_reserved.iter().any(|&(a,b)|block.block>=a&&block.block<b){return Err(Error::Corrupt);}
        }
        let depth=self.image.device.queue_depth().min(32);
        if depth==0||self.image.device.max_transfer_sectors()<8{return Err(Error::Unsupported);}
        let mut pending=Vec::new();pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut owned=Vec::new();owned.try_reserve_exact(blocks.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for block in blocks {owned.push(JournalBlock{block:block.block,bytes:block.bytes});}
        let mut dirty=buffer(1024)?;let mut active=buffer(4096)?;
        // SAFETY: disjoint exact-size owned buffers, no retained pointers.
        if already_dirty {dirty.copy_from_slice(&self.image.superblock);}else{
            status(unsafe {aluminos_ext4_begin_write(self.image.superblock.as_ptr().cast(),1024,self.image.device.geometry().sectors*512,dirty.as_mut_ptr().cast())})?;
        }
        let mut primary_before=None;let mut primary_after=None;
        for block in &mut owned {
            if block.block!=0{continue;}
            let mut after=buffer(1024)?;
            // SAFETY: exact, disjoint live buffers. Both candidates are checked
            // by the Linux-backed superblock admission/checksum routines.
            if dirty_primary {after.copy_from_slice(&block.bytes[1024..2048]);}else{
                status(unsafe {aluminos_ext4_begin_write(block.bytes[1024..2048].as_ptr().cast(),1024,self.image.device.geometry().sectors*512,after.as_mut_ptr().cast())})?;
            }
            status(unsafe {aluminos_ext4_replayed_super(dirty.as_ptr().cast(),after.as_ptr().cast(),self.image.device.geometry().sectors*512)})?;
            block.bytes[1024..2048].copy_from_slice(&after);
            primary_after=Some(after);
        }
        let uuid:&[u8;16]=self.image.bytes[48..64].try_into().map_err(|_|Error::Corrupt)?;
        let encoded=EncodedTransaction::prepare(parameters[5] as u32,sequence,uuid,parameters[0],&owned,seconds,nanoseconds)?;
        let end=start.checked_add(encoded.body_blocks() as u64+1).ok_or(Error::Corrupt)?;
        if end>parameters[1]{return Err(Error::Io(aluminos_block::Error::Resources));}
        for logical in start..end {self.image.sector(logical)?;}
        status(unsafe {aluminos_jbd2_activate(self.image.bytes.as_ptr().cast(),4096,sequence,start as u32,active.as_mut_ptr().cast())})?;
        let original=core::mem::replace(&mut self.image.superblock,dirty);
        if primary_after.is_some(){primary_before=Some(original);}
        self.image.bytes=active;
        self.image.parameters[3]=start;self.image.parameters[4]=u64::from(sequence);
        Ok(Commit{image:Some(self.image),encoded,blocks:owned,pending,next:0,depth,stage:if primary_after.is_some(){9}else if already_dirty{11}else{0},start,primary_before,primary_after,already_dirty,
            resume:[sequence.wrapping_add(2),if end==parameters[1]{start as u32}else{end as u32}]})
    }
}
impl<D:BlockDevice> Commit<D> {
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();
        if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.image.take();}
        result
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        let image=self.image.as_mut().ok_or(Error::State)?;
        match self.stage {
            9=>{image.device.set_io_class(aluminos_block::IoClass::Demand);image.device.try_read(0,8).map_err(Error::Io)?;self.stage=10;},
            10=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                let Completion::Read{sector:0,data}=done else{return Err(Error::Corrupt);};
                if data.len()!=4096{return Err(Error::Corrupt);}
                let block=self.blocks.iter().find(|b|b.block==0).ok_or(Error::State)?;
                if data[..1024]!=block.bytes[..1024]||data[2048..]!=block.bytes[2048..]||
                    data[1024..2048]!=self.primary_before.as_ref().ok_or(Error::State)?[..]{return Err(Error::Corrupt);}
                self.primary_before=None;self.stage=if self.already_dirty{11}else{0};
            },
            11=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(image.header_sector()?,&image.bytes).map_err(Error::Io)?;self.stage=3;},
            0=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(2,&image.superblock).map_err(Error::Io)?;self.stage=1;},
            1|3|7=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                let (sector,sectors)=match self.stage {
                    1=>(2,2),3=>(image.header_sector()?,8),_=>(image.sector(self.start+self.encoded.body_blocks() as u64)?,8),
                };
                if !matches!(done,Completion::Write{sector:s,sectors:n} if s==sector&&n==sectors){return Err(Error::Corrupt);}
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_flush().map_err(Error::Io)?;self.stage+=1;
            },
            2|4|6|8=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Flush){return Err(Error::Corrupt);}
                match self.stage {
                    2=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(image.header_sector()?,&image.bytes).map_err(Error::Io)?;self.stage=3;},
                    4=>self.stage=5,
                    6=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(image.sector(self.start+self.encoded.body_blocks() as u64)?,self.encoded.commit()).map_err(Error::Io)?;self.stage=7;},
                    _=>{
                        if let Some(after)=self.primary_after.take(){image.superblock=after;}
                        return Ok(Some(Committed{image:self.image.take().ok_or(Error::State)?,blocks:core::mem::take(&mut self.blocks),resume:self.resume}));
                    },
                }
            },
            5=>{
                if !self.pending.is_empty() {
                    let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                    let Completion::Write{sector,sectors:8}=done else {return Err(Error::Corrupt);};
                    let index=self.pending.iter().position(|&s|s==sector).ok_or(Error::Corrupt)?;self.pending.swap_remove(index);
                }
                while self.next<self.encoded.body_blocks()&&self.pending.len()<self.depth {
                    let sector=image.sector(self.start+self.next as u64)?;
                    image.device.set_io_class(aluminos_block::IoClass::Sync);
                    image.device.try_write(sector,self.encoded.body(self.next).ok_or(Error::State)?).map_err(Error::Io)?;
                    self.pending.push(sector);self.next+=1;
                }
                if self.next==self.encoded.body_blocks()&&self.pending.is_empty(){image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_flush().map_err(Error::Io)?;self.stage=6;}
            },
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}
