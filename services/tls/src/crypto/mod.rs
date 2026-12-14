//! Minimal RustCrypto provider. AEAD/hash/HMAC adapted from rustls v0.23.35
//! provider-example (MIT license included). This is not an audited provider.
mod aead;
mod hash;
mod hybrid;
mod hmac;
mod verify;
use alloc::{boxed::Box, sync::Arc, vec};
use rustls::{
    crypto::{self, SupportedKxGroup},
    pki_types::PrivateKeyDer,
};
use zeroize::Zeroize;

pub(crate) fn verification_algorithms() -> rustls::crypto::WebPkiSupportedAlgorithms {
    verify::ALGORITHMS
}

/// Failure to obtain cryptographically secure random bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntropyError;
/// Caller-owned, synchronized cryptographic entropy source. Every successful call
/// must fill every byte with fresh cryptographically secure randomness. Fail closed
/// when the source is unavailable; never substitute a fixed seed or timestamp.
pub trait Entropy: core::fmt::Debug + Send + Sync {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError>;
}
/// Long-lived provider context. Create once in platform-owned static storage (or
/// a boot-lifetime allocation). No process default provider or global RNG is set.
#[derive(Debug)]
pub struct Runtime {
    hybrid: hybrid::Group,
    p256: EcdhP256,
    p384: EcdhP384,
    entropy: &'static dyn Entropy,
}
impl Runtime {
    pub const fn new(entropy: &'static dyn Entropy) -> Self {
        Self {
            entropy,
            hybrid: hybrid::Group(entropy),
            p256: EcdhP256(entropy),
            p384: EcdhP384(entropy),
        }
    }
    pub(crate) fn provider(&'static self) -> crypto::CryptoProvider {
        crypto::CryptoProvider {
            cipher_suites: vec![
                CHACHA20,
                AES128,
                AES256,
                TLS12_ECDHE_ECDSA_AES128_GCM,
                TLS12_ECDHE_ECDSA_AES256_GCM,
                TLS12_ECDHE_ECDSA_CHACHA20,
                TLS12_ECDHE_RSA_AES128_GCM,
                TLS12_ECDHE_RSA_AES256_GCM,
                TLS12_ECDHE_RSA_CHACHA20,
            ],
            kx_groups: vec![&self.hybrid, self, &self.p256, &self.p384],
            signature_verification_algorithms: verify::ALGORITHMS,
            secure_random: self,
            key_provider: self,
        }
    }
}
impl crypto::SecureRandom for Runtime {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), crypto::GetRandomFailed> {
        self.entropy
            .fill(bytes)
            .map_err(|_| crypto::GetRandomFailed)
    }
}
impl crypto::KeyProvider for Runtime {
    fn load_private_key(
        &self,
        _: PrivateKeyDer<'static>,
    ) -> Result<Arc<dyn rustls::sign::SigningKey>, rustls::Error> {
        Err(rustls::Error::General(
            "client authentication unsupported".into(),
        ))
    }
}
impl SupportedKxGroup for Runtime {
    fn start(&self) -> Result<Box<dyn crypto::ActiveKeyExchange>, rustls::Error> {
        Exchange::start(self.entropy)
    }
    fn name(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::X25519
    }
}
impl Exchange {
    fn start(entropy: &dyn Entropy) -> Result<Box<dyn crypto::ActiveKeyExchange>, rustls::Error> {
        let mut seed = [0u8; 32];
        if entropy.fill(&mut seed).is_err() {
            seed.zeroize();
            return Err(rustls::Error::FailedToGetRandomBytes);
        }
        let secret = x25519_dalek::StaticSecret::from(seed);
        seed.zeroize();
        let public = x25519_dalek::PublicKey::from(&secret);
        Ok(Box::new(Exchange { secret, public }))
    }
}
struct Exchange {
    secret: x25519_dalek::StaticSecret,
    public: x25519_dalek::PublicKey,
}
impl crypto::ActiveKeyExchange for Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<crypto::SharedSecret, rustls::Error> {
        let peer: [u8; 32] = peer
            .try_into()
            .map_err(|_| rustls::PeerMisbehaved::InvalidKeyShare)?;
        let shared = self
            .secret
            .diffie_hellman(&x25519_dalek::PublicKey::from(peer));
        // RFC 7748: reject non-contributory/low-order peer keys.
        if !shared.was_contributory() {
            return Err(rustls::PeerMisbehaved::InvalidKeyShare.into());
        }
        Ok(crypto::SharedSecret::from(shared.as_bytes().as_slice()))
    }
    fn pub_key(&self) -> &[u8] {
        self.public.as_bytes()
    }
    fn group(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::X25519
    }
}
#[derive(Debug)]
struct EcdhP256(&'static dyn Entropy);
struct P256Exchange {
    secret: p256::SecretKey,
    public: [u8; 65],
}
impl SupportedKxGroup for EcdhP256 {
    fn start(&self) -> Result<Box<dyn crypto::ActiveKeyExchange>, rustls::Error> {
        let mut seed = [0u8; 32];
        for _ in 0..16 {
            if self.0.fill(&mut seed).is_err() {
                seed.zeroize();
                return Err(rustls::Error::FailedToGetRandomBytes);
            }
            if let Ok(secret) = p256::SecretKey::from_slice(&seed) {
                seed.zeroize();
                let encoded = p256::EncodedPoint::from(secret.public_key());
                let public: [u8; 65] = encoded
                    .as_bytes()
                    .try_into()
                    .map_err(|_| rustls::Error::FailedToGetRandomBytes)?;
                return Ok(Box::new(P256Exchange { secret, public }));
            }
        }
        seed.zeroize();
        Err(rustls::Error::FailedToGetRandomBytes)
    }
    fn name(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::secp256r1
    }
}
impl crypto::ActiveKeyExchange for P256Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<crypto::SharedSecret, rustls::Error> {
        use p256::elliptic_curve::point::AffineCoordinates;
        let peer_pk = p256::PublicKey::from_sec1_bytes(peer)
            .map_err(|_| rustls::PeerMisbehaved::InvalidKeyShare)?;
        let shared = (p256::ProjectivePoint::from(peer_pk.as_affine())
            * *self.secret.to_nonzero_scalar().as_ref())
            .to_affine();
        if bool::from(p256::elliptic_curve::group::prime::PrimeCurveAffine::is_identity(&shared)) {
            return Err(rustls::PeerMisbehaved::InvalidKeyShare.into());
        }
        let mut x = shared.x();
        let secret = crypto::SharedSecret::from(x.as_slice());
        x.zeroize();
        Ok(secret)
    }
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::secp256r1
    }
}
#[derive(Debug)]
struct EcdhP384(&'static dyn Entropy);
struct P384Exchange {
    secret: p384::SecretKey,
    public: [u8; 97],
}
impl SupportedKxGroup for EcdhP384 {
    fn start(&self) -> Result<Box<dyn crypto::ActiveKeyExchange>, rustls::Error> {
        let mut seed = [0u8; 48];
        for _ in 0..16 {
            if self.0.fill(&mut seed).is_err() {
                seed.zeroize();
                return Err(rustls::Error::FailedToGetRandomBytes);
            }
            if let Ok(secret) = p384::SecretKey::from_slice(&seed) {
                seed.zeroize();
                let encoded = p384::EncodedPoint::from(secret.public_key());
                let public: [u8; 97] = encoded
                    .as_bytes()
                    .try_into()
                    .map_err(|_| rustls::Error::FailedToGetRandomBytes)?;
                return Ok(Box::new(P384Exchange { secret, public }));
            }
        }
        seed.zeroize();
        Err(rustls::Error::FailedToGetRandomBytes)
    }
    fn name(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::secp384r1
    }
}
impl crypto::ActiveKeyExchange for P384Exchange {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<crypto::SharedSecret, rustls::Error> {
        use p384::elliptic_curve::point::AffineCoordinates;
        let peer_pk = p384::PublicKey::from_sec1_bytes(peer)
            .map_err(|_| rustls::PeerMisbehaved::InvalidKeyShare)?;
        let shared = (p384::ProjectivePoint::from(peer_pk.as_affine())
            * *self.secret.to_nonzero_scalar().as_ref())
            .to_affine();
        if bool::from(p384::elliptic_curve::group::prime::PrimeCurveAffine::is_identity(&shared)) {
            return Err(rustls::PeerMisbehaved::InvalidKeyShare.into());
        }
        let mut x = shared.x();
        let secret = crypto::SharedSecret::from(x.as_slice());
        x.zeroize();
        Ok(secret)
    }
    fn pub_key(&self) -> &[u8] {
        &self.public
    }
    fn group(&self) -> rustls::NamedGroup {
        rustls::NamedGroup::secp384r1
    }
}
macro_rules! suite {
    ($id:ident, $hash:ident, $cipher:ident, $limit:expr) => {
        rustls::SupportedCipherSuite::Tls13(&rustls::Tls13CipherSuite {
            common: crypto::CipherSuiteCommon {
                suite: rustls::CipherSuite::$id,
                hash_provider: &hash::Algorithm::$hash,
                confidentiality_limit: $limit,
            },
            hkdf_provider: &crypto::tls13::HkdfUsingHmac(&hmac::Algorithm::$hash),
            aead_alg: &aead::Algorithm(aead::$cipher),
            quic: None,
        })
    }
}
static CHACHA20: rustls::SupportedCipherSuite = suite!(TLS13_CHACHA20_POLY1305_SHA256, Sha256, ChaCha20, u64::MAX);
static AES128: rustls::SupportedCipherSuite = suite!(TLS13_AES_128_GCM_SHA256, Sha256, Aes128, 1 << 24);
static AES256: rustls::SupportedCipherSuite = suite!(TLS13_AES_256_GCM_SHA384, Sha384, Aes256, 1 << 24);

static TLS12_ECDSA_SCHEMES: &[rustls::SignatureScheme] = &[
    rustls::SignatureScheme::ECDSA_NISTP384_SHA384,
    rustls::SignatureScheme::ECDSA_NISTP256_SHA256,
];
static TLS12_RSA_SCHEMES: &[rustls::SignatureScheme] = &[
    rustls::SignatureScheme::RSA_PSS_SHA512,
    rustls::SignatureScheme::RSA_PSS_SHA384,
    rustls::SignatureScheme::RSA_PSS_SHA256,
    rustls::SignatureScheme::RSA_PKCS1_SHA512,
    rustls::SignatureScheme::RSA_PKCS1_SHA384,
    rustls::SignatureScheme::RSA_PKCS1_SHA256,
];
macro_rules! suite12 {
    ($id:ident, $hash:ident, $sign:ident, $aead:expr, $limit:expr) => {
        rustls::SupportedCipherSuite::Tls12(&rustls::Tls12CipherSuite {
            common: crypto::CipherSuiteCommon {
                suite: rustls::CipherSuite::$id,
                hash_provider: &hash::Algorithm::$hash,
                confidentiality_limit: $limit,
            },
            kx: crypto::KeyExchangeAlgorithm::ECDHE,
            sign: $sign,
            aead_alg: $aead,
            prf_provider: &crypto::tls12::PrfUsingHmac(&hmac::Algorithm::$hash),
        })
    };
}
static TLS12_ECDHE_ECDSA_AES128_GCM: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
    Sha256,
    TLS12_ECDSA_SCHEMES,
    &aead::Tls12Gcm(aead::Aes128),
    1 << 24
);
static TLS12_ECDHE_ECDSA_AES256_GCM: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
    Sha384,
    TLS12_ECDSA_SCHEMES,
    &aead::Tls12Gcm(aead::Aes256),
    1 << 24
);
static TLS12_ECDHE_ECDSA_CHACHA20: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
    Sha256,
    TLS12_ECDSA_SCHEMES,
    &aead::Tls12ChaCha20,
    u64::MAX
);
static TLS12_ECDHE_RSA_AES128_GCM: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
    Sha256,
    TLS12_RSA_SCHEMES,
    &aead::Tls12Gcm(aead::Aes128),
    1 << 24
);
static TLS12_ECDHE_RSA_AES256_GCM: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
    Sha384,
    TLS12_RSA_SCHEMES,
    &aead::Tls12Gcm(aead::Aes256),
    1 << 24
);
static TLS12_ECDHE_RSA_CHACHA20: rustls::SupportedCipherSuite = suite12!(
    TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    Sha256,
    TLS12_RSA_SCHEMES,
    &aead::Tls12ChaCha20,
    u64::MAX
);

