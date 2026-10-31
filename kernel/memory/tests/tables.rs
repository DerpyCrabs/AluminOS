//! Synthetic descriptors only: these tests are not production encoding proof.
use aluminos_memory::tables::*;
use aluminos_memory::{
    Manifest, Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
struct Store(Rc<RefCell<Vec<[u64; 512]>>>, Rc<std::cell::Cell<usize>>);
impl Store {
    fn new(n: usize) -> Self {
        Self(
            Rc::new(RefCell::new(vec![[0; 512]; n])),
            Rc::new(std::cell::Cell::new(0)),
        )
    }
}
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.0.borrow().len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.capacity() {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new((id.0 as u64 + 1) * 4096))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.0
            .borrow()
            .get(id.0)
            .and_then(|p| p.get(slot))
            .copied()
            .ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        self.1.set(self.1.get() + 1);
        *self
            .0
            .borrow_mut()
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = raw;
        Ok(())
    }
}
struct Synthetic {
    split: bool,
}
impl TableEncoder for Synthetic {
    type Context = bool; // inherited execute permission
    fn root_count(&self) -> usize {
        if self.split { 2 } else { 1 }
    }
    fn root_context(&self, _: usize) -> bool {
        true
    }
    fn locate(&self, va: VirtAddr) -> Result<Location, TableError> {
        let v = va.get();
        let high = v >> 48;
        if high != 0 && high != 0xffff {
            return Err(TableError::Geometry);
        }
        if !self.split && ((v >> 47) & 1 != u64::from(high == 0xffff)) {
            return Err(TableError::Geometry);
        }
        Ok(Location {
            root: usize::from(self.split && high != 0),
            indices: [39, 30, 21, 12].map(|s| ((v >> s) & 511) as usize),
        })
    }
    fn virtual_address(&self, root: usize, offset: u64) -> Result<VirtAddr, TableError> {
        Ok(VirtAddr::new(
            offset
                | if (self.split && root == 1) || (!self.split && offset & (1 << 47) != 0) {
                    0xffff000000000000
                } else {
                    0
                },
        ))
    }
    fn validate_physical(&self, pa: PhysAddr) -> Result<(), TableError> {
        if pa.get() >= 1 << 40 || pa.get() % 4096 != 0 {
            Err(TableError::Geometry)
        } else {
            Ok(())
        }
    }
    fn invalid(&self) -> u64 {
        0
    }
    fn encode_table(&self, _: usize, pa: PhysAddr) -> Result<u64, TableError> {
        Ok(pa.get() | 1)
    }
    fn encode_leaf(&self, pa: PhysAddr, p: Permissions, k: MemoryKind) -> Result<u64, TableError> {
        Ok(pa.get()
            | 2
            | if p.writable() { 4 } else { 0 }
            | if p.executable() { 8 } else { 0 }
            | if k == MemoryKind::Device { 16 } else { 0 })
    }
    fn decode(
        &self,
        level: usize,
        raw: u64,
        executable: bool,
    ) -> Result<Decoded<bool>, TableError> {
        if raw == 0 {
            return Ok(Decoded::Invalid);
        }
        let address = PhysAddr::new(raw & !4095);
        self.validate_physical(address)?;
        match raw & 3 {
            1 if level < 3 && raw & 4095 & !33 == 0 => Ok(Decoded::Table {
                address,
                context: executable && raw & 32 == 0,
            }),
            2 if level == 3 && raw & 4095 & !30 == 0 => Ok(Decoded::Leaf {
                address,
                access: LeafAccess {
                    readable: true,
                    writable: raw & 4 != 0,
                    executable: executable && raw & 8 != 0,
                    user: false,
                },
                kind: if raw & 16 != 0 {
                    MemoryKind::Device
                } else {
                    MemoryKind::Normal
                },
            }),
            _ => Err(TableError::Descriptor),
        }
    }
}
fn manifest(vas: &[u64], p: Permissions) -> Manifest<16> {
    let mut m = Manifest::new();
    for (i, va) in vas.iter().enumerate() {
        m.insert(
            Mapping::new(
                VirtRange::new(VirtAddr::new(*va), 4096).unwrap(),
                PhysRange::new(PhysAddr::new(0x100000 + i as u64 * 4096), 4096).unwrap(),
                p,
                MemoryKind::Normal,
            )
            .unwrap(),
        )
        .unwrap();
    }
    m
}
#[test]
fn exact_capacity_and_consuming_verification() {
    let inactive = build::<_, _, 4, 16>(
        Store::new(4),
        Synthetic { split: false },
        manifest(&[0], Permissions::ReadOnly),
    )
    .unwrap();
    let verified = inactive.verify().unwrap();
    assert_eq!(
        verified.report(),
        InspectionReport {
            table_pages: 4,
            leaf_pages: 1,
            block_leaves: 0,
            block_read_only: 0,
            block_read_write: 0,
            block_read_execute: 0,
            canonical_leaf_runs: 0,
            root_pages: 1
        }
    );
    assert_eq!(verified.roots(), &[TableId(0)]);
    assert!(matches!(
        build::<_, _, 3, 16>(
            Store::new(3),
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly)
        ),
        Err(TableError::Capacity)
    ));
}
#[test]
fn boundaries_and_both_root_geometries() {
    for split in [false, true] {
        let vas = [
            0,
            (1 << 21) - 4096,
            1 << 21,
            (1 << 30) - 4096,
            1 << 30,
            (1 << 39) - 4096,
            1 << 39,
            0xffff800000000000,
        ];
        let verified = build::<_, _, 32, 16>(
            Store::new(32),
            Synthetic { split },
            manifest(&vas, Permissions::ReadWrite),
        )
        .unwrap()
        .verify()
        .unwrap();
        assert_eq!(verified.report().leaf_pages, vas.len() as u64);
        assert_eq!(verified.report().root_pages, if split { 2 } else { 1 });
    }
}
#[test]
fn rejects_noncanonical_and_physical_width() {
    assert!(matches!(
        build::<_, _, 8, 16>(
            Store::new(8),
            Synthetic { split: false },
            manifest(&[1 << 47], Permissions::ReadOnly)
        ),
        Err(TableError::Geometry)
    ));
    let mut m = Manifest::<1>::new();
    m.insert(
        Mapping::new(
            VirtRange::new(VirtAddr::new(0), 4096).unwrap(),
            PhysRange::new(PhysAddr::new(1 << 40), 4096).unwrap(),
            Permissions::ReadOnly,
            MemoryKind::Normal,
        )
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        build::<_, _, 8, 1>(Store::new(8), Synthetic { split: false }, m),
        Err(TableError::Geometry)
    ));
}
#[test]
fn independently_rejects_corruption() {
    // Known synthetic topology: IDs 0,1,2,3, slots zero; leaf in ID3.
    for (page, slot, raw) in [
        (0, 0, 4097),          // root cycle
        (0, 0, 5 * 4096 + 1),  // unallocated but within capacity
        (0, 0, 99 * 4096 + 1), // outside store
        (0, 1, 2 * 4096 + 1),  // reused child
        (0, 0, 0),             // unreachable allocations / missing mappings
        (0, 0, 0x100002),      // huge/block leaf
        (3, 0, 0),             // missing leaf
        (3, 1, 0x101002),      // extra leaf
        (3, 0, 0x101002),      // wrong PA
        (3, 0, 0x100006),      // writable
        (3, 0, 0x100012),      // wrong kind
        (3, 0, 0x100082),      // reserved bits
        (3, 0, 4097),          // table at leaf level
    ] {
        let store = Store::new(8);
        let mut alias = store.clone();
        let inactive = build::<_, _, 8, 16>(
            store,
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly),
        )
        .unwrap();
        alias.write(TableId(page), slot, raw).unwrap();
        assert!(
            inspect::<_, _, 8, 16>(
                &alias,
                &Synthetic { split: false },
                &[TableId(0)],
                4,
                &manifest(&[0], Permissions::ReadOnly)
            )
            .is_err(),
            "{page} {slot} {raw:x}"
        );
        assert!(inactive.verify().is_err());
    }
}
#[test]
fn effective_ancestor_permissions_are_compared() {
    let store = Store::new(4);
    let mut alias = store.clone();
    let inactive = build::<_, _, 4, 16>(
        store,
        Synthetic { split: false },
        manifest(&[0], Permissions::ReadExecute),
    )
    .unwrap();
    alias.write(TableId(0), 0, 8192 | 1 | 32).unwrap();
    assert!(matches!(inactive.verify(), Err(TableError::Mismatch)));
}
#[test]
fn inspection_rejects_bad_allocation_metadata_and_roots() {
    let store = Store::new(8);
    let _inactive = build::<_, _, 8, 16>(
        store.clone(),
        Synthetic { split: false },
        manifest(&[0], Permissions::ReadOnly),
    )
    .unwrap();
    let m = manifest(&[0], Permissions::ReadOnly);
    for (roots, n) in [
        (vec![], 4),
        (vec![TableId(8)], 4),
        (vec![TableId(0)], 9),
        (vec![TableId(0)], 5),
    ] {
        assert!(
            inspect::<_, _, 8, 16>(&store, &Synthetic { split: false }, &roots, n, &m).is_err()
        );
    }
}
#[test]
fn empty_manifest_has_only_roots_and_dirty_store_is_cleared() {
    let store = Store::new(2);
    store.0.borrow_mut().fill([u64::MAX; 512]);
    let v = build::<_, _, 2, 16>(store, Synthetic { split: true }, Manifest::new())
        .unwrap()
        .verify()
        .unwrap();
    assert_eq!(
        v.report(),
        InspectionReport {
            block_leaves: 0,
            block_read_only: 0,
            block_read_write: 0,
            block_read_execute: 0,
            canonical_leaf_runs: 0,
            root_pages: 2,
            table_pages: 2,
            leaf_pages: 0
        }
    );
}

