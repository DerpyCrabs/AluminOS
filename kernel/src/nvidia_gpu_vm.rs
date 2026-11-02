//! Original bounded GA10x GMMU v2 builder for an externally owned address space.
//! Hardware facts: NVIDIA MIT dev_mmu.h and kern_gmmu_fmt_gp10x/ga10x.c, R615.
//! Callers retain admitted DMA backing and RM memory handles through quiescence.
#![forbid(unsafe_code)]

pub const TABLE_BYTES: usize = 5 * 4096;
pub const VA_BASE: u64 = 0x200000;
pub const VA_BYTES: u64 = 0x200000;
#[derive(Debug,PartialEq,Eq)]
pub enum Error { Bounds, Address, Overlap }
#[derive(Clone,Copy,Debug)]
pub enum Aperture { Vram, CoherentRam }
#[derive(Clone,Copy,Debug)]
pub struct Mapping {pub va:u64,pub physical:u64,pub bytes:u64,pub aperture:Aperture}

fn put(out:&mut [u8],offset:usize,value:u64) {out[offset..offset+8].copy_from_slice(&value.to_le_bytes());}
/// One 2 MiB VA region uses five 4 KiB pages: PD3, PD2, PD1, dual PD0,
/// and a 512-entry small-page table. Unmapped leaves remain invalid.
pub fn build(out:&mut [u8],root:u64,mappings:&[Mapping])->Result<(),Error> {
    if out.len()!=TABLE_BYTES || mappings.len()>16 {return Err(Error::Bounds);}
    if root==0 || root&4095!=0 || root.checked_add(TABLE_BYTES as u64).is_none_or(|end|end>1<<40) {
        return Err(Error::Address);
    }
    for (i,m) in mappings.iter().enumerate() {
        // The VID field ends before peer-ID bits; never encode an oversized
        // local address as a peer-memory selection. Sysmem uses our DMA limit.
        let physical_limit=match m.aperture {Aperture::Vram=>1<<37,Aperture::CoherentRam=>1<<40};
        if m.va<VA_BASE || m.physical==0 || m.bytes==0 || (m.va|m.physical|m.bytes)&4095!=0
            || m.va.checked_add(m.bytes).is_none_or(|end|end>VA_BASE+VA_BYTES)
            || m.physical.checked_add(m.bytes).is_none_or(|end|end>physical_limit) {return Err(Error::Address);}
        for other in &mappings[..i] {
            if m.va<other.va+other.bytes && other.va<m.va+m.bytes {return Err(Error::Overlap);}
        }
    }
    out.fill(0);
    // PDE aperture 2 = coherent sysmem; volatile prevents stale cached tables.
    for i in 0..3 {put(out,i*4096,((root+(i as u64+1)*4096)>>4)|0xc);}
    // VA bits [28:21] select dual PDE 1; its upper qword points to 4K PTEs.
    put(out,3*4096+16+8,((root+4*4096)>>4)|0xc);
    for m in mappings {
        for page in 0..m.bytes/4096 {
            let flags=match m.aperture {Aperture::Vram=>1,Aperture::CoherentRam=>0xd};
            let index=((m.va-VA_BASE)/4096+page) as usize;
            put(out,4*4096+index*8,((m.physical+page*4096)>>4)|flags);
        }
    }
    Ok(())
}
