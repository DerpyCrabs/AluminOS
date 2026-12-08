//! X86 table-retention pressure; safe numeric storage, no hardware authority.
#![forbid(unsafe_code)]
#[path = "../../../arch/x86_64/paging.rs"] mod x86;
use aluminos_memory::{tables::*, *};
use std::{cell::RefCell, rc::Rc};
#[derive(Clone)]
struct Store(Rc<RefCell<Vec<[u64;512]>>>);
impl TableStore for Store {
    fn capacity(&self)->usize {self.0.borrow().len()}
    fn physical_address(&self,id:TableId)->Result<PhysAddr,TableError> {
        if id.0>=self.capacity(){return Err(TableError::Storage);}
        Ok(PhysAddr::new((id.0 as u64+1)*4096))
    }
    fn read(&self,id:TableId,slot:usize)->Result<u64,TableError> {
        self.0.borrow().get(id.0).and_then(|p|p.get(slot)).copied().ok_or(TableError::Storage)
    }
    fn write(&mut self,id:TableId,slot:usize,value:u64)->Result<(),TableError> {
        *self.0.borrow_mut().get_mut(id.0).and_then(|p|p.get_mut(slot)).ok_or(TableError::Storage)?=value;Ok(())
    }
}
fn apply(store:&mut Store,writes:&[ExtensionWrite])->Result<(),TableError> {
    for w in writes {assert_eq!(store.read(w.table,w.slot)?,w.expected);}
    for w in writes {store.write(w.table,w.slot,w.value)?;}
    Ok(())
}
fn mapping(va:u64)->Mapping {
    Mapping::new(VirtRange::new(VirtAddr::new(va),4096).unwrap(),
        PhysRange::new(PhysAddr::new(0x100000),4096).unwrap(),Permissions::ReadWrite,MemoryKind::Normal).unwrap()
}
#[test]
fn retired_empty_tables_exhaust_monotonic_views_but_verified_vacancies_reuse_them() {
    let mut store=Store(Rc::new(RefCell::new(vec![[0;512];8])));
    let format=x86::Format::new(x86::Snapshot {physical_bits:48,pat:6,normal_slot:0,device_slot:1,
        nx:true,pat_supported:true,cr0:(1<<31)|(1<<16)|1,cr4:1<<5,
        efer:(1<<8)|(1<<10)|(1<<11),uniform_wb_mtrrs:true}).unwrap();
    let mut tables=build::<_,_,8,16>(store.clone(),format,Manifest::new()).unwrap().verify().unwrap();
    let base=0x400_0000_0000;
    for i in 0..5 {
        let m=mapping(base+i*0x200000);
        tables=tables.try_prepare_extension::<8>(m).ok().unwrap().publish(|w|apply(&mut store,w)).unwrap();
        tables=tables.try_prepare_change::<8>(m,None).ok().unwrap().publish(|w|apply(&mut store,w)).unwrap();
        assert_eq!(tables.report().leaf_pages,0);
    }
    assert_eq!(tables.report().table_pages,8);
    tables=match tables.try_prepare_extension::<8>(mapping(base+5*0x200000)) {
        Err((TableError::Capacity,t))=>t,_=>panic!("expected exhausted retained arena"),
    };
    let mut ranges=ranges::Arena::<4>::new(base,base+0x200000);
    for _ in 0..32 {
        let span=ranges.reserve(3*4096).unwrap();
        let m=mapping(span.start()+4096);
        assert!(tables.vacant(m.virtual_range()).unwrap());
        tables=tables.try_prepare_extension::<8>(m).ok().unwrap().publish(|w|apply(&mut store,w)).unwrap();
        assert_eq!(tables.report().table_pages,8);
        assert!(tables.vacant(VirtRange::new(VirtAddr::new(span.start()),4096).unwrap()).unwrap());
        assert!(tables.vacant(VirtRange::new(VirtAddr::new(span.end()-4096),4096).unwrap()).unwrap());
        tables=tables.try_prepare_change::<8>(m,None).ok().unwrap().publish(|w|apply(&mut store,w)).unwrap();
        tables.inspect_roots(&[tables.root_physical_address(0).unwrap()]).unwrap();
        assert!(tables.vacant(VirtRange::new(VirtAddr::new(span.start()),span.end()-span.start()).unwrap()).unwrap());
        assert!(ranges.release(span).unwrap());
    }
}

