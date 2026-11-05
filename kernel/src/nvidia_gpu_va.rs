//! Native GPU virtual-address reservations. No page tables or backing ownership.
//! The VM owner releases a lease only after unmapping and invalidating its users.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use core::{ops::Range,sync::atomic::{AtomicU64,Ordering}};

#[derive(Debug,PartialEq,Eq)]
pub enum Error {Invalid,Overlap,Exhausted,Foreign}
#[derive(Debug)]
pub struct Lease {id:u64,address:u64,bytes:u64}
impl Lease {
    pub fn identity(&self)->u64 {self.id}
    pub fn address(&self)->u64 {self.address}
    pub fn bytes(&self)->u64 {self.bytes}
}
struct Region {id:u64,start:u64,end:u64}
pub struct Space {range:Range<u64>,regions:Vec<Region>}
// Globally unique lease IDs prevent stale or cross-VM releases, even when two
// spaces happen to allocate identical address ranges. Exhaustion never wraps.
static NEXT_ID:AtomicU64=AtomicU64::new(1);
fn valid(range:&Range<u64>)->bool {range.start<range.end && (range.start|range.end)&4095==0}
fn align(value:u64,alignment:u64)->Option<u64> {value.checked_add(alignment-1).map(|v|v&!(alignment-1))}
impl Space {
    pub fn new(range:Range<u64>,excluded:impl IntoIterator<Item=Range<u64>>)->Result<Self,Error> {
        if !valid(&range) || range.end>1<<49 {return Err(Error::Invalid);}
        let mut space=Self {range,regions:Vec::new()};
        for r in excluded {
            if !valid(&r) || r.start<space.range.start || r.end>space.range.end {return Err(Error::Invalid);}
            space.regions.try_reserve(1).map_err(|_|Error::Exhausted)?;
            space.regions.push(Region {id:0,start:r.start,end:r.end});
        }
        space.regions.sort_unstable_by_key(|r|r.start);
        if space.regions.windows(2).any(|w|w[0].end>w[1].start) {return Err(Error::Overlap);}
        Ok(space)
    }
    /// Bounds allow callers to express engine address limits without imposing
    /// them on the whole 49-bit VM. Fixed allocations never silently relocate.
    pub fn allocate(&mut self,bytes:u64,alignment:u64,bounds:Range<u64>,fixed:Option<u64>)->Result<Lease,Error> {
        if bytes==0 || bytes&4095!=0 || alignment<4096 || !alignment.is_power_of_two() || !valid(&bounds) {
            return Err(Error::Invalid);
        }
        let start=self.range.start.max(bounds.start);let end=self.range.end.min(bounds.end);
        if start>=end {return Err(Error::Exhausted);}
        let mut address=if let Some(at)=fixed {
            if at<start || at&(alignment-1)!=0 {return Err(Error::Invalid);} at
        }else {align(start,alignment).ok_or(Error::Exhausted)?};
        for r in &self.regions {
            if r.end<=address {continue;}
            let limit=address.checked_add(bytes).filter(|v|*v<=end).ok_or(Error::Exhausted)?;
            if limit<=r.start {break;}
            if fixed.is_some() {return Err(Error::Overlap);}
            address=align(r.end,alignment).ok_or(Error::Exhausted)?;
        }
        let limit=address.checked_add(bytes).filter(|v|*v<=end).ok_or(Error::Exhausted)?;
        self.regions.try_reserve(1).map_err(|_|Error::Exhausted)?;
        let id=NEXT_ID.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|Error::Exhausted)?;
        let index=self.regions.partition_point(|r|r.start<address);
        self.regions.insert(index,Region {id,start:address,end:limit});
        Ok(Lease {id,address,bytes})
    }
    /// Validate a live lease before deriving a GPU address from a subrange.
    pub fn subrange(&self,lease:&Lease,offset:u64,bytes:u64)->Result<Range<u64>,Error> {
        if !self.regions.iter().any(|r|r.id==lease.id) {return Err(Error::Foreign);}
        if bytes==0 || (offset|bytes)&4095!=0 || offset.checked_add(bytes).is_none_or(|end|end>lease.bytes) {
            return Err(Error::Invalid);
        }
        Ok(lease.address+offset..lease.address+offset+bytes)
    }
    /// Replace a retired client's identity while retaining its address range.
    /// Physical mapping/backing lifetime remains the VM owner's responsibility.
    pub fn renew(&mut self,lease:&Lease)->Result<Lease,Error> {
        let region=self.regions.iter_mut().find(|r|r.id==lease.id).ok_or(Error::Foreign)?;
        let id=NEXT_ID.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).map_err(|_|Error::Exhausted)?;
        region.id=id;
        Ok(Lease {id,address:lease.address,bytes:lease.bytes})
    }
    /// This releases address reservation only, not physical storage. The caller
    /// must revoke all GPU translations before making the range reusable.
    pub fn release(&mut self,lease:&Lease)->Result<(),Error> {
        let index=self.regions.iter().position(|r|r.id==lease.id).ok_or(Error::Foreign)?;
        self.regions.remove(index);Ok(())
    }
}
