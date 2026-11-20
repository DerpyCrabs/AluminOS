//! Read-only package RAPL sampling. The energy counter wraps at 32 bits.
//! MSR availability is model-specific and independent of CPUID thermal flags.
use core::arch::x86_64::__cpuid;
use super::interrupt::read_msr;

pub(crate) fn sample() -> Option<(u32, u8)> {
    let vendor = __cpuid(0);
    if vendor.eax < 1 || (vendor.ebx, vendor.edx, vendor.ecx) !=
        (u32::from_le_bytes(*b"Genu"), u32::from_le_bytes(*b"ineI"), u32::from_le_bytes(*b"ntel")) {
        return None;
    }
    let cpu = __cpuid(1);
    // Guests may expose the host CPUID model while filtering package MSRs.
    // Arrow Lake-H uses the Intel core package units and energy-status MSRs.
    if cpu.ecx & (1 << 31) != 0 || cpu.edx & (1 << 5) == 0 || cpu.eax & 0x0fff_0ff0 != 0x000c_0650 {
        return None;
    }
    // SAFETY: CPL0, native Arrow Lake-H; these are read-only measurements.
    let units = unsafe { read_msr(0x606) };
    let energy = unsafe { read_msr(0x611) };
    Some((energy as u32, ((units >> 8) & 0x1f) as u8))
}
