#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::{
    arch::win64::win64_fn,
    derpl_bridge::win64_crypto as crypto,
    win64_extended::{ansi, copy, fail, get, kernel, put, read_bytes, wide},
    win64_runtime::cp2077 as rt,
};
use alloc::vec::Vec;

pub(crate) fn reset_process_state() {
    crypto::reset();
}

pub(crate) fn install_dpapi_key(key: [u8; 32]) -> bool {
    crypto::install(&key) != 0
}

fn status(error: u32) -> Result<(), u32> {
    if error == 0 { Ok(()) } else { Err(error) }
}

fn value(result: crypto::WcryResult) -> Result<u64, u32> {
    status(result.error)?;
    Ok(result.value)
}

fn nt_call(operation: impl FnOnce() -> Result<(), u32>) -> u32 {
    kernel(|_| operation()).err().unwrap_or(0)
}

// Restore the guest TEB before setting its last-error field.
fn legacy_call(operation: impl FnOnce() -> Result<(), u32>) -> u32 {
    match kernel(|_| operation()) {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}

fn acquire(out: u64, prov_type: u32) -> u32 {
    legacy_call(|| {
        if out == 0 {
            return Err(87);
        }
        put(out, value(crypto::acquire(prov_type))?);
        Ok(())
    })
}

fn buffer(len: usize, oom: u32) -> Result<Vec<u8>, u32> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| oom)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

fn guest_bytes(ptr: u64, len: usize, invalid: u32, oom: u32) -> Result<Vec<u8>, u32> {
    if len != 0 && (ptr == 0 || ptr.checked_add(len as u64 - 1).is_none()) {
        return Err(invalid);
    }
    let mut bytes = buffer(len, oom)?;
    if !read_bytes(ptr, &mut bytes) {
        return Err(invalid);
    }
    Ok(bytes)
}

fn update_hash(hash: u64, legacy: bool, address: u64, length: u32) -> u32 {
    let invalid = if legacy { 87 } else { crypto::INVALID };
    let api = u32::from(legacy);
    let error = crypto::update(hash, api, &[]);
    if error != 0 || length == 0 {
        return error;
    }
    if address == 0 || address.checked_add(u64::from(length) - 1).is_none() {
        return invalid;
    }
    let mut bytes = [0; 512];
    let mut offset = 0;
    while offset < length {
        let count = (length - offset).min(bytes.len() as u32);
        let chunk = &mut bytes[..count as usize];
        if !read_bytes(address + u64::from(offset), chunk) {
            return invalid;
        }
        let error = crypto::update(hash, api, chunk);
        if error != 0 {
            return error;
        }
        offset += count;
    }
    0
}

