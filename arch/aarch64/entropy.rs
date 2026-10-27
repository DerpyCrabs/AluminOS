//! KVM SMCCC TRNG bytes under the trusted host entropy / HVC conduit contract.
//! Discovery establishes availability, not the honesty of the hypervisor source.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The executing hypervisor does not expose compatible TRNG calls.
    Unsupported,
    /// The service failed or exhausted the bounded NO_ENTROPY retries.
    Unavailable,
}

const VERSION: u64 = 0x8400_0050;
const FEATURES: u64 = 0x8400_0051;
const RND64: u64 = 0xc400_0053;
const NO_ENTROPY: u64 = (-3_i64) as u64;
const ATTEMPTS_PER_WORD: usize = 10;

/// Fill from the real SMCCC TRNG service, or clear the entire output on error.
/// Empty requests do not probe. No RNDR, PRNG or deterministic fallback exists.
/// Requires EL1 with an HVC conduit to a compatible trusted hypervisor; this is
/// the QEMU virt/KVM secure=off, virtualization=off platform contract. It is not
/// a portable firmware probe: on a platform without that conduit HVC can trap.
#[cfg(target_arch = "aarch64")]
pub fn fill(output: &mut [u8]) -> Result<(), Error> {
    collect(output, hvc)
}

#[cfg(target_arch = "aarch64")]
fn hvc(function: u64, argument: u64) -> [u64; 4] {
    let mut x0 = function;
    let mut x1 = argument;
    let x2: u64;
    let x3: u64;
    // SAFETY: the EL1 KVM HVC conduit is a platform prerequisite. SMCCC TRNG
    // takes integer arguments, no pointers, and returns x0..x3. Explicit input
    // zeroes unused argument registers. Conservatively declare the entire C
    // caller-clobbered register set, including x4..x17 and SIMD registers; no
    // purity, memory or condition-flag preservation is assumed. Callee-saved
    // registers/SP follow SMCCC and the trusted hypervisor contract.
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

fn collect(output: &mut [u8], mut call: impl FnMut(u64, u64) -> [u64; 4]) -> Result<(), Error> {
    if output.is_empty() {
        return Ok(());
    }
    // VERSION/FEATURES are SMC32: only the low 32 return bits are defined.
    let version = call(VERSION, 0)[0] as u32;
    if version >> 16 != 1 {
        output.fill(0);
        return Err(Error::Unsupported);
    }
    for feature in [VERSION, FEATURES, RND64] {
        if call(FEATURES, feature)[0] as u32 != 0 {
            output.fill(0);
            return Err(Error::Unsupported);
        }
    }
    for chunk in output.chunks_mut(8) {
        let mut accepted = None;
        for _ in 0..ATTEMPTS_PER_WORD {
            let result = call(RND64, 64);
            match result[0] {
                0 => {
                    // For a 64-bit request TRNG places the random word in x3.
                    accepted = Some(result[3]);
                    break;
                }
                NO_ENTROPY => continue,
                _ => break,
            }
        }
        let Some(word) = accepted else {
            output.fill(0);
            return Err(Error::Unavailable);
        };
        chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/arm-entropy/protocol.rs"]
mod tests;
