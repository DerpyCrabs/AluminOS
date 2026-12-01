//! Offline Xe-LPG four-level, 48-bit PPGTT construction in CPU-owned pages.
//! Intel gen12_pte_encode / gen8_pde_encode: 4-KiB system RAM, no local memory
//! or large pages. The caller must retain DMA ownership and publish only after
//! success. This does not edit a live address space or invalidate GPU TLBs.
#![forbid(unsafe_code)]
pub const PAGE:usize=4096;
const DMA_LIMIT:u64=1<<40; // admitted Intel DMA-domain limit
#[derive(Debug,Clone,Copy)]
pub struct Mapping{pub gpu:u64,pub dma:u64,pub bytes:u64,pub writable:bool,pub pat:u8}
/// Unallocated pages of this VA reservation read from one retained zero page.
/// The caller must zero that page before publication and never write it while
/// GPU-visible. Explicit mappings overlay it; fallback leaves are read-only.
#[derive(Debug,Clone,Copy)]
pub struct ZeroRange{pub gpu:u64,pub bytes:u64,pub page_dma:u64}
#[derive(Debug,PartialEq,Eq)]
pub enum Error{Arena,Address,Cache,Overlap,Capacity}
fn range(base:u64,bytes:u64,limit:u64)->Result<core::ops::Range<u64>,Error>{
    if base%4096!=0 || bytes==0 || bytes%4096!=0{return Err(Error::Address);}
    let end=base.checked_add(bytes).filter(|end|*end<=limit).ok_or(Error::Address)?;
    Ok(base..end)
}
fn word(bytes:&[u8],index:usize)->u64{u64::from_le_bytes(bytes[index*8..index*8+8].try_into().unwrap())}
fn put(bytes:&mut[u8],index:usize,value:u64){bytes[index*8..index*8+8].copy_from_slice(&value.to_le_bytes());}
fn overlaps(a:&core::ops::Range<u64>,b:&core::ops::Range<u64>)->bool{a.start<b.end && b.start<a.end}
/// `dma` is the contiguous arena's DMA address, not its CPU or GGTT address.
/// Returns the number of used table pages. Unmapped leaves remain not-present.
/// A Capacity error can leave a partial CPU-only tree; it must not be published.
pub fn build(arena:&mut[u8],dma:u64,mappings:&[Mapping])->Result<usize,Error>{
    build_with_zero(arena,dma,mappings,None)
}
/// Build a replacement CPU-only tree, optionally reserving a zero-backed VA
/// range for command prefetch. Publishing/replacing it still requires a
/// separately proven idle/TLB protocol; this function never edits live tables.
pub fn build_with_zero(arena:&mut[u8],dma:u64,mappings:&[Mapping],zero:Option<ZeroRange>)->Result<usize,Error>{
    let pages = build_tree(arena, dma, mappings, zero)?;
    arena[pages * PAGE..].fill(0);
    Ok(pages)
}

