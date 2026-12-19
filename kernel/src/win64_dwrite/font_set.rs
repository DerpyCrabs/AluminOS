#![forbid(unsafe_code)]
//! Guest font set, family and face interfaces.
use super::*;

pub(super) fn family_object(source: u64, face: usize, out: u64) -> i32 {
    publish(tables().vt_family, face as u64, out, |p| {
        if source == 0 { S_OK } else { dw::bind_family(rt::pid(), p, source) }
    })
}

pub(super) fn family_selection(this: u64, n: usize) -> dw::Selection {
    let pid = rt::pid();
    dw::families(pid, dw::family_source(pid, this), &[], n, obj_tag(this) as usize)
}

fn reference(r: dw::Count, out: u64) -> i32 {
    if r.status != S_OK {
        return r.status;
    }
    output_object(tables().vt_reference, r.count as u64, out)
}

kwin64_fn! {
    pub(super) fn factory_get_collection1(this: u64, _remote: u32, out: u64, update: u32) -> i32 {
        factory_get_system_font_collection(this, out, update)
    }
    pub(super) fn get_font_set(_this: u64, out: u64) -> i32 {
        publish(tables().vt_set, 0, out, |p| dw::create_font_set(rt::pid(), p, _this))
    }
    pub(super) fn set_qi(this: u64, iid: u64, out: u64) -> i32 {
        check_qi(this, iid, out, 17)
    }
    pub(super) fn set_count(this: u64) -> u32 {
        dw::font_set(rt::pid(), this, usize::MAX, usize::MAX).count as u32
    }
    pub(super) fn set_reference(this: u64, pos: u32, out: u64) -> i32 {
        let r = dw::font_set(rt::pid(), this, pos as usize, usize::MAX);
        if r.status != S_OK {
            return r.status;
        }
        output_object(tables().vt_reference, r.face as u64, out)
    }
    pub(super) fn set_find(this: u64, face: u64, pos: u64, exists: u64) -> i32 {
        if face == 0 || pos == 0 || exists == 0 {
            return E_INVALIDARG;
        }
        let r = dw::font_set(rt::pid(), this, usize::MAX, obj_tag(face) as usize);
        if r.status != S_OK {
            return r.status;
        }
        put(pos, r.index);
        put(exists, u32::from(r.index != u32::MAX));
        S_OK
    }
    pub(super) fn set_family(
        this: u64,
        family: u64,
        _weight: u32,
        _stretch: u32,
        _style: u32,
        out: u64,
    ) -> i32 {
        let Some(name) = guest_string(family) else {
            return E_INVALIDARG;
        };
        publish(tables().vt_set, 0, out, |p| dw::match_set(rt::pid(), p, this, &name, _weight, _style))
    }
    pub(super) fn set_properties(this: u64, props: u64, count: u32, out: u64) -> i32 {
        if count > 64 || (count != 0 && props == 0) {
            return E_INVALIDARG;
        }
        let mut values = Vec::new();
        for n in 0..u64::from(count) {
            let at = props + n * 24;
            let Some(id) = get::<u32>(at) else {
                return E_INVALIDARG;
            };
            let Some(text) = get::<u64>(at + 8).and_then(guest_string) else {
                return E_INVALIDARG;
            };
            values.push((id, text));
        }
        let filters: Vec<_> =
            values.iter().map(|(property, value)| dw::Filter { property: *property, value }).collect();
        publish(tables().vt_set, 0, out, |p| dw::filter_set(rt::pid(), p, this, &filters))
    }
    pub(super) fn reference_qi(this: u64, iid: u64, out: u64) -> i32 {
        check_qi(this, iid, out, 18)
    }
    pub(super) fn reference_from_file(_this: u64, file: u64, index: u32, sim: u32, out: u64) -> i32 {
        if get::<u64>(file) != Some(tables().vt_file) {
            return E_INVALIDARG;
        }
        reference(dw::reference_from_file(rt::pid(), obj_tag(file) as usize, index, sim), out)
    }
    pub(super) fn reference_from_path(
        _this: u64,
        path: u64,
        _time: u64,
        index: u32,
        sim: u32,
        out: u64,
    ) -> i32 {
        let Some(name) = guest_string(path) else {
            return E_INVALIDARG;
        };
        reference(dw::reference_from_path(rt::pid(), &name, index, sim), out)
    }
    pub(super) fn reference_face(this: u64, sim: u32, out: u64) -> i32 {
        if sim != 0 {
            return E_NOTIMPL;
        }
        font_create_font_face(this, out)
    }
    pub(super) fn reference_equals(this: u64, other: u64) -> i32 {
        i32::from(other != 0 && get::<u64>(other) == get::<u64>(this) && obj_tag(this) == obj_tag(other))
    }
    pub(super) fn reference_file(this: u64, out: u64) -> i32 {
        output_object(tables().vt_file, obj_tag(this), out)
    }
    pub(super) fn reference_size(this: u64) -> u64 {
        face_metrics(this).map_or(0, |f| f.bytes)
    }
    pub(super) fn reference_locality(_this: u64) -> u32 {
        2
    }
    pub(super) fn family_locality(_this: u64, index: u32) -> u32 {
        if family_selection(_this, index as usize).status == S_OK { 2 } else { 0 }
    }
    pub(super) fn family_reference(this: u64, index: u32, out: u64) -> i32 {
        let r = family_selection(this, index as usize);
        if r.status != S_OK {
            return r.status;
        }
        output_object(tables().vt_reference, r.face as u64, out)
    }
    pub(super) fn face_reference(this: u64, out: u64) -> i32 {
        reference(dw::reference_from_file(rt::pid(), obj_tag(this) as usize, 0, 0), out)
    }
    pub(super) fn face_monospace(this: u64) -> i32 {
        face_metrics(this).map_or(0, |f| f.mono as i32)
    }
    pub(super) fn face_has_character(this: u64, cp: u32) -> i32 {
        i32::from(dw::has_character(rt::pid(), obj_tag(this) as usize, cp))
    }
    pub(super) fn face_is_glyph_local(this: u64, glyph: u16) -> i32 {
        i32::from(glyph < face_get_glyph_count(this))
    }
    pub(super) fn face_metrics1(_this: u64, out: u64) {
        if let Some(m) = face_metrics(_this) {
            copy(out, &m.words);
        }
    }
    pub(super) fn face_caret(_this: u64, out: u64) {
        if out != 0 {
            copy(out, &[1i16, 0, 0]);
        }
    }
    pub(super) fn face_panose(_this: u64, out: u64) {
        if out != 0 {
            copy(out, &[0u8; 10]);
        }
    }
}

