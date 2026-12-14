//! DirectWrite horizontal glyph runs over the packaged, already parsed fonts.
//! The COM object owns its positions, so no caller arrays survive the call.
use super::*;

const IID: [u8; 16] = [
    0xf7, 0xdb, 0x97, 0x7d, 0x85, 0xe0, 0xd4, 0x42, 0x81, 0xe3, 0x6a, 0x88, 0x3b, 0xde, 0xd1, 0x18,
];
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Analyses {
    vt: u64,
    live: BTreeMap<u64, (u32, Arc<Run>)>,
}

pub(super) fn init() -> Analyses {
    Analyses {
        vt: alloc_vtable(&[
            query as *const () as u64,
            addref as *const () as u64,
            release as *const () as u64,
            bounds as *const () as u64,
            texture as *const () as u64,
            blend as *const () as u64,
        ]),
        live: BTreeMap::new(),
    }
}

// Position LCD ink on the nearest third of a pixel. One pixel of padding
// either side contains both the phase shift and the filter's outer samples.
fn lcd_sample(row: &[u8], column: usize, phase: i32) -> u8 {
    let center = column as i32 - 3 - phase;
    let sample = |i: i32| u16::from(row.get(i as usize).copied().unwrap_or(0));
    // Equal energy for each RGB stripe, including at the edges of a stem.
    ((sample(center - 1) + sample(center) + sample(center + 1) + 1) / 3) as u8
}

struct Placed {
    phase: i32,
    id: u16,
    rect: [i32; 4],
}

struct Run {
    font: Arc<aluminos_font::Font>,
    px: f32,
    glyphs: Vec<Placed>,
    bounds: [i32; 4],
    lcd: bool,
    mono: bool,
}

fn pixel(v: f32) -> Result<i32, i32> {
    if !(-16_777_216.0..=16_777_216.0).contains(&v) {
        return Err(E_INVALIDARG);
    }
    Ok(if v < 0.0 {
        (v - 0.5) as i32
    } else {
        (v + 0.5) as i32
    })
}

fn font(face: u64) -> Option<Arc<aluminos_font::Font>> {
    let vt = get::<u64>(face)?;
    let index = obj_tag(face) as usize;
    let st = state();
    if vt != st.vt_face {
        return None;
    }
    Some(st.families.get(index)?.parsed.clone())
}

pub(super) fn design(face: u64, glyphs: u64, count: u32, out: u64) -> i32 {
    if count > 65536 || (count != 0 && (glyphs == 0 || out == 0)) {
        return E_INVALIDARG;
    }
    let Some(font) = font(face) else {
        return E_INVALIDARG;
    };
    let Some(metrics) = face_metrics(face) else {
        return E_INVALIDARG;
    };
    let origin = i32::from(metrics.words[1]);
    let em = i32::from(font.units_per_em());
    for i in 0..u64::from(count) {
        let Some(id) = get::<u16>(glyphs + i * 2) else {
            return E_INVALIDARG;
        };
        let Ok(m) = font.glyph_metrics(id, em as f32) else {
            return E_INVALIDARG;
        };
        let advance = (m.advance + 0.5) as i32;
        let top = origin + m.top;
        let metrics = [
            m.left,
            advance,
            advance - m.left - m.width as i32,
            top,
            em,
            em - top - m.height as i32,
            origin,
        ];
        if !copy(out + i * 28, &metrics) {
            return E_INVALIDARG;
        }
    }
    S_OK
}

