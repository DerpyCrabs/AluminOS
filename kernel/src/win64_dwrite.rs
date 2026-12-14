#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Minimal DirectWrite (`dwrite.dll`) COM implementation backed by the system's
//! real TrueType fonts in `/res/fonts/` (`LiberationSans`, `LiberationSerif`,
//! `LiberationMono`).
//!
//! All COM objects, vtables, and loaded TTF buffers are allocated in the active
//! Win64 process heap so guest pointers stay in the canonical low half.

extern crate alloc;

use alloc::{collections::BTreeMap, string::String, sync::Arc};
use alloc::vec::Vec;
use spin::Mutex;

use crate::arch::win64::win64_fn;
use crate::win64_extended::{copy, get, kernel, put, read_bytes, wide, write_text};
use crate::win64_runtime::cp2077 as rt;

const S_OK: i32 = 0;
const E_FAIL: i32 = 0x8000_4005u32 as i32;
const E_INVALIDARG: i32 = 0x8007_0057u32 as i32;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;
const E_NOTIMPL: i32 = 0x8000_4001u32 as i32;

// Known IIDs (little-endian 16-byte GUIDs)
const IID_IDWRITE_FACTORY1: [u8; 16] = [
    0x99, 0x2f, 0x57, 0x30, 0xc6, 0xda, 0xdb, 0x41,
    0xa1, 0x6e, 0x04, 0x86, 0x30, 0x7e, 0x60, 0x6a,
];
const IID_IDWRITE_FACTORY2: [u8; 16] = [
    0x60, 0xfc, 0x39, 0x04, 0x44, 0xca, 0x94, 0x49,
    0x8d, 0xee, 0x3a, 0x9a, 0xf7, 0xb7, 0x32, 0xec,
];
const IID_IDWRITE_FACTORY3: [u8; 16] = [
    0xc3, 0x41, 0x1b, 0x9a, 0xbb, 0xd3, 0x6a, 0x46,
    0x87, 0xfc, 0xfe, 0x67, 0x55, 0x6a, 0x3b, 0x65,
];
const IID_IDWRITE_FONT_COLLECTION1: [u8; 16] = [
    0x41, 0x51, 0x58, 0x53, 0xf8, 0xd9, 0x95, 0x40,
    0x83, 0x21, 0xd7, 0x3c, 0xf6, 0xbd, 0x11, 0x6c,
];
const IID_IDWRITE_FONT_SET: [u8; 16] = [
    0x41, 0x51, 0x58, 0x53, 0xf8, 0xd9, 0x95, 0x40,
    0x83, 0x21, 0xd7, 0x3c, 0xf6, 0xbd, 0x11, 0x6b,
];
const IID_IDWRITE_FONT_FACE_REFERENCE: [u8; 16] = [
    0xca, 0xa7, 0x7f, 0x5e, 0xe3, 0xdd, 0x4c, 0x42,
    0x89, 0xf0, 0x9f, 0xcd, 0x6f, 0xed, 0x58, 0xcd,
];
const IID_IDWRITE_FONT_FAMILY1: [u8; 16] = [
    0xef, 0xd8, 0x20, 0xda, 0x2a, 0x81, 0x43, 0x4c,
    0x98, 0x02, 0x62, 0xec, 0x4a, 0xbd, 0x7a, 0xdf,
];
const IID_IDWRITE_FONT_FACE1: [u8; 16] = [
    0xb4, 0xfd, 0x1e, 0xa7, 0xdb, 0x9f, 0x38, 0x48,
    0xad, 0x90, 0xcf, 0xc3, 0xbe, 0x8c, 0x3d, 0xaf,
];
const IID_IDWRITE_FONT_FACE2: [u8; 16] = [
    0xff, 0x68, 0xb7, 0xd8, 0xbc, 0x64, 0x66, 0x4e,
    0x98, 0x2b, 0xec, 0x8e, 0x87, 0xf6, 0x93, 0xf7,
];
const IID_IDWRITE_FONT_FACE3: [u8; 16] = [
    0x98, 0x75, 0x7d, 0xd3, 0xbe, 0x09, 0x22, 0x42,
    0xa2, 0x36, 0x20, 0x81, 0x34, 0x1c, 0xc1, 0xf2,
];

