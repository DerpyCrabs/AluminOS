#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! DirectWrite guest COM interfaces for the system fonts in `/res/fonts/`.
//!
//! All COM objects, vtables, and loaded TTF buffers are allocated in the active
//! Win64 process heap so guest pointers stay in the canonical low half.

extern crate alloc;

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::win64_dwrite as dw;
use crate::win64_extended::{copy, get, kernel, put, read_bytes, wide, write_text};
use crate::win64_runtime::cp2077 as rt;
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};
use dw::{FAIL as E_FAIL, INVALID as E_INVALIDARG, NOT_IMPL as E_NOTIMPL, OK as S_OK, SHORT};
use spin::{Mutex, Once};

// Only guest vtable addresses and the rasterizer's trusted font handles live here.
// The bridge owns the catalog and every mutable COM object.
#[derive(Clone, Copy, Default)]
struct Vtables {
    vt_fallback: u64,
    vt_number: u64,
    vt_set: u64,
    vt_reference: u64,
    vt_factory: u64,
    vt_collection: u64,
    vt_family: u64,
    vt_font: u64,
    vt_face: u64,
    vt_file: u64,
    vt_loader: u64,
    vt_stream: u64,
    vt_strings: u64,
    vt_params: u64,
    vt_gdi: u64,
    vt_text_format: u64,
    vt_text_layout: u64,
    vt_bitmap_rt: u64,
    vt_analysis: u64,
}
struct Guest {
    tables: Vtables,
    fonts: Vec<Arc<aluminos_font::Font>>,
}
static GUEST: Mutex<BTreeMap<u32, Arc<Once<Guest>>>> = Mutex::new(BTreeMap::new());

fn tables() -> Vtables {
    let pid = rt::pid();
    GUEST.lock().get(&pid).and_then(|g| g.get()).map(|g| g.tables).unwrap_or_default()
}

fn raster_font(face: u64) -> Option<Arc<aluminos_font::Font>> {
    let pid = rt::pid();
    let file = dw::font_info(pid, obj_tag(face) as usize, &mut dw::FontInfo::default());
    if file.status != S_OK {
        return None;
    }
    let vt = get::<u64>(face)?;
    let guests = GUEST.lock();
    let guest = guests.get(&pid)?.get()?;
    if vt != guest.tables.vt_face {
        return None;
    }
    guest.fonts.get(file.count).cloned()
}

pub fn reset() {
    GUEST.lock().clear();
    dw::reset();
}
pub(crate) fn retire(pid: u32) {
    GUEST.lock().remove(&pid);
    dw::retire(pid);
}

fn alloc_vtable(slots: &[u64]) -> u64 {
    let mem = rt::alloc(slots.len() * 8, true);
    if mem == 0 {
        return 0;
    }
    for (i, &addr) in slots.iter().enumerate() {
        put(mem + (i * 8) as u64, addr);
    }
    mem
}

fn alloc_com_obj(vtable: u64, tag: u64) -> u64 {
    if vtable == 0 {
        return 0;
    }
    let obj = rt::alloc(16, true);
    if obj == 0 {
        return 0;
    }
    put(obj, vtable);
    put(obj + 8, tag);
    obj
}

fn obj_tag(this: u64) -> u64 {
    if this < 0x10000 { 0 } else { get::<u64>(this + 8).unwrap_or(0) }
}

fn publish(vt: u64, tag: u64, out: u64, init: impl FnOnce(u64) -> i32) -> i32 {
    if !put(out, 0u64) {
        return E_INVALIDARG;
    }
    let obj = alloc_com_obj(vt, tag);
    if obj == 0 {
        return E_FAIL;
    }
    let hr = init(obj);
    if hr == S_OK {
        put(out, obj);
    } else {
        rt::free(obj);
    }
    hr
}

