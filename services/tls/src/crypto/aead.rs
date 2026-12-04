use alloc::boxed::Box;

use chacha20poly1305::aead::Buffer;
use chacha20poly1305::{AeadInPlace, KeyInit, KeySizeUser};
use chacha20poly1305::aead::consts::{U0, U12, U16};
use rustls::crypto::cipher::{
    AeadKey, BorrowedPayload, InboundOpaqueMessage, InboundPlainMessage, Iv, KeyBlockShape,
    MessageDecrypter, MessageEncrypter, NONCE_LEN, Nonce, OutboundOpaqueMessage,
    OutboundPlainMessage, PrefixedPayload, Tls12AeadAlgorithm, Tls13AeadAlgorithm,
    UnsupportedOperationError, make_tls12_aad, make_tls13_aad,
};
use rustls::{ConnectionTrafficSecrets, ContentType, ProtocolVersion};

trait RecordAlgorithm {
    type Cipher: AeadInPlace<NonceSize = U12, TagSize = U16, CiphertextOverhead = U0> + KeyInit + Send + Sync + 'static;
    fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets;
}

macro_rules! algorithm {
    ($name:ident, $cipher:ty, $secrets:ident) => {
        pub(crate) struct $name;
        impl RecordAlgorithm for $name {
            type Cipher = $cipher;
            fn secrets(key: AeadKey, iv: Iv) -> ConnectionTrafficSecrets {
                ConnectionTrafficSecrets::$secrets { key, iv }
            }
        }
    };
}
algorithm!(ChaCha20, chacha20poly1305::ChaCha20Poly1305, Chacha20Poly1305);
algorithm!(Aes128, aes_gcm::Aes128Gcm, Aes128Gcm);
algorithm!(Aes256, aes_gcm::Aes256Gcm, Aes256Gcm);

pub(crate) struct Algorithm<A>(pub(crate) A);
impl<A: RecordAlgorithm + Send + Sync> Tls13AeadAlgorithm for Algorithm<A> {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(Record::<A::Cipher>::new(key, iv))
    }
    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(Record::<A::Cipher>::new(key, iv))
    }
    fn key_len(&self) -> usize { A::Cipher::key_size() }
    fn extract_keys(&self, key: AeadKey, iv: Iv) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(A::secrets(key, iv))
    }
}

struct Record<C> { cipher: C, iv: Iv }
impl<C: KeyInit> Record<C> {
    fn new(key: AeadKey, iv: Iv) -> Self {
        Self { cipher: C::new_from_slice(key.as_ref()).expect("rustls uses the suite key length"), iv }
    }
}

impl<C: AeadInPlace<NonceSize = U12> + Send + Sync> MessageEncrypter for Record<C> {
    fn encrypt(
        &mut self,
        m: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, rustls::Error> {
        let total_len = self.encrypted_payload_len(m.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total_len);

        payload.extend_from_chunks(&m.payload);
        payload.extend_from_slice(&m.typ.to_array());
        let nonce = chacha20poly1305::Nonce::from(Nonce::new(&self.iv, seq).0);
        let aad = make_tls13_aad(total_len);

        self.cipher
            .encrypt_in_place(&nonce, &aad, &mut EncryptBufferAdapter(&mut payload))
            .map_err(|_| rustls::Error::EncryptError)
            .map(|_| {
                OutboundOpaqueMessage::new(
                    ContentType::ApplicationData,
                    ProtocolVersion::TLSv1_2,
                    payload,
                )
            })
    }

    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        payload_len + 1 + TAG_BYTES
    }
}

impl<C: AeadInPlace<NonceSize = U12> + Send + Sync> MessageDecrypter for Record<C> {
    fn decrypt<'a>(
        &mut self,
        mut m: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, rustls::Error> {
        let payload = &mut m.payload;
        let nonce = chacha20poly1305::Nonce::from(Nonce::new(&self.iv, seq).0);
        let aad = make_tls13_aad(payload.len());

        self.cipher
            .decrypt_in_place(&nonce, &aad, &mut DecryptBufferAdapter(payload))
            .map_err(|_| rustls::Error::DecryptError)?;

        m.into_tls13_unpadded_message()
    }
}

const TAG_BYTES: usize = 16;
const GCM_EXPLICIT_NONCE_LEN: usize = 8;
const GCM_OVERHEAD: usize = GCM_EXPLICIT_NONCE_LEN + TAG_BYTES;
const MAX_TLS12_FRAGMENT_LEN: usize = 16384;

fn gcm_iv(write_iv: &[u8], explicit: &[u8]) -> Iv {
    let mut iv = [0u8; NONCE_LEN];
    iv[..4].copy_from_slice(write_iv);
    iv[4..].copy_from_slice(explicit);
    Iv::new(iv)
}

