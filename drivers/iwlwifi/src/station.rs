//! Infrastructure BSS discovery and WPA2-Personal management frames.
const CCMP: [u8; 4] = [0, 15, 172, 4];
const PSK: [u8; 4] = [0, 15, 172, 2];

/// Firmware reports the lifetime of the association airtime reservation.
#[derive(Default)]
pub struct SessionProtection {
    active: bool,
}

impl SessionProtection {
    pub fn notification(&mut self, payload: &[u8; 16]) {
        // This station owns link zero and SESSION_PROTECT_CONF_ASSOC (zero).
        if payload[..4] == [0; 4] && payload[12..] == [0; 4] {
            self.active = payload[4..8] == 1u32.to_le_bytes() && payload[8..12] == 1u32.to_le_bytes();
        }
    }

    pub fn associated_beacon(&mut self, frame: &[u8], bssid: [u8; 6]) -> bool {
        if self.active && frame.len() >= 36 && frame[..2] == [0x80, 0]
            && frame[10..16] == bssid && frame[16..22] == bssid {
            self.active = false;
            return true;
        }
        false
    }
}

#[test]
fn association_airtime_ends_once_on_the_associated_aps_beacon() {
    let mut reservation = SessionProtection::default();
    let mut event = [0; 16];
    event[4] = 1;
    event[8] = 1;
    let mut beacon = [0; 36];
    beacon[0] = 0x80;
    beacon[10..22].fill(2);
    reservation.notification(&event);
    assert!(!reservation.associated_beacon(&beacon, [4; 6]));
    assert!(reservation.associated_beacon(&beacon, [2; 6]));
    assert!(!reservation.associated_beacon(&beacon, [2; 6]));
    reservation.notification(&event);
    event[8] = 0;
    reservation.notification(&event);
    assert!(!reservation.associated_beacon(&beacon, [2; 6]));
}

/// BZ exposes the first four octets and the final pair in separate CSR words.
pub fn hardware_address(first: u32, last: u32) -> Option<[u8; 6]> {
    let [a, b, c, d] = first.to_be_bytes();
    let [e, f] = (last as u16).to_be_bytes();
    let address = [a, b, c, d, e, f];
    (a & 1 == 0 && address != [0; 6]).then_some(address)
}

#[test]
fn station_address_uses_network_order_and_rejects_unprogrammed_values() {
    assert_eq!(hardware_address(0x02123456, 0xffff789a), Some([2, 0x12, 0x34, 0x56, 0x78, 0x9a]));
    assert_eq!(hardware_address(0, 0), None);
    assert_eq!(hardware_address(u32::MAX, u32::MAX), None);
    assert_eq!(hardware_address(0x01000002, 3), None);
}

#[test]
fn ltr_config_cmd_enables_feature_flag_in_32_byte_payload() {
    let cmd = ltr_config_cmd();
    assert_eq!(cmd.len(), 32);
    assert_eq!(u32::from_le_bytes(cmd[0..4].try_into().unwrap()), 1);
    assert!(cmd[4..].iter().all(|&b| b == 0));
}

/// `POWER_TABLE_CMD` (`group=0, opcode=0x77`, `iwl_device_power_cmd`): power table matching iwlmvm.
pub fn device_power_cmd() -> [u8; 4] {
    [1, 0, 0, 0]
}

/// `LTR_CONFIG` (`group=0, opcode=0xee`, `iwl_ltr_config_cmd`, 32 bytes):
/// enable firmware PCIe Latency Tolerance Reporting (`LTR_CFG_FLAG_FEATURE_ENABLE = BIT(0)`)
/// so CNVi Wi-Fi allows deep SoC Package C-states (PC10) while idle.
pub fn ltr_config_cmd() -> [u8; 32] {
    let mut cmd = [0u8; 32];
    cmd[0] = 1;
    cmd
}

/// `REDUCE_TX_POWER_CMD` (`group=1, opcode=0x9f`, 108 bytes): default max TX power (`0x7fff`).
pub fn reduce_tx_power_cmd() -> [u8; 108] {
    let mut cmd = [0u8; 108];
    cmd[8..10].copy_from_slice(&0x7fffu16.to_le_bytes());
    cmd
}

/// `MAC_PM_POWER_TABLE` (`group=0, opcode=0xa9`, `iwl_mac_power_cmd`):
/// MAC 0 power table matching Mind Linux `iwlmvm` (`reassoc[99]` when idle / `reassoc[123]` when associated).
pub fn mac_power_cmd() -> [u8; 40] {
    let mut cmd = [0u8; 40];
    cmd[4..6].copy_from_slice(&0x0001u16.to_le_bytes()); // POWER_FLAGS_POWER_SAVE_ENA_MSK (matching reassoc[78]/[99])
    cmd[6..8].copy_from_slice(&25u16.to_le_bytes()); // keep_alive_seconds = 25
    cmd
}

/// Associated `MAC_PM_POWER_TABLE` matching Mind Linux `iwlmvm` (`reassoc[123]`).
pub fn mac_power_assoc_cmd() -> [u8; 40] {
    let mut cmd = [0u8; 40];
    cmd[4..8].copy_from_slice(&0x0019_1803u32.to_le_bytes());
    cmd[8..12].copy_from_slice(&100_000u32.to_le_bytes());
    cmd[12..16].copy_from_slice(&100_000u32.to_le_bytes());
    cmd[16..20].copy_from_slice(&50_000u32.to_le_bytes());
    cmd[20..24].copy_from_slice(&50_000u32.to_le_bytes());
    cmd[24..28].copy_from_slice(&75u32.to_le_bytes());
    cmd[32..36].copy_from_slice(&0x0814_0000u32.to_le_bytes());
    cmd[36..40].copy_from_slice(&0x0000_3232u32.to_le_bytes());
    cmd
}

/// `MCAST_FILTER_CMD` (`group=1, opcode=0xd0`, 20 bytes): pass BSSID + IPv4 all-hosts multicast.
pub fn mcast_filter_cmd(bssid: [u8; 6]) -> [u8; 20] {
    let mut cmd = [0u8; 20];
    cmd[2] = 1; // count = 1
    cmd[4..10].copy_from_slice(&bssid);
    cmd[12..18].copy_from_slice(&[0x01, 0x00, 0x5e, 0x00, 0x00, 0x01]);
    cmd
}

/// `RSS_CONFIG_CMD` (`group=1, opcode=0xb3`, 176 bytes): route RSS flows to data RX queue 1.
pub fn rss_config_queue1() -> [u8; 176] {
    let mut cmd = [0u8; 176];
    cmd[0..4].copy_from_slice(&1u32.to_le_bytes()); // IWL_RSS_ENABLE
    cmd[4..8].copy_from_slice(&0x3fu32.to_le_bytes()); // hash_mask (IPv4/IPv6 TCP/UDP)
    let key: [u8; 40] = [
        0xef, 0x66, 0x62, 0x73, 0x32, 0xf1, 0xdf, 0xae, 0xe0, 0xbd,
        0x78, 0x5f, 0x75, 0x91, 0x46, 0x66, 0x07, 0x16, 0x0a, 0xf1,
        0xc6, 0xf4, 0x5f, 0xc4, 0x88, 0xea, 0xf9, 0x56, 0xe6, 0x1d,
        0xfd, 0xb3, 0x3f, 0x02, 0xc7, 0x73, 0x5b, 0x10, 0x49, 0xd3,
    ];
    cmd[8..48].copy_from_slice(&key);
    cmd[48..176].fill(1); // indirection table -> RX queue 1 (matching iwlmvm)
    cmd
}

/// `MCC_UPDATE_CMD` (`group=1, opcode=0xc8`, 28 bytes): regulatory domain update.
pub fn mcc_update_cmd(alpha2: [u8; 2], source: u8) -> [u8; 28] {
    let mut cmd = [0u8; 28];
    // Little-endian u16 from alpha2 (e.g., "ZZ" -> [0x5a, 0x5a], "RU" -> [0x55, 0x52]).
    cmd[0] = alpha2[1];
    cmd[1] = alpha2[0];
    cmd[2] = source;
    cmd
}

/// `REPLY_BEACON_FILTERING_CMD` (`group=1, opcode=0xd2`, 60 bytes, matching `iwlmvm`).
pub fn beacon_filter_cmd(enable: bool) -> [u8; 60] {
    let mut cmd = [0u8; 60];
    if enable {
        let words: [u32; 11] = [4, 1, 0x41, 0x70, 1, 5, 1, 0, 0, 6, 1];
        for (i, w) in words.iter().enumerate() {
            cmd[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
    }
    cmd
}

/// MAC_CONFIG_CMD for a single unassociated infrastructure station.
pub fn add_station_mac(address: [u8; 6]) -> [u8; 52] {
    let mut command = [0; 52];
    command[4..8].copy_from_slice(&1u32.to_le_bytes()); // FW_CTXT_ACTION_ADD
    command[8..12].copy_from_slice(&5u32.to_le_bytes()); // FW_MAC_TYPE_BSS_STA
    command[12..18].copy_from_slice(&address);
    command[20..24].copy_from_slice(&(4u32 | 8).to_le_bytes()); // multicast and beacons
    command[32..36].copy_from_slice(&1u32.to_le_bytes()); // nic_not_ack_enabled = 1 (matching iwlmvm)
    command
}

/// Add the default link before binding it to the selected AP's channel.
pub fn add_station_link(address: [u8; 6]) -> [u8; 208] {
    let mut command = [0; 208];
    command[..4].copy_from_slice(&1u32.to_le_bytes());
    command[12..16].copy_from_slice(&u32::MAX.to_le_bytes()); // no PHY context yet
    command[16..22].copy_from_slice(&address);
    command
}

/// Bind the station to PHY zero before activating it. Use initial DCF
/// contention parameters until the associated AP supplies WMM parameters.
pub fn bind_station_link(address: [u8; 6], beacon_interval: u16, cck: u8, ofdm: u8) -> [u8; 208] {
    let mut link = add_station_link(address);
    link[0] = 2; // FW_CTXT_ACTION_MODIFY
    link[12..16].fill(0);
    link[36] = cck;
    link[40] = ofdm;
    link[56] = 2; // MAC_QOS_FLG_TGN
    for (index, category) in link[60..92].chunks_exact_mut(8).enumerate() {
        category[..2].copy_from_slice(&15u16.to_le_bytes());
        category[2..4].copy_from_slice(&1023u16.to_le_bytes());
        category[4] = 2; // DCF AIFSN
        category[5] = 1 << index;
    }
    link[136..140].copy_from_slice(&u32::from(beacon_interval).to_le_bytes());
    link
}

#[test]
fn binding_uses_beacon_timing_and_initial_contention_for_each_category() {
    let cmd = bind_station_link([2; 6], 123, 1, 0x15);
    assert_eq!(cmd[136..140], 123u32.to_le_bytes());
    for (index, ac) in cmd[60..92].chunks_exact(8).enumerate() {
        assert_eq!(ac, &[15, 0, 255, 3, 2, 1 << index, 0, 0]);
    }
}

/// Firmware rate indices in ascending order, in 500 kbit/s units.
fn ack_mask(advertised: &[u8], rates: &[u8], mandatory: u8) -> u8 {
    let mut basic = 0u8;
    for &value in advertised {
        if value & 0x80 != 0 {
            if let Some(index) = rates.iter().position(|&rate| rate == value & 0x7f) {
                basic |= 1 << index;
            }
        }
    }
    let below_first = (1u16 << basic.trailing_zeros()) - 1;
    basic | (mandatory & below_first as u8)
}

#[test]
fn response_rates_include_mandatory_fallbacks_below_lowest_basic_rate() {
    let ofdm = [12, 18, 24, 36, 48, 72, 96, 108];
    assert_eq!(ack_mask(&[0x80 | 48, 108], &ofdm, 0x15), 0x15);
    assert_eq!(ack_mask(&[0x80 | 12, 48], &ofdm, 0x15), 1);
    assert_eq!(ack_mask(&[], &ofdm, 0x15), 0x15);
}

fn suites<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (count, tail) = input.split_first_chunk::<2>()?;
    let (list, rest) = tail.split_at_checked(usize::from(u16::from_le_bytes(*count)) * 4)?;
    *input = rest;
    Some(list)
}

fn supports_psk(mut rsn: &[u8]) -> bool {
    let Some((header, tail)) = rsn.split_first_chunk::<6>() else { return false };
    if header[..2] != [1, 0] || header[2..] != CCMP { return false; }
    rsn = tail;
    let Some(pairwise) = suites(&mut rsn) else { return false };
    let Some(akms) = suites(&mut rsn) else { return false };
    let capabilities = match rsn {
        [] => 0,
        [lo, hi, ..] => u16::from_le_bytes([*lo, *hi]),
        _ => return false,
    };
    pairwise.chunks_exact(4).any(|s| s == CCMP) && akms.chunks_exact(4).any(|s| s == PSK)
        && capabilities & (1 << 6) == 0
}

#[derive(Debug, PartialEq, Eq)]
pub enum ManagementReply {
    Authenticated,
    Associated { aid: u16 },
    AuthenticationRejected(u16),
    AssociationRejected(u16),
}

/// Decode a response from the selected AP to this station. Other traffic
/// shares the RX queue and must not advance the connection.
pub fn management_reply(frame: &[u8], station: [u8; 6], ap: [u8; 6]) -> Option<ManagementReply> {
    let header = frame.first_chunk::<30>()?;
    if header[1] & 0xc7 != 0 || header[22] & 15 != 0 ||
        header[4..10] != station || header[10..16] != ap || header[16..22] != ap {
        return None;
    }
    let word = |i: usize| u16::from_le_bytes([header[i], header[i + 1]]);
    match header[0] {
        0xb0 if word(24) == 0 && word(26) == 2 => Some(match word(28) {
            0 => ManagementReply::Authenticated,
            status => ManagementReply::AuthenticationRejected(status),
        }),
        0x10 => Some(match word(26) {
            0 => {
                let aid = word(28) & 0x3fff;
                if !(1..=2007).contains(&aid) { return None; }
                ManagementReply::Associated { aid }
            }
            status => ManagementReply::AssociationRejected(status),
        }),
        _ => None,
    }
}

/// Negotiated Wi-Fi PHY generation matching `enum iwl_tlc_mng_cfg_mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiMode {
    Legacy = 0,
    Ht = 1,
    Vht = 2,
    He = 3,
}

