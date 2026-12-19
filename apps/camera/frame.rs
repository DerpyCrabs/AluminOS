// SPDX-License-Identifier: MIT
extern crate alloc;
use alloc::vec::Vec;

pub fn render(yuy2: &[u8], width: u16, height: u16, w: u32, h: u32) -> Option<Vec<u8>> {
    let (width, height) = (usize::from(width), usize::from(height));
    let (w, h) = (w as usize, h as usize);
    if width == 0 || height == 0 || width % 2 != 0 || yuy2.len() != width * height * 2 {
        return None;
    }
    let stride = w.checked_mul(4)?;
    let len = stride.checked_mul(h)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).ok()?;
    pixels.resize(len, 0);
    let dw = w.min(h * width / height);
    let dh = h.min(w * height / width);
    for y in 0..dh {
        let row = y * height / dh * width;
        let offset = (y + (h - dh) / 2) * stride + (w - dw) / 2 * 4;
        for x in 0..dw {
            let src = (row + x * width / dw) * 2;
            let pair = src & !3;
            // BT.709 limited range, with chroma shared by each pair.
            let luma = 298 * (i32::from(yuy2[src]) - 16);
            let u = i32::from(yuy2[pair + 1]) - 128;
            let v = i32::from(yuy2[pair + 3]) - 128;
            let channel = |delta: i32| ((luma + delta + 128) >> 8).clamp(0, 255) as u8;
            let i = offset + x * 4;
            pixels[i..i + 4].copy_from_slice(&[
                channel(541 * u),
                channel(-55 * u - 136 * v),
                channel(459 * v),
                255,
            ]);
        }
    }
    Some(pixels)
}

#[test]
fn yuy2_pairs_are_centered_and_truncated_frames_fail() {
    let frame = [16, 128, 235, 128];
    let pixels = render(&frame, 2, 1, 2, 3).unwrap();
    assert_eq!(&pixels[..8], &[0; 8]);
    assert_eq!(&pixels[8..16], &[0, 0, 0, 255, 255, 255, 255, 255]);
    assert_eq!(&pixels[16..], &[0; 8]);
    assert!(render(&frame[..3], 2, 1, 2, 1).is_none());
    assert!(render(&frame, 1, 2, 2, 1).is_none());
}