#[path = "../../../arch/x86_64/owned_ranges.rs"] mod ranges;
#[test]
fn retired_reservations_coalesce_without_reissuing_live_guards() {
    let mut arena=ranges::Arena::<4>::new(0x1000,0x11000);
    let a=arena.reserve(0x3000).unwrap(); // payload plus both guards
    let b=arena.reserve(0x2000).unwrap();
    let c=arena.reserve(0x3000).unwrap();
    assert_eq!((a.start(),a.end()),(0x1000,0x4000));
    assert!(arena.release(b).unwrap());
    let d=arena.reserve(0x1000).unwrap();
    assert_eq!((d.start(),d.end()),(0x4000,0x5000));
    assert!(arena.release(a).unwrap());
    assert!(arena.release(a).is_err());
    assert!(arena.release(c).unwrap());
    assert!(arena.release(d).unwrap());
    for _ in 0..100 {
        let all=arena.reserve(0x10000).unwrap();
        assert_eq!((all.start(),all.end()),(0x1000,0x11000));
        assert!(arena.reserve(0x1000).is_err());
        assert!(arena.release(all).unwrap());
    }
    for invalid in [0,1,4095,u64::MAX] {assert!(arena.reserve(invalid).is_err());}
}
#[test]
fn full_free_metadata_forgets_only_released_space() {
    let mut arena=ranges::Arena::<1>::new(0x1000,0x11000);
    let a=arena.reserve(0x1000).unwrap();
    let _b=arena.reserve(0x1000).unwrap();
    let c=arena.reserve(0x1000).unwrap();
    let _d=arena.reserve(0x1000).unwrap();
    assert!(arena.release(a).unwrap());
    assert!(!arena.release(c).unwrap()); // safe loss of reusable VA, no live overlap
    assert_eq!(arena.reserve(0x1000).unwrap().start(),a.start());
    assert_eq!(arena.reserve(0x1000).unwrap().start(),0x5000);
}

#[test]
fn every_four_owner_retirement_order_restores_full_extent() {
    for a in 0..4 {for b in 0..4 {for c in 0..4 {for d in 0..4 {
        let order=[a,b,c,d];
        if (0..4).any(|i|order[..i].contains(&order[i])) {continue;}
        let mut arena=ranges::Arena::<4>::new(0x1000,0x11000);
        let spans=[arena.reserve(8192).unwrap(),arena.reserve(12288).unwrap(),
            arena.reserve(4096).unwrap(),arena.reserve(8192).unwrap()];
        for index in order {assert!(arena.release(spans[index]).unwrap());}
        assert_eq!(arena.reserve(65536).unwrap().start(),0x1000);
    }}}}
}

#[test]
fn aligned_x86_virtual_extents_keep_exact_size_and_reuse_tail_padding() {
    let mut arena=ranges::Arena::<8>::new(0x1000,0x21000);
    let aligned=arena.reserve_aligned(0x2000,0x4000).unwrap();
    assert_eq!((aligned.start(),aligned.end()),(0x4000,0x6000));
    let prefix=arena.reserve(0x3000).unwrap();
    assert_eq!((prefix.start(),prefix.end()),(0x1000,0x4000));
    let next=arena.reserve_aligned(0x1000,0x10000).unwrap();
    assert_eq!((next.start(),next.end()),(0x10000,0x11000));
    let middle=arena.reserve(0xa000).unwrap();
    assert_eq!((middle.start(),middle.end()),(0x6000,0x10000));
    let tail=arena.reserve(0x1000).unwrap();
    for span in [next,aligned,middle,prefix,tail] {assert!(arena.release(span).unwrap());}
    let all=arena.reserve(0x20000).unwrap();
    assert_eq!((all.start(),all.end()),(0x1000,0x21000));
}

#[test]
fn aligned_x86_reuse_splits_holes_without_issuing_live_ranges() {
    let mut arena=ranges::Arena::<4>::new(0x1000,0x21000);
    let hole=arena.reserve(0x10000).unwrap();let live=arena.reserve(0x1000).unwrap();
    assert!(arena.release(hole).unwrap());
    let aligned=arena.reserve_aligned(0x1000,0x4000).unwrap();
    assert_eq!((aligned.start(),aligned.end()),(0x4000,0x5000));
    let prefix=arena.reserve(0x3000).unwrap();let suffix=arena.reserve(0xc000).unwrap();
    assert_eq!((prefix.start(),prefix.end()),(0x1000,0x4000));
    assert_eq!((suffix.start(),suffix.end()),(0x5000,0x11000));
    assert_eq!((live.start(),live.end()),(0x11000,0x12000));
    for span in [aligned,prefix,live,suffix] {assert!(arena.release(span).unwrap());}
    assert_eq!(arena.reserve(0x20000).unwrap().start(),0x1000);
}

#[test]
fn aligned_x86_metadata_geometry_and_overflow_reject_without_consumption() {
    let mut empty=ranges::Arena::<0>::new(0x1000,0x11000);
    assert!(empty.reserve_aligned(0x1000,0x4000).is_err());
    assert_eq!(empty.reserve(0x1000).unwrap().start(),0x1000);
    let mut full=ranges::Arena::<1>::new(0x1000,0x8000);
    let hole=full.reserve(0x6000).unwrap();let _live=full.reserve(0x1000).unwrap();
    assert!(full.release(hole).unwrap());
    assert!(full.reserve_aligned(0x1000,0x4000).is_err());
    assert_eq!(full.reserve(0x6000).unwrap(),hole);
    for alignment in [0,1,4095,3*4096] {
        let mut arena=ranges::Arena::<4>::new(0x1000,0x11000);
        assert!(arena.reserve_aligned(0x1000,alignment).is_err());
        assert_eq!(arena.reserve(0x10000).unwrap().start(),0x1000);
    }
    let mut overflow=ranges::Arena::<4>::new(u64::MAX-0x3fff,u64::MAX-0xfff);
    assert!(overflow.reserve_aligned(0x1000,0x10000).is_err());
    assert_eq!(overflow.reserve(0x1000).unwrap().start(),u64::MAX-0x3fff);
}

