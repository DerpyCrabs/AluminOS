//! Original bounded GA10x GMMU v2 builder for an externally owned address space.
//! Hardware facts: NVIDIA MIT dev_mmu.h and kern_gmmu_fmt_gp10x/ga10x.c, R615.
//! Callers retain admitted DMA backing and RM memory handles through quiescence.
#![forbid(unsafe_code)]

pub const TABLE_BYTES: usize = 5 * 4096;
pub const VA_BASE: u64 = 0x200000;
pub const VA_BYTES: u64 = (1<<29)-VA_BASE;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Address, Overlap }
#[derive(Clone,Copy,Debug)]
pub enum Aperture { Vram, CoherentRam }
#[derive(Clone,Copy,Debug)]
pub struct Mapping {pub va:u64,pub physical:u64,pub bytes:u64,pub aperture:Aperture}

fn put(out:&mut [u8],offset:usize,value:u64) {out[offset..offset+8].copy_from_slice(&value.to_le_bytes());}
/// Plan only populated 2 MiB leaf-table regions within one 512 MiB PD0.
/// Mappings must be ordered by VA; validation is linear even for fragmented RAM.
fn layout(mappings:&[Mapping])->Result<[bool;256],Error> {
    if mappings.is_empty() {return Err(Error::Bounds);}
    let mut present=[false;256];let mut previous_end=VA_BASE;
    for m in mappings {
        let physical_limit=match m.aperture {Aperture::Vram=>1<<37,Aperture::CoherentRam=>1<<40};
        if m.va<VA_BASE || m.physical==0 || m.bytes==0 || (m.va|m.physical|m.bytes)&4095!=0
            || m.va.checked_add(m.bytes).is_none_or(|end|end>VA_BASE+VA_BYTES)
            || m.physical.checked_add(m.bytes).is_none_or(|end|end>physical_limit) {return Err(Error::Address);}
        if m.va<previous_end {return Err(Error::Overlap);}
        previous_end=m.va+m.bytes;
        for index in (m.va>>21)..=((previous_end-1)>>21) {present[index as usize]=true;}
    }
    Ok(present)
}
pub fn table_bytes(mappings:&[Mapping])->Result<usize,Error> {
    Ok((4+layout(mappings)?.iter().filter(|&&p|p).count())*4096)
}
/// Four directory pages plus one page per populated 2 MiB region. All leaves
/// outside the explicit mappings stay invalid, including holes between regions.
/// Caller owns the entire table allocation through channel quiescence.
pub fn build(out:&mut [u8],root:u64,mappings:&[Mapping])->Result<(),Error> {
    let present=layout(mappings)?;
    let bytes=(4+present.iter().filter(|&&p|p).count())*4096;
    if out.len()!=bytes {return Err(Error::Bounds);}
    if root==0 || root&4095!=0 || root.checked_add(bytes as u64).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    out.fill(0);
    // PDE aperture 2 = coherent sysmem; volatile prevents stale cached tables.
    for i in 0..3 {put(out,i*4096,((root+(i as u64+1)*4096)>>4)|0xc);}
    let mut tables=[0usize;256];let mut next=4;
    for (index,&used) in present.iter().enumerate() {if used {
        tables[index]=next;
        put(out,3*4096+index*16+8,((root+next as u64*4096)>>4)|0xc);next+=1;
    }}
    for m in mappings {
        for page in 0..m.bytes/4096 {
            let va=m.va+page*4096;
            let flags=match m.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>0xd};
            put(out,tables[(va>>21) as usize]*4096+((va>>12)&511) as usize*8,
                ((m.physical+page*4096)>>4)|flags);
        }
    }
    Ok(())
}
