//! Direct Unix wall time from the trusted KVM SMCCC PTP service.
//! Discovery proves protocol availability, not host clock accuracy or honesty.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    Unavailable,
    InvalidTime,
}

const VERSION: u64 = 0x8000_0000;
const UID: u64 = 0x8600_ff01;
const FEATURES: u64 = 0x8600_0000;
const PTP: u64 = 0x8600_0001;
const VIRTUAL_COUNTER: u64 = 0;
// UUID 28b46fb6-2ec5-11e9-a9ca-4b564d003a74, packed per smccc_res_to_uuid.
const KVM_UID: [u32; 4] = [0xb66f_b428, 0xe911_c52e, 0x564b_caa9, 0x743a_004d];

/// Fetch a fresh host real-time sample in nanoseconds since the Unix epoch.
/// Requires EL1 and the trusted QEMU virt/KVM HVC conduit (secure=off,
/// virtualization=off). HVC may trap outside that platform contract. No counter
/// origin, cached anchor, RTC or deterministic fallback is assumed.
#[cfg(target_arch = "aarch64")]
pub fn unix_nanos() -> Result<u64, Error> {
    sample(hvc)
}

#[cfg(target_arch = "aarch64")]
fn hvc(function: u64, argument: u64) -> [u64; 4] {
    let mut x0 = function;
    let mut x1 = argument;
    let x2: u64;
    let x3: u64;
    // SAFETY: the EL1 KVM HVC conduit is a platform prerequisite. These SMCCC
    // calls pass only integers, no pointers, and return x0..x3. Zero unused
    // argument registers and conservatively clobber the C caller-saved set,
    // including x4..x17 and SIMD. No memory/flag preservation or purity is
    // asserted. SMCCC preserves callee-saved registers and SP.
    unsafe {
        core::arch::asm!(
            "hvc #0",
            inout("x0") x0,
            inout("x1") x1,
            inout("x2") 0_u64 => x2,
            inout("x3") 0_u64 => x3,
            inout("x4") 0_u64 => _,
            inout("x5") 0_u64 => _,
            inout("x6") 0_u64 => _,
            inout("x7") 0_u64 => _,
            clobber_abi("C"),
            options(nostack),
        );
    }
    [x0, x1, x2, x3]
}

fn sample(mut call: impl FnMut(u64, u64) -> [u64; 4]) -> Result<u64, Error> {
    // All calls here use SMC32: upper register halves are unspecified.
    let version = call(VERSION, 0)[0] as u32;
    if version >> 16 != 1 || version & 0xffff < 1 {
        return Err(Error::Unsupported);
    }
    if call(UID, 0).map(|r| r as u32) != KVM_UID {
        return Err(Error::Unsupported);
    }
    let features = call(FEATURES, 0)[0] as u32;
    // Fail closed on negative SMCCC errors (including NOT_SUPPORTED), rather
    // than interpreting all-ones error words as a successful feature bitmap.
    if (features as i32) < 0 || features & (1 << 1) == 0 {
        return Err(Error::Unsupported);
    }
    decode(call(PTP, VIRTUAL_COUNTER))
}

fn decode(registers: [u64; 4]) -> Result<u64, Error> {
    let high = registers[0] as u32;
    if high == u32::MAX {
        return Err(Error::Unavailable);
    }
    // Linux KVM encodes nonnegative signed ktime_t real nanoseconds. The top
    // bit cannot be set in a valid sample; negative values also carry errors.
    if high & 0x8000_0000 != 0 {
        return Err(Error::InvalidTime);
    }
    // x2/x3 contain the selected counter snapshot, NOT seconds or nanoseconds.
    // This API returns the fresh real-time sample and needs no counter math.
    Ok((u64::from(high) << 32) | u64::from(registers[1] as u32))
}

#[cfg(test)]
#[path = "../../tests/arm-wall-clock/protocol.rs"]
mod tests;

/// ARM PrimeCell PL031. Authenticate the peripheral and PrimeCell IDs
/// before accepting the UTC seconds in RTCDR. PID2 contains a revision nibble.
pub fn pl031_seconds(mut read: impl FnMut(usize) -> Option<u32>) -> Option<u64> {
    for (offset, expected, mask) in [
        (0xfe0, 0x31, 0xff), (0xfe4, 0x10, 0xff), (0xfe8, 0x04, 0x0f),
        (0xfec, 0x00, 0xff), (0xff0, 0x0d, 0xff), (0xff4, 0xf0, 0xff),
        (0xff8, 0x05, 0xff), (0xffc, 0xb1, 0xff),
    ] {
        if read(offset)? & mask != expected { return None; }
    }
    let seconds = read(0)?;
    (seconds != 0).then_some(u64::from(seconds))
}
