//! Counted Win32 text runs on the trusted system face. The same advances
//! drive measurement, character spacing and actual DC output.
use super::{get, put, sync_dc_dib_from_guest, sync_dc_dib_to_guest, with_gdi};
use alloc::vec::Vec;
use aluminos_font::Font;
use aluminos_scene::Color;
use aluminos_win64::gdi::{OPAQUE, RECT, SurfaceTarget, colorref_to_bgra32, fill_clipped};
use spin::Once;

fn face() -> Option<&'static Font> {
    static FACE: Once<Option<Font>> = Once::new();
    FACE.call_once(|| Font::embedded().ok()).as_ref()
}

pub(crate) fn create(height: i32) -> u64 {
    with_gdi(|gdi| gdi.create_font(height))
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

struct Run {
    glyphs: Vec<(char, i32)>,
    width: i32,
    px: u16,
}

fn run(hdc: u64, ptr: u64, count: u32, wide: bool, dx: u64) -> Option<Run> {
    if count > 8192 || (count != 0 && ptr == 0) {
        return None;
    }
    let px = with_gdi(|gdi| gdi.font_size(hdc))?;
    let font = face()?;
    let mut units = Vec::with_capacity(count as usize);
    for i in 0..u64::from(count) {
        units.push(if wide {
            get::<u16>(ptr.checked_add(i * 2)?)?
        } else {
            u16::from(get::<u8>(ptr.checked_add(i)?)?)
        });
    }
    let mut width = 0i32;
    let mut glyphs = Vec::with_capacity(units.len());
    let mut offset = 0;
    for scalar in char::decode_utf16(units) {
        let mut ch = scalar.unwrap_or(char::REPLACEMENT_CHARACTER);
        let n = ch.len_utf16();
        if ch.is_control() {
            ch = ' ';
        }
        let abc = font
            .spacing(ch, px)
            .or_else(|_| {
                ch = '?';
                font.spacing(ch, px)
            })
            .ok()?;
        glyphs.push((ch, width));
        if dx == 0 {
            width = width.checked_add(abc.into_iter().sum::<i32>())?;
        } else {
            for i in offset..offset + n {
                width = width.checked_add(get::<i32>(dx.checked_add(i as u64 * 4)?)?)?;
            }
        }
        offset += n;
    }
    Some(Run { glyphs, width, px })
}

pub(crate) fn extent(hdc: u64, ptr: u64, count: i32, out: u64, wide: bool) -> i32 {
    if count < 0 || out == 0 {
        return 0;
    }
    let Some(text) = run(hdc, ptr, count as u32, wide, 0) else {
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
    if flags & (0x10 | 0x2000) != 0 {
        return 0;
    } // glyph indices and ETO_PDY
    let Some(font) = face() else { return 0 };
    let Some(text) = run(hdc, ptr, count, wide, dx) else {
        return 0;
    };
    let Some((height, baseline, _)) = metrics(hdc) else {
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
    with_gdi(|gdi| {
        let Some(dc) = gdi.dcs.get(&hdc).cloned() else {
            return 0;
        };
        let Some(target) = gdi.dc_target(hdc) else {
            return 0;
        };
        sync_dc_dib_from_guest(gdi, hdc);
        let Some(surface) = gdi.surface_mut(target) else {
            return 0;
        };
        let x=x.saturating_add(dc.origin.0);
        let y=y.saturating_add(dc.origin.1);
        let Some(area)=area.offset(dc.origin.0,dc.origin.1) else {return 0};
        let left = x.saturating_sub(match dc.text_align & 6 {
            6 => text.width / 2,
            2 => text.width,
            _ => 0,
        });
        let top = y.saturating_sub(match dc.text_align & 24 {
            24 => baseline,
            8 => height,
            _ => 0,
        });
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
        if dc.bk_mode == OPAQUE {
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
        let ink = colorref_to_bgra32(dc.text_color);
        let width = u32::from(text.px) * 2 + 2;
        for (c, offset) in text.glyphs {
            let at = left.saturating_add(offset);
            if c == ' ' || at >= clip.right || at.saturating_add(width as i32) <= clip.left {
                continue;
            }
            let mut utf8 = [0; 4];
            let Ok(line) = font.draw_line(
                c.encode_utf8(&mut utf8),
                text.px,
                Color::rgba(255, 255, 255, 255),
                width,
            ) else {
                continue;
            };
            let frame = line.frame;
            for (row, pixels) in frame.bytes().chunks_exact(frame.stride()).enumerate() {
                let py = top.saturating_add(row as i32 - 1);
                if py < clip.top || py >= clip.bottom {
                    continue;
                }
                for (col, p) in pixels.chunks_exact(4).enumerate() {
                    if p[3] == 0 {
                        continue;
                    }
                    let px = at.saturating_add(col as i32 - 1);
                    if px < clip.left || px >= clip.right || !dc.allows(px,py) {
                        continue;
                    }
                    if let Some(old) = surface.get_pixel(px, py) {
                        surface.set_pixel(px, py, blend(old, ink, p[3]));
                    }
                }
            }
        }
        if let SurfaceTarget::Window(hwnd) = target {
            gdi.bump_window_generation(hwnd);
        }
        sync_dc_dib_to_guest(gdi, hdc);
        1
    })
}

/// The system currently has one Latin face. Resolve common Windows logical
/// family aliases to it, but report the installed name in the callback.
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
    if !requested.is_empty()
        && ![
            "DejaVu Sans",
            "Arial",
            "Tahoma",
            "Segoe UI",
            "MS Sans Serif",
            "Microsoft Sans Serif",
            "MS Shell Dlg",
            "MS Shell Dlg 2",
            "Verdana",
        ]
        .iter()
        .any(|name| requested.eq_ignore_ascii_case(name.as_bytes()))
    {
        return 0;
    }
    if !matches!(filter[23], 0 | 1 | 204) {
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
    write_ansi("DejaVu Sans", entry + 28, 32);
    write_ansi("DejaVu Sans", entry + 60, 64);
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
    let result = callback(proc, [entry, tm, 4, param], teb) as i32;
    rt::free(entry);
    result
}