fn crypt(
    decrypt: bool,
    key: u64,
    input: u64,
    input_len: u32,
    info: u64,
    iv_ptr: u64,
    iv_len: u32,
    output: u64,
    output_len: u32,
    result_len: u64,
    flags: u32,
) -> Result<(), u32> {
    if result_len == 0 || (input_len != 0 && input == 0) {
        return Err(crypto::INVALID);
    }
    let plan = crypto::plan(key, u32::from(decrypt), flags, input_len);
    status(plan.error)?;
    if output == 0 || (!decrypt && output_len < plan.length) {
        put(result_len, plan.length);
        return if output == 0 {
            Ok(())
        } else {
            Err(crypto::SMALL)
        };
    }
    let data = guest_bytes(input, input_len as usize, crypto::INVALID, crypto::OOM)?;
    let mut iv = [0; 16];
    let mut nonce = [0; 12];
    let mut tag = [0; 16];
    let mut tag_ptr = 0;
    let mut aad = Vec::new();
    if plan.mode == crypto::CBC && iv_ptr != 0 {
        if iv_len < 16 || !read_bytes(iv_ptr, &mut iv) {
            return Err(crypto::INVALID);
        }
    } else if plan.mode == crypto::GCM {
        // BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO contains three pointer/count pairs.
        if info == 0 || info.checked_add(51).is_none() {
            return Err(crypto::INVALID);
        }
        let nonce_ptr = get::<u64>(info + 8).ok_or(crypto::INVALID)?;
        let aad_ptr = get::<u64>(info + 24).ok_or(crypto::INVALID)?;
        let aad_len = get::<u32>(info + 32).ok_or(crypto::INVALID)?;
        tag_ptr = get::<u64>(info + 40).ok_or(crypto::INVALID)?;
        if get::<u32>(info + 16) != Some(12)
            || get::<u32>(info + 48) != Some(16)
            || aad_len > 16 * 1024 * 1024
            || tag_ptr == 0
            || !read_bytes(nonce_ptr, &mut nonce)
            || (decrypt && !read_bytes(tag_ptr, &mut tag))
        {
            return Err(crypto::INVALID);
        }
        aad = guest_bytes(aad_ptr, aad_len as usize, crypto::INVALID, crypto::OOM)?;
    }
    let mut out = buffer(output_len.min(plan.length) as usize, crypto::OOM)?;
    let result = crypto::crypt(
        key,
        u32::from(decrypt),
        flags,
        0,
        &data,
        &mut iv,
        if tag_ptr == 0 { &[] } else { &nonce },
        &aad,
        &mut tag,
        &mut out,
    );
    if result.error != 0 && result.error != crypto::SMALL {
        return Err(result.error);
    }
    if plan.mode == crypto::CBC && iv_ptr != 0 {
        copy(iv_ptr, &iv);
    }
    if decrypt || result.error == crypto::SMALL {
        put(result_len, result.value as u32);
    }
    status(result.error)?;
    if !decrypt && tag_ptr != 0 && !copy(tag_ptr, &tag) {
        return Err(crypto::INVALID);
    }
    if result.value != 0 && !copy(output, &out[..result.value as usize]) {
        return Err(crypto::INVALID);
    }
    if !decrypt {
        put(result_len, result.value as u32);
    }
    Ok(())
}

fn read_blob(address: u64, min: usize, max: usize, invalid: u32) -> Result<Vec<u8>, u32> {
    address.checked_add(15).ok_or(87u32)?;
    let len = get::<u32>(address).ok_or(87u32)? as usize;
    let ptr = get::<u64>(address + 8).ok_or(87u32)?;
    if !(min..=max).contains(&len) {
        return Err(invalid);
    }
    guest_bytes(ptr, len, invalid, 8)
}

fn dpapi(open: bool, data_in: u64, desc_out: u64, entropy: u64, data_out: u64) -> Result<(), u32> {
    const MAX_DATA: usize = 16 * 1024 * 1024;
    if data_in == 0 || data_out == 0 || data_out.checked_add(15).is_none() {
        return Err(87);
    }
    let data = if open {
        read_blob(data_in, 32, MAX_DATA + 32, 13)?
    } else {
        read_blob(data_in, 0, MAX_DATA, 87)?
    };
    let aad = if entropy == 0 {
        Vec::new()
    } else {
        read_blob(entropy, 0, 65536, 87)?
    };
    let mut nonce = [0; 12];
    let nonce = if !open && crate::arch::entropy::fill(&mut nonce).is_ok() {
        &nonce[..]
    } else {
        &[]
    };
    let mut out = buffer(
        if open {
            data.len() - 32
        } else {
            data.len() + 32
        },
        8,
    )?;
    let size = value(crypto::dpapi(u32::from(open), nonce, &aad, &data, &mut out))? as usize;
    let ptr = rt::alloc(size.max(1), true);
    if ptr == 0 {
        return Err(8);
    }
    if size != 0 && !copy(ptr, &out[..size]) {
        return Err(87);
    }
    if desc_out != 0 {
        put(desc_out, 0u64);
    }
    put(data_out, size as u32);
    put(data_out + 8, ptr);
    Ok(())
}

