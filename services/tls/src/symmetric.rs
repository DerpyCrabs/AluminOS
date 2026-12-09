#![forbid(unsafe_code)]
//! Pure-Rust symmetric AES-128/256 (GCM, CBC, ECB) helpers backed by the
//! existing `aes-gcm` / `aes` dependencies already pinned in `aluminos-tls`.

use aes_gcm::{
    Aes128Gcm, Aes256Gcm, KeyInit, Nonce,
    aead::{AeadInPlace, Tag},
    aes::{
        Aes128, Aes256,
        cipher::{BlockDecrypt, BlockEncrypt, generic_array::GenericArray},
    },
};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymmetricError {
    InvalidKeyLength,
    InvalidNonceLength,
    InvalidInputLength,
    AuthFailed,
    InvalidPadding,
}

/// Encrypts `plaintext` with AES-128-GCM or AES-256-GCM (12-byte nonce).
/// Returns `(ciphertext, tag16)`.
pub fn aes_gcm_encrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(Vec<u8>, [u8; 16]), SymmetricError> {
    if nonce.len() != 12 {
        return Err(SymmetricError::InvalidNonceLength);
    }
    let nonce = Nonce::from_slice(nonce);
    let mut buf = plaintext.to_vec();
    let tag: Tag<Aes256Gcm> = match key.len() {
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key)
                .map_err(|_| SymmetricError::InvalidKeyLength)?;
            cipher
                .encrypt_in_place_detached(nonce, aad, &mut buf)
                .map_err(|_| SymmetricError::AuthFailed)?
        }
        32 => {
            let cipher = Aes256Gcm::new_from_slice(key)
                .map_err(|_| SymmetricError::InvalidKeyLength)?;
            cipher
                .encrypt_in_place_detached(nonce, aad, &mut buf)
                .map_err(|_| SymmetricError::AuthFailed)?
        }
        _ => return Err(SymmetricError::InvalidKeyLength),
    };
    let mut tag_out = [0u8; 16];
    tag_out.copy_from_slice(tag.as_slice());
    Ok((buf, tag_out))
}

