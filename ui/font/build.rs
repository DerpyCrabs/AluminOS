use std::{env, fs, path::PathBuf};

fn main() {
    let source = "../../resources/fonts/DejaVuSans.ttf";
    println!("cargo:rerun-if-changed={source}");
    let font = fontdue::Font::from_bytes(fs::read(source).unwrap(), Default::default()).unwrap();
    let mut index = Vec::new();
    let mut masks = Vec::new();
    for size in 10..=24 {
        let px = size as f32;
        let line = font.horizontal_line_metrics(px).unwrap();
        for code in (32..=255).chain(0x400..=0x4ff).chain(0x2000..=0x206f) {
            let ch = char::from_u32(code).unwrap();
            let id = font.lookup_glyph_index(ch);
            if id == 0 || ch.is_control() {
                continue;
            }
            let (m, pixels) = font.rasterize_indexed(id, px);
            index.extend(((size << 16) | code).to_le_bytes());
            index.extend(u32::try_from(masks.len()).unwrap().to_le_bytes());
            index.extend(id.to_le_bytes());
            index.extend([
                i8::try_from(m.xmin).unwrap() as u8,
                i8::try_from(-m.ymin - m.height as i32).unwrap() as u8,
                u8::try_from(m.width).unwrap(),
                u8::try_from(m.height).unwrap(),
                (m.advance_width + 0.5) as u8,
                line.ascent.ceil() as u8,
                (-line.descent).ceil() as u8,
            ]);
            masks.extend(pixels);
        }
    }
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(dir.join("glyph-index"), index).unwrap();
    fs::write(dir.join("glyph-masks"), masks).unwrap();
}
