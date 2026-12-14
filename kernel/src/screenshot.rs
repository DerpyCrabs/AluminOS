//! AS88 lossless 24-bit RGB888+RLE scanout encoding shared by hardware and software desktops.
extern crate alloc;
use alloc::vec::Vec;

const MAX_PIXELS: usize = 16_777_216;

pub(crate) fn encode(
    width: u32,
    height: u32,
    stride: usize,
    rgba: bool,
    bytes: &[u8],
    region: Option<[u16; 4]>,
) -> Option<Vec<u8>> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    if w == 0 || h == 0 || stride < w.checked_mul(4)? || bytes.len() < stride.checked_mul(h)? {
        return None;
    }
    let (x, y, out_w, out_h) = if let Some([x, y, rw, rh]) = region {
        let [x, y, rw, rh] = [x, y, rw, rh].map(usize::from);
        if rw == 0 || rh == 0 || x + rw > w || y + rh > h || rw.checked_mul(rh)? > MAX_PIXELS {
            return Some(b"invalid screenshot region".to_vec());
        }
        (x, y, rw, rh)
    } else {
        if w.checked_mul(h)? > MAX_PIXELS {
            return Some(b"invalid screenshot region".to_vec());
        }
        (0, 0, w, h)
    };
    let pixels = out_w.checked_mul(out_h)?;
    let mut row_buf = Vec::new();
    row_buf.try_reserve_exact(out_w).ok()?;
    let mut out = Vec::new();
    out.try_reserve(20usize.checked_add((pixels / 4).min(2 * 1024 * 1024))?)
        .ok()?;
    out.extend_from_slice(b"AS88");
    out.extend_from_slice(&(out_w as u32).to_be_bytes());
    out.extend_from_slice(&(out_h as u32).to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    let flush_literals = |lits: &[[u8; 3]], dst: &mut Vec<u8>| -> Option<()> {
        for chunk in lits.chunks(128) {
            dst.try_reserve(1 + chunk.len() * 3).ok()?;
            dst.push((chunk.len() - 1) as u8);
            for px in chunk {
                dst.extend_from_slice(px);
            }
        }
        Some(())
    };
    let mut literals = Vec::new();
    literals.try_reserve_exact(128).ok()?;
    for oy in 0..out_h {
        let row = (y + oy) * stride + x * 4;
        row_buf.clear();
        for ox in 0..out_w {
            let off = row + ox * 4;
            let r = bytes[off + if rgba { 0 } else { 2 }];
            let g = bytes[off + 1];
            let b = bytes[off + if rgba { 2 } else { 0 }];
            row_buf.push([r, g, b]);
        }
        let mut i = 0usize;
        while i < out_w {
            let px = row_buf[i];
            let mut run = 1usize;
            while i + run < out_w && run < 129 && row_buf[i + run] == px {
                run += 1;
            }
            if run >= 3 {
                if !literals.is_empty() {
                    flush_literals(&literals, &mut out)?;
                    literals.clear();
                }
                out.try_reserve(4).ok()?;
                out.push(0x80 | ((run - 2) as u8));
                out.extend_from_slice(&px);
                i += run;
            } else {
                literals.push(px);
                if literals.len() == 128 {
                    flush_literals(&literals, &mut out)?;
                    literals.clear();
                }
                i += 1;
            }
        }
    }
    if !literals.is_empty() {
        flush_literals(&literals, &mut out)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_rgba_and_packed_bgra_encode_exact_rgb888_pixels() {
        let rgba = [28, 28, 31, 255, 1, 2, 3, 4, 0, 0, 255, 255, 5, 6, 7, 8];
        let bgra = [31, 28, 28, 255, 255, 0, 0, 255];
        let encoded = encode(1, 2, 8, true, &rgba, None).unwrap();
        assert_eq!(encoded, encode(1, 2, 4, false, &bgra, None).unwrap());
        assert_eq!(&encoded[..4], b"AS88");
        assert_eq!(&encoded[20..], &[1, 28, 28, 31, 0, 0, 255]);
        assert!(encode(1, 2, 3, true, &rgba, None).is_none());
        assert!(encode(1, 2, 8, true, &rgba[..10], None).is_none());
    }

    #[test]
    fn full_screen_and_region_keep_native_1to1_resolution_on_high_dpi_rows() {
        let stride = 2880 * 4 + 8;
        let mut frame = alloc::vec![0; stride * 3];
        let offset = stride * 2 + 2879 * 4;
        frame[offset..offset + 4].copy_from_slice(&[31, 28, 28, 255]);
        let full = encode(2880, 3, stride, false, &frame, None).unwrap();
        assert_eq!(&full[..4], b"AS88");
        assert_eq!(&full[4..12], &[0, 0, 11, 64, 0, 0, 0, 3]);
        let capture = |r| encode(2880, 3, stride, false, &frame, Some(r)).unwrap();
        let data = capture([2879, 2, 1, 1]);
        assert_eq!(&data[4..12], &[0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(&data[20..], &[0, 28, 28, 31]);
        assert!(!capture([2879, 2, 2, 1]).starts_with(b"AS88"));
        assert!(!capture([0, 0, 0, 0]).starts_with(b"AS88"));
    }
}