const IID_IUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const IID_IDWRITE_FACTORY: [u8; 16] = [
    0x5A, 0xEE, 0x59, 0xB8, 0x38, 0xD8, 0x5B, 0x4B,
    0xA2, 0xE8, 0x1A, 0xDC, 0x7D, 0x93, 0xDB, 0x48,
];
const IID_IDWRITE_FONT_COLLECTION: [u8; 16] = [
    0x02, 0xEE, 0x4C, 0xA8, 0xEA, 0x3E, 0xEE, 0x4E,
    0xA8, 0x27, 0x87, 0xC1, 0xA0, 0x2A, 0x0F, 0xCC,
];
const IID_IDWRITE_FONT_LIST: [u8; 16] = [
    0x38, 0x84, 0x0D, 0x1A, 0x97, 0x1D, 0xC1, 0x4E,
    0xAE, 0xF9, 0xA2, 0xFB, 0x86, 0xED, 0x6A, 0xCB,
];
const IID_IDWRITE_FONT_FAMILY: [u8; 16] = [
    0xEF, 0xD8, 0x20, 0xDA, 0x2A, 0x81, 0x43, 0x4C,
    0x98, 0x02, 0x62, 0xEC, 0x4A, 0xBD, 0x7A, 0xDD,
];
const IID_IDWRITE_FONT: [u8; 16] = [
    0x96, 0x66, 0xD1, 0xAC, 0x14, 0x8C, 0x5D, 0x4F,
    0x87, 0x7E, 0xFE, 0x3F, 0xC1, 0xD3, 0x27, 0x37,
];
const IID_IDWRITE_FONT_FACE: [u8; 16] = [
    0x4D, 0x80, 0x49, 0x5F, 0x24, 0x70, 0x43, 0x4D,
    0xBF, 0xA9, 0xD2, 0x59, 0x84, 0xF5, 0x38, 0x49,
];
const IID_IDWRITE_FONT_FILE: [u8; 16] = [
    0x6A, 0x88, 0x9D, 0x73, 0xF5, 0xCE, 0xDC, 0x47,
    0x87, 0x69, 0x1A, 0x8B, 0x41, 0xBE, 0xBB, 0xB0,
];
const IID_IDWRITE_FONT_FILE_LOADER: [u8; 16] = [
    0x4e, 0xad, 0x7c, 0x72, 0xaf, 0xd6, 0x9e, 0x4c,
    0x8a, 0x08, 0xd6, 0x95, 0xb1, 0x1c, 0xaa, 0x49,
];
const IID_IDWRITE_LOCAL_FONT_FILE_LOADER: [u8; 16] = [
    0xEC, 0xF3, 0xD9, 0xB2, 0xFE, 0xC9, 0x11, 0x4A,
    0xA2, 0xEC, 0xD8, 0x62, 0x08, 0xF7, 0xC0, 0xA2,
];
const IID_IDWRITE_FONT_FILE_STREAM: [u8; 16] = [
    0xFE, 0x65, 0x48, 0x6D, 0xB8, 0x0A, 0x91, 0x4D,
    0x8F, 0x62, 0x5D, 0xD6, 0xBE, 0x34, 0xA3, 0xE0,
];
const IID_IDWRITE_LOCALIZED_STRINGS: [u8; 16] = [
    0x09, 0x62, 0x25, 0x08, 0x9A, 0x09, 0x34, 0x4B,
    0xB8, 0x6D, 0xC2, 0x2B, 0x11, 0x0E, 0x77, 0x71,
];
const IID_IDWRITE_RENDERING_PARAMS: [u8; 16] = [
    0x3A, 0xA5, 0x0D, 0x2F, 0xDD, 0x2A, 0xCD, 0x47,
    0x82, 0xEE, 0xD9, 0xEC, 0x34, 0x68, 0x8E, 0x75,
];
const IID_IDWRITE_GDI_INTEROP: [u8; 16] = [
    0x91, 0x94, 0xDD, 0x1E, 0x53, 0x98, 0x99, 0x42,
    0x89, 0x8F, 0x64, 0x32, 0x98, 0x3B, 0x6F, 0x3A,
];

#[derive(Clone)]
struct FontFamilyDef {
    name: &'static str,
    win_path: &'static str,
    ext4_path: &'static str,
    guest_ttf: u64,
    ttf_len: usize,
    guest_key: u64,
    key_bytes: u32,
    glyph_count: u16,
    metrics: metrics::Metrics,
    parsed: Arc<aluminos_font::Font>,
    tables: Vec<(u32, u32, u32)>, // (tag_le, offset, length)
}

impl FontFamilyDef {
    fn full_name(&self, postscript: bool) -> String {
        let mut name = String::from(self.name);
        if self.metrics.name() != "Regular" {
            name.push(if postscript { '-' } else { ' ' });
            name.push_str(self.metrics.name());
        }
        if postscript { name.replace(' ', "") } else { name }
    }
}

#[derive(Default)]
struct DWriteState {
    analyses: analysis::Analyses,
    loaders: custom::Loaders,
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
    text_objects: layout::Objects,
    families: Vec<FontFamilyDef>,
    strings: Vec<String>,
}

// A second PE process must not replace the first process's string indices,
// vtables or font buffers while it still has live COM objects.
static STATES: Mutex<BTreeMap<u32, DWriteState>> = Mutex::new(BTreeMap::new());
struct CurrentState {
    states: spin::MutexGuard<'static, BTreeMap<u32, DWriteState>>,
    pid: u32,
}
impl core::ops::Deref for CurrentState {
    type Target = DWriteState;
    fn deref(&self) -> &DWriteState { &self.states[&self.pid] }
}
impl core::ops::DerefMut for CurrentState {
    fn deref_mut(&mut self) -> &mut DWriteState { self.states.get_mut(&self.pid).unwrap() }
}
fn state() -> CurrentState {
    let pid = rt::pid();
    let mut states = STATES.lock();
    states.entry(pid).or_default();
    CurrentState { states, pid }
}
pub fn reset() { STATES.lock().clear(); }
pub(crate) fn retire(pid: u32) { STATES.lock().remove(&pid); }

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

