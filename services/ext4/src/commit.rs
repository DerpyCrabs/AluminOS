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
pub struct OpenJournal<D:BlockDevice> {capture:InspectJournal<D>,hooks:crate::ledger::Hooks}
pub struct WriteJournal<D:BlockDevice> {image:JournalImage<D>}
impl<D:BlockDevice> OpenJournal<D> {
    pub fn start(device:D)->Result<Self,Error>{Self::for_mount(device,None)}
    pub(crate) fn for_mount(device:D,hooks:crate::ledger::Hooks)->Result<Self,Error>{
        Ok(Self{capture:InspectJournal::start_writer(device)?,hooks})}
    pub fn poll(&mut self)->Result<Option<WriteJournal<D>>,Error> {
        Ok(self.capture.poll()?.map(|mut image|{image.ranges.hooks=self.hooks;WriteJournal{image}}))
    }
}
fn ring_pos(start:u64,offset:u64,first:u64,maxlen:u64)->u64 {
    let span=maxlen-first;
    first+((start-first)+offset)%span
}
pub struct Commit<D:BlockDevice> {
    image:Option<JournalImage<D>>,encoded:EncodedTransaction,blocks:Vec<JournalBlock>,
    primary_before:Option<Vec<u8>>,primary_after:Option<Vec<u8>>,
    pending:Vec<u64>,next:usize,depth:usize,stage:u8,start:u64,resume:[u32;2],already_dirty:bool,
    header_submitted:bool,fua_commit:bool,next_ring:crate::file::ActiveRing,deferred:bool,
}
/// Commit record and all its referenced data are durable. Home blocks have not
/// been checkpointed; the dirty marker and active journal remain on disk.
pub struct Committed<D:BlockDevice> {image:JournalImage<D>,blocks:Vec<JournalBlock>,resume:[u32;2],deferred:bool}
impl<D:BlockDevice> Committed<D> {
    pub(crate) fn is_deferred(&self)->bool { self.deferred }
    pub(crate) fn into_deferred(self)->(JournalImage<D>,Vec<JournalBlock>) { (self.image, self.blocks) }
    pub fn checkpoint(self)->Result<ReplayWrite<D>,Error> {
        ReplayPlan{image:self.image,blocks:self.blocks,resume:self.resume}.apply()
    }
    /// Write home blocks with `IoClass::Async`. A single-batch ledger
    /// requires a home FLUSH before allowing the next transaction.
    /// Crash safety (C3) holds because the transaction commit is already durable
    /// in the active JBD2 ring; read coherence (C4) holds because `Cache` serves
    /// dirty home blocks directly on RAW hits.
    pub fn async_checkpoint(self)->Result<AsyncHomeWrite<D>,Error> {
        if self.image.device.geometry().read_only{return Err(Error::Io(aluminos_block::Error::ReadOnly));}
        if self.image.device.max_transfer_sectors()<8{return Err(Error::Unsupported);}
        let depth=self.image.device.queue_depth().min(32);
        if depth==0{return Err(Error::Unsupported);}
        let mut pending=Vec::new();pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(AsyncHomeWrite{image:Some(self.image),blocks:self.blocks,next:0,pending,depth,flushing:false,terminal:false})
    }
}
/// Asynchronous home-block writer for the active journal ring.
pub struct AsyncHomeWrite<D:BlockDevice> {
    image:Option<JournalImage<D>>,blocks:Vec<JournalBlock>,next:usize,pending:Vec<u64>,depth:usize,flushing:bool,terminal:bool,
}
impl<D:BlockDevice> AsyncHomeWrite<D> {
    pub fn poll(&mut self)->Result<Option<JournalImage<D>>,Error> {
        if self.terminal{return Err(Error::State);}
        let result=self.step();
        if result.is_err()||matches!(result,Ok(Some(_))){self.terminal=true;self.image.take();}
        result
    }
    fn step(&mut self)->Result<Option<JournalImage<D>>,Error> {
        let image=self.image.as_mut().ok_or(Error::State)?;
        if self.flushing {
            let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None)};
            if !matches!(done,Completion::Flush){return Err(Error::Corrupt)}
            image.home_durable()?;
            return Ok(self.image.take());
        }
        if !self.pending.is_empty() {
            let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
            let Completion::Write{sector,sectors:8}=done else {return Err(Error::Corrupt);};
            if sector%8!=0{return Err(Error::Corrupt);}
            let index=self.pending.iter().position(|&b|b==sector/8).ok_or(Error::Corrupt)?;
            self.pending.swap_remove(index);
        }
        while self.next<self.blocks.len()&&self.pending.len()<self.depth {
            let block=&self.blocks[self.next];
            image.device.set_io_class(aluminos_block::IoClass::Async);
            match image.device.try_write(block.block*8,&block.bytes) {
                Ok(())=>{self.pending.push(block.block);self.next+=1;},
                Err(aluminos_block::Error::Busy) if !self.pending.is_empty()=>break,
                Err(err)=>return Err(Error::Io(err)),
            }
        }
        if self.next==self.blocks.len()&&self.pending.is_empty() {
            if image.tid.is_some() {
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_flush().map_err(Error::Io)?;
                self.flushing=true;
                return Ok(None);
            }
            return Ok(Some(self.image.take().ok_or(Error::State)?));
        }
        Ok(None)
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
        self.prepare(blocks,seconds,ns,false,true,false,false)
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
        self.prepare(blocks,seconds,nanoseconds,false,false,false,false)
    }
    // Only the post-FLUSH DirtyCheckpoint owner may supply an already dirty
    // image. An arbitrary dirty disk or captured active journal cannot enter.
    pub(crate) fn from_checkpoint(image:JournalImage<D>,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32)->Result<Commit<D>,Error>{
        Self{image}.prepare(blocks,seconds,nanoseconds,true,true,true,true)
    }
    /// Commit a dirty checkpoint durably in one JBD2 `FLUSH + FUA` transaction,
    /// absorbing any small deferred `pending_tx` metadata blocks atomically.
    pub(crate) fn from_checkpoint_durable(mut image:JournalImage<D>,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32)->Result<Commit<D>,Error>{
        if !image.pending_tx.is_empty() {
            image.merge_pending(blocks,seconds,nanoseconds)?;
            return Self::flush_pending(image);
        }
        Self{image}.prepare(blocks,seconds,nanoseconds,true,true,false,true)
    }
    /// Durably commit the accumulated compound metadata transaction (`pending_tx`)
    /// through the normal JBD2 `FLUSH + FUA` pipeline.
    pub(crate) fn flush_pending(mut image:JournalImage<D>)->Result<Commit<D>,Error>{
        let blocks=core::mem::take(&mut image.pending_tx);
        let (seconds,nanoseconds)=image.pending_ts;
        image.pending_has_freed=false;
        if !image.disk_superblock.is_empty() {
            image.superblock=core::mem::take(&mut image.disk_superblock);
        }
        Self{image}.prepare(&blocks,seconds,nanoseconds,true,true,false,true)
    }
    fn prepare(mut self,blocks:&[JournalBlock],seconds:u64,nanoseconds:u32,already_dirty:bool,dirty_primary:bool,defer_if_allowed:bool,skip_block0_verify:bool)->Result<Commit<D>,Error> {
        let parameters=self.image.parameters;
        let first=parameters[2];let maxlen=parameters[1];
        let span=maxlen.checked_sub(first).ok_or(Error::Corrupt)?;
        if span==0{return Err(Error::Corrupt);}
        let (start,sequence,write_header,used_before)=if let Some(ring)=self.image.active_ring {
            if !already_dirty||parameters[3]==0{return Err(Error::State);}
            (ring.next_block,ring.last_seq.wrapping_add(1),false,ring.used_blocks)
        } else {
            if parameters[3]!=0{return Err(Error::State);}
            (first,(parameters[4] as u32).wrapping_add(1),true,0)
        };
        if blocks.is_empty()||blocks.len()>240{return Err(Error::Unsupported);}
        for block in blocks {
            if block.block>=parameters[0]||self.image.journal_reserved.iter().any(|&(a,b)|block.block>=a&&block.block<b){return Err(Error::Corrupt);}
        }
        let depth=self.image.device.queue_depth().min(32);
        if depth==0||self.image.device.max_transfer_sectors()<8{return Err(Error::Unsupported);}
        let mut pending=Vec::new();pending.try_reserve_exact(depth).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut owned=Vec::new();owned.try_reserve_exact(blocks.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for block in blocks {owned.push(JournalBlock{block:block.block,bytes:block.bytes});}
        let mut dirty=buffer(1024)?;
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
        if defer_if_allowed && self.image.compound_tx {
            if let Some(ring) = self.image.active_ring {
                if self.image.can_merge_pending(&owned) {
                    if self.image.disk_superblock.is_empty() {
                        let mut saved=buffer(1024)?;
                        saved.copy_from_slice(&self.image.superblock);
                        self.image.disk_superblock=saved;
                    }
                    if let Some(after)=primary_after.take() {
                        self.image.superblock=after;
                    }
                    self.image.merge_pending(&owned,seconds,nanoseconds)?;
                    self.image.claims.defer();
                    return Ok(Commit{image:Some(self.image),encoded:EncodedTransaction::empty(),blocks:owned,
                        primary_before:None,primary_after:None,pending:Vec::new(),next:0,depth,stage:200,start,
                        resume:[0,0],already_dirty,header_submitted:true,fua_commit:false,next_ring:ring,deferred:true});
                }
            }
        }
        if !self.image.pending_tx.is_empty() {
            return Err(Error::State);
        }
        let uuid:&[u8;16]=self.image.bytes[48..64].try_into().map_err(|_|Error::Corrupt)?;
        let encoded=EncodedTransaction::prepare(parameters[5] as u32,sequence,uuid,parameters[0],&owned,seconds,nanoseconds)?;
        let tx_blocks=encoded.body_blocks() as u64+1;
        let used_after=used_before.checked_add(tx_blocks).ok_or(Error::Corrupt)?;
        if used_after>span{return Err(Error::Io(aluminos_block::Error::Resources));}
        for offset in 0..tx_blocks {self.image.sector(ring_pos(start,offset,first,maxlen))?;}
        if write_header {
            let mut active=buffer(4096)?;
            status(unsafe {aluminos_jbd2_activate(self.image.bytes.as_ptr().cast(),4096,sequence,start as u32,active.as_mut_ptr().cast())})?;
            self.image.bytes=active;
            self.image.parameters[3]=start;self.image.parameters[4]=u64::from(sequence);
        }
        let original=core::mem::replace(&mut self.image.superblock,dirty);
        if primary_after.is_some(){primary_before=Some(original);}
        let next_block=ring_pos(start,tx_blocks,first,maxlen);
        let next_ring=crate::file::ActiveRing{next_block,last_seq:sequence,used_blocks:used_after};
        if let Some(hooks)=self.image.ranges.hooks {
            self.image.tid=Some((hooks.journal_begin)()?);
        }
        Ok(Commit{image:Some(self.image),encoded,blocks:owned,pending,next:0,depth,
            stage:if primary_after.is_some()&&!skip_block0_verify{9}else if already_dirty{5}else{0},start,primary_before,primary_after,already_dirty,
            header_submitted:!write_header,fua_commit:false,next_ring,deferred:false,
            resume:[sequence.wrapping_add(2),next_block as u32]})
    }
}
impl<D:BlockDevice> Commit<D> {
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();
        if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.image.take();}
        result
    }
    fn finish_committed(&mut self)->Result<Option<Committed<D>>,Error> {
        let mut image=self.image.take().ok_or(Error::State)?;
        if let Some(hooks)=image.ranges.hooks {
            (hooks.journal_commit_durable)(image.tid.ok_or(Error::State)?)?;
            image.claims=Default::default();
        }
        if let Some(after)=self.primary_after.take(){image.superblock=after;}
        let mut saved=buffer(1024)?;
        saved.copy_from_slice(&image.superblock);
        image.disk_superblock=saved;
        image.active_ring=Some(self.next_ring);
        for b in &self.blocks {
            if !image.journaled_blocks.contains(&b.block) && image.journaled_blocks.try_reserve(1).is_ok() {
                image.journaled_blocks.push(b.block);
            }
        }
        Ok(Some(Committed{image,blocks:core::mem::take(&mut self.blocks),resume:self.resume,deferred:false}))
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        if self.stage==200 {
            let image=self.image.take().ok_or(Error::State)?;
            return Ok(Some(Committed{image,blocks:core::mem::take(&mut self.blocks),resume:self.resume,deferred:self.deferred}));
        }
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
                self.primary_before=None;self.stage=if self.already_dirty{5}else{0};
            },
            0=>{image.device.set_io_class(aluminos_block::IoClass::Sync);image.device.try_write(2,&image.superblock).map_err(Error::Io)?;self.stage=1;},
            1=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Write{sector:2,sectors:2}){return Err(Error::Corrupt);}
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_flush().map_err(Error::Io)?;self.stage=2;
            },
            2=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Flush){return Err(Error::Corrupt);}
                self.stage=5;
            },
            5=>{
                if !self.pending.is_empty() {
                    let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                    let Completion::Write{sector,sectors:8}=done else {return Err(Error::Corrupt);};
                    let index=self.pending.iter().position(|&s|s==sector).ok_or(Error::Corrupt)?;self.pending.swap_remove(index);
                }
                while self.pending.len()<self.depth {
                    if !self.header_submitted {
                        let sector=image.header_sector()?;
                        image.device.set_io_class(aluminos_block::IoClass::Sync);
                        match image.device.try_write(sector,&image.bytes) {
                            Ok(())=>{self.pending.push(sector);self.header_submitted=true;},
                            Err(aluminos_block::Error::Busy) if !self.pending.is_empty()=>break,
                            Err(err)=>return Err(Error::Io(err)),
                        }
                    } else if self.next<self.encoded.body_blocks() {
                        let logical=ring_pos(self.start,self.next as u64,image.parameters[2],image.parameters[1]);
                        let sector=image.sector(logical)?;
                        image.device.set_io_class(aluminos_block::IoClass::Sync);
                        match image.device.try_write(sector,self.encoded.body(self.next).ok_or(Error::State)?) {
                            Ok(())=>{self.pending.push(sector);self.next+=1;},
                            Err(aluminos_block::Error::Busy) if !self.pending.is_empty()=>break,
                            Err(err)=>return Err(Error::Io(err)),
                        }
                    } else {
                        break;
                    }
                }
                if self.header_submitted&&self.next==self.encoded.body_blocks()&&self.pending.is_empty() {
                    image.device.set_io_class(aluminos_block::IoClass::Sync);
                    image.device.try_flush().map_err(Error::Io)?;self.stage=6;
                }
            },
            6=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Flush){return Err(Error::Corrupt);}
                if let Some(hooks)=image.ranges.hooks {
                    (hooks.journal_body_durable)(image.tid.ok_or(Error::State)?)?;
                }
                let logical=ring_pos(self.start,self.encoded.body_blocks() as u64,image.parameters[2],image.parameters[1]);
                let sector=image.sector(logical)?;
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                if image.device.supports_fua() {
                    image.device.try_write_fua(sector,self.encoded.commit()).map_err(Error::Io)?;
                    self.fua_commit=true;
                } else {
                    image.device.try_write(sector,self.encoded.commit()).map_err(Error::Io)?;
                    self.fua_commit=false;
                }
                self.stage=7;
            },
            7=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                let logical=ring_pos(self.start,self.encoded.body_blocks() as u64,image.parameters[2],image.parameters[1]);
                let sector=image.sector(logical)?;
                if !matches!(done,Completion::Write{sector:s,sectors:8} if s==sector){return Err(Error::Corrupt);}
                if self.fua_commit {
                    return self.finish_committed();
                }
                image.device.set_io_class(aluminos_block::IoClass::Sync);
                image.device.try_flush().map_err(Error::Io)?;self.stage=8;
            },
            8=>{
                let Some(done)=image.device.poll().map_err(Error::Io)? else {return Ok(None);};
                if !matches!(done,Completion::Flush){return Err(Error::Corrupt);}
                return self.finish_committed();
            },
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}
