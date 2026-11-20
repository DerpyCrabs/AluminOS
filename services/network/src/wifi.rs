//! WPA2-Personal station credentials. SSIDs are octet strings; their exact
//! bytes are the PBKDF2 salt, including when a display name is not UTF-8.
use hmac::{Hmac, Mac};
use sha1::Sha1;
use zeroize::Zeroizing;

pub struct PersonalProfile {
    ssid: [u8; 32],
    length: usize,
    pmk: Zeroizing<[u8; 32]>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProfileError { Ssid, Passphrase }

impl PersonalProfile {
    pub fn new(ssid: &[u8], password: &[u8]) -> Result<Self, ProfileError> {
        if ssid.is_empty() || ssid.len() > 32 { return Err(ProfileError::Ssid); }
        let mut pmk = Zeroizing::new([0; 32]);
        if password.len() == 64 {
            for (out, pair) in pmk.iter_mut().zip(password.chunks_exact(2)) {
                let digit = |byte: u8| (byte as char).to_digit(16).ok_or(ProfileError::Passphrase);
                *out = ((digit(pair[0])? << 4) | digit(pair[1])?) as u8;
            }
        } else {
            if !(8..=63).contains(&password.len()) || !password.iter().all(|c| (32..=126).contains(c)) {
                return Err(ProfileError::Passphrase);
            }
            pbkdf2::pbkdf2_hmac::<Sha1>(password, ssid, 4096, &mut pmk[..]);
        }
        let mut name = [0; 32];
        name[..ssid.len()].copy_from_slice(ssid);
        Ok(Self { ssid: name, length: ssid.len(), pmk })
    }

    /// The SSID identifies the profile externally. Its settings contain only
    /// the derived key, which must receive the same protection as the password.
    pub fn settings(&self, auto_connect: bool) -> Zeroizing<alloc::vec::Vec<u8>> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut data = Zeroizing::new(alloc::vec::Vec::with_capacity(144));
        data.extend_from_slice(b"[Security]\nPreSharedKey=");
        for &byte in self.pmk.iter() {
            data.extend_from_slice(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
        }
        data.extend_from_slice(b"\n\n[Settings]\nAutoConnect=");
        data.extend_from_slice(if auto_connect { b"true\n" } else { b"false\n" });
        data
    }

    pub fn from_settings(ssid: &[u8], data: &[u8]) -> Option<(Self, bool)> {
        let mut section = "";
        let mut key = None;
        let mut auto_connect = None;
        for line in core::str::from_utf8(data).ok()?.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') { continue; }
            if line.starts_with('[') {
                section = line.strip_prefix('[')?.strip_suffix(']')?;
                continue;
            }
            let (name, value) = line.split_once('=')?;
            let value = value.trim();
            match (section, name.trim()) {
                ("Security", "PreSharedKey") => {
                    if value.len() != 64 || key.replace(value.as_bytes()).is_some() { return None; }
                }
                ("Settings", "AutoConnect") => {
                    if auto_connect.replace(value.parse::<bool>().ok()?).is_some() { return None; }
                }
                _ => {}
            }
        }
        Some((Self::new(ssid, key?).ok()?, auto_connect.unwrap_or(true)))
    }

