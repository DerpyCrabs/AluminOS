#![forbid(unsafe_code)]
//! Horizontal DirectWrite layout. All text positions and cluster lengths are UTF-16 units.
use super::*;
use crate::{win64_extended::callback, win64_gdi as gdi};
macro_rules! slots { ($($f:ident),* $(,)?) => {[$($f as *const () as u64),*]} }
fn format_slots() -> [u64; 28] {
    slots![
        query,
        addref,
        release,
        set_align,
        set_paragraph,
        set_wrap,
        set_reading,
        set_flow,
        set_tab,
        set_trim,
        set_spacing,
        align,
        paragraph,
        wrap,
        reading,
        flow,
        tab,
        trim,
        spacing,
        collection,
        name_len,
        name,
        weight,
        style,
        stretch,
        size,
        locale_len,
        locale
    ]
}
pub(super) fn format_table() -> u64 {
    alloc_vtable(&format_slots())
}
pub(super) fn layout_table() -> u64 {
    let tail: [u64; 39] = slots![
        set_width,
        set_height,
        set_collection,
        set_name,
        set_weight,
        set_style,
        set_stretch,
        set_size,
        set_under,
        set_strike,
        set_effect,
        set_inline,
        set_typography,
        set_locale,
        width,
        height,
        range_collection,
        range_name_len,
        range_name,
        range_weight,
        range_style,
        range_stretch,
        range_size,
        range_under,
        range_strike,
        range_effect,
        range_inline,
        range_typography,
        range_locale_len,
        range_locale,
        draw,
        line_metrics,
        text_metrics,
        overhang,
        clusters,
        min_width,
        hit_point,
        hit_position,
        hit_range
    ];
    let mut table = [0; 67];
    table[..28].copy_from_slice(&format_slots());
    table[28..].copy_from_slice(&tail);
    alloc_vtable(&table)
}
pub(super) fn bitmap_table() -> u64 {
    let table: [u64; 11] = slots![
        query,
        addref,
        release,
        draw_glyphs,
        memory_dc,
        ppd,
        set_ppd,
        transform,
        set_transform,
        bitmap_size,
        resize
    ];
    alloc_vtable(&table)
}

fn unref(p: u64) {
    if let Some(method) =
        get::<u64>(p).filter(|v| *v != 0).and_then(|v| get::<u64>(v + 16)).filter(|v| *v != 0)
    {
        callback(method, [p], rt::callback_teb());
    }
}
fn retain_all(list: &[u64]) -> Result<(), i32> {
    for (i, &p) in list.iter().enumerate() {
        if let Err(e) = custom::retain(p) {
            for &q in &list[..i] {
                unref(q)
            }
            return Err(e);
        }
    }
    Ok(())
}
macro_rules! require {
    ($v:expr) => {
        match $v {
            Some(v) => v,
            None => return E_INVALIDARG,
        }
    };
}
fn output<T: Copy>(out: u64, v: T) -> i32 {
    if put(out, v) { S_OK } else { E_INVALIDARG }
}
fn object_out(out: u64, p: u64) -> i32 {
    if out == 0 {
        return E_INVALIDARG;
    }
    if p != 0 && custom::retain(p).is_err() {
        return E_FAIL;
    }
    output(out, p)
}
fn collection_out(out: u64, p: u64) -> i32 {
    if p == 0 {
        let vt = tables().vt_collection;
        output_object(vt, 0, out)
    } else {
        object_out(out, p)
    }
}

fn references(p: u64, revision: u64, effects: bool) -> Result<Vec<u64>, i32> {
    let pid = rt::pid();
    let mut list = Vec::new();
    let mut r = dw::references(pid, p, revision, effects, &mut list);
    if r.status == SHORT {
        list.resize(r.count, 0);
        r = dw::references(pid, p, revision, effects, &mut list);
    }
    if r.status != S_OK {
        return Err(r.status);
    }
    Ok(list)
}

fn create_text(vt: u64, out: u64, init: impl FnOnce(u64) -> i32) -> i32 {
    publish(vt, 0, out, |p| {
        let hr = init(p);
        if hr != S_OK {
            return hr;
        }
        let result = references(p, 0, false).and_then(|list| retain_all(&list));
        if let Err(hr) = result {
            dw::release(rt::pid(), p, 0);
            return hr;
        }
        S_OK
    })
}

// Guest AddRef can reenter a setter. Commit only the revision used to plan the edit.
fn edit_refs(p: u64, key: u32, r: u64, value: u64, commit: impl FnOnce(u64) -> i32) -> i32 {
    let pid = rt::pid();
    let plan =
        |out: &mut [u64]| dw::plan_references(pid, p, key, r as u32, (r >> 32) as u32, value, out);
    let mut releases = Vec::new();
    let mut change = plan(&mut releases);
    if change.status == SHORT {
        releases.resize(change.releases, 0);
        change = plan(&mut releases);
    }
    if change.status != S_OK {
        return change.status;
    }
    if change.retain != 0
        && let Err(e) = custom::retain(change.retain)
    {
        return e;
    }
    let hr = commit(change.revision);
    if hr == S_OK {
        for &q in &releases[..change.releases] {
            unref(q);
        }
    } else if change.retain != 0 {
        unref(change.retain);
    }
    hr
}

