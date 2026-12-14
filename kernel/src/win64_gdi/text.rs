//! Counted Win32 text runs on the trusted system face. The same advances
//! drive measurement, character spacing and actual DC output.
#![forbid(unsafe_code)]
use super::{draw_dc, get, put, with_gdi};
use crate::win64_extended::copy;
use alloc::vec::Vec;
use aluminos_font::Font;
use aluminos_scene::Color;
use aluminos_win64::gdi::{
    FontInfo, OPAQUE, RECT, SurfaceTarget, colorref_to_bgra32, fill_clipped, text_anchor,
};
use spin::Once;

fn face() -> Option<&'static Font> {
    static FACE: Once<Option<Font>> = Once::new();
    FACE.call_once(|| Font::embedded().ok()).as_ref()
}

pub(crate) fn create(height: i32) -> u64 {
    with_gdi(|gdi| gdi.create_font(height))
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
    let info = FontInfo {
        weight,
        italic,
        underline,
        strikeout,
        charset,
        ..FontInfo::new(height, face)
    };
    with_gdi(|gdi| gdi.create_font_with_info(info))
}

pub(crate) fn align(hdc: u64, align: u32) -> u32 {
    with_gdi(|gdi| {
        gdi.dcs
            .get_mut(&hdc)
            .map_or(u32::MAX, |dc| core::mem::replace(&mut dc.text_align, align))
    })
}

pub(crate) fn metrics(hdc: u64) -> Option<(i32, i32, i32)> {
    let px = with_gdi(|gdi| gdi.font_size(hdc))?;
    let line = face()?.draw_line("", px, Color::rgba(0, 0, 0, 0), 1).ok()?;
    Some((
        line.metrics.height as i32 - 2,
        line.metrics.baseline - 1,
        i32::from(px),
    ))
}

pub(crate) fn widths(hdc: u64, first: u32, last: u32, out: u64) -> i32 {
    if out == 0 || last < first || last > 0xffff {
        return 0;
    }
    let Some(font) = face() else { return 0 };
    let Some(px) = with_gdi(|gdi| gdi.font_size(hdc)) else {
        return 0;
    };
    for code in first..=last {
        let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
        let abc = font
            .spacing(c, px)
            .or_else(|_| font.spacing('?', px))
            .unwrap_or_default();
        let Some(at) = out.checked_add(u64::from(code - first) * 12) else {
            return 0;
        };
        if !put(at, abc) {
            return 0;
        }
    }
    1
}

pub(crate) fn advances(hdc: u64, first: u32, last: u32, out: u64) -> u32 {
    if first > last || last > 0xffff || out == 0 {
        return 0;
    }
    let Some(px) = with_gdi(|gdi| gdi.font_size(hdc)) else {
        return 0;
    };
    let Some(font) = face() else { return 0 };
    for code in first..=last {
        let c = char::from_u32(code).unwrap_or('?');
        let Some((_, advance)) = character(font, c, px) else {
            return 0;
        };
        let Some(at) = out.checked_add(u64::from(code - first) * 4) else {
            return 0;
        };
        if !put(at, advance) {
            return 0;
        }
    }
    1
}

pub(crate) fn indices(hdc: u64, ptr: u64, count: i32, out: u64, flags: u32) -> u32 {
    if count < 0 || count > 65536 || out == 0 || with_gdi(|gdi| gdi.font_size(hdc)).is_none() {
        return u32::MAX;
    }
    let Some(font) = face() else { return u32::MAX };
    let Some(units) = read_units(ptr, count as u32, true) else {
        return u32::MAX;
    };
    let ids: Vec<_> = units
        .into_iter()
        .map(|u| {
            let id = char::from_u32(u.into()).map_or(0, |c| font.glyph_index(c));
            if id == 0 && flags & 1 != 0 {
                0xffff
            } else {
                id
            }
        })
        .collect();
    if copy(out, &ids) {
        count as u32
    } else {
        u32::MAX
    }
}

