#![forbid(unsafe_code)]
//! Horizontal DirectWrite layout. All text positions and cluster lengths are UTF-16 units.
use super::*;
use crate::{win64_extended::callback, win64_gdi as gdi};
use alloc::collections::BTreeSet;

const FORMAT: [u8; 16] = [
    0x18, 0x68, 0x90, 0x9c, 0xd7, 0x31, 0xd3, 0x4f, 0xa1, 0x51, 0x7c, 0x5e, 0x22, 0x5d, 0xb5, 0x5a,
];
const LAYOUT: [u8; 16] = [
    0x37, 0x70, 0x73, 0x53, 0x14, 0x6d, 0x0b, 0x41, 0x9b, 0xfe, 0x0b, 0x18, 0x2b, 0xb7, 0x09, 0x61,
];
const BITMAP: [u8; 16] = [
    0xa3, 0x32, 0x5a, 0x5e, 0xff, 0x8d, 0x73, 0x47, 0x9f, 0xf6, 0x06, 0x96, 0xea, 0xb7, 0x72, 0x67,
];
const SHORT: i32 = 0x8007007au32 as i32;
const IDENTITY: [f32; 6] = [1., 0., 0., 1., 0., 0.];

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

#[derive(Clone, PartialEq, Default)]
struct Style {
    family: Arc<str>,
    locale: Arc<str>,
    collection: u64,
    weight: u32,
    style: u32,
    stretch: u32,
    size: f32,
    under: i32,
    strike: i32,
    effect: u64,
    inline: u64,
    typography: u64,
}
#[derive(Clone, Default)]
struct Text {
    base: Style,
    spans: BTreeMap<u32, Style>,
    units: Arc<[u16]>,
    width: f32,
    height: f32,
    align: u32,
    paragraph: u32,
    wrap: u32,
    reading: u32,
    flow: u32,
    tab: f32,
    trim: [u32; 3],
    sign: u64,
    spacing: u32,
    line_height: f32,
    baseline: f32,
    mode: u32,
    scale: f32,
}
impl Text {
    fn at(&self, p: u32) -> &Style {
        self.spans
            .range(..=p)
            .next_back()
            .map_or(&self.base, |(_, v)| v)
    }
    fn change(&mut self, range: u64, edit: impl Fn(&mut Style)) {
        let start = range as u32;
        let end = start.saturating_add((range >> 32) as u32);
        if start >= end {
            return;
        }
        for p in [start, end] {
            let s = self.at(p).clone();
            self.spans.entry(p).or_insert(s);
        }
        for (_, s) in self.spans.range_mut(start..end) {
            edit(s);
        }
        let mut last = self.base.clone();
        self.spans.retain(|_, s| {
            if *s == last {
                return false;
            }
            last = s.clone();
            true
        });
    }
    fn references(&self) -> BTreeSet<u64> {
        core::iter::once(self.sign)
            .chain(
                core::iter::once(&self.base)
                    .chain(self.spans.values())
                    .flat_map(|s| [s.collection, s.effect, s.inline, s.typography]),
            )
            .filter(|&p| p != 0)
            .collect()
    }
}
#[derive(Clone, Copy)]
struct Bitmap {
    dc: u64,
    dib: u64,
    dims: [i32; 2],
    ppd: f32,
    xf: [f32; 6],
}
enum Object {
    Format(Arc<Text>),
    Layout(Arc<Text>),
    Bitmap(Bitmap),
}
#[derive(Default)]
pub(super) struct Objects {
    live: BTreeMap<u64, (u32, Object)>,
    // Font faces use the factory's process-lifetime vtable and stub reference counts.
    faces: BTreeMap<usize, u64>,
}
fn unref(p: u64) {
    if let Some(method) = get::<u64>(p)
        .filter(|v| *v != 0)
        .and_then(|v| get::<u64>(v + 16))
        .filter(|v| *v != 0)
    {
        callback(method, [p], rt::callback_teb());
    }
}
fn retain_all(iter: impl Iterator<Item = u64>) -> Result<(), i32> {
    let mut held = Vec::new();
    for p in iter {
        if let Err(e) = custom::retain(p) {
            for q in held {
                unref(q)
            }
            return Err(e);
        }
        held.push(p);
    }
    Ok(())
}
fn insert(obj: Object, out: u64) -> i32 {
    let vt = {
        let st = state();
        match obj {
            Object::Format(_) => st.vt_text_format,
            Object::Layout(_) => st.vt_text_layout,
            Object::Bitmap(_) => st.vt_bitmap_rt,
        }
    };
    if vt == 0 {
        return E_FAIL;
    }
    let ptr = alloc_com_obj(vt, 0);
    if ptr == 0 {
        return E_FAIL;
    }
    if let Object::Format(t) | Object::Layout(t) = &obj {
        if let Err(e) = retain_all(t.references().into_iter()) {
            rt::free(ptr);
            return e;
        }
    }
    state().text_objects.live.insert(ptr, (1, obj));
    put(out, ptr);
    S_OK
}
fn text(p: u64) -> Option<Arc<Text>> {
    match &state().text_objects.live.get(&p)?.1 {
        Object::Format(t) | Object::Layout(t) => Some(t.clone()),
        _ => None,
    }
}
macro_rules! require {
    ($v:expr) => {
        match $v {
            Some(v) => v,
            None => return E_INVALIDARG,
        }
    };
}
fn edit_text(p: u64, edit: impl FnOnce(&mut Text)) -> i32 {
    let mut st = state();
    let Some((_, Object::Format(t) | Object::Layout(t))) = st.text_objects.live.get_mut(&p) else {
        return E_INVALIDARG;
    };
    edit(Arc::make_mut(t));
    S_OK
}
// Guest AddRef/Release may reenter the factory. Commit only to the same snapshot.
fn edit_refs(p: u64, edit: impl FnOnce(&mut Text)) -> i32 {
    let old = require!(text(p));
    let mut next = (*old).clone();
    edit(&mut next);
    let before = old.references();
    let after = next.references();
    if let Err(e) = retain_all(after.difference(&before).copied()) {
        return e;
    }
    let committed = edit_text_snapshot(p, &old, next);
    let (keep, discard) = if committed {
        (&after, &before)
    } else {
        (&before, &after)
    };
    for &v in discard.difference(keep) {
        unref(v)
    }
    if committed { S_OK } else { E_FAIL }
}
fn edit_text_snapshot(p: u64, old: &Arc<Text>, next: Text) -> bool {
    let mut st = state();
    if let Some((_, Object::Format(t) | Object::Layout(t))) = st.text_objects.live.get_mut(&p)
        && Arc::ptr_eq(t, old)
    {
        *t = Arc::new(next);
        return true;
    }
    false
}
fn output<T: Copy>(out: u64, v: T) -> i32 {
    if put(out, v) { S_OK } else { E_INVALIDARG }
}
fn string_out(out: u64, n: u32, s: &str) -> i32 {
    if out == 0 {
        E_INVALIDARG
    } else if n == 0 || write_text(s, out, n) == 0 {
        SHORT
    } else {
        S_OK
    }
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
        let vt = state().vt_collection;
        font_set::output(vt, 0, out)
    } else {
        object_out(out, p)
    }
}
fn valid_size(v: f32) -> bool {
    v > 0. && v <= 16384.
}
fn make_layout(
    ptr: u64,
    len: u32,
    fmt: u64,
    w: f32,
    h: f32,
    scale: f32,
    mode: u32,
    out: u64,
) -> i32 {
    if !put(out, 0u64)
        || len > 1_048_576
        || (ptr == 0 && len != 0)
        || !(w >= 0. && h >= 0. && scale > 0. && scale.is_finite())
    {
        return E_INVALIDARG;
    }
    let mut t = (*require!(text(fmt))).clone();
    let mut units = Vec::with_capacity(len as usize);
    for i in 0..u64::from(len) {
        units.push(require!(get::<u16>(ptr + 2 * i)))
    }
    t.units = units.into();
    t.spans.clear();
    t.width = w;
    t.height = h;
    t.mode = mode;
    t.scale = scale;
    insert(Object::Layout(Arc::new(t)), out)
}
kwin64_fn! {
    fn query(p: u64, iid: u64, out: u64) -> i32 {
        let result = match &require!(state().text_objects.live.get(&p)).1 {
            Object::Format(_) => check_qi(p, iid, out, &[FORMAT]),
            Object::Layout(_) => check_qi(p, iid, out, &[FORMAT, LAYOUT]),
            Object::Bitmap(_) => check_qi(p, iid, out, &[BITMAP]),
        };
        if result == S_OK {
            addref(p);
        }
        result
    }
    fn addref(p: u64) -> u32 {
        let mut st = state();
        let Some((n, _)) = st.text_objects.live.get_mut(&p) else {
            return 0;
        };
        *n = n.saturating_add(1);
        *n
    }
    fn release(p: u64) -> u32 {
        let obj = {
            let mut st = state();
            let Some((n, _)) = st.text_objects.live.get_mut(&p) else {
                return 0;
            };
            *n -= 1;
            if *n != 0 {
                return *n;
            }
            st.text_objects.live.remove(&p).unwrap().1
        };
        match obj {
            Object::Bitmap(b) => {
                gdi::DeleteDC(b.dc);
                gdi::DeleteObject(b.dib);
            }
            Object::Format(t) | Object::Layout(t) => {
                for v in t.references() {
                    unref(v)
                }
            }
        }
        rt::free(p);
        0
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
        if !put(out, 0u64) || family == 0 || !valid_size(em) || w > 999 || s > 2 || stretch_value > 9 {
            return E_INVALIDARG;
        }
        let base = Style {
            family: require!(wide(family)).into(),
            locale: if lang == 0 {
                Arc::from("")
            } else {
                require!(wide(lang)).into()
            },
            collection: col,
            weight: w,
            style: s,
            stretch: stretch_value,
            size: em,
            ..Style::default()
        };
        insert(
            Object::Format(Arc::new(Text {
                base,
                tab: 4. * em,
                scale: 1.,
                ..Text::default()
            })),
            out,
        )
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
        make_layout(ptr, len, fmt, w, h, 1., 0, out)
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
        let m = if xf == 0 {
            IDENTITY
        } else {
            require!(get::<[f32; 6]>(xf))
        };
        make_layout(
            ptr,
            len,
            fmt,
            w,
            h,
            dpi * m[0].abs(),
            if natural != 0 { 2 } else { 1 },
            out,
        )
    }
    fn set_trim(p: u64, opts: u64, sign: u64) -> i32 {
        let val = require!(get::<[u32; 3]>(opts));
        if val[0] > 2 {
            return E_INVALIDARG;
        }
        edit_refs(p, |t| {
            t.trim = val;
            t.sign = sign
        })
    }
    fn trim(p: u64, opts: u64, sign: u64) -> i32 {
        let t = require!(text(p));
        if !put(opts, t.trim) {
            return E_INVALIDARG;
        }
        if sign == 0 {
            S_OK
        } else {
            object_out(sign, t.sign)
        }
    }
    fn set_spacing(p: u64, m: u32, h: f32, b: f32) -> i32 {
        if m > 2 || !h.is_finite() || h < 0. || !b.is_finite() {
            return E_INVALIDARG;
        }
        edit_text(p, |t| {
            t.spacing = m;
            t.line_height = h;
            t.baseline = b
        })
    }
    fn spacing(p: u64, m: u64, h: u64, b: u64) -> i32 {
        let t = require!(text(p));
        if put(m, t.spacing) && put(h, t.line_height) && put(b, t.baseline) {
            S_OK
        } else {
            E_INVALIDARG
        }
    }
    fn collection(p: u64, out: u64) -> i32 {
        collection_out(out, require!(text(p)).base.collection)
    }
}
macro_rules! property {
    ($set:ident,$field:ident,$ty:ty,$valid:expr) => {
        kwin64_fn! {
        fn $set(p:u64,v:$ty)->i32{if !($valid)(v){return E_INVALIDARG}edit_text(p,|t|t.$field=v)}
        fn $field(p:u64)->$ty{text(p).map(|t|t.$field).unwrap_or_default()}
        }
    };
}
property!(set_width, width, f32, |v| v >= 0.);
property!(set_height, height, f32, |v| v >= 0.);
property!(set_tab, tab, f32, |v: f32| v > 0. && v.is_finite());
property!(set_align, align, u32, |v| v <= 3);
property!(set_paragraph, paragraph, u32, |v| v <= 2);
property!(set_wrap, wrap, u32, |v| v <= 4);
property!(set_reading, reading, u32, |v| v <= 3);
property!(set_flow, flow, u32, |v| v <= 3);
// Report the maximal interval of this property, ignoring unrelated style boundaries.
fn interval<'a>(
    t: &'a Text,
    pos: u32,
    out: u64,
    same: impl Fn(&Style, &Style) -> bool,
) -> &'a Style {
    let v = t.at(pos);
    if out != 0 {
        let mut start = 0;
        let mut end = u32::MAX;
        for (&at, _) in t.spans.range(..=pos).rev() {
            start = at;
            if at == 0 || !same(v, t.at(at - 1)) {
                break;
            }
            start = 0;
        }
        for (&at, s) in t.spans.range(pos.saturating_add(1)..) {
            if !same(v, s) {
                end = at;
                break;
            }
        }
        put(out, [start, end - start]);
    }
    v
}
macro_rules! scalar {
 ($set:ident,$field:ident,$range:ident,$ty:ty,$valid:expr $(,$getter:ident)?)=>{
 kwin64_fn!{
 fn $set(p:u64,v:$ty,r:u64)->i32{
 if !($valid)(v){return E_INVALIDARG}
 edit_text(p,|t|t.change(r,|s|s.$field=v))
 }
 fn $range(p:u64,pos:u32,out:u64,r:u64)->i32{
 let t=require!(text(p));output(out,interval(&t,pos,r,|a,b|a.$field==b.$field).$field)
 }
 $(fn $getter(p:u64)->$ty{text(p).map(|t|t.base.$field).unwrap_or_default()})?
 }
 };
}
scalar!(set_weight, weight, range_weight, u32, |v| v <= 999, weight);
scalar!(set_style, style, range_style, u32, |v| v <= 2, style);
scalar!(
    set_stretch,
    stretch,
    range_stretch,
    u32,
    |v| v <= 9,
    stretch
);
scalar!(set_size, size, range_size, f32, valid_size, size);
scalar!(set_under, under, range_under, i32, |_| true);
scalar!(set_strike, strike, range_strike, i32, |_| true);

