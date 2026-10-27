//! Fresh exact descriptor runs with the production ARM encoder; no hardware access.
#![forbid(unsafe_code)]
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
use aluminos_memory::{tables::*, *};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};
#[derive(Clone)]
struct Store {
    pages: Rc<RefCell<Vec<[u64; 512]>>>,
    reads: Rc<RefCell<Vec<(usize, usize)>>>,
}
impl Store {
    fn new() -> Self {
        Self {
            pages: Rc::new(RefCell::new(vec![[0; 512]; 32])),
            reads: Rc::default(),
        }
    }
}
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.pages.borrow().len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.capacity() {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new(0x10000000 + id.0 as u64 * 4096))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.reads.borrow_mut().push((id.0, slot));
        self.pages
            .borrow()
            .get(id.0)
            .and_then(|p| p.get(slot))
            .copied()
            .ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        *self
            .pages
            .borrow_mut()
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = raw;
        Ok(())
    }
}
fn format(runs: bool) -> arm::Format {
    let f = arm::Format::new_with_framebuffer(arm::Snapshot {
        physical_bits: 48,
        mair: 0x44ff,
        normal_slot: 0,
        device_slot: 2,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    })
    .unwrap();
    if runs {
        f.with_canonical_leaf_runs()
    } else {
        f
    }
}
fn mapping(va: u64, pa: u64, pages: u64, p: Permissions, k: MemoryKind) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
        p,
        k,
    )
    .unwrap()
}
type Tables = VerifiedTables<Store, arm::Format, 32, 16>;
fn fixture(mappings: &[Mapping], runs: bool) -> (Tables, Store) {
    let store = Store::new();
    let mut m = Manifest::new();
    for x in mappings {
        m.insert(*x).unwrap();
    }
    let t = build::<_, _, 32, 16>(store.clone(), format(runs), m)
        .unwrap()
        .verify()
        .unwrap();
    (t, store)
}
fn roots(t: &Tables) -> Vec<PhysAddr> {
    (0..t.report().root_pages)
        .map(|r| t.root_physical_address(r).unwrap())
        .collect()
}
fn slot(t: &Tables, store: &Store, va: u64, target_level: usize) -> (TableId, usize) {
    let f = format(true);
    let loc = f.locate(VirtAddr::new(va)).unwrap();
    let mut id = t.roots()[loc.root];
    let mut context = f.root_context(loc.root);
    for level in 0..target_level {
        match f
            .decode(level, store.read(id, loc.indices[level]).unwrap(), context)
            .unwrap()
        {
            Decoded::Table {
                address,
                context: next,
            } => {
                id = TableId(((address.get() - 0x10000000) / 4096) as usize);
                context = next
            }
            _ => panic!("not ancestor"),
        }
    }
    (id, loc.indices[target_level])
}
#[test]
fn explicit_opt_in_reads_every_descriptor_exactly_once_and_preserves_default() {
    let m = mapping(
        0x10000,
        0x400000,
        384,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    for runs in [false, true] {
        let (t, store) = fixture(&[m], runs);
        store.reads.borrow_mut().clear();
        let r = t.inspect_roots(&roots(&t)).unwrap();
        assert_eq!(r.canonical_leaf_runs, u64::from(runs));
        assert_eq!(r.leaf_pages, 384);
        let reads = store.reads.borrow();
        assert_eq!(reads.len(), r.table_pages * 512);
        assert_eq!(
            reads.iter().copied().collect::<BTreeSet<_>>().len(),
            reads.len()
        );
        for id in 0..r.table_pages {
            for slot in 0..512 {
                assert!(reads.contains(&(id, slot)));
            }
        }
    }
    assert!(!format(false).canonical_leaf_runs());
    assert!(!format(false).with_static_blocks().canonical_leaf_runs());
}
#[test]
fn first_middle_last_and_attribute_corruption_are_freshly_rejected() {
    let m = mapping(
        0x10000,
        0x400000,
        12,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let (t, mut store) = fixture(&[m], true);
    for index in [0, 6, 11] {
        let (id, s) = slot(&t, &store, 0x10000 + index * 4096, 3);
        let old = store.read(id, s).unwrap();
        for bad in [
            old ^ 4096,
            old | (1 << 7),
            old | (1 << 6),
            old & !(1 << 10),
            old & !(1 << 54),
            old | (1 << 52),
            old & !2,
        ] {
            store.write(id, s, bad).unwrap();
            assert!(t.inspect_roots(&roots(&t)).is_err());
            store.write(id, s, old).unwrap();
            assert_eq!(t.inspect_roots(&roots(&t)).unwrap().canonical_leaf_runs, 1);
        }
    }
}
#[test]
fn runs_stop_at_intention_hole_attribute_and_l3_boundaries() {
    for (second, permissions) in [
        (0x15000, Permissions::ReadWrite),
        (0x16000, Permissions::ReadWrite),
        (0x15000, Permissions::ReadOnly),
    ] {
        let a = mapping(
            0x10000,
            0x400000,
            5,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        );
        let b = mapping(second, 0x400000 + (second - 0x10000), 7, permissions, MemoryKind::Normal);
        let (t, mut store) = fixture(&[a, b], true);
        assert_eq!(t.report().canonical_leaf_runs, 2);
        assert_eq!(t.report().leaf_pages, 12);
        if second == 0x16000 {
            let (id, s) = slot(&t, &store, 0x15000, 3);
            store
                .write(
                    id,
                    s,
                    format(true)
                        .encode_leaf(
                            PhysAddr::new(0x600000),
                            Permissions::ReadWrite,
                            MemoryKind::Normal,
                        )
                        .unwrap(),
                )
                .unwrap();
            assert!(t.inspect_roots(&roots(&t)).is_err());
        }
    }
    let (t, _) = fixture(
        &[mapping(
            0x1fe000,
            0x400000,
            4,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        )],
        true,
    );
    assert_eq!(t.report().canonical_leaf_runs, 2);
    assert_eq!(t.report().leaf_pages, 4);
    for kind in [MemoryKind::Device, MemoryKind::BootFramebuffer] {
        let (t, _) = fixture(
            &[mapping(0x10000, 0x400000, 4, Permissions::ReadWrite, kind)],
            true,
        );
        assert_eq!(t.report().canonical_leaf_runs, 0);
        assert_eq!(t.report().leaf_pages, 4);
    }
    let (t, _) = fixture(
        &[mapping(
            0x10000,
            0x400000,
            1,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        )],
        true,
    );
    assert_eq!(t.report().canonical_leaf_runs, 0);
}
#[test]
fn inherited_permissions_and_noncanonical_alternate_encodings_cannot_bypass_checks() {
    let rw = mapping(
        0x10000,
        0x400000,
        12,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let (t, mut store) = fixture(&[rw], true);
    let (id, s) = slot(&t, &store, 0x10000, 0);
    let old = store.read(id, s).unwrap();
    store.write(id, s, old | (1 << 62)).unwrap();
    assert!(t.inspect_roots(&roots(&t)).is_err());
    let rx = mapping(
        0x10000,
        0x400000,
        12,
        Permissions::ReadExecute,
        MemoryKind::Normal,
    );
    let (t, mut store) = fixture(&[rx], true);
    let (id, s) = slot(&t, &store, 0x10000, 0);
    let old = store.read(id, s).unwrap();
    store.write(id, s, old | (1 << 59)).unwrap();
    assert!(t.inspect_roots(&roots(&t)).is_err());
    for runs in [false, true] {
        let (t, mut store) = fixture(&[rw], runs);
        let (id, s) = slot(&t, &store, 0x10000, 0);
        let old = store.read(id, s).unwrap();
        store.write(id, s, old | (1 << 59)).unwrap();
        let (id, s) = slot(&t, &store, 0x16000, 3);
        let old = store.read(id, s).unwrap();
        store.write(id, s, old & !(1 << 53)).unwrap();
        // Ancestor PXN still makes the noncanonical leaf effectively NX. The old
        // decoder accepts it; exact canonical opt-in deliberately rejects it.
        assert_eq!(t.inspect_roots(&roots(&t)).is_ok(), !runs);
    }
    let ro = mapping(
        0x10000,
        0x400000,
        12,
        Permissions::ReadOnly,
        MemoryKind::Normal,
    );
    let (t, mut store) = fixture(&[ro], true);
    let (id, s) = slot(&t, &store, 0x10000, 0);
    let old = store.read(id, s).unwrap();
    store.write(id, s, old | (1 << 62) | (1 << 59)).unwrap();
    assert!(t.inspect_roots(&roots(&t)).is_ok());
}
#[test]
fn checked_pa_stride_cannot_carry_into_attributes() {
    let f = format(true);
    let v = VirtRange::new(VirtAddr::new(0x10000), 8192).unwrap();
    let p = PhysRange::new(PhysAddr::new((1 << 48) - 8192), 8192).unwrap();
    let first = f
        .canonical_leaf_run(
            v,
            p,
            Permissions::ReadWrite,
            MemoryKind::Normal,
            f.root_context(0),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        first + 4096,
        f.encode_leaf(
            PhysAddr::new((1 << 48) - 4096),
            Permissions::ReadWrite,
            MemoryKind::Normal
        )
        .unwrap()
    );
    let bad = PhysRange::new(PhysAddr::new((1 << 48) - 4096), 8192).unwrap();
    assert!(
        f.canonical_leaf_run(
            v,
            bad,
            Permissions::ReadWrite,
            MemoryKind::Normal,
            f.root_context(0)
        )
        .is_err()
    );
}
#[test]
fn changed_old_run_and_no_op_publication_still_fail_fresh_readback() {
    let m = mapping(
        0x10000,
        0x400000,
        12,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let add = mapping(
        0x20000,
        0x500000,
        1,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let (t, _) = fixture(&[m], true);
    assert!(
        t.try_prepare_extension::<64>(add)
            .ok()
            .unwrap()
            .publish(|_| Ok(()))
            .is_err()
    );
    let (t, mut store) = fixture(&[m], true);
    let (id, s) = slot(&t, &store, 0x16000, 3);
    let plan = t.try_prepare_extension::<64>(add).ok().unwrap();
    let old = store.read(id, s).unwrap();
    store.write(id, s, old ^ 4096).unwrap();
    let before = store.pages.borrow().clone();
    assert!(
        plan.publish(|_| panic!("corrupt old run reached callback"))
            .is_err()
    );
    assert_eq!(*store.pages.borrow(), before);
}
