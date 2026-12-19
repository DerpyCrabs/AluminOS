#![no_std]
#![forbid(unsafe_code)]
//! Owned system text rasterization; no editor, IME, clipboard or window policy.
extern crate alloc;
pub mod atlas;
use alloc::vec::Vec;
use aluminos_scene::{Color, Frame, Rect};
use core::ops::Range;

pub const EMBEDDED_FONT: &[u8] = include_bytes!("../../../resources/fonts/DejaVuSans.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidFont,
    InvalidSize,
    LimitExceeded,
    ControlCharacter,
    MissingGlyph,
    InvalidMetrics,
    NoSpace,
    Frame(aluminos_scene::Error),
}
pub type Result<T> = core::result::Result<T, Error>;

/// Parsed trusted font. Construct once and reuse; parsing eagerly allocates.
/// Parsing is not a sandbox or a bound on third-party parser allocations.
/// Do not pass untrusted downloadable/application fonts to this system route.
pub struct Font(fontdue::Font, bool);

// AluminOS CJK Bitmap: OFL-1.1 derivative of pinned GNU Unifont. Each record is
// width (0=absent, 8 or 16) followed by 16 big-endian bitmap rows. No heap cache.
const CJK: &[u8; 970992] = include_bytes!("../../../resources/fonts/cjk/aluminos-cjk-bitmap.bin");
fn cjk_glyph(ch: char) -> Option<&'static [u8]> {
    let code = ch as u32;
    let index = match code {
        0x3000..=0x9fff => code - 0x3000,
        0xf900..=0xfaff => 0x7000 + code - 0xf900,
        0xff00..=0xffef => 0x7200 + code - 0xff00,
        _ => return None,
    } as usize;
    let record = &CJK[index * 33..(index + 1) * 33];
    matches!(record[0], 8 | 16).then_some(record)
}

/// UTF-8 byte offset and pixel x of each scalar boundary, including end of line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub byte: usize,
    pub x: i32,
}

/// Logical positions are not clipped to the output viewport. They describe the
/// exact input string: the caller assembles preedit text and maps editor offsets.
/// No grapheme, bidi, shaping or kerning support is implied.
pub struct LineMetrics {
    boundaries: Vec<Boundary>,
    pub baseline: i32,
    pub height: u32,
}
impl LineMetrics {
    pub fn boundaries(&self) -> &[Boundary] {
        &self.boundaries
    }
    pub fn caret_x(&self, byte: usize) -> Option<i32> {
        self.boundaries
            .binary_search_by_key(&byte, |b| b.byte)
            .ok()
            .map(|i| self.boundaries[i].x)
    }
    /// Logical full-line rectangle for a selection or preedit byte range.
    /// Invalid/non-boundary/reversed offsets return None; empty ranges are legal.
    pub fn range_rect(&self, range: Range<usize>) -> Option<Rect> {
        if range.start > range.end {
            return None;
        }
        let start = self.caret_x(range.start)?;
        let end = self.caret_x(range.end)?;
        Some(Rect {
            x: start,
            y: 0,
            width: (end - start) as u32,
            height: self.height,
        })
    }
    pub fn underline_rect(&self, range: Range<usize>) -> Option<Rect> {
        let mut rect = self.range_rect(range)?;
        rect.y = (self.baseline + 1).min(self.height as i32 - 1);
        rect.height = 1;
        Some(rect)
    }
}
pub struct Line {
    pub frame: Frame,
    pub metrics: LineMetrics,
}

/// Ink rectangle relative to the baseline in top-down pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphMetrics {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub advance: f32,
}

impl Font {
    pub fn embedded() -> Result<Self> {
        let mut font = Self::parse(EMBEDDED_FONT)?;
        font.1 = true;
        Ok(font)
    }