fn parse_sfnt_tables(data: &[u8]) -> (u16, Vec<(u32, u32, u32)>) {
    let mut tables = Vec::new();
    let mut glyph_count = 512u16;
    if data.len() < 12 {
        return (glyph_count, tables);
    }
    let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    for i in 0..num_tables {
        let off = 12 + i * 16;
        if off + 16 > data.len() {
            break;
        }
        // DWRITE_MAKE_OPENTYPE_TAG uses little-endian byte order matching raw ASCII bytes.
        let tag_le = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
        let tbl_off = u32::from_be_bytes([data[off + 8], data[off + 9], data[off + 10], data[off + 11]]);
        let tbl_len = u32::from_be_bytes([data[off + 12], data[off + 13], data[off + 14], data[off + 15]]);
        if (tbl_off as usize).saturating_add(tbl_len as usize) <= data.len() {
            if &data[off..off + 4] == b"maxp" && tbl_len >= 6 {
                let mo = tbl_off as usize;
                glyph_count = u16::from_be_bytes([data[mo + 4], data[mo + 5]]).max(1);
            }
            tables.push((tag_le, tbl_off, tbl_len));
        }
    }
    (glyph_count, tables)
}

fn load_faces(ext4_path: &'static str, win_path: &'static str, names: &[&'static str]) -> Vec<FontFamilyDef> {
    let Some(bytes) = crate::win64_runtime::read_ext4_file_opt(ext4_path) else { return Vec::new() };
    let (glyph_count, tables) = parse_sfnt_tables(&bytes);
    let Some(metrics) = metrics::Metrics::read(&bytes, &tables) else { return Vec::new() };
    let Ok(font) = aluminos_font::Font::parse(&bytes) else { return Vec::new() };
    let parsed = Arc::new(font);
    let key: Vec<u16> = win_path.encode_utf16().chain(core::iter::once(0)).collect();
    let key_bytes = (key.len() * 2) as u32;
    let guest_ttf = rt::alloc(bytes.len(), false);
    if guest_ttf == 0 { return Vec::new() }
    let guest_key = rt::alloc(key_bytes as usize, false);
    if guest_key == 0 { rt::free(guest_ttf); return Vec::new() }
    copy(guest_ttf, &bytes);
    copy(guest_key, &key);
    names.iter().map(|&name| FontFamilyDef {
        name, win_path, ext4_path, guest_ttf, ttf_len: bytes.len(), guest_key, key_bytes,
        glyph_count, metrics, parsed: parsed.clone(), tables: tables.clone(),
    }).collect()
}

fn ensure_init_unlocked() {
    {
        let st = state();
        if st.vt_factory != 0 {
            return;
        }
    }
    // Only the packaged resource set is parsed, never guest stream bytes.
    macro_rules! load {
        ($family:literal, $style:literal, $names:expr) => {
            load_faces(
                concat!("/res/fonts/Liberation", $family, "-", $style, ".ttf"),
                concat!(r"C:\res\fonts\Liberation", $family, "-", $style, ".ttf"),
                $names,
            )
        };
    }
    let mut families = Vec::new();
    macro_rules! load_style {
        ($style:literal) => {
            families.extend(load!("Sans", $style, &["Arial", "Segoe UI", "Liberation Sans"]));
            families.extend(load!("Serif", $style, &["Times New Roman", "Liberation Serif"]));
            families.extend(load!("Mono", $style, &["Courier New", "Liberation Mono"]));
        };
    }
    load_style!("Regular");
    load_style!("Bold");
    load_style!("Italic");
    load_style!("BoldItalic");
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
        get_font_set as *const () as u64, // GetSystemFontSet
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
        get_font_set as *const () as u64, // GetFontSet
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
        family_locality as *const () as u64, // GetFontLocality
        stub_notimpl_5 as *const () as u64, // IDWriteFontFamily1_GetFont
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
        face_caret as *const () as u64, // GetCaretMetrics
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
        face_panose as *const () as u64, // GetPanose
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
        strings_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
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
        set_qi as *const () as u64, // QueryInterface
        com_addref as *const () as u64, // AddRef
        com_release as *const () as u64, // Release
        set_count as *const () as u64, // GetFontCount
        set_reference as *const () as u64, // GetFontFaceReference
        set_find as *const () as u64, // FindFontFaceReference
        set_find as *const () as u64, // FindFontFace
        stub_notimpl_5 as *const () as u64, // GetPropertyValues__
        stub_notimpl_5 as *const () as u64, // GetPropertyValues_
        stub_notimpl_5 as *const () as u64, // GetPropertyValues
        stub_notimpl_5 as *const () as u64, // GetPropertyOccurrenceCount
        set_family as *const () as u64, // GetMatchingFonts_
        set_properties as *const () as u64, // GetMatchingFonts
    ]);
    let vt_reference = alloc_vtable(&[
        reference_qi as *const () as u64, // QueryInterface
        com_addref as *const () as u64, // AddRef
        com_release as *const () as u64, // Release
        font_create_font_face as *const () as u64, // CreateFontFace
        reference_face as *const () as u64, // CreateFontFaceWithSimulations
        reference_equals as *const () as u64, // Equals
        face_get_index as *const () as u64, // GetFontFaceIndex
        face_get_simulations as *const () as u64, // GetSimulations
        reference_file as *const () as u64, // GetFontFile
        reference_size as *const () as u64, // GetLocalFileSize
        reference_size as *const () as u64, // GetFileSize
        stub_notimpl_5 as *const () as u64, // GetFileTime
        reference_locality as *const () as u64, // GetLocality
        stub_notimpl_5 as *const () as u64, // EnqueueFontDownloadRequest
        stub_notimpl_5 as *const () as u64, // EnqueueCharacterDownloadRequest
        stub_notimpl_5 as *const () as u64, // EnqueueGlyphDownloadRequest
        stub_notimpl_5 as *const () as u64, // EnqueueFileFragmentDownloadRequest
    ]);
    let vt_params = alloc_vtable(&[
        params_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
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
    let mut st = state();
    if st.vt_factory != 0 {
        return;
    }
    *st = DWriteState {
        analyses: analysis::init(),
        loaders: custom::Loaders::default(),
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
        text_objects: layout::Objects::default(),
        families,
        strings: Vec::new(),
    };
}

fn check_qi(this: u64, riid: u64, ppv: u64, allowed: &[[u8; 16]]) -> i32 {
    if ppv == 0 {
        return E_INVALIDARG;
    }
    let mut guid = [0u8; 16];
    if riid == 0 || !read_bytes(riid, &mut guid) {
        put(ppv, 0u64);
        return E_NOINTERFACE;
    }
    if guid == IID_IUNKNOWN || allowed.iter().any(|g| *g == guid) {
        put(ppv, this);
        return S_OK;
    }
    put(ppv, 0u64);
    E_NOINTERFACE
}

fn face_metrics(this: u64) -> Option<metrics::Metrics> {
    state().families.get(obj_tag(this) as usize).map(|f| f.metrics)
}

fn write_font_metrics(this: u64, out: u64) {
    if let Some(m) = face_metrics(this) { copy(out, &m.words[..10]); }
}

fn make_localized_strings(st: &mut DWriteState, text: &str) -> u64 {
    let idx = st.strings.len() as u64;
    st.strings.push(String::from(text));
    alloc_com_obj(st.vt_strings, idx)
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
mod analysis;
mod custom;
mod font_set;
use font_set::*;

kwin64_fn! {
fn com_addref(_this: u64) -> u32 { 2 }
fn com_release(_this: u64) -> u32 { 1 }
fn stub_notimpl_5(_this: u64, _a: u64, _b: u64, _c: u64, _d: u64) -> i32 { E_NOTIMPL }

// Entrypoint: dwrite.dll!DWriteCreateFactory
fn DWriteCreateFactory(_factory_type: u32, riid: u64, out_factory: u64) -> i32 {
    if out_factory == 0 {
        return E_INVALIDARG;
    }
    ensure_init_unlocked();
    let vt = state().vt_factory;
    let obj = alloc_com_obj(vt, 0);
    if obj == 0 {
        put(out_factory, 0u64);
        return E_FAIL;
    }
    let hr = check_qi(obj, riid, out_factory, &[IID_IDWRITE_FACTORY, IID_IDWRITE_FACTORY1, IID_IDWRITE_FACTORY2, IID_IDWRITE_FACTORY3]);
    if hr != S_OK {
        put(out_factory, 0u64);
        return hr;
    }
    S_OK
}

// IDWriteFactory
fn factory_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FACTORY, IID_IDWRITE_FACTORY1, IID_IDWRITE_FACTORY2, IID_IDWRITE_FACTORY3])
}
fn factory_get_system_font_collection(_this: u64, out_col: u64, _check_updates: u32) -> i32 {
    if out_col == 0 { return E_INVALIDARG; }
    ensure_init_unlocked();
    let vt = state().vt_collection;
    put(out_col, alloc_com_obj(vt, 0));
    S_OK
}
fn factory_create_font_file_ref(_this: u64, path: u64, _lwt: u64, out_file: u64) -> i32 {
    if out_file == 0 { return E_INVALIDARG; }
    ensure_init_unlocked();
    let wanted = wide(path).unwrap_or_default();
    let (vt, idx) = {
        let st = state();
        let idx = st
            .families
            .iter()
            .position(|f| f.win_path.eq_ignore_ascii_case(&wanted) || wanted.ends_with(f.ext4_path))
            .unwrap_or(0);
        (st.vt_file, idx as u64)
    };
    put(out_file, alloc_com_obj(vt, idx));
    S_OK
}
fn factory_create_font_face(
    _this: u64, _ty: u32, num_files: u32, files: u64, _face_idx: u32, _sim: u32, out_face: u64,
) -> i32 {
    if out_face == 0 { return E_INVALIDARG; }
    ensure_init_unlocked();
    let idx = if num_files > 0 && files != 0 {
        let f0 = get::<u64>(files).unwrap_or(0);
        obj_tag(f0)
    } else {
        0
    };
    let vt = state().vt_face;
    put(out_face, alloc_com_obj(vt, idx));
    S_OK
}
fn factory_create_rendering_params(_this: u64, out_params: u64) -> i32 {
    if out_params == 0 { return E_INVALIDARG; }
    factory_create_custom_rendering_params(_this, 1.8, 0.5, 1.0, 1, 0, out_params)
}
fn factory_create_monitor_rendering_params(_this: u64, _mon: u64, out_params: u64) -> i32 {
    factory_create_rendering_params(_this, out_params)
}
fn factory_create_custom_rendering_params(
    _this: u64, gamma: f32, contrast: f32, level: f32, geometry: u32, mode: u32, out_params: u64,
) -> i32 {
    if !put(out_params, 0u64) || !gamma.is_finite() || gamma <= 0.0 || gamma > 256.0
        || !contrast.is_finite() || contrast < 0.0 || !(0.0..=1.0).contains(&level)
        || geometry > 2 || mode > 6 { return E_INVALIDARG }
    let obj = rt::alloc(32, false);
    if obj == 0 { return E_FAIL }
    put(obj, state().vt_params);
    put(obj + 8, gamma);
    put(obj + 12, contrast);
    put(obj + 16, level);
    put(obj + 20, geometry);
    put(obj + 24, mode);
    put(out_params, obj);
    S_OK
}
fn factory_get_gdi_interop(_this: u64, out_gdi: u64) -> i32 {
    if out_gdi == 0 { return E_INVALIDARG; }
    let vt = state().vt_gdi;
    put(out_gdi, alloc_com_obj(vt, 0));
    S_OK
}

