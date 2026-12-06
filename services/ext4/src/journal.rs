//! Bounded JBD2 record preparation using Linux commit helpers.
//! Encoded bytes alone grant no device authority and promise no durability.
extern crate alloc;
use alloc::vec::Vec;
use core::ffi::{c_int,c_void};
use crate::{Error,status};
#[repr(C)]
pub struct JournalBlock {pub block:u64,pub bytes:[u8;4096]}
#[repr(C,align(8))]
struct Record([u8;4096]);
const _:()=assert!(core::mem::size_of::<Record>()==4096);
unsafe extern "C" {
    fn aluminos_jbd2_encode(features:u32,sequence:u32,uuid:*const u8,volume:u64,
        blocks:*const JournalBlock,count:usize,seconds:u64,nanoseconds:u32,
        output:*mut c_void,length:usize)->c_int;
}
pub struct EncodedTransaction {records:Vec<Record>}
impl EncodedTransaction {
    pub(crate) fn empty() -> Self { Self { records: Vec::new() } }
    /// Copies up to 240 complete blocks (fits in one 4 KiB JBD2 descriptor).
    /// Body records must become durable before the commit record; checkpoint
    /// and journal reuse require another barrier. No device I/O is performed.
    pub fn prepare(features:u32,sequence:u32,uuid:&[u8;16],volume:u64,
        blocks:&[JournalBlock],seconds:u64,nanoseconds:u32)->Result<Self,Error> {
        if blocks.is_empty()||blocks.len()>240{return Err(Error::Unsupported);}
        let count=blocks.len()+2;
        let mut records=Vec::new();records.try_reserve_exact(count).map_err(|_|Error::Io(aluminos_block::Error::Resources))?;
        for _ in 0..count {records.push(Record([0;4096]));}
        // SAFETY: repr(C) input and aligned contiguous output are separate owned
        // buffers of exact sizes; C retains no pointers and does not mutate input.
        status(unsafe {aluminos_jbd2_encode(features,sequence,uuid.as_ptr(),volume,blocks.as_ptr(),blocks.len(),seconds,nanoseconds,records.as_mut_ptr().cast(),count*4096)})?;
        Ok(Self{records})
    }
    pub fn body_blocks(&self)->usize {self.records.len()-1}
    pub fn body(&self,index:usize)->Option<&[u8;4096]> {
        if index>=self.body_blocks(){return None;}
        Some(&self.records[index].0)
    }
    pub fn commit(&self)->&[u8;4096] {&self.records[self.records.len()-1].0}
}
