//! Read-only package RAPL and Package C-state sampling. The energy counters wrap at 32 bits.
//! MSR availability is model-specific and independent of CPUID thermal flags.
#[cfg(not(test))]
use core::arch::x86_64::__cpuid;
#[cfg(not(test))]
use super::interrupt::read_msr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackageSample {
    pub(crate) pkg_energy: u32,
    pub(crate) pp0_energy: u32,
    pub(crate) pp1_energy: u32,
    pub(crate) psys_energy: u32,
    pub(crate) energy_unit_exponent: u8,
    pub(crate) temp_c: Option<u32>,
    pub(crate) perf_limit: u32,
    pub(crate) pc2: u64,
    pub(crate) pc6: u64,
    pub(crate) pc8: u64,
    pub(crate) pc10: u64,
    pub(crate) cc6: u64,
    pub(crate) cc7: u64,
    pub(crate) tsc: u64,
}

/// Supported native Intel client SoC CPUID.1.EAX family/model signatures
/// (masked by `0x0fff_0ff0`, ignoring stepping):
/// - `0x000c_0650`: Arrow Lake-H (Family 6, Model 0xC5)
/// - `0x000c_06c0`: Panther Lake (Family 6, Model 0xCC)
pub(crate) const fn is_supported_rapl_model(cpuid1_eax: u32) -> bool {
    matches!(cpuid1_eax & 0x0fff_0ff0, 0x000c_0650 | 0x000c_06c0)
}

#[cfg(not(test))]
pub(crate) fn package_temp_c() -> Option<u32> {
    full_sample().and_then(|s| s.temp_c)
}

#[cfg(not(test))]
static MSR_AUDIT_CACHE: spin::Once<(u64, u64, u64, u64, u64, u64, u64)> = spin::Once::new();

#[cfg(not(test))]
pub(crate) fn cached_msr_audit() -> Option<(u64, u64, u64, u64, u64, u64, u64)> {
    MSR_AUDIT_CACHE.get().copied()
}

#[cfg(not(test))]
pub(crate) fn diag_sample() -> Option<(u32, u8, Option<u32>, u32)> {
    full_sample().map(|s| (s.pkg_energy, s.energy_unit_exponent, s.temp_c, s.perf_limit))
}

#[cfg(not(test))]
pub(crate) fn diag_domains() -> Option<(u32, u32, u32, u8, u64, u64, u64)> {
    full_sample().map(|s| (s.pp0_energy, s.pp1_energy, s.psys_energy, s.energy_unit_exponent, s.pc2, s.pc6, s.tsc))
}

#[cfg(not(test))]
pub(crate) fn full_sample() -> Option<PackageSample> {
    let vendor = __cpuid(0);
    if vendor.eax < 6 || (vendor.ebx, vendor.edx, vendor.ecx) !=
        (u32::from_le_bytes(*b"Genu"), u32::from_le_bytes(*b"ineI"), u32::from_le_bytes(*b"ntel")) {
        return None;
    }
    let cpu = __cpuid(1);
    // Guests may expose the host CPUID model while filtering package MSRs.
    // Arrow Lake-H and Panther Lake use the Intel core package units,
    // RAPL energy-status, and Package C-state residency MSRs.
    if cpu.ecx & (1 << 31) != 0 || cpu.edx & (1 << 5) == 0 || !is_supported_rapl_model(cpu.eax) {
        return None;
    }
    let has_pkg_therm = __cpuid(6).eax & (1 << 6) != 0;
    static MSR_AUDITED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let do_audit = !MSR_AUDITED.swap(true, core::sync::atomic::Ordering::AcqRel);
    // SAFETY: CPL0, native Arrow Lake-H or Panther Lake; read-only telemetry MSRs.
    let (units, energy, pp0, pp1, psys, pc2, pc6, pc8, pc10, cc6, cc7, tsc, temp, perf_limit, audit) = unsafe {
        let units = read_msr(0x606);
        let energy = read_msr(0x611);
        let pp0 = read_msr(0x639) as u32;
        let pp1 = read_msr(0x641) as u32;
        let psys = read_msr(0x64d) as u32;
        let pc2 = read_msr(0x60d);
        let pc6 = read_msr(0x3f9);
        let pc8 = read_msr(0x630);
        let pc10 = read_msr(0x632);
        let cc6 = read_msr(0x3fd);
        let cc7 = read_msr(0x3fe);
        let tsc = core::arch::x86_64::_rdtsc();
        let perf_limit = read_msr(0x64f) as u32;
        let temp = if has_pkg_therm {
            let target = ((read_msr(0x1a2) >> 16) & 0xff) as u32;
            let status = read_msr(0x1b1);
            let readout = ((status >> 16) & 0x7f) as u32;
            (target > 0).then(|| target.saturating_sub(readout))
        } else {
            None
        };
        let audit = do_audit.then(|| {
            (
                read_msr(0x1a0),
                read_msr(0x1a4),
                read_msr(0x1fc),
                read_msr(0x277),
                read_msr(0x610),
                read_msr(0x65c),
                read_msr(0x774),
            )
        });
        (units, energy, pp0, pp1, psys, pc2, pc6, pc8, pc10, cc6, cc7, tsc, temp, perf_limit, audit)
    };
    if let Some(vals) = audit {
        let (misc, pref, pwr, pat, pl, psys, hwp_req) = vals;
        MSR_AUDIT_CACHE.call_once(|| vals);
        crate::boot_console::try_journal_line(format_args!(
            "AluminOS: MSR-AUDIT misc={misc:#x} pref={pref:#x} pwr={pwr:#x} pat={pat:#x} pl={pl:#x} psys={psys:#x} hwp_req={hwp_req:#x}"
        ));
    }
    Some(PackageSample {
        pkg_energy: energy as u32,
        pp0_energy: pp0,
        pp1_energy: pp1,
        psys_energy: psys,
        energy_unit_exponent: ((units >> 8) & 0x1f) as u8,
        temp_c: temp,
        perf_limit,
        pc2,
        pc6,
        pc8,
        pc10,
        cc6,
        cc7,
        tsc,
    })
}