/// Wide-channel configuration for `PHY_CONTEXT_CMD v4` and `TLC_MNG_CONFIG_CMD v4`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelConfig {
    pub width: u8,
    pub ctrl_pos: u8,
    pub mode: WifiMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WmmAc {
    pub cw_min: u16,
    pub cw_max: u16,
    pub aifsn: u8,
    pub txop_us: u16,
}

/// Compute `IWL_PHY_CTRL_POS_*` for a primary channel and VHT/HE center channel.
pub fn phy_ctrl_pos(primary: u8, center: u8, width: u8) -> u8 {
    match width {
        0 => 0,
        1 => {
            // 40 MHz: 0 = primary below center, 4 = primary above center
            if primary > center { 4 } else { 0 }
        }
        2 | 3 => {
            if primary < center {
                let diff = center - primary;
                if diff >= 2 { ((diff - 2) / 4) & 3 } else { 0 }
            } else if primary > center {
                let diff = primary - center;
                4 | (if diff >= 2 { ((diff - 2) / 4) & 3 } else { 0 })
            } else {
                0
            }
        }
        _ => 0,
    }
}

pub struct Bss {
    pub bssid: [u8; 6],
    pub channel: u8,
    pub beacon_interval: u16,
    pub dtim_period: Option<u8>,
    pub wpa2_psk: bool,
    pub ht_supported: bool,
    pub ht_40mhz: bool,
    pub ht_sec_offset: u8,
    pub ht_ldpc: bool,
    pub ht_sgi20: bool,
    pub ht_sgi40: bool,
    pub ht_ampdu_spacing: u8,
    pub ht_ampdu_exp: u8,
    pub ht_rx_nss: u8,
    pub vht_supported: bool,
    pub vht_160mhz: bool,
    pub vht_width: u8,
    pub vht_center0: u8,
    pub vht_center1: u8,
    pub vht_ldpc: bool,
    pub vht_sgi80: bool,
    pub vht_sgi160: bool,
    pub vht_mcs_map: u16,
    pub he_supported: bool,
    pub he_160mhz: bool,
    pub he_ldpc: bool,
    pub he_mcs_80: u16,
    pub he_mcs_160: u16,
    pub he_bss_color: u8,
    pub he_bss_color_disabled: bool,
    pub wmm_supported: bool,
    pub wmm_ac: Option<[WmmAc; 4]>,
    rsn: [u8; 257],
    rsn_len: usize,
    ssid: [u8; 32],
    ssid_len: usize,
    rates: [u8; 32],
    rate_count: usize,
}

fn vht_mcs_mask(code: u16) -> u16 {
    match code & 3 {
        0 => 0x00ff, // MCS 0..7
        1 => 0x01ff, // MCS 0..8
        2 => 0x03ff, // MCS 0..9
        _ => 0,
    }
}

fn he_mcs_mask(code: u16) -> u16 {
    match code & 3 {
        0 => 0x00ff, // MCS 0..7
        1 => 0x03ff, // MCS 0..9
        2 => 0x0fff, // MCS 0..11
        _ => 0,
    }
}

impl Bss {
    pub fn link_ack_rates(&self) -> (u8, u8) {
        let rates = &self.rates[..self.rate_count];
        (ack_mask(rates, &[2, 4, 11, 22], 0xf),
         ack_mask(rates, &[12, 18, 24, 36, 48, 72, 96, 108], 0x15))
    }

    /// Negotiated PHY channel width, control position, and Wi-Fi generation.
    pub fn channel_config(&self) -> ChannelConfig {
        let mode = if self.he_supported {
            WifiMode::He
        } else if self.vht_supported && self.channel > 14 {
            WifiMode::Vht
        } else if self.ht_supported {
            WifiMode::Ht
        } else {
            WifiMode::Legacy
        };
        if matches!(mode, WifiMode::Legacy) {
            return ChannelConfig { width: 0, ctrl_pos: 0, mode };
        }
        if self.channel > 14 && (self.vht_supported || self.he_supported) {
            // Check 160 MHz: VHT Op width==2, or width==1 with center1 = center0 +/- 8
            let center160 = if self.vht_width == 2 && self.vht_center0 != 0 {
                Some(self.vht_center0)
            } else if self.vht_width == 1
                && self.vht_center1 != 0
                && self.vht_center0.abs_diff(self.vht_center1) == 8
            {
                Some(self.vht_center1)
            } else {
                None
            };
            if let Some(c160) = center160
                && (self.vht_160mhz || self.he_160mhz)
                && self.channel.abs_diff(c160) <= 14
            {
                return ChannelConfig {
                    width: 3,
                    ctrl_pos: phy_ctrl_pos(self.channel, c160, 3),
                    mode,
                };
            }
            if self.vht_width == 1 && self.vht_center0 != 0 && self.channel.abs_diff(self.vht_center0) <= 6 {
                return ChannelConfig {
                    width: 2,
                    ctrl_pos: phy_ctrl_pos(self.channel, self.vht_center0, 2),
                    mode,
                };
            }
        }
        if self.ht_40mhz && matches!(self.ht_sec_offset, 1 | 3) {
            let ctrl_pos = if self.ht_sec_offset == 3 { 4 } else { 0 };
            return ChannelConfig { width: 1, ctrl_pos, mode };
        }
        ChannelConfig { width: 0, ctrl_pos: 0, mode }
    }

    /// TLC_MNG_CONFIG_CMD v4 for the non-HT legacy baseline.
    pub fn legacy_rate_config(&self, tx_chains: u32) -> Option<[u8; 28]> {
        let rates = [2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108];
        let mut mask = 0u16;
        for code in &self.rates[..self.rate_count] {
            if let Some(index) = rates.iter().position(|&value| value == code & 0x7f) {
                if self.channel <= 14 || index >= 4 { mask |= 1 << index; }
            }
        }
        let chains = (tx_chains & 3) as u8;
        if mask == 0 || chains == 0 { return None; }
        let mut cmd = [0; 28]; // station zero, 20 MHz, legacy mode
        cmd[6] = chains;
        cmd[10..12].copy_from_slice(&mask.to_le_bytes());
        Some(cmd)
    }

    /// TLC_MNG_CONFIG_CMD v4 for the highest negotiated Wi-Fi mode (HE/VHT/HT/Legacy).
    pub fn rate_config(&self, tx_chains: u32) -> Option<[u8; 28]> {
        let mut cmd = self.legacy_rate_config(tx_chains)?;
        let cfg = self.channel_config();
        if cfg.mode == WifiMode::Legacy {
            return Some(cmd);
        }
        let chains = (tx_chains & 3) as u8;
        let max_nss = chains.count_ones().min(2) as usize;
        cmd[4] = cfg.width;
        cmd[5] = cfg.mode as u8;
        // Intel TLC firmware requires sgi_ch_width_supp == 0 in HE mode (rs_fw_sgi_cw_support).
        let mut sgi = 0u8;
        if cfg.mode != WifiMode::He {
            if self.ht_sgi20 { sgi |= 1 << 0; }
            if self.ht_sgi40 && cfg.width >= 1 { sgi |= 1 << 1; }
            if self.vht_sgi80 && cfg.width >= 2 { sgi |= 1 << 2; }
            if self.vht_sgi160 && cfg.width >= 3 { sgi |= 1 << 3; }
        }
        cmd[7] = sgi;
        let mut flags = 0u16;
        if self.ht_ldpc || self.vht_ldpc || self.he_ldpc {
            flags |= 1 << 1; // IWL_TLC_MNG_CFG_FLAGS_LDPC_MSK
        }
        flags |= 1 << 0; // IWL_TLC_MNG_CFG_FLAGS_STBC_MSK
        if cfg.mode == WifiMode::He {
            flags |= 1 << 3; // IWL_TLC_MNG_CFG_FLAGS_HE_DCM_NSS_1_MSK (matches iwlmvm 0x000b)
        }
        cmd[8..10].copy_from_slice(&flags.to_le_bytes());
        // Populate ht_rates[nss][bw] at offsets 12..24 (2 NSS x 3 BW [<=80, 160, 320])
        let (nss1_80, nss2_80, nss1_160, nss2_160) = match cfg.mode {
            WifiMode::He => {
                let m1 = he_mcs_mask(self.he_mcs_80).max(0x00ff);
                let m2 = if max_nss >= 2 { he_mcs_mask(self.he_mcs_80 >> 2) } else { 0 };
                let m1_160 = if cfg.width >= 3 { he_mcs_mask(self.he_mcs_160).max(0x00ff) } else { 0 };
                let m2_160 = if cfg.width >= 3 && max_nss >= 2 { he_mcs_mask(self.he_mcs_160 >> 2) } else { 0 };
                (m1, m2, m1_160, m2_160)
            }
            WifiMode::Vht => {
                let m1 = vht_mcs_mask(self.vht_mcs_map).max(0x00ff);
                let m2 = if max_nss >= 2 { vht_mcs_mask(self.vht_mcs_map >> 2) } else { 0 };
                let m1_160 = if cfg.width >= 3 { m1 } else { 0 };
                let m2_160 = if cfg.width >= 3 { m2 } else { 0 };
                (m1, m2, m1_160, m2_160)
            }
            WifiMode::Ht => {
                let m1 = 0x00ffu16;
                let m2 = if max_nss >= 2 && self.ht_rx_nss >= 2 { 0x00ff } else { 0 };
                (m1, m2, 0, 0)
            }
            WifiMode::Legacy => (0, 0, 0, 0),
        };
        cmd[12..14].copy_from_slice(&nss1_80.to_le_bytes());
        cmd[14..16].copy_from_slice(&nss1_160.to_le_bytes());
        cmd[18..20].copy_from_slice(&nss2_80.to_le_bytes());
        cmd[20..22].copy_from_slice(&nss2_160.to_le_bytes());
        let max_mpdu_len: u16 = match cfg.mode {
            WifiMode::He | WifiMode::Vht => 11454,
            WifiMode::Ht => 7935,
            WifiMode::Legacy => 0,
        };
        cmd[24..26].copy_from_slice(&max_mpdu_len.to_le_bytes());
        Some(cmd)
    }

    pub fn advertised_rsn(&self) -> &[u8] { &self.rsn[..self.rsn_len] }

    pub fn ssid(&self) -> &[u8] { &self.ssid[..self.ssid_len] }

