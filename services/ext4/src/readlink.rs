//! Read one admitted symlink without creating a writable file capability.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,ReadInode,ReservedRanges,status};
use super::{JournalLease,valid};
unsafe extern "C" {
    fn aluminos_ext4_symlink_view(s:*const c_void,len:usize,capacity:u64,number:u32,data:*const c_void,length:usize,valid:extern "C" fn(*mut c_void,u64,u32)->c_int,owner:*mut c_void,physical:*mut u64)->c_int;
}
pub(crate) fn target(bytes:&[u8])->Result<Vec<u8>,Error>{
    if bytes.is_empty()||bytes.len()>4095||bytes.contains(&0){return Err(Error::Unsupported)}
    let mut out=Vec::new();out.try_reserve_exact(bytes.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;out.extend_from_slice(bytes);Ok(out)
}
pub(crate) struct ReadLink<D:BlockDevice>{reader:Option<ReadInode<D>>,device:Option<D>,ranges:Option<ReservedRanges>,physical:u64,length:usize,done:bool,inline:Option<Vec<u8>>}
impl<D:BlockDevice> ReadLink<D>{
    pub(crate) fn start(device:D,ranges:ReservedRanges,number:u32,journal:Option<&JournalLease>)->Result<Self,Error>{
        if number==ranges.journal{return Err(Error::Unsupported)}
        let reader=if let Some(j)=journal{ReadInode::start_owned(device,number,&j.superblock,false)?}else{ReadInode::start(device,number)?};
        Ok(Self{reader:Some(reader),device:None,ranges:Some(ranges),physical:0,length:0,done:false,inline:None})
    }
    pub(crate) fn from_inode(device:D,ranges:ReservedRanges,inode:crate::Inode,s:&[u8])->Result<Self,Error>{
        let mut op=Self{reader:None,device:Some(device),ranges:Some(ranges),physical:0,length:0,done:false,inline:None};op.admit(inode,s)?;Ok(op)
    }
    fn admit(&mut self,inode:crate::Inode,s:&[u8])->Result<(),Error>{
        if inode.mode&0xf000!=0xa000{self.done=true;return Err(Error::NotSymlink)}
        let capacity=self.device.as_ref().ok_or(Error::State)?.geometry().sectors*512;
        let owner=(self.ranges.as_ref().ok_or(Error::State)? as *const ReservedRanges).cast_mut().cast();
        let rc=unsafe{aluminos_ext4_symlink_view(s.as_ptr().cast(),s.len(),capacity,inode.number,inode.raw.as_ptr().cast(),256,valid,owner,&mut self.physical)};if rc==-95{self.done=true;}status(rc)?;
        self.length=inode.size as usize;
        if self.physical==0{self.inline=Some(target(&inode.root[..self.length])?);}else{self.device.as_mut().ok_or(Error::State)?.try_read(self.physical*8,8).map_err(Error::Io)?;}Ok(())
    }
    #[cfg(test)]
    pub(crate) fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if self.done{return Err(Error::State)}
        if self.inline.is_some(){return Ok(crate::ProgressState::Ready)}
        if let Some(reader)=&mut self.reader{return reader.prepare_progress()}
        crate::prepare_device_progress(self.device.as_mut().ok_or(Error::State)?)
    }
    pub(crate) fn poll(&mut self)->Result<Option<Vec<u8>>,Error>{
        if self.done{return Err(Error::State)}
        if let Some(bytes)=self.inline.take(){self.done=true;return Ok(Some(bytes))}
        if let Some(reader)=&mut self.reader{
            let Some(inode)=reader.poll()?else{return Ok(None)};
            let (device,s)=self.reader.take().ok_or(Error::State)?.into_parts();self.device=Some(device);self.admit(inode,&s)?;
            if let Some(bytes)=self.inline.take(){self.done=true;return Ok(Some(bytes))}return Ok(None)

        }
        let Some(completion)=self.device.as_mut().ok_or(Error::State)?.poll().map_err(Error::Io)?else{return Ok(None)};
        let Completion::Read{sector,data}=completion else{return Err(Error::Corrupt)};
        if sector!=self.physical*8||data.len()!=4096||data[self.length]!=0||data[..self.length].contains(&0){return Err(Error::Corrupt)}
        let result=target(&data[..self.length])?;self.done=true;Ok(Some(result))
    }
    pub(crate) fn into_parts(mut self)->Result<(D,ReservedRanges),Error>{
        if !self.done{return Err(Error::State)}Ok((self.device.take().ok_or(Error::State)?,self.ranges.take().ok_or(Error::State)?))
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;
    struct Device;
    impl BlockDevice for Device {
        fn geometry(&self)->aluminos_block::Geometry{panic!("inline link accessed device")}
        fn queue_depth(&self)->usize{1}
        fn max_transfer_sectors(&self)->u32{8}
        fn supports_flush(&self)->bool{false}
        fn try_read(&mut self,_:u64,_:u32)->Result<(),aluminos_block::Error>{panic!("inline read")}
        fn try_write(&mut self,_:u64,_:&[u8])->Result<(),aluminos_block::Error>{panic!("write")}
        fn try_flush(&mut self)->Result<(),aluminos_block::Error>{panic!("flush")}
        fn poll(&mut self)->Result<Option<Completion>,aluminos_block::Error>{panic!("inline poll")}
        fn prepare_wait(&mut self)->Result<bool,aluminos_block::Error>{panic!("inline arm")}
    }
    #[test]
    fn inline_target_is_ready_and_readiness_does_not_take_it(){
        let mut link=ReadLink{reader:None,device:Some(Device),ranges:None,physical:0,length:3,done:false,inline:Some(Vec::from(&b"foo"[..]))};
        assert_eq!(link.prepare_progress(),Ok(crate::ProgressState::Ready));
        assert_eq!(link.prepare_progress(),Ok(crate::ProgressState::Ready));
        assert_eq!(link.poll(),Ok(Some(Vec::from(&b"foo"[..]))));
        assert_eq!(link.prepare_progress(),Err(Error::State));
    }
}