// IDWriteFontCollection
fn collection_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_COLLECTION, IID_IDWRITE_FONT_COLLECTION1])
}
fn collection_get_family_count(this: u64) -> u32 {
    family_mask(this, &state()).count_ones()
}
fn collection_get_family(this: u64, index: u32, out_family: u64) -> i32 {
    if !put(out_family,0u64) { return E_INVALIDARG; }
    let (vt, idx) = {
        let st=state();
        (st.vt_family,font_set::nth(family_mask(this,&st),index))
    };
    let Some(idx)=idx else {return E_INVALIDARG};
    let family=alloc_com_obj(vt,idx as u64);
    if family==0{return E_FAIL}
    if obj_tag(this)!=0 {state().loaders.family_sources.insert(family,this);}
    put(out_family,family);
    S_OK
}
fn collection_find_family_name(this: u64, name: u64, out_idx: u64, out_exists: u64) -> i32 {
    let wanted = wide(name).unwrap_or_default();
    let found = {
        let st = state();
        let mask=family_mask(this,&st);
        st.families.iter().enumerate().filter(|(i,_)|mask&(1<<i)!=0)
            .position(|(_,f)| f.name.eq_ignore_ascii_case(&wanted))
    };
    match found {
        Some(i) => {
            if out_idx != 0 { put(out_idx, i as u32); }
            if out_exists != 0 { put(out_exists, 1u32); }
        }
        None => {
            if out_idx != 0 { put(out_idx, u32::MAX); }
            if out_exists != 0 { put(out_exists, 0u32); }
        }
    }
    S_OK
}
fn collection_get_font_from_face(this: u64, face: u64, out_font: u64) -> i32 {
    if out_font == 0 { return E_INVALIDARG; }
    let idx = obj_tag(face);
    if idx>=63 || custom::mask(this,&state()) & (1<<idx)==0 {
        put(out_font,0u64);
        return E_FAIL;
    }
    let vt = state().vt_font;
    put(out_font, alloc_com_obj(vt, idx));
    S_OK
}

