//! AAPCS64 cooperative EL1 context (base PCS, not SVE/SME PCS).
#[repr(C, align(16))]
#[derive(Default)]
pub struct Context {
    pub registers: [u64; 14], // x19..x30, sp, TPIDR_EL1
    pub fp: [u64; 8],         // ABI-preserved low halves of v8..v15
    pub fpcr: u64,
    pub fpsr: u64,
    pub tpidr_el0: u64,
}
const _: () = assert!(core::mem::offset_of!(Context, tpidr_el0) == 192);
impl Context {
    /// # Safety
    /// Stack and TLS are exclusively owned and retained through final switch.
    /// Entry never unwinds. EL1 FP/SIMD access must already be enabled.
    pub unsafe fn initialize(
        bottom: usize,
        top: usize,
        tls: usize,
        entry: extern "C" fn(usize) -> !,
        argument: usize,
    ) -> Self {
        assert!(top.checked_sub(bottom).is_some_and(|n| n >= 4096));
        let mut result = Self::default();
        result.registers[0] = argument as u64;
        result.registers[1] = entry as *const () as u64;
        result.registers[11] = aluminos_thread_start_arm as *const () as u64;
        result.registers[12] = (top & !15) as u64;
        result.registers[13] = tls as u64;
        result
    }
}
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    r#"
.text
.global aluminos_context_switch_arm
.type aluminos_context_switch_arm,%function
aluminos_context_switch_arm:
    stp x19, x20, [x0, #0]
    stp x21, x22, [x0, #16]
    stp x23, x24, [x0, #32]
    stp x25, x26, [x0, #48]
    stp x27, x28, [x0, #64]
    stp x29, x30, [x0, #80]
    mov x2, sp
    mrs x3, tpidr_el1
    stp x2, x3, [x0, #96]
    stp d8, d9, [x0, #112]
    stp d10, d11, [x0, #128]
    stp d12, d13, [x0, #144]
    stp d14, d15, [x0, #160]
    mrs x2, fpcr
    mrs x3, fpsr
    stp x2, x3, [x0, #176]
    mrs x2, tpidr_el0
    str x2, [x0, #192]
    ldp x19, x20, [x1, #0]
    ldp x21, x22, [x1, #16]
    ldp x23, x24, [x1, #32]
    ldp x25, x26, [x1, #48]
    ldp x27, x28, [x1, #64]
    ldp x29, x30, [x1, #80]
    ldp x2, x3, [x1, #96]
    mov sp, x2
    msr tpidr_el1, x3
    ldp d8, d9, [x1, #112]
    ldp d10, d11, [x1, #128]
    ldp d12, d13, [x1, #144]
    ldp d14, d15, [x1, #160]
    ldp x2, x3, [x1, #176]
    msr fpcr, x2
    msr fpsr, x3
    ldr x2, [x1, #192]
    msr tpidr_el0, x2
    isb
    ret
.size aluminos_context_switch_arm, .-aluminos_context_switch_arm
.global aluminos_thread_start_arm
.type aluminos_thread_start_arm,%function
aluminos_thread_start_arm:
    mov x0, x19
    blr x20
    brk #0
.size aluminos_thread_start_arm, .-aluminos_thread_start_arm
"#
);
unsafe extern "C" {
    fn aluminos_thread_start_arm();
    /// # Safety
    /// Live disjoint contexts on their fixed home CPU, local IRQs masked; outgoing is current,
    /// incoming initialized or previously saved. No mutable borrows span switch.
    #[link_name = "aluminos_context_switch_arm"]
    pub fn switch(outgoing: *mut Context, incoming: *const Context);
}

/// Install the raw architectural TP (personality converts its TCB first).
/// # Safety
/// Same foreground CPU; backing is valid and retained for the current thread,
/// no live code relies on the previous TLS, and no interrupt uses component TLS.
#[cfg(target_arch = "aarch64")]
pub unsafe fn install_thread_pointer(pointer: usize) {
    unsafe {
        core::arch::asm!("msr tpidr_el1, {tp}", tp = in(reg) pointer, options(nostack));
    }
}

/// Current raw hardware TP. This value is not the upstream libc TCB address.
/// # Safety
/// Nontrapping EL1 on the current CPU, with the platform TPIDR_EL1 contract.
#[cfg(target_arch = "aarch64")]
pub unsafe fn thread_pointer() -> usize {
    let pointer;
    // SAFETY: caller establishes EL1 register access; read only.
    unsafe { core::arch::asm!("mrs {}, tpidr_el1", out(reg) pointer, options(nostack, preserves_flags)); }
    pointer
}

/// ABI-preserved FP control/status, separate from the saved callee registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls { pub fpcr: u64, pub fpsr: u64 }
#[cfg(target_arch = "aarch64")]
impl Controls {
    /// Distinct rounding modes for the cooperative context-switch diagnostic.
    pub const fn diagnostic_pair() -> [Self; 2] {
        [Self { fpcr: 1 << 22, fpsr: 0 }, Self { fpcr: 2 << 22, fpsr: 0 }]
    }
    /// # Safety
    /// EL1 FP/SIMD access has been enabled and no higher-level trap intercepts it.
    pub unsafe fn read() -> Self {
        let (fpcr, fpsr);
        unsafe { core::arch::asm!("mrs {}, fpcr", "mrs {}, fpsr",
            out(reg) fpcr, out(reg) fpsr, options(nostack, preserves_flags)); }
        Self { fpcr, fpsr }
    }
    /// # Safety
    /// FP/SIMD enabled; values are valid for this CPU and the caller accepts the
    /// resulting rounding, exception and status state for subsequent execution.
    pub unsafe fn install(self) {
        unsafe { core::arch::asm!("msr fpcr, {}", "msr fpsr, {}",
            in(reg) self.fpcr, in(reg) self.fpsr, options(nostack, preserves_flags)); }
    }
}

/// Numeric observation only; does not authenticate a stack owner or its bounds.
#[inline(always)]
pub fn stack_pointer() -> usize {
    let pointer;
    // SAFETY: read-only SP observation without memory access or flags changes.
    unsafe { core::arch::asm!("mov {}, sp", out(reg) pointer, options(nomem, nostack, preserves_flags)); }
    pointer
}
