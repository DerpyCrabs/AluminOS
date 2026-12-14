//! Local DirectWrite font sets. The tag is a subset of the installed faces.
//! The regular family and its compatibility aliases point at one TTF file.
use super::*;

pub(super) fn output(vt: u64, tag: u64, out: u64) -> i32 {
    if out == 0 { return E_INVALIDARG; }
    let obj = if vt == 0 { 0 } else { alloc_com_obj(vt, tag) };
    put(out, obj);
    if obj == 0 { E_FAIL } else { S_OK }
}

pub(super) fn nth(mut mask: u64, mut n: u32) -> Option<usize> {
    while mask != 0 {
        if n == 0 { return Some(mask.trailing_zeros() as usize); }
        mask &= mask - 1;
        n -= 1;
    }
    None
}

// A collection enumerates family names once. Font sets and file loaders
// retain one bit per face so a custom subset never gains extra styles.
pub(super) fn family_mask(collection: u64, st: &DWriteState) -> u64 {
    let mut mask = custom::mask(collection, st);
    for (i, face) in st.families.iter().enumerate() {
        if st.families[..i].iter().enumerate().any(|(j, prev)| mask & (1 << j) != 0 && prev.name == face.name) {
            mask &= !(1 << i);
        }
    }
    mask
}

pub(super) fn family_faces(this: u64, st: &DWriteState) -> u64 {
    let Some(face) = st.families.get(obj_tag(this) as usize) else { return 0 };
    let mut mask = st.loaders.family_sources.get(&this).map_or(u64::MAX, |&col| custom::mask(col, st));
    mask &= (1 << st.families.len()) - 1;
    for (i, other) in st.families.iter().enumerate() {
        if face.name != other.name { mask &= !(1 << i); }
    }
    mask
}

pub(super) fn family_index(this: u64, index: u32) -> Option<usize> {
    let mask = family_faces(this, &state());
    let first = obj_tag(this) as usize;
    if first >= 63 || mask & (1 << first) == 0 { return None }
    if index == 0 { Some(first) } else { nth(mask & !(1 << first), index - 1) }
}

pub(super) fn best_face(st: &DWriteState, mask: u64, weight: u32, style: u32) -> Option<usize> {
    st.families.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0)
        .min_by_key(|(_, f)| f.metrics.rank(weight, style)).map(|(i, _)| i)
}

fn filter(mut mask: u64, property: u32, text: &str) -> u64 {
    let st = state();
    for (i, face) in st.families.iter().enumerate() {
        let matched = match property {
            1 | 2 | 5 => face.name.eq_ignore_ascii_case(text),
            4 | 6 => face.full_name(property == 6).eq_ignore_ascii_case(text),
            3 | 13 => text.eq_ignore_ascii_case(face.metrics.name()),
            10 => text.parse() == Ok(face.metrics.weight),
            11 => text == "5",
            12 => text.parse() == Ok(face.metrics.style),
            _ => false,
        };
        if !matched { mask &= !(1 << i); }
    }
    mask
}

fn reference(index: usize, out: u64) -> i32 {
    let st = state();
    if index >= st.families.len() { return E_INVALIDARG; }
    output(st.vt_reference, index as u64, out)
}

