//! Intel SDM253668-085US Table5-18, exercised through the actual owned builder.
#![forbid(unsafe_code)]
use crate::x86_paging as paging;
use paging::{Format, Snapshot};
use aluminos_memory::{tables::*, *};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};
const BLOCK:u64=1<<21;
fn format(bits:u8)->Format {
    Format::new_with_framebuffer(Snapshot{physical_bits:bits,pat:0x0000010500070406,
        normal_slot:0,device_slot:3,nx:true,pat_supported:true,cr0:0x80010001,
        cr4:1<<5,efer:0xd00,uniform_wb_mtrrs:true}).unwrap().with_stable_ad()
}
fn mapping(va:u64,pa:u64,pages:u64,p:Permissions,k:MemoryKind)->Mapping {
    Mapping::new(VirtRange::new(VirtAddr::new(va),pages*4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa),pages*4096).unwrap(),p,k).unwrap()
}
#[derive(Clone)]
struct Store {pages:Rc<RefCell<Vec<[u64;512]>>>,reads:Rc<RefCell<Vec<(usize,usize)>>>}
impl Store {fn new(n:usize)->Self{Self{pages:Rc::new(RefCell::new(vec![[0;512];n])),reads:Rc::default()}}}
impl TableStore for Store {
    fn capacity(&self)->usize{self.pages.borrow().len()}
    fn physical_address(&self,id:TableId)->Result<PhysAddr,TableError>{
        if id.0>=self.capacity(){return Err(TableError::Storage)}
        Ok(PhysAddr::new(0x10000000+id.0 as u64*4096))
    }
    fn read(&self,id:TableId,s:usize)->Result<u64,TableError>{
        self.reads.borrow_mut().push((id.0,s));
        self.pages.borrow().get(id.0).and_then(|p|p.get(s)).copied().ok_or(TableError::Storage)
    }
    fn write(&mut self,id:TableId,s:usize,r:u64)->Result<(),TableError>{
        *self.pages.borrow_mut().get_mut(id.0).and_then(|p|p.get_mut(s)).ok_or(TableError::Storage)?=r;Ok(())
    }
}
type Tables=VerifiedTables<Store,Format,32,16>;
fn fixture(ms:&[Mapping],f:Format)->(Tables,Store){
    let store=Store::new(32);let mut manifest=Manifest::new();
    for m in ms{manifest.insert(*m).unwrap();}
    let t=build::<_,_,32,16>(store.clone(),f,manifest).unwrap().verify().unwrap();(t,store)
}
fn roots(t:&Tables)->Vec<PhysAddr>{(0..t.report().root_pages).map(|r|t.root_physical_address(r).unwrap()).collect()}
fn slot(t:&Tables,store:&Store,va:u64,target:usize)->(TableId,usize){
    let f=format(48).with_static_blocks();let loc=f.locate(VirtAddr::new(va)).unwrap();
    let mut id=t.roots()[0];let mut context=f.root_context(0);
    for level in 0..target {
        match f.decode(level,store.read(id,loc.indices[level]).unwrap(),context).unwrap(){
            Decoded::Table{address,context:next}=>{id=TableId(((address.get()-0x10000000)/4096)as usize);context=next;},
            _=>panic!("expected table")
        }
    }(id,loc.indices[target])
}
fn access(f:Format,level:usize,raw:u64,c:paging::Context)->(PhysAddr,LeafAccess,MemoryKind){
    match f.decode(level,raw,c).unwrap(){Decoded::Leaf{address,access,kind}=>(address,access,kind),_=>panic!("expected leaf")}
}
#[test]
fn x86_bootstrap_blocks_are_explicit_normal_and_exact_permissions(){
    let plain=format(48);let f=plain.with_static_blocks();
    assert_eq!(plain.leaf_pages(2),None);assert_eq!(f.leaf_pages(2),Some(512));
    for p in [Permissions::ReadOnly,Permissions::ReadWrite,Permissions::ReadExecute]{
        assert_eq!(f.owned_block_pages(p,MemoryKind::Normal),None);
        let raw=f.encode_block(2,PhysAddr::new(BLOCK),p,MemoryKind::Normal).unwrap();
        assert_eq!(raw,BLOCK|0xe1|if p.writable(){2}else{0}|if p.executable(){0}else{1<<63});
        assert!(plain.decode(2,raw,plain.root_context(0)).is_err());
        assert_eq!(access(f,2,raw,f.root_context(0)),access(plain,3,raw&!(1<<7),plain.root_context(0)));
        for kind in [MemoryKind::Device,MemoryKind::BootFramebuffer,MemoryKind::DeviceWriteCombining]{
            assert_eq!(f.bootstrap_block_pages(p,kind),None);
            assert!(f.encode_block(2,PhysAddr::new(BLOCK),p,kind).is_err());
        }
    }
    for level in [0,1,3,4]{assert!(f.encode_block(level,PhysAddr::new(BLOCK),Permissions::ReadWrite,MemoryKind::Normal).is_err());}
}
#[test]
fn x86_owned_blocks_admit_normal_rw_ro_only() {
    let f = format(48).with_owned_blocks();
    let pa = PhysAddr::new(BLOCK);
    assert_eq!(f.leaf_pages(2), Some(512));
    for p in [Permissions::ReadWrite, Permissions::ReadOnly] {
        assert_eq!(f.owned_block_pages(p, MemoryKind::Normal), Some(512));
        let raw = f.encode_block(2, pa, p, MemoryKind::Normal).unwrap();
        let page = f.encode_leaf(pa, p, MemoryKind::Normal).unwrap();
        assert_eq!(access(f, 2, raw, f.root_context(0)), access(f, 3, page, f.root_context(0)));
        assert_eq!(f.owned_block_pages(p, MemoryKind::Device), None);
        assert!(f.encode_block(2, pa, p, MemoryKind::Device).is_err());
    }
    assert_eq!(f.owned_block_pages(Permissions::ReadExecute, MemoryKind::Normal), None);
    assert!(f.encode_block(2, pa, Permissions::ReadExecute, MemoryKind::Normal).is_err());
}
#[test]
fn x86_block_pat_is_bit12_and_reserved_alignment_and_ad_are_checked(){
    for bits in [32,36,40,42,48,52]{
        let f=format(bits).with_static_blocks();let limit=1u64<<bits;
        let raw=f.encode_block(2,PhysAddr::new(limit-BLOCK),Permissions::ReadOnly,MemoryKind::Normal).unwrap();
        assert_eq!(access(f,2,raw,f.root_context(0)).0,PhysAddr::new(limit-BLOCK));
        for pa in [1,4096,limit-BLOCK+4096,limit]{assert!(f.encode_block(2,PhysAddr::new(pa),Permissions::ReadOnly,MemoryKind::Normal).is_err());}
    }
    let f=format(32).with_static_blocks();let raw=f.encode_block(2,PhysAddr::new(BLOCK),Permissions::ReadWrite,MemoryKind::Normal).unwrap();
    for bit in [3,4,8,9,10,11,12,13,14,15,16,17,18,19,20,32,40,52,58,59,60,61,62]{
        assert!(f.decode(2,raw|(1<<bit),f.root_context(0)).is_err(),"unexpected bit {bit}");
    }
    for bit in [0,5,6]{assert!(f.decode(2,raw&!(1<<bit),f.root_context(0)).is_err());}
    for level in [0,1,4]{assert!(f.decode(level,raw,f.root_context(0)).is_err());}
    // NormalWB may live in a high PAT slot. PS remains bit7; PAT moves to12.
    let high=Format::new(Snapshot{physical_bits:48,pat:6|(6<<32),normal_slot:4,device_slot:3,
        nx:true,pat_supported:true,cr0:0x80010001,cr4:1<<5,efer:0xd00,uniform_wb_mtrrs:true}).unwrap().with_static_blocks();
    let raw=high.encode_block(2,PhysAddr::new(BLOCK),Permissions::ReadOnly,MemoryKind::Normal).unwrap();
    assert_eq!(raw&((1<<12)|(1<<7)),(1<<12)|(1<<7));
    assert_eq!(access(high,2,raw,high.root_context(0)).2,MemoryKind::Normal);
    assert!(high.decode(2,raw&!(1<<12),high.root_context(0)).is_err());
}
#[test]
fn x86_block_effective_ancestor_permissions_match_pages(){
    let f=format(48).with_static_blocks();
    for restrictions in [3,1,3|(1<<63),1|(1<<63)]{
        let parent=0x1000|restrictions|0x20;
        let c=match f.decode(0,parent,f.root_context(0)).unwrap(){Decoded::Table{context,..}=>context,_=>panic!()};
        for p in [Permissions::ReadOnly,Permissions::ReadWrite,Permissions::ReadExecute]{
            let raw=f.encode_block(2,PhysAddr::new(BLOCK),p,MemoryKind::Normal).unwrap();
            for mutation in [raw,raw|4,raw&!2,raw&!(1<<63)]{
                assert_eq!(access(f,2,mutation,c),access(f,3,mutation&!(1<<7),c));
            }
        }
    }
}
#[test]
fn x86_span_proof_excludes_canonical_hole_and_physical_overrun(){
    let base=format(32);let fast=base.with_static_blocks().with_canonical_leaf_runs();
    let crossing=mapping(0x00007fff_fffff000,0,2,Permissions::ReadWrite,MemoryKind::Normal);
    assert!(fast.validate_span(crossing.virtual_range(),crossing.physical_range()).is_err());
    let physical_end=mapping(0,0xfffff000,2,Permissions::ReadWrite,MemoryKind::Normal);
    assert!(fast.validate_span(physical_end.virtual_range(),physical_end.physical_range()).is_err());
    for va in [0,4096,0x00007fff_ffff0000,0x00008000_00000000,0xffff7fff_ffff0000,0xffff8000_00000000,0xffff_ffff_ffff0000]{
        for pa in [0,4096,0xffff0000,0x1_00000000]{for pages in [1,2,4,8]{
            let m=mapping(va,pa,pages,Permissions::ReadWrite,MemoryKind::Normal);
            assert_eq!(base.validate_span(m.virtual_range(),m.physical_range()).is_ok(),fast.validate_span(m.virtual_range(),m.physical_range()).is_ok());
        }}
    }
    let m=mapping(0,0,1<<28,Permissions::ReadWrite,MemoryKind::Normal);
    assert!(format(48).with_static_blocks().validate_span(m.virtual_range(),m.physical_range()).is_ok());
}
#[test]
fn x86_blocks_keep_prefix_tail_manifest_boundaries_and_device_pages(){
    for (va,pa,pages,blocks) in [(BLOCK,2*BLOCK,512,1),(BLOCK+4096,2*BLOCK+4096,1024,1),(BLOCK,2*BLOCK+4096,1024,0)]{
        for p in [Permissions::ReadOnly,Permissions::ReadWrite,Permissions::ReadExecute]{
            let m=mapping(va,pa,pages,p,MemoryKind::Normal);
            let(t,_)=fixture(&[m],format(48).with_static_blocks().with_canonical_leaf_runs());
            assert_eq!(t.report().leaf_pages,pages);assert_eq!(t.report().block_leaves,blocks);assert!(t.covers(m));
        }
    }
    let left=mapping(BLOCK,2*BLOCK,256,Permissions::ReadWrite,MemoryKind::Normal);
    let right=mapping(BLOCK+256*4096,2*BLOCK+256*4096,256,Permissions::ReadWrite,MemoryKind::Normal);
    assert_eq!(fixture(&[left,right],format(48).with_static_blocks()).0.report().block_leaves,0);
    for k in [MemoryKind::Device,MemoryKind::BootFramebuffer]{
        assert_eq!(fixture(&[mapping(BLOCK,2*BLOCK,512,Permissions::ReadWrite,k)],format(48).with_static_blocks()).0.report().block_leaves,0);
    }
    let mut manifest=Manifest::<1>::new();manifest.insert(mapping(BLOCK,2*BLOCK,512,Permissions::ReadWrite,MemoryKind::Normal)).unwrap();
    assert!(matches!(build::<_,_,2,1>(Store::new(2),format(48).with_static_blocks(),manifest),Err(TableError::Capacity)));
}
#[test]
fn x86_inspection_reads_every_word_and_rejects_fresh_run_corruption(){
    let m=mapping(0x10000,2*BLOCK,384,Permissions::ReadWrite,MemoryKind::Normal);
    for runs in [false,true]{
        let f=if runs{format(48).with_canonical_leaf_runs()}else{format(48)};
        let(t,store)=fixture(&[m],f);store.reads.borrow_mut().clear();
        let report=t.inspect_roots(&roots(&t)).unwrap();let reads=store.reads.borrow();
        assert_eq!(report.canonical_leaf_runs,u64::from(runs));assert_eq!(reads.len(),report.table_pages*512);
        assert_eq!(reads.iter().copied().collect::<BTreeSet<_>>().len(),reads.len());
    }
    for page in [0,191,383]{for change in [1<<12,2,1<<63]{
        let(t,mut store)=fixture(&[m],format(48).with_canonical_leaf_runs());
        let(id,s)=slot(&t,&store,0x10000+page*4096,3);let raw=store.read(id,s).unwrap();
        store.write(id,s,raw^change).unwrap();assert!(t.inspect_roots(&roots(&t)).is_err());
    }}
}
#[test]
fn x86_static_blocks_reject_partial_journal_changes_and_remain_freshly_audited(){
    let stable=mapping(BLOCK,2*BLOCK,512,Permissions::ReadWrite,MemoryKind::Normal);
    let(t,_)=fixture(&[stable],format(48).with_static_blocks());
    let partial=mapping(BLOCK+4096,2*BLOCK+4096,1,Permissions::ReadWrite,MemoryKind::Normal);
    assert!(t.try_prepare_change::<64>(partial,Some(Permissions::ReadOnly)).is_err());
    let(t,mut store)=fixture(&[stable],format(48).with_static_blocks());
    let(id,s)=slot(&t,&store,BLOCK,2);let raw=store.read(id,s).unwrap();store.write(id,s,raw^2).unwrap();
    assert!(t.inspect_roots(&roots(&t)).is_err());
    let(t,_)=fixture(&[stable],format(48).with_static_blocks());
    let extra=mapping(4*BLOCK,6*BLOCK,512,Permissions::ReadWrite,MemoryKind::Normal);
    let plan=t.try_prepare_extension::<520>(extra).ok().unwrap();
    assert!(plan.publish(|_|Ok(())).is_err()); // No-op cannot authenticate fresh pages.
    let(t,mut store)=fixture(&[stable],format(48).with_static_blocks());
    let t=t.try_prepare_extension::<520>(extra).ok().unwrap().publish(|writes| {
        for w in writes { store.write(w.table,w.slot,w.value)?; } Ok(())
    }).unwrap();
    assert_eq!(t.report().block_leaves,1); // Fresh runtime extent stays4KiB.
    assert_eq!(t.report().leaf_pages,1024);
    let t=t.try_prepare_change::<520>(extra,Some(Permissions::ReadOnly)).ok().unwrap().publish(|writes| {
        for w in writes { store.write(w.table,w.slot,w.value)?; } Ok(())
    }).unwrap();
    assert_eq!(t.report().block_leaves,1);
    assert!(t.covers(mapping(4*BLOCK,6*BLOCK,512,Permissions::ReadOnly,MemoryKind::Normal)));
}