#[cfg(test)]
mod kx_tests {
    use super::*;
    use core::sync::atomic::{AtomicU8, Ordering};

    #[derive(Debug)]
    struct TestEntropy(AtomicU8);
    impl Entropy for TestEntropy {
        fn fill(&self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            let mut v = self.0.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            for b in bytes.iter_mut() {
                *b = v;
                v = v.wrapping_mul(37).wrapping_add(13);
            }
            Ok(())
        }
    }

    static ENTROPY: TestEntropy = TestEntropy(AtomicU8::new(1));

    #[test]
    fn p256_and_p384_ecdhe_agree_and_reject_invalid_peer_keys() {
        let p256 = EcdhP256(&ENTROPY);
        let a = p256.start().unwrap();
        let b = p256.start().unwrap();
        let a_pub = a.pub_key().to_vec();
        let b_pub = b.pub_key().to_vec();
        assert_eq!(a_pub.len(), 65);
        assert_eq!(a_pub[0], 0x04);
        assert_eq!(
            a.complete(&b_pub).unwrap().secret_bytes(),
            b.complete(&a_pub).unwrap().secret_bytes()
        );
        assert!(p256.start().unwrap().complete(&[0u8; 65]).is_err());

        let p384 = EcdhP384(&ENTROPY);
        let a = p384.start().unwrap();
        let b = p384.start().unwrap();
        let a_pub = a.pub_key().to_vec();
        let b_pub = b.pub_key().to_vec();
        assert_eq!(a_pub.len(), 97);
        assert_eq!(a_pub[0], 0x04);
        assert_eq!(
            a.complete(&b_pub).unwrap().secret_bytes(),
            b.complete(&a_pub).unwrap().secret_bytes()
        );
        assert!(p384.start().unwrap().complete(&[0u8; 97]).is_err());
    }
}
