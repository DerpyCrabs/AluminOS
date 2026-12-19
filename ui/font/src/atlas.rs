//! Coverage and integer metrics for common system font sizes.
const INDEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/glyph-index"));
const MASKS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/glyph-masks"));

pub struct Coverage {
    pub id: u16,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub advance: i32,
    pub ascent: i32,
    pub descent: i32,
    pub pixels: &'static [u8],
}

pub fn lookup(ch: char, size: u16) -> Option<Coverage> {
    if ch as u32 > 0xffff {
        return None;
    }
    let key = u32::from(size) << 16 | ch as u32;
    let (rows, _) = INDEX.as_chunks::<17>();
    let row = &rows[rows
        .binary_search_by_key(&key, |r| u32::from_le_bytes(r[..4].try_into().unwrap()))
        .ok()?];
    let start = u32::from_le_bytes(row[4..8].try_into().ok()?) as usize;
    let width = i32::from(row[12]);
    let height = i32::from(row[13]);
    Some(Coverage {
        id: u16::from_le_bytes([row[8], row[9]]),
        left: i32::from(row[10] as i8),
        top: i32::from(row[11] as i8),
        width,
        height,
        advance: i32::from(row[14]),
        ascent: i32::from(row[15]),
        descent: i32::from(row[16]),
        pixels: &MASKS[start..start + (width * height) as usize],
    })
}

#[test]
fn same_ink_and_spacing_as_embedded_font() {
    let f = super::Font::embedded().unwrap();
    for size in 10..=24 {
        for ch in ['A', ' ', 'Ж', '—', 'm', 'é'] {
            let g = lookup(ch, size).unwrap();
            assert_eq!(g.id, f.glyph_index(ch));
            let ink = f.glyph_metrics(g.id, size.into()).unwrap();
            assert_eq!(
                (g.left, g.top, g.width, g.height),
                (ink.left, ink.top, ink.width as i32, ink.height as i32)
            );
            assert_eq!(g.advance, f.spacing(ch, size).unwrap().iter().sum::<i32>());
            assert_eq!(
                g.pixels,
                f.glyph_coverage(g.id, size.into(), false).unwrap()
            );
        }
    }
    assert!(lookup('界', 16).is_none());
}