pub(crate) fn outline(hdc: u64, ch: u32, fmt: u32, gm: u64, size: u32, buf: u64) -> u32 {
    let Some(font) = face() else { return u32::MAX };
    let Some(px) = with_gdi(|gdi| gdi.font_size(hdc)) else {
        return u32::MAX;
    };
    let id = if fmt & 0x80 != 0 {
        let Ok(id) = u16::try_from(ch) else {
            return u32::MAX;
        };
        id
    } else {
        let Some(c) = char::from_u32(ch) else {
            return u32::MAX;
        };
        font.glyph_index(c)
    };
    let Ok(m) = font.glyph_metrics(id, px.into()) else {
        return u32::MAX;
    };
    // Two signed 16-bit cell increments occupy the last DWORD.
    if !put(
        gm,
        [
            m.width as i32,
            m.height as i32,
            m.left,
            -m.top,
            (m.advance + 0.5) as i32,
        ],
    ) {
        return u32::MAX;
    }
    let mode = fmt & !0x180;
    let levels = match mode {
        0 => return 0,
        1 => 1,
        4 => 4,
        5 => 16,
        6 => 64,
        _ => return u32::MAX,
    };
    let stride = if mode == 1 {
        m.width.div_ceil(32) * 4
    } else {
        m.width.div_ceil(4) * 4
    };
    let len = stride * m.height;
    if buf == 0 || size == 0 || len == 0 {
        return len as u32;
    }
    if (size as usize) < len {
        return u32::MAX;
    }
    let Ok(coverage) = font.glyph_coverage(id, px.into(), false) else {
        return u32::MAX;
    };
    let mut bytes = alloc::vec![0u8;len];
    for (row, dst) in coverage
        .chunks_exact(m.width)
        .zip(bytes.chunks_exact_mut(stride))
    {
        for (x, &value) in row.iter().enumerate() {
            if mode == 1 {
                if value >= 128 {
                    dst[x / 8] |= 0x80 >> (x % 8);
                }
            } else {
                dst[x] = ((u16::from(value) * levels + 127) / 255) as u8;
            }
        }
    }
    if copy(buf, &bytes) {
        len as u32
    } else {
        u32::MAX
    }
}

#[derive(Clone, Copy)]
enum Glyph {
    Index(u16),
    Fallback(char),
}

fn character(font: &Font, mut c: char, px: u16) -> Option<(Glyph, i32)> {
    if c.is_control() {
        c = ' ';
    }
    let abc = font
        .spacing(c, px)
        .or_else(|_| {
            c = '?';
            font.spacing(c, px)
        })
        .ok()?;
    let id = font.glyph_index(c);
    let glyph = if id == 0 {
        Glyph::Fallback(c)
    } else {
        Glyph::Index(id)
    };
    Some((glyph, abc.into_iter().sum()))
}

#[derive(Default)]
struct Run {
    glyphs: Vec<(Glyph, i32, bool)>,
    width: i32,
}

fn read_units(ptr: u64, count: u32, wide: bool) -> Option<Vec<u16>> {
    if count > 65536 || (count != 0 && ptr == 0) {
        return None;
    }
    (0..u64::from(count))
        .map(|i| {
            if wide {
                get::<u16>(ptr.checked_add(i * 2)?)
            } else {
                Some(get::<u8>(ptr.checked_add(i)?)?.into())
            }
        })
        .collect()
}

fn run(hdc: u64, ptr: u64, count: u32, wide: bool, dx: u64, indexed: bool) -> Option<Run> {
    if count > 8192 {
        return None;
    }
    let px = with_gdi(|gdi| gdi.font_size(hdc))?;
    let font = face()?;
    let units = read_units(ptr, count, wide || indexed)?;
    let mut run = Run::default();
    let mut offset = 0u64;
    let mut push = |glyph, advance, n| {
        run.glyphs.push((glyph, run.width, false));
        if dx == 0 {
            run.width = run.width.checked_add(advance)?;
        } else {
            for i in offset..offset + n {
                run.width = run.width.checked_add(get::<i32>(dx.checked_add(i * 4)?)?)?;
            }
        }
        offset += n;
        Some(())
    };
    if indexed {
        for id in units {
            let m = font.glyph_metrics(id, px.into()).ok()?;
            push(Glyph::Index(id), (m.advance + 0.5) as i32, 1)?;
        }
    } else {
        for scalar in char::decode_utf16(units) {
            let c = scalar.unwrap_or(char::REPLACEMENT_CHARACTER);
            let (glyph, adv) = character(font, c, px)?;
            push(glyph, adv, c.len_utf16() as u64)?;
        }
    }
    Some(run)
}