pub(crate) struct Tls12Gcm<A>(pub(crate) A);
impl<A: RecordAlgorithm + Send + Sync + 'static> Tls12AeadAlgorithm for Tls12Gcm<A> {
    fn encrypter(&self, key: AeadKey, write_iv: &[u8], explicit: &[u8]) -> Box<dyn MessageEncrypter> {
        Box::new(Tls12GcmEncrypter::<A::Cipher> {
            cipher: A::Cipher::new_from_slice(key.as_ref()).expect("rustls uses the suite key length"),
            iv: gcm_iv(write_iv, explicit),
        })
    }
    fn decrypter(&self, key: AeadKey, dec_iv: &[u8]) -> Box<dyn MessageDecrypter> {
        let mut salt = [0u8; 4];
        salt.copy_from_slice(dec_iv);
        Box::new(Tls12GcmDecrypter::<A::Cipher> {
            cipher: A::Cipher::new_from_slice(key.as_ref()).expect("rustls uses the suite key length"),
            salt,
        })
    }
    fn key_block_shape(&self) -> KeyBlockShape {
        KeyBlockShape {
            enc_key_len: A::Cipher::key_size(),
            fixed_iv_len: 4,
            explicit_nonce_len: GCM_EXPLICIT_NONCE_LEN,
        }
    }
    fn extract_keys(
        &self,
        key: AeadKey,
        write_iv: &[u8],
        explicit: &[u8],
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(A::secrets(key, gcm_iv(write_iv, explicit)))
    }
}

struct Tls12GcmEncrypter<C> { cipher: C, iv: Iv }
impl<C: AeadInPlace<NonceSize = U12, TagSize = U16> + Send + Sync> MessageEncrypter for Tls12GcmEncrypter<C> {
    fn encrypt(
        &mut self,
        m: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, rustls::Error> {
        let total_len = self.encrypted_payload_len(m.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total_len);
        let nonce_bytes = Nonce::new(&self.iv, seq).0;
        let nonce = chacha20poly1305::Nonce::from(nonce_bytes);
        let aad = make_tls12_aad(seq, m.typ, m.version, m.payload.len());
        payload.extend_from_slice(&nonce_bytes[4..]);
        payload.extend_from_chunks(&m.payload);
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, &aad, &mut payload.as_mut()[GCM_EXPLICIT_NONCE_LEN..])
            .map_err(|_| rustls::Error::EncryptError)?;
        payload.extend_from_slice(tag.as_slice());
        Ok(OutboundOpaqueMessage::new(m.typ, m.version, payload))
    }
    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        payload_len + GCM_OVERHEAD
    }
}

struct Tls12GcmDecrypter<C> { cipher: C, salt: [u8; 4] }
impl<C: AeadInPlace<NonceSize = U12, TagSize = U16> + Send + Sync> MessageDecrypter for Tls12GcmDecrypter<C> {
    fn decrypt<'a>(
        &mut self,
        mut m: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, rustls::Error> {
        let len = m.payload.len();
        if len < GCM_OVERHEAD {
            return Err(rustls::Error::DecryptError);
        }
        let plain_len = len - GCM_OVERHEAD;
        if plain_len > MAX_TLS12_FRAGMENT_LEN {
            return Err(rustls::Error::PeerSentOversizedRecord);
        }
        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes[..4].copy_from_slice(&self.salt);
        nonce_bytes[4..].copy_from_slice(&m.payload[..GCM_EXPLICIT_NONCE_LEN]);
        let nonce = chacha20poly1305::Nonce::from(nonce_bytes);
        let aad = make_tls12_aad(seq, m.typ, m.version, plain_len);
        let tag = *chacha20poly1305::Tag::from_slice(&m.payload[len - TAG_BYTES..]);
        self.cipher
            .decrypt_in_place_detached(
                &nonce,
                &aad,
                &mut m.payload[GCM_EXPLICIT_NONCE_LEN..len - TAG_BYTES],
                &tag,
            )
            .map_err(|_| rustls::Error::DecryptError)?;
        m.payload.copy_within(GCM_EXPLICIT_NONCE_LEN..len - TAG_BYTES, 0);
        m.payload.truncate(plain_len);
        Ok(m.into_plain_message())
    }
}

