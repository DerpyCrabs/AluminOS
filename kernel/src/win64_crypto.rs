#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{copy, fail, get, kernel, put, read_bytes, wide};
use alloc::{collections::BTreeMap, vec::Vec};
use sha2::{Digest, Sha256, Sha384, Sha512};
use spin::Mutex;

// MD5 and SHA-1 share a block size and padding shape.
#[derive(Clone)]
struct Blocks {
    pending: [u8; 64],
    len: u64,
}

impl Blocks {
    fn new() -> Self {
        Self {
            pending: [0; 64],
            len: 0,
        }
    }

    fn update(&mut self, mut input: &[u8], mut compress: impl FnMut(&[u8; 64])) {
        let used = (self.len % 64) as usize;
        self.len = self.len.wrapping_add(input.len() as u64);
        if used != 0 {
            let count = input.len().min(64 - used);
            self.pending[used..used + count].copy_from_slice(&input[..count]);
            if used + count < 64 {
                return;
            }
            compress(&self.pending);
            input = &input[count..];
        }
        let mut chunks = input.chunks_exact(64);
        for chunk in &mut chunks {
            compress(chunk.try_into().unwrap());
        }
        let tail = chunks.remainder();
        self.pending[..tail.len()].copy_from_slice(tail);
    }

    fn finish(self, bit_len: [u8; 8], mut compress: impl FnMut(&[u8; 64])) {
        let used = (self.len % 64) as usize;
        let mut last = [0; 64];
        last[..used].copy_from_slice(&self.pending[..used]);
        last[used] = 0x80;
        if used >= 56 {
            compress(&last);
            last = [0; 64];
        }
        last[56..].copy_from_slice(&bit_len);
        compress(&last);
    }
}

#[derive(Clone)]
struct Sha1 {
    state: [u32; 5],
    blocks: Blocks,
}

impl Sha1 {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0],
            blocks: Blocks::new(),
        }
    }

    fn compress(state: &mut [u32; 5], block: &[u8; 64]) {
        let mut words = [0u32; 80];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes(bytes.try_into().unwrap());
        }
        for i in 16..80 {
            words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = *state;
        for (i, word) in words.into_iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (slot, word) in state.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(word);
        }
    }

    fn update(&mut self, input: &[u8]) {
        self.blocks
            .update(input, |block| Self::compress(&mut self.state, block));
    }

    fn finalize(mut self) -> [u8; 20] {
        let bits = self.blocks.len.wrapping_mul(8).to_be_bytes();
        self.blocks
            .finish(bits, |block| Self::compress(&mut self.state, block));
        let mut out = [0; 20];
        for (bytes, word) in out.chunks_exact_mut(4).zip(self.state) {
            bytes.copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

#[derive(Clone)]
struct Md5 {
    state: [u32; 4],
    blocks: Blocks,
}

impl Md5 {
    fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            blocks: Blocks::new(),
        }
    }

    fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
        const SHIFTS: [[u32; 4]; 4] = [
            [7, 12, 17, 22],
            [5, 9, 14, 20],
            [4, 11, 16, 23],
            [6, 10, 15, 21],
        ];
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
            0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
            0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
            0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
            0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
            0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
            0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
            0xeb86d391,
        ];
        let mut words = [0; 16];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_le_bytes(bytes.try_into().unwrap());
        }
        let [mut a, mut b, mut c, mut d] = *state;
        for (i, k) in K.into_iter().enumerate() {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let step = a
                .wrapping_add(f)
                .wrapping_add(k)
                .wrapping_add(words[g])
                .rotate_left(SHIFTS[i / 16][i % 4]);
            (a, b, c, d) = (d, b.wrapping_add(step), b, c);
        }
        for (slot, word) in state.iter_mut().zip([a, b, c, d]) {
            *slot = slot.wrapping_add(word);
        }
    }

    fn update(&mut self, input: &[u8]) {
        self.blocks
            .update(input, |block| Self::compress(&mut self.state, block));
    }

    fn finalize(mut self) -> [u8; 16] {
        let bits = self.blocks.len.wrapping_mul(8).to_le_bytes();
        self.blocks
            .finish(bits, |block| Self::compress(&mut self.state, block));
        let mut out = [0; 16];
        for (bytes, word) in out.chunks_exact_mut(4).zip(self.state) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}
