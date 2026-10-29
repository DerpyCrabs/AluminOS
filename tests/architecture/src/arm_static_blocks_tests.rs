//! Pure ARM descriptor/span tests. No register writes, activation or new unsafe.
#[path = "../../../arch/aarch64/paging.rs"]
mod paging;
use paging::{Context, Format, Snapshot};
use aluminos_memory::{Manifest, Mapping, MemoryKind as K, Permissions as P, PhysAddr, PhysRange, VirtAddr, VirtRange};
use aluminos_memory::tables::{self, Decoded, LeafAccess, TableEncoder, TableError, TableId, TableStore};
const BLOCK: u64 = 1 << 21;
fn format(bits: u8) -> Format {
    let ips=match bits {32=>0,36=>1,40=>2,42=>3,44=>4,48=>5,_=>panic!()};
    Format::new_with_framebuffer(Snapshot {physical_bits:bits,mair:0x44ff,normal_slot:0,
        device_slot:2,tcr:0xb5103510|(ips<<32),sctlr:1}).unwrap()
}
fn leaf(value:Decoded<Context>)->(PhysAddr,LeafAccess,K){
    match value {Decoded::Leaf{address,access,kind}=>(address,access,kind),_=>panic!("not a leaf")}
}
fn spans(va:u64,pa:u64,bytes:u64)->(VirtRange,PhysRange){
    (VirtRange::new(VirtAddr::new(va),bytes).unwrap(),PhysRange::new(PhysAddr::new(pa),bytes).unwrap())
}
#[test]
fn arm_static_blocks_are_explicit_normal_and_preserve_exact_permissions() {
    let plain=format(48);let block=plain.with_static_blocks();
    assert_eq!(plain.bootstrap_block_pages(P::ReadWrite,K::Normal),None);
    assert_eq!(plain.leaf_pages(2),None);assert_eq!(plain.leaf_pages(3),Some(1));
    for p in [P::ReadOnly,P::ReadWrite,P::ReadExecute] {for k in [K::Normal,K::Device,K::BootFramebuffer] {
        // ADR0107 admits immutable RO/RX image blocks as well as RW RAM.
        assert_eq!(plain.bootstrap_block_pages(p,k),None);
        assert_eq!(block.bootstrap_block_pages(p,k),if k==K::Normal{Some(512)}else{None});
        if k!=K::Normal {assert!(block.encode_block(2,PhysAddr::new(BLOCK),p,k).is_err());}
        else {
            let raw=block.encode_block(2,PhysAddr::new(BLOCK),p,k).unwrap();
            let expected=BLOCK|1|(3<<8)|(1<<10)|(1<<54)
                |if p==P::ReadWrite{0}else{1<<7}
                |if p==P::ReadExecute{0}else{1<<53};
            assert_eq!(raw,expected);
            assert_eq!(leaf(block.decode(2,raw,block.root_context(0)).unwrap()),
                (PhysAddr::new(BLOCK),LeafAccess{readable:true,writable:p==P::ReadWrite,
                    executable:p==P::ReadExecute,user:false},K::Normal));
            assert_eq!(plain.encode_leaf(PhysAddr::new(BLOCK),p,k).unwrap(),raw|2);
        }
    }}
    for level in [0,1,3,4] {assert!(block.encode_block(level,PhysAddr::new(BLOCK),P::ReadWrite,K::Normal).is_err());assert_eq!(block.leaf_pages(level),if level==3{Some(1)}else{None});}
    let raw=block.encode_block(2,PhysAddr::new(BLOCK),P::ReadWrite,K::Normal).unwrap();
    assert_eq!(raw,BLOCK|1|(3<<8)|(1<<10)|(1<<53)|(1<<54));
    assert!(plain.decode(2,raw,plain.root_context(0)).is_err());
    assert_eq!(block.leaf_pages(2),Some(512));
    assert_eq!(leaf(block.decode(2,raw,block.root_context(0)).unwrap()),
        (PhysAddr::new(BLOCK),LeafAccess{readable:true,writable:true,executable:false,user:false},K::Normal));
    assert_eq!(plain.encode_leaf(PhysAddr::new(BLOCK),P::ReadWrite,K::Normal).unwrap(),raw|2);
}
#[test]
fn arm_static_block_alignment_full_physical_width_and_reserved_bits_are_strict() {
    for bits in [32,36,40,42,44,48] {
        let f=format(bits).with_static_blocks();let limit=1u64<<bits;
        let last=f.encode_block(2,PhysAddr::new(limit-BLOCK),P::ReadWrite,K::Normal).unwrap();
        assert_eq!(leaf(f.decode(2,last,f.root_context(0)).unwrap()).0,PhysAddr::new(limit-BLOCK));
        for pa in [limit,limit-BLOCK+4096,1] {assert!(f.encode_block(2,PhysAddr::new(pa),P::ReadWrite,K::Normal).is_err());}
    }
    let f=format(32).with_static_blocks();let raw=f.encode_block(2,PhysAddr::new(BLOCK),P::ReadWrite,K::Normal).unwrap();
    for bit in [5,11,12,13,14,15,16,17,18,19,20,32,33,40,48,49,50,51,52,55,56,57,58,59,60,61,62,63] {
        assert!(f.decode(2,raw|(1<<bit),f.root_context(0)).is_err(),"reserved bit {bit}");
    }
    for bit in [8,9,10,54] {assert!(f.decode(2,raw&!(1<<bit),f.root_context(0)).is_err(),"required bit {bit}");}
    for level in [0,1,3,4] {assert!(f.decode(level,raw,f.root_context(0)).is_err());}
    for low in [0,2,3] {assert!(f.decode(2,(raw&!3)|low,f.root_context(0)).is_err());}
    for slot in [1u64,2,3,4,5,6,7] {assert!(f.decode(2,raw|(slot<<2),f.root_context(0)).is_err());}
}
#[test]
fn arm_block_effective_ancestor_permissions_match_four_k_pages() {
    let f=format(48).with_static_blocks();
    let raw=f.encode_block(2,PhysAddr::new(BLOCK),P::ReadWrite,K::Normal).unwrap();
    for restrictions in [0,1<<59,1<<61,1<<62,(1<<59)|(1<<61)|(1<<62)] {
        let context=match f.decode(0,f.encode_table(0,PhysAddr::new(0x1000)).unwrap()|restrictions,f.root_context(0)).unwrap(){Decoded::Table{context,..}=>context,_=>panic!()};
        // Decode actual bits, including user/executable/RO mutations, rather than
        // trusting what the builder intended. The fresh inspector checks intent.
        for mutation in [raw,raw|(1<<6),raw|(1<<7),(raw&!(1<<53))|(1<<6)] {
            let block=leaf(f.decode(2,mutation,context).unwrap());
            let page=leaf(f.decode(3,mutation|2,context).unwrap());
            assert_eq!(block,page);
            if restrictions&(1<<62)!=0 {assert!(!block.1.writable);}
            if restrictions&(1<<59)!=0 {assert!(!block.1.executable);}
            if restrictions&(1<<61)!=0 {assert!(!block.1.user);}
        }
    }
}
#[test]
fn arm_span_fast_proof_rejects_holes_root_crossing_and_physical_end_overrun() {
    let f=format(32).with_static_blocks();
    for (va,pa,bytes,ok) in [(0,0,BLOCK,true),(0x0000ffff_ffe00000,0,BLOCK,true),
        (0xffff0000_00000000,0,BLOCK,true),(0,0xffe00000,BLOCK,true),
        (0,0xfffff000,8192,false),(0x0000ffff_fffff000,0,8192,false),
        (0x00010000_00000000,0,4096,false),(0xfffeffff_fffff000,0,8192,false)] {
        let(v,p)=spans(va,pa,bytes);assert_eq!(f.validate_span(v,p).is_ok(),ok,"va={va:x} pa={pa:x}");
    }
    let(v,p)=spans(0,0,4096);let longer=PhysRange::new(p.start(),8192).unwrap();assert!(f.validate_span(v,longer).is_err());
    // A real large affine interval is proved by geometry, not millions of
    // per-page calls. No timing assertion or benchmark is needed.
    let(v,p)=spans(0,0,1<<40);assert!(format(48).with_static_blocks().validate_span(v,p).is_ok());
}
#[test]
fn arm_span_optimized_and_baseline_agree_on_boundary_samples() {
    let baseline=format(32);let fast=baseline.with_static_blocks();
    for va in [0,4096,0x0000ffff_ffff0000,0x00010000_00000000,0xffff0000_00000000,0xffffffff_ffff0000] {
        for pa in [0,4096,0xffff0000,0x1_00000000] {for pages in [1,2,4,8] {
            if let (Ok(v),Ok(p))=(VirtRange::new(VirtAddr::new(va),pages*4096),PhysRange::new(PhysAddr::new(pa),pages*4096)) {
                assert_eq!(baseline.validate_span(v,p).is_ok(),fast.validate_span(v,p).is_ok());
            }
        }}
    }
}
struct Store(Vec<[u64;512]>);
impl TableStore for Store {
    fn capacity(&self)->usize{self.0.len()}
    fn physical_address(&self,t:TableId)->Result<PhysAddr,TableError>{self.0.get(t.0).ok_or(TableError::Storage)?;Ok(PhysAddr::new(0x100000+t.0 as u64*4096))}
    fn read(&self,t:TableId,s:usize)->Result<u64,TableError>{self.0.get(t.0).and_then(|p|p.get(s)).copied().ok_or(TableError::Storage)}
    fn write(&mut self,t:TableId,s:usize,r:u64)->Result<(),TableError>{*self.0.get_mut(t.0).and_then(|p|p.get_mut(s)).ok_or(TableError::Storage)?=r;Ok(())}
}
#[test]
fn arm_actual_format_build_and_fresh_inspection_count_block_as_512_pages() {
    for opt in [false,true] {
        let f=if opt{format(48).with_static_blocks()}else{format(48)};
        let(v,p)=spans(BLOCK,2*BLOCK,BLOCK);let mut manifest=Manifest::<1>::new();manifest.insert(Mapping::new(v,p,P::ReadWrite,K::Normal).unwrap()).unwrap();
        let verified=tables::build::<_,_,8,1>(Store(vec![[0;512];8]),f,manifest).unwrap().verify().unwrap();
        let report=verified.report();assert_eq!(report.leaf_pages,512);assert_eq!(report.block_leaves,u64::from(opt));
        assert_eq!(report.table_pages,if opt{4}else{5});
    }
}