kwin64_fn! {
    pub(super) fn get_system_fallback(_this: u64, out: u64) -> i32 {
        output_object(tables().vt_fallback, 0, out)
    }
    pub(super) fn fallback_qi(this: u64, iid: u64, out: u64) -> i32 {
        check_qi(this, iid, out, 19)
    }
    pub(super) fn create_number_substitution(
        _this: u64,
        method: u32,
        _locale: u64,
        _ignore: u32,
        out: u64,
    ) -> i32 {
        let hr = dw::number_substitution(method);
        if hr != S_OK {
            return hr;
        }
        output_object(tables().vt_number, 0, out)
    }
    pub(super) fn number_qi(this: u64, iid: u64, out: u64) -> i32 {
        check_qi(this, iid, out, 20)
    }
    pub(super) fn map_characters(
        _this: u64,
        source: u64,
        position: u32,
        length: u32,
        _collection: u64,
        family: u64,
        _weight: u32,
        _style: u32,
        _stretch: u32,
        mapped: u64,
        font: u64,
        scale: u64,
    ) -> i32 {
        if source == 0 || mapped == 0 || font == 0 || scale == 0 || position.checked_add(length).is_none() {
            return E_INVALIDARG;
        }
        put(mapped, 0u32);
        put(font, 0u64);
        put(scale, 1.0f32);
        if length == 0 {
            return S_OK;
        }
        // IDWriteTextAnalysisSource::GetTextAtPosition supplies a borrowed run.
        // The guest may re-enter DirectWrite, so take no state lock across it.
        let Some(method) =
            get::<u64>(source).filter(|v| *v != 0).and_then(|v| get::<u64>(v + 24)).filter(|v| *v != 0)
        else {
            return E_INVALIDARG;
        };
        let mut text = 0u64;
        let mut available = 0u32;
        let result = crate::win64_extended::callback(
            method,
            [source, u64::from(position), &raw mut text as u64, &raw mut available as u64],
            rt::callback_teb(),
        ) as i32;
        if result < 0 {
            return result;
        }
        if text == 0 || available == 0 {
            return E_INVALIDARG;
        }
        let preferred = guest_string(family).unwrap_or_default();
        let Some(units) = read_array(text, length.min(available)) else {
            return E_INVALIDARG;
        };
        let r = dw::map_characters(rt::pid(), &units, &preferred, _weight, _style);
        if r.status != S_OK {
            return r.status;
        }
        put(mapped, r.count as u32);
        if r.face == usize::MAX { S_OK } else { output_object(tables().vt_font, r.face as u64, font) }
    }
}
