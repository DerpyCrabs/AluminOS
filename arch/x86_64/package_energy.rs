//! Read-only package RAPL sampling. The energy counter wraps at 32 bits.
//! MSR availability is model-specific and independent of CPUID thermal flags.
use core::arch::x86_64::__cpuid;
use super::interrupt::read_msr;

pub(crate) fn sample() -> Option<(u32, u8)> {
    sample_with_temp().map(|(energy, units, _, _, _, _, _, _, _, _)| (energy, units))
}

pub(crate) fn package_temp_c() -> Option<u32> {
    sample_with_temp().and_then(|(_, _, temp, _, _, _, _, _, _, _)| temp)
}

static MSR_AUDIT_CACHE: spin::Once<(u64, u64, u64, u64, u64, u64, u64)> = spin::Once::new();

pub(crate) fn cached_msr_audit() -> Option<(u64, u64, u64, u64, u64, u64, u64)> {
    MSR_AUDIT_CACHE.get().copied()
}

pub(crate) fn diag_sample() -> Option<(u32, u8, Option<u32>, u32)> {
    sample_with_temp().map(|(energy, units, temp, limit, _, _, _, _, _, _)| (energy, units, temp, limit))
}

pub(crate) fn diag_domains() -> Option<(u32, u32, u32, u8, u64, u64, u64)> {
    sample_with_temp().map(|(_, units, _, _, pp0, pp1, psys, pc2, pc6, tsc)| (pp0, pp1, psys, units, pc2, pc6, tsc))
}

fn sample_with_temp() -> Option<(u32, u8, Option<u32>, u32, u32, u32, u32, u64, u64, u64)> {
    let vendor = __cpuid(0);
    if vendor.eax < 6 || (vendor.ebx, vendor.edx, vendor.ecx) !=
        (u32::from_le_bytes(*b"Genu"), u32::from_le_bytes(*b"ineI"), u32::from_le_bytes(*b"ntel")) {
        return None;
    }
    let cpu = __cpuid(1);
    // Guests may expose the host CPUID model while filtering package MSRs.
    // Arrow Lake-H uses the Intel core package units and energy-status MSRs.
    if cpu.ecx & (1 << 31) != 0 || cpu.edx & (1 << 5) == 0 || cpu.eax & 0x0fff_0ff0 != 0x000c_0650 {
        return None;
    }
    let has_pkg_therm = __cpuid(6).eax & (1 << 6) != 0;
    static MSR_AUDITED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let do_audit = !MSR_AUDITED.swap(true, core::sync::atomic::Ordering::AcqRel);
    // SAFETY: CPL0, native Arrow Lake-H; these are read-only measurements.
    let (units, energy, pp0, pp1, psys, pc2, pc6, tsc, temp, perf_limit, audit) = unsafe {
        let units = read_msr(0x606);
        let energy = read_msr(0x611);
        let pp0 = read_msr(0x639) as u32;
        let pp1 = read_msr(0x641) as u32;
        let psys = read_msr(0x64d) as u32;
        let pc2 = read_msr(0x60d);
        let pc6 = read_msr(0x3f9);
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
        (units, energy, pp0, pp1, psys, pc2, pc6, tsc, temp, perf_limit, audit)
    };
    if let Some(vals) = audit {
        let (misc, pref, pwr, pat, pl, psys, hwp_req) = vals;
        MSR_AUDIT_CACHE.call_once(|| vals);
        crate::boot_console::try_journal_line(format_args!(
            "AluminOS: MSR-AUDIT misc={misc:#x} pref={pref:#x} pwr={pwr:#x} pat={pat:#x} pl={pl:#x} psys={psys:#x} hwp_req={hwp_req:#x}"
        ));
    }
    Some((energy as u32, ((units >> 8) & 0x1f) as u8, temp, perf_limit, pp0, pp1, psys, pc2, pc6, tsc))
}
