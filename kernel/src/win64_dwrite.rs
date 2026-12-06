#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Minimal DirectWrite (`dwrite.dll`) COM implementation backed by the system's
//! real TrueType fonts in `/res/fonts/` (`LiberationSans`, `LiberationSerif`,
//! `LiberationMono`).
//!
//! All COM objects, vtables, and loaded TTF buffers are allocated in the active
//! Win64 process heap so guest pointers stay in the canonical low half.

extern crate alloc;

use alloc::string::String;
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
    0x4E, 0xAD, 0x7E, 0x72, 0x7A, 0xD7, 0x4D, 0x40,
    0xAC, 0x03, 0x08, 0x16, 0xC1, 0x61, 0x4B, 0x5F,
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
    tables: Vec<(u32, u32, u32)>, // (tag_le, offset, length)
}

#[derive(Default)]
struct DWriteState {
    pid: u32,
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
    families: Vec<FontFamilyDef>,
    strings: Vec<String>,
}

static DWRITE: Mutex<DWriteState> = Mutex::new(DWriteState {
    pid: 0,
    vt_factory: 0,
    vt_collection: 0,
    vt_family: 0,
    vt_font: 0,
    vt_face: 0,
    vt_file: 0,
    vt_loader: 0,
    vt_stream: 0,
    vt_strings: 0,
    vt_params: 0,
    vt_gdi: 0,
    families: Vec::new(),
    strings: Vec::new(),
});

