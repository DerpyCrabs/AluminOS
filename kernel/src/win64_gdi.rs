//! Win64 GDI32 & USER32 2D Surface / Software Blitter ABI bridge backed by `aluminos_win64::gdi`.
//! Window surfaces enter the compositor through the software frame queue.
#![forbid(unsafe_code)]
#![allow(non_snake_case)]
#![allow(dead_code)]

pub(crate) mod region;
pub(crate) mod text;

use crate::arch::win64::win64_fn;
use crate::win64_extended::{callback, copy, get, kernel, put, read_bytes};
use crate::win64_runtime::cp2077 as rt;
use alloc::{vec, vec::Vec};
use aluminos_win64::gdi::{
    ASPECTX, ASPECTXY, ASPECTY, BI_BITFIELDS, BI_RGB, BITMAP, BITMAPINFOHEADER, BITSPIXEL,
    CLR_INVALID, COLORRES, DESKTOPHORZRES, DESKTOPVERTRES, DIBSECTION, DRIVERVERSION,
    DT_RASDISPLAY, DeleteObjectOutcome, DibSectionMeta, GdiObjectInfo, GdiState, HORZRES,
    HORZSIZE, LOGBRUSH, LOGFONTA, LOGFONTW, LOGPEN, LOGPIXELSX, LOGPIXELSY, MAX_SURFACE_DIM, NUMCOLORS, PLANES,
    PAINTSTRUCT, RASTERCAPS, RECT, RGBQUAD, SIZEPALETTE, SurfaceTarget, TECHNOLOGY, VERTRES,
    VERTSIZE, VREFRESH, WM_PAINT, WindowSurfaceSnapshot, default_bitfields_for_bpp,
    dib_row_stride, get_dibits_from_surface, set_dibits_to_surface, stretch_dibits_to_surface,
    validate_surface_dims,
};
use aluminos_win64::window::{DESKTOP_WINDOW, WinRect};
use core::mem::size_of;
use spin::Mutex;

const MAX_DIB_TRANSFER_BYTES: usize = 64 * 1024 * 1024;

static GDI_STATE: Mutex<Option<GdiState>> = Mutex::new(None);

pub(crate) fn window_from_dc(hdc: u64) -> u64 {
    with_gdi(|gdi| gdi.window_from_dc(hdc).unwrap_or(0))
}

pub(crate) fn forget_window(hwnd: u64) {
    if let Some(gdi) = GDI_STATE.lock().as_mut() { gdi.forget_window(hwnd); }
}

pub(crate) fn update_window(hwnd: u64, teb: u64) -> i32 {
    let Some((owner, _)) = rt::window_owner(hwnd) else { return 0 };
    if rt::update_rect(hwnd, false).is_some() && rt::window_visible(hwnd) {
        let proc = rt::wndproc(hwnd);
        if proc != 0 && owner == rt::tid() && teb != 0 {
            crate::win64_runtime::call_wndproc(proc, hwnd, WM_PAINT, 0, 0, teb);
        }
    }
    1
}

fn with_gdi<R>(f: impl FnOnce(&mut GdiState) -> R) -> R {
    let mut guard = GDI_STATE.lock();
    let state = guard.get_or_insert_with(GdiState::new);
    f(state)
}

/// Resets per-process Win64 GDI state and frees any `CreateDIBSection` guest allocations.
pub(crate) fn reset_process() {
    let dib_ptrs = {
        let mut guard = GDI_STATE.lock();
        guard
            .as_mut()
            .map(GdiState::reset_and_drain_dib_pointers)
            .unwrap_or_default()
    };
    for ptr in dib_ptrs {
        if ptr != 0 {
            let _ = rt::free(ptr);
        }
    }
}

/// Returns the latest canonical top-down BGRA32 surface for `hwnd`, ready for presentation.
pub(crate) fn snapshot_window_surface(hwnd: u64) -> Option<WindowSurfaceSnapshot> {
    let guard = GDI_STATE.lock();
    guard.as_ref()?.snapshot_window_surface(hwnd)
}

pub(crate) fn present_window_surface(hwnd: u64) {
    if hwnd == 0 {
        return;
    }
    let Some((native_id, pos)) = rt::visible_native_window(hwnd) else { return };
    if rt::has_gpu_surface(native_id) {
        return;
    }
    let drawn = GDI_STATE.lock().as_ref().is_some_and(|g| g.window_surface_drawn(hwnd));
    if !drawn {
        return;
    }
    if let Some(snap) = snapshot_window_surface(hwnd) {
        crate::desktop_window::publish_software_frame(
            native_id,
            aluminos_scene::Rect { x:pos.x, y:pos.y, width:snap.width, height:snap.height },
            snap.bgra,
        );
    }
}

// ---------------------------------------------------------------------------
// Safe Guest Memory & Window Sizing Helpers
// ---------------------------------------------------------------------------

