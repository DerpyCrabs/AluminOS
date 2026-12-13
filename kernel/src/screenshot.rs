//! AS56 scanout encoding shared by hardware and software desktops.
extern crate alloc;
use alloc::vec::Vec;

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
    let (x, y, w, h, step) = if let Some([x, y, rw, rh]) = region {
        let [x, y, rw, rh] = [x, y, rw, rh].map(usize::from);
        if rw == 0 || rh == 0 || x + rw > w || y + rh > h || rw * rh > 4_194_304 {
            return Some(b"invalid screenshot region".to_vec());
        }
        (x, y, rw, rh, 1)
    } else {
        let step = if w > 1920 {
            3usize
        } else if w > 1280 {
            2usize
        } else {
            1usize
        };
        (0, 0, w, h, step)
    };
    let out_w = w.div_ceil(step);
    let out_h = h.div_ceil(step);
    let pixels = out_w.checked_mul(out_h)?;
    let mut row_buf = Vec::new();
    row_buf.try_reserve_exact(out_w).ok()?;
    let mut out = Vec::new();
    out.try_reserve(20usize.checked_add(pixels / 2)?).ok()?;
    out.extend_from_slice(b"AS56");
    out.extend_from_slice(&(out_w as u32).to_be_bytes());
    out.extend_from_slice(&(out_h as u32).to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    let flush_literals = |lits: &[u16], dst: &mut Vec<u8>| -> Option<()> {
        for chunk in lits.chunks(128) {
            dst.try_reserve(1 + chunk.len() * 2).ok()?;
            dst.push((chunk.len() - 1) as u8);
            for &px in chunk {
                dst.extend_from_slice(&px.to_le_bytes());
            }
        }
        Some(())
    };
    let mut literals = Vec::new();
    literals.try_reserve_exact(128).ok()?;
    for oy in 0..out_h {
        let row = (y + oy * step) * stride + x * 4;
        row_buf.clear();
        for ox in 0..out_w {
            let off = row + (ox * step) * 4;
            let b = u16::from(bytes[off + if rgba { 2 } else { 0 }]);
            let g = u16::from(bytes[off + 1]);
            let r = u16::from(bytes[off + if rgba { 0 } else { 2 }]);
            row_buf.push(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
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
                out.try_reserve(3).ok()?;
                out.push(0x80 | ((run - 2) as u8));
                out.extend_from_slice(&px.to_le_bytes());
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
    fn padded_rgba_and_packed_bgra_encode_the_same_red_and_blue_pixels() {
        let rgba = [255, 0, 0, 255, 1, 2, 3, 4, 0, 0, 255, 255, 5, 6, 7, 8];
        let bgra = [0, 0, 255, 255, 255, 0, 0, 255];
        let encoded = encode(1, 2, 8, true, &rgba, None).unwrap();
        assert_eq!(encoded, encode(1, 2, 4, false, &bgra, None).unwrap());
        assert_eq!(&encoded[20..], &[1, 0, 248, 31, 0]);
        assert!(encode(1, 2, 3, true, &rgba, None).is_none());
        assert!(encode(1, 2, 8, true, &rgba[..10], None).is_none());
    }

    #[test]
    fn region_keeps_single_pixels_on_high_resolution_padded_rows() {
        let stride = 2880 * 4 + 8;
        let mut frame = alloc::vec![0; stride * 3];
        let offset = stride * 2 + 2879 * 4;
        frame[offset..offset + 4].copy_from_slice(&[0, 0, 255, 255]);
        let capture = |r| encode(2880, 3, stride, false, &frame, Some(r)).unwrap();
        let data = capture([2879, 2, 1, 1]);
        assert_eq!(&data[4..12], &[0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(&data[20..], &[0, 0, 248]);
        assert!(!capture([2879, 2, 2, 1]).starts_with(b"AS56"));
        assert!(!capture([0, 0, 0, 0]).starts_with(b"AS56"));
    }
}