// IDWriteFontFamily (inherits IDWriteFontList)
fn family_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FAMILY, IID_IDWRITE_FONT_FAMILY1, IID_IDWRITE_FONT_LIST])
}
fn family_get_collection(this: u64, out_col: u64) -> i32 {
    if let Some(&col)=state().loaders.family_sources.get(&this) {
        return if put(out_col,col) {S_OK} else {E_INVALIDARG};
    }
    if out_col == 0 { return E_INVALIDARG; }
    let vt = state().vt_collection;
    put(out_col, alloc_com_obj(vt, 0));
    S_OK
}
fn family_get_font_count(this: u64) -> u32 { family_faces(this, &state()).count_ones() }
fn family_get_font(this: u64, index: u32, out_font: u64) -> i32 {
    let Some(idx) = family_index(this, index) else { return E_INVALIDARG };
    if out_font == 0 { return E_INVALIDARG; }
    let idx = idx as u64;
    let vt = state().vt_font;
    put(out_font, alloc_com_obj(vt, idx));
    S_OK
}
fn family_get_family_names(this: u64, out_names: u64) -> i32 {
    if out_names == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this) as usize;
    let obj = {
        let mut st = state();
        let name = st.families.get(idx).map_or("Arial", |f| f.name);
        make_localized_strings(&mut st, name)
    };
    put(out_names, obj);
    S_OK
}
fn family_get_first_matching_font(
    this: u64, _weight: u32, _stretch: u32, _style: u32, out_font: u64,
) -> i32 {
    let st = state();
    let Some(idx) = best_face(&st, family_faces(this, &st), _weight, _style) else { return E_FAIL };
    font_set::output(st.vt_font, idx as u64, out_font)
}
fn family_get_matching_fonts(
    this: u64, _weight: u32, _stretch: u32, _style: u32, out_list: u64,
) -> i32 {
    if out_list == 0 { return E_INVALIDARG; }
    let mut st = state();
    let Some(idx) = best_face(&st, family_faces(this, &st), _weight, _style) else { return E_FAIL };
    let list = alloc_com_obj(st.vt_family, idx as u64);
    if list == 0 { return E_FAIL }
    if let Some(&source) = st.loaders.family_sources.get(&this) {
        st.loaders.family_sources.insert(list, source);
    }
    put(out_list, list);
    S_OK
}

