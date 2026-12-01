//! Tests of production numeric helpers only. No fake Active and no RAM access.
#[path = "../../../kernel/src/frame_owner.rs"]
pub mod frame_owner;
use crate::boot_memory::Image;
use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange};
use frame_owner::{Error, backing, usable_ranges};

fn image() -> Image {
    Image {
        physical: 4 * PAGE_SIZE,
        virtual_start: 0x100000,
        virtual_end: 0x102000,
    }
}
fn range(start: u64, pages: u64) -> PhysRange {
    PhysRange::new(PhysAddr::new(start * PAGE_SIZE), pages * PAGE_SIZE).unwrap()
}
#[test]
fn frame_owner_classification_subtracts_image_before_rw_validation() {
    assert_eq!(
        usable_ranges(image(), [(PAGE_SIZE, 8 * PAGE_SIZE, true)]).unwrap(),
        vec![range(1, 3), range(6, 3)]
    );
    assert!(
        usable_ranges(image(), [(4 * PAGE_SIZE, 2 * PAGE_SIZE, true)])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        usable_ranges(
            image(),
            [
                (3 * PAGE_SIZE, 2 * PAGE_SIZE, true),
                (5 * PAGE_SIZE, 2 * PAGE_SIZE, true)
            ]
        )
        .unwrap(),
        vec![range(3, 1), range(6, 1)]
    );
}
#[test]
fn frame_zero_is_reserved_even_when_firmware_offers_low_ram() {
    assert!(usable_ranges(image(), [(0, PAGE_SIZE, true)]).unwrap().is_empty());
    assert_eq!(usable_ranges(image(), [(0, 8 * PAGE_SIZE, true)]).unwrap(),
        vec![range(1, 3), range(6, 2)]);
    assert_eq!(usable_ranges(image(), [(0, 2 * PAGE_SIZE, true), (0, PAGE_SIZE, false)]),
        Err(Error::Overlap));
}

#[test]
fn frame_owner_excluded_classes_are_never_candidates() {
    // All non-USABLE types take this same false branch, including unknown types.
    let entries = (0..16).map(|i| (i * PAGE_SIZE, PAGE_SIZE, i == 12));
    assert_eq!(usable_ranges(image(), entries).unwrap(), vec![range(12, 1)]);
    assert!(usable_ranges(image(), []).unwrap().is_empty());
}
#[test]
fn frame_owner_rejects_overlap_even_with_excluded_entries() {
    for kinds in [(true, true), (true, false), (false, true), (false, false)] {
        assert_eq!(
            usable_ranges(
                image(),
                [
                    (PAGE_SIZE, 2 * PAGE_SIZE, kinds.0),
                    (2 * PAGE_SIZE, PAGE_SIZE, kinds.1)
                ]
            ),
            Err(Error::Overlap)
        );
    }
}
#[test]
fn frame_owner_rejects_malformed_inputs_without_an_entry_policy_cap() {
    for (start, length) in [
        (0, 0),
        (1, PAGE_SIZE),
        (0, PAGE_SIZE - 1),
        (u64::MAX - PAGE_SIZE + 1, PAGE_SIZE),
    ] {
        for usable in [false, true] {
            assert_eq!(
                usable_ranges(image(), [(start, length, usable)]),
                Err(Error::InvalidRange)
            );
        }
    }
    assert_eq!(
        usable_ranges(
            Image {
                virtual_end: 0x100000,
                ..image()
            },
            []
        ),
        Err(Error::InvalidRange)
    );
    assert_eq!(
        usable_ranges(
            Image {
                physical: u64::MAX - PAGE_SIZE + 1,
                ..image()
            },
            []
        ),
        Err(Error::InvalidRange)
    );
    let entries = |count| (0..count).map(|i| ((i + 16) * PAGE_SIZE, PAGE_SIZE, true));
    assert_eq!(usable_ranges(image(), entries(256)).unwrap().len(), 256);
    assert_eq!(usable_ranges(image(), entries(1025)).unwrap().len(), 1025);
}
#[test]
fn frame_owner_checked_backing_has_exact_address_and_byte_length() {
    let layout = backing(range(16, 32), 0xffff800000000000).unwrap();
    assert_eq!(layout.address, 0xffff800000010000);
    assert_eq!(layout.length, 128 * 1024);
    assert_eq!(backing(range(0, 1), 0), Err(Error::InvalidBacking));
    assert_eq!(backing(range(1, 1), 1), Err(Error::InvalidBacking));
    assert_eq!(
        backing(range(1, 1), u64::MAX - PAGE_SIZE + 1),
        Err(Error::InvalidBacking)
    );
    assert_eq!(
        backing(range(0, 1), u64::MAX - PAGE_SIZE + 1),
        Err(Error::InvalidBacking)
    );
    let huge = PhysRange::new(PhysAddr::new(PAGE_SIZE), 1 << 63).unwrap();
    assert_eq!(backing(huge, 0), Err(Error::InvalidBacking));
}
