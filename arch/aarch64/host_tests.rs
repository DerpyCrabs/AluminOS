#![allow(dead_code, unexpected_cfgs)]
#[cfg(target_arch = "aarch64")]
#[path = "memory.rs"]
mod memory;
#[cfg(target_arch = "aarch64")]
#[path = "display.rs"]
mod display;
#[path = "paging.rs"]
pub(crate) mod paging;
#[cfg(target_arch = "aarch64")]
#[path = "transition.rs"]
mod transition;

#[path = "memory_probe.rs"]
mod memory_probe;

#[test]
fn finite_fault_predicate_rejects_each_wrong_bit_and_frame_field() {
    use crate::memory_probe::PostCase::*;
    for (case, status) in [(WriteText, 0x9600004f), (WriteRodata, 0x9600004f),
                           (ExecuteData, 0x8600000f), (RetiredAlias, 0x96000006)] {
        let pc = 0xffff000080001000;
        let address = if case == RetiredAlias { 0x20000000 } else { pc + 4096 };
        for vector in [0, 0x200] {
        assert!(memory_probe::accepts(case, vector, pc, address, status, 1, pc, address));
        for bit in 0..64 {
            if memory_probe::status_mask(case) & (1 << bit) != 0 {
                assert!(!memory_probe::accepts(case, vector, pc, address, status ^ (1 << bit), 1, pc, address), "{case:?} ESR bit {bit}");
            }
        }
        for count in [0, 2, u64::MAX] {
            assert!(!memory_probe::accepts(case, vector, pc, address, status, count, pc, address));
        }
        for vector in [0x80, 0x100, 0x180, 0x280, 0x400, 0x600] {
            assert!(!memory_probe::accepts(case, vector, pc, address, status, 1, pc, address));
        }
        assert!(!memory_probe::accepts(case, vector, pc + 4, address, status, 1, pc, address));
        assert!(!memory_probe::accepts(case, vector, pc, address + 1, status, 1, pc, address));
        }
    }
}
