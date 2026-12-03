//! Read-only package RAPL sampling. The energy counter wraps at 32 bits.
//! MSR availability is model-specific and independent of CPUID thermal flags.
use core::arch::x86_64::__cpuid;
use super::interrupt::read_msr;

pub(crate) fn sample() -> Option<(u32, u8)> {
    sample_with_temp().map(|(energy, units, _)| (energy, units))
}

pub(crate) fn package_temp_c() -> Option<u32> {
    sample_with_temp().and_then(|(_, _, temp)| temp)
}

fn sample_with_temp() -> Option<(u32, u8, Option<u32>)> {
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
    // SAFETY: CPL0, native Arrow Lake-H; these are read-only measurements.
    let (units, energy, temp) = unsafe {
        let units = read_msr(0x606);
        let energy = read_msr(0x611);
        let temp = if has_pkg_therm {
            let target = ((read_msr(0x1a2) >> 16) & 0xff) as u32;
            let status = read_msr(0x1b1);
            let readout = ((status >> 16) & 0x7f) as u32;
            (target > 0).then(|| target.saturating_sub(readout))
        } else {
            None
        };
        (units, energy, temp)
    };
    Some((energy as u32, ((units >> 8) & 0x1f) as u8, temp))
}
