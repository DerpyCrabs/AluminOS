//! Numeric model of the exclusive-owner boundary. The Rc publication handle is
//! an unavoidable alias in this fake store: each test simulates the unsafe
//! admission obligation with one synchronous caller, a fixed encoder/identity,
//! no hardware mutation, and mutation only in its exact publication callback.
//! Deliberate violations below are fault injection to check fail-closed behavior,
//! not examples satisfying the production admission contract.
#[path = "../../../arch/aarch64/paging.rs"]
mod arm;
#[path = "../../../arch/x86_64/paging.rs"]
mod x86;
use aluminos_memory::tables::*;
use aluminos_memory::{
    Manifest, Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn arm() -> arm::Format {
    arm::Format::new(arm::Snapshot {
        physical_bits: 48,
        mair: 0xff,
        normal_slot: 0,
        device_slot: 1,
        tcr: 0x5_b510_3510,
        sctlr: 1,
    })
    .unwrap().with_owned_blocks()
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
struct Store {
    pages: Rc<RefCell<Vec<[u64; 512]>>>,
    reads: Rc<Cell<usize>>,
    identities: Rc<Cell<usize>>,
    scatter: bool,
    fail_write: Rc<Cell<bool>>,
}
impl Store {
    fn new(capacity: usize) -> Self {
        Self {
            pages: Rc::new(RefCell::new(vec![[0; 512]; capacity])),
            reads: Rc::new(Cell::new(0)),
            identities: Rc::new(Cell::new(0)),
            scatter: false,
            fail_write: Rc::new(Cell::new(false)),
        }
    }

}
impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.pages.borrow().len()
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        self.identities.set(self.identities.get() + 1);
        if id.0 >= self.capacity() {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new(
            (id.0 as u64 + 1) * 4096 * if self.scatter { 2 } else { 1 },
        ))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        self.reads.set(self.reads.get() + 1);
        self.pages
            .borrow()
            .get(id.0)
            .and_then(|p| p.get(slot))
            .copied()
            .ok_or(TableError::Storage)
    }
    fn write(&mut self, id: TableId, slot: usize, value: u64) -> Result<(), TableError> {
        if self.fail_write.get() {
            return Err(TableError::Storage);
        }
        *self
            .pages
            .borrow_mut()
            .get_mut(id.0)
            .and_then(|p| p.get_mut(slot))
            .ok_or(TableError::Storage)? = value;
        Ok(())
    }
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
type Owner<F> = OwnedTables<Store, F, 64, 16>;
fn admit<F: TableEncoder>(v: VerifiedTables<Store, F, 64, 16>) -> Result<Owner<F>, TableError> {
    // SAFETY: numerical test model described above; no concurrent or hardware access.
    unsafe { OwnedTables::admit(v) }
}
fn fixture<F: TableEncoder>(f: F, capacity: usize, initial: Mapping) -> (Owner<F>, Store) {
    let store = Store::new(capacity);
    let mut manifest = Manifest::new();
    manifest.insert(initial).unwrap();
    let v = build(store.clone(), f, manifest).unwrap().verify().unwrap();
    (admit(v).unwrap(), store)
}
fn publish<F: TableEncoder, const W: usize>(
    plan: OwnedPlan<'_, Store, F, 64, 16, W>,
    callback: impl FnOnce(&[ExtensionWrite]) -> Result<(), TableError>,
) -> Result<InspectionReport, TableError> {
    // SAFETY: successful callbacks synchronously apply exactly these numeric writes.
    // Fault-injection callers explicitly violate this obligation to test rejection.
    unsafe { plan.publish(callback) }
}
fn apply(store: &mut Store, writes: &[ExtensionWrite]) -> Result<(), TableError> {
    for w in writes {
        assert_eq!(store.read(w.table, w.slot)?, w.expected);
        store.write(w.table, w.slot, w.value)?;
    }
    Ok(())
}
#[test]
fn whole_blocks_keep_granularity_and_reports() {
    let (mut owner,mut store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    let rw=mapping(0x200000,0x400000,1024,Permissions::ReadWrite);
    let report=publish(owner.prepare_extension::<8>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
    assert_eq!(report.block_read_write,2);
    assert_eq!(owner.audit().unwrap().block_leaves,2);
    let ro=mapping(0x200000,0x400000,1024,Permissions::ReadOnly);
    let plan=owner.prepare_change::<2>(rw,Some(Permissions::ReadOnly)).unwrap();
    assert_eq!(plan.publication_writes().count(),2);
    let report=publish(plan,|w|apply(&mut store,w)).unwrap();
    assert_eq!((report.block_read_only,report.block_read_write),(2,0));
    assert_eq!(owner.audit().unwrap().block_read_only,2);
    let plan=owner.prepare_change::<2>(ro,None).unwrap();
    assert_eq!(plan.publication_writes().count(),2);
    publish(plan,|w|apply(&mut store,w)).unwrap();
    assert_eq!(owner.audit().unwrap().block_leaves,0);
}
#[test]
fn retained_l3_falls_back_without_promotion() {
    let (mut owner,mut store)=fixture(arm(),64,mapping(0x200000,0x400000,1,Permissions::ReadWrite));
    let old=mapping(0x200000,0x400000,1,Permissions::ReadWrite);
    publish(owner.prepare_change::<1>(old,None).unwrap(),|w|apply(&mut store,w)).unwrap();
    let before=store.pages.borrow().clone();
    let rw=mapping(0x200000,0x400000,512,Permissions::ReadWrite);
    assert!(matches!(owner.prepare_extension::<8>(rw),Err(TableError::Capacity)));
    assert!(owner.is_healthy());
    assert_eq!(*store.pages.borrow(),before);
    let allocated=owner.report().table_pages;
    publish(owner.prepare_extension::<512>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
    assert_eq!(owner.report().table_pages,allocated);
    assert_eq!(owner.audit().unwrap().block_leaves,0);
    assert_eq!(owner.prepare_change::<512>(rw,None).unwrap().publication_writes().count(),512);
}
#[test]
fn failed_block_publication_poisons_without_intention_commit() {
    let (mut owner,_store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    let rw=mapping(0x200000,0x400000,512,Permissions::ReadWrite);
    let before=owner.report();
    let result=publish(owner.prepare_extension::<8>(rw).unwrap(),|_|Err(TableError::Mismatch));
    assert!(result.is_err());
    assert!(!owner.is_healthy());
    assert_eq!(owner.report(),before);
    assert!(owner.prepare_extension::<8>(rw).is_err());
}
#[test]
fn default_backend_keeps_page_journal_bound() {
    let (mut owner,_store)=fixture(x86(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    assert!(matches!(owner.prepare_extension::<8>(mapping(0x200000,0x400000,512,Permissions::ReadWrite)),Err(TableError::Capacity)));
    assert!(owner.is_healthy());
}
#[test]
fn unaligned_edges_and_block_middle_change_as_one_mapping() {
    let (mut owner,mut store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    let rw=mapping(0x3ff000,0x7ff000,514,Permissions::ReadWrite);
    publish(owner.prepare_extension::<8>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
    assert_eq!(owner.audit().unwrap().block_read_write,1);
    let ro=mapping(0x3ff000,0x7ff000,514,Permissions::ReadOnly);
    let plan=owner.prepare_change::<3>(rw,Some(Permissions::ReadOnly)).unwrap();
    assert_eq!(plan.publication_writes().count(),3);
    publish(plan,|w|apply(&mut store,w)).unwrap();
    assert_eq!(owner.audit().unwrap().block_read_only,1);
    publish(owner.prepare_change::<3>(ro,None).unwrap(),|w|apply(&mut store,w)).unwrap();
    assert_eq!(owner.audit().unwrap().leaf_pages,1);
}
#[test]
fn changed_block_word_fails_readback_and_poisons() {
    let (mut owner,mut store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    let rw=mapping(0x200000,0x400000,512,Permissions::ReadWrite);
    publish(owner.prepare_extension::<8>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
    let before=owner.report();
    let plan=owner.prepare_change::<1>(rw,Some(Permissions::ReadOnly)).unwrap();
    assert!(publish(plan,|w| {
        apply(&mut store,w)?;
        store.write(w[0].table,w[0].slot,w[0].expected)
    }).is_err());
    assert!(!owner.is_healthy());
    assert_eq!(owner.report(),before);
}
#[test]
fn partial_owner_wrong_backing_and_execute_change_never_publish() {
    let (mut owner,mut store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
    let rw=mapping(0x200000,0x400000,512,Permissions::ReadWrite);
    publish(owner.prepare_extension::<8>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
    let before=store.pages.borrow().clone();
    for fake in [mapping(0x200000,0x400000,1,Permissions::ReadWrite),
                 mapping(0x200000,0x600000,512,Permissions::ReadWrite)] {
        assert!(owner.prepare_change::<520>(fake,None).is_err());
    }
    assert!(owner.prepare_change::<520>(rw,Some(Permissions::ReadExecute)).is_err());
    assert_eq!(*store.pages.borrow(),before);
    assert_eq!(owner.audit().unwrap().block_read_write,1);
}
#[test]
fn actual_block_address_or_permission_corruption_is_rejected_before_change() {
    for corrupt_bits in [0x200000,1<<7] {
        let (mut owner,mut store)=fixture(arm(),64,mapping(0,0x100000,1,Permissions::ReadWrite));
        let rw=mapping(0x200000,0x400000,512,Permissions::ReadWrite);
        publish(owner.prepare_extension::<8>(rw).unwrap(),|w|apply(&mut store,w)).unwrap();
        let plan=owner.prepare_change::<1>(rw,None).unwrap();
        let word=*plan.publication_writes().next().unwrap();
        drop(plan);
        // Deliberate violation of retained ownership: the next actual read must
        // reject the changed hardware descriptor without publishing another word.
        store.write(word.table,word.slot,word.expected^corrupt_bits).unwrap();
        let before=store.pages.borrow().clone();
        assert!(owner.prepare_change::<1>(rw,None).is_err());
        assert_eq!(*store.pages.borrow(),before);
    }
}

#[test]
fn executable_change_tracks_manifest_and_x86_leaf_permissions() {
    use Permissions::{ReadExecute, ReadOnly, ReadWrite};
    let page = |p| mapping(0x200000, 0x400000, 1, p);
    let mut original = page(ReadWrite);
    let (mut owner, mut store) = fixture(x86(), 64, original);
    for access in [Some(ReadExecute), Some(ReadOnly), Some(ReadExecute), None] {
        let plan = owner.prepare_executable_change::<1>(original, access).unwrap();
        publish(plan, |writes| apply(&mut store, writes)).unwrap();
        // Full inspection decodes each hardware leaf against the manifest.
        owner.audit().unwrap();
        if let Some(access) = access {
            original = page(access);
            assert!(owner.covers(original));
        } else {
            assert!(owner.intentions_vacant(original.virtual_range()).unwrap());
        }
    }
}

#[test]
fn executable_reservation_exempts_only_its_direct_ram_alias() {
    use Permissions::{ReadExecute, ReadOnly, ReadWrite};
    let direct = mapping(0x800000, 0x400000, 1, ReadWrite);
    let offset = 0x400000;
    let page = |p| mapping(0x300000, 0x400000, 1, p);
    let other = mapping(0x200000, 0x400000, 1, ReadWrite);
    let (mut owner, mut store) = fixture(x86(), 64, direct);
    publish(owner.prepare_extension::<8>(page(ReadWrite)).unwrap(), |w| apply(&mut store, w)).unwrap();
    publish(owner.prepare_extension::<8>(other).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert!(owner.prepare_owned_change::<1>(page(ReadWrite), Some(ReadExecute), Some(offset)).is_err());
    publish(owner.prepare_change::<1>(other, None).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert!(owner.prepare_change::<1>(page(ReadWrite), Some(ReadExecute)).is_err());
    let mut old = ReadWrite;
    for new in [Some(ReadExecute), Some(ReadOnly), Some(ReadExecute), None] {
        publish(owner.prepare_owned_change::<1>(page(old), new, Some(offset)).unwrap(), |w| apply(&mut store, w)).unwrap();
        owner.audit().unwrap();
        if let Some(new) = new {
            old = new;
            if new == ReadExecute { assert!(owner.prepare_owned_remap::<8>(other, offset).is_err()); }
        }
    }
    for access in [ReadExecute, ReadOnly, ReadWrite] {
        publish(owner.prepare_owned_remap::<8>(page(access), offset).unwrap(), |w| apply(&mut store, w)).unwrap();
        assert!(owner.covers(page(access)));
        publish(owner.prepare_owned_change::<1>(page(access), None, Some(offset)).unwrap(), |w| apply(&mut store, w)).unwrap();
    }
    owner.audit().unwrap();
}

#[test]
fn demote_2mib_block_to_512_4kib_pages_preserves_translations_and_allows_subpage_protect() {
    use Permissions::{ReadOnly, ReadWrite};
    let huge = mapping(0x4000_0000, 0x2000_0000, 512, ReadOnly);
    let (mut owner, mut store) = fixture(x86().with_owned_blocks(), 64, mapping(0x0020_0000, 0x0020_0000, 1, ReadOnly));
    let before_report = publish(owner.prepare_extension::<8>(huge).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert_eq!(before_report.block_read_only, 1);
    assert_eq!(before_report.block_leaves, 1);
    let tables_before = before_report.table_pages;

    let plan = owner.prepare_owned_demote_block::<520>(huge).unwrap();
    // Only the single L2 PDE is a reachable publication write; the 512 4 KiB
    // PTEs are populated into the fresh L3 PT before the PDE swap.
    assert_eq!(plan.publication_writes().count(), 1);
    let after_report = publish(plan, |w| apply(&mut store, w)).unwrap();
    assert_eq!(after_report.block_read_only, 0);
    assert_eq!(after_report.block_leaves, 0);
    assert_eq!(after_report.table_pages, tables_before + 1);
    assert!(owner.covers(huge));
    owner.audit().unwrap();

    // Now isolate and protect a single 4 KiB page inside the demoted 2 MiB span.
    let sub = mapping(0x4000_0000 + 7 * 4096, 0x2000_0000 + 7 * 4096, 1, ReadOnly);
    owner.isolate_owned_intention(sub).unwrap();
    publish(owner.prepare_change::<1>(sub, Some(ReadWrite)).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert!(owner.covers(mapping(0x4000_0000 + 7 * 4096, 0x2000_0000 + 7 * 4096, 1, ReadWrite)));
    assert!(owner.covers(mapping(0x4000_0000, 0x2000_0000, 7, ReadOnly)));
    assert!(owner.covers(mapping(0x4000_0000 + 8 * 4096, 0x2000_0000 + 8 * 4096, 504, ReadOnly)));
    owner.audit().unwrap();
}

#[test]
fn is_block_leaf_distinguishes_2mib_block_from_reused_4kib_pt_fallback() {
    use Permissions::{ReadOnly, ReadWrite};
    let (mut owner, mut store) = fixture(x86().with_owned_blocks(), 64, mapping(0x0020_0000, 0x0020_0000, 1, ReadOnly));
    // 1. Map and unmap a 4 KiB page at 0x4000_0000, leaving an empty level-3 PT in PD.
    let small = mapping(0x4000_0000, 0x1000_0000, 1, ReadWrite);
    publish(owner.prepare_extension::<8>(small).unwrap(), |w| apply(&mut store, w)).unwrap();
    publish(owner.prepare_change::<1>(small, None).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert_eq!(owner.is_block_leaf(VirtAddr::new(0x4000_0000)), Ok(false));

    // 2. Map a 2 MiB span over the reused VA: lawfully falls back to 512 x 4 KiB PTEs.
    let reused_huge = mapping(0x4000_0000, 0x2000_0000, 512, ReadWrite);
    let r1 = publish(owner.prepare_extension::<520>(reused_huge).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert_eq!(r1.block_leaves, 0);
    assert_eq!(owner.is_block_leaf(VirtAddr::new(0x4000_0000)), Ok(false));

    // 3. Map a 2 MiB span over a fresh VA: becomes a genuine 2 MiB block leaf until demoted.
    let fresh_huge = mapping(0x4020_0000, 0x2020_0000, 512, ReadWrite);
    let r2 = publish(owner.prepare_extension::<8>(fresh_huge).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert_eq!(r2.block_leaves, 1);
    assert_eq!(owner.is_block_leaf(VirtAddr::new(0x4020_0000)), Ok(true));
    publish(owner.prepare_owned_demote_block::<520>(fresh_huge).unwrap(), |w| apply(&mut store, w)).unwrap();
    assert_eq!(owner.is_block_leaf(VirtAddr::new(0x4020_0000)), Ok(false));
    owner.audit().unwrap();
}
