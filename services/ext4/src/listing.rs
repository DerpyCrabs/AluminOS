//! Bounded directory pages. Names are bytes; inode/type fields are directory
//! hints, not authority to bypass inode allocation or permission checks.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
use crate::{Error,FileId,Inode};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DirectoryCursor {pub(crate) file:FileId,pub(crate) version:u64,pub(crate) offset:u64}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DirectoryEntry {pub inode:u32,pub file_type:u8,pub name:Vec<u8>}
unsafe extern "C" {
    fn aluminos_ext4_directory_entries(data:*const c_void,len:usize,seed:u32,inodes:u32,flags:u32,start:u32,emit:extern "C" fn(*mut c_void,u32,u32,*const c_void,u32)->c_int,owner:*mut c_void,next:*mut u32)->c_int;
}
extern "C" fn emit(owner:*mut c_void,inode:u32,kind:u32,name:*const c_void,len:u32)->c_int{
    // SAFETY: C calls synchronously after validating the whole owned leaf;
    // owner is exclusive and no borrowed name escapes this callback.
    let entries=unsafe{&mut *owner.cast::<Vec<DirectoryEntry>>()};
    if len==0||len>255||kind>7||entries.len()>=32{return -22}
    let mut bytes=Vec::new();if bytes.try_reserve_exact(len as usize).is_err()||entries.try_reserve(1).is_err(){return -12}
    bytes.extend_from_slice(unsafe{core::slice::from_raw_parts(name.cast::<u8>(),len as usize)});
    entries.push(DirectoryEntry{inode,file_type:kind as u8,name:bytes});0
}
pub(crate) fn page(bytes:&[u8],inode:&Inode,inodes:u32,start:u32)->Result<(Vec<DirectoryEntry>,u32),Error>{
    let mut entries=Vec::new();let mut next=0;
    // SAFETY: owned leaf and live vector; callback never retains input pointers.
    let status=unsafe{aluminos_ext4_directory_entries(bytes.as_ptr().cast(),bytes.len(),inode.seed,inodes,inode.flags,start,emit,(&mut entries as *mut Vec<DirectoryEntry>).cast(),&mut next)};
    if status==-12{return Err(Error::Io(aluminos_block::Error::Resources))}crate::status(status)?;
    if next<=start||next>4096{return Err(Error::Corrupt)}Ok((entries,next))
}