#[test]
fn profile_blob_authenticates_key_entropy_nonce_and_payload() {
    assert!(install_dpapi_key([3; 32]));
    assert!(!install_dpapi_key([5; 32]));
    let mut blob = [0; 36];
    assert_eq!(
        value(crypto::dpapi(0, &[4; 12], b"context", b"data", &mut blob)),
        Ok(36)
    );
    let open = |aad: &[u8], bytes: &[u8]| {
        let mut plain = [0; 4];
        value(crypto::dpapi(1, &[], aad, bytes, &mut plain)).map(|_| plain)
    };
    assert_eq!(open(b"context", &blob), Ok(*b"data"));
    assert_eq!(open(b"other", &blob), Err(13));
    // Same nonce, context and data sealed with [5; 32].
    let mut other = blob;
    other[16..].copy_from_slice(&[
        214, 150, 247, 232, 88, 248, 239, 120, 135, 160, 38, 168, 114, 62, 120, 21, 235, 109, 61,
        213,
    ]);
    assert_eq!(open(b"context", &other), Err(13));
    for i in [0, 4, 16, 32] {
        let mut bad = blob;
        bad[i] ^= 1;
        assert_eq!(open(b"context", &bad), Err(13));
    }
}

win64_fn! {
    pub(crate) fn BCryptOpenAlgorithmProvider(out: u64, alg_id: u64, _impl_id: u64, flags: u32) -> u32 {
        nt_call(|| {
            if out == 0 {
                return Err(crypto::INVALID);
            }
            let name = wide(alg_id).ok_or(crypto::INVALID)?;
            put(out, value(crypto::open(name.as_bytes(), flags))?);
            Ok(())
        })
    }

    pub(crate) fn BCryptCloseAlgorithmProvider(alg: u64, _flags: u32) -> u32 {
        kernel(|_| crypto::close(alg))
    }

    pub(crate) fn BCryptGetProperty(
        obj: u64,
        prop: u64,
        out: u64,
        out_len: u32,
        result_len: u64,
        _flags: u32,
    ) -> u32 {
        nt_call(|| {
            let name = wide(prop).ok_or(crypto::INVALID)?;
            let mut bytes = [0; 12];
            let capacity = bytes.len().min(out_len as usize);
            let result = crypto::get(obj, name.as_bytes(), u32::from(out == 0), &mut bytes[..capacity]);
            if result.error == 0 || result.error == crypto::SMALL {
                put(result_len, result.value as u32);
            }
            let len = value(result)? as usize;
            if out != 0 {
                copy(out, &bytes[..len]);
            }
            Ok(())
        })
    }

    pub(crate) fn BCryptCreateHash(
        alg: u64,
        hash_out: u64,
        _hash_obj: u64,
        _hash_obj_len: u32,
        secret: u64,
        secret_len: u32,
        _flags: u32,
    ) -> u32 {
        nt_call(|| {
            if hash_out == 0 {
                return Err(crypto::INVALID);
            }
            let key = guest_bytes(secret, secret_len as usize, crypto::INVALID, crypto::OOM)?;
            put(hash_out, value(crypto::create(alg, &key))?);
            Ok(())
        })
    }

    pub(crate) fn BCryptHashData(hash: u64, input: u64, input_len: u32, _flags: u32) -> u32 {
        kernel(|_| update_hash(hash, false, input, input_len))
    }

    pub(crate) fn BCryptFinishHash(hash: u64, output: u64, output_len: u32, _flags: u32) -> u32 {
        nt_call(|| {
            let mut digest = [0; 64];
            let capacity = digest.len().min(output_len as usize);
            let len = value(crypto::finish(hash, &mut digest[..capacity]))? as usize;
            if !copy(output, &digest[..len]) {
                return Err(crypto::INVALID);
            }
            Ok(())
        })
    }

    pub(crate) fn BCryptDestroyHash(hash: u64) -> u32 {
        kernel(|_| crypto::destroy(hash, 0))
    }

    pub(crate) fn BCryptSetProperty(
        obj: u64,
        prop: u64,
        input: u64,
        _input_len: u32,
        _flags: u32,
    ) -> u32 {
        nt_call(|| {
            let name = wide(prop).ok_or(crypto::INVALID)?;
            let text = if name == "ChainingMode" {
                wide(input).ok_or(crypto::INVALID)?
            } else {
                Default::default()
            };
            status(crypto::set(obj, name.as_bytes(), text.as_bytes()))
        })
    }

    pub(crate) fn BCryptGenerateSymmetricKey(
        alg: u64,
        key_out: u64,
        _key_obj: u64,
        _key_obj_len: u32,
        secret: u64,
        secret_len: u32,
        _flags: u32,
    ) -> u32 {
        nt_call(|| {
            if key_out == 0 || secret == 0 || !matches!(secret_len, 16 | 32) {
                return Err(crypto::INVALID);
            }
            let mut bytes = [0; 32];
            let key = &mut bytes[..secret_len as usize];
            if !read_bytes(secret, key) {
                return Err(crypto::INVALID);
            }
            put(key_out, value(crypto::generate(alg, key))?);
            Ok(())
        })
    }

    pub(crate) fn BCryptDestroyKey(key: u64) -> u32 {
        kernel(|_| crypto::destroy_key(key))
    }

    pub(crate) fn BCryptEncrypt(
        key_handle: u64,
        input: u64,
        input_len: u32,
        padding_info: u64,
        iv_ptr: u64,
        iv_len: u32,
        output: u64,
        output_len: u32,
        result_len: u64,
        flags: u32,
    ) -> u32 {
        nt_call(|| crypt(
            false, key_handle, input, input_len, padding_info, iv_ptr, iv_len,
            output, output_len, result_len, flags,
        ))
    }

    pub(crate) fn BCryptDecrypt(
        key_handle: u64,
        input: u64,
        input_len: u32,
        padding_info: u64,
        iv_ptr: u64,
        iv_len: u32,
        output: u64,
        output_len: u32,
        result_len: u64,
        flags: u32,
    ) -> u32 {
        nt_call(|| crypt(
            true, key_handle, input, input_len, padding_info, iv_ptr, iv_len,
            output, output_len, result_len, flags,
        ))
    }

    pub(crate) fn CryptProtectData(
        data_in: u64,
        _desc: u64,
        opt_entropy: u64,
        _reserved: u64,
        _prompt: u64,
        _flags: u32,
        data_out: u64,
    ) -> u32 {
        legacy_call(|| dpapi(false, data_in, 0, opt_entropy, data_out))
    }

    pub(crate) fn CryptUnprotectData(
        data_in: u64,
        desc_out: u64,
        opt_entropy: u64,
        _reserved: u64,
        _prompt: u64,
        _flags: u32,
        data_out: u64,
    ) -> u32 {
        legacy_call(|| dpapi(true, data_in, desc_out, opt_entropy, data_out))
    }

    pub(crate) fn CryptAcquireContextA(
        prov_out: u64,
        _container: u64,
        _provider: u64,
        prov_type: u32,
        _flags: u32,
    ) -> u32 {
        acquire(prov_out, prov_type)
    }

    pub(crate) fn CryptAcquireContextW(
        prov_out: u64,
        _container: u64,
        _provider: u64,
        prov_type: u32,
        _flags: u32,
    ) -> u32 {
        acquire(prov_out, prov_type)
    }

    pub(crate) fn CryptReleaseContext(prov: u64, _flags: u32) -> u32 {
        legacy_call(|| status(crypto::release(prov)))
    }

    pub(crate) fn CryptCreateHash(
        prov: u64,
        alg_id: u32,
        _key: u64,
        _flags: u32,
        hash_out: u64,
    ) -> u32 {
        legacy_call(|| {
            if hash_out == 0 {
                return Err(87);
            }
            put(hash_out, value(crypto::legacy_create(prov, alg_id))?);
            Ok(())
        })
    }

    pub(crate) fn CryptHashData(hash: u64, data: u64, len: u32, _flags: u32) -> u32 {
        legacy_call(|| status(update_hash(hash, true, data, len)))
    }

    pub(crate) fn CryptGetHashParam(
        hash: u64,
        param: u32,
        data: u64,
        len_ptr: u64,
        _flags: u32,
    ) -> u32 {
        legacy_call(|| {
            let mut bytes = [0; 64];
            let query = data == 0 || len_ptr == 0;
            let capacity = if query {
                0
            } else {
                bytes.len().min(get::<u32>(len_ptr).ok_or(87u32)? as usize)
            };
            let result = crypto::param(hash, param, u32::from(query), &mut bytes[..capacity]);
            if result.error == 0 || result.error == 234 {
                if !put(len_ptr, result.value as u32) {
                    return Err(87);
                }
            }
            let len = value(result)? as usize;
            if !query {
                copy(data, &bytes[..len]);
            }
            Ok(())
        })
    }

    pub(crate) fn CryptDestroyHash(hash: u64) -> u32 {
        legacy_call(|| status(crypto::destroy(hash, 1)))
    }

    pub(crate) fn EventRegister(
        _provider_id: u64,
        _enable_cb: u64,
        _cb_ctx: u64,
        reg_handle: u64,
    ) -> u32 {
        put(reg_handle, crypto::event_register());
        crypto::event_status()
    }

    pub(crate) fn EventUnregister(_reg_handle: u64) -> u32 {
        crypto::event_status()
    }

    pub(crate) fn EventSetInformation(
        _reg_handle: u64,
        _info_class: u32,
        _info: u64,
        _info_len: u32,
    ) -> u32 {
        crypto::event_status()
    }

    pub(crate) fn EventWriteTransfer(
        _reg_handle: u64,
        _desc: u64,
        _act_id: u64,
        _rel_act_id: u64,
        _count: u32,
        _data: u64,
    ) -> u32 {
        crypto::event_status()
    }

    fn sspi_unavailable(
        _a: u64,
        _b: u64,
        _c: u64,
        _d: u64,
        _e: u64,
        _f: u64,
        _g: u64,
        _h: u64,
        _i: u64,
        _j: u64,
        _k: u64,
        _l: u64,
    ) -> u32 {
        crypto::sspi_status(0)
    }

    fn sspi_ok(_a: u64) -> u32 {
        crypto::sspi_status(1)
    }

    pub(crate) fn InitSecurityInterfaceW() -> u64 {
        InitSecurityInterfaceA()
    }

    pub(crate) fn InitSecurityInterfaceA() -> u64 {
        static TABLE: spin::Once<[u64; 29]> = spin::Once::new();
        TABLE.call_once(|| {
            let mut table = [0; 29];
            crypto::sspi_table(
                sspi_ok as *const () as u64,
                sspi_unavailable as *const () as u64,
                &mut table,
            );
            table
        }).as_ptr() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(core::iter::once(0)).collect()
    }

    fn assert_hex(actual: &[u8], expected: &str) {
        assert_eq!(actual.len() * 2, expected.len());
        for (byte, hex) in actual.iter().zip(expected.as_bytes().chunks_exact(2)) {
            assert_eq!(
                *byte,
                u8::from_str_radix(core::str::from_utf8(hex).unwrap(), 16).unwrap()
            );
        }
    }

    fn bcrypt(name: &str, data: &[u8], key: Option<&[u8]>) -> Vec<u8> {
        let mut provider = 0u64;
        let mut hash = 0u64;
        let name = utf16(name);
        assert_eq!(
            BCryptOpenAlgorithmProvider(
                &raw mut provider as u64,
                name.as_ptr() as u64,
                0,
                if key.is_some() { 8 } else { 0 }
            ),
            0
        );
        let secret = key.unwrap_or_default();
        assert_eq!(
            BCryptCreateHash(
                provider,
                &raw mut hash as u64,
                0,
                0,
                secret.as_ptr() as u64,
                secret.len() as u32,
                0
            ),
            0
        );
        let prop = utf16("HashDigestLength");
        let mut written = 0u32;
        let mut size = 0u32;
        let prop_ptr = prop.as_ptr() as u64;
        assert_eq!(
            BCryptGetProperty(provider, prop_ptr, 0, 0, &raw mut written as u64, 0),
            0
        );
        assert_eq!(written, 4);
        assert_eq!(
            BCryptGetProperty(hash, prop_ptr, &raw mut size as u64, 4, 0, 0),
            0
        );
        assert_eq!(BCryptCloseAlgorithmProvider(provider, 0), 0);
        assert_eq!(BCryptHashData(hash, 0, 0, 0), 0);
        for chunk in data.chunks(7) {
            assert_eq!(
                BCryptHashData(hash, chunk.as_ptr() as u64, chunk.len() as u32, 0),
                0
            );
        }
        let mut bytes = vec![0u8; size as usize];
        let ptr = bytes.as_mut_ptr() as u64;
        assert_eq!(BCryptFinishHash(hash, ptr, size - 1, 0), crypto::SMALL);
        assert_eq!(BCryptFinishHash(hash, ptr, size, 0), 0);
        let first = bytes.clone();
        assert_eq!(BCryptFinishHash(hash, ptr, size, 0), 0);
        assert_eq!(bytes, first);
        assert_eq!(BCryptDestroyHash(hash), 0);
        assert_eq!(BCryptDestroyHash(hash), crypto::BAD);
        bytes
    }

    fn legacy(alg: u32, pieces: &[&[u8]]) -> Vec<u8> {
        let mut prov = 0u64;
        let mut hash = 0u64;
        assert_eq!(CryptAcquireContextW(&raw mut prov as u64, 0, 0, 24, 0), 1);
        assert_eq!(CryptCreateHash(prov, alg, 0, 0, &raw mut hash as u64), 1);
        for data in pieces {
            assert_eq!(
                CryptHashData(hash, data.as_ptr() as u64, data.len() as u32, 0),
                1
            );
        }
        let mut size = 0u32;
        let len_ptr = &raw mut size as u64;
        let mut alg_id = 0u32;
        assert_eq!(CryptGetHashParam(hash, 1, 0, len_ptr, 0), 1);
        assert_eq!(size, 4);
        assert_eq!(
            CryptGetHashParam(hash, 1, &raw mut alg_id as u64, len_ptr, 0),
            1
        );
        assert_eq!(alg_id, alg);
        let mut hash_size = 0u32;
        assert_eq!(
            CryptGetHashParam(hash, 4, &raw mut hash_size as u64, len_ptr, 0),
            1
        );
        assert_eq!(CryptGetHashParam(hash, 2, 0, len_ptr, 0), 1);
        assert_eq!(size, hash_size);
        let mut bytes = vec![0u8; size as usize];
        size -= 1;
        assert_eq!(
            CryptGetHashParam(hash, 2, bytes.as_mut_ptr() as u64, len_ptr, 0),
            0
        );
        assert_eq!(size, hash_size);
        assert_eq!(
            CryptGetHashParam(hash, 2, bytes.as_mut_ptr() as u64, len_ptr, 0),
            1
        );
        assert_eq!(CryptDestroyHash(hash), 1);
        assert_eq!(CryptReleaseContext(prov, 0), 1);
        bytes
    }

    #[test]
    fn known_answers_through_both_apis() {
        for (name, id, empty, abc) in [
            (
                "md5",
                0x8003,
                "d41d8cd98f00b204e9800998ecf8427e",
                "900150983cd24fb0d6963f7d28e17f72",
            ),
            (
                "sha1",
                0x8004,
                "da39a3ee5e6b4b0d3255bfef95601890afd80709",
                "a9993e364706816aba3e25717850c26c9cd0d89d",
            ),
            (
                "sha256",
                0x800c,
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            ),
            (
                "sha384",
                0x800d,
                "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b",
                "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            ),
            (
                "sha512",
                0x800e,
                "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
                "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            ),
        ] {
            for (data, expected) in [(b"".as_slice(), empty), (b"abc".as_slice(), abc)] {
                assert_hex(&bcrypt(name, data, None), expected);
                let split = data.len() / 2;
                assert_hex(&legacy(id, &[&data[..split], &data[split..]]), expected);
            }
        }
    }

    #[test]
    fn hmac_sha256_rfc4231() {
        for (key, message, expected) in [
            (
                b"".as_slice(),
                b"".as_slice(),
                "b613679a0814d9ec772f95d778c35fc5ff1697c493715653c6c712144292c5ad",
            ),
            (
                b"".as_slice(),
                b"abc".as_slice(),
                "fd7adb152c05ef80dccf50a1fa4c05d5a3ec6da95575fc312ae7c5d091836351",
            ),
            (
                &[0x0b; 20][..],
                b"Hi There".as_slice(),
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            ),
            (
                &[0xaa; 131][..],
                b"Test Using Larger Than Block-Size Key - Hash Key First".as_slice(),
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
        ] {
            assert_hex(&bcrypt("SHA256", message, Some(key)), expected);
            if key.len() > 64 {
                let digest = legacy(crypto::SHA256, &[key]);
                assert_hex(&bcrypt("SHA256", message, Some(&digest)), expected);
            }
        }
    }

    #[test]
    fn padded_multiblock_hashes() {
        let data = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_hex(
            &bcrypt("SHA1", data, None),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1",
        );
        let data =
            b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_hex(
            &bcrypt("MD5", data, None),
            "57edf4a22be3c955ac49da2e2107b67a",
        );
    }

    #[test]
    fn padded_cbc_query_and_guest_buffers() {
        let mut provider = 0u64;
        let mut key = 0u64;
        let secret = [7u8; 16];
        assert_eq!(
            BCryptOpenAlgorithmProvider(
                &raw mut provider as u64,
                utf16("AES").as_ptr() as u64,
                0,
                0
            ),
            0
        );
        assert_eq!(
            BCryptGenerateSymmetricKey(
                provider,
                &raw mut key as u64,
                0,
                0,
                secret.as_ptr() as u64,
                16,
                0,
            ),
            0
        );
        assert_eq!(BCryptCloseAlgorithmProvider(provider, 0), 0);
        let mut size = 0u32;
        let written = &raw mut size as u64;
        let mut iv = [3u8; 16];
        let original = iv;
        let iv_ptr = iv.as_mut_ptr() as u64;
        let input = b"abc".as_ptr() as u64;
        let mut block = [0u8; 16];
        let ptr = block.as_mut_ptr() as u64;
        assert_eq!(
            BCryptEncrypt(key, input, 3, 0, iv_ptr, 0, 0, 0, written, 1),
            0
        );
        assert_eq!(size, 16);
        assert_eq!(
            BCryptEncrypt(key, input, 3, 0, iv_ptr, 16, ptr, 15, written, 1),
            crypto::SMALL
        );
        assert_eq!(iv, original);
        assert_eq!(
            BCryptEncrypt(key, input, 3, 0, iv_ptr, 16, ptr, 16, written, 1),
            0
        );
        assert_eq!(iv, block);
        let mut plain = [0u8; 3];
        iv = original;
        assert_eq!(
            BCryptDecrypt(
                key,
                ptr,
                16,
                0,
                iv.as_mut_ptr() as u64,
                16,
                plain.as_mut_ptr() as u64,
                3,
                written,
                1
            ),
            0
        );
        assert_eq!(iv, block);
        assert_eq!(size, 3);
        assert_eq!(&plain, b"abc");
        assert_eq!(BCryptDestroyKey(key), 0);
    }

    #[test]
    fn etw_registration() {
        let mut first = 0u64;
        let mut second = 0u64;
        assert_eq!(EventRegister(0, 0, 0, &raw mut first as u64), 0);
        assert_eq!(EventRegister(0, 0, 0, &raw mut second as u64), 0);
        assert_ne!(first, 0);
        assert_ne!(first, second);
        assert_eq!(EventSetInformation(first, 0, 0, 0), 0);
        assert_eq!(EventWriteTransfer(first, 0, 0, 0, 0, 0), 0);
        assert_eq!(EventUnregister(first), 0);
        assert_eq!(EventUnregister(second), 0);
    }
}

pub(crate) fn cert_control_store(store: u64, valid: bool, control: u32, parameter: u64) -> u32 {
    let event = if valid
        && store != 0
        && matches!(control, 1 | 2)
        && parameter >= 65536
        && parameter.checked_add(8).is_some()
    {
        get::<u64>(parameter).unwrap_or(0)
    } else {
        0
    };
    match crypto::control(store, u32::from(valid), control, parameter, event) {
        0 => 1,
        error => fail(error),
    }
}

pub(crate) fn cert_store_changed(store: u64) {
    let mut events = Vec::new();
    loop {
        let result = crypto::drain(store, 0, &mut events);
        match result.error {
            234 => events.resize(result.value as usize, 0),
            0 => {
                for &event in &events[..result.value as usize] {
                    rt::set_event(event);
                }
                return;
            }
            _ => return,
        }
    }
}

pub(crate) fn cert_store_closed(store: u64) {
    crypto::drain(store, 1, &mut []);
}

#[test]
fn live_certificate_store_controls_and_notifications() {
    for control in [1, 2, 3, 4] {
        assert_eq!(cert_control_store(42, true, control, 0), 1);
    }
    let event = 123u64;
    let ptr = &raw const event as u64;
    assert_eq!(cert_control_store(42, true, 2, ptr), 1);
    let mut events = [0];
    assert_eq!(value(crypto::drain(42, 0, &mut events)), Ok(1));
    assert_eq!(events, [123]);
    assert_eq!(cert_control_store(42, true, 2, ptr), 1);
    cert_store_closed(42);
    assert_eq!(value(crypto::drain(42, 0, &mut events)), Ok(0));
}

const ROOTS: &[u8] = include_bytes!("../../resources/tls/public-roots.bin");

pub(crate) fn system_store_roots(provider: u64, parameter: u64) -> Result<&'static [Vec<u8>], u32> {
    let name = match provider {
        9 | 12 => ansi(parameter),
        10 | 13 => wide(parameter),
        _ => None,
    };
    let selected = value(crypto::system_store(
        provider,
        u32::from(name.is_some()),
        name.as_deref().unwrap_or_default().as_bytes(),
        u32::from(!ROOTS.is_empty()),
    ))?;
    if selected == 0 {
        return Ok(&[]);
    }
    static CERTS: spin::Once<Result<Vec<Vec<u8>>, u32>> = spin::Once::new();
    CERTS
        .call_once(|| {
            let mut certs = Vec::new();
            let mut offset = 0;
            while offset < ROOTS.len() {
                let len = value(crypto::root(ROOTS, offset))? as usize;
                offset += 4;
                certs.try_reserve(1).map_err(|_| 13u32)?;
                let mut cert = Vec::new();
                cert.try_reserve_exact(len).map_err(|_| 13u32)?;
                cert.extend_from_slice(&ROOTS[offset..offset + len]);
                certs.push(cert);
                offset += len;
            }
            Ok(certs)
        })
        .as_deref()
        .map_err(|&error| error)
}

pub(crate) fn server_chain_status(
    leaf: &[u8],
    issuers: &[Vec<u8>],
    unix_seconds: u64,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
) -> u32 {
    let _ = algorithms;
    // Guest issuers use the same length framing as the immutable roots.
    let mut bundle = Vec::new();
    for issuer in issuers {
        let Ok(len) = u32::try_from(issuer.len()) else {
            return 8;
        };
        if bundle.try_reserve(4 + issuer.len()).is_err() {
            return 8;
        }
        bundle.extend_from_slice(&len.to_le_bytes());
        bundle.extend_from_slice(issuer);
    }
    crypto::chain(leaf, &bundle, ROOTS, unix_seconds)
}

pub(crate) fn chain_policy_error(status: u32, leaf: &[u8], hostname: Option<&str>) -> u32 {
    crypto::policy(
        status,
        leaf,
        u32::from(hostname.is_some()),
        hostname.unwrap_or_default().as_bytes(),
    )
}
