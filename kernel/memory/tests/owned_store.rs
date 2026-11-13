// Host fixture: no CXX large boot arena platform selection.
mod board { pub const CXX_LARGE_BOOT_ARENA: bool = false; }
#[path = "../../../arch/x86_64/paging.rs"] mod x86;
#[path = "../../src/boot_memory.rs"]
mod boot_memory;
#[path = "../../src/boot_store.rs"]
mod boot_store;
use aluminos_memory::tables::{TableId, TableStore};
#[test]
fn arena_identity_exclusive_acquisition_and_bounds() {
    // Host fixture identifies the process's allocated static bytes numerically;
    // it makes no claim that host VAs are actual machine physical addresses.
    let (start, end) = boot_store::arena_virtual_extent();
    let mut store = unsafe { boot_store::take(start, start, end) }.unwrap();
    assert_eq!(store.capacity(), boot_store::TABLE_PAGES);
    assert_eq!(store.physical_address(TableId(0)).unwrap().get(), start);
    store.write(TableId(0), 511, 0x12345678).unwrap();
    assert_eq!(store.read(TableId(0), 511).unwrap(), 0x12345678);
    assert!(store.read(TableId(0), 512).is_err());
    assert!(store.write(TableId(boot_store::TABLE_PAGES), 0, 1).is_err());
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