// IDWriteFont
fn font_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT])
}
fn font_get_family(this: u64, out_family: u64) -> i32 {
    if out_family == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = state().vt_family;
    put(out_family, alloc_com_obj(vt, idx));
    S_OK
}
fn font_get_weight(this: u64) -> u32 { face_metrics(this).map_or(400, |m| m.weight) }
fn font_get_stretch(_this: u64) -> u32 { 5 }
fn font_get_style(this: u64) -> u32 { face_metrics(this).map_or(0, |m| m.style) }
fn font_is_symbol(_this: u64) -> i32 { 0 }
fn font_get_face_names(_this: u64, out_names: u64) -> i32 {
    if out_names == 0 { return E_INVALIDARG; }
    let obj = {
        let mut st = state();
        let name = st.families.get(obj_tag(_this) as usize).map_or("Regular", |f| f.metrics.name());
        make_localized_strings(&mut st, name)
    };
    put(out_names, obj);
    S_OK
}
fn font_get_info_strings(this: u64, id: u32, out_strings: u64, out_exists: u64) -> i32 {
    let idx = obj_tag(this) as usize;
    let obj = {
        let mut st = state();
        let Some(face) = st.families.get(idx) else { return E_INVALIDARG };
        let text = match id {
            11 | 13 | 19 => String::from(face.name),
            12 | 14 => String::from(face.metrics.name()),
            16 | 17 => face.full_name(id == 17),
            _ => {
                put(out_strings, 0u64);
                put(out_exists, 0u32);
                return S_OK;
            }
        };
        make_localized_strings(&mut st, &text)
    };
    if out_strings != 0 { put(out_strings, obj); }
    if out_exists != 0 { put(out_exists, 1u32); }
    S_OK
}
fn font_get_simulations(_this: u64) -> u32 { 0 }
fn font_get_metrics(_this: u64, out_metrics: u64) { write_font_metrics(_this, out_metrics); }
fn font_has_character(this: u64, cp: u32, out_exists: u64) -> i32 {
    if out_exists == 0 { return E_INVALIDARG; }
    put(out_exists, face_has_character(this, cp));
    S_OK
}
fn font_create_font_face(this: u64, out_face: u64) -> i32 {
    if out_face == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = state().vt_face;
    put(out_face, alloc_com_obj(vt, idx));
    S_OK
}

// IDWriteFontFace
fn face_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FACE, IID_IDWRITE_FONT_FACE1, IID_IDWRITE_FONT_FACE2, IID_IDWRITE_FONT_FACE3])
}
fn face_get_type(_this: u64) -> u32 { 1 } // DWRITE_FONT_FACE_TYPE_TRUETYPE
fn face_get_files(this: u64, num_files: u64, out_files: u64) -> i32 {
    if num_files == 0 { return E_INVALIDARG; }
    if out_files == 0 {
        put(num_files, 1u32);
        return S_OK;
    }
    let cap = get::<u32>(num_files).unwrap_or(0);
    put(num_files, 1u32);
    if cap < 1 {
        return 0x8007_007Au32 as i32; // ERROR_INSUFFICIENT_BUFFER
    }
    let idx = obj_tag(this);
    let vt = state().vt_file;
    put(out_files, alloc_com_obj(vt, idx));
    S_OK
}
fn face_get_index(_this: u64) -> u32 { 0 }
fn face_get_simulations(_this: u64) -> u32 { 0 }
fn face_is_symbol(_this: u64) -> i32 { 0 }
fn face_get_metrics(_this: u64, out_metrics: u64) { write_font_metrics(_this, out_metrics); }
fn face_get_glyph_count(this: u64) -> u16 {
    let idx = obj_tag(this) as usize;
    state().families.get(idx).map_or(512, |f| f.glyph_count)
}
fn face_get_design_glyph_metrics(this: u64, glyphs: u64, count: u32, out: u64, _sideways: u32) -> i32 {
    analysis::design(this, glyphs, count, out)
}
fn face_get_glyph_indices(this: u64, cps: u64, count: u32, out_glyphs: u64) -> i32 {
    if count > 0 && (cps == 0 || out_glyphs == 0) { return E_INVALIDARG; }
    let Some(font) = state().families.get(obj_tag(this) as usize).map(|f| f.parsed.clone()) else { return E_FAIL };
    for i in 0..u64::from(count) {
        let cp = get::<u32>(cps + i * 4).and_then(char::from_u32);
        put(out_glyphs + i * 2, cp.map_or(0, |ch| font.glyph_index(ch)));
    }
    S_OK
}
fn face_try_get_font_table(
    this: u64, tag: u32, out_data: u64, out_size: u64, out_ctx: u64, out_exists: u64,
) -> i32 {
    let idx = obj_tag(this) as usize;
    let found = {
        let st = state();
        st.families.get(idx).and_then(|f| {
            if f.guest_ttf == 0 {
                return None;
            }
            f.tables
                .iter()
                .find(|&&(t, _, _)| t == tag)
                .map(|&(_, off, len)| (f.guest_ttf + u64::from(off), len))
        })
    };
    match found {
        Some((ptr, len)) => {
            if out_data != 0 { put(out_data, ptr); }
            if out_size != 0 { put(out_size, len); }
            if out_ctx != 0 { put(out_ctx, ptr); }
            if out_exists != 0 { put(out_exists, 1u32); }
        }
        None => {
            if out_data != 0 { put(out_data, 0u64); }
            if out_size != 0 { put(out_size, 0u32); }
            if out_ctx != 0 { put(out_ctx, 0u64); }
            if out_exists != 0 { put(out_exists, 0u32); }
        }
    }
    S_OK
}
fn face_release_font_table(_this: u64, _ctx: u64) {}
fn face_get_recommended_rendering_mode(
    _this: u64, _em: f32, _ppd: f32, _mm: u32, _params: u64, out_mode: u64,
) -> i32 {
    if out_mode == 0 { return E_INVALIDARG }
    let mode = if _params != 0 && get::<u64>(_params) == Some(state().vt_params) {
        params_get_rendering_mode(_params)
    } else { 0 };
    put(out_mode, if mode == 0 { 4 } else { mode });
    S_OK
}
fn face_get_gdi_compatible_metrics(
    _this: u64, _em: f32, _ppd: f32, _xf: u64, out_metrics: u64,
) -> i32 {
    write_font_metrics(_this, out_metrics);
    S_OK
}
fn face_get_gdi_compatible_glyph_metrics(
    this: u64, _em: f32, _ppd: f32, _xf: u64, _gdi_nat: u32, glyphs: u64, count: u32, out: u64,
    sideways: u32,
) -> i32 {
    face_get_design_glyph_metrics(this, glyphs, count, out, sideways)
}

