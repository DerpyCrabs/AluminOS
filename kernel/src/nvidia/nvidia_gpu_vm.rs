//! Original bounded GA10x GMMU v2 builder for an externally owned address space.
//! Hardware facts: NVIDIA MIT dev_mmu.h and kern_gmmu_fmt_gp10x/ga10x.c, R615.
//! Callers retain admitted DMA backing and RM memory handles through quiescence.
#![forbid(unsafe_code)]

/// GA10X dual PD0: small[20:12], big[20:16], or 2 MiB huge PTE in PD0[28:21], MIT kern_gmmu_fmt_ga10x.c.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum LeafSize {Small4K,Big64K,Huge2M}
impl LeafSize {
    pub fn bytes(self)->u64 {match self {Self::Small4K=>4096,Self::Big64K=>65536,Self::Huge2M=>2<<20}}
    fn shift(self)->u32 {match self {Self::Small4K=>12,Self::Big64K=>16,Self::Huge2M=>21}}
    fn half(self)->u64 {match self {Self::Small4K=>8,Self::Big64K|Self::Huge2M=>0}}
    fn count(self)->u64 {match self {Self::Small4K=>512,Self::Big64K=>32,Self::Huge2M=>256}}
    fn opposite(self)->Self {match self {Self::Small4K=>Self::Big64K,Self::Big64K|Self::Huge2M=>Self::Small4K}}
}
#[cfg(test)]
pub const TABLE_BYTES: usize = 5 * 4096;
pub const VA_BASE: u64 = 0x200000;
pub const VA_LIMIT: u64 = 1<<49;
#[cfg(test)]
pub const VA_BYTES: u64 = VA_LIMIT-VA_BASE;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Address, Overlap }
/// Decode a non-leaf v2 directory in firmware-owned VRAM. Numeric decoding
/// supplies no write authority; unsupported apertures/large leaves fail closed.
pub fn vram_directory(raw:u64,framebuffer_bytes:u64)->Result<Option<u64>,Error> {
    if raw==0 {return Ok(None);}
    let mask=((1u64<<33)-1)&!255;
    if raw&! (mask|0xa)!=0 || raw&6!=2 {return Err(Error::Address);}
    let address=(raw&mask)<<4;
    if address==0 || address.checked_add(4096).is_none_or(|end|end>framebuffer_bytes) {return Err(Error::Bounds);}
    Ok(Some(address))
}
#[derive(Clone,Copy,Debug)]
pub enum Aperture { Vram, CoherentRam }
#[derive(Clone,Copy,Debug)]
pub struct Mapping {pub va:u64,pub physical:u64,pub bytes:u64,pub aperture:Aperture}

/// An unmapped VA interval that may not be used for ordinary allocations.
/// Reservations consume address space only, never physical/table storage.
#[derive(Clone,Copy,Debug)]
pub struct Reservation {pub va:u64,pub bytes:u64}
fn reserved_layout(mappings:&[Mapping],reserved:&[Reservation])->Result<[usize;4],Error> {
    let counts=layout(mappings)?;let mut previous=VA_BASE;let mut mapping=0;
    for r in reserved {
        let end=r.va.checked_add(r.bytes).ok_or(Error::Address)?;
        if r.va<VA_BASE || r.bytes==0 || (r.va|r.bytes)&4095!=0 || end>VA_LIMIT {return Err(Error::Address);}
        if r.va<previous {return Err(Error::Overlap);}
        previous=end;
        while mapping<mappings.len() && mappings[mapping].va+mappings[mapping].bytes<=r.va {mapping+=1;}
        if mapping<mappings.len() && mappings[mapping].va<end {return Err(Error::Overlap);}
    }
    Ok(counts)
}
pub fn table_bytes_reserved(mappings:&[Mapping],reserved:&[Reservation])->Result<usize,Error> {
    bytes(reserved_layout(mappings,reserved)?)
}

