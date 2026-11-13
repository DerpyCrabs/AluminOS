extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,status};
unsafe extern "C" {
    fn aluminos_ext4_orphan_view(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,out:*mut u64,root:*mut c_void)->c_int;
    fn aluminos_ext4_inode_tree(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,out:*mut u32,root:*mut u8)->c_int;
    fn aluminos_ext4_inode_location(s:*const c_void,len:usize,capacity:u64,number:u32,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_group(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_journal_inode_allocated(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,bitmap:*const c_void,length:usize)->c_int;
    fn aluminos_ext4_inode_allocated(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,bitmap:*const c_void,length:usize)->c_int;
    fn aluminos_ext4_inode_view(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,out:*mut u64)->c_int;
}
/// Verified metadata, not yet a mounted-filesystem capability. Its identity
/// must be attached to a volume owner before exposing it through NativeServices.
#[derive(Clone,Debug)]
pub struct Inode { pub(crate) metadata:crate::Metadata, pub number:u32, pub mode:u16, pub size:u64, pub(crate) root:[u8;60], pub(crate) seed:u32, pub(crate) flags:u32, pub(crate) disk_block:u64, pub(crate) disk_offset:usize, pub(crate) raw:[u8;256] }
impl Inode {pub fn metadata(&self)->crate::Metadata{self.metadata}}
#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase { Super, Group, Bitmap, Inode, Terminal }
pub struct ReadInode<D:BlockDevice> {
    device:D, capacity:u64, number:u32, phase:Phase,
    expected:(u64,usize), superblock:Vec<u8>, descriptor:[u8;64],
    group:u32, index:u32, inode_block:u64,recovery:bool,owned:Option<(Vec<u8>,bool)>,
}
impl<D:BlockDevice> ReadInode<D> {
    pub fn start(mut device:D,number:u32)->Result<Self,Error> {
        if number==0 { return Err(Error::NotFound); }
        if device.max_transfer_sectors()<8 { return Err(Error::Unsupported); }
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        if capacity<2048 { return Err(Error::Corrupt); }
        device.try_read(2,2).map_err(Error::Io)?;
        Ok(Self {device,capacity,number,phase:Phase::Super,expected:(2,1024),superblock:Vec::new(),descriptor:[0;64],group:0,index:0,inode_block:0,recovery:false,owned:None})
    }
    pub(crate) fn start_recovery(device:D,number:u32)->Result<Self,Error> {let mut op=Self::start(device,number)?;op.recovery=true;Ok(op)}
    pub(crate) fn start_owned(device:D,number:u32,superblock:&[u8],orphan:bool)->Result<Self,Error>{
        let mut original=Vec::new();original.try_reserve_exact(superblock.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;original.extend_from_slice(superblock);
        let mut op=Self::start(device,number)?;op.owned=Some((original,orphan));Ok(op)
    }
    pub(crate) fn metadata(&self)->(&[u8],u64){(&self.superblock,self.capacity)}
    pub(crate) fn into_device(self)->D { self.device }
    pub(crate) fn into_parts(self)->(D,Vec<u8>) {(self.device,self.superblock)}
    fn submit(&mut self,block:u64,phase:Phase)->Result<(),Error> {
        let sector=block.checked_mul(8).ok_or(Error::Corrupt)?;
        if sector.checked_add(8).is_none_or(|end| end>self.capacity/512) {return Err(Error::Corrupt);}
        self.device.try_read(sector,8).map_err(Error::Io)?;
        self.expected=(sector,4096);self.phase=phase;Ok(())
    }
    pub fn poll(&mut self)->Result<Option<Inode>,Error> {
        if matches!(self.phase,Phase::Terminal) {return Err(Error::State);}
        // Consume immediately ready metadata stages in this invocation. There
        // are only four stages; a pending device completion returns at once.
        // Cached reads must not require an outer scheduler turn per stage.
        for _ in 0..4 {
            let phase=self.phase;
            let result=self.advance();
            if result.is_err() || matches!(result,Ok(Some(_))) {
                self.phase=Phase::Terminal;return result
            }
            if self.phase==phase {return result}
        }
        Ok(None)
    }
    fn advance(&mut self)->Result<Option<Inode>,Error> {
        let Some(done)=self.device.poll().map_err(Error::Io)? else {return Ok(None);};
        let Completion::Read {sector,mut data}=done else {return Err(Error::Corrupt);};
        if (sector,data.len())!=self.expected {return Err(Error::Corrupt);}
        // SAFETY for these calls: all input pointers reference owned buffers
        // alive throughout the call, descriptor and inode slices have exact
        // lengths, output arrays are exclusive; C retains no pointers.
        match self.phase {
            Phase::Super=>{
                if let Some((actual,_))=&self.owned {if &data!=actual{return Err(Error::Corrupt)}data=crate::recovery::inspection_view(actual,self.capacity)?;}
                if self.recovery {data=crate::recovery::inspection_view(&data,self.capacity)?;}
                let mut out=[0;3];
                status(unsafe {aluminos_ext4_inode_location(data.as_ptr().cast(),data.len(),self.capacity,self.number,out.as_mut_ptr())})?;
                self.group=u32::try_from(out[0]).map_err(|_|Error::Corrupt)?;
                self.index=u32::try_from(out[2]).map_err(|_|Error::Corrupt)?;
                self.superblock=data;
                self.submit(out[1],Phase::Group)?;
            }
            Phase::Group=>{
                let offset=(self.group as usize%64)*64;
                self.descriptor.copy_from_slice(&data[offset..offset+64]);
                let mut out=[0;2];
                status(unsafe {aluminos_ext4_inode_group(self.superblock.as_ptr().cast(),1024,self.capacity,self.number,self.descriptor.as_ptr().cast(),out.as_mut_ptr())})?;
                self.inode_block=out[0];self.submit(out[1],Phase::Bitmap)?;
            }
            Phase::Bitmap=>{
                let check=if self.recovery{aluminos_ext4_journal_inode_allocated}else{aluminos_ext4_inode_allocated};
                status(unsafe {check(self.superblock.as_ptr().cast(),1024,self.capacity,self.number,self.descriptor.as_ptr().cast(),data.as_ptr().cast(),data.len())})?;
                self.submit(self.inode_block,Phase::Inode)?;
            }
            Phase::Inode=>{
                let offset=(self.index as usize%16)*256;
                let raw=&data[offset..offset+256];let mut out=[0;2];
                let metadata=crate::metadata::decode(&self.superblock,self.capacity,self.number,raw)?;
                if let Some((actual,true))=&self.owned{
                    let mut values=[0u64;5];let mut root=[0u8;60];
                    status(unsafe{aluminos_ext4_orphan_view(actual.as_ptr().cast(),actual.len(),self.capacity,self.number,raw.as_ptr().cast(),raw.len(),values.as_mut_ptr(),root.as_mut_ptr().cast())})?;
                    return Ok(Some(Inode{metadata,number:self.number,mode:values[0] as u16,size:values[1],flags:values[2] as u32,seed:values[3] as u32,root,disk_block:self.inode_block,disk_offset:offset,raw:raw.try_into().unwrap()}));
                }
                status(unsafe {aluminos_ext4_inode_view(self.superblock.as_ptr().cast(),1024,self.capacity,self.number,raw.as_ptr().cast(),raw.len(),out.as_mut_ptr())})?;
                let mut tree=[0u32;2];let mut root=[0u8;60];
                status(unsafe {aluminos_ext4_inode_tree(self.superblock.as_ptr().cast(),1024,self.capacity,self.number,raw.as_ptr().cast(),raw.len(),tree.as_mut_ptr(),root.as_mut_ptr())})?;
                return Ok(Some(Inode {metadata,number:self.number,mode:out[0] as u16,size:out[1],root,seed:tree[0],flags:tree[1],disk_block:self.inode_block,disk_offset:offset,raw:raw.try_into().unwrap()}));
            }
            Phase::Terminal=>return Err(Error::State),
        }
        Ok(None)
    }
}