pub(crate) fn extent(hdc: u64, ptr: u64, count: i32, out: u64, wide: bool) -> i32 {
    if count < 0 || out == 0 {
        return 0;
    }
    let Some(text) = run(hdc, ptr, count as u32, wide, 0, false) else {
        return 0;
    };
    let Some((height, ..)) = metrics(hdc) else {
        return 0;
    };
    i32::from(put(out, [text.width, height]))
}

fn blend(dst: u32, src: u32, coverage: u8) -> u32 {
    let alpha = u32::from(coverage);
    let mut color = 0xff00_0000;
    for shift in [0, 8, 16] {
        let d = (dst >> shift) & 255;
        let s = (src >> shift) & 255;
        color |= ((s * alpha + d * (255 - alpha) + 127) / 255) << shift;
    }
    color
}

#[allow(clippy::too_many_arguments)]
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
        return i32::from(with_gdi(|gdi| gdi.dcs.contains_key(&hdc)));
    }
    if flags & 0x2000 != 0 {
        return 0;
    }
    let Some(text) = run(hdc, ptr, count, wide, dx, flags & 0x10 != 0) else {
        return 0;
    };
    let area = if flags & 6 != 0 {
        let Some(area) = get::<RECT>(rect) else {
            return 0;
        };
        area
    } else {
        RECT::default()
    };
    paint(hdc, &[(x, y, text)], area, flags, true)
}

fn paint(hdc: u64, lines: &[(i32, i32, Run)], area: RECT, flags: u32, aligned: bool) -> i32 {
    let Some(font) = face() else { return 0 };
    let Some((height, baseline, px)) = metrics(hdc) else {
        return 0;
    };
    draw_dc(hdc, |gdi| {
        let Some(dc) = gdi.dcs.get(&hdc).cloned() else {
            return false;
        };
        let Some(target) = gdi.dc_target(hdc) else {
            return false;
        };
        let Some(surface) = gdi.surface_mut(target) else {
            return false;
        };
        let Some(area) = area.offset(dc.origin.0, dc.origin.1) else {
            return false;
        };
        let mut clip = RECT {
            left: 0,
            top: 0,
            right: surface.width as i32,
            bottom: surface.height as i32,
        };
        if flags & 4 != 0 {
            clip.left = clip.left.max(area.left);
            clip.top = clip.top.max(area.top);
            clip.right = clip.right.min(area.right);
            clip.bottom = clip.bottom.min(area.bottom);
        }
        if flags & 2 != 0 {
            fill_clipped(surface, area, dc.bk_color, dc.clip.as_ref());
        }
        let ink = colorref_to_bgra32(dc.text_color);
        let align = if aligned { dc.text_align } else { 0 };
        let use_cp = align & 1 != 0;
        let mut next_cp = dc.current_pos;
        for &(x, y, ref text) in lines {
            let (bx, by) = text_anchor(align, &mut next_cp, (x, y), text.width);
            let left = bx
                .saturating_add(dc.origin.0)
                .saturating_sub(match align & 6 {
                    6 => text.width / 2,
                    2 => text.width,
                    _ => 0,
                });
            let top = by
                .saturating_add(dc.origin.1)
                .saturating_sub(match align & 24 {
                    24 => baseline,
                    8 => height,
                    _ => 0,
                });
            if dc.bk_mode == OPAQUE && text.width > 0 {
                fill_clipped(
                    surface,
                    RECT {
                        left: left.max(clip.left),
                        top: top.max(clip.top),
                        right: left.saturating_add(text.width).min(clip.right),
                        bottom: top.saturating_add(height).min(clip.bottom),
                    },
                    dc.bk_color,
                    dc.clip.as_ref(),
                );
            }
            for (i, &(glyph, offset, underline)) in text.glyphs.iter().enumerate() {
                let at = left.saturating_add(offset);
                let mut plot = |x: i32, y: i32, alpha: u8| {
                    if alpha != 0
                        && x >= clip.left
                        && x < clip.right
                        && y >= clip.top
                        && y < clip.bottom
                        && dc.allows(x, y)
                        && let Some(old) = surface.get_pixel(x, y)
                    {
                        surface.set_pixel(x, y, blend(old, ink, alpha));
                    }
                };
                if underline {
                    let end = text.glyphs.get(i + 1).map_or(text.width, |g| g.1);
                    for x in at.max(clip.left)..left.saturating_add(end).min(clip.right) {
                        plot(x, top.saturating_add(baseline + 1), 255);
                    }
                }
                match glyph {
                    Glyph::Index(id) => {
                        let Ok(m) = font.glyph_metrics(id, px as f32) else {
                            continue;
                        };
                        let gx = at.saturating_add(m.left);
                        let gy = top.saturating_add(baseline + m.top);
                        if m.width == 0
                            || m.height == 0
                            || gx >= clip.right
                            || gy >= clip.bottom
                            || gx.saturating_add(m.width as i32) <= clip.left
                            || gy.saturating_add(m.height as i32) <= clip.top
                        {
                            continue;
                        }
                        let Ok(mask) = font.glyph_coverage(id, px as f32, false) else {
                            continue;
                        };
                        for (row, pixels) in mask.chunks_exact(m.width).enumerate() {
                            for (col, &alpha) in pixels.iter().enumerate() {
                                plot(
                                    gx.saturating_add(col as i32),
                                    gy.saturating_add(row as i32),
                                    alpha,
                                );
                            }
                        }
                    }
                    Glyph::Fallback(c) => {
                        let mut utf8 = [0; 4];
                        let Ok(line) = font.draw_line(
                            c.encode_utf8(&mut utf8),
                            px as u16,
                            Color::rgba(255, 255, 255, 255),
                            px as u32 * 2 + 2,
                        ) else {
                            continue;
                        };
                        let frame = line.frame;
                        for (row, pixels) in frame.bytes().chunks_exact(frame.stride()).enumerate()
                        {
                            for (col, p) in pixels.chunks_exact(4).enumerate() {
                                plot(
                                    at.saturating_add(col as i32 - 1),
                                    top.saturating_add(row as i32 - 1),
                                    p[3],
                                );
                            }
                        }
                    }
                }
            }
        }
        if use_cp && let Some(entry) = gdi.dcs.get_mut(&hdc) {
            entry.current_pos = next_cp;
        }
        if let SurfaceTarget::Window(hwnd) = target {
            gdi.bump_window_generation(hwnd);
        }
        true
    })
}

