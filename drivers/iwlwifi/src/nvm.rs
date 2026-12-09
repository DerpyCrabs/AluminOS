//! REGULATORY_NVM_GET_INFO_RSP v4/v5.
#[derive(Debug, PartialEq, Eq)]
pub struct Radio {
    pub version: u16,
    pub tx_chains: u32,
    pub rx_chains: u32,
    pub profiles: [u32; 115],
    pub count: usize,
}

impl Radio {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let capacity = match data.len() {
            468 => 110,
            488 => 115,
            _ => return None,
        };
        let word = |offset| u32::from_le_bytes(data[offset..offset+4].try_into().unwrap());
        let count = word(24) as usize;
        if count > capacity { return None; }
        let mut profiles = [0; 115];
        for (i, entry) in profiles[..count].iter_mut().enumerate() {
            *entry = word(28+i*4);
        }
        Some(Self {
            version: u16::from_le_bytes([data[4], data[5]]),
            tx_chains: word(12), rx_chains: word(16), profiles, count,
        })
    }
}

/// SCAN_COMPLETE_NTF_UMAC_API_S_VER_1. An unrelated scan cannot complete
/// the caller's survey, and an aborted survey has only partial results.
pub fn scan_completed(uid: u32, payload: &[u8]) -> Option<bool> {
    if payload.len() < 16 || payload[..4] != uid.to_le_bytes() { return None; }
    match payload[6] { 1 => Some(true), 2 => Some(false), _ => None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_completion_distinguishes_aborts_foreign_ids_and_truncation() {
        let mut packet = [0; 16];
        packet[..4].copy_from_slice(&7u32.to_le_bytes());
        packet[6] = 1;
        assert_eq!(scan_completed(7, &packet), Some(true));
        assert_eq!(scan_completed(0, &packet), None);
        assert_eq!(scan_completed(7, &packet[..15]), None);
        packet[6] = 2;
        assert_eq!(scan_completed(7, &packet), Some(false));
        packet[6] = 0;
        assert_eq!(scan_completed(7, &packet), None);
    }

    #[test]
    fn phy_uses_only_enabled_channels_and_selects_lmac_from_capabilities() {
        let mut radio = Radio::parse(&[0; 468]).unwrap();
        radio.count = 15;
        radio.profiles[13] = 1;
        radio.profiles[14] = 1;
        assert_eq!(radio.initial_channel(), Some(14));
        assert_eq!(radio.add_phy(1, true), None);
        let low = radio.add_phy(14, true).unwrap();
        assert_eq!((low[8], low[12], low[16]), (14, 1, 0));
        let high = radio.add_phy(36, true).unwrap();
        assert_eq!((high[8], high[12], high[16]), (36, 0, 1));
        assert_eq!(radio.add_phy(36, false).unwrap()[16], 0);
        // PHY_CONTEXT_CMD v4..=v6 (including BE211 SC-101 v6) share the 32-byte layout
        // with zeroed sbb/puncture/dsp_cfg tail bytes (20..32).
        let wide160 = radio.add_phy_wide(36, 3, 3, false).unwrap();
        assert_eq!(wide160.len(), 32);
        assert_eq!((wide160[4], wide160[8], wide160[12], wide160[13], wide160[14], wide160[16]), (1, 36, 0, 3, 3, 0));
        assert_eq!(&wide160[20..32], &[0u8; 12]);
    }

    #[test]
    fn count_is_limited_by_wire_version_and_padding_is_ignored() {
        let mut data = [0xff; 488];
        data[24..28].copy_from_slice(&1u32.to_le_bytes());
        let radio = Radio::parse(&data).unwrap();
        assert_eq!(radio.profiles[..2], [u32::MAX, 0]);
        data[24..28].copy_from_slice(&115u32.to_le_bytes());
        assert!(Radio::parse(&data).is_some());
        assert!(Radio::parse(&data[..468]).is_none());
        assert!(Radio::parse(&data[..487]).is_none());
    }
}

impl Radio {
    fn channels(&self) -> impl Iterator<Item = (u32, u8)> + '_ {
        self.profiles[..self.count.min(51)].iter().enumerate().filter_map(|(i, flags)| {
            if flags & 1 == 0 { return None; }
            let (band, channel) = match i {
                0..14 => (1, i+1),
                14..42 => (0, 36+(i-14)*4),
                _ => (0, 149+(i-42)*4),
            };
            Some((band, channel as u8))
        })
    }

    pub fn initial_channel(&self) -> Option<u8> { self.channels().next().map(|(_, channel)| channel) }

    /// PHY_CONTEXT_CMD v4, primary 20 MHz, firmware-managed receive chains.
    pub fn add_phy(&self, channel: u8, dual_band_concurrent: bool) -> Option<[u8; 32]> {
        self.add_phy_wide(channel, 0, 0, dual_band_concurrent)
    }

    /// PHY_CONTEXT_CMD v4 with explicit channel width (0=20, 1=40, 2=80, 3=160 MHz)
    /// and primary control channel position (`IWL_PHY_CTRL_POS_*`).
    pub fn add_phy_wide(
        &self,
        channel: u8,
        width: u8,
        ctrl_pos: u8,
        dual_band_concurrent: bool,
    ) -> Option<[u8; 32]> {
        if width > 3 {
            return None;
        }
        let (band, _) = self.channels().find(|&(_, number)| number == channel)?;
        let mut cmd = [0; 32];
        cmd[4..8].copy_from_slice(&1u32.to_le_bytes());
        cmd[8..12].copy_from_slice(&u32::from(channel).to_le_bytes());
        cmd[12] = band as u8;
        cmd[13] = width;
        cmd[14] = ctrl_pos;
        cmd[16] = u8::from(dual_band_concurrent && band == 0);
        Some(cmd)
    }

    /// SCAN_REQUEST_CMD v17. One passive iteration on each valid 2.4/5 GHz
    /// channel in the UHB NVM profile; no probe request is transmitted.
    pub fn passive_scan(&self) -> [u8; 1940] {
        let mut scan = [0; 1940];
        let flags = (1u16 << 11) | (1 << 2) | (1 << 1);
        scan[8..10].copy_from_slice(&flags.to_le_bytes());
        scan[40..42].fill(110);
        scan[586] = 1;
        for (band, channel) in self.channels() {
            let offset = 48 + usize::from(scan[45])*8;
            scan[offset..offset+4].copy_from_slice(&(band<<30).to_le_bytes());
            scan[offset+4] = channel as u8;
            scan[offset+6] = 1;
            scan[45] += 1;
        }
        scan
    }
}
