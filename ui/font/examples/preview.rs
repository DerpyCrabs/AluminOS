//! Native host preview of the actual production raster output, not guest evidence.
use aluminos_font::Font;
use aluminos_scene::Color;
use std::io::Write;
fn main() {
    let font = Font::embedded().unwrap();
    let line = font
        .draw_line(
            "你好，中国！ café  我是中国人  谢谢",
            24,
            Color::rgba(240, 240, 245, 255),
            640,
        )
        .unwrap();
    let mut file = std::fs::File::create("evidence/system-cjk.ppm").unwrap();
    write!(
        file,
        "P6\n{} {}\n255\n",
        line.frame.width(),
        line.frame.height()
    )
    .unwrap();
    for p in line.frame.bytes().chunks_exact(4) {
        let mut rgb = [0; 3];
        for c in 0..3 {
            rgb[c] = (u32::from(p[c]) + (24 * (255 - u32::from(p[3])) + 127) / 255) as u8;
        }
        file.write_all(&rgb).unwrap();
    }
}
