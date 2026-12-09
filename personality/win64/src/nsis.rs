#![forbid(unsafe_code)]

use alloc::{
    collections::BTreeSet,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::fmt;

const PE_MACHINE_AMD64: u16 = 0x8664;
const PE_MACHINE_I386: u16 = 0x014c;
const PE_OPT_MAGIC_PE32: u16 = 0x010b;
const PE_OPT_MAGIC_PE32_PLUS: u16 = 0x020b;

const NSIS_MAGIC: &[u8; 16] = b"\xef\xbe\xad\xdeNullsoftInst";
const NSIS_FIRST_HEADER_LEN: usize = 28;
const NSIS_COMMON_HEADER_MIN_LEN: usize = 68;
const NSIS_ENTRY_LEN: usize = 28;
const EW_EXTRACTFILE: u32 = 20;

const LZMA_MIN_DICT_SIZE: usize = 4096;
const LZMA_MAX_DICT_SIZE: usize = 16 * 1024 * 1024;
const LZMA_TOP_VALUE: u32 = 1 << 24;
const LZMA_NUM_BIT_MODEL_TOTAL_BITS: u32 = 11;
const LZMA_BIT_MODEL_TOTAL: u32 = 1 << LZMA_NUM_BIT_MODEL_TOTAL_BITS;
const LZMA_NUM_MOVE_BITS: u32 = 5;
const LZMA_PROB_INIT: u16 = (LZMA_BIT_MODEL_TOTAL / 2) as u16;

const ZIP_EOCD_SIG: u32 = 0x0605_4b50;
const ZIP_CD_SIG: u32 = 0x0201_4b50;
const ZIP_LOCAL_SIG: u32 = 0x0403_4b50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NsisError {
    Truncated,
    InvalidHeader,
    InvalidMagic,
    InvalidLzmaProperties,
    LzmaCorrupt,
    InvalidDeflateStream,
    InvalidZlibHeader,
    CrcMismatch { expected: u32, actual: u32 },
    OutputLimitExceeded,
    UnsupportedCompression(u16),
    InvalidPath,
    InvalidManifest,
    InvalidZip,
}

impl fmt::Display for NsisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("truncated archive or stream"),
            Self::InvalidHeader => f.write_str("invalid archive header"),
            Self::InvalidMagic => f.write_str("missing or invalid NSIS signature"),
            Self::InvalidLzmaProperties => f.write_str("invalid LZMA1 properties"),
            Self::LzmaCorrupt => f.write_str("corrupt LZMA1 stream"),
            Self::InvalidDeflateStream => f.write_str("invalid DEFLATE stream"),
            Self::InvalidZlibHeader => f.write_str("invalid zlib header"),
            Self::CrcMismatch { expected, actual } => {
                write!(f, "CRC-32 mismatch: expected {expected:#010x}, actual {actual:#010x}")
            }
            Self::OutputLimitExceeded => f.write_str("decompressed output exceeds configured limit"),
            Self::UnsupportedCompression(m) => write!(f, "unsupported compression method {m}"),
            Self::InvalidPath => f.write_str("invalid or unsafe archive path"),
            Self::InvalidManifest => f.write_str("invalid Valve VDF manifest"),
            Self::InvalidZip => f.write_str("invalid ZIP archive"),
        }
    }
}

