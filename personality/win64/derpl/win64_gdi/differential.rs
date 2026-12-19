#![cfg(test)]

use aluminos_win64::gdi::{self as gdi, GdiState, Region, Transfer};
include!(env!("GDI_BINDINGS"));

fn extent([x, y, w, h]: [i32; 4]) -> Extent {
    Extent { x, y, w, h }
}

fn region(state: &mut GdiState, [left, top, right, bottom]: [i32; 4]) -> u64 {
    let h = state.create_region(
        Region::rect(gdi::RECT {
            left,
            top,
            right,
            bottom,
        })
        .unwrap(),
    );
    assert_eq!(
        h,
        wgdi_create_rect_rgn(Rect {
            left,
            top,
            right,
            bottom
        })
    );
    h
}

#[test]
fn clipped_transfers() {
    let mut state = GdiState::new();
    let mut seed = 0x5df051u32;
    let mut sample = |n: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed >> 7) % n) as i32
    };
    let dc = state.get_dc(1, 19, 17);
    assert_eq!(dc, wgdi_get_dc(1, 19, 17));
    // A second DC sees the whole window even when the drawing DC is clipped.
    let reader = state.get_dc(1, 19, 17);
    assert_eq!(reader, wgdi_get_dc(1, 19, 17));
    let src = state.create_compatible_dc(dc);
    assert_eq!(src, wgdi_create_compatible_dc(dc));
    let bmp = state.create_compatible_bitmap(src, 19, 17);
    assert_eq!(bmp, wgdi_create_compatible_bitmap(src, 19, 17));
    assert_eq!(state.select_object(src, bmp), wgdi_select_object(src, bmp));
    for y in 0..17 {
        for x in 0..19 {
            let pixel = if (x + y) % 5 == 0 {
                0
            } else {
                sample(1 << 24) as u32
            };
            assert_eq!(
                state.set_pixel_dc(src, x, y, pixel),
                wgdi_set_pixel(src, x, y, pixel)
            );
        }
    }
    let a = region(&mut state, [1, 1, 16, 14]);
    let b = region(&mut state, [4, 3, 18, 16]);
    let clip = region(&mut state, [0, 0, 0, 0]);
    let rops = [
        gdi::SRCCOPY,
        gdi::SRCAND,
        gdi::SRCPAINT,
        gdi::NOTSRCCOPY,
        gdi::SRCINVERT,
        gdi::DSTINVERT,
        gdi::PATINVERT,
        gdi::PATCOPY,
        gdi::BLACKNESS,
        gdi::WHITENESS,
    ];
    for case in 0..600 {
        if case % 20 == 0 {
            let mode = 1 + (case / 20) % 5;
            assert_eq!(
                state.combine_region(clip, a, b, mode),
                Some(wgdi_combine_rgn(clip, a, b, mode))
            );
            assert_eq!(
                state.select_clip_region(dc, clip, 5),
                Some(wgdi_select_clip_rgn(dc, clip))
            );
            let origin = (sample(7) - 3, sample(7) - 3);
            state.dcs.get_mut(&dc).unwrap().origin = origin;
            wgdi_set_view_org_ex(dc, origin.0, origin.1);
        }
        let source = if (case / 12) % 2 == 0 { dc } else { src };
        let mut d = [sample(12) - 4, sample(10) - 4, 14, 12];
        let mut s = [3, 3, 12, 10];
        let (op, ok) = match case % 12 {
            0 => {
                let constant = sample(256) as u8;
                let per_pixel = case % 48 < 24;
                let blend = (u32::from(constant) << 16) | (u32::from(per_pixel) << 24);
                (
                    Transfer::Alpha {
                        constant,
                        per_pixel,
                    },
                    wgdi_alpha_blend(dc, extent(d), source, extent(s), blend),
                )
            }
            1 => (
                Transfer::ColorKey(0),
                wgdi_transparent_blt(dc, extent(d), source, extent(s), 0),
            ),
            index => {
                let rop = rops[index as usize - 2];
                if sample(2) == 0 {
                    d[2] = sample(30) - 10;
                    d[3] = sample(25) - 7;
                    s[2] = sample(28) - 10;
                    s[3] = sample(23) - 7;
                } else {
                    s = [sample(10) - 2, sample(10) - 2, d[2], d[3]];
                }
                (
                    Transfer::Raster(rop),
                    wgdi_stretch_blt(dc, extent(d), source, extent(s), rop),
                )
            }
        };
        assert_eq!(state.transfer(dc, d, source, s, op), ok, "case {case}");
        for y in 0..17 {
            for x in 0..19 {
                assert_eq!(
                    state.get_pixel_dc(reader, x, y),
                    wgdi_get_pixel(reader, x, y),
                    "case {case} pixel {x},{y}"
                );
            }
        }
    }
    wgdi_shutdown();
}