fn put(out:&mut [u8],offset:usize,value:u64) {out[offset..offset+8].copy_from_slice(&value.to_le_bytes());}
/// Count only populated prefixes at each directory level. The input is ordered,
/// so adjacent mappings can share tables without a heap allocation or a scan
/// over unpopulated virtual space. Physical DMA aperture limits are independent
/// of the GPU's 49-bit virtual address space.
fn layout(mappings:&[Mapping])->Result<[usize;4],Error> {
    if mappings.is_empty() {return Err(Error::Bounds);}
    let mut counts=[0usize;4];let mut last=[None;4];let mut previous_end=VA_BASE;
    for m in mappings {
        let physical_limit=match m.aperture {Aperture::Vram=>1<<37,Aperture::CoherentRam=>1<<40};
        if m.va<VA_BASE || m.physical==0 || m.bytes==0 || (m.va|m.physical|m.bytes)&4095!=0
            || m.va.checked_add(m.bytes).is_none_or(|end|end>VA_LIMIT)
            || m.physical.checked_add(m.bytes).is_none_or(|end|end>physical_limit) {return Err(Error::Address);}
        if m.va<previous_end {return Err(Error::Overlap);}
        previous_end=m.va+m.bytes;
        for (level,shift) in [47,38,29,21].into_iter().enumerate() {
            let first=m.va>>shift;let end=(previous_end-1)>>shift;
            let first=last[level].map_or(first,|old:u64|first.max(old+1));
            if first<=end {
                let added=usize::try_from(end-first+1).map_err(|_|Error::Bounds)?;
                counts[level]=counts[level].checked_add(added).ok_or(Error::Bounds)?;
            }
            last[level]=Some(end);
        }
    }
    Ok(counts)
}
fn bytes(counts:[usize;4])->Result<usize,Error> {
    counts.into_iter().try_fold(1usize,|sum,n|sum.checked_add(n).ok_or(Error::Bounds))?
        .checked_mul(4096).ok_or(Error::Bounds)
}
pub fn table_bytes(mappings:&[Mapping])->Result<usize,Error> {bytes(layout(mappings)?)}
/// Build a private, unpublished five-level tree. Every absent mapping remains
/// invalid, including gaps in high VA arenas. Caller retains the whole table
/// allocation through channel quiescence; this is not a live rebind operation.
/// Validation completes before touching output. Storage is grouped by level,
/// preserving the old single-PD0 layout for existing low-address callers.
pub fn build(out:&mut [u8],root:u64,mappings:&[Mapping])->Result<(),Error> {
    build_reserved(out,root,mappings,&[])
}
/// Validate all unmapped reservations before publishing any table bytes.
/// Callers retain the same reservations when rebuilding this address space.
pub fn build_reserved(out:&mut [u8],root:u64,mappings:&[Mapping],reserved:&[Reservation])->Result<(),Error> {
    let counts=reserved_layout(mappings,reserved)?;let size=bytes(counts)?;
    if out.len()!=size {return Err(Error::Bounds);}
    if root==0 || root&4095!=0 || root.checked_add(size as u64).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    out.fill(0);
    let mut next=[1,1+counts[0],1+counts[0]+counts[1],1+counts[0]+counts[1]+counts[2]];
    let mut last=[u64::MAX;4];let mut tables=[0usize;4];
    for m in mappings {
        let end=m.va+m.bytes;let mut va=m.va;
        while va<end {
            for (level,(shift,mask,stride,half)) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)].into_iter().enumerate() {
                let key=va>>shift;
                if last[level]==key {continue;}
                let parent=if level==0 {0} else {tables[level-1]};
                let child=next[level];next[level]+=1;
                // Coherent sysmem PDE, volatile: no stale cached table backing.
                put(out,parent*4096+((va>>shift)&mask) as usize*stride+half,
                    ((root+child as u64*4096)>>4)|0xc);
                tables[level]=child;last[level]=key;
            }
            let leaf_end=end.min((va|(1<<21)-1)+1);
            while va<leaf_end {
                let flags=match m.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>0xd};
                put(out,tables[3]*4096+((va>>12)&511) as usize*8,
                    ((m.physical+va-m.va)>>4)|flags);
                va+=4096;
            }
        }
    }
    Ok(())
}

/// Locate a 4 KiB PTE in an existing owned tree. This does not allocate missing
/// directories or confer authority to change a mapping. The caller must stop
/// users of the address space and invalidate translations after publication.
#[cfg(test)]
pub fn leaf_offset(root:u64,bytes:usize,va:u64,mut read:impl FnMut(usize)->Result<u64,Error>)->Result<usize,Error> {
    if root==0 || root&4095!=0 || bytes<4096 || bytes&4095!=0
        || root.checked_add(bytes as u64).is_none_or(|end|end>1<<40)
        || va<VA_BASE || va>=VA_LIMIT || va&4095!=0 {return Err(Error::Address);}
    let mut table=0usize;
    for (shift,mask,stride,half) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)] {
        let entry=read(table+((va>>shift)&mask) as usize*stride+half)?;
        // Only the coherent, volatile, small-page tree emitted by this owner.
        if entry&255!=12 || entry>>36!=0 {return Err(Error::Address);}
        let physical=(entry&!255)<<4;
        if physical<=root+table as u64 {return Err(Error::Address);}
        table=usize::try_from(physical.checked_sub(root).ok_or(Error::Address)?).map_err(|_|Error::Bounds)?;
        if table&4095!=0 || table.checked_add(4096).is_none_or(|end|end>bytes) {return Err(Error::Bounds);}
    }
    Ok(table+((va>>12)&511) as usize*8)
}

