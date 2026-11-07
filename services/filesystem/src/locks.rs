// SPDX-License-Identifier: MIT
//! Bounded advisory byte-range locks. The caller serializes this table and
//! authenticates both file identity and owner; numeric IDs are not authority.
//! No allocation, I/O, waiting or implicit lock release occurs here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File { pub storage:u64, pub object:u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Read, Write }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range { first:u64, last:u64 }
impl Range {
    /// Zero length means through all future EOF positions, not the current size.
    pub fn new(first:u64,length:u64)->Option<Self>{
        Some(Self{first,last:if length==0{u64::MAX}else{first.checked_add(length-1)?}})
    }
    pub fn first(self)->u64{self.first}
    pub fn last(self)->u64{self.last}
    fn overlaps(self,b:Self)->bool{self.first<=b.last && b.first<=self.last}
    fn touches(self,b:Self)->bool{self.first<=b.last.saturating_add(1) && b.first<=self.last.saturating_add(1)}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lock { pub file:File, pub owner:u64, pub range:Range, pub kind:Kind }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Conflict(Lock), Capacity }
#[derive(Clone)]
pub struct Table<const N:usize> { entries:[Option<Lock>;N] }
impl<const N:usize> Default for Table<N>{fn default()->Self{Self{entries:[None;N]}}}
impl<const N:usize> Table<N>{
    pub fn entries(&self)->impl Iterator<Item=Lock>+'_ {self.entries.iter().flatten().copied()}
    pub fn conflict(&self,file:File,owner:u64,range:Range,kind:Kind)->Option<Lock>{
        self.entries().filter(|e|e.file==file && e.owner!=owner && e.range.overlaps(range)
            && (kind==Kind::Write || e.kind==Kind::Write)).min_by_key(|e|(e.range.first,e.owner))
    }
    /// Atomic nonblocking replacement of this owner's locks in the requested
    /// range. Failure leaves every old lock intact, including on split overflow.
    pub fn set(&mut self,file:File,owner:u64,mut range:Range,kind:Option<Kind>)->Result<(),Error>{
        if let Some(kind)=kind {
            if let Some(lock)=self.conflict(file,owner,range,kind){return Err(Error::Conflict(lock))}
            // Merge first so a full table can extend a lock without a spare slot.
            loop {
                let old=range;
                for e in self.entries().filter(|e|e.file==file && e.owner==owner && e.kind==kind){
                    if range.touches(e.range){range.first=range.first.min(e.range.first);range.last=range.last.max(e.range.last)}
                }
                if old==range{break}
            }
        }
        let mut candidate=Self::default();let mut used=0;
        let mut push=|lock:Lock|->Result<(),Error>{
            let slot=candidate.entries.get_mut(used).ok_or(Error::Capacity)?;*slot=Some(lock);used+=1;Ok(())
        };
        if let Some(kind)=kind{push(Lock{file,owner,range,kind})?}
        for e in self.entries(){
            if e.file!=file || e.owner!=owner || !e.range.overlaps(range){push(e)?;continue}
            if e.range.first<range.first{push(Lock{range:Range{first:e.range.first,last:range.first-1},..e})?}
            if e.range.last>range.last{push(Lock{range:Range{first:range.last+1,last:e.range.last},..e})?}
        }
        *self=candidate;Ok(())
    }
    /// POSIX adapters call this when *any* descriptor for this inode closes.
    /// OFD-style adapters instead allocate an owner per open description.
    pub fn release_file(&mut self,file:File,owner:u64){
        for e in &mut self.entries{if e.is_some_and(|e|e.file==file && e.owner==owner){*e=None}}
    }
    pub fn release_owner(&mut self,owner:u64){
        for e in &mut self.entries{if e.is_some_and(|e|e.owner==owner){*e=None}}
    }
}
