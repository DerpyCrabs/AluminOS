#![forbid(unsafe_code)]
#![allow(non_snake_case)]
//! Win64 drawing, guest memory and software frame presentation.

pub(crate) mod region;
pub(crate) mod text;

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::win64_gdi as gdi;
use crate::win64_extended::{callback, copy, get, kernel, put, read_bytes};
use crate::win64_runtime::cp2077 as rt;
use alloc::{vec, vec::Vec};
use aluminos_win64::derpl_ffi::window_desktop as wd;
use aluminos_win64::gdi::{
    BITMAPINFOHEADER, DIBSECTION, GdiSurface, LOGBRUSH, LOGPEN, MAX_SURFACE_DIM,
    MAX_SURFACE_PIXELS, POINT, Transfer, WindowSurfaceSnapshot,
};
use aluminos_win64::window::{DESKTOP_WINDOW, WinRect};
use core::mem::size_of;
use gdi::{DibSectionMeta, Extent, Point, Rect};
use spin::Mutex;

const MAX_DIB_TRANSFER_BYTES: usize = 64 * 1024 * 1024;

// Keep guest storage live and selected across read, draw and writeback.
static DIB_IO: Mutex<()> = Mutex::new(());

pub(crate) fn window_from_dc(hdc: u64) -> u64 {
    gdi::window_from_dc(hdc)
}

pub(crate) fn forget_window(hwnd: u64) {
    gdi::forget_window(hwnd);
}

pub(crate) fn update_window(hwnd: u64, teb: u64) -> i32 {
    let Some((owner, _)) = rt::window_owner(hwnd) else {
        return 0;
    };
    let proc = rt::wndproc(hwnd);
    let msg = gdi::paint_message(
        owner.into(),
        rt::tid().into(),
        proc,
        teb,
        rt::window_visible(hwnd),
        rt::update_rect(hwnd, false).is_some(),
        false,
    );
    if msg != 0 {
        crate::win64_runtime::call_wndproc(proc, hwnd, msg, 0, 0, teb);
    }
    flush_children(hwnd, rt::full_tid());
    1
}

pub(crate) fn flush_children(hwnd: u64, tid: u64) {
    if tid == 0 { return; }
    let mut after = 0;
    loop {
        let root = wd::wwd_take_children(0, hwnd, tid, after);
        if root == 0 { break; }
        publish_surface(root);
        if hwnd != 0 { break; }
        after = root;
    }
}

pub(crate) fn reset_process() {
    let mut pointers = Vec::new();
    {
        let _io = DIB_IO.lock();
        loop {
            let count = gdi::reset_and_drain_dib_pointers(&mut pointers);
            if count <= pointers.len() {
                pointers.truncate(count);
                break;
            }
            pointers.resize(count, 0);
        }
    }
    for ptr in pointers {
        rt::free(ptr);
    }
}

pub(crate) fn snapshot_window_surface(hwnd: u64) -> Option<WindowSurfaceSnapshot> {
    let bytes = gdi::drawn_bytes(hwnd);
    if bytes == 0 { return None; }
    let mut bgra = vec![0; bytes];
    loop {
        let s = gdi::snapshot_window_surface(hwnd, &mut bgra);
        if s.bytes == 0 {
            return None;
        }
        if s.copied != 0 {
            bgra.truncate(s.bytes);
            return Some(WindowSurfaceSnapshot {
                hwnd: s.hwnd,
                width: s.width as u32,
                height: s.height as u32,
                bgra,
                generation: s.generation,
            });
        }
        if s.bytes <= bgra.len() {
            return None;
        }
        bgra.resize(s.bytes, 0);
    }
}

pub(crate) fn present_window_surface(hwnd: u64) {
    if hwnd == 0 { return; }
    let root = wd::wwd_take_children(0, hwnd, 0, 0);
    if root != 0 && root != hwnd { publish_surface(root); }
    publish_surface(hwnd);
}

fn publish_surface(hwnd: u64) {
    if hwnd == 0 {
        return;
    }
    let Some((native_id, pos)) = rt::visible_native_window(hwnd) else {
        return;
    };
    if rt::has_gpu_surface(native_id) { return; }
    paint_children(hwnd);
    if let Some(snap) = snapshot_window_surface(hwnd) {
        crate::desktop_window::publish_software_frame(
            native_id,
            aluminos_scene::Rect {
                x: pos.x,
                y: pos.y,
                width: snap.width,
                height: snap.height,
            },
            snap.bgra,
            false,
        );
    }
}