fn output_object(vt: u64, tag: u64, out: u64) -> i32 {
    publish(vt, tag, out, |_| S_OK)
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn guest_string(ptr: u64) -> Option<Vec<u16>> {
    wide(ptr).map(|s| utf16(&s))
}

fn read_array<T: Copy>(ptr: u64, count: u32) -> Option<Vec<T>> {
    if ptr == 0 && count != 0 {
        return None;
    }
    let stride = core::mem::size_of::<T>() as u64;
    ptr.checked_add(u64::from(count) * stride)?;
    let mut values = Vec::new();
    values.try_reserve_exact(count as usize).ok()?;
    for i in 0..u64::from(count) {
        values.push(get::<T>(ptr + i * stride)?);
    }
    Some(values)
}

fn ensure_init() {
    let pid = rt::pid();
    let slot = GUEST.lock().entry(pid).or_default().clone();
    slot.call_once(|| Guest { fonts: metrics::load_fonts(), tables: allocate_tables() });
}

fn allocate_tables() -> Vtables {
    let vt_factory = alloc_vtable(&[
        factory_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        factory_get_system_font_collection as *const () as u64,
        custom::custom_collection as *const () as u64,
        custom::register_collection as *const () as u64,
        custom::unregister_collection as *const () as u64,
        factory_create_font_file_ref as *const () as u64,
        custom::custom_file as *const () as u64,
        factory_create_font_face as *const () as u64,
        factory_create_rendering_params as *const () as u64,
        factory_create_monitor_rendering_params as *const () as u64,
        factory_create_custom_rendering_params as *const () as u64,
        custom::register_file as *const () as u64,
        custom::unregister_file as *const () as u64,
        layout::create_format as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        factory_get_gdi_interop as *const () as u64,
        layout::create_layout as *const () as u64,
        layout::create_gdi_layout as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        create_number_substitution as *const () as u64,
        analysis::create as *const () as u64,
        stub_notimpl_5 as *const () as u64, // GetEudcFontCollection
        stub_notimpl_5 as *const () as u64, // IDWriteFactory1_CreateCustomRenderingParams
        get_system_fallback as *const () as u64,
        stub_notimpl_5 as *const () as u64, // CreateFontFallbackBuilder
        stub_notimpl_5 as *const () as u64, // TranslateColorGlyphRun
        stub_notimpl_5 as *const () as u64, // IDWriteFactory2_CreateCustomRenderingParams
        analysis::create2 as *const () as u64, // IDWriteFactory2_CreateGlyphRunAnalysis
        analysis::create2 as *const () as u64, // IDWriteFactory3_CreateGlyphRunAnalysis
        stub_notimpl_5 as *const () as u64, // IDWriteFactory3_CreateCustomRenderingParams
        reference_from_file as *const () as u64, // CreateFontFaceReference_
        reference_from_path as *const () as u64, // CreateFontFaceReference
        get_font_set as *const () as u64,   // GetSystemFontSet
        stub_notimpl_5 as *const () as u64, // CreateFontSetBuilder
        stub_notimpl_5 as *const () as u64, // CreateFontCollectionFromFontSet
        factory_get_collection1 as *const () as u64, // IDWriteFactory3_GetSystemFontCollection
        stub_notimpl_5 as *const () as u64, // GetFontDownloadQueue
    ]);
    let vt_collection = alloc_vtable(&[
        collection_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        collection_get_family_count as *const () as u64,
        collection_get_family as *const () as u64,
        collection_find_family_name as *const () as u64,
        collection_get_font_from_face as *const () as u64,
        get_font_set as *const () as u64,          // GetFontSet
        collection_get_family as *const () as u64, // IDWriteFontCollection1_GetFontFamily
    ]);
    let vt_family = alloc_vtable(&[
        family_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        family_get_collection as *const () as u64,
        family_get_font_count as *const () as u64,
        family_get_font as *const () as u64,
        family_get_family_names as *const () as u64,
        family_get_first_matching_font as *const () as u64,
        family_get_matching_fonts as *const () as u64,
        family_locality as *const () as u64,  // GetFontLocality
        stub_notimpl_5 as *const () as u64,   // IDWriteFontFamily1_GetFont
        family_reference as *const () as u64, // GetFontFaceReference
    ]);
    let vt_font = alloc_vtable(&[
        font_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        font_get_family as *const () as u64,
        font_get_weight as *const () as u64,
        font_get_stretch as *const () as u64,
        font_get_style as *const () as u64,
        font_is_symbol as *const () as u64,
        font_get_face_names as *const () as u64,
        font_get_info_strings as *const () as u64,
        font_get_simulations as *const () as u64,
        font_get_metrics as *const () as u64,
        font_has_character as *const () as u64,
        font_create_font_face as *const () as u64,
    ]);
    let vt_face = alloc_vtable(&[
        face_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        face_get_type as *const () as u64,
        face_get_files as *const () as u64,
        face_get_index as *const () as u64,
        face_get_simulations as *const () as u64,
        face_is_symbol as *const () as u64,
        face_get_metrics as *const () as u64,
        face_get_glyph_count as *const () as u64,
        face_get_design_glyph_metrics as *const () as u64,
        face_get_glyph_indices as *const () as u64,
        face_try_get_font_table as *const () as u64,
        face_release_font_table as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        face_get_recommended_rendering_mode as *const () as u64,
        face_get_gdi_compatible_metrics as *const () as u64,
        face_get_gdi_compatible_glyph_metrics as *const () as u64,
        face_metrics1 as *const () as u64, // IDWriteFontFace1_GetMetrics
        stub_notimpl_5 as *const () as u64, // IDWriteFontFace1_GetGdiCompatibleMetrics
        face_caret as *const () as u64,    // GetCaretMetrics
        stub_notimpl_5 as *const () as u64, // GetUnicodeRanges
        face_monospace as *const () as u64, // IsMonospacedFont
        stub_notimpl_5 as *const () as u64, // GetDesignGlyphAdvances
        stub_notimpl_5 as *const () as u64, // GetGdiCompatibleGlyphAdvances
        stub_notimpl_5 as *const () as u64, // GetKerningPairAdjustments
        face_is_symbol as *const () as u64, // HasKerningPairs
        stub_notimpl_5 as *const () as u64, // IDWriteFontFace1_GetRecommendedRenderingMode
        stub_notimpl_5 as *const () as u64, // GetVerticalGlyphVariants
        face_is_symbol as *const () as u64, // HasVerticalGlyphVariants
        face_is_symbol as *const () as u64, // IsColorFont
        face_get_index as *const () as u64, // GetColorPaletteCount
        face_get_index as *const () as u64, // GetPaletteEntryCount
        stub_notimpl_5 as *const () as u64, // GetPaletteEntries
        stub_notimpl_5 as *const () as u64, // IDWriteFontFace2_GetRecommendedRenderingMode
        face_reference as *const () as u64, // GetFontFaceReference
        face_panose as *const () as u64,   // GetPanose
        font_get_weight as *const () as u64, // GetWeight
        font_get_stretch as *const () as u64, // GetStretch
        font_get_style as *const () as u64, // GetStyle
        family_get_family_names as *const () as u64, // GetFamilyNames
        font_get_face_names as *const () as u64, // GetFaceNames
        font_get_info_strings as *const () as u64, // GetInformationalStrings
        face_has_character as *const () as u64, // HasCharacter
        stub_notimpl_5 as *const () as u64, // IDWriteFontFace3_GetRecommendedRenderingMode
        face_has_character as *const () as u64, // IsCharacterLocal
        face_is_glyph_local as *const () as u64, // IsGlyphLocal
        stub_notimpl_5 as *const () as u64, // AreCharactersLocal
        stub_notimpl_5 as *const () as u64, // AreGlyphsLocal
    ]);
    let vt_file = alloc_vtable(&[
        file_qi as *const () as u64,
        custom::file_addref as *const () as u64,
        custom::file_release as *const () as u64,
        file_get_ref_key as *const () as u64,
        file_get_loader as *const () as u64,
        file_analyze as *const () as u64,
    ]);
    let vt_loader = alloc_vtable(&[
        loader_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        loader_create_stream_from_key as *const () as u64,
        loader_get_file_path_length as *const () as u64,
        loader_get_file_path as *const () as u64,
        loader_get_last_write_time as *const () as u64,
    ]);
    let vt_stream = alloc_vtable(&[
        stream_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        stream_read_fragment as *const () as u64,
        stream_release_fragment as *const () as u64,
        stream_get_file_size as *const () as u64,
        stream_get_last_write_time as *const () as u64,
    ]);
    let vt_strings = alloc_vtable(&[
        layout::query as *const () as u64,
        layout::addref as *const () as u64,
        layout::release as *const () as u64,
        strings_get_count as *const () as u64,
        strings_find_locale as *const () as u64,
        strings_get_locale_len as *const () as u64,
        strings_get_locale as *const () as u64,
        strings_get_string_len as *const () as u64,
        strings_get_string as *const () as u64,
    ]);
    let vt_fallback = alloc_vtable(&[
        fallback_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        map_characters as *const () as u64,
    ]);
    let vt_number = alloc_vtable(&[
        number_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
    ]);
    let vt_set = alloc_vtable(&[
        set_qi as *const () as u64,         // QueryInterface
        com_addref as *const () as u64,     // AddRef
        com_release as *const () as u64,    // Release
        set_count as *const () as u64,      // GetFontCount
        set_reference as *const () as u64,  // GetFontFaceReference
        set_find as *const () as u64,       // FindFontFaceReference
        set_find as *const () as u64,       // FindFontFace
        stub_notimpl_5 as *const () as u64, // GetPropertyValues__
        stub_notimpl_5 as *const () as u64, // GetPropertyValues_
        stub_notimpl_5 as *const () as u64, // GetPropertyValues
        stub_notimpl_5 as *const () as u64, // GetPropertyOccurrenceCount
        set_family as *const () as u64,     // GetMatchingFonts_
        set_properties as *const () as u64, // GetMatchingFonts
    ]);
    let vt_reference = alloc_vtable(&[
        reference_qi as *const () as u64,          // QueryInterface
        com_addref as *const () as u64,            // AddRef
        com_release as *const () as u64,           // Release
        font_create_font_face as *const () as u64, // CreateFontFace
        reference_face as *const () as u64,        // CreateFontFaceWithSimulations
        reference_equals as *const () as u64,      // Equals
        face_get_index as *const () as u64,        // GetFontFaceIndex
        face_get_simulations as *const () as u64,  // GetSimulations
        reference_file as *const () as u64,        // GetFontFile
        reference_size as *const () as u64,        // GetLocalFileSize
        reference_size as *const () as u64,        // GetFileSize
        stub_notimpl_5 as *const () as u64,        // GetFileTime
        reference_locality as *const () as u64,    // GetLocality
        stub_notimpl_5 as *const () as u64,        // EnqueueFontDownloadRequest
        stub_notimpl_5 as *const () as u64,        // EnqueueCharacterDownloadRequest
        stub_notimpl_5 as *const () as u64,        // EnqueueGlyphDownloadRequest
        stub_notimpl_5 as *const () as u64,        // EnqueueFileFragmentDownloadRequest
    ]);
    let vt_params = alloc_vtable(&[
        layout::query as *const () as u64,
        layout::addref as *const () as u64,
        layout::release as *const () as u64,
        params_get_gamma as *const () as u64,
        params_get_contrast as *const () as u64,
        params_get_cleartype as *const () as u64,
        params_get_pixel_geom as *const () as u64,
        params_get_rendering_mode as *const () as u64,
    ]);
    let vt_gdi = alloc_vtable(&[
        gdi_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        gdi_create_font_from_logfont as *const () as u64,
        gdi_convert_font_to_logfont as *const () as u64,
        gdi_convert_face_to_logfont as *const () as u64,
        gdi_create_face_from_hdc as *const () as u64,
        layout::create_bitmap as *const () as u64,
    ]);

    Vtables {
        vt_analysis: analysis::table(),
        vt_fallback,
        vt_number,
        vt_set,
        vt_reference,
        vt_factory,
        vt_collection,
        vt_family,
        vt_font,
        vt_face,
        vt_file,
        vt_loader,
        vt_stream,
        vt_strings,
        vt_params,
        vt_gdi,
        vt_text_format: layout::format_table(),
        vt_text_layout: layout::layout_table(),
        vt_bitmap_rt: layout::bitmap_table(),
    }
}

fn check_qi(this: u64, riid: u64, ppv: u64, class: u32) -> i32 {
    if !put(ppv, 0u64) {
        return E_INVALIDARG;
    }
    let Some([low, high]) = get::<[u64; 2]>(riid) else { return dw::NO_INTERFACE };
    let hr = dw::check_iid(class, low, high);
    if hr == S_OK {
        put(ppv, this);
    }
    hr
}

fn label(face: usize, id: u32) -> Result<Option<Vec<u16>>, i32> {
    let pid = rt::pid();
    let size = dw::font_name(pid, face, id, &mut []);
    if size.status == S_OK && size.count == usize::MAX {
        return Ok(None);
    }
    if size.status != SHORT {
        return Err(size.status);
    }
    let mut text = vec![0; size.count + 1];
    let r = dw::font_name(pid, face, id, &mut text);
    if r.status != S_OK {
        return Err(r.status);
    }
    text.truncate(r.count);
    Ok(Some(text))
}

fn localized_name(this: u64, id: u32, out: u64, exists: u64) -> i32 {
    let text = match label(obj_tag(this) as usize, id) {
        Ok(Some(t)) => t,
        Ok(None) => {
            put(out, 0u64);
            put(exists, 0u32);
            return S_OK;
        }
        Err(hr) => return hr,
    };
    put(exists, 1u32);
    if out == 0 {
        return S_OK;
    }
    publish(tables().vt_strings, 0, out, |p| dw::create_strings(rt::pid(), p, &text))
}

fn loader_path(this: u64, key: u64) -> String {
    wide(key).unwrap_or_else(|| {
        let units = label(obj_tag(this) as usize, 0).ok().flatten().unwrap_or_default();
        String::from_utf16_lossy(&units)
    })
}

fn params(this: u64) -> dw::Params {
    let mut p = dw::Params::default();
    dw::params(rt::pid(), this, &mut p);
    p
}

fn local_string(p: u64, locale: bool, buf: u64, size: u32) -> i32 {
    let pid = rt::pid();
    let n = dw::localized(pid, p, locale, &mut []);
    if n.status != S_OK {
        return n.status;
    }
    if buf != 0 && size as usize > n.count {
        let mut v = vec![0; n.count + 1];
        let r = dw::localized(pid, p, locale, &mut v);
        if r.status != S_OK {
            return r.status;
        }
        copy(buf, &v);
    }
    S_OK
}

macro_rules! kwin64_fn {
    ($($vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        win64_fn! {
            $($vis fn $name($($arg: $ty),*) $(-> $ret)? {
                kernel(|_| $body)
            })*
        }
    };
}

mod layout;
mod metrics;
use metrics::{face_metrics, write_font_metrics};
mod analysis;
mod custom;
mod font_set;
use font_set::*;

kwin64_fn! {
    fn com_addref(_this: u64) -> u32 {
        2
    }
    fn com_release(_this: u64) -> u32 {
        1
    }
    fn stub_notimpl_5(_this: u64, _a: u64, _b: u64, _c: u64, _d: u64) -> i32 {
        E_NOTIMPL
    }

    // Entrypoint: dwrite.dll!DWriteCreateFactory
    fn DWriteCreateFactory(_factory_type: u32, riid: u64, out_factory: u64) -> i32 {
        if !put(out_factory, 0u64) {
            return E_INVALIDARG;
        }
        let Some([low, high]) = get::<[u64; 2]>(riid) else {
            return dw::NO_INTERFACE;
        };
        let hr = dw::check_iid(9, low, high);
        if hr != S_OK {
            return hr;
        }
        ensure_init();
        output_object(tables().vt_factory, 0, out_factory)
    }

    // IDWriteFactory
    fn factory_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 9)
    }
    fn factory_get_system_font_collection(_this: u64, out_col: u64, _check_updates: u32) -> i32 {
        output_object(tables().vt_collection, 0, out_col)
    }
    fn factory_create_font_file_ref(_this: u64, path: u64, _lwt: u64, out_file: u64) -> i32 {
        let wanted = guest_string(path).unwrap_or_default();
        let idx = dw::find_path(rt::pid(), &wanted, 0, true, false);
        output_object(tables().vt_file, idx as u64, out_file)
    }
    fn factory_create_font_face(
        _this: u64,
        _ty: u32,
        num_files: u32,
        files: u64,
        _face_idx: u32,
        _sim: u32,
        out_face: u64,
    ) -> i32 {
        if out_face == 0 {
            return E_INVALIDARG;
        }
        let idx = if num_files > 0 && files != 0 {
            let f0 = get::<u64>(files).unwrap_or(0);
            obj_tag(f0)
        } else {
            0
        };
        output_object(tables().vt_face, idx, out_face)
    }
    fn factory_create_rendering_params(_this: u64, out_params: u64) -> i32 {
        publish(tables().vt_params, 0, out_params, |p| dw::create_params(rt::pid(), p, None))
    }
    fn factory_create_monitor_rendering_params(_this: u64, _mon: u64, out_params: u64) -> i32 {
        factory_create_rendering_params(_this, out_params)
    }
    fn factory_create_custom_rendering_params(
        _this: u64,
        gamma: f32,
        contrast: f32,
        level: f32,
        geometry: u32,
        mode: u32,
        out_params: u64,
    ) -> i32 {
        let cfg = dw::Params { gamma, contrast, level, geometry, mode };
        publish(tables().vt_params, 0, out_params, |p| dw::create_params(rt::pid(), p, Some(&cfg)))
    }
    fn factory_get_gdi_interop(_this: u64, out_gdi: u64) -> i32 {
        if out_gdi == 0 {
            return E_INVALIDARG;
        }
        output_object(tables().vt_gdi, 0, out_gdi)
    }

    // IDWriteFontCollection
    fn collection_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 10)
    }
    fn collection_get_family_count(this: u64) -> u32 {
        dw::families(rt::pid(), this, &[], usize::MAX, usize::MAX).count as u32
    }
    fn collection_get_family(this: u64, index: u32, out_family: u64) -> i32 {
        if !put(out_family, 0u64) {
            return E_INVALIDARG;
        }
        let r = dw::families(rt::pid(), this, &[], index as usize, usize::MAX);
        if r.status != S_OK {
            return r.status;
        }
        family_object(obj_tag(this), r.face, out_family)
    }
    fn collection_find_family_name(this: u64, name: u64, out_idx: u64, out_exists: u64) -> i32 {
        let wanted = guest_string(name).unwrap_or_default();
        let r = dw::families(rt::pid(), this, &wanted, usize::MAX, usize::MAX);
        put(out_idx, r.index);
        put(out_exists, u32::from(r.index != u32::MAX));
        S_OK
    }
    fn collection_get_font_from_face(this: u64, face: u64, out_font: u64) -> i32 {
        if !put(out_font, 0u64) {
            return E_INVALIDARG;
        }
        let idx = obj_tag(face);
        let hr = dw::font_from_face(rt::pid(), this, idx as usize);
        if hr != S_OK {
            return hr;
        }
        output_object(tables().vt_font, idx, out_font)
    }

    // IDWriteFontFamily (inherits IDWriteFontList)
    fn family_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 11)
    }
    fn family_get_collection(this: u64, out_col: u64) -> i32 {
        let col = dw::family_source(rt::pid(), this);
        if col == 0 {
            return output_object(tables().vt_collection, 0, out_col);
        }
        if put(out_col, col) { S_OK } else { E_INVALIDARG }
    }
    fn family_get_font_count(this: u64) -> u32 {
        family_selection(this, usize::MAX).count as u32
    }
    fn family_get_font(this: u64, index: u32, out_font: u64) -> i32 {
        let r = family_selection(this, index as usize);
        if r.status != S_OK {
            return r.status;
        }
        output_object(tables().vt_font, r.face as u64, out_font)
    }
    fn family_get_family_names(this: u64, out_names: u64) -> i32 {
        if out_names == 0 {
            return E_INVALIDARG;
        }
        localized_name(this, 11, out_names, 0)
    }
    fn family_get_first_matching_font(
        this: u64,
        _weight: u32,
        _stretch: u32,
        _style: u32,
        out_font: u64,
    ) -> i32 {
        let source = dw::family_source(rt::pid(), this);
        let r = dw::match_font(rt::pid(), source, &[], _weight, _style, _stretch, obj_tag(this) as usize);
        if r.status != S_OK {
            return r.status;
        }
        output_object(tables().vt_font, r.count as u64, out_font)
    }
    fn family_get_matching_fonts(this: u64, _weight: u32, _stretch: u32, _style: u32, out_list: u64) -> i32 {
        if out_list == 0 {
            return E_INVALIDARG;
        }
        let source = dw::family_source(rt::pid(), this);
        let r = dw::match_font(rt::pid(), source, &[], _weight, _style, _stretch, obj_tag(this) as usize);
        if r.status != S_OK {
            return r.status;
        }
        family_object(source, r.count, out_list)
    }

    // IDWriteFont
    fn font_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 12)
    }
    fn font_get_family(this: u64, out_family: u64) -> i32 {
        if out_family == 0 {
            return E_INVALIDARG;
        }
        let idx = obj_tag(this);
        output_object(tables().vt_family, idx, out_family)
    }
    fn font_get_weight(this: u64) -> u32 {
        face_metrics(this).map_or(400, |m| m.weight)
    }
    fn font_get_stretch(_this: u64) -> u32 {
        5
    }
    fn font_get_style(this: u64) -> u32 {
        face_metrics(this).map_or(0, |m| m.style)
    }
    fn font_is_symbol(_this: u64) -> i32 {
        0
    }
    fn font_get_face_names(_this: u64, out_names: u64) -> i32 {
        if out_names == 0 {
            return E_INVALIDARG;
        }
        localized_name(_this, 12, out_names, 0)
    }
    fn font_get_info_strings(this: u64, id: u32, out_strings: u64, out_exists: u64) -> i32 {
        if id == 0 || id == 1 {
            put(out_strings, 0u64);
            put(out_exists, 0u32);
            return S_OK;
        }
        localized_name(this, id, out_strings, out_exists)
    }
    fn font_get_simulations(_this: u64) -> u32 {
        0
    }
    fn font_get_metrics(_this: u64, out_metrics: u64) {
        write_font_metrics(_this, out_metrics);
    }
    fn font_has_character(this: u64, cp: u32, out_exists: u64) -> i32 {
        if out_exists == 0 {
            return E_INVALIDARG;
        }
        put(out_exists, face_has_character(this, cp));
        S_OK
    }
    fn font_create_font_face(this: u64, out_face: u64) -> i32 {
        if out_face == 0 {
            return E_INVALIDARG;
        }
        let idx = obj_tag(this);
        output_object(tables().vt_face, idx, out_face)
    }

    // IDWriteFontFace
    fn face_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 13)
    }
    fn face_get_type(_this: u64) -> u32 {
        1
    } // DWRITE_FONT_FACE_TYPE_TRUETYPE
    fn face_get_files(this: u64, num_files: u64, out_files: u64) -> i32 {
        if num_files == 0 {
            return E_INVALIDARG;
        }
        if out_files == 0 {
            put(num_files, 1u32);
            return S_OK;
        }
        let cap = get::<u32>(num_files).unwrap_or(0);
        put(num_files, 1u32);
        if cap < 1 {
            return SHORT;
        }
        let idx = obj_tag(this);
        output_object(tables().vt_file, idx, out_files)
    }
    fn face_get_index(_this: u64) -> u32 {
        0
    }
    fn face_get_simulations(_this: u64) -> u32 {
        0
    }
    fn face_is_symbol(_this: u64) -> i32 {
        0
    }
    fn face_get_metrics(_this: u64, out_metrics: u64) {
        write_font_metrics(_this, out_metrics);
    }
    fn face_get_glyph_count(this: u64) -> u16 {
        dw::glyph_count(rt::pid(), obj_tag(this) as usize) as u16
    }
    fn face_get_design_glyph_metrics(this: u64, glyphs: u64, count: u32, out: u64, _sideways: u32) -> i32 {
        metrics::design(this, glyphs, count, out)
    }
    fn face_get_glyph_indices(this: u64, cps: u64, count: u32, out_glyphs: u64) -> i32 {
        if count > 0 && (cps == 0 || out_glyphs == 0) {
            return E_INVALIDARG;
        }
        let mut codes = [0u32; 256];
        let mut ids = [0u16; 256];
        let mut at = 0u64;
        let face = obj_tag(this) as usize;
        while at < u64::from(count) {
            let n = (u64::from(count) - at).min(256) as usize;
            for (i, c) in codes[..n].iter_mut().enumerate() {
                *c = get(cps + (at + i as u64) * 4).unwrap_or_default();
            }
            let hr = dw::glyph_indices(rt::pid(), face, &codes[..n], &mut ids[..n]);
            if hr != S_OK {
                return hr;
            }
            copy(out_glyphs + at * 2, &ids[..n]);
            at += n as u64;
        }
        S_OK
    }
    fn face_try_get_font_table(
        this: u64,
        tag: u32,
        out_data: u64,
        out_size: u64,
        out_ctx: u64,
        out_exists: u64,
    ) -> i32 {
        let t = dw::table(rt::pid(), obj_tag(this) as usize, tag);
        put(out_data, t.address);
        put(out_size, t.length as u32);
        put(out_ctx, t.address);
        put(out_exists, u32::from(t.address != 0));
        t.status
    }
    fn face_release_font_table(_this: u64, _ctx: u64) {}
    fn face_get_recommended_rendering_mode(
        _this: u64,
        _em: f32,
        _ppd: f32,
        _mm: u32,
        _params: u64,
        out_mode: u64,
    ) -> i32 {
        if put(out_mode, dw::recommended_mode(rt::pid(), _params)) { S_OK } else { E_INVALIDARG }
    }
    fn face_get_gdi_compatible_metrics(_this: u64, _em: f32, _ppd: f32, _xf: u64, out_metrics: u64) -> i32 {
        write_font_metrics(_this, out_metrics);
        S_OK
    }
    fn face_get_gdi_compatible_glyph_metrics(
        this: u64,
        _em: f32,
        _ppd: f32,
        _xf: u64,
        _gdi_nat: u32,
        glyphs: u64,
        count: u32,
        out: u64,
        sideways: u32,
    ) -> i32 {
        face_get_design_glyph_metrics(this, glyphs, count, out, sideways)
    }

    // IDWriteFontFile
    fn file_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        if dw::get_custom_file(rt::pid(), this).loader != 0 {
            return layout::query(this, riid, ppv);
        }
        check_qi(this, riid, ppv, dw::FILE)
    }
    fn file_get_ref_key(this: u64, out_key: u64, out_size: u64) -> i32 {
        let f = dw::get_custom_file(rt::pid(), this);
        if f.loader != 0 {
            return if put(out_key, f.key) && put(out_size, f.size) { S_OK } else { E_INVALIDARG };
        }
        let info = face_metrics(this).unwrap_or_default();
        put(out_key, info.key);
        put(out_size, info.key_bytes);
        S_OK
    }
    fn file_get_loader(this: u64, out_loader: u64) -> i32 {
        if out_loader == 0 {
            return E_INVALIDARG;
        }
        let loader = dw::get_custom_file(rt::pid(), this).loader;
        if loader == 0 {
            return output_object(tables().vt_loader, obj_tag(this), out_loader);
        }
        if let Err(hr) = custom::retain(loader) {
            return hr;
        }
        put(out_loader, loader);
        S_OK
    }
    fn file_analyze(_this: u64, out_sup: u64, out_file_ty: u64, out_face_ty: u64, out_num: u64) -> i32 {
        if out_sup != 0 {
            put(out_sup, 1u32);
        }
        if out_file_ty != 0 {
            put(out_file_ty, 2u32);
        } // DWRITE_FONT_FILE_TYPE_TRUETYPE
        if out_face_ty != 0 {
            put(out_face_ty, 1u32);
        } // DWRITE_FONT_FACE_TYPE_TRUETYPE
        if out_num != 0 {
            put(out_num, 1u32);
        }
        S_OK
    }

    // IDWriteLocalFontFileLoader
    fn loader_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 14)
    }
    fn loader_create_stream_from_key(this: u64, key: u64, _key_size: u32, out_stream: u64) -> i32 {
        let wanted = guest_string(key).unwrap_or_default();
        let i = dw::find_path(rt::pid(), &wanted, obj_tag(this) as usize, false, false);
        output_object(tables().vt_stream, i as u64, out_stream)
    }
    fn loader_get_file_path_length(this: u64, key: u64, _key_size: u32, out_len: u64) -> i32 {
        if out_len == 0 {
            return E_INVALIDARG;
        }
        let path = loader_path(this, key);
        put(out_len, path.encode_utf16().count() as u32);
        S_OK
    }
    fn loader_get_file_path(this: u64, key: u64, _key_size: u32, out_buf: u64, buf_len: u32) -> i32 {
        if out_buf == 0 || buf_len == 0 {
            return E_INVALIDARG;
        }
        let path = loader_path(this, key);
        let _ = write_text(&path, out_buf, buf_len);
        S_OK
    }
    fn loader_get_last_write_time(_this: u64, _key: u64, _key_size: u32, out_ft: u64) -> i32 {
        if out_ft != 0 {
            put(out_ft, 133_000_000_000_000_000u64);
        }
        S_OK
    }

    // IDWriteFontFileStream
    fn stream_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 15)
    }
    fn stream_read_fragment(this: u64, out_start: u64, offset: u64, size: u64, out_ctx: u64) -> i32 {
        let f = dw::fragment(rt::pid(), obj_tag(this) as usize, offset, size);
        put(out_start, f.address);
        put(out_ctx, f.address);
        f.status
    }
    fn stream_release_fragment(_this: u64, _ctx: u64) {}
    fn stream_get_file_size(this: u64, out_size: u64) -> i32 {
        if put(out_size, reference_size(this)) { S_OK } else { E_INVALIDARG }
    }
    fn stream_get_last_write_time(_this: u64, out_ft: u64) -> i32 {
        if out_ft != 0 {
            put(out_ft, 133_000_000_000_000_000u64);
        }
        S_OK
    }

    // IDWriteLocalizedStrings
    fn strings_get_count(_this: u64) -> u32 {
        1
    }
    fn strings_find_locale(_this: u64, _locale: u64, out_idx: u64, out_exists: u64) -> i32 {
        if out_idx != 0 {
            put(out_idx, 0u32);
        }
        if out_exists != 0 {
            put(out_exists, 1u32);
        }
        S_OK
    }
    fn strings_get_locale_len(this: u64, _idx: u32, out_len: u64) -> i32 {
        let r = dw::localized(rt::pid(), this, true, &mut []);
        put(out_len, r.count as u32);
        r.status
    }
    fn strings_get_locale(this: u64, _idx: u32, out_buf: u64, size: u32) -> i32 {
        local_string(this, true, out_buf, size)
    }
    fn strings_get_string_len(this: u64, _idx: u32, out_len: u64) -> i32 {
        let r = dw::localized(rt::pid(), this, false, &mut []);
        put(out_len, r.count as u32);
        r.status
    }
    fn strings_get_string(this: u64, _idx: u32, out_buf: u64, size: u32) -> i32 {
        local_string(this, false, out_buf, size)
    }

    // IDWriteRenderingParams
    fn params_get_gamma(this: u64) -> f32 {
        params(this).gamma
    }
    fn params_get_contrast(this: u64) -> f32 {
        params(this).contrast
    }
    fn params_get_cleartype(this: u64) -> f32 {
        params(this).level
    }
    fn params_get_pixel_geom(this: u64) -> u32 {
        params(this).geometry
    }
    fn params_get_rendering_mode(this: u64) -> u32 {
        params(this).mode
    }

    // IDWriteGdiInterop
    fn gdi_qi(this: u64, riid: u64, ppv: u64) -> i32 {
        check_qi(this, riid, ppv, 16)
    }
    fn gdi_create_font_from_logfont(_this: u64, lf: u64, out_font: u64) -> i32 {
        if lf == 0 || !put(out_font, 0u64) {
            return E_INVALIDARG;
        }
        let Some(name) = get::<[u16; 32]>(lf + 28) else { return E_INVALIDARG };
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let name = &name[..end];
        let weight = get::<u32>(lf + 16).unwrap_or(400);
        let style = u32::from(get::<u8>(lf + 20) != Some(0)) * 2;
        let r = dw::match_font(rt::pid(), 0, name, weight, style, 5, usize::MAX);
        if r.status != S_OK {
            return r.status;
        }
        output_object(tables().vt_font, r.count as u64, out_font)
    }
    fn gdi_convert_font_to_logfont(_this: u64, font: u64, out_lf: u64, out_sys: u64) -> i32 {
        if out_lf != 0 {
            copy(out_lf, &[0u8; 92]);
            put(out_lf, -16i32);
            put(out_lf + 16, font_get_weight(font));
            put(out_lf + 20, u8::from(font_get_style(font) != 0));
            let idx = obj_tag(font) as usize;
            if let Ok(Some(name)) = label(idx, 11) {
                let _ = write_text(&String::from_utf16_lossy(&name), out_lf + 28, 32);
            }
        }
        if out_sys != 0 {
            put(out_sys, 1u32);
        }
        S_OK
    }
    fn gdi_convert_face_to_logfont(this: u64, face: u64, out_lf: u64) -> i32 {
        gdi_convert_font_to_logfont(this, face, out_lf, 0)
    }
    fn gdi_create_face_from_hdc(_this: u64, _hdc: u64, out_face: u64) -> i32 {
        if out_face == 0 {
            return E_INVALIDARG;
        }
        output_object(tables().vt_face, 0, out_face)
    }
}

pub(crate) fn dwrite_create_factory_ptr() -> *const () {
    DWriteCreateFactory as *const ()
}