/// Clear process-scoped DirectWrite COM vtables and cached font tables between
/// Win64 process runs so guest VA pointers from a previous process are never
/// reused after its address space is torn down.
pub fn reset() {
    let mut st = DWRITE.lock();
    st.pid = 0;
    st.vt_factory = 0;
    st.vt_collection = 0;
    st.vt_family = 0;
    st.vt_font = 0;
    st.vt_face = 0;
    st.vt_file = 0;
    st.vt_loader = 0;
    st.vt_stream = 0;
    st.vt_strings = 0;
    st.vt_params = 0;
    st.vt_gdi = 0;
    st.families.clear();
    st.strings.clear();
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

fn ensure_init_unlocked() {
    let pid = rt::pid();
    {
        let st = DWRITE.lock();
        if st.pid == pid && st.vt_factory != 0 {
            return;
        }
    }
    // Load the 3 distinct TTF files outside the DWRITE mutex.
    const FONT_FILES: &[&str] = &[
        "/res/fonts/LiberationSans-Regular.ttf",
        "/res/fonts/LiberationSerif-Regular.ttf",
        "/res/fonts/LiberationMono-Regular.ttf",
    ];
    let mut loaded: [(u64, usize, u16, Vec<(u32, u32, u32)>); 3] = [
        (0, 0, 512, Vec::new()),
        (0, 0, 512, Vec::new()),
        (0, 0, 512, Vec::new()),
    ];
    for (idx, &ext4_path) in FONT_FILES.iter().enumerate() {
        if let Some(bytes) = crate::win64_runtime::read_ext4_file_opt(ext4_path) {
            if !bytes.is_empty() {
                let (gc, tbls) = parse_sfnt_tables(&bytes);
                let mem = rt::alloc(bytes.len(), false);
                if mem != 0 {
                    copy(mem, &bytes);
                    loaded[idx] = (mem, bytes.len(), gc, tbls);
                }
            }
        }
    }
    let vt_factory = alloc_vtable(&[
        factory_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        factory_get_system_font_collection as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_ok_2 as *const () as u64,
        stub_ok_2 as *const () as u64,
        factory_create_font_file_ref as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        factory_create_font_face as *const () as u64,
        factory_create_rendering_params as *const () as u64,
        factory_create_monitor_rendering_params as *const () as u64,
        factory_create_custom_rendering_params as *const () as u64,
        stub_ok_2 as *const () as u64,
        stub_ok_2 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        factory_get_gdi_interop as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
        stub_notimpl_5 as *const () as u64,
    ]);
    let vt_collection = alloc_vtable(&[
        collection_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
        collection_get_family_count as *const () as u64,
        collection_get_family as *const () as u64,
        collection_find_family_name as *const () as u64,
        collection_get_font_from_face as *const () as u64,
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
    ]);
    let vt_file = alloc_vtable(&[
        file_qi as *const () as u64,
        com_addref as *const () as u64,
        com_release as *const () as u64,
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
        stub_notimpl_5 as *const () as u64,
    ]);
    const SPECS: &[(&str, &str, &str, usize)] = &[
        ("Arial", r"C:\res\fonts\LiberationSans-Regular.ttf", "/res/fonts/LiberationSans-Regular.ttf", 0),
        ("Segoe UI", r"C:\res\fonts\LiberationSans-Regular.ttf", "/res/fonts/LiberationSans-Regular.ttf", 0),
        ("Times New Roman", r"C:\res\fonts\LiberationSerif-Regular.ttf", "/res/fonts/LiberationSerif-Regular.ttf", 1),
        ("Courier New", r"C:\res\fonts\LiberationMono-Regular.ttf", "/res/fonts/LiberationMono-Regular.ttf", 2),
        ("Liberation Sans", r"C:\res\fonts\LiberationSans-Regular.ttf", "/res/fonts/LiberationSans-Regular.ttf", 0),
    ];
    let mut families = Vec::with_capacity(SPECS.len());
    for &(name, win_path, ext4_path, slot) in SPECS {
        let wchars: Vec<u16> = win_path.encode_utf16().chain(core::iter::once(0)).collect();
        let key_bytes = (wchars.len() * 2) as u32;
        let guest_key = rt::alloc(key_bytes as usize, true);
        if guest_key != 0 {
            for (i, &u) in wchars.iter().enumerate() {
                put(guest_key + (i * 2) as u64, u);
            }
        }
        families.push(FontFamilyDef {
            name,
            win_path,
            ext4_path,
            guest_ttf: loaded[slot].0,
            ttf_len: loaded[slot].1,
            guest_key,
            key_bytes,
            glyph_count: loaded[slot].2,
            tables: loaded[slot].3.clone(),
        });
    }
    let mut st = DWRITE.lock();
    if st.pid == pid && st.vt_factory != 0 {
        return;
    }
    *st = DWriteState {
        pid,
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

fn write_font_metrics(out: u64) {
    if out == 0 {
        return;
    }
    // DWRITE_FONT_METRICS (20 bytes)
    put(out, 2048u16);       // designUnitsPerEm
    put(out + 2, 1854u16);   // ascent
    put(out + 4, 434u16);    // descent
    put(out + 6, 67i16);     // lineGap
    put(out + 8, 1409u16);   // capHeight
    put(out + 10, 1082u16);  // xHeight
    put(out + 12, -292i16);  // underlinePosition
    put(out + 14, 150u16);   // underlineThickness
    put(out + 16, 530i16);   // strikethroughPosition
    put(out + 18, 102u16);   // strikethroughThickness
}

fn make_localized_strings(st: &mut DWriteState, text: &str) -> u64 {
    let idx = st.strings.len() as u64;
    st.strings.push(String::from(text));
    alloc_com_obj(st.vt_strings, idx)
}

macro_rules! kwin64_fn {
    ($(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        win64_fn! {
            $(fn $name($($arg: $ty),*) $(-> $ret)? {
                kernel(|_| $body)
            })*
        }
    };
}

kwin64_fn! {
fn com_addref(_this: u64) -> u32 { 2 }
fn com_release(_this: u64) -> u32 { 1 }
fn stub_ok_2(_this: u64, _a: u64) -> i32 { S_OK }
fn stub_notimpl_5(_this: u64, _a: u64, _b: u64, _c: u64, _d: u64) -> i32 { E_NOTIMPL }

// Entrypoint: dwrite.dll!DWriteCreateFactory
fn DWriteCreateFactory(_factory_type: u32, riid: u64, out_factory: u64) -> i32 {
    if out_factory == 0 {
        return E_INVALIDARG;
    }
    ensure_init_unlocked();
    let vt = DWRITE.lock().vt_factory;
    let obj = alloc_com_obj(vt, 0);
    if obj == 0 {
        put(out_factory, 0u64);
        return E_FAIL;
    }
    let hr = check_qi(obj, riid, out_factory, &[IID_IDWRITE_FACTORY]);
    if hr != S_OK {
        put(out_factory, 0u64);
        return hr;
    }
    S_OK
}

// IDWriteFactory
fn factory_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FACTORY])
}
fn factory_get_system_font_collection(_this: u64, out_col: u64, _check_updates: u32) -> i32 {
    if out_col == 0 { return E_INVALIDARG; }
    ensure_init_unlocked();
    let vt = DWRITE.lock().vt_collection;
    put(out_col, alloc_com_obj(vt, 0));
    S_OK
}
fn factory_create_font_file_ref(_this: u64, path: u64, _lwt: u64, out_file: u64) -> i32 {
    if out_file == 0 { return E_INVALIDARG; }
    ensure_init_unlocked();
    let wanted = wide(path).unwrap_or_default();
    let (vt, idx) = {
        let st = DWRITE.lock();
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
    let vt = DWRITE.lock().vt_face;
    put(out_face, alloc_com_obj(vt, idx));
    S_OK
}
fn factory_create_rendering_params(_this: u64, out_params: u64) -> i32 {
    if out_params == 0 { return E_INVALIDARG; }
    let vt = DWRITE.lock().vt_params;
    put(out_params, alloc_com_obj(vt, 0));
    S_OK
}
fn factory_create_monitor_rendering_params(_this: u64, _mon: u64, out_params: u64) -> i32 {
    factory_create_rendering_params(_this, out_params)
}
fn factory_create_custom_rendering_params(
    _this: u64, _g: f32, _c: f32, _ct: f32, _pg: u32, _rm: u32, out_params: u64,
) -> i32 {
    factory_create_rendering_params(_this, out_params)
}
fn factory_get_gdi_interop(_this: u64, out_gdi: u64) -> i32 {
    if out_gdi == 0 { return E_INVALIDARG; }
    let vt = DWRITE.lock().vt_gdi;
    put(out_gdi, alloc_com_obj(vt, 0));
    S_OK
}

// IDWriteFontCollection
fn collection_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_COLLECTION])
}
fn collection_get_family_count(_this: u64) -> u32 {
    DWRITE.lock().families.len() as u32
}
fn collection_get_family(_this: u64, index: u32, out_family: u64) -> i32 {
    if out_family == 0 { return E_INVALIDARG; }
    let (vt, count) = {
        let st = DWRITE.lock();
        (st.vt_family, st.families.len() as u32)
    };
    if index >= count {
        put(out_family, 0u64);
        return E_INVALIDARG;
    }
    put(out_family, alloc_com_obj(vt, u64::from(index)));
    S_OK
}
fn collection_find_family_name(_this: u64, name: u64, out_idx: u64, out_exists: u64) -> i32 {
    let wanted = wide(name).unwrap_or_default();
    let found = {
        let st = DWRITE.lock();
        st.families
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(&wanted))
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
fn collection_get_font_from_face(_this: u64, face: u64, out_font: u64) -> i32 {
    if out_font == 0 { return E_INVALIDARG; }
    let idx = obj_tag(face);
    let vt = DWRITE.lock().vt_font;
    put(out_font, alloc_com_obj(vt, idx));
    S_OK
}

// IDWriteFontFamily (inherits IDWriteFontList)
fn family_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FAMILY, IID_IDWRITE_FONT_LIST])
}
fn family_get_collection(_this: u64, out_col: u64) -> i32 {
    if out_col == 0 { return E_INVALIDARG; }
    let vt = DWRITE.lock().vt_collection;
    put(out_col, alloc_com_obj(vt, 0));
    S_OK
}
fn family_get_font_count(_this: u64) -> u32 { 1 }
fn family_get_font(this: u64, index: u32, out_font: u64) -> i32 {
    if out_font == 0 || index != 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = DWRITE.lock().vt_font;
    put(out_font, alloc_com_obj(vt, idx));
    S_OK
}
fn family_get_family_names(this: u64, out_names: u64) -> i32 {
    if out_names == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this) as usize;
    let obj = {
        let mut st = DWRITE.lock();
        let name = st.families.get(idx).map_or("Arial", |f| f.name);
        make_localized_strings(&mut st, name)
    };
    put(out_names, obj);
    S_OK
}
fn family_get_first_matching_font(
    this: u64, _weight: u32, _stretch: u32, _style: u32, out_font: u64,
) -> i32 {
    family_get_font(this, 0, out_font)
}
fn family_get_matching_fonts(
    this: u64, _weight: u32, _stretch: u32, _style: u32, out_list: u64,
) -> i32 {
    if out_list == 0 { return E_INVALIDARG; }
    put(out_list, this);
    S_OK
}

