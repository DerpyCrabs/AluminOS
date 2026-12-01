//! Numeric GIC ITS command fields, buffer geometry and destination validation.
#![forbid(unsafe_code)]
use aluminos_platform::Error;

/// Command constructors encode architectural fields; collection zero only.
pub fn mapd(device: u32, itt: u64, event_bits: u8) -> Result<[u64; 4], Error> {
    if itt & 255 != 0 || itt >> 48 != 0 || !(1..=32).contains(&event_bits) {
        return Err(Error::InvalidResource);
    }
    Ok([
        0x08 | ((device as u64) << 32),
        (event_bits - 1) as u64,
        itt | (1 << 63),
        0,
    ])
}
pub fn mapti(device: u32, event: u32, intid: u32) -> Result<[u64; 4], Error> {
    if !(8192..16384).contains(&intid) {
        return Err(Error::InvalidInterrupt);
    }
    Ok([
        0x0a | ((device as u64) << 32),
        (event as u64) | ((intid as u64) << 32),
        0,
        0,
    ])
}
/// Selected ITS table format: 64 KiB allocations and at most 48-bit backing.
/// Validate every retained buffer before zeroing or publishing hardware pointers.
pub fn its_table_extent_is_valid(base: usize, physical: u64, len: usize) -> bool {
    aluminos_platform::table_extent_is_valid(base, physical, len)
        && base & 65535 == 0
        && physical & 65535 == 0
        && len % 65536 == 0
        && physical
            .checked_add(len as u64)
            .is_some_and(|end| end <= 1 << 48)
}

/// Validate the selected PE independently from the configuring bootstrap PE.
/// Numeric validation only: caller still needs the discovered mapping owner.
pub fn its_target_address(typer: u64, rdtyper: u64, physical: u64, affinity: u64)
    -> Result<u64, Error> {
    if affinity & !0xff00_ffffff != 0 || physical & 65535 != 0 || physical >> 48 != 0 {
        return Err(Error::InvalidResource);
    }
    let packed = (affinity & 0xffffff) | ((affinity >> 8) & 0xff000000);
    if rdtyper >> 32 != packed || rdtyper & 1 == 0 {
        return Err(Error::InvalidResource);
    }
    Ok(if typer & (1 << 19) != 0 { physical }
        else { ((rdtyper >> 8) & 65535) << 16 })
}
