//! Focused production arena boundary and additive policy tests; no hardware access.
use crate::boot_memory::BootManifest;
use crate::boot_store::{extension_allowed, publication_offset};
use aluminos_memory::tables::{ExtensionWrite, TableError, TableId};
use aluminos_memory::{
    Mapping, MemoryKind as K, Permissions as P, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
fn mapping(va: u64, pa: u64, pages: u64, kind: K) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
        P::ReadWrite,
        kind,
    )
    .unwrap()
}
#[test]
fn mapping_admission_retains_normal_rw_and_excludes_known_ram_for_devices() {
    let mut retained = BootManifest::new();
    retained
        .insert(mapping(0xffff800000100000, 0x100000, 2, K::Normal))
        .unwrap();
    retained
        .insert(mapping(0xffff800000102000, 0x102000, 2, K::Normal))
        .unwrap();
    assert!(extension_allowed(&retained, mapping(0x400000, 0x101000, 2, K::Normal)).is_ok());
    assert!(extension_allowed(&retained, mapping(0x400000, 0x103000, 2, K::Normal)).is_err());
    assert!(extension_allowed(&retained, mapping(0x400000, 0x100000, 1, K::Device)).is_err());
    assert!(extension_allowed(&retained, mapping(0x400000, 0x200000, 1, K::Device)).is_ok());
    let rx = Mapping::new(
        VirtRange::new(VirtAddr::new(0x400000), 4096).unwrap(),
        PhysRange::new(PhysAddr::new(0x100000), 4096).unwrap(),
        P::ReadExecute,
        K::Normal,
    )
    .unwrap();
    assert!(extension_allowed(&retained, rx).is_err());
    assert!(extension_allowed(&retained, mapping(0x400000, 0x100000, 65, K::Normal)).is_err());
    assert!(
        extension_allowed(
            &retained,
            mapping(0x400000, 0x200000, 1, K::BootFramebuffer)
        )
        .is_err()
    );
}
#[test]
fn mapping_publication_checks_arena_identity_slot_expected_and_validity() {
    let w = ExtensionWrite {
        table: TableId(2),
        table_address: PhysAddr::new(0x12000),
        slot: 511,
        expected: 0,
        value: 0x3003,
    };
    assert_eq!(publication_offset(0x10000, 512, 4, &w, 0), Ok(1535));
    for bad in [
        ExtensionWrite {
            table: TableId(4),
            ..w
        },
        ExtensionWrite {
            table_address: PhysAddr::new(0x13000),
            ..w
        },
        ExtensionWrite { slot: 512, ..w },
        ExtensionWrite { expected: 1, ..w },
        ExtensionWrite { value: 0, ..w },
    ] {
        assert!(publication_offset(0x10000, 512, 4, &bad, 0).is_err());
    }
    assert_eq!(
        publication_offset(0x10000, 512, 4, &w, 1),
        Err(TableError::Mismatch)
    );
    assert!(publication_offset(0x10000, 2, 4, &w, 0).is_err());
    assert!(publication_offset(u64::MAX - 4095, 512, 4, &w, 0).is_err());
}

