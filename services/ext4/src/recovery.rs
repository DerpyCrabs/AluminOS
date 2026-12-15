extern crate alloc;
use alloc::vec::Vec;
use crate::{Error,status};
use core::ffi::{c_int,c_void};
unsafe extern "C" {
    fn aluminos_ext4_inode_location(s:*const c_void,n:usize,capacity:u64,number:u32,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_group(s:*const c_void,n:usize,capacity:u64,number:u32,desc:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_allocated(s:*const c_void,n:usize,capacity:u64,number:u32,desc:*const c_void,b:*const c_void,len:usize)->c_int;

    fn aluminos_ext4_replayed_super(before:*const c_void,after:*const c_void,capacity:u64)->c_int;
    fn aluminos_ext4_recovery_inspection(bytes:*const c_void,length:usize,capacity:u64,output:*mut c_void)->c_int;
    fn aluminos_ext4_recovery_metadata(bytes:*const c_void,length:usize,capacity:u64,output:*mut c_void)->c_int;
}
/// Private in-memory view only; callers keep the original recovery marker.
/// Ordinary admission never persists this view. Only FinishRecovery may use
/// the transition after the replay and empty-journal durability barriers.
pub(crate) fn metadata_view(raw:&[u8],capacity:u64)->Result<Vec<u8>,Error> {
    let mut view=Vec::new();view.try_reserve_exact(1024).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;view.resize(1024,0);
    // SAFETY: live input and exclusive exact-sized output, no pointer retention.
    status(unsafe {aluminos_ext4_recovery_metadata(raw.as_ptr().cast(),raw.len(),capacity,view.as_mut_ptr().cast())})?;
    Ok(view)
}

/// Inspection only: orphan head/recovery marker remain in the actual owner.
pub(crate) fn inspection_view(raw:&[u8],capacity:u64)->Result<Vec<u8>,Error> {
    let mut view=Vec::new();view.try_reserve_exact(1024).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;view.resize(1024,0);
    status(unsafe{aluminos_ext4_recovery_inspection(raw.as_ptr().cast(),raw.len(),capacity,view.as_mut_ptr().cast())})?;Ok(view)
}

use aluminos_block::{BlockDevice,Completion};
use crate::JournalImage;
use crate::journal::JournalBlock as ReplayedBlock;
#[repr(C)]
struct RevokeSlot {block:u64,sequence:u32,reserved:u32}
unsafe extern "C" {
    fn aluminos_jbd2_replay_resume(bytes:*const c_void,length:usize,config:*const u64,uuid:*const u8,volume:u64,slots:*mut c_void,capacity:usize,output:*mut c_void,output_capacity:usize,output_count:*mut usize,resume:*mut u32)->c_int;
    fn aluminos_ext4_journal_recovery(superblock:*const c_void,slen:usize,capacity:u64,bytes:*const c_void,length:usize,journal_blocks:u32,output:*mut u64)->c_int;
    fn aluminos_jbd2_empty(superblock:*const c_void,slen:usize,capacity:u64,bytes:*const c_void,length:usize,journal_blocks:u32,sequence:u32,head:u32,output:*mut c_void)->c_int;
}
/// A complete checked replay result, bound to the device that supplied it.
/// This does not authorize clearing the dirty marker or mounting the volume.
pub struct ReplayPlan<D:BlockDevice> {pub(crate) image:JournalImage<D>,pub(crate) blocks:Vec<ReplayedBlock>,pub(crate) resume:[u32;2]}
impl<D:BlockDevice> JournalImage<D> {
    /// CPU-only bounded Linux replay. No device I/O and no locks; invoke from a
    /// task context. max_blocks is a memory bound, not permission to drop data.
    pub fn plan(mut self,max_blocks:usize)->Result<ReplayPlan<D>,Error> {
        if max_blocks==0||max_blocks>4096 {return Err(Error::Unsupported);}
        let mut blocks=Vec::new();blocks.try_reserve_exact(max_blocks).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for _ in 0..max_blocks {blocks.push(ReplayedBlock{block:0,bytes:[0;4096]});}
        let mut count=0;
        let mut resume=[(self.parameters[4] as u32).wrapping_add(1),self.parameters[2] as u32];
        if self.parameters[3]!=0 {
            let mut slots=Vec::new();slots.try_reserve_exact(8192).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
            for _ in 0..8192 {slots.push(RevokeSlot{block:0,sequence:0,reserved:0});}
            let config=[self.parameters[2],self.parameters[3],self.parameters[4],self.parameters[5],self.parameters[6]];
            // SAFETY: repr(C) arrays are initialized, aligned and exclusive;
            // journal/config/UUID remain live and immutable throughout all passes.
            let result=unsafe {aluminos_jbd2_replay_resume(self.bytes.as_ptr().cast(),self.bytes.len(),config.as_ptr(),self.bytes[48..64].as_ptr(),self.parameters[0],slots.as_mut_ptr().cast(),slots.len(),blocks.as_mut_ptr().cast(),blocks.len(),&mut count,resume.as_mut_ptr())};
            match result {0=>{},-12|-28=>return Err(Error::Io(aluminos_block::Error::Resources)),other=>status(other)?}
        }
        if count>max_blocks {return Err(Error::Corrupt);}
        blocks.truncate(count);blocks.sort_unstable_by_key(|block|block.block);
        if blocks.windows(2).any(|pair|pair[0].block==pair[1].block) {return Err(Error::Corrupt);}
        // Journal data and its extent-tree blocks must never be replay targets.
        // Group/inode metadata, in contrast, are legitimate recovery targets.
        self.journal_reserved.sort_unstable();
        for block in &blocks {
            if block.block>=self.parameters[0] {return Err(Error::Corrupt);}
            let index=self.journal_reserved.partition_point(|&(_,end)|end<=block.block);
            if self.journal_reserved.get(index).is_some_and(|&(first,_)|first<=block.block) {return Err(Error::Corrupt);}
        }
        if let Some(primary)=blocks.first().filter(|block|block.block==0) {
            let superblock=&primary.bytes[1024..2048];
            // SAFETY: both 1024-byte superblocks are owned and live. Validate
            // checksum and unchanged geometry before any replay write.
            status(unsafe {aluminos_ext4_replayed_super(self.superblock.as_ptr().cast(),superblock.as_ptr().cast(),self.device.geometry().sectors*512)})?;
            self.superblock.copy_from_slice(superblock);
        }
        // The replay plan owns the recovered bytes; retain only the header for
        // the later journal reset instead of keeping a whole captured journal.
        let mut header=Vec::new();header.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        header.extend_from_slice(&self.bytes[..4096]);self.bytes=header;
        Ok(ReplayPlan{image:self,blocks,resume})
    }
}
pub struct ReplayWrite<D:BlockDevice> {image:Option<JournalImage<D>>,blocks:Vec<ReplayedBlock>,next:usize,pending:Vec<u64>,depth:usize,flushing:bool,terminal:bool,resume:[u32;2]}
/// All replay writes are durable, but the original journal and dirty marker
/// are retained. A separate ordered finalization step is still required.
pub struct ReplayDurable<D:BlockDevice> {image:JournalImage<D>,count:usize,resume:[u32;2]}
impl<D:BlockDevice> ReplayDurable<D> {
    pub(crate) fn from_flushed(image:JournalImage<D>,resume:[u32;2])->Self {
        Self{image,count:0,resume}
    }
    pub fn replayed_blocks(&self)->usize {self.count}
    /// Authoritative dirty superblock after replay, before clearing recovery.
    pub fn recovery_superblock(&self)->&[u8] {&self.image.superblock}
}
impl<D:BlockDevice> ReplayPlan<D> {
    pub fn block_count(&self)->usize {self.blocks.len()}
    pub fn apply(self)->Result<ReplayWrite<D>,Error> {
        if self.image.device.geometry().read_only {return Err(Error::Io(aluminos_block::Error::ReadOnly));}
        if !self.image.device.supports_flush()||self.image.device.max_transfer_sectors()<8 {return Err(Error::Unsupported);}
        let depth=self.image.device.queue_depth().min(32);
        if depth==0 {return Err(Error::Unsupported);}
        let mut pending=Vec::new();pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(ReplayWrite{image:Some(self.image),blocks:self.blocks,next:0,pending,depth,flushing:false,terminal:false,resume:self.resume})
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
                None=>Ok(None),
                Some(Completion::Flush)=>{
                    image.home_durable()?;
                    Ok(Some(ReplayDurable{image:self.image.take().ok_or(Error::State)?,count:self.blocks.len(),resume:self.resume}))
                },
                _=>Err(Error::Corrupt),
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
            image.device.set_io_class(aluminos_block::IoClass::Sync);
            image.device.try_write(block.block*8,&block.bytes).map_err(Error::Io)?;
            self.pending.push(block.block);self.next+=1;
        }
        if self.next==self.blocks.len()&&self.pending.is_empty() {
            image.device.set_io_class(aluminos_block::IoClass::Sync);
            image.device.try_flush().map_err(Error::Io)?;self.flushing=true;
        }
        Ok(None)
    }
}

/// Ordered finalization: empty journal -> FLUSH, optionally followed by
/// clean super -> FLUSH. Dirty completion never writes the inspection view.
/// Every step retains exclusive ownership. Any error poisons the operation;
/// neither an ordinary filesystem handle nor the device is returned on error.
struct Finalize<D:BlockDevice> {
    image:Option<JournalImage<D>>, header:Vec<u8>, superblock:Vec<u8>,
    journal_sector:u64, stage:u8,clean:bool,descriptor:[u8;64],expected:u64,group:u32,
}
/// Completes recovery only when no orphan inode remains.
pub struct FinishRecovery<D:BlockDevice> {inner:Finalize<D>}
/// Empties a checkpointed journal while preserving the recovery marker.
pub struct FinishCheckpoint<D:BlockDevice> {inner:Finalize<D>}
/// Empty, durable journal, with the original dirty superblock retained. This
/// cannot be converted to Recovered or an ordinary filesystem session.
pub struct DirtyCheckpoint<D:BlockDevice> {pub(crate) image:JournalImage<D>}
impl<D:BlockDevice> DirtyCheckpoint<D> {
    pub fn superblock(&self)->&[u8]{&self.image.superblock}
    /// Start a new transaction without remounting or clearing recovery. A block
    /// zero replacement must retain recovery and the same geometry. Filesystem
    /// mutation code remains responsible for inode/allocation ownership.
    pub fn commit(self,blocks:&[crate::journal::JournalBlock],seconds:u64,nanoseconds:u32)->Result<crate::Commit<D>,Error>{
        crate::WriteJournal::from_checkpoint(self.image,blocks,seconds,nanoseconds)
    }
    pub(crate) fn commit_durable(self,blocks:&[crate::journal::JournalBlock],seconds:u64,nanoseconds:u32)->Result<crate::Commit<D>,Error>{
        crate::WriteJournal::from_checkpoint_durable(self.image,blocks,seconds,nanoseconds)
    }
    pub fn into_device(self)->D{self.image.device}
}
impl<D:BlockDevice> FinishRecovery<D> {
    pub fn poll(&mut self)->Result<Option<Recovered<D>>,Error>{Ok(self.inner.poll()?.map(|image|Recovered{device:image.device,ranges:image.ranges}))}
}
impl<D:BlockDevice> FinishCheckpoint<D> {
    pub fn poll(&mut self)->Result<Option<DirtyCheckpoint<D>>,Error>{Ok(self.inner.poll()?.map(|image|DirtyCheckpoint{image}))}
}
pub struct Recovered<D:BlockDevice> {device:D,ranges:crate::ReservedRanges}
impl<D:BlockDevice> Recovered<D> {
    /// Re-admit through the normal mount/read path; cached pre-replay inode and
    /// layout objects must not survive recovery.
    pub fn into_device(self)->D {self.device}
    pub(crate) fn into_admitted(self)->(D,crate::ReservedRanges) {(self.device,self.ranges)}
}
impl<D:BlockDevice> ReplayDurable<D> {
    pub fn finish(self)->Result<FinishRecovery<D>,Error>{Ok(FinishRecovery{inner:self.finalize(true)?})}
    /// Checkpoint replay while retaining the dirty marker and orphan head.
    /// Orphan cleanup or a live volume owner must still finish the filesystem.
    pub fn keep_dirty(self)->Result<FinishCheckpoint<D>,Error>{Ok(FinishCheckpoint{inner:self.finalize(false)?})}
    fn finalize(self,clean:bool)->Result<Finalize<D>,Error> {
        let image=self.image;
        let journal_sector=image.header_sector()?;
        let mut header=Vec::new();header.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;header.resize(4096,0);
        // SAFETY: separately owned exact-sized buffers, validated replay resume
        // state and original header, no aliases or retained pointers.
        status(unsafe {aluminos_jbd2_empty(image.superblock.as_ptr().cast(),image.superblock.len(),image.device.geometry().sectors*512,image.bytes.as_ptr().cast(),image.bytes.len(),image.parameters[1] as u32,self.resume[0],self.resume[1],header.as_mut_ptr().cast())})?;
        // Metadata validation uses a private view. Only clean finalization may
        // persist it, after replay and empty-journal barriers.
        let superblock=if clean{metadata_view(&image.superblock,image.device.geometry().sectors*512)?}else{inspection_view(&image.superblock,image.device.geometry().sectors*512)?};
        Ok(Finalize{image:Some(image),header,superblock,journal_sector,stage:5,clean,descriptor:[0;64],expected:0,group:0})
    }
}
impl<D:BlockDevice> Finalize<D> {
    fn poll(&mut self)->Result<Option<JournalImage<D>>,Error> {
        let result=self.step();
        if result.is_err()||matches!(result,Ok(Some(_))) {self.stage=255;self.image.take();}
        result
    }
    fn step(&mut self)->Result<Option<JournalImage<D>>,Error> {
        let image=self.image.as_mut().ok_or(Error::State)?;
        match self.stage {
            // Bootstrap admitted only the reserved journal inode's bitmap bit.
            // Validate the post-replay bitmap before emptying the journal or
            // publishing a clean superblock; failures retain recoverable state.
            5=>{
                let mut location=[0;3];status(unsafe{aluminos_ext4_inode_location(self.superblock.as_ptr().cast(),1024,image.device.geometry().sectors*512,image.ranges.journal,location.as_mut_ptr())})?;
                self.group=location[0] as u32;self.expected=location[1]*8;image.device.try_read(self.expected,8).map_err(Error::Io)?;self.stage=6;
            },
            6|7=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else{return Ok(None)};
                let Completion::Read{sector,data}=done else{return Err(Error::Corrupt)};
                if sector!=self.expected||data.len()!=4096{return Err(Error::Corrupt)}
                if self.stage==6 {
                    let offset=(self.group as usize%64)*64;self.descriptor.copy_from_slice(&data[offset..offset+64]);
                    let mut location=[0;2];status(unsafe{aluminos_ext4_inode_group(self.superblock.as_ptr().cast(),1024,image.device.geometry().sectors*512,image.ranges.journal,self.descriptor.as_ptr().cast(),location.as_mut_ptr())})?;
                    self.expected=location[1]*8;image.device.try_read(self.expected,8).map_err(Error::Io)?;self.stage=7;
                }else{
                    status(unsafe{aluminos_ext4_inode_allocated(self.superblock.as_ptr().cast(),1024,image.device.geometry().sectors*512,image.ranges.journal,self.descriptor.as_ptr().cast(),data.as_ptr().cast(),data.len())})?;
                    self.stage=0;
                }
            },
            0=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(self.journal_sector,&self.header).map_err(Error::Io)?;self.stage=1;},
            1|3=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                let (expected,sectors)=if self.stage==1 {(self.journal_sector,8)}else{(2,2)};
                if !matches!(done,Completion::Write{sector,sectors:count} if sector==expected && count==sectors) {return Err(Error::Corrupt);}
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_flush().map_err(Error::Io)?;self.stage+=1;
            },
            2|4=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Flush) {return Err(Error::Corrupt);}
                if self.stage==4 {return Ok(Some(self.image.take().ok_or(Error::State)?));}
                if !self.clean {
                    status(unsafe{aluminos_ext4_journal_recovery(image.superblock.as_ptr().cast(),1024,image.device.geometry().sectors*512,self.header.as_ptr().cast(),4096,image.parameters[1] as u32,image.parameters.as_mut_ptr())})?;
                    image.bytes=core::mem::take(&mut self.header);
                    image.active_ring=None;
                    image.journaled_blocks.clear();
                    return Ok(Some(self.image.take().ok_or(Error::State)?));
                }
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_write(2,&self.superblock).map_err(Error::Io)?;self.stage=3;
            },
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}

