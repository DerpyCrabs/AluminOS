//! Read-only inherited paging inputs; not a supported-state validator.
use core::arch::{
    asm,
    x86_64::{__cpuid, CpuidResult},
};
use core::fmt::{self, Write};

// A finite summary, with explicit truncation instead of silently treating it as
// a complete effective-memory-type map. No variable MTRR beyond this is read.
const VARIABLE_LIMIT: usize = 16;
const FIXED_MSRS: [u32; 11] = [
    0x250, 0x258, 0x259, 0x268, 0x269, 0x26a, 0x26b, 0x26c, 0x26d, 0x26e, 0x26f,
];

pub struct Captured {
    sp: u64,
    cr0: u64,
    cr3: u64,
    cr4: u64,
    basic_max: u32,
    extended_max: u32,
    features: u32,
    extended_features: u32,
    pa_bits: Option<u8>,
    efer: Option<u64>,
    pat: Option<u64>,
    mtrr: Option<Mtrr>,
}

struct Mtrr {
    cap: u64,
    default_type: u64,
    variable: [(u64, u64); VARIABLE_LIMIT],
    captured: usize,
    fixed: Option<[u64; 11]>,
}

fn cpuid(leaf: u32) -> CpuidResult {
    // CPUID exists in the x86-64 execution mode required by _start; the intrinsic is safe.
    __cpuid(leaf)
}

// Private: callers below gate each known MSR on its architectural CPUID feature
// and bound variable/fixed MTRR indices by the reported MTRRCAP capabilities.
fn read_known_msr(msr: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: bootstrap runs at CPL0; only the supported, read-only accesses
    // described above reach here. RDMSR changes no MSR, flags, or memory.
    unsafe {
        asm!("rdmsr", in("ecx") msr, out("eax") low, out("edx") high,
            options(nostack, preserves_flags));
    }
    u64::from(low) | (u64::from(high) << 32)
}

/// Called before board console changes. SP is sampled here, not at _start.
pub fn capture() -> Captured {
    let (sp, cr0, cr3, cr4);
    // SAFETY: bootstrap CPL0 permits control-register reads. No root or control
    // register is written; no memory is dereferenced and RSP remains unchanged.
    // Keep a compiler memory barrier by omitting `nomem`.
    unsafe {
        asm!("mov {sp}, rsp", "mov {cr0}, cr0", "mov {cr3}, cr3", "mov {cr4}, cr4",
            sp = out(reg) sp, cr0 = out(reg) cr0, cr3 = out(reg) cr3, cr4 = out(reg) cr4,
            options(nostack, preserves_flags));
    }
    let basic_max = cpuid(0).eax;
    let extended_max = cpuid(0x8000_0000).eax;
    let features = if basic_max >= 1 { cpuid(1).edx } else { 0 };
    let extended_features = if extended_max >= 0x8000_0001 {
        cpuid(0x8000_0001).edx
    } else {
        0
    };
    let pa_bits = (extended_max >= 0x8000_0008).then(|| cpuid(0x8000_0008).eax as u8);
    let msr = features & (1 << 5) != 0;
    let efer = (msr && extended_features & (1 << 29) != 0).then(|| read_known_msr(0xc000_0080));
    let pat = (msr && features & (1 << 16) != 0).then(|| read_known_msr(0x277));
    let mtrr = (msr && features & (1 << 12) != 0).then(|| {
        let cap = read_known_msr(0xfe);
        let default_type = read_known_msr(0x2ff);
        let captured = (cap as u8 as usize).min(VARIABLE_LIMIT);
        let mut variable = [(0, 0); VARIABLE_LIMIT];
        for (i, pair) in variable.iter_mut().take(captured).enumerate() {
            *pair = (
                read_known_msr(0x200 + 2 * i as u32),
                read_known_msr(0x201 + 2 * i as u32),
            );
        }
        let fixed = (cap & (1 << 8) != 0).then(|| FIXED_MSRS.map(read_known_msr));
        Mtrr {
            cap,
            default_type,
            variable,
            captured,
            fixed,
        }
    });
    Captured {
        sp,
        cr0,
        cr3,
        cr4,
        basic_max,
        extended_max,
        features,
        extended_features,
        pa_bits,
        efer,
        pat,
        mtrr,
    }
}

fn optional(out: &mut impl Write, name: &str, value: Option<u64>) -> fmt::Result {
    match value {
        Some(value) => writeln!(out, "  {name}={value:#018x}"),
        None => writeln!(out, "  {name}=unavailable"),
    }
}

impl Captured {
    pub fn report(&self, out: &mut impl Write) -> fmt::Result {
        writeln!(
            out,
            "AluminOS: BOOT-STATE v1 arch=x86_64 phase=before-console"
        )?;
        writeln!(out, "  sp-sample={:#018x} extent=unknown", self.sp)?;
        writeln!(
            out,
            "  CR0={:#018x} CR3={:#018x} CR4={:#018x}",
            self.cr0, self.cr3, self.cr4
        )?;
        writeln!(
            out,
            "  CPUID basic-max={:#x} extended-max={:#x} leaf1-edx={:#x} extended1-edx={:#x} pa-bits={:?} nx={} pat={}",
            self.basic_max,
            self.extended_max,
            self.features,
            self.extended_features,
            self.pa_bits,
            self.extended_features & (1 << 20) != 0,
            self.features & (1 << 16) != 0
        )?;
        optional(out, "EFER", self.efer)?;
        optional(out, "PAT", self.pat)?;
        if let Some(mtrr) = &self.mtrr {
            writeln!(
                out,
                "  MTRR cap={:#x} default={:#018x} variable-total={} captured={} truncated={}",
                mtrr.cap,
                mtrr.default_type,
                mtrr.cap as u8,
                mtrr.captured,
                mtrr.cap as u8 as usize > mtrr.captured
            )?;
            for (i, (base, mask)) in mtrr.variable.iter().take(mtrr.captured).enumerate() {
                writeln!(
                    out,
                    "  MTRR variable[{i}] base={base:#018x} mask={mask:#018x}"
                )?;
            }
            if let Some(fixed) = mtrr.fixed {
                for (msr, value) in FIXED_MSRS.iter().zip(fixed) {
                    writeln!(out, "  MTRR fixed-msr={msr:#x} value={value:#018x}")?;
                }
            }
        } else {
            writeln!(out, "  MTRR unavailable")?;
        }
        writeln!(out, "AluminOS: BOOT-STATE end support=unvalidated")
    }
}
