#![forbid(unsafe_code)]
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
#[path = "../../../arch/x86_64/paging.rs"]
mod x86;
use aluminos_memory::tables::*;
use aluminos_memory::{MemoryKind as K, Permissions as P, PhysAddr, VirtAddr};
fn arm() -> arm::Format {
    arm::Format::new(arm::Snapshot {
        physical_bits: 48,
        mair: 0xff,
        normal_slot: 0,
        device_slot: 1,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    })
    .unwrap()
}
fn x86() -> x86::Format {
    x86::Format::new(x86::Snapshot {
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
    .unwrap()
}
#[derive(Clone)]
struct Store(std::rc::Rc<std::cell::RefCell<Vec<[u64; 512]>>>);
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.0.borrow().len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.0.borrow().len() {
            Err(TableError::Storage)
        } else {
            Ok(PhysAddr::new((id.0 as u64 + 1) * 4096))
        }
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

use aluminos_memory::{Manifest, Mapping, PhysRange, VirtRange};
fn mapping(va: u64, pa: u64, pages: u64, p: P, k: K) -> Mapping {
    Mapping::new(
        VirtRange::new(VirtAddr::new(va), pages * 4096).unwrap(),
        PhysRange::new(PhysAddr::new(pa), pages * 4096).unwrap(),
        p,
        k,
    )
    .unwrap()
}
fn fixture<F: TableEncoder>(
    f: F,
    capacity: usize,
) -> (VerifiedTables<Store, F, 32, 16>, Store, Mapping) {
    let store = Store(std::rc::Rc::new(std::cell::RefCell::new(vec![
        [0; 512];
        capacity
    ])));
    let old = mapping(0, 0x100000, 1, P::ReadWrite, K::Normal);
    let mut manifest = Manifest::new();
    manifest.insert(old).unwrap();
    let verified = build(store.clone(), f, manifest).unwrap().verify().unwrap();
    (verified, store, old)
}
#[test]
fn additive_both_formats() {
    additive(arm());
    additive(x86());
}
fn additive<F: TableEncoder + Copy>(f: F) {
    let (mut v, mut store, old) = fixture(f, 32);
    for va in [4096, (1 << 21) - 4096, 1 << 30, 1 << 39, 0xffff800000000000] {
        let before = store.0.borrow().clone();
        let next = mapping(va, 0x200000 + (va & 0xfff000), 1, P::ReadWrite, K::Normal);
        let plan = v.prepare_extension::<16>(next).unwrap();
        assert_eq!(*store.0.borrow(), before); // Preparation never writes.
        for write in plan.publication_writes() {
            assert_eq!(before[write.table.0][write.slot], write.expected);
        }
        v = plan
            .publish(|writes| {
                for w in writes {
                    assert_eq!(store.read(w.table, w.slot)?, w.expected);
                    store.write(w.table, w.slot, w.value)?;
                }
                Ok(())
            })
            .unwrap();
        assert!(v.covers(old));
        assert!(v.covers(next));
        for (id, page) in before.iter().enumerate() {
            for (slot, raw) in page.iter().enumerate() {
                if *raw != 0 {
                    assert_eq!(store.read(TableId(id), slot).unwrap(), *raw);
                }
            }
        }
        let roots: Vec<_> = (0..f.root_count())
            .map(|i| v.root_physical_address(i).unwrap())
            .collect();
        assert_eq!(v.inspect_roots(&roots).unwrap(), v.report());
    }
}
#[test]
fn failures_never_write() {
    failures(arm());
    failures(x86());
}
fn failures<F: TableEncoder + Copy>(f: F) {
    for next in [
        mapping(0, 0x100000, 1, P::ReadWrite, K::Normal),
        mapping(4096, 0x100000, 1, P::ReadWrite, K::Device),
        mapping(4096, 0x100000, 1, P::ReadOnly, K::Normal),
        mapping(4096, 0x100000, 1, P::ReadExecute, K::Normal),
        mapping(1 << 48, 0x200000, 1, P::ReadWrite, K::Normal),
    ] {
        let (v, store, _) = fixture(f, 32);
        let before = store.0.borrow().clone();
        assert!(v.prepare_extension::<16>(next).is_err());
        assert_eq!(*store.0.borrow(), before);
    }
    for capacity in [f.root_count() + 3, f.root_count() + 4] {
        let (v, store, _) = fixture(f, capacity);
        let before = store.0.borrow().clone();
        assert!(matches!(
            v.prepare_extension::<16>(mapping(1 << 39, 0x200000, 1, P::ReadWrite, K::Normal)),
            Err(TableError::Capacity)
        ));
        assert_eq!(*store.0.borrow(), before);
    }
    let (v, store, _) = fixture(f, 32);
    let before = store.0.borrow().clone();
    assert!(matches!(
        v.prepare_extension::<0>(mapping(4096, 0x200000, 1, P::ReadWrite, K::Normal)),
        Err(TableError::Capacity)
    ));
    assert_eq!(*store.0.borrow(), before);
    let (v, mut store, _) = fixture(f, 32);
    store.write(TableId(0), 511, 2).unwrap();
    let before = store.0.borrow().clone();
    assert!(
        v.prepare_extension::<16>(mapping(4096, 0x200000, 1, P::ReadWrite, K::Normal))
            .is_err()
    );
    assert_eq!(*store.0.borrow(), before);
}

#[test]
fn publication_requires_readback_and_revalidates() {
    publication(arm());
    publication(x86());
}
fn publication<F: TableEncoder + Copy>(f: F) {
    let next = mapping(1 << 30, 0x300000, 2, P::ReadOnly, K::Normal);
    let (v, store, _) = fixture(f, 32);
    let plan = v.prepare_extension::<16>(next).unwrap();
    assert_eq!(plan.new_pages().count(), 2);
    assert_eq!(plan.publication_writes().len(), 1);
    assert_eq!(plan.initialization_writes().len(), 3);
    // New table contents are written before the publication callback runs.
    let init = plan.initialization_writes().to_vec();
    assert!(
        plan.publish(|_| {
            for w in &init {
                assert_eq!(store.read(w.table, w.slot)?, w.value);
            }
            Ok(()) // No actual publication: strict readback must reject it.
        })
        .is_err()
    );
    let (v, mut store, _) = fixture(f, 32);
    let plan = v.prepare_extension::<16>(next).unwrap();
    store.write(TableId(0), 511, 2).unwrap();
    let before = store.0.borrow().clone();
    assert!(
        plan.publish(|_| panic!("must reject before publication"))
            .is_err()
    );
    assert_eq!(*store.0.borrow(), before);

    // A range crossing a leaf-table boundary shares its older ancestors.
    let (v, mut store, old) = fixture(f, 32);
    let next = mapping((1 << 21) - 4096, 0x300000, 2, P::ReadOnly, K::Normal);
    let plan = v.prepare_extension::<16>(next).unwrap();
    assert_eq!(plan.new_pages().count(), 1);
    let v = plan
        .publish(|writes| {
            for w in writes {
                store.write(w.table, w.slot, w.value)?;
            }
            Ok(())
        })
        .unwrap();
    assert!(v.covers(old));
    assert!(v.covers(next));
    assert_eq!(v.report().leaf_pages, 3);
}

struct Identities {
    store: Store,
    duplicate_from: std::rc::Rc<std::cell::Cell<usize>>,
}
impl TableStore for Identities {
    fn capacity(&self) -> usize {
        self.store.capacity()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        self.store
            .physical_address(if id.0 >= self.duplicate_from.get() {
                TableId(0)
            } else {
                id
            })
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.store.read(id, slot)
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        self.store.write(id, slot, raw)
    }
}
#[test]
fn identities_and_manifest_capacity_are_preflighted() {
    identities(arm());
    identities(x86());
}
fn identities<F: TableEncoder + Copy>(f: F) {
    for change_after_prepare in [false, true] {
        let store = Store(std::rc::Rc::new(std::cell::RefCell::new(vec![
            [0; 512];
            32
        ])));
        let duplicate_from = std::rc::Rc::new(std::cell::Cell::new(usize::MAX));
        let backend = Identities {
            store: store.clone(),
            duplicate_from: duplicate_from.clone(),
        };
        let mut m = Manifest::<2>::new();
        m.insert(mapping(0, 0x100000, 1, P::ReadWrite, K::Normal))
            .unwrap();
        let v = build::<_, _, 32, 2>(backend, f, m)
            .unwrap()
            .verify()
            .unwrap();
        let allocated = v.report().table_pages;
        let next = mapping(1 << 30, 0x300000, 1, P::ReadWrite, K::Normal);
        let before = store.0.borrow().clone();
        if change_after_prepare {
            let plan = v.prepare_extension::<16>(next).unwrap();
            duplicate_from.set(allocated);
            assert!(matches!(
                plan.publish(|_| panic!("identity changed")),
                Err(TableError::Allocation)
            ));
        } else {
            duplicate_from.set(allocated);
            assert!(matches!(
                v.prepare_extension::<16>(next),
                Err(TableError::Allocation)
            ));
        }
        assert_eq!(*store.0.borrow(), before);
    }
    let store = Store(std::rc::Rc::new(std::cell::RefCell::new(vec![
        [0; 512];
        32
    ])));
    let mut m = Manifest::<1>::new();
    m.insert(mapping(0, 0x100000, 1, P::ReadWrite, K::Normal))
        .unwrap();
    let v = build::<_, _, 32, 1>(store.clone(), f, m)
        .unwrap()
        .verify()
        .unwrap();
    let before = store.0.borrow().clone();
    assert!(matches!(
        v.prepare_extension::<16>(mapping(4096, 0x200000, 1, P::ReadWrite, K::Normal)),
        Err(TableError::Manifest(
            aluminos_memory::ManifestError::Capacity
        ))
    ));
    assert_eq!(*store.0.borrow(), before);
}

#[test]
fn rejected_preparation_returns_owner_for_retry() {
    recover(arm());
    recover(x86());
}
fn recover<F: TableEncoder + Copy>(f: F) {
    let (mut v, mut store, old) = fixture(f, 32);
    let before = store.0.borrow().clone();
    let request = mapping(4096, 0x200000, 1, P::ReadWrite, K::Normal);
    for invalid in [old, mapping(1 << 48, 0x200000, 1, P::ReadWrite, K::Normal)] {
        v = match v.try_prepare_extension::<16>(invalid) {
            Err((_, owner)) => owner,
            Ok(_) => panic!("invalid request accepted"),
        };
        assert!(v.covers(old));
        assert_eq!(*store.0.borrow(), before);
    }
    v = match v.try_prepare_extension::<0>(request) {
        Err((TableError::Capacity, owner)) => owner,
        _ => panic!("write capacity must preserve owner"),
    };
    assert_eq!(*store.0.borrow(), before);
    let plan = match v.try_prepare_extension::<16>(request) {
        Ok(plan) => plan,
        Err(_) => panic!("retry should succeed"),
    };
    let v = plan
        .publish(|writes| {
            for w in writes {
                store.write(w.table, w.slot, w.value)?;
            }
            Ok(())
        })
        .unwrap();
    assert!(v.covers(old));
    assert!(v.covers(request));

    let (v, store, old) = fixture(f, f.root_count() + 3);
    let before = store.0.borrow().clone();
    let v =
        match v.try_prepare_extension::<16>(mapping(1 << 39, 0x300000, 1, P::ReadWrite, K::Normal))
        {
            Err((TableError::Capacity, owner)) => owner,
            _ => panic!("arena exhaustion must preserve owner"),
        };
    assert!(v.covers(old));
    assert_eq!(*store.0.borrow(), before);
    // A shared leaf-table slot still fits after the arena allocation failure.
    assert!(v.try_prepare_extension::<16>(request).is_ok());
}

#[test]
fn intention_and_root_queries_do_not_claim_fresh_descriptor_validation() {
    let (v, mut store, old) = fixture(arm(), 32);
    let roots: Vec<_> = (0..2).map(|i| v.root_physical_address(i).unwrap()).collect();
    assert_eq!(v.check_root_addresses(&roots), Ok(()));
    assert_eq!(v.check_root_addresses(&roots[..1]), Err(TableError::Geometry));
    assert_eq!(v.check_root_addresses(&[PhysAddr::new(0), roots[1]]), Err(TableError::Mismatch));
    assert_eq!(v.intentions_vacant(old.virtual_range()), Ok(false));
    let vacant = VirtRange::new(VirtAddr::new(4096), 4096).unwrap();
    assert_eq!(v.intentions_vacant(vacant), Ok(true));
    store.write(v.roots()[0], 0, 0).unwrap();
    // Safe numeric APIs remain honest even for externally mutable stores.
    assert_eq!(v.check_root_addresses(&roots), Ok(()));
    assert_eq!(v.intentions_vacant(vacant), Ok(true));
    assert!(v.inspect_roots(&roots).is_err());
    assert!(v.vacant(vacant).is_err());
}