// IDWriteFontFile
fn file_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    let hr=check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FILE]);
    if hr==S_OK {custom::file_addref(this);}
    hr
}
fn file_get_ref_key(this: u64, out_key: u64, out_size: u64) -> i32 {
    if let Some(f)=state().loaders.files.get(&this) {
        return if put(out_key,f.key) && put(out_size,f.size){S_OK}else{E_INVALIDARG}
    }
    let idx = obj_tag(this) as usize;
    let (ptr, bytes) = {
        let st = state();
        st.families.get(idx).map_or((0, 0), |f| (f.guest_key, f.key_bytes))
    };
    if out_key != 0 { put(out_key, ptr); }
    if out_size != 0 { put(out_size, bytes); }
    S_OK
}
fn file_get_loader(this: u64, out_loader: u64) -> i32 {
    if out_loader == 0 { return E_INVALIDARG; }
    let custom=state().loaders.files.get(&this).map(|f| f.loader);
    if let Some(loader)=custom {
        if let Err(hr)=custom::retain(loader){return hr}
        put(out_loader,loader);
        return S_OK;
    }
    let idx = obj_tag(this);
    let vt = state().vt_loader;
    put(out_loader, alloc_com_obj(vt, idx));
    S_OK
}
fn file_analyze(_this: u64, out_sup: u64, out_file_ty: u64, out_face_ty: u64, out_num: u64) -> i32 {
    if out_sup != 0 { put(out_sup, 1u32); }
    if out_file_ty != 0 { put(out_file_ty, 2u32); } // DWRITE_FONT_FILE_TYPE_TRUETYPE
    if out_face_ty != 0 { put(out_face_ty, 1u32); } // DWRITE_FONT_FACE_TYPE_TRUETYPE
    if out_num != 0 { put(out_num, 1u32); }
    S_OK
}

// IDWriteLocalFontFileLoader
fn loader_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(
        this,
        riid,
        ppv,
        &[IID_IDWRITE_LOCAL_FONT_FILE_LOADER, IID_IDWRITE_FONT_FILE_LOADER],
    )
}
fn loader_create_stream_from_key(this: u64, key: u64, _key_size: u32, out_stream: u64) -> i32 {
    if out_stream == 0 { return E_INVALIDARG; }
    let wanted = wide(key).unwrap_or_default();
    let (vt, idx) = {
        let st = state();
        let idx = st
            .families
            .iter()
            .position(|f| f.win_path.eq_ignore_ascii_case(&wanted))
            .unwrap_or_else(|| obj_tag(this) as usize);
        (st.vt_stream, idx as u64)
    };
    put(out_stream, alloc_com_obj(vt, idx));
    S_OK
}
fn loader_get_file_path_length(this: u64, key: u64, _key_size: u32, out_len: u64) -> i32 {
    if out_len == 0 { return E_INVALIDARG; }
    let path = wide(key).unwrap_or_else(|| {
        let idx = obj_tag(this) as usize;
        String::from(state().families.get(idx).map_or(r"C:\res\fonts\LiberationSans-Regular.ttf", |f| f.win_path))
    });
    put(out_len, path.encode_utf16().count() as u32);
    S_OK
}
fn loader_get_file_path(this: u64, key: u64, _key_size: u32, out_buf: u64, buf_len: u32) -> i32 {
    if out_buf == 0 || buf_len == 0 { return E_INVALIDARG; }
    let path = wide(key).unwrap_or_else(|| {
        let idx = obj_tag(this) as usize;
        String::from(state().families.get(idx).map_or(r"C:\res\fonts\LiberationSans-Regular.ttf", |f| f.win_path))
    });
    let _ = write_text(&path, out_buf, buf_len);
    S_OK
}
fn loader_get_last_write_time(_this: u64, _key: u64, _key_size: u32, out_ft: u64) -> i32 {
    if out_ft != 0 { put(out_ft, 133_000_000_000_000_000u64); }
    S_OK
}