fn read_guest_bytes(address: u64, dst: &mut [u8]) -> bool {
    if dst.is_empty() {
        return true;
    }
    if address == 0 {
        return false;
    }
    let mut offset = 0usize;
    let chunks = dst.len() / 8;
    for _ in 0..chunks {
        let Some(word) = get::<u64>(address.wrapping_add(offset as u64)) else {
            return false;
        };
        dst[offset..offset + 8].copy_from_slice(&word.to_ne_bytes());
        offset += 8;
    }
    if offset < dst.len() {
        return read_bytes(address.wrapping_add(offset as u64), &mut dst[offset..]);
    }
    true
}

fn resolve_window_size(hwnd: u64) -> (u32, u32) {
    if hwnd != 0 {
        let mut wr = WinRect::default();
        if rt::rect(hwnd, &mut wr) != 0 {
            let w = wr.right.saturating_sub(wr.left);
            let h = wr.bottom.saturating_sub(wr.top);
            if w > 0 && h > 0 {
                return (
                    (w as u32).min(MAX_SURFACE_DIM),
                    (h as u32).min(MAX_SURFACE_DIM),
                );
            }
        }
    }
    let (pw, ph) = rt::physical_output_size();
    let w = if pw > 0 { pw } else { 1280 };
    let h = if ph > 0 { ph } else { 720 };
    (w.min(MAX_SURFACE_DIM), h.min(MAX_SURFACE_DIM))
}

fn read_bitmap_info(lpbmi: u64) -> Option<(BITMAPINFOHEADER, [u32; 3], Vec<RGBQUAD>)> {
    if lpbmi == 0 {
        return None;
    }
    let hdr = get::<BITMAPINFOHEADER>(lpbmi)?;
    if hdr.biSize < size_of::<BITMAPINFOHEADER>() as u32 {
        return None;
    }
    let bitfields = if hdr.biCompression == BI_BITFIELDS {
        let r = get::<u32>(lpbmi.wrapping_add(40)).unwrap_or(0);
        let g = get::<u32>(lpbmi.wrapping_add(44)).unwrap_or(0);
        let b = get::<u32>(lpbmi.wrapping_add(48)).unwrap_or(0);
        [r, g, b]
    } else {
        default_bitfields_for_bpp(hdr.biBitCount)
    };
    let mut palette = Vec::new();
    if hdr.biBitCount > 0 && hdr.biBitCount <= 8 {
        let max_entries = 1usize << hdr.biBitCount;
        let count = if hdr.biClrUsed != 0 {
            (hdr.biClrUsed as usize).min(max_entries)
        } else {
            max_entries
        };
        let pal_base = lpbmi.wrapping_add(u64::from(hdr.biSize));
        palette.reserve(count);
        for i in 0..count {
            let entry = get::<RGBQUAD>(pal_base.wrapping_add((i * size_of::<RGBQUAD>()) as u64))
                .unwrap_or_default();
            palette.push(entry);
        }
    }
    Some((hdr, bitfields, palette))
}

fn sync_bitmap_dib_from_guest(gdi: &mut GdiState, hbm: u64) {
    sync_bitmap(gdi,hbm,false)
}

fn sync_bitmap(gdi:&mut GdiState,hbm:u64,alpha:bool) {
    let Some(meta) = gdi
        .bitmaps
        .get(&hbm)
        .and_then(|b| b.surface.dib_meta.clone())
    else {
        return;
    };
    if meta.bits_ptr == 0 || meta.byte_len == 0 || meta.byte_len > MAX_DIB_TRANSFER_BYTES {
        return;
    }
    let mut buf = vec![0u8; meta.byte_len];
    if read_guest_bytes(meta.bits_ptr, &mut buf)
        && let Some(entry) = gdi.bitmaps.get_mut(&hbm)
    {
        let _ = entry.surface.sync_from_dib_bytes(&buf);
        if alpha && meta.bpp==32 && meta.compression != BI_RGB {
            let surface=&mut entry.surface;
            for (y,row) in surface.pixels.chunks_exact_mut(surface.width as usize).enumerate() {
                let index=if meta.top_down {y} else {surface.height as usize-1-y};
                for (p,bytes) in row.iter_mut().zip(buf[index*meta.stride..].chunks_exact(4)) {
                    *p=(*p & 0x00ff_ffff)|(u32::from(bytes[3])<<24);
                }
            }
        }
    }
}

fn sync_bitmap_dib_to_guest(gdi: &GdiState, hbm: u64) {
    let Some(entry) = gdi.bitmaps.get(&hbm) else {
        return;
    };
    let Some(meta) = entry.surface.dib_meta.as_ref() else {
        return;
    };
    if meta.bits_ptr == 0 || meta.byte_len == 0 || meta.byte_len > MAX_DIB_TRANSFER_BYTES {
        return;
    }
    let mut buf = vec![0u8; meta.byte_len];
    if entry.surface.sync_to_dib_bytes(&mut buf) {
        let _ = copy(meta.bits_ptr, &buf);
    }
}

fn sync_dc_dib_from_guest(gdi: &mut GdiState, hdc: u64) {
    if let Some((hbm, _)) = gdi.dc_dib_meta(hdc) {
        sync_bitmap_dib_from_guest(gdi, hbm);
    }
}

