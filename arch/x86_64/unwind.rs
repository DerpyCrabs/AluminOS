//! Minimal FP control-state prerequisite for the native DWARF unwinder.
use core::arch::asm;

/// # Safety
/// Sole bootstrap CPU, interrupts masked, owned mappings active, no live FP
/// owner. This initializes hardware state, not permission for component SIMD.
pub unsafe fn init() {
    let mut control: u64;
    let mxcsr: u32 = 0x1f80;
    // SAFETY: caller grants exclusive privileged CPU-state ownership. MXCSR
    // points to a live aligned u32; no global SSE target feature is enabled.
    unsafe {
        asm!("mov {}, cr0", out(reg) control, options(nomem, nostack));
        control &= !((1 << 2) | (1 << 3)); // EM, TS
        asm!("mov cr0, {}", in(reg) control, options(nomem, nostack));
        asm!("mov {}, cr4", out(reg) control, options(nomem, nostack));
        control |= 1 << 9; // OSFXSR
        asm!("mov cr4, {}", in(reg) control, options(nomem, nostack));
        asm!("fninit", "ldmxcsr [{}]", in(reg) &mxcsr, options(nostack));
    }
}
