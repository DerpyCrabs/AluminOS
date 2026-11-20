//! Fresh generic verification with the real opt-in ARM encoder; no hardware or unsafe code.
#![forbid(unsafe_code)]
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
use aluminos_memory::{tables::*, *};
use std::{cell::RefCell, rc::Rc};
#[derive(Clone)]
struct Store(Rc<RefCell<Vec<[u64; 512]>>>);
impl Store {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(vec![[0; 512]; 32])))
    }
    fn resolve(&self, pa: PhysAddr) -> TableId {
        TableId(((pa.get() - 0x10000000) / 4096) as usize)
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
        Ok(PhysAddr::new(0x10000000 + id.0 as u64 * 4096))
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
        *self
            .0
            .borrow_mut()
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = raw;
        Ok(())
    }
}
fn format(blocks: bool) -> arm::Format {
    let f = arm::Format::new(arm::Snapshot {
        physical_bits: 48,
        mair: 0xff,
        normal_slot: 0,
        device_slot: 1,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    })
    .unwrap();
    if blocks { f.with_static_blocks() } else { f }
}
fn mapping(va: u64, pa: u64, pages: u64, p: Permissions) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
        p,
        MemoryKind::Normal,
    )
    .unwrap()
}
type Tables = VerifiedTables<Store, arm::Format, 32, 16>;
fn fixture(mappings: &[Mapping], blocks: bool) -> (Tables, Store) {
    let store = Store::new();
    let mut manifest = Manifest::new();
    for m in mappings {
        manifest.insert(*m).unwrap();
    }
    let needed = required_pages::<_, _, 32, 16>(&store, &format(blocks), &manifest).unwrap();
    let t = build::<_, _, 32, 16>(store.clone(), format(blocks), manifest)
        .unwrap()
        .verify()
        .unwrap();
    assert_eq!(t.report().table_pages, needed);
    (t, store)
}
fn l2_slot(t: &Tables, store: &Store, va: u64) -> (TableId, usize) {
    let f = format(true);
    let loc = f.locate(VirtAddr::new(va)).unwrap();
    let mut id = t.roots()[loc.root];
    let mut context = f.root_context(loc.root);
    for level in 0..2 {
        match f
            .decode(level, store.read(id, loc.indices[level]).unwrap(), context)
            .unwrap()
        {
            Decoded::Table {
                address,
                context: next,
            } => {
                id = store.resolve(address);
                context = next
            }
            _ => panic!("expected ancestor table"),
        }
    }
    (id, loc.indices[2])
}
fn roots(t: &Tables) -> Vec<PhysAddr> {
    (0..t.report().root_pages)
        .map(|r| t.root_physical_address(r).unwrap())
        .collect()
}
fn assert_block_permissions(report: InspectionReport, access: Permissions, count: u64) {
    assert_eq!(report.block_leaves, count);
    assert_eq!(report.block_read_only, if access == Permissions::ReadOnly { count } else { 0 });
    assert_eq!(report.block_read_write, if access == Permissions::ReadWrite { count } else { 0 });
    assert_eq!(report.block_read_execute, if access == Permissions::ReadExecute { count } else { 0 });
}
#[test]
fn aligned_blocks_prefix_tail_and_default_encoder_have_exact_page_coverage() {
    for (m, expected) in [
        (mapping(0x200000, 0x400000, 512, Permissions::ReadWrite), 1),
        (mapping(0x201000, 0x401000, 1024, Permissions::ReadWrite), 1),
        (mapping(0x200000, 0x401000, 1024, Permissions::ReadWrite), 0),
        (mapping(0x200000, 0x400000, 512, Permissions::ReadOnly), 1),
        (mapping(0x200000, 0x400000, 512, Permissions::ReadExecute), 1),
        (mapping(0x201000, 0x401000, 1024, Permissions::ReadOnly), 1),
        (mapping(0x201000, 0x401000, 1024, Permissions::ReadExecute), 1),
    ] {
        let (blocks, _) = fixture(&[m], true);
        let (plain, _) = fixture(&[m], false);
        assert_eq!(blocks.report().leaf_pages, m.virtual_range().page_count());
        assert_eq!(blocks.report().block_leaves, expected);
        assert_eq!(plain.report().block_leaves, 0);
        assert_block_permissions(blocks.report(), m.permissions(), expected);
        assert_block_permissions(plain.report(), m.permissions(), 0);
        assert!(blocks.covers(m) && plain.covers(m));
        assert_eq!(
            plain.report().table_pages,
            blocks.report().table_pages + expected as usize
        );
    }
}
#[test]
fn never_crosses_intentions_even_uniform_and_fresh_blocks_cannot_hide_holes_or_attributes() {
    for left_access in [Permissions::ReadWrite, Permissions::ReadOnly, Permissions::ReadExecute] {
        for (left_pages, right_start, right_access) in [
            (256, 0x300000, Permissions::ReadWrite),
            (255, 0x300000, Permissions::ReadWrite),
            (256, 0x300000, Permissions::ReadOnly),
        ] {
            let left = mapping(0x200000, 0x400000, left_pages, left_access);
            let right = mapping(
                right_start,
                0x400000 + (right_start - 0x200000),
                256,
                right_access,
            );
            let (t, mut store) = fixture(&[left, right], true);
            assert_eq!(t.report().block_leaves, 0);
            let (id, slot) = l2_slot(&t, &store, 0x200000);
            store
                .write(
                    id,
                    slot,
                    format(true)
                        .encode_block(
                            2,
                            PhysAddr::new(0x400000),
                            left_access,
                            MemoryKind::Normal,
                        )
                        .unwrap(),
                )
                .unwrap();
            assert!(t.inspect_roots(&roots(&t)).is_err());
            // Independently inspect only the four reachable parent pages, excluding
            // the now-unreachable L3 tail. Failure must be the whole-span mismatch,
            // not merely detection of an orphan left by this corruption fixture.
            let mut manifest = Manifest::<16>::new();
            manifest.insert(left).unwrap();
            manifest.insert(right).unwrap();
            assert_eq!(
                inspect::<_, _, 32, 16>(
                    &store,
                    &format(true),
                    t.roots(),
                    t.report().table_pages - 1,
                    &manifest
                ),
                Err(TableError::Mismatch)
            );
        }
    }
}