/// Scoped mount adapter. Report actual I/O completions to the caller so a
/// slow device can keep making progress without extending a stalled request.
struct MountIo<'a, D, F> {
    device: &'a mut D,
    progress: F,
    completed: bool,
}

impl<D: BlockDevice, F: FnMut(bool) -> Result<(), aluminos_block::Error>> BlockDevice for MountIo<'_, D, F> {
    fn geometry(&self) -> aluminos_block::Geometry { self.device.geometry() }
    fn queue_depth(&self) -> usize { self.device.queue_depth() }
    fn read_queue_depth(&self) -> usize { self.device.read_queue_depth() }
    fn max_transfer_sectors(&self) -> u32 { self.device.max_transfer_sectors() }
    fn supports_flush(&self) -> bool { self.device.supports_flush() }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), aluminos_block::Error> {
        self.device.try_read(sector, sectors)
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), aluminos_block::Error> {
        self.device.try_write(sector, data)
    }
    fn try_flush(&mut self) -> Result<(), aluminos_block::Error> { self.device.try_flush() }
    fn poll(&mut self) -> Result<Option<Completion>, aluminos_block::Error> {
        (self.progress)(self.completed)?;
        let result = self.device.poll()?;
        self.completed = result.is_some();
        Ok(result)
    }
}