fn sync_dc_dib_to_guest(gdi: &GdiState, hdc: u64) {
    if let Some((hbm, _)) = gdi.dc_dib_meta(hdc) {
        sync_bitmap_dib_to_guest(gdi, hbm);
    }
}

pub(crate) fn draw_dc(hdc: u64, draw: impl FnOnce(&mut GdiState) -> bool) -> i32 {
        let (ok, present) = with_gdi(|gdi| {
        sync_dc_dib_from_guest(gdi, hdc);
        if !draw(gdi) {
            return (false, None);
        }
        sync_dc_dib_to_guest(gdi, hdc);
        let window = match gdi.dc_target(hdc) {
            Some(SurfaceTarget::Window(w)) if w != 0 && !gdi.dcs[&hdc].for_paint => Some(w),
            _ => None,
        };
        (true, window)
    });
    if let Some(hwnd) = present {
        present_window_surface(hwnd);
    }
    i32::from(ok)
}

pub(crate) fn move_to(hdc: u64, x: i32, y: i32, previous: u64) -> u32 {
    with_gdi(|gdi| {
        let Some((a, b)) = gdi.move_to(hdc, x, y) else {
            return 0;
        };
        u32::from(previous == 0 || put(previous, [a, b]))
    })
}

pub(crate) fn bitmap(w: i32, h: i32, planes: u32, depth: u32, bits: u64) -> u64 {
    if planes != 1 || validate_surface_dims(w as u32, h as u32).is_none() {
        return 0;
    }
    let Ok(bpp) = u16::try_from(depth) else {
        return 0;
    };
    let Some(stride) = GdiState::bitmap_stride(w, bpp) else {
        return 0;
    };
    let mut raw = Vec::new();
    if bits != 0 {
        let len = stride * h as usize;
        if len > MAX_DIB_TRANSFER_BYTES {
            return 0;
        }
        raw.resize(len, 0);
        if !read_guest_bytes(bits, &mut raw) {
            return 0;
        }
    }
    with_gdi(|gdi| gdi.create_bitmap(w, h, bpp, (bits != 0).then_some(raw.as_slice())))
}

pub(crate) fn dibitmap(hdc: u64, header: u64, init: u32, bits: u64, info: u64, usage: u32) -> u64 {
    let Some(hdr) = get::<BITMAPINFOHEADER>(header) else {
        return 0;
    };
    let w = hdr.biWidth;
    let h = hdr.biHeight.unsigned_abs();
    if hdr.biSize < 40 || hdr.biPlanes != 1 || validate_surface_dims(w as u32, h).is_none() {
        return 0;
    }
    if init & 4 == 0 {
        return with_gdi(|gdi| gdi.create_compatible_bitmap(hdc, w, h as i32));
    }
    let Some((src, masks, palette)) = read_bitmap_info(info) else {
        return 0;
    };
    if usage != 0
        || src.biWidth != w
        || src.biHeight.unsigned_abs() != h
        || !matches!(src.biCompression, BI_RGB | BI_BITFIELDS)
        || !matches!(src.biBitCount, 1 | 4 | 8 | 16 | 24 | 32)
    {
        return 0;
    }
    let Some(stride) = dib_row_stride(w as u32, src.biBitCount) else {
        return 0;
    };
    let len = stride * h as usize;
    if len > MAX_DIB_TRANSFER_BYTES {
        return 0;
    }
    let mut raw = vec![0; len];
    if !read_guest_bytes(bits, &mut raw) {
        return 0;
    }
    with_gdi(|gdi| {
        let handle = gdi.create_compatible_bitmap(hdc, w, h as i32);
        let Some(entry) = gdi.bitmaps.get_mut(&handle) else {
            return 0;
        };
        if set_dibits_to_surface(
            &mut entry.surface,
            0,
            0,
            w as u32,
            h,
            0,
            0,
            0,
            h,
            &raw,
            &src,
            masks,
            &palette,
        ) != h as i32
        {
            gdi.delete_object(handle);
            return 0;
        }
        handle
    })
}

pub(crate) fn copy_bitmap(h: u64, cx: i32, cy: i32) -> u64 {
    with_gdi(|gdi| {
        sync_bitmap_dib_from_guest(gdi, h);
        let Some(src) = gdi.bitmaps.get(&h) else {
            return 0;
        };
        let sw = src.surface.width;
        let sh = src.surface.height;
        let dw = if cx > 0 { cx as u32 } else { sw };
        let dh = if cy > 0 { cy as u32 } else { sh };
        if validate_surface_dims(dw, dh).is_none() || sw == 0 || sh == 0 {
            return 0;
        }
        let src_pixels = src.surface.pixels.clone();
        let handle = gdi.create_bitmap(dw as i32, dh as i32, 32, None);
        let Some(dst) = gdi.bitmaps.get_mut(&handle) else {
            return 0;
        };
        for y in 0..dh {
            let sy = ((u64::from(y) * u64::from(sh)) / u64::from(dh)).min(u64::from(sh - 1)) as usize;
            let dst_row = y as usize * dw as usize;
            let src_row = sy * sw as usize;
            for x in 0..dw {
                let sx = ((u64::from(x) * u64::from(sw)) / u64::from(dw)).min(u64::from(sw - 1)) as usize;
                dst.surface.pixels[dst_row + x as usize] = src_pixels[src_row + sx];
            }
        }
        handle
    })
}

