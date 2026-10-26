#[path = "../../src/boot_memory.rs"]
mod boot_memory;
use aluminos_memory::{VirtAddr, boot::RegionKind};
use boot_memory::{Image, prepare};
fn image() -> Image {
    Image {
        physical: 0x4000,
        virtual_start: 0xffff_ffff_8000_0000,
        virtual_end: 0xffff_ffff_8000_4000,
    }
}
fn sections() -> [u64; 5] {
    [0, 4096, 8192, 12288, 16384].map(|x| image().virtual_start + x)
}
#[test]
fn image_translation_is_bounded_and_modules_are_omitted() {
    let i = image();
    assert!(
        i.physical_range(i.virtual_start - 4096, i.virtual_end)
            .is_none()
    );
    let m = prepare(
        i,
        sections(),
        0xffff800000000000,
        [
            (0x1000, 0x2000, RegionKind::Usable),
            (0x3000, 0x6000, RegionKind::Image),
        ],
    )
    .unwrap();
    for p in [0x3000, 0x8000] {
        assert!(!m.iter().any(|m| {
            m.virtual_range()
                .contains(VirtAddr::new(0xffff800000000000 + p))
        }));
    }
    assert!(m.iter().any(|m| {
        m.virtual_range()
            .contains(VirtAddr::new(0xffff800000004000))
    }));
}
#[test]
fn boot_adapter_rejects_bad_symbols_unaligned_ranges_and_wrong_image_class() {
    let mut bad = sections();
    bad[1] += 1;
    assert!(
        prepare(
            image(),
            bad,
            0xffff800000000000,
            [(0x4000, 0x4000, RegionKind::Image)]
        )
        .is_err()
    );
    assert!(
        prepare(
            image(),
            sections(),
            0xffff800000000000,
            [(0x4001, 0x4000, RegionKind::Image)]
        )
        .is_err()
    );
    assert!(
        prepare(
            image(),
            sections(),
            0xffff800000000000,
            [(0x4000, 0x4000, RegionKind::Usable)]
        )
        .is_err()
    );
}

#[test]
fn shared_firmware_pages_are_rw_nx_without_changing_adjacent_tables() {
    use aluminos_memory::{PhysAddr, PhysRange, Permissions};
    let hhdm = 0xffff800000000000;
    let shared = PhysRange::new(PhysAddr::new(0x11000), 4096).unwrap();
    let m = boot_memory::prepare_with_shared_firmware(image(), sections(), hhdm,
        [(0x4000, 0x4000, RegionKind::Image), (0x10000, 0x3000, RegionKind::Firmware)],
        Some(shared)).unwrap();
    for (physical, permissions) in [(0x10000, Permissions::ReadOnly),
        (0x11000, Permissions::ReadWrite), (0x12000, Permissions::ReadOnly)] {
        let entry = m.iter().find(|m| m.virtual_range().contains(VirtAddr::new(hhdm + physical))).unwrap();
        assert_eq!(entry.permissions(), permissions);
        assert!(!entry.permissions().executable());
    }
}

#[test]
fn shared_firmware_requires_complete_original_firmware_coverage() {
    use aluminos_memory::{PhysAddr, PhysRange};
    let shared = PhysRange::new(PhysAddr::new(0x11000), 4096).unwrap();
    for kind in [RegionKind::Reserved, RegionKind::Usable, RegionKind::Bootloader, RegionKind::Image] {
        assert!(boot_memory::prepare_with_shared_firmware(image(), sections(), 0xffff800000000000,
            [(0x4000, 0x4000, RegionKind::Image), (0x10000, 0x3000, kind)], Some(shared)).is_err());
    }
    assert!(boot_memory::prepare_with_shared_firmware(image(), sections(), 0xffff800000000000,
        [(0x4000, 0x4000, RegionKind::Image), (0x10000, 0x1000, RegionKind::Firmware)], Some(shared)).is_err());
    assert!(boot_memory::prepare_with_shared_firmware(image(), sections(), 0xffff800000000000,
        [(0x4000, 0x4000, RegionKind::Image), (0x11000, 0x1000, RegionKind::Firmware),
         (0x11000, 0x1000, RegionKind::Firmware)], Some(shared)).is_err());
}