// IDWriteFont
fn font_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT])
}
fn font_get_family(this: u64, out_family: u64) -> i32 {
    if out_family == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = DWRITE.lock().vt_family;
    put(out_family, alloc_com_obj(vt, idx));
    S_OK
}
fn font_get_weight(_this: u64) -> u32 { 400 }
fn font_get_stretch(_this: u64) -> u32 { 5 }
fn font_get_style(_this: u64) -> u32 { 0 }
fn font_is_symbol(_this: u64) -> i32 { 0 }
fn font_get_face_names(_this: u64, out_names: u64) -> i32 {
    if out_names == 0 { return E_INVALIDARG; }
    let obj = {
        let mut st = DWRITE.lock();
        make_localized_strings(&mut st, "Regular")
    };
    put(out_names, obj);
    S_OK
}
fn font_get_info_strings(this: u64, id: u32, out_strings: u64, out_exists: u64) -> i32 {
    let idx = obj_tag(this) as usize;
    let obj = {
        let mut st = DWRITE.lock();
        let fam = st.families.get(idx).map_or("Arial", |f| f.name);
        let text = match id {
            1 | 4 | 6 => fam, // FULL_NAME / WIN32_FAMILY_NAMES / POSTSCRIPT_NAME
            _ => "Regular",
        };
        make_localized_strings(&mut st, text)
    };
    if out_strings != 0 { put(out_strings, obj); }
    if out_exists != 0 { put(out_exists, 1u32); }
    S_OK
}
fn font_get_simulations(_this: u64) -> u32 { 0 }
fn font_get_metrics(_this: u64, out_metrics: u64) { write_font_metrics(out_metrics); }
fn font_has_character(_this: u64, _cp: u32, out_exists: u64) -> i32 {
    if out_exists != 0 { put(out_exists, 1u32); }
    S_OK
}
fn font_create_font_face(this: u64, out_face: u64) -> i32 {
    if out_face == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = DWRITE.lock().vt_face;
    put(out_face, alloc_com_obj(vt, idx));
    S_OK
}