use crate::arm_paging;
use crate::x86_paging;
use aluminos_memory::tables::{PreparedExtension, TableEncoder, VerifiedTables, build};
#[test]
fn mapping_real_arena_publication_with_both_encoders_and_recovery() {
    // Debug builds retain several by-value copies of the 8192-entry manifest
    // while publishing a recoverable extension. Size only this test thread.
    std::thread::Builder::new().stack_size(64 * 1024 * 1024)
        .spawn(exercise_arenas).unwrap().join().unwrap();
}
fn exercise_arenas() {
    let (start, end) = crate::boot_store::arena_virtual_extent();
    // SAFETY: sole test acquires this permanent static backing exactly once;
    // numeric physical identity is synthetic. No active hardware tables are used.
    let store = unsafe { crate::boot_store::take(0x100000, start, end) }.unwrap();
    exercise(
        store,
        arm_paging::Format::new(arm_paging::Snapshot {
            physical_bits: 48,
            mair: 0xff,
            normal_slot: 0,
            device_slot: 1,
            tcr: 0x5_b510_3510,
            sctlr: 1,
        })
        .unwrap(),
    );
    let (start, end) = crate::boot_store::transition_virtual_extent();
    // SAFETY: distinct permanent static test arena, exact synthetic identity.
    let store = unsafe { crate::boot_store::take_transition(0x800000, start, end) }.unwrap();
    exercise(
        store,
        x86_paging::Format::new(x86_paging::Snapshot {
            physical_bits: 48,
            pat: 6,
            normal_slot: 0,
            device_slot: 1,
            nx: true,
            pat_supported: true,
            cr0: 0x80010001,
            cr4: 32,
            efer: 0xd00,
            uniform_wb_mtrrs: true,
        })
        .unwrap(),
    );
}
fn exercise<F: TableEncoder>(mut store: crate::boot_store::Store, format: F) {
    let mut publication = store.publication();
    let mut manifest = BootManifest::new();
    let old = mapping(0, 0x400000, 1, K::Normal);
    manifest.insert(old).unwrap();
    let retained = store.retain_manifest(&manifest).unwrap();
    assert!(retained.covers(old));
    assert!(store.retain_manifest(&manifest).is_err());
    assert!(retained.covers(old));
    let v = build::<_, _, 512, {crate::boot_memory::MAP_CAPACITY}>(store, format, manifest)
        .unwrap()
        .verify()
        .unwrap();
    let v = match v.try_prepare_extension::<64>(old) {
        Err((_, owner)) => owner,
        Ok(_) => panic!("overlap accepted"),
    };
    let allocated = v.report().table_pages;
    let request = mapping(1 << 21, 0x401000, 2, K::Normal);
    let plan = match v.try_prepare_extension::<64>(request) {
        Ok(plan) => plan,
        Err(_) => panic!("valid extension rejected"),
    };
    let first = plan.publication_writes()[0];
    let bad = ExtensionWrite { slot: 512, ..first };
    // SAFETY: same test-only arena; deliberate bad numeric input must be rejected
    // before the otherwise valid first write. The real plan must still publish.
    assert!(unsafe { publication.publish(&[first, bad], allocated) }.is_err());
    let v = plan
        .publish(|writes| {
            // SAFETY: plan and private token identify the same test-only arena.
            unsafe { publication.publish(writes, allocated) }
        })
        .unwrap();
    assert!(v.covers(old));
    assert!(v.covers(request));
    let roots: Vec<_> = (0..v.report().root_pages)
        .map(|i| v.root_physical_address(i).unwrap())
        .collect();
    assert_eq!(v.inspect_roots(&roots).unwrap().leaf_pages, 3);
    // A second publication cannot overwrite the now-valid ancestor.
    assert!(unsafe { publication.publish(&[first], allocated) }.is_err());
    assert_eq!(v.inspect_roots(&roots).unwrap(), v.report());
    let allocated=v.report().table_pages;
    let removal=v.try_prepare_change::<64>(request,None).unwrap_or_else(|_|panic!("owned removal rejected"));
    let v=removal.publish(|writes| {
        // SAFETY: the change planner inspected these exact leaves in this
        // test's exclusively owned arena; there are no CPUs walking its roots.
        unsafe {publication.replace(writes,allocated,0)}
    }).unwrap();
    assert!(v.covers(old));
    assert!(!v.covers(request));
    assert_eq!(v.inspect_roots(&roots).unwrap().leaf_pages,1);
    println!(
        "mapping sizes: owner={} plan={} recoverable_result={}",
        core::mem::size_of::<VerifiedTables<crate::boot_store::Store, F, 512, {crate::boot_memory::MAP_CAPACITY}>>(),
        core::mem::size_of::<PreparedExtension<crate::boot_store::Store, F, 512, {crate::boot_memory::MAP_CAPACITY}, 64>>(),
        core::mem::size_of::<
            Result<
                PreparedExtension<crate::boot_store::Store, F, 512, {crate::boot_memory::MAP_CAPACITY}, 64>,
                (
                    TableError,
                    VerifiedTables<crate::boot_store::Store, F, 512, {crate::boot_memory::MAP_CAPACITY}>
                ),
            >,
        >()
    );
}
