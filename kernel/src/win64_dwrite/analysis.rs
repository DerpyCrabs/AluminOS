#![forbid(unsafe_code)]
//! Marshal guest glyph runs and supply coverage from trusted font outlines.
use super::*;

const LIMIT: usize = 16 * 1024 * 1024;

pub(super) fn table() -> u64 {
    alloc_vtable(&[
        layout::query as *const () as u64,
        layout::addref as *const () as u64,
        layout::release as *const () as u64,
        bounds as *const () as u64,
        texture as *const () as u64,
        blend as *const () as u64,
    ])
}

pub(super) struct Raster {
    pub origin: dw::Origin,
    pub samples: Vec<dw::Sample>,
    pub mask: Vec<u8>,
}

pub(super) fn raster(
    ptr: u64,
    x: f32,
    y: f32,
    color: u32,
    target: Option<u64>,
    scale: f32,
    lcd: bool,
) -> Result<Raster, i32> {
    let face = get::<u64>(ptr).ok_or(E_INVALIDARG)?;
    let em = get::<f32>(ptr + 8).ok_or(E_INVALIDARG)?;
    let count = get::<u32>(ptr + 12).ok_or(E_INVALIDARG)?;
    let indices = get::<u64>(ptr + 16).ok_or(E_INVALIDARG)?;
    let advances = get::<u64>(ptr + 24).ok_or(E_INVALIDARG)?;
    let offsets = get::<u64>(ptr + 32).ok_or(E_INVALIDARG)?;
    let sideways = get::<u32>(ptr + 40).ok_or(E_INVALIDARG)?;
    let bidi = get::<u32>(ptr + 44).ok_or(E_INVALIDARG)?;
    if indices == 0 || count > 65536 || (target.is_none() && !(1..=4096).contains(&count)) {
        return Err(E_INVALIDARG);
    }
    if sideways != 0 {
        return Err(E_NOTIMPL);
    }
    let px = match target {
        Some(id) => dw::raster_size(rt::pid(), id, em),
        None => em * scale,
    };
    if !(px > 0. && px <= 1024.) {
        return Err(E_INVALIDARG);
    }
    let font = raster_font(face).ok_or(E_INVALIDARG)?;
    let origin = dw::Origin {
        x,
        y,
        em,
        color,
        bidi,
        sideways,
        explicit_advances: u32::from(advances != 0),
        lcd: lcd.into(),
    };
    let mut samples = Vec::with_capacity(count as usize);
    let mut mask = Vec::new();
    let mut budget = LIMIT;
    for i in 0..u64::from(count) {
        let id = get::<u16>(indices + 2 * i).ok_or(E_INVALIDARG)?;
        let advance = if advances == 0 { 0. } else { get(advances + 4 * i).ok_or(E_INVALIDARG)? };
        let [ox, oy] = if offsets == 0 { [0.; 2] } else { get(offsets + 8 * i).ok_or(E_INVALIDARG)? };
        let m = font.glyph_metrics(id, px).map_err(|_| E_INVALIDARG)?;
        let area = m.width.saturating_mul(m.height);
        budget = budget.checked_sub(area).ok_or(E_INVALIDARG)?;
        if area > 1024 * 1024 && target.is_none() {
            return Err(E_INVALIDARG);
        }
        samples.push(dw::Sample { shape: metrics::shape(m), offset: mask.len(), advance, ox, oy });
        mask.extend(font.glyph_coverage(id, px, lcd).map_err(|_| E_FAIL)?);
    }
    Ok(Raster { origin, samples, mask })
}

