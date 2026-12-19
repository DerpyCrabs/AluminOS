//! Region handles, clipping and DC coordinates.
use super::{DIB_IO, Rect, copy, draw_dc, gdi, get, guest_bytes, kernel, put, win64_fn};
use alloc::vec;

fn write_box(result: gdi::BoxResult, out: u64) -> i32 {
    if result.status != 0 && put(out, result.area) {
        result.status
    } else {
        0
    }
}

fn write_point(result: gdi::PointResult, out: u64, optional: bool) -> i32 {
    i32::from(result.status != 0 && ((optional && out == 0) || put(out, result.value)))
}

fn paint(dc: u64, region: u64, brush: Option<u64>) -> bool {
    let size = gdi::get_region_data(region, &mut []);
    if size < 32 {
        return false;
    }
    let mut data = vec![0; size];
    if gdi::get_region_data(region, &mut data) != size {
        return false;
    }
    // Canonical rectangles are disjoint, including for inversion.
    data[32..].chunks_exact(16).all(|bytes| {
        let coord = |i: usize| i32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let area = Rect {
            left: coord(0),
            top: coord(4),
            right: coord(8),
            bottom: coord(12),
        };
        match brush {
            Some(h) => gdi::fill_rect(dc, area, h),
            None => gdi::invert_rect(dc, area),
        }
    })
}

// Intersect shifted copies in doubling steps to inset even nonrectangular regions.
fn inset(inner: u64, shifted: u64, dx: i32, dy: i32, radius: i32) -> bool {
    let mut covered = 0;
    while covered < radius {
        let step = (radius - covered).min(covered + 1);
        for sign in [-1, 1] {
            if gdi::combine_rgn(shifted, inner, 0, gdi::RGN_COPY) == 0
                || gdi::offset_rgn(shifted, sign * dx * step, sign * dy * step) == 0
                || gdi::combine_rgn(inner, inner, shifted, gdi::RGN_AND) == 0
            {
                return false;
            }
        }
        covered += step;
    }
    true
}

fn frame(dc: u64, region: u64, brush: u64, w: i32, h: i32) -> bool {
    if w <= 0 || h <= 0 {
        return false;
    }
    let inner = gdi::create_rect_rgn(Rect::default());
    let tmp = gdi::create_rect_rgn(Rect::default());
    let ok = gdi::combine_rgn(inner, region, 0, gdi::RGN_COPY) != 0
        && inset(inner, tmp, 1, 0, w)
        && inset(inner, tmp, 0, 1, h)
        && gdi::combine_rgn(tmp, region, inner, gdi::RGN_DIFF) != 0
        && paint(dc, tmp, Some(brush));
    gdi::delete_object(tmp);
    gdi::delete_object(inner);
    ok
}

macro_rules! region_api {
    ($(fn $name:ident ($($arg:ident:$ty:ty),*) -> $ret:ty $body:block)*) => {
        win64_fn! {
            $(pub(crate) fn $name($($arg:$ty),*) -> $ret { kernel(|_| $body) })*
        }
    };
}