fn settings(p: u64) -> Option<dw::Settings> {
    let mut cfg = dw::Settings::default();
    (dw::get_settings(rt::pid(), p, &mut cfg) == S_OK).then_some(cfg)
}

fn edit_settings(p: u64, rev: u64, edit: impl FnOnce(&mut dw::Settings)) -> i32 {
    let mut cfg = require!(settings(p));
    edit(&mut cfg);
    dw::set_settings(rt::pid(), p, rev, cfg)
}

fn make_layout(
    ptr: u64,
    len: u32,
    fmt: u64,
    w: f32,
    h: f32,
    dpi: f32,
    m11: f32,
    mode: u32,
    out: u64,
) -> i32 {
    if !put(out, 0u64) {
        return E_INVALIDARG;
    }
    let hr = dw::layout_request(ptr, len);
    if hr != S_OK {
        return hr;
    }
    let units = require!(read_array(ptr, len));
    create_text(tables().vt_text_layout, out, |p| {
        dw::create_layout(rt::pid(), p, fmt, &units, w, h, dpi, m11, mode)
    })
}

kwin64_fn! {
    pub(super) fn query(p: u64, iid: u64, out: u64) -> i32 {
        if !put(out, 0u64) {
            return E_INVALIDARG;
        }
        let Some([low, high]) = get::<[u64; 2]>(iid) else {
            return dw::NO_INTERFACE;
        };
        let hr = dw::query(rt::pid(), p, dw::iid(low, high));
        if hr == S_OK {
            put(out, p);
        }
        hr
    }
    pub(super) fn addref(p: u64) -> u32 {
        dw::addref(rt::pid(), p)
    }
    pub(super) fn release(p: u64) -> u32 {
        let pid = rt::pid();
        loop {
            let life = dw::life(pid, p);
            if life.status != S_OK {
                return 0;
            }
            let mut refs = Vec::new();
            let mut target = None;
            match life.kind {
                dw::FORMAT | dw::LAYOUT => {
                    refs = match references(p, life.revision, false) {
                        Ok(v) => v,
                        Err(_) if dw::life(pid, p).revision != life.revision => continue,
                        Err(_) => return life.refs,
                    };
                }
                dw::BITMAP => target = bitmap(p),
                _ => {}
            }
            let result = dw::release(pid, p, life.revision);
            if result.status == E_FAIL {
                continue;
            }
            if result.status != S_OK || result.refs != 0 {
                return result.refs;
            }
            if let Some(b) = target {
                gdi::DeleteDC(b.dc);
                gdi::DeleteObject(b.dib);
            }
            for q in refs {
                unref(q);
            }
            rt::free(p);
            return 0;
        }
    }
    pub(super) fn create_format(
        _factory: u64,
        family: u64,
        col: u64,
        w: u32,
        s: u32,
        stretch_value: u32,
        em: f32,
        lang: u64,
        out: u64,
    ) -> i32 {
        if !put(out, 0u64) {
            return E_INVALIDARG;
        }
        let name = require!(guest_string(family));
        let locale = if lang == 0 { Vec::new() } else { require!(guest_string(lang)) };
        let format = dw::Format { collection: col, weight: w, style: s, stretch: stretch_value, size: em };
        create_text(tables().vt_text_format, out, |p| {
            dw::create_format(rt::pid(), p, format, &name, &locale)
        })
    }
    pub(super) fn create_layout(
        _factory: u64,
        ptr: u64,
        len: u32,
        fmt: u64,
        w: f32,
        h: f32,
        out: u64,
    ) -> i32 {
        make_layout(ptr, len, fmt, w, h, 1., 1., 0, out)
    }
    pub(super) fn create_gdi_layout(
        _factory: u64,
        ptr: u64,
        len: u32,
        fmt: u64,
        w: f32,
        h: f32,
        dpi: f32,
        xf: u64,
        natural: i32,
        out: u64,
    ) -> i32 {
        let a = if xf == 0 { 1. } else { require!(get::<dw::Matrix>(xf)).a };
        make_layout(ptr, len, fmt, w, h, dpi, a, if natural != 0 { 2 } else { 1 }, out)
    }
    fn set_trim(p: u64, opts: u64, sign: u64) -> i32 {
        let [trim, delimiter, occurrences] = require!(get::<[u32; 3]>(opts));
        if trim > 2 {
            return E_INVALIDARG;
        }
        const TRIMMING_SIGN: u32 = 9;
        edit_refs(p, TRIMMING_SIGN, 0, sign, |rev| {
            edit_settings(p, rev, |t| {
                t.trim = trim;
                t.delimiter = delimiter;
                t.occurrences = occurrences;
                t.sign = sign;
            })
        })
    }
    fn trim(p: u64, opts: u64, sign: u64) -> i32 {
        let t = require!(settings(p));
        if !put(opts, [t.trim, t.delimiter, t.occurrences]) {
            return E_INVALIDARG;
        }
        if sign == 0 { S_OK } else { object_out(sign, t.sign) }
    }
    fn set_spacing(p: u64, m: u32, h: f32, b: f32) -> i32 {
        edit_settings(p, dw::life(rt::pid(), p).revision, |t| {
            t.spacing = m;
            t.line_height = h;
            t.baseline = b;
        })
    }
    fn spacing(p: u64, m: u64, h: u64, b: u64) -> i32 {
        let t = require!(settings(p));
        if put(m, t.spacing) && put(h, t.line_height) && put(b, t.baseline) { S_OK } else { E_INVALIDARG }
    }
    fn collection(p: u64, out: u64) -> i32 {
        let r = dw::get_range(rt::pid(), p, 0, dw::COLLECTION, true, None);
        if r.status != S_OK {
            return r.status;
        }
        collection_out(out, r.value)
    }
}