impl core::error::Error for NsisError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutableKind {
    Pe64,
    Pe32Nsis { header_offset: usize },
    Pe32Other,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedFile {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NsisArchive {
    pub files: Vec<ExtractedFile>,
    pub is_steam_bootstrapper: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamPackage {
    pub key: String,
    pub file: String,
    pub size: u64,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamManifest {
    pub version: String,
    pub packages: Vec<SteamPackage>,
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, NsisError> {
    let end = off.checked_add(2).ok_or(NsisError::Truncated)?;
    let slice = bytes.get(off..end).ok_or(NsisError::Truncated)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, NsisError> {
    let end = off.checked_add(4).ok_or(NsisError::Truncated)?;
    let slice = bytes.get(off..end).ok_or(NsisError::Truncated)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_nsis_header_offset(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 4 + NSIS_MAGIC.len() {
        return None;
    }
    let mut first_match = None;
    let last_start = bytes.len() - NSIS_MAGIC.len();
    let mut pos = 4usize;
    while pos <= last_start {
        if &bytes[pos..pos + NSIS_MAGIC.len()] == NSIS_MAGIC {
            let hdr_off = pos - 4;
            if first_match.is_none() {
                first_match = Some(hdr_off);
            }
            if hdr_off + NSIS_FIRST_HEADER_LEN <= bytes.len() {
                let hdr_len = read_u32_le(bytes, hdr_off + 20).unwrap_or(0) as usize;
                let arc_len = read_u32_le(bytes, hdr_off + 24).unwrap_or(0) as usize;
                if hdr_len >= NSIS_COMMON_HEADER_MIN_LEN
                    && arc_len >= NSIS_FIRST_HEADER_LEN
                    && hdr_off.checked_add(arc_len).is_some_and(|e| e <= bytes.len())
                {
                    return Some(hdr_off);
                }
            }
        }
        pos += 1;
    }
    first_match
}

pub fn classify_executable(bytes: &[u8]) -> ExecutableKind {
    if bytes.len() < 64 || &bytes[0..2] != b"MZ" {
        return ExecutableKind::Unknown;
    }
    let Ok(lfanew_u32) = read_u32_le(bytes, 0x3c) else {
        return ExecutableKind::Unknown;
    };
    let lfanew = lfanew_u32 as usize;
    let Some(opt_end) = lfanew.checked_add(26) else {
        return ExecutableKind::Unknown;
    };
    if opt_end > bytes.len() || &bytes[lfanew..lfanew + 4] != b"PE\0\0" {
        return ExecutableKind::Unknown;
    }
    let Ok(machine) = read_u16_le(bytes, lfanew + 4) else {
        return ExecutableKind::Unknown;
    };
    let Ok(opt_size) = read_u16_le(bytes, lfanew + 20) else {
        return ExecutableKind::Unknown;
    };
    if opt_size < 2 {
        return ExecutableKind::Unknown;
    }
    let Ok(opt_magic) = read_u16_le(bytes, lfanew + 24) else {
        return ExecutableKind::Unknown;
    };

    if machine == PE_MACHINE_AMD64 && opt_magic == PE_OPT_MAGIC_PE32_PLUS {
        ExecutableKind::Pe64
    } else if machine == PE_MACHINE_I386 && opt_magic == PE_OPT_MAGIC_PE32 {
        if let Some(header_offset) = find_nsis_header_offset(bytes) {
            ExecutableKind::Pe32Nsis { header_offset }
        } else {
            ExecutableKind::Pe32Other
        }
    } else {
        ExecutableKind::Unknown
    }
}

// ============================================================================
// Pure-Rust LZMA1 Raw Stream Decoder
// ============================================================================

struct LzmaRangeDecoder<'a> {
    src: &'a [u8],
    pos: usize,
    range: u32,
    code: u32,
    eof_overrun: bool,
}

impl<'a> LzmaRangeDecoder<'a> {
    fn new(src: &'a [u8]) -> Result<Self, NsisError> {
        if src.len() < 5 {
            return Err(NsisError::Truncated);
        }
        if src[0] != 0 {
            return Err(NsisError::LzmaCorrupt);
        }
        let code = u32::from_be_bytes([src[1], src[2], src[3], src[4]]);
        Ok(Self {
            src,
            pos: 5,
            range: 0xFFFF_FFFF,
            code,
            eof_overrun: false,
        })
    }

    #[inline]
    fn normalize(&mut self) {
        if self.range < LZMA_TOP_VALUE {
            let b = if self.pos < self.src.len() {
                let v = self.src[self.pos];
                self.pos += 1;
                v
            } else {
                self.eof_overrun = true;
                0
            };
            self.range <<= 8;
            self.code = (self.code << 8) | u32::from(b);
        }
    }

    #[inline]
    fn decode_bit(&mut self, prob: &mut u16) -> u32 {
        let p = u32::from(*prob);
        let bound = (self.range >> LZMA_NUM_BIT_MODEL_TOTAL_BITS) * p;
        if self.code < bound {
            self.range = bound;
            *prob = (p + ((LZMA_BIT_MODEL_TOTAL - p) >> LZMA_NUM_MOVE_BITS)) as u16;
            self.normalize();
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *prob = (p - (p >> LZMA_NUM_MOVE_BITS)) as u16;
            self.normalize();
            1
        }
    }

    fn decode_direct_bits(&mut self, num_bits: u32) -> u32 {
        let mut res = 0u32;
        for _ in 0..num_bits {
            self.range >>= 1;
            res <<= 1;
            if self.code >= self.range {
                self.code -= self.range;
                res |= 1;
            }
            self.normalize();
        }
        res
    }

    fn bit_tree_decode(&mut self, probs: &mut [u16], num_bits: u32) -> u32 {
        let mut m = 1usize;
        for _ in 0..num_bits {
            m = (m << 1) | (self.decode_bit(&mut probs[m]) as usize);
        }
        (m - (1usize << num_bits)) as u32
    }

    fn bit_tree_reverse_decode(&mut self, probs: &mut [u16], num_bits: u32) -> u32 {
        let mut m = 1usize;
        let mut symbol = 0u32;
        for i in 0..num_bits {
            let bit = self.decode_bit(&mut probs[m]);
            m = (m << 1) | (bit as usize);
            symbol |= bit << i;
        }
        symbol
    }
}

struct LzmaLenDecoder {
    choice: u16,
    choice2: u16,
    low: [[u16; 8]; 16],
    mid: [[u16; 8]; 16],
    high: [u16; 256],
}

impl LzmaLenDecoder {
    fn new() -> Self {
        Self {
            choice: LZMA_PROB_INIT,
            choice2: LZMA_PROB_INIT,
            low: [[LZMA_PROB_INIT; 8]; 16],
            mid: [[LZMA_PROB_INIT; 8]; 16],
            high: [LZMA_PROB_INIT; 256],
        }
    }

    fn decode(&mut self, rd: &mut LzmaRangeDecoder<'_>, pos_state: usize) -> usize {
        if rd.decode_bit(&mut self.choice) == 0 {
            rd.bit_tree_decode(&mut self.low[pos_state], 3) as usize
        } else if rd.decode_bit(&mut self.choice2) == 0 {
            8 + rd.bit_tree_decode(&mut self.mid[pos_state], 3) as usize
        } else {
            16 + rd.bit_tree_decode(&mut self.high, 8) as usize
        }
    }
}

pub fn decompress_lzma1_raw(
    props: [u8; 5],
    src: &[u8],
    max_out: usize,
) -> Result<Vec<u8>, NsisError> {
    let prop_byte = props[0];
    if prop_byte >= 9 * 5 * 5 {
        return Err(NsisError::InvalidLzmaProperties);
    }
    let lc = u32::from(prop_byte % 9);
    let rem = prop_byte / 9;
    let lp = u32::from(rem % 5);
    let pb = u32::from(rem / 5);

    let raw_dict = u32::from_le_bytes([props[1], props[2], props[3], props[4]]) as usize;
    let dict_size = raw_dict.clamp(LZMA_MIN_DICT_SIZE, LZMA_MAX_DICT_SIZE);

    let mut rd = LzmaRangeDecoder::new(src)?;

    let pb_mask = (1usize << pb) - 1;
    let lp_mask = (1usize << lp) - 1;

    let mut is_match = [[LZMA_PROB_INIT; 16]; 12];
    let mut is_rep = [LZMA_PROB_INIT; 12];
    let mut is_rep_g0 = [LZMA_PROB_INIT; 12];
    let mut is_rep_g1 = [LZMA_PROB_INIT; 12];
    let mut is_rep_g2 = [LZMA_PROB_INIT; 12];
    let mut is_rep0_long = [[LZMA_PROB_INIT; 16]; 12];
    let mut pos_slot_decoder = [[LZMA_PROB_INIT; 64]; 4];
    let mut pos_decoders = [LZMA_PROB_INIT; 115];
    let mut align_decoder = [LZMA_PROB_INIT; 16];
    let mut len_decoder = LzmaLenDecoder::new();
    let mut rep_len_decoder = LzmaLenDecoder::new();

    let lit_table_len = 0x300usize << (lc + lp);
    let mut lit_probs = vec![LZMA_PROB_INIT; lit_table_len];

    let mut out = Vec::new();
    let mut state: usize = 0;
    let mut rep0: usize = 0;
    let mut rep1: usize = 0;
    let mut rep2: usize = 0;
    let mut rep3: usize = 0;

    loop {
        if rd.eof_overrun || (rd.pos >= rd.src.len() && rd.code == 0) {
            break;
        }

        let pos_state = out.len() & pb_mask;
        if rd.decode_bit(&mut is_match[state][pos_state]) == 0 {
            let prev_byte = out.last().copied().unwrap_or(0) as usize;
            let lit_state = ((out.len() & lp_mask) << lc) + (prev_byte >> (8 - lc));
            let probs = &mut lit_probs[lit_state * 0x300..(lit_state + 1) * 0x300];

            let mut symbol = 1usize;
            if state >= 7 {
                if rep0 >= out.len() || rep0 >= dict_size {
                    return Err(NsisError::LzmaCorrupt);
                }
                let mut match_byte = out[out.len() - 1 - rep0] as usize;
                while symbol < 0x100 {
                    let match_bit = (match_byte >> 7) & 1;
                    match_byte <<= 1;
                    let bit = rd.decode_bit(&mut probs[((1 + match_bit) << 8) + symbol]) as usize;
                    symbol = (symbol << 1) | bit;
                    if match_bit != bit {
                        while symbol < 0x100 {
                            symbol = (symbol << 1) | (rd.decode_bit(&mut probs[symbol]) as usize);
                        }
                        break;
                    }
                }
            } else {
                while symbol < 0x100 {
                    symbol = (symbol << 1) | (rd.decode_bit(&mut probs[symbol]) as usize);
                }
            }

            if rd.eof_overrun {
                break;
            }
            if out.len() >= max_out {
                return Err(NsisError::OutputLimitExceeded);
            }
            out.push((symbol & 0xFF) as u8);
            state = if state < 4 {
                0
            } else if state < 10 {
                state - 3
            } else {
                state - 6
            };
        } else {
            let match_len: usize;
            if rd.decode_bit(&mut is_rep[state]) == 1 {
                if out.is_empty() {
                    return Err(NsisError::LzmaCorrupt);
                }
                if rd.decode_bit(&mut is_rep_g0[state]) == 0 {
                    if rd.decode_bit(&mut is_rep0_long[state][pos_state]) == 0 {
                        if rd.eof_overrun {
                            break;
                        }
                        if rep0 >= out.len() || rep0 >= dict_size {
                            return Err(NsisError::LzmaCorrupt);
                        }
                        if out.len() >= max_out {
                            return Err(NsisError::OutputLimitExceeded);
                        }
                        let b = out[out.len() - 1 - rep0];
                        out.push(b);
                        state = if state < 7 { 9 } else { 11 };
                        continue;
                    }
                } else {
                    let dist = if rd.decode_bit(&mut is_rep_g1[state]) == 0 {
                        rep1
                    } else {
                        let d = if rd.decode_bit(&mut is_rep_g2[state]) == 0 {
                            rep2
                        } else {
                            let d = rep3;
                            rep3 = rep2;
                            d
                        };
                        rep2 = rep1;
                        d
                    };
                    rep1 = rep0;
                    rep0 = dist;
                }
                match_len = rep_len_decoder.decode(&mut rd, pos_state) + 2;
                state = if state < 7 { 8 } else { 11 };
            } else {
                rep3 = rep2;
                rep2 = rep1;
                rep1 = rep0;
                match_len = len_decoder.decode(&mut rd, pos_state) + 2;
                state = if state < 7 { 7 } else { 10 };

                let len_state = (match_len - 2).min(3);
                let pos_slot = rd.bit_tree_decode(&mut pos_slot_decoder[len_state], 6);
                if pos_slot < 4 {
                    rep0 = pos_slot as usize;
                } else {
                    let num_direct_bits = (pos_slot >> 1) - 1;
                    let mut dist = (2 | (pos_slot & 1)) << num_direct_bits;
                    if pos_slot < 14 {
                        let base_off = (dist - pos_slot) as usize;
                        dist += rd.bit_tree_reverse_decode(
                            &mut pos_decoders[base_off..],
                            num_direct_bits,
                        );
                    } else {
                        dist = dist.wrapping_add(rd.decode_direct_bits(num_direct_bits - 4) << 4);
                        dist = dist.wrapping_add(rd.bit_tree_reverse_decode(&mut align_decoder, 4));
                        if dist == u32::MAX {
                            break;
                        }
                    }
                    rep0 = dist as usize;
                }
            }

            if rd.eof_overrun {
                break;
            }
            if rep0 >= out.len() || rep0 >= dict_size {
                return Err(NsisError::LzmaCorrupt);
            }
            if out.len().checked_add(match_len).is_none_or(|n| n > max_out) {
                return Err(NsisError::OutputLimitExceeded);
            }
            for _ in 0..match_len {
                let b = out[out.len() - 1 - rep0];
                out.push(b);
            }
        }
    }

    Ok(out)
}

// ============================================================================
// Pure-Rust CRC-32 (IEEE 802.3 / PKZIP)
// ============================================================================

const fn build_crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (c & 1) != 0 {
                c = 0xEDB8_8320 ^ (c >> 1);
            } else {
                c >>= 1;
            }
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

const CRC32_TABLE: [u32; 256] = build_crc32_table();

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = CRC32_TABLE[idx] ^ (crc >> 8);
    }
    !crc
}

// ============================================================================
// Pure-Rust RFC 1951 DEFLATE Decoder (+ optional zlib wrapper for NSIS)
// ============================================================================

const DEFLATE_MAX_BITS: usize = 15;

const DEFLATE_LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const DEFLATE_LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DEFLATE_DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DEFLATE_DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const DEFLATE_CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    src: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bit_cnt: u32,
}

impl<'a> BitReader<'a> {
    fn new(src: &'a [u8]) -> Self {
        Self {
            src,
            pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    #[inline]
    fn ensure_bits(&mut self, n: u32) -> Result<(), NsisError> {
        while self.bit_cnt < n {
            if self.pos >= self.src.len() {
                return Err(NsisError::InvalidDeflateStream);
            }
            self.bit_buf |= u64::from(self.src[self.pos]) << self.bit_cnt;
            self.pos += 1;
            self.bit_cnt += 8;
        }
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u32) -> Result<u32, NsisError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    #[inline]
    fn read_bit(&mut self) -> Result<u32, NsisError> {
        if self.bit_cnt == 0 {
            if self.pos >= self.src.len() {
                return Err(NsisError::InvalidDeflateStream);
            }
            self.bit_buf = u64::from(self.src[self.pos]);
            self.pos += 1;
            self.bit_cnt = 8;
        }
        let val = (self.bit_buf & 1) as u32;
        self.bit_buf >>= 1;
        self.bit_cnt -= 1;
        Ok(val)
    }

    fn align_to_byte(&mut self) {
        let rem = self.bit_cnt & 7;
        self.bit_buf >>= rem;
        self.bit_cnt -= rem;
        let full_bytes = (self.bit_cnt / 8) as usize;
        self.pos -= full_bytes;
        self.bit_buf = 0;
        self.bit_cnt = 0;
    }

    fn read_aligned_bytes(&mut self, n: usize) -> Result<&'a [u8], NsisError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(NsisError::InvalidDeflateStream)?;
        let slice = self
            .src
            .get(self.pos..end)
            .ok_or(NsisError::InvalidDeflateStream)?;
        self.pos = end;
        Ok(slice)
    }
}

struct HuffmanTree {
    counts: [u16; DEFLATE_MAX_BITS + 1],
    symbols: Vec<u16>,
    max_len: usize,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8], allow_empty: bool) -> Result<Self, NsisError> {
        let mut counts = [0u16; DEFLATE_MAX_BITS + 1];
        let mut max_len = 0usize;
        let mut total = 0usize;
        for &len in lengths {
            let l = len as usize;
            if l > DEFLATE_MAX_BITS {
                return Err(NsisError::InvalidDeflateStream);
            }
            if l > 0 {
                counts[l] += 1;
                total += 1;
                if l > max_len {
                    max_len = l;
                }
            }
        }

        if total == 0 {
            if allow_empty {
                return Ok(Self {
                    counts,
                    symbols: Vec::new(),
                    max_len: 0,
                });
            }
            return Err(NsisError::InvalidDeflateStream);
        }

        // Check for oversubscribed tree.
        let mut left = 1i32;
        for bits in 1..=DEFLATE_MAX_BITS {
            left = (left << 1) - i32::from(counts[bits]);
            if left < 0 {
                return Err(NsisError::InvalidDeflateStream);
            }
        }
        // Incomplete trees are only permitted for single-symbol codes (e.g. distance tree).
        if left > 0 && !(total == 1 && max_len == 1) {
            return Err(NsisError::InvalidDeflateStream);
        }

        let mut offsets = [0usize; DEFLATE_MAX_BITS + 1];
        let mut acc = 0usize;
        for bits in 1..=DEFLATE_MAX_BITS {
            offsets[bits] = acc;
            acc += counts[bits] as usize;
        }

        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            let l = len as usize;
            if l > 0 {
                symbols[offsets[l]] = sym as u16;
                offsets[l] += 1;
            }
        }

        Ok(Self {
            counts,
            symbols,
            max_len,
        })
    }

    #[inline]
    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, NsisError> {
        if self.max_len == 0 {
            return Err(NsisError::InvalidDeflateStream);
        }
        let mut code = 0u32;
        let mut first = 0u32;
        let mut index = 0usize;
        for len in 1..=self.max_len {
            code |= reader.read_bit()?;
            let count = u32::from(self.counts[len]);
            if code < first + count {
                return Ok(self.symbols[index + (code - first) as usize]);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(NsisError::InvalidDeflateStream)
    }
}

fn fixed_huffman_trees() -> Result<(HuffmanTree, HuffmanTree), NsisError> {
    let mut litlen = [0u8; 288];
    litlen[0..=143].fill(8);
    litlen[144..=255].fill(9);
    litlen[256..=279].fill(7);
    litlen[280..=287].fill(8);
    let dist = [5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&litlen, false)?,
        HuffmanTree::from_lengths(&dist, false)?,
    ))
}

fn decode_dynamic_trees(reader: &mut BitReader<'_>) -> Result<(HuffmanTree, HuffmanTree), NsisError> {
    let hlit = reader.read_bits(5)? as usize + 257;
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;
    if hlit > 286 || hdist > 32 {
        return Err(NsisError::InvalidDeflateStream);
    }

    let mut cl_lens = [0u8; 19];
    for &idx in &DEFLATE_CL_ORDER[..hclen] {
        cl_lens[idx] = reader.read_bits(3)? as u8;
    }
    let cl_tree = HuffmanTree::from_lengths(&cl_lens, false)?;

    let total_lens = hlit + hdist;
    let mut all_lens = Vec::with_capacity(total_lens);
    while all_lens.len() < total_lens {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => all_lens.push(sym as u8),
            16 => {
                let prev = *all_lens.last().ok_or(NsisError::InvalidDeflateStream)?;
                let repeat = reader.read_bits(2)? as usize + 3;
                if all_lens.len() + repeat > total_lens {
                    return Err(NsisError::InvalidDeflateStream);
                }
                for _ in 0..repeat {
                    all_lens.push(prev);
                }
            }
            17 => {
                let repeat = reader.read_bits(3)? as usize + 3;
                if all_lens.len() + repeat > total_lens {
                    return Err(NsisError::InvalidDeflateStream);
                }
                for _ in 0..repeat {
                    all_lens.push(0);
                }
            }
            18 => {
                let repeat = reader.read_bits(7)? as usize + 11;
                if all_lens.len() + repeat > total_lens {
                    return Err(NsisError::InvalidDeflateStream);
                }
                for _ in 0..repeat {
                    all_lens.push(0);
                }
            }
            _ => return Err(NsisError::InvalidDeflateStream),
        }
    }