// IDWriteFontFace
fn face_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FACE])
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
    let vt = DWRITE.lock().vt_file;
    put(out_files, alloc_com_obj(vt, idx));
    S_OK
}
fn face_get_index(_this: u64) -> u32 { 0 }
fn face_get_simulations(_this: u64) -> u32 { 0 }
fn face_is_symbol(_this: u64) -> i32 { 0 }
fn face_get_metrics(_this: u64, out_metrics: u64) { write_font_metrics(out_metrics); }
fn face_get_glyph_count(this: u64) -> u16 {
    let idx = obj_tag(this) as usize;
    DWRITE.lock().families.get(idx).map_or(512, |f| f.glyph_count)
}
fn face_get_design_glyph_metrics(_this: u64, _glyphs: u64, count: u32, out: u64, _sideways: u32) -> i32 {
    if out != 0 {
        for i in 0..u64::from(count.min(4096)) {
            let p = out + i * 28;
            put(p, 0i32);       // leftSideBearing
            put(p + 4, 1024u32);// advanceWidth
            put(p + 8, 0i32);   // rightSideBearing
            put(p + 12, 0i32);  // topSideBearing
            put(p + 16, 2048u32);// advanceHeight
            put(p + 20, 0i32);  // bottomSideBearing
            put(p + 24, 1854i32);// verticalOriginY
        }
    }
    S_OK
}
fn face_get_glyph_indices(_this: u64, cps: u64, count: u32, out_glyphs: u64) -> i32 {
    if cps != 0 && out_glyphs != 0 {
        for i in 0..u64::from(count.min(4096)) {
            let cp = get::<u32>(cps + i * 4).unwrap_or(32);
            let gid = if cp >= 32 && cp < 127 { (cp - 29) as u16 } else { 3u16 };
            put(out_glyphs + i * 2, gid);
        }
    }
    S_OK
}
fn face_try_get_font_table(
    this: u64, tag: u32, out_data: u64, out_size: u64, out_ctx: u64, out_exists: u64,
) -> i32 {
    let idx = obj_tag(this) as usize;
    let found = {
        let st = DWRITE.lock();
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
    if out_mode != 0 { put(out_mode, 4u32); } // DWRITE_RENDERING_MODE_NATURAL
    S_OK
}
fn face_get_gdi_compatible_metrics(
    _this: u64, _em: f32, _ppd: f32, _xf: u64, out_metrics: u64,
) -> i32 {
    write_font_metrics(out_metrics);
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
    check_qi(this, riid, ppv, &[IID_IDWRITE_FONT_FILE])
}
fn file_get_ref_key(this: u64, out_key: u64, out_size: u64) -> i32 {
    let idx = obj_tag(this) as usize;
    let (ptr, bytes) = {
        let st = DWRITE.lock();
        st.families.get(idx).map_or((0, 0), |f| (f.guest_key, f.key_bytes))
    };
    if out_key != 0 { put(out_key, ptr); }
    if out_size != 0 { put(out_size, bytes); }
    S_OK
}
fn file_get_loader(this: u64, out_loader: u64) -> i32 {
    if out_loader == 0 { return E_INVALIDARG; }
    let idx = obj_tag(this);
    let vt = DWRITE.lock().vt_loader;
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
        let st = DWRITE.lock();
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
        String::from(DWRITE.lock().families.get(idx).map_or(r"C:\res\fonts\LiberationSans-Regular.ttf", |f| f.win_path))
    });
    put(out_len, path.encode_utf16().count() as u32);
    S_OK
}
fn loader_get_file_path(this: u64, key: u64, _key_size: u32, out_buf: u64, buf_len: u32) -> i32 {
    if out_buf == 0 || buf_len == 0 { return E_INVALIDARG; }
    let path = wide(key).unwrap_or_else(|| {
        let idx = obj_tag(this) as usize;
        String::from(DWRITE.lock().families.get(idx).map_or(r"C:\res\fonts\LiberationSans-Regular.ttf", |f| f.win_path))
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
        let st = DWRITE.lock();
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
    let len = DWRITE.lock().families.get(idx).map_or(0, |f| f.ttf_len as u64);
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
    let len = DWRITE
        .lock()
        .strings
        .get(tag)
        .map_or(0, |s| s.encode_utf16().count() as u32);
    if out_len != 0 { put(out_len, len); }
    S_OK
}
fn strings_get_string(this: u64, _idx: u32, out_buf: u64, size: u32) -> i32 {
    let tag = obj_tag(this) as usize;
    let text = DWRITE
        .lock()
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
fn params_get_gamma(_this: u64) -> f32 { 1.8 }
fn params_get_contrast(_this: u64) -> f32 { 0.5 }
fn params_get_cleartype(_this: u64) -> f32 { 0.5 }
fn params_get_pixel_geom(_this: u64) -> u32 { 1 }
fn params_get_rendering_mode(_this: u64) -> u32 { 4 }

// IDWriteGdiInterop
fn gdi_qi(this: u64, riid: u64, ppv: u64) -> i32 {
    check_qi(this, riid, ppv, &[IID_IDWRITE_GDI_INTEROP])
}
fn gdi_create_font_from_logfont(_this: u64, _lf: u64, out_font: u64) -> i32 {
    if out_font == 0 { return E_INVALIDARG; }
    let vt = DWRITE.lock().vt_font;
    put(out_font, alloc_com_obj(vt, 0));
    S_OK
}
fn gdi_convert_font_to_logfont(_this: u64, font: u64, out_lf: u64, out_sys: u64) -> i32 {
    if out_lf != 0 {
        copy(out_lf, &[0u8; 92]);
        put(out_lf, -16i32);
        put(out_lf + 16, 400i32);
        let idx = obj_tag(font) as usize;
        let name = DWRITE.lock().families.get(idx).map_or("Arial", |f| f.name);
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
    let vt = DWRITE.lock().vt_face;
    put(out_face, alloc_com_obj(vt, 0));
    S_OK
}
}

pub(crate) fn dwrite_create_factory_ptr() -> *const () {
    DWriteCreateFactory as *const ()
}
