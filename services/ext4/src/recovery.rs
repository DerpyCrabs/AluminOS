extern crate alloc;
use alloc::vec::Vec;
use crate::{Error,status};
use core::ffi::{c_int,c_void};
unsafe extern "C" {
    fn aluminos_ext4_recovery_metadata(bytes:*const c_void,length:usize,capacity:u64,output:*mut c_void)->c_int;
}
/// Private in-memory view only; callers keep the original recovery marker.
/// Never write these bytes to disk or publish a normal filesystem handle.
pub(crate) fn metadata_view(raw:&[u8],capacity:u64)->Result<Vec<u8>,Error> {
    let mut view=Vec::new();view.try_reserve_exact(1024).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;view.resize(1024,0);
    // SAFETY: live input and exclusive exact-sized output, no pointer retention.
    status(unsafe {aluminos_ext4_recovery_metadata(raw.as_ptr().cast(),raw.len(),capacity,view.as_mut_ptr().cast())})?;
    Ok(view)
}

use aluminos_block::{BlockDevice,Completion};
use crate::JournalImage;
#[repr(C)]
struct ReplayedBlock {block:u64,bytes:[u8;4096]}
#[repr(C)]
struct RevokeSlot {block:u64,sequence:u32,reserved:u32}
unsafe extern "C" {
    fn aluminos_jbd2_replay(bytes:*const c_void,length:usize,config:*const u64,uuid:*const u8,volume:u64,slots:*mut c_void,capacity:usize,output:*mut c_void,output_capacity:usize,output_count:*mut usize)->c_int;
}
/// A complete checked replay result, bound to the device that supplied it.
/// This does not authorize clearing the dirty marker or mounting the volume.
pub struct ReplayPlan<D:BlockDevice> {image:JournalImage<D>,blocks:Vec<ReplayedBlock>}
impl<D:BlockDevice> JournalImage<D> {
    /// CPU-only bounded Linux replay. No device I/O and no locks; invoke from a
    /// task context. max_blocks is a memory bound, not permission to drop data.
    pub fn plan(mut self,max_blocks:usize)->Result<ReplayPlan<D>,Error> {
        if max_blocks==0||max_blocks>4096 {return Err(Error::Unsupported);}
        let mut blocks=Vec::new();blocks.try_reserve_exact(max_blocks).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for _ in 0..max_blocks {blocks.push(ReplayedBlock{block:0,bytes:[0;4096]});}
        let mut count=0;
        if self.parameters[3]!=0 {
            let mut slots=Vec::new();slots.try_reserve_exact(8192).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            for _ in 0..8192 {slots.push(RevokeSlot{block:0,sequence:0,reserved:0});}
            let config=[self.parameters[2],self.parameters[3],self.parameters[4],self.parameters[5],self.parameters[6]];
            // SAFETY: repr(C) arrays are initialized, aligned and exclusive;
            // journal/config/UUID remain live and immutable throughout all passes.
            let result=unsafe {aluminos_jbd2_replay(self.bytes.as_ptr().cast(),self.bytes.len(),config.as_ptr(),self.bytes[48..64].as_ptr(),self.parameters[0],slots.as_mut_ptr().cast(),slots.len(),blocks.as_mut_ptr().cast(),blocks.len(),&mut count)};
            match result {0=>{},-12|-28=>return Err(Error::Io(aluminos_block::Error::Resources)),other=>status(other)?}
        }
        if count>max_blocks {return Err(Error::Corrupt);}
        blocks.truncate(count);blocks.sort_unstable_by_key(|block|block.block);
        if blocks.windows(2).any(|pair|pair[0].block==pair[1].block) {return Err(Error::Corrupt);}
        // Journal data and its extent-tree blocks must never be replay targets.
        // Group/inode metadata, in contrast, are legitimate recovery targets.
        self.journal_reserved.sort_unstable();
        for block in &blocks {
            if block.block==0||block.block>=self.parameters[0] {return Err(Error::Corrupt);}
            let index=self.journal_reserved.partition_point(|&(_,end)|end<=block.block);
            if self.journal_reserved.get(index).is_some_and(|&(first,_)|first<=block.block) {return Err(Error::Corrupt);}
        }
        // The replay plan owns the recovered bytes; retain only the header for
        // the later journal reset instead of keeping a whole captured journal.
        let mut header=Vec::new();header.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        header.extend_from_slice(&self.bytes[..4096]);self.bytes=header;
        Ok(ReplayPlan{image:self,blocks})
    }
}
pub struct ReplayWrite<D:BlockDevice> {image:Option<JournalImage<D>>,blocks:Vec<ReplayedBlock>,next:usize,pending:Vec<u64>,depth:usize,flushing:bool,terminal:bool}
/// All replay writes are durable, but the original journal and dirty marker
/// are retained. A separate ordered finalization step is still required.
pub struct ReplayDurable<D:BlockDevice> {image:JournalImage<D>,count:usize}
impl<D:BlockDevice> ReplayDurable<D> {
    pub fn replayed_blocks(&self)->usize {self.count}
    pub fn original_superblock(&self)->&[u8] {&self.image.superblock}
}
impl<D:BlockDevice> ReplayPlan<D> {
    pub fn block_count(&self)->usize {self.blocks.len()}
    pub fn apply(self)->Result<ReplayWrite<D>,Error> {
        if self.image.device.geometry().read_only {return Err(Error::Io(aluminos_block::Error::ReadOnly));}
        if !self.image.device.supports_flush()||self.image.device.max_transfer_sectors()<8 {return Err(Error::Unsupported);}
        let depth=self.image.device.queue_depth().min(32);
        if depth==0 {return Err(Error::Unsupported);}
        let mut pending=Vec::new();pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(ReplayWrite{image:Some(self.image),blocks:self.blocks,next:0,pending,depth,flushing:false,terminal:false})
    }
}
impl<D:BlockDevice> ReplayWrite<D> {
    pub fn poll(&mut self)->Result<Option<ReplayDurable<D>>,Error> {
        if self.terminal {return Err(Error::State);}
        let result=self.step();
        if result.is_err() {self.terminal=true;self.image.take();}
        if matches!(result,Ok(Some(_))) {self.terminal=true;}
        result
    }
    fn step(&mut self)->Result<Option<ReplayDurable<D>>,Error> {
        let image=self.image.as_mut().ok_or(Error::State)?;
        if self.flushing {
            return match image.device.poll().map_err(Error::Io)? {
                None=>Ok(None),Some(Completion::Flush)=>Ok(Some(ReplayDurable{image:self.image.take().ok_or(Error::State)?,count:self.blocks.len()})),_=>Err(Error::Corrupt),
            };
        }
        if !self.pending.is_empty() {
            let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
            let Completion::Write{sector,sectors:8}=done else {return Err(Error::Corrupt);};
            if sector%8!=0 {return Err(Error::Corrupt);}
            let index=self.pending.iter().position(|&block|block==sector/8).ok_or(Error::Corrupt)?;
            self.pending.swap_remove(index);
        }
        while self.next<self.blocks.len()&&self.pending.len()<self.depth {
            let block=&self.blocks[self.next];
            image.device.try_write(block.block*8,&block.bytes).map_err(Error::Io)?;
            self.pending.push(block.block);self.next+=1;
        }
        if self.next==self.blocks.len()&&self.pending.is_empty() {
            image.device.try_flush().map_err(Error::Io)?;self.flushing=true;
        }
        Ok(None)
    }
}