macro_rules! object {
    ($set:ident,$field:ident,$range:ident,$write:ident) => {
        kwin64_fn! {
        fn $set(p:u64,v:u64,r:u64)->i32{edit_refs(p,|t|t.change(r,|s|s.$field=v))}
        fn $range(p:u64,pos:u32,out:u64,r:u64)->i32{
        let t=require!(text(p));$write(out,interval(&t,pos,r,|a,b|a.$field==b.$field).$field)
        }
        }
    };
}
object!(set_collection, collection, range_collection, collection_out);
object!(set_effect, effect, range_effect, object_out);
object!(set_inline, inline, range_inline, object_out);
object!(set_typography, typography, range_typography, object_out);

macro_rules! strings {
 ($field:ident,$set:ident,$len:ident,$getter:ident,$range_len:ident,$range:ident)=>{
 kwin64_fn!{
 fn $set(p:u64,v:u64,r:u64)->i32{
 let val:Arc<str>=require!(wide(v)).into();edit_text(p,|t|t.change(r,|s|s.$field=val.clone()))
 }
 fn $len(p:u64)->u32{text(p).map_or(0,|t|t.base.$field.encode_utf16().count() as u32)}
 fn $getter(p:u64,out:u64,n:u32)->i32{string_out(out,n,&require!(text(p)).base.$field)}
 fn $range_len(p:u64,pos:u32,out:u64,r:u64)->i32{
 let t=require!(text(p));output(out,interval(&t,pos,r,|a,b|a.$field==b.$field).$field.encode_utf16().count() as u32)
 }
 fn $range(p:u64,pos:u32,out:u64,n:u32,r:u64)->i32{
 let t=require!(text(p));string_out(out,n,&interval(&t,pos,r,|a,b|a.$field==b.$field).$field)
 }
 }
 };
}
strings!(family, set_name, name_len, name, range_name_len, range_name);
strings!(
    locale,
    set_locale,
    locale_len,
    locale,
    range_locale_len,
    range_locale
);

