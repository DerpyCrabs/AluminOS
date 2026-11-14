//! Exclusive, bounded full-data-journal resize. No home write precedes commit.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
use aluminos_block::{BlockDevice,Completion};
use super::{ReadHandle,valid,aluminos_ext4_extent_step,aluminos_ext4_extent_limit};
use crate::{Error,Inode,ReservedRanges,OpenJournal,Commit,Committed,status};
use crate::journal::JournalBlock;
unsafe extern "C" {
    fn aluminos_ext4_inode_grow(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,root:*const c_void,size:u64,allocated:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_orphan_grow(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,root:*const c_void,size:u64,allocated:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_directory_shrink(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,root:*const c_void,size:u64,released:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_directory_parent_remove(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_symlink_view(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*const c_void,rlen:usize,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,physical:*mut u64)->c_int;
    fn aluminos_ext4_symlink_retire(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,released:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_recovery_update(actual:*const c_void,staged:*const c_void,capacity:u64,out:*mut c_void)->c_int;
    fn aluminos_ext4_orphan_shrink(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,root:*const c_void,size:u64,released:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_orphan_retire(s:*mut c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,previous:u32,p:*mut c_void,plen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_extent_trim_last(p:*mut c_void,n:usize,parent:u32,limit:u64,seed:u32,keep:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_extent_drop_last_index(p:*mut c_void,n:usize,depth:u32,parent:u32,limit:u64,seed:u32,child:u64,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_reset_root(p:*mut c_void,n:usize)->c_int;
    fn aluminos_ext4_inode_group(s:*const c_void,n:usize,capacity:u64,number:u32,desc:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_retire(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32)->c_int;
    fn aluminos_ext4_inode_release(s:*mut c_void,n:usize,capacity:u64,number:u32,desc:*mut c_void,dlen:usize,bitmap:*mut c_void,blen:usize,raw:*const c_void,rlen:usize)->c_int;
    fn aluminos_ext4_namespace_touch(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,sec:u64,ns:u32,directory:c_int)->c_int;
    fn aluminos_ext4_layout(s:*const c_void,n:usize,capacity:u64,out:*mut u64)->c_int;
    fn aluminos_ext4_group_zones(s:*const c_void,n:usize,capacity:u64,group:u32,desc:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_change(s:*mut c_void,n:usize,capacity:u64,group:u32,desc:*mut c_void,dlen:usize,b:*mut c_void,blen:usize,first:u32,count:u32,allocate:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_inode_shrink(s:*const c_void,n:usize,capacity:u64,number:u32,raw:*mut c_void,rlen:usize,root:*const c_void,size:u64,released:u32,sec:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
}
struct Node {block:Option<u64>,up:usize,depth:u32,key:u32,limit:u64,data:Vec<u8>,changed:bool}
pub struct Truncate<D:BlockDevice> {
    device:Option<D>,inode:Inode,ranges:ReservedRanges,size:u64,sec:u64,ns:u32,capacity:u64,
    nodes:Vec<Node>,cursor:usize,stage:u8,expected:u64,blocks:Vec<JournalBlock>,
    allocations:Vec<(u64,u32)>,free:Vec<(u64,u32)>,next:usize,released:u32,tail:Option<u64>,
    namespace_inodes:Vec<Inode>,namespace:Option<(Vec<JournalBlock>,Inode)>,orphan:Option<Vec<u8>>,predecessor:Option<Inode>,journal:Option<(super::JournalLease,bool)>,
    open:Option<OpenJournal<D>>,commit:Option<Commit<D>>,
}
fn push<T>(v:&mut Vec<T>,value:T)->Result<(),Error>{v.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;v.push(value);Ok(())}
fn copy(data:&[u8])->Result<Vec<u8>,Error>{let mut v=Vec::new();v.try_reserve_exact(data.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;v.extend_from_slice(data);Ok(v)}
fn u16at(p:&[u8],i:usize)->u16{u16::from_le_bytes(p[i..i+2].try_into().unwrap())}
fn u32at(p:&[u8],i:usize)->u32{u32::from_le_bytes(p[i..i+4].try_into().unwrap())}
impl<D:BlockDevice> ReadHandle<D> {
    /// Resize through one transaction; extension preserves allocation and zeros
    /// the old partial EOF block. Preallocation past EOF is not admitted. At most 64 tree nodes and 64 changed
    /// home pages; larger operations need a future resumable orphan protocol.
    /// No write is submitted when these preparation limits are exceeded.
    pub fn truncate(self,size:u64,sec:u64,ns:u32)->Result<Truncate<D>,Error>{
        if self.failed||self.request.is_some()||self.reader.pending.is_some(){return Err(Error::State);}
        if size>u64::from(u32::MAX)*4096||sec>0x7fffffff||ns>=1_000_000_000||self.reader.inode.mode&0xf000!=0x8000{return Err(Error::Unsupported);}
        let r=self.reader;if r.device.geometry().read_only||!r.device.supports_flush(){return Err(Error::Unsupported);}
        Truncate::new(r.device,r.inode,r.ranges,size,sec,ns)
    }
}
impl<D:BlockDevice> Truncate<D> {
    pub(crate) fn with_journal(mut self,journal:super::JournalLease,orphan:bool)->Self{self.journal=Some((journal,orphan));self}
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.journal.take().map(|(j,_)|j)}

    fn new(device:D,inode:Inode,ranges:ReservedRanges,size:u64,sec:u64,ns:u32)->Result<Self,Error>{
        if inode.raw[104..108]!=[0;4]||inode.raw[118..120]!=[0;2]{return Err(Error::Unsupported);}
        let depth=u32::from(u16at(&inode.root,6));
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let mut nodes=Vec::new();if inode.mode&0xf000!=0xa000{push(&mut nodes,Node{block:None,up:0,depth,key:0,limit:1u64<<32,data:copy(&inode.root)?,changed:false})?;}
        Ok(Truncate{device:Some(device),inode,ranges,size,sec,ns,capacity,nodes,cursor:0,stage:0,expected:0,blocks:Vec::new(),allocations:Vec::new(),free:Vec::new(),next:0,released:0,tail:None,namespace_inodes:Vec::new(),namespace:None,orphan:None,predecessor:None,journal:None,open:None,commit:None})
    }
    pub(super) fn namespace_inodes(mut self,inodes:Vec<Inode>)->Self{self.namespace_inodes=inodes;self}
    pub(super) fn reclaim(device:D,inode:Inode,ranges:ReservedRanges,pages:Vec<JournalBlock>,parent:Inode,sec:u64,ns:u32)->Result<Self,Error>{
        let mut op=Self::new(device,inode,ranges,0,sec,ns)?;op.namespace=Some((pages,parent));Ok(op)
    }
    pub(crate) fn orphan(device:D,inode:Inode,ranges:ReservedRanges,predecessor:Option<Inode>,sec:u64,ns:u32)->Result<Self,Error>{
        if sec>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported)}
        let mut op=Self::new(device,inode,ranges,0,sec,ns)?;op.orphan=Some(Vec::new());op.predecessor=predecessor;Ok(op)
    }
    pub(crate) fn poll_orphan(&mut self)->Result<Option<(D,Vec<JournalBlock>)>,Error>{
        if self.orphan.is_none()||self.stage>=254{return Err(Error::State)}
        if let Err(e)=self.step(){self.stage=255;self.device.take();return Err(e)}
        if self.stage==10 {self.stage=255;return Ok(Some((self.device.take().ok_or(Error::State)?,core::mem::take(&mut self.blocks))))}Ok(None)
    }
    fn submit(&mut self,block:u64,stage:u8)->Result<(),Error>{self.device.as_mut().ok_or(Error::State)?.try_read(block*8,8).map_err(Error::Io)?;self.expected=block*8;self.stage=stage;Ok(())}
    fn read(&mut self)->Result<Option<Vec<u8>>,Error>{
        let Some(done)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)? else{return Ok(None)};
        let Completion::Read{sector,data}=done else{return Err(Error::Corrupt)};
        if sector!=self.expected||data.len()!=4096{return Err(Error::Corrupt)}Ok(Some(data.into_vec().map_err(Error::Io)?))
    }
    fn index(&self,block:u64)->Option<usize>{self.blocks.iter().position(|p|p.block==block)}
    fn stage_block(&mut self,block:u64,data:&[u8])->Result<(),Error>{
        if data.len()!=4096||self.index(block).is_some(){return Err(Error::Corrupt)}
        if self.blocks.len()==64{return Err(Error::Unsupported)}
        push(&mut self.blocks,JournalBlock{block,bytes:data.try_into().unwrap()})
    }
    fn inspect(&mut self)->Result<(),Error>{
        let n=&self.nodes[self.cursor];let mut out=[0;3];
        // SAFETY: exact owned slices, synchronous callbacks and no retained pointers.
        let rc=unsafe{aluminos_ext4_extent_step(n.data.as_ptr().cast(),n.data.len(),self.nodes[0].depth,n.depth,n.key,0,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),out.as_mut_ptr())};
        if rc<0{return status(rc)}status(unsafe{aluminos_ext4_extent_limit(n.data.as_ptr().cast(),n.data.len(),n.limit)})?;
        let count=u16at(&n.data,2) as usize;
        for i in 0..count {
            let n=&self.nodes[self.cursor];let at=12+i*12;let logical=u32at(&n.data,at);
            if n.depth!=0 {
                let block=u64::from(u32at(&n.data,at+4))|(u64::from(u16at(&n.data,at+8))<<32);
                if self.nodes.iter().any(|n|n.block==Some(block)){return Err(Error::Corrupt)}
                if self.nodes.len()==64{return Err(Error::Unsupported)}
                let limit=if i+1<count{u64::from(u32at(&n.data,at+12))}else{n.limit};let depth=n.depth-1;
                push(&mut self.nodes,Node{block:Some(block),up:self.cursor,depth,key:logical,limit,data:Vec::new(),changed:false})?;
                push(&mut self.allocations,(block,1))?;
            }else{
                let encoded=u16at(&n.data,at+4);let length=u32::from(if encoded>32768{encoded-32768}else{encoded});
                let block=u64::from(u32at(&n.data,at+8))|(u64::from(u16at(&n.data,at+6))<<32);
                if self.size>self.inode.size&&u64::from(logical)+u64::from(length)>self.inode.size.div_ceil(4096){return Err(Error::Unsupported)}
                let boundary=self.size.min(self.inode.size);
                if boundary%4096!=0&&encoded<=32768&&u64::from(logical)<=boundary/4096&&boundary/4096<u64::from(logical)+u64::from(length){self.tail=Some(block+boundary/4096-u64::from(logical));}
                push(&mut self.allocations,(block,length))?;
            }
        }Ok(())
    }
    fn prepare(&mut self)->Result<(),Error>{
        self.allocations.sort_unstable_by_key(|p|p.0);let mut end=0;let mut total=0u64;
        for &(block,count) in &self.allocations {if block<end||self.blocks.iter().any(|p|p.block>=block&&p.block<block+u64::from(count)){return Err(Error::Corrupt)}end=block+u64::from(count);total+=u64::from(count);}
        let sectors=u64::from(u32at(&self.inode.raw,28))|(u64::from(u16at(&self.inode.raw,116))<<32);
        if total*8!=sectors{return Err(Error::Corrupt)}
        if self.size>self.inode.size{
            self.nodes=Vec::new();self.allocations=Vec::new();return Ok(());
        }
        let keep=u32::try_from(self.size.div_ceil(4096)).map_err(|_|Error::Unsupported)?;
        let owner=(&self.ranges as *const ReservedRanges).cast_mut().cast();
        for i in (0..self.nodes.len()).rev(){
            let n=&mut self.nodes[i];
            if n.depth==0 {loop {
                let mut out=[0;2];let rc=unsafe{aluminos_ext4_extent_trim_last(n.data.as_mut_ptr().cast(),n.data.len(),n.key,n.limit,self.inode.seed,keep,valid,owner,out.as_mut_ptr())};
                if rc<0{return status(rc)}if rc==0{break}n.changed=true;push(&mut self.free,(out[0],out[1] as u32))?;
            }}
            if i!=0&&u16at(&n.data,2)==0 {
                let block=n.block.ok_or(Error::State)?;let up=n.up;push(&mut self.free,(block,1))?;
                let p=&mut self.nodes[up];let rc=unsafe{aluminos_ext4_extent_drop_last_index(p.data.as_mut_ptr().cast(),p.data.len(),p.depth,p.key,p.limit,self.inode.seed,block,valid,owner)};
                if rc<0{return status(rc)}p.changed=true;
            }
        }
        if u16at(&self.nodes[0].data,2)==0{status(unsafe{aluminos_ext4_extent_reset_root(self.nodes[0].data.as_mut_ptr().cast(),60)})?;}
        self.inode.root.copy_from_slice(&self.nodes[0].data);
        for i in 1..self.nodes.len(){if self.nodes[i].changed&&u16at(&self.nodes[i].data,2)!=0 {
            let n=&self.nodes[i];let block=n.block.ok_or(Error::State)?;let data=copy(&n.data)?;self.stage_block(block,&data)?;
        }}
        self.free.sort_unstable_by_key(|p|p.0);self.released=u32::try_from(self.free.iter().map(|p|u64::from(p.1)).sum::<u64>()).map_err(|_|Error::Unsupported)?;
        self.nodes=Vec::new();self.allocations=Vec::new();Ok(())
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error>{
        let result=self.step();
        if self.stage<8&&matches!(result,Err(Error::Unsupported)){self.stage=254;}
        else if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.device.take();self.open.take();self.commit.take();}
        result
    }
    pub(crate) fn into_unmodified(mut self)->Result<(D,ReservedRanges),Self>{if self.stage!=254{return Err(self)}let Some(d)=self.device.take() else{return Err(self)};Ok((d,self.ranges))}
    fn step(&mut self)->Result<Option<Committed<D>>,Error>{
        match self.stage {
            0=>self.submit(0,1)?,
            1=>if let Some(mut data)=self.read()?{
                if let Some((journal,_))=&self.journal{
                    if data[1024..2048]!=journal.superblock{return Err(Error::Corrupt)}
                    let view=crate::recovery::inspection_view(&journal.superblock,self.capacity)?;data[1024..2048].copy_from_slice(&view);
                }
                if self.orphan.is_some(){let actual=copy(&data[1024..2048])?;if self.predecessor.is_none()&&u32at(&actual,232)!=self.inode.number{return Err(Error::Corrupt)}let view=crate::recovery::inspection_view(&actual,self.capacity)?;data[1024..2048].copy_from_slice(&view);self.orphan=Some(actual);}
                let mut layout=[0;3];status(unsafe{aluminos_ext4_layout(data[1024..2048].as_ptr().cast(),1024,self.capacity,layout.as_mut_ptr())})?;self.stage_block(0,&data)?;if let Some((pages,_))=&mut self.namespace{let pages=core::mem::take(pages);for page in pages{self.stage_block(page.block,&page.bytes)?;}}self.stage=2;},
            2=>{if self.inode.mode&0xf000==0xa000{
                if self.namespace.is_none()||self.orphan.is_some()||self.size!=0{return Err(Error::Unsupported)}
                let mut physical=0;status(unsafe{aluminos_ext4_symlink_view(self.blocks[0].bytes[1024..2048].as_ptr().cast(),1024,self.capacity,self.inode.number,self.inode.raw.as_ptr().cast(),256,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),&mut physical)})?;
                if physical!=0{if self.blocks.iter().any(|p|p.block==physical){return Err(Error::Corrupt)}push(&mut self.free,(physical,1))?;self.released=1;}self.stage=4;return Ok(None)
            }if self.cursor==self.nodes.len(){self.prepare()?;self.stage=4;}else if self.nodes[self.cursor].data.is_empty(){self.submit(self.nodes[self.cursor].block.ok_or(Error::State)?,3)?;}else{self.inspect()?;self.cursor+=1;}},
            3=>if let Some(data)=self.read()?{self.nodes[self.cursor].data=data;self.inspect()?;self.cursor+=1;self.stage=2;},
            4=>{
                if self.next==self.free.len(){self.stage=6;return Ok(None)}
                let (block,count)=self.free[self.next];let per=u32at(&self.blocks[0].bytes,1024+32);let group=u32::try_from(block/u64::from(per)).map_err(|_|Error::Corrupt)?;let desc_block=1+u64::from(group)/64;
                let Some(di)=self.index(desc_block)else{self.submit(desc_block,5)?;return Ok(None)};let offset=(group as usize%64)*64;
                let mut zones=[0;8];status(unsafe{aluminos_ext4_group_zones(self.blocks[0].bytes[1024..2048].as_ptr().cast(),1024,self.capacity,group,self.blocks[di].bytes[offset..offset+64].as_ptr().cast(),zones.as_mut_ptr())})?;
                let Some(bi)=self.index(zones[0])else{self.submit(zones[0],5)?;return Ok(None)};
                if di==bi||di==0||bi==0{return Err(Error::Corrupt)}
                let first=(block%u64::from(per))as u32;let take=count.min(per-first);
                // Indices refer to distinct validated physical metadata pages;
                // no Vec mutation occurs while these pointers are borrowed.
                let pages=self.blocks.as_mut_ptr();
                status(unsafe{aluminos_ext4_bitmap_change((&mut (*pages).bytes)[1024..2048].as_mut_ptr().cast(),1024,self.capacity,group,(&mut (*pages.add(di)).bytes)[offset..offset+64].as_mut_ptr().cast(),64,(*pages.add(bi)).bytes.as_mut_ptr().cast(),4096,first,take,0,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                if take==count{self.next+=1}else{self.free[self.next]=(block+u64::from(take),count-take)}
            },
            5=>if let Some(data)=self.read()?{self.stage_block(self.expected/8,&data)?;self.stage=4;},
            6=>{if let Some(block)=self.tail {if self.index(block).is_none(){self.submit(block,7)?;return Ok(None)}}
                if self.index(self.inode.disk_block).is_none(){self.submit(self.inode.disk_block,7)?;return Ok(None)}
                if let Some(previous)=&self.predecessor{
                    if self.index(previous.disk_block).is_none(){self.submit(previous.disk_block,7)?;return Ok(None)}
                    let page=&self.blocks[self.index(previous.disk_block).ok_or(Error::State)?];
                    if page.bytes[previous.disk_offset..previous.disk_offset+256]!=previous.raw||previous.number==self.inode.number||u32at(&previous.raw,20)!=self.inode.number{return Err(Error::Corrupt)}
                }
                let mut release=None;
                if self.namespace.is_some()||self.orphan.is_some(){
                    let per=u32at(&self.blocks[0].bytes,1024+40);let group=(self.inode.number-1)/per;let desc=1+u64::from(group)/64;
                    let Some(di)=self.index(desc)else{self.submit(desc,7)?;return Ok(None)};let offset=(group as usize%64)*64;
                    let mut out=[0;2];status(unsafe{aluminos_ext4_inode_group(self.blocks[0].bytes[1024..2048].as_ptr().cast(),1024,self.capacity,self.inode.number,self.blocks[di].bytes[offset..offset+64].as_ptr().cast(),out.as_mut_ptr())})?;
                    if out[0]!=self.inode.disk_block{return Err(Error::Corrupt)}
                    let Some(bi)=self.index(out[1])else{self.submit(out[1],7)?;return Ok(None)};
                    if di==bi||di==0||bi==0||di==self.index(self.inode.disk_block).unwrap()||bi==self.index(self.inode.disk_block).unwrap(){return Err(Error::Corrupt)}
                    release=Some((di,bi,offset));
                }
                if let Some(block)=self.tail{let index=self.index(block).ok_or(Error::State)?;self.blocks[index].bytes[self.size.min(self.inode.size) as usize%4096..].fill(0);}
                let index=self.index(self.inode.disk_block).ok_or(Error::State)?;let offset=self.inode.disk_offset;
                if self.blocks[index].bytes[offset..offset+256]!=self.inode.raw{return Err(Error::Corrupt)}
                if index==0{return Err(Error::Corrupt)}let pages=self.blocks.as_mut_ptr();
                if let Some(actual)=&self.orphan {
                    let mut dirty=[0u8;1024];
                    status(unsafe{aluminos_ext4_recovery_update(actual.as_ptr().cast(),(&(*pages).bytes)[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast())})?;
                    status(unsafe{aluminos_ext4_orphan_shrink(dirty.as_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,self.inode.root.as_ptr().cast(),0,self.released,self.sec,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                    let (previous,raw,length)=if let Some(previous)=&self.predecessor{
                        let pi=self.index(previous.disk_block).ok_or(Error::State)?;
                        if pi==0||pi==index&&previous.disk_offset==offset{return Err(Error::Corrupt)}
                        (previous.number,unsafe{(*pages.add(pi)).bytes.as_mut_ptr().add(previous.disk_offset).cast()},256)
                    }else{(0,core::ptr::null_mut(),0)};
                    status(unsafe{aluminos_ext4_orphan_retire(dirty.as_mut_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,previous,raw,length,self.sec,self.ns)})?;
                    let (di,bi,descriptor_offset)=release.ok_or(Error::State)?;
                    status(unsafe{aluminos_ext4_inode_release((&mut (*pages).bytes)[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(di)).bytes)[descriptor_offset..descriptor_offset+64].as_mut_ptr().cast(),64,(*pages.add(bi)).bytes.as_mut_ptr().cast(),4096,(&(*pages.add(index)).bytes)[offset..offset+256].as_ptr().cast(),256)})?;
                    let mut merged=[0u8;1024];status(unsafe{aluminos_ext4_recovery_update(dirty.as_ptr().cast(),(&(*pages).bytes)[1024..2048].as_ptr().cast(),self.capacity,merged.as_mut_ptr().cast())})?;
                    self.blocks[0].bytes[1024..2048].copy_from_slice(&merged);self.stage=10;return Ok(None)
                }
                if let Some((journal,orphan))=self.journal.as_ref().filter(|_|self.namespace.is_none()){
                    let mut dirty=[0u8;1024];status(unsafe{aluminos_ext4_recovery_update(journal.superblock.as_ptr().cast(),(&(*pages).bytes)[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast())})?;
                    let shrink=match (*orphan,self.size>self.inode.size){(true,true)=>aluminos_ext4_orphan_grow,(false,true)=>aluminos_ext4_inode_grow,(true,false)=>aluminos_ext4_orphan_shrink,(false,false)=>aluminos_ext4_inode_shrink};
                    let superblock=if *orphan{dirty.as_ptr()}else{self.blocks[0].bytes[1024..2048].as_ptr()};
                    status(unsafe{shrink(superblock.cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,self.inode.root.as_ptr().cast(),self.size,self.released,self.sec,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                    self.blocks[0].bytes[1024..2048].copy_from_slice(&dirty);
                    let (journal,_)=self.journal.take().ok_or(Error::State)?;let device=self.device.take().ok_or(Error::State)?;
                    self.commit=Some(journal.bind(device).commit(&self.blocks,self.sec,self.ns)?);self.blocks=Vec::new();self.free=Vec::new();self.stage=9;return Ok(None)
                }
                if self.inode.mode&0xf000==0xa000{
                    status(unsafe{aluminos_ext4_symlink_retire((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,self.released,self.sec,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                }else{
                let shrink=if self.inode.mode&0xf000==0x4000{aluminos_ext4_directory_shrink}else if self.size>self.inode.size{aluminos_ext4_inode_grow}else{aluminos_ext4_inode_shrink};
                status(unsafe{shrink((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,self.inode.root.as_ptr().cast(),self.size,self.released,self.sec,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                }
                if let Some((di,bi,descriptor_offset))=release {
                    // Distinct admitted metadata blocks; all pointers refer to
                    // private pages and no allocation occurs during C calls.
                    if self.inode.mode&0xf000!=0xa000{
                    status(unsafe{aluminos_ext4_inode_retire((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(index)).bytes)[offset..offset+256].as_mut_ptr().cast(),256,self.sec,self.ns)})?;
                    }
                    status(unsafe{aluminos_ext4_inode_release((&mut (*pages).bytes)[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.inode.number,(&mut (*pages.add(di)).bytes)[descriptor_offset..descriptor_offset+64].as_mut_ptr().cast(),64,(*pages.add(bi)).bytes.as_mut_ptr().cast(),4096,(&(*pages.add(index)).bytes)[offset..offset+256].as_ptr().cast(),256)})?;
                    let parent=&self.namespace.as_ref().ok_or(Error::State)?.1;let pi=self.index(parent.disk_block).ok_or(Error::State)?;
                    if self.blocks[pi].bytes[parent.disk_offset..parent.disk_offset+256]!=parent.raw{return Err(Error::Corrupt)}
                    if self.inode.mode&0xf000==0x4000{
                        status(unsafe{aluminos_ext4_directory_parent_remove((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,parent.number,(&mut (*pages.add(pi)).bytes)[parent.disk_offset..parent.disk_offset+256].as_mut_ptr().cast(),256,self.sec,self.ns)})?;
                    }else{
                    status(unsafe{aluminos_ext4_namespace_touch((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,parent.number,(&mut (*pages.add(pi)).bytes)[parent.disk_offset..parent.disk_offset+256].as_mut_ptr().cast(),256,self.sec,self.ns,1)})?;
                    }
                }
                for inode in &self.namespace_inodes{
                    let index=self.index(inode.disk_block).ok_or(Error::State)?;
                    if self.blocks[index].bytes[inode.disk_offset..inode.disk_offset+256]!=inode.raw{return Err(Error::Corrupt)}
                    // SAFETY: private validated table page, distinct from superblock; no allocation.
                    status(unsafe{aluminos_ext4_namespace_touch((&(*pages).bytes)[1024..2048].as_ptr().cast(),1024,self.capacity,inode.number,(&mut (*pages.add(index)).bytes)[inode.disk_offset..inode.disk_offset+256].as_mut_ptr().cast(),256,self.sec,self.ns,i32::from(inode.mode&0xf000==0x4000))})?;
                }
                if let Some((journal,_))=&self.journal{
                    let mut dirty=[0u8;1024];status(unsafe{aluminos_ext4_recovery_update(journal.superblock.as_ptr().cast(),self.blocks[0].bytes[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast())})?;
                    self.blocks[0].bytes[1024..2048].copy_from_slice(&dirty);
                    let (journal,_)=self.journal.take().ok_or(Error::State)?;
                    self.commit=Some(journal.bind(self.device.take().ok_or(Error::State)?).commit(&self.blocks,self.sec,self.ns)?);self.blocks=Vec::new();self.free=Vec::new();self.stage=9;
                }else{self.open=Some(OpenJournal::start(self.device.take().ok_or(Error::State)?)?);self.stage=8;}
            },
            7=>if let Some(data)=self.read()?{self.stage_block(self.expected/8,&data)?;self.stage=6;},
            8=>if let Some(writer)=self.open.as_mut().ok_or(Error::State)?.poll()?{self.commit=Some(writer.commit(&self.blocks,self.sec,self.ns)?);self.open=None;self.blocks=Vec::new();self.free=Vec::new();self.stage=9;},
            9=>return self.commit.as_mut().ok_or(Error::State)?.poll(),
            _=>return Err(Error::State),
        }Ok(None)
    }
}