#[derive(Clone, Copy)]
enum Algorithm {
    Md5 = 0x8003,
    Sha1 = 0x8004,
    Sha256 = 0x800c,
    Sha384 = 0x800d,
    Sha512 = 0x800e,
}
#[derive(Clone)]
enum Hash {
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
}
impl Algorithm {
    fn from_id(id: u32) -> Option<Self> {
        match id {
            0x8003 => Some(Self::Md5),
            0x8004 => Some(Self::Sha1),
            0x800c => Some(Self::Sha256),
            0x800d => Some(Self::Sha384),
            0x800e => Some(Self::Sha512),
            _ => None,
        }
    }
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "MD5" => Some(Self::Md5),
            "SHA1" => Some(Self::Sha1),
            "SHA256" => Some(Self::Sha256),
            "SHA384" => Some(Self::Sha384),
            "SHA512" => Some(Self::Sha512),
            _ => None,
        }
    }
    fn hash(self) -> Hash {
        match self {
            Self::Md5 => Hash::Md5(Md5::new()),
            Self::Sha1 => Hash::Sha1(Sha1::new()),
            Self::Sha256 => Hash::Sha256(Sha256::new()),
            Self::Sha384 => Hash::Sha384(Sha384::new()),
            Self::Sha512 => Hash::Sha512(Sha512::new()),
        }
    }
    fn size(self) -> u32 {
        match self {
            Self::Md5 => 16,
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
    fn block_size(self) -> u32 {
        match self {
            Self::Sha384 | Self::Sha512 => 128,
            _ => 64,
        }
    }
}
impl Hash {
    fn update(&mut self, input: &[u8]) {
        match self {
            Self::Md5(hash) => hash.update(input),
            Self::Sha1(hash) => hash.update(input),
            Self::Sha256(hash) => hash.update(input),
            Self::Sha384(hash) => hash.update(input),
            Self::Sha512(hash) => hash.update(input),
        }
    }
    fn finalize(self) -> Vec<u8> {
        match self {
            Self::Md5(hash) => hash.finalize().to_vec(),
            Self::Sha1(hash) => hash.finalize().to_vec(),
            Self::Sha256(hash) => hash.finalize().to_vec(),
            Self::Sha384(hash) => hash.finalize().to_vec(),
            Self::Sha512(hash) => hash.finalize().to_vec(),
        }
    }
}

fn feed_guest(hash: &mut Hash, address: u64, length: u32) -> bool {
    if length != 0 && (address == 0 || address.checked_add(u64::from(length) - 1).is_none()) {
        return false;
    }
    let mut buffer = [0; 512];
    let mut offset = 0;
    while offset < length {
        let count = (length - offset).min(buffer.len() as u32);
        let chunk = &mut buffer[..count as usize];
        if !read_bytes(address + u64::from(offset), chunk) {
            return false;
        }
        hash.update(chunk);
        offset += count;
    }
    true
}

struct HashObject {
    alg: Algorithm,
    inner: Hash,
    outer: Option<Hash>,
}

impl HashObject {
    fn plain(alg: Algorithm) -> Self {
        Self {
            alg,
            inner: alg.hash(),
            outer: None,
        }
    }

    fn keyed(alg: Algorithm, key: u64, key_len: u32) -> Option<Self> {
        let mut buffer = [0; 128];
        let pad = &mut buffer[..alg.block_size() as usize];
        if key_len > alg.block_size() {
            let mut hash = alg.hash();
            if !feed_guest(&mut hash, key, key_len) {
                return None;
            }
            let digest = hash.finalize();
            pad[..digest.len()].copy_from_slice(&digest);
        } else if !read_bytes(key, &mut pad[..key_len as usize]) {
            return None;
        }
        let mut inner = alg.hash();
        let mut outer = alg.hash();
        for byte in pad.iter_mut() {
            *byte ^= 0x36;
        }
        inner.update(pad);
        for byte in pad.iter_mut() {
            *byte ^= 0x36 ^ 0x5c;
        }
        outer.update(pad);
        Some(Self {
            alg,
            inner,
            outer: Some(outer),
        })
    }

    fn digest(&self) -> Vec<u8> {
        let digest = self.inner.clone().finalize();
        if let Some(mut outer) = self.outer.clone() {
            outer.update(&digest);
            outer.finalize()
        } else {
            digest
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AesMode {
    Cbc,
    Ecb,
    Gcm,
}

struct Provider {
    alg: Option<Algorithm>,
    is_aes: bool,
    aes_mode: AesMode,
    hmac: bool,
}

struct SymmetricKey {
    key: Vec<u8>,
    mode: AesMode,
}

struct Handles<T> {
    base: u64,
    next: u64,
    entries: BTreeMap<u64, T>,
}
impl<T> Handles<T> {
    const fn new(base: u64) -> Self {
        Self {
            base,
            next: 0,
            entries: BTreeMap::new(),
        }
    }
    fn insert(&mut self, value: T) -> Option<u64> {
        for _ in 0..0x0100_0000 {
            self.next = (self.next + 1) & 0x00ff_ffff;
            let handle = self.base + self.next;
            if let alloc::collections::btree_map::Entry::Vacant(slot) = self.entries.entry(handle) {
                slot.insert(value);
                return Some(handle);
            }
        }
        None
    }
}
struct CryptoTable {
    providers: Handles<Provider>,
    hashes: Handles<HashObject>,
    keys: Handles<SymmetricKey>,
    contexts: Handles<u32>,
    legacy_hashes: Handles<HashObject>,
}
static CRYPTO: Mutex<CryptoTable> = Mutex::new(CryptoTable {
    providers: Handles::new(0x4400_0000),
    hashes: Handles::new(0x4500_0000),
    keys: Handles::new(0x4580_0000),
    contexts: Handles::new(0x4600_0000),
    legacy_hashes: Handles::new(0x4700_0000),
});

pub(crate) fn reset_process_state() {
    STORE_EVENTS.lock().clear();
    *CRYPTO.lock() = CryptoTable {
        providers: Handles::new(0x4400_0000),
        hashes: Handles::new(0x4500_0000),
        keys: Handles::new(0x4580_0000),
        contexts: Handles::new(0x4600_0000),
        legacy_hashes: Handles::new(0x4700_0000),
    };
}

const BAD_PARAM: u32 = 0xc000000d;
const BAD_HANDLE: u32 = 0xc0000008;
const TOO_SMALL: u32 = 0xc0000023;
const NOT_FOUND: u32 = 0xc0000225;
const NO_MEMORY: u32 = 0xc0000017;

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
        let handle = CRYPTO.lock().contexts.insert(prov_type).ok_or(8u32)?;
        put(out, handle);
        Ok(())
    })
}

// Provision once before starting Win64. A profile key must come from the
// host, never from a guest-readable file or a public image constant.
static PROFILE_KEY: spin::Once<[u8; 32]> = spin::Once::new();

pub(crate) fn install_dpapi_key(key: [u8; 32]) -> bool {
    key != [0; 32] && PROFILE_KEY.call_once(|| key) == &key
}

fn dpapi_profile_key() -> Result<&'static [u8; 32], u32> {
    PROFILE_KEY.get().ok_or(0x8009_0016) // NTE_BAD_KEYSET
}

