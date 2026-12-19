#![forbid(unsafe_code)]
//! Register packaged fonts and marshal design metrics for guest faces.
use super::*;

pub(super) fn shape(m: aluminos_font::GlyphMetrics) -> dw::Shape {
    dw::Shape {
        left: m.left,
        top: m.top,
        width: m.width as u32,
        height: m.height as u32,
        advance: m.advance,
    }
}

fn load(resource: &str, path: &str, names: &[&str]) -> Option<Arc<aluminos_font::Font>> {
    let bytes = crate::win64_runtime::read_ext4_file_opt(resource)?;
    let mut info = dw::FontInfo::default();
    if dw::read_font(&bytes, &mut info) != S_OK {
        return None;
    }
    let font = aluminos_font::Font::parse(&bytes).ok()?;
    // The catalog takes the parser's sorted cmap and outline bounds at one em.
    let glyphs: Vec<_> = (0..info.glyph_count)
        .map(|id| font.glyph_metrics(id as u16, f32::from(info.words[0])).map(shape))
        .collect::<Result<_, _>>()
        .ok()?;
    let map: Vec<_> = (0..=char::MAX as u32)
        .filter_map(|code| {
            let glyph = font.glyph_index(char::from_u32(code)?);
            (glyph != 0).then_some(dw::Mapping { code, glyph })
        })
        .collect();
    let mut path = utf16(path);
    path.push(0);
    let guest = rt::alloc(bytes.len(), false);
    if guest == 0 {
        return None;
    }
    let key = rt::alloc(path.len() * 2, false);
    if key == 0 {
        rt::free(guest);
        return None;
    }
    copy(guest, &bytes);
    copy(key, &path);
    path.pop();
    let pid = rt::pid();
    let file = dw::add_file(pid, &bytes, guest, key, &path, &utf16(resource), &map, &glyphs);
    if file.status != S_OK {
        rt::free(guest);
        rt::free(key);
        return None;
    }
    for name in names {
        dw::add_alias(pid, file.count, &utf16(name));
    }
    Some(Arc::new(font))
}

pub(super) fn load_fonts() -> Vec<Arc<aluminos_font::Font>> {
    let mut fonts = Vec::new();
    macro_rules! load {
        ($family:literal, $style:literal, $names:expr) => {
            fonts.extend(load(
                concat!("/res/fonts/Liberation", $family, "-", $style, ".ttf"),
                concat!(r"C:\res\fonts\Liberation", $family, "-", $style, ".ttf"),
                $names,
            ))
        };
    }
    macro_rules! load_style {
        ($style:literal) => {
            load!("Sans", $style, &["Arial", "Segoe UI", "Liberation Sans"]);
            load!("Serif", $style, &["Times New Roman", "Liberation Serif"]);
            load!("Mono", $style, &["Courier New", "Liberation Mono"]);
        };
    }
    load_style!("Regular");
    load_style!("Bold");
    load_style!("Italic");
    load_style!("BoldItalic");
    fonts
}

pub(super) fn face_metrics(this: u64) -> Option<dw::FontInfo> {
    let mut info = dw::FontInfo::default();
    let result = dw::font_info(rt::pid(), obj_tag(this) as usize, &mut info);
    (result.status == S_OK).then_some(info)
}

pub(super) fn write_font_metrics(this: u64, out: u64) {
    if let Some(m) = face_metrics(this) {
        copy(out, &m.words[..10]);
    }
}

pub(super) fn design(face: u64, glyphs: u64, count: u32, out: u64) -> i32 {
    if count > 65536 || (count != 0 && out == 0) || get::<u64>(face) != Some(tables().vt_face) {
        return E_INVALIDARG;
    }
    let Some(ids) = read_array(glyphs, count) else { return E_INVALIDARG };
    let mut values = vec![dw::Design::default(); ids.len()];
    let hr = dw::design_metrics(rt::pid(), obj_tag(face) as usize, &ids, &mut values);
    if hr == S_OK && !values.is_empty() {
        copy(out, &values);
    }
    hr
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metrics_follow_tables() {
        let mut bytes = [0u8; 240];
        bytes[4..6].copy_from_slice(&4u16.to_be_bytes());
        for (i, (tag, offset, len)) in
            [(b"head", 0u32, 44u32), (b"hhea", 44, 10), (b"post", 54, 12), (b"OS/2", 66, 90)]
                .into_iter()
                .enumerate()
        {
            let at = 12 + 16 * i;
            bytes[at..at + 4].copy_from_slice(tag);
            bytes[at + 8..at + 12].copy_from_slice(&(80 + offset).to_be_bytes());
            bytes[at + 12..at + 16].copy_from_slice(&len.to_be_bytes());
        }
        for (i, n) in [
            (18, 1000i16),
            (48, 810),
            (50, -220),
            (70, 700),
            (128, 1),
            (140, 800),
            (142, 200),
            (152, 450),
            (154, 660),
        ] {
            bytes[80 + i..82 + i].copy_from_slice(&n.to_be_bytes());
        }
        let mut m = dw::FontInfo::default();
        assert_eq!(dw::read_font(&bytes, &mut m), S_OK);
        assert_eq!(&m.words[..6], &[1000, 800, 200, 30, 660, 450]);
        assert_eq!((m.weight, m.style), (700, 2));
        assert_eq!(dw::read_font(&bytes[..100], &mut m), dw::FILE_FORMAT);
    }
}
