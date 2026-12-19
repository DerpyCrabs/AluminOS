//! X86 owned-view batching: real encoder, arena publication and whole-tree checks.
mod derpl_bridge {
    include!(concat!(env!("OUT_DIR"), "/boot_tables_bridge.rs"));
}
#[path = "../../src/boot_memory.rs"] mod boot_memory;
#[path = "../../src/boot_store.rs"] mod boot_store;
#[path = "../../../arch/x86_64/paging.rs"] mod x86;
#[path = "../../../arch/x86_64/owned_bounds.rs"] mod owned_bounds;
use aluminos_memory::{tables::*, *};
fn mapping(va:u64,pa:u64,pages:u64,p:Permissions)->Mapping {
    Mapping::new(VirtRange::new(VirtAddr::new(va),pages*4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa),pages*4096).unwrap(),p,MemoryKind::Normal).unwrap()
}
#[test]
fn bounded_owned_batches_preserve_legacy_limits_and_aliases() {
    const BASE:u64=0x400_0000_0000;
    // Reproduce the measured metadata failure independently of physical storage.
    let fill=|chunk:u64| {
        let mut m=Manifest::<512>::new();
        let mut offset=0;
        while offset<32768 {
            let pages=chunk.min(32768-offset);
            m.insert(mapping(BASE+offset*4096,0x100000+offset*4096,pages,Permissions::ReadWrite))?;
            offset+=pages;
        }
        Ok::<_,ManifestError>(m)
    };
    assert_eq!(fill(56).err(),Some(ManifestError::Capacity));
    const W: usize = boot_store::OWNED_EXTENSION_WRITES;
    let chunk=owned_bounds::CHUNK_PAGES;
    assert_eq!(fill(chunk).unwrap().iter().count(),32768u64.div_ceil(chunk) as usize);
    let (start,end)=boot_store::arena_virtual_extent();
    let store=unsafe {boot_store::take(start,start,end)}.unwrap();
    let mut publication=store.publication();
    let format=x86::Format::new(x86::Snapshot {
        physical_bits:48,pat:6,normal_slot:0,device_slot:1,nx:true,pat_supported:true,
        cr0:(1<<31)|(1<<16)|1,cr4:1<<5,efer:(1<<8)|(1<<10)|(1<<11),uniform_wb_mtrrs:true,
    }).unwrap();
    let retained=mapping(0xffff_8000_0010_0000,0x100000,128*1024*1024/PAGE_SIZE,Permissions::ReadWrite);
    let mut manifest=Manifest::<512>::new();manifest.insert(retained).unwrap();
    // Existing leaves on either side force both destination PTs to exist:
    // these leaves must be published, not initialized in unreachable new pages.
    manifest.insert(mapping(BASE+0x1fe000,0x600000,1,Permissions::ReadWrite)).unwrap();
    manifest.insert(mapping(BASE+0x3ff000,0x601000,1,Permissions::ReadWrite)).unwrap();
    let mut retained_manifest = boot_memory::BootManifest::new();
    for mapping in manifest.iter() { retained_manifest.insert(*mapping).unwrap(); }
    // Cross a PT boundary, so publication includes real ancestor writes.
    let added=mapping(BASE+0x1ff000,0x100000,chunk,Permissions::ReadWrite);
    assert!(boot_store::extension_allowed(&retained_manifest,added).is_err());
    boot_store::extension_allowed_bounded::<W>(&retained_manifest,added).unwrap();
    assert!(boot_store::extension_allowed_bounded::<{ W + 1 }>(&retained_manifest,added).is_err());
    let tables=build::<_,_,512,512>(store,format,manifest).unwrap().verify().unwrap();
    let allocated=tables.report().table_pages;
    let plan=tables.try_prepare_extension::<W>(added).ok().unwrap();
    assert!(plan.publication_writes().len()>64);
    assert!(plan.publication_writes().len()<=W);
    assert!(unsafe {publication.publish(plan.publication_writes(),allocated)}.is_err());
    let tables=plan.publish(|writes|unsafe {publication.publish_bounded::<W>(writes,allocated)}).unwrap();
    let root=tables.root_physical_address(0).unwrap();
    tables.inspect_roots(&[root]).unwrap();assert!(tables.covers(retained));
    let allocated=tables.report().table_pages;
    let plan=tables.try_prepare_change::<W>(added,Some(Permissions::ReadOnly)).ok().unwrap();
    assert!(unsafe {publication.replace(plan.publication_writes(),allocated,0x60)}.is_err());
    let tables=plan.publish(|writes|unsafe {publication.replace_bounded::<W>(writes,allocated,0x60)}).unwrap();
    let ro=mapping(BASE+0x1ff000,0x100000,chunk,Permissions::ReadOnly);
    assert!(tables.covers(retained));assert!(tables.covers(ro));tables.inspect_roots(&[root]).unwrap();
    let plan=tables.try_prepare_change::<W>(ro,None).ok().unwrap();
    let tables=plan.publish(|writes|unsafe {publication.replace_bounded::<W>(writes,allocated,0x60)}).unwrap();
    assert!(tables.covers(retained));assert!(!tables.covers(ro));tables.inspect_roots(&[root]).unwrap();
    large_owner(tables,publication,retained,&retained_manifest,root);
}

