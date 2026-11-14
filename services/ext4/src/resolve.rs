#![forbid(unsafe_code)]
//! Bounded asynchronous symlink resolution under one volume owner.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,ReadBuffer};
use crate::{Error,Inode,ReadInode,ReservedRanges,InspectDirectory,InspectFile};
use super::{JournalLease,readlink::ReadLink};
use crate::directory::LookupStep;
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
enum Advance<D> { Pending, Progress, Complete((D,ReservedRanges,Inode)) }
enum State<D:BlockDevice>{Ready(D,ReservedRanges,Inode,ReadBuffer,bool),Inode(ReadInode<D>,ReservedRanges,bool),At(D,ReservedRanges,Inode,ReadBuffer),Lookup(InspectDirectory<D>,Option<u32>),Link(ReadLink<D>),Idle(D,ReservedRanges),Failed}
pub(crate) struct Resolve<D:BlockDevice>{state:State<D>,remaining:Vec<u8>,parents:Vec<u32>,kind:OpenKind,links:u8,metadata:bool,follow_final:bool,access:Option<OpenAccess>,lookup:Option<(u32,Vec<u8>)>}
impl<D:BlockDevice> Resolve<D>{
    pub(crate) fn start(device:D,ranges:ReservedRanges,path:Vec<u8>,directory:bool,journal:Option<&JournalLease>,cache:&super::lookup_cache::LookupCache)->Result<Self,Error>{
        Self::start_at(device,ranges,2,path,directory,journal,cache)
    }
    pub(crate) fn start_at(device:D,ranges:ReservedRanges,number:u32,path:Vec<u8>,directory:bool,journal:Option<&JournalLease>,cache:&super::lookup_cache::LookupCache)->Result<Self,Error>{
        // ReadSession owns the device and ranges even without a journal lease.
        // Only that owner retains this cache across resolutions; InspectPath
        // uses from_root and a disposable cache. Admission follows a checked
        // disk read, and mutation entry clears the snapshots and authority
        // before any writes. External writers must not modify a mounted volume.
        let state=if let Some((inode,authority))=cache.initial(number) {
            State::Ready(device,ranges,inode,authority,true)
        } else {
            let reader=if let Some(j)=journal{ReadInode::start_owned(device,number,&j.superblock,false)?}else{ReadInode::start(device,number)?};
            State::Inode(reader,ranges,true)
        };
        Ok(Self{state,remaining:path,parents:Vec::new(),kind:if directory{OpenKind::Directory}else{OpenKind::Regular},links:0,metadata:false,follow_final:true,access:None,lookup:None})
    }
    pub(crate) fn from_root(device:D,ranges:ReservedRanges,inode:Inode,s:ReadBuffer,path:Vec<u8>)->Self{
        Self{state:State::At(device,ranges,inode,s),remaining:path,parents:Vec::new(),kind:OpenKind::Regular,links:0,metadata:false,follow_final:true,access:None,lookup:None}
    }
    pub(crate) fn access(mut self,access:Option<OpenAccess>)->Self{self.access=access;self}
    pub(crate) fn kind(mut self,kind:OpenKind)->Self{self.kind=kind;self}
    pub(crate) fn follow_final(mut self,follow:bool)->Self{self.follow_final=follow;self}
    pub(crate) fn for_metadata(mut self,follow_final:bool)->Self{self.metadata=true;self.follow_final=follow_final;self}
    fn inode(device:D,number:u32,journal:Option<&JournalLease>)->Result<ReadInode<D>,Error>{
        if let Some(j)=journal{ReadInode::start_admitted(device,number,&j.superblock,false)}else{ReadInode::start(device,number)}
    }
    fn component(device:D,ranges:ReservedRanges,number:u32,journal:Option<&JournalLease>,cache:&super::lookup_cache::LookupCache,at:bool)->Result<State<D>,Error>{
        if let Some((inode,authority))=cache.initial(number){Ok(State::Ready(device,ranges,inode,authority,at))}
        else{Ok(State::Inode(Self::inode(device,number,journal)?,ranges,at))}
    }
    pub(crate) fn into_idle(self)->Result<(D,ReservedRanges),Error>{if let State::Idle(d,r)=self.state{Ok((d,r))}else{Err(Error::State)}}
    pub(crate) fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        match &mut self.state {
            State::Ready(..)|State::At(..)=>Ok(crate::ProgressState::Ready),
            State::Inode(reader,_,_)=>reader.prepare_progress(),
            State::Lookup(reader,_)=>reader.prepare_progress(),
            State::Link(reader)=>reader.prepare_progress(),
            State::Idle(..)|State::Failed=>Err(Error::State),
        }
    }
    pub(crate) fn poll(&mut self,journal:Option<&JournalLease>,cache:&mut super::lookup_cache::LookupCache)->Result<Option<(D,ReservedRanges,Inode)>,Error>{
        // Each turn consumes at most eight ready steps. Pending I/O ends the
        // turn immediately; scanning a delivered directory chunk is progress.
        for _ in 0..8 {
            match self.advance(journal,cache)? {
                Advance::Pending => return Ok(None),
                Advance::Progress => (),
                Advance::Complete(result) => return Ok(Some(result)),
            }
        }
        Ok(None)
    }
    fn advance(&mut self,journal:Option<&JournalLease>,cache:&mut super::lookup_cache::LookupCache)->Result<Advance<D>,Error>{
        match core::mem::replace(&mut self.state,State::Failed){
            State::Inode(mut op,ranges,at)=>match op.poll(){
                Ok(None)=>{self.state=State::Inode(op,ranges,at);Ok(Advance::Pending)},
                Err(Error::NotFound)=>{self.state=State::Idle(op.into_device(),ranges);Err(Error::NotFound)},
                Err(e)=>Err(e),
                Ok(Some(inode))=>{
                    let (device,s)=op.into_parts();
                    cache.authority(&s)?;
                    cache.remember(&inode);
                    self.state=State::Ready(device,ranges,inode,s.into(),at);Ok(Advance::Progress)
                }
            },
            State::Ready(device,ranges,inode,s,at)=>{
                    // This mode-bit policy cannot interpret ACLs. Reject any
                    // external or inline xattr storage rather than overgrant.
                    if let Some(access)=self.access{
                        if let Err(error)=(OpenAccess{requested:0,..access}).check(&inode){self.state=State::Idle(device,ranges);return Err(error)}
                    }
                    if !at&&inode.mode&0xf000==0xa000&&(self.follow_final||!self.remaining.is_empty()){
                        if self.links==40{self.state=State::Idle(device,ranges);return Err(Error::SymlinkLoop)}self.links+=1;
                        self.state=State::Link(ReadLink::from_inode(device,ranges,inode,&s)?);return Ok(Advance::Progress)
                    }
                    if !at&&self.remaining.is_empty(){
                        if self.access.is_some_and(|a|!a.permits(&inode,a.requested)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                        if self.metadata{return Ok(Advance::Complete((device,ranges,inode)))}
                        if inode.mode&0xf000==0xa000 {self.state=State::Idle(device,ranges);return Err(Error::SymlinkLoop)}
                        let depth=u16::from_le_bytes(inode.root[6..8].try_into().unwrap());
                        let directory=inode.mode&0xf000==0x4000;
                        let accepted=match self.kind{OpenKind::Regular=>inode.mode&0xf000==0x8000,OpenKind::Directory=>directory,OpenKind::Any=>directory||inode.mode&0xf000==0x8000};
                        if self.kind==OpenKind::Directory&&!directory{self.state=State::Idle(device,ranges);return Err(Error::NotDirectory)}
                        if !accepted||inode.flags&0x80000==0||depth>5||inode.size.div_ceil(4096)>u64::from(u32::MAX)||directory&&inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0{
                            self.state=State::Idle(device,ranges);return Err(Error::Unsupported)
                        }
                        if directory&&(inode.size==0||inode.size%4096!=0){return Err(Error::Corrupt)}
                        return Ok(Advance::Complete((device,ranges,inode)))
                    }
                    if inode.mode&0xf000!=0x4000{self.state=State::Idle(device,ranges);return Err(Error::NotDirectory)}
                    if inode.flags&0x80000==0||inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||u16::from_le_bytes(inode.root[6..8].try_into().unwrap())>5||inode.size.div_ceil(4096)>u64::from(u32::MAX){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.size==0||inode.size%4096!=0{return Err(Error::Corrupt)}
                    self.state=State::At(device,ranges,inode,s);Ok(Advance::Progress)
            },
            State::At(device,ranges,inode,s)=>{
                let start=self.remaining.iter().position(|&b|b!=b'/').unwrap_or(self.remaining.len());
                if start==self.remaining.len(){
                    if self.access.is_some_and(|a|!a.permits(&inode,a.requested)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                    if self.metadata{return Ok(Advance::Complete((device,ranges,inode)))}

                    if self.kind==OpenKind::Regular{self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.flags&0x80000==0||inode.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||u16::from_le_bytes(inode.root[6..8].try_into().unwrap())>5||inode.size.div_ceil(4096)>u64::from(u32::MAX){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                    if inode.size==0||inode.size%4096!=0{return Err(Error::Corrupt)}
                    return Ok(Advance::Complete((device,ranges,inode)))
                }
                if self.access.is_some_and(|a|!a.permits(&inode,1)){self.state=State::Idle(device,ranges);return Err(Error::Denied)}
                let end=self.remaining[start..].iter().position(|&b|b==b'/').map_or(self.remaining.len(),|n|n+start);
                let name=&self.remaining[start..end];
                if name==b"."||name==b".."{
                    let up=name==b"..";self.remaining.drain(..end);
                    if up {
                        if let Some(number)=self.parents.pop(){self.state=Self::component(device,ranges,number,journal,cache,true)?;}
                        else {
                            // An open directory may have been renamed. Its checked
                            // on-disk dotdot is authoritative, never a cached path.
                            let child=inode.number;
                            let reader=InspectFile::from_inode(device,ranges,inode,s)?;
                            self.state=State::Lookup(InspectDirectory::with_reader(reader,b"..")?,Some(child));
                        }
                    }else{self.state=State::At(device,ranges,inode,s);}return Ok(Advance::Progress)
                }
                if name.len()>255||name.contains(&0){self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                // Push the containing directory only when consuming an actual
                // child. A relative symlink restarts in this same parent.
                if self.parents.len()>=2048{self.state=State::Idle(device,ranges);return Err(Error::Unsupported)}
                self.parents.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.parents.push(inode.number);
                if let Some(target)=cache.get(inode.number,name){
                    self.remaining.drain(..end);
                    let Some(number)=target else{self.state=State::Idle(device,ranges);return Err(Error::NotFound)};
                    self.state=if let Some(hit)=cache.inode(number){State::Ready(device,ranges,hit,s,false)}else{State::Inode(Self::inode(device,number,journal)?,ranges,false)};
                    return Ok(Advance::Progress)
                }
                let mut key=Vec::new();if key.try_reserve_exact(name.len()).is_ok(){key.extend_from_slice(name);self.lookup=Some((inode.number,key));}
                let reader=InspectFile::from_inode(device,ranges,inode,s)?;
                let lookup=InspectDirectory::with_reader(reader,name)?;self.remaining.drain(..end);self.state=State::Lookup(lookup,None);Ok(Advance::Progress)
            },
            State::Lookup(mut lookup,at)=>match lookup.poll_step(){
                Ok(LookupStep::Pending)=>{self.state=State::Lookup(lookup,at);Ok(Advance::Pending)},
                Ok(LookupStep::Progress)=>{self.state=State::Lookup(lookup,at);Ok(Advance::Progress)},
                Ok(LookupStep::Complete(number))=>{
                    let (d,r)=lookup.into_admitted()?;
                    // A checksummed dirent is not proof of a valid parent.
                    // Root must remain root; no other directory can parent
                    // itself. Reject before opening or mutating that target.
                    if number==r.journal||at.is_some_and(|child|if child==2{number!=2}else{number==child}){return Err(Error::Corrupt)}
                    if let Some((parent,name))=self.lookup.take(){cache.insert(parent,&name,Some(number));}
                    self.state=Self::component(d,r,number,journal,cache,at.is_some())?;Ok(Advance::Progress)
                },
                Err(e @ (Error::NotFound|Error::Unsupported))=>{if let Some((parent,name))=self.lookup.take(){if e==Error::NotFound{cache.insert(parent,&name,None);}}let (d,r)=lookup.into_admitted()?;self.state=State::Idle(d,r);Err(e)},
                Err(e)=>Err(e),
            },
            State::Link(mut op)=>match op.poll()?{
                None=>{self.state=State::Link(op);Ok(Advance::Pending)},
                Some(mut target)=>{
                    let (d,r)=op.into_parts()?;let parent=self.parents.pop().ok_or(Error::Corrupt)?;
                    if target.len()+self.remaining.len()>4096{self.state=State::Idle(d,r);return Err(Error::Unsupported)}
                    let absolute=target[0]==b'/';target.try_reserve(self.remaining.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;target.extend_from_slice(&self.remaining);self.remaining=target;
                    let number=if absolute{self.parents.clear();2}else{parent};self.state=Self::component(d,r,number,journal,cache,true)?;Ok(Advance::Progress)
                }
            },
            _=>Err(Error::State),
        }
    }
}

#[cfg(test)]
mod authority_tests {
    use super::*;
    struct NoIo;
    impl BlockDevice for NoIo {
        fn geometry(&self)->aluminos_block::Geometry{panic!("warm lookup geometry")}
        fn queue_depth(&self)->usize{1}
        fn max_transfer_sectors(&self)->u32{8}
        fn supports_flush(&self)->bool{false}
        fn try_read(&mut self,_:u64,_:u32)->Result<(),aluminos_block::Error>{panic!("warm lookup read")}
        fn try_write(&mut self,_:u64,_:&[u8])->Result<(),aluminos_block::Error>{panic!("warm lookup write")}
        fn try_flush(&mut self)->Result<(),aluminos_block::Error>{panic!("warm lookup flush")}
        fn poll(&mut self)->Result<Option<aluminos_block::Completion>,aluminos_block::Error>{panic!("warm lookup poll")}
    }
    fn directory(number:u32)->Inode {
        Inode{metadata:crate::metadata::from_values(number,[0;16]),number,mode:0x4000|0o755,size:4096,root:[0;60],seed:0,flags:0x80000,disk_block:0,disk_offset:0,raw:[0;256]}
    }
    #[test]
    fn warm_walk_retains_shared_authority_across_cached_components() {
        let mut cache=super::super::lookup_cache::LookupCache::default();
        cache.authority(b"checked immutable authority").unwrap();
        cache.remember(&directory(2));cache.remember(&directory(12));
        cache.insert(2,b"child",Some(12));cache.insert(12,b"missing",None);
        let (_,snapshot)=cache.initial(2).unwrap();let backing=snapshot.as_ptr();
        let mut walk=Resolve::start(NoIo,ReservedRanges::lookup_fixture(),Vec::from(&b"/child/../child/missing"[..]),false,None,&cache).unwrap();
        for _ in 0..7 {
            let authority=match &walk.state{State::Ready(_,_,_,s,_)|State::At(_,_,_,s)=>s,_=>panic!("cached component lost authority")};
            assert_eq!(authority.as_ptr(),backing);
            assert!(matches!(walk.advance(None,&mut cache),Ok(Advance::Progress)));
        }
        let State::At(_,_,_,authority)=&walk.state else{panic!("cached child directory")};
        assert_eq!(authority.as_ptr(),backing);
        assert!(matches!(walk.advance(None,&mut cache),Err(Error::NotFound)));
        cache.clear();
        assert_eq!(snapshot.as_ref(),b"checked immutable authority");
        assert!(cache.initial(2).is_none());
    }
}
