//! Bounded overwrite of initialized extents through one exclusive inode owner.
//! Data and inode timestamps share one JBD2 transaction (full data journaling).
//! No allocation, hole conversion, extension or concurrent write sharing yet.
extern crate alloc;
use super::{ReadHandle,Reading,FileEvent};
use crate::{Error,Inode,OpenJournal,Commit,Committed};
use crate::journal::JournalBlock;
use aluminos_block::{BlockDevice,Completion};
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
unsafe extern "C" {
    fn aluminos_ext4_live_inode_touch(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,seconds:u64,ns:u32,orphan:c_int)->c_int;
}
enum State<D:BlockDevice> {
    Data(Reading<D>),Inode(D,Inode),Journal(OpenJournal<D>,Inode),Commit(Commit<D>),Unmodified(D,super::ReservedRanges),Terminal,
}
pub struct Overwrite<D:BlockDevice> {
    state:State<D>,offset:u64,input:Vec<u8>,consumed:usize,blocks:Vec<JournalBlock>,seconds:u64,nanoseconds:u32,journal:Option<(super::JournalLease,bool)>,
}
impl<D:BlockDevice> ReadHandle<D> {
    /// Consume the exclusive idle handle; resolve every destination from its
    /// checksum-validated extent tree. At most 64 KiB, entirely within existing
    /// initialized extents. Unsupported requests never issue writes.
    ///
    /// Success from poll means the transaction is durable in the journal;
    /// checkpoint/finalization still need to run before clean readmission.
    pub fn overwrite_at(self,offset:u64,input:&[u8],seconds:u64,nanoseconds:u32)->Result<Overwrite<D>,Error> {
        if self.failed||self.request.is_some()||self.reader.pending.is_some(){return Err(Error::State);}
        if self.reader.device.geometry().read_only||!self.reader.device.supports_flush(){return Err(Error::Unsupported);}
        if input.is_empty()||input.len()>65536||seconds>0x7fffffff||nanoseconds>=1_000_000_000 {
            return Err(Error::Unsupported);
        }
        let end=offset.checked_add(input.len() as u64).ok_or(Error::Unsupported)?;
        if end>self.len(){return Err(Error::Unsupported);}
        let mut owned=Vec::new();owned.try_reserve_exact(input.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        owned.extend_from_slice(input);
        let count=(end-1)/4096-offset/4096+2; // data blocks plus inode table block
        let mut blocks=Vec::new();blocks.try_reserve_exact(count as usize).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut reader=self.reader;
        reader.logical=u32::try_from(offset/4096).map_err(|_|Error::Unsupported)?;
        reader.depth=reader.root_depth;reader.parent=0;reader.limit=1u64<<32;reader.full_blocks=true;
        Ok(Overwrite{state:State::Data(reader),offset,input:owned,consumed:0,blocks,seconds,nanoseconds,journal:None})
    }
}
impl<D:BlockDevice> Overwrite<D> {
    pub(crate) fn with_journal(mut self,journal:super::JournalLease,orphan:bool)->Self{self.journal=Some((journal,orphan));self}

    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.journal.take().map(|(j,_)|j)}
    pub(crate) fn into_unmodified(self)->Result<(D,super::ReservedRanges),Self>{
        match self.state{State::Unmodified(device,ranges)=>Ok((device,ranges)),_=>Err(self)}
    }

    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();
        if (result.is_err()&&!matches!(self.state,State::Unmodified(..)))||matches!(result,Ok(Some(_))){self.state=State::Terminal;}
        result
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        let state=core::mem::replace(&mut self.state,State::Terminal);
        match state {
            State::Data(mut reader)=>{
                match reader.poll()? {
                    None=>{},
                    Some(FileEvent::End)=>return Err(Error::Corrupt),
                    Some(FileEvent::Chunk{offset,mut bytes})=>{
                        let Some(block)=reader.last_data else {
                            // A validated hole is a preparation refusal, not
                            // uncertain I/O. Discard private staged data and
                            // return the same exclusive transport to its owner.
                            if reader.pending.is_some(){return Err(Error::State)}
                            self.blocks.clear();self.input.clear();
                            self.state=State::Unmodified(reader.device,reader.ranges);
                            return Err(Error::Unsupported)
                        };
                        if bytes.len()!=4096{return Err(Error::Corrupt);}
                        // Duplicate physical extents would silently alias two
                        // logical file ranges; do not journal such a mapping.
                        if self.blocks.iter().any(|b|b.block==block){return Err(Error::Corrupt);}
                        let start=(self.offset+self.consumed as u64).checked_sub(offset).ok_or(Error::Corrupt)? as usize;
                        if start>=4096{return Err(Error::Corrupt);}
                        let count=(4096-start).min(self.input.len()-self.consumed);
                        bytes[start..start+count].copy_from_slice(&self.input[self.consumed..self.consumed+count]);
                        self.blocks.push(JournalBlock{block,bytes:bytes[..].try_into().unwrap()});self.consumed+=count;
                    },
                }
                if self.consumed==self.input.len() {
                    reader.device.try_read(reader.inode.disk_block*8,8).map_err(Error::Io)?;
                    self.state=State::Inode(reader.device,reader.inode);
                } else {self.state=State::Data(reader);}
            },
            State::Inode(mut device,inode)=>{
                let Some(done)=device.poll().map_err(Error::Io)? else {self.state=State::Inode(device,inode);return Ok(None);};
                let Completion::Read{sector,data}=done else {return Err(Error::Corrupt);};
                if sector!=inode.disk_block*8||data.len()!=4096{return Err(Error::Corrupt);}
                if data[inode.disk_offset..inode.disk_offset+256]!=inode.raw{return Err(Error::Corrupt);}
                if self.blocks.iter().any(|b|b.block==inode.disk_block){return Err(Error::Corrupt);}
                self.blocks.push(JournalBlock{block:inode.disk_block,bytes:data[..].try_into().unwrap()});
                if let Some((journal,orphan))=self.journal.take(){
                    let block=self.blocks.last_mut().ok_or(Error::State)?;
                    // Exact owned buffers, with durable authority supplied by the
                    // session; no clean mount or link-count substitution.
                    crate::status(unsafe{aluminos_ext4_live_inode_touch(journal.superblock.as_ptr().cast(),journal.superblock.len(),device.geometry().sectors*512,inode.number,block.bytes[inode.disk_offset..inode.disk_offset+256].as_mut_ptr().cast(),256,self.seconds,self.nanoseconds,i32::from(orphan))})?;
                    self.state=State::Commit(journal.bind(device).commit(&self.blocks,self.seconds,self.nanoseconds)?);
                    self.blocks=Vec::new();self.input=Vec::new();
                }else{self.state=State::Journal(OpenJournal::start(device)?,inode);}
            },
            State::Journal(mut open,inode)=>{
                if let Some(writer)=open.poll()? {
                    let block=self.blocks.last_mut().ok_or(Error::State)?;
                    writer.touch_inode(inode.number,&mut block.bytes[inode.disk_offset..inode.disk_offset+256],self.seconds,self.nanoseconds)?;
                    self.state=State::Commit(writer.commit(&self.blocks,self.seconds,self.nanoseconds)?);
                    // The commit owns its immutable copies. Release staging
                    // payloads before issuing any writes, not at operation drop.
                    self.blocks=Vec::new();self.input=Vec::new();
                } else {self.state=State::Journal(open,inode);}
            },
            State::Commit(mut commit)=>{
                let done=commit.poll()?;
                if done.is_none(){self.state=State::Commit(commit);}
                return Ok(done);
            },
            State::Unmodified(..)|State::Terminal=>return Err(Error::State),
        }
        Ok(None)
    }
}
