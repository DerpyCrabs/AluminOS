#![forbid(unsafe_code)]
//! Reverse directory lookup held as one owner request. No namespace mutation
//! can interleave the parent walk; at most two temporary handles are retained.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use crate::{Error,FileId,SessionEvent,WriteSession};

pub(crate) struct Path {
    current:FileId,
    owned:Option<FileId>,
    parent:Option<FileId>,
    child:u32,
    seen:Vec<u32>,
    bytes:Vec<u8>,
    found:Option<Vec<u8>>,
}
impl Path {
    pub fn start<D:BlockDevice>(session:&mut WriteSession<D>,file:FileId)->Result<Self,Error>{
        let stat=session.metadata(file)?;
        if stat.mode&0xf000!=0x4000{return Err(Error::NotDirectory)}
        if stat.links==0{return Err(Error::NotFound)}
        let mut seen=Vec::with_capacity(2048);seen.push(stat.inode);
        let path=Self{current:file,owned:None,parent:None,child:stat.inode,seen,bytes:Vec::with_capacity(4096),found:None};
        if stat.inode!=2{session.open_relative(file,"..",true)?;}
        Ok(path)
    }
    pub fn root(&self)->bool{self.child==2}
    pub fn advance<D:BlockDevice>(&mut self,session:&mut WriteSession<D>,event:SessionEvent)->Result<Option<Vec<u8>>,Error>{
        match event {
            SessionEvent::Opened(parent,_) if self.parent.is_none()=>{
                self.parent=Some(parent);
                let stat=session.metadata(parent)?;
                if stat.mode&0xf000!=0x4000||stat.links==0||self.seen.contains(&stat.inode){return Err(Error::Corrupt)}
                session.read_directory(parent,None)?;
            },
            SessionEvent::Directory{file,entries,next} if Some(file)==self.parent=>{
                for entry in entries {
                    if entry.inode!=self.child||entry.name==b"."||entry.name==b".."{continue}
                    if self.found.is_some()||!matches!(entry.file_type,0|2){return Err(Error::Corrupt)}
                    crate::file::namespace::validate_name(&entry.name)?;
                    self.found=Some(entry.name);
                }
                if let Some(next)=next{session.read_directory(file,Some(next))?;return Ok(None)}
                let name=self.found.take().ok_or(Error::NotFound)?;
                let added=name.len()+1;
                if added+self.bytes.len()>4095||self.seen.len()==2048{return Err(Error::Unsupported)}
                let previous=self.bytes.len();self.bytes.resize(previous+added,0);
                self.bytes.copy_within(..previous,added);self.bytes[0]=b'/';self.bytes[1..added].copy_from_slice(&name);
                if let Some(old)=self.owned.take(){session.close(old)?;if !session.fg_idle(){return Err(Error::State)}}
                self.current=self.parent.take().ok_or(Error::State)?;self.owned=Some(self.current);
                self.child=session.metadata(self.current)?.inode;self.seen.push(self.child);
                if self.child==2{return Ok(Some(core::mem::take(&mut self.bytes)))}
                session.open_relative(self.current,"..",true)?;
            },
            _=>return Err(Error::Corrupt),
        }
        Ok(None)
    }
    /// Every temporary handle names a linked directory, so closing is idle and
    /// cannot start orphan writes. The original caller's handle is never closed.
    pub fn release<D:BlockDevice>(self,session:&mut WriteSession<D>)->Result<(),Error>{
        for file in [self.parent,self.owned].into_iter().flatten(){
            session.close(file)?;if !session.fg_idle(){return Err(Error::State)}
        }
        Ok(())
    }
}
