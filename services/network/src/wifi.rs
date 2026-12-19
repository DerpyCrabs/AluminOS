//! WPA2-Personal station credentials. SSIDs are octet strings; their exact
//! bytes are the PBKDF2 salt, including when a display name is not UTF-8.
use crate::net_ffi;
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
        let mut pmk = Zeroizing::new([0; 32]);
        match net_ffi::np_pmk(ssid, password, &mut pmk[..]) {
            0 => {}
            1 => return Err(ProfileError::Ssid),
            _ => return Err(ProfileError::Passphrase),
        }
        let mut name = [0; 32];
        name[..ssid.len()].copy_from_slice(ssid);
        Ok(Self { ssid: name, length: ssid.len(), pmk })
    }

    /// The SSID identifies the profile externally. Its settings contain only
    /// the derived key, which must receive the same protection as the password.
    pub fn settings(&self, auto_connect: bool) -> Zeroizing<alloc::vec::Vec<u8>> {
        let mut data = Zeroizing::new(alloc::vec![0; 144]);
        let length = net_ffi::np_settings(&self.pmk[..], auto_connect, &mut data);
        assert_ne!(length, 0);
        data.truncate(length);
        data
    }

    pub fn from_settings(ssid: &[u8], data: &[u8]) -> Option<(Self, bool)> {
        Self::load(data, Some(ssid))
    }

    /// A standalone deployment profile puts the network name in [Network].
    pub fn from_config(data: &[u8]) -> Option<(Self, bool)> {
        Self::load(data, None)
    }

    fn load(data: &[u8], ssid: Option<&[u8]>) -> Option<(Self, bool)> {
        let mut name = [0; 32];
        let mut pmk = Zeroizing::new([0; 32]);
        let saved = net_ffi::np_load(data, ssid.unwrap_or_default(), ssid.is_none(), &mut name, &mut pmk[..]);
        if saved.length == 0 { return None; }
        Some((Self { ssid: name, length: saved.length, pmk }, saved.auto_connect))
    }

    pub fn ssid(&self) -> &[u8] { &self.ssid[..self.length] }

    /// KCK, KEK and CCMP temporal key, in EAPOL key derivation order.
    pub fn pairwise_key(&self, ap: &[u8; 6], station: &[u8; 6], anonce: &[u8; 32],
                        snonce: &[u8; 32]) -> Zeroizing<[u8; 48]> {
        let mut result = Zeroizing::new([0; 48]);
        assert!(net_ffi::np_ptk(&self.pmk[..], ap, station, anonce, snonce, &mut result[..]));
        result
    }

    /// Consume an EAPOL packet without its Ethernet header and produce message
    /// two. The RSN information element must match the station's association.
    pub fn answer_key_offer(&self, offer: &[u8], ap: &[u8;6], station: &[u8;6],
                            snonce: &[u8;32], rsn_ie: &[u8]) -> Option<(PendingHandshake, alloc::vec::Vec<u8>)> {
        let mut reply = [0; 99 + 257];
        let id = net_ffi::np_offer(&self.pmk[..], offer, ap, station, snonce, rsn_ie, &mut reply);
        if id == 0 { return None; }
        Some((PendingHandshake { id }, reply[..99 + rsn_ie.len()].to_vec()))
    }
}

/// Pending four-way handshake, retained while awaiting the authenticator's MIC.
/// The caller supplies a fresh station nonce from the system RNG per exchange.
pub struct PendingHandshake {
    id: u64,
}

