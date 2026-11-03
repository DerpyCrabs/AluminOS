//! Original bounded GA10x GMMU v2 builder for an externally owned address space.
//! Hardware facts: NVIDIA MIT dev_mmu.h and kern_gmmu_fmt_gp10x/ga10x.c, R615.
//! Callers retain admitted DMA backing and RM memory handles through quiescence.
#![forbid(unsafe_code)]

pub const TABLE_BYTES: usize = 5 * 4096;
pub const VA_BASE: u64 = 0x200000;
pub const VA_LIMIT: u64 = 1<<49;
pub const VA_BYTES: u64 = VA_LIMIT-VA_BASE;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Address, Overlap }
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
