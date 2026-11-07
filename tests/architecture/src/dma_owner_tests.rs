//! Numeric production checks only; no forged roots, Pages, Device or Platform.
#[path = "../../../kernel/src/dma.rs"]
mod dma;
use aluminos_acpi::pci::{ResourceKind, Window};
use dma::{Error, mapped_extent};
fn window() -> Window {
    Window {
        kind: ResourceKind::Memory,
        bus_start: 0x1000,
        length: 0x4000,
        translation: 0x8000,
    }
}
#[test]
fn dma_owner_translates_full_extent_not_its_interrupt_id() {
    assert_eq!(
        mapped_extent(0xa000, 0x2000, u32::MAX as u64, 40, 0, 1 << 40, &[window()]),
        Ok(0x2000)
    );
    assert_eq!(
        mapped_extent(0xc000, 0x2000, u64::MAX, 40, 0, 1 << 40, &[window()]),
        Err(Error::Aperture)
    );
}
#[test]
fn dma_owner_checks_last_byte_mask_and_platform_aperture() {
    assert_eq!(
        mapped_extent(0x1000, 0x1000, 0x1fff, 40, 0, 1 << 40, &[]),
        Ok(0x1000)
    );
    for (len, mask, bits, start, end) in [
        (0x1001, 0x1fff, 40, 0, 1 << 40),
        (0x1000, u64::MAX, 12, 0, 1 << 40),
        (0x1000, u64::MAX, 40, 0, 0x1fff),
        (0x1000, u64::MAX, 40, 0x1001, 1 << 40),
    ] {
        assert!(mapped_extent(0x1000, len, mask, bits, start, end, &[]).is_err());
    }
}
#[test]
fn dma_owner_rejects_empty_wrap_invalid_width_and_holey_mask() {
    for (pa, len, mask, bits) in [
        (0, 0, u64::MAX, 40),
        (u64::MAX, 2, u64::MAX, 64),
        (0, 1, 0xffef, 40),
        (0, 1, u64::MAX, 0),
        (0, 1, u64::MAX, 65),
    ] {
        assert!(mapped_extent(pa, len, mask, bits, 0, u64::MAX, &[]).is_err());
    }
}
#[test]
fn dma_owner_rejects_ambiguous_and_underflow_translation() {
    assert_eq!(
        mapped_extent(
            0x9000,
            0x1000,
            u64::MAX,
            40,
            0,
            1 << 40,
            &[window(), window()]
        ),
        Err(Error::Aperture)
    );
    assert_eq!(
        mapped_extent(0x1000, 0x1000, u64::MAX, 40, 0, 1 << 40, &[window()]),
        Err(Error::Aperture)
    );
}
#[test]
fn dma_owner_backends_have_identical_surface_and_real_barriers() {
    let arm = include_str!("../../../arch/aarch64/dma.rs");
    let x86 = include_str!("../../../arch/x86_64/dma.rs");
    for s in [arm, x86] {
        assert!(
            s.contains("pub use crate::dma::{CpuBuffer, DeviceBuffer, Direction, Domain, Error}")
        );
        for name in ["publish", "acquire", "before_doorbell"] {
            assert!(s.contains(&format!("fn {name}()")));
        }
        assert!(!s.contains("nomem"));
    }
    assert!(arm.contains("dmb oshst"));
    assert!(arm.contains("dmb oshld"));
    assert!(arm.contains("dsb sy"));
    assert!(x86.contains("mfence"));
}

#[path = "../../../board/qemu-q35/dma.rs"]
mod q35;
#[path = "../../../board/qemu-virt/dma.rs"]
mod virt;

#[test]
fn its_discovery_requires_unique_matching_aligned_controller() {
    use aluminos_acpi::interrupts::Entry::GicIts;
    let valid=GicIts { id: 7, address: 0x0808_0000 };
    assert_eq!(virt::its_address(7,[valid]),Some(0x0808_0000));
    assert_eq!(virt::its_address(8,[valid]),None);
    assert_eq!(virt::its_address(7,[]),None);
    assert_eq!(virt::its_address(7,[valid,valid]),None);
    assert_eq!(virt::its_address(7,[valid,GicIts{id:8,address:0x0900_0000}]),None);
    for address in [0, 0x0808_0001, (1u64<<40)-65536, u64::MAX-65535] {
        assert_eq!(virt::its_address(7,[GicIts{id:7,address}]),None);
    }
}
#[test]
fn dma_owner_board_contract_inventory_fails_closed() {
    assert!(virt::supported_inventory(true, false, false, false));
    assert!(q35::supported_inventory(false, false, false, false));
    assert!(!virt::supported_inventory(false, false, false, false));
    assert!(!q35::supported_inventory(true, false, false, false));
    for i in 1..8 {
        let (dmar, viot, ivrs) = (i & 1 != 0, i & 2 != 0, i & 4 != 0);
        for iort in [false, true] {
            assert!(!virt::supported_inventory(iort, dmar, viot, ivrs));
            assert!(!q35::supported_inventory(iort, dmar, viot, ivrs));
        }
    }
}

#[test]
fn nvidia_ui_emulated_dma_excludes_gpu_other_buses_and_unlisted_devices() {
    assert!(q35::ui_emulated_endpoint(0,0x10411af4));
    assert!(q35::ui_emulated_endpoint(0,0x10521af4));
    assert!(q35::ui_emulated_endpoint(0,0x10421af4));
    for bus in [0,1,2,255] {for id in [0x253110de,0x228e10de,0x10501af4,0xffffffff,0x10410000] {
        assert!(!q35::ui_emulated_endpoint(bus,id));
    }}
    for bus in [1,2,255] {for id in [0x10411af4,0x10421af4,0x10521af4] {assert!(!q35::ui_emulated_endpoint(bus,id));}}
}

#[test]
fn vfio_dma_admits_only_the_pinned_gpu_and_audio_pair() {
    assert!(q35::vfio_endpoint(0,0,0x253110de));
    assert!(q35::vfio_endpoint(0,1,0x228e10de));
    for (device,function,id) in [(0,0,0x228e10de),(0,1,0x253110de),(1,1,0x228e10de),
        (0,2,0x228e10de),(0,1,0x10591af4)] { assert!(!q35::vfio_endpoint(device,function,id)); }
}
