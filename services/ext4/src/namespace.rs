//! Bounded rename, hardlink and unlink between linear directories. Linux dirent mutations,
//! parent mtime/ctime and file ctime are one immutable journal transaction.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
use aluminos_block::{BlockDevice,Completion};
use crate::{Error,Inode,ReadInode,InspectFile,FileEvent,OpenJournal,Commit,Committed,ReservedRanges,status};
use crate::journal::JournalBlock;
use super::Reading;
unsafe extern "C" {
    fn aluminos_ext4_directory_parent(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_directory_parent_remove(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_directory_reparent(data:*mut c_void,n:usize,seed:u32,inodes:u32,flags:u32,number:u32,old:u32,new:u32)->c_int;
    fn aluminos_ext4_directory_is_empty(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,number:u32,parent:u32,first:c_int)->c_int;
    fn aluminos_ext4_symlink_view(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*const c_void,rlen:usize,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,physical:*mut u64)->c_int;
    fn aluminos_ext4_orphan_add(s:*mut c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,seconds:u64,ns:u32)->c_int;
    fn aluminos_ext4_inode_links_change(input:*const c_void,length:usize,capacity:u64,number:u32,raw:*mut c_void,len:usize,seconds:u64,nanoseconds:u32,delta:c_int)->c_int;
    fn aluminos_ext4_namespace_touch(input:*const c_void,length:usize,capacity:u64,number:u32,raw:*mut c_void,len:usize,seconds:u64,nanoseconds:u32,directory:c_int)->c_int;

    fn aluminos_ext4_directory_find(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,result:*mut u32)->c_int;
    fn aluminos_ext4_directory_change(data:*mut c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,number:u32,mode:u16,insert:c_int)->c_int;
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub(super) enum Kind {Rename,Replace,Link,Unlink,Rmdir}
impl Kind {fn renames(self)->bool{matches!(self,Self::Rename|Self::Replace)} pub(super) fn removes(self)->bool{matches!(self,Self::Unlink|Self::Rmdir)}}
enum State<D:BlockDevice> {
    Open(InspectFile<D>),Scan(Reading<D>),Target(ReadInode<D>),Victim(ReadInode<D>,Inode),Validated(D,Inode),EmptyOpen(InspectFile<D>),EmptyScan(Reading<D>),
    DirectoryOpen(InspectFile<D>),DirectoryRead(Reading<D>),Walk(crate::InspectDirectory<D>),
    Primary(D),Reclaim(crate::Truncate<D>),Inodes(D,usize),Journal(OpenJournal<D>),Commit(Commit<D>),Noop(D),Rejected(D),Terminal,
}
struct Change<D:BlockDevice> {
    victim:Option<Inode>,destination:Option<(usize,u32)>,moved:Option<Inode>,dotdot:Option<JournalBlock>,ancestors:Vec<u32>,state:State<D>,journal:Option<super::JournalLease>,kind:Kind,open_inodes:Vec<u32>,reclaimed:bool,retain:Option<u32>,orphaned:bool,allow_orphan_fallback:bool,orphan_reclaim_pending:Option<u32>,parents:[u32;2],destination_scan:bool,destination_start:usize,metadata:Vec<Inode>,old:Vec<u8>,new:Vec<u8>,pages:Vec<JournalBlock>,source:Option<(usize,u32)>,inodes:u32,seconds:u64,ns:u32,ranges:Option<ReservedRanges>,
}
pub(crate) fn validate_name(bytes:&[u8])->Result<(),Error> {
    if bytes.is_empty()||bytes.len()>255||bytes==b"."||bytes==b".."||bytes.iter().any(|&b|b==0||b==b'/'){return Err(Error::Unsupported);}
    Ok(())
}
fn name(bytes:&[u8])->Result<Vec<u8>,Error> {
    validate_name(bytes)?;
    let mut out=Vec::new();out.try_reserve_exact(bytes.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;out.extend_from_slice(bytes);Ok(out)
}
impl<D:BlockDevice> Change<D> {
    /// The caller owns namespace permission checks. This initial operation admits
    /// a clean volume, a linear directory of at most 64 blocks, and a regular
    /// or symlink source inode. Existing destinations and unsupported layouts fail closed.
    pub fn start(device:D,directory:u32,old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        Self::between(device,directory,old,directory,new,seconds,ns)
    }
    pub fn between(device:D,source:u32,old:&[u8],destination:u32,new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        if seconds>0x7fffffff||ns>=1_000_000_000||device.geometry().read_only||!device.supports_flush(){return Err(Error::Unsupported);}
        validate_name(old)?;validate_name(new)?;
        Self::with_reader(InspectFile::directory(device,source)?,[source,destination],old,new,seconds,ns)
    }
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        Self::with_reader(InspectFile::admitted_directory(device,ranges,parents[0])?,parents,old,new,seconds,ns)
    }
    fn owned(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32,journal:super::JournalLease)->Result<Self,Error>{
        let reader=InspectFile::owned_directory(device,ranges,parents[0],&journal)?;
        let mut change=Self::with_reader(reader,parents,old,new,seconds,ns)?;change.journal=Some(journal);Ok(change)
    }
    fn owned_with_parent(device:D,ranges:ReservedRanges,parent:Inode,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32,journal:super::JournalLease)->Result<Self,Error>{
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let view=crate::recovery::inspection_view(&journal.superblock,capacity)?;
        let reader=InspectFile::from_inode(device,ranges,parent,view)?;
        let mut change=Self::with_reader(reader,parents,old,new,seconds,ns)?;change.journal=Some(journal);Ok(change)
    }
    fn commit_owned(&mut self,device:D)->Result<(),Error>{
        let journal=self.journal.as_ref().ok_or(Error::State)?;
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let view=crate::recovery::inspection_view(&journal.superblock,capacity)?;
        for (index,inode) in self.metadata.iter().enumerate(){
            if self.orphaned&&index+1==self.metadata.len(){continue}
            let page=self.pages.iter_mut().find(|p|p.block==inode.disk_block).ok_or(Error::State)?;
            let raw=&mut page.bytes[inode.disk_offset..inode.disk_offset+256];
            // SAFETY: private checked superblock/inode buffers, no retained pointers.
            let moving=self.kind.renames()&&self.parents[0]!=self.parents[1]&&self.metadata.last().is_some_and(|i|i.mode&0xf000==0x4000);
            let result=status(unsafe{if moving&&index+1<self.metadata.len(){
                let change=if index==0{aluminos_ext4_directory_parent_remove}else{aluminos_ext4_directory_parent};
                change(view.as_ptr().cast(),view.len(),capacity,inode.number,raw.as_mut_ptr().cast(),raw.len(),self.seconds,self.ns)
            }else if (!self.kind.renames()||self.victim.is_some())&&index+1==self.metadata.len(){
                aluminos_ext4_inode_links_change(view.as_ptr().cast(),view.len(),capacity,inode.number,raw.as_mut_ptr().cast(),raw.len(),self.seconds,self.ns,if self.kind==Kind::Link{1}else{-1})
            }else{
                aluminos_ext4_namespace_touch(view.as_ptr().cast(),view.len(),capacity,inode.number,raw.as_mut_ptr().cast(),raw.len(),self.seconds,self.ns,i32::from(index+1+usize::from(self.victim.is_some())<self.metadata.len()))
            }});
            if let Err(error)=result{
                if matches!(error,Error::Unsupported|Error::TooManyLinks){self.state=State::Rejected(device);}
                return Err(error)
            }
        }
        if self.orphaned{
            let inode=self.metadata.last().ok_or(Error::State)?;
            let pi=self.pages.iter().position(|p|p.block==0).ok_or(Error::State)?;
            let ii=self.pages.iter().position(|p|p.block==inode.disk_block).ok_or(Error::State)?;
            if pi==ii||self.pages[pi].bytes[1024..2048]!=journal.superblock{return Err(Error::Corrupt)}
            let pages=self.pages.as_mut_ptr();
            // SAFETY: separate owned pages, checked lengths, no retained pointers.
            status(unsafe{aluminos_ext4_orphan_add((&mut (*pages.add(pi)).bytes)[1024..2048].as_mut_ptr().cast(),1024,capacity,inode.number,(&mut (*pages.add(ii)).bytes)[inode.disk_offset..inode.disk_offset+256].as_mut_ptr().cast(),256,self.seconds,self.ns)})?;
        }
        let journal=self.journal.take().ok_or(Error::State)?;
        let commit=if self.orphan_reclaim_pending.is_some() {
            journal.bind(device).commit_durable(&self.pages,self.seconds,self.ns)?
        } else {
            journal.bind(device).commit(&self.pages,self.seconds,self.ns)?
        };
        self.state=State::Commit(commit);self.pages=Vec::new();Ok(())
    }
    fn with_reader(reader:InspectFile<D>,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error> {
        let old=name(old)?;let new=name(new)?;
        let pages=Vec::new();
        let mut metadata=Vec::new();metadata.try_reserve_exact(4).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(Self{victim:None,destination:None,moved:None,dotdot:None,ancestors:Vec::new(),state:State::Open(reader),journal:None,kind:Kind::Rename,open_inodes:Vec::new(),reclaimed:false,retain:None,orphaned:false,allow_orphan_fallback:false,orphan_reclaim_pending:None,parents,destination_scan:false,destination_start:0,metadata,old,new,pages,source:None,inodes:0,seconds,ns,ranges:None})
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();if !matches!(self.state,State::Rejected(_))&&(result.is_err()||matches!(result,Ok(Some(_)))){self.state=State::Terminal;}result
    }
    // The last staged inode is the actual unlink target or rename victim.
    fn last_unlinked(&self) -> Option<(u32, u32)> {
        if !self.reclaimed && !self.orphaned { return None; }
        let inode = self.metadata.last()?;
        (inode.mode & 0xf000 == 0x8000).then_some((inode.number, inode.metadata().generation))
    }
    pub(crate) fn target(&self)->Result<u32,Error>{self.source.map(|(_,number)|number).ok_or(Error::State)}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error> {
        let (State::Rejected(device)|State::Noop(device))=self.state else{return Err(Error::State);};
        Ok((device,self.ranges.ok_or(Error::State)?))
    }
    fn walk(&mut self,device:D,number:u32)->Result<(),Error>{
        if number==self.moved.as_ref().ok_or(Error::State)?.number{self.state=State::Rejected(device);return Err(Error::Unsupported)}
        if number==2{self.state=State::Validated(device,self.moved.take().ok_or(Error::State)?);return Ok(())}
        if self.ancestors.contains(&number){return Err(Error::Corrupt)}
        if self.ancestors.len()==2048{self.state=State::Rejected(device);return Err(Error::Unsupported)}
        self.ancestors.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.ancestors.push(number);
        let ranges=self.ranges.take().ok_or(Error::State)?;
        let reader=if let Some(j)=&self.journal{InspectFile::owned_directory(device,ranges,number,j)?}else{InspectFile::admitted_directory(device,ranges,number)?};
        self.state=State::Walk(crate::InspectDirectory::with_reader(reader,b"..")?);Ok(())
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        match core::mem::replace(&mut self.state,State::Terminal) {
            State::Open(mut open)=>{
                if let Some(handle)=open.poll_open_kind(true)? {
                    self.inodes=u32::from_le_bytes(open.superblock[..4].try_into().unwrap());
                    let mut reader=handle.reader;
                    if reader.inode.size>64*4096||reader.inode.flags&0x1000!=0{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::Unsupported);}
                    // Reserve for the admitted directory size, not the maximum
                    // supported size. Three extra pages cover distinct inode tables.
                    self.pages.try_reserve_exact((reader.inode.size/4096) as usize+3).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    reader.full_blocks=true;self.state=State::Scan(reader);
                }else{self.state=State::Open(open);}
            },
            State::Scan(mut reader)=>match reader.poll()? {
                None=>self.state=State::Scan(reader),
                Some(FileEvent::Chunk{bytes,..})=>{
                    let physical=reader.last_data.ok_or(Error::Corrupt)?;
                    if bytes.len()!=4096||self.pages.iter().any(|p|p.block==physical){return Err(Error::Corrupt);}
                    for (old,name) in [(true,&self.old),(false,&self.new)] {
                        if self.kind.removes()&&!old{continue;}
                        if self.parents[0]!=self.parents[1]&&old==self.destination_scan{continue;}
                        let mut number=0;
                        // SAFETY: exact live owned page/name and exclusive scalar output.
                        let rc=unsafe{aluminos_ext4_directory_find(bytes.as_ptr().cast(),4096,reader.inode.seed,self.inodes,reader.inode.flags,name.as_ptr().cast(),name.len(),&mut number)};
                        if rc==0 {
                            if !old{
                                if self.kind!=Kind::Replace{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::Exists);}
                                if number==reader.ranges.journal||self.destination.replace((self.pages.len(),number)).is_some(){return Err(Error::Corrupt)}
                                continue;
                            }
                            if number==reader.ranges.journal||self.source.replace((self.pages.len(),number)).is_some(){return Err(Error::Corrupt);}
                        }else if rc!=-2{status(rc)?;}
                    }
                    self.pages.push(JournalBlock{block:physical,bytes:bytes[..].try_into().unwrap()});self.state=State::Scan(reader);
                },
                Some(FileEvent::End)=>{
                    let Some((_,number))=self.source else{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::NotFound);};
                    self.metadata.push(reader.inode);
                    if self.parents[0]!=self.parents[1]&&!self.destination_scan {
                        self.destination_scan=true;self.destination_start=self.pages.len();
                        self.state=State::Open(if let Some(journal)=&self.journal{InspectFile::owned_directory(reader.device,reader.ranges,self.parents[1],journal)?}else{InspectFile::admitted_directory(reader.device,reader.ranges,self.parents[1])?});
                    }else{
                        self.ranges=Some(reader.ranges);self.state=State::Target(if let Some(journal)=&self.journal{ReadInode::start_owned(reader.device,number,&journal.superblock,false)?}else{ReadInode::start(reader.device,number)?});
                    }
                },
            },
            State::Target(mut open)=>{
                if let Some(target)=open.poll()? {
                    if target.mode&0xf000==0xa000{
                        let (s,capacity)=open.metadata();let mut physical=0;
                        let rc=unsafe{aluminos_ext4_symlink_view(s.as_ptr().cast(),s.len(),capacity,target.number,target.raw.as_ptr().cast(),256,super::valid,(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast(),&mut physical)};
                        if rc==-95{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}status(rc)?;
                    }
                    if let Some((_,number))=self.destination{
                        // Directory replacement requires its own emptiness/link protocol.
                        // POSIX: identical names and two hardlinks to one inode
                        // succeed without touching timestamps, links or the journal.
                        if target.number==number{self.state=State::Noop(open.into_device());return Ok(None)}
                        if target.mode&0xf000==0x4000{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}
                        let device=open.into_device();
                        self.state=State::Victim(if let Some(journal)=&self.journal{ReadInode::start_owned(device,number,&journal.superblock,false)?}else{ReadInode::start(device,number)?},target);
                    }else if self.kind==Kind::Rmdir{
                        if target.mode&0xf000!=0x4000||target.number==2||target.flags&0x80000==0||target.flags&(0x1000|0x800|0x40000000|0x10000000)!=0||u16::from_le_bytes(target.root[6..8].try_into().unwrap())>5||self.open_inodes.contains(&target.number){self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}
                        let (device,superblock)=open.into_parts();self.state=State::EmptyOpen(InspectFile::from_inode(device,self.ranges.take().ok_or(Error::State)?,target,superblock)?);
                    }else if self.kind.renames()&&target.mode&0xf000==0x4000{
                        if target.number==2||target.number==self.parents[1]||target.flags&0x80000==0||target.flags&(0x1000|0x800|0x40000000|0x10000000)!=0{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}
                        if self.parents[0]==self.parents[1]{self.state=State::Validated(open.into_device(),target);}
                        else{let (device,superblock)=open.into_parts();self.state=State::DirectoryOpen(InspectFile::from_inode(device,self.ranges.take().ok_or(Error::State)?,target,superblock)?);}
                    }else{self.state=State::Validated(open.into_device(),target);}
                }else{self.state=State::Target(open);}
            },
            State::Victim(mut open,target)=>{
                if let Some(victim)=open.poll()?{
                    if !matches!(victim.mode&0xf000,0x8000|0xa000){self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}
                    if victim.mode&0xf000==0xa000{
                        let (s,capacity)=open.metadata();let mut physical=0;
                        // SAFETY: validated owned buffers and a live reserved-range view.
                        let rc=unsafe{aluminos_ext4_symlink_view(s.as_ptr().cast(),s.len(),capacity,victim.number,victim.raw.as_ptr().cast(),256,super::valid,(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast(),&mut physical)};
                        if rc==-95{self.state=State::Rejected(open.into_device());return Err(Error::Unsupported)}status(rc)?;
                    }
                    self.victim=Some(victim);self.state=State::Validated(open.into_device(),target);
                }else{self.state=State::Victim(open,target);}
            },
            State::DirectoryOpen(mut open)=>{
                if let Some(handle)=open.poll_open_kind(true)?{let mut reader=handle.reader;reader.full_blocks=true;self.state=State::DirectoryRead(reader);}
                else{self.state=State::DirectoryOpen(open);}
            },
            State::DirectoryRead(mut reader)=>match reader.poll()?{
                None=>self.state=State::DirectoryRead(reader),
                Some(FileEvent::Chunk{offset:0,bytes})=>{
                    let mut bytes=bytes.into_vec().map_err(Error::Io)?;
                    let physical=reader.last_data.ok_or(Error::Corrupt)?;
                    if bytes.len()!=4096||self.pages.iter().any(|p|p.block==physical)||self.metadata.iter().any(|i|i.disk_block==physical){return Err(Error::Corrupt)}
                    status(unsafe{aluminos_ext4_directory_reparent(bytes.as_mut_ptr().cast(),bytes.len(),reader.inode.seed,self.inodes,reader.inode.flags,reader.inode.number,self.parents[0],self.parents[1])})?;
                    self.dotdot=Some(JournalBlock{block:physical,bytes:bytes[..].try_into().unwrap()});self.moved=Some(reader.inode);self.ranges=Some(reader.ranges);
                    self.walk(reader.device,self.parents[1])?;
                },
                Some(_)=>return Err(Error::Corrupt),
            },
            State::Walk(mut lookup)=>{
                if let Some(parent)=lookup.poll()?{
                    let (device,ranges)=lookup.into_admitted()?;self.ranges=Some(ranges);self.walk(device,parent)?;
                }else{self.state=State::Walk(lookup);}
            },
            State::EmptyOpen(mut open)=>{
                if let Some(handle)=open.poll_open_kind(true)?{
                    let mut reader=handle.reader;if reader.inode.size>64*4096{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::Unsupported)}reader.full_blocks=true;self.state=State::EmptyScan(reader);
                }else{self.state=State::EmptyOpen(open);}
            },
            State::EmptyScan(mut reader)=>match reader.poll()?{
                None=>self.state=State::EmptyScan(reader),
                Some(FileEvent::Chunk{offset,bytes})=>{
                    let rc=unsafe{aluminos_ext4_directory_is_empty(bytes.as_ptr().cast(),bytes.len(),reader.inode.seed,self.inodes,reader.inode.flags,reader.inode.number,self.parents[0],i32::from(offset==0))};
                    if rc==-39{self.ranges=Some(reader.ranges);self.state=State::Rejected(reader.device);return Err(Error::NotEmpty)}status(rc)?;self.state=State::EmptyScan(reader);
                },
                Some(FileEvent::End)=>{self.ranges=Some(reader.ranges);self.state=State::Validated(reader.device,reader.inode);},
            },
            State::Validated(device,target)=>{
                if self.kind!=Kind::Rmdir&&!(matches!(target.mode&0xf000,0x8000|0xa000)||self.kind.renames()&&target.mode&0xf000==0x4000){self.state=State::Rejected(device);return Err(Error::Unsupported)}
                    let removed=self.victim.as_ref().unwrap_or(&target);
                    let last=self.kind==Kind::Rmdir||(self.kind.removes()||self.victim.is_some())&&u16::from_le_bytes(removed.raw[26..28].try_into().unwrap())==1;
                    if self.kind==Kind::Rmdir&&u16::from_le_bytes(removed.raw[26..28].try_into().unwrap())!=2{return Err(Error::Corrupt)}
                    if last&&self.open_inodes.contains(&removed.number){self.retain=Some(removed.number);}
                    if self.retain.is_some_and(|number|number!=removed.number||!last){self.state=State::Rejected(device);return Err(Error::Unsupported)}
                    self.orphaned=last&&self.retain==Some(removed.number);
                    if self.orphaned&&self.seconds<=u64::from(self.inodes){self.state=State::Rejected(device);return Err(Error::Unsupported)}
                    if last&&(self.seconds==0||removed.raw[104..108]!=[0;4]||removed.raw[118..120]!=[0;2]){self.state=State::Rejected(device);return Err(Error::Unsupported);}
                    self.reclaimed=last&&!self.orphaned;
                    let source=self.source.ok_or(Error::State)?.0;
                    let apply=|page:&mut JournalBlock,parent:&Inode,name:&[u8],insert:i32|unsafe{
                        // SAFETY: privately staged page, live name, scalar validated inode identity.
                        aluminos_ext4_directory_change(page.bytes.as_mut_ptr().cast(),4096,parent.seed,self.inodes,parent.flags,name.as_ptr().cast(),name.len(),target.number,target.mode,insert)
                    };
                    if let Some((index,_))=self.destination{
                        let victim=self.victim.as_ref().ok_or(Error::State)?;let parent=self.metadata.last().ok_or(Error::State)?;
                        // SAFETY: exclusive staged directory page and validated victim/name.
                        status(unsafe{aluminos_ext4_directory_change(self.pages[index].bytes.as_mut_ptr().cast(),4096,parent.seed,self.inodes,parent.flags,self.new.as_ptr().cast(),self.new.len(),victim.number,victim.mode,0)})?;
                    }
                    if self.kind!=Kind::Link{status(apply(&mut self.pages[source],&self.metadata[0],&self.old,0))?;}
                    let mut destination=if self.kind.removes(){Some(source)}else{None};let parent=self.metadata.last().ok_or(Error::State)?;
                    if !self.kind.removes() {for (index,page) in self.pages.iter_mut().enumerate().skip(self.destination_start) {
                        let rc=apply(page,parent,&self.new,1);
                        if rc==0{destination=Some(index);break;}if rc!=-28{status(rc)?;}
                    }}
                    let Some(destination)=destination else{self.state=State::Rejected(device);return Err(Error::Unsupported);};
                    let mut index=0;self.pages.retain(|_|{let keep=(self.kind!=Kind::Link&&index==source)||index==destination||self.destination.is_some_and(|(i,_)|i==index);index+=1;keep});
                    if self.kind==Kind::Link&&self.parents[0]!=self.parents[1]{self.metadata.remove(0);}
                    if let Some(page)=self.dotdot.take(){self.pages.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.pages.push(page);}
                    self.metadata.push(target);if let Some(victim)=&self.victim{self.metadata.push(victim.clone());}
                    if self.metadata.iter().any(|inode|self.pages.iter().any(|p|p.block==inode.disk_block)){return Err(Error::Corrupt);}
                    let mut device=device;device.try_read(self.metadata[0].disk_block*8,8).map_err(Error::Io)?;
                    self.state=State::Inodes(device,0);
            },
            State::Inodes(mut device,index)=>{
                let inode=&self.metadata[index];
                if let Some(done)=device.poll().map_err(Error::Io)? {
                    let Completion::Read{sector,data}=done else{return Err(Error::Corrupt);};
                    if sector!=inode.disk_block*8||data.len()!=4096||self.pages.iter().any(|p|p.block==inode.disk_block){return Err(Error::Corrupt);}
                    // Several modified inodes may share a table page. Validate
                    // all snapshots before journaling that physical page once.
                    for check in &self.metadata {if check.disk_block==inode.disk_block&&data[check.disk_offset..check.disk_offset+256]!=check.raw{return Err(Error::Corrupt);}}
                    self.pages.push(JournalBlock{block:inode.disk_block,bytes:data[..].try_into().unwrap()});
                    if let Some(next)=(index+1..self.metadata.len()).find(|&i|!self.pages.iter().any(|p|p.block==self.metadata[i].disk_block)) {
                        device.try_read(self.metadata[next].disk_block*8,8).map_err(Error::Io)?;self.state=State::Inodes(device,next);
                    }else if self.reclaimed {
                        let target=self.metadata.last().ok_or(Error::State)?.clone();let parent=self.metadata[0].clone();
                        let mut op=crate::Truncate::reclaim(device,target,self.ranges.take().ok_or(Error::State)?,core::mem::take(&mut self.pages),parent,self.seconds,self.ns)?;
                        if self.victim.is_some(){
                            let mid_len=self.metadata.len().saturating_sub(2);
                            let mut extra=Vec::new();
                            extra.try_reserve_exact(mid_len).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                            for inode in &self.metadata[1..self.metadata.len()-1] { extra.push(inode.clone()); }
                            op=op.namespace_inodes(extra);
                        }
                        self.state=State::Reclaim(if let Some(journal)=self.journal.take(){op.with_journal(journal,false)}else{op});
                    }else if self.orphaned {device.try_read(0,8).map_err(Error::Io)?;self.state=State::Primary(device);}
                    else if self.journal.is_some(){self.commit_owned(device)?;}else{self.state=State::Journal(OpenJournal::for_mount(device,self.ranges.as_ref().ok_or(Error::State)?.hooks)?);}
                }else{self.state=State::Inodes(device,index);}
            },
            State::Primary(mut device)=>{
                if let Some(done)=device.poll().map_err(Error::Io)?{
                    let Completion::Read{sector:0,data}=done else{return Err(Error::Corrupt)};
                    if data.len()!=4096||self.pages.iter().any(|p|p.block==0){return Err(Error::Corrupt)}
                    self.pages.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                    self.pages.push(JournalBlock{block:0,bytes:data[..].try_into().unwrap()});if self.journal.is_some(){self.commit_owned(device)?}else{self.state=State::Journal(OpenJournal::for_mount(device,self.ranges.as_ref().ok_or(Error::State)?.hooks)?);}
                }else{self.state=State::Primary(device)}
            },
            State::Journal(mut open)=>{
                if let Some(writer)=open.poll()? {
                    for (index,inode) in self.metadata.iter().enumerate() {
                        if self.orphaned&&index+1==self.metadata.len(){continue;}
                        let page=self.pages.iter_mut().find(|p|p.block==inode.disk_block).ok_or(Error::State)?;
                        let raw=&mut page.bytes[inode.disk_offset..inode.disk_offset+256];
                        let moving=self.kind.renames()&&self.parents[0]!=self.parents[1]&&self.metadata.last().is_some_and(|i|i.mode&0xf000==0x4000);
                        let result=if moving&&index+1<self.metadata.len(){writer.move_directory_parent(inode,raw,self.seconds,self.ns,index!=0)}else if (!self.kind.renames()||self.victim.is_some())&&index+1==self.metadata.len(){writer.change_links(inode,raw,self.seconds,self.ns,if self.kind==Kind::Link{1}else{-1})}
                            else{writer.touch_namespace(inode,raw,self.seconds,self.ns,index+1+usize::from(self.victim.is_some())<self.metadata.len())};
                        if let Err(error)=result {
                            if matches!(error,Error::Unsupported|Error::TooManyLinks) {
                                let (device,ranges)=writer.into_unmodified();self.ranges=Some(ranges);self.state=State::Rejected(device);
                            }
                            return Err(error);
                        }
                    }
                    let commit=if self.orphaned{
                        let inode=self.metadata.last().ok_or(Error::State)?;
                        let pi=self.pages.iter().position(|p|p.block==0).ok_or(Error::State)?;
                        let ii=self.pages.iter().position(|p|p.block==inode.disk_block).ok_or(Error::State)?;
                        if pi==ii{return Err(Error::Corrupt)}
                        // Distinct private pages, no allocation during the call.
                        let pages=self.pages.as_mut_ptr();unsafe{writer.orphan_inode((&mut (*pages.add(pi)).bytes)[1024..2048].as_mut(),inode,(&mut (*pages.add(ii)).bytes)[inode.disk_offset..inode.disk_offset+256].as_mut(),self.seconds,self.ns)?;}
                        writer.commit_orphan(&self.pages,self.seconds,self.ns)?
                    }else{writer.commit(&self.pages,self.seconds,self.ns)?};
                    self.state=State::Commit(commit);self.pages=Vec::new();
                }else{self.state=State::Journal(open);}
            },
            State::Reclaim(mut op)=>match op.poll(){
                Ok(None)=>self.state=State::Reclaim(op),
                Ok(Some(done))=>return Ok(Some(done)),
                Err(error)=>{
                    let journal=op.take_journal();
                    let exceeded=op.exceeded_single_tx();
                    if let Ok((device,ranges,ns_pages))=op.into_reclaim_unmodified(){
                        self.journal=journal;self.ranges=Some(ranges);
                        if exceeded&&self.allow_orphan_fallback&&self.seconds>u64::from(self.inodes)&&self.metadata.last().is_some_and(|i|i.mode&0xf000==0x8000){
                            self.pages=ns_pages;
                            self.reclaimed=false;
                            self.orphaned=true;
                            self.orphan_reclaim_pending=self.metadata.last().map(|i|i.number);
                            let mut device=device;
                            device.try_read(0,8).map_err(Error::Io)?;
                            self.state=State::Primary(device);
                            return Ok(None);
                        }
                        self.state=State::Rejected(device);
                    }
                    return Err(error)
                },
            },
            State::Commit(mut op)=>{let result=op.poll()?;if result.is_none(){self.state=State::Commit(op);}return Ok(result);},
            State::Terminal|State::Noop(_)|State::Rejected(_)=>return Err(Error::State),
        }
        Ok(None)
    }
}

/// Journaled regular-file rename; existing destination names are rejected.
pub struct Rename<D:BlockDevice>{change:Change<D>}
impl<D:BlockDevice> Rename<D> {
    /// Allow replacing a distinct regular file or symlink. Open victim inode
    /// identities must be supplied by the exclusive filesystem owner.
    /// Replacing a distinct directory is currently unsupported.
    pub(crate) fn replacing(mut self,open_inodes:Vec<u32>)->Self{self.change.kind=Kind::Replace;self.change.open_inodes=open_inodes;self}
    pub(crate) fn allow_orphan_fallback(mut self)->Self{self.change.allow_orphan_fallback=true;self}
    pub(crate) fn orphan_reclaim_pending(&self)->Option<(u32,u64,u32)>{self.change.orphan_reclaim_pending.map(|n|(n,self.change.seconds,self.change.ns))}
    pub(crate) fn noop(&self)->bool{matches!(self.change.state,State::Noop(_))}
    pub(crate) fn victim(&self)->u32{if self.change.reclaimed{0}else{self.change.victim.as_ref().map_or(0,|i|i.number)}}
    pub(crate) fn last_unlinked(&self) -> Option<(u32, u32)> {
        self.change.last_unlinked()
    }
    pub(crate) fn victim_inode(&self)->u32{self.change.victim.as_ref().map_or(0,|i|i.number)}
    pub(crate) fn freed_blocks(&self)->bool{self.change.reclaimed}
    pub(crate) fn retained(&self)->Option<(u32,u64,u32)>{if self.change.orphaned{self.change.retain.map(|n|(n,self.change.seconds,self.change.ns))}else{None}}

    pub(crate) fn owned(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32,journal:super::JournalLease)->Result<Self,Error>{
        let mut change=Change::owned(device,ranges,parents,old,new,seconds,ns,journal)?;change.kind=Kind::Rename;Ok(Self{change})
    }
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.change.journal.take()}

    pub fn start(device:D,directory:u32,old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{Ok(Self{change:Change::start(device,directory,old,new,seconds,ns)?})}
    pub fn between(device:D,source:u32,old:&[u8],destination:u32,new:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{Ok(Self{change:Change::between(device,source,old,destination,new,seconds,ns)?})}
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{Ok(Self{change:Change::admitted(device,ranges,parents,old,new,seconds,ns)?})}
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error>{self.change.poll()}
    pub(crate) fn target(&self)->Result<u32,Error>{self.change.target()}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error>{self.change.into_unmodified()}
}
/// Journaled hardlink: publish a new name and increment the same regular inode's
/// link count atomically. Directory links and existing names are rejected.
pub struct Link<D:BlockDevice>{change:Change<D>}
impl<D:BlockDevice> Link<D> {
    pub(crate) fn owned(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32,journal:super::JournalLease)->Result<Self,Error>{
        let mut change=Change::owned(device,ranges,parents,old,new,seconds,ns,journal)?;change.kind=Kind::Link;Ok(Self{change})
    }
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.change.journal.take()}

    pub fn between(device:D,source:u32,old:&[u8],destination:u32,new:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{let mut change=Change::between(device,source,old,destination,new,seconds,ns)?;change.kind=Kind::Link;Ok(Self{change})}
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,parents:[u32;2],old:&[u8],new:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{let mut change=Change::admitted(device,ranges,parents,old,new,seconds,ns)?;change.kind=Kind::Link;Ok(Self{change})}
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error>{self.change.poll()}
    pub(crate) fn target(&self)->Result<u32,Error>{self.change.target()}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error>{self.change.into_unmodified()}
}

/// Journaled removal of a regular-file name, reclaiming the last-linked inode
/// in the same transaction when no open handles remain. A retained last link
/// instead publishes an orphan; its owner must keep the volume dirty.
pub struct Unlink<D:BlockDevice>{change:Change<D>}
impl<D:BlockDevice> Unlink<D> {
    pub(crate) fn directory(mut self)->Self{self.change.kind=Kind::Rmdir;self}
    pub(crate) fn allow_orphan_fallback(mut self)->Self{self.change.allow_orphan_fallback=true;self}
    pub(crate) fn orphan_reclaim_pending(&self)->Option<(u32,u64,u32)>{self.change.orphan_reclaim_pending.map(|n|(n,self.change.seconds,self.change.ns))}

    pub(crate) fn owned_with_parent(device:D,ranges:ReservedRanges,parent:Inode,name:&[u8],seconds:u64,ns:u32,open_inodes:Vec<u32>,journal:super::JournalLease)->Result<Self,Error>{
        let directory=parent.number;
        let mut change=Change::owned_with_parent(device,ranges,parent,[directory,directory],name,name,seconds,ns,journal)?;change.kind=Kind::Unlink;change.open_inodes=open_inodes;Ok(Self{change})
    }
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.change.journal.take()}

    /// Unlink a known last-linked inode while retaining its data in the orphan
    /// chain. The caller must keep the live inode capability and finalize with
    /// keep_dirty; ordinary clean finalization remains forbidden. This low-level
    /// transaction does not itself implement session handle lifetime.
    pub fn retaining(device:D,directory:u32,name:&[u8],number:u32,seconds:u64,ns:u32)->Result<Self,Error>{
        let mut change=Change::between(device,directory,name,directory,name,seconds,ns)?;
        change.kind=Kind::Unlink;change.retain=Some(number);Ok(Self{change})
    }
    pub fn start(device:D,directory:u32,name:&[u8],seconds:u64,ns:u32)->Result<Self,Error>{let mut change=Change::between(device,directory,name,directory,name,seconds,ns)?;change.kind=Kind::Unlink;Ok(Self{change})}
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,directory:u32,name:&[u8],seconds:u64,ns:u32,open_inodes:Vec<u32>)->Result<Self,Error>{let mut change=Change::admitted(device,ranges,[directory,directory],name,name,seconds,ns)?;change.kind=Kind::Unlink;change.open_inodes=open_inodes;Ok(Self{change})}
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error>{self.change.poll()}
    pub(crate) fn retained(&self)->Option<(u32,u64,u32)>{if self.change.orphaned{self.change.retain.map(|n|(n,self.change.seconds,self.change.ns))}else{None}}
    pub(crate) fn target(&self)->Result<u32,Error>{if self.change.reclaimed{Ok(0)}else{self.change.target()}}
    pub(crate) fn last_unlinked(&self) -> Option<(u32, u32)> {
        self.change.last_unlinked()
    }
    pub(crate) fn removed_inode(&self)->Option<u32>{self.change.source.map(|(_,number)|number)}
    pub(crate) fn into_unmodified(self)->Result<(D,ReservedRanges),Error>{self.change.into_unmodified()}
}
