//! CSS layout admission for the qualified Meteor Lake GuC 70.53.0 blob.
//! Hardware reference: Intel MIT intel_uc_fw_abi.h, Linux 7.3.1.
//! This parser grants no DMA authority and does not authenticate a signature.
//! The boot loader must authenticate the pinned file digest; GuC hardware
//! authentication must succeed separately before submission is enabled.
#![forbid(unsafe_code)]

use core::ops::Range;

pub const CSS_BYTES: usize = 128;
pub const VERSION: u32 = 0x0046_3500;
pub const SUBMISSION_VERSION: u32 = 0x0001_1a00;
pub const PTL_VERSION: u32 = 0x0046_5300;
pub const PTL_SUBMISSION_VERSION: u32 = 0x0001_2e00;

/// The ordinary kernel build authenticates these exact inputs and retains their
/// Intel redistribution license beside them. GPU selection never changes bytes.
#[cfg(not(test))]
pub fn pinned() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"),"/mtl-guc-70.53.0.bin"))
}

#[cfg(not(test))]
pub fn pinned_ptl() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"),"/ptl-guc-70.83.0.bin"))
}

#[cfg(not(test))]
pub fn pinned_xe3lpd_dmc() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"),"/xe3lpd-dmc-2.36.bin"))
}

#[cfg(not(test))]
pub fn pinned_for_device(pci_id: u16) -> &'static [u8] {
    if pci_id == 0xb080 {
        pinned_ptl()
    } else {
        pinned()
    }
}

pub fn version_label(pci_id: u16) -> &'static str {
    if pci_id == 0xb080 {
        "70.83.0"
    } else {
        "70.53.0"
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Truncated, Header, Version, Size }

#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    /// CSS plus microcode, the range transferred by the firmware DMA loader.
    pub upload: Range<usize>,
    pub signature: Range<usize>,
    pub private_bytes: u32,
}

/// Accept both the required prefix (CSS, uCode, RSA) and a complete CSS image
/// with optional modulus/exponent. Reject partial optional fields and trailing
/// bytes. All arithmetic is checked before producing a slice range.
pub fn inspect(bytes: &[u8]) -> Result<Image, Error> {
    if bytes.len() < CSS_BYTES { return Err(Error::Truncated); }
    let word = |index: usize| u32::from_le_bytes(bytes[index*4..index*4+4].try_into().unwrap());
    if word(0) != 6 || word(2) != 0x10000 || word(4) != 0x8086 {
        return Err(Error::Header);
    }
    let valid_version = (word(16) == VERSION && word(17) == SUBMISSION_VERSION)
        || (word(16) == PTL_VERSION && word(17) == PTL_SUBMISSION_VERSION);
    if !valid_version { return Err(Error::Version); }
    // This firmware uses a 3072-bit signature. Do not silently accept another
    // authentication protocol just because its ranges fit the file.
    if word(7) != 96 || word(8) != 96 || word(9) != 1 { return Err(Error::Header); }
    let header_words = 32u32.checked_add(word(7)).and_then(|n| n.checked_add(word(8)))
        .and_then(|n| n.checked_add(word(9))).ok_or(Error::Size)?;
    if word(1) != header_words { return Err(Error::Header); }
    let code_words = word(6).checked_sub(header_words).filter(|n| *n != 0).ok_or(Error::Size)?;
    let upload = code_words.checked_mul(4).and_then(|n| n.checked_add(CSS_BYTES as u32)).ok_or(Error::Size)?;
    let required = upload.checked_add(word(7)*4).ok_or(Error::Size)? as usize;
    let full = word(6).checked_mul(4).ok_or(Error::Size)? as usize;
    if bytes.len() < required { return Err(Error::Truncated); }
    if bytes.len() != required && bytes.len() != full { return Err(Error::Size); }
    Ok(Image { upload: 0..upload as usize, signature: upload as usize..required,
        private_bytes: word(30) })
}