    if all_lens[256] == 0 {
        return Err(NsisError::InvalidDeflateStream);
    }
    let litlen_tree = HuffmanTree::from_lengths(&all_lens[..hlit], false)?;
    let dist_tree = HuffmanTree::from_lengths(&all_lens[hlit..], true)?;
    Ok((litlen_tree, dist_tree))
}

fn inflate_huffman_block(
    reader: &mut BitReader<'_>,
    litlen_tree: &HuffmanTree,
    dist_tree: &HuffmanTree,
    out: &mut Vec<u8>,
    max_out: usize,
) -> Result<(), NsisError> {
    loop {
        let sym = litlen_tree.decode(reader)?;
        if sym < 256 {
            if out.len() >= max_out {
                return Err(NsisError::OutputLimitExceeded);
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let len_idx = (sym - 257) as usize;
            if len_idx >= DEFLATE_LEN_BASE.len() {
                return Err(NsisError::InvalidDeflateStream);
            }
            let extra_len = reader.read_bits(u32::from(DEFLATE_LEN_EXTRA[len_idx]))? as usize;
            let length = usize::from(DEFLATE_LEN_BASE[len_idx]) + extra_len;

            let dist_sym = dist_tree.decode(reader)? as usize;
            if dist_sym >= DEFLATE_DIST_BASE.len() {
                return Err(NsisError::InvalidDeflateStream);
            }
            let extra_dist = reader.read_bits(u32::from(DEFLATE_DIST_EXTRA[dist_sym]))? as usize;
            let distance = usize::from(DEFLATE_DIST_BASE[dist_sym]) + extra_dist;

            if distance == 0 || distance > out.len() {
                return Err(NsisError::InvalidDeflateStream);
            }
            if out.len().checked_add(length).is_none_or(|n| n > max_out) {
                return Err(NsisError::OutputLimitExceeded);
            }
            for _ in 0..length {
                let b = out[out.len() - distance];
                out.push(b);
            }
        }
    }
}

pub fn inflate_raw(src: &[u8], max_out: usize) -> Result<Vec<u8>, NsisError> {
    let mut reader = BitReader::new(src);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bit()?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                reader.align_to_byte();
                let hdr = reader.read_aligned_bytes(4)?;
                let len = u16::from_le_bytes([hdr[0], hdr[1]]);
                let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
                if len != !nlen {
                    return Err(NsisError::InvalidDeflateStream);
                }
                let len_usize = usize::from(len);
                if out.len().checked_add(len_usize).is_none_or(|n| n > max_out) {
                    return Err(NsisError::OutputLimitExceeded);
                }
                let block = reader.read_aligned_bytes(len_usize)?;
                out.extend_from_slice(block);
            }
            1 => {
                let (litlen_tree, dist_tree) = fixed_huffman_trees()?;
                inflate_huffman_block(&mut reader, &litlen_tree, &dist_tree, &mut out, max_out)?;
            }
            2 => {
                let (litlen_tree, dist_tree) = decode_dynamic_trees(&mut reader)?;
                inflate_huffman_block(&mut reader, &litlen_tree, &dist_tree, &mut out, max_out)?;
            }
            _ => return Err(NsisError::InvalidDeflateStream),
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

fn inflate_zlib(src: &[u8], max_out: usize) -> Result<Vec<u8>, NsisError> {
    if src.len() < 6 {
        return Err(NsisError::InvalidZlibHeader);
    }
    let cmf = src[0];
    let flg = src[1];
    if (cmf & 0x0F) != 8 || (cmf >> 4) > 7 {
        return Err(NsisError::InvalidZlibHeader);
    }
    if ((u16::from(cmf) << 8) | u16::from(flg)) % 31 != 0 {
        return Err(NsisError::InvalidZlibHeader);
    }
    if (flg & 0x20) != 0 {
        return Err(NsisError::InvalidZlibHeader);
    }
    inflate_raw(&src[2..], max_out)
}

fn inflate_nsis_block(src: &[u8], max_out: usize) -> Result<Vec<u8>, NsisError> {
    match inflate_raw(src, max_out) {
        Ok(data) => Ok(data),
        Err(NsisError::OutputLimitExceeded) => Err(NsisError::OutputLimitExceeded),
        Err(_) => inflate_zlib(src, max_out),
    }
}

// ============================================================================
// NSIS v2/v3 Archive Parser & Extractor
// ============================================================================

enum NsisPayload<'a> {
    Solid {
        stream: Vec<u8>,
        hdr_len: usize,
    },
    Blocks {
        header: Vec<u8>,
        datablocks: &'a [u8],
    },
}