impl Run {
    fn read(ptr: u64, ppd: f32, xf: u64, mode: u32, aa: u32, x: f32, y: f32) -> Result<Self, i32> {
        if ptr == 0 || !(ppd > 0.0) || mode > 7 || aa > 1 {
            return Err(E_INVALIDARG);
        }
        let face = get::<u64>(ptr).ok_or(E_INVALIDARG)?;
        let em = get::<f32>(ptr + 8).ok_or(E_INVALIDARG)?;
        let count = get::<u32>(ptr + 12).ok_or(E_INVALIDARG)?;
        let indices = get::<u64>(ptr + 16).ok_or(E_INVALIDARG)?;
        let advances = get::<u64>(ptr + 24).ok_or(E_INVALIDARG)?;
        let offsets = get::<u64>(ptr + 32).ok_or(E_INVALIDARG)?;
        let sideways = get::<u32>(ptr + 40).ok_or(E_INVALIDARG)?;
        let rtl = get::<u32>(ptr + 44).ok_or(E_INVALIDARG)? & 1 != 0;
        if count == 0 || count > 4096 || indices == 0 {
            return Err(E_INVALIDARG);
        }
        let [sx, b, c, sy, dx, dy] = if xf == 0 {
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
        } else {
            get::<[f32; 6]>(xf).ok_or(E_INVALIDARG)?
        };
        if sideways != 0 || b != 0.0 || c != 0.0 || sx != sy || sx <= 0.0 {
            return Err(E_NOTIMPL);
        }
        let scale = sx * ppd;
        let px = em * scale;
        if !(0.0 < px && px <= 1024.0) {
            return Err(E_INVALIDARG);
        }
        let font = font(face).ok_or(E_INVALIDARG)?;
        let lcd = mode != 1 && aa == 0;
        let mut glyphs = Vec::with_capacity(count as usize);
        let mut bounds = [0; 4];
        let mut pen = x * scale + dx * ppd;
        let baseline = y * scale + dy * ppd;
        let mut remaining = LIMIT;
        for i in 0..u64::from(count) {
            let id = get::<u16>(indices + i * 2).ok_or(E_INVALIDARG)?;
            let m = font.glyph_metrics(id, px).map_err(|_| E_INVALIDARG)?;
            let advance = if advances == 0 {
                m.advance
            } else {
                get::<f32>(advances + i * 4).ok_or(E_INVALIDARG)? * scale
            };
            let [ax, ay] = if offsets == 0 {
                [0.0; 2]
            } else {
                get::<[f32; 2]>(offsets + i * 8).ok_or(E_INVALIDARG)?
            };
            if !advance.is_finite() {
                return Err(E_INVALIDARG);
            }
            if rtl {
                pen -= advance;
            }
            let position = pen + if rtl { -ax * scale } else { ax * scale };
            let origin = pixel(position)?;
            let phase = if lcd {
                pixel((position - origin as f32) * 3.0)?
            } else {
                0
            };
            let pad = i32::from(lcd);
            let left = origin + m.left - pad;
            let top = pixel(baseline - ay * scale)? + m.top;
            if !rtl {
                pen += advance;
            }
            if m.width == 0 || m.height == 0 {
                continue;
            }
            let area = m.width.saturating_mul(m.height);
            if area > 1024 * 1024 {
                return Err(E_INVALIDARG);
            }
            remaining = remaining.checked_sub(area).ok_or(E_INVALIDARG)?;
            let rect = [
                left,
                top,
                left + m.width as i32 + 2 * pad,
                top + m.height as i32,
            ];
            bounds = if glyphs.is_empty() {
                rect
            } else {
                [
                    bounds[0].min(left),
                    bounds[1].min(top),
                    bounds[2].max(rect[2]),
                    bounds[3].max(rect[3]),
                ]
            };
            glyphs.push(Placed { id, rect, phase });
        }
        Ok(Self {
            font,
            px,
            glyphs,
            bounds,
            mono: mode == 1,
            lcd,
        })
    }

    fn raster(&self, rect: [i32; 4], out: u64, len: u32) -> i32 {
        let [l, t, r, b] = rect;
        let channels = if self.lcd { 3 } else { 1 };
        let Some(width) = r.checked_sub(l).and_then(|n| usize::try_from(n).ok()) else {
            return E_INVALIDARG;
        };
        let Some(height) = b.checked_sub(t).and_then(|n| usize::try_from(n).ok()) else {
            return E_INVALIDARG;
        };
        let bytes = width.saturating_mul(height).saturating_mul(channels);
        if bytes > len as usize {
            return 0x8007007au32 as i32;
        }
        if bytes > LIMIT || out == 0 {
            return E_INVALIDARG;
        }
        let mut pixels = alloc::vec![0u8; bytes];
        for glyph in &self.glyphs {
            let [x, y, right, bottom] = glyph.rect;
            let first = x.max(l);
            let last = right.min(r);
            if first >= last || y.max(t) >= bottom.min(b) {
                continue;
            }
            let Ok(mask) = self.font.glyph_coverage(glyph.id, self.px, self.lcd) else {
                return E_FAIL;
            };
            let stride = ((right - x) as usize - 2 * usize::from(self.lcd)) * channels;
            let n = (last - first) as usize * channels;
            for row in y.max(t)..bottom.min(b) {
                let from = (row - y) as usize * stride;
                let source = &mask[from..from + stride];
                let start = (first - x) as usize * channels;
                let to = ((row - t) as usize * width + (first - l) as usize) * channels;
                for (i, dst) in pixels[to..to + n].iter_mut().enumerate() {
                    let src = if self.lcd {
                        lcd_sample(source, start + i, glyph.phase)
                    } else {
                        source[start + i]
                    };
                    let alpha = if self.mono {
                        u8::from(src >= 128) * 255
                    } else {
                        src
                    };
                    *dst = alpha + ((u16::from(*dst) * u16::from(255 - alpha) + 127) / 255) as u8;
                }
            }
        }
        if copy(out, &pixels) {
            S_OK
        } else {
            E_INVALIDARG
        }
    }
}