#[test]
fn rejects_reachable_but_unnecessary_empty_subtrees() {
    let mut store = Store::new(2);
    store.write(TableId(0), 0, 8193).unwrap();
    assert!(
        inspect::<_, _, 2, 16>(
            &store,
            &Synthetic { split: false },
            &[TableId(0)],
            2,
            &Manifest::new()
        )
        .is_err()
    );
}

#[test]
fn bounded_large_intention_and_split_half_crossing() {
    let mut huge = Manifest::<1>::new();
    huge.insert(
        Mapping::new(
            VirtRange::new(VirtAddr::new(0), 1 << 39).unwrap(),
            PhysRange::new(PhysAddr::new(0), 1 << 39).unwrap(),
            Permissions::ReadOnly,
            MemoryKind::Normal,
        )
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        build::<_, _, 4, 1>(Store::new(4), Synthetic { split: false }, huge),
        Err(TableError::Capacity)
    ));
    let mut crossing = Manifest::<1>::new();
    crossing
        .insert(
            Mapping::new(
                VirtRange::new(VirtAddr::new((1 << 48) - 4096), 8192).unwrap(),
                PhysRange::new(PhysAddr::new(0), 8192).unwrap(),
                Permissions::ReadOnly,
                MemoryKind::Normal,
            )
            .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        build::<_, _, 8, 1>(Store::new(8), Synthetic { split: true }, crossing),
        Err(TableError::Geometry)
    ));
}