    pub fn parse(frame: &[u8], channel: u8) -> Option<Self> {
        if frame.len() < 36 || !matches!(frame[0], 0x80 | 0x50) { return None; }
        let caps = u16::from_le_bytes(frame[34..36].try_into().ok()?);
        if caps & 3 != 1 { return None; }
        let mut bss = Self {
            bssid: frame[16..22].try_into().ok()?, channel,
            beacon_interval: u16::from_le_bytes(frame[32..34].try_into().ok()?),
            dtim_period: None, wpa2_psk: false,
            ht_supported: false, ht_40mhz: false, ht_sec_offset: 0,
            ht_ldpc: false, ht_sgi20: false, ht_sgi40: false,
            ht_ampdu_spacing: 5, ht_ampdu_exp: 3, ht_rx_nss: 1,
            vht_supported: false, vht_160mhz: false, vht_width: 0,
            vht_center0: 0, vht_center1: 0, vht_ldpc: false,
            vht_sgi80: false, vht_sgi160: false, vht_mcs_map: 0xffff,
            he_supported: false, he_160mhz: false, he_ldpc: false,
            he_mcs_80: 0xfffa, he_mcs_160: 0xfffa,
            he_bss_color: 0, he_bss_color_disabled: true,
            wmm_supported: false, wmm_ac: None,
            rsn: [0;257], rsn_len: 0, ssid: [0;32], ssid_len: 0, rates: [0;32], rate_count: 0,
        };
        let mut elements = &frame[36..];
        let mut has_ssid = false;
        while !elements.is_empty() {
            let ([kind, len], tail) = elements.split_first_chunk::<2>()?;
            let (value, rest) = tail.split_at_checked(usize::from(*len))?;
            elements = rest;
            match kind {
                0 => {
                    if has_ssid { return None; }
                    has_ssid = true;
                    bss.ssid.get_mut(..value.len())?.copy_from_slice(value);
                    bss.ssid_len = value.len();
                }
                5 if value.len() >= 4 && value[1] != 0 => bss.dtim_period = Some(value[1]),
                1 | 50 => {
                    let end = bss.rate_count + value.len();
                    bss.rates.get_mut(bss.rate_count..end)?.copy_from_slice(value);
                    bss.rate_count = end;
                }
                45 if value.len() >= 26 => {
                    let info = u16::from_le_bytes([value[0], value[1]]);
                    bss.ht_supported = true;
                    bss.ht_ldpc = info & (1 << 0) != 0;
                    bss.ht_40mhz = info & (1 << 1) != 0;
                    bss.ht_sgi20 = info & (1 << 5) != 0;
                    bss.ht_sgi40 = info & (1 << 6) != 0;
                    bss.ht_ampdu_exp = value[2] & 3;
                    bss.ht_ampdu_spacing = (value[2] >> 2) & 7;
                    bss.ht_rx_nss = if value[4] != 0 { 2 } else { 1 };
                }
                48 => {
                    if bss.rsn_len != 0 { return None; }
                    bss.rsn_len = value.len()+2;
                    bss.rsn[..2].copy_from_slice(&[48,*len]);
                    bss.rsn[2..bss.rsn_len].copy_from_slice(value);
                    bss.wpa2_psk = caps & 16 != 0 && supports_psk(value);
                }
                61 if value.len() >= 2 => {
                    bss.ht_sec_offset = value[1] & 3;
                }
                191 if value.len() >= 12 => {
                    let info = u32::from_le_bytes([value[0], value[1], value[2], value[3]]);
                    bss.vht_supported = true;
                    let width_set = (info >> 2) & 3;
                    bss.vht_160mhz = width_set == 1 || width_set == 2;
                    bss.vht_ldpc = info & (1 << 4) != 0;
                    bss.vht_sgi80 = info & (1 << 5) != 0;
                    bss.vht_sgi160 = info & (1 << 6) != 0;
                    bss.vht_mcs_map = u16::from_le_bytes([value[4], value[5]]);
                }
                192 if value.len() >= 3 => {
                    bss.vht_width = value[0];
                    bss.vht_center0 = value[1];
                    bss.vht_center1 = value[2];
                }
                221 if value.len() >= 24 && value[..6] == [0x00, 0x50, 0xf2, 2, 1, 1] => {
                    bss.wmm_supported = true;
                    let mut acs = [WmmAc { cw_min: 15, cw_max: 1023, aifsn: 3, txop_us: 0 }; 4];
                    for rec in value[8..24].chunks_exact(4) {
                        let aci = usize::from((rec[0] >> 5) & 3);
                        let aifsn = (rec[0] & 0x0f).max(1);
                        let ecw_min = rec[1] & 0x0f;
                        let ecw_max = rec[1] >> 4;
                        let cw_min = (1u16.checked_shl(u32::from(ecw_min)).unwrap_or(1024)).saturating_sub(1);
                        let cw_max = (1u16.checked_shl(u32::from(ecw_max)).unwrap_or(1024)).saturating_sub(1);
                        let txop_us = u16::from_le_bytes([rec[2], rec[3]]).saturating_mul(32);
                        // Map IEEE ACI (0=BE, 1=BK, 2=VI, 3=VO) -> iwlwifi ucode AC index (0=BK, 1=BE, 2=VI, 3=VO)
                        let idx = match aci {
                            1 => 0,
                            0 => 1,
                            2 => 2,
                            _ => 3,
                        };
                        acs[idx] = WmmAc { cw_min, cw_max, aifsn, txop_us };
                    }
                    bss.wmm_ac = Some(acs);
                }
                221 if value.len() >= 7 && value[..6] == [0x00, 0x50, 0xf2, 2, 0, 1] => {
                    bss.wmm_supported = true;
                }
                255 if !value.is_empty() => {
                    let ext_id = value[0];
                    let ext = &value[1..];
                    if ext_id == 35 && ext.len() >= 21 {
                        // HE Capabilities: 6B MAC + 11B PHY + >=4B MCS
                        bss.he_supported = true;
                        let phy = &ext[6..17];
                        bss.he_160mhz = phy[0] & (1 << 3) != 0;
                        bss.he_ldpc = phy[1] & (1 << 5) != 0;
                        bss.he_mcs_80 = u16::from_le_bytes([ext[17], ext[18]]);
                        if bss.he_160mhz && ext.len() >= 25 {
                            bss.he_mcs_160 = u16::from_le_bytes([ext[21], ext[22]]);
                        } else {
                            bss.he_mcs_160 = bss.he_mcs_80;
                        }
                    } else if ext_id == 36 && ext.len() >= 6 {
                        // HE Operation: 3B params + 1B BSS Color Info
                        let color_info = ext[3];
                        bss.he_bss_color = color_info & 0x3f;
                        bss.he_bss_color_disabled = color_info & 0x80 != 0;
                    }
                }
                _ => {}
            }
        }
        has_ssid.then_some(bss)
    }

    /// Association negotiates one CCMP pairwise suite and the PSK AKM.
    pub const STATION_RSN: [u8;22] = [48,20,1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];

    pub fn association_request(&self, station: [u8;6], output: &mut [u8]) -> Option<usize> {
        self.association_request_with_caps(station, output, true)
    }

    pub fn association_request_with_caps(&self, station: [u8;6], output: &mut [u8], enable_wide_caps: bool) -> Option<usize> {
        if !self.wpa2_psk || self.rate_count == 0 { return None; }
        let ssid = self.ssid();
        let rates = &self.rates[..self.rate_count];
        let first = rates.len().min(8);
        let cfg = self.channel_config();
        let include_ht = enable_wide_caps && self.ht_supported;
        let include_vht = enable_wide_caps && self.vht_supported && self.channel > 14;
        let include_he = enable_wide_caps && self.he_supported;
        let include_wmm = enable_wide_caps && (self.wmm_supported || include_ht);
        let include_5g_reg = include_ht && self.channel > 14;
        let he_160 = include_he && cfg.width >= 3;
        let he_ie_len = if include_he { if he_160 { 32 } else { 28 } } else { 0 };
        const IE33_POWER_CAP: [u8; 4] = [33, 2, 0x00, 0x16];
        const IE36_SUPP_CHANS: [u8; 76] = [
            36, 74,
            36, 1, 40, 1, 44, 1, 48, 1, 52, 1, 56, 1, 60, 1, 64, 1,
            68, 1, 72, 1, 76, 1, 80, 1, 84, 1, 88, 1, 92, 1, 96, 1,
            100, 1, 104, 1, 108, 1, 112, 1, 116, 1, 120, 1, 124, 1, 128, 1,
            132, 1, 136, 1, 140, 1, 144, 1, 149, 1, 153, 1, 157, 1, 161, 1,
            165, 1, 169, 1, 173, 1, 177, 1, 181, 1,
        ];
        const IE255_137: [u8; 4] = [255, 2, 137, 0x07];
        const IE59_OP_CLASSES: [u8; 30] = [
            59, 28,
            0x81, 0x51, 0x53, 0x54, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a,
            0x7b, 0x7c, 0x7d, 0x7e, 0x7f, 0x80, 0x81, 0x83, 0x84, 0x85, 0x86, 0x00,
            0x82, 0x80, 0x87, 0x85,
        ];
        let required = 28 + 2 + ssid.len() + 2 + rates.len() +
            usize::from(first < rates.len()) * 2 +
            usize::from(include_5g_reg) * (IE33_POWER_CAP.len() + IE36_SUPP_CHANS.len() + IE59_OP_CLASSES.len()) +
            Self::STATION_RSN.len() +
            usize::from(include_ht) * (28 + 13) +
            usize::from(include_vht) * 14 +
            he_ie_len +
            usize::from(include_he) * IE255_137.len() +
            usize::from(include_wmm) * 9;
        let frame = output.get_mut(..required)?;
        frame[..24].copy_from_slice(&self.authentication(station)[..24]);
        frame[0] = 0;
        let cap_info: u16 = if include_5g_reg { 0x0111 } else { 0x0011 };
        frame[24..26].copy_from_slice(&cap_info.to_le_bytes());
        frame[26..28].copy_from_slice(&10u16.to_le_bytes());
        let mut pos = 28;
        for (id, value) in [(0, ssid), (1, &rates[..first]), (50, &rates[first..])] {
            if id == 50 && value.is_empty() { continue; }
            frame[pos..pos+2].copy_from_slice(&[id,value.len() as u8]);
            if id == 0 {
                frame[pos+2..pos+2+value.len()].copy_from_slice(value);
            } else if include_ht {
                for (dst, &src) in frame[pos+2..pos+2+value.len()].iter_mut().zip(value) {
                    *dst = src & 0x7f;
                }
            } else {
                frame[pos+2..pos+2+value.len()].copy_from_slice(value);
            }
            pos += 2+value.len();
        }
        if include_5g_reg {
            frame[pos..pos+IE33_POWER_CAP.len()].copy_from_slice(&IE33_POWER_CAP);
            pos += IE33_POWER_CAP.len();
            frame[pos..pos+IE36_SUPP_CHANS.len()].copy_from_slice(&IE36_SUPP_CHANS);
            pos += IE36_SUPP_CHANS.len();
        }
        frame[pos..pos+Self::STATION_RSN.len()].copy_from_slice(&Self::STATION_RSN);
        pos += Self::STATION_RSN.len();
        if include_ht {
            let mut ht = [0u8; 26];
            // Bit 11 (Max A-MSDU) = 1 -> 7935B (12 KiB RX buffers, matching iwlmvm).
            let ht_info: u16 = (1 << 0) // LDPC
                | (u16::from(cfg.width >= 1) << 1) // 40 MHz
                | (3 << 2) // SMPS disabled (2x2 MIMO)
                | (1 << 5) // SGI 20
                | (u16::from(cfg.width >= 1) << 6) // SGI 40
                | (1 << 7) // TX STBC
                | (1 << 8) // RX STBC 1 stream
                | (1 << 11) // Max A-MSDU 7935B
                | (u16::from(cfg.width >= 1) << 12); // DSSS/CCK HT40
            ht[0..2].copy_from_slice(&ht_info.to_le_bytes());
            ht[2] = 0x17; // Max A-MPDU exp=3 (64 KiB), spacing=5 (4 us -> 5<<2|3 = 0x17)
            ht[3] = 0xff; // MCS 0..7
            ht[4] = 0xff; // MCS 8..15
            ht[13..15].copy_from_slice(&300u16.to_le_bytes()); // Rx Highest Supported Data Rate
            ht[15] = 0x01; // TX MCS Set Defined
            frame[pos..pos+2].copy_from_slice(&[45, 26]);
            frame[pos+2..pos+28].copy_from_slice(&ht);
            pos += 28;
            // Extended Capabilities IE (ID 127, 11 bytes, matching AX211 iwlmvm)
            frame[pos..pos+13].copy_from_slice(&[
                127, 11, 0x04, 0x00, 0xca, 0x02, 0x01, 0x40, 0x00, 0xc0, 0x01, 0x21, 0x20,
            ]);
            pos += 13;
        }
        if include_vht {
            let mut vht = [0u8; 12];
            // Bits 0..1 (Max MPDU length) = 2 -> 11454B (12 KiB RX buffers, matching iwlmvm).
            let vht_info: u32 = 2 // Max MPDU length 11454B
                | (u32::from(cfg.width >= 3) << 2) // 160 MHz supported
                | (1 << 4) // RX LDPC
                | (1 << 5) // SGI 80
                | (u32::from(cfg.width >= 3) << 6) // SGI 160
                | (1 << 7) // TX STBC
                | (1 << 8) // RX STBC 1 stream
                | (1 << 12) // SU Beamformee
                | (3 << 13) // Beamformee STS = 3
                | (1 << 20) // MU Beamformee
                | (7 << 23); // Max A-MPDU length exp 7
            vht[0..4].copy_from_slice(&vht_info.to_le_bytes());
            vht[4..6].copy_from_slice(&0xfffau16.to_le_bytes()); // RX MCS 0-9 NSS 1..2
            vht[8..10].copy_from_slice(&0xfffau16.to_le_bytes()); // TX MCS 0-9 NSS 1..2
            vht[10..12].copy_from_slice(&0x2000u16.to_le_bytes()); // Extended NSS BW Capable
            frame[pos..pos+2].copy_from_slice(&[191, 12]);
            frame[pos+2..pos+14].copy_from_slice(&vht);
            pos += 14;
        }
        if include_he {
            let payload_len = if he_160 { 30usize } else { 26usize };
            frame[pos..pos+3].copy_from_slice(&[255, payload_len as u8, 35]);
            let body = &mut frame[pos+3..pos+2+payload_len];
            body.fill(0);
            // HE MAC Capabilities (6 bytes, matching AX211 iwlmvm)
            body[0..6].copy_from_slice(&[0x01, 0x78, 0x20, 0x8a, 0xc0, 0xab]);
            // HE PHY Capabilities (11 bytes, offset 6..17, matching AX211 iwlmvm with PPE Present)
            let width_byte = if self.channel > 14 {
                0x04 | (u8::from(he_160) << 3) // 40/80 MHz in 5GHz (+ 160 MHz)
            } else {
                u8::from(cfg.width >= 1) << 1 // 40 MHz in 2.4GHz
            };
            body[6..17].copy_from_slice(&[width_byte, 0x3f, 0x4e, 0x09, 0xfd, 0x09, 0x8c, 0x16, 0x0f, 0xfc, 0x01]);
            // Supported HE-MCS <=80 MHz (offset 17..21): 2 NSS MCS 0..11
            body[17..19].copy_from_slice(&0xfffau16.to_le_bytes());
            body[19..21].copy_from_slice(&0xfffau16.to_le_bytes());
            let ppe_off = if he_160 {
                // Supported HE-MCS 160 MHz (offset 21..25): 2 NSS MCS 0..11
                body[21..23].copy_from_slice(&0xfffau16.to_le_bytes());
                body[23..25].copy_from_slice(&0xfffau16.to_le_bytes());
                25
            } else {
                21
            };
            // PPE Thresholds (4 bytes, matching AX211 iwlmvm)
            body[ppe_off..ppe_off+4].copy_from_slice(&[0x61, 0x1c, 0xc7, 0x71]);
            pos += 2 + payload_len;
            frame[pos..pos+IE255_137.len()].copy_from_slice(&IE255_137);
            pos += IE255_137.len();
        }
        if include_5g_reg {
            frame[pos..pos+IE59_OP_CLASSES.len()].copy_from_slice(&IE59_OP_CLASSES);
            pos += IE59_OP_CLASSES.len();
        }
        if include_wmm {
            // WMM Info Element: OUI 00:50:f2, type 2, subtype 0, version 1, qos_info 0
            frame[pos..pos+9].copy_from_slice(&[221, 7, 0x00, 0x50, 0xf2, 2, 0, 1, 0]);
            pos += 9;
        }
        let _ = pos;
        Some(required)
    }