pub(crate) fn transfer(hdc:u64,d:[i32;4],source:u64,s:[i32;4],op:aluminos_win64::gdi::Transfer)->i32 {
    use aluminos_win64::gdi::Transfer;
    let (ok,present)=with_gdi(|gdi|{
        if let Some((bitmap,_))=gdi.dc_dib_meta(source) {
            sync_bitmap(gdi,bitmap,matches!(op,Transfer::Alpha{per_pixel:true,..}));
        }
        if hdc!=source {sync_dc_dib_from_guest(gdi,hdc);}
        let ok=gdi.transfer(hdc,d,source,s,op);
        if ok {sync_dc_dib_to_guest(gdi,hdc);}
        let present=match gdi.dc_target(hdc) {
            Some(SurfaceTarget::Window(w)) if ok && w!=0 => Some(w),
            _=>None,
        };
        (ok,present)
    });
    if let Some(w)=present {present_window_surface(w);}
    i32::from(ok)
}

fn get_object_impl(h: u64, c: i32, pv: u64, wide: bool) -> i32 {
    kernel(|_| {
        let want_dib = pv != 0 && c >= size_of::<DIBSECTION>() as i32;
        let info = with_gdi(|gdi| gdi.get_object_info(h, want_dib));
        let Some(info) = info else {
            return 0;
        };
        match info {
            GdiObjectInfo::Font(font) => {
                let sz = if wide { size_of::<LOGFONTW>() } else { size_of::<LOGFONTA>() } as i32;
                if pv == 0 {
                    return sz;
                }
                if c < sz {
                    return 0;
                }
                let written = if wide { put(pv, font) } else { put(pv, font.ansi()) };
                if written { sz } else { 0 }
            }
            GdiObjectInfo::Bitmap(bm) => {
                let sz = size_of::<BITMAP>() as i32;
                if pv == 0 {
                    return sz;
                }
                if c < sz {
                    return 0;
                }
                if put(pv, bm) { sz } else { 0 }
            }
            GdiObjectInfo::DibSection(ds) => {
                let sz = size_of::<DIBSECTION>() as i32;
                if pv == 0 {
                    return sz;
                }
                if c < sz {
                    return 0;
                }
                if put(pv, ds) { sz } else { 0 }
            }
            GdiObjectInfo::Brush(lb) => {
                let sz = size_of::<LOGBRUSH>() as i32;
                if pv == 0 {
                    return sz;
                }
                if c < sz {
                    return 0;
                }
                if put(pv, lb) { sz } else { 0 }
            }
            GdiObjectInfo::Pen(lp) => {
                let sz = size_of::<LOGPEN>() as i32;
                if pv == 0 {
                    return sz;
                }
                if c < sz {
                    return 0;
                }
                if put(pv, lp) { sz } else { 0 }
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Win64 GDI32 & USER32 ABI Exports
// ---------------------------------------------------------------------------

win64_fn! {
// --- gdi32.dll ---

pub(crate) fn CreateCompatibleDC(hdc: u64) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.create_compatible_dc(hdc)))
}

pub(crate) fn DeleteDC(hdc: u64) -> i32 {
    kernel(|_| i32::from(with_gdi(|gdi| gdi.delete_dc(hdc))))
}

pub(crate) fn CreateCompatibleBitmap(hdc: u64, cx: i32, cy: i32) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.create_compatible_bitmap(hdc, cx, cy)))
}

pub(crate) fn CreateDIBSection(
    _hdc: u64,
    pbmi: u64,
    _usage: u32,
    ppvBits: u64,
    _hSection: u64,
    _offset: u32,
) -> u64 {
    kernel(|_| {
        let Some((hdr, bitfields, palette)) = read_bitmap_info(pbmi) else {
            return 0;
        };
        if hdr.biWidth <= 0 || hdr.biHeight == 0 {
            return 0;
        }
        let width = hdr.biWidth as u32;
        let height = hdr.biHeight.unsigned_abs();
        let top_down = hdr.biHeight < 0;
        if validate_surface_dims(width, height).is_none() {
            return 0;
        }
        if !matches!(hdr.biBitCount, 1 | 4 | 8 | 16 | 24 | 32) {
            return 0;
        }
        let Some(stride) = dib_row_stride(width, hdr.biBitCount) else {
            return 0;
        };
        let Some(byte_len) = stride.checked_mul(height as usize) else {
            return 0;
        };
        if byte_len == 0 || byte_len > MAX_DIB_TRANSFER_BYTES {
            return 0;
        }
        let bits_ptr = rt::alloc(byte_len, true);
        if bits_ptr == 0 {
            return 0;
        }
        let meta = DibSectionMeta {
            bits_ptr,
            byte_len,
            stride,
            bpp: hdr.biBitCount,
            compression: hdr.biCompression,
            bitfields,
            palette,
            top_down,
        };
        let hbm = with_gdi(|gdi| gdi.create_dib_section(width, height, meta));
        if hbm == 0 {
            let _ = rt::free(bits_ptr);
            return 0;
        }
        if ppvBits != 0 {
            let _ = put(ppvBits, bits_ptr);
        }
        hbm
    })
}