fn rect(r: WinRect) -> Rect {
    Rect {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn valid_size(w: i32, h: i32) -> bool {
    w <= MAX_SURFACE_DIM as i32
        && h <= MAX_SURFACE_DIM as i32
        && (1..=MAX_SURFACE_PIXELS).contains(&gdi::validate_surface_dims(w, h))
}

fn window_size(hwnd: u64) -> Option<Point> {
    let mut bounds = WinRect::default();
    if hwnd != 0 && hwnd != DESKTOP_WINDOW {
        if rt::window_exists(hwnd) == 0 {
            return None;
        }
        if rt::rect(hwnd, &mut bounds) == 0 {
            bounds = WinRect::default();
        }
    }
    let (w, h) = rt::physical_output_size();
    let mut p = gdi::window_size(
        rect(bounds),
        Point {
            x: w as i32,
            y: h as i32,
        },
    );
    p.x = p.x.min(MAX_SURFACE_DIM as i32);
    p.y = p.y.min(MAX_SURFACE_DIM as i32);
    valid_size(p.x, p.y).then_some(p)
}

fn guest_bytes(address: u64, len: usize) -> Option<Vec<u8>> {
    if address == 0 || len > MAX_DIB_TRANSFER_BYTES {
        return None;
    }
    address.checked_add(len as u64)?;
    let mut bytes = vec![0; len];
    let mut words = bytes.chunks_exact_mut(8);
    for (i, dst) in words.by_ref().enumerate() {
        dst.copy_from_slice(&get::<u64>(address + i as u64 * 8)?.to_ne_bytes());
    }
    let tail = words.into_remainder();
    read_bytes(address + (len - tail.len()) as u64, tail).then_some(bytes)
}

fn guest_array<T: Copy>(ptr: u64, count: u32) -> Option<Vec<T>> {
    if count > 65536 || (count != 0 && ptr == 0) {
        return None;
    }
    (0..u64::from(count))
        .map(|i| get(ptr.checked_add(i * size_of::<T>() as u64)?))
        .collect()
}

fn header(ptr: u64) -> Option<[u8; 40]> {
    let data = get::<[u8; 40]>(ptr)?;
    (u32::from_le_bytes(data[..4].try_into().ok()?) >= 40).then_some(data)
}

fn bitmap_info(ptr: u64) -> Option<(DibSectionMeta, Vec<u32>)> {
    let mut raw = [0; 52];
    raw[..40].copy_from_slice(&header(ptr)?);
    if u32::from_le_bytes(raw[16..20].try_into().ok()?) == aluminos_win64::gdi::BI_BITFIELDS {
        raw[40..].copy_from_slice(&get::<[u8; 12]>(ptr.checked_add(40)?)?);
    }
    let meta = gdi::bitmap_info(&raw);
    let size = u32::from_le_bytes(raw[..4].try_into().ok()?);
    let base = ptr.checked_add(u64::from(size))?;
    Some((meta, guest_array(base, meta.colors as u32)?))
}

fn input_rows(ptr: u64, meta: DibSectionMeta, count: u32) -> Option<Vec<u8>> {
    let rows = meta.format.height.checked_abs()?;
    if meta.stride == 0 || !valid_size(meta.format.width, rows) {
        return None;
    }
    let len = meta.stride.checked_mul(count.min(rows as u32) as usize)?;
    if len == 0 {
        return None;
    }
    guest_bytes(ptr, len)
}

fn load_dib(bitmap: u64, meta: DibSectionMeta, alpha: bool) -> Option<Vec<u8>> {
    if meta.bits_ptr == 0 {
        return Some(Vec::new());
    }
    let bytes = guest_bytes(meta.bits_ptr, meta.byte_len)?;
    gdi::sync_from_dib(bitmap, &bytes, alpha).then_some(bytes)
}

fn store_dib(bitmap: u64, meta: DibSectionMeta, bytes: &mut [u8]) -> bool {
    meta.bits_ptr == 0 || (gdi::sync_to_dib(bitmap, bytes) && copy(meta.bits_ptr, bytes))
}

// DirectWrite paints into a top-down 32-bit DIB during its callback.
pub(crate) struct Drawing<'a> {
    dc: u64,
    selected: gdi::SelectedDib,
    bytes: &'a mut [u8],
    scratch: Option<GdiSurface>,
}

impl Drawing<'_> {
    pub(crate) fn line_to(&self, dc: u64, x: i32, y: i32) -> bool {
        gdi::line_to(dc, x, y)
    }

    pub(crate) fn polyline(&self, dc: u64, points: &[POINT]) -> bool {
        let pts: Vec<_> = points.iter().map(|p| Point { x: p.x, y: p.y }).collect();
        gdi::polyline(dc, &pts)
    }

    pub(crate) fn gradient_fill(
        &self,
        dc: u64,
        v: &[gdi::TriVertex],
        mesh: &[u32],
        mode: u32,
    ) -> bool {
        gdi::gradient_fill(dc, v, mesh, mode)
    }

    pub(crate) fn dc_target(&self, dc: u64) -> Option<u64> {
        (dc == self.dc && self.selected.bitmap != 0).then_some(self.selected.bitmap)
    }

    pub(crate) fn surface_mut(&mut self, bitmap: u64) -> Option<&mut GdiSurface> {
        let meta = self.selected.meta;
        let f = meta.format;
        if bitmap != self.selected.bitmap || f.bpp != 32 || f.height >= 0 || f.compression != 0 {
            return None;
        }
        let bytes = &self.bytes;
        Some(self.scratch.get_or_insert_with(|| {
            GdiSurface {
                width: f.width as u32,
                height: f.height.unsigned_abs(),
                top_down: true,
                pixels: bytes
                    .chunks_exact(4)
                    .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
                    .collect(),
                dib_bits_ptr: Some(meta.bits_ptr),
                dib_meta: Some(aluminos_win64::gdi::DibSectionMeta {
                    bits_ptr: meta.bits_ptr,
                    byte_len: meta.byte_len,
                    stride: meta.stride,
                    bpp: 32,
                    compression: 0,
                    bitfields: [f.red, f.green, f.blue],
                    palette: Vec::new(),
                    top_down: true,
                }),
            }
        }))
    }

    #[cfg(test)]
    pub(crate) fn surface(&mut self, bitmap: u64) -> Option<&GdiSurface> {
        self.surface_mut(bitmap).map(|s| &*s)
    }

    fn commit(&mut self) -> bool {
        let gdi::SelectedDib { bitmap, meta } = self.selected;
        if let Some(s) = &self.scratch {
            return gdi::encode_row(&s.pixels, self.bytes, meta.format, &[])
                && gdi::sync_from_dib(bitmap, self.bytes, false)
                && copy(meta.bits_ptr, self.bytes);
        }
        store_dib(bitmap, meta, self.bytes)
    }
}