    pub fn authentication(&self, station: [u8;6]) -> [u8;30] {
        let mut frame = [0;30];
        frame[0] = 0xb0;
        frame[4..10].copy_from_slice(&self.bssid);
        frame[10..16].copy_from_slice(&station);
        frame[16..22].copy_from_slice(&self.bssid);
        frame[26] = 1; // Open System authentication request, transaction 1.
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn association_uses_the_selected_bssid_ssid_and_rsn() {
        let mut beacon = [0u8; 68];
        beacon[0] = 0x80;
        beacon[16..22].copy_from_slice(&[1,2,3,4,5,6]);
        beacon[34] = 0x11;
        beacon[36..46].copy_from_slice(&[0,3,65,66,67,1,3,12,24,48]);
        beacon[46..].copy_from_slice(&Bss::STATION_RSN);
        let bss = Bss::parse(&beacon, 36).unwrap();
        assert_eq!(bss.legacy_rate_config(0), None);
        let config = bss.legacy_rate_config(3).unwrap();
        assert_eq!(config[6], 3);
        assert_eq!(u16::from_le_bytes(config[10..12].try_into().unwrap()), 0x150);
        let mut output = [0; 60];
        assert_eq!(bss.association_request([7;6], &mut output[..59]), None);
        assert_eq!(bss.association_request([7;6], &mut output), Some(60));
        assert_eq!(output[4..10], bss.bssid);
        assert_eq!(output[10..16], [7;6]);
        assert_eq!(output[28..38], beacon[36..46]);
        assert_eq!(&output[38..], bss.advertised_rsn());
    }

    #[test]
    fn management_reply_checks_peer_transaction_and_status() {
        let mut response = [0; 30];
        let station = [2; 6];
        let ap = [4; 6];
        response[0] = 0xb0;
        response[4..10].copy_from_slice(&station);
        response[10..16].copy_from_slice(&ap);
        response[16..22].copy_from_slice(&ap);
        response[26] = 2;
        assert_eq!(management_reply(&response, station, ap), Some(ManagementReply::Authenticated));
        assert_eq!(management_reply(&response, station, [6; 6]), None);
        response[26] = 1;
        assert_eq!(management_reply(&response, station, ap), None);
        response[0] = 0x10;
        response[26] = 17;
        assert_eq!(management_reply(&response, station, ap), Some(ManagementReply::AssociationRejected(17)));
        response[26] = 0;
        response[28..].copy_from_slice(&0xc123u16.to_le_bytes());
        assert_eq!(management_reply(&response, station, ap), Some(ManagementReply::Associated { aid: 0x123 }));
        assert_eq!(management_reply(&response[..29], station, ap), None);
    }

    #[test]
    fn negotiated_suites_and_management_protection() {
        let mut rsn = [1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];
        assert!(supports_psk(&rsn));
        rsn[18] = 64;
        assert!(!supports_psk(&rsn));
        assert!(!supports_psk(&rsn[..17]));
        rsn[6] = 255;
        assert!(!supports_psk(&rsn));
    }
}

const EAPOL_SNAP: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];

/// Extract a pre-key EAPOL packet sent by the selected authenticator.
pub fn received_eapol(frame: &[u8], padded: bool, ap: [u8; 6], station: [u8; 6]) -> Option<&[u8]> {
    let hdr = frame.first_chunk::<24>()?;
    if !matches!(hdr[0], 8 | 0x88) || hdr[1] & 0x47 != 2 || hdr[22] & 15 != 0
        || hdr[4..10] != station || hdr[10..16] != ap { return None; }
    let qos = hdr[0] == 0x88;
    if qos && *frame.get(24)? & 0x80 != 0 { return None; }
    let start = 24 + usize::from(qos) * 2 + usize::from(qos && hdr[1] & 0x80 != 0) * 4 + usize::from(padded) * 2;
    let packet = frame.get(start..)?.strip_prefix(&EAPOL_SNAP)?;
    let len = u16::from_be_bytes(packet.get(2..4)?.try_into().ok()?);
    packet.get(..4 + usize::from(len))
}

pub fn eapol_to_ap(ap: [u8; 6], station: [u8; 6], packet: &[u8], frame: &mut [u8]) -> Option<usize> {
    station_data(ap, station, ap, [0x88, 0x8e], packet, false, frame)
}

/// Encapsulate an EAPOL handshake frame as a QoS Data (TID 7, unencrypted) 802.11 frame,
/// matching Linux mac80211/iwlmvm (`0x88, 0x01`, QoS control `0x0007`).
pub fn eapol_to_ap_qos(ap: [u8; 6], station: [u8; 6], packet: &[u8], frame: &mut [u8]) -> Option<usize> {
    let out = frame.get_mut(..34usize.checked_add(packet.len())?)?;
    out[..26].fill(0);
    out[..2].copy_from_slice(&[0x88, 0x01]); // QoS Data, ToDS, Unprotected
    out[4..10].copy_from_slice(&ap);
    out[10..16].copy_from_slice(&station);
    out[16..22].copy_from_slice(&ap);
    out[24] = 7; // TID 7 (Voice / EAPOL priority, matching mac80211)
    out[26..32].copy_from_slice(&EAPOL_SNAP[..6]);
    out[32..34].copy_from_slice(&[0x88, 0x8e]);
    out[34..].copy_from_slice(packet);
    Some(out.len())
}

/// Encapsulate an Ethernet II packet for transmission through the associated AP.
/// The firmware inserts the CCMP header and MIC for protected data frames.
pub fn ethernet_to_ap(ap: [u8; 6], station: [u8; 6], ethernet: &[u8], frame: &mut [u8]) -> Option<usize> {
    let (header, payload) = ethernet.split_first_chunk::<14>()?;
    if header[6..12] != station || u16::from_be_bytes([header[12], header[13]]) < 0x600 { return None; }
    station_data(ap, station, header[..6].try_into().ok()?, [header[12], header[13]], payload, true, frame)
}

fn station_data(ap: [u8; 6], station: [u8; 6], destination: [u8; 6], protocol: [u8; 2],
                packet: &[u8], protected: bool, frame: &mut [u8]) -> Option<usize> {
    let out = frame.get_mut(..32usize.checked_add(packet.len())?)?;
    out[..24].fill(0);
    out[..2].copy_from_slice(&[8, if protected { 0x41 } else { 1 }]);
    out[4..10].copy_from_slice(&ap);
    out[10..16].copy_from_slice(&station);
    out[16..22].copy_from_slice(&destination);
    out[24..30].copy_from_slice(&EAPOL_SNAP[..6]);
    out[30..32].copy_from_slice(&protocol);
    out[32..].copy_from_slice(packet);
    Some(out.len())
}

#[test]
fn ethernet_broadcast_is_sent_through_ap_with_pairwise_protection() {
    let mut ethernet = [0xff; 18];
    ethernet[6..12].fill(2);
    ethernet[12..14].copy_from_slice(&[8, 0]);
    let mut frame = [0; 36];
    assert_eq!(ethernet_to_ap([4;6], [2;6], &ethernet, &mut frame), Some(36));
    assert_eq!(frame[..2], [8, 0x41]);
    assert_eq!(frame[4..10], [4;6]);
    assert_eq!(frame[16..22], [0xff;6]);
    assert_eq!(&frame[30..], &ethernet[12..]);
}

#[test]
fn qos_eapol_skips_hardware_padding_and_excludes_trailer() {
    let mut rx = [0; 48];
    rx[..2].copy_from_slice(&[0x88, 2]);
    rx[4..10].fill(2);
    rx[10..16].fill(4);
    rx[28..36].copy_from_slice(&EAPOL_SNAP);
    rx[36..42].copy_from_slice(&[2, 3, 0, 2, 7, 8]);
    assert_eq!(received_eapol(&rx, true, [4;6], [2;6]), Some(&rx[36..42]));
    assert_eq!(received_eapol(&rx, false, [4;6], [2;6]), None);
    assert_eq!(received_eapol(&rx, true, [6;6], [2;6]), None);
}

/// Protected data addressed to this station may need to stay in the RX ring
/// until the network consumer frees a slot. Management and completion traffic
/// need no Ethernet queue capacity.
pub fn addressed_ap_data(mpdu: &[u8], ap: [u8; 6], station: [u8; 6]) -> bool {
    let Some(h) = mpdu.first_chunk::<24>() else { return false };
    matches!(h[0], 8 | 0x88) && h[1] & 0x47 == 0x42 && h[22] & 15 == 0
        && h[10..16] == ap
        && (h[4..10] == station || (h[4] & 1 != 0 && h[16..22] != station))
}