macro_rules! property {
    ($set:ident, $field:ident, $ty:ty) => {
        kwin64_fn! {
            fn $set(p: u64, v: $ty) -> i32 {
                edit_settings(p, dw::life(rt::pid(), p).revision, |t| t.$field = v)
            }
            fn $field(p: u64) -> $ty { settings(p).map(|t| t.$field).unwrap_or_default() }
        }
    };
}
property!(set_width, width, f32);
property!(set_height, height, f32);
property!(set_tab, tab, f32);
property!(set_align, align, u32);
property!(set_paragraph, paragraph, u32);
property!(set_wrap, wrap, u32);
property!(set_reading, reading, u32);
property!(set_flow, flow, u32);

fn set_range(p: u64, rev: u64, r: u64, key: u32, value: u64, text: &[u16]) -> i32 {
    dw::set_range(rt::pid(), p, rev, r as u32, (r >> 32) as u32, key, value, text)
}
fn range(p: u64, pos: u32, key: u32, r: u64) -> Option<u64> {
    let v = dw::get_range(rt::pid(), p, pos, key, false, None);
    if v.status != S_OK {
        return None;
    }
    put(r, [v.start, v.length]);
    Some(v.value)
}
fn base(p: u64, key: u32) -> u32 {
    dw::get_range(rt::pid(), p, 0, key, true, None).value as u32
}

macro_rules! scalar {
    ($set:ident, $key:ident, $range:ident, $ty:ty $(, $getter:ident)?) => {
        kwin64_fn! {
            fn $set(p: u64, v: $ty, r: u64) -> i32 {
                set_range(p, 0, r, dw::$key, v as u32 as u64, &[])
            }
            fn $range(p: u64, pos: u32, out: u64, r: u64) -> i32 {
                output(out, require!(range(p, pos, dw::$key, r)) as $ty)
            }
            $(fn $getter(p: u64) -> $ty { base(p, dw::$key) as $ty })?
        }
    };
}
scalar!(set_weight, WEIGHT, range_weight, u32, weight);
scalar!(set_style, STYLE, range_style, u32, style);
scalar!(set_stretch, STRETCH, range_stretch, u32, stretch);
scalar!(set_under, UNDERLINE, range_under, i32);
scalar!(set_strike, STRIKE, range_strike, i32);

kwin64_fn! {
    fn set_size(p: u64, v: f32, r: u64) -> i32 {
        set_range(p, 0, r, dw::SIZE, v.to_bits().into(), &[])
    }
    fn size(p: u64) -> f32 {
        f32::from_bits(base(p, dw::SIZE))
    }
    fn range_size(p: u64, pos: u32, out: u64, r: u64) -> i32 {
        output(out, f32::from_bits(require!(range(p, pos, dw::SIZE, r)) as u32))
    }
}

macro_rules! object {
    ($set:ident, $key:ident, $range:ident, $write:ident) => {
        kwin64_fn! {
            fn $set(p: u64, v: u64, r: u64) -> i32 {
                edit_refs(p, dw::$key, r, v, |rev| set_range(p, rev, r, dw::$key, v, &[]))
            }
            fn $range(p: u64, pos: u32, out: u64, r: u64) -> i32 {
                $write(out, require!(range(p, pos, dw::$key, r)))
            }
        }
    };
}
object!(set_collection, COLLECTION, range_collection, collection_out);
object!(set_effect, EFFECT, range_effect, object_out);
object!(set_inline, INLINE_OBJECT, range_inline, object_out);
object!(set_typography, STYLE_TYPOGRAPHY, range_typography, object_out);

fn string_out(p: u64, pos: u32, key: u32, base: bool, out: u64, n: u32, r: u64) -> i32 {
    if out == 0 {
        return E_INVALIDARG;
    }
    let size = dw::get_range(rt::pid(), p, pos, key, base, None);
    if size.status != S_OK {
        return size.status;
    }
    let mut buf = vec![0; (n as usize).min(size.value as usize + 1)];
    let value = dw::get_range(rt::pid(), p, pos, key, base, Some(&mut buf));
    put(r, [value.start, value.length]);
    if value.status == S_OK {
        copy(out, &buf[..=value.value as usize]);
    }
    value.status
}

