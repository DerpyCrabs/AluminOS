//! Versioned Mozilla public trust anchors, explicitly selected by the browser.
use alloc::vec::Vec;
use crate::Error;

pub fn public_roots() -> Result<Vec<Vec<u8>>, Error> {
    decode(include_bytes!("../../../resources/tls/public-roots.bin"))
}

fn decode(mut bytes: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let mut roots = Vec::new();
    while !bytes.is_empty() {
        let length = bytes.get(..4).ok_or(Error::InvalidConfig)?;
        let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
        if length == 0 {
            return Err(Error::InvalidConfig);
        }
        bytes = &bytes[4..];
        let source=bytes.get(..length).ok_or(Error::InvalidConfig)?;
        roots.try_reserve(1).map_err(|_|Error::Capacity)?;
        let mut root=Vec::new();root.try_reserve_exact(length).map_err(|_|Error::Capacity)?;root.extend_from_slice(source);
        roots.push(root);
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
    fn malformed_store_is_rejected_but_owned_store_has_no_count_ceiling() {
        for bytes in [&b""[..], &b"\x01"[..], &b"\0\0\0\0"[..], &b"\x02\0\0\0\x30"[..], &b"\xff\xff\xff\xff"[..]] {
            assert_eq!(decode(bytes), Err(Error::InvalidConfig));
        }
        assert_eq!(decode(&[1,0,0,0,0x30].repeat(1025)).unwrap().len(),1025);
        let mut encoded=(131_073u32).to_le_bytes().to_vec();encoded.resize(4+131_073,0x30);
        assert_eq!(decode(&encoded).unwrap()[0].len(),131_073);
    }
}
