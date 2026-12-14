//! Pure-Rust Win64 GDI32 2D Surface, Software Blitter, and Handle Manager.
//!
//! Provides `#![no_std]` + `alloc` Win64 GDI32/USER32 ABI structures, DIB pixel
//! format conversion (32/24/16/8/4/1 bpp, bottom-up & top-down, `BI_RGB` &
//! `BI_BITFIELDS`), overlap-safe `BitBlt`, nearest-neighbor `StretchBlt` /
//! `StretchDIBits`, `FillRect`, and a complete GDI handle manager (`HDC`,
//! `HBITMAP`, `HBRUSH`, `HPEN`, stock objects, and per-window BGRA32 surfaces).
#![forbid(unsafe_code)]
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

extern crate alloc;
mod region;
mod transfer;
pub use region::Region;
pub use transfer::Transfer;

use alloc::{collections::BTreeMap, vec, vec::Vec};
use core::mem::{offset_of, size_of};

// ---------------------------------------------------------------------------
// Raster Operation (ROP) codes
// ---------------------------------------------------------------------------

pub const SRCCOPY: u32 = 0x00CC_0020;
pub const SRCPAINT: u32 = 0x00EE_0086;
pub const SRCAND: u32 = 0x0088_00C6;
pub const SRCINVERT: u32 = 0x0066_0046;
pub const NOTSRCCOPY: u32 = 0x0033_0008;
pub const DSTINVERT: u32 = 0x0055_0009;
pub const PATCOPY: u32 = 0x00F0_0021;
pub const PATINVERT: u32 = 0x005A_0049;
pub const BLACKNESS: u32 = 0x0000_0042;
pub const WHITENESS: u32 = 0x00FF_0062;

// ---------------------------------------------------------------------------
// DIB & Bitmap compression constants
// ---------------------------------------------------------------------------

pub const DIB_RGB_COLORS: u32 = 0;
pub const DIB_PAL_COLORS: u32 = 1;

pub const BI_RGB: u32 = 0;
pub const BI_RLE8: u32 = 1;
pub const BI_RLE4: u32 = 2;
pub const BI_BITFIELDS: u32 = 3;

// ---------------------------------------------------------------------------
// GDI Object types (GetObjectType / GetCurrentObject)
// ---------------------------------------------------------------------------

pub const OBJ_PEN: u32 = 1;
pub const OBJ_BRUSH: u32 = 2;
pub const OBJ_DC: u32 = 3;
pub const OBJ_METADC: u32 = 4;
pub const OBJ_PAL: u32 = 5;
pub const OBJ_FONT: u32 = 6;
pub const OBJ_BITMAP: u32 = 7;
pub const OBJ_REGION: u32 = 8;
pub const OBJ_METAFILE: u32 = 9;
pub const OBJ_MEMDC: u32 = 10;

// ---------------------------------------------------------------------------
// Stock object indices (GetStockObject)
// ---------------------------------------------------------------------------

pub const WHITE_BRUSH: i32 = 0;
pub const LTGRAY_BRUSH: i32 = 1;
pub const GRAY_BRUSH: i32 = 2;
pub const DKGRAY_BRUSH: i32 = 3;
pub const BLACK_BRUSH: i32 = 4;
pub const NULL_BRUSH: i32 = 5;
pub const HOLLOW_BRUSH: i32 = 5;
pub const WHITE_PEN: i32 = 6;
pub const BLACK_PEN: i32 = 7;
pub const NULL_PEN: i32 = 8;
pub const OEM_FIXED_FONT: i32 = 10;
pub const ANSI_FIXED_FONT: i32 = 11;
pub const ANSI_VAR_FONT: i32 = 12;
pub const SYSTEM_FONT: i32 = 13;
pub const DEVICE_DEFAULT_FONT: i32 = 14;
pub const DEFAULT_PALETTE: i32 = 15;
pub const SYSTEM_FIXED_FONT: i32 = 16;
pub const DEFAULT_GUI_FONT: i32 = 17;
pub const DC_BRUSH: i32 = 18;
pub const DC_PEN: i32 = 19;

// ---------------------------------------------------------------------------
// Brush / Pen styles, BkMode, DeviceCaps, and error sentinels
// ---------------------------------------------------------------------------

pub const BS_SOLID: u32 = 0;
pub const BS_NULL: u32 = 1;
pub const BS_HOLLOW: u32 = 1;

pub const PS_SOLID: i32 = 0;
pub const PS_NULL: i32 = 5;

pub const TRANSPARENT: i32 = 1;
pub const OPAQUE: i32 = 2;

pub const CLR_INVALID: u32 = 0xFFFF_FFFF;
pub const HGDI_ERROR: u64 = 0xFFFF_FFFF_FFFF_FFFF;
pub const WM_PAINT: u32 = 0x000F;

// GetDeviceCaps indices
pub const DRIVERVERSION: i32 = 0;
pub const TECHNOLOGY: i32 = 2;
pub const DT_RASDISPLAY: i32 = 1;
pub const HORZSIZE: i32 = 4;
pub const VERTSIZE: i32 = 6;
pub const HORZRES: i32 = 8;
pub const VERTRES: i32 = 10;
pub const BITSPIXEL: i32 = 12;
pub const PLANES: i32 = 14;
pub const NUMCOLORS: i32 = 24;
pub const RASTERCAPS: i32 = 38;
pub const ASPECTX: i32 = 40;
pub const ASPECTY: i32 = 42;
pub const ASPECTXY: i32 = 44;
pub const LOGPIXELSX: i32 = 88;
pub const LOGPIXELSY: i32 = 90;
pub const SIZEPALETTE: i32 = 104;
pub const COLORRES: i32 = 108;
pub const VREFRESH: i32 = 116;
pub const DESKTOPVERTRES: i32 = 117;
pub const DESKTOPHORZRES: i32 = 118;

/// Conservative upper limits to prevent OOM panics on malformed guest inputs.
pub const MAX_SURFACE_DIM: u32 = 16_384;
pub const MAX_SURFACE_PIXELS: usize = 64 * 1024 * 1024;

// Handle namespace ranges (all non-zero, mutually disjoint).
const STOCK_HANDLE_BASE: u64 = 0x4900_0000;
const STOCK_DEFAULT_BITMAP: u64 = 0x4900_0020;
const FIRST_DC_HANDLE: u64 = 0x4910_0001;
const FIRST_BITMAP_HANDLE: u64 = 0x4920_0001;
const FIRST_BRUSH_HANDLE: u64 = 0x4930_0001;
const FIRST_PEN_HANDLE: u64 = 0x4940_0001;

