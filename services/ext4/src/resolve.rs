#![forbid(unsafe_code)]
//! Bounded asynchronous symlink resolution under one volume owner.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use crate::{Error,Inode,ReadInode,ReservedRanges,InspectDirectory,InspectFile};
use super::{JournalLease,readlink::ReadLink};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum OpenKind { Regular, Directory,
    /// Either supported file type; special inodes are never admitted.
    Any
}
/// Trusted mount identity and requested mode bits (read=4, write=2,
/// execute=1). No implicit uid-0 bypass or supplementary-group/ACL emulation.
/// Native capabilities must retain their separately authorized access limits.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct OpenAccess {pub uid:u32,pub gid:u32,pub requested:u8}
impl OpenAccess {
    pub(crate) fn validate(self)->Result<(),Error>{if self.requested&!7!=0{Err(Error::Unsupported)}else{Ok(())}}
    pub(crate) fn check(self,inode:&Inode)->Result<(),Error>{
        self.validate()?;
        let extra=usize::from(u16::from_le_bytes(inode.raw[128..130].try_into().unwrap()));
        if inode.raw[104..108].iter().chain(&inode.raw[118..120]).any(|&b|b!=0)||inode.raw[128+extra..].iter().any(|&b|b!=0){return Err(Error::Unsupported)}
        if self.permits(inode,self.requested){Ok(())}else{Err(Error::Denied)}
    }
    fn permits(self,inode:&Inode,requested:u8)->bool{
        let shift=if self.uid==inode.metadata.uid{6}else if self.gid==inode.metadata.gid{3}else{0};
        ((inode.mode>>shift) as u8&requested)==requested
    }
}
enum State<D:BlockDevice>{Inode(ReadInode<D>,ReservedRanges,bool),At(D,ReservedRanges,Inode,Vec<u8>),Lookup(InspectDirectory<D>,Option<u32>),Link(ReadLink<D>),Idle(D,ReservedRanges),Failed}
pub(crate) struct Resolve<D:BlockDevice>{state:State<D>,remaining:Vec<u8>,parents:Vec<u32>,kind:OpenKind,links:u8,metadata:bool,follow_final:bool,access:Option<OpenAccess>}
impl<D:BlockDevice> Resolve<D>{
    pub(crate) fn start(device:D,ranges:ReservedRanges,path:Vec<u8>,directory:bool,journal:Option<&JournalLease>)->Result<Self,Error>{
        Self::start_at(device,ranges,2,path,directory,journal)
    }
    pub(crate) fn start_at(device:D,ranges:ReservedRanges,number:u32,path:Vec<u8>,directory:bool,journal:Option<&JournalLease>)->Result<Self,Error>{
        let reader=Self::inode(device,number,journal)?;
        Ok(Self{state:State::Inode(reader,ranges,true),remaining:path,parents:Vec::new(),kind:if directory{OpenKind::Directory}else{OpenKind::Regular},links:0,metadata:false,follow_final:true,access:None})
    }
    pub(crate) fn from_root(device:D,ranges:ReservedRanges,inode:Inode,s:Vec<u8>,path:Vec<u8>)->Self{
        Self{state:State::At(device,ranges,inode,s),remaining:path,parents:Vec::new(),kind:OpenKind::Regular,links:0,metadata:false,follow_final:true,access:None}
    }
    pub(crate) fn access(mut self,access:Option<OpenAccess>)->Self{self.access=access;self}
    pub(crate) fn kind(mut self,kind:OpenKind)->Self{self.kind=kind;self}
    pub(crate) fn follow_final(mut self,follow:bool)->Self{self.follow_final=follow;self}
    pub(crate) fn for_metadata(mut self,follow_final:bool)->Self{self.metadata=true;self.follow_final=follow_final;self}
    fn inode(device:D,number:u32,journal:Option<&JournalLease>)->Result<ReadInode<D>,Error>{
        if let Some(j)=journal{ReadInode::start_owned(device,number,&j.superblock,false)}else{ReadInode::start(device,number)}
    }
    pub(crate) fn into_idle(self)->Result<(D,ReservedRanges),Error>{if let State::Idle(d,r)=self.state{Ok((d,r))}else{Err(Error::State)}}
    pub(crate) fn poll(&mut self,journal:Option<&JournalLease>)->Result<Option<(D,ReservedRanges,Inode)>,Error>{
        // Consume ready phase transitions in one bounded turn. An unchanged
        // phase means the nested operation still needs progress: return rather
        // than polling that pending I/O repeatedly. Each nested inode poll is
        // independently bounded to four device completion observations.
        for _ in 0..8 {
            let before=core::mem::discriminant(&self.state);
            let result=self.advance(journal)?;
            if result.is_some(){return Ok(result)}
            if core::mem::discriminant(&self.state)==before{return Ok(None)}
        }
        Ok(None)
    }
    fn advance(&mut self,journal:Option<&JournalLease>)->Result<Option<(D,ReservedRanges,Inode)>,Error>{
        match core::mem::replace(&mut self.state,State::Failed){
            State::Inode(mut op,ranges,at)=>match op.poll(){
                Ok(None)=>{self.state=State::Inode(op,ranges,at);Ok(None)},
                Err(Error::NotFound)=>{self.state=State::Idle(op.into_device(),ranges);Err(Error::NotFound)},
                Err(e)=>Err(e),
                Ok(Some(inode))=>{
                    let (device,s)=op.into_parts();
                    // This mode-bit policy cannot interpret ACLs. Reject any
                    // external or inline xattr storage rather than overgrant.
                    if let Some(access)=self.access{
                        if let Err(error)=(OpenAccess{requested:0,..access}).check(&inode){self.state=State::Idle(device,ranges);return Err(error)}
                    }
                    if !at&&inode.mode&0xf000==0xa000&&(self.follow_final||!self.remaining.is_empty()){
                        if self.links==40{self.state=State::Idle(device,ranges);return Err(Error::SymlinkLoop)}self.links+=1;
                        self.state=State::Link(ReadLink::from_inode(device,ranges,inode,s)?);return Ok(None)
                    }
                    if !at&&self.remaining.is_empty(){
                        if self.access.is_some_and(|a|!a.permits(&inode,a.requested)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                        if self.metadata{return Ok(Some((device,ranges,inode)))}
                        if inode.mode&0xf000==0xa000 {self.state=State::Idle(device,ranges);return Err(Error::SymlinkLoop)}
                        let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap());
                        let directory=inode.mode&0xf000==0x4000;
                        let accepted=match self.kind{OpenKind::Regular=>inode.mode&0xf000==0x8000,OpenKind::Directory=>directory,OpenKind::Any=>directory||inode.mode&0xf000==0x8000};
                        if self.kind==OpenKind::Directory&&!directory{self.state=State::Idle(device,ranges);return Err(Error::NotDirectory)}
                        if !accepted||inode.flags&0x80000==0||depth>5||inode.size.div_ceil(4096)>u64::from(u32::MAX)||directory&&inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0{
                            self.state=State::Idle(device,ranges);return Err(Error::Unsupported)
                        }
                        if directory&&(inode.size==0||inode.size%4096!=0){return Err(Error::Corrupt)}
                        return Ok(Some((device,ranges,inode)))
                    }
                    if inode.mode&0xf000!=0x4000{self.state=State::Idle(device,ranges);return Err(Error::NotDirectory)}
                    if inode.flags&0x80000==0||inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||u16::from_le_bytes(inode.root[6..8].try_into().unwrap())>5||inode.size.div_ceil(4096)>u64::from(u32::MAX){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.size==0||inode.size%4096!=0{return Err(Error::Corrupt)}
                    self.state=State::At(device,ranges,inode,s);Ok(None)
                }
            },
            State::At(device,ranges,inode,s)=>{
                let start=self.remaining.iter().position(|&b|b!=b'/').unwrap_or(self.remaining.len());
                if start==self.remaining.len(){
                    if self.access.is_some_and(|a|!a.permits(&inode,a.requested)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                    if self.metadata{return Ok(Some((device,ranges,inode)))}

                    if self.kind==OpenKind::Regular{self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.flags&0x80000==0||inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||u16::from_le_bytes(inode.root[6..8].try_into().unwrap())>5||inode.size.div_ceil(4096)>u64::from(u32::MAX){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.size==0||inode.size%4096!=0{return Err(Error::Corrupt)}
                    return Ok(Some((device,ranges,inode)))
                }
                if self.access.is_some_and(|a|!a.permits(&inode,1)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                let end=self.remaining[start..].iter().position(|&b|b==b'/').map_or(self.remaining.len(),|n|n+start);
                let name=&self.remaining[start..end];
                if name==b"."||name==b".."{
                    let up=name==b"..";self.remaining.drain(..end);
                    if up {
                        if let Some(number)=self.parents.pop(){self.state=State::Inode(Self::inode(device,number,journal)?,ranges,true);}
                        else {
                            // An open directory may have been renamed. Its checked
                            // on-disk dotdot is authoritative, never a cached path.
                            let child=inode.number;
                            let reader=InspectFile::from_inode(device,ranges,inode,s)?;
                            self.state=State::Lookup(InspectDirectory::with_reader(reader,b"..")?,Some(child));
                        }
                    }else{self.state=State::At(device,ranges,inode,s);}return Ok(None)
                }
                if name.len()>255||name.contains(&0){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                // Push the containing directory only when consuming an actual
                // child. A relative symlink restarts in this same parent.
                if self.parents.len()>=2048{self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                self.parents.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.parents.push(inode.number);
                let reader=InspectFile::from_inode(device,ranges,inode,s)?;
                let lookup=InspectDirectory::with_reader(reader,name)?;self.remaining.drain(..end);self.state=State::Lookup(lookup,None);Ok(None)
            },
            State::Lookup(mut lookup,at)=>match lookup.poll(){
                Ok(None)=>{self.state=State::Lookup(lookup,at);Ok(None)},
                Ok(Some(number))=>{
                    let (d,r)=lookup.into_admitted()?;
                    // A checksummed dirent is not proof of a valid parent.
                    // Root must remain root; no other directory can parent
                    // itself. Reject before opening or mutating that target.
                    if number==r.journal||at.is_some_and(|child|if child==2{number!=2}else{number==child}){return Err(Error::Corrupt)}
                    self.state=State::Inode(Self::inode(d,number,journal)?,r,at.is_some());Ok(None)
                },
                Err(e @ (Error::NotFound|Error::Unsupported))=>{let (d,r)=lookup.into_admitted()?;self.state=State::Idle(d,r);Err(e)},
                Err(e)=>Err(e),
            },
            State::Link(mut op)=>match op.poll()?{
                None=>{self.state=State::Link(op);Ok(None)},
                Some(mut target)=>{
                    let (d,r)=op.into_parts()?;let parent=self.parents.pop().ok_or(Error::Corrupt)?;
                    if target.len()+self.remaining.len()>4096{self.state=State::Idle(d,r);return Err(Error::Unsupported)}
                    let absolute=target[0]==b'/';target.try_reserve(self.remaining.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;target.extend_from_slice(&self.remaining);self.remaining=target;
                    let number=if absolute{self.parents.clear();2}else{parent};self.state=State::Inode(Self::inode(d,number,journal)?,r,true);Ok(None)
                }
            },
            _=>Err(Error::State),
        }
    }
}
