use aluminos_font::{Error, Font};
use aluminos_scene::Color;

#[test]
fn real_unicode_coverage_freezes_and_geometry_uses_utf8_boundaries() {
    let font = Font::embedded().unwrap();
    assert_ne!(font.glyph_index('Ж'), 0);
    assert_ne!(font.glyph_index('Ж'), font.glyph_index('A'));
    assert_eq!(font.glyph_index(char::MAX), 0);
    let line = font
        .draw_line("Aé g", 20, Color::rgba(80, 160, 240, 128), 180)
        .unwrap();
    let m = &line.metrics;
    assert_eq!(m.caret_x(0), Some(1));
    assert!(m.caret_x(1).unwrap() > 1);
    assert!(m.caret_x(3).unwrap() > m.caret_x(1).unwrap());
    assert_eq!(m.caret_x(2), None); // middle of é
    assert_eq!(m.caret_x(6), None);
    let selected = m.range_rect(1..3).unwrap();
    assert_eq!(selected.x, m.caret_x(1).unwrap());
    assert_eq!(selected.width, (m.caret_x(3).unwrap() - selected.x) as u32);
    assert!(m.range_rect(3..1).is_none());
    assert!(m.range_rect(2..3).is_none());
    assert_eq!(m.range_rect(1..1).unwrap().width, 0);
    let underline = m.underline_rect(1..3).unwrap();
    assert_eq!(underline.width, selected.width);
    assert_eq!(underline.height, 1);
    assert!(underline.y >= m.baseline);
    assert!(
        line.frame
            .bytes()
            .chunks_exact(4)
            .any(|p| p[3] > 0 && p[3] < 128)
    );
    assert!(line.frame.bytes().chunks_exact(4).any(|p| p[3] == 128));
    assert!(
        line.frame
            .bytes()
            .chunks_exact(4)
            .all(|p| p[0] <= p[1] && p[1] <= p[2] && p[2] <= p[3])
    );
    let image = line.frame.freeze().unwrap();
    assert_eq!(image.width(), 180);
    let plain = font
        .draw_line("e", 20, Color::rgba(255, 255, 255, 255), 40)
        .unwrap();
    let accented = font
        .draw_line("é", 20, Color::rgba(255, 255, 255, 255), 40)
        .unwrap();
    assert_ne!(plain.frame.bytes(), accented.frame.bytes());
    assert!(accented.frame.bytes().iter().any(|&b| b != 0));
}

#[test]
fn clipping_is_a_pixel_exact_crop_and_empty_space_is_transparent() {
    let font = Font::embedded().unwrap();
    let color = Color::rgba(255, 255, 255, 255);
    let full = font.draw_line("jéW", 24, color, 120).unwrap();
    let clipped = font.draw_line("jéW", 24, color, 11).unwrap();
    for (wide, narrow) in full
        .frame
        .bytes()
        .chunks_exact(full.frame.stride())
        .zip(clipped.frame.bytes().chunks_exact(clipped.frame.stride()))
    {
        assert_eq!(&wide[..44], narrow);
    }
    assert_eq!(full.metrics.caret_x(4), clipped.metrics.caret_x(4));
    for text in ["", "   "] {
        let blank = font.draw_line(text, 20, color, 80).unwrap();
        assert!(blank.frame.bytes().iter().all(|&b| b == 0));
    }
    assert!(
        font.draw_line("Hi", 20, Color::rgba(255, 10, 20, 0), 80)
            .unwrap()
            .frame
            .bytes()
            .iter()
            .all(|&b| b == 0)
    );
}

#[test]
fn bounds_controls_and_invalid_fonts_are_rejected() {
    assert!(matches!(
        Font::parse(b"not a font"),
        Err(Error::InvalidFont)
    ));
    let font = Font::embedded().unwrap();
    let color = Color::rgba(255, 255, 255, 255);
    for (text, size, width) in [
        ("x", 0, 20),
        ("x", 20, 0),
        ("a\nb", 20, 20),
        ("\t", 20, 20),
    ] {
        assert!(font.draw_line(text, size, color, width).is_err());
    }
    assert!(matches!(
        font.draw_line("\u{10ffff}", 20, color, 80),
        Err(Error::MissingGlyph)
    ));
}

#[test]
fn text_fonts_and_rasters_are_limited_by_storage_and_coordinates() {
    let font=Font::embedded().unwrap();let color=Color::rgba(255,255,255,255);
    let text="x".repeat(8193);
    let line=font.draw_line(&text,20,color,8193).unwrap();
    assert_eq!(line.frame.width(),8193);
    assert_eq!(line.metrics.caret_x(text.len()),Some(line.metrics.boundaries().last().unwrap().x));
    for size in [1,49,256] {assert!(font.draw_line("x",size,color,300).is_ok());}
    let mut bytes=aluminos_font::EMBEDDED_FONT.to_vec();bytes.resize(2*1024*1024,0);
    assert!(Font::parse(&bytes).is_ok());
}

