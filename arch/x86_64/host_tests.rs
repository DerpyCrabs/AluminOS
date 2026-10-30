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