fn common_header_looks_valid(header: &[u8]) -> bool {
    if header.len() < NSIS_COMMON_HEADER_MIN_LEN {
        return false;
    }
    let entries_off = read_u32_le(header, 4 + 2 * 8).unwrap_or(u32::MAX) as usize;
    let entries_num = read_u32_le(header, 4 + 2 * 8 + 4).unwrap_or(u32::MAX) as usize;
    let strings_off = read_u32_le(header, 4 + 3 * 8).unwrap_or(u32::MAX) as usize;
    let entries_bytes = match entries_num.checked_mul(NSIS_ENTRY_LEN) {
        Some(n) => n,
        None => return false,
    };
    entries_off
        .checked_add(entries_bytes)
        .is_some_and(|e| e <= header.len())
        && strings_off <= header.len()
}

fn decode_nsis_payload<'a>(
    payload: &'a [u8],
    hdr_len: usize,
    max_total_bytes: usize,
) -> Result<NsisPayload<'a>, NsisError> {
    if payload.len() < 4 {
        return Err(NsisError::Truncated);
    }

    let first_u32 = read_u32_le(payload, 0)?;

    // 1. Uncompressed header (uncompressed solid OR non-solid with uncompressed header).
    if first_u32 as usize == hdr_len
        && 4usize.checked_add(hdr_len).is_some_and(|e| e <= payload.len())
        && common_header_looks_valid(&payload[4..4 + hdr_len])
    {
        if hdr_len > max_total_bytes {
            return Err(NsisError::OutputLimitExceeded);
        }
        return Ok(NsisPayload::Blocks {
            header: payload[4..4 + hdr_len].to_vec(),
            datablocks: &payload[4 + hdr_len..],
        });
    }

    // 2. Solid LZMA1 (5-byte LZMA properties immediately following FirstHeader, as in SteamSetup.exe).
    if payload.len() >= 10 && payload[0] < 225 && payload[5] == 0 {
        let props = [payload[0], payload[1], payload[2], payload[3], payload[4]];
        match decompress_lzma1_raw(props, &payload[5..], max_total_bytes) {
            Ok(stream) => {
                if stream.len() >= 4 + hdr_len && read_u32_le(&stream, 0)? as usize == hdr_len {
                    return Ok(NsisPayload::Solid { stream, hdr_len });
                }
            }
            Err(NsisError::OutputLimitExceeded) => return Err(NsisError::OutputLimitExceeded),
            Err(_) => {}
        }
    }

    // 3. Solid LZMA1 with 1-byte NSIS filter flag prefix (0x00 = no BCJ filter).
    if payload.len() >= 11 && payload[0] == 0 && payload[1] < 225 && payload[6] == 0 {
        let props = [payload[1], payload[2], payload[3], payload[4], payload[5]];
        match decompress_lzma1_raw(props, &payload[6..], max_total_bytes) {
            Ok(stream) => {
                if stream.len() >= 4 + hdr_len && read_u32_le(&stream, 0)? as usize == hdr_len {
                    return Ok(NsisPayload::Solid { stream, hdr_len });
                }
            }
            Err(NsisError::OutputLimitExceeded) => return Err(NsisError::OutputLimitExceeded),
            Err(_) => {}
        }
    }

    // 4. Non-solid per-block compressed header (bit 31 set on block size).
    if (first_u32 & 0x8000_0000) != 0 {
        let comp_len = (first_u32 & 0x7FFF_FFFF) as usize;
        if comp_len > 0 && 4usize.checked_add(comp_len).is_some_and(|e| e <= payload.len()) {
            if hdr_len > max_total_bytes {
                return Err(NsisError::OutputLimitExceeded);
            }
            match inflate_nsis_block(&payload[4..4 + comp_len], hdr_len) {
                Ok(header) if header.len() == hdr_len && common_header_looks_valid(&header) => {
                    return Ok(NsisPayload::Blocks {
                        header,
                        datablocks: &payload[4 + comp_len..],
                    });
                }
                Err(NsisError::OutputLimitExceeded) => return Err(NsisError::OutputLimitExceeded),
                _ => {}
            }
        }
    }

    // 5. Solid raw DEFLATE / zlib fallback.
    match inflate_nsis_block(payload, max_total_bytes) {
        Ok(stream)
            if stream.len() >= 4 + hdr_len && read_u32_le(&stream, 0)? as usize == hdr_len =>
        {
            return Ok(NsisPayload::Solid { stream, hdr_len });
        }
        Err(NsisError::OutputLimitExceeded) => return Err(NsisError::OutputLimitExceeded),
        _ => {}
    }

    Err(NsisError::InvalidHeader)
}

