//! Sorted immutable intention lookup does not retain hardware authority.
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
fn scrambled_adjacent_intentions_keep_every_read_fresh_across_mutation() {
    for runs in [false, true] {
        let mappings = [
            mapping(
                0x408000,
                0x208000,
                2,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
            mapping(
                0x400000,
                0x200000,
                2,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
            mapping(
                0x404000,
                0x204000,
                2,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
            mapping(
                0x402000,
                0x202000,
                2,
                Permissions::ReadWrite,
                MemoryKind::Normal,
            ),
        ];
        let (t, store) = fixture(&mappings, runs);
        let roots: Vec<_> = (0..t.report().root_pages)
            .map(|root| t.root_physical_address(root).unwrap())
            .collect();
        for _ in 0..2 {
            store.reads.borrow_mut().clear();
            store.queries.borrow_mut().clear();
            t.inspect_roots(&roots).unwrap();
            assert_eq!(store.reads.borrow().len(), t.report().table_pages * 512);
            assert_eq!(
                &store.queries.borrow()[t.report().root_pages..],
                &(0..t.report().table_pages).collect::<Vec<_>>()
            );
        }
        let expected = format(runs)
            .encode_leaf(
                PhysAddr::new(0x202000),
                Permissions::ReadWrite,
                MemoryKind::Normal,
            )
            .unwrap();
        let (table, slot) = store
            .pages
            .borrow()
            .iter()
            .enumerate()
            .find_map(|(table, page)| {
                page.iter()
                    .position(|raw| *raw == expected)
                    .map(|slot| (table, slot))
            })
            .unwrap();
        store.pages.borrow_mut()[table][slot] = 0;
        assert!(t.inspect_roots(&roots).is_err());
        store.pages.borrow_mut()[table][slot] = expected;
        t.inspect_roots(&roots).unwrap();
    }
}
