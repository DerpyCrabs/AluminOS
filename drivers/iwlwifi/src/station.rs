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

/// MAC_CONFIG_CMD for a single unassociated infrastructure station.
pub fn add_station_mac(address: [u8; 6]) -> [u8; 52] {
    let mut command = [0; 52];
    command[4..8].copy_from_slice(&1u32.to_le_bytes()); // FW_CTXT_ACTION_ADD
    command[8..12].copy_from_slice(&5u32.to_le_bytes()); // FW_MAC_TYPE_BSS_STA
    command[12..18].copy_from_slice(&address);
    command[20..24].copy_from_slice(&(4u32 | 8).to_le_bytes()); // multicast and beacons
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

pub struct Bss {
    pub bssid: [u8; 6],
    pub channel: u8,
    pub beacon_interval: u16,
    pub dtim_period: Option<u8>,
    pub wpa2_psk: bool,
    rsn: [u8; 257],
    rsn_len: usize,
    ssid: [u8; 32],
    ssid_len: usize,
    rates: [u8; 32],
    rate_count: usize,
}

impl Bss {
    pub fn link_ack_rates(&self) -> (u8, u8) {
        let rates = &self.rates[..self.rate_count];
        (ack_mask(rates, &[2, 4, 11, 22], 0xf),
         ack_mask(rates, &[12, 18, 24, 36, 48, 72, 96, 108], 0x15))
    }

    /// TLC_MNG_CONFIG_CMD v4 for the non-HT association negotiated below.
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

    pub fn advertised_rsn(&self) -> &[u8] { &self.rsn[..self.rsn_len] }

    pub fn ssid(&self) -> &[u8] { &self.ssid[..self.ssid_len] }

    pub fn parse(frame: &[u8], channel: u8) -> Option<Self> {
        if frame.len() < 36 || !matches!(frame[0], 0x80 | 0x50) { return None; }
        let caps = u16::from_le_bytes(frame[34..36].try_into().ok()?);
        if caps & 3 != 1 { return None; }
        let mut bss = Self {
            bssid: frame[16..22].try_into().ok()?, channel,
            beacon_interval: u16::from_le_bytes(frame[32..34].try_into().ok()?),
            dtim_period: None, wpa2_psk: false, rsn: [0;257], rsn_len: 0, ssid: [0;32], ssid_len: 0, rates: [0;32], rate_count: 0,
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
                48 => {
                    if bss.rsn_len != 0 { return None; }
                    bss.rsn_len = value.len()+2;
                    bss.rsn[..2].copy_from_slice(&[48,*len]);
                    bss.rsn[2..bss.rsn_len].copy_from_slice(value);
                    bss.wpa2_psk = caps & 16 != 0 && supports_psk(value);
                }
                _ => {}
            }
        }
        has_ssid.then_some(bss)
    }

    /// Association negotiates one CCMP pairwise suite and the PSK AKM.
    pub const STATION_RSN: [u8;22] = [48,20,1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];

    pub fn association_request(&self, station: [u8;6], output: &mut [u8]) -> Option<usize> {
        if !self.wpa2_psk || self.rate_count == 0 { return None; }
        let ssid = self.ssid();
        let rates = &self.rates[..self.rate_count];
        let first = rates.len().min(8);
        let required = 28 + 2 + ssid.len() + 2 + rates.len() +
            usize::from(first < rates.len()) * 2 + Self::STATION_RSN.len();
        let frame = output.get_mut(..required)?;
        frame[..24].copy_from_slice(&self.authentication(station)[..24]);
        frame[0] = 0;
        frame[24..26].copy_from_slice(&0x0011u16.to_le_bytes()); // ESS, privacy
        frame[26..28].copy_from_slice(&1u16.to_le_bytes());
        let mut pos = 28;
        for (id, value) in [(0, ssid), (1, &rates[..first]), (50, &rates[first..])] {
            if id == 50 && value.is_empty() { continue; }
            frame[pos..pos+2].copy_from_slice(&[id,value.len() as u8]);
            frame[pos+2..pos+2+value.len()].copy_from_slice(value);
            pos += 2+value.len();
        }
        frame[pos..].copy_from_slice(&Self::STATION_RSN);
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
