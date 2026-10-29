//! X86 owned-view batching: real encoder, arena publication and whole-tree checks.
#[path = "../../src/boot_memory.rs"] mod boot_memory;
#[path = "../../src/boot_store.rs"] mod boot_store;
#[path = "../../../arch/x86_64/paging.rs"] mod x86;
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
    let chunk=boot_store::OWNED_EXTENSION_WRITES as u64-8;
    assert_eq!(fill(chunk).unwrap().iter().count(),133);
    let (start,end)=boot_store::arena_virtual_extent();
    let store=unsafe {boot_store::take(start,start,end)}.unwrap();
    let mut publication=store.publication();
    let format=x86::Format::new(x86::Snapshot {
        physical_bits:48,pat:6,normal_slot:0,device_slot:1,nx:true,pat_supported:true,
        cr0:(1<<31)|(1<<16)|1,cr4:1<<5,efer:(1<<8)|(1<<10)|(1<<11),uniform_wb_mtrrs:true,
    }).unwrap();
    let retained=mapping(0xffff_8000_0010_0000,0x100000,1024,Permissions::ReadWrite);
    let mut manifest=Manifest::<512>::new();manifest.insert(retained).unwrap();
    // Existing leaves on either side force both destination PTs to exist:
    // these leaves must be published, not initialized in unreachable new pages.
    manifest.insert(mapping(BASE+0x1fe000,0x600000,1,Permissions::ReadWrite)).unwrap();
    manifest.insert(mapping(BASE+0x3ff000,0x601000,1,Permissions::ReadWrite)).unwrap();
    // Cross a PT boundary, so publication includes real ancestor writes.
    let added=mapping(BASE+0x1ff000,0x100000,chunk,Permissions::ReadWrite);
    assert!(boot_store::extension_allowed(&manifest,added).is_err());
    boot_store::extension_allowed_bounded::<256>(&manifest,added).unwrap();
    assert!(boot_store::extension_allowed_bounded::<257>(&manifest,added).is_err());
    let tables=build::<_,_,512,512>(store,format,manifest).unwrap().verify().unwrap();
    let allocated=tables.report().table_pages;
    let plan=tables.try_prepare_extension::<256>(added).ok().unwrap();
    assert!(plan.publication_writes().len()>64);
    assert!(plan.publication_writes().len()<=256);
    assert!(unsafe {publication.publish(plan.publication_writes(),allocated)}.is_err());
    let tables=plan.publish(|writes|unsafe {publication.publish_bounded::<256>(writes,allocated)}).unwrap();
    let root=tables.root_physical_address(0).unwrap();
    tables.inspect_roots(&[root]).unwrap();assert!(tables.covers(retained));
    let allocated=tables.report().table_pages;
    let plan=tables.try_prepare_change::<256>(added,Some(Permissions::ReadOnly)).ok().unwrap();
    assert!(unsafe {publication.replace(plan.publication_writes(),allocated,0x60)}.is_err());
    let tables=plan.publish(|writes|unsafe {publication.replace_bounded::<256>(writes,allocated,0x60)}).unwrap();
    let ro=mapping(BASE+0x1ff000,0x100000,chunk,Permissions::ReadOnly);
    assert!(tables.covers(retained));assert!(tables.covers(ro));tables.inspect_roots(&[root]).unwrap();
    let plan=tables.try_prepare_change::<256>(ro,None).ok().unwrap();
    let tables=plan.publish(|writes|unsafe {publication.replace_bounded::<256>(writes,allocated,0x60)}).unwrap();
    assert!(tables.covers(retained));assert!(!tables.covers(ro));tables.inspect_roots(&[root]).unwrap();
}

// Compile the production arena with this fixture's real x86 journal policy.
mod arch { pub(crate) use crate::x86 as paging; }
