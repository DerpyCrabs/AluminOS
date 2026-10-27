//! Operation-local physical identity indexing with fresh store queries.
#![forbid(unsafe_code)]
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
use aluminos_memory::{tables::*, *};
use std::{cell::RefCell, rc::Rc};
#[derive(Clone)]
struct Store {
    pages: Rc<RefCell<Vec<[u64; 512]>>>,
    reads: Rc<RefCell<Vec<(usize, usize)>>>,
    identities: Rc<RefCell<Vec<u64>>>,
    queries: Rc<RefCell<Vec<usize>>>,
}
impl Store {
    fn new() -> Self {
        Self {
            pages: Rc::new(RefCell::new(vec![[0; 512]; 32])),
            reads: Rc::default(),
            identities: Rc::new(RefCell::new(
                (0..32).map(|id| 0x10000000 + (31 - id) * 4096).collect(),
            )),
            queries: Rc::default(),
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
        self.queries.borrow_mut().push(id.0);
        Ok(PhysAddr::new(self.identities.borrow()[id.0]))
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
#[test]
fn future_duplicate_rejected_and_all_capacity_identities_queried() {
    let original = mapping(
        0x400000,
        0x200000,
        4,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let (t, store) = fixture(&[original], true);
    let allocated = t.report().table_pages as usize;
    store.queries.borrow_mut().clear();
    let next = mapping(
        0x800000,
        0x600000,
        2,
        Permissions::ReadWrite,
        MemoryKind::Normal,
    );
    let plan = t
        .try_prepare_extension::<16>(next)
        .map_err(|(e, _)| e)
        .unwrap();
    // Old-tree inspection first, then every arena slot, then prospective inspection.
    let queries = store.queries.borrow();
    assert_eq!(
        &queries[allocated..allocated + 32],
        &(0..32).collect::<Vec<_>>()
    );
    drop(queries);
    let t = plan
        .publish(|writes| {
            for w in writes {
                store.clone().write(w.table, w.slot, w.value)?;
            }
            Ok(())
        })
        .unwrap();
    let last = store.identities.borrow()[0];
    store.identities.borrow_mut()[31] = last;
    store.queries.borrow_mut().clear();
    let allocated = t.report().table_pages as usize;
    assert_eq!(
        t.try_prepare_extension::<16>(mapping(
            0xc00000,
            0xa00000,
            1,
            Permissions::ReadWrite,
            MemoryKind::Normal
        ))
        .err()
        .unwrap()
        .0,
        TableError::Allocation
    );
    assert_eq!(
        &store.queries.borrow()[allocated..],
        &(0..32).collect::<Vec<_>>()
    );
}
#[test]
fn changed_identity_before_publish_is_requeried_and_rejected() {
    let (t, store) = fixture(
        &[mapping(
            0x400000,
            0x200000,
            2,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        )],
        false,
    );
    let plan = t
        .try_prepare_extension::<16>(mapping(
            0x800000,
            0x600000,
            2,
            Permissions::ReadWrite,
            MemoryKind::Normal,
        ))
        .map_err(|(e, _)| e)
        .unwrap();
    store.identities.borrow_mut()[1] += 0x10000000;
    assert!(
        plan.publish(|_| panic!("must reject before publication"))
            .is_err()
    );
}