struct FailingStore {
    inner: Store,
    fail_after: usize,
    writes: usize,
    dropped: Rc<std::cell::Cell<bool>>,
}
impl Drop for FailingStore {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}
impl TableStore for FailingStore {
    fn capacity(&self) -> usize {
        self.inner.capacity()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        self.inner.physical_address(id)
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.inner.read(id, slot)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        self.writes += 1;
        if self.writes > self.fail_after {
            Err(TableError::Storage)
        } else {
            self.inner.write(id, slot, raw)
        }
    }
}
#[test]
fn write_failures_discard_partially_built_owner() {
    let dropped = Rc::new(std::cell::Cell::new(false));
    let store = FailingStore {
        inner: Store::new(4),
        fail_after: 600,
        writes: 0,
        dropped: dropped.clone(),
    };
    assert!(matches!(
        build::<_, _, 4, 16>(
            store,
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly)
        ),
        Err(TableError::Storage)
    ));
    assert!(dropped.get());
}
#[test]
fn metadata_bound_can_be_smaller_than_store() {
    assert!(matches!(
        build::<_, _, 3, 16>(
            Store::new(8),
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly)
        ),
        Err(TableError::Capacity)
    ));
    assert!(matches!(
        build::<_, _, 0, 16>(Store::new(8), Synthetic { split: false }, Manifest::new()),
        Err(TableError::Capacity)
    ));
}