fn create_run(run: Result<Run, i32>, out: u64) -> i32 {
    if !put(out, 0u64) {
        return E_INVALIDARG;
    }
    let run = match run {
        Ok(r) => Arc::new(r),
        Err(e) => return e,
    };
    let vt = state().analyses.vt;
    let obj = alloc_com_obj(vt, 0);
    if obj == 0 {
        return E_FAIL;
    }
    state().analyses.live.insert(obj, (1, run));
    put(out, obj);
    S_OK
}

fn lookup(this: u64) -> Option<Arc<Run>> {
    Some(state().analyses.live.get(&this)?.1.clone())
}

kwin64_fn! {

pub(super) fn create(
    _this: u64,
    ptr: u64,
    ppd: f32,
    xf: u64,
    mode: u32,
    _measure: u32,
    x: f32,
    y: f32,
    out: u64,
) -> i32 {
    create_run(Run::read(ptr, ppd, xf, mode, 0, x, y), out)
}
pub(super) fn create2(
    _this: u64,
    ptr: u64,
    xf: u64,
    mode: u32,
    _measure: u32,
    _grid: u32,
    aa: u32,
    x: f32,
    y: f32,
    out: u64,
) -> i32 {
    create_run(Run::read(ptr, 1.0, xf, mode, aa, x, y), out)
}
fn query(this: u64, iid: u64, out: u64) -> i32 {
    let rc = check_qi(this, iid, out, &[IID]);
    if rc == S_OK {
        addref(this);
    }
    rc
}
fn addref(this: u64) -> u32 {
    let mut st = state();
    let Some((refs, _)) = st.analyses.live.get_mut(&this) else {
        return 0;
    };
    *refs = refs.saturating_add(1);
    *refs
}
fn release(this: u64) -> u32 {
    let run = {
        let mut st = state();
        let Some((refs, _)) = st.analyses.live.get_mut(&this) else {
            return 0;
        };
        *refs -= 1;
        if *refs != 0 {
            return *refs;
        }
        st.analyses.live.remove(&this)
    };
    drop(run);
    rt::free(this);
    0
}
fn bounds(this: u64, kind: u32, out: u64) -> i32 {
    let Some(run) = lookup(this) else {
        return E_INVALIDARG;
    };
    if kind > 1 || out == 0 {
        return E_INVALIDARG;
    }
    let rect = if u32::from(run.lcd) == kind {
        run.bounds
    } else {
        [0; 4]
    };
    copy(out, &rect);
    S_OK
}
fn texture(this: u64, kind: u32, rect: u64, out: u64, len: u32) -> i32 {
    let Some(run) = lookup(this) else {
        return E_INVALIDARG;
    };
    let Some(rect) = get::<[i32; 4]>(rect) else {
        return E_INVALIDARG;
    };
    if kind != u32::from(run.lcd) {
        return 0x8898500bu32 as i32;
    }
    run.raster(rect, out, len)
}
fn blend(_this: u64, params: u64, gamma: u64, contrast: u64, level: u64) -> i32 {
    if params == 0 || get::<u64>(params) != Some(state().vt_params) || gamma == 0 || contrast == 0 || level == 0 {
        return E_INVALIDARG;
    }
    put(gamma, params_get_gamma(params));
    put(contrast, params_get_contrast(params));
    put(level, params_get_cleartype(params));
    S_OK
}

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lcd_phase_preserves_ink_and_channel_balance() {
        for phase in -2..=2 {
            let mut rgb = [0u32; 3];
            for i in 0..9 {
                let v = lcd_sample(&[255, 0, 0], i, phase);
                rgb[i % 3] += u32::from(v);
                assert_eq!(v != 0, (i as i32 - 3 - phase).abs() <= 1);
            }
            assert_eq!(rgb, [85; 3]);
        }
    }
}
