//! Inode snapshots decoded by the pinned Linux ext4 routines.
use core::ffi::{c_int,c_void};
use crate::Error;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Timestamp {pub seconds:i64,pub nanoseconds:u32}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Metadata {pub inode:u32,pub generation:u32,pub mode:u16,pub uid:u32,pub gid:u32,pub links:u32,pub size:u64,pub sectors:u64,pub accessed:Timestamp,pub modified:Timestamp,pub changed:Timestamp,pub created:Option<Timestamp>}
unsafe extern "C" {fn aluminos_ext4_inode_stat(s:*const c_void,slen:usize,capacity:u64,number:u32,raw:*const c_void,len:usize,out:*mut u64)->c_int;}
pub(crate) fn decode(superblock:&[u8],capacity:u64,number:u32,raw:&[u8])->Result<Metadata,Error>{
    let mut values=[0u64;16];
    // SAFETY: C bounds-checks both live slices; no borrowed pointers escape.
    crate::status(unsafe{aluminos_ext4_inode_stat(superblock.as_ptr().cast(),superblock.len(),capacity,number,raw.as_ptr().cast(),raw.len(),values.as_mut_ptr())})?;
    Ok(from_values(number,values))
}
pub(crate) fn from_values(number:u32,values:[u64;16])->Metadata {
    let time=|i:usize|Timestamp{seconds:values[i] as i64,nanoseconds:values[i+1] as u32};
    Metadata{inode:number,generation:values[6] as u32,mode:values[0] as u16,uid:values[1] as u32,gid:values[2] as u32,links:values[3] as u32,size:values[4],sectors:values[5],accessed:time(7),modified:time(9),changed:time(11),created:(values[15]!=0).then(||time(13))}
}