pub(crate) fn SelectObject(hdc: u64, h: u64) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.select_object(hdc, h)))
}

pub(crate) fn DeleteObject(ho: u64) -> i32 {
    kernel(|_| {
        let outcome = with_gdi(|gdi| gdi.delete_object(ho));
        match outcome {
            DeleteObjectOutcome::NotFound => 0,
            DeleteObjectOutcome::StockProtected => 1,
            DeleteObjectOutcome::Deleted { dib_bits_ptr } => {
                if let Some(ptr) = dib_bits_ptr
                    && ptr != 0
                {
                    let _ = rt::free(ptr);
                }
                1
            }
        }
    })
}

pub(crate) fn GetObjectA(h: u64, c: i32, pv: u64) -> i32 {
    get_object_impl(h, c, pv, false)
}

pub(crate) fn GetObjectW(h: u64, c: i32, pv: u64) -> i32 {
    get_object_impl(h, c, pv, true)
}

pub(crate) fn GetCurrentObject(hdc: u64, obj_type: u32) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.get_current_object(hdc, obj_type)))
}

pub(crate) fn GetObjectType(h: u64) -> u32 {
    kernel(|_| with_gdi(|gdi| gdi.get_object_type(h)))
}

pub(crate) fn BitBlt(
    hdc: u64,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    hdcSrc: u64,
    x1: i32,
    y1: i32,
    rop: u32,
) -> i32 {
    kernel(|_| transfer(hdc,[x,y,cx,cy],hdcSrc,[x1,y1,cx,cy],aluminos_win64::gdi::Transfer::Raster(rop)))
}

pub(crate) fn StretchBlt(
    hdcDest: u64,
    xDest: i32,
    yDest: i32,
    wDest: i32,
    hDest: i32,
    hdcSrc: u64,
    xSrc: i32,
    ySrc: i32,
    wSrc: i32,
    hSrc: i32,
    rop: u32,
) -> i32 {
    kernel(|_| transfer(hdcDest,[xDest,yDest,wDest,hDest],hdcSrc,[xSrc,ySrc,wSrc,hSrc],
        aluminos_win64::gdi::Transfer::Raster(rop)))
}

pub(crate) fn StretchDIBits(
    hdc: u64,
    xDest: i32,
    yDest: i32,
    destWidth: i32,
    destHeight: i32,
    xSrc: i32,
    ySrc: i32,
    srcWidth: i32,
    srcHeight: i32,
    lpBits: u64,
    lpbmi: u64,
    _iUsage: u32,
    rop: u32,
) -> i32 {
    kernel(|_| {
        let Some((hdr, bitfields, palette)) = read_bitmap_info(lpbmi) else {
            return 0;
        };
        if hdr.biWidth <= 0 || hdr.biHeight == 0 {
            return 0;
        }
        let dib_w = hdr.biWidth as u32;
        let dib_h = hdr.biHeight.unsigned_abs();
        if validate_surface_dims(dib_w, dib_h).is_none() {
            return 0;
        }
        let Some(stride) = dib_row_stride(dib_w, hdr.biBitCount) else {
            return 0;
        };
        let Some(total_bytes) = stride.checked_mul(dib_h as usize) else {
            return 0;
        };
        if total_bytes > MAX_DIB_TRANSFER_BYTES {
            return 0;
        }
        let mut raw = vec![0u8; total_bytes];
        if lpBits != 0 && !read_guest_bytes(lpBits, &mut raw) {
            return 0;
        }
        let (lines, present_hwnd) = with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hdc);
            let Some(target) = gdi.dc_target(hdc) else {
                return (0, None);
            };
            let pat_color = gdi.dc_brush_color(hdc).unwrap_or(0x00FF_FFFF);
            let lines = if let Some(dst) = gdi.surface_mut(target) {
                stretch_dibits_to_surface(
                    dst, xDest, yDest, destWidth, destHeight, xSrc, ySrc, srcWidth, srcHeight,
                    &raw, &hdr, bitfields, &palette, rop, pat_color,
                )
            } else {
                0
            };
            let mut present_hwnd = None;
            if lines > 0 {
                if let SurfaceTarget::Window(hwnd) = target {
                    gdi.bump_window_generation(hwnd);
                    if hwnd != 0 {
                        present_hwnd = Some(hwnd);
                    }
                }
                sync_dc_dib_to_guest(gdi, hdc);
            }
            (lines, present_hwnd)
        });
        if let Some(hwnd) = present_hwnd {
            present_window_surface(hwnd);
        }
        lines
    })
}