region_api! {
fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> u64 {
    gdi::create_rect_rgn(Rect { left, top, right, bottom })
}
fn CreateRectRgnIndirect(ptr: u64) -> u64 { get(ptr).map_or(0, |r| gdi::create_rect_rgn(r)) }
fn SetRectRgn(h: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    i32::from(gdi::set_rect_rgn(h, Rect { left, top, right, bottom }))
}
fn GetRgnBox(h: u64, out: u64) -> i32 { write_box(gdi::get_rgn_box(h), out) }
fn EqualRgn(a: u64, b: u64) -> i32 { i32::from(gdi::equal_rgn(a, b)) }
fn OffsetRgn(h: u64, x: i32, y: i32) -> i32 { gdi::offset_rgn(h, x, y) }
fn CombineRgn(dst: u64, a: u64, b: u64, mode: i32) -> i32 { gdi::combine_rgn(dst, a, b, mode) }
fn PtInRegion(h: u64, x: i32, y: i32) -> i32 { i32::from(gdi::pt_in_region(h, x, y)) }
fn RectInRegion(h: u64, ptr: u64) -> i32 {
    i32::from(get(ptr).is_some_and(|r| gdi::rect_in_region(h, r)))
}
fn GetRegionData(h: u64, cap: u32, out: u64) -> u32 {
    let size = gdi::get_region_data(h, &mut []);
    if out == 0 { return size as u32; }
    if size == 0 || size > cap as usize || out.checked_add(size as u64).is_none() { return 0; }
    let mut data = vec![0; size];
    if gdi::get_region_data(h, &mut data) == size && copy(out, &data) { size as u32 } else { 0 }
}
fn ExtCreateRegion(transform: u64, size: u32, ptr: u64) -> u64 {
    if transform != 0 || size < 32 || ptr.checked_add(u64::from(size)).is_none() { return 0; }
    let Some([32, 1, count, _]) = get::<[u32; 4]>(ptr) else { return 0 };
    if count > 65536 || count > (size - 32) / 16 { return 0; }
    let Some(data) = guest_bytes(ptr, 32 + count as usize * 16) else { return 0 };
    gdi::region_from_data(transform, &data)
}
fn SelectClipRgn(dc: u64, h: u64) -> i32 { gdi::select_clip_rgn(dc, h) }
fn ExtSelectClipRgn(dc: u64, h: u64, mode: i32) -> i32 { gdi::ext_select_clip_rgn(dc, h, mode) }
fn IntersectClipRect(dc: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    gdi::intersect_clip_rect(dc, Rect { left, top, right, bottom })
}
fn ExcludeClipRect(dc: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    gdi::exclude_clip_rect(dc, Rect { left, top, right, bottom })
}
fn GetClipBox(dc: u64, out: u64) -> i32 { write_box(gdi::get_clip_box(dc), out) }
fn GetClipRgn(dc: u64, h: u64) -> i32 { gdi::get_clip_rgn(dc, h) }
fn SaveDC(dc: u64) -> i32 { gdi::save_dc(dc) }
fn RestoreDC(dc: u64, level: i32) -> i32 {
    let _io = DIB_IO.lock();
    i32::from(gdi::restore_dc(dc, level))
}
fn GetViewportOrgEx(dc: u64, out: u64) -> i32 { write_point(gdi::get_view_org_ex(dc), out, false) }
fn SetViewportOrgEx(dc: u64, x: i32, y: i32, out: u64) -> i32 {
    write_point(gdi::set_view_org_ex(dc, x, y), out, true)
}
fn GetWindowOrgEx(dc: u64, out: u64) -> i32 { write_point(gdi::get_window_org_ex(dc), out, false) }
fn SetWindowOrgEx(dc: u64, x: i32, y: i32, out: u64) -> i32 {
    write_point(gdi::set_window_org_ex(dc, x, y), out, true)
}
fn GetCurrentPositionEx(dc: u64, out: u64) -> i32 {
    write_point(gdi::get_current_position(dc), out, false)
}
fn SetDCBrushColor(dc: u64, color: u32) -> u32 { gdi::set_dc_brush_color(dc, color) }
fn SetDCPenColor(dc: u64, color: u32) -> u32 { gdi::set_dc_pen_color(dc, color) }
fn FillRgn(dc: u64, h: u64, brush: u64) -> i32 { draw_dc(dc, |_| paint(dc, h, Some(brush))) }
fn PaintRgn(dc: u64, h: u64) -> i32 {
    draw_dc(dc, |_| paint(dc, h, Some(gdi::get_current_object(dc, gdi::BRUSH))))
}
fn InvertRgn(dc: u64, h: u64) -> i32 { draw_dc(dc, |_| paint(dc, h, None)) }
fn FrameRgn(dc: u64, h: u64, brush: u64, w: i32, height: i32) -> i32 {
    draw_dc(dc, |_| frame(dc, h, brush, w, height))
}
}
