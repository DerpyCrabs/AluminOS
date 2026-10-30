//! Versioned Mozilla public trust anchors, explicitly selected by the browser.
use alloc::vec::Vec;
use crate::{Error, MAX_INPUT, MAX_ROOTS};

pub fn public_roots() -> Result<Vec<Vec<u8>>, Error> {
    decode(include_bytes!("../../../resources/tls/public-roots.bin"))
}

fn decode(mut bytes: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let mut roots = Vec::new();
    while !bytes.is_empty() {
        let length = bytes.get(..4).ok_or(Error::InvalidConfig)?;
        let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
        if length == 0 || length > MAX_INPUT || roots.len() == MAX_ROOTS {
            return Err(Error::InvalidConfig);
        }
        bytes = &bytes[4..];
        roots.push(bytes.get(..length).ok_or(Error::InvalidConfig)?.to_vec());
        bytes = &bytes[length..];
    }
    if roots.is_empty() { return Err(Error::InvalidConfig); }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_public_store_is_accepted_without_fixture_roots() {
        let roots = public_roots().unwrap();
        assert!(roots.len() > 64);
        let mut store = rustls::RootCertStore::empty();
        for root in roots { store.add(rustls::pki_types::CertificateDer::from(root)).unwrap(); }
        assert_eq!(store.len(), 118);
    }
    #[test]
    fn malformed_or_unbounded_store_is_rejected() {
        for bytes in [&b""[..], &b"\x01"[..], &b"\0\0\0\0"[..], &b"\x02\0\0\0\x30"[..], &b"\xff\xff\xff\xff"[..]] {
            assert_eq!(decode(bytes), Err(Error::InvalidConfig));
        }
        assert_eq!(decode(&[1,0,0,0,0x30].repeat(MAX_ROOTS + 1)), Err(Error::InvalidConfig));
    }
}