pub(crate) fn SetDIBitsToDevice(
    hdc: u64,
    xDest: i32,
    yDest: i32,
    w: u32,
    h: u32,
    xSrc: i32,
    ySrc: i32,
    startScan: u32,
    cLines: u32,
    lpvBits: u64,
    lpbmi: u64,
    _colorUse: u32,
) -> i32 {
    if lpvBits == 0 || cLines == 0 {
        return 0;
    }
    kernel(|_| {
        let Some((hdr, bitfields, palette)) = read_bitmap_info(lpbmi) else {
            return 0;
        };
        if hdr.biWidth <= 0 || hdr.biHeight == 0 {
            return 0;
        }
        let dib_w = hdr.biWidth as u32;
        let dib_h = hdr.biHeight.unsigned_abs();
        if validate_surface_dims(dib_w, dib_h).is_none() {
            return 0;
        }
        let Some(stride) = dib_row_stride(dib_w, hdr.biBitCount) else {
            return 0;
        };
        let clamped_lines = cLines.min(dib_h);
        let Some(total_bytes) = stride.checked_mul(clamped_lines as usize) else {
            return 0;
        };
        if total_bytes > MAX_DIB_TRANSFER_BYTES {
            return 0;
        }
        let mut raw = vec![0u8; total_bytes];
        if !read_guest_bytes(lpvBits, &mut raw) {
            return 0;
        }
        let (lines, present_hwnd) = with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hdc);
            let Some(target) = gdi.dc_target(hdc) else {
                return (0, None);
            };
            let lines = if let Some(dst) = gdi.surface_mut(target) {
                set_dibits_to_surface(
                    dst, xDest, yDest, w, h, xSrc, ySrc, startScan, clamped_lines, &raw, &hdr,
                    bitfields, &palette,
                )
            } else {
                0
            };
            let mut present_hwnd = None;
            if lines > 0 {
                if let SurfaceTarget::Window(hwnd) = target {
                    gdi.bump_window_generation(hwnd);
                    if hwnd != 0 {
                        present_hwnd = Some(hwnd);
                    }
                }
                sync_dc_dib_to_guest(gdi, hdc);
            }
            (lines, present_hwnd)
        });
        if let Some(hwnd) = present_hwnd {
            present_window_surface(hwnd);
        }
        lines
    })
}

pub(crate) fn GetDIBits(
    _hdc: u64,
    hbm: u64,
    start: u32,
    cLines: u32,
    lpvBits: u64,
    lpbmi: u64,
    _usage: u32,
) -> i32 {
    if lpbmi == 0 {
        return 0;
    }
    kernel(|_| {
        let Some((mut hdr, bitfields, palette)) = read_bitmap_info(lpbmi) else {
            return 0;
        };
        with_gdi(|gdi| {
            sync_bitmap_dib_from_guest(gdi, hbm);
            let Some(entry) = gdi.bitmaps.get(&hbm) else {
                return 0;
            };
            let surf = &entry.surface;
            // Query mode (lpvBits == NULL): populate BITMAPINFOHEADER and return non-zero.
            if lpvBits == 0 {
                let bpp = if hdr.biBitCount == 0 {
                    entry.bpp
                } else {
                    hdr.biBitCount
                };
                let stride = dib_row_stride(surf.width, bpp).unwrap_or(0);
                hdr.biWidth = surf.width as i32;
                hdr.biHeight = if hdr.biHeight < 0 {
                    -(surf.height as i32)
                } else {
                    surf.height as i32
                };
                hdr.biPlanes = 1;
                hdr.biBitCount = bpp;
                hdr.biCompression = BI_RGB;
                hdr.biSizeImage = stride.saturating_mul(surf.height as usize).min(u32::MAX as usize) as u32;
                let _ = put(lpbmi, hdr);
                return 1;
            }
            if cLines == 0 {
                return 0;
            }
            let out_w = if hdr.biWidth > 0 {
                hdr.biWidth as u32
            } else {
                surf.width
            };
            let bpp = if hdr.biBitCount == 0 { 32 } else { hdr.biBitCount };
            let Some(stride) = dib_row_stride(out_w, bpp) else {
                return 0;
            };
            let clamped_lines = cLines.min(surf.height);
            let Some(total_bytes) = stride.checked_mul(clamped_lines as usize) else {
                return 0;
            };
            if total_bytes > MAX_DIB_TRANSFER_BYTES {
                return 0;
            }
            let mut out = vec![0u8; total_bytes];
            let copied = get_dibits_from_surface(
                surf, start, clamped_lines, &mut out, &hdr, bitfields, &palette,
            );
            if copied > 0 {
                let written_bytes = (copied as usize).saturating_mul(stride).min(out.len());
                if !copy(lpvBits, &out[..written_bytes]) {
                    return 0;
                }
            }
            copied
        })
    })
}