enum Present {
    OnRelease,
    OutsidePaint,
    Immediate,
}

fn draw(dc: u64, present: Present, action: impl FnOnce(&mut Drawing<'_>) -> i32) -> i32 {
    let io = DIB_IO.lock();
    let selected = gdi::dc_dib_meta(dc);
    let Some(mut bytes) = load_dib(selected.bitmap, selected.meta, false) else {
        return 0;
    };
    let mut drawing = Drawing {
        dc,
        selected,
        bytes: &mut bytes,
        scratch: None,
    };
    let result = action(&mut drawing);
    if result <= 0 || !drawing.commit() {
        return 0;
    }
    let hwnd = match present {
        Present::OnRelease => 0,
        Present::OutsidePaint => gdi::present_target(dc, false),
        Present::Immediate => gdi::present_target(dc, true),
    };
    drop(io);
    present_window_surface(hwnd);
    result
}

pub(crate) fn draw_dc(hdc: u64, draw_fn: impl FnOnce(&mut Drawing<'_>) -> bool) -> i32 {
    draw(hdc, Present::OutsidePaint, |ctx| i32::from(draw_fn(ctx)))
}

pub(crate) fn move_to(hdc: u64, x: i32, y: i32, previous: u64) -> u32 {
    let pos = gdi::move_to(hdc, x, y);
    u32::from(pos.status != 0 && (previous == 0 || put(previous, pos.value)))
}

pub(crate) fn bitmap(w: i32, h: i32, planes: u32, depth: u32, bits: u64) -> u64 {
    if planes != 1 || !valid_size(w, h) {
        return 0;
    }
    if bits == 0 {
        return gdi::create_bitmap(w, h, planes, depth, None);
    }
    let stride = gdi::bitmap_stride(w, depth);
    if stride == 0 {
        return 0;
    }
    let Some(raw) = guest_bytes(bits, stride * h as usize) else {
        return 0;
    };
    gdi::create_bitmap(w, h, planes, depth, Some(&raw))
}

pub(crate) fn dibitmap(hdc: u64, header: u64, init: u32, bits: u64, info: u64, usage: u32) -> u64 {
    let Some(hdr) = get::<BITMAPINFOHEADER>(header) else {
        return 0;
    };
    let w = hdr.biWidth;
    let Some(h) = hdr.biHeight.checked_abs() else {
        return 0;
    };
    if hdr.biSize < 40 || hdr.biPlanes != 1 || !valid_size(w, h) {
        return 0;
    }
    if init & 4 == 0 {
        return gdi::create_compatible_bitmap(hdc, w, h);
    }
    let Some((meta, pal)) = bitmap_info(info) else {
        return 0;
    };
    if usage != 0 || meta.format.width != w || meta.format.height.checked_abs() != Some(h) {
        return 0;
    }
    let Some(raw) = input_rows(bits, meta, h as u32) else {
        return 0;
    };
    gdi::create_dibitmap(w, h, init, usage, meta.format, &raw, &pal)
}

pub(crate) fn copy_bitmap(h: u64, cx: i32, cy: i32) -> u64 {
    let _io = DIB_IO.lock();
    let meta = gdi::dib_meta(h);
    let w = if cx > 0 { cx } else { meta.format.width };
    let rows = if cy > 0 { cy } else { meta.format.height.abs() };
    if !valid_size(w, rows) || load_dib(h, meta, false).is_none() {
        return 0;
    }
    gdi::copy_bitmap(h, cx, cy)
}

fn extent([x, y, w, h]: [i32; 4]) -> Extent {
    Extent { x, y, w, h }
}

pub(crate) fn transfer(hdc: u64, d: [i32; 4], source: u64, s: [i32; 4], op: Transfer) -> i32 {
    let (dst, src) = (extent(d), extent(s));
    draw(hdc, Present::Immediate, |_| {
        let selected = gdi::dc_dib_meta(source);
        let alpha = matches!(
            op,
            Transfer::Alpha {
                per_pixel: true,
                ..
            }
        );
        if (source != hdc || alpha) && load_dib(selected.bitmap, selected.meta, alpha).is_none() {
            return 0;
        }
        i32::from(match op {
            Transfer::Raster(rop) if dst.w == src.w && dst.h == src.h => {
                gdi::bit_blt(hdc, dst, source, src.x, src.y, rop)
            }
            Transfer::Raster(rop) => gdi::stretch_blt(hdc, dst, source, src, rop),
            Transfer::ColorKey(key) => gdi::transparent_blt(hdc, dst, source, src, key),
            Transfer::Alpha {
                constant,
                per_pixel,
            } => {
                let blend = u32::from(constant) << 16 | u32::from(per_pixel) << 24;
                gdi::alpha_blend(hdc, dst, source, src, blend)
            }
        })
    })
}

fn get_object_impl(h: u64, c: i32, pv: u64, wide: bool) -> i32 {
    kernel(|_| {
        if pv == 0 {
            return gdi::get_object(h, wide, &mut []) as i32;
        }
        if c <= 0 {
            return 0;
        }
        let mut bytes = [0; size_of::<DIBSECTION>()];
        let cap = bytes.len().min(c as usize);
        let n = gdi::get_object(h, wide, &mut bytes[..cap]);
        if n > 0 && copy(pv, &bytes[..n]) {
            n as i32
        } else {
            0
        }
    })
}

win64_fn! {
pub(crate) fn CreateCompatibleDC(hdc: u64) -> u64 {
    kernel(|_| gdi::create_compatible_dc(hdc))
}
pub(crate) fn DeleteDC(hdc: u64) -> i32 {
    kernel(|_| {
        let _io = DIB_IO.lock();
        i32::from(gdi::delete_dc(hdc))
    })
}
pub(crate) fn CreateCompatibleBitmap(hdc: u64, cx: i32, cy: i32) -> u64 {
    kernel(|_| if valid_size(cx, cy) { gdi::create_compatible_bitmap(hdc, cx, cy) } else { 0 })
}
pub(crate) fn CreateDIBSection(
    _hdc: u64, pbmi: u64, _usage: u32, ppvBits: u64, _hSection: u64, _offset: u32,
) -> u64 {
    kernel(|_| {
        let Some((meta, palette)) = bitmap_info(pbmi) else { return 0 };
        let f = meta.format;
        if meta.byte_len == 0 || meta.byte_len > MAX_DIB_TRANSFER_BYTES
            || !valid_size(f.width, f.height.saturating_abs()) { return 0; }
        let bits = rt::alloc(meta.byte_len, true);
        if bits == 0 { return 0; }
        let bitmap = {
            let _io = DIB_IO.lock();
            let h = gdi::create_dib_section(f, bits, &palette);
            if h != 0 && ppvBits != 0 { put(ppvBits, bits); }
            h
        };
        if bitmap == 0 { rt::free(bits); }
        bitmap
    })
}
pub(crate) fn SelectObject(hdc: u64, h: u64) -> u64 {
    kernel(|_| {
        let _io = DIB_IO.lock();
        gdi::select_object(hdc, h)
    })
}
pub(crate) fn DeleteObject(ho: u64) -> i32 {
    kernel(|_| {
        let outcome = {
            let _io = DIB_IO.lock();
            gdi::delete_object(ho)
        };
        if outcome.bits_ptr != 0 { rt::free(outcome.bits_ptr); }
        i32::from(matches!(outcome.status, 1 | 2))
    })
}
pub(crate) fn GetObjectA(h: u64, c: i32, pv: u64) -> i32 { get_object_impl(h, c, pv, false) }
pub(crate) fn GetObjectW(h: u64, c: i32, pv: u64) -> i32 { get_object_impl(h, c, pv, true) }
pub(crate) fn GetCurrentObject(hdc: u64, obj_type: u32) -> u64 {
    kernel(|_| gdi::get_current_object(hdc, obj_type))
}
pub(crate) fn GetObjectType(h: u64) -> u32 { kernel(|_| gdi::get_object_type(h)) }

pub(crate) fn BitBlt(
    dc: u64, x: i32, y: i32, w: i32, h: i32, src: u64, sx: i32, sy: i32, rop: u32,
) -> i32 {
    kernel(|_| transfer(dc, [x, y, w, h], src, [sx, sy, w, h], Transfer::Raster(rop)))
}
pub(crate) fn StretchBlt(
    dc: u64, x: i32, y: i32, w: i32, h: i32, src: u64, sx: i32, sy: i32, sw: i32, sh: i32, rop: u32,
) -> i32 {
    kernel(|_| transfer(dc, [x, y, w, h], src, [sx, sy, sw, sh], Transfer::Raster(rop)))
}
pub(crate) fn StretchDIBits(
    dc: u64, x: i32, y: i32, w: i32, h: i32, sx: i32, sy: i32, sw: i32, sh: i32,
    bits: u64, info: u64, _usage: u32, rop: u32,
) -> i32 {
    kernel(|_| {
        let Some((meta, pal)) = bitmap_info(info) else { return 0 };
        let raw = if bits == 0 {
            if meta.byte_len == 0 || meta.byte_len > MAX_DIB_TRANSFER_BYTES
                || !valid_size(meta.format.width, meta.format.height.saturating_abs()) { return 0; }
            vec![0; meta.byte_len]
        } else {
            let Some(data) = input_rows(bits, meta, u32::MAX) else { return 0 };
            data
        };
        draw(dc, Present::Immediate, |_| gdi::stretch_dibits(dc, extent([x, y, w, h]), extent([sx, sy, sw, sh]),
            rop, &raw, meta.format, &pal))
    })
}
pub(crate) fn SetDIBitsToDevice(
    dc: u64, x: i32, y: i32, w: u32, h: u32, sx: i32, sy: i32, start: u32, count: u32,
    bits: u64, info: u64, _usage: u32,
) -> i32 {
    kernel(|_| {
        let Some((meta, pal)) = bitmap_info(info) else { return 0 };
        let Some(raw) = input_rows(bits, meta, count) else { return 0 };
        let dst = extent([x, y, w as i32, h as i32]);
        draw(dc, Present::Immediate, |_| gdi::set_dibits_to_device(dc, dst, sx, sy, start,
            count.min(meta.format.height.unsigned_abs()), &raw, meta.format, &pal))
    })
}
pub(crate) fn GetDIBits(
    _dc: u64, hbm: u64, start: u32, count: u32, bits: u64, info: u64, _usage: u32,
) -> i32 {
    kernel(|_| {
        if bits == 0 {
            let Some(mut raw) = header(info) else { return 0 };
            return i32::from(gdi::query_bitmap_header(hbm, &mut raw) && put(info, raw));
        }
        let Some((meta, pal)) = bitmap_info(info) else { return 0 };
        let _io = DIB_IO.lock();
        let src = gdi::dib_meta(hbm);
        let mut f = meta.format;
        if f.width <= 0 { f.width = src.format.width; }
        if f.bpp == 0 { f.bpp = 32; }
        let lines = count.min(src.format.height.unsigned_abs());
        let stride = gdi::dib_row_stride(f.width as u32, f.bpp);
        let Some(len) = stride.checked_mul(lines as usize) else { return 0 };
        if len == 0 || len > MAX_DIB_TRANSFER_BYTES || load_dib(hbm, src, false).is_none() {
            return 0;
        }
        let mut raw = vec![0; len];
        let n = gdi::get_dibits(hbm, start, lines, &mut raw, f, &pal);
        if n > 0 && copy(bits, &raw[..n as usize * stride]) { n } else { 0 }
    })
}
pub(crate) fn SetDIBits(
    _dc: u64, hbm: u64, start: u32, count: u32, bits: u64, info: u64, _usage: u32,
) -> i32 {
    kernel(|_| {
        let Some((meta, pal)) = bitmap_info(info) else { return 0 };
        let Some(raw) = input_rows(bits, meta, count) else { return 0 };
        let _io = DIB_IO.lock();
        let dst = gdi::dib_meta(hbm);
        let Some(mut bytes) = load_dib(hbm, dst, false) else { return 0 };
        let lines = count.min(meta.format.height.unsigned_abs());
        let n = gdi::set_dibits(hbm, start, lines, &raw, meta.format, &pal);
        if n > 0 && store_dib(hbm, dst, &mut bytes) { n } else { 0 }
    })
}
pub(crate) fn PatBlt(dc: u64, x: i32, y: i32, w: i32, h: i32, rop: u32) -> i32 {
    kernel(|_| draw(dc, Present::OnRelease, |_| i32::from(gdi::pat_blt(dc, extent([x, y, w, h]), rop))))
}
pub(crate) fn CreateSolidBrush(color: u32) -> u64 { kernel(|_| gdi::create_solid_brush(color)) }
fn CreateBrushIndirect(ptr: u64) -> u64 {
    kernel(|_| get::<LOGBRUSH>(ptr).map_or(0, |b| gdi::create_brush_indirect(b.lbStyle, b.lbColor, b.lbHatch)))
}
pub(crate) fn CreatePen(style: i32, width: i32, color: u32) -> u64 {
    kernel(|_| gdi::create_pen(style, width, color))
}
fn CreatePenIndirect(ptr: u64) -> u64 {
    kernel(|_| {
        let Some(p) = get::<LOGPEN>(ptr) else { return 0 };
        gdi::create_pen_indirect(p.lopnStyle, Point { x: p.lopnWidth.x, y: p.lopnWidth.y }, p.lopnColor)
    })
}
pub(crate) fn GetStockObject(i: i32) -> u64 { kernel(|_| gdi::get_stock_object(i)) }
pub(crate) fn SetPixel(dc: u64, x: i32, y: i32, color: u32) -> u32 {
    kernel(|_| {
        let mut pixel = gdi::INVALID;
        if draw(dc, Present::OnRelease, |_| {
            pixel = gdi::set_pixel(dc, x, y, color);
            i32::from(pixel != gdi::INVALID)
        }) != 0 { pixel } else { gdi::INVALID }
    })
}
pub(crate) fn GetPixel(dc: u64, x: i32, y: i32) -> u32 {
    kernel(|_| {
        let _io = DIB_IO.lock();
        let dib = gdi::dc_dib_meta(dc);
        if load_dib(dib.bitmap, dib.meta, false).is_none() { return gdi::INVALID; }
        gdi::get_pixel(dc, x, y)
    })
}
pub(crate) fn SetBkColor(dc: u64, color: u32) -> u32 { kernel(|_| gdi::set_bk_color(dc, color)) }
pub(crate) fn SetTextColor(dc: u64, color: u32) -> u32 { kernel(|_| gdi::set_text_color(dc, color)) }
pub(crate) fn SetBkMode(dc: u64, mode: i32) -> i32 { kernel(|_| gdi::set_bk_mode(dc, mode)) }
fn GetBkColor(dc: u64) -> u32 { kernel(|_| gdi::get_bk_color(dc)) }
fn GetTextColor(dc: u64) -> u32 { kernel(|_| gdi::get_text_color(dc)) }
fn GetBkMode(dc: u64) -> i32 { kernel(|_| gdi::get_bk_mode(dc)) }
fn GetTextAlign(dc: u64) -> u32 { kernel(|_| gdi::get_text_align(dc)) }
fn GetDCBrushColor(dc: u64) -> u32 { kernel(|_| gdi::get_dc_brush_color(dc)) }
fn GetDCPenColor(dc: u64) -> u32 { kernel(|_| gdi::get_dc_pen_color(dc)) }
fn GetMapMode(dc: u64) -> i32 { kernel(|_| gdi::get_map_mode(dc)) }
fn SetMapMode(dc: u64, mode: i32) -> i32 { kernel(|_| gdi::set_map_mode(dc, mode)) }
fn GetROP2(dc: u64) -> i32 { kernel(|_| gdi::get_rop2(dc)) }
fn SetROP2(dc: u64, mode: i32) -> i32 { kernel(|_| gdi::set_rop2(dc, mode)) }
fn GetStretchBltMode(dc: u64) -> i32 { kernel(|_| gdi::get_stretch_blt_mode(dc)) }
fn SetStretchBltMode(dc: u64, mode: i32) -> i32 { kernel(|_| gdi::set_stretch_blt_mode(dc, mode)) }
pub(crate) fn GdiFlush() -> i32 { kernel(|_| i32::from(gdi::flush())) }
pub(crate) fn GetDeviceCaps(dc: u64, index: i32) -> i32 {
    kernel(|_| {
        let (w, h) = rt::physical_output_size();
        gdi::get_device_caps(dc, index, w as i32, h as i32, crate::win64_runtime::effective_process_dpi() as i32)
    })
}

pub(crate) fn GetDC(hwnd: u64) -> u64 {
    kernel(|_| window_size(hwnd).map_or(0, |p| gdi::get_dc(hwnd, p.x, p.y)))
}
pub(crate) fn GetDCEx(hwnd: u64, rgn: u64, flags: u32) -> u64 {
    kernel(|_| window_size(hwnd).map_or(0, |p| gdi::get_dc_ex(hwnd, p.x, p.y, rgn, flags)))
}
pub(crate) fn GetWindowDC(hwnd: u64) -> u64 {
    kernel(|_| window_size(hwnd).map_or(0, |p| gdi::get_window_dc(hwnd, p.x, p.y)))
}
pub(crate) fn ReleaseDC(hwnd: u64, dc: u64) -> i32 {
    kernel(|_| {
        let ok = gdi::release_dc(hwnd, dc);
        if ok && hwnd != DESKTOP_WINDOW { present_window_surface(hwnd); }
        i32::from(ok)
    })
}
pub(crate) fn BeginPaint(hwnd: u64, ptr: u64) -> u64 {
    if ptr == 0 { return 0; }
    let hwnd = if hwnd == DESKTOP_WINDOW { 0 } else { hwnd };
    kernel(|teb| {
        let Some(p) = window_size(hwnd) else { return 0 };
        let mut ps = gdi::begin_paint(hwnd, p.x, p.y);
        if ps.hdc == 0 { return 0; }
        if let Some((area, erase)) = rt::update_rect(hwnd, true) {
            let handled = erase && rt::window_owner(hwnd).is_some_and(|(owner, _)| {
                let proc = rt::wndproc(hwnd);
                let msg = gdi::paint_message(owner.into(), rt::tid().into(), proc, teb, true, true, true);
                msg != 0 && callback(proc, [hwnd, msg.into(), ps.hdc, 0], teb) != 0
            });
            ps = gdi::apply_damage(ps, rect(area), erase, handled);
        }
        if !put(ptr, ps) {
            let Rect { left, top, right, bottom } = ps.area;
            rt::invalidate(hwnd, Some(WinRect { left, top, right, bottom }), ps.erase != 0);
            gdi::end_paint(hwnd, ps.hdc);
            return 0;
        }
        ps.hdc
    })
}
pub(crate) fn EndPaint(hwnd: u64, ptr: u64) -> i32 {
    kernel(|_| {
        let dc = get::<gdi::Paint>(ptr).map_or(0, |p| p.hdc);
        let ok = gdi::end_paint(hwnd, dc);
        if ok && hwnd != DESKTOP_WINDOW {
            present_window_surface(hwnd);
        }
        i32::from(ok)
    })
}
pub(crate) fn FillRect(dc: u64, ptr: u64, brush: u64) -> i32 {
    kernel(|_| {
        let Some(r) = get(ptr) else { return 0 };
        draw(dc, Present::OnRelease, |_| i32::from(gdi::fill_rect(dc, r, brush)))
    })
}
pub(crate) fn FrameRect(dc: u64, ptr: u64, brush: u64) -> i32 {
    kernel(|_| get(ptr).map_or(0, |r| draw_dc(dc, |_| gdi::frame_rect(dc, r, brush))))
}
fn InvertRect(dc: u64, ptr: u64) -> i32 {
    kernel(|_| get(ptr).map_or(0, |r| draw_dc(dc, |_| gdi::invert_rect(dc, r))))
}
fn Rectangle(dc: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    kernel(|_| draw_dc(dc, |_| gdi::rectangle(dc, Rect { left, top, right, bottom })))
}
fn RoundRect(dc: u64, left: i32, top: i32, right: i32, bottom: i32, x: i32, y: i32) -> i32 {
    kernel(|_| draw_dc(dc, |_| gdi::round_rect(dc, Rect { left, top, right, bottom }, Point { x, y })))
}
fn Ellipse(dc: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    kernel(|_| draw_dc(dc, |_| gdi::ellipse(dc, Rect { left, top, right, bottom })))
}
fn Polygon(dc: u64, ptr: u64, count: i32) -> i32 {
    kernel(|_| guest_array(ptr, count as u32).map_or(0, |pts| draw_dc(dc, |_| gdi::polygon(dc, &pts))))
}
pub(crate) fn InvalidateRect(hwnd: u64, ptr: u64, erase: i32) -> i32 {
    kernel(|_| {
        let area = get(ptr);
        if ptr != 0 && area.is_none() { return 0; }
        i32::from(rt::invalidate(hwnd, area, erase != 0))
    })
}
pub(crate) fn ValidateRect(hwnd: u64, ptr: u64) -> i32 {
    kernel(|_| {
        let area = get(ptr);
        if ptr != 0 && area.is_none() { return 0; }
        i32::from(rt::validate(hwnd, area))
    })
}
pub(crate) fn UpdateWindow(hwnd: u64) -> i32 { kernel(|teb| update_window(hwnd, teb)) }
}

fn base_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_gdi_exports!(native_address, dll, name)
}

pub(crate) fn resolve_gdi_symbol(dll: &str, name: &str) -> Option<u64> {
    let dll = aluminos_win64::extended_abi::canonical_system_dll(dll);
    if let Some(addr) = base_symbol(dll, name) {
        return Some(addr);
    }
    native_address!(dll, name,
        "gdi32" | "gdi32full" => {
            "CreateBrushIndirect" => CreateBrushIndirect,
            "CreatePenIndirect" => CreatePenIndirect,
            "CreateFontIndirectA" => text::CreateFontIndirectA,
            "CreateFontIndirectW" => text::CreateFontIndirectW,
            "GetTextMetricsA" => text::GetTextMetricsA,
            "GetTextMetricsW" => text::GetTextMetricsW,
            "TextOutA" => text::TextOutA,
            "GetTextAlign" => GetTextAlign,
            "GetTextColor" => GetTextColor,
            "GetBkColor" => GetBkColor,
            "GetBkMode" => GetBkMode,
            "GetDCBrushColor" => GetDCBrushColor,
            "GetDCPenColor" => GetDCPenColor,
            "GetCurrentPositionEx" => region::GetCurrentPositionEx,
            "GetWindowOrgEx" => region::GetWindowOrgEx,
            "SetWindowOrgEx" => region::SetWindowOrgEx,
            "GetMapMode" => GetMapMode,
            "SetMapMode" => SetMapMode,
            "GetROP2" => GetROP2,
            "SetROP2" => SetROP2,
            "GetStretchBltMode" => GetStretchBltMode,
            "SetStretchBltMode" => SetStretchBltMode,
            "Rectangle" => Rectangle,
            "RoundRect" => RoundRect,
            "Ellipse" => Ellipse,
            "Polygon" => Polygon,
            "FillRgn" => region::FillRgn,
            "PaintRgn" => region::PaintRgn,
            "FrameRgn" => region::FrameRgn,
            "InvertRgn" => region::InvertRgn,
        },
        "user32" => {
            "DrawTextA" => text::DrawTextA,
            "FrameRect" => FrameRect,
            "InvertRect" => InvertRect,
        },
    )
}

fn paint_children(hwnd: u64) {
    let r = wd::wwd_client_rect(hwnd);
    let view = wd::wwd_view(hwnd, r.bottom, 19);
    if view.edit == 0 || !valid_size(r.right, r.bottom) { return; }
    let dc = gdi::begin_paint(hwnd, r.right, r.bottom).hdc;
    if dc == 0 { return; }
    let background = gdi::get_stock_object(0);
    gdi::fill_rect(dc, Rect { right: r.right, bottom: r.bottom, ..Rect::default() }, background);
    gdi::set_bk_mode(dc, 1);
    let emit = |x, y, line: &[u16]| {
        text::out(dc, x, y, 0, 0, line.as_ptr() as u64, line.len() as u32, 0, true)
    };
    let mut line = [0u16; 1024];
    if view.menu != 0 {
        let n = crate::win64_extended::menu_titles(view.menu, &mut line);
        if n > 0 { emit(8, 2, &line[..n]); }
    }
    if view.status != 0 {
        let brush = gdi::create_solid_brush(0xf0f0f0);
        gdi::fill_rect(dc, Rect { top: view.bottom, right: r.right, bottom: r.bottom, ..Rect::default() }, brush);
        gdi::delete_object(brush);
        let n = wd::wwd_control(0, view.status, 0x10002, 0, 0, wd::Rect::default(), &[], &mut line).value;
        emit(8, view.bottom + 2, &line[..n as usize]);
    }
    if view.font != 0 { gdi::select_object(dc, view.font); }
    let step = text::metrics(dc).map_or(19, |m| m.0 + 2);
    let mut draw_line = text::paint_lines(dc);
    let view = wd::wwd_view(hwnd, r.bottom, step);
    for row in 0..view.rows {
        let n = wd::wwd_control(0, view.edit, 0x10000, row as u64, 0, wd::Rect::default(), &[], &mut line).value;
        if n > 0 { draw_line(view.left, view.top + view.step * row as i32, &line[..n as usize]); }
    }
    gdi::end_paint(hwnd, dc);
}