#[test]
fn capacity_is_preflighted_before_any_write() {
    let store = Store::new(3);
    store.0.borrow_mut().fill([0xdead; 512]);
    let observed = store.clone();
    assert!(matches!(
        build::<_, _, 3, 16>(
            store,
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly)
        ),
        Err(TableError::Capacity)
    ));
    assert!(observed.0.borrow().iter().flatten().all(|v| *v == 0xdead));
    assert_eq!(observed.1.get(), 0);
}
struct DuplicateIdentity(Store);
impl TableStore for DuplicateIdentity {
    fn capacity(&self) -> usize {
        self.0.capacity()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        self.0
            .physical_address(TableId(if id.0 == 3 { 2 } else { id.0 }))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.0.read(id, slot)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        self.0.write(id, slot, raw)
    }
}
#[test]
fn all_required_physical_identities_are_preflighted_before_writes() {
    let store = Store::new(4);
    store.0.borrow_mut().fill([0xdead; 512]);
    let observed = store.clone();
    assert!(matches!(
        build::<_, _, 4, 16>(
            DuplicateIdentity(store),
            Synthetic { split: false },
            manifest(&[0], Permissions::ReadOnly)
        ),
        Err(TableError::Allocation)
    ));
    assert!(observed.0.borrow().iter().flatten().all(|v| *v == 0xdead));
    assert_eq!(observed.1.get(), 0);
}

#[test]
fn post_activation_inspection_requires_exact_roots_and_fresh_entries() {
    let store = Store::new(4);
    let mut alias = store.clone();
    let verified = build::<_, _, 4, 16>(
        store,
        Synthetic { split: false },
        manifest(&[0], Permissions::ReadOnly),
    )
    .unwrap()
    .verify()
    .unwrap();
    let root = verified.root_physical_address(0).unwrap();
    assert_eq!(root, PhysAddr::new(4096));
    assert!(verified.root_physical_address(1).is_err());
    assert!(verified.inspect_roots(&[]).is_err());
    assert!(verified.inspect_roots(&[PhysAddr::new(8192)]).is_err());
    assert_eq!(verified.inspect_roots(&[root]).unwrap().leaf_pages, 1);
    alias.write(TableId(3), 0, 0).unwrap();
    assert!(verified.inspect_roots(&[root]).is_err());
}

#[test]
fn required_pages_is_exact_and_never_writes() {
    let store = Store::new(16);
    let format = Synthetic { split: false };
    let m = manifest(&[0, 0x200000], Permissions::ReadWrite);
    let needed = required_pages::<_, _, 16, 16>(&store, &format, &m).unwrap();
    assert_eq!(store.1.get(), 0);
    let report = build::<_, _, 16, 16>(store.clone(), format, m)
        .unwrap()
        .verify()
        .unwrap()
        .report();
    assert_eq!(needed, report.table_pages);
}