/// A leaf description, not a capability: the VM owner must retain its backing.
/// Kind values follow NVIDIA MIT TU102 dev_mmu.h. This owner emits
/// NV_MMU_VER2_PTE: KIND is bits 56..63, not the legacy PTE field at 36..43.
/// Raw-compressed leaves require a separately validated firmware policy and
/// retained compression-capable, scrubbed VRAM; the page is not that authority.
#[derive(Clone,Copy,Debug)]
pub struct Page {pub physical:u64,pub aperture:Aperture,pub kind:u8,pub raw_compressed:bool}
impl Page {
    pub fn coherent(physical:u64)->Self {Self {physical,aperture:Aperture::CoherentRam,kind:0,raw_compressed:false}}
    #[cfg(test)]
    pub fn entry(self)->Result<u64,Error> {self.entry_for(LeafSize::Small4K)}
    pub fn entry_for(self,size:LeafSize)->Result<u64,Error> {
        let (limit,flags)=match self.aperture {Aperture::Vram=>(1<<37,1),Aperture::CoherentRam=>(1<<40,13)};
        if self.physical==0 || self.physical&(size.bytes()-1)!=0 || self.physical.checked_add(size.bytes()).is_none_or(|end|end>limit) || if self.raw_compressed {size!=LeafSize::Big64K || !matches!(self.aperture,Aperture::Vram) || !matches!(self.kind,8|0xa..=0xe)}else{self.kind>6} {
            return Err(Error::Address);
        }
        // R615 kern_gmmu.c: physical-based raw mode uses hardware-managed tag 1.
        Ok((self.physical>>4)|flags|(u64::from(self.kind)<<56)|if self.raw_compressed {1<<36}else{0})
    }
}
#[cfg(test)]
pub fn page_entry(physical:u64,aperture:Aperture)->Result<u64,Error> {
    Page {physical,aperture,kind:0,raw_compressed:false}.entry()
}

/// Compare the complete old mapping, including aperture and image kind. An
/// equal physical address alone does not authorize replacing a different leaf.
#[cfg(test)]
pub fn leaf_transition(observed:u64,old:Option<Page>,new:Option<Page>)->Result<u64,Error> {
    leaf_transition_sized(observed,old,new,LeafSize::Small4K)
}
pub fn leaf_transition_sized(observed:u64,old:Option<Page>,new:Option<Page>,size:LeafSize)->Result<u64,Error> {
    if old.is_none() && new.is_none() {return Err(Error::Address);}
    let expected=old.map_or(Ok(0),|p|p.entry_for(size))?;
    let value=new.map_or(Ok(0),|p|p.entry_for(size))?;
    if observed!=expected {return Err(Error::Overlap);}
    Ok(value)
}

/// TU102/GA10x PF MMU port: coherent sysmem PDB, all VA for this PDB only,
/// system membar and global acknowledgement before the trigger clears.
/// Hardware fields: NVIDIA MIT published/turing/tu102/dev_vm.h.
pub fn invalidate_pdb(root:u64)->Result<[u32;3],Error> {
    if root==0 || root&4095!=0 || root>=1<<40 {return Err(Error::Address);}
    Ok([((root>>8) as u32)|2,0,(1<<31)|(1<<7)|(1<<6)|1])
}

/// Validate an idle coherent-RAM leaf transition before any store. None is an
/// absent PTE, not physical address zero. Numeric addresses convey no ownership.
#[cfg(test)]
pub fn page_transition(observed:u64,old:Option<u64>,new:Option<u64>)->Result<u64,Error> {
    leaf_transition(observed,old.map(Page::coherent),new.map(Page::coherent))
}

/// Storage remains owned until VM quiescence. allocate returns a new zeroed
/// directory; read/write reject physical addresses outside owned table pages.
pub trait Tables {
    fn read(&self,address:u64)->Result<u64,Error>;
    fn write(&mut self,address:u64,value:u64)->Result<(),Error>;
    fn allocate(&mut self)->Result<u64,Error>;
}

