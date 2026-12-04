//! Single-owner, bounded journaled file write across initialized and sparse
//! ranges. Each hole uses a contiguous allocation. Fragmented allocation
//! and splitting already-deep trees remain explicit unsupported operations.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use super::{ReadHandle,valid,aluminos_ext4_extent_step,aluminos_ext4_extent_limit};
use crate::{Error,Inode,ReservedRanges,OpenJournal,Commit,Committed,status};
use crate::journal::JournalBlock;
unsafe extern "C" {
    fn aluminos_ext4_extent_branch(root:*mut c_void,size:usize,old_leaf:*const c_void,old_length:usize,old_block:u64,leaf:*mut c_void,length:usize,new_block:u64,seed:u32,parent_key:u32,logical:u32,physical:u64,count:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_grow_root(root:*mut c_void,size:usize,leaf:*mut c_void,length:usize,physical:u64,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_layout(s:*const c_void,len:usize,capacity:u64,out:*mut u64)->c_int;
    fn aluminos_ext4_group_zones(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_find(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,data:*const c_void,count:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_change(s:*mut c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize,first:u32,count:u32,allocate:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_insert(bytes:*mut c_void,len:usize,parent:u32,limit:u64,seed:u32,logical:u32,physical:u64,count:u32,unwritten:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_inode_grow(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,root:*const c_void,size:u64,allocated:u32,seconds:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_orphan_grow(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,root:*const c_void,size:u64,allocated:u32,seconds:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_recovery_update(actual:*const c_void,staged:*const c_void,capacity:u64,out:*mut c_void)->c_int;
}
struct AllocationView<'a> {ranges:&'a ReservedRanges,nodes:&'a [u64],tail:Option<u64>,blocks:&'a [JournalBlock],metadata:&'a [JournalBlock]}
extern "C" fn alloc_valid(owner:*mut c_void,block:u64,count:u32)->c_int {
    // SAFETY: the synchronous C calls below borrow this live context only.
    let view=unsafe{&*owner.cast::<AllocationView<'_>>()};
    i32::from(view.ranges.permits_data(block,count)&&view.tail.is_none_or(|n|n<block||n>=block+u64::from(count))&&view.nodes.iter().all(|&n|n<block||n>=block+u64::from(count))&&view.blocks.iter().chain(view.metadata).all(|b|b.block<block||b.block>=block+u64::from(count)))
}
pub struct Append<D:BlockDevice> {
    device:Option<D>,inode:Inode,ranges:ReservedRanges,input:Vec<u8>,seconds:u64,ns:u32,
    stage:u8,expected:u64,capacity:u64,logical:u32,start:u64,gap:bool,target_size:u64,consumed:usize,tail:Option<u64>,root_depth:u32,depth:u32,parent:u32,limit:u64,
    nodes:Vec<u64>,leaf:Vec<u8>,leaf_block:Option<u64>,superpage:Vec<u8>,descriptor:Vec<u8>,prepared:Option<Vec<u8>>,metadata:Vec<JournalBlock>,allocation_count:u32,
    group:u32,group_hint:u32,groups_scanned:u32,last_allocated_group:Option<u32>,groups:u32,descriptor_block:Option<u64>,bitmap_block:u64,physical:u64,allocated:u32,fragmented:bool,
    journal:Option<(super::JournalLease,bool)>,blocks:Vec<JournalBlock>,open:Option<OpenJournal<D>>,commit:Option<Commit<D>>,
}
fn owned(bytes:&[u8])->Result<Vec<u8>,Error> {
    let mut result=Vec::new();result.try_reserve_exact(bytes.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;result.extend_from_slice(bytes);Ok(result)
}
impl<D:BlockDevice> ReadHandle<D> {
    /// Append at EOF, preserving an existing partial block. The committed transaction owns all new
    /// data, allocation counters/bitmap, extent leaf and inode. At most 64 KiB.
    /// Unsupported layouts fail before issuing writes, never by leaking a
    /// separately committed allocation. Checkpoint/finish follow commit as usual.
    pub fn append(self,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        let offset=self.len();self.grow_at(offset,input,seconds,ns)
    }
    /// One full-data journal transaction for an overwrite that extends EOF.
    pub fn grow_at(self,offset:u64,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        if offset.checked_add(input.len() as u64).is_none_or(|end|end<=self.len()){return Err(Error::Unsupported)}
        self.write_allocating_at(offset,input,seconds,ns)
    }
    /// Existing initialized blocks and hole allocations commit together. Writes within EOF retain the existing size and untouched bytes.
    pub fn write_allocating_at(self,offset:u64,input:&[u8],seconds:u64,ns:u32)->Result<Append<D>,Error> {
        if self.failed||self.request.is_some()||self.reader.pending.is_some(){return Err(Error::State);}
        if input.is_empty()||input.len()>65536||seconds>0x7fffffff||ns>=1_000_000_000{return Err(Error::Unsupported);}
        let target_size=offset.checked_add(input.len() as u64).ok_or(Error::Unsupported)?.max(self.len());
        if target_size>u64::from(u32::MAX)*4096{return Err(Error::Unsupported);}
        let gap=offset>self.len();
        let logical=u32::try_from(if gap{self.len()/4096}else{offset/4096}).map_err(|_|Error::Unsupported)?;
        let r=self.reader;
        if r.device.geometry().read_only||!r.device.supports_flush(){return Err(Error::Unsupported);}
        let capacity=r.device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let mut blocks=Vec::new();blocks.try_reserve_exact(input.len().div_ceil(4096)+8).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        let mut nodes=Vec::new();nodes.try_reserve_exact(5).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        Ok(Append{device:Some(r.device),inode:r.inode,ranges:r.ranges,input:owned(input)?,seconds,ns,stage:0,expected:0,capacity,logical,start:offset,gap,target_size,consumed:0,tail:None,
            root_depth:r.root_depth,depth:r.root_depth,parent:0,limit:1u64<<32,nodes,leaf:Vec::new(),leaf_block:None,
            superpage:Vec::new(),descriptor:Vec::new(),prepared:None,metadata:Vec::new(),allocation_count:0,group:0,group_hint:0,groups_scanned:0,last_allocated_group:None,groups:0,descriptor_block:None,bitmap_block:0,physical:0,allocated:0,
            fragmented:false,journal:None,blocks,open:None,commit:None})
    }
}
impl<D:BlockDevice> Append<D> {
    pub(crate) fn with_group_hint(mut self,hint:u32)->Self{self.group_hint=hint;self}
    pub(crate) fn allocated_group(&self)->Option<u32>{self.last_allocated_group}
    pub(crate) fn with_journal(mut self,journal:super::JournalLease,orphan:bool)->Self{self.journal=Some((journal,orphan));self}
    pub(crate) fn take_journal(&mut self)->Option<super::JournalLease>{self.journal.take().map(|(j,_)|j)}
    fn submit(&mut self,block:u64,stage:u8)->Result<(),Error> {
        if let Some(staged)=self.metadata.iter().find(|b|b.block==block){
            self.prepared=Some(owned(&staged.bytes)?);
        }else{self.device.as_mut().ok_or(Error::State)?.try_read(block*8,8).map_err(Error::Io)?;}
        self.expected=block*8;self.stage=stage;Ok(())
    }
    fn read(&mut self)->Result<Option<Vec<u8>>,Error> {
        if let Some(data)=self.prepared.take(){return Ok(Some(data))}
        let Some(done)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)? else{return Ok(None);};
        let Completion::Read{sector,data}=done else{return Err(Error::Corrupt);};
        if sector!=self.expected||data.len()!=4096{return Err(Error::Corrupt);}
        Ok(Some(data.into_vec().map_err(Error::Io)?))
    }
    fn map(&mut self,data:Vec<u8>)->Result<(),Error> {
        let mut output=[0;3];let logical=self.logical;
        // SAFETY for all native calls in this owner: exact owned buffers,
        // disjoint mutable slices and live borrowed callback contexts; no C
        // routine retains pointers or issues I/O.
        let kind=unsafe{aluminos_ext4_extent_step(data.as_ptr().cast(),data.len(),self.root_depth,self.depth,self.parent,logical,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast(),output.as_mut_ptr())};
        if kind<0{return status(kind);}
        status(unsafe{aluminos_ext4_extent_limit(data.as_ptr().cast(),data.len(),self.limit)})?;
        // During a gap write, walk the old right edge first. Existing
        // preallocation beyond EOF needs conversion and must not be exposed.
        if self.gap&&unsafe{aluminos_ext4_extent_limit(data.as_ptr().cast(),data.len(),self.inode.size.div_ceil(4096).max(1).min(self.limit))}!=0{return Err(Error::Unsupported)}
        if self.gap&&kind!=2{
            if kind==1&&self.inode.size%4096!=0{
                self.leaf=data;self.leaf_block=self.nodes.last().copied();self.tail=Some(output[0]);return self.submit(output[0],11)
            }
            if kind!=0{return Err(Error::Unsupported)}
            self.gap=false;self.logical=u32::try_from(self.start/4096).map_err(|_|Error::Unsupported)?;
            self.depth=self.root_depth;self.parent=0;self.limit=1u64<<32;self.nodes.clear();
            return self.map(owned(&self.inode.root)?);
        }
        match kind {
            2=>{
                if self.depth==0||self.nodes.contains(&output[0]){return Err(Error::Corrupt);}
                self.nodes.push(output[0]);self.depth-=1;self.parent=output[1] as u32;self.limit=self.limit.min(output[2]);
                self.submit(output[0],2)
            },
            0=>{
                let count=((self.start+self.consumed as u64)%4096+(self.input.len()-self.consumed) as u64).div_ceil(4096);
                let bound=output[2].min(self.limit);
                self.allocation_count=u32::try_from(count.min(bound.checked_sub(u64::from(self.logical)).ok_or(Error::Corrupt)?)).map_err(|_|Error::Unsupported)?;
                if self.allocation_count==0{return Err(Error::Corrupt)}
                self.leaf=data;self.leaf_block=self.nodes.last().copied();
                self.group=if self.groups>0{self.group_hint%self.groups}else{0};self.groups_scanned=0;self.fragmented=false;
                self.stage=3;Ok(())
            },
            1=>{
                self.leaf=data;self.leaf_block=self.nodes.last().copied();
                if u64::from(self.logical)*4096>=self.inode.size.div_ceil(4096)*4096{return Err(Error::Unsupported)}
                self.submit(output[0],10)
            },
            3=>Err(Error::Unsupported), // unwritten allocation needs conversion
            _=>Err(Error::Corrupt),
        }
    }
    fn bitmap_read(&mut self)->Result<(),Error> {
        let offset=(self.group as usize%64)*64;let mut zones=[0;8];
        status(unsafe{aluminos_ext4_group_zones(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),zones.as_mut_ptr())})?;
        self.bitmap_block=zones[0];self.submit(self.bitmap_block,5)
    }
    fn block(&mut self,block:u64,bytes:&[u8])->Result<(),Error> {
        if bytes.len()!=4096||self.blocks.iter().chain(&self.metadata).any(|b|b.block==block){return Err(Error::Corrupt);}
        if self.blocks.len()+self.metadata.len()>=64{return Err(Error::Unsupported)}
        self.blocks.push(JournalBlock{block,bytes:bytes.try_into().unwrap()});Ok(())
    }
    // Only metadata may replace a prior staged image. Data aliases remain
    // corruption; no staged image reaches the device before journal commit.
    fn metadata_block(&mut self,block:u64,bytes:&[u8])->Result<(),Error>{
        if bytes.len()!=4096||self.blocks.iter().any(|b|b.block==block){return Err(Error::Corrupt)}
        if let Some(staged)=self.metadata.iter_mut().find(|b|b.block==block){staged.bytes.copy_from_slice(bytes);return Ok(())}
        if self.blocks.len()+self.metadata.len()>=64{return Err(Error::Unsupported)}
        self.metadata.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        self.metadata.push(JournalBlock{block,bytes:bytes.try_into().unwrap()});Ok(())
    }
    fn advance(&mut self)->Result<(),Error>{
        if self.consumed==self.input.len(){return self.submit(self.inode.disk_block,6)}
        self.logical=u32::try_from((self.start+self.consumed as u64)/4096).map_err(|_|Error::Unsupported)?;
        self.root_depth=u32::from(u16::from_le_bytes(self.inode.root[6..8].try_into().unwrap()));
        self.depth=self.root_depth;self.parent=0;self.limit=1u64<<32;self.nodes.clear();
        self.map(owned(&self.inode.root)?)
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error> {
        let result=self.step();
        if matches!(self.stage,0..=6|10|11)&&matches!(result,Err(Error::NoSpace|Error::Unsupported)) {
            // All preparation reads have completed and no write was submitted.
            // Keep only the exclusive transport/ranges recoverable; staged inode,
            // bitmap and extent changes must never escape as admitted metadata.
            self.stage=254;
        }else if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.device.take();self.open.take();self.commit.take();}
        result
    }
    pub(crate) fn into_unmodified(mut self)->Result<(D,ReservedRanges),Self> {
        if self.stage!=254{return Err(self);}
        let Some(device)=self.device.take() else{return Err(self);};
        Ok((device,self.ranges))
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error> {
        match self.stage {
            0=>self.submit(0,1)?,
            1=>if let Some(mut data)=self.read()? {
                if let Some((journal,_))=&self.journal{
                    if data[1024..2048]!=journal.superblock{return Err(Error::Corrupt)}
                    let view=crate::recovery::inspection_view(&journal.superblock,self.capacity)?;data[1024..2048].copy_from_slice(&view);
                }
                let mut layout=[0;3];status(unsafe{aluminos_ext4_layout(data[1024..2048].as_ptr().cast(),1024,self.capacity,layout.as_mut_ptr())})?;
                self.groups=u32::try_from(layout[1]).map_err(|_|Error::Corrupt)?;self.superpage=data;
                self.map(owned(&self.inode.root)?)?;
            },
            2=>if let Some(data)=self.read()?{self.map(data)?;},
            3=>{
                if self.groups_scanned>=self.groups{return Err(if self.fragmented{Error::Unsupported}else{Error::NoSpace});}
                let page=1+u64::from(self.group)/64;
                if self.descriptor_block==Some(page){self.bitmap_read()?;}else{self.submit(page,4)?;}
            },
            4=>if let Some(data)=self.read()?{self.descriptor=data;self.descriptor_block=Some(self.expected/8);self.bitmap_read()?;},
            5=>if let Some(mut data)=self.read()? {
                let offset=(self.group as usize%64)*64;let count=self.allocation_count;
                let view=AllocationView{ranges:&self.ranges,nodes:&self.nodes,tail:self.tail,blocks:&self.blocks,metadata:&self.metadata};let owner=(&view as *const AllocationView<'_>).cast_mut().cast();
                let result=unsafe{aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),count,alloc_valid,owner,&mut self.physical)};
                if result==-28||result==-95 {
                    self.fragmented|=result==-95;
                    self.groups_scanned+=1;
                    self.group=if self.group+1<self.groups{self.group+1}else{0};
                    self.stage=3;
                    return Ok(None);
                }
                status(result)?;
                self.last_allocated_group=Some(self.group);
                self.group_hint=self.group;
                let per_group=u32::from_le_bytes(self.superpage[1024+32..1024+36].try_into().unwrap());
                let first=u32::try_from(self.physical-u64::from(self.group)*u64::from(per_group)).map_err(|_|Error::Corrupt)?;
                status(unsafe{aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,first,count,1,alloc_valid,owner)})?;
                self.allocated+=count;
                let inserted=unsafe{aluminos_ext4_extent_insert(self.leaf.as_mut_ptr().cast(),self.leaf.len(),self.parent,self.limit,self.inode.seed,self.logical,self.physical,count,0,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())};
                if inserted==-95&&self.root_depth<=1 {
                    let mut block=0;
                    let result=unsafe{aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),1,alloc_valid,owner,&mut block)};
                    // A full selected group is not proof of global ENOSPC.
                    if result==-28{return Err(Error::Unsupported);}
                    status(result)?;
                    let bit=u32::try_from(block-u64::from(self.group)*u64::from(per_group)).map_err(|_|Error::Corrupt)?;
                    status(unsafe{aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,bit,1,1,alloc_valid,owner)})?;
                    let mut leaf=owned(&[0;4096])?;
                    if self.root_depth==0 {
                    status(unsafe{aluminos_ext4_extent_grow_root(self.leaf.as_mut_ptr().cast(),60,leaf.as_mut_ptr().cast(),4096,block,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                    self.inode.root.copy_from_slice(&self.leaf);self.parent=u32::from_le_bytes(leaf[12..16].try_into().unwrap());
                    status(unsafe{aluminos_ext4_extent_insert(leaf.as_mut_ptr().cast(),4096,self.parent,self.limit,self.inode.seed,self.logical,self.physical,count,0,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                    }else{
                        let full=u16::from_le_bytes(self.inode.root[2..4].try_into().unwrap())==u16::from_le_bytes(self.inode.root[4..6].try_into().unwrap());
                        let mut index=Vec::new();let mut index_block=0;
                        if full {
                            let result=unsafe{aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),data.as_ptr().cast(),1,alloc_valid,owner,&mut index_block)};
                            if result==-28{return Err(Error::Unsupported);}status(result)?;
                            let bit=u32::try_from(index_block-u64::from(self.group)*u64::from(per_group)).map_err(|_|Error::Corrupt)?;
                            status(unsafe{aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,data.as_mut_ptr().cast(),4096,bit,1,1,alloc_valid,owner)})?;
                            index=owned(&[0;4096])?;
                            status(unsafe{aluminos_ext4_extent_grow_root(self.inode.root.as_mut_ptr().cast(),60,index.as_mut_ptr().cast(),4096,index_block,self.inode.seed,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                        }
                        let parent=if full{&mut index[..]}else{&mut self.inode.root[..]};
                        let key=u32::from_le_bytes(parent[12..16].try_into().unwrap());
                        status(unsafe{aluminos_ext4_extent_branch(parent.as_mut_ptr().cast(),parent.len(),self.leaf.as_ptr().cast(),4096,self.leaf_block.ok_or(Error::State)?,leaf.as_mut_ptr().cast(),4096,block,self.inode.seed,key,self.logical,self.physical,count,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                        if full{self.metadata_block(index_block,&index)?;self.allocated+=1;}
                    }
                    self.leaf=leaf;self.leaf_block=Some(block);self.allocated+=1;
                }else{status(inserted)?;}
                if let Some(block)=self.leaf_block{
                    let leaf=core::mem::take(&mut self.leaf);self.metadata_block(block,&leaf)?;
                }else{self.inode.root.copy_from_slice(&self.leaf);}
                let descriptor=core::mem::take(&mut self.descriptor);
                self.metadata_block(self.descriptor_block.ok_or(Error::State)?,&descriptor)?;self.descriptor=descriptor;
                self.metadata_block(self.bitmap_block,&data)?;
                for n in 0..count{
                    let mut bytes=[0;4096];let offset=if n==0{((self.start+self.consumed as u64)%4096) as usize}else{0};
                    let len=(4096-offset).min(self.input.len()-self.consumed);
                    bytes[offset..offset+len].copy_from_slice(&self.input[self.consumed..self.consumed+len]);
                    self.block(self.physical+u64::from(n),&bytes)?;self.consumed+=len;
                }
                self.advance()?;
            },
            6=>if let Some(mut data)=self.read()? {
                let offset=self.inode.disk_offset;if data[offset..offset+256]!=self.inode.raw{return Err(Error::Corrupt);}
                let root=&self.inode.root[..];
                let mut dirty=[0u8;1024];
                if let Some((journal,_))=&self.journal{status(unsafe{aluminos_ext4_recovery_update(journal.superblock.as_ptr().cast(),self.superpage[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast())})?;}
                let orphan=self.journal.as_ref().is_some_and(|(_,orphan)|*orphan);
                let resize=if orphan{aluminos_ext4_orphan_grow}else{aluminos_ext4_inode_grow};
                let superblock=if orphan{&dirty[..]}else{&self.superpage[1024..2048]};
                status(unsafe{resize(superblock.as_ptr().cast(),1024,self.capacity,self.inode.number,data[offset..offset+256].as_mut_ptr().cast(),256,root.as_ptr().cast(),self.target_size,self.allocated,self.seconds,self.ns,valid,(&self.ranges as *const ReservedRanges).cast_mut().cast())})?;
                if self.journal.is_some(){self.superpage[1024..2048].copy_from_slice(&dirty);}

                if self.allocated!=0 {
                let superpage=core::mem::take(&mut self.superpage);self.block(0,&superpage)?;
                }
                self.block(self.inode.disk_block,&data)?;
                self.blocks.try_reserve(self.metadata.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                self.blocks.append(&mut self.metadata);
                if let Some((journal,_))=self.journal.take(){
                    self.commit=Some(journal.bind(self.device.take().ok_or(Error::State)?).commit(&self.blocks,self.seconds,self.ns)?);
                    self.blocks=Vec::new();self.input=Vec::new();self.stage=8;
                }else{self.open=Some(OpenJournal::start(self.device.take().ok_or(Error::State)?)?);self.stage=7;}
            },
            7=>if let Some(writer)=self.open.as_mut().ok_or(Error::State)?.poll()? {
                self.commit=Some(writer.commit(&self.blocks,self.seconds,self.ns)?);self.open=None;self.blocks=Vec::new();self.input=Vec::new();self.stage=8;
            },
            8=>return self.commit.as_mut().ok_or(Error::State)?.poll(),
            10=>if let Some(mut data)=self.read()? {
                let offset=((self.start+self.consumed as u64)%4096) as usize;
                let count=(4096-offset).min(self.input.len()-self.consumed);
                if self.target_size>self.inode.size&&u64::from(self.logical)==self.inode.size/4096{
                    data[(self.inode.size%4096) as usize..].fill(0);
                }
                data[offset..offset+count].copy_from_slice(&self.input[self.consumed..self.consumed+count]);
                self.block(self.expected/8,&data)?;self.consumed+=count;
                self.advance()?;
            },
            11=>if let Some(mut data)=self.read()?{
                data[(self.inode.size%4096) as usize..].fill(0);
                if self.start/4096==u64::from(self.logical){
                    let offset=(self.start%4096) as usize;let count=self.input.len().min(4096-offset);
                    data[offset..offset+count].copy_from_slice(&self.input[..count]);self.consumed=count;
                }
                self.block(self.tail.ok_or(Error::State)?,&data)?;self.gap=false;
                self.advance()?;
            },
            _=>return Err(Error::State),
        }
        Ok(None)
    }
}
