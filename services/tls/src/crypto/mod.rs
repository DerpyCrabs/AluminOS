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
    entropy: &'static dyn Entropy,
}
impl Runtime {
    pub const fn new(entropy: &'static dyn Entropy) -> Self {
        Self { entropy, hybrid: hybrid::Group(entropy) }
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
            kx_groups: vec![&self.hybrid, self],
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
