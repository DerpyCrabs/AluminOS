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

fn assembly_contract(source: &str) -> bool {
    let required = [
        ".Lsetup_execute:\n    mov x28, #-1", "and x12, x11, x28",
        ".balign 2048\n.global __aluminos_probe_vectors", ".rept 3", ".rept 11",
        "mov x14, #0\n    b .Lprobe_sync", "mov x14, #0x200\n    b .Lprobe_sync",
        "cmp x14, x0\n    b.ne .Lprobe_fatal", "stp x14, x9, [x19]",
        "mov x1, #0x3c4\n    orr x1, x1, x0", "lsl x0, x0, #9",
        "cbnz x25, .Lprobe_fatal", "cmp x9, x20\n    b.ne .Lprobe_fatal",
        "cmp x10, x21\n    b.ne .Lprobe_fatal", "cmp x12, x23\n    b.ne .Lprobe_fatal",
        "cmp x12, x1\n    b.ne .Lprobe_fatal", "msr elr_el1, x22\n    eret",
        "msr vbar_el1, x24\n    isb", "mov x21, #0x20000000",
        "stp x19, x20, [sp, #-128]!", "ldp x19, x20, [sp], #128",
        "msr elr_el1, x9", "msr spsr_el1, x10", "msr far_el1, x9", "msr esr_el1, x10",
        "cmp x26, #0x3c0", "cmp x9, #1", "cmp x9, x24", "cmp x9, x26",
        "__aluminos_probe_write_text:\n    str wzr, [x21]",
        "__aluminos_probe_write_rodata:\n    str wzr, [x21]",
        "__aluminos_probe_read_alias:\n    ldr w9, [x21]",
        ".Lprobe_execute:\n    blr x21", "str x25, [x19, #32]", "str x9, [x19, #40]",
    ];
    required.iter().all(|guard| source.contains(guard))
        && source.matches("    eret").count() == 1
        && !source.contains("    bl ")
        && !source.contains("msr ttbr")
}
#[test]
fn finite_assembly_guards_and_mutations() {
    let source = include_str!("memory_probe.rs");
    assert!(assembly_contract(source));
    for guard in [
        ".Lsetup_execute:\n    mov x28, #-1", "and x12, x11, x28",
        "mov x14, #0\n    b .Lprobe_sync", "mov x14, #0x200\n    b .Lprobe_sync",
        "cmp x14, x0\n    b.ne .Lprobe_fatal", "stp x14, x9, [x19]",
        "mov x1, #0x3c4\n    orr x1, x1, x0", "lsl x0, x0, #9",
        "cbnz x25, .Lprobe_fatal",
        "cmp x9, x20\n    b.ne .Lprobe_fatal",
        "cmp x10, x21\n    b.ne .Lprobe_fatal",
        "cmp x12, x23\n    b.ne .Lprobe_fatal",
        "cmp x12, x1\n    b.ne .Lprobe_fatal",
        "msr elr_el1, x22\n    eret",
        "msr vbar_el1, x24\n    isb",
        "mov x21, #0x20000000",
        "stp x19, x20, [sp, #-128]!",
        "ldp x19, x20, [sp], #128",
    ] {
        assert!(source.contains(guard));
        assert!(!assembly_contract(&source.replacen(guard, "nop", 1)), "missing {guard}");
    }
}
