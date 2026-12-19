//! System font metrics and coverage for Win64 text runs.
use super::{
    Point, Present, Rect, callback, copy, draw, draw_dc, gdi, get, guest_array, kernel, put, rt,
    win64_fn,
};
use alloc::{collections::BTreeMap, vec, vec::Vec};
use aluminos_font::Font;
use aluminos_scene::Color;
use gdi::{Glyph, INVALID, Metrics, Run};
use spin::Once;

fn face() -> Option<&'static Font> {
    static FACE: Once<Option<Font>> = Once::new();
    FACE.call_once(|| Font::embedded().ok()).as_ref()
}

pub(crate) fn create(height: i32) -> u64 {
    gdi::create_font(height)
}

pub(crate) fn create_font_info(
    height: i32,
    weight: i32,
    italic: bool,
    underline: bool,
    strikeout: bool,
    charset: u8,
    face: &str,
) -> u64 {
    if weight == 400 && !italic && !underline && !strikeout && charset == 0 && face == "Arial" {
        return create(height);
    }
    gdi::create_font_info(height, weight, italic, underline, strikeout, charset, face)
}

pub(crate) fn align(hdc: u64, align: u32) -> u32 {
    gdi::set_text_align(hdc, align)
}

fn font_size(dc: u64) -> Option<u16> {
    let px = gdi::font_size(dc);
    (px > 0).then_some(px as u16)
}

pub(crate) fn metrics(hdc: u64) -> Option<(i32, i32, i32)> {
    let px = font_size(hdc)?;
    if let Some(g) = aluminos_font::atlas::lookup(' ', px) {
        return Some((g.ascent + g.descent, g.ascent, px.into()));
    }
    let line = face()?.draw_line("", px, Color::rgba(0, 0, 0, 0), 1).ok()?;
    Some((
        line.metrics.height as i32 - 2,
        line.metrics.baseline - 1,
        i32::from(px),
    ))
}

fn measure(dc: u64) -> Option<Metrics> {
    let (height, baseline, px) = metrics(dc)?;
    Some(Metrics {
        height,
        baseline,
        px,
    })
}

fn character(font: &Font, code: u32, px: u16) -> Option<(Glyph, char)> {
    let mut ch = char::from_u32(code).unwrap_or('?');
    if ch.is_control() {
        ch = ' ';
    }
    let [a, b, c] = font
        .spacing(ch, px)
        .or_else(|_| {
            ch = '?';
            font.spacing(ch, px)
        })
        .ok()?;
    Some((
        Glyph {
            code,
            id: font.glyph_index(ch).into(),
            a,
            b,
            c,
            advance: a + b + c,
            ..Glyph::default()
        },
        ch,
    ))
}

fn char_widths(dc: u64, first: u32, last: u32, out: u64, abc: bool) -> bool {
    if out == 0 || last < first || last > 0xffff {
        return false;
    }
    let (Some(font), Some(px)) = (face(), font_size(dc)) else {
        return false;
    };
    let mut glyphs = Vec::with_capacity((last - first + 1) as usize);
    for code in first..=last {
        let glyph = if abc {
            let ch = char::from_u32(code).unwrap_or('\u{fffd}');
            let [a, b, c] = font
                .spacing(ch, px)
                .or_else(|_| font.spacing('?', px))
                .unwrap_or_default();
            Glyph {
                a,
                b,
                c,
                ..Glyph::default()
            }
        } else {
            let Some((g, _)) = character(font, code, px) else {
                return false;
            };
            g
        };
        glyphs.push(glyph);
    }
    let mut values = vec![0; glyphs.len() * if abc { 3 } else { 1 }];
    gdi::char_widths(&glyphs, abc, &mut values) && copy(out, &values)
}

pub(crate) fn widths(hdc: u64, first: u32, last: u32, out: u64) -> i32 {
    i32::from(char_widths(hdc, first, last, out, true))
}

pub(crate) fn advances(hdc: u64, first: u32, last: u32, out: u64) -> u32 {
    u32::from(char_widths(hdc, first, last, out, false))
}