/// Logical Windows family aliases share the system face. Keep the requested
/// name intact for callbacks that check the enumerated LOGFONT.
pub(crate) fn enumerate(hdc: u64, lf: u64, proc: u64, param: u64, flags: u32, teb: u64) -> i32 {
    use crate::win64_extended::{callback, write_ansi};
    use crate::win64_runtime::cp2077 as rt;
    if proc == 0 || flags != 0 || teb == 0 {
        return 0;
    }
    let Some(filter) = get::<[u8; 60]>(lf) else {
        return 0;
    };
    let requested = filter[28..].split(|&b| b == 0).next().unwrap_or_default();
    let Ok(name) = core::str::from_utf8(requested) else {
        return 0;
    };
    if name.len() >= 32 || name.chars().any(char::is_control) {
        return 0;
    }
    let Some((height, ascent, px)) = metrics(hdc) else {
        return 0;
    };
    // ENUMLOGFONTEXA followed by NEWTEXTMETRICEXA. The callback may itself
    // use GDI or recursively enumerate. No DC borrow survives the call.
    let entry = rt::alloc(188 + 100, true);
    if entry == 0 {
        return 0;
    }
    let tm = entry + 188;
    let charset = if filter[23] == 1 { 0 } else { filter[23] };
    put(entry, -px);
    put(entry + 16, 400i32);
    put(entry + 23, charset);
    put(entry + 27, 0x22u8);

    write_ansi("Regular", entry + 124, 32);
    write_ansi(
        if charset == 204 {
            "Cyrillic"
        } else {
            "Western"
        },
        entry + 156,
        32,
    );
    put(
        tm,
        [
            height,
            ascent,
            height - ascent,
            (height - px).max(0),
            0,
            (px * 6 + 5) / 10,
            px * 2,
            400,
            0,
            96,
            96,
        ],
    );
    put(tm + 44, [32u8, 255, b'?', b' ']);
    put(tm + 51, 0x27u8);
    put(tm + 52, charset);
    put(tm + 56, [0x40i32, px, height, (px * 6 + 5) / 10]);
    let names: &[&str] = if name.is_empty() {
        &["Arial", "Tahoma", "Segoe UI", "DejaVu Sans"]
    } else {
        &[name]
    };
    let mut result = 0;
    for name in names {
        write_ansi(name, entry + 28, 32);
        write_ansi(name, entry + 60, 64);
        result = callback(proc, [entry, tm, 4, param], teb) as i32;
        if result == 0 {
            break;
        }
    }
    rt::free(entry);
    result
}