/// Replay a dirty journal before admitting the deployment root. The caller
/// pumps its controller between completion polls, including durability barriers.
pub fn recover_for_mount<D: BlockDevice>(
    mut device: D, progress: impl FnMut(bool) -> Result<(), aluminos_block::Error>,
) -> Result<D, Error> {
    fn wait<T>(
        mut poll: impl FnMut() -> Result<Option<T>, Error>,
    ) -> Result<T, Error> {
        loop {
            if let Some(value) = poll()? { return Ok(value); }
        }
    }

    let mut io = MountIo { device: &mut device, progress, completed: false };
    io.try_read(2, 2).map_err(Error::Io)?;
    let completion = wait(|| io.poll().map_err(Error::Io))?;
    let Completion::Read { sector: 2, data } = completion else { return Err(Error::Corrupt); };
    if data.len() != 1024 { return Err(Error::Corrupt); }
    // This bit only selects the admission path. InspectJournal checks the
    // complete superblock, journal mapping and checksums before replay writes.
    if data[96] & 4 == 0 { return Ok(device); }
    if io.geometry().read_only { return Err(Error::Io(aluminos_block::Error::ReadOnly)); }
    let mut capture = crate::InspectJournal::start(io)?;
    let journal = wait(|| capture.poll())?;
    let limit = if journal.parameters()[3] == 0 { 1 } else { (journal.parameters()[1] as usize).min(4096) };
    let mut replay = journal.plan(limit)?.apply()?;
    let durable = wait(|| replay.poll())?;
    let mut finish = durable.finish()?;
    wait(|| finish.poll())?;
    Ok(device)
}