kwin64_fn! {
pub(super) fn factory_get_collection1(this: u64, _remote: u32, out: u64, update: u32) -> i32 {
    factory_get_system_font_collection(this, out, update)
}
pub(super) fn get_font_set(_this: u64, out: u64) -> i32 {
    let st = state();
    let mut mask = 0u64;
    for (i, f) in st.families.iter().enumerate() {
        if !st.families[i + 1..].iter().any(|other| other.win_path == f.win_path) {
            mask |= 1 << i;
        }
    }
    if get::<u64>(_this)==Some(st.vt_collection) {
        mask &= custom::mask(_this,&st);
    }
    output(st.vt_set, mask, out)
}
pub(super) fn set_qi(this: u64, iid: u64, out: u64) -> i32 {
    check_qi(this, iid, out, &[IID_IDWRITE_FONT_SET])
}
pub(super) fn set_count(this: u64) -> u32 { obj_tag(this).count_ones() }
pub(super) fn set_reference(this: u64, pos: u32, out: u64) -> i32 {
    let Some(i) = nth(obj_tag(this), pos) else { return E_INVALIDARG; };
    reference(i, out)
}
pub(super) fn set_find(this: u64, face: u64, pos: u64, exists: u64) -> i32 {
    if face == 0 || pos == 0 || exists == 0 { return E_INVALIDARG; }
    let mask = obj_tag(this);
    let st = state();
    let Some(wanted) = st.families.get(obj_tag(face) as usize) else { return E_INVALIDARG; };
    for n in 0..mask.count_ones() {
        if nth(mask, n).and_then(|i| st.families.get(i)).is_some_and(|f| f.win_path == wanted.win_path) {
            put(pos, n);
            put(exists, 1u32);
            return S_OK;
        }
    }
    put(pos, u32::MAX);
    put(exists, 0u32);
    S_OK
}
pub(super) fn set_family(this: u64, family: u64, _weight: u32, _stretch: u32, _style: u32, out: u64) -> i32 {
    let Some(name) = wide(family) else { return E_INVALIDARG; };
    let st = state();
    let mut mask = obj_tag(this);
    for (i, face) in st.families.iter().enumerate() {
        if mask & (1 << i) != 0 && !st.families.iter().any(|alias| {
            alias.win_path == face.win_path && alias.name.eq_ignore_ascii_case(&name)
        }) { mask &= !(1 << i); }
    }
    let matched = best_face(&st, mask, _weight, _style).map_or(0, |i| 1 << i);
    output(st.vt_set, matched, out)
}
pub(super) fn set_properties(this: u64, props: u64, count: u32, out: u64) -> i32 {
    if count > 64 || (count != 0 && props == 0) { return E_INVALIDARG; }
    let mut mask = obj_tag(this);
    for n in 0..u64::from(count) {
        let at = props + n * 24;
        let Some(id) = get::<u32>(at) else { return E_INVALIDARG; };
        let Some(text) = get::<u64>(at + 8).and_then(wide) else { return E_INVALIDARG; };
        mask = filter(mask, id, &text);
    }
    output(state().vt_set, mask, out)
}
pub(super) fn reference_qi(this: u64, iid: u64, out: u64) -> i32 {
    check_qi(this, iid, out, &[IID_IDWRITE_FONT_FACE_REFERENCE])
}
pub(super) fn reference_from_file(_this: u64, file: u64, index: u32, sim: u32, out: u64) -> i32 {
    if file == 0 || index != 0 || sim != 0 || get::<u64>(file) != Some(state().vt_file) { return E_INVALIDARG; }
    reference(obj_tag(file) as usize, out)
}
pub(super) fn reference_from_path(_this: u64, path: u64, _time: u64, index: u32, sim: u32, out: u64) -> i32 {
    if index != 0 || sim != 0 { return E_INVALIDARG; }
    let Some(name) = wide(path) else { return E_INVALIDARG; };
    let found = state().families.iter().rposition(|f| f.win_path.eq_ignore_ascii_case(&name));
    let Some(i) = found else { return 0x80070002u32 as i32; };
    reference(i, out)
}
pub(super) fn reference_face(this: u64, sim: u32, out: u64) -> i32 {
    if sim != 0 { return E_NOTIMPL; }
    font_create_font_face(this, out)
}
pub(super) fn reference_equals(this: u64, other: u64) -> i32 {
    i32::from(other != 0 && get::<u64>(other) == get::<u64>(this) && obj_tag(this) == obj_tag(other))
}
pub(super) fn reference_file(this: u64, out: u64) -> i32 {
    output(state().vt_file, obj_tag(this), out)
}
pub(super) fn reference_size(this: u64) -> u64 {
    state().families.get(obj_tag(this) as usize).map_or(0, |f| f.ttf_len as u64)
}
pub(super) fn reference_locality(_this: u64) -> u32 { 2 }
pub(super) fn family_locality(_this: u64, index: u32) -> u32 { if family_index(_this, index).is_some() { 2 } else { 0 } }
pub(super) fn family_reference(this: u64, index: u32, out: u64) -> i32 {
    let Some(i) = family_index(this, index) else { return E_INVALIDARG };
    reference(i, out)
}
pub(super) fn face_reference(this: u64, out: u64) -> i32 { reference(obj_tag(this) as usize, out) }
pub(super) fn face_monospace(this: u64) -> i32 {
    i32::from(state().families.get(obj_tag(this) as usize).is_some_and(|f| f.win_path.contains("LiberationMono")))
}
pub(super) fn face_has_character(this: u64, cp: u32) -> i32 {
    let Some(ch) = char::from_u32(cp) else { return 0; };
    i32::from(state().families.get(obj_tag(this) as usize).is_some_and(|f| f.parsed.glyph_index(ch) != 0))
}
pub(super) fn face_is_glyph_local(this: u64, glyph: u16) -> i32 {
    i32::from(glyph < face_get_glyph_count(this))
}
pub(super) fn face_metrics1(_this: u64, out: u64) {
    if let Some(m) = face_metrics(_this) { copy(out, &m.words); }
}
pub(super) fn face_caret(_this: u64, out: u64) {
    if out != 0 { copy(out, &[1i16, 0, 0]); }
}
pub(super) fn face_panose(_this: u64, out: u64) {
    if out != 0 { copy(out, &[0u8; 10]); }
}
}

