use aluminos_memory::{
    MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr,
    boot::{BootRegion, ImageLayout, RegionKind, boot_manifest},
};
fn range(start: u64, len: u64) -> PhysRange {
    PhysRange::new(PhysAddr::new(start), len).unwrap()
}
fn image() -> ImageLayout {
    ImageLayout::new(
        VirtAddr::new(0xffff_ffff_8000_0000),
        [
            range(0x4000, 4096),
            range(0x5000, 4096),
            range(0x6000, 4096),
            range(0x7000, 4096),
        ],
    )
    .unwrap()
}
#[test]
fn classified_ram_is_split_at_image_boundaries_and_holes_stay_absent() {
    let regions = [
        BootRegion {
            range: range(0x1000, 0x9000),
            kind: RegionKind::Usable,
        },
        BootRegion {
            range: range(0xb000, 4096),
            kind: RegionKind::Firmware,
        },
        BootRegion {
            range: range(0xc000, 4096),
            kind: RegionKind::Reserved,
        },
    ];
    let m = boot_manifest::<16>(&regions, &image(), 0xffff800000000000).unwrap();
    assert_eq!(m.len(), 11);
    let at = |pa: u64| {
        m.iter()
            .find(|m| {
                m.virtual_range()
                    .contains(VirtAddr::new(0xffff800000000000 + pa))
            })
            .unwrap()
    };
    assert_eq!(at(0x5000).permissions(), Permissions::ReadOnly);
    assert_eq!(at(0x6000).permissions(), Permissions::ReadOnly);
    assert_eq!(at(0x7000).permissions(), Permissions::ReadWrite);
    assert_eq!(at(0xb000).permissions(), Permissions::ReadOnly);
    for pa in [0xa000, 0xc000] {
        assert!(!m.iter().any(|m| {
            m.virtual_range()
                .contains(VirtAddr::new(0xffff800000000000 + pa))
        }));
    }
    assert!(m.iter().all(|m| m.kind() == MemoryKind::Normal));
}
#[test]
fn image_must_have_one_contiguous_physical_extent_and_complete_ram_coverage() {
    assert!(
        ImageLayout::new(
            VirtAddr::new(0x800000),
            [
                range(0x4000, 4096),
                range(0x6000, 4096),
                range(0x7000, 4096),
                range(0x8000, 4096)
            ]
        )
        .is_err()
    );
    for kind in [RegionKind::Reserved, RegionKind::Firmware] {
        assert!(
            boot_manifest::<16>(
                &[BootRegion {
                    range: range(0x4000, 0x4000),
                    kind
                }],
                &image(),
                0xffff800000000000
            )
            .is_err()
        );
    }
    assert!(
        boot_manifest::<16>(
            &[BootRegion {
                range: range(0x4000, 0x3000),
                kind: RegionKind::Usable
            }],
            &image(),
            0xffff800000000000
        )
        .is_err()
    );
}
#[test]
fn rejects_overlaps_offset_overflow_collisions_and_capacity() {
    let r = BootRegion {
        range: range(0x1000, 0x9000),
        kind: RegionKind::Bootloader,
    };
    assert!(boot_manifest::<16>(&[r, r], &image(), 0xffff800000000000).is_err());
    assert!(boot_manifest::<16>(&[r], &image(), u64::MAX - 4095).is_err());
    assert!(boot_manifest::<16>(&[r], &image(), 0xffff_ffff_7fff_c000).is_err());
    assert!(boot_manifest::<4>(&[r], &image(), 0xffff800000000000).is_err());
}