#[inline(never)]
fn large_owner(tables:VerifiedTables<boot_store::Store,x86::Format,512,512>,mut publication:boot_store::Publication,retained:Mapping,retained_manifest:&boot_memory::BootManifest,root:PhysAddr) {
    // Exercise owners beyond the former fixed ceilings through the same
    // bounded journals, including unaligned bases and both absent guard pages.
    // These finite fixture sizes are not allocation policy.
    // SAFETY: this test exclusively retains the genuine arena and publication
    // token; no hardware or concurrent descriptor mutation exists.
    const W: usize = boot_store::OWNED_EXTENSION_WRITES;
    let mut tables=unsafe {OwnedTables::admit(tables)}.unwrap();
    let chunk=owned_bounds::CHUNK_PAGES;
    let start=0x400_8000_1000;
    for bytes in [64*1024*1024,128*1024*1024] {
        let total=bytes/PAGE_SIZE;
        assert_eq!(owned_bounds::allocation(total,false),Some((bytes,bytes)));
        let mut chunks=Vec::new();
        for offset in (0..total).step_by(chunk as usize) {
            let pages=chunk.min(total-offset);
            let rw=mapping(start+offset*4096,0x100000+offset*4096,pages,Permissions::ReadWrite);
            boot_store::extension_allowed_bounded::<W>(retained_manifest,rw).unwrap();
            let allocated=tables.report().table_pages;
            let plan=tables.prepare_extension::<W>(rw).unwrap();
            assert!(plan.publication_writes().count()<=boot_store::OWNED_EXTENSION_WRITES);
            publish_large(plan,&mut publication,allocated,false);
            chunks.push(rw);
        }
        assert_eq!(chunks.len() as u64,total.div_ceil(chunk));
        assert!(tables.covers(retained));
        assert!(tables.report().table_pages<boot_store::TABLE_PAGES);
        for guard in [start-4096,start+bytes] {
            assert!(tables.intentions_vacant(VirtRange::new(VirtAddr::new(guard),4096).unwrap()).unwrap());
        }
        tables.inspect_roots(&[root]).unwrap();
        let mut protected=Vec::new();
        for rw in chunks {
            let allocated=tables.report().table_pages;
            let plan=tables.prepare_change::<W>(rw,Some(Permissions::ReadOnly)).unwrap();
            publish_large(plan,&mut publication,allocated,true);
            let ro=Mapping::new(rw.virtual_range(),rw.physical_range(),Permissions::ReadOnly,MemoryKind::Normal).unwrap();
            assert!(tables.covers(ro));protected.push(ro);
        }
        tables.inspect_roots(&[root]).unwrap();
        for ro in protected {
            let allocated=tables.report().table_pages;
            let plan=tables.prepare_change::<W>(ro,None).unwrap();
            publish_large(plan,&mut publication,allocated,true);
        }
        assert!(tables.covers(retained));
        assert!(tables.intentions_vacant(VirtRange::new(VirtAddr::new(start),bytes).unwrap()).unwrap());
        tables.inspect_roots(&[root]).unwrap();
    }
    // Address admission does not bypass finite table/intentions storage. These
    // separated leaves eventually exhaust the real retained arena or manifest.
    let mut exhausted=false;
    for index in 0..512 {
        let rw=mapping(0x402_0000_0000+index*0x200000,0x100000,1,Permissions::ReadWrite);
        boot_store::extension_allowed_bounded::<W>(retained_manifest,rw).unwrap();
        let allocated=tables.report().table_pages;
        match tables.prepare_extension::<W>(rw) {
            Ok(plan)=>publish_large(plan,&mut publication,allocated,false),
            Err(TableError::Capacity)=>{exhausted=true;break;}
            Err(error)=>panic!("unexpected resource admission error: {error:?}"),
        }
    }
    assert!(exhausted,"finite storage must still reject resource exhaustion");
    assert!(tables.covers(retained));
    tables.inspect_roots(&[root]).unwrap();
}