const IID_FALLBACK: [u8; 16] = [
    0xf9, 0x08, 0xa0, 0xef, 0xa1, 0xf7, 0xbf, 0x48, 0xb0, 0x5c, 0xf2, 0x24, 0x71, 0x3c, 0xc0, 0xff,
];
const IID_NUMBER: [u8; 16] = [
    0xc9, 0x5c, 0x88, 0x14, 0xb0, 0xba, 0x90, 0x4f, 0xb6, 0xed, 0x5c, 0x36, 0x6a, 0x2c, 0xd0, 0x3d,
];

kwin64_fn! {
pub(super) fn get_system_fallback(_this: u64, out: u64) -> i32 {
    output(state().vt_fallback, 0, out)
}
pub(super) fn fallback_qi(this: u64, iid: u64, out: u64) -> i32 {
    check_qi(this, iid, out, &[IID_FALLBACK])
}
pub(super) fn create_number_substitution(_this: u64, method: u32, _locale: u64, _ignore: u32, out: u64) -> i32 {
    if method != 2 { return E_NOTIMPL; } // DWRITE_NUMBER_SUBSTITUTION_METHOD_NONE
    output(state().vt_number, 0, out)
}
pub(super) fn number_qi(this: u64, iid: u64, out: u64) -> i32 {
    check_qi(this, iid, out, &[IID_NUMBER])
}
pub(super) fn map_characters(
    _this: u64, source: u64, position: u32, length: u32,
    _collection: u64, family: u64, _weight: u32, _style: u32, _stretch: u32,
    mapped: u64, font: u64, scale: u64,
) -> i32 {
    if source == 0 || mapped == 0 || font == 0 || scale == 0 || position.checked_add(length).is_none() {
        return E_INVALIDARG;
    }
    put(mapped, 0u32);
    put(font, 0u64);
    put(scale, 1.0f32);
    if length == 0 { return S_OK; }
    // IDWriteTextAnalysisSource::GetTextAtPosition supplies a borrowed run.
    // The guest may re-enter DirectWrite, so take no state lock across it.
    let Some(method) = get::<u64>(source).filter(|v| *v != 0)
        .and_then(|v| get::<u64>(v + 24)).filter(|v| *v != 0) else { return E_INVALIDARG };
    let mut text = 0u64;
    let mut available = 0u32;
    let result = crate::win64_extended::callback(method, [
        source, u64::from(position), &raw mut text as u64, &raw mut available as u64,
    ], rt::callback_teb()) as i32;
    if result < 0 { return result; }
    if text == 0 || available == 0 { return E_INVALIDARG; }
    let preferred = if family == 0 { None } else { wide(family) };
    let st = state();
    let mut units = 0u32;
    let mut chosen = None;
    let limit = length.min(available);
    while units < limit {
        let at = text + u64::from(units) * 2;
        let first = get::<u16>(at).unwrap_or(0);
        let mut size = 1;
        let mut cp = u32::from(first);
        if (0xd800..=0xdbff).contains(&first) && units + 1 < limit {
            let second = get::<u16>(at + 2).unwrap_or(0);
            if (0xdc00..=0xdfff).contains(&second) {
                cp = 0x10000 + ((cp - 0xd800) << 10) + u32::from(second - 0xdc00);
                size = 2;
            }
        }
        let supports = |f: &FontFamilyDef| char::from_u32(cp).is_some_and(|c| f.parsed.glyph_index(c) != 0);
        let select = || st.families.iter().enumerate().filter(|(_, f)| supports(f))
            .min_by_key(|(_, f)| {
                let named = preferred.as_ref().is_some_and(|name| f.name.eq_ignore_ascii_case(name));
                (!named, f.metrics.rank(_weight, _style))
            }).map(|(i, _)| i);
        if units == 0 {
            chosen = select();
        } else if chosen.map_or_else(|| select().is_some(), |i| !supports(&st.families[i])) {
            break;
        }
        units += size;
    }
    put(mapped, units);
    if let Some(i) = chosen { output(st.vt_font, i as u64, font) } else { S_OK }
}
}