// A replacement publishes only the reachable prefix. Clear each page before
// inserting any entries so staging can be reused even after a failed build.
fn build_tree(arena:&mut[u8],dma:u64,mappings:&[Mapping],zero:Option<ZeroRange>)->Result<usize,Error>{
    if arena.len()<PAGE || arena.len()%PAGE!=0 || dma==0{return Err(Error::Arena);}
    let backing=range(dma,arena.len() as u64,DMA_LIMIT)?;
    let zero_page=if let Some(zero)=zero {
        range(zero.gpu,zero.bytes,1<<48)?;
        let page=range(zero.page_dma,PAGE as u64,DMA_LIMIT)?;
        if zero.page_dma==0{return Err(Error::Address);}
        if overlaps(&page,&backing){return Err(Error::Overlap);}
        Some(page)
    }else{None};
    for (i,m) in mappings.iter().enumerate(){
        let gpu=range(m.gpu,m.bytes,1<<48)?;
        let physical=range(m.dma,m.bytes,DMA_LIMIT)?;
        if m.dma==0{return Err(Error::Address);}
        // These are precisely the programmed PAT entries, not arbitrary PTE bits.
        if m.pat>4{return Err(Error::Cache);}
        if overlaps(&physical,&backing){return Err(Error::Overlap);}
        if zero_page.as_ref().is_some_and(|page|overlaps(&physical,page)){return Err(Error::Overlap);}
        for other in &mappings[..i]{
            if overlaps(&gpu,&(other.gpu..other.gpu+other.bytes)){return Err(Error::Overlap);}
        }
    }
    arena[..PAGE].fill(0);let mut used=1;
    let mut shared_zero_table=None;
    if let Some(zero)=zero {
        let end=zero.gpu+zero.bytes;
        let mut gpu=zero.gpu;
        while gpu<end {
            let directory=directory_start(arena,dma,&mut used,gpu)?;
            let first=((gpu>>12)&511) as usize;
            let count=(512-first).min(((end-gpu)/4096) as usize);
            let table=if count==512 {
                if let Some(table)=shared_zero_table {
                    table
                } else {
                    let table=allocate_table(arena,&mut used)?;
                    shared_zero_table=Some(table);
                    for entry in 0..512 {put(arena,table*512+entry,zero.page_dma|0x19);}
                    table
                }
            } else {
                let table=allocate_table(arena,&mut used)?;
                for entry in first..first+count {put(arena,table*512+entry,zero.page_dma|0x19);}
                table
            };
            put(arena,directory+((gpu>>21)&511) as usize,dma+table as u64*4096|3);
            gpu+=count as u64*4096;
        }
    }
    for m in mappings {
        let pat=((m.pat as u64&1)<<3)|((m.pat as u64&2)<<3)|((m.pat as u64&4)<<5);
        let mut offset=0;
        while offset<m.bytes {
            let gpu=m.gpu+offset;
            let directory=directory_start(arena,dma,&mut used,gpu)?;
            let slot=directory+((gpu>>21)&511) as usize;
            let mut table=child_table(arena,dma,&mut used,slot)?;
            if Some(table)==shared_zero_table {
                let private=allocate_table(arena,&mut used)?;
                arena.copy_within(table*PAGE..(table+1)*PAGE,private*PAGE);
                put(arena,slot,dma+private as u64*4096|3);
                table=private;
            }
            let first=((gpu>>12)&511) as usize;
            let count=(512-first).min(((m.bytes-offset)/4096) as usize);
            for entry in first..first+count {
                put(arena,table*512+entry,(m.dma+offset)|pat|1|if m.writable{2}else{0});
                offset+=4096;
            }
        }
    }
    Ok(used)
}
fn allocate_table(arena:&mut[u8],used:&mut usize)->Result<usize,Error>{
    if *used>=arena.len()/PAGE{return Err(Error::Capacity);}
    let table=*used;
    arena[table*PAGE..(table+1)*PAGE].fill(0);
    *used+=1;
    Ok(table)
}
fn child_table(arena:&mut[u8],dma:u64,used:&mut usize,slot:usize)->Result<usize,Error>{
    let entry=word(arena,slot);
    if entry!=0{return Ok(((entry&!4095)-dma) as usize/PAGE);}
    let table=allocate_table(arena,used)?;
    put(arena,slot,dma+table as u64*4096|3);
    Ok(table)
}
fn directory_start(arena:&mut[u8],dma:u64,used:&mut usize,gpu:u64)->Result<usize,Error>{
    let mut table=0;
    for shift in [39,30] {
        table=child_table(arena,dma,used,table*512+((gpu>>shift)&511) as usize)?;
    }
    Ok(table*512)
}

/// Serialized owner protocol for replacing a retired context's address space.
/// Implementations retain both old and new payload backing, acknowledge context
/// disable, clean every reachable table page, and await heavy TLB invalidation.
/// Success leaves the context disabled; only the queue owner may resume it.
pub trait UpdateIo {
    type Error;
    type Disabled;
    type Invalidated;
    fn disable(&mut self)->Result<Self::Disabled,Self::Error>;
    fn publish(&mut self,tables:&[u8])->Result<(),Self::Error>;
    fn invalidate(&mut self)->Result<Self::Invalidated,Self::Error>;
}

#[derive(Debug,PartialEq,Eq)]
pub enum UpdateError<E>{Lost,Build(Error),Io(E)}

/// A failed hardware transition is terminal, including an uncertain disable.
/// Validation failures occur before touching hardware and remain retryable.
#[derive(Default)]
pub struct Updates{lost:bool}
impl Updates {
    pub fn replace<I:UpdateIo>(&mut self,io:&mut I,staging:&mut[u8],dma:u64,
        mappings:&[Mapping],zero:Option<ZeroRange>)
        ->Result<(I::Disabled,I::Invalidated),UpdateError<I::Error>> {
        if self.lost{return Err(UpdateError::Lost);}
        let pages=build_tree(staging,dma,mappings,zero).map_err(UpdateError::Build)?;
        // Set before the first possible hardware side effect. Neither a failed
        // publish nor a missing acknowledgment permits retry or reclamation.
        self.lost=true;
        let disabled=io.disable().map_err(UpdateError::Io)?;
        io.publish(&staging[..pages*PAGE]).map_err(UpdateError::Io)?;
        let invalidated=io.invalidate().map_err(UpdateError::Io)?;
        self.lost=false;
        Ok((disabled,invalidated))
    }
}
