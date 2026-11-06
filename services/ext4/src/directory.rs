//! Read-only name lookup qualification; indexed directories remain a separate gate.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use core::ffi::{c_int,c_void};
use crate::{Error,FileEvent,InspectFile,ReservedRanges};
unsafe extern "C" {
    fn aluminos_ext4_directory_find(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,result:*mut u32)->c_int;
}
pub struct InspectDirectory<D:BlockDevice> {reader:InspectFile<D>,name:Vec<u8>,found:Option<u32>,terminal:bool,successful:bool}
impl<D:BlockDevice> InspectDirectory<D> {
    pub fn start(device:D,number:u32,name:&[u8])->Result<Self,Error> {
        Self::validate_name(name)?;
        Self::with_reader(InspectFile::directory(device,number)?,name)
    }
    pub(crate) fn admitted(device:D,ranges:ReservedRanges,name:&[u8])->Result<Self,Error> {
        Self::with_reader(InspectFile::admitted_directory(device,ranges,2)?,name)
    }
    pub(crate) fn owned(device:D,ranges:ReservedRanges,name:&[u8],journal:&crate::file::JournalLease)->Result<Self,Error>{
        Self::with_reader(InspectFile::owned_directory(device,ranges,2,journal)?,name)
    }
    pub(crate) fn into_admitted(self)->Result<(D,ReservedRanges),Error> {self.reader.into_admitted()}
    fn validate_name(name:&[u8])->Result<(),Error> {
        if name.is_empty() || name.len()>255 || name.iter().any(|&b|b==0||b==b'/') {return Err(Error::Unsupported);}Ok(())
    }
    pub(crate) fn next_directory(self,name:&[u8])->Result<Self,Error> {
        Self::validate_name(name)?;
        if !self.successful {return Err(Error::State);}
        Self::with_reader(self.reader.next_inode(self.found.ok_or(Error::State)?,true)?,name)
    }
    pub(crate) fn with_reader(reader:InspectFile<D>,name:&[u8])->Result<Self,Error> {
        Self::validate_name(name)?;
        let mut owned=Vec::new();owned.try_reserve_exact(name.len()).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        owned.extend_from_slice(name);
        Ok(Self{reader,name:owned,found:None,terminal:false,successful:false})
    }
    /// Open the verified match on this same volume, rechecking allocation and
    /// inode checksum. No device or cached range map is supplied by the caller.
    pub fn open_file(self)->Result<InspectFile<D>,Error> {
        if !self.successful {return Err(Error::State);}
        self.reader.next_file(self.found.ok_or(Error::State)?)
    }
    pub(crate) fn open_directory(self)->Result<InspectFile<D>,Error> {
        if !self.successful {return Err(Error::State);}
        self.reader.next_inode(self.found.ok_or(Error::State)?,true)
    }
    pub fn poll(&mut self)->Result<Option<u32>,Error> {
        if self.terminal {return Err(Error::State);}
        let result=self.step();
        if matches!(result,Ok(Some(_))) {self.successful=true;}
        if !matches!(result,Ok(None)) {self.terminal=true;}
        result
    }
    fn step(&mut self)->Result<Option<u32>,Error> {
        match self.reader.poll()? {
            None=>Ok(None),
            Some(FileEvent::End)=>self.found.map(Some).ok_or(Error::NotFound),
            Some(FileEvent::Chunk{bytes,..})=>{
                let (seed,flags,inodes)=self.reader.directory_context()?;
                let mut number=0;
                // SAFETY: all inputs live through this call, with an exclusive
                // scalar output. The C boundary copies and bounds-checks the block.
                let status=unsafe {aluminos_ext4_directory_find(bytes.as_ptr().cast(),bytes.len(),seed,inodes,flags,self.name.as_ptr().cast(),self.name.len(),&mut number)};
                if status==0 {
                    if self.found.replace(number).is_some(){return Err(Error::Corrupt);}
                } else if status != -2 {crate::status(status)?;}
                Ok(None)
            }
        }
    }
}