#[test]
fn exact_x86_reservation_splits_tail_and_holes_and_coalesces_on_release() {
    let mut arena = ranges::Arena::<8>::new(0x10000, 0x50000);
    // Reserve exact span ahead of `next`, leaving prefix hole [0x10000, 0x20000).
    let mid = arena.reserve_exact(0x20000, 0x10000).unwrap();
    assert_eq!((mid.start(), mid.end()), (0x20000, 0x30000));
    // Overlapping exact range must fail without altering arena state.
    assert!(arena.reserve_exact(0x25000, 0x1000).is_err());
    assert!(arena.reserve_exact(0x1f000, 0x2000).is_err());
    // Unaligned / out-of-bounds / zero-size exact requests must fail.
    assert!(arena.reserve_exact(0x10001, 0x1000).is_err());
    assert!(arena.reserve_exact(0x0f000, 0x1000).is_err());
    assert!(arena.reserve_exact(0x48000, 0x10000).is_err());
    assert!(arena.reserve_exact(0x10000, 0).is_err());
    // Split the prefix hole [0x10000, 0x20000) in the middle.
    let sub = arena.reserve_exact(0x14000, 0x4000).unwrap();
    assert_eq!((sub.start(), sub.end()), (0x14000, 0x18000));
    let left = arena.reserve_exact(0x10000, 0x4000).unwrap();
    let right = arena.reserve_exact(0x18000, 0x8000).unwrap();
    assert_eq!((left.start(), left.end()), (0x10000, 0x14000));
    assert_eq!((right.start(), right.end()), (0x18000, 0x20000));
    // Release everything in arbitrary order and verify full arena coalesces.
    for span in [sub, mid, right, left] {
        assert!(arena.release(span).unwrap());
    }
    let full = arena.reserve_exact(0x10000, 0x40000).unwrap();
    assert_eq!((full.start(), full.end()), (0x10000, 0x50000));
}

#[path = "../../../arch/aarch64/owned_ranges.rs"] mod arm_ranges;
macro_rules! promoted_holes {
    ($module:ident)=>{{
        let mut arena=$module::Arena::<128>::new(0x1000,0x1000000);
        let first=arena.reserve(4096).unwrap(); // A live reservation survives promotion.
        arena.enable_memory_backed().unwrap();
        let mut owners=(0..1200).map(|_|Some(arena.reserve(4096).unwrap())).collect::<Vec<_>>();
        for index in (0..1200).step_by(2) {assert!(arena.release(owners[index].take().unwrap()).unwrap());}
        let replacements=(0..600).map(|_|arena.reserve(4096).unwrap()).collect::<Vec<_>>();
        for (index,span) in replacements.iter().enumerate() {assert_eq!(span.start(),0x2000+index as u64*8192);}
        for index in (1..1200).step_by(2) {assert_eq!(owners[index].unwrap().start(),0x2000+index as u64*4096);}
        assert_eq!(first.start(),0x1000);
        assert!(arena.reserve_aligned(4096,3*4096).is_err());
        for span in owners.into_iter().flatten().chain(replacements) {assert!(arena.release(span).unwrap());}
        assert!(arena.release(first).unwrap());
        assert_eq!(arena.reserve(0xfff000).unwrap().start(),0x1000);
    }}
}
#[test]
fn promoted_free_va_metadata_retains_every_hole_and_live_span_on_both_architectures() {
    promoted_holes!(ranges);promoted_holes!(arm_ranges);
}

#[test]
fn avl_owned_ranges_scales_to_thousands_of_mixed_4k_and_2m_holes_with_exact_first_fit() {
    const H2M: u64 = 2 * 1024 * 1024;
    let mut arena = ranges::Arena::<128>::new(H2M, H2M + 10_000 * H2M);
    arena.enable_memory_backed().unwrap();
    let mut spans: Vec<Option<ranges::Span>> = (0..4000)
        .map(|i| {
            let sz = if i % 4 == 0 { H2M } else { 4096 };
            let al = if i % 4 == 0 { H2M } else { 4096 };
            Some(arena.reserve_aligned(sz, al).unwrap())
        })
        .collect();
    // Free every odd reservation (creates 2000 disjoint holes of mixed 4K/2M sizes).
    for i in (1..4000).step_by(2) {
        assert!(arena.release(spans[i].take().unwrap()).unwrap());
    }
    // Verify 2M aligned reservation finds a 2M hole and never overlaps live spans.
    let mut extra = Vec::new();
    for _ in 0..200 {
        extra.push(arena.reserve_aligned(H2M, H2M).unwrap());
    }
    // Release everything in scrambled order and verify the entire 10,000 * 2M window coalesces.
    for s in spans.into_iter().flatten().chain(extra) {
        assert!(arena.release(s).unwrap());
    }
    let whole = arena.reserve_aligned(10_000 * H2M, H2M).unwrap();
    assert_eq!(whole.start(), H2M);
}
