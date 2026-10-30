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

#[cfg(target_arch = "aarch64")]
#[test]
fn its_target_uses_authenticated_destination_not_bootstrap_cpu() {
    use arm_interrupt::its_target_address as target;
    // Aff3/Aff2/Aff1/Aff0 packing and Processor_Number are independent.
    let affinity = 0x12_0034_5678u64;
    let rdtyper = (0x1234_5678u64 << 32) | (37 << 8) | 1;
    assert_eq!(target(1 << 19, rdtyper, 0x80e0000, affinity), Ok(0x80e0000));
    assert_eq!(target(0, rdtyper, 0x80e0000, affinity), Ok(37 << 16));
    // An authentic CPU0 descriptor is still the wrong destination for CPU2.
    assert_eq!(target(1 << 19, 1, 0x80a0000, 2), Err(Error::InvalidResource));
    for (rd, pa, aff) in [
        (rdtyper & !1, 0x80e0000, affinity),
        (rdtyper, 0x80e0001, affinity),
        (rdtyper, 1 << 48, affinity),
        (rdtyper, 0x80e0000, affinity | (1 << 24)),
        (rdtyper ^ (1 << 32), 0x80e0000, affinity),
    ] {
        assert_eq!(target(1 << 19, rd, pa, aff), Err(Error::InvalidResource));
    }
}

#[path="its_routes.rs"]
mod its_routes;
#[test]
fn its_routes_keep_distinct_device_tables_events_and_binding_ownership() {
    use its_routes::Routes;
    let mut r=Routes::new(16,1,8,65536,2048).unwrap();
    assert_eq!(r.reserve_event(0).unwrap(),(16,0,8192));
    let (keyboard,offset)=r.reserve_device(24).unwrap();assert_eq!((keyboard,offset),(1,256));
    let (tablet,offset)=r.reserve_device(32).unwrap();assert_eq!((tablet,offset),(2,512));
    assert_eq!(r.reserve_event(keyboard).unwrap(),(24,0,8194));
    assert_eq!(r.reserve_event(tablet).unwrap(),(32,0,8196));
    assert_eq!(r.owner(8192).unwrap(),(16,0,0));
    assert_eq!(r.owner(8194).unwrap(),(24,0,2));
    assert!(r.owner(8195).is_err());
    assert!(r.reserve_device(24).is_err());
    assert!(r.reserve_device(2048).is_err());
    assert_eq!(r.reserve_event(0).unwrap(),(16,1,8193));
    assert!(r.reserve_event(0).is_err());
    assert!(r.reserve_event(15).is_err());
}
#[test]
fn its_routes_bound_table_capacity_and_never_reuse_slots() {
    use its_routes::Routes;
    assert!(Routes::new(1,0,8,65536,2048).is_err());
    assert!(Routes::new(1,14,8,65536,2048).is_err());
    assert!(Routes::new(1,1,0,65536,2048).is_err());
    assert!(Routes::new(2048,1,8,65536,2048).is_err());
    let mut r=Routes::new(1,1,16,512,2048).unwrap();
    assert_eq!(r.reserve_device(2).unwrap(),(1,256));
    assert!(r.reserve_device(3).is_err());
    assert!(r.owner(8194).is_err()); // reserved DeviceID grants no binding yet
    assert_eq!(r.reserve_event(1).unwrap(),(2,0,8194));
    let mut r=Routes::new(1,13,8,65536,2048).unwrap();
    assert!(r.reserve_device(2).is_err()); // all 8192 LPIs belong to source zero
}