#[derive(Clone)]
struct Face {
    index: usize,
    font: Arc<aluminos_font::Font>,
    ascent: f32,
    below: f32,
}
fn resolve(s: &Style) -> Option<Face> {
    let st = state();
    let mask = custom::mask(s.collection, &st);
    let (index, f) = st
        .families
        .iter()
        .enumerate()
        .filter(|(i, _)| mask & (1u64 << i) != 0)
        .min_by_key(|(_, f)| {
            (
                !f.name.eq_ignore_ascii_case(&s.family),
                f.metrics.rank(s.weight, s.style),
            )
        })?;
    let m = f.metrics.words;
    let k = s.size / m[0].max(1) as f32;
    Some(Face {
        index,
        font: f.parsed.clone(),
        ascent: m[1] as f32 * k,
        below: (m[2] as f32 + m[3] as i16 as f32) * k,
    })
}
struct Glyph {
    pos: u32,
    len: u32,
    id: u16,
    advance: f32,
    x: f32,
    space: bool,
    newline: bool,
    tab: bool,
    span: usize,
}
struct Line {
    from: usize,
    to: usize,
    pos: u32,
    end: u32,
    tail: u32,
    newline: u32,
    width: f32,
    full: f32,
    x: f32,
    y: f32,
    height: f32,
    baseline: f32,
}
struct Measured {
    glyphs: Vec<Glyph>,
    lines: Vec<Line>,
    faces: Vec<Face>,
    minimum: f32,
    height: f32,
    top: f32,
}
fn aligned(align: u32, available: f32, used: f32) -> f32 {
    if !available.is_finite() {
        return 0.;
    }
    match align {
        1 => available - used,
        2 => (available - used) * 0.5,
        _ => 0.,
    }
}
impl Measured {
    fn build(t: &Text) -> Option<Self> {
        let mut faces = alloc::vec![resolve(&t.base)?];
        let mut glyphs = Vec::new();
        let mut pos = 0;
        let mut span = 0;
        let mut prev = &t.base;
        let mut word = 0f32;
        let mut minimum = 0f32;
        let mut chars = char::decode_utf16(t.units.iter().copied()).peekable();
        while let Some(c) = chars.next() {
            let ch = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            let mut len = ch.len_utf16() as u32;
            if ch == '\r' && chars.peek() == Some(&Ok('\n')) {
                chars.next();
                len += 1
            }
            let newline = matches!(ch, '\r' | '\n' | '\u{2028}' | '\u{2029}');
            let space = ch.is_whitespace() && ch != '\u{a0}';
            let s = t.at(pos);
            if !core::ptr::eq(s, prev) {
                span = faces.len();
                faces.push(resolve(s)?);
                prev = s
            }
            let font = &faces[span].font;
            let id = font.glyph_index(if ch == '\t' { ' ' } else { ch });
            let mut advance = if newline {
                0.
            } else {
                font.glyph_metrics(id, s.size).ok()?.advance
            };
            if t.mode == 1 {
                advance = ((advance * t.scale + 0.5) as u32) as f32 / t.scale
            }
            if space {
                word = 0.
            } else {
                word += advance;
                minimum = minimum.max(word)
            }
            glyphs.push(Glyph {
                pos,
                len,
                id,
                advance,
                x: 0.,
                space,
                newline,
                tab: ch == '\t',
                span,
            });
            pos += len;
        }
        let mut lines = Vec::new();
        let mut height = 0.;
        let mut from = 0;
        loop {
            let mut to = from;
            let mut x = 0.;
            let mut boundary = from;
            while to < glyphs.len() {
                let g = &mut glyphs[to];
                if g.newline {
                    g.x = x;
                    to += 1;
                    break;
                }
                if g.tab {
                    g.advance = t.tab - x % t.tab
                }
                if t.wrap != 1
                    && t.width > 0.
                    && t.width.is_finite()
                    && to > from
                    && x + g.advance > t.width
                    && !g.space
                {
                    if t.wrap != 4 && boundary > from {
                        to = boundary;
                        break;
                    }
                    if t.wrap != 3 {
                        break;
                    }
                }
                g.x = x;
                x += g.advance;
                to += 1;
                if g.space {
                    boundary = to
                }
            }
            let row = &glyphs[from..to];
            let start = row.first().map_or(pos, |g| g.pos);
            let end = row.last().map_or(pos, |g| g.pos + g.len);
            let newline = row.last().filter(|g| g.newline).map_or(0, |g| g.len);
            let last = row.iter().rev().find(|g| !g.space);
            let width = last.map_or(0., |g| g.x + g.advance);
            let tail = end - last.map_or(start, |g| g.pos + g.len);
            let full = row.last().map_or(0., |g| g.x + g.advance);
            let mut baseline = 0f32;
            let mut below = 0f32;
            for g in row {
                let f = &faces[g.span];
                baseline = baseline.max(f.ascent);
                below = below.max(f.below)
            }
            if row.is_empty() {
                baseline = faces[0].ascent;
                below = faces[0].below
            }
            let mut h = baseline + below;
            if t.spacing == 1 {
                h = t.line_height;
                baseline = t.baseline
            }
            let align = if t.reading == 1 && t.align < 2 {
                1 - t.align
            } else {
                t.align
            };
            lines.push(Line {
                from,
                to,
                pos: start,
                end,
                tail,
                newline,
                width,
                full,
                x: aligned(align, t.width, width),
                y: height,
                height: h,
                baseline,
            });
            height += h;
            from = to;
            if from == glyphs.len() && newline == 0 {
                break;
            }
        }
        let top = aligned(t.paragraph, t.height, height);
        for l in &mut lines {
            l.y += top
        }
        Some(Self {
            glyphs,
            lines,
            faces,
            minimum,
            height,
            top,
        })
    }
    fn metrics(&self, t: &Text) -> [u32; 9] {
        let mut left = f32::MAX;
        let mut width = 0f32;
        let mut full = 0f32;
        for l in &self.lines {
            left = left.min(l.x);
            width = width.max(l.width);
            full = full.max(l.full)
        }
        [
            left.to_bits(),
            self.top.to_bits(),
            width.to_bits(),
            full.to_bits(),
            self.height.to_bits(),
            t.width.to_bits(),
            t.height.to_bits(),
            1,
            self.lines.len() as u32,
        ]
    }
    fn row(&self, l: &Line) -> &[Glyph] {
        &self.glyphs[l.from..l.to]
    }
}
fn array_out<const N: usize>(
    dst: u64,
    cap: u32,
    count: u64,
    items: impl ExactSizeIterator<Item = [u32; N]>,
) -> i32 {
    let len = items.len() as u32;
    if !put(count, len) || (dst == 0 && cap != 0 && len != 0) {
        return E_INVALIDARG;
    }
    for (i, v) in items.take(cap as usize).enumerate() {
        put(dst + (i * N * 4) as u64, v);
    }
    if cap < len { SHORT } else { S_OK }
}
kwin64_fn! {
    fn text_metrics(p: u64, out: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        output(out, m.metrics(&t))
    }
    fn line_metrics(p: u64, out: u64, n: u32, count: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        array_out(
            out,
            n,
            count,
            m.lines.iter().map(|l| {
                [
                    l.end - l.pos,
                    l.tail,
                    l.newline,
                    l.height.to_bits(),
                    l.baseline.to_bits(),
                    0,
                ]
            }),
        )
    }
    fn overhang(_p: u64, out: u64) -> i32 {
        output(out, [0f32; 4])
    }
    fn clusters(p: u64, out: u64, n: u32, count: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        array_out(
            out,
            n,
            count,
            m.glyphs.iter().map(|g| {
                let flags = u32::from(g.space || g.pos + g.len == t.units.len() as u32)
                    | (u32::from(g.space && !g.newline) << 1)
                    | (u32::from(g.newline) << 2);
                [g.advance.to_bits(), g.len | (flags << 16)]
            }),
        )
    }
    fn min_width(p: u64, out: u64) -> i32 {
        let t = require!(text(p));
        output(out, require!(Measured::build(&t)).minimum)
    }
}
fn hit(l: &Line, pos: u32, len: u32, x: f32, w: f32, ox: f32, oy: f32) -> [u32; 9] {
    [
        pos,
        len,
        (ox + l.x + x).to_bits(),
        (oy + l.y).to_bits(),
        w.to_bits(),
        l.height.to_bits(),
        0,
        1,
        0,
    ]
}
fn one_hit(l: &Line, g: Option<&Glyph>) -> [u32; 9] {
    if let Some(g) = g {
        hit(l, g.pos, g.len, g.x, g.advance, 0., 0.)
    } else {
        hit(l, l.end, 0, l.full, 0., 0., 0.)
    }
}
kwin64_fn! {
    fn hit_point(p: u64, x: f32, y: f32, trailing: u64, inside: u64, out: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        let l = m
            .lines
            .iter()
            .find(|l| y < l.y + l.height)
            .unwrap_or_else(|| m.lines.last().unwrap());
        let row = m.row(l);
        let g = row
            .iter()
            .find(|g| x < l.x + g.x + g.advance)
            .or_else(|| row.last());
        if !put(
            trailing,
            i32::from(g.is_some_and(|g| x >= l.x + g.x + g.advance * 0.5)),
        ) || !put(
            inside,
            i32::from(y >= l.y && y < l.y + l.height && x >= l.x && x < l.x + l.full),
        ) {
            return E_INVALIDARG;
        }
        output(out, one_hit(l, g))
    }
    fn hit_position(p: u64, pos: u32, trailing: i32, x: u64, y: u64, out: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        let l = m
            .lines
            .iter()
            .find(|l| pos < l.end)
            .unwrap_or_else(|| m.lines.last().unwrap());
        let g = m.row(l).iter().find(|g| pos < g.pos + g.len);
        let offset = g.map_or(
            l.full,
            |g| if trailing != 0 { g.x + g.advance } else { g.x },
        );
        if !put(x, l.x + offset) || !put(y, l.y) {
            return E_INVALIDARG;
        }
        output(out, one_hit(l, g))
    }
    fn hit_range(p: u64, pos: u32, len: u32, ox: f32, oy: f32, out: u64, n: u32, count: u64) -> i32 {
        let t = require!(text(p));
        let m = require!(Measured::build(&t));
        let end = pos.saturating_add(len);
        let mut results = Vec::new();
        for l in &m.lines {
            if len == 0 || pos >= l.end || end <= l.pos {
                continue;
            }
            let row = m.row(l);
            let Some(a) = row.iter().find(|g| g.pos + g.len > pos) else {
                continue;
            };
            let Some(b) = row.iter().rev().find(|g| g.pos < end) else {
                continue;
            };
            results.push(hit(
                l,
                a.pos,
                b.pos + b.len - a.pos,
                a.x,
                b.x + b.advance - a.x,
                ox,
                oy,
            ));
        }
        array_out(out, n, count, results.into_iter())
    }
}
fn guest_face(index: usize) -> u64 {
    let mut st = state();
    let vt = st.vt_face;
    if let Some(&v) = st.text_objects.faces.get(&index) {
        return v;
    }
    let v = alloc_com_obj(vt, index as u64);
    if v != 0 {
        st.text_objects.faces.insert(index, v);
    }
    v
}
// Keep the snapshot's effects alive if the renderer changes the layout during Draw.
struct DrawingEffects(BTreeSet<u64>);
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
    fn run(&self, t: &Text, face: &Face, row: &[Glyph], x: f32, y: f32) -> i32 {
        let first = &row[0];
        let last = row.last().unwrap();
        let s = t.at(first.pos);
        let font = guest_face(face.index);
        if font == 0 {
            return E_FAIL;
        }
        let units = &t.units[first.pos as usize..(last.pos + last.len) as usize];
        let n = row.len() as u64;
        let len = units.len() as u64;
        // One aligned guest block for both structures, advances, indices, cluster map and strings.
        let run = rt::alloc(
            88 + 6 * row.len() + 4 * units.len() + 2 * (s.locale.encode_utf16().count() + 2),
            true,
        );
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
        put(run + 8, s.size);
        put(run + 12, n as u32);
        put(run + 16, ids);
        put(run + 24, advances);
        put(desc, lang);
        put(desc + 8, string);
        put(desc + 16, len as u32);
        put(desc + 24, map);
        put(desc + 32, first.pos);
        copy(string, units);
        write_text(&s.locale, lang, u32::MAX);
        for (i, g) in row.iter().enumerate() {
            put(ids + 2 * i as u64, g.id);
            put(advances + 4 * i as u64, g.advance);
            for j in 0..g.len {
                put(map + 2 * u64::from(g.pos - first.pos + j), i as u16);
            }
        }
        let rc = callback(
            self.method,
            [
                self.ptr,
                self.context,
                x.to_bits().into(),
                y.to_bits().into(),
                t.mode.into(),
                run,
                desc,
                s.effect,
            ],
            self.teb,
        ) as i32;
        rt::free(run);
        rc
    }
}
win64_fn! {
    fn draw(p: u64, ctx: u64, renderer: u64, ox: f32, oy: f32) -> i32 {
        kernel(|teb| {
            let vt = require!(get::<u64>(renderer).filter(|v| *v != 0));
            let method = require!(get::<u64>(vt + 48).filter(|v| *v != 0));
            let r = Renderer {
                method,
                ptr: renderer,
                context: ctx,
                teb,
            };
            let t = require!(text(p));
            let m = require!(Measured::build(&t));
            let effects: BTreeSet<_> = t
                .spans
                .values()
                .map(|s| s.effect)
                .filter(|&v| v != 0)
                .collect();
            if let Err(e) = retain_all(effects.iter().copied()) {
                return e;
            }
            let _effects = DrawingEffects(effects);
            for l in &m.lines {
                let mut row = m.row(l);
                while let Some(first) = row.first() {
                    if first.newline {
                        break;
                    }
                    let n = row
                        .iter()
                        .take(4096)
                        .take_while(|g| g.span == first.span && !g.newline)
                        .count();
                    let rc = r.run(
                        &t,
                        &m.faces[first.span],
                        &row[..n],
                        ox + l.x + first.x,
                        oy + l.y + l.baseline,
                    );
                    if rc < 0 {
                        return rc;
                    }
                    row = &row[n..];
                }
            }
            S_OK
        })
    }
}

