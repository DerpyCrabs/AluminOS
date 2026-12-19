mod derpl_bridge {
    include!(concat!(env!("OUT_DIR"), "/boot_tables_bridge.rs"));
}
#[path = "../../../arch/x86_64/paging.rs"] mod x86;
#[path = "../../src/boot_memory.rs"]
mod boot_memory;
#[path = "../../src/boot_store.rs"]
mod boot_store;
use aluminos_memory::tables::{GrowableTableStore, TableError, TableId, TableStore};
#[test]
fn arena_identity_exclusive_acquisition_and_bounds() {
    // Host fixture identifies the process's allocated static bytes numerically;
    // it makes no claim that host VAs are actual machine physical addresses.
    let (start, end) = boot_store::arena_virtual_extent();
    let mut store = unsafe { boot_store::take(start, start, end) }.unwrap();
    let mut publication = store.publication();
    assert_eq!(store.capacity(), boot_store::TABLE_PAGES);
    assert_eq!(store.physical_address(TableId(0)).unwrap().get(), start);
    store.write(TableId(0), 511, 0x12345678).unwrap();
    assert_eq!(store.read(TableId(0), 511).unwrap(), 0x12345678);
    assert!(store.read(TableId(0), 512).is_err());
    assert!(store.write(TableId(boot_store::TABLE_PAGES), 0, 1).is_err());

    // Multi-extent growth on the real production Store + Publication (0 new unsafe).
    let dynamic_pages: &'static mut [[u64; 512]] = Box::leak(vec![[0u64; 512]; 4].into_boxed_slice());
    let chunk = boot_store::PreparedTableChunk::from_leaked_pages(dynamic_pages, 0x2000_0000).unwrap();
    let pub_ext = chunk.publication_extent();
    // Without pre-allocated extent buffers, attach fails closed with Capacity.
    let buffers = boot_store::PreparedExtentBuffers::allocate(4).unwrap();
    let old_store_buf = store.swap_extent_buffer(buffers.store);
    assert!(old_store_buf.is_empty());
    let old_pub_buf = publication.swap_extent_buffer(buffers.publication);
    assert!(old_pub_buf.is_empty());
    let (phys, pages) = store.attach_extent(chunk).unwrap();
    assert_eq!((phys.get(), pages), (0x2000_0000, 4));
    publication.attach_extent(pub_ext).unwrap();
    assert_eq!(store.capacity(), boot_store::TABLE_PAGES + 4);
    let dyn_id = TableId(boot_store::TABLE_PAGES + 2);
    assert_eq!(store.physical_address(dyn_id).unwrap().get(), 0x2000_2000);
    store.write(dyn_id, 7, 0xdead_beef).unwrap();
    assert_eq!(store.read(dyn_id, 7).unwrap(), 0xdead_beef);
    assert_eq!(store.read(TableId(boot_store::TABLE_PAGES + 4), 0), Err(TableError::Storage));

    drop(store);
    assert!(unsafe { boot_store::take(start, start, end) }.is_err());
}
#[test]
fn transition_arena_has_separate_once_only_ownership() {
    let (start, end) = boot_store::transition_virtual_extent();
    let mut store = unsafe { boot_store::take_transition(start, start, end) }.unwrap();
    assert_eq!(store.capacity(), 8);
    store.write(TableId(7), 511, 0x99).unwrap();
    assert_eq!(store.read(TableId(7), 511).unwrap(), 0x99);
    assert!(store.physical_address(TableId(8)).is_err());
    drop(store);
    assert!(unsafe { boot_store::take_transition(start, start, end) }.is_err());
}

#[test]
fn worst_case_tables_budgets_huge_aligned_mappings_without_l3_overestimate() {
    // 1 GiB = 262_144 4 KiB pages = 512 x 2 MiB blocks.
    let one_gib_pages = 262_144u64;
    // 4 KiB reservation needs L3 + L2 + L1 tables (513 + 3 + 2 = 518).
    assert_eq!(boot_store::worst_case_tables(one_gib_pages), 518);
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(one_gib_pages, false),
        518
    );
    // 2 MiB-aligned huge mapping places leaves at L2, needing only L2 + L1 (+1 margin) = 5.
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(one_gib_pages, true),
        5
    );
    // 2 MiB single huge block.
    assert_eq!(boot_store::worst_case_tables_for_mapping(512, true), 5);
    assert_eq!(boot_store::worst_case_tables_for_mapping(512, false), 6);
    // 1026 MiB (513 blocks) crosses an L2 boundary.
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(513 * 512, true),
        6
    );
    // Non-multiple of 512 or < 512 pages must fall back to 4 KiB budgeting even if huge_aligned=true.
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(1, true),
        boot_store::worst_case_tables(1)
    );
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(511, true),
        boot_store::worst_case_tables(511)
    );
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(513, true),
        boot_store::worst_case_tables(513)
    );
    // 1 TiB huge-aligned (524_288 blocks -> l2=1025, l1=4, +1 = 1030) scales across L1 boundaries.
    assert_eq!(
        boot_store::worst_case_tables_for_mapping(524_288 * 512, true),
        1030
    );
}

#[test]
fn recoverable_table_growth_messages_exclude_fatal_corruption_and_poison() {
    for recoverable in [
        "table chunk frame allocation",
        "table extent buffer allocation",
        "table capacity growth exhausted",
        "table capacity retries exhausted",
    ] {
        assert!(
            boot_store::is_recoverable_table_growth_msg(recoverable),
            "expected recoverable: {recoverable}"
        );
    }
    for fatal in [
        "table capacity exhausted",
        "x86 mapping owner poisoned",
        "ARM mapping owner poisoned",
        "shared mapping poisoned",
        "x86 publication failed; owner poisoned",
        "ARM extension publication failed; owner poisoned",
        "x86 table extent attach",
        "ARM table extent attach failed",
        "",
    ] {
        assert!(
            !boot_store::is_recoverable_table_growth_msg(fatal),
            "expected fatal: {fatal}"
        );
    }
}

#[test]
fn prepared_table_chunk_lease_detach_and_recovery_preserves_extent() {
    let pages: &'static mut [[u64; 512]] = Box::leak(vec![[0u64; 512]; 4].into_boxed_slice());
    let mut chunk = boot_store::PreparedTableChunk::from_leaked_pages(pages, 0x3000_0000).unwrap();
    let pub_ext = chunk.publication_extent();
    assert_eq!(chunk.physical_range(), (0x3000_0000, 0x3000_4000));
    assert_eq!(chunk.page_count(), 4);
    let lease = chunk.detach_lease();
    chunk.reattach_lease(lease);
    let lease2 = chunk.detach_lease();
    let recovered = boot_store::PreparedTableChunk::from_publication_and_lease(pub_ext, lease2);
    assert_eq!(recovered.physical_range(), (0x3000_0000, 0x3000_4000));
    assert_eq!(recovered.page_count(), 4);
    let mut recovered = recovered;
    let final_lease = recovered.detach_lease();
    final_lease.commit_permanent();
}

// Compile the production arena with this fixture's real x86 journal policy.
mod arch { pub(crate) use crate::x86 as paging; }