#[test]
fn fresh_readback_rejects_block_physical_permissions_alignment_and_descriptor_corruption() {
    let m = mapping(0x200000, 0x400000, 512, Permissions::ReadWrite);
    let (t, mut store) = fixture(&[m], true);
    let (id, slot) = l2_slot(&t, &store, 0x200000);
    let old = store.read(id, slot).unwrap();
    for bad in [
        old ^ (1 << 21),
        old | (1 << 7),
        old | 4096,
        old & !(1 << 10),
        old | (1 << 52),
    ] {
        store.write(id, slot, bad).unwrap();
        assert!(t.inspect_roots(&roots(&t)).is_err());
        store.write(id, slot, old).unwrap();
        assert_eq!(t.inspect_roots(&roots(&t)).unwrap().block_leaves, 1);
    }
}
#[test]
fn ro_rx_blocks_reject_changed_leaf_and_effective_ancestor_permissions() {
    for access in [Permissions::ReadOnly, Permissions::ReadExecute] {
        let m = mapping(0x200000, 0x400000, 512, access);
        let (t, mut store) = fixture(&[m], true);
        let (id, slot) = l2_slot(&t, &store, 0x200000);
        let old = store.read(id, slot).unwrap();
        for bad in [old ^ (1 << 7), old ^ (1 << 53), old | (1 << 6)] {
            store.write(id, slot, bad).unwrap();
            assert!(t.inspect_roots(&roots(&t)).is_err());
            store.write(id, slot, old).unwrap();
        }
        assert_eq!(t.inspect_roots(&roots(&t)).unwrap().block_leaves, 1);
    }
    // Restrictive ancestors must participate in effective permission checks.
    for (access, restriction) in [
        (Permissions::ReadWrite, 1 << 62),
        (Permissions::ReadExecute, 1 << 59),
    ] {
        let m = mapping(0x200000, 0x400000, 512, access);
        let (t, mut store) = fixture(&[m], true);
        let loc = format(true).locate(m.virtual_range().start()).unwrap();
        let root = t.roots()[loc.root];
        let old = store.read(root, loc.indices[0]).unwrap();
        store.write(root, loc.indices[0], old | restriction).unwrap();
        assert!(t.inspect_roots(&roots(&t)).is_err());
        store.write(root, loc.indices[0], old).unwrap();
        assert_eq!(t.inspect_roots(&roots(&t)).unwrap().block_leaves, 1);
    }
}
fn publish(plan: PreparedExtension<Store, arm::Format, 32, 16, 520>, store: &mut Store) -> Tables {
    plan.publish(|writes| {
        for w in writes {
            store.write(w.table, w.slot, w.value)?;
        }
        Ok(())
    })
    .unwrap()
}
#[test]
fn runtime_remains_four_k_and_owned_changes_work_beside_static_blocks() {
    for access in [Permissions::ReadWrite, Permissions::ReadOnly, Permissions::ReadExecute] {
        let stable = mapping(0x200000, 0x400000, 512, access);
        let (t, mut store) = fixture(&[stable], true);
        let expected = if access.executable() { TableError::Mismatch } else { TableError::Descriptor };
        let t = match t.try_prepare_change::<520>(stable, Some(Permissions::ReadOnly)) {
            Err((error, t)) if error == expected => t,
            _ => panic!("block mutation accepted"),
        };
        let owned = mapping(0x800000, 0xc00000, 512, Permissions::ReadWrite);
        let t = publish(
            t.try_prepare_extension::<520>(owned).ok().unwrap(),
            &mut store,
        );
        assert_eq!(t.report().block_leaves, 1);
        assert_eq!(t.report().leaf_pages, 1024);
        assert!(t.covers(stable) && t.covers(owned));
        let t = publish(
            t.try_prepare_change::<520>(owned, Some(Permissions::ReadOnly))
                .ok()
                .unwrap(),
            &mut store,
        );
        assert_eq!(t.report().block_leaves, 1);
        assert!(t.covers(mapping(0x800000, 0xc00000, 512, Permissions::ReadOnly)));
        let t = publish(
            t.try_prepare_change::<520>(
                mapping(0x800000, 0xc00000, 512, Permissions::ReadOnly),
                None,
            )
            .ok()
            .unwrap(),
            &mut store,
        );
        assert_eq!(t.report().block_leaves, 1);
        assert_eq!(t.report().leaf_pages, 512);
        assert!(t.vacant(owned.virtual_range()).unwrap());
        assert_block_permissions(t.report(), access, 1);
        assert_block_permissions(t.inspect_roots(&roots(&t)).unwrap(), access, 1);
    }
}