pub(crate) struct Tls12ChaCha20;
impl Tls12AeadAlgorithm for Tls12ChaCha20 {
    fn encrypter(&self, key: AeadKey, iv: &[u8], _: &[u8]) -> Box<dyn MessageEncrypter> {
        Box::new(Tls12ChaCha20Record {
            cipher: chacha20poly1305::ChaCha20Poly1305::new_from_slice(key.as_ref())
                .expect("rustls uses the suite key length"),
            iv: Iv::copy(iv),
        })
    }
    fn decrypter(&self, key: AeadKey, iv: &[u8]) -> Box<dyn MessageDecrypter> {
        Box::new(Tls12ChaCha20Record {
            cipher: chacha20poly1305::ChaCha20Poly1305::new_from_slice(key.as_ref())
                .expect("rustls uses the suite key length"),
            iv: Iv::copy(iv),
        })
    }
    fn key_block_shape(&self) -> KeyBlockShape {
        KeyBlockShape {
            enc_key_len: 32,
            fixed_iv_len: NONCE_LEN,
            explicit_nonce_len: 0,
        }
    }
    fn extract_keys(
        &self,
        key: AeadKey,
        iv: &[u8],
        _: &[u8],
    ) -> Result<ConnectionTrafficSecrets, UnsupportedOperationError> {
        Ok(ConnectionTrafficSecrets::Chacha20Poly1305 {
            key,
            iv: Iv::copy(iv),
        })
    }
}

struct Tls12ChaCha20Record { cipher: chacha20poly1305::ChaCha20Poly1305, iv: Iv }
impl MessageEncrypter for Tls12ChaCha20Record {
    fn encrypt(
        &mut self,
        m: OutboundPlainMessage<'_>,
        seq: u64,
    ) -> Result<OutboundOpaqueMessage, rustls::Error> {
        let total_len = self.encrypted_payload_len(m.payload.len());
        let mut payload = PrefixedPayload::with_capacity(total_len);
        payload.extend_from_chunks(&m.payload);
        let nonce = chacha20poly1305::Nonce::from(Nonce::new(&self.iv, seq).0);
        let aad = make_tls12_aad(seq, m.typ, m.version, m.payload.len());
        self.cipher
            .encrypt_in_place(&nonce, &aad, &mut EncryptBufferAdapter(&mut payload))
            .map_err(|_| rustls::Error::EncryptError)?;
        Ok(OutboundOpaqueMessage::new(m.typ, m.version, payload))
    }
    fn encrypted_payload_len(&self, payload_len: usize) -> usize {
        payload_len + TAG_BYTES
    }
}
impl MessageDecrypter for Tls12ChaCha20Record {
    fn decrypt<'a>(
        &mut self,
        mut m: InboundOpaqueMessage<'a>,
        seq: u64,
    ) -> Result<InboundPlainMessage<'a>, rustls::Error> {
        let len = m.payload.len();
        if len < TAG_BYTES {
            return Err(rustls::Error::DecryptError);
        }
        let plain_len = len - TAG_BYTES;
        if plain_len > MAX_TLS12_FRAGMENT_LEN {
            return Err(rustls::Error::PeerSentOversizedRecord);
        }
        let nonce = chacha20poly1305::Nonce::from(Nonce::new(&self.iv, seq).0);
        let aad = make_tls12_aad(seq, m.typ, m.version, plain_len);
        self.cipher
            .decrypt_in_place(&nonce, &aad, &mut DecryptBufferAdapter(&mut m.payload))
            .map_err(|_| rustls::Error::DecryptError)?;
        Ok(m.into_plain_message())
    }
}

struct EncryptBufferAdapter<'a>(&'a mut PrefixedPayload);

impl AsRef<[u8]> for EncryptBufferAdapter<'_> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl AsMut<[u8]> for EncryptBufferAdapter<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0.as_mut()
    }
}

impl Buffer for EncryptBufferAdapter<'_> {
    fn extend_from_slice(&mut self, other: &[u8]) -> chacha20poly1305::aead::Result<()> {
        self.0.extend_from_slice(other);
        Ok(())
    }

    fn truncate(&mut self, len: usize) {
        self.0.truncate(len)
    }
}

struct DecryptBufferAdapter<'a, 'p>(&'a mut BorrowedPayload<'p>);

impl AsRef<[u8]> for DecryptBufferAdapter<'_, '_> {
    fn as_ref(&self) -> &[u8] {
        self.0
    }
}

impl AsMut<[u8]> for DecryptBufferAdapter<'_, '_> {
    fn as_mut(&mut self) -> &mut [u8] {
        self.0
    }
}

impl Buffer for DecryptBufferAdapter<'_, '_> {
    fn extend_from_slice(&mut self, _: &[u8]) -> chacha20poly1305::aead::Result<()> {
        unreachable!("not used by `AeadInPlace::decrypt_in_place`")
    }

    fn truncate(&mut self, len: usize) {
        self.0.truncate(len)
    }
}
