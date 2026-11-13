//! Physical VRAM delegated by firmware, excluding already-owned scanout ranges.
//! Leases are returned only after GPU unmap/invalidation and RM unregistration.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use crate::nvidia_gpu_va::{Space,Lease,Error};
pub struct Arena {regions:Vec<(core::ops::Range<u64>,bool,Space)>,total:u64,free:u64}
impl Arena {
    pub fn new(ranges:[(u64,u64,bool);16])->Result<Self,Error> {
        let mut regions=Vec::new();let mut total=0u64;
        for (start,end,support_compressed) in ranges {
            if start==end {continue;}
            if start>end || (start|end)&65535!=0 || end>1<<37 {return Err(Error::Invalid);}
            // Physical zero is not representable by the native render PTE API.
            let range=start.max(65536)..end;
            if range.start==range.end {continue;}
            if regions.iter().any(|(old,_,_):&(core::ops::Range<u64>,bool,Space)|range.start<old.end && old.start<range.end) {return Err(Error::Overlap);}
            regions.try_reserve(1).map_err(|_|Error::Exhausted)?;
            total=total.checked_add(range.end-range.start).ok_or(Error::Invalid)?;
            let space=Space::new(range.clone(),core::iter::empty())?;
            regions.push((range,support_compressed,space));
        }
        if total==0 {return Err(Error::Exhausted);}
        Ok(Self {regions,total,free:total})
    }
    pub fn capacity(&self)->(u64,u64) {(self.total,self.free)}
    pub fn allocate(&mut self,bytes:u64,alignment:u64)->Result<Lease,Error> {
        self.allocate_filtered(bytes,alignment,false)
    }
    /// Select firmware-capable physical storage only; this does not enable
    /// compression or establish tag initialization, mapping or scrub safety.
    /// The returned lease has exactly the ordinary retirement obligations.
    pub fn allocate_compression_capable(&mut self,bytes:u64,alignment:u64)->Result<Lease,Error> {
        self.allocate_filtered(bytes,alignment,true)
    }
    fn allocate_filtered(&mut self,bytes:u64,alignment:u64,require_compressed:bool)->Result<Lease,Error> {
        if bytes==0 || bytes&4095!=0 || alignment<4096 || !alignment.is_power_of_two() {return Err(Error::Invalid);}
        let bytes=bytes.checked_add(65535).ok_or(Error::Invalid)?&!65535;
        for (range,support_compressed,space) in &mut self.regions {
            if require_compressed && !*support_compressed {continue;}
            match space.allocate(bytes,alignment.max(65536),range.clone(),None) {
                Ok(lease)=>{self.free-=bytes;return Ok(lease);},
                Err(Error::Exhausted)=>{},Err(e)=>return Err(e),
            }
        }
        Err(Error::Exhausted)
    }
    pub fn release(&mut self,lease:&Lease)->Result<(),Error> {
        for (range,_,space) in &mut self.regions {
            if range.contains(&lease.address()) {space.release(lease)?;self.free+=lease.bytes();return Ok(());}
        }
        Err(Error::Foreign)
    }
}
