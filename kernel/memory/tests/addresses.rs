use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange, VirtAddr, VirtRange};

#[test]
fn typed_address_arithmetic_is_checked() {
    assert_eq!(
        PhysAddr::new(0x1000).checked_add(PAGE_SIZE).unwrap().get(),
        0x2000
    );
    assert_eq!(
        VirtAddr::new(0xffff800000000000)
            .checked_add(PAGE_SIZE)
            .unwrap()
            .get(),
        0xffff800000001000
    );
    assert!(PhysAddr::new(u64::MAX).checked_add(1).is_none());
    assert!(VirtAddr::new(u64::MAX).checked_add(1).is_none());
}

#[test]
fn mapped_ranges_are_nonempty_aligned_and_nonwrapping() {
    for (start, length) in [(1, PAGE_SIZE), (0, 1), (0, 0), (u64::MAX - 4095, PAGE_SIZE)] {
        assert!(PhysRange::new(PhysAddr::new(start), length).is_err());
        assert!(VirtRange::new(VirtAddr::new(start), length).is_err());
    }
    let range = PhysRange::new(PhysAddr::new(0x1000), 2 * PAGE_SIZE).unwrap();
    assert_eq!(range.start(), PhysAddr::new(0x1000));
    assert_eq!(range.end(), PhysAddr::new(0x3000));
    assert_eq!(range.page_count(), 2);
}

#[test]
fn range_relationships_use_half_open_endpoints() {
    let range = PhysRange::new(PhysAddr::new(0x1000), 2 * PAGE_SIZE).unwrap();
    assert!(range.contains(PhysAddr::new(0x1000)));
    assert!(range.contains(PhysAddr::new(0x2fff)));
    assert!(!range.contains(PhysAddr::new(0x3000)));
    let adjacent = PhysRange::new(PhysAddr::new(0x3000), PAGE_SIZE).unwrap();
    let overlapping = PhysRange::new(PhysAddr::new(0x2000), 2 * PAGE_SIZE).unwrap();
    assert!(!range.overlaps(adjacent));
    assert!(range.overlaps(overlapping));
    assert_eq!(range.page(1).unwrap(), PhysAddr::new(0x2000));
    assert!(range.page(2).is_none());
    assert!(range.page(u64::MAX).is_none());
}