macro_rules! strings {
    ($key:ident, $set:ident, $len:ident, $getter:ident, $range_len:ident, $range:ident) => {
        kwin64_fn! {
            fn $set(p: u64, v: u64, r: u64) -> i32 {
                set_range(p, 0, r, dw::$key, 0, &require!(guest_string(v)))
            }
            fn $len(p: u64) -> u32 { base(p, dw::$key) }
            fn $getter(p: u64, out: u64, n: u32) -> i32 { string_out(p, 0, dw::$key, true, out, n, 0) }
            fn $range_len(p: u64, pos: u32, out: u64, r: u64) -> i32 {
                output(out, require!(range(p, pos, dw::$key, r)) as u32)
            }
            fn $range(p: u64, pos: u32, out: u64, n: u32, r: u64) -> i32 {
                string_out(p, pos, dw::$key, false, out, n, r)
            }
        }
    };
}
strings!(FAMILY, set_name, name_len, name, range_name_len, range_name);
strings!(LOCALE, set_locale, locale_len, locale, range_locale_len, range_locale);

fn array_out<T: Default + Copy>(
    out: u64,
    n: u32,
    count: u64,
    fetch: impl Fn(&mut [T]) -> dw::Count,
) -> i32 {
    let size = fetch(&mut []);
    if !matches!(size.status, S_OK | SHORT) {
        return size.status;
    }
    if !put(count, size.count as u32) || (out == 0 && n != 0 && size.count != 0) {
        return E_INVALIDARG;
    }
    if n == 0 || size.count == 0 {
        return size.status;
    }
    let mut data = vec![T::default(); size.count.min(n as usize)];
    let result = fetch(&mut data);
    if matches!(result.status, S_OK | SHORT) {
        put(count, result.count as u32);
        copy(out, &data[..result.count.min(data.len())]);
    }
    result.status
}

kwin64_fn! {
    fn text_metrics(p: u64, out: u64) -> i32 {
        let mut m = dw::Metrics::default();
        let hr = dw::text_metrics(rt::pid(), p, &mut m);
        if hr != S_OK {
            return hr;
        }
        output(out, m)
    }
    fn line_metrics(p: u64, out: u64, n: u32, count: u64) -> i32 {
        array_out(out, n, count, |v| dw::line_metrics(rt::pid(), p, v))
    }
    fn overhang(_p: u64, out: u64) -> i32 {
        let mut m = [0.; 4];
        let hr = dw::overhang(&mut m);
        if hr != S_OK {
            return hr;
        }
        output(out, m)
    }
    fn clusters(p: u64, out: u64, n: u32, count: u64) -> i32 {
        array_out(out, n, count, |v| dw::clusters(rt::pid(), p, v))
    }
    fn min_width(p: u64, out: u64) -> i32 {
        let mut width = 0.;
        let hr = dw::min_width(rt::pid(), p, &mut width);
        if hr != S_OK {
            return hr;
        }
        output(out, width)
    }
    fn hit_point(p: u64, x: f32, y: f32, trailing: u64, inside: u64, out: u64) -> i32 {
        let r = dw::hit_point(rt::pid(), p, x, y);
        if r.status != S_OK {
            return r.status;
        }
        if !put(trailing, r.trailing) || !put(inside, r.inside) {
            return E_INVALIDARG;
        }
        output(out, r.hit)
    }
    fn hit_position(p: u64, pos: u32, trailing: i32, x: u64, y: u64, out: u64) -> i32 {
        let r = dw::hit_position(rt::pid(), p, pos, trailing != 0);
        if r.status != S_OK {
            return r.status;
        }
        if !put(x, r.x) || !put(y, r.y) {
            return E_INVALIDARG;
        }
        output(out, r.hit)
    }
    fn hit_range(p: u64, pos: u32, len: u32, ox: f32, oy: f32, out: u64, n: u32, count: u64) -> i32 {
        array_out(out, n, count, |v| dw::hit_range(rt::pid(), p, pos, len, ox, oy, v))
    }
}

fn guest_face(index: usize) -> u64 {
    let pid = rt::pid();
    let cached = dw::guest_face(pid, index, 0);
    if cached != 0 {
        return cached;
    }
    let candidate = alloc_com_obj(tables().vt_face, index as u64);
    let face = dw::guest_face(pid, index, candidate);
    if face != candidate && candidate != 0 {
        rt::free(candidate);
    }
    face
}

struct DrawingEffects(Vec<u64>);
impl Drop for DrawingEffects {
    fn drop(&mut self) {
        for &p in &self.0 {
            unref(p);
        }
    }
}