fn protect_blob(
    key: &[u8; 32],
    nonce: &[u8; 12],
    aad: &[u8],
    plain: &[u8],
) -> Result<Vec<u8>, u32> {
    let (ciphertext, tag) =
        aluminos_tls::symmetric::aes_gcm_encrypt(key, nonce, aad, plain).map_err(|_| 87u32)?;
    let mut blob = Vec::with_capacity(32 + ciphertext.len());
    blob.extend_from_slice(b"ADP2");
    blob.extend_from_slice(nonce);
    blob.extend_from_slice(&tag);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

fn unprotect_blob(key: &[u8; 32], aad: &[u8], blob: &[u8]) -> Result<Vec<u8>, u32> {
    if blob.len() < 32 || &blob[..4] != b"ADP2" {
        return Err(13);
    }
    aluminos_tls::symmetric::aes_gcm_decrypt(key, &blob[4..16], aad, &blob[32..], &blob[16..32])
        .map_err(|_| 13)
}

#[test]
fn profile_blob_authenticates_key_entropy_nonce_and_payload() {
    let key = [3; 32];
    let blob = protect_blob(&key, &[4; 12], b"context", b"data").unwrap();
    assert_eq!(unprotect_blob(&key, b"context", &blob).unwrap(), b"data");
    assert_eq!(unprotect_blob(&key, b"other", &blob), Err(13));
    assert_eq!(unprotect_blob(&[5; 32], b"context", &blob), Err(13));
    for i in [0, 4, 16, 32] {
        let mut bad = blob.clone();
        bad[i] ^= 1;
        assert_eq!(unprotect_blob(&key, b"context", &bad), Err(13));
    }
}

fn read_dpapi_entropy(blob_ptr: u64) -> Result<Vec<u8>, u32> {
    if blob_ptr == 0 {
        return Ok(Vec::new());
    }
    let len = get::<u32>(blob_ptr).ok_or(87u32)? as usize;
    let ptr = get::<u64>(blob_ptr + 8).ok_or(87u32)?;
    if len == 0 {
        return Ok(Vec::new());
    }
    if len > 65536 || ptr == 0 {
        return Err(87);
    }
    let mut out = alloc::vec![0u8; len];
    if !read_bytes(ptr, &mut out) {
        return Err(87);
    }
    Ok(out)
}

win64_fn! {
    pub(crate) fn BCryptOpenAlgorithmProvider(out: u64, alg_id: u64, _impl_id: u64, flags: u32) -> u32 {
        kernel(|_| {
            if out == 0 {
                return BAD_PARAM;
            }
            let Some(name) = wide(alg_id) else {
                return BAD_PARAM;
            };
            let name = name.to_ascii_uppercase();
            let alg = Algorithm::from_name(&name);
            let is_aes = name == "AES";
            if alg.is_none() && !is_aes && name != "RNG" {
                return NOT_FOUND;
            }
            let Some(handle) = CRYPTO.lock().providers.insert(Provider {
                alg,
                is_aes,
                aes_mode: AesMode::Cbc,
                hmac: flags & 8 != 0,
            }) else {
                return NO_MEMORY;
            };
            put(out, handle);
            0
        })
    }

    pub(crate) fn BCryptCloseAlgorithmProvider(alg: u64, _flags: u32) -> u32 {
        kernel(|_| {
            if CRYPTO.lock().providers.entries.remove(&alg).is_some() {
                0
            } else {
                BAD_HANDLE
            }
        })
    }

    pub(crate) fn BCryptGetProperty(
        obj: u64,
        prop: u64,
        out: u64,
        out_len: u32,
        result_len: u64,
        _flags: u32,
    ) -> u32 {
        kernel(|_| {
            let Some(name) = wide(prop) else {
                return BAD_PARAM;
            };
            let table = CRYPTO.lock();
            let (alg, is_aes) = if let Some(provider) = table.providers.entries.get(&obj) {
                (provider.alg, provider.is_aes)
            } else if let Some(hash) = table.hashes.entries.get(&obj) {
                (Some(hash.alg), false)
            } else if table.keys.entries.contains_key(&obj) {
                (None, true)
            } else {
                return BAD_HANDLE;
            };
            if is_aes && name == "AuthTagLength" {
                // BCRYPT_AUTH_TAG_LENGTHS_STRUCT { dwMinLength, dwMaxLength, dwIncrement }
                put(result_len, 12u32);
                if out == 0 {
                    return 0;
                }
                if out_len < 12 {
                    return TOO_SMALL;
                }
                put(out, [16u32, 16u32, 0u32]);
                return 0;
            }
            let value = match (name.as_str(), alg, is_aes) {
                ("ObjectLength", _, _) => 64,
                ("HashDigestLength", Some(alg), _) => alg.size(),
                ("BlockLength", Some(alg), _) => alg.block_size(),
                ("BlockLength", None, true) => 16,
                _ => return NOT_FOUND,
            };
            put(result_len, 4u32);
            if out == 0 {
                return 0;
            }
            if out_len < 4 {
                return TOO_SMALL;
            }
            put(out, value);
            0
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
        kernel(|_| {
            if hash_out == 0 || (secret_len != 0 && secret == 0) {
                return BAD_PARAM;
            }
            let mut table = CRYPTO.lock();
            let Some(provider) = table.providers.entries.get(&alg) else {
                return BAD_HANDLE;
            };
            let Some(algorithm) = provider.alg else {
                return BAD_PARAM;
            };
            let hash = if provider.hmac || secret_len != 0 {
                let Some(hash) = HashObject::keyed(algorithm, secret, secret_len) else {
                    return BAD_PARAM;
                };
                hash
            } else {
                HashObject::plain(algorithm)
            };
            let Some(handle) = table.hashes.insert(hash) else {
                return NO_MEMORY;
            };
            put(hash_out, handle);
            0
        })
    }

    pub(crate) fn BCryptHashData(hash: u64, input: u64, input_len: u32, _flags: u32) -> u32 {
        kernel(|_| {
            let mut table = CRYPTO.lock();
            let Some(obj) = table.hashes.entries.get_mut(&hash) else {
                return BAD_HANDLE;
            };
            if feed_guest(&mut obj.inner, input, input_len) {
                0
            } else {
                BAD_PARAM
            }
        })
    }

    pub(crate) fn BCryptFinishHash(hash: u64, output: u64, output_len: u32, _flags: u32) -> u32 {
        kernel(|_| {
            let table = CRYPTO.lock();
            let Some(obj) = table.hashes.entries.get(&hash) else {
                return BAD_HANDLE;
            };
            if output_len < obj.alg.size() {
                return TOO_SMALL;
            }
            if copy(output, &obj.digest()) {
                0
            } else {
                BAD_PARAM
            }
        })
    }

    pub(crate) fn BCryptDestroyHash(hash: u64) -> u32 {
        kernel(|_| {
            if CRYPTO.lock().hashes.entries.remove(&hash).is_some() {
                0
            } else {
                BAD_HANDLE
            }
        })
    }

    pub(crate) fn BCryptSetProperty(
        obj: u64,
        prop: u64,
        input: u64,
        _input_len: u32,
        _flags: u32,
    ) -> u32 {
        kernel(|_| {
            let Some(name) = wide(prop) else {
                return BAD_PARAM;
            };
            let mut table = CRYPTO.lock();
            if name == "ChainingMode" {
                let Some(val) = wide(input) else {
                    return BAD_PARAM;
                };
                let mode = match val.as_str() {
                    "ChainingModeCBC" => AesMode::Cbc,
                    "ChainingModeECB" => AesMode::Ecb,
                    "ChainingModeGCM" => AesMode::Gcm,
                    _ => return NOT_FOUND,
                };
                if let Some(p) = table.providers.entries.get_mut(&obj) {
                    if !p.is_aes { return BAD_PARAM; }
                    p.aes_mode = mode;
                    return 0;
                }
                if let Some(k) = table.keys.entries.get_mut(&obj) {
                    k.mode = mode;
                    return 0;
                }
                return BAD_HANDLE;
            }
            if table.providers.entries.contains_key(&obj)
                || table.keys.entries.contains_key(&obj)
                || table.hashes.entries.contains_key(&obj)
            {
                NOT_FOUND
            } else {
                BAD_HANDLE
            }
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
        kernel(|_| {
            if key_out == 0 || secret == 0 || (secret_len != 16 && secret_len != 32) {
                return BAD_PARAM;
            }
            let mut table = CRYPTO.lock();
            let Some(provider) = table.providers.entries.get(&alg) else {
                return BAD_HANDLE;
            };
            if !provider.is_aes {
                return BAD_PARAM;
            }
            let mode = provider.aes_mode;
            let mut key = alloc::vec![0u8; secret_len as usize];
            if !read_bytes(secret, &mut key) {
                return BAD_PARAM;
            }
            let Some(handle) = table.keys.insert(SymmetricKey { key, mode }) else {
                return NO_MEMORY;
            };
            put(key_out, handle);
            0
        })
    }

    pub(crate) fn BCryptDestroyKey(key: u64) -> u32 {
        kernel(|_| {
            if CRYPTO.lock().keys.entries.remove(&key).is_some() {
                0
            } else {
                BAD_HANDLE
            }
        })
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
        kernel(|_| {
            if input_len > 64 * 1024 * 1024 || result_len == 0 || (input_len != 0 && input == 0) {
                return BAD_PARAM;
            }
            let (key_bytes, mode) = {
                let table = CRYPTO.lock();
                let Some(k) = table.keys.entries.get(&key_handle) else {
                    return BAD_HANDLE;
                };
                (k.key.clone(), k.mode)
            };
            let pkcs7 = (flags & 1) != 0; // BCRYPT_BLOCK_PADDING
            let expected_len = match mode {
                AesMode::Gcm => input_len as usize,
                AesMode::Cbc | AesMode::Ecb => {
                    if pkcs7 {
                        let rem = (input_len as usize) % 16;
                        (input_len as usize) + (16 - rem)
                    } else {
                        if input_len % 16 != 0 {
                            return BAD_PARAM;
                        }
                        input_len as usize
                    }
                }
            };
            if output == 0 {
                put(result_len, expected_len as u32);
                return 0;
            }
            if (output_len as usize) < expected_len {
                put(result_len, expected_len as u32);
                return TOO_SMALL;
            }
            let mut plain = alloc::vec![0u8; input_len as usize];
            if input_len != 0 && !read_bytes(input, &mut plain) {
                return BAD_PARAM;
            }
            let out_bytes = match mode {
                AesMode::Gcm => {
                    if padding_info == 0 {
                        return BAD_PARAM;
                    }
                    let nonce_ptr = get::<u64>(padding_info + 8).unwrap_or(0);
                    let nonce_len = get::<u32>(padding_info + 16).unwrap_or(0) as usize;
                    let aad_ptr = get::<u64>(padding_info + 24).unwrap_or(0);
                    let aad_len = get::<u32>(padding_info + 32).unwrap_or(0) as usize;
                    let tag_ptr = get::<u64>(padding_info + 40).unwrap_or(0);
                    let tag_len = get::<u32>(padding_info + 48).unwrap_or(0) as usize;
                    if aad_len > 16 * 1024 * 1024 || nonce_ptr == 0 || nonce_len != 12 || tag_ptr == 0 || tag_len != 16 {
                        return BAD_PARAM;
                    }
                    let mut nonce = [0u8; 12];
                    if !read_bytes(nonce_ptr, &mut nonce) {
                        return BAD_PARAM;
                    }
                    let mut aad = alloc::vec![0u8; aad_len];
                    if aad_len != 0 && (aad_ptr == 0 || !read_bytes(aad_ptr, &mut aad)) {
                        return BAD_PARAM;
                    }
                    let Ok((ct, tag)) = aluminos_tls::symmetric::aes_gcm_encrypt(
                        &key_bytes, &nonce, &aad, &plain,
                    ) else {
                        return BAD_PARAM;
                    };
                    if !copy(tag_ptr, &tag[..tag_len]) {
                        return BAD_PARAM;
                    }
                    ct
                }
                AesMode::Cbc => {
                    let mut iv = [0u8; 16];
                    if iv_ptr != 0 {
                        if iv_len < 16 || !read_bytes(iv_ptr, &mut iv) {
                            return BAD_PARAM;
                        }
                    }
                    let Ok(ct) = aluminos_tls::symmetric::aes_cbc_encrypt(
                        &key_bytes, &mut iv, &plain, pkcs7,
                    ) else {
                        return BAD_PARAM;
                    };
                    if iv_ptr != 0 {
                        let _ = copy(iv_ptr, &iv);
                    }
                    ct
                }
                AesMode::Ecb => {
                    let Ok(ct) = aluminos_tls::symmetric::aes_ecb_encrypt(&key_bytes, &plain, pkcs7)
                    else {
                        return BAD_PARAM;
                    };
                    ct
                }
            };
            if !out_bytes.is_empty() && !copy(output, &out_bytes) {
                return BAD_PARAM;
            }
            put(result_len, out_bytes.len() as u32);
            0
        })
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
        kernel(|_| {
            if input_len > 64 * 1024 * 1024 || result_len == 0 || (input_len != 0 && input == 0) {
                return BAD_PARAM;
            }
            let (key_bytes, mode) = {
                let table = CRYPTO.lock();
                let Some(k) = table.keys.entries.get(&key_handle) else {
                    return BAD_HANDLE;
                };
                (k.key.clone(), k.mode)
            };
            let pkcs7 = (flags & 1) != 0;
            if output == 0 {
                put(result_len, input_len);
                return 0;
            }
            let mut cipher = alloc::vec![0u8; input_len as usize];
            if input_len != 0 && !read_bytes(input, &mut cipher) {
                return BAD_PARAM;
            }
            let plain = match mode {
                AesMode::Gcm => {
                    if padding_info == 0 {
                        return BAD_PARAM;
                    }
                    let nonce_ptr = get::<u64>(padding_info + 8).unwrap_or(0);
                    let nonce_len = get::<u32>(padding_info + 16).unwrap_or(0) as usize;
                    let aad_ptr = get::<u64>(padding_info + 24).unwrap_or(0);
                    let aad_len = get::<u32>(padding_info + 32).unwrap_or(0) as usize;
                    let tag_ptr = get::<u64>(padding_info + 40).unwrap_or(0);
                    let tag_len = get::<u32>(padding_info + 48).unwrap_or(0) as usize;
                    if aad_len > 16 * 1024 * 1024 || nonce_ptr == 0 || nonce_len != 12 || tag_ptr == 0 || tag_len != 16 {
                        return BAD_PARAM;
                    }
                    let mut nonce = [0u8; 12];
                    let mut tag = [0u8; 16];
                    if !read_bytes(nonce_ptr, &mut nonce) || !read_bytes(tag_ptr, &mut tag) {
                        return BAD_PARAM;
                    }
                    let mut aad = alloc::vec![0u8; aad_len];
                    if aad_len != 0 && (aad_ptr == 0 || !read_bytes(aad_ptr, &mut aad)) {
                        return BAD_PARAM;
                    }
                    match aluminos_tls::symmetric::aes_gcm_decrypt(
                        &key_bytes, &nonce, &aad, &cipher, &tag,
                    ) {
                        Ok(pt) => pt,
                        Err(aluminos_tls::symmetric::SymmetricError::AuthFailed) => {
                            return 0xc000_a002; // STATUS_AUTH_TAG_MISMATCH
                        }
                        Err(_) => return BAD_PARAM,
                    }
                }
                AesMode::Cbc => {
                    let mut iv = [0u8; 16];
                    if iv_ptr != 0 {
                        if iv_len < 16 || !read_bytes(iv_ptr, &mut iv) {
                            return BAD_PARAM;
                        }
                    }
                    let Ok(pt) = aluminos_tls::symmetric::aes_cbc_decrypt(
                        &key_bytes, &mut iv, &cipher, pkcs7,
                    ) else {
                        return BAD_PARAM;
                    };
                    if iv_ptr != 0 {
                        let _ = copy(iv_ptr, &iv);
                    }
                    pt
                }
                AesMode::Ecb => {
                    let Ok(pt) = aluminos_tls::symmetric::aes_ecb_decrypt(&key_bytes, &cipher, pkcs7)
                    else {
                        return BAD_PARAM;
                    };
                    pt
                }
            };
            put(result_len, plain.len() as u32);
            if (output_len as usize) < plain.len() {
                return TOO_SMALL;
            }
            if !plain.is_empty() && !copy(output, &plain) {
                return BAD_PARAM;
            }
            0
        })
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
        legacy_call(|| {
            if data_in == 0 || data_out == 0 {
                return Err(87);
            }
            let in_len = get::<u32>(data_in).ok_or(87u32)? as usize;
            let in_ptr = get::<u64>(data_in + 8).ok_or(87u32)?;
            if in_len > 16 * 1024 * 1024 || (in_len != 0 && in_ptr == 0) {
                return Err(87);
            }
            let mut plain = alloc::vec![0u8; in_len];
            if in_len != 0 && !read_bytes(in_ptr, &mut plain) {
                return Err(87);
            }
            let aad = read_dpapi_entropy(opt_entropy)?;
            let key = dpapi_profile_key()?;
            let mut nonce = [0; 12];
            crate::arch::entropy::fill(&mut nonce).map_err(|_| 31u32)?;
            let blob = protect_blob(key, &nonce, &aad, &plain)?;
            let out_ptr = crate::win64_runtime::cp2077::alloc(blob.len().max(1), true);
            if out_ptr == 0 {
                return Err(8u32);
            }
            if !copy(out_ptr, &blob) {
                return Err(87);
            }
            put(data_out, blob.len() as u32);
            put(data_out + 8, out_ptr);
            Ok(())
        })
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
        legacy_call(|| {
            if data_in == 0 || data_out == 0 {
                return Err(87);
            }
            let in_len = get::<u32>(data_in).ok_or(87u32)? as usize;
            let in_ptr = get::<u64>(data_in + 8).ok_or(87u32)?;
            if in_len < 32 || in_len > 16 * 1024 * 1024 + 32 || in_ptr == 0 {
                return Err(13); // ERROR_INVALID_DATA
            }
            let mut blob = alloc::vec![0u8; in_len];
            if !read_bytes(in_ptr, &mut blob) {
                return Err(13);
            }
            let aad = read_dpapi_entropy(opt_entropy)?;
            let key = dpapi_profile_key()?;
            let plain = unprotect_blob(key, &aad, &blob)?;
            let out_ptr = crate::win64_runtime::cp2077::alloc(plain.len().max(1), true);
            if out_ptr == 0 {
                return Err(8u32);
            }
            if !plain.is_empty() && !copy(out_ptr, &plain) {
                return Err(87);
            }
            if desc_out != 0 {
                put(desc_out, 0u64);
            }
            put(data_out, plain.len() as u32);
            put(data_out + 8, out_ptr);
            Ok(())
        })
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
        legacy_call(|| {
            if CRYPTO.lock().contexts.entries.remove(&prov).is_some() {
                Ok(())
            } else {
                Err(6)
            }
        })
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
            let mut table = CRYPTO.lock();
            if !table.contexts.entries.contains_key(&prov) {
                return Err(6);
            }
            let Some(alg) = Algorithm::from_id(alg_id) else {
                return Err(0x80090008);
            };
            let Some(handle) = table.legacy_hashes.insert(HashObject::plain(alg)) else {
                return Err(8);
            };
            put(hash_out, handle);
            Ok(())
        })
    }

    pub(crate) fn CryptHashData(hash: u64, data: u64, len: u32, _flags: u32) -> u32 {
        legacy_call(|| {
            let mut table = CRYPTO.lock();
            let Some(obj) = table.legacy_hashes.entries.get_mut(&hash) else {
                return Err(6);
            };
            if feed_guest(&mut obj.inner, data, len) {
                Ok(())
            } else {
                Err(87)
            }
        })
    }

    pub(crate) fn CryptGetHashParam(
        hash: u64,
        param: u32,
        data: u64,
        len_ptr: u64,
        _flags: u32,
    ) -> u32 {
        legacy_call(|| {
            let table = CRYPTO.lock();
            let Some(obj) = table.legacy_hashes.entries.get(&hash) else {
                return Err(6);
            };
            let required = match param {
                1 | 4 => 4,
                2 => obj.alg.size(),
                _ => return Err(87),
            };
            if len_ptr == 0 {
                return Err(87);
            }
            if data == 0 {
                put(len_ptr, required);
                return Ok(());
            }
            let capacity = get::<u32>(len_ptr).unwrap();
            put(len_ptr, required);
            if capacity < required {
                return Err(234);
            }
            match param {
                1 => put(data, obj.alg as u32),
                4 => put(data, obj.alg.size()),
                _ => copy(data, &obj.digest()),
            };
            Ok(())
        })
    }

    pub(crate) fn CryptDestroyHash(hash: u64) -> u32 {
        legacy_call(|| {
            if CRYPTO.lock().legacy_hashes.entries.remove(&hash).is_some() {
                Ok(())
            } else {
                Err(6)
            }
        })
    }

    pub(crate) fn EventRegister(
        _provider_id: u64,
        _enable_cb: u64,
        _cb_ctx: u64,
        reg_handle: u64,
    ) -> u32 {
        use core::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0x4800_0001);
        put(reg_handle, NEXT.fetch_add(1, Ordering::Relaxed));
        0
    }

    pub(crate) fn EventUnregister(_reg_handle: u64) -> u32 {
        0
    }
    pub(crate) fn EventSetInformation(
        _reg_handle: u64,
        _info_class: u32,
        _info: u64,
        _info_len: u32,
    ) -> u32 {
        0
    }
    pub(crate) fn EventWriteTransfer(
        _reg_handle: u64,
        _desc: u64,
        _act_id: u64,
        _rel_act_id: u64,
        _count: u32,
        _data: u64,
    ) -> u32 {
        0
    }

    fn sspi_unsupported(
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
        0x8009_0302 // SEC_E_UNSUPPORTED_FUNCTION
    }

    fn sspi_ok(_a: u64) -> u32 {
        0 // SEC_E_OK
    }

    pub(crate) fn InitSecurityInterfaceW() -> u64 {
        sspi_table_addr()
    }

    pub(crate) fn InitSecurityInterfaceA() -> u64 {
        sspi_table_addr()
    }
}

#[repr(C)]
struct SecurityFunctionTable {
    version: u64,
    slots: [u64; 28],
}

static SSPI_TABLE: spin::Once<SecurityFunctionTable> = spin::Once::new();

fn sspi_table_addr() -> u64 {
    let table = SSPI_TABLE.call_once(|| {
        let unsup = sspi_unsupported as *const () as u64;
        let ok = sspi_ok as *const () as u64;
        let mut slots = [unsup; 28];
        slots[3] = ok; // FreeCredentialsHandle
        slots[4] = 0; // Reserved2
        slots[8] = ok; // DeleteSecurityContext
        slots[15] = ok; // FreeContextBuffer
        slots[17] = 0; // Reserved3
        slots[18] = 0; // Reserved4
        slots[22] = 0; // Reserved8
        SecurityFunctionTable {
            version: 0x1_0000,
            slots,
        }
    });
    table as *const SecurityFunctionTable as u64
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
        assert_eq!(BCryptFinishHash(hash, ptr, size - 1, 0), TOO_SMALL);
        assert_eq!(BCryptFinishHash(hash, ptr, size, 0), 0);
        let first = bytes.clone();
        assert_eq!(BCryptFinishHash(hash, ptr, size, 0), 0);
        assert_eq!(bytes, first);
        assert_eq!(BCryptDestroyHash(hash), 0);
        assert_eq!(BCryptDestroyHash(hash), BAD_HANDLE);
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
            // The legacy ABI exposes only unkeyed hashes. Exercise both RFC 2104 passes.
            let shortened;
            let key = if key.len() > 64 {
                shortened = legacy(0x800c, &[key]);
                shortened.as_slice()
            } else {
                key
            };
            let mut ipad = [0x36; 64];
            let mut opad = [0x5c; 64];
            for (i, byte) in key.iter().enumerate() {
                ipad[i] ^= byte;
                opad[i] ^= byte;
            }
            let inner = legacy(0x800c, &[&ipad, message]);
            assert_hex(&legacy(0x800c, &[&opad, &inner]), expected);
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

// The store owner holds CERT_STATE across registration and removal. System
// roots are immutable and memory stores publish each mutation immediately.
static STORE_EVENTS: Mutex<BTreeMap<u64, Vec<u64>>> = Mutex::new(BTreeMap::new());

pub(crate) fn cert_control_store(store: u64, valid: bool, control: u32, parameter: u64) -> u32 {
    if !valid || store == 0 {
        return fail(6);
    }
    match control {
        3 | 4 => 1, // COMMIT, AUTO_RESYNC
        1 | 2 if parameter == 0 => 1, // No external event to rearm.
        1 | 2 => {
            if parameter < 65536 || parameter.checked_add(8).is_none() {
                return fail(87);
            }
            // CERT_STORE_CTRL_NOTIFY_CHANGE takes a pointer to a HANDLE.
            let Some(event) = get::<u64>(parameter).filter(|h| *h != 0 && *h != u64::MAX) else {
                return fail(87);
            };
            let mut events = STORE_EVENTS.lock();
            let list = events.entry(store).or_default();
            if !list.contains(&event) {
                list.push(event);
            }
            1
        }
        _ => fail(87),
    }
}

pub(crate) fn cert_store_changed(store: u64) {
    let events = STORE_EVENTS.lock().remove(&store).unwrap_or_default();
    for event in events {
        crate::win64_runtime::cp2077::set_event(event);
    }
}

pub(crate) fn cert_store_closed(store: u64) {
    STORE_EVENTS.lock().remove(&store);
}

#[test]
fn live_certificate_store_controls_and_notifications() {
    for control in [1, 2, 3, 4] {
        assert_eq!(cert_control_store(42, true, control, 0), 1);
    }
    let event = 123u64;
    let ptr = &raw const event as u64;
    assert_eq!(cert_control_store(42, true, 2, ptr), 1);
    assert_eq!(STORE_EVENTS.lock().get(&42).unwrap(), &[123]);
    cert_store_closed(42);
    assert!(!STORE_EVENTS.lock().contains_key(&42));
}

/// The guest can add issuers to a memory store, never to the trust anchors
/// used by the verifier. Return DER for the existing CERT_CONTEXT allocator.
pub(crate) fn system_store_roots(provider: u64, parameter: u64) -> Result<&'static [Vec<u8>], u32> {
    let name = match provider {
        9 | 12 => crate::win64_extended::ansi(parameter),
        10 | 13 => wide(parameter),
        _ => return Ok(&[]),
    }
    .ok_or(87u32)?;
    if !name.eq_ignore_ascii_case("ROOT") {
        return Ok(&[]);
    }
    static ROOTS: spin::Once<Option<Vec<Vec<u8>>>> = spin::Once::new();
    ROOTS
        .call_once(|| aluminos_tls::public_roots().ok())
        .as_deref()
        .ok_or(13)
}

/// Return CERT_TRUST_STATUS.dwErrorStatus for a server-authentication chain.
/// Only the embedded public roots are trusted. Additional store certificates
/// are unordered, untrusted intermediates, even when self-signed.
pub(crate) fn server_chain_status(
    leaf: &[u8],
    issuers: &[Vec<u8>],
    unix_seconds: u64,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
) -> u32 {
    use rustls::{
        CertificateError as Cert, Error, RootCertStore,
        pki_types::{CertificateDer, UnixTime},
        server::ParsedCertificate,
    };
    static ANCHORS: spin::Once<Option<RootCertStore>> = spin::Once::new();
    let Some(roots) = ANCHORS.call_once(|| {
        let mut roots = RootCertStore::empty();
        for der in aluminos_tls::public_roots().ok()? {
            roots.add(CertificateDer::from(der)).ok()?;
        }
        Some(roots)
    }) else {
        return 0x20;
    };
    let der = CertificateDer::from(leaf);
    let Ok(cert) = ParsedCertificate::try_from(&der) else {
        return 8;
    };
    let intermediates: Vec<_> = issuers
        .iter()
        .map(|der| CertificateDer::from(der.as_slice()))
        .collect();
    let now = UnixTime::since_unix_epoch(core::time::Duration::from_secs(unix_seconds));
    match rustls::client::verify_server_cert_signed_by_trust_anchor(
        &cert,
        roots,
        &intermediates,
        now,
        algorithms.all,
    ) {
        Ok(()) => 0,
        Err(Error::InvalidCertificate(
            Cert::Expired
            | Cert::ExpiredContext { .. }
            | Cert::NotValidYet
            | Cert::NotValidYetContext { .. },
        )) => 1,
        Err(Error::InvalidCertificate(Cert::UnknownIssuer)) => 0x20,
        Err(Error::InvalidCertificate(
            Cert::InvalidPurpose | Cert::InvalidPurposeContext { .. },
        )) => 0x10,
        Err(_) => 8,
    }
}

/// Evaluate base/SSL policy against the kernel's recorded chain status and
/// original leaf. Do not read trust bits back from mutable guest memory.
pub(crate) fn chain_policy_error(status: u32, leaf: &[u8], hostname: Option<&str>) -> u32 {
    use rustls::{
        pki_types::{CertificateDer, ServerName},
        server::ParsedCertificate,
    };
    if status & 1 != 0 {
        return 0x800b0101;
    }
    if status & 0x10 != 0 {
        return 0x800b0110;
    }
    if status & 0x20 != 0 {
        return 0x800b0109;
    }
    if status != 0 {
        return 0x80096004;
    }
    let Some(name) = hostname else {
        return 0;
    };
    let der = CertificateDer::from(leaf);
    let Ok(cert) = ParsedCertificate::try_from(&der) else {
        return 0x80096004;
    };
    let Ok(server) = ServerName::try_from(name) else {
        return 0x800b010f;
    };
    if rustls::client::verify_server_name(&cert, &server).is_err() {
        return 0x800b010f;
    }
    0
}
