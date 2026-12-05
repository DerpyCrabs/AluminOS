//! Full AAPCS64 register preservation after ERET leaves the IRQ stack.
use core::sync::atomic::{AtomicPtr,Ordering};
core::arch::global_asm!(include_str!("preemption_probe.S"));
unsafe extern "C" {
    fn aluminos_preemption_probe_arm(flag:*const core::sync::atomic::AtomicU64,deadline:u64)->u64;
    fn aluminos_preemption_clobber_arm();
}
/// Finite native qualification: architectural YIELD is a hint, not a scheduler call.
pub fn probe(flag:&core::sync::atomic::AtomicU64,deadline:u64)->u64 {
    // SAFETY: valid retained atomic flag, admitted physical counter, and an
    // AAPCS64-preserving leaf which returns no borrowed storage.
    unsafe {aluminos_preemption_probe_arm(flag,deadline)}
}
pub fn clobber_probe_registers() {
    // SAFETY: only caller-saved data changes; d8 is retained as required by PCS.
    unsafe {aluminos_preemption_clobber_arm();}
}
#[repr(C)]
pub struct Hooks {
    pub prepare:extern "C" fn()->u32,
    pub suspend:extern "C" fn(),
    /// Nonzero retries on the same saved frame while IRQs remain masked.
    pub finish:extern "C" fn()->u32,
}
#[unsafe(no_mangle)]
static ALUMINOS_PREEMPT_HOOKS:AtomicPtr<Hooks>=AtomicPtr::new(core::ptr::null_mut());
static CNTFRQ_BOOT:core::sync::atomic::AtomicU64=core::sync::atomic::AtomicU64::new(0);
static MIGRATION_ADMITTED:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(true);
pub fn last_win64_rip() -> u64 { 0 }
pub fn last_preempt_rip(_cpu: usize) -> u64 { 0 }
/// Whether all online CPUs verified identical FP/SIMD admission and counter frequency.
pub fn migration_admitted() -> bool { MIGRATION_ADMITTED.load(Ordering::Acquire) }
/// # Safety
/// Permanent non-unwinding fixed-home callbacks; prepare/finish use raw I=1,
/// suspend uses I=0. Tasks own their stacks; no callback runs on an IRQ stack.
/// The admitted ABI includes FP/SIMD, not SVE/SME.
pub unsafe fn install(hooks:&'static Hooks) {
    let (control, freq): (u64, u64);
    // SAFETY: authentic EL1 architectural admission, no state change.
    unsafe {
        core::arch::asm!("mrs {}, cpacr_el1", out(reg) control, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mrs {}, cntfrq_el0", out(reg) freq, options(nomem, nostack, preserves_flags));
    }
    assert_eq!(control & ((3<<16)|(3<<24)),0,"extended vector context is not admitted");
    assert_eq!((control>>20)&3,3,"FP/SIMD required");
    if let Err(prev) = CNTFRQ_BOOT.compare_exchange(0, freq, Ordering::AcqRel, Ordering::Acquire) {
        if prev != freq {
            MIGRATION_ADMITTED.store(false, Ordering::Release);
        }
    }
    let pointer=core::ptr::from_ref(hooks).cast_mut();
    if let Err(previous)=ALUMINOS_PREEMPT_HOOKS.compare_exchange(core::ptr::null_mut(),pointer,Ordering::Release,Ordering::Acquire) {
        assert_eq!(previous,pointer,"preemption callbacks changed");
    }
}
core::arch::global_asm!(r#"
.text
// Called with x0..x5 and x30 saved in the IRQ's 64-byte entry frame.
// Only integer registers and system return state are touched here.
.global aluminos_preempt_redirect_arm
.type aluminos_preempt_redirect_arm,%function
aluminos_preempt_redirect_arm:
    adrp x0,ALUMINOS_PREEMPT_HOOKS
    add x0,x0,:lo12:ALUMINOS_PREEMPT_HOOKS
    ldar x0,[x0]
    cbz x0,9f
    mrs x3,spsr_el1
    tbnz x3,#7,9f
    and x4,x3,#15
    cmp x4,#4
    b.eq 1f
    cmp x4,#5
    b.ne 9f
    add x1,sp,#64
    adr x5,aluminos_preempt_tail_el1h
    b 2f
1:  mrs x1,sp_el0
    adr x5,aluminos_preempt_tail_arm
2:  sub x1,x1,#256
    mrs x2,elr_el1
    stp x2,x3,[x1]
    cmp x4,#4
    b.ne 3f
    msr sp_el0,x1
3:  msr elr_el1,x5
    orr x3,x3,#128
    msr spsr_el1,x3
9:  ret
.size aluminos_preempt_redirect_arm,.-aluminos_preempt_redirect_arm

.type aluminos_preempt_tail_el1h,%function
aluminos_preempt_tail_el1h:
    // The IRQ epilogue restored the original SP_EL1 before ERET.
    sub sp,sp,#256
aluminos_preempt_tail_arm:
    sub sp,sp,#784
    stp x0,x1,[sp,#0]
    stp x2,x3,[sp,#16]
    stp x4,x5,[sp,#32]
    stp x6,x7,[sp,#48]
    stp x8,x9,[sp,#64]
    stp x10,x11,[sp,#80]
    stp x12,x13,[sp,#96]
    stp x14,x15,[sp,#112]
    stp x16,x17,[sp,#128]
    stp x18,x19,[sp,#144]
    stp x20,x21,[sp,#160]
    stp x22,x23,[sp,#176]
    stp x24,x25,[sp,#192]
    stp x26,x27,[sp,#208]
    stp x28,x29,[sp,#224]
    str x30,[sp,#240]
    stp q0,q1,[sp,#256]
    stp q2,q3,[sp,#288]
    stp q4,q5,[sp,#320]
    stp q6,q7,[sp,#352]
    stp q8,q9,[sp,#384]
    stp q10,q11,[sp,#416]
    stp q12,q13,[sp,#448]
    stp q14,q15,[sp,#480]
    stp q16,q17,[sp,#512]
    stp q18,q19,[sp,#544]
    stp q20,q21,[sp,#576]
    stp q22,q23,[sp,#608]
    stp q24,q25,[sp,#640]
    stp q26,q27,[sp,#672]
    stp q28,q29,[sp,#704]
    stp q30,q31,[sp,#736]
    mrs x0,fpcr
    mrs x1,fpsr
    add x2,sp,#768
    stp x0,x1,[x2]
    msr fpcr,xzr
    msr fpsr,xzr
    adrp x19,ALUMINOS_PREEMPT_HOOKS
    add x19,x19,:lo12:ALUMINOS_PREEMPT_HOOKS
    ldar x19,[x19]
2:  ldr x0,[x19]
    blr x0
    cbz w0,1f
    msr daifclr,#2
    ldr x0,[x19,#8]
    blr x0
    msr daifset,#2
    ldr x0,[x19,#16]
    blr x0
    cbnz w0,2b
1:  add x2,sp,#768
    ldp x0,x1,[x2]
    msr fpcr,x0
    msr fpsr,x1
    add x2,sp,#784
    ldp x0,x1,[x2]
    msr elr_el1,x0
    // Align SPSR_EL1.M[0] (EL1t vs EL1h) to the executing CPU's current SPSel:
    // CPU0 runs foreground in EL1h (SP_EL1) while APs run in EL1t (SP_EL0), so
    // a preempted task migrated between CPU0 and an AP must return into the
    // destination CPU's stack mode rather than the source CPU's.
    mrs x3,spsel
    bfi x1,x3,#0,#1
    msr spsr_el1,x1
    ldp q30,q31,[sp,#736]
    ldp q28,q29,[sp,#704]
    ldp q26,q27,[sp,#672]
    ldp q24,q25,[sp,#640]
    ldp q22,q23,[sp,#608]
    ldp q20,q21,[sp,#576]
    ldp q18,q19,[sp,#544]
    ldp q16,q17,[sp,#512]
    ldp q14,q15,[sp,#480]
    ldp q12,q13,[sp,#448]
    ldp q10,q11,[sp,#416]
    ldp q8,q9,[sp,#384]
    ldp q6,q7,[sp,#352]
    ldp q4,q5,[sp,#320]
    ldp q2,q3,[sp,#288]
    ldp q0,q1,[sp,#256]
    ldp x0,x1,[sp,#0]
    ldp x2,x3,[sp,#16]
    ldp x4,x5,[sp,#32]
    ldp x6,x7,[sp,#48]
    ldp x8,x9,[sp,#64]
    ldp x10,x11,[sp,#80]
    ldp x12,x13,[sp,#96]
    ldp x14,x15,[sp,#112]
    ldp x16,x17,[sp,#128]
    ldp x18,x19,[sp,#144]
    ldp x20,x21,[sp,#160]
    ldp x22,x23,[sp,#176]
    ldp x24,x25,[sp,#192]
    ldp x26,x27,[sp,#208]
    ldp x28,x29,[sp,#224]
    ldr x30,[sp,#240]
    add sp,sp,#1040
    eret
.size aluminos_preempt_tail_el1h,.-aluminos_preempt_tail_el1h
"#);
