//! Shared ordering/conversion and source-contract checks.
use aluminos_platform::{Error, ns_to_ticks, ticks_to_ns};
#[test]
fn conversions_round_deadlines_up() {
    assert_eq!(ns_to_ticks(1, 24_000_000), Ok(1));
    assert_eq!(ns_to_ticks(1_000_000_001, 24_000_000), Ok(24_000_001));
    assert_eq!(ticks_to_ns(24_000_000, 24_000_000), Ok(1_000_000_000));
    assert_eq!(ns_to_ticks(7, 1_000_000_000), Ok(7));
    assert_eq!(ticks_to_ns(7, 1_000_000_000), Ok(7));
    assert_eq!(ns_to_ticks(u64::MAX, u64::MAX), Err(Error::Overflow));
    assert_eq!(ticks_to_ns(u64::MAX, 1), Err(Error::Overflow));
    assert_eq!(ns_to_ticks(0, 0), Err(Error::Unsupported));
}
#[test]
fn no_early_integer_deadline() {
    for hz in [1, 24_000_000, 1_000_000_000, 3_000_000_000] {
        for ns in [0, 1, 41, 42, 1000, 999_999_999, u32::MAX as u64] {
            let ticks = ns_to_ticks(ns, hz).unwrap();
            assert!(ticks as u128 * 1_000_000_000 >= ns as u128 * hz as u128);
            if ticks > 0 {
                assert!((ticks - 1) as u128 * 1_000_000_000 < ns as u128 * hz as u128);
            }
        }
    }
}
#[test]
fn entry_boundary_is_assembly_only() {
    let arm = include_str!("../../../arch/aarch64/interrupt.rs");
    let x86 = include_str!("../../../arch/x86_64/interrupt.rs");
    let arm = arm
        .split("r#\"")
        .nth(1)
        .unwrap()
        .split("\"#")
        .next()
        .unwrap();
    let x86 = x86
        .split("r#\"")
        .nth(1)
        .unwrap()
        .split("\"#")
        .next()
        .unwrap();
    // The sole call stays in integer-only assembly and merely edits the
    // hardware return frame. Rust scheduling runs after ERET/IRET, on the task
    // stack. Check the helper too; do not silently allow arbitrary IRQ calls.
    let arm_call="bl aluminos_preempt_redirect_arm";
    let x86_call="call aluminos_preempt_redirect_x86";
    assert_eq!(arm.matches(arm_call).count(),1);
    assert_eq!(x86.matches(x86_call).count(),1);
    let arm=arm.replace(arm_call,"");
    let x86=x86.replace(x86_call,"");
    let arm_helper=include_str!("../../../arch/aarch64/preemption.rs")
        .split("aluminos_preempt_redirect_arm:\n").nth(1).unwrap()
        .split(".size aluminos_preempt_redirect_arm").next().unwrap();
    let x86_helper=include_str!("../../../arch/x86_64/preemption.rs")
        .split("aluminos_preempt_redirect_x86:\n").nth(1).unwrap()
        .split(".size aluminos_preempt_redirect_x86").next().unwrap();
    for forbidden in [
        " bl ", "blr ", "call ", "xmm", "ymm", "zmm", " q0", " v0", "tpidr", "swapgs",
    ] {
        assert!(!arm.contains(forbidden));
        assert!(!x86.contains(forbidden));
        assert!(!arm_helper.contains(forbidden));
        assert!(!x86_helper.contains(forbidden));
    }
    assert!(arm.contains("ldar") && arm.contains("stlr") && arm.contains("dsb sy"));
    assert!(x86.contains("lock inc") && x86.contains("iretq"));
}

#[test]
fn shared_layer_contains_no_arch_dispatch_or_assembly() {
    let source = include_str!("../../../kernel/platform/src/lib.rs");
    assert!(!source.contains("target_arch"));
    assert!(!source.contains("asm!"));
    assert!(source.contains("unsafe trait OrderingBackend"));
}
#[test]
fn el1t_uses_owned_stack_and_both_current_el_irq_slots() {
    let source = include_str!("../../../arch/aarch64/interrupt.rs");
    assert!(
        source
            .replace(" ", "")
            .contains("structExceptionStack([u8;16384])")
    );
    assert!(source.contains("msr SPSel,#1\n    mov sp,x0\n    msr SPSel,#0"));
    let vectors = source
        .split("\naluminos_irq_vectors:\n")
        .nth(1)
        .unwrap()
        .split("// Called under")
        .next()
        .unwrap();
    assert_eq!(vectors.matches("b aluminos_arm_irq").count(), 2);
    assert!(vectors.contains(".rept 3"));
    assert!(vectors.contains(".rept 10"));
}

#[test]
fn table_policy_shared_extent_is_generic() {
    use aluminos_platform::table_extent_is_valid as valid;
    // Generic tokens admit byte-aligned, small and above-48-bit extents.
    for (base, physical, len) in [
        (1, 1, 1),
        (0x1000, 0x2000, 4096),
        (0x10001, 0x20001, 65537),
        (0x10000, 1u64 << 48, 65536),
    ] {
        assert!(valid(base, physical, len), "{base:x}/{physical:x}/{len}");
    }
    assert!(!valid(0x10000, 0x20000, 0));
    assert!(!valid(usize::MAX, 0x20000, 1));
    assert!(!valid(0x10000, u64::MAX, 1));
}
#[test]
fn table_policy_all_its_buffers_checked_before_publication() {
    let source = include_str!("../../../arch/aarch64/interrupt.rs");
    let start = source.find("for table in [").unwrap();
    let end = source[start..].find("        unsafe {").unwrap() + start;
    let validation = &source[start..end];
    for name in [
        "commands",
        "devices",
        "collections",
        "itt",
        "properties",
        "pending",
    ] {
        assert!(validation.contains(&format!("&s.memory.{name}")));
    }
    assert!(validation.contains("its_table_extent_is_valid("));
    assert!(end < source.find("s.memory.commands.zero()").unwrap());
}
