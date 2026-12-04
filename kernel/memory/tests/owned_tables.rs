//! Numeric model of the exclusive-owner boundary. The Rc publication handle is
//! an unavoidable alias in this fake store: each test simulates the unsafe
//! admission obligation with one synchronous caller, a fixed encoder/identity,
//! no hardware mutation, and mutation only in its exact publication callback.
//! Deliberate violations below are fault injection to check fail-closed behavior,
//! not examples satisfying the production admission contract.
#[path = "../../../arch/aarch64/paging.rs"]
pub mod arm;
#[path = "../../../arch/x86_64/paging.rs"]
pub mod x86;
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
struct Store {
    pages: Rc<RefCell<Vec<[u64; 512]>>>,
    reads: Rc<Cell<usize>>,
    identities: Rc<Cell<usize>>,
    scatter: bool,
    fail_write: Rc<Cell<bool>>,
    phys_base: u64,
    bootstrap_pages: usize,
    extents: Rc<RefCell<Vec<(usize, usize, u64)>>>,
}
impl Store {
    fn new(capacity: usize) -> Self {
        Self::with_base(capacity, 4096)
    }
    fn with_base(capacity: usize, phys_base: u64) -> Self {
        Self {
            pages: Rc::new(RefCell::new(vec![[0; 512]; capacity])),
            reads: Rc::new(Cell::new(0)),
            identities: Rc::new(Cell::new(0)),
            scatter: false,
            fail_write: Rc::new(Cell::new(false)),
            phys_base,
            bootstrap_pages: capacity,
            extents: Rc::new(RefCell::new(Vec::new())),
        }
    }
    fn reset(&self) {
        self.reads.set(0);
        self.identities.set(0);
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
        if id.0 < self.bootstrap_pages {
            return Ok(PhysAddr::new(
                self.phys_base + (id.0 as u64) * 4096 * if self.scatter { 2 } else { 1 },
            ));
        }
        let extents = self.extents.borrow();
        let pos = extents.partition_point(|&(start, _, _)| start <= id.0);
        let &(start, pages, phys) = pos
            .checked_sub(1)
            .and_then(|i| extents.get(i))
            .ok_or(TableError::Storage)?;
        let local = id.0 - start;
        if local >= pages {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new(phys + (local as u64) * 4096))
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
impl GrowableTableStore for Store {
    type Extent = (PhysAddr, usize);
    type Buffer = Vec<(usize, usize, u64)>;
    fn extent_count(&self) -> usize {
        self.extents.borrow().len()
    }
    fn extent_capacity(&self) -> usize {
        self.extents.borrow().capacity()
    }
    fn swap_extent_buffer(&mut self, mut buffer: Self::Buffer) -> Self::Buffer {
        let mut extents = self.extents.borrow_mut();
        if buffer.capacity() < extents.len() {
            return buffer;
        }
        buffer.clear();
        buffer.extend_from_slice(&extents);
        core::mem::replace(&mut *extents, buffer)
    }
    fn attach_extent(&mut self, (phys_start, count): Self::Extent) -> Result<(PhysAddr, usize), TableError> {
        let mut extents = self.extents.borrow_mut();
        if extents.len() >= extents.capacity() {
            return Err(TableError::Capacity);
        }
        let id_start = self.pages.borrow().len();
        extents.push((id_start, count, phys_start.get()));
        drop(extents);
        self.pages.borrow_mut().resize(id_start + count, [0; 512]);
        Ok((phys_start, count))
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
fn admission_requires_contiguous_arena_in_both_formats() {
    admission(arm());
    admission(x86());
}
fn admission<F: TableEncoder + Copy>(f: F) {
    let initial = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    for scatter in [false, true] {
        let mut store = Store::new(64);
        store.scatter = scatter;
        let mut manifest = Manifest::new();
        manifest.insert(initial).unwrap();
        let v = build(store.clone(), f, manifest).unwrap().verify().unwrap();
        let before = store.pages.borrow().clone();
        let result = admit(v);
        if scatter {
            assert!(matches!(result, Err(TableError::Allocation)));
        } else {
            assert!(result.is_ok());
        }
        assert_eq!(*store.pages.borrow(), before);
    }
}
#[test]
fn add_change_remove_reuse_and_fresh_audit_both_formats() {
    lifecycle(arm());
    lifecycle(x86());
}
fn lifecycle<F: TableEncoder + Copy>(f: F) {
    let old = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    let (mut owner, mut store) = fixture(f, 64, old);
    let next = mapping((1 << 21) - 4096, 0x300000, 2, Permissions::ReadWrite);
    let before = store.pages.borrow().clone();
    let plan = owner.prepare_extension::<16>(next).unwrap();
    assert_eq!(*store.pages.borrow(), before);
    let changed: Vec<_> = plan
        .publication_writes()
        .map(|w| (w.table.0, w.slot))
        .collect();
    publish(plan, |writes| apply(&mut store, writes)).unwrap();
    for (id, page) in before.iter().enumerate().take(f.root_count() + 3) {
        for (slot, value) in page.iter().enumerate() {
            if !changed.contains(&(id, slot)) {
                assert_eq!(store.pages.borrow()[id][slot], *value);
            }
        }
    }
    assert!(owner.covers(old));
    assert!(owner.covers(next));
    assert_eq!(owner.report().leaf_pages, 3);
    assert_eq!(owner.audit().unwrap().leaf_pages, 3);
    let readonly = mapping((1 << 21) - 4096, 0x300000, 2, Permissions::ReadOnly);
    publish(
        owner
            .prepare_change::<16>(next, Some(Permissions::ReadOnly))
            .unwrap(),
        |w| apply(&mut store, w),
    )
    .unwrap();
    assert!(owner.covers(readonly));
    assert!(!owner.covers(next));
    assert_eq!(owner.audit().unwrap().leaf_pages, 3);
    let allocated = owner.report().table_pages;
    publish(owner.prepare_change::<16>(readonly, None).unwrap(), |w| {
        apply(&mut store, w)
    })
    .unwrap();
    assert!(!owner.covers(readonly));
    assert_eq!(owner.audit().unwrap().leaf_pages, 1);
    publish(owner.prepare_extension::<16>(next).unwrap(), |w| {
        apply(&mut store, w)
    })
    .unwrap();
    assert_eq!(owner.report().table_pages, allocated);
    assert_eq!(owner.audit().unwrap().leaf_pages, 3);
}
#[test]
fn additive_publication_only_exposes_initialized_zero_to_present_entries() {
    additive_publication(arm());
    additive_publication(x86());
}
fn additive_publication<F: TableEncoder + Copy>(f: F) {
    let initial = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    let adjacent = mapping(4096, 0x300000, 1, Permissions::ReadOnly);
    let subtree = mapping(1 << 30, 0x500000, 1, Permissions::ReadWrite);
    let replacement = mapping(1 << 30, 0x700000, 1, Permissions::ReadOnly);
    let (mut owner, mut store) = fixture(f, 64, initial);
    for (request, new_tables) in [(adjacent, false), (subtree, true), (replacement, false)] {
        if request == replacement {
            publish(owner.prepare_change::<16>(subtree, None).unwrap(), |w| {
                apply(&mut store, w)
            })
            .unwrap();
            assert!(!owner.covers(subtree));
            assert_eq!(owner.audit().unwrap().leaf_pages, 2);
        }
        let allocated = owner.report().table_pages;
        let before = store.pages.borrow().clone();
        let plan = owner.prepare_extension::<16>(request).unwrap();
        assert_eq!(*store.pages.borrow(), before);
        let mut initialized = Vec::new();
        let report = publish(plan, |writes| {
            assert!(!writes.is_empty());
            // Existing ancestors and leaves stay untouched until publication.
            assert_eq!(&store.pages.borrow()[..allocated], &before[..allocated]);
            for w in writes {
                assert!(w.table.0 < allocated);
                assert_eq!(w.expected, 0);
                assert_ne!(w.value & 1, 0);
                assert_eq!(before[w.table.0][w.slot], 0);
            }
            // A new subtree must already be populated before its reachable
            // parent entry is stored. Retained tables need no initialization.
            for page in &store.pages.borrow()[allocated..] {
                if page.iter().any(|entry| *entry != 0) {
                    initialized.push(*page);
                } else {
                    break;
                }
            }
            assert_eq!(!initialized.is_empty(), new_tables);
            apply(&mut store, writes)
        })
        .unwrap();
        assert_eq!(report.table_pages, allocated + initialized.len());
        assert_eq!(
            &store.pages.borrow()[allocated..report.table_pages],
            initialized.as_slice()
        );
        for (id, page) in before.iter().enumerate().take(allocated) {
            for (slot, value) in page.iter().enumerate() {
                if *value != 0 {
                    assert_eq!(store.pages.borrow()[id][slot], *value);
                }
            }
        }
        assert!(owner.covers(initial));
        assert!(owner.covers(adjacent));
        assert!(owner.covers(request));
        assert_eq!(owner.audit().unwrap().leaf_pages, 3 - u64::from(request == adjacent));
    }
    assert!(!owner.covers(subtree));
}
#[test]
fn preparation_errors_preserve_bytes_and_owner_both_formats() {
    errors(arm());
    errors(x86());
}
fn errors<F: TableEncoder + Copy>(f: F) {
    let old = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    let (mut owner, store) = fixture(f, f.root_count() + 3, old);
    let before = store.pages.borrow().clone();
    for request in [
        old,
        mapping(1 << 48, 0x300000, 1, Permissions::ReadWrite),
        mapping(1 << 30, 0x300000, 1, Permissions::ReadWrite),
    ] {
        assert!(owner.prepare_extension::<16>(request).is_err());
        assert_eq!(*store.pages.borrow(), before);
        assert!(owner.is_healthy());
    }
    assert!(matches!(
        owner.prepare_extension::<0>(mapping(4096, 0x300000, 1, Permissions::ReadWrite)),
        Err(TableError::Capacity)
    ));
    assert_eq!(*store.pages.borrow(), before);
    assert!(owner.covers(old));
}
#[test]
fn injected_publication_and_initialization_failures_poison_both_formats() {
    faults(arm());
    faults(x86());
}
fn faults<F: TableEncoder + Copy>(f: F) {
    let old = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    for fault in 0..4 {
        let (mut owner, mut store) = fixture(f, 64, old);
        let next = mapping(1 << 30, 0x300000, 1, Permissions::ReadWrite);
        let plan = owner.prepare_extension::<16>(next).unwrap();
        let called = Cell::new(false);
        if fault == 3 {
            store.fail_write.set(true);
        }
        // Intentional contract violations: omitted store, incorrect store,
        // reported callback failure, or failing unreachable-page initialization.
        assert!(publish(plan, |writes| {
            called.set(true);
            match fault {
                0 => Ok(()),
                1 => {
                    let w = &writes[0];
                    store.write(w.table, w.slot, 0)?;
                    Ok(())
                }
                2 => Err(TableError::Storage),
                _ => panic!("initialization failure must precede callback"),
            }
        })
        .is_err());
        assert_eq!(called.get(), fault != 3);
        assert!(!owner.is_healthy());
        assert!(!owner.covers(old));
        assert!(owner.audit().is_err());
        assert!(owner.prepare_extension::<16>(next).is_err());
    }
}
#[test]
fn small_mutation_work_is_independent_of_untouched_arena_and_live_leaves() {
    bounded(arm());
    bounded(x86());
}
fn bounded<F: TableEncoder + Copy>(f: F) {
    let mut work = Vec::new();
    for (capacity, pages) in [(f.root_count() + 3, 1), (64, 1024)] {
        // Both trees already contain the path for VA zero. The large tree has
        // 1023 extra live leaves and additional untouched table/arena pages.
        let initial = mapping(4096, 0x1000000, pages, Permissions::ReadWrite);
        let (mut owner, mut store) = fixture(f, capacity, initial);
        store.reset();
        let next = mapping(0, 0x300000, 1, Permissions::ReadWrite);
        publish(owner.prepare_extension::<16>(next).unwrap(), |w| {
            apply(&mut store, w)
        })
        .unwrap();
        let reads = store.reads.get();
        let physical_queries = store.identities.get();
        assert!(reads <= 32, "one existing path used {reads} reads");
        assert_eq!(
            physical_queries, 0,
            "runtime must use admitted arithmetic identities"
        );
        work.push(reads);
        // This is an actual fresh full-tree inspection, outside measured work.
        assert_eq!(owner.audit().unwrap().leaf_pages, pages + 1);
    }
    assert_eq!(
        work[0], work[1],
        "untouched leaves/arena cannot add descriptor reads"
    );
}

#[test]
fn promoted_intentions_exceed_all_former_profile_caps_without_weakening_transactions() {
    promoted(arm());promoted(x86());
}
fn promoted<F:TableEncoder+Copy>(f:F) {
    let initial=mapping(0x1000,0x100000,1,Permissions::ReadWrite);
    let (mut owner,mut store)=fixture(f,64,initial);
    owner.enable_memory_backed_metadata().unwrap();
    owner.reserve_intentions(8).unwrap();
    assert_eq!(owner.audit().unwrap().leaf_pages,1);
    let request=|index:u64|mapping(0x10000000+index*8192,0x20000000+index*4096,1,Permissions::ReadWrite);
    for index in 0..8193 {
        let plan=owner.prepare_extension::<8>(request(index)).unwrap();
        publish(plan,|writes|apply(&mut store,writes)).unwrap();
    }
    let roots=(0..owner.roots().len()).map(|root|owner.root_physical_address(root).unwrap()).collect::<Vec<_>>();
    assert_eq!(owner.audit().unwrap().leaf_pages,8194); // Dynamic immutable lookup also sees every intention.
    assert!(owner.covers(initial)&&owner.covers(request(0))&&owner.covers(request(8192)));
    let before=store.pages.borrow().clone();
    assert!(matches!(owner.prepare_extension::<0>(request(8193)),Err(TableError::Capacity)));
    assert!(owner.prepare_extension::<8>(initial).is_err());
    let bad_alias=mapping(0x70000000,0x100000,1,Permissions::ReadOnly);
    assert!(matches!(owner.prepare_extension::<8>(bad_alias),Err(TableError::Manifest(aluminos_memory::ManifestError::WritableReadOnlyAlias))));
    assert_eq!(*store.pages.borrow(),before);assert!(owner.is_healthy());
    assert_eq!(owner.inspect_roots(&roots).unwrap().leaf_pages,8194);
    let plan=owner.prepare_change::<8>(request(4096),None).unwrap();publish(plan,|writes|apply(&mut store,writes)).unwrap();
    assert!(!owner.covers(request(4096))&&owner.covers(request(4095))&&owner.covers(request(4097)));
    let plan=owner.prepare_extension::<8>(request(4096)).unwrap();publish(plan,|writes|apply(&mut store,writes)).unwrap();
    assert_eq!(owner.audit().unwrap().leaf_pages,8194);
}

#[test]
fn partial_retirement_preserves_neighbors_and_translation_identity() {
    partial_retirement(arm()); partial_retirement(x86());
}
fn partial_retirement<F: TableEncoder + Copy>(f:F) {
        let whole=mapping(0x400000,0x800000,8,Permissions::ReadWrite);
        let (mut owner,mut store)=fixture(f,64,whole);
        let middle=mapping(0x402000,0x802000,3,Permissions::ReadWrite);
        let before=store.pages.borrow().clone();
        let wrong=mapping(0x402000,0x902000,3,Permissions::ReadWrite);
        assert!(owner.isolate_owned_intention(wrong).is_err());
        assert!(owner.isolate_owned_intention(mapping(0x402000,0x802000,3,Permissions::ReadOnly)).is_err());
        owner.isolate_owned_intention(middle).unwrap();
        assert_eq!(*store.pages.borrow(),before);
        assert!(owner.covers(whole));
        assert_eq!(owner.audit().unwrap().leaf_pages,8);
        publish(owner.prepare_change::<16>(middle,None).unwrap(),|w|apply(&mut store,w)).unwrap();
        assert!(owner.covers(mapping(0x400000,0x800000,2,Permissions::ReadWrite)));
        assert!(owner.covers(mapping(0x405000,0x805000,3,Permissions::ReadWrite)));
        assert!(!owner.covers(middle));
        assert_eq!(owner.audit().unwrap().leaf_pages,5);
        publish(owner.prepare_extension::<16>(middle).unwrap(),|w|apply(&mut store,w)).unwrap();
        // Recombine across all three recorded extents without PTE mutation.
        let before=store.pages.borrow().clone();
        owner.isolate_owned_intention(whole).unwrap();
        assert_eq!(*store.pages.borrow(),before);
        publish(owner.prepare_change::<16>(whole,None).unwrap(),|w|apply(&mut store,w)).unwrap();
        assert_eq!(owner.audit().unwrap().leaf_pages,0);
}

#[test]
fn dynamic_table_extents_grow_past_bootstrap_across_non_monotonic_physical_ranges() {
    dynamic_growth(arm());
    dynamic_growth(x86());
}
fn dynamic_growth<F: TableEncoder + Copy>(f: F) {
    // Bootstrap arena starts at 0x8000_0000 with 64 pages (= P).
    let initial = mapping(0, 0x100000, 1, Permissions::ReadWrite);
    let mut store = Store::with_base(64, 0x8000_0000);
    let mut manifest = Manifest::new();
    manifest.insert(initial).unwrap();
    let v = build(store.clone(), f, manifest).unwrap().verify().unwrap();
    let mut owner = admit(v).unwrap();
    assert_eq!(owner.capacity(), 64);

    // Must promote intentions to memory-backed before attaching dynamic extents.
    assert_eq!(owner.attach_extent((PhysAddr::new(0x20_0000), 16)), Err(TableError::Capacity));
    assert!(owner.is_healthy());
    owner.enable_memory_backed_metadata().unwrap();

    // Exhaust the 64-page bootstrap arena using sparse 2 MiB slots (1 new L3 PT each).
    let mut mapped = Vec::new();
    let mut next_slot = 1u64;
    let blocked_req = loop {
        let req = mapping(next_slot << 21, 0x1000_0000 + next_slot * 4096, 1, Permissions::ReadWrite);
        match owner.prepare_extension::<16>(req) {
            Ok(plan) => {
                publish(plan, |w| apply(&mut store, w)).unwrap();
                mapped.push(req);
                next_slot += 1;
            }
            Err(TableError::Capacity) => break req,
            Err(other) => panic!("unexpected error before capacity exhaustion: {other:?}"),
        }
    };
    // Preflight TableError::Capacity must NOT poison the owner or mutate storage.
    assert!(owner.is_healthy());
    assert_eq!(owner.report().table_pages, 64);

    // Attach without pre-allocated extent buffers fails closed without poisoning.
    assert_eq!(owner.attach_extent((PhysAddr::new(0x20_0000), 32)), Err(TableError::Capacity));
    assert!(owner.is_healthy());
    assert_eq!(owner.capacity(), 64);

    // Pre-allocate small extent buffers (cap 2), then attach disjoint NON-MONOTONIC extents:
    // Extent 1 at 0x0020_0000 (BELOW bootstrap 0x8000_0000!)
    // Extent 2 at 0xF000_0000 (ABOVE bootstrap 0x8000_0000!)
    let (old_e, old_p) = owner.swap_extent_buffers(Vec::with_capacity(2), Vec::with_capacity(2));
    assert!(old_e.is_empty() && old_p.is_empty());
    let old_s = owner.swap_store_extent_buffer(Vec::with_capacity(2)).unwrap();
    assert!(old_s.is_empty());

    assert_eq!(owner.attach_extent((PhysAddr::new(0x0020_0000), 32)).unwrap(), 96);
    assert_eq!(owner.attach_extent((PhysAddr::new(0xF000_0000), 32)).unwrap(), 128);
    assert_eq!(owner.capacity(), 128);
    assert_eq!(owner.extent_count(), 2);

    // Grow extent buffers from cap 2 -> cap 4 without allocating inside swap/attach,
    // and attach Extent 3 at 0x4000_0000 (BETWEEN Extent 1 and bootstrap!).
    let (old_e, old_p) = owner.swap_extent_buffers(Vec::with_capacity(4), Vec::with_capacity(4));
    assert_eq!(old_e.len(), 2);
    assert_eq!(old_p.len(), 2);
    let old_s = owner.swap_store_extent_buffer(Vec::with_capacity(4)).unwrap();
    assert_eq!(old_s.len(), 2);
    assert_eq!(owner.attach_extent((PhysAddr::new(0x4000_0000), 32)).unwrap(), 160);
    assert_eq!(owner.capacity(), 160);
    assert_eq!(owner.extent_count(), 3);

    // Retry the exact request that previously failed with TableError::Capacity.
    let plan = owner.prepare_extension::<16>(blocked_req).unwrap();
    publish(plan, |w| apply(&mut store, w)).unwrap();
    mapped.push(blocked_req);
    next_slot += 1;

    // Allocate across all three dynamic extents (past 2 * P = 128 tables!).
    while owner.report().table_pages < 140 {
        let req = mapping(next_slot << 21, 0x1000_0000 + next_slot * 4096, 1, Permissions::ReadWrite);
        let plan = owner.prepare_extension::<16>(req).unwrap();
        publish(plan, |w| apply(&mut store, w)).unwrap();
        mapped.push(req);
        next_slot += 1;
    }
    assert!(owner.report().table_pages >= 140);

    // Exercise resolve() across bootstrap + all 3 non-monotonic dynamic extents by adding
    // an adjacent leaf inside existing L3 PTs located in each extent, then changing & removing.
    let mut extra_leaves = 0u64;
    for &m in &[mapped[0], mapped[63], mapped[96], mapped[128]] {
        let adjacent = mapping(
            m.virtual_range().start().get() + 4096,
            m.physical_range().start().get() + 0x4000_0000,
            1,
            Permissions::ReadWrite,
        );
        let tables_before = owner.report().table_pages;
        let plan = owner.prepare_extension::<16>(adjacent).unwrap();
        publish(plan, |w| apply(&mut store, w)).unwrap();
        assert_eq!(owner.report().table_pages, tables_before);
        // Protect RO and then unmap the adjacent leaf inside the dynamic-extent L3 PT.
        let plan = owner.prepare_change::<16>(adjacent, Some(Permissions::ReadOnly)).unwrap();
        publish(plan, |w| apply(&mut store, w)).unwrap();
        let ro = mapping(
            adjacent.virtual_range().start().get(),
            adjacent.physical_range().start().get(),
            1,
            Permissions::ReadOnly,
        );
        assert!(owner.covers(ro));
        let plan = owner.prepare_change::<16>(ro, None).unwrap();
        publish(plan, |w| apply(&mut store, w)).unwrap();
        assert!(!owner.covers(ro));
        extra_leaves += 0;
    }

    // Full audit() and inspect_roots() must succeed cleanly with allocated > P!
    let expected_leaves = 1 + mapped.len() as u64 + extra_leaves;
    let audit = owner.audit().unwrap();
    assert_eq!(audit.table_pages, owner.report().table_pages);
    assert_eq!(audit.leaf_pages, expected_leaves);
    let roots: Vec<_> = (0..owner.roots().len())
        .map(|r| owner.root_physical_address(r).unwrap())
        .collect();
    let inspected = owner.inspect_roots(&roots).unwrap();
    assert_eq!(inspected.table_pages, audit.table_pages);
    assert_eq!(inspected.leaf_pages, expected_leaves);
}

#[test]
fn overlapping_dynamic_extent_fails_closed_and_poisons_owner() {
    for f in [true, false] {
        let initial = mapping(0, 0x100000, 1, Permissions::ReadWrite);
        let store = Store::with_base(64, 0x8000_0000);
        let mut manifest = Manifest::new();
        manifest.insert(initial).unwrap();
        if f {
            let v = build(store.clone(), x86(), manifest).unwrap().verify().unwrap();
            let mut owner = admit(v).unwrap();
            owner.enable_memory_backed_metadata().unwrap();
            owner.swap_extent_buffers(Vec::with_capacity(4), Vec::with_capacity(4));
            owner.swap_store_extent_buffer(Vec::with_capacity(4)).unwrap();
            // Overlaps bootstrap [0x8000_0000, 0x8004_0000).
            assert_eq!(
                owner.attach_extent((PhysAddr::new(0x8002_0000), 16)),
                Err(TableError::Allocation)
            );
            assert!(!owner.is_healthy());
        } else {
            let v = build(store.clone(), arm(), manifest).unwrap().verify().unwrap();
            let mut owner = admit(v).unwrap();
            owner.enable_memory_backed_metadata().unwrap();
            owner.swap_extent_buffers(Vec::with_capacity(4), Vec::with_capacity(4));
            owner.swap_store_extent_buffer(Vec::with_capacity(4)).unwrap();
            assert_eq!(owner.attach_extent((PhysAddr::new(0x1000_0000), 16)).unwrap(), 80);
            // Overlaps first dynamic extent [0x1000_0000, 0x1001_0000).
            assert_eq!(
                owner.attach_extent((PhysAddr::new(0x1000_8000), 16)),
                Err(TableError::Allocation)
            );
            assert!(!owner.is_healthy());
        }
    }
}