/// A short-lived walk over an idle VM. Directory pages are never reclaimed
/// during this borrow, and only leaf entries can be changed through the batch.
/// Cache the owned 2 MiB leaf-table path, never the leaf contents themselves.
pub struct LeafBatch<'a,T:Tables> {
    tables:&'a mut T,
    root:u64,
    cached:Option<(u64,u64)>,size:LeafSize,
}
impl<'a,T:Tables> LeafBatch<'a,T> {
    #[cfg(test)]
    pub fn new(tables:&'a mut T,root:u64)->Result<Self,Error> {
        if root==0 || root&4095!=0 || root>=1<<40 {return Err(Error::Address);}
        Self::with_size(tables,root,LeafSize::Small4K)
    }
    pub fn with_size(tables:&'a mut T,root:u64,size:LeafSize)->Result<Self,Error> {
        if root==0 || root&4095!=0 || root>=1<<40 {return Err(Error::Address);}
        Ok(Self {tables,root,cached:None,size})
    }
    fn entry(&mut self,va:u64,create:bool)->Result<Option<(u64,u64)>,Error> {
        if va<VA_BASE || va>=VA_LIMIT || va&(self.size.bytes()-1)!=0 {return Err(Error::Address);}
        let region=va>>21;let offset=((va>>self.size.shift())&(self.size.count()-1))*8;
        let address=if let Some((_,base))=self.cached.filter(|(cached,_)|*cached==region) {
            base+offset
        }else {
            let Some(address)=walk_leaf_sized(self.tables,self.root,va,create,self.size)? else {return Ok(None)};
            self.cached=Some((region,address-offset));
            address
        };
        // Still validate ownership and read the current complete PTE on every
        // access, including a second mutation of the same VA within this batch.
        Ok(Some((address,self.tables.read(address)?)))
    }
    pub fn replace(&mut self,va:u64,old:Option<Page>,new:Option<Page>)->Result<(),Error> {
        leaf_transition_sized(old.map_or(Ok(0),|p|p.entry_for(self.size))?,old,new,self.size)?;
        let (address,observed)=self.entry(va,old.is_none() && new.is_some())?.ok_or(Error::Address)?;
        let value=leaf_transition_sized(observed,old,new,self.size)?;
        self.tables.write(address,value)
    }
    pub fn is_unmapped(&mut self,va:u64)->Result<bool,Error> {
        Ok(self.entry(va,false)?.is_none_or(|(_,value)|value==0))
    }
}

/// Grow a small-page path in an idle VM. On failure, the caller must keep the
/// queue stopped: already published empty directories remain owned, not freed.
/// This deliberately does not reclaim directories when a leaf is unmapped.
#[cfg(test)]
pub fn grow_leaf(tables:&mut impl Tables,root:u64,va:u64,create:bool)->Result<u64,Error> {
    walk_leaf(tables,root,va,create)?.ok_or(Error::Address)
}
/// An absent directory is an unmapped address, distinct from malformed or
/// foreign table storage. This read-only walk never allocates directories.
#[cfg(test)]
pub fn lookup_leaf(tables:&mut impl Tables,root:u64,va:u64)->Result<Option<u64>,Error> {
    walk_leaf(tables,root,va,false)
}
#[cfg(test)]
fn walk_leaf(tables:&mut impl Tables,root:u64,va:u64,create:bool)->Result<Option<u64>,Error> {
    walk_leaf_sized(tables,root,va,create,LeafSize::Small4K)
}
/// Change PD0 granularity only when every opposite leaf is absent. Directory
/// storage remains owned even after its pointer is retired; caller invalidates
/// this PDB before any queue resumes or address/backing can be reused.
pub fn walk_leaf_sized(tables:&mut impl Tables,root:u64,va:u64,create:bool,size:LeafSize)->Result<Option<u64>,Error> {
    if size==LeafSize::Huge2M || root==0 || root&4095!=0 || root>=1<<40 || va<VA_BASE || va>=VA_LIMIT || va&(size.bytes()-1)!=0 {return Err(Error::Address);}
    let mut table=root;let mut visited=[0u64;5];visited[0]=root;
    for (level,(shift,mask,stride,half)) in [(47,3,8,0),(38,511,8,0),(29,511,8,0),(21,255,16,8)].into_iter().enumerate() {
        let half=if level==3 {size.half()}else{half};
        if level==3 {
            let other_at=table+((va>>21)&255)*16+size.opposite().half();
            let other=tables.read(other_at)?;
            if other!=0 {
                if other&255!=12 || other>>36!=0 {return Err(Error::Address);}
                let other_table=(other&!255)<<4;
                if visited[..=level].contains(&other_table) {return Err(Error::Overlap);}
                for index in 0..size.opposite().count() {
                    if tables.read(other_table+index*8)?!=0 {return Err(Error::Overlap);}
                }
                if create {tables.write(other_at,0)?;}
            }
        }
        let at=table+((va>>shift)&mask)*stride+half;
        let entry=tables.read(at)?;
        let child=if entry==0 {
            if !create {return Ok(None);}
            let child=tables.allocate()?;
            if child==0 || child&4095!=0 || child>=1<<40 || visited[..=level].contains(&child) {return Err(Error::Address);}
            // Allocation is fully initialized before making it GPU-reachable.
            tables.write(at,(child>>4)|12)?;child
        }else {
            if entry&255!=12 || entry>>36!=0 {return Err(Error::Address);}
            (entry&!255)<<4
        };
        if visited[..=level].contains(&child) {return Err(Error::Overlap);}
        visited[level+1]=child;table=child;
    }
    let leaf=table+((va>>size.shift())&(size.count()-1))*8;
    tables.read(leaf)?; // ownership of the final table is checked too
    Ok(Some(leaf))
}