#[test]
fn eight_gib_four_kib_topology_counts_every_table_without_writes() {
    let mut m = Manifest::<16>::new();
    m.insert(Mapping::new(
        VirtRange::new(VirtAddr::new(0), 8 << 30).unwrap(),
        PhysRange::new(PhysAddr::new(0x10000000), 8 << 30).unwrap(),
        Permissions::ReadWrite, MemoryKind::Normal,
    ).unwrap()).unwrap();
    let store = Store::new(4106); // root + PDPT + 8 PDs + 4096 PTs
    assert_eq!(required_pages::<_, _, 4200, 16>(&store, &Synthetic{split:false}, &m), Ok(4106));
    assert_eq!(store.1.get(), 0);
    let short = Store::new(4105);
    assert_eq!(required_pages::<_, _, 4200, 16>(&short, &Synthetic{split:false}, &m), Err(TableError::Capacity));
    assert_eq!(short.1.get(), 0);
}

#[test]
fn prefix_membership_survives_nonmonotonic_roots_and_full_capacity() {
    let m = manifest(&[0xffff800000200000, 0x200000, 0xffff800000000000, 0], Permissions::ReadOnly);
    let store=Store::new(10);
    // Two roots each need one L1, one L2 and two L3 tables.
    assert_eq!(required_pages::<_, _, 10, 16>(&store,&Synthetic{split:true},&m),Ok(10));
    assert_eq!(store.1.get(),0);
    assert_eq!(required_pages::<_, _, 9, 16>(&store,&Synthetic{split:true},&m),Err(TableError::Capacity));
    assert_eq!(store.1.get(),0);
}

// Default span validation must retain checks on interior 4 KiB pages. Checking
// only first/last pages would accept these deliberately inconsistent encoders.
struct InteriorFault {
    physical: bool,
}
impl TableEncoder for InteriorFault {
    type Context = bool;
    fn root_count(&self) -> usize {
        1
    }
    fn root_context(&self, _: usize) -> bool {
        true
    }
    fn locate(&self, va: VirtAddr) -> Result<Location, TableError> {
        if !self.physical && va.get() == 4096 {
            return Err(TableError::Geometry);
        }
        Synthetic { split: false }.locate(va)
    }
    fn virtual_address(&self, root: usize, offset: u64) -> Result<VirtAddr, TableError> {
        Synthetic { split: false }.virtual_address(root, offset)
    }
    fn validate_physical(&self, pa: PhysAddr) -> Result<(), TableError> {
        if self.physical && pa.get() == 0x401000 {
            return Err(TableError::Geometry);
        }
        Synthetic { split: false }.validate_physical(pa)
    }
    fn invalid(&self) -> u64 {
        Synthetic { split: false }.invalid()
    }
    fn encode_table(&self, level: usize, pa: PhysAddr) -> Result<u64, TableError> {
        Synthetic { split: false }.encode_table(level, pa)
    }
    fn encode_leaf(&self, pa: PhysAddr, p: Permissions, k: MemoryKind) -> Result<u64, TableError> {
        Synthetic { split: false }.encode_leaf(pa, p, k)
    }
    fn decode(&self, level: usize, raw: u64, c: bool) -> Result<Decoded<bool>, TableError> {
        Synthetic { split: false }.decode(level, raw, c)
    }
}
#[test]
fn default_span_validation_checks_interior_geometry_and_physical_pages_before_writes() {
    let mut m = Manifest::<16>::new();
    m.insert(
        Mapping::new(
            VirtRange::new(VirtAddr::new(0), 3 * 4096).unwrap(),
            PhysRange::new(PhysAddr::new(0x400000), 3 * 4096).unwrap(),
            Permissions::ReadWrite,
            MemoryKind::Normal,
        )
        .unwrap(),
    )
    .unwrap();
    for physical in [false, true] {
        let store = Store::new(8);
        let before = store.1.get();
        let encoder = InteriorFault { physical };
        assert!(encoder.locate(VirtAddr::new(0)).is_ok());
        assert!(encoder.locate(VirtAddr::new(8192)).is_ok());
        assert_eq!(
            required_pages::<_, _, 8, 16>(&store, &encoder, &m),
            Err(TableError::Geometry)
        );
        assert!(matches!(
            build::<_, _, 8, 16>(store.clone(), encoder, m.clone()),
            Err(TableError::Geometry)
        ));
        assert_eq!(store.1.get(), before);
    }
}