#[test]
fn chinese_fallback_matches_real_source_bits_and_utf8_geometry() {
    let font = Font::embedded().unwrap();
    let line = font
        .draw_line("你好", 16, Color::rgba(80, 160, 240, 128), 40)
        .unwrap();
    // Exact unmodified rows from the pinned upstream .hex, independent of the
    // generated packed table and production lookup/scaling code.
    let rows = [
        [
            0x0880u16, 0x0880, 0x0880, 0x11fe, 0x1102, 0x3204, 0x3420, 0x5020, 0x9128, 0x1124,
            0x1224, 0x1222, 0x1422, 0x1020, 0x10a0, 0x1040,
        ],
        [
            0x1000u16, 0x10fc, 0x1004, 0x1008, 0xfc10, 0x2420, 0x2420, 0x25fe, 0x2420, 0x4820,
            0x2820, 0x1020, 0x2820, 0x4420, 0x84a0, 0x0040,
        ],
    ];
    assert_eq!(line.metrics.caret_x(0), Some(1));
    assert_eq!(line.metrics.caret_x(3), Some(17));
    assert_eq!(line.metrics.caret_x(6), Some(33));
    assert_eq!(line.metrics.caret_x(1), None);
    let top = line.metrics.baseline - 16;
    for (glyph, rows) in rows.iter().enumerate() {
        for (y, row) in rows.iter().enumerate() {
            for x in 0..16 {
                let offset = (top as usize + y) * line.frame.stride() + (1 + glyph * 16 + x) * 4;
                let expected = if row & (0x8000 >> x) != 0 {
                    [40, 80, 120, 128]
                } else {
                    [0, 0, 0, 0]
                };
                assert_eq!(&line.frame.bytes()[offset..offset + 4], &expected);
            }
        }
    }
    line.frame.freeze().unwrap();
}

#[test]
fn fallback_scaling_clipping_and_primary_font_selection() {
    let font = Font::embedded().unwrap();
    let plain = Font::parse(aluminos_font::EMBEDDED_FONT).unwrap();
    let color = Color::rgba(240, 240, 240, 255);
    assert!(matches!(
        plain.draw_line("你", 16, color, 40),
        Err(Error::MissingGlyph)
    ));
    assert_eq!(
        font.draw_line("café", 24, color, 120)
            .unwrap()
            .frame
            .bytes(),
        plain
            .draw_line("café", 24, color, 120)
            .unwrap()
            .frame
            .bytes()
    );
    for size in [8, 16, 24, 32, 48] {
        let full = font.draw_line("你好中国謝謝", size, color, 400).unwrap();
        let clip = font.draw_line("你好中国謝謝", size, color, 17).unwrap();
        assert_eq!(full.metrics.caret_x(6), Some(1 + 2 * i32::from(size)));
        for (wide, narrow) in full
            .frame
            .bytes()
            .chunks_exact(full.frame.stride())
            .zip(clip.frame.bytes().chunks_exact(clip.frame.stride()))
        {
            assert_eq!(&wide[..68], narrow);
        }
        full.frame.freeze().unwrap();
    }
    // No substitution of unsupported planes with a synthetic tofu/codepoint box.
    assert!(matches!(
        font.draw_line("\u{20000}", 24, color, 40),
        Err(Error::MissingGlyph)
    ));
    assert!(
        font.draw_line("你好，中国！ café", 24, color, 300)
            .unwrap()
            .frame
            .bytes()
            .iter()
            .any(|b| *b != 0)
    );
}


#[test]
fn glyph_spacing_matches_single_character_raster_advance() {
    let font = Font::embedded().unwrap();
    for ch in ['A', ' ', 'é', 'Я', '中'] {
        let abc = font.spacing(ch, 17).unwrap();
        let text = ch.to_string();
        let line = font.draw_line(&text, 17, Color::rgba(255,255,255,255), 40).unwrap();
        let advance = line.metrics.caret_x(text.len()).unwrap() - line.metrics.caret_x(0).unwrap();
        assert_eq!(abc.into_iter().sum::<i32>(), advance);
    }
    assert_eq!(font.spacing('A', 0), Err(Error::InvalidSize));
}

#[test]
fn indexed_glyphs_use_baseline_coordinates_and_bounded_coverage() {
    let font = Font::embedded().unwrap();
    let glyph = font.glyph_index('g');
    let m = font.glyph_metrics(glyph, 24.0).unwrap();
    assert!(m.top < 0 && m.top + m.height as i32 > 0);
    for lcd in [false, true] {
        let pixels = font.glyph_coverage(glyph, 24.0, lcd).unwrap();
        assert_eq!(pixels.len(), m.width * m.height * if lcd { 3 } else { 1 });
        assert!(pixels.iter().any(|&v| v > 0 && v < 255));
    }
    let space = font.glyph_index(' ');
    assert!(font.glyph_metrics(space, 18.0).unwrap().advance > 0.0);
    assert!(font.glyph_coverage(space, 18.0, false).unwrap().is_empty());
    assert_eq!(font.glyph_metrics(u16::MAX, 18.0), Err(Error::MissingGlyph));
    assert_eq!(font.glyph_metrics(glyph, f32::NAN), Err(Error::InvalidSize));
    assert_eq!(font.glyph_coverage(glyph, 8000.0, true), Err(Error::LimitExceeded));
}