// ---------------------------------------------------------------------------
// Win64 GDI32 / USER32 ABI Structures
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BITMAPINFOHEADER {
    pub biSize: u32,
    pub biWidth: i32,
    pub biHeight: i32,
    pub biPlanes: u16,
    pub biBitCount: u16,
    pub biCompression: u32,
    pub biSizeImage: u32,
    pub biXPelsPerMeter: i32,
    pub biYPelsPerMeter: i32,
    pub biClrUsed: u32,
    pub biClrImportant: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RGBQUAD {
    pub rgbBlue: u8,
    pub rgbGreen: u8,
    pub rgbRed: u8,
    pub rgbReserved: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BITMAP {
    pub bmType: i32,
    pub bmWidth: i32,
    pub bmHeight: i32,
    pub bmWidthBytes: i32,
    pub bmPlanes: u16,
    pub bmBitsPixel: u16,
    pub _pad: u32,
    pub bmBits: u64,
}

pub use crate::window::WinRect as RECT;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PAINTSTRUCT {
    pub hdc: u64,
    pub fErase: i32,
    pub rcPaint: RECT,
    pub fRestore: i32,
    pub fIncUpdate: i32,
    pub rgbReserved: [u8; 32],
    pub _pad: u32,
}

impl Default for PAINTSTRUCT {
    fn default() -> Self {
        Self {
            hdc: 0,
            fErase: 0,
            rcPaint: RECT::default(),
            fRestore: 0,
            fIncUpdate: 0,
            rgbReserved: [0; 32],
            _pad: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LOGBRUSH {
    pub lbStyle: u32,
    pub lbColor: u32,
    pub lbHatch: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LOGPEN {
    pub lopnStyle: u32,
    pub lopnWidth: POINT,
    pub lopnColor: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LOGFONT<T> {
    pub lfHeight: i32,
    pub lfWidth: i32,
    pub lfEscapement: i32,
    pub lfOrientation: i32,
    pub lfWeight: i32,
    pub lfItalic: u8,
    pub lfUnderline: u8,
    pub lfStrikeOut: u8,
    pub lfCharSet: u8,
    pub lfOutPrecision: u8,
    pub lfClipPrecision: u8,
    pub lfQuality: u8,
    pub lfPitchAndFamily: u8,
    pub lfFaceName: [T; 32],
}

pub type LOGFONTA = LOGFONT<u8>;
pub type LOGFONTW = LOGFONT<u16>;
const _: () = assert!(size_of::<LOGFONTA>() == 60);
const _: () = assert!(size_of::<LOGFONTW>() == 92);

impl LOGFONTW {
    pub fn ansi(&self) -> LOGFONTA {
        // Match the runtime's UTF-8 ANSI string decoder. Reserve the final NUL.
        let mut name = [0; 32];
        let mut len = 0;
        for unit in char::decode_utf16(self.lfFaceName.iter().copied().take_while(|&c| c != 0)) {
            let ch = unit.unwrap_or(char::REPLACEMENT_CHARACTER);
            if len + ch.len_utf8() >= name.len() {
                break;
            }
            len += ch.encode_utf8(&mut name[len..]).len();
        }
        LOGFONTA {
            lfHeight: self.lfHeight,
            lfWidth: self.lfWidth,
            lfEscapement: self.lfEscapement,
            lfOrientation: self.lfOrientation,
            lfWeight: self.lfWeight,
            lfItalic: self.lfItalic,
            lfUnderline: self.lfUnderline,
            lfStrikeOut: self.lfStrikeOut,
            lfCharSet: self.lfCharSet,
            lfOutPrecision: self.lfOutPrecision,
            lfClipPrecision: self.lfClipPrecision,
            lfQuality: self.lfQuality,
            lfPitchAndFamily: self.lfPitchAndFamily,
            lfFaceName: name,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FontInfo {
    pub height: i32,
    pub px: u16,
    pub weight: i32,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
    pub charset: u8,
    pub face_name: [u16; 32],
}

impl FontInfo {
    pub fn new(height: i32, face: &str) -> Self {
        // Positive cell heights include internal leading. Negative heights specify em size.
        let px = match height {
            0 => 13,
            1.. => height.saturating_mul(100).saturating_add(58) / 116,
            _ => height.saturating_abs(),
        };
        let mut face_name = [0; 32];
        let mut len = 0;
        for ch in face.chars() {
            if ch == '\0' || len + ch.len_utf16() >= face_name.len() {
                break;
            }
            len += ch.encode_utf16(&mut face_name[len..]).len();
        }
        Self {
            height,
            px: u16::try_from(px).unwrap_or(0),
            weight: 400,
            face_name,
            ..Self::default()
        }
    }

    fn logfont(&self) -> LOGFONTW {
        LOGFONTW {
            lfHeight: self.height,
            lfWeight: self.weight,
            lfItalic: self.italic.into(),
            lfUnderline: self.underline.into(),
            lfStrikeOut: self.strikeout.into(),
            lfCharSet: self.charset,
            lfFaceName: self.face_name,
            ..LOGFONTW::default()
        }
    }
}

/// Return the logical text anchor and advance the current position only for TA_UPDATECP.
pub fn text_anchor(align: u32, pos: &mut (i32, i32), xy: (i32, i32), width: i32) -> (i32, i32) {
    if align & 1 == 0 {
        return xy;
    }
    let anchor = *pos;
    pos.0 = match align & 6 {
        2 => anchor.0.saturating_sub(width), // TA_RIGHT
        6 => anchor.0,                       // TA_CENTER
        _ => anchor.0.saturating_add(width), // TA_LEFT
    };
    anchor
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DIBSECTION {
    pub dsBm: BITMAP,
    pub dsBmih: BITMAPINFOHEADER,
    pub dsBitfields: [u32; 3],
    pub _pad0: u32,
    pub dshSection: u64,
    pub dsOffset: u32,
    pub _pad1: u32,
}

// Compile-time Win64 ABI size & layout assertions.
const _: () = assert!(size_of::<BITMAPINFOHEADER>() == 40);
const _: () = assert!(size_of::<RGBQUAD>() == 4);
const _: () = assert!(size_of::<BITMAP>() == 32);
const _: () = assert!(offset_of!(BITMAP, bmBits) == 24);
const _: () = assert!(size_of::<RECT>() == 16);
const _: () = assert!(size_of::<PAINTSTRUCT>() == 72);
const _: () = assert!(offset_of!(PAINTSTRUCT, rcPaint) == 12);
const _: () = assert!(size_of::<LOGBRUSH>() == 16);
const _: () = assert!(offset_of!(LOGBRUSH, lbHatch) == 8);
const _: () = assert!(size_of::<LOGPEN>() == 16);
const _: () = assert!(size_of::<DIBSECTION>() == 104);

// ---------------------------------------------------------------------------
// Color & DIB Row Conversion Helpers
// ---------------------------------------------------------------------------

/// Converts a Win32 BGR `COLORREF` (`0x00BBGGRR`) to opaque BGRA32 (`0xAARRGGBB`,
/// little-endian bytes `[B, G, R, 0xFF]`).
#[inline]
pub const fn colorref_to_bgra32(colorref: u32) -> u32 {
    let r = colorref & 0xFF;
    let g = (colorref >> 8) & 0xFF;
    let b = (colorref >> 16) & 0xFF;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Converts an opaque BGRA32 pixel (`0xAARRGGBB`) to a Win32 BGR `COLORREF` (`0x00BBGGRR`).
#[inline]
pub const fn bgra32_to_colorref(bgra: u32) -> u32 {
    let b = bgra & 0xFF;
    let g = (bgra >> 8) & 0xFF;
    let r = (bgra >> 16) & 0xFF;
    (b << 16) | (g << 8) | r
}

/// Computes the 4-byte-aligned Win32 DIB scanline stride in bytes.
#[inline]
pub const fn dib_row_stride(width: u32, bpp: u16) -> Option<usize> {
    if bpp == 0 {
        return None;
    }
    let Some(bits) = (width as u64).checked_mul(bpp as u64) else {
        return None;
    };
    let Some(padded) = bits.checked_add(31) else {
        return None;
    };
    let dwords = padded / 32;
    let Some(bytes) = dwords.checked_mul(4) else {
        return None;
    };
    if bytes > usize::MAX as u64 {
        None
    } else {
        Some(bytes as usize)
    }
}

/// Default RGB masks for `BI_RGB` 16bpp (RGB555) and 32bpp (BGRX8888).
#[inline]
pub const fn default_bitfields_for_bpp(bpp: u16) -> [u32; 3] {
    match bpp {
        16 => [0x7C00, 0x03E0, 0x001F],
        32 => [0x00FF_0000, 0x0000_FF00, 0x0000_00FF],
        _ => [0, 0, 0],
    }
}

#[inline]
fn extract_masked_channel(px: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let raw = (px & mask) >> shift;
    if max_val == 255 {
        return raw;
    }
    ((u64::from(raw) * 255 + u64::from(max_val) / 2) / u64::from(max_val)) as u32
}

#[inline]
fn encode_masked_channel(val8: u32, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let scaled = ((u64::from(val8) * u64::from(max_val) + 127) / 255) as u32;
    (scaled << shift) & mask
}

/// Converts a single DIB scanline into canonical opaque BGRA32 (`0xFFRRGGBB`).
///
/// Supports:
/// - `bpp = 32` (`BI_RGB` BGRA/BGRX or `BI_BITFIELDS` with `bitfields`)
/// - `bpp = 24` (BGR24)
/// - `bpp = 16` (`BI_RGB` RGB555 or `BI_BITFIELDS` e.g. RGB565)
/// - `bpp = 8` (palette-indexed via `palette`)
/// - `bpp = 4` / `bpp = 1` (palette-indexed nibble/bit-packed)
///
/// Bounds-checked and panic-free: any truncated source bytes produce opaque black.
pub fn convert_dib_row_to_bgra32(
    src_row: &[u8],
    dst_row: &mut [u32],
    bpp: u16,
    compression: u32,
    bitfields: [u32; 3],
    palette: &[RGBQUAD],
) -> bool {
    let masks = if compression == BI_BITFIELDS
        && (bitfields[0] != 0 || bitfields[1] != 0 || bitfields[2] != 0)
    {
        bitfields
    } else {
        default_bitfields_for_bpp(bpp)
    };

    match bpp {
        32 => {
            let use_masks = compression == BI_BITFIELDS
                && (bitfields[0] != 0 || bitfields[1] != 0 || bitfields[2] != 0);
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let off = x.saturating_mul(4);
                let Some(chunk) = src_row.get(off..off + 4) else {
                    *dst = 0xFF00_0000;
                    continue;
                };
                if use_masks {
                    let px = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    let r = extract_masked_channel(px, masks[0]);
                    let g = extract_masked_channel(px, masks[1]);
                    let b = extract_masked_channel(px, masks[2]);
                    *dst = 0xFF00_0000 | (r << 16) | (g << 8) | b;
                } else {
                    let b = u32::from(chunk[0]);
                    let g = u32::from(chunk[1]);
                    let r = u32::from(chunk[2]);
                    *dst = 0xFF00_0000 | (r << 16) | (g << 8) | b;
                }
            }
            true
        }
        24 => {
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let off = x.saturating_mul(3);
                let Some(chunk) = src_row.get(off..off + 3) else {
                    *dst = 0xFF00_0000;
                    continue;
                };
                let b = u32::from(chunk[0]);
                let g = u32::from(chunk[1]);
                let r = u32::from(chunk[2]);
                *dst = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
            true
        }
        16 => {
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let off = x.saturating_mul(2);
                let Some(chunk) = src_row.get(off..off + 2) else {
                    *dst = 0xFF00_0000;
                    continue;
                };
                let px = u32::from(u16::from_le_bytes([chunk[0], chunk[1]]));
                let r = extract_masked_channel(px, masks[0]);
                let g = extract_masked_channel(px, masks[1]);
                let b = extract_masked_channel(px, masks[2]);
                *dst = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
            true
        }
        8 => {
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let idx = src_row.get(x).copied().unwrap_or(0) as usize;
                *dst = palette_entry_to_bgra32(palette, idx);
            }
            true
        }
        4 => {
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let byte = src_row.get(x / 2).copied().unwrap_or(0);
                let idx = if x & 1 == 0 {
                    (byte >> 4) as usize
                } else {
                    (byte & 0x0F) as usize
                };
                *dst = palette_entry_to_bgra32(palette, idx);
            }
            true
        }
        1 => {
            for (x, dst) in dst_row.iter_mut().enumerate() {
                let byte = src_row.get(x / 8).copied().unwrap_or(0);
                let idx = usize::from((byte >> (7 - (x & 7))) & 1);
                *dst = if palette.is_empty() {
                    if idx == 0 { 0xFF00_0000 } else { 0xFFFF_FFFF }
                } else {
                    palette_entry_to_bgra32(palette, idx)
                };
            }
            true
        }
        _ => false,
    }
}

/// Converts a single canonical BGRA32 scanline back into a DIB scanline.
///
/// Supports `bpp = 32`, `24`, `16` (`BI_RGB` RGB555 or `BI_BITFIELDS`), and `8`
/// (nearest palette match or luma fallback when `palette` is empty).
pub fn convert_bgra32_row_to_dib(
    src_row: &[u32],
    dst_row: &mut [u8],
    bpp: u16,
    compression: u32,
    bitfields: [u32; 3],
    palette: &[RGBQUAD],
) -> bool {
    let masks = if compression == BI_BITFIELDS
        && (bitfields[0] != 0 || bitfields[1] != 0 || bitfields[2] != 0)
    {
        bitfields
    } else {
        default_bitfields_for_bpp(bpp)
    };

    match bpp {
        32 => {
            let use_masks = compression == BI_BITFIELDS
                && (bitfields[0] != 0 || bitfields[1] != 0 || bitfields[2] != 0);
            for (x, &px) in src_row.iter().enumerate() {
                let off = x.saturating_mul(4);
                let Some(chunk) = dst_row.get_mut(off..off + 4) else {
                    break;
                };
                let r = (px >> 16) & 0xFF;
                let g = (px >> 8) & 0xFF;
                let b = px & 0xFF;
                if use_masks {
                    let v = encode_masked_channel(r, masks[0])
                        | encode_masked_channel(g, masks[1])
                        | encode_masked_channel(b, masks[2]);
                    chunk.copy_from_slice(&v.to_le_bytes());
                } else {
                    chunk[0] = b as u8;
                    chunk[1] = g as u8;
                    chunk[2] = r as u8;
                    chunk[3] = ((px >> 24) & 0xFF) as u8;
                }
            }
            true
        }
        24 => {
            for (x, &px) in src_row.iter().enumerate() {
                let off = x.saturating_mul(3);
                let Some(chunk) = dst_row.get_mut(off..off + 3) else {
                    break;
                };
                chunk[0] = (px & 0xFF) as u8;
                chunk[1] = ((px >> 8) & 0xFF) as u8;
                chunk[2] = ((px >> 16) & 0xFF) as u8;
            }
            true
        }
        16 => {
            for (x, &px) in src_row.iter().enumerate() {
                let off = x.saturating_mul(2);
                let Some(chunk) = dst_row.get_mut(off..off + 2) else {
                    break;
                };
                let r = (px >> 16) & 0xFF;
                let g = (px >> 8) & 0xFF;
                let b = px & 0xFF;
                let v = (encode_masked_channel(r, masks[0])
                    | encode_masked_channel(g, masks[1])
                    | encode_masked_channel(b, masks[2])) as u16;
                chunk.copy_from_slice(&v.to_le_bytes());
            }
            true
        }
        1 => {
            dst_row.fill(0);
            for (x, &px) in src_row.iter().enumerate() {
                let Some(byte) = dst_row.get_mut(x / 8) else { return false };
                let luma = ((px >> 16) & 255) * 77 + ((px >> 8) & 255) * 150 + (px & 255) * 29;
                if luma >= 128 * 256 { *byte |= 0x80 >> (x % 8); }
            }
            true
        }
        8 => {
            for (x, &px) in src_row.iter().enumerate() {
                let Some(slot) = dst_row.get_mut(x) else {
                    break;
                };
                let r = ((px >> 16) & 0xFF) as i32;
                let g = ((px >> 8) & 0xFF) as i32;
                let b = (px & 0xFF) as i32;
                if palette.is_empty() {
                    *slot = ((r * 77 + g * 150 + b * 29) >> 8) as u8;
                } else {
                    let mut best_idx = 0u8;
                    let mut best_dist = i32::MAX;
                    for (i, q) in palette.iter().enumerate().take(256) {
                        let dr = r - i32::from(q.rgbRed);
                        let dg = g - i32::from(q.rgbGreen);
                        let db = b - i32::from(q.rgbBlue);
                        let dist = dr * dr + dg * dg + db * db;
                        if dist < best_dist {
                            best_dist = dist;
                            best_idx = i as u8;
                            if dist == 0 {
                                break;
                            }
                        }
                    }
                    *slot = best_idx;
                }
            }
            true
        }
        _ => false,
    }
}

#[inline]
fn palette_entry_to_bgra32(palette: &[RGBQUAD], idx: usize) -> u32 {
    if let Some(q) = palette.get(idx) {
        0xFF00_0000
            | (u32::from(q.rgbRed) << 16)
            | (u32::from(q.rgbGreen) << 8)
            | u32::from(q.rgbBlue)
    } else {
        0xFF00_0000
    }
}

// ---------------------------------------------------------------------------
// GdiSurface
// ---------------------------------------------------------------------------

fn decode_bgra_row(src: &[u8], dst: &mut [u32]) {
    for (pixel, bytes) in dst.iter_mut().zip(src.chunks_exact(4)) {
        *pixel = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
}

/// External guest memory metadata for a `CreateDIBSection` surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DibSectionMeta {
    pub bits_ptr: u64,
    pub byte_len: usize,
    pub stride: usize,
    pub bpp: u16,
    pub compression: u32,
    pub bitfields: [u32; 3],
    pub palette: Vec<RGBQUAD>,
    pub top_down: bool,
}

/// Owned top-down BGRA32 2D pixel surface with optional external `CreateDIBSection` backing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdiSurface {
    pub width: u32,
    pub height: u32,
    /// Records the external DIB orientation (`true` = top-down, `false` = bottom-up).
    /// Internal `pixels` storage is always canonical top-down (`y = 0` at top).
    pub top_down: bool,
    pub pixels: Vec<u32>,
    /// Optional guest-visible pixel buffer pointer allocated for `CreateDIBSection`.
    pub dib_bits_ptr: Option<u64>,
    /// Format metadata for syncing `pixels` <-> external `dib_bits_ptr` buffer.
    pub dib_meta: Option<DibSectionMeta>,
}

impl GdiSurface {
    /// Creates a zero-initialized opaque-black surface if dimensions are within limits.
    pub fn new(width: u32, height: u32, top_down: bool) -> Option<Self> {
        let count = validate_surface_dims(width, height)?;
        Some(Self {
            width,
            height,
            top_down,
            pixels: vec![0xFF00_0000; count],
            dib_bits_ptr: None,
            dib_meta: None,
        })
    }

    /// Creates a surface backed by an external `CreateDIBSection` guest buffer.
    pub fn new_dib_section(
        width: u32,
        height: u32,
        meta: DibSectionMeta,
    ) -> Option<Self> {
        let count = validate_surface_dims(width, height)?;
        let bits_ptr = meta.bits_ptr;
        let top_down = meta.top_down;
        Some(Self {
            width,
            height,
            top_down,
            pixels: vec![0xFF00_0000; count],
            dib_bits_ptr: Some(bits_ptr),
            dib_meta: Some(meta),
        })
    }

    /// Resizes the surface while preserving overlapping top-left pixel contents.
    pub fn resize_preserve(&mut self, new_width: u32, new_height: u32) -> bool {
        if self.width == new_width && self.height == new_height {
            return true;
        }
        let Some(new_count) = validate_surface_dims(new_width, new_height) else {
            return false;
        };
        let mut next = vec![0xFF00_0000; new_count];
        let copy_w = (self.width.min(new_width)) as usize;
        let copy_h = (self.height.min(new_height)) as usize;
        let old_w = self.width as usize;
        let dst_w = new_width as usize;
        for y in 0..copy_h {
            let src_start = y * old_w;
            let dst_start = y * dst_w;
            next[dst_start..dst_start + copy_w]
                .copy_from_slice(&self.pixels[src_start..src_start + copy_w]);
        }
        self.width = new_width;
        self.height = new_height;
        self.pixels = next;
        true
    }

    #[inline]
    pub fn get_pixel(&self, x: i32, y: i32) -> Option<u32> {
        if x < 0 || y < 0 {
            return None;
        }
        let (ux, uy) = (x as u32, y as u32);
        if ux >= self.width || uy >= self.height {
            return None;
        }
        let idx = (uy as usize).checked_mul(self.width as usize)?.checked_add(ux as usize)?;
        self.pixels.get(idx).copied()
    }

    #[inline]
    pub fn set_pixel(&mut self, x: i32, y: i32, bgra: u32) -> bool {
        if x < 0 || y < 0 {
            return false;
        }
        let (ux, uy) = (x as u32, y as u32);
        if ux >= self.width || uy >= self.height {
            return false;
        }
        let Some(idx) = (uy as usize)
            .checked_mul(self.width as usize)
            .and_then(|row| row.checked_add(ux as usize))
        else {
            return false;
        };
        if let Some(slot) = self.pixels.get_mut(idx) {
            *slot = bgra | 0xFF00_0000;
            true
        } else {
            false
        }
    }

    /// Updates internal canonical top-down BGRA32 pixels from raw DIB section bytes.
    pub fn sync_from_dib_bytes(&mut self, raw: &[u8]) -> bool {
        let Some(meta) = self.dib_meta.as_ref() else {
            return false;
        };
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || meta.stride == 0 {
            return false;
        }
        for y in 0..h {
            let mem_row = if meta.top_down { y } else { h - 1 - y };
            let Some(row_off) = mem_row.checked_mul(meta.stride) else {
                return false;
            };
            let Some(src_row) = raw.get(row_off..row_off.saturating_add(meta.stride)) else {
                continue;
            };
            let dst_off = y * w;
            let dst_row = &mut self.pixels[dst_off..dst_off + w];
            // The fourth byte belongs to the guest, including untouched pixels
            // in a premultiplied AlphaBlend source.
            if meta.bpp == 32 && meta.compression == BI_RGB {
                decode_bgra_row(src_row, dst_row);
                continue;
            }
            convert_dib_row_to_bgra32(
                src_row,
                dst_row,
                meta.bpp,
                meta.compression,
                meta.bitfields,
                &meta.palette,
            );
        }
        true
    }

    /// Encodes internal canonical top-down BGRA32 pixels into raw DIB section bytes.
    pub fn sync_to_dib_bytes(&self, out: &mut [u8]) -> bool {
        let Some(meta) = self.dib_meta.as_ref() else {
            return false;
        };
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || meta.stride == 0 {
            return false;
        }
        for y in 0..h {
            let mem_row = if meta.top_down { y } else { h - 1 - y };
            let Some(row_off) = mem_row.checked_mul(meta.stride) else {
                return false;
            };
            let Some(dst_row) = out.get_mut(row_off..row_off.saturating_add(meta.stride)) else {
                continue;
            };
            let src_off = y * w;
            let src_row = &self.pixels[src_off..src_off + w];
            convert_bgra32_row_to_dib(
                src_row,
                dst_row,
                meta.bpp,
                meta.compression,
                meta.bitfields,
                &meta.palette,
            );
        }
        true
    }
}

#[inline]
pub fn validate_surface_dims(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_SURFACE_DIM || height > MAX_SURFACE_DIM {
        return None;
    }
    let count = (width as usize).checked_mul(height as usize)?;
    if count > MAX_SURFACE_PIXELS {
        return None;
    }
    Some(count)
}

// ---------------------------------------------------------------------------
// 2D Software Blitter Functions (100% safe, bounds-checked, zero panics)
// ---------------------------------------------------------------------------

#[inline]
fn rop_needs_source(rop: u32) -> bool {
    !matches!(rop, BLACKNESS | WHITENESS | PATCOPY | DSTINVERT | PATINVERT)
}

#[inline]
fn apply_rop(rop: u32, dst_px: u32, src_px: u32, pat_px: u32) -> u32 {
    let rgb = match rop {
        SRCCOPY => src_px,
        BLACKNESS => 0x0000_0000,
        WHITENESS => 0x00FF_FFFF,
        PATCOPY => pat_px,
        PATINVERT => dst_px ^ pat_px,
        DSTINVERT => !dst_px,
        NOTSRCCOPY => !src_px,
        SRCINVERT => dst_px ^ src_px,
        SRCAND => dst_px & src_px,
        SRCPAINT => dst_px | src_px,
        _ => src_px,
    };
    0xFF00_0000 | (rgb & 0x00FF_FFFF)
}

/// Fills `rect` on `dst` using a Win32 BGR `COLORREF` converted to opaque BGRA32.
///
/// Follows Win32 half-open rectangle semantics `[left, right) x [top, bottom)`.
pub fn fill_rect(dst: &mut GdiSurface, rect: RECT, colorref: u32) -> bool {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return true;
    }
    let dst_w = i64::from(dst.width);
    let dst_h = i64::from(dst.height);
    let x0 = i64::from(rect.left).max(0).min(dst_w);
    let y0 = i64::from(rect.top).max(0).min(dst_h);
    let x1 = i64::from(rect.right).max(0).min(dst_w);
    let y1 = i64::from(rect.bottom).max(0).min(dst_h);
    if x0 >= x1 || y0 >= y1 {
        return true;
    }
    let fill_px = colorref_to_bgra32(colorref);
    let stride = dst.width as usize;
    let ux0 = x0 as usize;
    let ux1 = x1 as usize;
    for y in (y0 as usize)..(y1 as usize) {
        let row_start = y * stride;
        dst.pixels[row_start + ux0..row_start + ux1].fill(fill_px);
    }
    true
}

pub fn fill_clipped(dst:&mut GdiSurface, area:RECT, color:u32, clip:Option<&Region>)->bool {
    match clip {
        None => fill_rect(dst,area,color),
        Some(region) => region.rectangles().iter().filter_map(|r| r.intersect(area))
            .all(|piece| fill_rect(dst,piece,color)),
    }
}

/// `BitBlt` between two distinct surfaces (or pattern-only ROPs when `src` is `None`).
///
/// Clips both source and destination rects safely without arithmetic overflow.
pub fn blit_rect(
    dst: &mut GdiSurface,
    dst_x: i32,
    dst_y: i32,
    width: i32,
    height: i32,
    src: Option<&GdiSurface>,
    src_x: i32,
    src_y: i32,
    rop: u32,
    pat_colorref: u32,
) -> bool {
    if width <= 0 || height <= 0 {
        return true;
    }
    let pat_px = colorref_to_bgra32(pat_colorref);
    let dst_w = i64::from(dst.width);
    let dst_h = i64::from(dst.height);
    let dx0 = i64::from(dst_x);
    let dy0 = i64::from(dst_y);
    let w64 = i64::from(width);
    let h64 = i64::from(height);

    if !rop_needs_source(rop) {
        let ox0 = 0i64.max(-dx0);
        let oy0 = 0i64.max(-dy0);
        let ox1 = w64.min(dst_w - dx0);
        let oy1 = h64.min(dst_h - dy0);
        if ox0 >= ox1 || oy0 >= oy1 {
            return true;
        }
        let ux = (dx0 + ox0) as usize;
        let uy = (dy0 + oy0) as usize;
        let cw = (ox1 - ox0) as usize;
        let ch = (oy1 - oy0) as usize;
        let d_stride = dst.width as usize;
        match rop {
            BLACKNESS | WHITENESS | PATCOPY => {
                let fill_px = apply_rop(rop, 0, 0, pat_px);
                for row in 0..ch {
                    let off = (uy + row) * d_stride + ux;
                    dst.pixels[off..off + cw].fill(fill_px);
                }
            }
            _ => {
                for row in 0..ch {
                    let off = (uy + row) * d_stride + ux;
                    for px in &mut dst.pixels[off..off + cw] {
                        *px = apply_rop(rop, *px, 0, pat_px);
                    }
                }
            }
        }
        return true;
    }

    let Some(src) = src else {
        return false;
    };
    let src_w = i64::from(src.width);
    let src_h = i64::from(src.height);
    let sx0 = i64::from(src_x);
    let sy0 = i64::from(src_y);

    let ox0 = 0i64.max(-dx0).max(-sx0);
    let oy0 = 0i64.max(-dy0).max(-sy0);
    let ox1 = w64.min(dst_w - dx0).min(src_w - sx0);
    let oy1 = h64.min(dst_h - dy0).min(src_h - sy0);
    if ox0 >= ox1 || oy0 >= oy1 {
        return true;
    }

    let ux = (dx0 + ox0) as usize;
    let uy = (dy0 + oy0) as usize;
    let usx = (sx0 + ox0) as usize;
    let usy = (sy0 + oy0) as usize;
    let cw = (ox1 - ox0) as usize;
    let ch = (oy1 - oy0) as usize;
    let d_stride = dst.width as usize;
    let s_stride = src.width as usize;

    if rop == SRCCOPY {
        for row in 0..ch {
            let d_off = (uy + row) * d_stride + ux;
            let s_off = (usy + row) * s_stride + usx;
            dst.pixels[d_off..d_off + cw].copy_from_slice(&src.pixels[s_off..s_off + cw]);
        }
    } else {
        for row in 0..ch {
            let d_off = (uy + row) * d_stride + ux;
            let s_off = (usy + row) * s_stride + usx;
            for col in 0..cw {
                let d = dst.pixels[d_off + col];
                let s = src.pixels[s_off + col];
                dst.pixels[d_off + col] = apply_rop(rop, d, s, pat_px);
            }
        }
    }
    true
}

/// Overlap-safe `BitBlt` where source and destination are the same `GdiSurface`.
///
/// Chooses top-to-bottom vs bottom-to-top row order and left-to-right vs
/// right-to-left column order so overlapping copies behave identically to `memmove`.
pub fn blit_rect_self(
    surface: &mut GdiSurface,
    dst_x: i32,
    dst_y: i32,
    width: i32,
    height: i32,
    src_x: i32,
    src_y: i32,
    rop: u32,
    pat_colorref: u32,
) -> bool {
    if width <= 0 || height <= 0 {
        return true;
    }
    if !rop_needs_source(rop) {
        return blit_rect(
            surface,
            dst_x,
            dst_y,
            width,
            height,
            None,
            0,
            0,
            rop,
            pat_colorref,
        );
    }
    let pat_px = colorref_to_bgra32(pat_colorref);
    let surf_w = i64::from(surface.width);
    let surf_h = i64::from(surface.height);
    let dx0 = i64::from(dst_x);
    let dy0 = i64::from(dst_y);
    let sx0 = i64::from(src_x);
    let sy0 = i64::from(src_y);
    let w64 = i64::from(width);
    let h64 = i64::from(height);

    let ox0 = 0i64.max(-dx0).max(-sx0);
    let oy0 = 0i64.max(-dy0).max(-sy0);
    let ox1 = w64.min(surf_w - dx0).min(surf_w - sx0);
    let oy1 = h64.min(surf_h - dy0).min(surf_h - sy0);
    if ox0 >= ox1 || oy0 >= oy1 {
        return true;
    }

    let ux = (dx0 + ox0) as usize;
    let uy = (dy0 + oy0) as usize;
    let usx = (sx0 + ox0) as usize;
    let usy = (sy0 + oy0) as usize;
    let cw = (ox1 - ox0) as usize;
    let ch = (oy1 - oy0) as usize;
    let stride = surface.width as usize;

    let rev_rows = uy > usy;
    let rev_cols = uy == usy && ux > usx;

    for step_y in 0..ch {
        let row = if rev_rows { ch - 1 - step_y } else { step_y };
        let d_row = (uy + row) * stride + ux;
        let s_row = (usy + row) * stride + usx;
        if rop == SRCCOPY {
            surface.pixels.copy_within(s_row..s_row + cw, d_row);
        } else if rev_cols {
            for col in (0..cw).rev() {
                let s = surface.pixels[s_row + col];
                let d = surface.pixels[d_row + col];
                surface.pixels[d_row + col] = apply_rop(rop, d, s, pat_px);
            }
        } else {
            for col in 0..cw {
                let s = surface.pixels[s_row + col];
                let d = surface.pixels[d_row + col];
                surface.pixels[d_row + col] = apply_rop(rop, d, s, pat_px);
            }
        }
    }
    true
}

/// Nearest-neighbor `StretchBlt` between surfaces with clipping and optional flip.
///
/// Negative `dst_w`/`dst_h` or `src_w`/`src_h` mirror the corresponding axis.
/// Setting `flip_y = true` additionally flips vertically (useful for bottom-up sources).
#[allow(clippy::too_many_arguments)]
pub fn stretch_blit_rect(
    dst: &mut GdiSurface,
    dst_x: i32,
    dst_y: i32,
    dst_w: i32,
    dst_h: i32,
    src: Option<&GdiSurface>,
    src_x: i32,
    src_y: i32,
    src_w: i32,
    src_h: i32,
    rop: u32,
    pat_colorref: u32,
    flip_y: bool,
) -> bool {
    if dst_w == 0 || dst_h == 0 {
        return true;
    }

    let (norm_dx, abs_dw, mirror_x_dst) = normalize_extent(dst_x, dst_w);
    let (norm_dy, abs_dh, mirror_y_dst) = normalize_extent(dst_y, dst_h);

    if !rop_needs_source(rop) {
        return blit_rect(
            dst,
            norm_dx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            norm_dy.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            abs_dw.min(i64::from(i32::MAX)) as i32,
            abs_dh.min(i64::from(i32::MAX)) as i32,
            None,
            0,
            0,
            rop,
            pat_colorref,
        );
    }

    if src_w == 0 || src_h == 0 {
        return true;
    }
    let Some(src) = src else {
        return false;
    };

    let (norm_sx, abs_sw, mirror_x_src) = normalize_extent(src_x, src_w);
    let (norm_sy, abs_sh, mirror_y_src) = normalize_extent(src_y, src_h);
    let flip_x = mirror_x_dst ^ mirror_x_src;
    let flip_v = mirror_y_dst ^ mirror_y_src ^ flip_y;

    let pat_px = colorref_to_bgra32(pat_colorref);
    let dst_surf_w = i64::from(dst.width);
    let dst_surf_h = i64::from(dst.height);
    let src_surf_w = i64::from(src.width);
    let src_surf_h = i64::from(src.height);

    let y_start = 0i64.max(-norm_dy);
    let y_end = abs_dh.min(dst_surf_h - norm_dy);
    let x_start = 0i64.max(-norm_dx);
    let x_end = abs_dw.min(dst_surf_w - norm_dx);
    if x_start >= x_end || y_start >= y_end {
        return true;
    }

    let d_stride = dst.width as usize;
    let s_stride = src.width as usize;

    for dy in y_start..y_end {
        let mapped_y = (dy * abs_sh) / abs_dh;
        let sy_rel = if flip_v {
            abs_sh - 1 - mapped_y
        } else {
            mapped_y
        };
        let sy = norm_sy + sy_rel;
        if sy < 0 || sy >= src_surf_h {
            continue;
        }
        let d_row = ((norm_dy + dy) as usize) * d_stride;
        let s_row = (sy as usize) * s_stride;
        for dx in x_start..x_end {
            let mapped_x = (dx * abs_sw) / abs_dw;
            let sx_rel = if flip_x {
                abs_sw - 1 - mapped_x
            } else {
                mapped_x
            };
            let sx = norm_sx + sx_rel;
            if sx < 0 || sx >= src_surf_w {
                continue;
            }
            let s_px = src.pixels[s_row + sx as usize];
            let d_idx = d_row + (norm_dx + dx) as usize;
            dst.pixels[d_idx] = if rop == SRCCOPY {
                s_px
            } else {
                apply_rop(rop, dst.pixels[d_idx], s_px, pat_px)
            };
        }
    }
    true
}

/// Nearest-neighbor `StretchDIBits` directly from raw DIB scanline bytes into `dst`.
///
/// Correctly handles bottom-up (`hdr.biHeight > 0`) vs top-down (`hdr.biHeight < 0`)
/// DIBs, `bpp` in `{32, 24, 16, 8, 4, 1}`, `BI_RGB`/`BI_BITFIELDS`, palette lookup,
/// scaling, negative mirror extents, clipping, and ROPs.
///
/// Returns the number of destination scanlines written (matching Win32 `StretchDIBits`).
#[allow(clippy::too_many_arguments)]
pub fn stretch_dibits_to_surface(
    dst: &mut GdiSurface,
    dst_x: i32,
    dst_y: i32,
    dst_w: i32,
    dst_h: i32,
    src_x: i32,
    src_y: i32,
    src_w: i32,
    src_h: i32,
    dib_bytes: &[u8],
    hdr: &BITMAPINFOHEADER,
    bitfields: [u32; 3],
    palette: &[RGBQUAD],
    rop: u32,
    pat_colorref: u32,
) -> i32 {
    if dst_w == 0 || dst_h == 0 {
        return 0;
    }
    if !rop_needs_source(rop) {
        let (norm_dx, abs_dw, _) = normalize_extent(dst_x, dst_w);
        let (norm_dy, abs_dh, _) = normalize_extent(dst_y, dst_h);
        let _ = blit_rect(
            dst,
            norm_dx.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            norm_dy.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            abs_dw.min(i64::from(i32::MAX)) as i32,
            abs_dh.min(i64::from(i32::MAX)) as i32,
            None,
            0,
            0,
            rop,
            pat_colorref,
        );
        return abs_dh.min(i64::from(i32::MAX)) as i32;
    }

    if src_w == 0 || src_h == 0 || hdr.biWidth <= 0 || hdr.biHeight == 0 {
        return 0;
    }
    let dib_w = hdr.biWidth as u32;
    let dib_h = hdr.biHeight.unsigned_abs();
    let top_down = hdr.biHeight < 0;
    if validate_surface_dims(dib_w, dib_h).is_none() {
        return 0;
    }
    let Some(stride) = dib_row_stride(dib_w, hdr.biBitCount) else {
        return 0;
    };

    let (norm_dx, abs_dw, mirror_x_dst) = normalize_extent(dst_x, dst_w);
    let (norm_dy, abs_dh, mirror_y_dst) = normalize_extent(dst_y, dst_h);
    let (norm_sx, abs_sw, mirror_x_src) = normalize_extent(src_x, src_w);
    let (norm_sy, abs_sh, mirror_y_src) = normalize_extent(src_y, src_h);
    let flip_x = mirror_x_dst ^ mirror_x_src;
    let flip_y = mirror_y_dst ^ mirror_y_src;

    let dst_surf_w = i64::from(dst.width);
    let dst_surf_h = i64::from(dst.height);
    let dib_w64 = i64::from(dib_w);
    let dib_h64 = i64::from(dib_h);

    let y_start = 0i64.max(-norm_dy);
    let y_end = abs_dh.min(dst_surf_h - norm_dy);
    let x_start = 0i64.max(-norm_dx);
    let x_end = abs_dw.min(dst_surf_w - norm_dx);
    if x_start >= x_end || y_start >= y_end {
        return 0;
    }

    let pat_px = colorref_to_bgra32(pat_colorref);
    let d_stride = dst.width as usize;
    let mut row_bgra = vec![0xFF00_0000u32; dib_w as usize];
    let mut cached_mem_row: Option<usize> = None;
    let mut lines_copied: i32 = 0;

    for dy in y_start..y_end {
        let mapped_y = (dy * abs_sh) / abs_dh;
        let vis_y = if flip_y {
            abs_sh - 1 - mapped_y
        } else {
            mapped_y
        };
        // In Win32 StretchDIBits:
        // - Top-down DIB (biHeight < 0): memory row 0 is top; src_y is from top.
        // - Bottom-up DIB (biHeight > 0): memory row 0 is bottom; src_y is from bottom,
        //   so top of the source sub-rect is memory row (norm_sy + abs_sh - 1).
        let mem_row_i64 = if top_down {
            norm_sy + vis_y
        } else {
            norm_sy + (abs_sh - 1 - vis_y)
        };
        if mem_row_i64 < 0 || mem_row_i64 >= dib_h64 {
            continue;
        }
        let mem_row = mem_row_i64 as usize;
        if cached_mem_row != Some(mem_row) {
            let Some(byte_off) = mem_row.checked_mul(stride) else {
                continue;
            };
            let Some(raw_row) = dib_bytes.get(byte_off..byte_off.saturating_add(stride)) else {
                continue;
            };
            if !convert_dib_row_to_bgra32(
                raw_row,
                &mut row_bgra,
                hdr.biBitCount,
                hdr.biCompression,
                bitfields,
                palette,
            ) {
                return 0;
            }
            cached_mem_row = Some(mem_row);
        }

        let d_row = ((norm_dy + dy) as usize) * d_stride;
        for dx in x_start..x_end {
            let mapped_x = (dx * abs_sw) / abs_dw;
            let sx_rel = if flip_x {
                abs_sw - 1 - mapped_x
            } else {
                mapped_x
            };
            let sx = norm_sx + sx_rel;
            if sx < 0 || sx >= dib_w64 {
                continue;
            }
            let s_px = row_bgra[sx as usize];
            let d_idx = d_row + (norm_dx + dx) as usize;
            dst.pixels[d_idx] = if rop == SRCCOPY {
                s_px
            } else {
                apply_rop(rop, dst.pixels[d_idx], s_px, pat_px)
            };
        }
        lines_copied = lines_copied.saturating_add(1);
    }
    lines_copied
}

/// Transfers `c_lines` scanlines starting at `start_scan` from raw DIB bytes into `dst`.
///
/// Implements the core transfer for both `SetDIBitsToDevice` and `SetDIBits`.
#[allow(clippy::too_many_arguments)]
pub fn set_dibits_to_surface(
    dst: &mut GdiSurface,
    dst_x: i32,
    dst_y: i32,
    width: u32,
    height: u32,
    src_x: i32,
    src_y: i32,
    start_scan: u32,
    c_lines: u32,
    dib_bytes: &[u8],
    hdr: &BITMAPINFOHEADER,
    bitfields: [u32; 3],
    palette: &[RGBQUAD],
) -> i32 {
    if width == 0 || height == 0 || c_lines == 0 || hdr.biWidth <= 0 || hdr.biHeight == 0 {
        return 0;
    }
    let dib_w = hdr.biWidth as u32;
    let dib_h = hdr.biHeight.unsigned_abs();
    let top_down = hdr.biHeight < 0;
    if validate_surface_dims(dib_w, dib_h).is_none() {
        return 0;
    }
    let Some(stride) = dib_row_stride(dib_w, hdr.biBitCount) else {
        return 0;
    };

    let dst_w = i64::from(dst.width);
    let dst_h = i64::from(dst.height);
    let d_stride = dst.width as usize;
    let mut row_bgra = vec![0xFF00_0000u32; dib_w as usize];
    let mut lines_written: i32 = 0;

    let band_end = start_scan.saturating_add(c_lines);
    let h_lim = height as i64;
    let w_lim = width as i64;
    let dib_w64 = i64::from(dib_w);

    for rel_y in 0..h_lim {
        let dy = i64::from(dst_y) + rel_y;
        if dy < 0 || dy >= dst_h {
            continue;
        }
        // Visual row in source rect -> scanline index in the DIB.
        let scan_i64 = if top_down {
            i64::from(src_y) + rel_y
        } else {
            i64::from(src_y) + (h_lim - 1 - rel_y)
        };
        if scan_i64 < i64::from(start_scan) || scan_i64 >= i64::from(band_end) {
            continue;
        }
        let buf_row = (scan_i64 - i64::from(start_scan)) as usize;
        let Some(byte_off) = buf_row.checked_mul(stride) else {
            continue;
        };
        let Some(raw_row) = dib_bytes.get(byte_off..byte_off.saturating_add(stride)) else {
            continue;
        };
        if !convert_dib_row_to_bgra32(
            raw_row,
            &mut row_bgra,
            hdr.biBitCount,
            hdr.biCompression,
            bitfields,
            palette,
        ) {
            return 0;
        }

        let ox0 = 0i64.max(-i64::from(dst_x)).max(-i64::from(src_x));
        let ox1 = w_lim
            .min(dst_w - i64::from(dst_x))
            .min(dib_w64 - i64::from(src_x));
        if ox0 < ox1 {
            let d_start = (dy as usize) * d_stride + (i64::from(dst_x) + ox0) as usize;
            let s_start = (i64::from(src_x) + ox0) as usize;
            let cw = (ox1 - ox0) as usize;
            dst.pixels[d_start..d_start + cw].copy_from_slice(&row_bgra[s_start..s_start + cw]);
        }
        lines_written = lines_written.saturating_add(1);
    }
    lines_written
}

/// Extracts `c_lines` scanlines starting at `start_scan` from `src` into `out_bytes`
/// according to `hdr` (`biBitCount`, `biCompression`, `biHeight` sign).
pub fn get_dibits_from_surface(
    src: &GdiSurface,
    start_scan: u32,
    c_lines: u32,
    out_bytes: &mut [u8],
    hdr: &BITMAPINFOHEADER,
    bitfields: [u32; 3],
    palette: &[RGBQUAD],
) -> i32 {
    if c_lines == 0 || src.width == 0 || src.height == 0 {
        return 0;
    }
    let out_w = if hdr.biWidth > 0 {
        hdr.biWidth as u32
    } else {
        src.width
    };
    let out_h = if hdr.biHeight != 0 {
        hdr.biHeight.unsigned_abs()
    } else {
        src.height
    };
    let top_down = hdr.biHeight < 0;
    let bpp = if hdr.biBitCount == 0 { 32 } else { hdr.biBitCount };
    let Some(stride) = dib_row_stride(out_w, bpp) else {
        return 0;
    };

    let copy_w = src.width.min(out_w) as usize;
    let src_w = src.width as usize;
    let mut lines_copied: i32 = 0;

    for i in 0..c_lines {
        let scan = start_scan.saturating_add(i);
        if scan >= out_h || scan >= src.height {
            break;
        }
        let src_y = if top_down {
            scan as usize
        } else {
            (src.height - 1 - scan) as usize
        };
        let Some(byte_off) = (i as usize).checked_mul(stride) else {
            break;
        };
        let Some(dst_row) = out_bytes.get_mut(byte_off..byte_off.saturating_add(stride)) else {
            break;
        };
        dst_row.fill(0);
        let src_off = src_y * src_w;
        if !convert_bgra32_row_to_dib(
            &src.pixels[src_off..src_off + copy_w],
            dst_row,
            bpp,
            hdr.biCompression,
            bitfields,
            palette,
        ) {
            return 0;
        }
        lines_copied = lines_copied.saturating_add(1);
    }
    lines_copied
}

#[inline]
fn normalize_extent(origin: i32, extent: i32) -> (i64, i64, bool) {
    if extent >= 0 {
        (i64::from(origin), i64::from(extent), false)
    } else {
        let abs = -(i64::from(extent));
        (i64::from(origin) - abs + 1, abs, true)
    }
}

// ---------------------------------------------------------------------------
// GDI Handle Manager (`GdiState`)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TriVertex {
    pub x: i32,
    pub y: i32,
    pub red: u16,
    pub green: u16,
    pub blue: u16,
    pub alpha: u16,
}

impl TriVertex {
    fn rgb(self) -> [i128; 3] {
        [self.red, self.green, self.blue].map(|c| i128::from(c >> 8))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcKind {
    Window { hwnd: u64 },
    Memory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HdcEntry {
    pub kind: DcKind,
    pub selected_bitmap: u64,
    pub selected_brush: u64,
    pub selected_pen: u64,
    pub selected_font: u64,
    pub bk_color: u32,
    pub text_color: u32,
    pub text_align: u32,
    pub bk_mode: i32,
    pub dc_brush_color: u32,
    pub dc_pen_color: u32,
    pub for_paint: bool,
    pub current_pos: (i32, i32),
    pub origin: (i32,i32),
    pub clip: Option<Region>,
    saved: Vec<HdcEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HbitmapEntry {
    pub surface: GdiSurface,
    pub bpp: u16,
    pub is_stock: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HbrushEntry {
    pub style: u32,
    pub color: u32,
    pub hatch: u64,
    pub is_stock: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HpenEntry {
    pub style: i32,
    pub width: i32,
    pub color: u32,
    pub is_stock: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSurfaceRecord {
    pub surface: GdiSurface,
    pub generation: u64,
    pub drawn: bool,
}

/// Snapshot returned by `snapshot_window_surface` for presentation hooks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSurfaceSnapshot {
    pub hwnd: u64,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub generation: u64,
}

/// Outcome of `GdiState::delete_object`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteObjectOutcome {
    /// Handle did not refer to any known GDI object.
    NotFound,
    /// Stock objects are never deleted (Win32 returns TRUE).
    StockProtected,
    /// Dynamic object was removed; carries optional `CreateDIBSection` guest pointer to free.
    Deleted { dib_bits_ptr: Option<u64> },
}

/// Typed object information returned for `GetObjectA` / `GetObjectW`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GdiObjectInfo {
    Bitmap(BITMAP),
    DibSection(DIBSECTION),
    Brush(LOGBRUSH),
    Pen(LOGPEN),
    Font(LOGFONTW),
}

/// Complete per-process GDI32 handle and surface state.
pub struct GdiState {
    pub dcs: BTreeMap<u64, HdcEntry>,
    pub bitmaps: BTreeMap<u64, HbitmapEntry>,
    pub brushes: BTreeMap<u64, HbrushEntry>,
    pub pens: BTreeMap<u64, HpenEntry>,
    pub stock_fonts: BTreeMap<u64, i32>,
    fonts: BTreeMap<u64, FontInfo>,
    next_font: u64,
    pub regions: BTreeMap<u64, Region>,
    next_region: u64,
    pub window_surfaces: BTreeMap<u64, WindowSurfaceRecord>,
    next_dc: u64,
    next_bitmap: u64,
    next_brush: u64,
    next_pen: u64,
}

impl Default for GdiState {
    fn default() -> Self {
        Self::new()
    }
}

impl GdiState {
    pub fn new() -> Self {
        let mut state = Self {
            dcs: BTreeMap::new(),
            bitmaps: BTreeMap::new(),
            brushes: BTreeMap::new(),
            pens: BTreeMap::new(),
            stock_fonts: BTreeMap::new(),
            fonts: BTreeMap::new(),
            next_font: 0x4950_0001,
            regions: BTreeMap::new(),
            next_region: 0x4960_0001,
            window_surfaces: BTreeMap::new(),
            next_dc: FIRST_DC_HANDLE,
            next_bitmap: FIRST_BITMAP_HANDLE,
            next_brush: FIRST_BRUSH_HANDLE,
            next_pen: FIRST_PEN_HANDLE,
        };
        state.init_stock_objects();
        state
    }

    fn init_stock_objects(&mut self) {
        let stock_brushes = [
            (WHITE_BRUSH, BS_SOLID, 0x00FF_FFFF),
            (LTGRAY_BRUSH, BS_SOLID, 0x00C0_C0C0),
            (GRAY_BRUSH, BS_SOLID, 0x0080_8080),
            (DKGRAY_BRUSH, BS_SOLID, 0x0040_4040),
            (BLACK_BRUSH, BS_SOLID, 0x0000_0000),
            (NULL_BRUSH, BS_NULL, 0x0000_0000),
            (DC_BRUSH, BS_SOLID, 0x00FF_FFFF),
        ];
        for (idx, style, color) in stock_brushes {
            self.brushes.insert(
                stock_handle(idx),
                HbrushEntry {
                    style,
                    color,
                    hatch: 0,
                    is_stock: true,
                },
            );
        }

        let stock_pens = [
            (WHITE_PEN, PS_SOLID, 1, 0x00FF_FFFF),
            (BLACK_PEN, PS_SOLID, 1, 0x0000_0000),
            (NULL_PEN, PS_NULL, 0, 0x0000_0000),
            (DC_PEN, PS_SOLID, 1, 0x0000_0000),
        ];
        for (idx, style, width, color) in stock_pens {
            self.pens.insert(
                stock_handle(idx),
                HpenEntry {
                    style,
                    width,
                    color,
                    is_stock: true,
                },
            );
        }

        for idx in [
            OEM_FIXED_FONT,
            ANSI_FIXED_FONT,
            ANSI_VAR_FONT,
            SYSTEM_FONT,
            DEVICE_DEFAULT_FONT,
            SYSTEM_FIXED_FONT,
            DEFAULT_GUI_FONT,
        ] {
            let fixed = matches!(idx, OEM_FIXED_FONT | ANSI_FIXED_FONT | SYSTEM_FIXED_FONT);
            let face = if fixed { "Courier New" } else { "Arial" };
            self.stock_fonts.insert(stock_handle(idx), idx);
            self.fonts.insert(stock_handle(idx), FontInfo::new(-13, face));
        }

        if let Some(default_bmp) = GdiSurface::new(1, 1, true) {
            self.bitmaps.insert(
                STOCK_DEFAULT_BITMAP,
                HbitmapEntry {
                    surface: default_bmp,
                    bpp: 32,
                    is_stock: true,
                },
            );
        }
    }

    /// Collects all guest `CreateDIBSection` pointers and resets the state cleanly.
    pub fn reset_and_drain_dib_pointers(&mut self) -> Vec<u64> {
        let ptrs: Vec<u64> = self
            .bitmaps
            .values()
            .filter_map(|b| b.surface.dib_bits_ptr)
            .collect();
        *self = Self::new();
        ptrs
    }

    #[inline]
    pub fn get_stock_object(&self, index: i32) -> u64 {
        let h = stock_handle(index);
        if self.brushes.contains_key(&h)
            || self.pens.contains_key(&h)
            || self.stock_fonts.contains_key(&h)
            || index == DEFAULT_PALETTE
        {
            h
        } else {
            0
        }
    }

    #[inline]
    pub fn is_stock_object(&self, handle: u64) -> bool {
        if handle == STOCK_DEFAULT_BITMAP {
            return true;
        }
        if let Some(b) = self.brushes.get(&handle) {
            return b.is_stock;
        }
        if let Some(p) = self.pens.get(&handle) {
            return p.is_stock;
        }
        if let Some(bm) = self.bitmaps.get(&handle) {
            return bm.is_stock;
        }
        self.stock_fonts.contains_key(&handle)
            || handle == stock_handle(DEFAULT_PALETTE)
    }

    /// Ensures a backing BGRA32 surface exists for `hwnd` with the given dimensions.
    pub fn ensure_window_surface(&mut self, hwnd: u64, width: u32, height: u32) -> bool {
        let w = width.clamp(1, MAX_SURFACE_DIM);
        let h = height.clamp(1, MAX_SURFACE_DIM);
        if let Some(rec) = self.window_surfaces.get_mut(&hwnd) {
            if rec.surface.width != w || rec.surface.height != h {
                return rec.surface.resize_preserve(w, h);
            }
            return true;
        }
        let Some(surface) = GdiSurface::new(w, h, true) else {
            return false;
        };
        self.window_surfaces.insert(
            hwnd,
            WindowSurfaceRecord {
                surface,
                generation: 0,
                drawn: false,
            },
        );
        true
    }

    fn alloc_dc_handle(&mut self) -> u64 {
        let h = self.next_dc;
        self.next_dc = h.wrapping_add(1);
        if self.next_dc < FIRST_DC_HANDLE || self.next_dc >= FIRST_BITMAP_HANDLE {
            self.next_dc = FIRST_DC_HANDLE;
        }
        h
    }

    fn alloc_bitmap_handle(&mut self) -> u64 {
        let h = self.next_bitmap;
        self.next_bitmap = h.wrapping_add(1);
        if self.next_bitmap < FIRST_BITMAP_HANDLE || self.next_bitmap >= FIRST_BRUSH_HANDLE {
            self.next_bitmap = FIRST_BITMAP_HANDLE;
        }
        h
    }

    fn alloc_brush_handle(&mut self) -> u64 {
        let h = self.next_brush;
        self.next_brush = h.wrapping_add(1);
        if self.next_brush < FIRST_BRUSH_HANDLE || self.next_brush >= FIRST_PEN_HANDLE {
            self.next_brush = FIRST_BRUSH_HANDLE;
        }
        h
    }

    fn alloc_pen_handle(&mut self) -> u64 {
        let h = self.next_pen;
        self.next_pen = h.wrapping_add(1);
        if self.next_pen < FIRST_PEN_HANDLE || self.next_pen >= 0x4950_0001 {
            self.next_pen = FIRST_PEN_HANDLE;
        }
        h
    }

    /// Acquires a Window DC (`GetDC`, `GetDCEx`, `GetWindowDC`).
    pub fn get_dc(&mut self, hwnd: u64, width: u32, height: u32) -> u64 {
        if !self.ensure_window_surface(hwnd, width, height) {
            return 0;
        }
        let hdc = self.alloc_dc_handle();
        self.dcs.insert(
            hdc,
            HdcEntry {
                kind: DcKind::Window { hwnd },
                selected_bitmap: 0,
                selected_brush: stock_handle(WHITE_BRUSH),
                selected_pen: stock_handle(BLACK_PEN),
                selected_font: stock_handle(SYSTEM_FONT),
                bk_color: 0x00FF_FFFF,
                text_color: 0x0000_0000,
                text_align: 0,
                bk_mode: OPAQUE,
                dc_brush_color: 0x00FF_FFFF,
                dc_pen_color: 0x0000_0000,
                current_pos: (0, 0),
                origin: (0,0),
                clip: None,
                saved: Vec::new(),
                for_paint: false,
            },
        );
        hdc
    }

    pub fn window_from_dc(&self, hdc: u64) -> Option<u64> {
        match self.dcs.get(&hdc)?.kind {
            DcKind::Window { hwnd: 0 } => Some(crate::window::DESKTOP_WINDOW),
            DcKind::Window { hwnd } => Some(hwnd),
            DcKind::Memory => None,
        }
    }

    /// Releases a Window DC (`ReleaseDC`). Returns `true` if released.
    pub fn release_dc(&mut self, hwnd: u64, hdc: u64) -> bool {
        let matches = matches!(
            self.dcs.get(&hdc),
            Some(dc) if matches!(dc.kind, DcKind::Window { hwnd: h } if h == hwnd || hwnd == 0)
        );
        if matches {
            if let Some(dc) = self.dcs.remove(&hdc)
                && let DcKind::Window { hwnd: target } = dc.kind
            {
                self.bump_window_generation(target);
            }
            true
        } else {
            false
        }
    }

    pub fn forget_window(&mut self, hwnd: u64) {
        self.window_surfaces.remove(&hwnd);
        self.dcs.retain(|_, dc| !matches!(dc.kind, DcKind::Window { hwnd: h } if h == hwnd));
    }

    /// Damage is consumed by USER32 after the paint DC is available.
    pub fn begin_paint(&mut self, hwnd: u64, width: u32, height: u32) -> Option<PAINTSTRUCT> {
        if !self.ensure_window_surface(hwnd, width, height) {
            return None;
        }
        let hdc = self.alloc_dc_handle();
        self.dcs.insert(
            hdc,
            HdcEntry {
                kind: DcKind::Window { hwnd },
                selected_bitmap: 0,
                selected_brush: stock_handle(WHITE_BRUSH),
                selected_pen: stock_handle(BLACK_PEN),
                selected_font: stock_handle(SYSTEM_FONT),
                bk_color: 0x00FF_FFFF,
                text_color: 0x0000_0000,
                text_align: 0,
                bk_mode: OPAQUE,
                dc_brush_color: 0x00FF_FFFF,
                dc_pen_color: 0x0000_0000,
                current_pos: (0, 0),
                origin: (0,0),
                clip: None,
                saved: Vec::new(),
                for_paint: true,
            },
        );
        Some(PAINTSTRUCT {
            hdc,
            fErase: 0,
            rcPaint: RECT::default(),
            fRestore: 0,
            fIncUpdate: 0,
            rgbReserved: [0; 32],
            _pad: 0,
        })
    }

    /// Completes a paint cycle (`EndPaint`), releasing the paint DC and bumping surface generation.
    pub fn end_paint(&mut self, hwnd: u64, paint_hdc: u64) -> bool {
        if paint_hdc != 0 {
            let _ = self.dcs.remove(&paint_hdc);
        }
        self.bump_window_generation(hwnd);
        true
    }

    /// Creates an off-screen Memory DC (`CreateCompatibleDC`).
    pub fn create_compatible_dc(&mut self, _ref_hdc: u64) -> u64 {
        let hdc = self.alloc_dc_handle();
        self.dcs.insert(
            hdc,
            HdcEntry {
                kind: DcKind::Memory,
                selected_bitmap: STOCK_DEFAULT_BITMAP,
                selected_brush: stock_handle(WHITE_BRUSH),
                selected_pen: stock_handle(BLACK_PEN),
                selected_font: stock_handle(SYSTEM_FONT),
                bk_color: 0x00FF_FFFF,
                text_color: 0x0000_0000,
                text_align: 0,
                bk_mode: OPAQUE,
                dc_brush_color: 0x00FF_FFFF,
                dc_pen_color: 0x0000_0000,
                current_pos: (0, 0),
                origin: (0,0),
                clip: None,
                saved: Vec::new(),
                for_paint: false,
            },
        );
        hdc
    }

    /// Deletes a Memory DC (`DeleteDC`).
    pub fn delete_dc(&mut self, hdc: u64) -> bool {
        self.dcs.remove(&hdc).is_some()
    }

    /// Creates a compatible 32bpp BGRA bitmap (`CreateCompatibleBitmap`).
    pub fn create_compatible_bitmap(&mut self, _hdc: u64, cx: i32, cy: i32) -> u64 {
        self.create_bitmap(cx, cy, 32, None)
    }

    pub fn bitmap_stride(width: i32, bpp: u16) -> Option<usize> {
        if width <= 0 || !matches!(bpp, 1 | 8 | 16 | 24 | 32) {
            return None;
        }
        Some((width as usize * bpp as usize).div_ceil(16) * 2)
    }

    pub fn create_bitmap(&mut self, width: i32, height: i32, bpp: u16, bits: Option<&[u8]>) -> u64 {
        let Some(stride) = Self::bitmap_stride(width, bpp) else {
            return 0;
        };
        let Some(mut surface) = GdiSurface::new(width as u32, height as u32, true) else {
            return 0;
        };
        if let Some(bits) = bits {
            if bits.len() < stride * height as usize {
                return 0;
            }
            for (row, src) in surface
                .pixels
                .chunks_exact_mut(width as usize)
                .zip(bits.chunks_exact(stride))
            {
                if bpp == 32 {
                    decode_bgra_row(src, row);
                } else if bpp == 8 {
                    for (dst, &value) in row.iter_mut().zip(src) {
                        *dst = 0xff00_0000 | u32::from(value) * 0x010101;
                    }
                } else {
                    convert_dib_row_to_bgra32(src, row, bpp, BI_RGB, [0; 3], &[]);
                }
            }
        }
        let hbm = self.alloc_bitmap_handle();
        self.bitmaps.insert(
            hbm,
            HbitmapEntry {
                surface,
                bpp,
                is_stock: false,
            },
        );
        hbm
    }

    /// Registers a `CreateDIBSection` bitmap backed by guest-accessible memory at `meta.bits_ptr`.
    pub fn create_dib_section(&mut self, width: u32, height: u32, meta: DibSectionMeta) -> u64 {
        let bpp = meta.bpp;
        let Some(surface) = GdiSurface::new_dib_section(width, height, meta) else {
            return 0;
        };
        let hbm = self.alloc_bitmap_handle();
        self.bitmaps.insert(
            hbm,
            HbitmapEntry {
                surface,
                bpp,
                is_stock: false,
            },
        );
        hbm
    }

    /// Creates a solid brush (`CreateSolidBrush`).
    pub fn create_solid_brush(&mut self, color: u32) -> u64 {
        let hbr = self.alloc_brush_handle();
        self.brushes.insert(
            hbr,
            HbrushEntry {
                style: BS_SOLID,
                color: color & 0x00FF_FFFF,
                hatch: 0,
                is_stock: false,
            },
        );
        hbr
    }

    /// Creates a pen (`CreatePen`).
    pub fn create_pen(&mut self, style: i32, width: i32, color: u32) -> u64 {
        let hpen = self.alloc_pen_handle();
        self.pens.insert(
            hpen,
            HpenEntry {
                style,
                width: width.max(0),
                color: color & 0x00FF_FFFF,
                is_stock: false,
            },
        );
        hpen
    }

    pub fn create_font(&mut self, height: i32) -> u64 {
        self.create_font_with_info(FontInfo::new(height, "Arial"))
    }

    pub fn create_font_with_info(&mut self, info: FontInfo) -> u64 {
        if !(1..=512).contains(&info.px) || self.next_font >= 0x4960_0000 {
            return 0;
        }
        let font = self.next_font;
        self.next_font += 1;
        self.fonts.insert(font, info);
        font
    }

    pub fn font_size(&self, hdc: u64) -> Option<u16> {
        let handle = self.dcs.get(&hdc)?.selected_font;
        self.fonts.get(&handle).map(|font| font.px)
    }

    /// Selects a GDI object into `hdc` (`SelectObject`), returning the previously selected handle.
    pub fn select_object(&mut self, hdc: u64, obj: u64) -> u64 {
        if obj == 0 {
            return 0;
        }
        if self.regions.contains_key(&obj) {
            return self.select_clip_region(hdc,obj,5).unwrap_or(0) as u64;
        }
        let is_bitmap = self.bitmaps.contains_key(&obj);
        let is_brush = self.brushes.contains_key(&obj);
        let is_pen = self.pens.contains_key(&obj);
        let is_font = self.fonts.contains_key(&obj);

        let Some(dc) = self.dcs.get_mut(&hdc) else {
            return 0;
        };
        if is_bitmap {
            if dc.kind != DcKind::Memory {
                return 0;
            }
            let prev = dc.selected_bitmap;
            dc.selected_bitmap = obj;
            prev
        } else if is_brush {
            let prev = dc.selected_brush;
            dc.selected_brush = obj;
            prev
        } else if is_pen {
            let prev = dc.selected_pen;
            dc.selected_pen = obj;
            prev
        } else if is_font {
            let prev = dc.selected_font;
            dc.selected_font = obj;
            prev
        } else {
            0
        }
    }

    /// Deletes a dynamic GDI object (`DeleteObject`). Stock objects are never deleted.
    pub fn delete_object(&mut self, obj: u64) -> DeleteObjectOutcome {
        if obj == 0 {
            return DeleteObjectOutcome::NotFound;
        }
        if self.is_stock_object(obj) {
            return DeleteObjectOutcome::StockProtected;
        }
        if self.regions.remove(&obj).is_some() {
            return DeleteObjectOutcome::Deleted { dib_bits_ptr:None };
        }
        if self.fonts.remove(&obj).is_some() {
            for dc in self.dcs.values_mut() {
                if dc.selected_font == obj { dc.selected_font = stock_handle(SYSTEM_FONT); }
            }
            return DeleteObjectOutcome::Deleted { dib_bits_ptr: None };
        }
        if let Some(bmp) = self.bitmaps.remove(&obj) {
            for dc in self.dcs.values_mut() {
                if dc.selected_bitmap == obj {
                    dc.selected_bitmap = STOCK_DEFAULT_BITMAP;
                }
            }
            return DeleteObjectOutcome::Deleted {
                dib_bits_ptr: bmp.surface.dib_bits_ptr,
            };
        }
        if self.brushes.remove(&obj).is_some() {
            for dc in self.dcs.values_mut() {
                if dc.selected_brush == obj {
                    dc.selected_brush = stock_handle(WHITE_BRUSH);
                }
            }
            return DeleteObjectOutcome::Deleted { dib_bits_ptr: None };
        }
        if self.pens.remove(&obj).is_some() {
            for dc in self.dcs.values_mut() {
                if dc.selected_pen == obj {
                    dc.selected_pen = stock_handle(BLACK_PEN);
                }
            }
            return DeleteObjectOutcome::Deleted { dib_bits_ptr: None };
        }
        DeleteObjectOutcome::NotFound
    }

    /// Returns the currently selected object of `obj_type` in `hdc` (`GetCurrentObject`).
    pub fn get_current_object(&self, hdc: u64, obj_type: u32) -> u64 {
        let Some(dc) = self.dcs.get(&hdc) else {
            return 0;
        };
        match obj_type {
            OBJ_BITMAP => dc.selected_bitmap,
            OBJ_BRUSH => dc.selected_brush,
            OBJ_PEN => dc.selected_pen,
            OBJ_FONT => dc.selected_font,
            _ => 0,
        }
    }

    /// Returns the `OBJ_*` type constant for a GDI handle (`GetObjectType`).
    pub fn get_object_type(&self, handle: u64) -> u32 {
        if self.regions.contains_key(&handle) { return OBJ_REGION; }
        if let Some(dc) = self.dcs.get(&handle) {
            return match dc.kind {
                DcKind::Window { .. } => OBJ_DC,
                DcKind::Memory => OBJ_MEMDC,
            };
        }
        if self.bitmaps.contains_key(&handle) {
            return OBJ_BITMAP;
        }
        if self.brushes.contains_key(&handle) {
            return OBJ_BRUSH;
        }
        if self.pens.contains_key(&handle) {
            return OBJ_PEN;
        }
        if self.fonts.contains_key(&handle) {
            return OBJ_FONT;
        }
        if handle == stock_handle(DEFAULT_PALETTE) {
            return OBJ_PAL;
        }
        0
    }

    /// Retrieves ABI struct info for `GetObjectA` / `GetObjectW`.
    pub fn get_object_info(&self, handle: u64, want_dibsection: bool) -> Option<GdiObjectInfo> {
        if let Some(font) = self.fonts.get(&handle) {
            return Some(GdiObjectInfo::Font(font.logfont()));
        }
        if let Some(bmp) = self.bitmaps.get(&handle) {
            let width = bmp.surface.width as i32;
            let height = bmp.surface.height as i32;
            let width_bytes = bmp.surface.dib_meta.as_ref().map_or_else(
                || Self::bitmap_stride(width, bmp.bpp).unwrap_or(0),
                |meta| meta.stride,
            ) as i32;
            let bm = BITMAP {
                bmType: 0,
                bmWidth: width,
                bmHeight: height,
                bmWidthBytes: width_bytes,
                bmPlanes: 1,
                bmBitsPixel: bmp.bpp,
                _pad: 0,
                bmBits: bmp.surface.dib_bits_ptr.unwrap_or(0),
            };
            if want_dibsection
                && let Some(meta) = bmp.surface.dib_meta.as_ref()
            {
                let bmih = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: if meta.top_down { -height } else { height },
                    biPlanes: 1,
                    biBitCount: meta.bpp,
                    biCompression: meta.compression,
                    biSizeImage: meta.byte_len.min(u32::MAX as usize) as u32,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: meta.palette.len() as u32,
                    biClrImportant: 0,
                };
                return Some(GdiObjectInfo::DibSection(DIBSECTION {
                    dsBm: bm,
                    dsBmih: bmih,
                    dsBitfields: meta.bitfields,
                    _pad0: 0,
                    dshSection: 0,
                    dsOffset: 0,
                    _pad1: 0,
                }));
            }
            return Some(GdiObjectInfo::Bitmap(bm));
        }
        if let Some(brush) = self.brushes.get(&handle) {
            return Some(GdiObjectInfo::Brush(LOGBRUSH {
                lbStyle: brush.style,
                lbColor: brush.color,
                lbHatch: brush.hatch,
            }));
        }
        if let Some(pen) = self.pens.get(&handle) {
            return Some(GdiObjectInfo::Pen(LOGPEN {
                lopnStyle: pen.style as u32,
                lopnWidth: POINT { x: pen.width, y: 0 },
                lopnColor: pen.color,
            }));
        }
        None
    }

    pub fn set_bk_color(&mut self, hdc: u64, color: u32) -> u32 {
        let Some(dc) = self.dcs.get_mut(&hdc) else {
            return CLR_INVALID;
        };
        let prev = dc.bk_color;
        dc.bk_color = color & 0x00FF_FFFF;
        prev
    }

    pub fn set_text_color(&mut self, hdc: u64, color: u32) -> u32 {
        let Some(dc) = self.dcs.get_mut(&hdc) else {
            return CLR_INVALID;
        };
        let prev = dc.text_color;
        dc.text_color = color & 0x00FF_FFFF;
        prev
    }

    pub fn set_bk_mode(&mut self, hdc: u64, mode: i32) -> i32 {
        if mode != TRANSPARENT && mode != OPAQUE {
            return 0;
        }
        let Some(dc) = self.dcs.get_mut(&hdc) else {
            return 0;
        };
        let prev = dc.bk_mode;
        dc.bk_mode = mode;
        prev
    }

    /// Resolves the target surface key for `hdc`.
    pub fn dc_target(&self, hdc: u64) -> Option<SurfaceTarget> {
        let dc = self.dcs.get(&hdc)?;
        match dc.kind {
            DcKind::Window { hwnd } => Some(SurfaceTarget::Window(hwnd)),
            DcKind::Memory => Some(SurfaceTarget::Bitmap(dc.selected_bitmap)),
        }
    }

    /// Returns the `DibSectionMeta` (if any) for the bitmap currently selected into `hdc`.
    pub fn dc_dib_meta(&self, hdc: u64) -> Option<(u64, DibSectionMeta)> {
        let dc = self.dcs.get(&hdc)?;
        if dc.kind != DcKind::Memory {
            return None;
        }
        let hbm = dc.selected_bitmap;
        let meta = self.bitmaps.get(&hbm)?.surface.dib_meta.clone()?;
        Some((hbm, meta))
    }

    /// Returns a mutable reference to a surface by `SurfaceTarget`.
    pub fn surface_mut(&mut self, target: SurfaceTarget) -> Option<&mut GdiSurface> {
        match target {
            SurfaceTarget::Window(hwnd) => self.window_surfaces.get_mut(&hwnd).map(|r| {
                r.drawn = true;
                &mut r.surface
            }),
            SurfaceTarget::Bitmap(hbm) => self.bitmaps.get_mut(&hbm).map(|b| &mut b.surface),
        }
    }

    /// Returns a shared reference to a surface by `SurfaceTarget`.
    pub fn surface(&self, target: SurfaceTarget) -> Option<&GdiSurface> {
        match target {
            SurfaceTarget::Window(hwnd) => self.window_surfaces.get(&hwnd).map(|r| &r.surface),
            SurfaceTarget::Bitmap(hbm) => self.bitmaps.get(&hbm).map(|b| &b.surface),
        }
    }

    /// Resolves the active brush color for `hdc` (handling `DC_BRUSH` and `BS_NULL`).
    pub fn dc_brush_color(&self, hdc: u64) -> Option<u32> {
        let dc = self.dcs.get(&hdc)?;
        if dc.selected_brush == stock_handle(DC_BRUSH) {
            return Some(dc.dc_brush_color);
        }
        let brush = self.brushes.get(&dc.selected_brush)?;
        if brush.style == BS_NULL {
            None
        } else {
            Some(brush.color)
        }
    }

    /// Resolves a `FillRect` `hbr` argument (either an `HBRUSH` handle or a `(COLOR_* + 1)` index).
    pub fn resolve_brush_color(&self, hdc: u64, hbr: u64) -> Option<u32> {
        if hbr == stock_handle(DC_BRUSH) {
            return self.dcs.get(&hdc).map(|dc| dc.dc_brush_color);
        }
        if let Some(brush) = self.brushes.get(&hbr) {
            return if brush.style == BS_NULL {
                None
            } else {
                Some(brush.color)
            };
        }
        // Win32 FillRect allows (HBRUSH)(COLOR_xxx + 1) system color constants (1..=31).
        if (1..=31).contains(&hbr) {
            return Some(system_color_for_index((hbr - 1) as u32));
        }
        None
    }

    pub fn bump_window_generation(&mut self, hwnd: u64) {
        if let Some(rec) = self.window_surfaces.get_mut(&hwnd) {
            rec.generation = rec.generation.wrapping_add(1);
        }
    }

    pub fn move_to(&mut self, hdc: u64, x: i32, y: i32) -> Option<(i32, i32)> {
        Some(core::mem::replace(
            &mut self.dcs.get_mut(&hdc)?.current_pos,
            (x, y),
        ))
    }

    pub fn line_to(&mut self, hdc: u64, x: i32, y: i32) -> bool {
        let Some(&(sx, sy)) = self.dcs.get(&hdc).map(|dc| &dc.current_pos) else {
            return false;
        };
        if !self.polyline(hdc, &[POINT { x: sx, y: sy }, POINT { x, y }]) {
            return false;
        }
        self.move_to(hdc, x, y);
        true
    }

    pub fn polyline(&mut self, hdc: u64, points: &[POINT]) -> bool {
        let Some(target) = self.dc_target(hdc) else {
            return false;
        };
        let dc = &self.dcs[&hdc];
        let Some(&pen) = self.pens.get(&dc.selected_pen) else {
            return false;
        };
        if points.len() < 2 {
            return false;
        }
        if pen.style & 15 == PS_NULL {
            return true;
        }
        let color = colorref_to_bgra32(if dc.selected_pen == stock_handle(DC_PEN) {
            dc.dc_pen_color
        } else {
            pen.color
        });
        let width = i64::from(pen.width.max(1));
        let (ox, oy) = dc.origin;
        let clip = dc.clip.clone();
        let Some(dst) = self.surface_mut(target) else {
            return false;
        };
        for segment in points.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            let (mut u, mut v) = (
                i64::from(a.x) + i64::from(ox),
                i64::from(a.y) + i64::from(oy),
            );
            let (mut du, mut dv) = (
                i64::from(b.x) - i64::from(a.x),
                i64::from(b.y) - i64::from(a.y),
            );
            let (mut limit, mut across) = (i64::from(dst.width), i64::from(dst.height));
            let steep = dv.abs() > du.abs();
            if steep {
                core::mem::swap(&mut u, &mut v);
                core::mem::swap(&mut du, &mut dv);
                core::mem::swap(&mut limit, &mut across);
            }
            if du == 0 {
                continue;
            }
            // Advance Bresenham's error directly to the first visible column.
            // Exclude the end point even when walking backwards.
            let (first, end) = if du > 0 {
                (-u, limit - u)
            } else {
                (u - limit + 1, u + 1)
            };
            let first = first.max(0);
            let end = end.min(du.abs());
            if first >= end {
                continue;
            }
            let initial = i128::from(first) * i128::from(dv.abs()) + i128::from(du.abs() / 2);
            v += dv.signum() * (initial / i128::from(du.abs())) as i64;
            let mut error = (initial % i128::from(du.abs())) as i64;
            for step in first..end {
                let col = u + step * du.signum();
                let start = v - width / 2;
                for row in start.max(0)..(start + width).min(across) {
                    let (x, y) = if steep {
                        (row as i32, col as i32)
                    } else {
                        (col as i32, row as i32)
                    };
                    if clip.as_ref().is_none_or(|r| r.contains(x, y)) {
                        dst.set_pixel(x, y, color);
                    }
                }
                error += dv.abs();
                if error >= du.abs() {
                    error -= du.abs();
                    v += dv.signum();
                }
            }
        }
        if let SurfaceTarget::Window(w) = target {
            self.bump_window_generation(w);
        }
        true
    }

    pub fn gradient_fill(
        &mut self,
        hdc: u64,
        vertices: &[TriVertex],
        mesh: &[u32],
        mode: u32,
    ) -> bool {
        let size = if mode == 2 { 3 } else { 2 };
        if mode > 2
            || mesh.is_empty()
            || mesh.len() % size != 0
            || mesh.iter().any(|&i| i as usize >= vertices.len())
        {
            return false;
        }
        let Some(target) = self.dc_target(hdc) else {
            return false;
        };
        let dc = &self.dcs[&hdc];
        let (ox, oy) = (i128::from(dc.origin.0), i128::from(dc.origin.1));
        let clip = dc.clip.clone();
        let Some(dst) = self.surface_mut(target) else {
            return false;
        };
        for item in mesh.chunks_exact(size) {
            let a = vertices[item[0] as usize];
            let b = vertices[item[1] as usize];
            let c = vertices[item[size - 1] as usize];
            let [ax, bx, cx] = [a, b, c].map(|p| i128::from(p.x) + ox);
            let [ay, by, cy] = [a, b, c].map(|p| i128::from(p.y) + oy);
            let [ra, rb, rc] = [a, b, c].map(TriVertex::rgb);
            // i32 coordinates can span 2^32 pixels. Keep signed edge products
            // and color numerators wide enough for either winding.
            let area = match mode {
                0 => bx - ax,
                1 => by - ay,
                _ => (bx - ax) * (cy - ay) - (by - ay) * (cx - ax),
            };
            if area == 0 {
                continue;
            }
            for y in ay.min(by).min(cy).max(0)..ay.max(by).max(cy).min(dst.height.into()) {
                for x in ax.min(bx).min(cx).max(0)..ax.max(bx).max(cx).min(dst.width.into()) {
                    if clip
                        .as_ref()
                        .is_some_and(|r| !r.contains(x as i32, y as i32))
                    {
                        continue;
                    }
                    let (wb, wc) = match mode {
                        0 => (x - ax, 0),
                        1 => (y - ay, 0),
                        _ => (
                            (x - ax) * (cy - ay) - (y - ay) * (cx - ax),
                            (bx - ax) * (y - ay) - (by - ay) * (x - ax),
                        ),
                    };
                    let wa = area - wb - wc;
                    if mode == 2 && [wa, wb, wc].iter().any(|w| *w * area.signum() < 0) {
                        continue;
                    }
                    let channel = |i: usize| ((ra[i] * wa + rb[i] * wb + rc[i] * wc) / area) as u32;
                    dst.set_pixel(
                        x as i32,
                        y as i32,
                        (channel(0) << 16) | (channel(1) << 8) | channel(2),
                    );
                }
            }
        }
        if let SurfaceTarget::Window(w) = target {
            self.bump_window_generation(w);
        }
        true
    }

    /// Performs `BitBlt` between two DCs in `GdiState`, handling self-blit overlap safely.
    #[allow(clippy::too_many_arguments)]
    pub fn bit_blt(
        &mut self,
        hdc_dst: u64,
        dst_x: i32,
        dst_y: i32,
        width: i32,
        height: i32,
        hdc_src: u64,
        src_x: i32,
        src_y: i32,
        rop: u32,
    ) -> bool {
        self.transfer(hdc_dst, [dst_x,dst_y,width,height], hdc_src,
            [src_x,src_y,width,height], Transfer::Raster(rop))
    }

    /// Performs `StretchBlt` between two DCs in `GdiState`.
    #[allow(clippy::too_many_arguments)]
    pub fn stretch_blt(
        &mut self,
        hdc_dst: u64,
        dst_x: i32,
        dst_y: i32,
        dst_w: i32,
        dst_h: i32,
        hdc_src: u64,
        src_x: i32,
        src_y: i32,
        src_w: i32,
        src_h: i32,
        rop: u32,
    ) -> bool {
        self.transfer(hdc_dst, [dst_x,dst_y,dst_w,dst_h], hdc_src,
            [src_x,src_y,src_w,src_h], Transfer::Raster(rop))
    }

    /// Performs `PatBlt` on `hdc` using its currently selected brush.
    pub fn pat_blt(&mut self, hdc: u64, x: i32, y: i32, w: i32, h: i32, rop: u32) -> bool {
        let rop = match rop {
            BLACKNESS | WHITENESS | PATCOPY | PATINVERT | DSTINVERT => rop,
            _ => PATCOPY,
        };
        self.bit_blt(hdc,x,y,w,h,0,0,0,rop)
    }

    /// Performs `FillRect(hdc, rect, hbr)` on `hdc`.
    pub fn fill_rect_dc(&mut self, hdc: u64, rect: RECT, hbr: u64) -> bool {
        let Some(target) = self.dc_target(hdc) else {
            return false;
        };
        let Some(colorref) = self.resolve_brush_color(hdc, hbr) else {
            // Hollow brush succeeds as a no-op if handle was NULL_BRUSH, else fails.
            return self.brushes.contains_key(&hbr);
        };
        let dc = &self.dcs[&hdc];
        let Some(rect) = rect.offset(dc.origin.0,dc.origin.1) else {return false};
        let clip=dc.clip.clone();
        let ok = if let Some(dst) = self.surface_mut(target) {
            fill_clipped(dst,rect,colorref,clip.as_ref())
        } else {
            false
        };
        if ok && let SurfaceTarget::Window(hwnd) = target {
            self.bump_window_generation(hwnd);
        }
        ok
    }

    /// Sets a single pixel on `hdc` (`SetPixel`), returning the written `COLORREF` or `CLR_INVALID`.
    pub fn set_pixel_dc(&mut self, hdc: u64, x: i32, y: i32, colorref: u32) -> u32 {
        let Some(dc)=self.dcs.get(&hdc) else {return CLR_INVALID};
        let (x,y)=(x.saturating_add(dc.origin.0),y.saturating_add(dc.origin.1));
        if !dc.allows(x,y) {return CLR_INVALID}
        let Some(target) = self.dc_target(hdc) else {
            return CLR_INVALID;
        };
        let bgra = colorref_to_bgra32(colorref);
        let written = self
            .surface_mut(target)
            .is_some_and(|surf| surf.set_pixel(x, y, bgra));
        if written {
            if let SurfaceTarget::Window(hwnd) = target {
                self.bump_window_generation(hwnd);
            }
            bgra32_to_colorref(bgra)
        } else {
            CLR_INVALID
        }
    }

    /// Reads a single pixel on `hdc` (`GetPixel`), returning `COLORREF` or `CLR_INVALID`.
    pub fn get_pixel_dc(&self, hdc: u64, x: i32, y: i32) -> u32 {
        let Some(dc)=self.dcs.get(&hdc) else {return CLR_INVALID};
        let (x,y)=(x.saturating_add(dc.origin.0),y.saturating_add(dc.origin.1));
        if !dc.allows(x,y) {return CLR_INVALID}
        let Some(target) = self.dc_target(hdc) else {
            return CLR_INVALID;
        };
        self.surface(target)
            .and_then(|surf| surf.get_pixel(x, y))
            .map_or(CLR_INVALID, bgra32_to_colorref)
    }

    pub fn window_surface_drawn(&self, hwnd: u64) -> bool {
        self.window_surfaces.get(&hwnd).is_some_and(|r| r.drawn)
    }

    /// Returns a cloned BGRA32 snapshot of `hwnd`'s window surface for compositor presentation.
    pub fn snapshot_window_surface(&self, hwnd: u64) -> Option<WindowSurfaceSnapshot> {
        let rec = self.window_surfaces.get(&hwnd)?;
        Some(WindowSurfaceSnapshot {
            hwnd,
            width: rec.surface.width,
            height: rec.surface.height,
            bgra: rec.surface.pixels.iter().map(|px| (px | 0xff00_0000).to_le_bytes())
                .collect::<Vec<_>>().into_flattened(),
            generation: rec.generation,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceTarget {
    Window(u64),
    Bitmap(u64),
}

#[inline]
const fn stock_handle(index: i32) -> u64 {
    STOCK_HANDLE_BASE | (index as u32 as u64)
}

#[inline]
const fn system_color_for_index(color_idx: u32) -> u32 {
    match color_idx {
        0 => 0x00C8_C8C8,  // COLOR_SCROLLBAR
        1 => 0x0000_0000,  // COLOR_BACKGROUND / DESKTOP
        4 => 0x00F0_F0F0,  // COLOR_MENU
        5 => 0x00FF_FFFF,  // COLOR_WINDOW
        6 => 0x0064_6464,  // COLOR_WINDOWFRAME
        8 => 0x0000_0000,  // COLOR_WINDOWTEXT
        15 => 0x00F0_F0F0, // COLOR_BTNFACE / 3DFACE
        _ => 0x00F0_F0F0,
    }
}

// ---------------------------------------------------------------------------
// Comprehensive Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_struct_sizes_and_offsets_match_win64() {
        assert_eq!(size_of::<BITMAPINFOHEADER>(), 40);
        assert_eq!(size_of::<RGBQUAD>(), 4);
        assert_eq!(size_of::<BITMAP>(), 32);
        assert_eq!(offset_of!(BITMAP, bmBits), 24);
        assert_eq!(size_of::<RECT>(), 16);
        assert_eq!(size_of::<PAINTSTRUCT>(), 72);
        assert_eq!(offset_of!(PAINTSTRUCT, rcPaint), 12);
        assert_eq!(offset_of!(PAINTSTRUCT, rgbReserved), 36);
        assert_eq!(size_of::<LOGBRUSH>(), 16);
        assert_eq!(offset_of!(LOGBRUSH, lbHatch), 8);
        assert_eq!(size_of::<LOGPEN>(), 16);
        assert_eq!(size_of::<DIBSECTION>(), 104);
    }

    #[test]
    fn colorref_and_bgra32_roundtrip() {
        // Pure red: COLORREF 0x000000FF -> BGRA32 0xFFFF0000
        assert_eq!(colorref_to_bgra32(0x0000_00FF), 0xFFFF_0000);
        assert_eq!(bgra32_to_colorref(0xFFFF_0000), 0x0000_00FF);
        // Pure green: COLORREF 0x0000FF00 -> BGRA32 0xFF00FF00
        assert_eq!(colorref_to_bgra32(0x0000_FF00), 0xFF00_FF00);
        // Pure blue: COLORREF 0x00FF0000 -> BGRA32 0xFF0000FF
        assert_eq!(colorref_to_bgra32(0x00FF_0000), 0xFF00_00FF);
        // Arbitrary RGB(0x12, 0x34, 0x56) -> COLORREF 0x00563412 -> BGRA32 0xFF123456
        assert_eq!(colorref_to_bgra32(0x0056_3412), 0xFF12_3456);
        assert_eq!(bgra32_to_colorref(0xFF12_3456), 0x0056_3412);
    }

    #[test]
    fn bitblt_clipping_and_rops() {
        let mut src = GdiSurface::new(4, 4, true).unwrap();
        for y in 0..4i32 {
            for x in 0..4i32 {
                src.set_pixel(x, y, 0xFF00_0000 | ((y as u32) << 8) | (x as u32));
            }
        }
        let mut dst = GdiSurface::new(4, 4, true).unwrap();

        // Blit partially off top-left (-2, -1) -> only (2..4, 1..4) of src land on (0..2, 0..3)
        assert!(blit_rect(&mut dst, -2, -1, 4, 4, Some(&src), 0, 0, SRCCOPY, 0));
        assert_eq!(dst.get_pixel(0, 0), src.get_pixel(2, 1));
        assert_eq!(dst.get_pixel(1, 2), src.get_pixel(3, 3));
        assert_eq!(dst.get_pixel(2, 0), Some(0xFF00_0000));

        // Out-of-bounds negative src coordinates clip cleanly without panicking
        assert!(blit_rect(&mut dst, 1, 1, 10, 10, Some(&src), -1, -1, SRCCOPY, 0));
        assert_eq!(dst.get_pixel(2, 2), src.get_pixel(0, 0));
        assert_eq!(dst.get_pixel(3, 3), src.get_pixel(1, 1));

        // WHITENESS, BLACKNESS, PATCOPY
        assert!(blit_rect(&mut dst, 0, 0, 2, 2, None, 0, 0, WHITENESS, 0));
        assert_eq!(dst.get_pixel(0, 0), Some(0xFFFF_FFFF));
        assert!(blit_rect(&mut dst, 0, 0, 1, 1, None, 0, 0, BLACKNESS, 0));
        assert_eq!(dst.get_pixel(0, 0), Some(0xFF00_0000));
        assert!(blit_rect(
            &mut dst,
            1,
            0,
            2,
            2,
            None,
            0,
            0,
            PATCOPY,
            0x00AB_CD12
        ));
        assert_eq!(dst.get_pixel(1, 0), Some(colorref_to_bgra32(0x00AB_CD12)));
        assert_eq!(dst.get_pixel(2, 1), Some(colorref_to_bgra32(0x00AB_CD12)));
    }

    #[test]
    fn bitblt_self_overlap_all_directions() {
        let make_pattern = || {
            let mut s = GdiSurface::new(6, 6, true).unwrap();
            for y in 0..6i32 {
                for x in 0..6i32 {
                    s.set_pixel(x, y, 0xFF00_0000 | ((y as u32) << 8) | (x as u32));
                }
            }
            s
        };

        // 1. Shift down-right (overlapping): (0,0,4,4) -> (1,1)
        let orig = make_pattern();
        let mut s = orig.clone();
        assert!(blit_rect_self(&mut s, 1, 1, 4, 4, 0, 0, SRCCOPY, 0));
        for y in 0..4i32 {
            for x in 0..4i32 {
                assert_eq!(s.get_pixel(x + 1, y + 1), orig.get_pixel(x, y));
            }
        }

        // 2. Shift up-left (overlapping): (1,1,4,4) -> (0,0)
        let mut s = orig.clone();
        assert!(blit_rect_self(&mut s, 0, 0, 4, 4, 1, 1, SRCCOPY, 0));
        for y in 0..4i32 {
            for x in 0..4i32 {
                assert_eq!(s.get_pixel(x, y), orig.get_pixel(x + 1, y + 1));
            }
        }

        // 3. Shift right on same row (overlapping): (0,2,4,2) -> (2,2)
        let mut s = orig.clone();
        assert!(blit_rect_self(&mut s, 2, 2, 4, 2, 0, 2, SRCCOPY, 0));
        for y in 2..4i32 {
            for x in 0..4i32 {
                assert_eq!(s.get_pixel(x + 2, y), orig.get_pixel(x, y));
            }
        }

        // 4. Shift left on same row (overlapping): (2,2,4,2) -> (0,2)
        let mut s = orig.clone();
        assert!(blit_rect_self(&mut s, 0, 2, 4, 2, 2, 2, SRCCOPY, 0));
        for y in 2..4i32 {
            for x in 0..4i32 {
                assert_eq!(s.get_pixel(x, y), orig.get_pixel(x + 2, y));
            }
        }
    }

    #[test]
    fn stretch_dibits_bottom_up_bgr24_to_top_down_bgra32() {
        // 2x2 bottom-up BGR24 DIB (biHeight = +2).
        // Stride = ((2 * 24 + 31) / 32) * 4 = 8 bytes per row (6 pixel bytes + 2 pad).
        // Memory row 0 = visual BOTTOM row: [Blue, Green]
        // Memory row 1 = visual TOP row:    [Red,  White]
        let stride = dib_row_stride(2, 24).unwrap();
        assert_eq!(stride, 8);
        let mut dib = vec![0u8; stride * 2];
        // Row 0 (bottom): px(0)=Blue (B=255,G=0,R=0), px(1)=Green (B=0,G=255,R=0)
        dib[0..6].copy_from_slice(&[255, 0, 0, 0, 255, 0]);
        // Row 1 (top): px(0)=Red (B=0,G=0,R=255), px(1)=White (255,255,255)
        dib[8..14].copy_from_slice(&[0, 0, 255, 255, 255, 255]);

        let hdr = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: 2,
            biHeight: 2, // bottom-up!
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..Default::default()
        };

        // Scale 2x2 -> 4x4 onto a top-down BGRA32 surface
        let mut dst = GdiSurface::new(4, 4, true).unwrap();
        let lines = stretch_dibits_to_surface(
            &mut dst, 0, 0, 4, 4, 0, 0, 2, 2, &dib, &hdr, [0; 3], &[], SRCCOPY, 0,
        );
        assert_eq!(lines, 4);

        // Top-left 2x2 quadrant -> Red (0xFFFF0000)
        assert_eq!(dst.get_pixel(0, 0), Some(0xFFFF_0000));
        assert_eq!(dst.get_pixel(1, 1), Some(0xFFFF_0000));
        // Top-right 2x2 quadrant -> White (0xFFFFFFFF)
        assert_eq!(dst.get_pixel(2, 0), Some(0xFFFF_FFFF));
        assert_eq!(dst.get_pixel(3, 1), Some(0xFFFF_FFFF));
        // Bottom-left 2x2 quadrant -> Blue (0xFF0000FF)
        assert_eq!(dst.get_pixel(0, 2), Some(0xFF00_00FF));
        assert_eq!(dst.get_pixel(1, 3), Some(0xFF00_00FF));
        // Bottom-right 2x2 quadrant -> Green (0xFF00FF00)
        assert_eq!(dst.get_pixel(2, 2), Some(0xFF00_FF00));
        assert_eq!(dst.get_pixel(3, 3), Some(0xFF00_FF00));
    }

    #[test]
    fn convert_dib_row_formats_32_24_16_and_8bpp_palette() {
        // 8bpp palette-indexed
        let palette = [
            RGBQUAD { rgbBlue: 0x10, rgbGreen: 0x20, rgbRed: 0x30, rgbReserved: 0 },
            RGBQUAD { rgbBlue: 0xAA, rgbGreen: 0xBB, rgbRed: 0xCC, rgbReserved: 0 },
        ];
        let mut out = [0u32; 3];
        assert!(convert_dib_row_to_bgra32(&[0, 1, 99], &mut out, 8, BI_RGB, [0; 3], &palette));
        assert_eq!(out, [0xFF30_2010, 0xFFCC_BBAA, 0xFF00_0000]);

        // 16bpp RGB555 (BI_RGB): pure red=0x7C00, pure green=0x03E0, pure blue=0x001F
        let mut row16 = Vec::new();
        for px in [0x7C00u16, 0x03E0, 0x001F] {
            row16.extend_from_slice(&px.to_le_bytes());
        }
        assert!(convert_dib_row_to_bgra32(&row16, &mut out, 16, BI_RGB, [0; 3], &[]));
        assert_eq!(out, [0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF]);

        // 16bpp RGB565 (BI_BITFIELDS): pure red=0xF800, pure green=0x07E0, pure blue=0x001F
        let mut row565 = Vec::new();
        for px in [0xF800u16, 0x07E0, 0x001F] {
            row565.extend_from_slice(&px.to_le_bytes());
        }
        assert!(convert_dib_row_to_bgra32(
            &row565,
            &mut out,
            16,
            BI_BITFIELDS,
            [0xF800, 0x07E0, 0x001F],
            &[]
        ));
        assert_eq!(out, [0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF]);

        // 32bpp BGRX -> opaque BGRA32
        let row32 = [0x11, 0x22, 0x33, 0x00, 0xFF, 0x00, 0x80, 0x00];
        let mut out2 = [0u32; 2];
        assert!(convert_dib_row_to_bgra32(&row32, &mut out2, 32, BI_RGB, [0; 3], &[]));
        assert_eq!(out2, [0xFF33_2211, 0xFF80_00FF]);
    }

    #[test]
    fn fill_rect_converts_colorref_and_clips() {
        let mut surf = GdiSurface::new(5, 5, true).unwrap();
        // Fill (-2, 1) to (3, 4) with COLORREF 0x0011_2233 (R=0x33, G=0x22, B=0x11)
        assert!(fill_rect(
            &mut surf,
            RECT { left: -2, top: 1, right: 3, bottom: 4 },
            0x0011_2233
        ));
        let expected = 0xFF33_2211;
        assert_eq!(surf.get_pixel(0, 0), Some(0xFF00_0000));
        assert_eq!(surf.get_pixel(0, 1), Some(expected));
        assert_eq!(surf.get_pixel(2, 3), Some(expected));
        assert_eq!(surf.get_pixel(3, 1), Some(0xFF00_0000));
        assert_eq!(surf.get_pixel(2, 4), Some(0xFF00_0000));
    }

    #[test]
    fn gdi_state_select_delete_and_stock_object_protection() {
        let mut gdi = GdiState::new();

        // Stock objects exist and cannot be deleted.
        let white_br = gdi.get_stock_object(WHITE_BRUSH);
        let null_br = gdi.get_stock_object(NULL_BRUSH);
        let black_br = gdi.get_stock_object(BLACK_BRUSH);
        assert_ne!(white_br, 0);
        assert_ne!(null_br, 0);
        assert_ne!(black_br, 0);
        assert_eq!(gdi.get_object_type(white_br), OBJ_BRUSH);
        assert_eq!(gdi.delete_object(white_br), DeleteObjectOutcome::StockProtected);
        assert_eq!(gdi.get_object_type(white_br), OBJ_BRUSH);

        // Window DC vs Memory DC
        let hwnd = 0x0001_0000;
        let wdc = gdi.get_dc(hwnd, 8, 8);
        let mdc = gdi.create_compatible_dc(wdc);
        assert_eq!(gdi.get_object_type(wdc), OBJ_DC);
        assert_eq!(gdi.get_object_type(mdc), OBJ_MEMDC);

        // Create bitmap, select into memdc (succeeds) vs wdc (rejected)
        let bmp = gdi.create_compatible_bitmap(wdc, 8, 8);
        assert_eq!(gdi.get_object_type(bmp), OBJ_BITMAP);
        assert_eq!(gdi.select_object(wdc, bmp), 0);
        let prev_bmp = gdi.select_object(mdc, bmp);
        assert_ne!(prev_bmp, 0);
        assert_eq!(gdi.get_current_object(mdc, OBJ_BITMAP), bmp);

        // Draw into memdc with FillRect, BitBlt to window DC, verify snapshot
        let red_br = gdi.create_solid_brush(0x0000_00FF);
        assert!(gdi.fill_rect_dc(
            mdc,
            RECT { left: 1, top: 1, right: 5, bottom: 5 },
            red_br
        ));
        assert!(gdi.bit_blt(wdc, 2, 2, 4, 4, mdc, 1, 1, SRCCOPY));
        let snap = gdi.snapshot_window_surface(hwnd).unwrap();
        assert_eq!(snap.width, 8);
        assert_eq!(snap.height, 8);
        assert_eq!(snap.bgra.chunks_exact(4).nth(2 * 8 + 2).unwrap(), [0, 0, 255, 255]);
        assert_eq!(snap.bgra.chunks_exact(4).nth(5 * 8 + 5).unwrap(), [0, 0, 255, 255]);
        assert_eq!(snap.bgra.chunks_exact(4).nth(0).unwrap(), [0, 0, 0, 255]);

        // Delete dynamic objects & DC
        assert_eq!(
            gdi.delete_object(red_br),
            DeleteObjectOutcome::Deleted { dib_bits_ptr: None }
        );
        assert_eq!(gdi.get_object_type(red_br), 0);
        assert_eq!(
            gdi.delete_object(bmp),
            DeleteObjectOutcome::Deleted { dib_bits_ptr: None }
        );
        assert!(gdi.delete_dc(mdc));
        assert!(gdi.release_dc(hwnd, wdc));
        assert_eq!(gdi.get_object_type(mdc), 0);
        assert_eq!(gdi.get_object_type(wdc), 0);
    }

    #[test]
    fn dib_section_bidirectional_sync_roundtrip() {
        let stride = dib_row_stride(3, 24).unwrap();
        assert_eq!(stride, 12);
        let meta = DibSectionMeta {
            bits_ptr: 0xDEAD_BEEF,
            byte_len: stride * 2,
            stride,
            bpp: 24,
            compression: BI_RGB,
            bitfields: [0; 3],
            palette: Vec::new(),
            top_down: false, // bottom-up
        };
        let mut surf = GdiSurface::new_dib_section(3, 2, meta).unwrap();
        // Write bottom-up bytes: row 0 (bottom) = green, row 1 (top) = red
        let mut guest_buf = vec![0u8; stride * 2];
        guest_buf[0..3].copy_from_slice(&[0, 255, 0]);
        guest_buf[stride..stride + 3].copy_from_slice(&[0, 0, 255]);
        assert!(surf.sync_from_dib_bytes(&guest_buf));
        assert_eq!(surf.get_pixel(0, 0), Some(0xFFFF_0000)); // top
        assert_eq!(surf.get_pixel(0, 1), Some(0xFF00_FF00)); // bottom

        // Mutate top-right pixel via GDI and sync back to bottom-up guest bytes
        assert!(surf.set_pixel(2, 0, 0xFF12_3456));
        let mut out_buf = vec![0u8; stride * 2];
        assert!(surf.sync_to_dib_bytes(&mut out_buf));
        // Top row is memory row 1, pixel 2 at offset stride + 6
        assert_eq!(&out_buf[stride + 6..stride + 9], &[0x56, 0x34, 0x12]);
    }

    #[test]
    fn get_and_set_dibits_roundtrip_and_banded_transfer() {
        let mut src = GdiSurface::new(3, 4, true).unwrap();
        for y in 0..4i32 {
            for x in 0..3i32 {
                let r = (x as u32) * 80;
                let g = (y as u32) * 60;
                let b = 0x40u32;
                src.set_pixel(x, y, 0xFF00_0000 | (r << 16) | (g << 8) | b);
            }
        }
        let stride = dib_row_stride(3, 24).unwrap();
        let hdr = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: 3,
            biHeight: 4, // bottom-up
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            ..Default::default()
        };
        // Extract middle 2 scanlines (start_scan = 1, c_lines = 2 -> visual rows 2 and 1)
        let mut band = vec![0u8; stride * 2];
        assert_eq!(get_dibits_from_surface(&src, 1, 2, &mut band, &hdr, [0; 3], &[]), 2);

        let mut dst = GdiSurface::new(3, 4, true).unwrap();
        let written = set_dibits_to_surface(
            &mut dst, 0, 0, 3, 4, 0, 0, 1, 2, &band, &hdr, [0; 3], &[],
        );
        assert_eq!(written, 2);
        // Visual rows 1 and 2 match src; rows 0 and 3 remain black
        assert_eq!(dst.get_pixel(0, 0), Some(0xFF00_0000));
        for x in 0..3i32 {
            assert_eq!(dst.get_pixel(x, 1), src.get_pixel(x, 1));
            assert_eq!(dst.get_pixel(x, 2), src.get_pixel(x, 2));
        }
        assert_eq!(dst.get_pixel(0, 3), Some(0xFF00_0000));
    }

    #[test]
    fn window_from_dc_distinguishes_desktop_window_memory_and_released_dcs() {
        let mut state = GdiState::new();
        let screen = state.get_dc(0, 64, 32);
        let app = state.get_dc(17, 16, 16);
        let memory = state.create_compatible_dc(screen);
        assert_eq!(state.window_from_dc(screen), Some(crate::window::DESKTOP_WINDOW));
        assert_eq!(state.window_from_dc(app), Some(17));
        assert_eq!(state.window_from_dc(memory), None);
        assert!(state.release_dc(0, screen));
        assert_eq!(state.window_from_dc(screen), None);
        state.forget_window(17);
        assert_eq!(state.window_from_dc(app), None);
    }

    #[test]
    fn logfont_abi_layout() {
        assert_eq!(size_of::<LOGFONTA>(), 60);
        assert_eq!(size_of::<LOGFONTW>(), 92);
        assert_eq!(offset_of!(LOGFONTA, lfWeight), 16);
        assert_eq!(offset_of!(LOGFONTW, lfItalic), 20);
        assert_eq!(offset_of!(LOGFONTW, lfCharSet), 23);
        assert_eq!(offset_of!(LOGFONTA, lfFaceName), 28);
        assert_eq!(offset_of!(LOGFONTW, lfFaceName), 28);
    }

    #[test]
    fn get_object_font_preserves_logical_attributes() {
        let mut gdi = GdiState::new();
        let dc = gdi.get_dc(1, 8, 8);
        let font = gdi.create_font_with_info(FontInfo {
            weight: 700,
            italic: true,
            underline: true,
            strikeout: true,
            charset: 204,
            ..FontInfo::new(-19, "Arial")
        });
        assert_eq!(gdi.get_object_type(font), OBJ_FONT);
        assert_eq!(gdi.select_object(dc, font), stock_handle(SYSTEM_FONT));
        assert_eq!(gdi.get_current_object(dc, OBJ_FONT), font);
        assert_eq!(gdi.font_size(dc), Some(19));
        let Some(GdiObjectInfo::Font(lf)) = gdi.get_object_info(font, false) else {
            panic!("missing LOGFONTW");
        };
        assert_eq!((lf.lfHeight, lf.lfWeight, lf.lfCharSet), (-19, 700, 204));
        assert_eq!((lf.lfItalic, lf.lfUnderline, lf.lfStrikeOut), (1, 1, 1));
        assert_eq!(&lf.lfFaceName[..6], &[65, 114, 105, 97, 108, 0]);
        let ansi = lf.ansi();
        assert_eq!(&ansi.lfFaceName[..6], b"Arial\0");
        assert_eq!((ansi.lfHeight, ansi.lfWeight, ansi.lfItalic, ansi.lfCharSet), (-19, 700, 1, 204));
        assert_eq!(gdi.delete_object(font), DeleteObjectOutcome::Deleted { dib_bits_ptr: None });
        assert_eq!(gdi.get_current_object(dc, OBJ_FONT), stock_handle(SYSTEM_FONT));
        assert_eq!(gdi.get_object_type(font), 0);
        assert_eq!(gdi.get_object_info(font, false), None);
    }

    #[test]
    fn stock_fonts_have_protected_logfonts() {
        let mut gdi = GdiState::new();
        for (index, name) in [
            (DEFAULT_GUI_FONT, "Arial"),
            (SYSTEM_FONT, "Arial"),
            (ANSI_VAR_FONT, "Arial"),
            (DEVICE_DEFAULT_FONT, "Arial"),
            (ANSI_FIXED_FONT, "Courier New"),
            (OEM_FIXED_FONT, "Courier New"),
            (SYSTEM_FIXED_FONT, "Courier New"),
        ] {
            let font = gdi.get_stock_object(index);
            assert_eq!(gdi.get_object_type(font), OBJ_FONT);
            assert_eq!(gdi.delete_object(font), DeleteObjectOutcome::StockProtected);
            let Some(GdiObjectInfo::Font(lf)) = gdi.get_object_info(font, true) else {
                panic!("missing stock font {index}");
            };
            assert_eq!((lf.lfHeight, lf.lfWeight, lf.lfItalic), (-13, 400, 0));
            assert!(lf.lfFaceName.iter().copied().eq(name.encode_utf16().chain(core::iter::repeat(0)).take(32)));
        }
    }

    #[test]
    fn updatecp_uses_logical_position_and_horizontal_alignment() {
        const TA_UPDATECP: u32 = 1;
        const TA_LEFT: u32 = 0;
        const TA_RIGHT: u32 = 2;
        const TA_CENTER: u32 = 6;
        for (align, x) in [(TA_LEFT, 47), (TA_RIGHT, 33), (TA_CENTER, 40)] {
            let mut pos = (40, 5);
            assert_eq!(text_anchor(align, &mut pos, (3, 9), 7), (3, 9));
            assert_eq!(pos, (40, 5));
            let flags = align | TA_UPDATECP | 24; // TA_BASELINE
            assert_eq!(text_anchor(flags, &mut pos, (3, 9), 7), (40, 5));
            assert_eq!(pos, (x, 5));
            assert_eq!(text_anchor(flags, &mut pos, (0, 0), 7), (x, 5));
        }
    }

    #[test]
    fn font_selection_and_deletion_are_dc_local() {
        let mut gdi = GdiState::new();
        let a = gdi.get_dc(1, 8, 8);
        let b = gdi.get_dc(2, 8, 8);
        let font = gdi.create_font(-17);
        assert_eq!(gdi.get_object_type(font), OBJ_FONT);
        assert_eq!(gdi.select_object(a, font), stock_handle(SYSTEM_FONT));
        assert_eq!(gdi.font_size(a), Some(17));
        assert_eq!(gdi.font_size(b), Some(13));
        assert_eq!(gdi.delete_object(font), DeleteObjectOutcome::Deleted { dib_bits_ptr: None });
        assert_eq!(gdi.font_size(a), Some(13));
        assert_eq!(gdi.create_font(i32::MIN), 0);
    }

    #[test]
    fn begin_paint_end_paint_and_get_object_info() {
        let mut gdi = GdiState::new();
        let hwnd = 0x0001_0010;
        let ps = gdi.begin_paint(hwnd, 16, 12).unwrap();
        assert_ne!(ps.hdc, 0);
        assert_eq!(ps.rcPaint, RECT::default());
        assert!(gdi.end_paint(hwnd, ps.hdc));
        assert_eq!(gdi.get_object_type(ps.hdc), 0);

        // Verify GetObject info for bitmap, brush, pen
        let bmp = gdi.create_compatible_bitmap(0, 10, 20);
        match gdi.get_object_info(bmp, false) {
            Some(GdiObjectInfo::Bitmap(b)) => {
                assert_eq!(b.bmWidth, 10);
                assert_eq!(b.bmHeight, 20);
                assert_eq!(b.bmBitsPixel, 32);
                assert_eq!(b.bmWidthBytes, 40);
            }
            other => panic!("expected Bitmap, got {other:?}"),
        }
        let br = gdi.create_solid_brush(0x0012_3456);
        match gdi.get_object_info(br, false) {
            Some(GdiObjectInfo::Brush(lb)) => {
                assert_eq!(lb.lbStyle, BS_SOLID);
                assert_eq!(lb.lbColor, 0x0012_3456);
            }
            other => panic!("expected Brush, got {other:?}"),
        }
        let pen = gdi.create_pen(PS_SOLID, 3, 0x00AA_BBCC);
        match gdi.get_object_info(pen, false) {
            Some(GdiObjectInfo::Pen(lp)) => {
                assert_eq!(lp.lopnWidth.x, 3);
                assert_eq!(lp.lopnColor, 0x00AA_BBCC);
            }
            other => panic!("expected Pen, got {other:?}"),
        }
    }

    #[test]
    fn gradient_axes_triangle_and_clip() {
        assert_eq!(size_of::<TriVertex>(), 16);
        let mut g = GdiState::new();
        let dc = g.get_dc(1, 6, 6);
        let vertices = [
            TriVertex::default(),
            TriVertex {
                x: 4,
                y: 4,
                red: 0xff00,
                ..Default::default()
            },
            TriVertex {
                x: 0,
                y: 4,
                green: 0xff00,
                ..Default::default()
            },
        ];
        let d = g.dcs.get_mut(&dc).unwrap();
        d.origin = (1, 1);
        d.clip = Region::rect(RECT {
            left: 2,
            top: 1,
            right: 5,
            bottom: 5,
        });
        assert!(g.gradient_fill(dc, &vertices, &[0, 1], 0));
        assert_eq!(g.get_pixel_dc(dc, 2, 1), 127);
        assert!(g.gradient_fill(dc, &vertices, &[0, 1], 1));
        assert_eq!(g.get_pixel_dc(dc, 2, 1), 63);
        assert!(g.gradient_fill(dc, &vertices, &[0, 1, 2], 2));
        assert_eq!(g.get_pixel_dc(dc, 1, 2), 0x3f3f);
        assert_eq!(g.get_pixel_dc(dc, 3, 1), 63);
        assert_eq!(
            g.window_surfaces[&1].surface.get_pixel(1, 3),
            Some(0xff000000)
        );
        assert!(!g.gradient_fill(dc, &vertices, &[0, 1, 3], 2));
    }

    #[test]
    fn pen_position_clip_and_saved_dc() {
        let mut g = GdiState::new();
        let dc = g.get_dc(1, 6, 6);
        g.select_object(dc, g.get_stock_object(DC_PEN));
        assert_eq!(g.move_to(dc, -2, 1), Some((0, 0)));
        let d = g.dcs.get_mut(&dc).unwrap();
        d.origin = (1, 1);
        d.dc_pen_color = 0xff;
        d.clip = Region::rect(RECT {
            left: 2,
            top: 1,
            right: 6,
            bottom: 6,
        });
        assert_eq!(d.save(), 1);
        assert!(g.line_to(dc, 3, 1));
        assert_eq!(g.get_pixel_dc(dc, 2, 1), 0xff);
        assert_eq!(g.get_pixel_dc(dc, 3, 1), 0);
        assert_eq!(
            g.window_surfaces[&1].surface.get_pixel(1, 2),
            Some(0xff000000)
        );
        assert!(g.polyline(
            dc,
            &[
                POINT { x: 3, y: 1 },
                POINT { x: 3, y: 3 },
                POINT { x: 1, y: 3 }
            ]
        ));
        assert_eq!(g.get_pixel_dc(dc, 3, 2), 0xff);
        assert_eq!(g.get_pixel_dc(dc, 2, 3), 0xff);
        assert_eq!(g.dcs[&dc].current_pos, (3, 1));
        assert!(g.dcs.get_mut(&dc).unwrap().restore(-1));
        assert_eq!(g.dcs[&dc].current_pos, (-2, 1));
        g.select_object(dc, g.get_stock_object(NULL_PEN));
        assert!(g.line_to(dc, 4, 4));
        assert_eq!(g.get_pixel_dc(dc, 1, 2), 0);
        let pen = g.create_pen(PS_SOLID, 3, 0xff00);
        g.select_object(dc, pen);
        g.move_to(dc, i32::MIN, 2);
        assert!(g.line_to(dc, i32::MAX, 2));
        assert_eq!(g.get_pixel_dc(dc, 2, 3), 0xff00);
    }

    #[test]
    fn device_bitmap_word_alignment_and_transfer() {
        let mut g = GdiState::new();
        let mem = g.create_compatible_dc(0);
        let dc = g.get_dc(1, 3, 2);
        for (depth, bytes) in [
            (1, &[0x80, 0, 0x40, 0][..]),
            (8, &[255, 0, 0, 255]),
            (16, &[255, 127, 0, 0, 0, 0, 255, 127]),
            (24, &[255, 255, 255, 0, 0, 0, 0, 0, 0, 255, 255, 255]),
            (
                32,
                &[255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 0],
            ),
        ] {
            let bitmap = g.create_bitmap(2, 2, depth, Some(bytes));
            assert_ne!(bitmap, 0);
            g.select_object(mem, bitmap);
            assert!(g.bit_blt(dc, 0, 0, 2, 2, mem, 0, 0, SRCCOPY));
            assert_eq!(g.get_pixel_dc(dc, 0, 0), 0xffffff);
            assert_eq!(g.get_pixel_dc(dc, 0, 1), 0);
            assert_eq!(g.get_pixel_dc(dc, 1, 1), 0xffffff);
        }
        assert_eq!(g.create_bitmap(2, 2, 1, Some(&[1])), 0);
        assert_ne!(g.create_bitmap(2, 2, 1, None), 0);
    }

    #[test]
    fn bitmap_alpha_survives_selection_and_blending() {
        let mut g = GdiState::new();
        let mem = g.create_compatible_dc(0);
        let dc = g.get_dc(1, 1, 1);
        let bitmap = g.create_bitmap(1, 1, 32, Some(&[0, 0, 128, 128]));
        g.select_object(mem, bitmap);
        g.set_pixel_dc(dc, 0, 0, 0xff0000);
        let area = [0, 0, 1, 1];
        let blend = Transfer::Alpha { constant: 255, per_pixel: true };
        assert!(g.transfer(dc, area, mem, area, blend));
        assert_eq!(g.get_pixel_dc(dc, 0, 0), 0x7f0080);
    }

    #[test]
    fn dib_preserves_alpha_but_window_snapshot_is_opaque() {
        let meta = DibSectionMeta {
            bits_ptr: 1,
            byte_len: 8,
            stride: 4,
            bpp: 32,
            compression: BI_RGB,
            bitfields: [0; 3],
            palette: Vec::new(),
            top_down: false,
        };
        let mut surface = GdiSurface::new_dib_section(1, 2, meta).unwrap();
        let raw = [1, 2, 3, 4, 5, 6, 7, 8];
        assert!(surface.sync_from_dib_bytes(&raw));
        assert_eq!(surface.pixels[0], 0x08070605);
        let mut out = [0; 8];
        assert!(surface.sync_to_dib_bytes(&mut out));
        assert_eq!(out, raw);
        let mut g = GdiState::new();
        g.get_dc(1, 1, 1);
        assert!(!g.window_surface_drawn(1));
        g.window_surfaces.get_mut(&1).unwrap().surface.pixels[0] = 0x01020304;
        assert_eq!(g.snapshot_window_surface(1).unwrap().bgra, [4, 3, 2, 255]);
        assert!(g.surface_mut(SurfaceTarget::Window(1)).is_some());
        assert!(g.window_surface_drawn(1));
    }
}