fn create_run(ptr: u64, ppd: f32, xf: u64, mode: u32, aa: u32, x: f32, y: f32, out: u64) -> i32 {
    if !put(out, 0u64) || !(ppd > 0.) || mode > 7 || aa > 1 || ptr == 0 {
        return E_INVALIDARG;
    }
    let matrix = if xf == 0 {
        dw::Matrix { a: 1., d: 1., ..Default::default() }
    } else {
        let Some(m) = get::<dw::Matrix>(xf) else {
            return E_INVALIDARG;
        };
        m
    };
    if matrix.b != 0. || matrix.c != 0. || matrix.a != matrix.d || matrix.a <= 0. {
        return E_NOTIMPL;
    }
    let r = match raster(ptr, x, y, 0, None, matrix.a * ppd, mode != 1 && aa == 0) {
        Ok(r) => r,
        Err(hr) => return hr,
    };
    publish(tables().vt_analysis, 0, out, |p| {
        dw::create_analysis(rt::pid(), p, r.origin, ppd, matrix, mode, aa, &r.samples, &r.mask)
    })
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
        create_run(ptr, ppd, xf, mode, 0, x, y, out)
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
        create_run(ptr, 1., xf, mode, aa, x, y, out)
    }
    fn bounds(this: u64, kind: u32, out: u64) -> i32 {
        let r = dw::alpha_bounds(rt::pid(), this, kind);
        if r.status != S_OK {
            return r.status;
        }
        if put(out, r.bounds) { S_OK } else { E_INVALIDARG }
    }
    fn texture(this: u64, kind: u32, rect: u64, out: u64, len: u32) -> i32 {
        let Some(rect) = get::<dw::Rect>(rect) else {
            return E_INVALIDARG;
        };
        let width = rect.right.saturating_sub(rect.left).max(0) as usize;
        let height = rect.bottom.saturating_sub(rect.top).max(0) as usize;
        let n = width.saturating_mul(height).saturating_mul(if kind == 1 { 3 } else { 1 });
        if out == 0 || n > LIMIT || n > len as usize {
            let hr = dw::alpha_texture(rt::pid(), this, kind, rect, None);
            return if hr == SHORT && n <= len as usize { E_INVALIDARG } else { hr };
        }
        let mut pixels = vec![0; n];
        let hr = dw::alpha_texture(rt::pid(), this, kind, rect, Some(&mut pixels));
        if hr != S_OK {
            return hr;
        }
        if copy(out, &pixels) { S_OK } else { E_INVALIDARG }
    }
    fn blend(_this: u64, params: u64, gamma: u64, contrast: u64, level: u64) -> i32 {
        let mut cfg = dw::Params::default();
        if dw::params(rt::pid(), params, &mut cfg) != S_OK || gamma == 0 || contrast == 0 || level == 0 {
            return E_INVALIDARG;
        }
        put(gamma, cfg.gamma);
        put(contrast, cfg.contrast);
        put(level, cfg.level);
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lcd_phase_preserves_ink_and_channel_balance() {
        for phase in -2..=2 {
            let origin = dw::Origin { x: phase as f32 / 3., em: 20., ..Default::default() };
            let xf = dw::Matrix { a: 1., d: 1., ..Default::default() };
            let sample = dw::Sample {
                shape: dw::Shape { width: 1, height: 1, ..Default::default() },
                ..Default::default()
            };
            let id = 42;
            assert_eq!(
                dw::create_analysis(rt::pid(), id, origin, 1., xf, 4, 0, &[sample], &[255, 0, 0]),
                S_OK
            );
            let mut data = [0u8; 9];
            let rect = dw::Rect { left: -1, right: 2, top: 0, bottom: 1 };
            assert_eq!(dw::alpha_texture(rt::pid(), id, 1, rect, Some(&mut data)), S_OK);
            let mut rgb = [0u32; 3];
            for (i, &v) in data.iter().enumerate() {
                rgb[i % 3] += u32::from(v);
                assert_eq!(v != 0, (i as i32 - 3 - phase).abs() <= 1);
            }
            assert_eq!(rgb, [85; 3]);
            assert_eq!(dw::release(rt::pid(), id, 0).refs, 0);
        }
    }
}