// IDWriteFontFileStream
fn stream_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FILE_STREAM])
}
fn stream_read_fragment(
    this: u64, out_start: u64, offset: u64, size: u64, out_ctx: u64,
) -> i32 {
    let idx = obj_tag(this) as usize;
    let (base, len) = {
        let st = state();
        st.families.get(idx).map_or((0, 0), |f| (f.guest_ttf, f.ttf_len as u64))
    };
    if base == 0 || offset.saturating_add(size) > len {
        if out_start != 0 { put(out_start, 0u64); }
        if out_ctx != 0 { put(out_ctx, 0u64); }
        return E_FAIL;
    }
    let ptr = base + offset;
    if out_start != 0 { put(out_start, ptr); }
    if out_ctx != 0 { put(out_ctx, ptr); }
    S_OK
}
fn stream_release_fragment(_this: u64, _ctx: u64) {}
fn stream_get_file_size(this: u64, out_size: u64) -> i32 {
    if out_size == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this) as usize;
    let len = state().families.get(idx).map_or(0, |f| f.ttf_len as u64);
    put(out_size, len);
    S_OK
}
fn stream_get_last_write_time(_this: u64, out_ft: u64) -> i32 {
    if out_ft != 0 { put(out_ft, 133_000_000_000_000_000u64); }
    S_OK
}

// IDWriteLocalizedStrings
fn strings_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_LOCALIZED_STRINGS])
}
fn strings_get_count(_this: u64) -> u32 { 1 }
fn strings_find_locale(_this: u64, _locale: u64, out_idx: u64, out_exists: u64) -> i32 {
    if out_idx != 0 { put(out_idx, 0u32); }
    if out_exists != 0 { put(out_exists, 1u32); }
    S_OK
}
fn strings_get_locale_len(_this: u64, _idx: u32, out_len: u64) -> i32 {
    if out_len != 0 { put(out_len, 5u32); } // "en-US"
    S_OK
}
fn strings_get_locale(_this: u64, _idx: u32, out_buf: u64, size: u32) -> i32 {
    if out_buf != 0 && size > 0 {
        let _ = write_text("en-US", out_buf, size);
    }
    S_OK
}
fn strings_get_string_len(this: u64, _idx: u32, out_len: u64) -> i32 {
    let tag = obj_tag(this) as usize;
    let len = state()
        .strings
        .get(tag)
        .map_or(0, |s| s.encode_utf16().count() as u32);
    if out_len != 0 { put(out_len, len); }
    S_OK
}
fn strings_get_string(this: u64, _idx: u32, out_buf: u64, size: u32) -> i32 {
    let tag = obj_tag(this) as usize;
    let text = state()
        .strings
        .get(tag)
        .cloned()
        .unwrap_or_default();
    if out_buf != 0 && size > 0 {
        let _ = write_text(&text, out_buf, size);
    }
    S_OK
}

// IDWriteRenderingParams
fn params_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_RENDERING_PARAMS])
}
fn params_get_gamma(this: u64) -> f32 { get(this + 8).unwrap_or_default() }
fn params_get_contrast(this: u64) -> f32 { get(this + 12).unwrap_or_default() }
fn params_get_cleartype(this: u64) -> f32 { get(this + 16).unwrap_or_default() }
fn params_get_pixel_geom(this: u64) -> u32 { get(this + 20).unwrap_or_default() }
fn params_get_rendering_mode(this: u64) -> u32 { get(this + 24).unwrap_or_default() }

// IDWriteGdiInterop
fn gdi_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_GDI_INTEROP])
}
fn gdi_create_font_from_logfont(_this: u64, lf: u64, out_font: u64) -> i32 {
    if lf == 0 || !put(out_font, 0u64) { return E_INVALIDARG; }
    let Some(name) = get::<[u16; 32]>(lf + 28) else { return E_INVALIDARG };
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..end]);
    let weight = get::<u32>(lf + 16).unwrap_or(400);
    let style = u32::from(get::<u8>(lf + 20) != Some(0)) * 2;
    let st = state();
    let Some((idx, _)) = st.families.iter().enumerate().min_by_key(|(_, f)| {
        (!f.name.eq_ignore_ascii_case(&name), f.metrics.rank(weight, style))
    }) else { return E_FAIL };
    font_set::output(st.vt_font, idx as u64, out_font)
}
fn gdi_convert_font_to_logfont(_this: u64, font: u64, out_lf: u64, out_sys: u64) -> i32 {
    if out_lf != 0 {
        copy(out_lf, &[0u8; 92]);
        put(out_lf, -16i32);
        put(out_lf + 16, font_get_weight(font));
        put(out_lf + 20, u8::from(font_get_style(font) != 0));
        let idx = obj_tag(font) as usize;
        let name = state().families.get(idx).map_or("Arial", |f| f.name);
        let _ = write_text(name, out_lf + 28, 32);
    }
    if out_sys != 0 { put(out_sys, 1u32); }
    S_OK
}
fn gdi_convert_face_to_logfont(this: u64, face: u64, out_lf: u64) -> i32 {
    gdi_convert_font_to_logfont(this, face, out_lf, 0)
}
fn gdi_create_face_from_hdc(_this: u64, _hdc: u64, out_face: u64) -> i32 {
    if out_face == 0 { return E_INVALIDARG; }
    let vt = state().vt_face;
    put(out_face, alloc_com_obj(vt, 0));
    S_OK
}
}

pub(crate) fn dwrite_create_factory_ptr() -> *const () {
    DWriteCreateFactory as *const ()
}
