// SPDX-License-Identifier: GPL-2.0
//! Preferred progressive timing from an EDID 1.3 or 1.4 digital base block.
#![forbid(unsafe_code)]

/// Separate-sync mode in active-origin coordinates, ready for raster validation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Timing {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixel_hz: u32,
    pub(crate) htotal: u32,
    pub(crate) vtotal: u32,
    pub(crate) hsync_start: u32,
    pub(crate) hsync_end: u32,
    pub(crate) vsync_start: u32,
    pub(crate) vsync_end: u32,
    pub(crate) hsync_positive: bool,
    pub(crate) vsync_positive: bool,
}

/// Only descriptor zero may supply the preferred timing. Extension blocks
/// are checked by the RM discovery path and do not override the base DTD.
pub(crate) fn preferred(edid: &[u8]) -> Option<Timing> {
    let base = edid.get(..128)?;
    if base[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || base.iter().copied().fold(0, u8::wrapping_add) != 0
        || base[18] != 1
        || !matches!(base[19], 3 | 4)
        || base[20] & 0x80 == 0
        // In 1.4 the first DTD is mandatory and bit 1 denotes native format.
        || (base[19] == 3 && base[24] & 2 == 0)
    {
        return None;
    }

    let d = &base[54..72];
    let pixel_hz = u32::from(u16::from_le_bytes([d[0], d[1]])) * 10_000;
    // Reject monitor descriptors, borders, interlace, stereo and composite sync.
    if pixel_hz == 0 || d[15] != 0 || d[16] != 0 || d[17] & 0xf9 != 0x18 {
        return None;
    }
    let size = |offset: usize| {
        let high = u32::from(d[offset + 2]);
        (
            u32::from(d[offset]) | ((high >> 4) << 8),
            u32::from(d[offset + 1]) | ((high & 15) << 8),
        )
    };
    let (width, hblank) = size(2);
    let (height, vblank) = size(5);
    // Byte 11 holds two high bits for each sync offset and pulse width.
    let high = u32::from(d[11]);
    let hf = u32::from(d[8]) | ((high >> 6) << 8);
    let hw = u32::from(d[9]) | (((high >> 4) & 3) << 8);
    let vf = u32::from(d[10] >> 4) | (((high >> 2) & 3) << 4);
    let vw = u32::from(d[10] & 15) | ((high & 3) << 4);
    // Both front and back porches must be nonempty for the C67D raster.
    if width == 0
        || height == 0
        || hf == 0
        || hw == 0
        || vf == 0
        || vw == 0
        || hf + hw >= hblank
        || vf + vw >= vblank
    {
        return None;
    }
    Some(Timing {
        width,
        height,
        pixel_hz,
        htotal: width + hblank,
        vtotal: height + vblank,
        hsync_start: width + hf,
        hsync_end: width + hf + hw,
        vsync_start: height + vf,
        vsync_end: height + vf + vw,
        hsync_positive: d[17] & 2 != 0,
        vsync_positive: d[17] & 4 != 0,
    })
}