pub(crate) fn SetDIBits(
    _hdc: u64,
    hbm: u64,
    start: u32,
    cLines: u32,
    lpBits: u64,
    lpbmi: u64,
    _colorUse: u32,
) -> i32 {
    if lpBits == 0 || lpbmi == 0 || cLines == 0 {
        return 0;
    }
    kernel(|_| {
        let Some((hdr, bitfields, palette)) = read_bitmap_info(lpbmi) else {
            return 0;
        };
        if hdr.biWidth <= 0 || hdr.biHeight == 0 {
            return 0;
        }
        let dib_w = hdr.biWidth as u32;
        let dib_h = hdr.biHeight.unsigned_abs();
        if validate_surface_dims(dib_w, dib_h).is_none() {
            return 0;
        }
        let Some(stride) = dib_row_stride(dib_w, hdr.biBitCount) else {
            return 0;
        };
        let clamped_lines = cLines.min(dib_h);
        let Some(total_bytes) = stride.checked_mul(clamped_lines as usize) else {
            return 0;
        };
        if total_bytes > MAX_DIB_TRANSFER_BYTES {
            return 0;
        }
        let mut raw = vec![0u8; total_bytes];
        if !read_guest_bytes(lpBits, &mut raw) {
            return 0;
        }
        with_gdi(|gdi| {
            sync_bitmap_dib_from_guest(gdi, hbm);
            let lines = if let Some(entry) = gdi.bitmaps.get_mut(&hbm) {
                let w = entry.surface.width;
                let h = entry.surface.height;
                set_dibits_to_surface(
                    &mut entry.surface, 0, 0, w, h, 0, 0, start, clamped_lines, &raw, &hdr,
                    bitfields, &palette,
                )
            } else {
                0
            };
            if lines > 0 {
                sync_bitmap_dib_to_guest(gdi, hbm);
            }
            lines
        })
    })
}

pub(crate) fn PatBlt(hdc: u64, x: i32, y: i32, w: i32, h: i32, rop: u32) -> i32 {
    kernel(|_| {
        with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hdc);
            let ok = gdi.pat_blt(hdc, x, y, w, h, rop);
            if ok {
                sync_dc_dib_to_guest(gdi, hdc);
            }
            i32::from(ok)
        })
    })
}

pub(crate) fn CreateSolidBrush(color: u32) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.create_solid_brush(color)))
}

pub(crate) fn CreatePen(iStyle: i32, cWidth: i32, color: u32) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.create_pen(iStyle, cWidth, color)))
}

pub(crate) fn GetStockObject(i: i32) -> u64 {
    kernel(|_| with_gdi(|gdi| gdi.get_stock_object(i)))
}

pub(crate) fn SetPixel(hdc: u64, x: i32, y: i32, color: u32) -> u32 {
    kernel(|_| {
        with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hdc);
            let res = gdi.set_pixel_dc(hdc, x, y, color);
            if res != CLR_INVALID {
                sync_dc_dib_to_guest(gdi, hdc);
            }
            res
        })
    })
}

pub(crate) fn GetPixel(hdc: u64, x: i32, y: i32) -> u32 {
    kernel(|_| {
        with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hdc);
            gdi.get_pixel_dc(hdc, x, y)
        })
    })
}

pub(crate) fn SetBkColor(hdc: u64, color: u32) -> u32 {
    kernel(|_| with_gdi(|gdi| gdi.set_bk_color(hdc, color)))
}

pub(crate) fn SetTextColor(hdc: u64, color: u32) -> u32 {
    kernel(|_| with_gdi(|gdi| gdi.set_text_color(hdc, color)))
}

pub(crate) fn SetBkMode(hdc: u64, mode: i32) -> i32 {
    kernel(|_| with_gdi(|gdi| gdi.set_bk_mode(hdc, mode)))
}

pub(crate) fn GdiFlush() -> i32 {
    1
}

pub(crate) fn GetDeviceCaps(hdc: u64, index: i32) -> i32 {
    kernel(|_| {
        let (pw, ph) = rt::physical_output_size();
        let (w, h) = with_gdi(|gdi| {
            if let Some(target) = gdi.dc_target(hdc)
                && let Some(surf) = gdi.surface(target)
                && matches!(target, SurfaceTarget::Bitmap(_))
            {
                return (surf.width, surf.height);
            }
            let dw = if pw > 0 { pw } else { 1280 };
            let dh = if ph > 0 { ph } else { 720 };
            (dw, dh)
        });
        match index {
            DRIVERVERSION => 0x4000,
            TECHNOLOGY => DT_RASDISPLAY,
            HORZSIZE => ((u64::from(w) * 254) / 960).max(1) as i32,
            VERTSIZE => ((u64::from(h) * 254) / 960).max(1) as i32,
            HORZRES | DESKTOPHORZRES => w as i32,
            VERTRES | DESKTOPVERTRES => h as i32,
            BITSPIXEL => 32,
            PLANES => 1,
            NUMCOLORS => -1,
            RASTERCAPS => 0x7E99,
            ASPECTX | ASPECTY => 36,
            ASPECTXY => 51,
            LOGPIXELSX | LOGPIXELSY => crate::win64_runtime::effective_process_dpi() as i32,
            SIZEPALETTE => 0,
            COLORRES => 24,
            VREFRESH => 60,
            _ => 0,
        }
    })
}

