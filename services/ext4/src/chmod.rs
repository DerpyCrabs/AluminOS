//! One-inode permission transaction using the existing JBD2 commit/checkpoint.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,Inode,ReservedRanges,OpenJournal,Commit,Committed};
use crate::journal::JournalBlock;
use super::JournalLease;
unsafe extern "C" {
    fn aluminos_ext4_inode_chmod(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,length:usize,uid:u32,mode:u16,seconds:u64,ns:u32)->c_int;
}
pub(crate) fn validate(inode:&Inode,uid:u32,mode:u16,seconds:u64,ns:u32)->Result<(),Error>{
    if uid!=inode.metadata.uid{return Err(Error::Denied)}
    if mode&!0o777!=0||inode.mode&0o7000!=0||!matches!(inode.mode&0xf000,0x8000|0x4000)||inode.flags&0x30!=0||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported)}
    Ok(())
}
pub(crate) fn stage(superblock:&[u8],capacity:u64,inode:&Inode,raw:&mut[u8],uid:u32,mode:u16,seconds:u64,ns:u32)->Result<(),Error>{
    // SAFETY: bounded owned superblock and inode slices; C validates sizes and
    // checksums and does not retain pointers or touch any storage device.
    crate::status(unsafe{aluminos_ext4_inode_chmod(superblock.as_ptr().cast(),superblock.len(),capacity,inode.number,raw.as_mut_ptr().cast(),raw.len(),uid,mode,seconds,ns)})
}
enum State<D:BlockDevice>{Start(D),Read(D),Journal(OpenJournal<D>),Commit(Commit<D>),Rejected(D),Terminal}
pub(crate) struct Chmod<D:BlockDevice>{state:State<D>,inode:Inode,ranges:ReservedRanges,journal:Option<JournalLease>,pages:Vec<JournalBlock>,uid:u32,mode:u16,seconds:u64,ns:u32}
impl<D:BlockDevice> Chmod<D>{
    pub(crate) fn new(device:D,inode:Inode,ranges:ReservedRanges,journal:Option<JournalLease>,uid:u32,mode:u16,seconds:u64,ns:u32)->Self{
        Self{state:State::Start(device),inode,ranges,journal,pages:Vec::new(),uid,mode,seconds,ns}
    }
    pub(crate) fn take_journal(&mut self)->Option<JournalLease>{self.journal.take()}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error>{
        if let State::Rejected(device)=self.state{Ok((device,self.ranges))}else{Err(Error::State)}
    }
    pub(crate) fn poll(&mut self)->Result<Option<Committed<D>>,Error>{
        match core::mem::replace(&mut self.state,State::Terminal){
            State::Start(mut device)=>{
                device.try_read(self.inode.disk_block*8,8).map_err(Error::Io)?;self.state=State::Read(device);
            }
            State::Read(mut device)=>{
                let Some(done)=device.poll().map_err(Error::Io)? else{self.state=State::Read(device);return Ok(None)};
                let Completion::Read{sector,data}=done else{return Err(Error::Corrupt)};
                let offset=self.inode.disk_offset;
                if sector!=self.inode.disk_block*8||data.len()!=4096||offset>4096-256||data[offset..offset+256]!=self.inode.raw{return Err(Error::Corrupt)}
                self.pages.try_reserve_exact(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                self.pages.push(JournalBlock{block:self.inode.disk_block,bytes:data[..].try_into().unwrap()});
                if let Some(journal)=&self.journal{
                    let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
                    let view=crate::recovery::inspection_view(&journal.superblock,capacity)?;
                    if let Err(error)=stage(&view,capacity,&self.inode,&mut self.pages[0].bytes[offset..offset+256],self.uid,self.mode,self.seconds,self.ns){
                        if matches!(error,Error::Denied|Error::Unsupported){self.state=State::Rejected(device)}return Err(error)
                    }
                    let journal=self.journal.take().ok_or(Error::State)?;
                    self.state=State::Commit(journal.bind(device).commit(&self.pages,self.seconds,self.ns)?);
                    self.pages=Vec::new();
                }else{self.state=State::Journal(OpenJournal::for_mount(device,self.ranges.hooks)?)}
            }
            State::Journal(mut open)=>{
                if let Some(writer)=open.poll()?{
                    let offset=self.inode.disk_offset;
                    if let Err(error)=writer.chmod_inode(&self.inode,&mut self.pages[0].bytes[offset..offset+256],self.uid,self.mode,self.seconds,self.ns){
                        if matches!(error,Error::Denied|Error::Unsupported){let (device,ranges)=writer.into_unmodified();self.ranges=ranges;self.state=State::Rejected(device)}return Err(error)
                    }
                    self.state=State::Commit(writer.commit(&self.pages,self.seconds,self.ns)?);self.pages=Vec::new();
                }else{self.state=State::Journal(open)}
            }
            State::Commit(mut commit)=>match commit.poll()?{Some(done)=>return Ok(Some(done)),None=>self.state=State::Commit(commit)},
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}