pub(crate) fn indices(hdc: u64, ptr: u64, count: i32, out: u64, flags: u32) -> u32 {
    if out == 0 || font_size(hdc).is_none() {
        return INVALID;
    }
    let Some(font) = face() else { return INVALID };
    let Some(units) = guest_array::<u16>(ptr, count as u32) else {
        return INVALID;
    };
    let glyphs: Vec<_> = units
        .into_iter()
        .map(|u| Glyph {
            id: char::from_u32(u.into()).map_or(0, |c| font.glyph_index(c).into()),
            ..Glyph::default()
        })
        .collect();
    let mut ids = vec![0; glyphs.len()];
    let n = gdi::glyph_indices(&glyphs, flags, &mut ids);
    if n != INVALID && copy(out, &ids) {
        n
    } else {
        INVALID
    }
}

fn indexed_glyph(font: &Font, id: u16, px: u16) -> Option<Glyph> {
    let m = font.glyph_metrics(id, px.into()).ok()?;
    Some(Glyph {
        id: id.into(),
        code: id.into(),
        left: m.left,
        top: m.top,
        width: m.width as i32,
        height: m.height as i32,
        advance: (m.advance + 0.5) as i32,
        ..Glyph::default()
    })
}

pub(crate) fn outline(hdc: u64, ch: u32, fmt: u32, gm: u64, size: u32, buf: u64) -> u32 {
    let (Some(font), Some(px)) = (face(), font_size(hdc)) else {
        return INVALID;
    };
    let id = if fmt & 0x80 != 0 {
        let Ok(id) = u16::try_from(ch) else {
            return INVALID;
        };
        id
    } else {
        let Some(c) = char::from_u32(ch) else {
            return INVALID;
        };
        font.glyph_index(c)
    };
    let Some(glyph) = indexed_glyph(font, id, px) else {
        return INVALID;
    };
    let mut fields = [0; 20];
    if !gdi::glyph_metrics(glyph, &mut fields) || !put(gm, fields) {
        return INVALID;
    }
    let n = gdi::glyph_outline(glyph, fmt, &[], &mut []);
    if buf == 0 || size == 0 || n == 0 || n == INVALID {
        return n;
    }
    if size < n {
        return INVALID;
    }
    let Ok(mask) = font.glyph_coverage(id, px.into(), false) else {
        return INVALID;
    };
    let mut bytes = vec![0; n as usize];
    if gdi::glyph_outline(glyph, fmt, &mask, &mut bytes) == n && copy(buf, &bytes) {
        n
    } else {
        INVALID
    }
}

fn decode(ptr: u64, count: u32, wide: bool, indexed: bool) -> Option<Vec<u32>> {
    if count > 65536 {
        return None;
    }
    let mut codes = vec![0; count as usize];
    let n = if wide || indexed {
        gdi::decode_units(&guest_array(ptr, count)?, indexed, &mut codes)
    } else {
        gdi::decode_ansi(&guest_array(ptr, count)?, &mut codes)
    };
    if n > codes.len() {
        return None;
    }
    codes.truncate(n);
    Some(codes)
}

#[derive(Default)]
struct Glyphs {
    glyphs: Vec<Glyph>,
    mask: Vec<u8>,
}

impl Glyphs {
    fn build(codes: &[u32], m: Metrics, indexed: bool, paint: bool) -> Option<Self> {
        let mut run = Self::default();
        run.fill(codes, m, indexed, paint, &mut BTreeMap::new())?;
        Some(run)
    }

