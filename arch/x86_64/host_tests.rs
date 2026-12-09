#![allow(dead_code)]
#[path = "faults.rs"]
mod faults;
#[path = "paging.rs"]
mod paging;
#[path = "transition.rs"]
mod transition;
#[path = "memory_probe.rs"]
mod memory_probe;

#[test]
fn finite_probe_rejects_wrong_frame_and_extra_status_bits() {
    use crate::memory_probe::PostCase::*;
    for (case, status) in [(WriteText, 3), (WriteRodata, 3), (ExecuteData, 17), (RetiredAlias, 0)] {
        assert!(memory_probe::accepts(case, 14, 0x1234, 0x5678, status, 1, 0x1234, 0x5678));
        for (vector, pc, address, code, count) in [
            (13, 0x1234, 0x5678, status, 1), (14, 0x1235, 0x5678, status, 1),
            (14, 0x1234, 0x5679, status, 1), (14, 0x1234, 0x5678, status | (1 << 63), 1),
            (14, 0x1234, 0x5678, status, 0), (14, 0x1234, 0x5678, status, 2),
        ] {
            assert!(!memory_probe::accepts(case, vector, pc, address, code, count, 0x1234, 0x5678));
        }
    }
}

#[path = "smp_topology.rs"]
mod smp_topology;
#[path = "shootdown.rs"]
mod shootdown;
#[path = "owned_mapping_tests.rs"]
mod owned_mapping_tests;
#[path = "hwp.rs"]
mod hwp;
#[path = "package_energy.rs"]
mod package_energy;

#[test]
fn rapl_model_admission_covers_arrow_lake_and_panther_lake_only() {
    // Arrow Lake-H (family 6, model 0xC5, any stepping)
    assert!(package_energy::is_supported_rapl_model(0x000c_0652));
    // Panther Lake (family 6, model 0xCC, any stepping)
    assert!(package_energy::is_supported_rapl_model(0x000c_06c1));
    // Generic QEMU/unknown/other Intel models stay rejected
    assert!(!package_energy::is_supported_rapl_model(0x0009_06e9));
    assert!(!package_energy::is_supported_rapl_model(0x000a_06a4));
    assert!(!package_energy::is_supported_rapl_model(0));
}

#[cfg(target_arch="x86_64")]
#[path = "tco.rs"]
mod tco;

#[cfg(target_arch="x86_64")]
static RESETS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[cfg(target_arch="x86_64")]
static JOURNAL_PERSISTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(target_arch="x86_64")]
fn persist_for_reset() {
    JOURNAL_PERSISTED.store(true, core::sync::atomic::Ordering::Release);
}

#[cfg(target_arch="x86_64")]
unsafe fn firmware_reset(port: u16, value: u8) {
    assert!(JOURNAL_PERSISTED.swap(false, core::sync::atomic::Ordering::Acquire));
    assert_eq!((port,value),(0xcf9,6));
    RESETS.fetch_add(1,core::sync::atomic::Ordering::Relaxed);
}

#[cfg(target_arch="x86_64")]
#[test]
fn expired_trial_cannot_be_revived_by_a_delayed_renewal() {
    use core::sync::atomic::Ordering;
    // Before TCO lease start, a zero port leaves early reset unarmed.
    tco::arm_early_reset(0, 6);
    tco::reset_active_trial();
    assert_eq!(RESETS.load(Ordering::Relaxed), 0);
    // Once armed from the validated FADT port, early panics reset even while INTERVAL == 0.
    tco::arm_early_reset(0xcf9, 6);
    tco::reset_active_trial();
    assert_eq!(RESETS.load(Ordering::Relaxed), 1);

    tco::start_lease(0, 1, 0xcf9, 6);
    assert!(tco::renew(500_000_000));
    assert_eq!(tco::idle_deadline(1_000_000_000, None), Some(1_500_000_000));
    assert_eq!(RESETS.load(Ordering::Relaxed), 1);
    assert!(!tco::renew(1_500_000_000));
    tco::idle_deadline(1_500_000_000, None);
    assert_eq!(RESETS.load(Ordering::Relaxed), 2);
    assert!(!tco::renew(1_500_000_001));
    assert_eq!(tco::idle_deadline(1_500_000_002, None), None);
}