/// Decapsulate a firmware-authenticated CCMP data frame. Track packet numbers
/// separately for each traffic identifier and each installed receive key.
pub fn ethernet_from_ap(mpdu: &[u8], padded: bool, status: u32, ap: [u8; 6], station: [u8; 6],
                        group_key: u8, counters: &mut [[u64; 16]; 2], out: &mut [u8]) -> Option<usize> {
    let h = mpdu.first_chunk::<24>()?;
    if status & 0xf43 != 0xa43 || !addressed_ap_data(mpdu, ap, station) { return None; }
    let group = h[4] & 1 != 0;
    let qos = h[0] == 0x88;
    let tid = if qos { let q = *mpdu.get(24)?; if q & 0x80 != 0 { return None; } q & 15 } else { 0 };
    let start = 24 + usize::from(qos)*2 + usize::from(qos && h[1] & 0x80 != 0)*4;
    let iv = mpdu.get(start..start+8)?;
    if iv[3] & 0x3f != 0x20 || iv[3] >> 6 != if group {group_key} else {0} { return None; }
    let pn = u64::from_le_bytes([iv[0],iv[1],iv[4],iv[5],iv[6],iv[7],0,0]);
    let last = &mut counters[usize::from(group)][usize::from(tid)];
    if pn <= *last { return None; }
    let payload = mpdu.get(start+8+usize::from(padded)*2..)?.strip_prefix(&EAPOL_SNAP[..6])?;
    if payload.len()<2 || payload[..2] == [0x88, 0x8e] { return None; }
    let out = out.get_mut(..12+payload.len())?;
    out[..6].copy_from_slice(&h[4..10]);
    out[6..12].copy_from_slice(&h[16..22]);
    out[12..].copy_from_slice(payload);
    *last = pn;
    Some(out.len())
}

#[test]
fn ccmp_receive_requires_verified_mic_and_fresh_packet_number() {
    let mut mpdu = [0; 45];
    mpdu[0..2].copy_from_slice(&[8,0x42]);
    mpdu[4..10].fill(2);
    mpdu[10..16].fill(4);
    mpdu[16..22].fill(6);
    mpdu[24] = 12;
    mpdu[27] = 0x20;
    mpdu[32..38].copy_from_slice(&EAPOL_SNAP[..6]);
    mpdu[38..40].copy_from_slice(&[8,0]);
    let mut counters = [[0;16];2];
    let mut out = [0; 24];
    let mut receive = |status| ethernet_from_ap(&mpdu, false, status,[4;6],[2;6],1,&mut counters,&mut out);
    assert_eq!(receive(0xa03), None);
    assert_eq!(receive(0xa43), Some(19));
    assert_eq!(receive(0xa43), None);
    assert_eq!(out[..6], [2;6]);
    assert_eq!(out[6..12], [6;6]);
}

#[test]
fn rx_backpressure_only_applies_to_addressed_data() {
    let mut header = [0; 24];
    header[..2].copy_from_slice(&[0x88, 0x42]);
    header[4..10].fill(2);
    header[10..16].fill(4);
    assert!(addressed_ap_data(&header, [4;6], [2;6]));
    assert!(!addressed_ap_data(&header, [4;6], [6;6]));
    header[4..10].fill(0xff);
    assert!(addressed_ap_data(&header, [4;6], [2;6]));
    // The AP reflects group traffic onto the wireless segment. A station
    // must not deliver its own outbound broadcast as incoming Ethernet.
    header[16..22].fill(2);
    assert!(!addressed_ap_data(&header, [4;6], [2;6]));
    header[16..22].fill(6);
    assert!(addressed_ap_data(&header, [4;6], [2;6]));
    header[0] = 0xb0;
    assert!(!addressed_ap_data(&header, [4;6], [2;6]));
}

/// Encapsulate an Ethernet II packet as a QoS Data (TID 0) 802.11 frame.
/// The firmware inserts the CCMP header and MIC for protected data frames.
pub fn ethernet_to_ap_qos(ap: [u8; 6], station: [u8; 6], ethernet: &[u8], frame: &mut [u8]) -> Option<usize> {
    let (header, payload) = ethernet.split_first_chunk::<14>()?;
    if header[6..12] != station || u16::from_be_bytes([header[12], header[13]]) < 0x600 { return None; }
    let out = frame.get_mut(..34usize.checked_add(payload.len())?)?;
    out[..26].fill(0);
    out[..2].copy_from_slice(&[0x88, 0x41]); // QoS Data, ToDS, Protected
    out[4..10].copy_from_slice(&ap);
    out[10..16].copy_from_slice(&station);
    out[16..22].copy_from_slice(&header[..6]);
    // bytes 24..26 = QoS Control = 0x0000 (TID 0, Normal Ack)
    out[26..32].copy_from_slice(&EAPOL_SNAP[..6]);
    out[32..34].copy_from_slice(&header[12..14]);
    out[34..].copy_from_slice(payload);
    Some(out.len())
}

/// Return true if an Ethernet frame is an unfragmented IPv4 TCP or UDP datagram
/// eligible for Intel AX211/BZ hardware TX L4 checksum offload (`TX_CMD_OFFLD_L4_EN`).
pub fn is_ipv4_l4_csum_frame(ethernet: &[u8]) -> bool {
    if ethernet.len() < 34 || ethernet[12..14] != [0x08, 0x00] {
        return false;
    }
    let ip = &ethernet[14..];
    if (ip[0] >> 4) != 4 {
        return false;
    }
    let ihl = usize::from(ip[0] & 0x0f) * 4;
    if ihl < 20 || ip.len() < ihl {
        return false;
    }
    let total_len = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if total_len < ihl || total_len > ip.len() {
        return false;
    }
    if (u16::from_be_bytes([ip[6], ip[7]]) & 0x3fff) != 0 {
        return false;
    }
    let l4_len = total_len - ihl;
    match ip[9] {
        6 => l4_len >= 20,
        17 => l4_len >= 8,
        _ => false,
    }
}

/// Encapsulate 2+ unicast Ethernet frames into a single IEEE 802.11 QoS A-MSDU
/// (ToDS, Protected, TID 0, QoS Control bit 7 = A-MSDU Present, Addr3 = BSSID).
pub fn ethernet_amsdu_to_ap(ap: [u8; 6], station: [u8; 6], frames: &[&[u8]], out: &mut [u8]) -> Option<usize> {
    ethernet_amsdu_to_ap_csum(ap, station, frames, false, out)
}

/// Encapsulate 2+ unicast Ethernet frames into a QoS A-MSDU, optionally clearing
/// each subframe's IPv4 header checksum when hardware `TX_CMD_OFFLD_L3_EN` is enabled.
pub fn ethernet_amsdu_to_ap_csum(
    ap: [u8; 6],
    station: [u8; 6],
    frames: &[&[u8]],
    zero_ipv4_csum: bool,
    out: &mut [u8],
) -> Option<usize> {
    if frames.len() < 2 || out.len() < 26 {
        return None;
    }
    out[..26].fill(0);
    out[..2].copy_from_slice(&[0x88, 0x41]); // QoS Data, ToDS, Protected
    out[4..10].copy_from_slice(&ap);
    out[10..16].copy_from_slice(&station);
    out[16..22].copy_from_slice(&ap); // IEEE 802.11 Table 9-30: ToDS A-MSDU Addr3 = BSSID
    out[24] = 0x80; // TID 0 | A-MSDU Present
    let mut pos = 26usize;
    for (idx, ethernet) in frames.iter().enumerate() {
        let (header, payload) = ethernet.split_first_chunk::<14>()?;
        if (header[0] & 1) != 0
            || header[6..12] != station
            || u16::from_be_bytes([header[12], header[13]]) < 0x600
        {
            return None;
        }
        let msdu_len = 8usize.checked_add(payload.len())?;
        if msdu_len > usize::from(u16::MAX) {
            return None;
        }
        let sub_len = 14usize.checked_add(msdu_len)?;
        let pad = if idx + 1 < frames.len() { (4 - (sub_len % 4)) % 4 } else { 0 };
        let end = pos.checked_add(sub_len)?.checked_add(pad)?;
        if end > out.len() {
            return None;
        }
        out[pos..pos + 6].copy_from_slice(&header[..6]);
        out[pos + 6..pos + 12].copy_from_slice(&header[6..12]);
        out[pos + 12..pos + 14].copy_from_slice(&(msdu_len as u16).to_be_bytes());
        out[pos + 14..pos + 20].copy_from_slice(&EAPOL_SNAP[..6]);
        out[pos + 20..pos + 22].copy_from_slice(&header[12..14]);
        out[pos + 22..pos + 22 + payload.len()].copy_from_slice(payload);
        if zero_ipv4_csum && header[12..14] == [0x08, 0x00] && payload.len() >= 20 {
            out[pos + 22 + 10..pos + 22 + 12].fill(0);
        }
        if pad > 0 {
            out[pos + sub_len..end].fill(0);
        }
        pos = end;
    }
    Some(pos)
}

/// Apply AP WMM EDCA parameters, protection flags, short slot, and HE params to
/// `LINK_CONFIG_CMD` (matching `iwlmvm` v7 wire layout).
/// Returns the `modify_mask` bits populated beyond `ACTIVE | RATES_INFO`.
pub fn apply_bss_to_link(link: &mut [u8; 208], bss: &Bss) -> u32 {
    let mut mask = 0u32;
    if bss.channel > 14 {
        // cck_short_preamble (44..48) = 0 on 5 GHz, short_slot (48..52) = 1 (matching iwlmvm)
        link[44..48].copy_from_slice(&0u32.to_le_bytes());
        link[48..52].copy_from_slice(&1u32.to_le_bytes());
        mask |= 1 << 1; // LINK_CONTEXT_MODIFY_RATES_INFO
    }
    if bss.ht_supported || bss.vht_supported || bss.he_supported {
        // protection_flags at offset 52..56: HT_PROT (BIT(1)) | FAT_PROT (BIT(2)) = 6
        link[52..56].copy_from_slice(&6u32.to_le_bytes());
        mask |= 1 << 2; // LINK_CONTEXT_MODIFY_PROTECT_FLAGS
    }
    if let Some(acs) = bss.wmm_ac {
        // qos_flags = MAC_QOS_FLG_UPDATE (1) | MAC_QOS_FLG_TGN (2) = 3
        link[56..60].copy_from_slice(&3u32.to_le_bytes());
        for (idx, ac) in acs.iter().enumerate() {
            let off = 60 + idx * 8;
            link[off..off + 2].copy_from_slice(&ac.cw_min.to_le_bytes());
            link[off + 2..off + 4].copy_from_slice(&ac.cw_max.to_le_bytes());
            link[off + 4] = ac.aifsn;
            link[off + 5] = 1u8 << idx;
            link[off + 6..off + 8].copy_from_slice(&ac.txop_us.to_le_bytes());
        }
        mask |= 1 << 3; // LINK_CONTEXT_MODIFY_QOS_PARAMS
    }
    if matches!(bss.channel_config().mode, WifiMode::He) {
        // htc_trig_based_pkt_ext (100): 4 = 16us
        link[100] = 4;
        // trig_based_txf[4] (104..136): default HE MU EDCA/UORA params matching iwlmvm
        for idx in 0..4 {
            let off = 104 + idx * 8;
            link[off..off + 8].copy_from_slice(&[10, 0, 10, 0, 15, 0, 0, 0]);
        }
        // frame_time_rts_th (146..148): 1023 = TXOP duration RTS disabled
        link[146..148].copy_from_slice(&1023u16.to_le_bytes());
        // flags (148..152): BIT(1) = LINK_FLG_RU_2MHZ_BLOCK / default HE flag matching iwlmvm
        let mut flags = 2u32;
        // bss_color (165): 11ax AP BSS color used by HW HE-SIG-A RX filter
        link[165] = bss.he_bss_color & 0x3f;
        // ul_mu_data_disable (167): 1 (matching iwlmvm)
        link[167] = 1;
        if bss.he_bss_color_disabled || bss.he_bss_color == 0 {
            flags |= 1;
        }
        mask |= 1 << 6; // LINK_CONTEXT_MODIFY_BSS_COLOR_DISABLE (explicitly set enabled/disabled)
        link[148..152].copy_from_slice(&flags.to_le_bytes());
        mask |= 1 << 5; // LINK_CONTEXT_MODIFY_HE_PARAMS
    }
    mask
}

