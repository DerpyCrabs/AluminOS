//! Client-side X25519MLKEM768. Both wire shares and the TLS shared secret
//! place the ML-KEM component before the X25519 component.
use super::{Entropy, Exchange};
use alloc::{boxed::Box, vec::Vec};
use ml_kem::{
    Decapsulate, KeyExport,
    ml_kem_768::{Ciphertext, DecapsulationKey},
};
use rustls::{
    Error, NamedGroup, PeerMisbehaved,
    crypto::{ActiveKeyExchange, SharedSecret, SupportedKxGroup},
};
use zeroize::Zeroize;

#[derive(Debug)]
pub(super) struct Group(pub(super) &'static dyn Entropy);

impl SupportedKxGroup for Group {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, Error> {
        let classical = Exchange::start(self.0)?;
        let mut seed = ml_kem::Seed::default();
        let filled = self.0.fill(seed.as_mut_slice());
        if filled.is_err() {
            seed.as_mut_slice().zeroize();
            return Err(Error::FailedToGetRandomBytes);
        }
        let key = DecapsulationKey::from_seed(seed);
        seed.as_mut_slice().zeroize();
        let mut public = key.encapsulation_key().to_bytes().to_vec();
        public.extend_from_slice(classical.pub_key());
        Ok(Box::new(Active {
            key,
            classical,
            public,
        }))
    }

    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

struct Active {
    key: DecapsulationKey,
    classical: Box<dyn ActiveKeyExchange>,
    public: Vec<u8>,
}

impl ActiveKeyExchange for Active {
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }

    fn hybrid_component(&self) -> Option<(NamedGroup, &[u8])> {
        Some((self.classical.group(), self.classical.pub_key()))
    }

    fn complete_hybrid_component(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        self.classical.complete(peer)
    }

    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, Error> {
        let (ciphertext, x25519) = peer
            .split_at_checked(1088)
            .ok_or(PeerMisbehaved::InvalidKeyShare)?;
        let ciphertext: &Ciphertext = ciphertext
            .try_into()
            .map_err(|_| PeerMisbehaved::InvalidKeyShare)?;
        let classical = self.classical.complete(x25519)?;
        let mut kem = self.key.decapsulate(ciphertext);
        let mut combined = Vec::with_capacity(kem.len() + classical.secret_bytes().len());
        combined.extend_from_slice(&kem);
        combined.extend_from_slice(classical.secret_bytes());
        kem.as_mut_slice().zeroize();
        Ok(SharedSecret::from(combined))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntropyError;
    use ml_kem::{B32, ml_kem_768::EncapsulationKey};
    use x25519_dalek::{PublicKey, StaticSecret};

    #[derive(Debug)]
    struct Fixture;
    impl Entropy for Fixture {
        fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(0x83);
            Ok(())
        }
    }

    #[test]
    fn hybrid_wire_shares_agree_with_peer_and_reject_invalid_classical_share() {
        let active = Group(&Fixture).start().unwrap();
        let (encoded, public) = active.pub_key().split_at(1184);
        let ek = EncapsulationKey::new(encoded.try_into().unwrap()).unwrap();
        let (ciphertext, kem_secret) = ek.encapsulate_deterministic(&B32::from([0x27; 32]));
        let peer = StaticSecret::from([0x49; 32]);
        let classical =
            peer.diffie_hellman(&PublicKey::from(<[u8; 32]>::try_from(public).unwrap()));
        let mut reply = ciphertext.to_vec();
        reply.extend_from_slice(PublicKey::from(&peer).as_bytes());
        let mut expected = kem_secret.to_vec();
        expected.extend_from_slice(classical.as_bytes());
        assert_eq!(active.complete(&reply).unwrap().secret_bytes(), expected);

        reply[1088..].fill(0);
        assert!(Group(&Fixture).start().unwrap().complete(&reply).is_err());
        assert!(
            Group(&Fixture)
                .start()
                .unwrap()
                .complete(&reply[..1087])
                .is_err()
        );
    }
}