#[test]
fn retained_normal_translation_checks_permissions_and_exact_bounds() {
    for permissions in [Permissions::ReadWrite, Permissions::ReadOnly, Permissions::ReadExecute] {
        let verified = build::<_, _, 8, 16>(Store::new(8), Synthetic { split: false },
            manifest(&[0x4000], permissions)).unwrap().verify().unwrap();
        let base = if permissions == Permissions::ReadWrite { Some(0x100000) } else { None };
        assert_eq!(verified.normal_physical(VirtAddr::new(0x4000)).map(PhysAddr::get), base);
        assert_eq!(verified.normal_physical(VirtAddr::new(0x4fff)).map(PhysAddr::get), base.map(|p| p + 4095));
        assert_eq!(verified.normal_physical(VirtAddr::new(0x3fff)), None);
        assert_eq!(verified.normal_physical(VirtAddr::new(0x5000)), None);
    }
}

#[test]
fn retained_normal_extent_requires_one_complete_rw_intention() {
    for permissions in [Permissions::ReadWrite, Permissions::ReadOnly] {
        let mut mappings=Manifest::<16>::new();
        mappings.insert(Mapping::new(
            VirtRange::new(VirtAddr::new(0x4000),3*4096).unwrap(),
            PhysRange::new(PhysAddr::new(0x100000),3*4096).unwrap(),
            permissions,MemoryKind::Normal).unwrap()).unwrap();
        let verified=build::<_,_,8,16>(Store::new(8),Synthetic {split:false},mappings)
            .unwrap().verify().unwrap();
        let expected=if permissions==Permissions::ReadWrite {Some(0x100003)} else {None};
        assert_eq!(verified.normal_physical_extent(VirtAddr::new(0x4003),3*4096-3).map(PhysAddr::get),expected);
        for (start,len) in [(0x4000,0),(0x3fff,2),(0x4000,3*4096+1),(0x6fff,2),(u64::MAX,2)] {
            assert_eq!(verified.normal_physical_extent(VirtAddr::new(start),len),None);
        }
    }
}

#[test]
fn retained_extent_never_bridges_a_fragment_or_device_mapping() {
    for kind in [MemoryKind::Normal,MemoryKind::Device] {
        let mut mappings=Manifest::<16>::new();
        for (va,pa) in [(0x4000,0x100000),(0x5000,0x200000)] {
            mappings.insert(Mapping::new(VirtRange::new(VirtAddr::new(va),4096).unwrap(),
                PhysRange::new(PhysAddr::new(pa),4096).unwrap(),Permissions::ReadWrite,kind).unwrap()).unwrap();
        }
        let verified=build::<_,_,8,16>(Store::new(8),Synthetic {split:false},mappings)
            .unwrap().verify().unwrap();
        assert_eq!(verified.normal_physical_extent(VirtAddr::new(0x4fff),2),None);
        assert_eq!(verified.normal_physical_extent(VirtAddr::new(0x4000),8192),None);
        assert_eq!(verified.normal_physical_extent(VirtAddr::new(0x4000),4096).map(PhysAddr::get),
            if kind==MemoryKind::Normal {Some(0x100000)} else {None});
    }
}
