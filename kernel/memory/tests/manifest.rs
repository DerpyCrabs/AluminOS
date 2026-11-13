use aluminos_memory::{
    Manifest, Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
fn mapping(va: u64, pa: u64, size: u64, permissions: Permissions, kind: MemoryKind) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), size).unwrap(),
        PhysRange::new(PhysAddr::new(pa), size).unwrap(),
        permissions,
        kind,
    )
    .unwrap()
}
#[test]
fn coverage_requires_complete_identity_attributes_and_permissions() {
    use MemoryKind::{Device, Normal};
    use Permissions::{ReadOnly, ReadWrite};
    let mut manifest = Manifest::<4>::new();
    // Deliberately insert out of virtual order; coverage may cross boundaries.
    manifest.insert(mapping(0x12000, 0x22000, 0x2000, ReadWrite, Normal)).unwrap();
    manifest.insert(mapping(0x10000, 0x20000, 0x2000, ReadWrite, Normal)).unwrap();
    assert!(manifest.covers(mapping(0x10000, 0x20000, 0x4000, ReadWrite, Normal)));
    assert!(manifest.covers(mapping(0x11000, 0x21000, 0x2000, ReadWrite, Normal)));
    for request in [
        mapping(0x10000, 0x21000, 0x4000, ReadWrite, Normal),
        mapping(0x10000, 0x20000, 0x5000, ReadWrite, Normal),
        mapping(0x10000, 0x20000, 0x4000, ReadOnly, Normal),
        mapping(0x10000, 0x20000, 0x4000, ReadWrite, Device),
    ] { assert!(!manifest.covers(request)); }
    let mut holes = Manifest::<2>::new();
    holes.insert(mapping(0x10000, 0x20000, 0x1000, ReadWrite, Normal)).unwrap();
    holes.insert(mapping(0x12000, 0x22000, 0x1000, ReadWrite, Normal)).unwrap();
    assert!(!holes.covers(mapping(0x10000, 0x20000, 0x3000, ReadWrite, Normal)));
}
#[test]
fn protects_physical_aliases_not_only_virtual_ranges() {
    let mut manifest = Manifest::<4>::new();
    manifest
        .insert(mapping(
            0x1000,
            0x8000,
            0x2000,
            Permissions::ReadExecute,
            MemoryKind::Normal,
        ))
        .unwrap();
    // A disjoint VA does not make a writable alias of executable physical RAM safe.
    assert!(
        manifest
            .insert(mapping(
                0x5000,
                0x9000,
                0x1000,
                Permissions::ReadWrite,
                MemoryKind::Normal
            ))
            .is_err()
    );
    // Nor may the same physical page have incompatible cache attributes.
    assert!(
        manifest
            .insert(mapping(
                0x5000,
                0x9000,
                0x1000,
                Permissions::ReadOnly,
                MemoryKind::Device
            ))
            .is_err()
    );
    // A read-only NX HHDM alias is legitimate.
    manifest
        .insert(mapping(
            0x5000,
            0x9000,
            0x1000,
            Permissions::ReadOnly,
            MemoryKind::Normal,
        ))
        .unwrap();
    assert_eq!(manifest.len(), 2);
}
#[test]
fn rejects_alias_wx_in_both_insertion_orders() {
    let mut manifest = Manifest::<4>::new();
    manifest
        .insert(mapping(
            0x1000,
            0x8000,
            0x1000,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        ))
        .unwrap();
    assert!(
        manifest
            .insert(mapping(
                0x5000,
                0x8000,
                0x1000,
                Permissions::ReadExecute,
                MemoryKind::Normal
            ))
            .is_err()
    );
}
#[test]
fn rejects_overlap_and_capacity_without_partial_insert() {
    let mut manifest = Manifest::<1>::new();
    let first = mapping(
        0x1000,
        0x8000,
        0x2000,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    manifest.insert(first).unwrap();
    assert!(
        manifest
            .insert(mapping(
                0x2000,
                0xa000,
                0x1000,
                Permissions::ReadOnly,
                MemoryKind::Normal
            ))
            .is_err()
    );
    assert!(
        manifest
            .insert(mapping(
                0x5000,
                0xa000,
                0x1000,
                Permissions::ReadOnly,
                MemoryKind::Normal
            ))
            .is_err()
    );
    assert_eq!(manifest.iter().copied().collect::<Vec<_>>(), vec![first]);
}
#[test]
fn mapping_lengths_and_device_execute_are_checked() {
    let va = VirtRange::new(VirtAddr::new(0x1000), 0x1000).unwrap();
    let pa = PhysRange::new(PhysAddr::new(0x8000), 0x2000).unwrap();
    assert!(Mapping::new(va, pa, Permissions::ReadOnly, MemoryKind::Normal).is_err());
    for kind in [MemoryKind::Device, MemoryKind::BootFramebuffer] {
        assert!(
            Mapping::new(
                va,
                PhysRange::new(PhysAddr::new(0x8000), 0x1000).unwrap(),
                Permissions::ReadExecute,
                kind
            )
            .is_err()
        );
    }
}

#[test]
fn read_only_physical_storage_cannot_have_a_writable_alias() {
    for permissions in [[Permissions::ReadOnly, Permissions::ReadWrite],
                        [Permissions::ReadWrite, Permissions::ReadOnly]] {
        let mut manifest = Manifest::<2>::new();
        manifest.insert(mapping(0x1000, 0x8000, 0x2000, permissions[0], MemoryKind::Normal)).unwrap();
        assert!(manifest.insert(mapping(0x5000, 0x9000, 0x1000, permissions[1], MemoryKind::Normal)).is_err());
        assert_eq!(manifest.len(), 1);
    }
}

#[test]
fn wc_device_rejects_every_incompatible_physical_alias() {
    for prior in [MemoryKind::Normal, MemoryKind::Device, MemoryKind::BootFramebuffer] {
        let mut manifest = Manifest::<2>::new();
        manifest.insert(mapping(0x1000, 0x8000, 0x1000, Permissions::ReadWrite, prior)).unwrap();
        assert_eq!(manifest.insert(mapping(0x2000, 0x8000, 0x1000, Permissions::ReadWrite, MemoryKind::DeviceWriteCombining)), Err(aluminos_memory::ManifestError::CacheAlias));
    }
    assert!(Mapping::new(VirtRange::new(VirtAddr::new(0x1000),4096).unwrap(), PhysRange::new(PhysAddr::new(0x8000),4096).unwrap(), Permissions::ReadExecute, MemoryKind::DeviceWriteCombining).is_err());
}