#[test]
fn no_op_publication_and_changed_old_block_cannot_certify_extension() {
    let stable = mapping(0x200000, 0x400000, 512, Permissions::ReadWrite);
    let owned = mapping(0x800000, 0xc00000, 1, Permissions::ReadWrite);
    let (t, _) = fixture(&[stable], true);
    assert!(
        t.try_prepare_extension::<520>(owned)
            .ok()
            .unwrap()
            .publish(|_| Ok(()))
            .is_err()
    );
    let (t, mut store) = fixture(&[stable], true);
    let (id, slot) = l2_slot(&t, &store, 0x200000);
    let plan = t.try_prepare_extension::<520>(owned).ok().unwrap();
    let bad = store.read(id, slot).unwrap() ^ (1 << 21);
    store.write(id, slot, bad).unwrap();
    let before = store.0.borrow().clone();
    assert!(
        plan.publish(|_| panic!("old corruption reached publication"))
            .is_err()
    );
    assert_eq!(*store.0.borrow(), before);
}
#[test]
fn dense_blocks_fit_the_arena_while_four_kib_leaves_exhaust_it() {
    let mut manifest = Manifest::<16>::new();
    manifest
        .insert(mapping(0x200000, 0x400000, 5 * 512, Permissions::ReadWrite))
        .unwrap();
    let tables = build::<_, _, 4, 16>(Store::new(), format(true), manifest.clone())
        .unwrap().verify().unwrap();
    assert_eq!(tables.report().block_leaves, 5);
    assert_eq!(tables.report().leaf_pages, 5 * 512);
    assert_eq!(
        required_pages::<_, _, 4, 16>(&Store::new(), &format(false), &manifest),
        Err(TableError::Capacity)
    );
}