    fn fill(&mut self, codes: &[u32], m: Metrics, indexed: bool, paint: bool,
            cache: &mut BTreeMap<u32, Glyph>) -> Option<()> {
        let px = m.px as u16;
        let run = self;
        run.glyphs.clear();
        for &code in codes {
            if let Some(&g) = cache.get(&code) {
                run.glyphs.push(g);
                continue;
            }
            if !indexed && let Some(g) = char::from_u32(code).and_then(|ch| aluminos_font::atlas::lookup(ch, px)) {
                let mut glyph = Glyph {
                    id: g.id.into(), code, advance: g.advance,
                    a: g.left, b: g.width, c: g.advance - g.left - g.width,
                    ..Glyph::default()
                };
                if paint {
                    glyph.left = g.left;
                    glyph.top = g.top;
                    glyph.width = g.width;
                    glyph.height = g.height;
                    glyph.offset = run.mask.len();
                    run.mask.extend_from_slice(g.pixels);
                }
                cache.insert(code, glyph);
                run.glyphs.push(glyph);
                continue;
            }
            let font = face()?;
            let mut glyph = if indexed {
                indexed_glyph(font, code as u16, px)?
            } else {
                let (mut g, ch) = character(font, code, px)?;
                if paint && g.id == 0 {
                    // The embedded CJK face supplies RGBA lines with a one-pixel inset.
                    let mut utf8 = [0; 4];
                    let frame = font
                        .draw_line(
                            ch.encode_utf8(&mut utf8),
                            px,
                            Color::rgba(255, 255, 255, 255),
                            px as u32 * 2 + 2,
                        )
                        .ok()?
                        .frame;
                    g.left = -1;
                    g.top = -1 - m.baseline;
                    g.width = frame.width() as i32;
                    g.height = frame.height() as i32;
                    g.offset = run.mask.len();
                    run.mask
                        .try_reserve(g.width as usize * g.height as usize)
                        .ok()?;
                    for row in frame.bytes().chunks_exact(frame.stride()) {
                        run.mask
                            .extend(row.chunks_exact(4).take(g.width as usize).map(|p| p[3]));
                    }
                } else if paint {
                    let ink = indexed_glyph(font, g.id as u16, px)?;
                    g = Glyph {
                        code,
                        advance: g.advance,
                        ..ink
                    };
                }
                g
            };
            if paint && (indexed || glyph.id != 0) {
                glyph.offset = run.mask.len();
                let mask = font
                    .glyph_coverage(glyph.id as u16, px.into(), false)
                    .ok()?;
                run.mask.try_reserve(mask.len()).ok()?;
                run.mask.extend_from_slice(&mask);
            }
            cache.insert(code, glyph);
            run.glyphs.push(glyph);
        }
        Some(())
    }

    fn run<'a>(&'a self, dx: &'a [i32]) -> Run<'a> {
        Run {
            glyphs: &self.glyphs,
            mask: &self.mask,
            dx,
        }
    }
}

pub(crate) fn extent(hdc: u64, ptr: u64, count: i32, out: u64, wide: bool) -> i32 {
    if out == 0 || !(0..=8192).contains(&count) {
        return 0;
    }
    let Some(m) = measure(hdc) else { return 0 };
    let Some(codes) = decode(ptr, count as u32, wide, false) else {
        return 0;
    };
    let Some(text) = Glyphs::build(&codes, m, false, false) else {
        return 0;
    };
    i32::from(put(out, gdi::text_extent(m, &text.glyphs)))
}

#[allow(clippy::too_many_arguments)]
// One paint DC and selected font for the viewport. Glyph offsets remain
// relative to the same coverage buffer across all visible rows.
pub(super) fn paint_lines(dc: u64) -> impl FnMut(i32, i32, &[u16]) {
    let metrics = measure(dc);
    let mut codes = Vec::new();
    let mut cache = BTreeMap::new();
    let mut run = Glyphs::default();
    move |x, y, line| {
        let Some(m) = metrics else { return };
        codes.resize(line.len(), 0);
        let n = gdi::decode_units(line, false, &mut codes);
        if n <= codes.len() && run.fill(&codes[..n], m, false, true, &mut cache).is_some() {
            gdi::draw_text(dc, m, run.run(&[]), Point { x, y }, Rect::default(), 0, false);
        }
    }
}

pub(crate) fn out(
    hdc: u64,
    x: i32,
    y: i32,
    flags: u32,
    rect: u64,
    ptr: u64,
    count: u32,
    dx: u64,
    wide: bool,
) -> i32 {
    if count == 0 && flags & 2 == 0 {
        return i32::from(gdi::font_size(hdc) > 0);
    }
    if count > 8192 || flags & 0x2000 != 0 {
        return 0;
    }
    let area = if flags & 6 != 0 {
        let Some(r) = get(rect) else { return 0 };
        r
    } else {
        Rect::default()
    };
    let Some(m) = measure(hdc) else { return 0 };
    let indexed = flags & 0x10 != 0;
    let Some(codes) = decode(ptr, count, wide, indexed) else {
        return 0;
    };
    let Some(text) = Glyphs::build(&codes, m, indexed, true) else {
        return 0;
    };
    let Some(spacing) = guest_array(dx, if dx == 0 { 0 } else { count }) else {
        return 0;
    };
    draw_dc(hdc, |_| {
        gdi::draw_text(
            hdc,
            m,
            text.run(&spacing),
            Point { x, y },
            area,
            flags,
            false,
        )
        .height
            > 0
    })
}