fn is_nsis_escape_unit(u: u16, is_unicode: bool) -> bool {
    if (1..=4).contains(&u) {
        return true;
    }
    if is_unicode {
        (0xE000..=0xE003).contains(&u)
    } else {
        (0xFC..=0xFF).contains(&u)
    }
}

fn is_steam_bootstrapper_filename(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base.eq_ignore_ascii_case("steam.exe") {
        return true;
    }
    let lower = base.to_ascii_lowercase();
    lower.starts_with("steambootstrapper_") && lower.ends_with(".txt")
}

fn decode_nsis_filename(strings: &[u8], str_idx: u32, is_unicode: bool) -> Option<String> {
    if str_idx == 0 || (str_idx & 0x8000_0000) != 0 {
        return None;
    }

    let mut units = Vec::new();
    if is_unicode {
        let mut off = (str_idx as usize).checked_mul(2)?;
        while off + 1 < strings.len() {
            let u = u16::from_le_bytes([strings[off], strings[off + 1]]);
            if u == 0 {
                break;
            }
            units.push(u);
            off += 2;
        }
    } else {
        let mut off = str_idx as usize;
        while off < strings.len() {
            let b = strings[off];
            if b == 0 {
                break;
            }
            units.push(u16::from(b));
            off += 1;
        }
    }

    if units.is_empty() {
        return None;
    }

    let started_with_escape = is_nsis_escape_unit(units[0], is_unicode);

    // Split on path separators `\` and `/`, tracking whether any prefix segment was an NSIS
    // variable or `$PLUGINSDIR` path.
    let mut raw_segments: Vec<&[u16]> = Vec::new();
    let mut seg_start = 0usize;
    for (i, &u) in units.iter().enumerate() {
        if u == b'\\' as u16 || u == b'/' as u16 {
            raw_segments.push(&units[seg_start..i]);
            seg_start = i + 1;
        }
    }
    raw_segments.push(&units[seg_start..]);

    let mut saw_plugins_dir = false;
    let mut clean_segments: Vec<String> = Vec::new();
    let mut leading_phase = true;

    for seg in raw_segments {
        if seg.is_empty() {
            continue;
        }
        let seg_has_escape = seg.iter().any(|&u| is_nsis_escape_unit(u, is_unicode));
        let seg_str = String::from_utf16_lossy(seg);

        if seg_str.to_ascii_lowercase().contains("$pluginsdir") {
            saw_plugins_dir = true;
            if leading_phase {
                continue;
            } else {
                return None;
            }
        }

        if leading_phase && (seg_has_escape || seg_str.starts_with('$') || seg_str.contains(':')) {
            // Strip NSIS variable or drive-letter prefix segments (e.g. `\x03...\`, `$INSTDIR\`).
            continue;
        }
        leading_phase = false;

        if seg_has_escape
            || seg_str == "."
            || seg_str == ".."
            || seg_str.contains(':')
            || seg_str.chars().any(|c| c.is_control())
        {
            return None;
        }
        clean_segments.push(seg_str);
    }

    if clean_segments.is_empty() {
        return None;
    }
    let clean_path = clean_segments.join("/");

    if saw_plugins_dir {
        return None;
    }
    if started_with_escape && !is_steam_bootstrapper_filename(&clean_path) {
        return None;
    }

    Some(clean_path)
}

