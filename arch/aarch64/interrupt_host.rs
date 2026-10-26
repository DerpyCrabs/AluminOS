//! Architecture-specific host integration of the production interrupt backend.
use aluminos_platform::Error;
#[cfg(target_arch = "aarch64")]
#[path = "interrupt.rs"]
mod arm_interrupt;
#[cfg(target_arch = "aarch64")]
#[test]
fn its_command_fields_and_rejections() {
    use arm_interrupt::{mapd, mapti};
    assert_eq!(
        mapd(0x1234, 0x34560000, 5),
        Ok([0x1234_00000008, 4, 0x8000_0000_3456_0000, 0])
    );
    assert_eq!(
        mapti(0x1234, 3, 8195),
        Ok([0x1234_0000000a, 0x2003_00000003, 0, 0])
    );
    assert_eq!(mapd(0, 1, 2), Err(Error::InvalidResource));
    assert_eq!(mapd(0, 1 << 48, 2), Err(Error::InvalidResource));
    for bits in [0, 33, 255] {
        assert_eq!(mapd(0, 0, bits), Err(Error::InvalidResource));
    }
    for intid in [0, 8191, 16384, u32::MAX] {
        assert_eq!(mapti(0, 0, intid), Err(Error::InvalidInterrupt));
    }
}
#[cfg(target_arch = "aarch64")]
#[test]
fn table_policy_arm_rejects_unsupported_its_extents() {
    use arm_interrupt::its_table_extent_is_valid as valid;
    assert!(valid(0x10000, 0x20000, 65536));
    assert!(valid(0x10000, (1u64 << 48) - 65536, 65536));
    for (base, physical, len) in [
        (0x10001, 0x20000, 65536),
        (0x10000, 0x20001, 65536),
        (0x10000, 0x20000, 4096),
        (0x10000, 0x20000, 65537),
        (0x10000, 1u64 << 48, 65536),
        (0x10000, (1u64 << 48) - 65536, 131072),
        (0x10000, 0x20000, 0),
        (usize::MAX - 65535, 0x20000, 65536),
        (0x10000, u64::MAX - 65535, 65536),
    ] {
        assert!(!valid(base, physical, len), "{base:x}/{physical:x}/{len}");
    }
}
