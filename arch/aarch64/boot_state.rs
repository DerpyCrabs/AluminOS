//! Read-only inherited paging inputs; not a supported-state validator.
use core::arch::asm;
use core::fmt::{self, Write};

pub struct Captured {
    sp: u64,
    current_el: u64,
    tcr: u64,
    sctlr: u64,
    mair: u64,
    ttbr0: u64,
    ttbr1: u64,
    mmfr0: u64,
}

/// Called on the bootstrap CPU before board console mapping changes.
/// SP is sampled inside this function, not at entry and not a stack extent.
pub fn capture() -> Captured {
    let (sp, current_el, tcr, sctlr, mair, ttbr0, ttbr1, mmfr0);
    // SAFETY: _start admits only EL1. These reads require no memory access,
    // mutate no system register, and preserve flags and the stack pointer.
    // Omit `nomem` so the compiler cannot move memory effects across capture.
    unsafe {
        asm!(
            "mov {sp}, sp", "mrs {el}, CurrentEL", "mrs {tcr}, tcr_el1",
            "mrs {sctlr}, sctlr_el1", "mrs {mair}, mair_el1",
            "mrs {ttbr0}, ttbr0_el1", "mrs {ttbr1}, ttbr1_el1",
            "mrs {mmfr0}, id_aa64mmfr0_el1",
            sp = out(reg) sp, el = out(reg) current_el, tcr = out(reg) tcr,
            sctlr = out(reg) sctlr, mair = out(reg) mair,
            ttbr0 = out(reg) ttbr0, ttbr1 = out(reg) ttbr1, mmfr0 = out(reg) mmfr0,
            options(nostack, preserves_flags),
        );
    }
    Captured {
        sp,
        current_el,
        tcr,
        sctlr,
        mair,
        ttbr0,
        ttbr1,
        mmfr0,
    }
}

impl Captured {
    pub fn report(&self, out: &mut impl Write) -> fmt::Result {
        writeln!(
            out,
            "AluminOS: BOOT-STATE v1 arch=aarch64 phase=before-console"
        )?;
        writeln!(
            out,
            "  sp-sample={:#018x} extent=unknown CurrentEL={:#x}",
            self.sp, self.current_el
        )?;
        writeln!(
            out,
            "  TCR_EL1={:#018x} SCTLR_EL1={:#018x}",
            self.tcr, self.sctlr
        )?;
        writeln!(
            out,
            "  MAIR_EL1={:#018x} ID_AA64MMFR0_EL1={:#018x}",
            self.mair, self.mmfr0
        )?;
        writeln!(
            out,
            "  TTBR0_EL1={:#018x} TTBR1_EL1={:#018x}",
            self.ttbr0, self.ttbr1
        )?;
        writeln!(out, "AluminOS: BOOT-STATE end support=unvalidated")
    }
}
