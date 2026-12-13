use super::*;

#[derive(Clone, Copy)]
pub enum Transfer {
    Raster(u32),
    ColorKey(u32),
    Alpha { constant: u8, per_pixel: bool },
}

impl Transfer {
    pub fn blend_function(blend: u32) -> Option<Self> {
        if blend & !0x01ff0000 != 0 {
            return None;
        }
        Some(Self::Alpha {
            constant: (blend >> 16) as u8,
            per_pixel: blend >> 24 == 1,
        })
    }

    fn pixel(self, dst: u32, src: u32, pat: u32) -> u32 {
        match self {
            Self::Raster(rop) => apply_rop(rop, dst, src, pat),
            Self::ColorKey(key) => {
                if bgra32_to_colorref(src) == key & 0x00ffffff {
                    dst
                } else {
                    src | 0xff000000
                }
            }
            Self::Alpha {
                constant,
                per_pixel,
            } => {
                let opacity = u32::from(constant);
                let alpha = if per_pixel {
                    ((src >> 24) * opacity + 127) / 255
                } else {
                    opacity
                };
                // AC_SRC_ALPHA supplies premultiplied components.
                let mut out = 0xff000000;
                for shift in [0, 8, 16] {
                    let s = (src >> shift) & 255;
                    let d = (dst >> shift) & 255;
                    out |= ((s * opacity + d * (255 - alpha) + 127) / 255).min(255) << shift;
                }
                out
            }
        }
    }
}

impl GdiState {
    // Split the borrows without copying a whole bitmap on every transfer.
    // Only overlapping work on the same surface needs a source snapshot.
    fn transfer_pair(
        &mut self,
        dst: SurfaceTarget,
        src: Option<SurfaceTarget>,
        op: impl FnOnce(&mut GdiSurface, Option<&GdiSurface>) -> bool,
    ) -> bool {
        if src == Some(dst) {
            let Some(d) = self.surface_mut(dst) else {
                return false;
            };
            let snapshot = d.clone();
            return op(d, Some(&snapshot));
        }
        let Some(src) = src else {
            return self.surface_mut(dst).is_some_and(|d| op(d, None));
        };
        match src {
            SurfaceTarget::Bitmap(h) => {
                let Some(b) = self.bitmaps.remove(&h) else {
                    return false;
                };
                let result = self
                    .surface_mut(dst)
                    .is_some_and(|d| op(d, Some(&b.surface)));
                self.bitmaps.insert(h, b);
                result
            }
            SurfaceTarget::Window(h) => {
                let Some(w) = self.window_surfaces.remove(&h) else {
                    return false;
                };
                let result = self
                    .surface_mut(dst)
                    .is_some_and(|d| op(d, Some(&w.surface)));
                self.window_surfaces.insert(h, w);
                result
            }
        }
    }

