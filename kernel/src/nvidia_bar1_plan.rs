//! Numeric BAR1 PD0 subtree proposal. The caller owns the global BAR1 VA
//! reservation, table backing, publication ordering and translation invalidation.
//! No observation of zero entries grants that ownership.
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::vec::Vec;
use super::nvidia_gpu_vm::{Aperture,LeafSize,Page};
const REGION:u64=2*1024*1024;
const LEAF:u64=65536;
const TABLE:u64=4096;
const VRAM_LIMIT:u64=1<<37;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error { Invalid, Bounds, Occupied, Exhausted }
#[derive(Clone,Copy,Debug)]
pub struct Pd0 { pub big:u64, pub small:u64 }
#[derive(Clone,Copy,Debug)]
pub struct Write { pub index:usize, pub expected_big:u64, pub expected_small:u64, pub new_big:u64 }
#[derive(Clone,Copy,Debug)]
pub struct LeafRange { pub va:u64, pub table:u64, pub physical:u64, pub bytes:u64 }
#[derive(Debug)]
pub struct Plan { pub va:u64, pub bytes:u64, pub writes:Vec<Write>, pub leaves:Vec<LeafRange> }
/// Only install into an absent dual PDE or remove exactly our own big PDE.
/// Return dword stores in hardware-safe order; no valid-to-valid replacement.
pub fn pde_writes(observed:Pd0,expected:u64,value:u64)->Result<[(usize,u32);2],Error> {
    if observed.big!=expected || observed.small!=0 {return Err(Error::Occupied);}
    if (expected==0)==(value==0) {return Err(Error::Invalid);}
    let pointer=if value==0 {expected}else{value};
    if pointer&255!=2 || pointer>>33!=0 || pointer&!255==0 {return Err(Error::Invalid);}
    Ok(if value==0 {[(0,0),(4,0)]}else{[(4,(value>>32) as u32),(0,value as u32)]})
}
/// `entries` is the complete PD0 image for the aperture. `table_base` and
/// `physical` refer to distinct caller-owned VRAM extents. Each table gets a
/// full 4 KiB page, although hardware needs only 256-byte big-leaf alignment.
/// The last 4 KiB of BAR1 is excluded, including its entire partial PD0 slot.
pub fn plan(entries:&[Pd0],aperture_bytes:u64,bytes:u64,alignment:u64,
            table_base:u64,physical:u64,framebuffer_bytes:u64)->Result<Plan,Error> {
    if aperture_bytes==0 || aperture_bytes>1<<29 || entries.len()!=((aperture_bytes+REGION-1)/REGION) as usize
        || bytes==0 || bytes%REGION!=0 || alignment<REGION || !alignment.is_power_of_two()
        || table_base==0 || table_base%TABLE!=0 || physical==0 || physical%LEAF!=0
        || framebuffer_bytes>VRAM_LIMIT || framebuffer_bytes==0 {return Err(Error::Invalid);}
    let count=usize::try_from(bytes/REGION).map_err(|_|Error::Bounds)?;
    let table_bytes=(count as u64).checked_mul(TABLE).ok_or(Error::Bounds)?;
    if table_base.checked_add(table_bytes).is_none_or(|v|v>framebuffer_bytes)
        || physical.checked_add(bytes).is_none_or(|v|v>framebuffer_bytes) {return Err(Error::Bounds);}
    let table_end=table_base+table_bytes;let physical_end=physical+bytes;
    if table_base<physical_end && physical<table_end {return Err(Error::Occupied);}
    let usable=aperture_bytes.checked_sub(TABLE).ok_or(Error::Bounds)?/REGION;
    if count as u64>usable {return Err(Error::Exhausted);}
    let mut start=None;
    for first in 0..=(usable as usize-count) {
        if (first as u64*REGION)&(alignment-1)!=0 {continue;}
        if entries[first..first+count].iter().all(|e|e.big==0 && e.small==0) {start=Some(first);break;}
    }
    let first=start.ok_or(Error::Exhausted)?;
    let mut writes=Vec::new();let mut leaves=Vec::new();
    writes.try_reserve_exact(count).map_err(|_|Error::Exhausted)?;
    leaves.try_reserve_exact(count).map_err(|_|Error::Exhausted)?;
    for slot in 0..count {
        let table=table_base+slot as u64*TABLE;
        // GP100 dev_mmu.h: v2 big PDE aperture bits 2:1, volatile bit 3,
        // video address bits 32:4, giving a 256-byte table alignment.
        let new_big=(table>>4)|2;
        let entry=entries[first+slot];
        writes.push(Write {index:first+slot,expected_big:entry.big,expected_small:entry.small,new_big});
        leaves.push(LeafRange {va:(first+slot) as u64*REGION,table,
            physical:physical+slot as u64*REGION,bytes:REGION});
    }
    Ok(Plan {va:first as u64*REGION,bytes,writes,leaves})
}
/// Materialize one fully validated 4 KiB table image before any publication.
/// Every entry is an uncompressed kind-0, VRAM 64 KiB leaf.
pub fn leaf_table(range:&LeafRange)->Result<[u8;4096],Error> {
    if range.bytes!=REGION || range.table==0 || range.table%TABLE!=0 || range.physical==0 || range.physical%LEAF!=0
        || range.table.checked_add(TABLE).is_none_or(|end|end>VRAM_LIMIT)
        || range.physical.checked_add(REGION).is_none_or(|end|end>VRAM_LIMIT) {return Err(Error::Invalid);}
    let mut out=[0u8;4096];
    for i in 0..32 {
        let entry=Page {physical:range.physical+i*LEAF,aperture:Aperture::Vram,kind:0,raw_compressed:false}
            .entry_for(LeafSize::Big64K).map_err(|_|Error::Bounds)?;
        out[i as usize*8..i as usize*8+8].copy_from_slice(&entry.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_sparse_and_guard_and_encodes_kind_zero() {
        let mut entries=[Pd0 {big:0,small:0};128];
        entries[0].big=0xdead; entries[2].small=7;
        let p=plan(&entries,256<<20,4<<20,2<<20,0x100000,0x200000,1<<30).unwrap();
        assert_eq!(p.va,3*REGION);
        assert_eq!(p.writes.len(),2);
        assert_eq!(p.writes[0].new_big,0x10002);
        assert_eq!(p.writes[1].new_big,0x10102);
        assert!(p.writes.iter().all(|w|w.expected_big==0 && w.expected_small==0));
        let leaf=leaf_table(&p.leaves[0]).unwrap();
        assert_eq!(u64::from_le_bytes(leaf[..8].try_into().unwrap())&15,1);
        assert_eq!(leaf[256..], [0;3840]);
        entries[3].big=1;
        assert_eq!(plan(&entries,256<<20,4<<20,2<<20,0x100000,0x200000,1<<30).unwrap().va,4*REGION);
        assert_eq!(plan(&[Pd0 {big:0,small:0};128],256<<20,256<<20,2<<20,0x100000,0x200000,1<<30).unwrap_err(),Error::Exhausted);
    }
    #[test]
    fn rejects_overlap_and_bad_extents() {
        let e=[Pd0 {big:0,small:0};2];
        assert_eq!(plan(&e,4<<20,2<<20,2<<20,0x200000,0x200000,1<<30).unwrap_err(),Error::Occupied);
        assert_eq!(plan(&e,4<<20,2<<20,2<<20,0x100000,0x200000,0x200000).unwrap_err(),Error::Bounds);
        assert_eq!(plan(&e,4<<20,2<<20,3<<20,0x100000,0x200000,1<<30).unwrap_err(),Error::Invalid);
        for physical in [0,u64::MAX&!(LEAF-1),(1<<37)-LEAF] {
            assert!(leaf_table(&LeafRange {va:0,table:0x100000,physical,bytes:REGION}).is_err());
        }
    }
    #[test]
    fn publication_checks_both_halves_before_ordered_enable_or_disable() {
        let empty=Pd0 {big:0,small:0};let pointer=0x175a2802;
        assert_eq!(pde_writes(empty,0,pointer).unwrap(),[(4,0),(0,pointer as u32)]);
        assert_eq!(pde_writes(Pd0 {big:pointer,small:0},pointer,0).unwrap(),[(0,0),(4,0)]);
        assert_eq!(pde_writes(Pd0 {big:0,small:2},0,pointer).unwrap_err(),Error::Occupied);
        assert_eq!(pde_writes(Pd0 {big:pointer,small:0},0,pointer).unwrap_err(),Error::Occupied);
        for value in [0,1,2,0x10001,0x10004,(1u64<<33)|2] {assert!(pde_writes(empty,0,value).is_err());}
        assert!(pde_writes(Pd0 {big:pointer,small:0},pointer,0x10002).is_err());
    }
}
