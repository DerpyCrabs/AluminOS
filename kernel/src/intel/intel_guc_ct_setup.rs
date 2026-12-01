//! Initial CTB registration, before any command can use the transport.
//! Intel GuC SELF_CFG / CONTROL_CTB ABI (Linux 7.3.1 reference).
//! The owner retains zero-initialized, coherent backing across every failure;
//! an uncertain response is never permission to free or register it again.
#![forbid(unsafe_code)]

pub const GGTT: u64 = 0x0600_0000;
pub const BYTES: usize = 0x6000;
pub const H2G_DESCRIPTOR: usize = 0;
pub const G2H_DESCRIPTOR: usize = 0x800;
pub const H2G_RING: usize = 0x1000;
pub const G2H_RING: usize = 0x2000;
pub const H2G_BYTES: usize = 0x1000;
pub const G2H_BYTES: usize = 0x4000;

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Layout,
    Request { step: usize, error: E },
    Response { step: usize, observed: u32 },
}

/// Register receive before send, then enable. All addresses are within the
/// supplied dedicated allocation. No rollback request on partial failure:
/// the owner must reset the device before recycling this backing.
pub fn enable<E>(base: u64, bytes: usize,
    mut request: impl FnMut(&[u32]) -> Result<u32, E>) -> Result<(), Error<E>> {
    if base == 0 || base % 4096 != 0 || bytes != BYTES
        || base.checked_add(BYTES as u64).is_none_or(|end| end > 1u64 << 32) {
        return Err(Error::Layout);
    }
    let fields = [
        (0x0906u32, 2u32, base + G2H_DESCRIPTOR as u64),
        (0x0905, 2, base + G2H_RING as u64),
        (0x0907, 1, G2H_BYTES as u64),
        (0x0903, 2, base + H2G_DESCRIPTOR as u64),
        (0x0902, 2, base + H2G_RING as u64),
        (0x0904, 1, H2G_BYTES as u64),
    ];
    for (step, (key, len, value)) in fields.into_iter().enumerate() {
        let words = [0x0508, (key << 16) | len, value as u32, (value >> 32) as u32];
        let observed = request(&words).map_err(|error| Error::Request { step, error })?;
        if observed != 1 { return Err(Error::Response { step, observed }); }
    }
    let observed = request(&[0x4509, 1]).map_err(|error| Error::Request { step: 6, error })?;
    if observed != 0 { return Err(Error::Response { step: 6, observed }); }
    Ok(())
}
