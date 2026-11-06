//! Bounded same-directory rename without replacement. Linux dirent mutations,
//! parent mtime/ctime and file ctime are one immutable journal transaction.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
use aluminos_block::{BlockDevice,Completion};
use crate::{Error,Inode,ReadInode,InspectFile,FileEvent,OpenJournal,Commit,Committed,ReservedRanges,status};
use crate::journal::JournalBlock;
use super::Reading;
unsafe extern "C" {
    fn aluminos_ext4_directory_find(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,result:*mut u32)->c_int;
    fn aluminos_ext4_directory_change(data:*mut c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,number:u32,mode:u16,insert:c_int)->c_int;
}
enum State<D:BlockDevice> {
    Open(InspectFile<D>),Scan(Reading<D>),Target(ReadInode<D>,Inode),
    Inodes(D,Inode,Inode,usize),Journal(OpenJournal<D>,Inode,Inode),Commit(Commit<D>),Rejected(D),Terminal,
}
pub struct Rename<D:BlockDevice> {
    state:State<D>,old:Vec<u8>,new:Vec<u8>,pages:Vec<JournalBlock>,source:Option<(usize,u32)>,inodes:u32,seconds:u64,ns:u32,ranges:Option<ReservedRanges>,
}
pub(super) fn validate_name(bytes:&[u8])->Result<(),Error> {
    if bytes.is_empty()||bytes.len()>255||bytes==b"."||bytes==b".."||bytes.iter().any(|&b|b==0||b==b'/'){return Err(Error::Unsupported);}
    Ok(())
}
fn name(bytes:&[u8])->Result<Vec<u8>,Error> {
    validate_name(bytes)?;
    let mut out=Vec::new();out.try_reserve_exact(bytes.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;out.extend_from_slice(bytes);Ok(out)
}
impl<D:BlockDevice> Rename<D> {
    /// The caller owns namespace permission checks. This initial operation admits
    /// a clean volume, a linear directory of at most 64 blocks, and a regular
    /// source inode. Existing destinations and unsupported layouts fail closed.
    pub fn start(device:D,directory:u32,old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        if seconds>0x7fffffff||ns>=1_000_000_000||device.geometry().read_only||!device.supports_flush(){return Err(Error::Unsupported);}
        validate_name(old)?;validate_name(new)?;
        Self::with_reader(InspectFile::directory(device,directory)?,old,new,seconds,ns)
    }
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,directory:u32,old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        Self::with_reader(InspectFile::admitted_directory(device,ranges,directory)?,old,new,seconds,ns)
    }
    fn with_reader(reader:InspectFile<D>,old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        let old=name(old)?;let new=name(new)?;
        let mut pages=Vec::new();pages.try_reserve_exact(66).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(Self{state:State::Open(reader),old,new,pages,source:None,inodes:0,seconds,ns,ranges:None})
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();if !matches!(self.state,State::Rejected(_))&&(result.is_err()||matches!(result,Ok(Some(_)))){self.state=State::Terminal;}result
    }
    pub(crate) fn target(&self)->Result<u32,Error>{self.source.map(|(_,number)|number).ok_or(Error::State)}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error> {
        let State::Rejected(device)=self.state else{return Err(Error::State);};
        Ok((device,self.ranges.ok_or(Error::State)?))
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        match core::mem::replace(&mut self.state,State::Terminal) {
            State::Open(mut open)=>{
                if let Some(handle)=open.poll_open_kind(true)? {
                    self.inodes=u32::from_le_bytes(open.superblock[..4].try_into().unwrap());
                    let mut reader=handle.reader;
                    if reader.inode.size>64*4096{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::Unsupported);}
                    reader.full_blocks=true;self.state=State::Scan(reader);
                }else{self.state=State::Open(open);}
            },
            State::Scan(mut reader)=>match reader.poll()? {
                None=>self.state=State::Scan(reader),
                Some(FileEvent::Chunk{bytes,..})=>{
                    let physical=reader.last_data.ok_or(Error::Corrupt)?;
                    if bytes.len()!=4096||self.pages.iter().any(|p|p.block==physical){return Err(Error::Corrupt);}
                    for (old,name) in [(true,&self.old),(false,&self.new)] {
                        let mut number=0;
                        // SAFETY: exact live owned page/name and exclusive scalar output.
                        let rc=unsafe{aluminos_ext4_directory_find(bytes.as_ptr().cast(),4096,reader.inode.seed,self.inodes,reader.inode.flags,name.as_ptr().cast(),name.len(),&mut number)};
                        if rc==0 {
                            if !old{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::Exists);}
                            if number==reader.ranges.journal||self.source.replace((self.pages.len(),number)).is_some(){return Err(Error::Corrupt);}
                        }else if rc!=-2{status(rc)?;}
                    }
                    self.pages.push(JournalBlock{block:physical,bytes:bytes[..].try_into().unwrap()});self.state=State::Scan(reader);
                },
                Some(FileEvent::End)=>{
                    self.ranges=Some(reader.ranges);
                    let Some((_,number))=self.source else{self.state=State::Rejected(reader.device);return Err(Error::NotFound);};
                    self.state=State::Target(ReadInode::start(reader.device,number)?,reader.inode);
                },
            },
            State::Target(mut open,parent)=>{
                if let Some(target)=open.poll()? {
                    if target.mode&0xf000!=0x8000{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported);}
                    let source=self.source.ok_or(Error::State)?.0;
                    let apply=|page:&mut JournalBlock,name:&[u8],insert:i32|unsafe{
                        // SAFETY: privately staged page, live name, scalar validated inode identity.
                        aluminos_ext4_directory_change(page.bytes.as_mut_ptr().cast(),4096,parent.seed,self.inodes,parent.flags,name.as_ptr().cast(),name.len(),target.number,target.mode,insert)
                    };
                    status(apply(&mut self.pages[source],&self.old,0))?;
                    let mut destination=None;
                    for (index,page) in self.pages.iter_mut().enumerate() {
                        let rc=apply(page,&self.new,1);
                        if rc==0{destination=Some(index);break;}if rc!=-28{status(rc)?;}
                    }
                    let Some(destination)=destination else{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported);}; // directory growth required
                    let mut index=0;self.pages.retain(|_|{let keep=index==source||index==destination;index+=1;keep});
                    let mut device=open.into_device();device.try_read(parent.disk_block*8,8).map_err(Error::Io)?;
                    self.state=State::Inodes(device,parent,target,0);
                }else{self.state=State::Target(open,parent);}
            },
            State::Inodes(mut device,parent,target,index)=>{
                let inode=if index==0{&parent}else{&target};
                if let Some(done)=device.poll().map_err(Error::Io)? {
                    let Completion::Read{sector,data}=done else{return Err(Error::Corrupt);};
                    if sector!=inode.disk_block*8||data.len()!=4096||self.pages.iter().any(|p|p.block==inode.disk_block){return Err(Error::Corrupt);}
                    for check in [&parent,&target] {if check.disk_block==inode.disk_block&&data[check.disk_offset..check.disk_offset+256]!=check.raw{return Err(Error::Corrupt);}}
                    self.pages.push(JournalBlock{block:inode.disk_block,bytes:data[..].try_into().unwrap()});
                    if index==0&&parent.disk_block!=target.disk_block {
                        device.try_read(target.disk_block*8,8).map_err(Error::Io)?;self.state=State::Inodes(device,parent,target,1);
                    }else{self.state=State::Journal(OpenJournal::start(device)?,parent,target);}
                }else{self.state=State::Inodes(device,parent,target,index);}
            },
            State::Journal(mut open,parent,target)=>{
                if let Some(writer)=open.poll()? {
                    for (inode,directory) in [(&parent,true),(&target,false)] {
                        let page=self.pages.iter_mut().find(|p|p.block==inode.disk_block).ok_or(Error::State)?;
                        writer.touch_namespace(inode,&mut page.bytes[inode.disk_offset..inode.disk_offset+256],self.seconds,self.ns,directory)?;
                    }
                    self.state=State::Commit(writer.commit(&self.pages,self.seconds,self.ns)?);self.pages=Vec::new();
                }else{self.state=State::Journal(open,parent,target);}
            },
            State::Commit(mut op)=>{let result=op.poll()?;if result.is_none(){self.state=State::Commit(op);}return Ok(result);},
            State::Terminal|State::Rejected(_)=>return Err(Error::State),
        }
        Ok(None)
    }
}