impl Drop for PendingHandshake {
    fn drop(&mut self) {
        net_ffi::np_cancel(self.id);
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
        let mut keys = Zeroizing::new([0; 138]);
        if !net_ffi::np_install(self.id, packet, advertised_rsn_ie, &mut keys[..]) {
            return None;
        }
        Some(AcceptedKeys {
            pairwise: Zeroizing::new(keys[..16].try_into().unwrap()),
            group: Zeroizing::new(keys[16..32].try_into().unwrap()),
            group_index: keys[32],
            group_receive_counter: keys[33..39].try_into().unwrap(),
            acknowledgement: keys[39..].try_into().unwrap(),
        })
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

    const RSN: [u8; 22] = [48,20,1,0,0,15,172,4,1,0,0,15,172,4,1,0,0,15,172,2,0,0];

    fn key_offer() -> [u8; 99] {
        let mut offer = [0; 99];
        offer[..9].copy_from_slice(&[2,3,0,95,2,0,0x8a,0,16]);
        offer[16] = 1;
        offer[17..49].fill(3);
        offer
    }

    #[test]
    fn dropping_pending_exchanges_reclaims_slots() {
        let profile = PersonalProfile::new(b"IEEE", b"password").unwrap();
        for _ in 0..32 {
            let (pending, _) = profile.answer_key_offer(&key_offer(), &[1;6], &[2;6], &[4;32], &RSN).unwrap();
            let id = pending.id;
            drop(pending);
            assert!(!net_ffi::np_cancel(id));
        }
    }

    #[test]
    fn key_offer_reply_binds_addresses_nonces_replay_and_rsn() {
        let profile = PersonalProfile::new(b"IEEE", b"password").unwrap();
        let mut offer = key_offer();
        let (_, reply) = profile.answer_key_offer(&offer, &[1;6], &[2;6], &[4;32], &RSN).unwrap();
        assert_eq!(reply[81..97], [0x63,0x4e,0x95,0xfe,0xe7,0x5c,0x38,0xf7,0x5a,0xe3,0x8d,0x0b,0x47,0xbe,0x69,0x04]);
        offer[5] |= 1;
        assert!(profile.answer_key_offer(&offer, &[1;6], &[2;6], &[4;32], &RSN).is_none());
    }

    #[test]
    fn install_requires_valid_mic_matching_rsn_and_fresh_replay() {
        let profile = PersonalProfile::new(b"IEEE", b"password").unwrap();
        let (mut pending, _) = profile.answer_key_offer(&key_offer(), &[1;6], &[2;6], &[4;32], &RSN).unwrap();
        let mut msg = [
            0x02, 0x03, 0x00, 0x97, 0x02, 0x13, 0xca, 0x00, 0x10, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x02, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03,
            0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03,
            0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03,
            0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x99, 0xc2, 0xe8,
            0xd7, 0x54, 0xa1, 0x17, 0x06, 0x4d, 0xeb, 0xf8, 0x7c, 0xab, 0xf1, 0x07,
            0x92, 0x00, 0x38, 0x79, 0x07, 0x33, 0xa0, 0x76, 0x2f, 0x62, 0x42, 0x21,
            0x62, 0x79, 0xae, 0x55, 0x33, 0xc0, 0x0e, 0xad, 0x7e, 0x6b, 0x84, 0xdd,
            0x80, 0x6f, 0xd2, 0xdb, 0x0b, 0x00, 0x63, 0xf3, 0xc1, 0xb6, 0x70, 0x7c,
            0xc1, 0x5d, 0x59, 0x06, 0x48, 0xee, 0x7f, 0x4e, 0x75, 0xef, 0x01, 0xe7,
            0x39, 0xec, 0x09, 0x02, 0xb4, 0x95, 0x36, 0x82, 0xeb, 0xed, 0xa1,
        ];
        msg[81] ^= 1;
        assert!(pending.accept_install(&msg, &RSN).is_none());
        msg[81] ^= 1;
        assert!(pending.accept_install(&msg, &[]).is_none());
        let keys = pending.accept_install(&msg, &RSN).unwrap();
        assert!(keys.group[..] == [11;16] && keys.group_index == 2);
        let key = profile.pairwise_key(&[1;6], &[2;6], &[3;32], &[4;32]);
        assert_eq!(keys.pairwise[..], key[32..]);
        assert_eq!(keys.group_receive_counter, [1,2,3,4,5,6]);
        assert_eq!(&keys.acknowledgement[81..97], &[
            0x3f, 0xca, 0xa2, 0xa2, 0x40, 0xdb, 0xc5, 0x98, 0xdd, 0x75, 0x03, 0x26, 0x96, 0x6f, 0x58, 0x96,
        ]);
        assert_eq!(&keys.acknowledgement[5..7], &[3,10]);
        assert!(pending.accept_install(&msg, &RSN).is_none());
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