/// Build `STA_CONFIG_CMD v2` (104 bytes) with QoS/A-MPDU/HE parameters when associated.
pub fn sta_config_cmd(
    bssid: [u8; 6],
    aid: u16,
    mfp: bool,
    bss: Option<&Bss>,
) -> [u8; 104] {
    let mut peer = [0u8; 104];
    peer[8..14].copy_from_slice(&bssid);
    peer[16..22].copy_from_slice(&bssid);
    // For a client station talking to an AP peer, Linux iwlmvm sets peer assoc_id = 0
    // (the station's own AID lives in MAC_CONFIG_CMD).
    peer[36] = u8::from(mfp);
    if let Some(bss) = bss
        && aid != 0
        && (bss.ht_supported || bss.vht_supported || bss.he_supported)
    {
        // mimo = 1 (offset 40..44) when 2x2 MIMO is negotiated
        if bss.ht_rx_nss >= 2 || bss.vht_supported || bss.he_supported {
            peer[40..44].copy_from_slice(&1u32.to_le_bytes());
        }
        // ack_enabled (offset 48..52): 0 (matching iwlmvm; NIC sets nic_not_ack_enabled = 1)
        // tx_ampdu_spacing (offset 56..60): 0..=7 (IEEE 802.11 minimum MPDU start spacing)
        peer[56..60].copy_from_slice(&u32::from(bss.ht_ampdu_spacing.min(7)).to_le_bytes());
        // tx_ampdu_max_size (offset 60..64): 9 for HE (1024K), 7 for VHT, ht_ampdu_exp for HT
        let ampdu_exp = if matches!(bss.channel_config().mode, WifiMode::He) {
            9u32
        } else if bss.vht_supported {
            7u32
        } else {
            u32::from(bss.ht_ampdu_exp.min(3))
        };
        peer[60..64].copy_from_slice(&ampdu_exp.to_le_bytes());
        // sp_length (offset 64..68): WMM service period length (128 = unlimited, matching Linux)
        if bss.wmm_supported || bss.ht_supported {
            peer[64..68].copy_from_slice(&128u32.to_le_bytes());
        }
        if matches!(bss.channel_config().mode, WifiMode::He) {
            // pkt_ext (offset 72..92): HE 16us packet extension (matching iwlmvm)
            peer[72..92].copy_from_slice(&[
                7, 0, 7, 0, 7, 0, 7, 0, 7, 7,
                7, 0, 7, 0, 7, 0, 7, 0, 7, 7,
            ]);
            // htc_flags (offset 92..96): 0x71 (HE HTC support flags, matching iwlmvm)
            peer[92..96].copy_from_slice(&0x71u32.to_le_bytes());
        }
    }
    peer
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddbaRequest {
    pub dialog_token: u8,
    pub tid: u8,
    pub buf_size: u16,
    pub timeout: u16,
    pub ssn: u16,
}

/// Parse an incoming IEEE 802.11 Block Ack ADDBA Request action frame from the AP.
pub fn parse_addba_request(frame: &[u8], station: [u8; 6], ap: [u8; 6]) -> Option<AddbaRequest> {
    if frame.len() < 33 || frame[0] != 0xd0 || frame[4..10] != station || frame[10..16] != ap {
        return None;
    }
    // Action category 3 = Block Ack, Action 0 = ADDBA Request
    if frame[24] != 3 || frame[25] != 0 {
        return None;
    }
    let dialog_token = frame[26];
    let capab = u16::from_le_bytes([frame[27], frame[28]]);
    let immediate = (capab >> 1) & 1 != 0;
    if !immediate {
        return None;
    }
    let tid = ((capab >> 2) & 0x0f) as u8;
    let buf_size = (capab >> 6) & 0x03ff;
    let timeout = u16::from_le_bytes([frame[29], frame[30]]);
    let ssn = u16::from_le_bytes([frame[31], frame[32]]) >> 4;
    Some(AddbaRequest {
        dialog_token,
        tid,
        buf_size,
        timeout,
        ssn,
    })
}

/// Build an IEEE 802.11 Block Ack ADDBA Response action frame (33 bytes for HT/VHT,
/// or 36 bytes including the ADDBA Extension IE for HE windows > 64).
pub fn build_addba_response(
    ap: [u8; 6],
    station: [u8; 6],
    req: AddbaRequest,
    win_size: u16,
) -> ([u8; 36], usize) {
    let mut frame = [0u8; 36];
    frame[0] = 0xd0; // Action
    frame[4..10].copy_from_slice(&ap);
    frame[10..16].copy_from_slice(&station);
    frame[16..22].copy_from_slice(&ap);
    frame[24] = 3; // Block Ack
    frame[25] = 1; // ADDBA Response
    frame[26] = req.dialog_token;
    // bytes 27..29 = status 0 (Success)
    // Bit 0 = A-MSDU Supported (1, matching iwlmvm with 12 KiB RX buffers),
    // Bit 1 = Immediate BA (1), Bits 2..5 = TID, Bits 6..15 = Buffer Size
    let capab: u16 = 1 | (1 << 1) | (u16::from(req.tid & 0x0f) << 2) | ((win_size & 0x03ff) << 6);
    frame[29..31].copy_from_slice(&capab.to_le_bytes());
    frame[31..33].copy_from_slice(&req.timeout.to_le_bytes());
    if win_size > 64 {
        // ADDBA Extension IE (ID 159, len 1, No-Fragmentation = 1), matching Linux mac80211 HE ADDBA
        frame[33..36].copy_from_slice(&[159, 1, 1]);
        (frame, 36)
    } else {
        (frame, 33)
    }
}

/// Decapsulate an authenticated CCMP A-MSDU QoS Data frame (`mpdu[24] & 0x80 != 0`)
/// into zero or more Ethernet II frames via `emit`. Returns `(tid, sn, pn, emitted)`.
pub fn decapsulate_amsdu(
    mpdu: &[u8],
    padded: bool,
    status: u32,
    ap: [u8; 6],
    station: [u8; 6],
    min_pn: u64,
    scratch: &mut [u8],
    mut emit: impl FnMut(&[u8]),
) -> Option<(u8, u16, u64, usize)> {
    let h = mpdu.first_chunk::<24>()?;
    if status & 0xf43 != 0xa43 || !addressed_ap_data(mpdu, ap, station) {
        return None;
    }
    if h[4] & 1 != 0 || h[0] != 0x88 {
        return None;
    }
    let q = *mpdu.get(24)?;
    if q & 0x80 == 0 {
        return None;
    }
    let tid = q & 15;
    let sn = u16::from_le_bytes([h[22], h[23]]) >> 4;
    let start = 26 + usize::from(h[1] & 0x80 != 0) * 4;
    let iv = mpdu.get(start..start + 8)?;
    if iv[3] & 0x3f != 0x20 || iv[3] >> 6 != 0 {
        return None;
    }
    let pn = u64::from_le_bytes([iv[0], iv[1], iv[4], iv[5], iv[6], iv[7], 0, 0]);
    if pn <= min_pn {
        return None;
    }
    let body = mpdu.get(start + 8 + usize::from(padded) * 2..)?;
    let mut off = 0usize;
    let mut emitted = 0usize;
    while off + 14 <= body.len() {
        let sf_hdr = &body[off..off + 14];
        let sf_len = usize::from(u16::from_be_bytes([sf_hdr[12], sf_hdr[13]]));
        if sf_len < 8 || off + 14 + sf_len > body.len() {
            break;
        }
        let sf_body = &body[off + 14..off + 14 + sf_len];
        if let Some(payload) = sf_body.strip_prefix(&EAPOL_SNAP[..6])
            && payload.len() >= 2
            && payload[..2] != [0x88, 0x8e]
            && let Some(out) = scratch.get_mut(..12 + payload.len())
        {
            out[..6].copy_from_slice(&sf_hdr[0..6]);
            out[6..12].copy_from_slice(&sf_hdr[6..12]);
            out[12..].copy_from_slice(payload);
            emit(out);
            emitted += 1;
        }
        let next = (off + 14 + sf_len).next_multiple_of(4);
        if next <= off {
            break;
        }
        off = next;
    }
    Some((tid, sn, pn, emitted))
}

/// Decapsulate a firmware-authenticated CCMP unicast QoS data frame without
/// advancing the monotonic replay counter yet, returning `(tid, sn, pn, len)`
/// so an active Block Ack reorder buffer can deliver frames strictly in order.
/// When `hw_amsdu` is true, the AX211 hardware already de-aggregated an A-MSDU
/// subframe into a single 802.11+SNAP frame while leaving the QoS A-MSDU bit set.
/// When `allow_same_pn` is true (subframe index > 0 of a hardware-split A-MSDU),
/// equal packet numbers are permitted.
pub fn decapsulate_qos_mpdu(
    mpdu: &[u8],
    padded: bool,
    status: u32,
    ap: [u8; 6],
    station: [u8; 6],
    min_pn: u64,
    hw_amsdu: bool,
    allow_same_pn: bool,
    out: &mut [u8],
) -> Option<(u8, u16, u64, usize)> {
    let h = mpdu.first_chunk::<24>()?;
    if status & 0xf43 != 0xa43 || !addressed_ap_data(mpdu, ap, station) {
        return None;
    }
    if h[4] & 1 != 0 || h[0] != 0x88 {
        return None;
    }
    let q = *mpdu.get(24)?;
    if !hw_amsdu && q & 0x80 != 0 {
        return None;
    }
    let tid = q & 15;
    let sn = u16::from_le_bytes([h[22], h[23]]) >> 4;
    let start = 26 + usize::from(h[1] & 0x80 != 0) * 4;
    let iv = mpdu.get(start..start + 8)?;
    if iv[3] & 0x3f != 0x20 || iv[3] >> 6 != 0 {
        return None;
    }
    let pn = u64::from_le_bytes([iv[0], iv[1], iv[4], iv[5], iv[6], iv[7], 0, 0]);
    if allow_same_pn {
        if pn < min_pn {
            return None;
        }
    } else if pn <= min_pn {
        return None;
    }
    let payload = mpdu
        .get(start + 8 + usize::from(padded) * 2..)?
        .strip_prefix(&EAPOL_SNAP[..6])?;
    if payload.len() < 2 || payload[..2] == [0x88, 0x8e] {
        return None;
    }
    let out = out.get_mut(..12 + payload.len())?;
    out[..6].copy_from_slice(&h[4..10]);
    out[6..12].copy_from_slice(&h[16..22]);
    out[12..].copy_from_slice(payload);
    Some((tid, sn, pn, out.len()))
}

pub fn decapsulate_for_reorder(
    mpdu: &[u8],
    padded: bool,
    status: u32,
    ap: [u8; 6],
    station: [u8; 6],
    min_pn: u64,
    out: &mut [u8],
) -> Option<(u8, u16, u64, usize)> {
    decapsulate_qos_mpdu(mpdu, padded, status, ap, station, min_pn, false, false, out)
}

pub const REORDER_SLOTS: usize = 256;

struct ReorderEntry {
    occupied: bool,
    pn: u64,
    ts_ns: u64,
    len: u16,
    data: [u8; 1514],
    extra: alloc::vec::Vec<alloc::vec::Vec<u8>>,
}

impl ReorderEntry {
    fn empty() -> Self {
        Self {
            occupied: false,
            pn: 0,
            ts_ns: 0,
            len: 0,
            data: [0; 1514],
            extra: alloc::vec::Vec::new(),
        }
    }
}

/// 256-slot IEEE 802.11 Block Ack RX reorder buffer for one TID (heap-backed).
pub struct RxReorder {
    pub active: bool,
    pub tid: u8,
    pub head_sn: u16,
    pub win_size: u16,
    stored: usize,
    entries: alloc::vec::Vec<ReorderEntry>,
}

impl RxReorder {
    pub fn new() -> Self {
        let mut entries = alloc::vec::Vec::with_capacity(REORDER_SLOTS);
        entries.resize_with(REORDER_SLOTS, ReorderEntry::empty);
        Self {
            active: false,
            tid: 0,
            head_sn: 0,
            win_size: REORDER_SLOTS as u16,
            stored: 0,
            entries,
        }
    }

    pub fn start(&mut self, tid: u8, ssn: u16, win_size: u16) {
        self.clear();
        self.active = true;
        self.tid = tid;
        self.head_sn = ssn & 0x0fff;
        self.win_size = win_size.clamp(1, REORDER_SLOTS as u16);
    }

    pub fn clear(&mut self) {
        for e in &mut self.entries {
            e.occupied = false;
            e.extra.clear();
        }
        self.stored = 0;
        self.active = false;
    }

    #[inline]
    fn sn_diff(a: u16, b: u16) -> u16 {
        a.wrapping_sub(b) & 0x0fff
    }

    #[inline]
    fn sn_less(a: u16, b: u16) -> bool {
        let d = b.wrapping_sub(a) & 0x0fff;
        d != 0 && d < 2048
    }

    fn emit_slot(entry: &mut ReorderEntry, last_pn: &mut u64, emit: &mut impl FnMut(&[u8])) -> usize {
        entry.occupied = false;
        let len = usize::from(entry.len);
        let mut count = 0usize;
        if entry.pn > *last_pn {
            *last_pn = entry.pn;
            emit(&entry.data[..len]);
            count += 1;
            for sub in entry.extra.drain(..) {
                emit(&sub);
                count += 1;
            }
        } else {
            entry.extra.clear();
        }
        count
    }

    /// Release any contiguous frames starting at `head_sn`.
    fn drain_contiguous(&mut self, last_pn: &mut u64, emit: &mut impl FnMut(&[u8])) -> usize {
        let mut released = 0usize;
        while self.stored > 0 {
            let idx = usize::from(self.head_sn) % REORDER_SLOTS;
            if !self.entries[idx].occupied {
                break;
            }
            self.stored -= 1;
            released += Self::emit_slot(&mut self.entries[idx], last_pn, emit);
            self.head_sn = (self.head_sn + 1) & 0x0fff;
        }
        released
    }

    /// Hardware-assisted reorder matching Linux `iwl_mvm_reorder` (`mvm/rxmq.c`):
    /// uses hardware `nssn` to immediately release frames and handles hardware-split
    /// A-MSDU subframes that share the same `(sn, pn)`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_with_nssn(
        &mut self,
        sn: u16,
        nssn: u16,
        pn: u64,
        bytes: &[u8],
        now_ns: u64,
        hw_amsdu: bool,
        last_subframe: bool,
        allow_same_pn: bool,
        last_pn: &mut u64,
        mut emit: impl FnMut(&[u8]),
    ) {
        let sn = sn & 0x0fff;
        let nssn = nssn & 0x0fff;
        if bytes.len() > 1514 {
            return;
        }
        // Fast path (matching mvm/rxmq.c:878-900): no buffered holes and allowed by nssn or head_sn.
        if self.stored == 0 && (Self::sn_less(sn, nssn) || sn == self.head_sn) {
            let pn_ok = if allow_same_pn { pn >= *last_pn } else { pn > *last_pn };
            if pn_ok {
                *last_pn = pn;
                emit(bytes);
            }
            if !hw_amsdu || last_subframe {
                self.head_sn = if Self::sn_less(sn, nssn) {
                    nssn
                } else {
                    (self.head_sn + 1) & 0x0fff
                };
            }
            return;
        }
        let diff = Self::sn_diff(sn, self.head_sn);
        // Old/duplicate frame behind head_sn (in the upper half of mod-4096 space).
        if diff >= 2048 {
            return;
        }
        // Frame past the end of the reorder window: advance head_sn to bring it in.
        if diff >= self.win_size {
            let target_head = sn.wrapping_sub(self.win_size - 1) & 0x0fff;
            while self.head_sn != target_head {
                let idx = usize::from(self.head_sn) % REORDER_SLOTS;
                if self.entries[idx].occupied {
                    self.stored -= 1;
                    let _ = Self::emit_slot(&mut self.entries[idx], last_pn, &mut emit);
                }
                self.head_sn = (self.head_sn + 1) & 0x0fff;
            }
            let _ = self.drain_contiguous(last_pn, &mut emit);
        }
        let idx = usize::from(sn) % REORDER_SLOTS;
        if !self.entries[idx].occupied {
            self.entries[idx].occupied = true;
            self.entries[idx].pn = pn;
            self.entries[idx].ts_ns = now_ns;
            self.entries[idx].len = bytes.len() as u16;
            self.entries[idx].data[..bytes.len()].copy_from_slice(bytes);
            self.entries[idx].extra.clear();
            self.stored += 1;
        } else if hw_amsdu && self.entries[idx].pn == pn {
            self.entries[idx].extra.push(bytes.to_vec());
        }
        if !hw_amsdu || last_subframe {
            let _ = self.release_to(nssn, last_pn, &mut emit);
            let _ = self.drain_contiguous(last_pn, &mut emit);
        } else if self.stored == 1 {
            self.head_sn = nssn;
        }
    }

    /// Push one authenticated Ethernet frame `(sn, pn, bytes)` and invoke `emit`
    /// for every frame that can now be delivered in order.
    pub fn insert(
        &mut self,
        sn: u16,
        pn: u64,
        bytes: &[u8],
        now_ns: u64,
        last_pn: &mut u64,
        emit: impl FnMut(&[u8]),
    ) {
        self.insert_with_nssn(sn, self.head_sn, pn, bytes, now_ns, false, true, false, last_pn, emit);
    }

    /// Flush frames stalled behind a genuinely lost MPDU after `timeout_ns` (e.g. 40 ms).
    pub fn flush_expired(&mut self, now_ns: u64, timeout_ns: u64, last_pn: &mut u64, mut emit: impl FnMut(&[u8])) {
        if !self.active || self.stored == 0 {
            return;
        }
        // Find the oldest buffered frame inside the window.
        let mut oldest_step: Option<u16> = None;
        for step in 1..self.win_size {
            let sn = (self.head_sn + step) & 0x0fff;
            let idx = usize::from(sn) % REORDER_SLOTS;
            if self.entries[idx].occupied {
                if now_ns.saturating_sub(self.entries[idx].ts_ns) >= timeout_ns {
                    oldest_step = Some(step);
                }
                break;
            }
        }
        if let Some(step) = oldest_step {
            self.head_sn = (self.head_sn + step) & 0x0fff;
            let _ = self.drain_contiguous(last_pn, &mut emit);
        }
    }

    /// Release all buffered frames before `nssn` (from FW `FRAME_RELEASE` / `BAR_FRAME_RELEASE` / MPDU `nssn`).
    pub fn release_to(&mut self, nssn: u16, last_pn: &mut u64, mut emit: impl FnMut(&[u8])) -> usize {
        if !self.active {
            return 0;
        }
        let nssn = nssn & 0x0fff;
        let diff = Self::sn_diff(nssn, self.head_sn);
        if diff == 0 || diff >= 2048 {
            return 0;
        }
        let mut released = 0usize;
        while self.head_sn != nssn {
            let idx = usize::from(self.head_sn) % REORDER_SLOTS;
            if self.entries[idx].occupied {
                self.stored -= 1;
                released += Self::emit_slot(&mut self.entries[idx], last_pn, &mut emit);
            }
            self.head_sn = (self.head_sn + 1) & 0x0fff;
        }
        released += self.drain_contiguous(last_pn, &mut emit);
        released
    }
}