fn publish_large(plan:OwnedPlan<'_,boot_store::Store,x86::Format,512,512,{ boot_store::OWNED_EXTENSION_WRITES }>,publication:&mut boot_store::Publication,allocated:usize,replace:bool) {
    // SAFETY: the exact plan and genuine arena token are exclusively retained
    // by this synchronous fixture; both callbacks validate every expected word.
    const W: usize = boot_store::OWNED_EXTENSION_WRITES;
    unsafe {plan.publish(|writes|if replace {
        publication.replace_bounded::<W>(writes,allocated,0x60)
    } else {
        publication.publish_bounded::<W>(writes,allocated)
    })}.unwrap();
}

#[test]
fn owned_window_admits_large_frames_and_rejects_only_invalid_geometry() {
    let pages=|bytes:u64|bytes.div_ceil(PAGE_SIZE);
    for bytes in [3786*2053*4,64*1024*1024+1,128*1024*1024] {
        assert!(owned_bounds::allocation(pages(bytes),false).is_some());
    }
    let maximum=owned_bounds::MAX_PAGES*PAGE_SIZE;
    assert_eq!(maximum,owned_bounds::WINDOW_END-owned_bounds::WINDOW_START);
    assert_eq!(maximum,48<<40);
    assert_eq!((owned_bounds::WINDOW_START|owned_bounds::WINDOW_END)%PAGE_SIZE,0);
    for bytes in [maximum-PAGE_SIZE+1,maximum-1,maximum] {
        assert!(owned_bounds::allocation(pages(bytes),false).is_some());
    }
    assert_eq!(owned_bounds::allocation(0,false),None);
    for bytes in [maximum+1,maximum+PAGE_SIZE,u64::MAX] {
        assert_eq!(owned_bounds::allocation(pages(bytes),false),None);
    }
    assert_eq!(owned_bounds::allocation(u64::MAX,false),None);
    assert_eq!(owned_bounds::allocation(u64::MAX/PAGE_SIZE,true),None);
    assert_eq!(owned_bounds::allocation(owned_bounds::MAX_PAGES,true),None);
    assert_eq!(owned_bounds::allocation(owned_bounds::MAX_PAGES-1,true),None);
    assert_eq!(owned_bounds::allocation(owned_bounds::MAX_PAGES-2,true),Some((maximum-2*PAGE_SIZE,maximum)));
}

// Compile the production arena with this fixture's real x86 journal policy.
mod arch { pub(crate) use crate::x86 as paging; }

#[path = "../../../arch/x86_64/owned_ranges.rs"] mod owned_ranges;
#[test]
fn simultaneous_guarded_heaps_in_aligned_arena() {
    use owned_bounds::{HUGE_WINDOW_START, WINDOW_END};
    let mut arena = owned_ranges::Arena::<16>::new(HUGE_WINDOW_START, WINDOW_END);
    let mut end = HUGE_WINDOW_START;
    for _ in 0..8 {
        let span = arena.reserve_aligned((4 << 40) + (32 << 30), 2 << 20).unwrap();
        assert!(span.start() >= end && span.end() <= WINDOW_END);
        end = span.end();
    }
}