pub(crate) fn enumerate(hdc: u64, lf: u64, proc: u64, param: u64, flags: u32, teb: u64) -> i32 {
    if proc == 0 || flags != 0 || teb == 0 {
        return 0;
    }
    let Some(filter) = get::<[u8; 60]>(lf) else {
        return 0;
    };
    let Some(m) = measure(hdc) else { return 0 };
    let mut data = [0; 288];
    let entry = rt::alloc(data.len(), true);
    if entry == 0 {
        return 0;
    }
    let mut result = 0;
    let mut index = 0;
    while gdi::enum_font(m, &filter, index, &mut data) {
        if !copy(entry, &data) {
            result = 0;
            break;
        }
        result = callback(proc, [entry, entry + 188, 4, param], teb) as i32;
        if result == 0 {
            break;
        }
        index += 1;
    }
    rt::free(entry);
    result
}

fn formatted(dc: u64, ptr: u64, count: i32, rect: u64, flags: u32, wide: bool) -> i32 {
    let Some(area) = get(rect) else { return 0 };
    let Some(m) = measure(dc) else { return 0 };
    let count = if count == -1 {
        let mut n = 0u32;
        while n < 32768 {
            let end = if wide {
                ptr.checked_add(u64::from(n) * 2)
                    .and_then(get::<u16>)
                    .map(|v| v == 0)
            } else {
                ptr.checked_add(u64::from(n))
                    .and_then(get::<u8>)
                    .map(|v| v == 0)
            };
            match end {
                Some(true) => break,
                Some(false) => n += 1,
                None => return 0,
            }
        }
        n
    } else {
        count as u32
    };
    let Some(codes) = decode(ptr, count, wide, false) else {
        return 0;
    };
    let calc = flags & 0x400 != 0;
    let Some(text) = Glyphs::build(&codes, m, false, !calc) else {
        return 0;
    };
    let render = || gdi::draw_text(dc, m, text.run(&[]), Point::default(), area, flags, true);
    if calc {
        let result = render();
        if result.height > 0 && put(rect, result.area) {
            result.height
        } else {
            0
        }
    } else {
        draw(dc, Present::OutsidePaint, |_| render().height)
    }
}

pub(crate) fn draw_text(hdc: u64, ptr: u64, count: i32, rect: u64, format: u32) -> i32 {
    formatted(hdc, ptr, count, rect, format, true)
}

fn text_metrics(dc: u64, ptr: u64, wide: bool) -> i32 {
    let Some(m) = measure(dc) else { return 0 };
    let mut bytes = [0; 60];
    let out = &mut bytes[..if wide { 60 } else { 56 }];
    i32::from(gdi::text_metrics(m, wide, out) && copy(ptr, out))
}

win64_fn! {
pub(crate) fn CreateFontIndirectA(ptr: u64) -> u64 {
    kernel(|_| get::<[u8; 60]>(ptr).map_or(0, |lf| gdi::create_font_indirect(&lf, false)))
}
pub(crate) fn CreateFontIndirectW(ptr: u64) -> u64 {
    kernel(|_| get::<[u8; 92]>(ptr).map_or(0, |lf| gdi::create_font_indirect(&lf, true)))
}
pub(crate) fn TextOutA(dc: u64, x: i32, y: i32, ptr: u64, count: i32) -> i32 {
    kernel(|_| out(dc, x, y, 0, 0, ptr, count as u32, 0, false))
}
pub(crate) fn DrawTextA(dc: u64, ptr: u64, count: i32, rect: u64, format: u32) -> i32 {
    kernel(|_| formatted(dc, ptr, count, rect, format, false))
}
pub(crate) fn GetTextMetricsA(dc: u64, ptr: u64) -> i32 { kernel(|_| text_metrics(dc, ptr, false)) }
pub(crate) fn GetTextMetricsW(dc: u64, ptr: u64) -> i32 { kernel(|_| text_metrics(dc, ptr, true)) }
}