pub(crate) fn draw_text(hdc: u64, ptr: u64, count: i32, rect: u64, format: u32) -> i32 {
    const DT_SINGLELINE: u32 = 0x20;
    const DT_WORDBREAK: u32 = 0x10;
    const DT_NOPREFIX: u32 = 0x800;
    const DT_CALCRECT: u32 = 0x400;
    const DT_NOCLIP: u32 = 0x100;
    let Some(mut area) = get::<RECT>(rect) else {
        return 0;
    };
    let Some(font) = face() else { return 0 };
    let Some((height, _, px)) = metrics(hdc) else {
        return 0;
    };
    let text = if count == -1 {
        let Some(text) = crate::win64_extended::wide(ptr) else {
            return 0;
        };
        text
    } else {
        let Some(units) = read_units(ptr, count as u32, true) else {
            return 0;
        };
        alloc::string::String::from_utf16_lossy(&units)
    };
    let single = format & DT_SINGLELINE != 0;
    let wrap = !single && format & DT_WORDBREAK != 0;
    let width = area.right.saturating_sub(area.left);
    let mut chars = text.chars().peekable();
    let mut lines = Vec::new();
    let mut line = Run::default();
    let mut space_width = 0;
    let mut underline = false;
    while let Some(mut c) = chars.next() {
        if c == '\r' || c == '\n' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if !single {
                lines.push(core::mem::take(&mut line));
                space_width = 0;
                underline = false;
                continue;
            }
            c = ' ';
        }
        if c == '&' && format & DT_NOPREFIX == 0 {
            if chars.peek() == Some(&'&') {
                chars.next();
            } else {
                underline = true;
                continue;
            }
        }
        let Some((glyph, adv)) = character(font, c, px as u16) else {
            return 0;
        };
        if wrap && c.is_whitespace() {
            space_width += adv;
            continue;
        }
        // Measure the next word once. Whitespace at a wrap point belongs
        // to neither line. A word wider than the rectangle stays intact.
        if wrap && space_width > 0 && !line.glyphs.is_empty() {
            let mut word = adv;
            for next in chars.clone().take_while(|c| !c.is_whitespace()) {
                if next == '&' && format & DT_NOPREFIX == 0 {
                    continue;
                }
                let Some((_, w)) = character(font, next, px as u16) else {
                    return 0;
                };
                word += w;
            }
            if line.width + space_width + word > width {
                lines.push(core::mem::take(&mut line));
                space_width = 0;
            }
        }
        line.width += space_width;
        space_width = 0;
        line.glyphs.push((glyph, line.width, underline));
        line.width += adv;
        underline = false;
    }
    if !line.glyphs.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    let total = height * lines.len() as i32;
    if format & DT_CALCRECT != 0 {
        let max_width = lines.iter().map(|l| l.width).max().unwrap_or(0);
        area.right = area.left.saturating_add(max_width);
        area.bottom = area.top.saturating_add(total);
        return if put(rect, area) { total } else { 0 };
    }
    let free = area.bottom.saturating_sub(area.top).saturating_sub(total);
    let mut y = area.top.saturating_add(match format & 12 {
        4 if single => free / 2,
        8 if single => free,
        _ => 0,
    });
    let positioned: Vec<_> = lines
        .into_iter()
        .map(|line| {
            let spare = width.saturating_sub(line.width);
            let x = area.left.saturating_add(match format & 3 {
                1 => spare / 2,
                2 => spare,
                _ => 0,
            });
            let result = (x, y, line);
            y = y.saturating_add(height);
            result
        })
        .collect();
    let flags = if format & DT_NOCLIP == 0 { 4 } else { 0 };
    if paint(hdc, &positioned, area, flags, false) == 0 {
        0
    } else {
        total
    }
}