#[test]
fn wifi6_160mhz_beacon_negotiates_he_wide_channel_tlc_and_addba() {
    let mut beacon = [0u8; 256];
    beacon[0] = 0x80;
    beacon[16..22].copy_from_slice(&[0xae, 0x1c, 0x26, 0x01, 0xe0, 0x65]);
    beacon[32..34].copy_from_slice(&100u16.to_le_bytes());
    beacon[34..36].copy_from_slice(&0x0011u16.to_le_bytes());
    let mut p = 36;
    // SSID = "GL-5G"
    beacon[p..p + 7].copy_from_slice(&[0, 5, b'G', b'L', b'-', b'5', b'G']);
    p += 7;
    // Rates
    beacon[p..p + 5].copy_from_slice(&[1, 3, 0x8c, 24, 48]);
    p += 5;
    // RSN
    beacon[p..p + Bss::STATION_RSN.len()].copy_from_slice(&Bss::STATION_RSN);
    p += Bss::STATION_RSN.len();
    // HT Caps (IE 45, len 26)
    beacon[p..p + 2].copy_from_slice(&[45, 26]);
    beacon[p + 2..p + 4].copy_from_slice(&0x0063u16.to_le_bytes()); // LDPC, 40MHz, SGI20/40
    beacon[p + 4] = 0x17;
    beacon[p + 5] = 0xff;
    beacon[p + 6] = 0xff;
    p += 28;
    // HT Op (IE 61, len 22): sec above
    beacon[p..p + 2].copy_from_slice(&[61, 22]);
    beacon[p + 2] = 36;
    beacon[p + 3] = 1;
    p += 24;
    // VHT Caps (IE 191, len 12): 160 MHz + LDPC + SGI80/160 + 2x2 MCS0-9
    beacon[p..p + 2].copy_from_slice(&[191, 12]);
    beacon[p + 2..p + 6].copy_from_slice(&0x0000_0074u32.to_le_bytes());
    beacon[p + 6..p + 8].copy_from_slice(&0xfffau16.to_le_bytes());
    p += 14;
    // VHT Op (IE 192, len 5): width=1, center0=42, center1=50 => 160 MHz!
    beacon[p..p + 7].copy_from_slice(&[192, 5, 1, 42, 50, 0, 0]);
    p += 7;
    // HE Caps (IE 255, ext 35, len 26): 160 MHz + LDPC + 2x2 MCS 0-11
    beacon[p..p + 3].copy_from_slice(&[255, 26, 35]);
    beacon[p + 3 + 6] = 0x0c; // 40/80/160 MHz in 5 GHz
    beacon[p + 3 + 7] = 0x20; // LDPC
    beacon[p + 3 + 17..p + 3 + 19].copy_from_slice(&0xfffau16.to_le_bytes());
    beacon[p + 3 + 21..p + 3 + 23].copy_from_slice(&0xfffau16.to_le_bytes());
    p += 28;
    // WMM Param (IE 221, len 24)
    beacon[p..p + 8].copy_from_slice(&[221, 24, 0x00, 0x50, 0xf2, 2, 1, 1]);
    beacon[p + 10..p + 14].copy_from_slice(&[0x03, 0xa4, 0, 0]); // BE
    beacon[p + 14..p + 18].copy_from_slice(&[0x27, 0xa4, 0, 0]); // BK
    beacon[p + 18..p + 22].copy_from_slice(&[0x42, 0x43, 94, 0]); // VI
    beacon[p + 22..p + 26].copy_from_slice(&[0x62, 0x32, 47, 0]); // VO
    p += 26;

    let bss = Bss::parse(&beacon[..p], 36).unwrap();
    assert_eq!(
        bss.channel_config(),
        ChannelConfig {
            width: 3,    // 160 MHz
            ctrl_pos: 3, // ch36 in 160MHz centered at ch50 -> code 0011 = 3
            mode: WifiMode::He,
        }
    );
    let tlc = bss.rate_config(3).unwrap();
    assert_eq!(tlc[4], 3); // 160 MHz
    assert_eq!(tlc[5], 3); // HE mode
    assert_eq!(tlc[6], 3); // 2x2 chains
    assert_eq!(tlc[7], 0); // SGI must be 0 in HE mode
    assert_eq!(u16::from_le_bytes([tlc[12], tlc[13]]), 0x0fff); // NSS1 <=80 MCS0-11
    assert_eq!(u16::from_le_bytes([tlc[14], tlc[15]]), 0x0fff); // NSS1 160 MCS0-11
    assert_eq!(u16::from_le_bytes([tlc[18], tlc[19]]), 0x0fff); // NSS2 <=80 MCS0-11
    assert_eq!(u16::from_le_bytes([tlc[20], tlc[21]]), 0x0fff); // NSS2 160 MCS0-11

    let sta = sta_config_cmd(bss.bssid, 7, true, Some(&bss));
    assert_eq!(u32::from_le_bytes(sta[40..44].try_into().unwrap()), 1); // mimo
    assert_eq!(u32::from_le_bytes(sta[48..52].try_into().unwrap()), 0); // ack_enabled (0 matching iwlmvm)
    assert_eq!(u32::from_le_bytes(sta[56..60].try_into().unwrap()), 5); // tx_ampdu_spacing
    assert_eq!(u32::from_le_bytes(sta[60..64].try_into().unwrap()), 9); // tx_ampdu_max_size (9 for HE)
    assert_eq!(u32::from_le_bytes(sta[92..96].try_into().unwrap()), 0x71); // htc_flags

    let mut assoc = [0u8; 384];
    let n = bss.association_request_with_caps([2; 6], &mut assoc, true).unwrap();
    assert!(n > 200 && n <= 384);

    // Test ADDBA request/response round-trip
    let mut req_frame = [0u8; 33];
    req_frame[0] = 0xd0;
    req_frame[4..10].fill(2);
    req_frame[10..16].copy_from_slice(&bss.bssid);
    req_frame[24] = 3;
    req_frame[25] = 0;
    req_frame[26] = 7;
    let capab = (1u16 << 1) | (0u16 << 2) | (256u16 << 6);
    req_frame[27..29].copy_from_slice(&capab.to_le_bytes());
    req_frame[31..33].copy_from_slice(&(100u16 << 4).to_le_bytes());
    let req = parse_addba_request(&req_frame, [2; 6], bss.bssid).unwrap();
    assert_eq!((req.dialog_token, req.tid, req.buf_size, req.ssn), (7, 0, 256, 100));
    let (resp, resp_len) = build_addba_response(bss.bssid, [2; 6], req, 256);
    assert_eq!(resp_len, 36);
    assert_eq!((resp[0], resp[24], resp[25], resp[26]), (0xd0, 3, 1, 7));
    assert_eq!(&resp[33..36], &[159, 1, 1]);

    // Test RX Block Ack out-of-order A-MPDU reordering
    let mut reorder = RxReorder::new();
    reorder.start(0, 100, 64);
    let mut last_pn = 0u64;
    let mut delivered = [0u8; 4];
    let mut count = 0usize;
    reorder.insert(102, 102, &[2; 64], 10, &mut last_pn, |b| { delivered[count] = b[0]; count += 1; });
    assert_eq!(count, 0);
    reorder.insert(101, 101, &[1; 64], 11, &mut last_pn, |b| { delivered[count] = b[0]; count += 1; });
    assert_eq!(count, 0);
    reorder.insert(100, 100, &[0; 64], 12, &mut last_pn, |b| { delivered[count] = b[0]; count += 1; });
    assert_eq!(count, 3);
    assert_eq!(&delivered[..3], &[0, 1, 2]);
    assert_eq!(last_pn, 102);
    assert_eq!(reorder.head_sn, 103);

    // Test FRAME_RELEASE / BAR_FRAME_RELEASE advancing past a gap and timeout flush
    reorder.insert(105, 105, &[5; 64], 20, &mut last_pn, |_| {});
    reorder.insert(106, 106, &[6; 64], 21, &mut last_pn, |_| {});
    let mut rel_vals = [0u8; 4];
    let mut rel_n = 0usize;
    let released = reorder.release_to(106, &mut last_pn, |b| { rel_vals[rel_n] = b[0]; rel_n += 1; });
    assert_eq!(released, 2);
    assert_eq!(&rel_vals[..2], &[5, 6]);
    assert_eq!(reorder.head_sn, 107);

    // Verify apply_bss_to_link sets HE color without illegal EHT bit (BIT(7)) or bogus color-disable bit
    let mut bss_colored = bss;
    bss_colored.he_bss_color = 53;
    bss_colored.he_bss_color_disabled = false;
    let mut link = bind_station_link([2; 6], 100, 0x0f, 0x15);
    let mask = apply_bss_to_link(&mut link, &bss_colored);
    assert_eq!(mask & (1 << 7), 0); // no illegal EHT modify bit
    assert_ne!(mask & (1 << 6), 0); // BSS_COLOR_DISABLE bit modifies flags BIT(0) = 0
    assert_eq!(u32::from_le_bytes(link[148..152].try_into().unwrap()) & 1, 0); // color enabled
    assert_ne!(mask & (1 << 5), 0); // HE_PARAMS set
    assert_eq!(link[165], 53);
    assert_eq!(link[167], 1); // ul_mu_data_disable
    assert_eq!(u16::from_le_bytes([link[146], link[147]]), 1023);

    // Verify RSS queue 1 config routes all indirection entries to queue 1
    let rss = rss_config_queue1();
    assert_eq!(u32::from_le_bytes(rss[0..4].try_into().unwrap()), 1);
    assert!(rss[48..176].iter().all(|&q| q == 1));

    // Verify 5 GHz HE AssocReq includes required Spectrum Management & Operating Classes IEs
    let mut ie_ids = [false; 256];
    let mut p = 28usize;
    while p + 2 <= n {
        let id = assoc[p];
        let l = usize::from(assoc[p + 1]);
        assert!(p + 2 + l <= n);
        ie_ids[usize::from(id)] = true;
        p += 2 + l;
    }
    assert_eq!(p, n);
    for req_ie in [0usize, 1, 33, 36, 48, 45, 127, 191, 255, 59, 221] {
        assert!(ie_ids[req_ie], "missing IE {req_ie}");
    }

    // Verify multi-subframe A-MSDU decapsulation with 4-byte padding
    let mut amsdu = [0u8; 128];
    amsdu[0] = 0x88; // QoS Data
    amsdu[1] = 0x42; // FromDS | Protected
    amsdu[4..10].fill(2); // station
    amsdu[10..16].copy_from_slice(&bss_colored.bssid);
    amsdu[22..24].copy_from_slice(&(10u16 << 4).to_le_bytes()); // sn = 10
    amsdu[24] = 0x80; // A-MSDU present, TID 0
    // CCMP IV at 26..34 (PN = 500)
    amsdu[26] = 0xf4;
    amsdu[27] = 0x01;
    amsdu[29] = 0x20; // ExtIV, key 0
    // Subframe 1 at 34: DA(6) + SA(6) + len(2)=12 (8B SNAP + 4B payload) + 2B pad to 4B
    let s1 = 34;
    amsdu[s1..s1 + 6].fill(2);
    amsdu[s1 + 6..s1 + 12].fill(9);
    amsdu[s1 + 12..s1 + 14].copy_from_slice(&12u16.to_be_bytes());
    amsdu[s1 + 14..s1 + 20].copy_from_slice(&EAPOL_SNAP[..6]);
    amsdu[s1 + 20..s1 + 22].copy_from_slice(&[0x08, 0x00]);
    amsdu[s1 + 22..s1 + 26].copy_from_slice(&[1, 2, 3, 4]);
    // Subframe 2 at 34 + 28 = 62 (last subframe, no trailing pad)
    let s2 = s1 + 28;
    amsdu[s2..s2 + 6].fill(2);
    amsdu[s2 + 6..s2 + 12].fill(8);
    amsdu[s2 + 12..s2 + 14].copy_from_slice(&10u16.to_be_bytes());
    amsdu[s2 + 14..s2 + 20].copy_from_slice(&EAPOL_SNAP[..6]);
    amsdu[s2 + 20..s2 + 22].copy_from_slice(&[0x08, 0x06]);
    amsdu[s2 + 22..s2 + 24].copy_from_slice(&[5, 6]);
    let mut out = [0u8; 64];
    let mut got = [(0u8, 0usize); 2];
    let mut gi = 0usize;
    let res = decapsulate_amsdu(
        &amsdu[..s2 + 24], false, 0xa43, bss_colored.bssid, [2; 6], 100, &mut out,
        |eth| {
            got[gi] = (eth[6], eth.len());
            gi += 1;
        },
    ).unwrap();
    assert_eq!(res, (0, 10, 500, 2));
    assert_eq!(got, [(9, 18), (8, 16)]);

    // Verify TX A-MSDU encapsulation (2 and 3 unicast subframes) and multicast rejection
    let mut eth1 = [0u8; 18];
    eth1[..6].fill(0x22);
    eth1[6..12].fill(2);
    eth1[12..14].copy_from_slice(&[0x08, 0x00]);
    eth1[14..18].copy_from_slice(&[10, 11, 12, 13]);
    let mut eth2 = [0u8; 16];
    eth2[..6].fill(0x34);
    eth2[6..12].fill(2);
    eth2[12..14].copy_from_slice(&[0x08, 0x00]);
    eth2[14..16].copy_from_slice(&[20, 21]);
    let mut eth3 = [0u8; 19];
    eth3[..6].fill(0x44);
    eth3[6..12].fill(2);
    eth3[12..14].copy_from_slice(&[0x08, 0x00]);
    eth3[14..19].copy_from_slice(&[30, 31, 32, 33, 34]);
    let mut tx_buf = [0u8; 256];
    let tx_len = ethernet_amsdu_to_ap(bss_colored.bssid, [2; 6], &[&eth1, &eth2, &eth3], &mut tx_buf).unwrap();
    assert_eq!(&tx_buf[..2], &[0x88, 0x41]);
    assert_eq!(&tx_buf[16..22], &bss_colored.bssid); // ToDS A-MSDU Addr3 = BSSID
    assert_eq!(tx_buf[24], 0x80); // TID 0 | A-MSDU Present
    // Subframe 1: 14+8+4=26 + 2B pad = 28; Subframe 2: 14+8+2=24 + 0B pad = 24; Subframe 3: 14+8+5=27 (no trailing pad)
    assert_eq!(tx_len, 26 + 28 + 24 + 27);
    assert_eq!(&tx_buf[26..32], &[0x22; 6]);
    assert_eq!(u16::from_be_bytes([tx_buf[38], tx_buf[39]]), 12);
    assert_eq!(&tx_buf[54..60], &[0x34; 6]);
    assert_eq!(u16::from_be_bytes([tx_buf[66], tx_buf[67]]), 10);
    assert_eq!(&tx_buf[78..84], &[0x44; 6]);
    assert_eq!(u16::from_be_bytes([tx_buf[90], tx_buf[91]]), 13);
    let mut mcast = eth1;
    mcast[0] = 0x01;
    assert!(ethernet_amsdu_to_ap(bss_colored.bssid, [2; 6], &[&mcast, &eth2], &mut tx_buf).is_none());

    // Verify AX211 hardware-split A-MSDU decapsulation and NSSN-driven RxReorder
    let mut hw_sub = [0u8; 64];
    hw_sub[0] = 0x88;
    hw_sub[1] = 0x42;
    hw_sub[4..10].fill(2);
    hw_sub[10..16].copy_from_slice(&bss_colored.bssid);
    hw_sub[16..22].fill(9);
    hw_sub[22..24].copy_from_slice(&(200u16 << 4).to_le_bytes()); // sn = 200
    hw_sub[24] = 0x80; // HW leaves A-MSDU bit set after splitting
    hw_sub[26] = 0x05; // PN = 5
    hw_sub[29] = 0x20; // ExtIV
    hw_sub[34..40].copy_from_slice(&EAPOL_SNAP[..6]);
    hw_sub[40..42].copy_from_slice(&[0x08, 0x00]);
    hw_sub[42..46].copy_from_slice(&[1, 2, 3, 4]);
    let mut eth_out = [0u8; 64];
    let d0 = decapsulate_qos_mpdu(&hw_sub[..46], false, 0xa43, bss_colored.bssid, [2; 6], 4, true, false, &mut eth_out).unwrap();
    assert_eq!(d0, (0, 200, 5, 18));
    // Second HW-split subframe shares identical (sn, pn): allowed only when allow_same_pn=true
    assert!(decapsulate_qos_mpdu(&hw_sub[..46], false, 0xa43, bss_colored.bssid, [2; 6], 5, true, false, &mut eth_out).is_none());
    let d1 = decapsulate_qos_mpdu(&hw_sub[..46], false, 0xa43, bss_colored.bssid, [2; 6], 5, true, true, &mut eth_out).unwrap();
    assert_eq!(d1, (0, 200, 5, 18));

    let mut reord = RxReorder::new();
    reord.start(0, 200, 64);
    let mut pn = 0u64;
    let mut seq_out = [0u8; 6];
    let mut sc = 0usize;
    // Out-of-order sn=201 with 2 HW-split A-MSDU subframes sharing (sn=201, pn=6), then nssn=202 releases both!
    reord.insert_with_nssn(201, 200, 6, &[11; 20], 1, true, false, false, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    reord.insert_with_nssn(201, 200, 6, &[12; 20], 1, true, true, true, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    assert_eq!(sc, 0);
    // In-order sn=200 (2 subframes) while sn=201 is buffered: held until last_subframe, then releases sn=200 + sn=201!
    reord.insert_with_nssn(200, 200, 5, &[1; 20], 2, true, false, false, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    assert_eq!(sc, 0);
    assert_eq!(reord.head_sn, 200); // head_sn must not advance before last_subframe
    reord.insert_with_nssn(200, 201, 5, &[2; 20], 2, true, true, true, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    assert_eq!(sc, 4);
    assert_eq!(&seq_out[..4], &[1, 2, 11, 12]);
    assert_eq!(reord.head_sn, 202);
    assert_eq!(pn, 6);
    // Zero-copy fast path when stored == 0: sn=202 (2 HW-split subframes) emits each subframe immediately.
    reord.insert_with_nssn(202, 202, 7, &[21; 20], 3, true, false, false, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    assert_eq!(sc, 5);
    assert_eq!(reord.head_sn, 202);
    reord.insert_with_nssn(202, 203, 7, &[22; 20], 3, true, true, true, &mut pn, |b| { seq_out[sc] = b[0]; sc += 1; });
    assert_eq!(sc, 6);
    assert_eq!(&seq_out[..6], &[1, 2, 11, 12, 21, 22]);
    assert_eq!(reord.head_sn, 203);
    assert_eq!(pn, 7);
}
