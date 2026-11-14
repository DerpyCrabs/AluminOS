extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::{BlockDevice,Completion};
use core::ffi::{c_int,c_void};
use crate::{Error,status};
unsafe extern "C" {
    fn aluminos_ext4_inode_snapshot(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,metadata:*mut u64,tree:*mut u32,root:*mut u8)->c_int;
    fn aluminos_ext4_orphan_view(s:*const c_void,len:usize,capacity:u64,number:u32,raw:*const c_void,length:usize,out:*mut u64,root:*mut c_void)->c_int;
    fn aluminos_ext4_inode_location(s:*const c_void,len:usize,capacity:u64,number:u32,out:*mut u64)->c_int;
    fn aluminos_ext4_inode_group(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,out:*mut u64)->c_int;
    fn aluminos_ext4_journal_inode_allocated(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,bitmap:*const c_void,length:usize)->c_int;
    fn aluminos_ext4_inode_allocated(s:*const c_void,len:usize,capacity:u64,number:u32,descriptor:*const c_void,bitmap:*const c_void,length:usize)->c_int;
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
    group:u32, index:u32, inode_block:u64,recovery:bool,owned:Option<(Vec<u8>,bool)>,cached:Option<(Inode,Vec<u8>)>,
}
impl<D:BlockDevice> ReadInode<D> {
    pub fn start(mut device:D,number:u32)->Result<Self,Error> {
        if number==0 { return Err(Error::NotFound); }
        if device.max_transfer_sectors()<8 { return Err(Error::Unsupported); }
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        if capacity<2048 { return Err(Error::Corrupt); }
        device.try_read(2,2).map_err(Error::Io)?;
        Ok(Self {device,capacity,number,phase:Phase::Super,expected:(2,1024),superblock:Vec::new(),descriptor:[0;64],group:0,index:0,inode_block:0,recovery:false,owned:None,cached:None})
    }
    pub(crate) fn start_recovery(device:D,number:u32)->Result<Self,Error> {let mut op=Self::start(device,number)?;op.recovery=true;Ok(op)}
    pub(crate) fn start_owned(device:D,number:u32,superblock:&[u8],orphan:bool)->Result<Self,Error>{
        let mut original=Vec::new();original.try_reserve_exact(superblock.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;original.extend_from_slice(superblock);
        let mut op=Self::start(device,number)?;op.owned=Some((original,orphan));Ok(op)
    }
    /// A session snapshot may bypass repeated inode decoding only after the
    /// ordinary on-disk superblock authority check. Mutations clear this cache.
    pub(crate) fn with_cached(mut self,inode:Option<(Inode,Vec<u8>)>)->Self{
        self.cached=inode.filter(|(i,_)|i.number==self.number);
        self
    }
    /// Only subsequent path components in the same serialized resolution.
    /// The first inode must use start_owned to validate current disk authority.
    pub(crate) fn start_admitted(device:D,number:u32,superblock:&[u8],orphan:bool)->Result<Self,Error>{
        let mut original=Vec::new();original.try_reserve_exact(superblock.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;original.extend_from_slice(superblock);
        if number==0 {return Err(Error::NotFound)}
        if device.max_transfer_sectors()<8 {return Err(Error::Unsupported)}
        let capacity=device.geometry().sectors.checked_mul(512).ok_or(Error::Corrupt)?;
        if capacity<2048 {return Err(Error::Corrupt)}
        // Resolution holds the session against mutations; its first inode
        // already compared the retained superblock with the disk.
        let view=crate::recovery::inspection_view(&original,capacity)?;
        let mut op=Self{device,capacity,number,phase:Phase::Super,expected:(0,0),superblock:Vec::new(),descriptor:[0;64],group:0,index:0,inode_block:0,recovery:false,owned:Some((original,orphan)),cached:None};
        op.start_group(view)?;Ok(op)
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
    fn start_group(&mut self,data:Vec<u8>)->Result<(),Error> {
        let mut out=[0;3];
        // SAFETY: live owned input and exclusive output; C retains no pointers.
        status(unsafe {aluminos_ext4_inode_location(data.as_ptr().cast(),data.len(),self.capacity,self.number,out.as_mut_ptr())})?;
        self.group=u32::try_from(out[0]).map_err(|_|Error::Corrupt)?;
        self.index=u32::try_from(out[2]).map_err(|_|Error::Corrupt)?;
        self.superblock=data;
        self.submit(out[1],Phase::Group)
    }
    /// Arm the current metadata request without consuming its completion.
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if self.phase==Phase::Terminal{return Err(Error::State)}
        crate::prepare_device_progress(&mut self.device)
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
        let Completion::Read {sector,data}=done else {return Err(Error::Corrupt);};
        if (sector,data.len())!=self.expected {return Err(Error::Corrupt);}
        // SAFETY for these calls: all input pointers reference owned buffers
        // alive throughout the call, descriptor and inode slices have exact
        // lengths, output arrays are exclusive; C retains no pointers.
        match self.phase {
            Phase::Super=>{
                let mut data=data.into_vec().map_err(Error::Io)?;
                if let Some((actual,_))=&self.owned {if &data!=actual{return Err(Error::Corrupt)}data=crate::recovery::inspection_view(actual,self.capacity)?;}
                if self.recovery {data=crate::recovery::inspection_view(&data,self.capacity)?;}
                if let Some((inode,authority))=self.cached.take(){if data!=authority{return Err(Error::Corrupt)}self.superblock=data;return Ok(Some(inode))}
                self.start_group(data)?;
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
                let raw=&data[offset..offset+256];
                if let Some((actual,true))=&self.owned{
                    let metadata=crate::metadata::decode(&self.superblock,self.capacity,self.number,raw)?;
                    let mut values=[0u64;5];let mut root=[0u8;60];
                    status(unsafe{aluminos_ext4_orphan_view(actual.as_ptr().cast(),actual.len(),self.capacity,self.number,raw.as_ptr().cast(),raw.len(),values.as_mut_ptr(),root.as_mut_ptr().cast())})?;
                    return Ok(Some(Inode{metadata,number:self.number,mode:values[0] as u16,size:values[1],flags:values[2] as u32,seed:values[3] as u32,root,disk_block:self.inode_block,disk_offset:offset,raw:raw.try_into().unwrap()}));
                }
                let mut values=[0u64;16];let mut tree=[0u32;2];let mut root=[0u8;60];
                status(unsafe {aluminos_ext4_inode_snapshot(self.superblock.as_ptr().cast(),self.superblock.len(),self.capacity,self.number,raw.as_ptr().cast(),raw.len(),values.as_mut_ptr(),tree.as_mut_ptr(),root.as_mut_ptr())})?;
                let metadata=crate::metadata::from_values(self.number,values);
                return Ok(Some(Inode {metadata,number:self.number,mode:metadata.mode,size:metadata.size,root,seed:tree[0],flags:tree[1],disk_block:self.inode_block,disk_offset:offset,raw:raw.try_into().unwrap()}));
            }
            Phase::Terminal=>return Err(Error::State),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod owned_tests {
    extern crate std;
    use std::format;
    use super::*;
    use std::{fs::File,io::{Read,Seek,SeekFrom},rc::Rc,cell::RefCell};
    struct Disk {file:File,requests:Rc<RefCell<Vec<(u64,u32)>>>,pending:Option<(u64,u32)>,bad:usize,clean:Vec<u8>}
    impl BlockDevice for Disk {
        fn geometry(&self)->aluminos_block::Geometry {aluminos_block::Geometry{sectors:self.file.metadata().unwrap().len()/512,read_only:true}}
        fn queue_depth(&self)->usize{1}
        fn max_transfer_sectors(&self)->u32{8}
        fn supports_flush(&self)->bool{true}
        fn try_read(&mut self,s:u64,n:u32)->Result<(),aluminos_block::Error>{assert!(self.pending.replace((s,n)).is_none());self.requests.borrow_mut().push((s,n));Ok(())}
        fn try_write(&mut self,_:u64,_:&[u8])->Result<(),aluminos_block::Error>{panic!("write")}
        fn try_flush(&mut self)->Result<(),aluminos_block::Error>{panic!("flush")}
        fn poll(&mut self)->Result<Option<Completion>,aluminos_block::Error>{
            let Some((sector,n))=self.pending.take() else{return Ok(None)};
            let mut data=std::vec![0;n as usize*512];self.file.seek(SeekFrom::Start(sector*512)).unwrap();self.file.read_exact(&mut data).unwrap();
            if sector==2 && n==2 {data.copy_from_slice(&self.clean)}
            if self.requests.borrow().len()==self.bad{data.fill(0)}
            Ok(Some(Completion::Read{sector,data:data.into()}))
        }
    }
    #[test]
    fn owned_lookup_skips_super_read_and_preserves_metadata_and_corruption_checks(){
        for number in [2,12,17] {for bad in 0..=3 {
            let run=|owned:bool|{
                let mut file=File::open(std::env::var_os("ALUMINOS_EXT4_RECOVERY_IMAGE").unwrap()).unwrap();
                let mut sb=[0;1024];file.seek(SeekFrom::Start(1024)).unwrap();file.read_exact(&mut sb).unwrap();
                let requests=Rc::new(RefCell::new(Vec::new()));
                let clean=crate::recovery::inspection_view(&sb,file.metadata().unwrap().len()).unwrap();
                let disk=Disk{file,requests:requests.clone(),pending:None,clean,bad:if bad==0{0}else{bad+usize::from(!owned)}};
                let mut op=if owned{ReadInode::start_admitted(disk,number,&sb,false)}else{ReadInode::start(disk,number)}.unwrap();
                let result=loop{match op.poll(){Ok(None)=>{},Ok(Some(i))=>break Ok((i.metadata,i.raw,i.root,i.disk_block,i.disk_offset)),Err(e)=>break Err(e)}};
                let reads=requests.borrow().clone();(result,reads)
            };
            let (plain,reads)=run(false);let (owned,owned_reads)=run(true);
            assert_eq!(format!("{plain:?}"),format!("{owned:?}"),"inode={number} corrupt-stage={bad}");
            assert_eq!(reads[0],(2,2));assert_eq!(&reads[1..],owned_reads.as_slice());
        }}
    }
}