pub fn extract_nsis(pe_bytes: &[u8], max_total_bytes: usize) -> Result<NsisArchive, NsisError> {
    let header_offset = find_nsis_header_offset(pe_bytes).ok_or(NsisError::InvalidMagic)?;
    if header_offset + NSIS_FIRST_HEADER_LEN > pe_bytes.len() {
        return Err(NsisError::Truncated);
    }

    let _flags = read_u32_le(pe_bytes, header_offset)?;
    let hdr_len = read_u32_le(pe_bytes, header_offset + 20)? as usize;
    let arc_len = read_u32_le(pe_bytes, header_offset + 24)? as usize;

    if hdr_len < NSIS_COMMON_HEADER_MIN_LEN || arc_len < NSIS_FIRST_HEADER_LEN {
        return Err(NsisError::InvalidHeader);
    }

    let payload_start = header_offset + NSIS_FIRST_HEADER_LEN;
    let payload_end = header_offset
        .checked_add(arc_len)
        .map(|e| e.min(pe_bytes.len()))
        .unwrap_or(pe_bytes.len());
    if payload_start > payload_end {
        return Err(NsisError::Truncated);
    }
    let payload = &pe_bytes[payload_start..payload_end];

    let decoded = decode_nsis_payload(payload, hdr_len, max_total_bytes)?;
    let header_bytes: &[u8] = match &decoded {
        NsisPayload::Solid { stream, hdr_len } => &stream[4..4 + *hdr_len],
        NsisPayload::Blocks { header, .. } => header.as_slice(),
    };

    if header_bytes.len() < NSIS_COMMON_HEADER_MIN_LEN {
        return Err(NsisError::InvalidHeader);
    }

    let _common_flags = read_u32_le(header_bytes, 0)?;
    let mut blocks = [(0u32, 0u32); 8];
    for (i, slot) in blocks.iter_mut().enumerate() {
        let base = 4 + i * 8;
        let off = read_u32_le(header_bytes, base)?;
        let num = read_u32_le(header_bytes, base + 4)?;
        *slot = (off, num);
    }

    let entries_off = blocks[2].0 as usize;
    let entries_num = blocks[2].1 as usize;
    let strings_off = blocks[3].0 as usize;

    let entries_end = entries_num
        .checked_mul(NSIS_ENTRY_LEN)
        .and_then(|n| entries_off.checked_add(n))
        .ok_or(NsisError::InvalidHeader)?;
    if entries_end > header_bytes.len() || strings_off > header_bytes.len() {
        return Err(NsisError::InvalidHeader);
    }

    let strings_end = if blocks[4].0 as usize > strings_off && (blocks[4].0 as usize) <= header_bytes.len() {
        blocks[4].0 as usize
    } else {
        header_bytes.len()
    };
    let strings = &header_bytes[strings_off..strings_end];
    let is_unicode = strings.len() >= 2 && strings[0] == 0 && strings[1] == 0;

    let mut files = Vec::new();
    let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut total_extracted = 0usize;

    for idx in 0..entries_num {
        let off = entries_off + idx * NSIS_ENTRY_LEN;
        let opcode = read_u32_le(header_bytes, off)?;
        if opcode != EW_EXTRACTFILE {
            continue;
        }
        let name_idx = read_u32_le(header_bytes, off + 8)?;
        let data_pos = read_u32_le(header_bytes, off + 12)?;

        let Some(name) = decode_nsis_filename(strings, name_idx, is_unicode) else {
            continue;
        };
        if !seen.insert((name.clone(), data_pos)) {
            continue;
        }

        let remaining = max_total_bytes
            .checked_sub(total_extracted)
            .ok_or(NsisError::OutputLimitExceeded)?;

        let file_data = match &decoded {
            NsisPayload::Solid { stream, hdr_len } => {
                let blob_off = 4usize
                    .checked_add(*hdr_len)
                    .and_then(|v| v.checked_add(data_pos as usize))
                    .ok_or(NsisError::Truncated)?;
                let blob_len = read_u32_le(stream, blob_off)? as usize;
                if blob_len > remaining {
                    return Err(NsisError::OutputLimitExceeded);
                }
                let start = blob_off.checked_add(4).ok_or(NsisError::Truncated)?;
                let end = start.checked_add(blob_len).ok_or(NsisError::Truncated)?;
                stream.get(start..end).ok_or(NsisError::Truncated)?.to_vec()
            }
            NsisPayload::Blocks { datablocks, .. } => {
                let blob_off = data_pos as usize;
                let len_field = read_u32_le(datablocks, blob_off)?;
                let is_compressed = (len_field & 0x8000_0000) != 0;
                let raw_len = (len_field & 0x7FFF_FFFF) as usize;
                let start = blob_off.checked_add(4).ok_or(NsisError::Truncated)?;
                let end = start.checked_add(raw_len).ok_or(NsisError::Truncated)?;
                let raw = datablocks.get(start..end).ok_or(NsisError::Truncated)?;
                if is_compressed {
                    inflate_nsis_block(raw, remaining)?
                } else {
                    if raw.len() > remaining {
                        return Err(NsisError::OutputLimitExceeded);
                    }
                    raw.to_vec()
                }
            }
        };

        total_extracted = total_extracted
            .checked_add(file_data.len())
            .ok_or(NsisError::OutputLimitExceeded)?;
        files.push(ExtractedFile {
            name,
            data: file_data,
        });
    }

    let mut has_steam_exe = false;
    let mut has_bootstrapper_txt = false;
    for f in &files {
        let base = f.name.rsplit('/').next().unwrap_or(&f.name);
        if base.eq_ignore_ascii_case("steam.exe") {
            has_steam_exe = true;
        } else {
            let lower = base.to_ascii_lowercase();
            if lower.starts_with("steambootstrapper_") && lower.ends_with(".txt") {
                has_bootstrapper_txt = true;
            }
        }
    }

    Ok(NsisArchive {
        files,
        is_steam_bootstrapper: has_steam_exe && has_bootstrapper_txt,
    })
}

