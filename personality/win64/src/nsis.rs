#![forbid(unsafe_code)]

use crate::derpl_ffi::nsis_installer::{
    Entry, Span, WnsResult, wns_classify, wns_close, wns_crc32, wns_decode, wns_entry,
    wns_manifest, wns_nsis, wns_read, wns_zip,
};
use alloc::{string::String, vec::Vec};
use core::fmt;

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
                write!(
                    f,
                    "CRC-32 mismatch: expected {expected:#010x}, actual {actual:#010x}"
                )
            }
            Self::OutputLimitExceeded => {
                f.write_str("decompressed output exceeds configured limit")
            }
            Self::UnsupportedCompression(m) => write!(f, "unsupported compression method {m}"),
            Self::InvalidPath => f.write_str("invalid archive path"),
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

const FILE: u32 = 1;
const VERSION: u32 = 11;
const PACKAGE: u32 = 12;

/// Owns the entry table and byte spans returned by a successful WNS call.
pub struct Session(WnsResult);

impl Drop for Session {
    fn drop(&mut self) {
        wns_close(self.0.handle);
    }
}

impl Session {
    pub fn open(result: WnsResult) -> Result<Self, NsisError> {
        use NsisError::*;
        Err(match result.error {
            0 if result.handle != 0 => return Ok(Self(result)),
            1 => Truncated,
            3 => InvalidMagic,
            4 => InvalidLzmaProperties,
            5 => LzmaCorrupt,
            6 => InvalidDeflateStream,
            7 => InvalidZlibHeader,
            8 => CrcMismatch {
                expected: result.expected,
                actual: result.actual,
            },
            9 | 14 => OutputLimitExceeded,
            10 => UnsupportedCompression(result.actual as u16),
            11 => InvalidPath,
            12 => InvalidManifest,
            13 => InvalidZip,
            _ => InvalidHeader,
        })
    }

    pub fn entries(&self) -> impl ExactSizeIterator<Item = Entry> + '_ {
        (0..self.0.count).map(|index| wns_entry(self.0.handle, index))
    }

    pub fn read(&self, span: Span) -> Result<Vec<u8>, NsisError> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(span.size)
            .map_err(|_| NsisError::OutputLimitExceeded)?;
        bytes.resize(span.size, 0);
        if wns_read(self.0.handle, span.begin, &mut bytes) != 0 {
            return Err(NsisError::Truncated);
        }
        Ok(bytes)
    }

    pub fn text(&self, span: Span) -> Result<String, NsisError> {
        String::from_utf8(self.read(span)?).map_err(|_| NsisError::InvalidPath)
    }

    fn files(&self) -> Result<Vec<ExtractedFile>, NsisError> {
        self.entries()
            .map(|entry| {
                if entry.kind != FILE {
                    return Err(NsisError::InvalidHeader);
                }
                Ok(ExtractedFile {
                    name: self.text(entry.name)?,
                    data: self.read(entry.data)?,
                })
            })
            .collect()
    }
}

pub fn classify_executable(bytes: &[u8]) -> ExecutableKind {
    let image = wns_classify(bytes);
    match image.kind {
        1 => ExecutableKind::Pe64,
        2 => ExecutableKind::Pe32Nsis {
            header_offset: image.offset,
        },
        3 => ExecutableKind::Pe32Other,
        _ => ExecutableKind::Unknown,
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    wns_crc32(data)
}

fn decode(codec: u32, src: &[u8], max_out: usize) -> Result<Vec<u8>, NsisError> {
    let session = Session::open(wns_decode(codec, src, max_out))?;
    let entry = session.entries().next().ok_or(NsisError::InvalidHeader)?;
    session.read(entry.data)
}

pub fn decompress_lzma1_raw(
    props: [u8; 5],
    src: &[u8],
    max_out: usize,
) -> Result<Vec<u8>, NsisError> {
    decode(3, &[props.as_slice(), src].concat(), max_out)
}

pub fn inflate_raw(src: &[u8], max_out: usize) -> Result<Vec<u8>, NsisError> {
    decode(1, src, max_out)
}

pub fn extract_nsis(pe_bytes: &[u8], max_total_bytes: usize) -> Result<NsisArchive, NsisError> {
    let session = Session::open(wns_nsis(pe_bytes, max_total_bytes, 0))?;
    Ok(NsisArchive {
        files: session.files()?,
        is_steam_bootstrapper: session.0.steam != 0,
    })
}

pub fn extract_zip(
    zip_bytes: &[u8],
    max_total_bytes: usize,
) -> Result<Vec<ExtractedFile>, NsisError> {
    Session::open(wns_zip(zip_bytes, max_total_bytes))?.files()
}

pub fn parse_steam_manifest(text: &str) -> Result<SteamManifest, NsisError> {
    let session = Session::open(wns_manifest(text.as_bytes(), 0))?;
    let mut entries = session.entries();
    let version = entries
        .next()
        .filter(|e| e.kind == VERSION)
        .ok_or(NsisError::InvalidManifest)?;
    let mut packages = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.kind != PACKAGE {
            return Err(NsisError::InvalidManifest);
        }
        packages.push(SteamPackage {
            key: session.text(entry.name)?,
            file: session.text(entry.data)?,
            size: entry.value,
            sha256_hex: session.text(entry.extra)?,
        });
    }
    Ok(SteamManifest {
        version: session.text(version.data)?,
        packages,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_return_releases_only_the_failed_session() {
        let first = wns_manifest(b"version 1", 0);
        let second = Session::open(wns_manifest(b"version 2", 0)).unwrap();
        let read = || {
            let session = Session::open(first)?;
            session.read(Span {
                begin: usize::MAX,
                size: 1,
            })
        };
        assert_eq!(read(), Err(NsisError::Truncated));
        assert_eq!(wns_entry(first.handle, 0).kind, 0);
        assert_eq!(
            second.text(second.entries().next().unwrap().data).unwrap(),
            "2"
        );
    }
}
