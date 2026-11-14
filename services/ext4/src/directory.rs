//! Read-only name lookup qualification; indexed directories remain a separate gate.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_block::BlockDevice;
use core::ffi::{c_int,c_void};
use crate::{Error,FileEvent,InspectFile,ReservedRanges};
unsafe extern "C" {
    fn aluminos_ext4_directory_find(data:*const c_void,length:usize,seed:u32,inodes:u32,flags:u32,name:*const c_void,name_len:usize,result:*mut u32)->c_int;
}
#[derive(Clone,Copy)]
pub(crate) enum LookupStep { Pending, Progress, Complete(u32) }
pub struct InspectDirectory<D:BlockDevice> {reader:InspectFile<D>,name:Vec<u8>,found:Option<u32>,terminal:bool,successful:bool}
impl<D:BlockDevice> InspectDirectory<D> {
    pub fn start(device:D,number:u32,name:&[u8])->Result<Self,Error> {
        Self::validate_name(name)?;
        Self::with_reader(InspectFile::directory(device,number)?,name)
    }
    pub(crate) fn into_admitted(self)->Result<(D,ReservedRanges),Error> {self.reader.into_admitted()}
    fn validate_name(name:&[u8])->Result<(),Error> {
        if name.is_empty() || name.len()>255 || name.iter().any(|&b|b==0||b==b'/') {return Err(Error::Unsupported);}Ok(())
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
    pub fn prepare_progress(&mut self)->Result<crate::ProgressState,Error>{
        if self.terminal{return Err(Error::State)}
        self.reader.prepare_progress()
    }
    pub fn poll(&mut self)->Result<Option<u32>,Error> {
        match self.poll_step()? {
            LookupStep::Pending|LookupStep::Progress=>Ok(None),
            LookupStep::Complete(number)=>Ok(Some(number)),
        }
    }
    pub(crate) fn poll_step(&mut self)->Result<LookupStep,Error> {
        if self.terminal {return Err(Error::State);}
        let result=self.step();
        if matches!(result,Ok(LookupStep::Complete(_))) {self.successful=true;}
        if !matches!(result,Ok(LookupStep::Pending|LookupStep::Progress)) {self.terminal=true;}
        result
    }
    fn step(&mut self)->Result<LookupStep,Error> {
        match self.reader.poll()? {
            None=>Ok(LookupStep::Pending),
            Some(FileEvent::End)=>self.found.map(LookupStep::Complete).ok_or(Error::NotFound),
            Some(FileEvent::Chunk{bytes,..})=>{
                let (seed,flags,inodes)=self.reader.directory_context()?;
                let mut number=0;
                // SAFETY: all inputs live through this call, with an exclusive
                // scalar output. The C boundary copies and bounds-checks the block.
                let status=unsafe {aluminos_ext4_directory_find(bytes.as_ptr().cast(),bytes.len(),seed,inodes,flags,self.name.as_ptr().cast(),self.name.len(),&mut number)};
                if status==0 {
                    if self.found.replace(number).is_some(){return Err(Error::Corrupt);}
                } else if status != -2 {crate::status(status)?;}
                Ok(LookupStep::Progress)
            }
        }
    }
}