    /// A standalone deployment profile puts the network name in [Network].
    pub fn from_config(data: &[u8]) -> Option<(Self, bool)> {
        let mut section = "";
        let mut ssid = None;
        for line in core::str::from_utf8(data).ok()?.lines() {
            if let Some(name) = line.trim().strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = name;
            } else if section == "Network" {
                if let Some(name) = line.strip_prefix("SSID=") {
                    if ssid.replace(name.as_bytes()).is_some() { return None; }
                }
            }
        }
        Self::from_settings(ssid?, data)
    }

    pub fn ssid(&self) -> &[u8] { &self.ssid[..self.length] }

    /// KCK, KEK and CCMP temporal key, in EAPOL key derivation order.
    pub fn pairwise_key(&self, ap: &[u8; 6], station: &[u8; 6], anonce: &[u8; 32],
                        snonce: &[u8; 32]) -> Zeroizing<[u8; 48]> {
        let mut result = Zeroizing::new([0; 48]);
        for (counter, part) in result.chunks_mut(20).enumerate() {
            let mut mac = Hmac::<Sha1>::new_from_slice(&self.pmk[..]).expect("valid HMAC key");
            mac.update(b"Pairwise key expansion\0");
            mac.update(ap.min(station));
            mac.update(ap.max(station));
            mac.update(anonce.min(snonce));
            mac.update(anonce.max(snonce));
            mac.update(&[counter as u8]);
            let mut digest = mac.finalize().into_bytes();
            part.copy_from_slice(&digest[..part.len()]);
            use zeroize::Zeroize;
            digest.as_mut_slice().zeroize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_profile_round_trips_key_and_auto_connect_without_password() {
        let profile = PersonalProfile::new(b"IEEE", b"password").unwrap();
        let data = profile.settings(false);
        let text = core::str::from_utf8(&data).unwrap();
        assert!(!text.contains("password"));
        assert!(text.contains("PreSharedKey=f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"));
        let (loaded, auto_connect) = PersonalProfile::from_settings(profile.ssid(), &data).unwrap();
        assert_eq!(&*loaded.pmk, &*profile.pmk);
        assert!(!auto_connect);
        assert!(PersonalProfile::from_settings(b"IEEE", b"[Security]\nPreSharedKey=password").is_none());
        assert!(PersonalProfile::from_settings(b"IEEE", &[data.as_slice(), b"AutoConnect=true"].concat()).is_none());
    }

    #[test]
    fn standalone_config_preserves_ssid_and_autoconnect_setting() {
        let profile = PersonalProfile::new(b"Lab ", b"password").unwrap();
        let mut config = b"[Network]\nSSID=Lab \n".to_vec();
        config.extend_from_slice(&profile.settings(true));
        let (saved, enabled) = PersonalProfile::from_config(&config).unwrap();
        assert_eq!(saved.ssid(), b"Lab ");
        assert!(enabled);
        config.extend_from_slice(b"[Network]\nSSID=Other\n");
        assert!(PersonalProfile::from_config(&config).is_none());
    }

    #[test]
    fn key_offer_reply_binds_addresses_nonces_replay_and_rsn() {
        let profile = PersonalProfile::new(b"IEEE", b"password").unwrap();
        let mut offer = [0; 99];
        offer[..9].copy_from_slice(&[2,3,0,95,2,0,0x8a,0,16]);
        offer[16] = 1;
        offer[17..49].fill(3);
        let rsn = [48,20,1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];
        let (_, reply) = profile.answer_key_offer(&offer, &[1;6], &[2;6], &[4;32], &rsn).unwrap();
        assert_eq!(reply[81..97], [0x63,0x4e,0x95,0xfe,0xe7,0x5c,0x38,0xf7,0x5a,0xe3,0x8d,0x0b,0x47,0xbe,0x69,0x04]);
        offer[5] |= 1;
        assert!(profile.answer_key_offer(&offer, &[1;6], &[2;6], &[4;32], &rsn).is_none());
    }

    #[test]
    fn install_requires_valid_mic_matching_rsn_and_fresh_replay() {
        let mut pending = PendingHandshake { key: Zeroizing::new([9;48]), replay: 8, anonce: [6;32] };
        let rsn = [48,20,1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];
        let mut plain = [0;48];
        plain[..22].copy_from_slice(&rsn);
        plain[22..30].copy_from_slice(&[221,22,0,15,172,1,2,0]);
        plain[30..46].fill(11);
        plain[46] = 221;
        let mut msg = [0;155];
        msg[..9].copy_from_slice(&[2,3,0,151,2,0x13,0xca,0,16]);
        msg[16] = 9;
        msg[17..49].fill(6);
        msg[98] = 56;
        aes_kw::KekAes128::try_from(&pending.key[16..32]).unwrap().wrap(&plain, &mut msg[99..]).unwrap();
        let mut mic = Hmac::<Sha1>::new_from_slice(&pending.key[..16]).unwrap();
        mic.update(&msg);
        msg[81..97].copy_from_slice(&mic.finalize().into_bytes()[..16]);
        msg[81] ^= 1;
        assert!(pending.accept_install(&msg, &rsn).is_none());
        msg[81] ^= 1;
        assert!(pending.accept_install(&msg, &[]).is_none());
        let keys = pending.accept_install(&msg, &rsn).unwrap();
        assert!(keys.group[..] == [11;16] && keys.group_index == 2);
        assert_eq!(&keys.acknowledgement[5..7], &[3,10]);
        assert!(pending.accept_install(&msg, &rsn).is_none());
    }

    #[test]
    fn passphrase_and_raw_key_match_the_ieee_vector() {
        let derived = PersonalProfile::new(b"IEEE", b"password").unwrap();
        let supplied = PersonalProfile::new(b"IEEE", b"f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e").unwrap();
        assert!(derived.pmk[..] == supplied.pmk[..]);
        assert!(PersonalProfile::new(b"IEEE", &[b'z'; 64]).is_err());
        assert!(PersonalProfile::new(b"", b"password").is_err());
    }
}

/// Pending four-way handshake, retained while awaiting the authenticator's MIC.
/// The caller supplies a fresh station nonce from the system RNG per exchange.
pub struct PendingHandshake {
    key: Zeroizing<[u8; 48]>,
    replay: u64,
    anonce: [u8; 32],
}

impl PersonalProfile {
    /// Consume an EAPOL packet without its Ethernet header and produce message
    /// two. The RSN information element must match the station's association.
    pub fn answer_key_offer(&self, offer: &[u8], ap: &[u8;6], station: &[u8;6],
                            snonce: &[u8;32], rsn_ie: &[u8]) -> Option<(PendingHandshake, alloc::vec::Vec<u8>)> {
        if offer.len() < 99 || !matches!(offer[0], 1 | 2 | 3) || offer[1] != 3 || offer[4] != 2 {
            return None;
        }
        let word = |i| u16::from_be_bytes([offer[i], offer[i+1]]);
        if usize::from(word(2))+4 != offer.len() || usize::from(word(97))+99 != offer.len()
            || word(5) != 0x008a || word(7) != 16 || rsn_ie.first() != Some(&48)
            || usize::from(*rsn_ie.get(1)?)+2 != rsn_ie.len() { return None; }
        let anonce = offer[17..49].try_into().ok()?;
        if anonce == [0;32] || *snonce == [0;32] { return None; }
        let key = self.pairwise_key(ap, station, &anonce, snonce);
        let mut msg = alloc::vec![0; 99+rsn_ie.len()];
        msg[..2].copy_from_slice(&offer[..2]);
        msg[2..4].copy_from_slice(&((95+rsn_ie.len()) as u16).to_be_bytes());
        msg[4] = 2;
        msg[5..7].copy_from_slice(&0x010au16.to_be_bytes());
        msg[9..17].copy_from_slice(&offer[9..17]);
        msg[17..49].copy_from_slice(snonce);
        msg[97..99].copy_from_slice(&(rsn_ie.len() as u16).to_be_bytes());
        msg[99..].copy_from_slice(rsn_ie);
        let mut mac = Hmac::<Sha1>::new_from_slice(&key[..16]).ok()?;
        mac.update(&msg);
        msg[81..97].copy_from_slice(&mac.finalize().into_bytes()[..16]);
        let replay = u64::from_be_bytes(offer[9..17].try_into().ok()?);
        Some((PendingHandshake { key, replay, anonce }, msg))
    }
}

/// Accepted CCMP keys. Retain the acknowledgement to answer retransmissions
/// of the same M3 without installing the keys a second time.
pub struct AcceptedKeys {
    pub pairwise: Zeroizing<[u8; 16]>,
    pub group: Zeroizing<[u8; 16]>,
    pub group_index: u8,
    pub group_receive_counter: [u8; 6],
    pub acknowledgement: [u8; 99],
}

impl PendingHandshake {
    pub fn accept_install(&mut self, packet: &[u8], advertised_rsn_ie: &[u8]) -> Option<AcceptedKeys> {
        let header = packet.first_chunk::<99>()?;
        let encrypted = &packet[99..];
        let word = |i| u16::from_be_bytes([header[i], header[i+1]]);
        let replay = u64::from_be_bytes(header[9..17].try_into().ok()?);
        if !matches!(header[0], 1..=3) || header[1] != 3 || header[4] != 2
            || usize::from(word(2))+4 != packet.len() || usize::from(word(97)) != encrypted.len()
            || word(5) != 0x13ca || word(7) != 16 || replay <= self.replay
            || header[17..49] != self.anonce || !(24..=520).contains(&encrypted.len()) {
            return None;
        }
        let mut mic = Hmac::<Sha1>::new_from_slice(&self.key[..16]).ok()?;
        mic.update(&packet[..81]);
        mic.update(&[0;16]);
        mic.update(&packet[97..]);
        mic.verify_truncated_left(&header[81..97]).ok()?;

        let kek = aes_kw::KekAes128::try_from(&self.key[16..32]).ok()?;
        let mut plain = Zeroizing::new([0;512]);
        let data = &mut plain[..encrypted.len()-8];
        kek.unwrap(encrypted, data).ok()?;

        let mut ies: &[u8] = data;
        let mut rsn_matches = false;
        let mut group = None;
        while !ies.is_empty() {
            if ies[0] == 0xdd && ies[1..].iter().all(|&v| v == 0) { break; }
            let length = usize::from(*ies.get(1)?);
            let (ie, rest) = ies.split_at_checked(2+length)?;
            match ie[0] {
                48 => {
                    if rsn_matches || ie != advertised_rsn_ie { return None; }
                    rsn_matches = true;
                }
                221 if ie.get(2..6) == Some(&[0,15,172,1]) => {
                    if group.is_some() || ie.len() != 24 { return None; }
                    group = Some((ie[6] & 3, Zeroizing::new(ie[8..].try_into().ok()?)));
                }
                _ => {}
            }
            ies = rest;
        }
        if !rsn_matches { return None; }
        let (group_index, group) = group?;
        let mut ack = [0;99];
        ack[..5].copy_from_slice(&[header[0],3,0,95,2]);
        ack[5..7].copy_from_slice(&0x030au16.to_be_bytes());
        ack[9..17].copy_from_slice(&header[9..17]);
        let mut mic = Hmac::<Sha1>::new_from_slice(&self.key[..16]).ok()?;
        mic.update(&ack);
        ack[81..97].copy_from_slice(&mic.finalize().into_bytes()[..16]);
        self.replay = replay;
        Some(AcceptedKeys {
            pairwise: Zeroizing::new(self.key[32..48].try_into().ok()?),
            group, group_index, group_receive_counter: header[65..71].try_into().ok()?,
            acknowledgement: ack,
        })
    }
}