#[test]
fn sparse_heaps_survive_repeated_launches_with_interleaved_small_mappings() {
    use owned_bounds::{HUGE_WINDOW_START, WINDOW_END};
    let mut huge = owned_ranges::Arena::<16>::new(HUGE_WINDOW_START, WINDOW_END);
    let mut sparse = owned_ranges::Arena::<16>::new_holes_only(HUGE_WINDOW_START, WINDOW_END);
    let heap = (4 << 40) + (32 << 30);
    let alignment = 2 << 20;
    let mut first = Vec::new();
    for cycle in 0..4 {
        let mut spans = Vec::new();
        for _ in 0..7 {
            let small = huge.reserve_large(&mut sparse, 64 << 30, alignment).unwrap();
            let span = huge.reserve_large(&mut sparse, heap, alignment).unwrap();
            assert!(small.end() <= span.start() || small.start() >= span.end());
            spans.push(span);
        }
        if cycle == 0 { first = spans.clone(); }
        assert_eq!(spans, first);
        for span in spans.into_iter().rev() {
            assert!(sparse.release(span).unwrap());
        }
    }
}

#[test]
fn independent_multi_terabyte_cages_fit_with_alignment_guards_and_reuse() {
    const GIB:u64=1<<30;
    let mut arena=owned_ranges::Arena::<8>::new(owned_bounds::WINDOW_START,owned_bounds::WINDOW_END);
    let small=arena.reserve(4096).unwrap();
    let heap=arena.reserve_aligned(32*GIB,32*GIB).unwrap();
    let primitive=arena.reserve_aligned(4096*GIB+32*GIB,4096).unwrap();
    assert_eq!(heap.start()%(32*GIB),0);
    assert!(small.end()<=heap.start() && heap.end()<=primitive.start());
    assert!(primitive.end()<owned_bounds::WINDOW_END && owned_bounds::WINDOW_END<(1<<47));
    arena.release(primitive).unwrap();
    assert_eq!(arena.reserve_aligned(4096*GIB+32*GIB,4096).unwrap(),primitive);
}

#[test]
fn wc_extension_admission_rejects_retained_aliases_and_keeps_page_bound() {
    fn resource(va: u64, pa: u64, kind: MemoryKind) -> Mapping {
        Mapping::new(VirtRange::new(VirtAddr::new(va), 4096).unwrap(),
            PhysRange::new(PhysAddr::new(pa), 4096).unwrap(),
            Permissions::ReadWrite, kind).unwrap()
    }
    let wc = resource(0x40_0000, 0x80_0000, MemoryKind::DeviceWriteCombining);
    let mut empty = boot_memory::BootManifest::new();
    assert!(boot_store::extension_allowed_bounded::<1>(&empty, wc).is_ok());
    assert!(boot_store::extension_allowed_bounded::<0>(&empty, wc).is_err());
    assert!(boot_store::extension_allowed_bounded::<1>(&empty,
        Mapping::new(VirtRange::new(VirtAddr::new(0x40_0000),8192).unwrap(),
            PhysRange::new(PhysAddr::new(0x80_0000),8192).unwrap(),
            Permissions::ReadWrite, MemoryKind::DeviceWriteCombining).unwrap()).is_err());
    for kind in [MemoryKind::Normal, MemoryKind::Device,
                 MemoryKind::BootFramebuffer, MemoryKind::DeviceWriteCombining] {
        empty.insert(resource(0x50_0000, 0x80_0000, kind)).unwrap();
        assert!(boot_store::extension_allowed_bounded::<64>(&empty, wc).is_err());
        empty = boot_memory::BootManifest::new();
    }
    empty.insert(resource(0x50_0000, 0x80_1000, MemoryKind::Device)).unwrap();
    assert!(boot_store::extension_allowed_bounded::<64>(&empty, wc).is_ok());
    assert!(boot_store::extension_allowed_bounded::<64>(&empty,
        resource(0x60_0000, 0x90_0000, MemoryKind::BootFramebuffer)).is_err());
}