    /// Parse a trusted TTF/OTF. Allocation failure inside fontdue follows the
    /// global allocator policy; the parser is not fallibly allocating throughout.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .map(|font| Self(font, false))
            .map_err(|_| Error::InvalidFont)
    }

    pub fn units_per_em(&self) -> u16 {
        self.0.units_per_em() as u16
    }

    pub fn glyph_metrics(&self, id: u16, px: f32) -> Result<GlyphMetrics> {
        if id >= self.0.glyph_count() { return Err(Error::MissingGlyph); }
        if !(0.0 < px && px <= 16384.0) { return Err(Error::InvalidSize); }
        let m = self.0.metrics_indexed(id, px);
        validate_glyph(&m)?;
        Ok(GlyphMetrics {
            left: m.xmin,
            top: m.ymin.checked_add(m.height as i32).and_then(i32::checked_neg)
                .ok_or(Error::InvalidMetrics)?,
            width: m.width,
            height: m.height,
            advance: m.advance_width,
        })
    }

    /// One grayscale byte or three horizontal coverage samples per pixel.
    pub fn glyph_coverage(&self, id: u16, px: f32, lcd: bool) -> Result<Vec<u8>> {
        let m = self.glyph_metrics(id, px)?;
        if m.width.saturating_mul(m.height) > 1024 * 1024 {
            return Err(Error::LimitExceeded);
        }
        if m.width == 0 || m.height == 0 { return Ok(Vec::new()); }
        Ok(if lcd {
            self.0.rasterize_indexed_subpixel(id, px).1
        } else {
            self.0.rasterize_indexed(id, px).1
        })
    }

    /// Glyph ID in the source font. Zero is the missing-glyph entry.
    pub fn glyph_index(&self, ch: char) -> u16 {
        self.0.lookup_glyph_index(ch)
    }

    /// Integer left bearing, ink width and trailing space in device pixels.
    /// No glyph bitmap is allocated when a caller is measuring text.
    pub fn spacing(&self, ch: char, size: u16) -> Result<[i32; 3]> {
        if size == 0 { return Err(Error::InvalidSize); }
        if !self.0.has_glyph(ch) {
            let record = cjk_glyph(ch).filter(|_| self.1).ok_or(Error::MissingGlyph)?;
            return Ok([0, (u32::from(record[0]) * u32::from(size)).div_ceil(16) as i32, 0]);
        }
        let m = self.0.metrics(ch, f32::from(size));
        validate_glyph(&m)?;
        let advance = (m.advance_width + 0.5) as i32;
        let width = m.width as i32;
        let trailing = advance.checked_sub(m.xmin).and_then(|v| v.checked_sub(width))
            .ok_or(Error::InvalidMetrics)?;
        Ok([m.xmin, width, trailing])
    }

    /// Rasterize one scalar-LTR line at a positive pixels/em size onto RGBA.
    /// Storage follows real allocation/coordinate admission. One-pixel left/top
    /// inset. Overhanging ink is viewport-clipped.
    /// Color is straight RGBA; returned pixels are premultiplied and may be frozen.
    /// Embedded CJK bitmap fallback is used only when the primary glyph is absent.
    /// It scales nearest-neighbor from real 8/16×16 pixels; no shaping is implied.
    /// Missing glyphs and control characters are rejected, never fabricated.
    /// Spaces advance normally. No caching, shaping, kerning, wrapping or ellipsis.
    pub fn draw_line(&self, text: &str, size: u16, color: Color, width: u32) -> Result<Line> {
        if size==0 {
            return Err(Error::InvalidSize);
        }
        if width == 0 || width>i32::MAX as u32 {
            return Err(Error::LimitExceeded);
        }
        let count = text.chars().count();
        let px = f32::from(size);
        let line = self
            .0
            .horizontal_line_metrics(px)
            .ok_or(Error::InvalidMetrics)?;
        if !line.ascent.is_finite()
            || !line.descent.is_finite()
            || !(0.0..=i32::MAX as f32).contains(&line.ascent)
            || !(-(i32::MAX as f32)..=0.0).contains(&line.descent)
        {
            return Err(Error::InvalidMetrics);
        }
        let uses_bitmap = self.1
            && text
                .chars()
                .any(|ch| !self.0.has_glyph(ch) && cjk_glyph(ch).is_some());
        let ascent = if uses_bitmap {
            ceil_positive(line.ascent).max(i32::from(size))
        } else {
            ceil_positive(line.ascent)
        };
        let baseline = ascent.checked_add(1).ok_or(Error::InvalidMetrics)?;
        let height = baseline.checked_add(ceil_positive(-line.descent)).and_then(|n|n.checked_add(1)).ok_or(Error::InvalidMetrics)? as u32;
        // Validate before creating output or invoking a glyph raster allocation.
        for ch in text.chars() {
            if ch.is_control() {
                return Err(Error::ControlCharacter);
            }
            if self.0.has_glyph(ch) {
                validate_glyph(&self.0.metrics(ch, px))?;
            } else if !self.1 || cjk_glyph(ch).is_none() {
                return Err(Error::MissingGlyph);
            }
        }
        let mut boundaries = Vec::new();
        boundaries
            .try_reserve_exact(count.checked_add(1).ok_or(Error::NoSpace)?)
            .map_err(|_| Error::NoSpace)?;
        let mut frame = Frame::new(width, height, width as usize * 4).map_err(Error::Frame)?;
        let mut pen = 1.0f32;
        for (byte, ch) in text.char_indices() {
            let x = (pen + 0.5) as i32;
            boundaries.push(Boundary { byte, x });
            if !self.0.has_glyph(ch) {
                let record = cjk_glyph(ch).ok_or(Error::MissingGlyph)?;
                let advance = (u32::from(record[0]) * u32::from(size)).div_ceil(16);
                let top = baseline - i32::from(size);
                for gy in 0..u32::from(size) {
                    let sy = gy * 16 / u32::from(size);
                    let row = u16::from_be_bytes([
                        record[1 + sy as usize * 2],
                        record[2 + sy as usize * 2],
                    ]);
                    for gx in 0..advance {
                        let sx = gx * u32::from(record[0]) / advance;
                        if row & (0x8000 >> sx) != 0 {
                            let dx = x.saturating_add(gx as i32);
                            let dy = top.saturating_add(gy as i32);
                            if (0..width as i32).contains(&dx) && (0..height as i32).contains(&dy) {
                                blend_pixel(&mut frame, dx as usize, dy as usize, color, 255);
                            }
                        }
                    }
                }
                pen += advance as f32;
                continue;
            }
            let m = self.0.metrics(ch, px);
            let left = x.saturating_add(m.xmin);
            let top = baseline.saturating_sub(m.ymin).saturating_sub(m.height as i32);
            // Keep positions for clipped text, but avoid needless raster allocations.
            if left < width as i32
                && left.saturating_add(m.width as i32) > 0
                && top < height as i32
                && top.saturating_add(m.height as i32) > 0
            {
                let (_, coverage) = self.0.rasterize(ch, px);
                for gy in 0..m.height {
                    let y = top.saturating_add(gy as i32);
                    if !(0..height as i32).contains(&y) {
                        continue;
                    }
                    for gx in 0..m.width {
                        let x = left.saturating_add(gx as i32);
                        if !(0..width as i32).contains(&x) {
                            continue;
                        }
                        blend_pixel(
                            &mut frame,
                            x as usize,
                            y as usize,
                            color,
                            coverage[gy * m.width + gx],
                        );
                    }
                }
            }
            pen += m.advance_width;
        }
        boundaries.push(Boundary {
            byte: text.len(),
            x: (pen + 0.5) as i32,
        });
        Ok(Line {
            frame,
            metrics: LineMetrics {
                boundaries,
                baseline,
                height,
            },
        })
    }
}

fn blend_pixel(frame: &mut Frame, x: usize, y: usize, color: Color, coverage: u8) {
    let alpha = (u32::from(coverage) * u32::from(color.a) + 127) / 255;
    let src = [
        (u32::from(color.r) * alpha + 127) / 255,
        (u32::from(color.g) * alpha + 127) / 255,
        (u32::from(color.b) * alpha + 127) / 255,
        alpha,
    ];
    let offset = y * frame.stride() + x * 4;
    for (dst, src) in frame.bytes_mut()[offset..offset + 4].iter_mut().zip(src) {
        *dst = (src + (u32::from(*dst) * (255 - alpha) + 127) / 255) as u8;
    }
}

fn ceil_positive(value: f32) -> i32 {
    let integer = value as i32;
    integer + i32::from(value > integer as f32)
}
fn validate_glyph(m: &fontdue::Metrics) -> Result<()> {
    if m.width > i32::MAX as usize
        || m.height > i32::MAX as usize
        || m.width.checked_mul(m.height).is_none_or(|n|n>isize::MAX as usize)
        || !m.advance_width.is_finite()
        || !(0.0..=i32::MAX as f32).contains(&m.advance_width)
    {
        return Err(Error::InvalidMetrics);
    }
    Ok(())
}
