// SPDX-License-Identifier: GPL-2.0
//! HDMI signalling for the GA106 single-link TMDS route. C67D ownership,
//! SOR routing and interlocks are encoded by modes::Commit.
#![forbid(unsafe_code)]

/// R615.78.08 ctrl0073specific.h / ctrl0073dp.h / ctrl0073dfp.h, NV04_DISPLAY_COMMON (class 0x73).
pub(crate) const SET_HDMI_ENABLE: u32 = 0x730273;
pub(crate) const SET_HDMI_AUDIO_MUTESTREAM: u32 = 0x730275;
pub(crate) const SET_OD_PACKET: u32 = 0x730288;
pub(crate) const SET_ELD_AUDIO_CAP: u32 = 0x731144;
pub(crate) const DP_AUXCH_CTRL: u32 = 0x731341;
pub(crate) const DP_CTRL: u32 = 0x731343;
pub(crate) const DP_CONFIG_STREAM: u32 = 0x731362;
pub(crate) const DP_INIT: u32 = 0x731365;
pub(crate) const DP_GET_CAPS: u32 = 0x731369;

/// Native DisplayPort 8b/10b SST link configuration (source & sink capabilities).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DpLink {
    pub(crate) rate: u8,
    pub(crate) lanes: u8,
    pub(crate) enhanced: bool,
    pub(crate) increased_watermark: bool,
}

impl DpLink {
    /// Decode DPCD[0..16] against source maximum link rate code (6/10/20/30).
    pub(crate) fn receiver(dpcd: &[u8], source_rate: u8, increased_watermark: bool) -> Option<Self> {
        if dpcd.len() < 3 {
            return None;
        }
        let rev = dpcd[0];
        let rate = dpcd[1];
        let lanes = dpcd[2] & 31;
        if !(0x10..=0x14).contains(&rev)
            || !matches!(rate, 6 | 10 | 20 | 30)
            || !matches!(source_rate, 6 | 10 | 20 | 30)
            || !matches!(lanes, 1 | 2 | 4)
        {
            return None;
        }
        Some(Self {
            rate: rate.min(source_rate),
            lanes,
            enhanced: dpcd[2] & 0x80 != 0,
            increased_watermark,
        })
    }

    /// Encode NV0073_CTRL_CMD_DP_CTRL (0x731343) link training or powerdown.
    pub(crate) fn training(self, display: u32, enabled: bool) -> Option<[u8; 28]> {
        if !display.is_power_of_two()
            || !matches!(self.rate, 6 | 10 | 20 | 30)
            || !matches!(self.lanes, 1 | 2 | 4)
        {
            return None;
        }
        let mut p = [0u8; 28];
        let cmd = 3u32 | if self.enhanced { 128 } else { 0 };
        let data = (u32::from(self.rate) << 8) | if enabled { u32::from(self.lanes) } else { 0 };
        p[4..8].copy_from_slice(&display.to_le_bytes());
        p[8..12].copy_from_slice(&cmd.to_le_bytes());
        p[12..16].copy_from_slice(&data.to_le_bytes());
        Some(p)
    }

    /// Validate DP_CTRL err word (only CR/EQ lane count nibbles may be nonzero).
    pub(crate) fn training_ok(err: u32) -> bool {
        err & !0xff00 == 0
            && matches!((err >> 8) & 15, 0 | 1 | 2 | 4 | 8)
            && matches!((err >> 12) & 15, 0 | 1 | 2 | 4 | 8)
    }