struct Renderer {
    method: u64,
    ptr: u64,
    context: u64,
    teb: u64,
}
impl Renderer {
    fn run(&self, r: &dw::Run, buf: &dw::DrawBuffers<'_>) -> i32 {
        let font = guest_face(r.face);
        if font == 0 {
            return E_FAIL;
        }
        // One aligned guest block contains the run, description, arrays and terminated strings.
        let n = r.count as u64;
        let len = u64::from(r.length);
        let run = rt::alloc(88 + 6 * r.count + 4 * r.length as usize + 2 * (r.locale_len + 2), true);
        if run == 0 {
            return E_FAIL;
        }
        let desc = run + 48;
        let advances = desc + 40;
        let ids = advances + 4 * n;
        let map = ids + 2 * n;
        let string = map + 2 * len;
        let lang = string + 2 * (len + 1);
        put(run, font);
        put(run + 8, r.size);
        put(run + 12, n as u32);
        put(run + 16, ids);
        put(run + 24, advances);
        put(desc, lang);
        put(desc + 8, string);
        put(desc + 16, r.length);
        put(desc + 24, map);
        put(desc + 32, r.pos);
        let text = r.pos as usize..(r.pos + r.length) as usize;
        let glyphs = r.first..r.first + r.count;
        copy(ids, &buf.ids[glyphs.clone()]);
        copy(advances, &buf.advances[glyphs]);
        copy(map, &buf.map[text.clone()]);
        copy(string, &buf.strings[text]);
        copy(lang, &buf.strings[r.locale..r.locale + r.locale_len]);
        let hr = callback(
            self.method,
            [
                self.ptr,
                self.context,
                r.x.to_bits().into(),
                r.y.to_bits().into(),
                r.mode.into(),
                run,
                desc,
                r.effect,
            ],
            self.teb,
        ) as i32;
        rt::free(run);
        hr
    }

    fn draw(&self, p: u64, ox: f32, oy: f32) -> i32 {
        let pid = rt::pid();
        let rev = dw::life(pid, p).revision;
        let size = dw::draw(pid, p, rev, ox, oy, dw::DrawBuffers::default());
        if !matches!(size.status, S_OK | SHORT) {
            return size.status;
        }
        let mut runs = vec![dw::Run::default(); size.runs];
        let mut ids = vec![0; size.glyphs];
        let mut advances = vec![0.; size.glyphs];
        let mut map = vec![0; size.units];
        let mut strings = vec![0; size.strings];
        let filled = dw::draw(
            pid,
            p,
            rev,
            ox,
            oy,
            dw::DrawBuffers {
                runs: &mut runs,
                ids: &mut ids,
                advances: &mut advances,
                map: &mut map,
                strings: &mut strings,
            },
        );
        if filled.status != S_OK {
            return filled.status;
        }
        let refs = match references(p, rev, true) {
            Ok(v) => v,
            Err(e) => return e,
        };
        if let Err(e) = retain_all(&refs) {
            return e;
        }
        let _effects = DrawingEffects(refs);
        let data = dw::DrawBuffers {
            ids: &mut ids,
            advances: &mut advances,
            map: &mut map,
            strings: &mut strings,
            ..Default::default()
        };
        for run in &runs {
            let hr = self.run(run, &data);
            if hr < 0 {
                return hr;
            }
        }
        S_OK
    }
}
win64_fn! {
    fn draw(p: u64, ctx: u64, renderer: u64, ox: f32, oy: f32) -> i32 {
        kernel(|teb| {
            let vt = require!(get::<u64>(renderer).filter(|v| *v != 0));
            let method = require!(get::<u64>(vt + 48).filter(|v| *v != 0));
            Renderer { method, ptr: renderer, context: ctx, teb }.draw(p, ox, oy)
        })
    }
}

fn bitmap(p: u64) -> Option<dw::Bitmap> {
    let mut b = dw::Bitmap::default();
    (dw::get_bitmap(rt::pid(), p, &mut b) == S_OK).then_some(b)
}

