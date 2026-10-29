//! Finite stage2 data-access probe; no Rust executes under temporary vectors.
//! Derived from MEMORY-PROBES.md: exact PC/FAR/mode, one recovery, full restoration.
use core::arch::global_asm;
#[repr(C)]
#[derive(Default)]
struct Raw { status: u64, value: u64, restored: u64 }
unsafe extern "C" { fn smp_data_probe(address: u64, write: u64, value: u64, out: *mut Raw); }
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Access { Read(u8), Written, TranslationFault, PermissionFault }
/// # Safety
/// Only the focused architecture workload may supply an address: either its
/// authentic owned view, a peer's barrier-published read-only view, or a retired
/// view whose VA/backing cannot be reused until every CPU completes the probe.
/// No Rust reference aliases this access. Stores require exclusive live backing,
/// including a permission test's unexpected-success path. No device addresses.
pub(super) unsafe fn access(address: u64, write: Option<u8>) -> Result<Access, &'static str> {
    let mut raw = Raw::default();
    // SAFETY: caller authenticates target; output is exclusive stack storage.
    // Assembly masks locally and restores exception resources before Rust resumes.
    unsafe { smp_data_probe(address, write.is_some() as u64, write.unwrap_or(0) as u64, &mut raw); }
    if raw.restored != 1 { return Err("probe restoration"); }
    if raw.status == 0 {
        return Ok(if write.is_some() { Access::Written } else { Access::Read(raw.value as u8) });
    }
    // Ignore only architecturally optional data-access syndrome detail, as in
    // existing memory probes. WnR, EC, IL, FnV and fault class remain checked.
    let expected = 0x9600_0000 | if write.is_some() { 0x40 } else { 0 };
    if raw.status & 0xffff_ffff_fe00_07c0 != expected { return Err("probe syndrome"); }
    match raw.status & 63 {
        4..=7 => Ok(Access::TranslationFault),
        12..=15 => Ok(Access::PermissionFault),
        _ => Err("probe fault class"),
    }
}
global_asm!(r#"
.section .text
.balign 2048
smp_probe_vectors:
    mov x14,#0
    b smp_probe_sync
    .balign 128
.rept 3
    b smp_probe_fatal
    .balign 128
.endr
    mov x14,#0x200
    b smp_probe_sync
    .balign 128
.rept 11
    b smp_probe_fatal
    .balign 128
.endr
.global smp_data_probe
smp_data_probe:
    stp x19,x20,[sp,#-128]!
    stp x21,x22,[sp,#16]
    stp x23,x24,[sp,#32]
    stp x25,x26,[sp,#48]
    stp x27,x28,[sp,#64]
    stp x29,x30,[sp,#80]
    mrs x24,daif
    msr daifset,#15
    isb
    mrs x9,elr_el1
    mrs x10,spsr_el1
    stp x9,x10,[sp,#96]
    mrs x9,far_el1
    mrs x10,esr_el1
    stp x9,x10,[sp,#112]
    mov x19,x3
    mov x20,x0
    mrs x23,vbar_el1
    mov x25,#0
    mrs x26,spsel
    mov x27,#0x3c4
    orr x27,x27,x26
    lsl x26,x26,#9
    adr x22,smp_probe_resume
    adr x21,smp_probe_load
    cbz x1,1f
    adr x21,smp_probe_store
1:  adr x9,smp_probe_vectors
    msr vbar_el1,x9
    isb
    br x21
smp_probe_load:
    ldrb w9,[x20]
    str x9,[x19,#8]
    b smp_probe_resume
smp_probe_store:
    strb w2,[x20]
    b smp_probe_resume
smp_probe_sync:
    cbnz x25,smp_probe_fatal
    cmp x14,x26
    b.ne smp_probe_fatal
    mrs x9,elr_el1
    cmp x9,x21
    b.ne smp_probe_fatal
    mrs x9,far_el1
    cmp x9,x20
    b.ne smp_probe_fatal
    mrs x9,spsr_el1
    and x9,x9,#0x3ff
    cmp x9,x27
    b.ne smp_probe_fatal
    mrs x9,esr_el1
    lsr x10,x9,#26
    cmp x10,#0x25
    b.ne smp_probe_fatal
    str x9,[x19]
    mov x25,#1
    msr elr_el1,x22
    eret
smp_probe_resume:
    msr vbar_el1,x23
    isb
    mrs x9,vbar_el1
    cmp x9,x23
    b.ne smp_probe_fatal
    ldp x9,x10,[sp,#96]
    msr elr_el1,x9
    msr spsr_el1,x10
    mrs x11,elr_el1
    cmp x9,x11
    b.ne smp_probe_fatal
    mrs x11,spsr_el1
    cmp x10,x11
    b.ne smp_probe_fatal
    ldp x9,x10,[sp,#112]
    msr far_el1,x9
    msr esr_el1,x10
    mrs x11,far_el1
    cmp x9,x11
    b.ne smp_probe_fatal
    mrs x11,esr_el1
    cmp x10,x11
    b.ne smp_probe_fatal
    mov x9,#1
    str x9,[x19,#16]
    msr daif,x24
    isb
    mrs x9,daif
    cmp x9,x24
    b.ne smp_probe_fatal
    ldp x21,x22,[sp,#16]
    ldp x23,x24,[sp,#32]
    ldp x25,x26,[sp,#48]
    ldp x27,x28,[sp,#64]
    ldp x29,x30,[sp,#80]
    ldp x19,x20,[sp],#128
    ret
smp_probe_fatal:
    msr daifset,#15
2:  wfi
    b 2b
"#);
