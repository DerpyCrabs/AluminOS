//! Real x86 encoder and production permanent store. No privileged instructions.
// Host fixture: no CXX large boot arena platform selection.
mod board { pub const CXX_LARGE_BOOT_ARENA: bool = false; }
#[path = "../../src/boot_memory.rs"]
mod boot_memory;
#[path = "../../src/boot_store.rs"]
mod boot_store;
#[path = "../../../arch/x86_64/paging.rs"]
mod x86;
use aluminos_memory::{tables::*, *};
fn mapping(va: u64, pa: u64, pages: u64, access: Permissions) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
        access,
        MemoryKind::Normal,
    )
    .unwrap()
}
#[test]
fn exact_removal_protection_and_reuse_real_store() {
    let (start, end) = boot_store::arena_virtual_extent();
    let store = unsafe { boot_store::take(start, start, end) }.unwrap();
    let mut publication = store.publication();
    let format = x86::Format::new(x86::Snapshot {
        physical_bits: 48,
        pat: 6,
        normal_slot: 0,
        device_slot: 1,
        nx: true,
        pat_supported: true,
        cr0: (1 << 31) | (1 << 16) | 1,
        cr4: 1 << 5,
        efer: (1 << 8) | (1 << 10) | (1 << 11),
        uniform_wb_mtrrs: true,
    })
    .unwrap();
    let original = mapping(0x1000, 0x100000, 2, Permissions::ReadWrite);
    let retained = mapping(0xffff_8000_0010_0000, 0x100000, 2, Permissions::ReadWrite);
    let mut manifest = Manifest::<16>::new();
    manifest.insert(retained).unwrap();
    manifest.insert(original).unwrap();
    let mut tables = build::<_, _, 512, 16>(store, format, manifest)
        .unwrap()
        .verify()
        .unwrap();
    let root = tables.root_physical_address(0).unwrap();
    let allocated = tables.report().table_pages;
    // Exact intentions only: a strict subset cannot acquire change authority.
    tables = match tables
        .try_prepare_change::<64>(mapping(0x1000, 0x100000, 1, Permissions::ReadWrite), None)
    {
        Err((_, owner)) => owner,
        Ok(_) => panic!("partial change accepted"),
    };
    // Protect all leaves while preserving a hardware A/D update at publication.
    let ro = mapping(0x1000, 0x100000, 2, Permissions::ReadOnly);
    let plan = tables
        .try_prepare_change::<64>(original, Some(Permissions::ReadOnly))
        .ok()
        .unwrap();
    assert_eq!(plan.publication_writes().len(), 2);
    tables = plan
        .publish(|writes| unsafe {
            for w in writes {
                let slot = (w.table_address.get() as *mut u64).add(w.slot);
                slot.write_volatile(w.expected | 0x60);
            }
            publication.replace(writes, allocated, 0x60)
        })
        .unwrap();
    assert!(tables.covers(ro));
    assert!(tables.covers(retained));
    assert!(!tables.covers(original));
    // The retained manifest now deliberately contains a RW backing alias and
    // its RO owned view. Cloning for another extension/removal must preserve
    // both without relaxing validation of the new request or splitting either.
    let extra = mapping(0x9000, 0x300000, 1, Permissions::ReadWrite);
    tables = tables
        .try_prepare_extension::<64>(extra)
        .ok()
        .unwrap()
        .publish(|writes| unsafe { publication.publish(writes, allocated) })
        .unwrap();
    assert!(tables.covers(ro) && tables.covers(retained) && tables.covers(extra));
    tables = tables
        .try_prepare_change::<64>(extra, None)
        .ok()
        .unwrap()
        .publish(|writes| unsafe { publication.replace(writes, allocated, 0x60) })
        .unwrap();
    assert!(tables.covers(ro) && tables.covers(retained));
    assert!(tables.vacant(extra.virtual_range()).unwrap());
    tables = match tables.try_prepare_change::<1>(ro, None) {
        Err((_, owner)) => owner,
        Ok(_) => panic!("write limit ignored"),
    };
    tables = tables
        .try_prepare_change::<64>(ro, None)
        .ok()
        .unwrap()
        .publish(|writes| unsafe { publication.replace(writes, allocated, 0x60) })
        .unwrap();
    assert_eq!(tables.inspect_roots(&[root]).unwrap().leaf_pages, 2);
    assert!(tables.covers(retained));
    assert_eq!(tables.report().table_pages, allocated); // retained reachable tables
    assert!(tables.vacant(original.virtual_range()).unwrap());
    tables = tables
        .try_prepare_extension::<64>(original)
        .ok()
        .unwrap()
        .publish(|writes| unsafe { publication.publish(writes, allocated) })
        .unwrap();
    assert_eq!(tables.report().table_pages, allocated);
    assert!(
        tables
            .try_prepare_change::<64>(original, Some(Permissions::ReadOnly))
            .ok()
            .unwrap()
            .publish(|_| Ok(()))
            .is_err()
    );
}

#[test]
fn owned_alias_is_view_permission_only_and_never_executable() {
    let rw = mapping(0x1000, 0x100000, 1, Permissions::ReadWrite);
    let ro = mapping(0x2000, 0x100000, 1, Permissions::ReadOnly);
    let rx = mapping(0x3000, 0x100000, 1, Permissions::ReadExecute);
    let mut manifest = Manifest::<8>::new();
    manifest.insert(rw).unwrap();
    assert_eq!(
        manifest.insert(ro),
        Err(ManifestError::WritableReadOnlyAlias)
    );
    manifest.insert_owned_alias(ro).unwrap();
    assert_eq!(
        manifest.insert(rx),
        Err(ManifestError::WritableExecutableAlias)
    );
    assert_eq!(
        manifest.insert_owned_alias(rx),
        Err(ManifestError::WritableExecutableAlias)
    );
}

// Compile the production arena with this fixture's real x86 journal policy.
mod arch { pub(crate) use crate::x86 as paging; }
