use aluminos_acpi::host::{HostError, PciAddress, Wait, Width};
#[test]
fn native_arguments_and_missing_host() {
    assert!(PciAddress::new(0, 0, 32, 0).is_err());
    assert!(PciAddress::new(0, 0, 0, 8).is_err());
    assert!(PciAddress::new(1, 17, 31, 7).is_ok());
    assert_eq!(Width::U32.bytes(), 4);
    assert_eq!(Wait::from_millis(0), Wait::Poll);
    assert_eq!(Wait::from_millis(65535), Wait::Forever);
    assert_eq!(
        aluminos_acpi::host::require_host(),
        Err(HostError::Unavailable)
    );
}
#[cfg(feature = "host-fixtures")]
#[test]
fn missing_host_callbacks_preserve_outputs_and_report_failure() {
    unsafe extern "C" {
        fn aluminos_missing_host_fixture() -> i32;
    }
    assert_eq!(unsafe { aluminos_missing_host_fixture() }, 0);
}