// --- user32.dll ---

pub(crate) fn GetDC(hWnd: u64) -> u64 {
    let hWnd = if hWnd == DESKTOP_WINDOW { 0 } else { hWnd };
    kernel(|_| {
        if hWnd != 0 && rt::window_exists(hWnd) == 0 {
            return 0;
        }
        let (w, h) = resolve_window_size(hWnd);
        with_gdi(|gdi| gdi.get_dc(hWnd, w, h))
    })
}

pub(crate) fn GetDCEx(hWnd: u64, _hrgnClip: u64, _flags: u32) -> u64 {
    GetDC(hWnd)
}

pub(crate) fn GetWindowDC(hWnd: u64) -> u64 {
    GetDC(hWnd)
}

pub(crate) fn ReleaseDC(hWnd: u64, hDC: u64) -> i32 {
    let hWnd = if hWnd == DESKTOP_WINDOW { 0 } else { hWnd };
    kernel(|_| {
        let ok = with_gdi(|gdi| gdi.release_dc(hWnd, hDC));
        if ok && hWnd != 0 {
            present_window_surface(hWnd);
        }
        i32::from(ok)
    })
}

pub(crate) fn BeginPaint(hWnd: u64, lpPaint: u64) -> u64 {
    let hWnd = if hWnd == DESKTOP_WINDOW { 0 } else { hWnd };
    if lpPaint == 0 {
        return 0;
    }
    kernel(|teb| {
        if hWnd != 0 && rt::window_exists(hWnd) == 0 {
            return 0;
        }
        let (w, h) = resolve_window_size(hWnd);
        let Some(mut ps) = with_gdi(|gdi| gdi.begin_paint(hWnd, w, h)) else {
            return 0;
        };
        if let Some((rect, erase)) = rt::update_rect(hWnd, true) {
            ps.rcPaint = rect;
            if erase {
                let proc = rt::wndproc(hWnd);
                let handled = proc != 0 && teb != 0
                    && rt::window_owner(hWnd).is_some_and(|(owner, _)| owner == rt::tid())
                    && callback(proc, [hWnd, 0x14, ps.hdc, 0], teb) != 0; // WM_ERASEBKGND
                ps.fErase = i32::from(!handled);
            }
        }
        if !put(lpPaint, ps) {
            rt::invalidate(hWnd, Some(ps.rcPaint), ps.fErase != 0);
            with_gdi(|gdi| {
                let _ = gdi.end_paint(hWnd, ps.hdc);
            });
            return 0;
        }
        ps.hdc
    })
}

pub(crate) fn EndPaint(hWnd: u64, lpPaint: u64) -> i32 {
    let hWnd = if hWnd == DESKTOP_WINDOW { 0 } else { hWnd };
    kernel(|_| {
        let paint_hdc = if lpPaint != 0 {
            get::<PAINTSTRUCT>(lpPaint).map_or(0, |ps| ps.hdc)
        } else {
            0
        };
        let ok = with_gdi(|gdi| gdi.end_paint(hWnd, paint_hdc));
        if ok && hWnd != 0 {
            present_window_surface(hWnd);
        }
        i32::from(ok)
    })
}

pub(crate) fn FillRect(hDC: u64, lprc: u64, hbr: u64) -> i32 {
    if lprc == 0 {
        return 0;
    }
    kernel(|_| {
        let Some(rect) = get::<RECT>(lprc) else {
            return 0;
        };
        with_gdi(|gdi| {
            sync_dc_dib_from_guest(gdi, hDC);
            let ok = gdi.fill_rect_dc(hDC, rect, hbr);
            if ok {
                sync_dc_dib_to_guest(gdi, hDC);
            }
            i32::from(ok)
        })
    })
}

pub(crate) fn InvalidateRect(hWnd: u64, lpRect: u64, bErase: i32) -> i32 {
    kernel(|_| {
        let rect = if lpRect == 0 { None } else { get::<RECT>(lpRect) };
        if lpRect != 0 && rect.is_none() { return 0; }
        i32::from(rt::invalidate(hWnd, rect, bErase != 0))
    })
}

pub(crate) fn ValidateRect(hWnd: u64, lpRect: u64) -> i32 {
    kernel(|_| {
        let rect = if lpRect == 0 { None } else { get::<RECT>(lpRect) };
        if lpRect != 0 && rect.is_none() { return 0; }
        i32::from(rt::validate(hWnd, rect))
    })
}

pub(crate) fn UpdateWindow(hWnd: u64) -> i32 {
    kernel(|teb| update_window(hWnd, teb))
}
}

// ---------------------------------------------------------------------------
// Symbol Resolution
// ---------------------------------------------------------------------------

/// Resolves Win64 `gdi32.dll` and `user32.dll` 2D GDI API symbols.
pub(crate) fn resolve_gdi_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_gdi_exports!(native_address, aluminos_win64::extended_abi::canonical_system_dll(dll), name)
}