// ============================================================================
// Valve KeyValues VDF Client Manifest Parser (`steam_client_win64`)
// ============================================================================

#[derive(Debug)]
enum VdfValue {
    Str(String),
    Obj(Vec<(String, VdfValue)>),
}

struct VdfLexer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum VdfToken {
    LBrace,
    RBrace,
    Text(String),
}

impl<'a> VdfLexer<'a> {
    fn new(text: &'a str) -> Self {
        let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
        Self {
            bytes: stripped.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'/'
            {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn next_token(&mut self) -> Result<Option<VdfToken>, NsisError> {
        self.skip_ws_and_comments();
        if self.pos >= self.bytes.len() {
            return Ok(None);
        }
        match self.bytes[self.pos] {
            b'{' => {
                self.pos += 1;
                Ok(Some(VdfToken::LBrace))
            }
            b'}' => {
                self.pos += 1;
                Ok(Some(VdfToken::RBrace))
            }
            b'"' => {
                self.pos += 1;
                let mut out = String::new();
                while self.pos < self.bytes.len() {
                    let b = self.bytes[self.pos];
                    self.pos += 1;
                    if b == b'"' {
                        return Ok(Some(VdfToken::Text(out)));
                    }
                    if b == b'\\' {
                        if self.pos >= self.bytes.len() {
                            return Err(NsisError::InvalidManifest);
                        }
                        let esc = self.bytes[self.pos];
                        self.pos += 1;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'n' => out.push('\n'),
                            b't' => out.push('\t'),
                            b'r' => out.push('\r'),
                            other => {
                                out.push('\\');
                                out.push(other as char);
                            }
                        }
                    } else if b.is_ascii() {
                        out.push(b as char);
                    } else {
                        // Preserve multi-byte UTF-8 sequence starting at self.pos - 1.
                        let start = self.pos - 1;
                        while self.pos < self.bytes.len()
                            && (self.bytes[self.pos] & 0xC0) == 0x80
                        {
                            self.pos += 1;
                        }
                        let s = core::str::from_utf8(&self.bytes[start..self.pos])
                            .map_err(|_| NsisError::InvalidManifest)?;
                        out.push_str(s);
                    }
                }
                Err(NsisError::InvalidManifest)
            }
            _ => {
                let start = self.pos;
                while self.pos < self.bytes.len() {
                    let b = self.bytes[self.pos];
                    if b.is_ascii_whitespace() || b == b'{' || b == b'}' || b == b'"' {
                        break;
                    }
                    self.pos += 1;
                }
                let s = core::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| NsisError::InvalidManifest)?;
                Ok(Some(VdfToken::Text(s.to_string())))
            }
        }
    }
}

fn parse_vdf_entries(
    lexer: &mut VdfLexer<'_>,
    expect_closing_brace: bool,
    depth: usize,
) -> Result<Vec<(String, VdfValue)>, NsisError> {
    if depth > 32 {
        return Err(NsisError::InvalidManifest);
    }
    let mut entries = Vec::new();
    loop {
        match lexer.next_token()? {
            None => {
                if expect_closing_brace {
                    return Err(NsisError::InvalidManifest);
                }
                return Ok(entries);
            }
            Some(VdfToken::RBrace) => {
                if expect_closing_brace {
                    return Ok(entries);
                }
                return Err(NsisError::InvalidManifest);
            }
            Some(VdfToken::LBrace) => return Err(NsisError::InvalidManifest),
            Some(VdfToken::Text(key)) => match lexer.next_token()? {
                Some(VdfToken::LBrace) => {
                    let children = parse_vdf_entries(lexer, true, depth + 1)?;
                    entries.push((key, VdfValue::Obj(children)));
                }
                Some(VdfToken::Text(val)) => {
                    entries.push((key, VdfValue::Str(val)));
                }
                _ => return Err(NsisError::InvalidManifest),
            },
        }
    }
}

pub fn parse_steam_manifest(text: &str) -> Result<SteamManifest, NsisError> {
    let mut lexer = VdfLexer::new(text);
    let top = parse_vdf_entries(&mut lexer, false, 0)?;
    if top.is_empty() {
        return Err(NsisError::InvalidManifest);
    }

    // Valve's live `steam_client_win64` manifest has `"win64" { ... }` followed
    // by trailing signature blocks (`"kvsign2"`, `"kvsignatures"`). Select the
    // platform root object when present, otherwise fall back to flat top entries.
    let root_entries: &[(String, VdfValue)] = top
        .iter()
        .find_map(|(k, v)| match v {
            VdfValue::Obj(children) if k.eq_ignore_ascii_case("win64") => Some(children.as_slice()),
            _ => None,
        })
        .or_else(|| {
            if top.len() == 1 {
                match &top[0].1 {
                    VdfValue::Obj(children) => Some(children.as_slice()),
                    VdfValue::Str(_) => None,
                }
            } else {
                top.iter().find_map(|(k, v)| match v {
                    VdfValue::Obj(children)
                        if !k.to_ascii_lowercase().starts_with("kvsign")
                            && children
                                .iter()
                                .any(|(ck, _)| ck.eq_ignore_ascii_case("version")) =>
                    {
                        Some(children.as_slice())
                    }
                    _ => None,
                })
            }
        })
        .unwrap_or(top.as_slice());

    let mut version = String::new();
    let mut raw_packages = Vec::new();

    for (key, val) in root_entries {
        match val {
            VdfValue::Str(s) => {
                if key.eq_ignore_ascii_case("version") {
                    version = s.clone();
                }
            }
            VdfValue::Obj(fields) => {
                let mut file: Option<String> = None;
                let mut size: Option<u64> = None;
                let mut sha2: Option<String> = None;

                for (fkey, fval) in fields {
                    if let VdfValue::Str(s) = fval {
                        if fkey.eq_ignore_ascii_case("file") {
                            file = Some(s.clone());
                        } else if fkey.eq_ignore_ascii_case("size") {
                            let parsed = s
                                .parse::<u64>()
                                .map_err(|_| NsisError::InvalidManifest)?;
                            size = Some(parsed);
                        } else if fkey.eq_ignore_ascii_case("sha2") {
                            sha2 = Some(s.clone());
                        }
                    }
                }

                if let (Some(file), Some(size), Some(sha256_hex)) = (file, size, sha2) {
                    if !file.is_empty() && !sha256_hex.is_empty() {
                        raw_packages.push(SteamPackage {
                            key: key.clone(),
                            file,
                            size,
                            sha256_hex,
                        });
                    }
                }
            }
        }
    }

    if version.is_empty() && raw_packages.is_empty() {
        return Err(NsisError::InvalidManifest);
    }

    let has_steam_win64 = raw_packages
        .iter()
        .any(|p| p.key.eq_ignore_ascii_case("steam_win64"));

    let packages = raw_packages
        .into_iter()
        .filter(|p| {
            if has_steam_win64 && p.key.to_ascii_lowercase().ends_with("_steamchina") {
                return false;
            }
            true
        })
        .collect();

    Ok(SteamManifest { version, packages })
}

// ============================================================================
// Pure-Rust ZIP Extractor (STORE=0 + DEFLATE=8 RFC 1951 + CRC-32)
// ============================================================================

fn validate_zip_path(name: &str) -> Result<bool, NsisError> {
    if name.is_empty() || name.starts_with('/') || name.contains('\\') || name.contains('\0') {
        return Err(NsisError::InvalidPath);
    }
    let is_dir = name.ends_with('/');
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    if trimmed.is_empty() {
        return Err(NsisError::InvalidPath);
    }
    for comp in trimmed.split('/') {
        if comp.is_empty() || comp == "." || comp == ".." || comp.contains(':') {
            return Err(NsisError::InvalidPath);
        }
    }
    Ok(is_dir)
}

fn find_zip_eocd(zip_bytes: &[u8]) -> Result<usize, NsisError> {
    if zip_bytes.len() < 22 {
        return Err(NsisError::InvalidZip);
    }
    let max_back = zip_bytes.len().saturating_sub(22 + 65535);
    let mut pos = zip_bytes.len() - 22;
    loop {
        if read_u32_le(zip_bytes, pos)? == ZIP_EOCD_SIG {
            let comment_len = read_u16_le(zip_bytes, pos + 20)? as usize;
            if pos + 22 + comment_len == zip_bytes.len() {
                return Ok(pos);
            }
        }
        if pos == max_back {
            break;
        }
        pos -= 1;
    }
    Err(NsisError::InvalidZip)
}

pub fn extract_zip(
    zip_bytes: &[u8],
    max_total_bytes: usize,
) -> Result<Vec<ExtractedFile>, NsisError> {
    let eocd_pos = find_zip_eocd(zip_bytes)?;
    let disk_num = read_u16_le(zip_bytes, eocd_pos + 4)?;
    let cd_start_disk = read_u16_le(zip_bytes, eocd_pos + 6)?;
    let entries_on_disk = read_u16_le(zip_bytes, eocd_pos + 8)?;
    let total_entries = read_u16_le(zip_bytes, eocd_pos + 10)?;
    let cd_size = read_u32_le(zip_bytes, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(zip_bytes, eocd_pos + 16)? as usize;

    if disk_num != 0 || cd_start_disk != 0 || entries_on_disk != total_entries {
        return Err(NsisError::InvalidZip);
    }
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or(NsisError::InvalidZip)?;
    if cd_end > eocd_pos {
        return Err(NsisError::InvalidZip);
    }

    let mut files = Vec::new();
    let mut total_extracted = 0usize;
    let mut pos = cd_offset;

    for _ in 0..total_entries {
        if pos + 46 > cd_end || read_u32_le(zip_bytes, pos)? != ZIP_CD_SIG {
            return Err(NsisError::InvalidZip);
        }
        let flags = read_u16_le(zip_bytes, pos + 8)?;
        if (flags & 1) != 0 {
            return Err(NsisError::InvalidZip);
        }
        let method = read_u16_le(zip_bytes, pos + 10)?;
        let expected_crc = read_u32_le(zip_bytes, pos + 16)?;
        let comp_size = read_u32_le(zip_bytes, pos + 20)? as usize;
        let uncomp_size = read_u32_le(zip_bytes, pos + 24)? as usize;
        let name_len = read_u16_le(zip_bytes, pos + 28)? as usize;
        let extra_len = read_u16_le(zip_bytes, pos + 30)? as usize;
        let comment_len = read_u16_le(zip_bytes, pos + 32)? as usize;
        let local_offset = read_u32_le(zip_bytes, pos + 42)? as usize;

        let name_start = pos + 46;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or(NsisError::InvalidZip)?;
        let next_pos = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or(NsisError::InvalidZip)?;
        if next_pos > cd_end {
            return Err(NsisError::InvalidZip);
        }

        let name_str =
            core::str::from_utf8(&zip_bytes[name_start..name_end]).map_err(|_| NsisError::InvalidPath)?;
        let is_dir = validate_zip_path(name_str)?;

        pos = next_pos;

        if is_dir {
            if uncomp_size != 0 {
                return Err(NsisError::InvalidZip);
            }
            continue;
        }

        if local_offset + 30 > zip_bytes.len() || read_u32_le(zip_bytes, local_offset)? != ZIP_LOCAL_SIG {
            return Err(NsisError::InvalidZip);
        }
        let local_name_len = read_u16_le(zip_bytes, local_offset + 26)? as usize;
        let local_extra_len = read_u16_le(zip_bytes, local_offset + 28)? as usize;
        let data_start = local_offset
            .checked_add(30)
            .and_then(|v| v.checked_add(local_name_len))
            .and_then(|v| v.checked_add(local_extra_len))
            .ok_or(NsisError::InvalidZip)?;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or(NsisError::InvalidZip)?;
        let comp_slice = zip_bytes
            .get(data_start..data_end)
            .ok_or(NsisError::InvalidZip)?;

        let remaining = max_total_bytes
            .checked_sub(total_extracted)
            .ok_or(NsisError::OutputLimitExceeded)?;
        if uncomp_size > remaining {
            return Err(NsisError::OutputLimitExceeded);
        }

        let data = match method {
            0 => {
                if comp_size != uncomp_size {
                    return Err(NsisError::InvalidZip);
                }
                comp_slice.to_vec()
            }
            8 => {
                let inflated = inflate_raw(comp_slice, remaining)?;
                if inflated.len() != uncomp_size {
                    return Err(NsisError::InvalidZip);
                }
                inflated
            }
            other => return Err(NsisError::UnsupportedCompression(other)),
        };

        let actual_crc = crc32(&data);
        if actual_crc != expected_crc {
            return Err(NsisError::CrcMismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        total_extracted = total_extracted
            .checked_add(data.len())
            .ok_or(NsisError::OutputLimitExceeded)?;
        files.push(ExtractedFile {
            name: name_str.to_string(),
            data,
        });
    }

    Ok(files)
}
