//! Display version 14 C20 MPLLB configuration for 8b/10b DisplayPort.
//! Register images and indirect SRAM layout: Intel's MIT-licensed
//! intel_cx0_phy.c (mtl_c20_dp_tables) and intel_cx0_phy_regs.h.

#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> { Rate, Write(E) }

/// Program lane zero's inactive SRAM context. The caller owns the TC PHY
/// and selects the context only after this and VDR programming succeed.
pub fn stage_dp_pll<E>(rate:u8, active_b:bool, mut write:impl FnMut(u16,u16)->Result<(),E>)
    -> Result<(),Error<E>> {
    let (tx_div, pll) = match rate {
        0x06 => (0x5800, [0x50a8,0x2120,0xcd9a,0xbfc1,0x5ab8,0x4c34,0x2000,1,0x6000,0,0]),
        0x0a => (0x4800, [0x308c,0x2110,0xcc9c,0xbfc1,0x4b9a,0x3f81,0x2000,1,0x5000,0,0]),
        0x14 => (0x4800, [0x108c,0x2108,0xcc9c,0xbfc1,0x4b9a,0x3f81,0x2000,1,0x5000,0,0]),
        0x1e => (0x4800, [0x10d2,0x2108,0x8d98,0xbfc1,0x7166,0x5f42,0x2000,1,0x7800,0,0]),
        _ => return Err(Error::Rate),
    };
    let [tx, common, mpllb] = if active_b { [0xcf2e,0xcdaa,0xcb5a] } else { [0xcf2a,0xcda5,0xcb4e] };
    for (base, words) in [(tx, &[0xbe88,tx_div,0][..]), (common, &[0x0500,5,0,0][..]), (mpllb, &pll[..])] {
        for (i, &word) in words.iter().enumerate() {
            write(base - i as u16, word).map_err(Error::Write)?;
        }
    }
    Ok(())
}

/// Load an 8b/10b clock into a quiescent, owned four-lane Type-C DP PHY.
/// Both PHY lane groups belong to the caller for this entire sequence.
pub(crate) fn program_four_lane_dp<B: super::intel_guc_upload::Bus>(
    bus: &mut super::intel_c10_bus::MessageBus<'_, B>,
    rate: u8,
) -> Result<(), Error<super::intel_c10_bus::Error<B::Fault>>> {
    const SERDES: u16 = 0xd00;
    const WIDTH: u16 = 0xd02;
    let rate_index = match rate {
        0x06 => 0, 0x0a => 1, 0x14 => 2, 0x1e => 3,
        _ => return Err(Error::Rate),
    };
    let context = bus.read(0, SERDES).map_err(Error::Write)? & 1;
    stage_dp_pll(rate, context != 0, |address, word| {
        let [ah, al] = address.to_be_bytes();
        let [dh, dl] = word.to_be_bytes();
        bus.write(0, 0xc03, ah, false)?;
        bus.write(0, 0xc02, al, false)?;
        bus.write(0, 0xc05, dh, false)?;
        bus.write(0, 0xc04, dl, true)
    })?;
    for (register, mask, bits) in [
        (WIDTH, 0x03, 0),
        (SERDES, 0xde, 0x40 | rate_index << 1),
        (SERDES, 1, context ^ 1),
    ] {
        for lane in 0..2 {
            let value = bus.read(lane, register).map_err(Error::Write)?;
            bus.write(lane, register, (value & !mask) | bits, true).map_err(Error::Write)?;
        }
    }
    Ok(())
}

/// Apply the DP 1.4 transmitter preset to both pairs of an owned four-lane PHY.
pub(crate) fn set_four_lane_levels<B: super::intel_guc_upload::Bus>(
    bus: &mut super::intel_c10_bus::MessageBus<'_, B>,
    swing: u8,
    emphasis: u8,
) -> Result<(), super::intel_c10_bus::Error<B::Fault>> {
    // MTL C20 presets indexed by DP voltage swing and pre-emphasis request.
    let (amplitude, post_cursor) = match (swing, emphasis) {
        (0, 0) => (20, 0), (0, 1) => (24, 4), (0, 2) => (30, 9), (0, 3) => (34, 14),
        (1, 0) => (29, 0), (1, 1) => (34, 5), (1, 2) => (38, 10),
        (2, 0) => (36, 0), (2, 1) => (40, 6),
        (3, 0) => (48, 0),
        _ => return Err(super::intel_c10_bus::Error::Address),
    };
    for lane in 0..2 {
        for tx in 0..2 {
            let base = 0xd80 + u16::from(lane ^ tx) * 16;
            for (offset, level) in [(0, 0), (1, amplitude), (2, post_cursor)] {
                let address = base + offset;
                let old = bus.read(lane, address)?;
                bus.write(lane, address, (old & !63) | level, true)?;
            }
        }
    }
    for lane in 0..2 {
        let old = bus.read(lane, 0xd71)?;
        bus.write(lane, 0xd71, old | 5, true)?;
    }
    Ok(())
}
