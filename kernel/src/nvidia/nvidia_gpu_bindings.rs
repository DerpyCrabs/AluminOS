//! Planned GPU VA bindings. This ledger describes references, never DMA authority.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Mapping {pub offset:u64,pub bytes:u64,pub memory:u64,pub memory_offset:u64}
#[derive(Debug,PartialEq,Eq)]
pub enum Error {Invalid,NoMemory}
pub struct Bindings {bytes:u64,entries:Vec<Mapping>}
pub struct Change {pub removed:Vec<Mapping>,next:Vec<Mapping>}
impl Bindings {
    pub fn new(bytes:u64)->Result<Self,Error> {
        if bytes==0 || bytes&4095!=0 {return Err(Error::Invalid);}
        Ok(Self {bytes,entries:Vec::new()})
    }
    pub fn entries(&self)->&[Mapping] {&self.entries}
    pub fn references(&self,memory:u64)->bool {self.entries.iter().any(|m|m.memory==memory)}
    /// All allocation and bounds validation precede page-table mutation. The
    /// owner retains old/new backing until invalidation, then commits the plan.
    pub fn replace(&self,offset:u64,bytes:u64,memory:Option<(u64,u64,u64)>)->Result<Change,Error> {
        let end=offset.checked_add(bytes).filter(|end|bytes!=0 && (offset|bytes)&4095==0 && *end<=self.bytes).ok_or(Error::Invalid)?;
        if let Some((id,at,size))=memory {
            if id==0 || at&4095!=0 || at.checked_add(bytes).is_none_or(|end|end>size) {return Err(Error::Invalid);}
        }
        let mut next=Vec::new();let mut removed=Vec::new();
        next.try_reserve(self.entries.len().checked_add(2).ok_or(Error::NoMemory)?).map_err(|_|Error::NoMemory)?;
        removed.try_reserve(self.entries.len()).map_err(|_|Error::NoMemory)?;
        for m in &self.entries {
            let limit=m.offset+m.bytes;
            if limit<=offset || m.offset>=end {next.push(*m);continue;}
            let start=m.offset.max(offset);let stop=limit.min(end);
            removed.push(Mapping {offset:start,bytes:stop-start,memory:m.memory,memory_offset:m.memory_offset+start-m.offset});
            if m.offset<start {next.push(Mapping {bytes:start-m.offset,..*m});}
            if stop<limit {next.push(Mapping {offset:stop,bytes:limit-stop,memory_offset:m.memory_offset+stop-m.offset,..*m});}
        }
        if let Some((id,at,_))=memory {next.push(Mapping {offset,bytes,memory:id,memory_offset:at});}
        next.sort_unstable_by_key(|m|m.offset);
        Ok(Change {removed,next})
    }
    /// Must be the plan prepared from this unchanged ledger while exclusively
    /// borrowed by its VM owner. No page-table operation may remain in flight.
    pub fn commit(&mut self,change:Change) {self.entries=change.next;}
    #[allow(dead_code)]
    pub fn covers(&self,offset:u64,bytes:u64)->bool {
        let Some(end)=offset.checked_add(bytes).filter(|end|bytes!=0 && *end<=self.bytes) else{return false;};
        let mut at=offset;
        for m in &self.entries {
            if m.offset+m.bytes<=at {continue;}
            if m.offset>at {return false;}
            at=(m.offset+m.bytes).min(end);
            if at==end {return true;}
        }
        false
    }
}