fn bitmap(p: u64) -> Option<Bitmap> {
    match state().text_objects.live.get(&p)?.1 {
        Object::Bitmap(b) => Some(b),
        _ => None,
    }
}
fn edit_bitmap(p: u64, edit: impl FnOnce(&mut Bitmap)) -> i32 {
    let mut st = state();
    let Some((_, Object::Bitmap(b))) = st.text_objects.live.get_mut(&p) else {
        return E_INVALIDARG;
    };
    edit(b);
    S_OK
}
fn select_dib(dc: u64, w: u32, h: u32) -> Option<(u64, [i32; 2])> {
    let w = i32::try_from(w.max(1)).ok()?;
    let h = i32::try_from(h.max(1)).ok()?;
    let header = [40, w, -h, (32 << 16) | 1, 0, 0, 0, 0, 0, 0];
    let dib = gdi::CreateDIBSection(dc, &raw const header as u64, 0, 0, 0, 0);
    if dib == 0 {
        return None;
    }
    if gdi::SelectObject(dc, dib) == 0 {
        gdi::DeleteObject(dib);
        return None;
    }
    Some((dib, [w, h]))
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
        let Some((dib, dims)) = select_dib(dc, w, h) else {
            gdi::DeleteDC(dc);
            return E_FAIL;
        };
        let rc = insert(
            Object::Bitmap(Bitmap {
                dc,
                dib,
                dims,
                ppd: 1.,
                xf: IDENTITY,
            }),
            out,
        );
        if rc < 0 {
            gdi::DeleteDC(dc);
            gdi::DeleteObject(dib);
        }
        rc
    }
    fn memory_dc(p: u64) -> u64 {
        bitmap(p).map_or(0, |b| b.dc)
    }
    fn ppd(p: u64) -> f32 {
        bitmap(p).map_or(0., |b| b.ppd)
    }
    fn set_ppd(p: u64, v: f32) -> i32 {
        if !v.is_finite() || v <= 0. {
            return E_INVALIDARG;
        }
        edit_bitmap(p, |b| b.ppd = v)
    }
    fn transform(p: u64, out: u64) -> i32 {
        output(out, require!(bitmap(p)).xf)
    }
    fn set_transform(p: u64, xf: u64) -> i32 {
        let m = if xf == 0 {
            IDENTITY
        } else {
            require!(get::<[f32; 6]>(xf))
        };
        if !m.iter().all(|v| v.is_finite()) {
            return E_INVALIDARG;
        }
        edit_bitmap(p, |b| b.xf = m)
    }
    fn bitmap_size(p: u64, out: u64) -> i32 {
        output(out, require!(bitmap(p)).dims)
    }
    fn resize(p: u64, w: u32, h: u32) -> i32 {
        let b = require!(bitmap(p));
        let Some((dib, dims)) = select_dib(b.dc, w, h) else {
            return E_FAIL;
        };
        let rc = edit_bitmap(p, |b| {
            b.dims = dims;
            b.dib = dib;
        });
        gdi::DeleteObject(if rc == S_OK { b.dib } else { dib });
        rc
    }
}
struct Ink {
    x: f32,
    y: f32,
    w: usize,
    h: usize,
    mask: Vec<u8>,
}
struct Raster {
    ink: Vec<Ink>,
    matrix: [f32; 4],
}
fn rounded(v: f32) -> i32 {
    (v + if v < 0. { -0.5 } else { 0.5 }) as i32
}
impl Raster {
    fn read(b: Bitmap, x: f32, y: f32, run: u64) -> Result<Self, i32> {
        let face = get::<u64>(run).ok_or(E_INVALIDARG)?;
        let em = get::<f32>(run + 8).ok_or(E_INVALIDARG)?;
        let count = get::<u32>(run + 12).ok_or(E_INVALIDARG)?;
        let ids = get::<u64>(run + 16).ok_or(E_INVALIDARG)?;
        let advances = get::<u64>(run + 24).ok_or(E_INVALIDARG)?;
        let offsets = get::<u64>(run + 32).ok_or(E_INVALIDARG)?;
        if get::<i32>(run + 40) != Some(0) {
            return Err(E_NOTIMPL);
        }
        let rtl = get::<u32>(run + 44).ok_or(E_INVALIDARG)? & 1 != 0;
        if count > 65536 || ids == 0 || face == 0 {
            return Err(E_INVALIDARG);
        }
        let font = {
            let st = state();
            if get::<u64>(face) != Some(st.vt_face) {
                return Err(E_INVALIDARG);
            }
            st.families
                .get(obj_tag(face) as usize)
                .ok_or(E_INVALIDARG)?
                .parsed
                .clone()
        };
        let [a, bx, c, d, dx, dy] = b.xf;
        // Rasterize uniform scaling at device resolution. Only the residual affine
        // transform needs inverse sampling in the destination pixel grid.
        let scale = if bx == 0. && c == 0. && a == d && a > 0. {
            a
        } else {
            1.
        };
        let px = em * b.ppd * scale;
        if !(px > 0. && px <= 1024.) {
            return Err(E_INVALIDARG);
        }
        let mut ink = Vec::new();
        let mut pen = x;
        let mut budget = 16usize * 1024 * 1024;
        for i in 0..u64::from(count) {
            let id = get::<u16>(ids + 2 * i).ok_or(E_INVALIDARG)?;
            let m = font.glyph_metrics(id, px).map_err(|_| E_INVALIDARG)?;
            let advance = if advances == 0 {
                m.advance / (scale * b.ppd)
            } else {
                get::<f32>(advances + 4 * i).ok_or(E_INVALIDARG)?
            };
            let [ox, oy] = if offsets == 0 {
                [0.; 2]
            } else {
                get::<[f32; 2]>(offsets + 8 * i).ok_or(E_INVALIDARG)?
            };
            if rtl {
                pen -= advance
            }
            let u = pen + if rtl { -ox } else { ox };
            let v = y - oy;
            let left = (a * u + c * v + dx) * b.ppd;
            let top = (bx * u + d * v + dy) * b.ppd;
            if !advance.is_finite() || !left.is_finite() || !top.is_finite() {
                return Err(E_INVALIDARG);
            }
            if !rtl {
                pen += advance
            }
            if m.width == 0 || m.height == 0 {
                continue;
            }
            budget = budget
                .checked_sub(m.width.saturating_mul(m.height))
                .ok_or(E_INVALIDARG)?;
            let mask = font.glyph_coverage(id, px, false).map_err(|_| E_FAIL)?;
            ink.push(Ink {
                x: rounded(left) as f32 + (a * m.left as f32 + c * m.top as f32) / scale,
                y: rounded(top) as f32 + (bx * m.left as f32 + d * m.top as f32) / scale,
                w: m.width,
                h: m.height,
                mask,
            });
        }
        Ok(Self {
            ink,
            matrix: [a / scale, bx / scale, c / scale, d / scale],
        })
    }
    fn paint(&self, s: &mut aluminos_win64::gdi::GdiSurface, color: u32) -> [i32; 4] {
        let [a, b, c, d] = self.matrix;
        let det = a * d - b * c;
        if det == 0. || !det.is_finite() {
            return [0; 4];
        }
        let src = aluminos_win64::gdi::colorref_to_bgra32(color);
        let mut bounds = [i32::MAX, i32::MAX, 0, 0];
        for g in &self.ink {
            let (w, h) = (g.w as f32, g.h as f32);
            let extent = |origin: f32, u: f32, v: f32, limit: u32| {
                let lo = origin + u.min(0.) + v.min(0.);
                let hi = origin + u.max(0.) + v.max(0.);
                (lo.max(0.) as i32)..((hi + 1.).min(limit as f32) as i32)
            };
            let columns = extent(g.x, a * w, c * h, s.width);
            for y in extent(g.y, b * w, d * h, s.height) {
                for x in columns.clone() {
                    let u = x as f32 + 0.5 - g.x;
                    let v = y as f32 + 0.5 - g.y;
                    let col = (d * u - c * v) / det;
                    let row = (a * v - b * u) / det;
                    if !(col >= 0. && row >= 0. && col < w && row < h) {
                        continue;
                    }
                    let alpha = u32::from(g.mask[row as usize * g.w + col as usize]);
                    if alpha == 0 {
                        continue;
                    }
                    let dst = &mut s.pixels[y as usize * s.width as usize + x as usize];
                    let mut pixel = 0xff000000;
                    for shift in [0, 8, 16] {
                        let fg = (src >> shift) & 255;
                        let bg = (*dst >> shift) & 255;
                        pixel |= ((fg * alpha + bg * (255 - alpha) + 127) / 255) << shift;
                    }
                    *dst = pixel;
                    bounds = [
                        bounds[0].min(x),
                        bounds[1].min(y),
                        bounds[2].max(x + 1),
                        bounds[3].max(y + 1),
                    ];
                }
            }
        }
        if bounds[2] == 0 { [0; 4] } else { bounds }
    }
}
kwin64_fn! {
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
        let b = require!(bitmap(p));
        let raster = match Raster::read(b, x, y, run) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let mut bounds = [0i32; 4];
        if gdi::draw_dc(b.dc, |g| {
            let Some(s) = g.dc_target(b.dc).and_then(|target| g.surface_mut(target)) else {
                return false;
            };
            bounds = raster.paint(s, color);
            true
        }) == 0
        {
            return E_FAIL;
        }
        if rect != 0 {
            put(rect, bounds);
        }
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out<T>(v: &mut T) -> u64 {
        core::ptr::from_mut(v) as u64
    }
    fn format() -> u64 {
        ensure_init_unlocked();
        let mut f = 0u64;
        let family: Vec<_> = "Arial\0".encode_utf16().collect();
        assert_eq!(
            create_format(0, family.as_ptr() as u64, 0, 400, 0, 5, 20., 0, out(&mut f)),
            S_OK
        );
        assert_eq!(name_len(f), 5);
        f
    }
    fn layout(f: u64, s: &str, w: f32) -> u64 {
        let units: Vec<_> = s.encode_utf16().collect();
        let mut p = 0u64;
        assert_eq!(
            create_layout(
                0,
                units.as_ptr() as u64,
                units.len() as u32,
                f,
                w,
                200.,
                out(&mut p)
            ),
            S_OK
        );
        p
    }
    #[test]
    fn vgui_slots_and_utf16_ranges() {
        let f = format();
        let p = layout(f, "A😀B", 200.);
        {
            let st = state();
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
    #[test]
    fn measured_wrap_newlines_and_hit_positions() {
        let f = format();
        let face = resolve(&text(f).unwrap().base).unwrap();
        let a = face
            .font
            .glyph_metrics(face.font.glyph_index('A'), 20.)
            .unwrap()
            .advance;
        let h = face.ascent + face.below;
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
        assert_eq!(
            hit_position(p, 4, 0, out(&mut x), out(&mut y), out(&mut info)),
            S_OK
        );
        assert_eq!((x, y), (a, h));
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
        assert!(text(f).is_none());
        assert_eq!(release(target), 0);
    }

    #[test]
    fn bitmap_transform_offsets_and_tight_bounds() {
        let f = format();
        let face = resolve(&text(f).unwrap().base).unwrap();
        let id = face.font.glyph_index('W');
        let offsets = [2f32, 1.];
        let run = [
            guest_face(face.index),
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
            draw_glyphs(
                target,
                4.,
                24.,
                0,
                run.as_ptr() as u64,
                0,
                0xff00,
                out(&mut bounds)
            ),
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
                        let pixel = get::<u32>(
                            meta.bits_ptr + y as u64 * meta.stride as u64 + x as u64 * 4,
                        )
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
        let metric = face.font.glyph_metrics(id, 40.).unwrap();
        assert!((bounds[0] - 18 - metric.left).abs() <= 1);
        assert!((bounds[1] - 56 - metric.top).abs() <= 1);
        assert_eq!(set_transform(target, 0), S_OK);
        assert_eq!(bitmap(target).unwrap().xf, IDENTITY);
        assert_eq!(release(target), 0);
        assert_eq!(release(f), 0);
    }
}