    /// Compute RGB 8bpc SST stream parameters for NV0073_CTRL_CMD_DP_CONFIG_STREAM (0x731362).
    pub(crate) fn stream_params(
        self,
        timing: super::edid::Timing,
        head: u32,
        sor: u32,
        protocol: u32,
    ) -> Option<[u8; 84]> {
        if head >= 8 || sor >= 4 || !matches!(protocol, 8 | 9) {
            return None;
        }
        let lanes = u64::from(self.lanes);
        let clock = u64::from(timing.pixel_hz);
        let lane_rate = u64::from(self.rate) * 27_000_000 * 994 / 1000;
        if timing.width <= 60 || clock == 0 || clock * 24 >= 8 * lane_rate * lanes {
            return None;
        }
        let precision = 100_000u64;
        let ratio = clock * 24 * precision / (8 * lane_rate * lanes);
        let water_fraction = ratio * 64 * (precision - ratio) / precision;
        let (adjust, minimum) = if self.increased_watermark {
            (8, 22)
        } else {
            (2, 20)
        };
        let water = adjust + (2 * (24 * precision / (8 * lanes)) + water_fraction) / precision;
        let symbols = u64::from(timing.width) * 24 / (8 * lanes);
        if water > 39 || water > symbols {
            return None;
        }
        let water = water.max(minimum);
        if water > symbols {
            return None;
        }
        let steering = (lanes - u64::from(timing.width) % lanes) % lanes * 24;
        let blank_bits = 24 * lanes * (1 + u64::from(self.enhanced)) + 96 + steering;
        let blank_clocks = blank_bits * precision / (8 * lanes);
        let min_blank = blank_clocks * clock / lane_rate / precision + 12;
        let blank = u64::from(timing.htotal.checked_sub(timing.width)?);
        if min_blank > blank {
            return None;
        }
        let h = ((blank - min_blank) * lane_rate / clock).saturating_sub(
            4 + match lanes {
                1 => 9,
                2 => 6,
                _ => 3,
            },
        ) as u32;
        let v = (u64::from(timing.width - 40) * lane_rate / clock).saturating_sub(
            1 + match lanes {
                1 => 39,
                2 => 21,
                _ => 12,
            },
        ) as u32;
        let mut p = [0u8; 84];
        p[16] = 1;
        p[68] = u8::from(self.enhanced);
        for (at, value) in [
            (4, head),
            (8, sor),
            (12, protocol - 8),
            (24, h),
            (28, v),
            (72, 64),
            (76, water as u32),
        ] {
            p[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        Some(p)
    }

    /// Encode NV0073_CTRL_CMD_DP_AUXCH_CTRL (0x731341) native read.
    pub(crate) fn aux_read(display: u32, address: u32, length: u32) -> Option<[u8; 48]> {
        if !display.is_power_of_two()
            || !(1..=16).contains(&length)
            || address.checked_add(length).is_none_or(|e| e > 0x100000)
        {
            return None;
        }
        let mut p = [0u8; 48];
        for (at, value) in [
            (4, display),
            (12, 9), // native read
            (16, address),
            (36, length - 1),
        ] {
            p[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        Some(p)
    }
}

/// One HDMI-capable TMDS sink, with the verified NV0073 display ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Hdmi(u32);

impl Hdmi {
    /// Enable after Bind and before Route. Disable after Unroute completes.
    /// NV0073_CTRL_SPECIFIC_SET_HDMI_ENABLE_PARAMS has 3 bytes of padding
    /// after each u8. Subdevice instance zero selects the single A2000.
    pub(crate) fn params(self, enabled: bool) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[4..8].copy_from_slice(&self.0.to_le_bytes());
        bytes[8] = u8::from(enabled);
        bytes
    }
}

/// NV0073_CTRL_CMD_SPECIFIC_SET_HDMI_AUDIO_MUTESTREAM (0x730275).
pub(crate) fn hdmi_audio_mute(display: u32, muted: bool) -> Option<[u8; 12]> {
    if !display.is_power_of_two() {
        return None;
    }
    let mut p = [0u8; 12];
    p[4..8].copy_from_slice(&display.to_le_bytes());
    p[8] = u8::from(muted);
    Some(p)
}

/// NV0073_CTRL_CMD_SPECIFIC_SET_OD_PACKET (0x730288): Clear_AVMUTE repeating GCP.
pub(crate) fn hdmi_clear_avmute(display: u32) -> Option<[u8; 60]> {
    if !display.is_power_of_two() {
        return None;
    }
    let mut p = [0u8; 60];
    p[4..8].copy_from_slice(&display.to_le_bytes());
    p[8..12].copy_from_slice(&1u32.to_le_bytes()); // enable, every frame
    p[12..16].copy_from_slice(&10u32.to_le_bytes());
    p[21] = 3; // General Control Packet header
    p[24] = 0x10; // Clear_AVMUTE
    Some(p)
}

/// NV0073_CTRL_CMD_SPECIFIC_SET_OD_PACKET (0x730288): CTA-861.3 Dynamic Range and Mastering
/// (HDR Static Metadata Type 1) InfoFrame (packet type 0x87, version 1, length 26).
pub(crate) fn hdmi_hdr_infoframe(display: u32, head: u32, payload: Option<&[u8; 26]>) -> Option<[u8; 60]> {
    if !display.is_power_of_two() || head >= 8 {
        return None;
    }
    let mut p = [0u8; 60];
    p[4..8].copy_from_slice(&display.to_le_bytes());
    let ctrl = if payload.is_some() { 1u32 } else { 0u32 };
    p[8..12].copy_from_slice(&ctrl.to_le_bytes());
    p[12..16].copy_from_slice(&30u32.to_le_bytes()); // 3 header + 1 checksum + 26 payload
    p[16..20].copy_from_slice(&head.to_le_bytes());
    p[21] = 0x87; // HDMI_INFOFRAME_TYPE_DRM
    p[22] = 0x01; // version 1
    p[23] = 26;   // payload length
    if let Some(data) = payload {
        p[25..51].copy_from_slice(data);
        let sum = p[21..24]
            .iter()
            .chain(p[25..51].iter())
            .copied()
            .fold(0u8, u8::wrapping_add);
        p[24] = 0u8.wrapping_sub(sum);
    }
    Some(p)
}

/// Extract a validated 4-byte-aligned ELD slice (20..=80 bytes) from DRM's 128-byte ELD buffer.
pub(crate) fn eld_slice(raw: &[u8]) -> Option<&[u8]> {
    if raw.len() < 20 {
        return None;
    }
    // Byte 0 bits 7:3 = ELD version (2 = CEA-861D); byte 2 = baseline ELD len in dwords.
    if (raw[0] >> 3) == 0 || raw[2] == 0 {
        return None;
    }
    let len = (usize::from(raw[2]) * 4).clamp(20, 80);
    if len > raw.len() {
        return None;
    }
    Some(&raw[..len])
}

/// NV0073_CTRL_DFP_SET_ELD_AUDIO_CAP_PARAMS (0x731144), R615 ctrl0073dfp.h.
pub(crate) fn eld_audio(display: u32, eld: Option<&[u8]>, rate: u32, entry: u32) -> Option<[u8; 120]> {
    if !display.is_power_of_two() {
        return None;
    }
    let mut p = [0u8; 120];
    p[4..8].copy_from_slice(&display.to_le_bytes());
    if let Some(eld) = eld {
        if eld.len() < 20 || eld.len() > 80 || eld.len() % 4 != 0 || !(1..=7).contains(&rate) || entry > 3 {
            return None;
        }
        p[8..12].copy_from_slice(&96u32.to_le_bytes());
        p[12..12 + eld.len()].copy_from_slice(eld);
        p[108..112].copy_from_slice(&rate.to_le_bytes());
        p[112..116].copy_from_slice(&3u32.to_le_bytes()); // PD=1 | ELDV=1
        p[116..120].copy_from_slice(&entry.to_le_bytes());
    } else {
        if rate != 0 || entry != 7 {
            return None;
        }
        p[116..120].copy_from_slice(&7u32.to_le_bytes());
    }
    Some(p)
}

/// Check the active OR protocol and the adapter before trusting the sink's
/// HDMI Licensing VSDB. A DP-to-DVI dongle forbids HDMI even with a VSDB.
pub(crate) fn hdmi(id: u32, protocol: u32, dongle_flags: u32, edid: &[u8]) -> Option<Hdmi> {
    let base = edid.get(..128)?;
    if !id.is_power_of_two()
        || !matches!(protocol, 1 | 2)
        || (dongle_flags & 2 != 0 && (dongle_flags >> 4) & 15 != 1)
        || base[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || base[18] != 1
        || !matches!(base[19], 3 | 4)
        || base[20] & 0x80 == 0
        || edid.len() != 128 * (usize::from(base[126]) + 1)
    {
        return None;
    }
    let mut found = false;
    for (index, block) in edid.chunks_exact(128).enumerate() {
        if block.iter().copied().fold(0, u8::wrapping_add) != 0 {
            return None;
        }
        // CTA extension, data block collection precedes the detailed timings.
        if index == 0 || block[0] != 2 || block[1] < 3 || block[2] == 0 {
            continue;
        }
        let mut data = block[..127].get(4..usize::from(block[2]))?;
        while let Some((&header, rest)) = data.split_first() {
            let (body, remaining) = rest.split_at_checked(usize::from(header & 31))?;
            if header >> 5 == 3 && body.get(..3)? == [3, 12, 0] {
                // OUI 00-0c-03 is little endian, followed by a physical address.
                body.get(3..5)?;
                found = true;
            }
            data = remaining;
        }
    }
    found.then_some(Hdmi(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal(block: &mut [u8]) {
        block[127] = block[..127].iter().copied().fold(0, u8::wrapping_sub);
    }

    fn monitor() -> [u8; 256] {
        let mut bytes = [0; 256];
        bytes[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        bytes[18..21].copy_from_slice(&[1, 4, 0x80]);
        bytes[126] = 1;
        seal(&mut bytes[..128]);
        bytes[128..140].copy_from_slice(&[2, 3, 12, 0, 0x41, 16, 0x65, 3, 12, 0, 0x10, 0]);
        seal(&mut bytes[128..]);
        bytes
    }

    #[test]
    fn single_tmds_enable_and_disable_match_r615() {
        let bytes = monitor();
        assert_eq!(SET_HDMI_ENABLE, 0x730273);
        for (protocol, adapter) in [(1, 0), (2, 0x13), (2, 0x113)] {
            let sink = hdmi(0x800, protocol, adapter, &bytes).unwrap();
            assert_eq!(sink.params(true), [0, 0, 0, 0, 0, 8, 0, 0, 1, 0, 0, 0]);
            assert_eq!(sink.params(false), [0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0]);
        }
    }

    #[test]
    fn dvi_dp_and_invalid_ids_never_request_hdmi() {
        let bytes = monitor();
        for (id, protocol, adapter) in [
            (0, 1, 0),
            (3, 2, 0),
            (1, 5, 0),
            (1, 8, 0),
            (1, 9, 0),
            (1, 1, 0x03),
            (1, 2, 0x103),
            (1, 1, 0x23),
        ] {
            assert_eq!(hdmi(id, protocol, adapter, &bytes), None);
        }
    }

    #[test]
    fn malformed_or_absent_vsdb_never_authorizes_hdmi() {
        for (at, value) in [
            (20, 0),
            (126, 0),
            (128, 0x70),
            (129, 2),
            (130, 0),
            (130, 3),
            (130, 11),
            (130, 128),
            (134, 0x64),
            (134, 0x66),
            (134, 0x45),
            (135, 4),
        ] {
            let mut bytes = monitor();
            bytes[at] = value;
            let block = at & !127;
            seal(&mut bytes[block..block + 128]);
            assert_eq!(hdmi(1, 1, 0, &bytes), None, "byte {at} = {value}");
        }
        let mut bytes = monitor();
        bytes[255] ^= 1;
        for len in 0..=bytes.len() {
            assert_eq!(hdmi(1, 1, 0, &bytes[..len]), None);
        }
    }

    #[test]
    fn audio_eld_and_avmute_match_r615_layout() {
        assert_eq!(hdmi_audio_mute(0, false), None);
        let unmute = hdmi_audio_mute(0x800, false).unwrap();
        assert_eq!(&unmute[4..9], &[0, 8, 0, 0, 0]);
        let mute = hdmi_audio_mute(0x800, true).unwrap();
        assert_eq!(mute[8], 1);

        let gcp = hdmi_clear_avmute(0x800).unwrap();
        assert_eq!(u32::from_le_bytes(gcp[4..8].try_into().unwrap()), 0x800);
        assert_eq!(u32::from_le_bytes(gcp[8..12].try_into().unwrap()), 1);
        assert_eq!(gcp[21], 3);
        assert_eq!(gcp[24], 0x10);

        let mut raw = [0u8; 128];
        assert!(eld_slice(&raw).is_none());
        raw[0] = 2 << 3;
        raw[2] = 8; // 32 bytes
        let s = eld_slice(&raw).unwrap();
        assert_eq!(s.len(), 32);
        let on = eld_audio(0x200, Some(s), 3, 1).unwrap();
        assert_eq!(u32::from_le_bytes(on[8..12].try_into().unwrap()), 96);
        assert_eq!(u32::from_le_bytes(on[108..112].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(on[112..116].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(on[116..120].try_into().unwrap()), 1);
        let off = eld_audio(0x200, None, 0, 7).unwrap();
        assert_eq!(u32::from_le_bytes(off[116..120].try_into().unwrap()), 7);
    }

    #[test]
    fn hdmi_hdr_infoframe_packs_valid_cta861_checksum() {
        let mut payload = [0u8; 26];
        payload[0] = 2; // SMPTE ST2084 (PQ)
        payload[1] = 0; // Static Metadata Type 1
        payload[18..20].copy_from_slice(&1000u16.to_le_bytes()); // max mastering 1000 nits
        let pkt = hdmi_hdr_infoframe(0x800, 1, Some(&payload)).unwrap();
        assert_eq!(u32::from_le_bytes(pkt[4..8].try_into().unwrap()), 0x800);
        assert_eq!(u32::from_le_bytes(pkt[8..12].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(pkt[12..16].try_into().unwrap()), 30);
        assert_eq!(u32::from_le_bytes(pkt[16..20].try_into().unwrap()), 1);
        assert_eq!(&pkt[21..24], &[0x87, 0x01, 26]);
        let sum = pkt[21..51].iter().copied().fold(0u8, u8::wrapping_add);
        assert_eq!(sum, 0);
        let dis = hdmi_hdr_infoframe(0x800, 1, None).unwrap();
        assert_eq!(u32::from_le_bytes(dis[8..12].try_into().unwrap()), 0);
        assert!(hdmi_hdr_infoframe(0, 0, Some(&payload)).is_none());
        assert!(hdmi_hdr_infoframe(0x800, 8, Some(&payload)).is_none());
    }
}
