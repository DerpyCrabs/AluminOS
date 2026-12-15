//! Atomic creation in an existing linear directory. All allocation and inode
//! bytes remain private until their directory entry is committed with them.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,Inode,InspectFile,FileEvent,ReservedRanges,OpenJournal,Commit,Committed,status};
use crate::journal::JournalBlock;
use crate::ledger::{Claim, Claims, validate_leaf};
use super::{Reading,JournalLease,valid};
unsafe extern "C" {
    fn aluminos_ext4_symlink_inode(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,uid:u32,gid:u32,generation:u32,seconds:u64,ns:u32,target:*const c_void,tlen:usize,physical:u64,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_directory_empty(data:*mut c_void,length:usize,seed:u32)->c_int;
    fn aluminos_ext4_directory_grow(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,root:*const c_void,size:u64,allocated:u32,seconds:u64,ns:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_insert(bytes:*mut c_void,len:usize,parent:u32,limit:u64,seed:u32,logical:u32,physical:u64,count:u32,unwritten:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_extent_step(bytes:*const c_void,len:usize,root_depth:u32,depth:u32,parent:u32,logical:u32,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_extent_grow_root(root:*mut c_void,size:usize,leaf:*mut c_void,length:usize,physical:u64,seed:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_inode_alloc_claim(s:*mut c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,bitmap:*mut c_void,length:usize,directory:c_int,out:*mut u32)->c_int;
    fn aluminos_ext4_inode_bitmap_init_uninit(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize)->c_int;
    fn aluminos_ext4_directory_parent(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,seconds:u64,ns:u32)->c_int;
    fn aluminos_ext4_directory_inode(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,mode:u16,uid:u32,gid:u32,generation:u32,seconds:u64,ns:u32,physical:u64,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_directory_new(data:*mut c_void,length:usize,seed:u32,inodes:u32,number:u32,parent:u32)->c_int;
    fn aluminos_ext4_inode_tree(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,out:*mut u32,root:*mut u8)->c_int;
    fn aluminos_ext4_bitmap_find(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,data:*const c_void,count:u32,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_bitmap_init_uninit(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_bitmap_change(s:*mut c_void,len:usize,capacity:u64,group:u32,descriptor:*mut c_void,dlen:usize,data:*mut c_void,length:usize,first:u32,count:u32,allocate:c_int,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void)->c_int;
    fn aluminos_ext4_layout(s:*const c_void,len:usize,capacity:u64,out:*mut u64)->c_int;
    fn aluminos_ext4_group_zones(s:*const c_void,len:usize,capacity:u64,group:u32,descriptor:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_new(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,mode:u16,uid:u32,gid:u32,generation:u32,seconds:u64,ns:u32)->c_int;
    fn aluminos_ext4_directory_find(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,nlen:usize,out:*mut u32)->c_int;
    fn aluminos_ext4_directory_change(data:*mut c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,nlen:usize,number:u32,mode:u16,insert:c_int)->c_int;
    fn aluminos_ext4_namespace_touch(s:*const c_void,len:usize,capacity:u64,number:u32,data:*mut c_void,length:usize,seconds:u64,ns:u32,directory:c_int)->c_int;
    fn aluminos_ext4_recovery_update(actual:*const c_void,staged:*const c_void,capacity:u64,out:*mut c_void)->c_int;
}
/// Caller-supplied identity and creation time. The volume owner must choose a
/// fresh generation when reusing an inode; permission checks precede this API.
#[derive(Clone,Copy)]
pub struct CreateOptions {pub mode:u16,pub uid:u32,pub gid:u32,pub generation:u32,pub seconds:u64,pub nanoseconds:u32}
impl CreateOptions {
    pub(crate) fn validate(&self)->Result<(),Error>{
        if !matches!(self.mode&0xf000,0x8000|0x4000)||(self.mode&0o4000!=0||self.mode&0o2000!=0&&self.mode&0xf000!=0x4000)||self.generation==0||self.seconds>0x7fffffff||self.nanoseconds>=1_000_000_000{return Err(Error::Unsupported)}Ok(())
    }
}
pub struct Create<D:BlockDevice>{
    open:Option<InspectFile<D>>,reader:Option<Reading<D>>,device:Option<D>,ranges:Option<ReservedRanges>,
    journal:Option<JournalLease>,writer:Option<OpenJournal<D>>,commit:Option<Commit<D>>,
    parent:Option<Inode>,name:Vec<u8>,options:CreateOptions,pages:Vec<JournalBlock>,directory_pages:usize,
    stage:u8,expected:u64,pending:bool,capacity:u64,inodes:u32,group:u32,groups:u32,groups_scanned:u32,inode_group_hint:u32,block_group_hint:u32,last_inode_group:Option<u32>,last_block_group:Option<u32>,unsupported:bool,number:u32,
    superpage:Vec<u8>,descriptor:Vec<u8>,descriptor_block:Option<u64>,bitmap_block:u64,table:u64,table_offset:usize,physical:u64,
    growth:bool,child:u64,extension:u64,metadata:u64,root:[u8;60],leaf:Vec<u8>,leaf_block:Option<u64>,leaf_key:u32,data_blocks:Vec<u64>,target:Vec<u8>,
}
impl<D:BlockDevice> Create<D>{
    /// Create in a linear directory, growing it up to 64 pages. Growth accepts
    /// inline roots or one external extent level; lazy inode tables and htree
    /// directories require additional allocation/admission paths.
    pub fn start(device:D,directory:u32,name:&[u8],options:CreateOptions)->Result<Self,Error>{
        options.validate()?;super::namespace::validate_name(name)?;
        if device.geometry().read_only||!device.supports_flush(){return Err(Error::Unsupported)}
        Self::new(InspectFile::directory(device,directory)?,name,options,None)
    }
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,directory:u32,name:&[u8],options:CreateOptions,journal:Option<JournalLease>)->Result<Self,Error>{
        let reader=if let Some(j)=&journal{InspectFile::owned_directory(device,ranges,directory,j)?}else{InspectFile::admitted_directory(device,ranges,directory)?};
        Self::new(reader,name,options,journal)
    }
    pub(crate) fn admitted_with_parent(device:D,ranges:ReservedRanges,parent:Inode,name:&[u8],options:CreateOptions,journal:JournalLease)->Result<Self,Error>{
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        let view=crate::recovery::inspection_view(&journal.superblock,capacity)?;
        let reader=InspectFile::from_inode(device,ranges,parent,view)?;
        Self::new(reader,name,options,Some(journal))
    }
    pub(crate) fn symlink_admitted(device:D,ranges:ReservedRanges,directory:u32,name:&[u8],options:CreateOptions,journal:Option<JournalLease>,target:Vec<u8>)->Result<Self,Error>{
        let mut op=Self::admitted(device,ranges,directory,name,options,journal)?;op.options.mode=0xa1ff;op.target=target;Ok(op)
    }
    pub(crate) fn symlink_admitted_with_parent(device:D,ranges:ReservedRanges,parent:Inode,name:&[u8],options:CreateOptions,journal:JournalLease,target:Vec<u8>)->Result<Self,Error>{
        let mut op=Self::admitted_with_parent(device,ranges,parent,name,options,journal)?;op.options.mode=0xa1ff;op.target=target;Ok(op)
    }
    fn new(open:InspectFile<D>,name:&[u8],options:CreateOptions,journal:Option<JournalLease>)->Result<Self,Error>{
        let mut owned=Vec::new();owned.try_reserve_exact(name.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;owned.extend_from_slice(name);
        Ok(Self{open:Some(open),reader:None,device:None,ranges:None,journal,writer:None,commit:None,parent:None,name:owned,options,pages:Vec::new(),directory_pages:0,stage:0,expected:0,pending:false,capacity:0,inodes:0,group:0,groups:0,groups_scanned:0,inode_group_hint:0,block_group_hint:0,last_inode_group:None,last_block_group:None,unsupported:false,number:0,superpage:Vec::new(),descriptor:Vec::new(),descriptor_block:None,bitmap_block:0,table:0,table_offset:0,physical:0,growth:false,child:0,extension:0,metadata:0,root:[0;60],leaf:Vec::new(),leaf_block:None,leaf_key:0,data_blocks:Vec::new(),target:Vec::new()})
    }
    fn advance_group(&mut self){
        self.groups_scanned+=1;
        self.group=if self.group+1<self.groups{self.group+1}else{0};
    }
    pub(crate) fn with_group_hints(mut self,inode_hint:u32,block_hint:u32)->Self{self.inode_group_hint=inode_hint;self.block_group_hint=block_hint;self}
    pub(crate) fn allocated_inode_group(&self)->Option<u32>{self.last_inode_group}
    pub(crate) fn allocated_block_group(&self)->Option<u32>{self.last_block_group}
    /// Selected inode number; allocation is durable only after poll commits.
    pub fn inode(&self)->u32{self.number}
    pub(crate) fn take_journal(&mut self)->Option<JournalLease>{self.journal.take()}
    pub(crate) fn into_unmodified(mut self)->Result<(D,ReservedRanges),Error>{
        if self.stage!=254{return Err(Error::State)}
        Ok((self.device.take().ok_or(Error::State)?,self.ranges.take().ok_or(Error::State)?))
    }
    fn adopt(&mut self,reader:Reading<D>){
        self.capacity=reader.device.geometry().sectors*512;self.parent=Some(reader.inode);self.ranges=Some(reader.ranges);self.device=Some(reader.device);
    }
    fn submit(&mut self,block:u64,stage:u8)->Result<(),Error>{
        self.device.as_mut().ok_or(Error::State)?.try_read(block*8,8).map_err(Error::Io)?;self.expected=block*8;self.pending=true;self.stage=stage;Ok(())
    }
    fn read_inode_bitmap(&mut self)->Result<(),Error>{
        let Some(desc_page)=self.descriptor_block else{self.stage=4;return Ok(())};
        while self.groups_scanned<self.groups && 1+u64::from(self.group)/64==desc_page {
            let offset=self.group as usize%64*64;
            let desc=&self.descriptor[offset..offset+64];
            let mut zones=[0u64;8];
            status(unsafe{aluminos_ext4_group_zones(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc.as_ptr().cast(),zones.as_mut_ptr())})?;
            let bg_flags=u16::from_le_bytes(desc[18..20].try_into().unwrap());
            let free_inodes=u32::from(u16::from_le_bytes(desc[14..16].try_into().unwrap()))
                |(u32::from(u16::from_le_bytes(desc[46..48].try_into().unwrap()))<<16);
            if (bg_flags&4)==0 {
                self.unsupported=true;
                self.advance_group();
                continue;
            }
            if free_inodes==0 {
                self.advance_group();
                continue;
            }
            self.bitmap_block=zones[2];self.table=zones[4];
            return self.submit(self.bitmap_block,6);
        }
        self.stage=4;
        Ok(())
    }
    fn read_block_bitmap(&mut self)->Result<(),Error>{
        let Some(desc_page)=self.descriptor_block else{self.stage=10;return Ok(())};
        while self.groups_scanned<self.groups && 1+u64::from(self.group)/64==desc_page {
            let offset=self.group as usize%64*64;
            let desc=&self.descriptor[offset..offset+64];
            let mut zones=[0u64;8];
            status(unsafe{aluminos_ext4_group_zones(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc.as_ptr().cast(),zones.as_mut_ptr())})?;
            let free_blocks=u32::from(u16::from_le_bytes(desc[12..14].try_into().unwrap()))
                |(u32::from(u16::from_le_bytes(desc[44..46].try_into().unwrap()))<<16);
            if free_blocks==0 {
                self.advance_group();
                continue;
            }
            self.bitmap_block=zones[0];
            if self.pages.iter().any(|p|p.block==self.bitmap_block){self.stage=12;return Ok(());}
            return self.submit(self.bitmap_block,12);
        }
        self.stage=10;
        Ok(())
    }
    fn read(&mut self)->Result<Option<Vec<u8>>,Error>{
        let Some(done)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)?else{return Ok(None)};
        self.pending=false;let Completion::Read{sector,data}=done else{return Err(Error::Corrupt)};
        if sector!=self.expected||data.len()!=4096{return Err(Error::Corrupt)}Ok(Some(data.into_vec().map_err(Error::Io)?))
    }
    fn add(&mut self,block:u64,data:&[u8])->Result<(),Error>{
        if data.len()!=4096||self.pages.iter().any(|p|p.block==block){return Err(Error::Corrupt)}
        self.pages.try_reserve(1).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        self.pages.push(JournalBlock{block,bytes:data.try_into().unwrap()});Ok(())
    }
    pub fn poll(&mut self)->Result<Option<Committed<D>>,Error>{
        let result=self.step();
        if result.is_err() && self.commit.is_none() && self.stage<254 {
            Claims::rollback(self.ranges.as_ref().and_then(|r|r.hooks),self.journal.as_mut())?;
        }
        if (self.stage<8||matches!(self.stage,10..=14))&&!self.pending&&self.device.is_some()&&matches!(result,Err(Error::Unsupported|Error::NoSpace|Error::Exists|Error::TooManyLinks)){self.stage=254}
        else if result.is_err()||matches!(result,Ok(Some(_))){self.stage=255;self.device.take();self.open.take();self.reader.take();self.writer.take();self.commit.take();}
        result
    }
    fn step(&mut self)->Result<Option<Committed<D>>,Error>{
        let o=self.options;let child_data=o.mode&0xf000==0x4000||self.target.len()>=60;
        // Native calls only borrow exact, private buffers during this poll.
        // No callback retains pointers and no C helper performs I/O.
        match self.stage{
            0=>if let Some(handle)=self.open.as_mut().ok_or(Error::State)?.poll_open_kind(true)?{
                self.inodes=self.open.as_ref().ok_or(Error::State)?.directory_context()?.2;
                let mut reader=handle.reader;
                if reader.inode.size>64*4096||reader.inode.flags&0x1000!=0{self.adopt(reader);return Err(Error::Unsupported)}
                reader.full_blocks=true;self.reader=Some(reader);self.open=None;self.stage=1;
            },
            1=>{
                let mut reader=self.reader.take().ok_or(Error::State)?;
                match reader.poll()?{
                    None=>self.reader=Some(reader),
                    Some(FileEvent::Chunk{bytes,..})=>{
                        let mut found=0;let inode=&reader.inode;
                        let rc=unsafe{aluminos_ext4_directory_find(bytes.as_ptr().cast(),bytes.len(),inode.seed,self.inodes,inode.flags,self.name.as_ptr().cast(),self.name.len(),&mut found)};
                        if rc==0{self.adopt(reader);return Err(Error::Exists)}if rc!=-2{status(rc)?}
                        self.add(reader.last_data.ok_or(Error::Corrupt)?,&bytes)?;self.reader=Some(reader);
                    },
                    Some(FileEvent::End)=>{self.directory_pages=self.pages.len();self.adopt(reader);self.stage=2;}
                }
            },
            2=>self.submit(0,3)?,
            3=>if let Some(mut data)=self.read()?{
                if let Some(j)=&self.journal{if data[1024..2048]!=j.superblock{return Err(Error::Corrupt)}let view=crate::recovery::inspection_view(&j.superblock,self.capacity)?;data[1024..2048].copy_from_slice(&view);}
                let mut layout=[0;3];status(unsafe{aluminos_ext4_layout(data[1024..2048].as_ptr().cast(),1024,self.capacity,layout.as_mut_ptr())})?;
                self.groups=layout[1] as u32;self.superpage=data;
                self.group=if self.groups>0{self.inode_group_hint%self.groups}else{0};
                self.groups_scanned=0;
                self.stage=4;
            },
            4=>{
                if self.groups_scanned>=self.groups{return Err(if self.unsupported{Error::Unsupported}else{Error::NoSpace})}
                let page=1+u64::from(self.group)/64;
                if self.descriptor_block==Some(page){self.read_inode_bitmap()?;}else{self.submit(page,5)?;}
            },
            5=>if let Some(data)=self.read()?{
                self.descriptor=data;
                self.descriptor_block=Some(self.expected/8);
                self.read_inode_bitmap()?;
            },
            6=>if let Some(mut bitmap)=self.read()?{
                let offset=self.group as usize%64*64;
                let is_dir=c_int::from(o.mode&0xf000==0x4000);
                let bg_flags=u16::from_le_bytes(self.descriptor[offset+18..offset+20].try_into().unwrap());
                let mut desc_tmp=[0u8;64];
                let mut bmp_tmp=Vec::new();
                let (rc, initialized) = unsafe {
                    if (bg_flags & 1) != 0 {
                        desc_tmp.copy_from_slice(&self.descriptor[offset..offset+64]);
                        bmp_tmp.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                        bmp_tmp.resize(4096, 0);
                        let init_rc=aluminos_ext4_inode_bitmap_init_uninit(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_mut_ptr().cast(),64,bmp_tmp.as_mut_ptr().cast(),4096);
                        if init_rc != 0 {
                            (init_rc, false)
                        } else {
                            (aluminos_ext4_inode_alloc_claim(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_mut_ptr().cast(),64,bmp_tmp.as_mut_ptr().cast(),4096,is_dir,&mut self.number), true)
                        }
                    } else {
                        (aluminos_ext4_inode_alloc_claim(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,bitmap.as_mut_ptr().cast(),4096,is_dir,&mut self.number), false)
                    }
                };
                if rc==-28||rc==-95{self.unsupported|=rc==-95;self.groups_scanned+=1;self.group=if self.group+1<self.groups{self.group+1}else{0};self.stage=4;return Ok(None)}status(rc)?;
                if initialized {
                    self.descriptor[offset..offset+64].copy_from_slice(&desc_tmp);
                    bitmap = bmp_tmp;
                }
                self.last_inode_group=Some(self.group);
                self.inode_group_hint=self.group;
                let per=u32::from_le_bytes(self.superpage[1064..1068].try_into().unwrap());let relative=(self.number-1)%per;
                Claim::Inode(self.group,relative).admit(self.ranges.as_ref().ok_or(Error::State)?.hooks,self.journal.as_mut())?;
                self.table+=u64::from(relative/16);self.table_offset=(relative%16) as usize*256;
                let parent=self.parent.as_ref().ok_or(Error::State)?;let mut chosen=None;
                for i in 0..self.directory_pages{
                    let rc=unsafe{aluminos_ext4_directory_change(self.pages[i].bytes.as_mut_ptr().cast(),4096,parent.seed,self.inodes,parent.flags,self.name.as_ptr().cast(),self.name.len(),self.number,o.mode,1)};
                    if rc==0{chosen=Some(i);break}if rc!=-28{status(rc)?}
                }
                self.data_blocks.try_reserve_exact(self.directory_pages).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                self.data_blocks.extend(self.pages.iter().map(|p|p.block));
                if let Some(chosen)=chosen{let page=self.pages.swap_remove(chosen);self.pages.clear();self.pages.push(page);}else{
                    if parent.size%4096!=0||parent.size>=64*4096{return Err(Error::Unsupported)}
                    self.growth=true;self.root=parent.root;self.pages.clear();
                }
                self.add(self.bitmap_block,&bitmap)?;let descriptor=core::mem::take(&mut self.descriptor);self.descriptor_block=None;self.add(1+u64::from(self.group)/64,&descriptor)?;
                if child_data||self.growth{
                    self.group=if self.groups>0{self.block_group_hint%self.groups}else{0};self.groups_scanned=0;self.unsupported=false;self.stage=10;
                    if self.growth{
                        let parent=self.parent.as_ref().ok_or(Error::State)?;let depth=u16::from_le_bytes(self.root[6..8].try_into().unwrap()) as u32;
                        if depth>1{return Err(Error::Unsupported)}
                        if depth==0{self.leaf.try_reserve_exact(60).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.leaf.extend_from_slice(&self.root);}else{
                            let mut out=[0;3];let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                            let rc=unsafe{aluminos_ext4_extent_step(self.root.as_ptr().cast(),60,depth,depth,0,(parent.size/4096) as u32,parent.seed,valid,owner,out.as_mut_ptr())};
                            if rc!=2{status(rc)?;return Err(Error::Corrupt)}
                            if out[2]!=(1u64<<32){return Err(Error::Corrupt)}
                            self.leaf_block=Some(out[0]);self.leaf_key=out[1] as u32;self.submit(out[0],14)?;
                        }
                    }
                }else{self.stage=7}
            },
            7=>{
                if self.pending{if let Some(data)=self.read()?{self.add(self.expected/8,&data)?;}return Ok(None)}
                let parent=self.parent.as_ref().ok_or(Error::State)?;
                for block in [self.table,parent.disk_block]{if !self.pages.iter().any(|p|p.block==block){self.submit(block,7)?;return Ok(None)}}
                let ni=self.pages.iter().position(|p|p.block==self.table).ok_or(Error::State)?;
                let pi=self.pages.iter().position(|p|p.block==parent.disk_block).ok_or(Error::State)?;
                if self.pages[pi].bytes[parent.disk_offset..parent.disk_offset+256]!=parent.raw{return Err(Error::Corrupt)}
                if ni==pi&&self.table_offset==parent.disk_offset{return Err(Error::Corrupt)}
                let parent_number=parent.number;let parent_offset=parent.disk_offset;
                if !self.target.is_empty(){
                    let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                    status(unsafe{aluminos_ext4_symlink_inode(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.number,self.pages[ni].bytes[self.table_offset..self.table_offset+256].as_mut_ptr().cast(),256,o.uid,o.gid,o.generation,o.seconds,o.nanoseconds,self.target.as_ptr().cast(),self.target.len(),self.child,valid,owner)})?;
                    if self.child!=0{let mut block=[0;4096];block[..self.target.len()].copy_from_slice(&self.target);self.add(self.child,&block)?;}
                    status(unsafe{aluminos_ext4_namespace_touch(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,parent_number,self.pages[pi].bytes[parent_offset..parent_offset+256].as_mut_ptr().cast(),256,o.seconds,o.nanoseconds,1)})?;
                }else if o.mode&0xf000==0x4000{
                    let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                    status(unsafe{aluminos_ext4_directory_inode(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.number,self.pages[ni].bytes[self.table_offset..self.table_offset+256].as_mut_ptr().cast(),256,o.mode,o.uid,o.gid,o.generation,o.seconds,o.nanoseconds,self.child,valid,owner)})?;
                    let mut identity=[0;2];let mut tree=[0;60];
                    status(unsafe{aluminos_ext4_inode_tree(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.number,self.pages[ni].bytes[self.table_offset..self.table_offset+256].as_ptr().cast(),256,identity.as_mut_ptr(),tree.as_mut_ptr())})?;
                    validate_leaf(self.ranges.as_ref().ok_or(Error::State)?.hooks,&tree)?;
                    let mut block=[0;4096];status(unsafe{aluminos_ext4_directory_new(block.as_mut_ptr().cast(),4096,identity[0],self.inodes,self.number,parent_number)})?;
                    self.add(self.child,&block)?;
                    status(unsafe{aluminos_ext4_directory_parent(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,parent_number,self.pages[pi].bytes[parent_offset..parent_offset+256].as_mut_ptr().cast(),256,o.seconds,o.nanoseconds)})?;
                }else{
                    status(unsafe{aluminos_ext4_inode_new(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.number,self.pages[ni].bytes[self.table_offset..self.table_offset+256].as_mut_ptr().cast(),256,o.mode,o.uid,o.gid,o.generation,o.seconds,o.nanoseconds)})?;
                    status(unsafe{aluminos_ext4_namespace_touch(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,parent_number,self.pages[pi].bytes[parent_offset..parent_offset+256].as_mut_ptr().cast(),256,o.seconds,o.nanoseconds,1)})?;
                }
                if self.growth{
                    let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                    let size=self.parent.as_ref().ok_or(Error::State)?.size+4096;
                    status(unsafe{aluminos_ext4_directory_grow(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,parent_number,self.pages[pi].bytes[parent_offset..parent_offset+256].as_mut_ptr().cast(),256,self.root.as_ptr().cast(),size,1+u32::from(self.metadata!=0),o.seconds,o.nanoseconds,valid,owner)})?;
                }
                if let Some(j)=&self.journal{let mut dirty=[0;1024];status(unsafe{aluminos_ext4_recovery_update(j.superblock.as_ptr().cast(),self.superpage[1024..2048].as_ptr().cast(),self.capacity,dirty.as_mut_ptr().cast())})?;self.superpage[1024..2048].copy_from_slice(&dirty);}
                let primary=core::mem::take(&mut self.superpage);self.add(0,&primary)?;
                let device=self.device.take().ok_or(Error::State)?;
                if let Some(j)=self.journal.take(){self.commit=Some(j.bind(device).commit(&self.pages,o.seconds,o.nanoseconds)?);self.pages=Vec::new();self.stage=9;}
                else{self.writer=Some(OpenJournal::for_mount(device,self.ranges.as_ref().ok_or(Error::State)?.hooks)?);self.stage=8;}
            },
            // Block allocation shares staged descriptor pages with the inode
            // allocator: never reread and overwrite its uncommitted counters.
            10=>{
                if self.groups_scanned>=self.groups{return Err(if self.unsupported{Error::Unsupported}else{Error::NoSpace})}
                let block=1+u64::from(self.group)/64;
                if self.descriptor_block==Some(block){
                    self.read_block_bitmap()?;
                }else if let Some(page)=self.pages.iter().find(|p|p.block==block){
                    self.descriptor.clear();self.descriptor.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.descriptor.extend_from_slice(&page.bytes);self.descriptor_block=Some(block);self.read_block_bitmap()?;
                }else{self.submit(block,11)?;}
            },
            11=>if let Some(data)=self.read()?{self.descriptor=data;self.descriptor_block=Some(self.expected/8);self.read_block_bitmap()?;},
            12=>{
                let bitmap=if self.pending{self.read()?}else{
                    let page=self.pages.iter().find(|p|p.block==self.bitmap_block).ok_or(Error::State)?;
                    let mut data=Vec::new();data.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;data.extend_from_slice(&page.bytes);Some(data)
                };
                let Some(mut bitmap)=bitmap else{return Ok(None)};
                let offset=self.group as usize%64*64;
                let bg_flags=u16::from_le_bytes(self.descriptor[offset+18..offset+20].try_into().unwrap());
                let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                let mut desc_tmp=[0u8;64];
                let mut bmp_tmp=Vec::new();
                let (rc, initialized) = unsafe {
                    if (bg_flags & 2) != 0 {
                        desc_tmp.copy_from_slice(&self.descriptor[offset..offset+64]);
                        bmp_tmp.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
                        bmp_tmp.resize(4096, 0);
                        let init_rc=aluminos_ext4_bitmap_init_uninit(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_mut_ptr().cast(),64,bmp_tmp.as_mut_ptr().cast(),4096,valid,owner);
                        if init_rc != 0 {
                            (init_rc, false)
                        } else {
                            (aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,desc_tmp.as_ptr().cast(),bmp_tmp.as_ptr().cast(),1,valid,owner,&mut self.physical), true)
                        }
                    } else {
                        (aluminos_ext4_bitmap_find(self.superpage[1024..2048].as_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_ptr().cast(),bitmap.as_ptr().cast(),1,valid,owner,&mut self.physical), false)
                    }
                };
                if rc==-28||rc==-95{self.unsupported|=rc==-95;self.groups_scanned+=1;self.group=if self.group+1<self.groups{self.group+1}else{0};self.stage=10;return Ok(None)}status(rc)?;
                if initialized {
                    self.descriptor[offset..offset+64].copy_from_slice(&desc_tmp);
                    bitmap = bmp_tmp;
                }
                self.last_block_group=Some(self.group);
                self.block_group_hint=self.group;
                if self.pages.iter().any(|p|p.block==self.physical)||self.data_blocks.contains(&self.physical)||self.leaf_block==Some(self.physical)||self.child==self.physical||self.extension==self.physical{return Err(Error::Corrupt)}
                let per=u32::from_le_bytes(self.superpage[1056..1060].try_into().unwrap());
                let first=u32::try_from(self.physical-u64::from(self.group)*u64::from(per)).map_err(|_|Error::Corrupt)?;
                status(unsafe{aluminos_ext4_bitmap_change(self.superpage[1024..2048].as_mut_ptr().cast(),1024,self.capacity,self.group,self.descriptor[offset..offset+64].as_mut_ptr().cast(),64,bitmap.as_mut_ptr().cast(),4096,first,1,1,valid,owner)})?;
                Claim::Blocks(self.group,first,1).admit(self.ranges.as_ref().ok_or(Error::State)?.hooks,self.journal.as_mut())?;
                if let Some(page)=self.pages.iter_mut().find(|p|p.block==self.bitmap_block){page.bytes.copy_from_slice(&bitmap)}else{self.add(self.bitmap_block,&bitmap)?;}
                let block=1+u64::from(self.group)/64;
                if let Some(page)=self.pages.iter_mut().find(|p|p.block==block){page.bytes.copy_from_slice(&self.descriptor)}else{let data=core::mem::take(&mut self.descriptor);self.descriptor_block=None;self.add(block,&data)?;}
                if child_data&&self.child==0{self.child=self.physical}else if self.growth&&self.extension==0{self.extension=self.physical}else{self.metadata=self.physical}
                if self.growth&&self.extension==0{self.group=if self.groups>0{self.block_group_hint%self.groups}else{0};self.groups_scanned=0;self.unsupported=false;self.stage=10}else{self.stage=if self.growth{13}else{7}}
            },
            14=>if let Some(data)=self.read()?{self.leaf=data;self.stage=10;},
            13=>{
                let parent=self.parent.as_ref().ok_or(Error::State)?;let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
                if self.metadata!=0{
                    let mut leaf=[0;4096];status(unsafe{aluminos_ext4_extent_grow_root(self.root.as_mut_ptr().cast(),60,leaf.as_mut_ptr().cast(),4096,self.metadata,parent.seed,valid,owner)})?;
                    self.leaf.clear();self.leaf.try_reserve_exact(4096).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;self.leaf.extend_from_slice(&leaf);self.leaf_block=Some(self.metadata);self.leaf_key=0;
                }
                let rc=unsafe{aluminos_ext4_extent_insert(self.leaf.as_mut_ptr().cast(),self.leaf.len(),self.leaf_key,1u64<<32,parent.seed,(parent.size/4096) as u32,self.extension,1,0,valid,owner)};
                if rc==-95&&self.leaf_block.is_none(){self.group=if self.groups>0{self.block_group_hint%self.groups}else{0};self.groups_scanned=0;self.unsupported=false;self.stage=10;return Ok(None)}status(rc)?;
                validate_leaf(self.ranges.as_ref().ok_or(Error::State)?.hooks,&self.leaf)?;
                let seed=parent.seed;let flags=parent.flags;
                if let Some(block)=self.leaf_block{let data=core::mem::take(&mut self.leaf);self.add(block,&data)?;}else{self.root.copy_from_slice(&self.leaf);}
                let mut page=[0;4096];status(unsafe{aluminos_ext4_directory_empty(page.as_mut_ptr().cast(),4096,seed)})?;
                status(unsafe{aluminos_ext4_directory_change(page.as_mut_ptr().cast(),4096,seed,self.inodes,flags,self.name.as_ptr().cast(),self.name.len(),self.number,o.mode,1)})?;
                self.add(self.extension,&page)?;self.stage=7;
            },
            8=>if let Some(writer)=self.writer.as_mut().ok_or(Error::State)?.poll()?{self.commit=Some(writer.commit(&self.pages,o.seconds,o.nanoseconds)?);self.pages=Vec::new();self.writer=None;self.stage=9;},
            9=>return self.commit.as_mut().ok_or(Error::State)?.poll(),
            _=>return Err(Error::State),
        }Ok(None)
    }
}