fn select_dib(dc: u64, w: u32, h: u32) -> Option<(u64, u64)> {
    let w = i32::try_from(w.max(1)).ok()?;
    let h = i32::try_from(h.max(1)).ok()?;
    let header = [40, w, -h, (32 << 16) | 1, 0, 0, 0, 0, 0, 0];
    let dib = gdi::CreateDIBSection(dc, &raw const header as u64, 0, 0, 0, 0);
    if dib == 0 {
        return None;
    }
    let old = gdi::SelectObject(dc, dib);
    if old == 0 {
        gdi::DeleteObject(dib);
        return None;
    }
    Some((dib, old))
}
kwin64_fn! {
    pub(super) fn create_bitmap(_p: u64, src: u64, w: u32, h: u32, out: u64) -> i32 {
        if !put(out, 0u64) {
            return E_INVALIDARG;
        }
        let dc = gdi::CreateCompatibleDC(src);
        if dc == 0 {
            return E_FAIL;
        }
        let Some((dib, _)) = select_dib(dc, w, h) else {
            gdi::DeleteDC(dc);
            return E_FAIL;
        };
        let hr = publish(tables().vt_bitmap_rt, 0, out, |p| dw::create_bitmap(rt::pid(), p, dc, dib, w, h));
        if hr != S_OK {
            gdi::DeleteDC(dc);
            gdi::DeleteObject(dib);
        }
        hr
    }
    fn memory_dc(p: u64) -> u64 {
        bitmap(p).map_or(0, |b| b.dc)
    }
    fn ppd(p: u64) -> f32 {
        bitmap(p).map_or(0., |b| b.ppd)
    }
    fn set_ppd(p: u64, v: f32) -> i32 {
        dw::set_ppd(rt::pid(), p, v)
    }
    fn transform(p: u64, out: u64) -> i32 {
        output(out, require!(bitmap(p)).xf)
    }
    fn set_transform(p: u64, xf: u64) -> i32 {
        let m = if xf == 0 { None } else { Some(require!(get::<dw::Matrix>(xf))) };
        dw::set_transform(rt::pid(), p, m.as_ref())
    }
    fn bitmap_size(p: u64, out: u64) -> i32 {
        let b = require!(bitmap(p));
        output(out, [b.width, b.height])
    }
    fn resize(p: u64, w: u32, h: u32) -> i32 {
        let b = require!(bitmap(p));
        let Some((dib, old)) = select_dib(b.dc, w, h) else {
            return E_FAIL;
        };
        let hr = dw::resize(rt::pid(), p, dib, w, h);
        if hr != S_OK {
            gdi::SelectObject(b.dc, old);
        }
        gdi::DeleteObject(if hr == S_OK { b.dib } else { dib });
        hr
    }
    fn draw_glyphs(
        p: u64,
        x: f32,
        y: f32,
        _mode: u32,
        run: u64,
        _params: u64,
        color: u32,
        rect: u64,
    ) -> i32 {
        let pid = rt::pid();
        let revision = dw::life(pid, p).revision;
        let b = require!(bitmap(p));
        let r = match analysis::raster(run, x, y, color, Some(p), 1., false) {
            Ok(r) => r,
            Err(hr) => return hr,
        };
        let mut hr = E_FAIL;
        let mut bounds = dw::Rect::default();
        let ok = gdi::draw_dc(b.dc, |g| {
            let Some(s) = g.dc_target(b.dc).and_then(|target| g.surface_mut(target)) else {
                return false;
            };
            if (s.width, s.height) != (b.width, b.height) || dw::sync_pixels(pid, p, &s.pixels) != S_OK {
                return false;
            }
            let paint = dw::draw_glyphs(pid, p, revision, r.origin, &r.samples, &r.mask);
            if paint.status != S_OK {
                hr = paint.status;
                return false;
            }
            bounds = paint.bounds;
            dw::pixels(pid, p, &mut s.pixels).status == S_OK
        });
        if ok == 0 {
            return hr;
        }
        put(rect, bounds);
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: [u8; 16] =
        [0x18, 0x68, 0x90, 0x9c, 0xd7, 0x31, 0xd3, 0x4f, 0xa1, 0x51, 0x7c, 0x5e, 0x22, 0x5d, 0xb5, 0x5a];
    fn out<T>(v: &mut T) -> u64 {
        core::ptr::from_mut(v) as u64
    }
    fn test_face() -> (u64, Arc<aluminos_font::Font>) {
        let r = dw::match_font(rt::pid(), 0, &utf16("Arial"), 400, 0, 5, usize::MAX);
        assert_eq!(r.status, S_OK);
        let face = guest_face(r.count);
        (face, raster_font(face).unwrap())
    }

    fn format() -> u64 {
        ensure_init();
        let mut f = 0u64;
        let family: Vec<_> = "Arial\0".encode_utf16().collect();
        assert_eq!(create_format(0, family.as_ptr() as u64, 0, 400, 0, 5, 20., 0, out(&mut f)), S_OK);
        assert_eq!(name_len(f), 5);
        f
    }
    fn layout(f: u64, s: &str, w: f32) -> u64 {
        let units: Vec<_> = s.encode_utf16().collect();
        let mut p = 0u64;
        assert_eq!(
            create_layout(0, units.as_ptr() as u64, units.len() as u32, f, w, 200., out(&mut p)),
            S_OK
        );
        p
    }
    #[test]
    fn vgui_slots_and_utf16_ranges() {
        let f = format();
        let p = layout(f, "A😀B", 200.);
        {
            let st = tables();
            for (table, slot, method) in [
                (st.vt_factory, 15, create_format as *const ()),
                (st.vt_factory, 18, create_layout as *const ()),
                (st.vt_factory, 19, create_gdi_layout as *const ()),
                (st.vt_gdi, 7, create_bitmap as *const ()),
                (st.vt_text_format, 20, name_len as *const ()),
                (st.vt_text_layout, 38, set_effect as *const ()),
                (st.vt_text_layout, 58, draw as *const ()),
                (st.vt_text_layout, 60, text_metrics as *const ()),
                (st.vt_bitmap_rt, 3, draw_glyphs as *const ()),
            ] {
                assert_eq!(get::<u64>(table + slot * 8u64), Some(method as u64));
            }
        }
        let mut alias = 0u64;
        assert_eq!(query(p, FORMAT.as_ptr() as u64, out(&mut alias)), S_OK);
        assert_eq!(alias, p);
        assert_eq!(release(alias), 1);
        let mut values = [[0u32; 2]; 3];
        let mut count = 0u32;
        assert_eq!(clusters(p, out(&mut values), 3, out(&mut count)), S_OK);
        assert_eq!(count, 3);
        assert_eq!(values[1][1] & 65535, 2);
        assert_eq!(set_size(p, 24., (2u64 << 32) | 1), S_OK);
        assert_eq!(set_weight(p, 700, (1u64 << 32) | 2), S_OK);
        let mut em = 0f32;
        let mut range = [0u32; 2];
        assert_eq!(range_size(p, 2, out(&mut em), out(&mut range)), S_OK);
        assert_eq!((em, range), (24., [1, 2]));
        assert_eq!(release(p), 0);
        assert_eq!(release(f), 0);
    }
    win64_fn! {
        fn edit_during_addref(this: u64) -> u32 {
            let layout = get::<u64>(this + 8).unwrap();
            set_align(layout, 2);
            2
        }
        fn record_release(this: u64) -> u32 {
            put(this + 16, 1u64);
            1
        }
    }

    #[test]
    fn reentrant_addref_keeps_newer_edit_and_balances_release() {
        let f = format();
        let p = layout(f, "abc", 200.);
        let vt = [0u64, edit_during_addref as *const () as u64, record_release as *const () as u64];
        let mut effect = [vt.as_ptr() as u64, p, 0];
        assert_eq!(set_effect(p, out(&mut effect), 1u64 << 32), E_FAIL);
        assert_eq!(effect[2], 1);
        assert_eq!(align(p), 2);
        let mut current = 1u64;
        assert_eq!(range_effect(p, 0, out(&mut current), 0), S_OK);
        assert_eq!(current, 0);
        assert_eq!(release(p), 0);
        assert_eq!(release(f), 0);
    }

    #[test]
    fn shared_sign_and_ranges_release_each_identity_once() {
        let f = format();
        let p = layout(f, "abc", 200.);
        let sign = format();
        let mut opt = [1u32, 46, 2];
        assert_eq!(set_trim(p, out(&mut opt), sign), S_OK);
        assert_eq!(set_effect(p, sign, 1u64 << 32), S_OK);
        assert_eq!(set_inline(p, sign, (1u64 << 32) | 1), S_OK);
        assert_eq!(set_typography(p, sign, (1u64 << 32) | 2), S_OK);
        assert_eq!(release(sign), 1);
        assert_eq!(set_trim(p, out(&mut opt), 0), S_OK);
        assert_eq!(set_effect(p, 0, 3u64 << 32), S_OK);
        assert_eq!(dw::life(rt::pid(), sign).refs, 1);
        assert_eq!(set_inline(p, 0, 3u64 << 32), S_OK);
        let mut typography = 0u64;
        assert_eq!(range_typography(p, 2, out(&mut typography), 0), S_OK);
        assert_eq!(typography, sign);
        assert_eq!(release(typography), 1);
        assert_eq!(set_typography(p, 0, 3u64 << 32), S_OK);
        assert_eq!(dw::life(rt::pid(), sign).status, E_INVALIDARG);
        assert_eq!(release(p), 0);
        assert_eq!(release(f), 0);
    }

    #[test]
    fn measured_wrap_newlines_and_hit_positions() {
        let f = format();
        let (face, font) = test_face();
        let a = font.glyph_metrics(font.glyph_index('A'), 20.).unwrap().advance;
        let m = face_metrics(face).unwrap().words;
        let k = 20. / f32::from(m[0]);
        let h = f32::from(m[1]) * k + (f32::from(m[2]) + f32::from(m[3] as i16)) * k;
        let p = layout(f, "AA AA\r\n", a * 2.1);
        let mut m = [0u32; 9];
        assert_eq!(text_metrics(p, out(&mut m)), S_OK);
        assert_eq!(m[8], 3);
        assert_eq!(f32::from_bits(m[2]), 2. * a);
        assert!(f32::from_bits(m[3]) > 2. * a);
        assert!((f32::from_bits(m[4]) - 3. * h).abs() < 0.001);
        let mut rows = [[0u32; 6]; 3];
        let mut n = 0u32;
        assert_eq!(line_metrics(p, 0, 0, out(&mut n)), SHORT);
        assert_eq!(n, 3);
        assert_eq!(line_metrics(p, out(&mut rows), 3, out(&mut n)), S_OK);
        assert_eq!(&rows[0][..3], &[3, 1, 0]);
        assert_eq!(&rows[1][..3], &[4, 2, 2]);
        let (mut x, mut y, mut info) = (0f32, 0f32, [0u32; 9]);
        assert_eq!(hit_position(p, 4, 0, out(&mut x), out(&mut y), out(&mut info)), S_OK);
        assert_eq!((x, y), (a, h));
        let (mut trailing, mut inside) = (0u32, 0u32);
        assert_eq!(
            hit_point(p, x + a * 0.75, y + 1., out(&mut trailing), out(&mut inside), out(&mut info)),
            S_OK
        );
        assert_eq!((info[0], trailing, inside), (4, 1, 1));
        let mut hits = [[0u32; 9]; 2];
        assert_eq!(hit_range(p, 1, 4, 10., 12., out(&mut hits), 1, out(&mut n)), SHORT);
        assert_eq!((n, hits[0][0], hits[0][1]), (2, 1, 2));
        assert_eq!(hit_range(p, 1, 4, 10., 12., out(&mut hits), 2, out(&mut n)), S_OK);
        assert_eq!((hits[1][0], hits[1][1], f32::from_bits(hits[1][3])), (3, 2, 12. + h));
        assert_eq!(set_wrap(p, 1), S_OK);
        assert_eq!(text_metrics(p, out(&mut m)), S_OK);
        assert_eq!(m[8], 2);
        assert_eq!(f32::from_bits(m[4]), 2. * h);
        assert_eq!(release(p), 0);
        assert_eq!(release(f), 0);
    }
    static RUNS: Mutex<Vec<(u32, u32, u64, f32, f32)>> = Mutex::new(Vec::new());
    win64_fn! {
        fn record(
            _this: u64,
            ctx: u64,
            x: f32,
            y: f32,
            mode: u32,
            run: u64,
            desc: u64,
            effect: u64,
        ) -> i32 {
            let pos = require!(get::<u32>(desc + 32));
            let len = require!(get::<u32>(desc + 16));
            RUNS.lock().push((pos, len, effect, x, y));
            draw_glyphs(
                ctx,
                x,
                y,
                mode,
                run,
                0,
                if effect != 0 { 0xff } else { 0xff0000 },
                0,
            )
        }
    }
    #[test]
    fn draw_splits_effects_and_blends_into_selected_bitmap() {
        let f = format();
        let p = layout(f, "ABC\nD", 200.);
        // A format is itself an IUnknown. Check that the layout owns it across Draw.
        assert_eq!(set_effect(p, f, (1u64 << 32) | 1), S_OK);
        assert_eq!(release(f), 1);
        let mut target = 0u64;
        assert_eq!(create_bitmap(0, 0, 1, 1, out(&mut target)), S_OK);
        let dc = memory_dc(target);
        assert_ne!(dc, 0);
        assert_eq!(resize(target, 160, 100), S_OK);
        assert_eq!(memory_dc(target), dc);
        let mut vt = [0u64; 7];
        vt[6] = record as *const () as u64;
        let renderer = vt.as_ptr() as u64;
        assert_eq!(draw(p, target, &raw const renderer as u64, 3., 4.), S_OK);
        let runs = core::mem::take(&mut *RUNS.lock());
        assert_eq!(
            runs.iter().map(|r| (r.0, r.1, r.2)).collect::<Vec<_>>(),
            [(0, 1, 0), (1, 1, f), (2, 1, 0), (4, 1, 0)]
        );
        assert!(runs[1].3 > runs[0].3 && runs[2].3 > runs[1].3);
        assert!(runs[3].4 > runs[0].4);
        assert_eq!(
            gdi::draw_dc(dc, |g| {
                let s = g.surface(g.dc_target(dc).unwrap()).unwrap();
                let red = s.pixels.iter().any(|v| v & 0xffffff == 0xff0000);
                let blue = s.pixels.iter().any(|v| v & 0xffffff == 0xff);
                let partial = s.pixels.iter().any(|v| (1..255).contains(&(v & 255)));
                red && blue && partial
            }),
            1
        );
        assert_eq!(release(p), 0);
        assert_eq!(dw::life(rt::pid(), f).status, E_INVALIDARG);
        assert_eq!(release(target), 0);
    }

    #[test]
    fn bitmap_transform_offsets_and_tight_bounds() {
        let f = format();
        let (face, font) = test_face();
        let id = font.glyph_index('W');
        let offsets = [2f32, 1.];
        let run = [
            face,
            u64::from(20f32.to_bits()) | (1u64 << 32),
            &raw const id as u64,
            0,
            offsets.as_ptr() as u64,
            0,
        ];
        let mut target = 0u64;
        assert_eq!(create_bitmap(0, 0, 120, 100, out(&mut target)), S_OK);
        assert_eq!(set_ppd(target, 2.), S_OK);
        let xf = [1f32, 0., 0., 1., 3., 5.];
        assert_eq!(set_transform(target, xf.as_ptr() as u64), S_OK);
        let mut bounds = [0i32; 4];
        assert_eq!(
            draw_glyphs(target, 4., 24., 0, run.as_ptr() as u64, 0, 0xff00, out(&mut bounds)),
            S_OK
        );
        let dc = memory_dc(target);
        assert_eq!(
            gdi::draw_dc(dc, |g| {
                let s = g.surface(g.dc_target(dc).unwrap()).unwrap();
                let meta = s.dib_meta.as_ref().unwrap();
                assert!(meta.top_down);
                let mut actual = [120, 100, 0, 0];
                for y in 0..100i32 {
                    for x in 0..120i32 {
                        let pixel =
                            get::<u32>(meta.bits_ptr + y as u64 * meta.stride as u64 + x as u64 * 4)
                                .unwrap();
                        if pixel & 0xffffff != 0 {
                            assert_eq!(pixel & 0xff00ff, 0);
                            actual = [
                                actual[0].min(x),
                                actual[1].min(y),
                                actual[2].max(x + 1),
                                actual[3].max(y + 1),
                            ];
                        }
                    }
                }
                actual == bounds
            }),
            1
        );
        let metric = font.glyph_metrics(id, 40.).unwrap();
        assert!((bounds[0] - 18 - metric.left).abs() <= 1);
        assert!((bounds[1] - 56 - metric.top).abs() <= 1);
        assert_eq!(set_transform(target, 0), S_OK);
        let mut actual = [0f32; 6];
        assert_eq!(transform(target, out(&mut actual)), S_OK);
        assert_eq!(actual, [1., 0., 0., 1., 0., 0.]);
        assert_eq!(release(target), 0);
        assert_eq!(release(f), 0);
    }
}
