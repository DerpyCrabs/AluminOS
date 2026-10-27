//! RDRAND-backed bytes under the trusted CPU / nondeterministic VMM contract.
//! CPUID and carry establish availability, not the honesty of that source.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The executing CPU does not advertise RDRAND.
    Unsupported,
    /// A word exhausted its bounded RDRAND attempts.
    Unavailable,
}

const ATTEMPTS_PER_WORD: usize = 10;

/// Fill every byte from RDRAND, or clear the entire output and return an error.
/// An empty request succeeds without probing or sampling. No fallback exists.
/// Callers must propagate failure; cleared bytes are not usable random output.
#[cfg(target_arch = "x86_64")]
pub fn fill(output: &mut [u8]) -> Result<(), Error> {
    use core::arch::x86_64::__cpuid;

    if output.is_empty() {
        return Ok(());
    }
    // As in boot_state.rs, CPUID is available in x86-64 and the intrinsic is safe.
    let supported = __cpuid(0).eax >= 1 && __cpuid(1).ecx & (1 << 30) != 0;
    collect(output, supported, || {
        let word: u64;
        let carry: u8;
        // SAFETY: collect invokes this closure only after the CPUID gate above.
        // RDRAND accesses no memory or stack. SETC captures its success flag in
        // the same asm block; neither purity nor flag preservation is claimed.
        unsafe {
            core::arch::asm!(
                "rdrand {word}",
                "setc {carry}",
                word = out(reg) word,
                carry = out(reg_byte) carry,
                options(nomem, nostack),
            );
        }
        (carry != 0).then_some(word)
    })
}

fn collect(
    output: &mut [u8],
    supported: bool,
    mut sample: impl FnMut() -> Option<u64>,
) -> Result<(), Error> {
    if output.is_empty() {
        return Ok(());
    }
    if !supported {
        output.fill(0);
        return Err(Error::Unsupported);
    }
    for chunk in output.chunks_mut(8) {
        let mut accepted = None;
        for _ in 0..ATTEMPTS_PER_WORD {
            if let Some(word) = sample() {
                accepted = Some(word);
                break;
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
#[path = "../../tests/architecture/src/entropy_tests.rs"]
mod tests;