/// Decrypts `ciphertext` with AES-128-GCM or AES-256-GCM (12-byte nonce, 16-byte tag).
pub fn aes_gcm_decrypt(
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, SymmetricError> {
    if nonce.len() != 12 || tag.len() != 16 {
        return Err(SymmetricError::InvalidNonceLength);
    }
    let nonce = Nonce::from_slice(nonce);
    let tag = GenericArray::from_slice(tag);
    let mut buf = ciphertext.to_vec();
    match key.len() {
        16 => {
            let cipher = Aes128Gcm::new_from_slice(key)
                .map_err(|_| SymmetricError::InvalidKeyLength)?;
            cipher
                .decrypt_in_place_detached(nonce, aad, &mut buf, tag)
                .map_err(|_| SymmetricError::AuthFailed)?;
        }
        32 => {
            let cipher = Aes256Gcm::new_from_slice(key)
                .map_err(|_| SymmetricError::InvalidKeyLength)?;
            cipher
                .decrypt_in_place_detached(nonce, aad, &mut buf, tag)
                .map_err(|_| SymmetricError::AuthFailed)?;
        }
        _ => return Err(SymmetricError::InvalidKeyLength),
    }
    Ok(buf)
}

fn encrypt_block(key: &[u8], block: &mut [u8; 16]) -> Result<(), SymmetricError> {
    let ga = GenericArray::from_mut_slice(block);
    match key.len() {
        16 => {
            let c = Aes128::new_from_slice(key).map_err(|_| SymmetricError::InvalidKeyLength)?;
            c.encrypt_block(ga);
        }
        32 => {
            let c = Aes256::new_from_slice(key).map_err(|_| SymmetricError::InvalidKeyLength)?;
            c.encrypt_block(ga);
        }
        _ => return Err(SymmetricError::InvalidKeyLength),
    }
    Ok(())
}

fn decrypt_block(key: &[u8], block: &mut [u8; 16]) -> Result<(), SymmetricError> {
    let ga = GenericArray::from_mut_slice(block);
    match key.len() {
        16 => {
            let c = Aes128::new_from_slice(key).map_err(|_| SymmetricError::InvalidKeyLength)?;
            c.decrypt_block(ga);
        }
        32 => {
            let c = Aes256::new_from_slice(key).map_err(|_| SymmetricError::InvalidKeyLength)?;
            c.decrypt_block(ga);
        }
        _ => return Err(SymmetricError::InvalidKeyLength),
    }
    Ok(())
}

/// AES-128/256-CBC encrypt with optional PKCS#7 padding. Updates `iv` to the last ciphertext block.
pub fn aes_cbc_encrypt(
    key: &[u8],
    iv: &mut [u8; 16],
    input: &[u8],
    pkcs7_pad: bool,
) -> Result<Vec<u8>, SymmetricError> {
    if key.len() != 16 && key.len() != 32 {
        return Err(SymmetricError::InvalidKeyLength);
    }
    if !pkcs7_pad && input.len() % 16 != 0 {
        return Err(SymmetricError::InvalidInputLength);
    }
    let mut out = input.to_vec();
    if pkcs7_pad {
        let pad = 16 - (out.len() % 16);
        out.resize(out.len() + pad, pad as u8);
    }
    let mut prev = *iv;
    for chunk in out.chunks_exact_mut(16) {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        encrypt_block(key, &mut block)?;
        chunk.copy_from_slice(&block);
        prev = block;
    }
    *iv = prev;
    Ok(out)
}

/// AES-128/256-CBC decrypt with optional PKCS#7 unpadding. Updates `iv` to the last ciphertext block.
pub fn aes_cbc_decrypt(
    key: &[u8],
    iv: &mut [u8; 16],
    input: &[u8],
    pkcs7_unpad: bool,
) -> Result<Vec<u8>, SymmetricError> {
    if key.len() != 16 && key.len() != 32 {
        return Err(SymmetricError::InvalidKeyLength);
    }
    if input.len() % 16 != 0 || (pkcs7_unpad && input.is_empty()) {
        return Err(SymmetricError::InvalidInputLength);
    }
    let mut out = input.to_vec();
    let mut prev = *iv;
    for chunk in out.chunks_exact_mut(16) {
        let mut ct = [0u8; 16];
        ct.copy_from_slice(chunk);
        let mut block = ct;
        decrypt_block(key, &mut block)?;
        for i in 0..16 {
            chunk[i] = block[i] ^ prev[i];
        }
        prev = ct;
    }
    *iv = prev;
    if pkcs7_unpad {
        let pad = *out.last().ok_or(SymmetricError::InvalidPadding)? as usize;
        if pad == 0 || pad > 16 || pad > out.len() {
            return Err(SymmetricError::InvalidPadding);
        }
        let start = out.len() - pad;
        if !out[start..].iter().all(|&b| b as usize == pad) {
            return Err(SymmetricError::InvalidPadding);
        }
        out.truncate(start);
    }
    Ok(out)
}

/// AES-128/256-ECB encrypt with optional PKCS#7 padding.
pub fn aes_ecb_encrypt(
    key: &[u8],
    input: &[u8],
    pkcs7_pad: bool,
) -> Result<Vec<u8>, SymmetricError> {
    if key.len() != 16 && key.len() != 32 {
        return Err(SymmetricError::InvalidKeyLength);
    }
    if !pkcs7_pad && input.len() % 16 != 0 {
        return Err(SymmetricError::InvalidInputLength);
    }
    let mut out = input.to_vec();
    if pkcs7_pad {
        let pad = 16 - (out.len() % 16);
        out.resize(out.len() + pad, pad as u8);
    }
    for chunk in out.chunks_exact_mut(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        encrypt_block(key, &mut block)?;
        chunk.copy_from_slice(&block);
    }
    Ok(out)
}

/// AES-128/256-ECB decrypt with optional PKCS#7 unpadding.
pub fn aes_ecb_decrypt(
    key: &[u8],
    input: &[u8],
    pkcs7_unpad: bool,
) -> Result<Vec<u8>, SymmetricError> {
    if key.len() != 16 && key.len() != 32 {
        return Err(SymmetricError::InvalidKeyLength);
    }
    if input.len() % 16 != 0 || (pkcs7_unpad && input.is_empty()) {
        return Err(SymmetricError::InvalidInputLength);
    }
    let mut out = input.to_vec();
    for chunk in out.chunks_exact_mut(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        decrypt_block(key, &mut block)?;
        chunk.copy_from_slice(&block);
    }
    if pkcs7_unpad {
        let pad = *out.last().ok_or(SymmetricError::InvalidPadding)? as usize;
        if pad == 0 || pad > 16 || pad > out.len() {
            return Err(SymmetricError::InvalidPadding);
        }
        let start = out.len() - pad;
        if !out[start..].iter().all(|&b| b as usize == pad) {
            return Err(SymmetricError::InvalidPadding);
        }
        out.truncate(start);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_and_cbc_round_trip() {
        let key16 = [0x11u8; 16];
        let key32 = [0x22u8; 32];
        let nonce = [0x33u8; 12];
        for key in [&key16[..], &key32[..]] {
            let (ct, tag) = aes_gcm_encrypt(key, &nonce, b"aad", b"hello steam").unwrap();
            let pt = aes_gcm_decrypt(key, &nonce, b"aad", &ct, &tag).unwrap();
            assert_eq!(pt, b"hello steam");
            let mut bad_tag = tag;
            bad_tag[0] ^= 1;
            assert_eq!(
                aes_gcm_decrypt(key, &nonce, b"aad", &ct, &bad_tag),
                Err(SymmetricError::AuthFailed)
            );

            let mut iv_enc = [0x44u8; 16];
            let cbc_ct = aes_cbc_encrypt(key, &mut iv_enc, b"hello steam cbc", true).unwrap();
            let mut iv_dec = [0x44u8; 16];
            let cbc_pt = aes_cbc_decrypt(key, &mut iv_dec, &cbc_ct, true).unwrap();
            assert_eq!(cbc_pt, b"hello steam cbc");
            assert_eq!(iv_enc, iv_dec);

            let ecb_ct = aes_ecb_encrypt(key, b"0123456789abcdef", false).unwrap();
            let ecb_pt = aes_ecb_decrypt(key, &ecb_ct, false).unwrap();
            assert_eq!(ecb_pt, b"0123456789abcdef");
        }
    }
}