    pub fn transfer(
        &mut self,
        hdc: u64,
        d: [i32; 4],
        source: u64,
        s: [i32; 4],
        mode: Transfer,
    ) -> bool {
        let Some(target) = self.dc_target(hdc) else {
            return false;
        };
        let needs_source = !matches!(mode, Transfer::Raster(rop) if !rop_needs_source(rop));
        let src = if needs_source {
            let Some(src) = self.dc_target(source) else {
                return false;
            };
            Some(src)
        } else {
            None
        };
        let [mut x, mut y, w, h] = d;
        let [mut sx, mut sy, sw, sh] = s;
        let dc = &self.dcs[&hdc];
        x = x.saturating_add(dc.origin.0);
        y = y.saturating_add(dc.origin.1);
        let clip = dc.clip.clone();
        if let Some(dc) = self.dcs.get(&source) {
            sx = sx.saturating_add(dc.origin.0);
            sy = sy.saturating_add(dc.origin.1);
        }
        let pat = self.dc_brush_color(hdc).unwrap_or(0x00ff_ffff);
        let ok = if let Transfer::Raster(rop) = mode
            && src == Some(target)
            && clip.is_none()
            && w == sw
            && h == sh
            && w > 0
            && h > 0
        {
            self.surface_mut(target)
                .is_some_and(|dst| blit_rect_self(dst, x, y, w, h, sx, sy, rop, pat))
        } else {
            self.transfer_pair(target, src, |dst, src| {
                if !matches!(mode, Transfer::Raster(_)) {
                    let Some(src) = src else { return false };
                    if w <= 0
                        || h <= 0
                        || sw <= 0
                        || sh <= 0
                        || sx < 0
                        || sy < 0
                        || sx.saturating_add(sw) > src.width as i32
                        || sy.saturating_add(sh) > src.height as i32
                    {
                        return false;
                    }
                    if matches!(
                        mode,
                        Transfer::Alpha {
                            per_pixel: true,
                            ..
                        }
                    ) && src.dib_meta.as_ref().is_some_and(|meta| meta.bpp != 32)
                    {
                        return false;
                    }
                }
                let (dx, dw, mx) = normalize_extent(x, w);
                let (dy, dh, my) = normalize_extent(y, h);
                let (ox, ow, fx) = normalize_extent(sx, sw);
                let (oy, oh, fy) = normalize_extent(sy, sh);
                let bounds = RECT {
                    left: 0,
                    top: 0,
                    right: dst.width as i32,
                    bottom: dst.height as i32,
                };
                let tiles = clip
                    .as_ref()
                    .map_or(core::slice::from_ref(&bounds), Region::rectangles);
                for tile in tiles {
                    let Some(tile) = tile.intersect(bounds) else {
                        continue;
                    };
                    let x0 = dx.max(i64::from(tile.left));
                    let y0 = dy.max(i64::from(tile.top));
                    let x1 = (dx + dw).min(i64::from(tile.right));
                    let y1 = (dy + dh).min(i64::from(tile.bottom));
                    if x0 >= x1 || y0 >= y1 {
                        continue;
                    }
                    if let Transfer::Raster(rop) = mode
                        && (!needs_source || (w == sw && h == sh && w > 0 && h > 0))
                    {
                        if !blit_rect(
                            dst,
                            x0 as i32,
                            y0 as i32,
                            (x1 - x0) as i32,
                            (y1 - y0) as i32,
                            src,
                            (i64::from(sx) + x0 - dx).clamp(i32::MIN as i64, i32::MAX as i64)
                                as i32,
                            (i64::from(sy) + y0 - dy).clamp(i32::MIN as i64, i32::MAX as i64)
                                as i32,
                            rop,
                            pat,
                        ) {
                            return false;
                        }
                        continue;
                    }
                    let Some(src) = src else { return false };
                    if sw == 0 || sh == 0 {
                        continue;
                    }
                    for py in y0..y1 {
                        let j = (py - dy) * oh / dh;
                        let v = oy + if my ^ fy { oh - 1 - j } else { j };
                        if v < 0 || v >= i64::from(src.height) {
                            continue;
                        }
                        for px in x0..x1 {
                            let i = (px - dx) * ow / dw;
                            let u = ox + if mx ^ fx { ow - 1 - i } else { i };
                            if u < 0 || u >= i64::from(src.width) {
                                continue;
                            }
                            let sample = src.pixels[v as usize * src.width as usize + u as usize];
                            let dest =
                                &mut dst.pixels[py as usize * dst.width as usize + px as usize];
                            *dest = mode.pixel(*dest, sample, colorref_to_bgra32(pat));
                        }
                    }
                }
                true
            })
        };
        if ok && let SurfaceTarget::Window(hwnd) = target {
            self.bump_window_generation(hwnd);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn color_key_and_premultiplied_alpha() {
        let bg = 0xff0000ff;
        assert_eq!(Transfer::ColorKey(255).pixel(bg, 0xffff0000, 0), bg);
        assert_eq!(
            Transfer::blend_function(0x01ff0000)
                .unwrap()
                .pixel(bg, 0x80800000, 0),
            0xff80007f
        );
        assert_eq!(
            Transfer::blend_function(0x00800000)
                .unwrap()
                .pixel(bg, 0xffff0000, 0),
            0xff80007f
        );
        assert!(Transfer::blend_function(1).is_none());
    }
}
