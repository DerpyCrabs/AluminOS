//! Pure production preflight only; no fake Host, configuration reads or firmware interpreter.
#[path = "../../../kernel/src/pci_guest.rs"]
mod guest;
use aluminos_acpi::pci::{ResourceKind, Window};
use aluminos_pci::{Address, Width};
use guest::*;
fn bus(start: u64, length: u64) -> Window {
    Window {
        kind: ResourceKind::Bus,
        bus_start: start,
        length,
        translation: 0,
    }
}
#[test]
fn pci_guest_projects_only_authentic_window_shape() {
    let memory = Window {
        kind: ResourceKind::Memory,
        bus_start: 0,
        length: 1,
        translation: 0,
    };
    let root = project_root(7, 17, [memory, bus(16, 16)].into_iter()).unwrap();
    let view = root.as_root().unwrap();
    assert_eq!((view.segment, view.base_bus), (7, 17));
    assert_eq!(
        (view.windows()[0].start(), view.windows()[0].end()),
        (16, 31)
    );
    assert_eq!(view.windows().len(), 1);
}
#[test]
fn pci_guest_rejects_bad_bus_arithmetic_and_translation() {
    for window in [
        bus(0, 0),
        bus(256, 1),
        bus(255, 2),
        bus(u64::MAX, 2),
        Window {
            translation: 1,
            ..bus(16, 1)
        },
    ] {
        assert!(project_root(0, 16, [window].into_iter()).is_err());
    }
    assert!(project_root(0, 0, [bus(1, 1)].into_iter()).is_err());
    assert!(project_root(0, 0, [].into_iter()).is_err());
    assert!(project_root(0, 16, [bus(16, 4), bus(19, 2)].into_iter()).is_err());
}
#[test]
fn pci_guest_global_overlaps_include_nonbase_windows() {
    let first = project_root(7, 16, [bus(16, 4), bus(32, 8)].into_iter()).unwrap();
    let second = project_root(7, 48, [bus(38, 4), bus(48, 4)].into_iter()).unwrap();
    assert_eq!(
        validate_roots(&[first, second]),
        Err(PreflightError::OverlappingRoots)
    );
    let other_segment = project_root(8, 48, [bus(38, 4), bus(48, 4)].into_iter()).unwrap();
    assert_eq!(validate_roots(&[first, other_segment]), Ok(()));
    let adjacent = project_root(7, 20, [bus(20, 12)].into_iter()).unwrap();
    assert_eq!(validate_roots(&[first, adjacent]), Ok(()));
}
#[test]
fn pci_guest_bounds_roots_windows_and_empty_input() {
    assert_eq!(validate_roots(&[]), Err(PreflightError::EmptyRoots));
    assert!(project_root(0, 0, (0..17).map(|n| bus(n, 1))).is_err());
    let root = project_root(0, 0, [bus(0, 1)].into_iter()).unwrap();
    assert_eq!(validate_roots(&[root; 17]), Err(PreflightError::Capacity));
    assert_eq!(MAX_FUNCTIONS, 128);
}
#[test]
fn pci_guest_width_address_conversion_preserves_values_and_bounds() {
    let address = Address::new(65535, 255, 31, 7).unwrap();
    for (width, native) in [
        (Width::U8, aluminos_acpi::host::Width::U8),
        (Width::U16, aluminos_acpi::host::Width::U16),
        (Width::U32, aluminos_acpi::host::Width::U32),
    ] {
        let (a, w) = native_request(address, 4096 - width.bytes(), width).unwrap();
        assert_eq!(
            (a.segment, a.bus, a.device(), a.function()),
            (65535, 255, 31, 7)
        );
        assert_eq!(w, native);
        assert!(native_request(address, 4096, width).is_err());
        assert!(native_request(address, usize::MAX, width).is_err());
    }
    assert!(native_request(address, 1, Width::U16).is_err());
    assert!(native_request(address, 2, Width::U32).is_err());
}
