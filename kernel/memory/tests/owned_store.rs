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

// Compile the production arena with this fixture's real x86 journal policy.
mod arch { pub(crate) use crate::x86 as paging; }
