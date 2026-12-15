//! Additional Win32 GUI/multimedia/compatibility entry points (`msimg32.dll`,
//! `opengl32.dll`, `usp10.dll`, `msdmo.dll`, `comdlg32.dll`, `gdi32.dll`,
//! `imm32.dll`, `kernel32.dll`, `shell32.dll`, `user32.dll`, `winmm.dll`,
//! `cfgmgr32.dll`).
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{get, kernel, put};
use crate::win64_runtime::cp2077 as rt;
use alloc::collections::BTreeMap;
use aluminos_win64::extended_abi::ExtendedWin32Api;
use core::sync::atomic::{AtomicUsize, Ordering};
use spin::Mutex;

const TIME_PERIODIC: u32 = 0x0001;
const TIME_CALLBACK_EVENT_SET: u32 = 0x0010;
const TIME_CALLBACK_EVENT_PULSE: u32 = 0x0020;
const TIME_CALLBACK_TYPEMASK: u32 = 0x0030;

static MM_TIMER_OWNERS: Mutex<BTreeMap<u32, (u32, u32)>> = Mutex::new(BTreeMap::new());
static MM_TIMER_COUNT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn reset_mm_timers() {
    MM_TIMER_OWNERS.lock().clear();
    MM_TIMER_COUNT.store(0, Ordering::Release);
    crate::derpl_bridge::wmm_reset();
}

pub(crate) fn poll_due_mm_timers(now_ns: u64) -> Option<u64> {
    if MM_TIMER_COUNT.load(Ordering::Acquire) == 0 {
        return None;
    }
    for _ in 0..32 {
        let ev = crate::derpl_bridge::wmm_poll_due(now_ns);
        if !ev.fired {
            break;
        }
        let owner_pid = {
            let mut owners = MM_TIMER_OWNERS.lock();
            let entry = if (ev.flags & TIME_PERIODIC) == 0 {
                let removed = owners.remove(&ev.id);
                MM_TIMER_COUNT.store(owners.len(), Ordering::Release);
                removed
            } else {
                owners.get(&ev.id).copied()
            };
            entry.map_or_else(rt::pid, |(pid, _)| pid)
        };
        let cb_kind = ev.flags & TIME_CALLBACK_TYPEMASK;
        if (cb_kind == TIME_CALLBACK_EVENT_SET || cb_kind == TIME_CALLBACK_EVENT_PULSE)
            && ev.cb != 0
        {
            let _ = rt::set_event_for_pid(owner_pid, ev.cb);
        }
    }
    let min_delay_ms = {
        let owners = MM_TIMER_OWNERS.lock();
        owners.values().map(|&(_, delay)| delay).min()
    };
    min_delay_ms.map(|ms| now_ns.saturating_add(u64::from(ms.max(1)) * 1_000_000))
}

fn guest_array<T: Copy>(ptr: u64, count: u32) -> Option<alloc::vec::Vec<T>> {
    if ptr == 0 || count == 0 || count > 65536 { return None; }
    (0..u64::from(count)).map(|i| get(ptr.checked_add(i * core::mem::size_of::<T>() as u64)?)).collect()
}

win64_fn! {
// --- kernel32 ---
fn Wow64DisableWow64FsRedirection(old_value: u64) -> i32 {
    if old_value != 0 {
        put(old_value, 0u64);
    }
    1
}
fn Wow64RevertWow64FsRedirection(_old_value: u64) -> i32 { 1 }
fn CreateWaitableTimerW(sec: u64, manual_reset: i32, _name: u64) -> u64 {
    crate::win64_sync_once::CreateWaitableTimerA(sec, manual_reset, 0)
}
fn ChangeTimerQueueTimer(_queue: u64, _timer: u64, _due: u32, _period: u32) -> i32 { 1 }
fn DeleteTimerQueueTimer(_queue: u64, _timer: u64, _completion: u64) -> i32 { 1 }
fn QueryDepthSList(header: u64) -> u16 {
    if header == 0 {
        return 0;
    }
    let alignment = get::<u64>(header).unwrap_or(0);
    (alignment & 0xFFFF) as u16
}

// --- user32 ---
fn CopyIcon(hicon: u64) -> u64 { hicon }
fn CopyImage(h: u64, ty: u32, cx: i32, cy: i32, _flags: u32) -> u64 {
    if ty != 0 { return h; }
    kernel(|_| crate::win64_gdi::copy_bitmap(h, cx, cy))
}
fn DrawIconEx(
    _hdc: u64, _x: i32, _y: i32, _hicon: u64, _cx: i32, _cy: i32,
    _step: u32, _flicker: u64, _flags: u32,
) -> i32 { 1 }
fn FindWindowA(class:u64,name:u64)->u64 { kernel(|_|rt::find_window(0,0,class,name,false)) }
fn FlashWindow(_hwnd: u64, _invert: i32) -> i32 { 0 }
fn GetCursor() -> u64 { 0x1001 }
fn GetPointerInfo(id: u32, info: u64) -> i32 {
    crate::win64_runtime::cp2077::pointer_info(id, info)
}
fn LoadImageA(_inst: u64, _name: u64, _ty: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 { 0 }
fn RegisterDeviceNotificationA(_recipient: u64, _filter: u64, _flags: u32) -> u64 { 0x4600_0001 }
fn SetCoalescableTimer(hwnd: u64, id: u64, elapse: u32, proc: u64, tol: u32) -> u64 {
    kernel(|_| crate::win64_user_gdi_ext::set_timer(hwnd, id, elapse, proc, tol))
}
fn SetWindowLongA(hwnd: u64, index: i32, new_val: i32) -> i32 {
    rt::set_window_long_ptr(hwnd, index, i64::from(new_val)) as i32
}
fn ShutdownBlockReasonCreate(_hwnd: u64, _reason: u64) -> i32 { 1 }
fn VkKeyScanExW(ch: u16, _hkl: u64) -> i16 {
    if ch < 128 { (ch as u8).to_ascii_uppercase() as i16 } else { -1 }
}
fn WindowFromDC(hdc: u64) -> u64 { kernel(|_| crate::win64_gdi::window_from_dc(hdc)) }

// --- gdi32 ---
fn AddFontResourceA(_file: u64) -> i32 { 1 }
fn AddFontResourceExA(_file: u64, _fl: u32, _res: u64) -> i32 { 1 }
fn RemoveFontResourceA(_file: u64) -> i32 { 1 }
fn CreateFontA(
    _h: i32, _w: i32, _esc: i32, _ori: i32, _weight: i32, _italic: u32,
    _under: u32, _strike: u32, _charset: u32, _out: u32, _clip: u32,
    _qual: u32, _pitch: u32, _face: u64,
) -> u64 {
    kernel(|_| {
        let face = crate::win64_extended::ansi(_face).unwrap_or_default();
        crate::win64_gdi::text::create_font_info(
            _h, _weight, _italic != 0, _under != 0, _strike != 0, _charset as u8, &face,
        )
    })
}
fn EnumFontFamiliesExA(hdc: u64, lf: u64, proc: u64, param: u64, flags: u32) -> i32 {
    kernel(|teb| crate::win64_gdi::text::enumerate(hdc, lf, proc, param, flags, teb))
}
fn ExtTextOutA(hdc: u64, x: i32, y: i32, opts: u32, rc: u64, text: u64, count: u32, dx: u64) -> i32 {
    kernel(|_| crate::win64_gdi::text::out(hdc, x, y, opts, rc, text, count, dx, false))
}
fn GetCharABCWidthsW(hdc: u64, first: u32, last: u32, out: u64) -> i32 {
    kernel(|_| crate::win64_gdi::text::widths(hdc, first, last, out))
}
fn Polyline(hdc: u64, pts: u64, count: i32) -> i32 {
    kernel(|_| {
        let Some(points) = guest_array(pts, count as u32) else { return 0 };
        crate::win64_gdi::draw_dc(hdc, |gdi| gdi.polyline(hdc, &points))
    })
}
fn Polygon(hdc: u64, pts: u64, count: i32) -> i32 {
    if count < 2 { return 0; }
    kernel(|_| {
        let Some(mut points) = guest_array::<aluminos_win64::gdi::POINT>(pts, count as u32) else { return 0 };
        if let Some(&first) = points.first() {
            points.push(first);
        }
        crate::win64_gdi::draw_dc(hdc, |gdi| gdi.polyline(hdc, &points))
    })
}
fn Rectangle(hdc: u64, left: i32, top: i32, right: i32, bottom: i32) -> i32 {
    RoundRect(hdc, left, top, right, bottom, 0, 0)
}
fn RoundRect(hdc: u64, left: i32, top: i32, right: i32, bottom: i32, _w: i32, _h: i32) -> i32 {
    use aluminos_win64::gdi::POINT;
    let pts = [
        POINT { x: left, y: top },
        POINT { x: right, y: top },
        POINT { x: right, y: bottom },
        POINT { x: left, y: bottom },
        POINT { x: left, y: top },
    ];
    kernel(|_| crate::win64_gdi::draw_dc(hdc, |gdi| gdi.polyline(hdc, &pts)))
}
fn CreateRoundRectRgn(left: i32, top: i32, right: i32, bottom: i32, _w: i32, _h: i32) -> u64 {
    crate::win64_gdi::region::CreateRectRgn(left, top, right, bottom)
}

// --- msimg32 ---
fn AlphaBlend(
    dst: u64, dx: i32, dy: i32, dw: i32, dh: i32,
    src: u64, sx: i32, sy: i32, sw: i32, sh: i32, blend: u32,
) -> i32 {
    let Some(op)=aluminos_win64::gdi::Transfer::blend_function(blend) else {return 0};
    kernel(|_| crate::win64_gdi::transfer(dst,[dx,dy,dw,dh],src,[sx,sy,sw,sh],op))
}
fn TransparentBlt(
    dst: u64, dx: i32, dy: i32, dw: i32, dh: i32,
    src: u64, sx: i32, sy: i32, sw: i32, sh: i32, transparent: u32,
) -> i32 {
    let op=aluminos_win64::gdi::Transfer::ColorKey(transparent);
    kernel(|_| crate::win64_gdi::transfer(dst,[dx,dy,dw,dh],src,[sx,sy,sw,sh],op))
}
fn GradientFill(hdc: u64, vert: u64, nvert: u32, mesh: u64, nmesh: u32, mode: u32) -> i32 {
    kernel(|_| {
        if mode > 2 { return 0; }
        let Some(vertices) = guest_array(vert, nvert) else { return 0 };
        let count = nmesh.saturating_mul(if mode == 2 { 3 } else { 2 });
        let Some(indices) = guest_array(mesh, count) else { return 0 };
        crate::win64_gdi::draw_dc(hdc, |gdi| gdi.gradient_fill(hdc, &vertices, &indices, mode))
    })
}

// --- imm32 ---
fn ImmCreateContext() -> u64 { 0x4700_0001 }
fn ImmDestroyContext(_himc: u64) -> i32 { 1 }
fn ImmGetCandidateListCountW(_himc: u64, count_out: u64) -> u32 {
    if count_out != 0 {
        put(count_out, 0u32);
    }
    0
}
fn ImmGetConversionStatus(_himc: u64, conv: u64, sent: u64) -> i32 {
    if conv != 0 { put(conv, 0u32); }
    if sent != 0 { put(sent, 0u32); }
    1
}
fn ImmSetConversionStatus(_himc: u64, _conv: u32, _sent: u32) -> i32 { 1 }

// --- shell32 / comdlg32 / winmm / cfgmgr32 / usp10 / msdmo ---
fn DragQueryFileA(_hdrop: u64, _idx: u32, _buf: u64, _cch: u32) -> u32 { 0 }
fn SHAppBarMessage(_msg: u32, _data: u64) -> u64 { 0 }
fn SHOpenWithDialog(_hwnd: u64, _info: u64) -> i32 { 0x8000_4001u32 as i32 }
fn CommDlgExtendedError() -> u32 { 0 }
fn GetOpenFileNameW(_ofn: u64) -> i32 { 0 }
fn GetSaveFileNameW(_ofn: u64) -> i32 { 0 }
fn PlaySoundW(_sound: u64, _hmod: u64, _flags: u32) -> i32 { 1 }
pub(crate) fn TimeBeginPeriod(period: u32) -> u32 {
    crate::derpl_bridge::wmm_begin_period(period)
}
pub(crate) fn TimeEndPeriod(period: u32) -> u32 {
    crate::derpl_bridge::wmm_end_period(period)
}
fn timeSetEvent(delay: u32, res: u32, cb: u64, user: u64, ev: u32) -> u32 {
    let now_ns = crate::arch::fast_now_ns().unwrap_or(0);
    let id = crate::derpl_bridge::wmm_set_event(delay, res, cb, user, ev, now_ns);
    if id != 0 {
        let mut owners = MM_TIMER_OWNERS.lock();
        owners.insert(id, (rt::pid(), delay));
        MM_TIMER_COUNT.store(owners.len(), Ordering::Release);
    }
    id
}
fn timeKillEvent(id: u32) -> u32 {
    let rc = crate::derpl_bridge::wmm_kill_event(id);
    if rc == 0 {
        let mut owners = MM_TIMER_OWNERS.lock();
        owners.remove(&id);
        MM_TIMER_COUNT.store(owners.len(), Ordering::Release);
    }
    rc
}
fn CM_Get_Device_IDA(_dn: u32, buf: u64, len: u32, _flags: u32) -> u32 {
    if buf != 0 && len > 0 { put(buf, 0u8); }
    0
}
fn CM_Get_Parent(out: u64, _dn: u32, _flags: u32) -> u32 {
    if out != 0 { put(out, 0u32); }
    0x0D // CR_NO_SUCH_DEVNODE
}
fn ScriptFreeCache(psc: u64) -> i32 {
    if psc != 0 { put(psc, 0u64); }
    0
}
fn ScriptItemize(
    _chars: u64, _c: i32, _max: i32, _ctrl: u64, _state: u64, _items: u64, out_items: u64,
) -> i32 {
    if out_items != 0 { put(out_items, 0i32); }
    0x8000_4001u32 as i32
}
fn ScriptShape(
    _hdc: u64, _psc: u64, _chars: u64, _c: i32, _max: i32, _psa: u64,
    _glyphs: u64, _logclust: u64, _sva: u64, out_glyphs: u64,
) -> i32 {
    if out_glyphs != 0 { put(out_glyphs, 0i32); }
    0x8000_4001u32 as i32
}
fn ScriptPlace(
    _hdc: u64, _psc: u64, _glyphs: u64, _c: i32, _sva: u64, _psa: u64,
    _adv: u64, _off: u64, _abc: u64,
) -> i32 { 0x8000_4001u32 as i32 }
fn MoInitMediaType(_pmt: u64, _cb: u32) -> i32 { 0 }
fn MoFreeMediaType(_pmt: u64) -> i32 { 0 }

// --- opengl32 (WGL + GL 1.1 compatibility stubs) ---
fn wglCreateContext(_hdc: u64) -> u64 { 0 }
fn wglDeleteContext(_hglrc: u64) -> i32 { 1 }
fn wglGetCurrentContext() -> u64 { 0 }
fn wglGetCurrentDC() -> u64 { 0 }
fn wglGetProcAddress(_name: u64) -> u64 { 0 }
fn wglMakeCurrent(_hdc: u64, _hglrc: u64) -> i32 { 0 }
fn wglShareLists(_a: u64, _b: u64) -> i32 { 0 }
fn glGetString(_name: u32) -> u64 { 0 }
fn glGetIntegerv(_pname: u32, params: u64) {
    if params != 0 { put(params, 0i32); }
}
fn glIsTexture(_tex: u32) -> u8 { 0 }
fn glRenderMode(_mode: u32) -> i32 { 0 }
fn glGenTextures(n: i32, textures: u64) {
    if textures != 0 && n > 0 {
        for i in 0..(n as u32).min(64) {
            put(textures.wrapping_add(u64::from(i) * 4), i + 1);
        }
    }
}
fn glDeleteTextures(_n: i32, _textures: u64) {}
fn glBindTexture(_target: u32, _tex: u32) {}
fn glBegin(_mode: u32) {}
fn glEnd() {}
fn glEnable(_cap: u32) {}
fn glDisable(_cap: u32) {}
fn glDisableClientState(_arr: u32) {}
fn glBlendFunc(_s: u32, _d: u32) {}
fn glClear(_mask: u32) {}
fn glMatrixMode(_mode: u32) {}
fn glLoadIdentity() {}
fn glShadeModel(_mode: u32) {}
fn glPixelStorei(_pname: u32, _param: i32) {}
fn glViewport(_x: i32, _y: i32, _w: i32, _h: i32) {}
fn glScissor(_x: i32, _y: i32, _w: i32, _h: i32) {}
fn glOrtho(_l: f64, _r: f64, _b: f64, _t: f64, _n: f64, _f: f64) {}
fn glTranslatef(_x: f32, _y: f32, _z: f32) {}
fn glVertex2f(_x: f32, _y: f32) {}
fn glTexCoord2f(_s: f32, _t: f32) {}
fn glColor4ub(_r: u8, _g: u8, _b: u8, _a: u8) {}
fn glColor4fv(_v: u64) {}
fn glLineWidth(_w: f32) {}
fn glTexEnvf(_target: u32, _pname: u32, _param: f32) {}
fn glTexParameterf(_target: u32, _pname: u32, _param: f32) {}
fn glTexParameteri(_target: u32, _pname: u32, _param: i32) {}
fn glTexImage2D(
    _t: u32, _lvl: i32, _ifmt: i32, _w: i32, _h: i32, _b: i32, _fmt: u32, _ty: u32, _px: u64,
) {}
fn glTexSubImage2D(
    _t: u32, _lvl: i32, _xo: i32, _yo: i32, _w: i32, _h: i32, _fmt: u32, _ty: u32, _px: u64,
) {}
}

pub(crate) fn resolve(api: ExtendedWin32Api) -> Option<*const ()> {
    Some(match api {
        ExtendedWin32Api::Wow64DisableWow64FsRedirection => {
            Wow64DisableWow64FsRedirection as *const ()
        }
        ExtendedWin32Api::Wow64RevertWow64FsRedirection => {
            Wow64RevertWow64FsRedirection as *const ()
        }
        ExtendedWin32Api::CreateWaitableTimerW => CreateWaitableTimerW as *const (),
        ExtendedWin32Api::ChangeTimerQueueTimer => ChangeTimerQueueTimer as *const (),
        ExtendedWin32Api::DeleteTimerQueueTimer => DeleteTimerQueueTimer as *const (),
        ExtendedWin32Api::QueryDepthSList => QueryDepthSList as *const (),
        ExtendedWin32Api::CopyIcon => CopyIcon as *const (),
        ExtendedWin32Api::CopyImage => CopyImage as *const (),
        ExtendedWin32Api::DrawIconEx => DrawIconEx as *const (),
        ExtendedWin32Api::FindWindowA => FindWindowA as *const (),
        ExtendedWin32Api::FlashWindow => FlashWindow as *const (),
        ExtendedWin32Api::GetCursor => GetCursor as *const (),
        ExtendedWin32Api::GetPointerInfo => GetPointerInfo as *const (),
        ExtendedWin32Api::LoadImageA => LoadImageA as *const (),
        ExtendedWin32Api::RegisterDeviceNotificationA => RegisterDeviceNotificationA as *const (),
        ExtendedWin32Api::SetCoalescableTimer => SetCoalescableTimer as *const (),
        ExtendedWin32Api::SetWindowLongA => SetWindowLongA as *const (),
        ExtendedWin32Api::ShutdownBlockReasonCreate => ShutdownBlockReasonCreate as *const (),
        ExtendedWin32Api::VkKeyScanExW => VkKeyScanExW as *const (),
        ExtendedWin32Api::WindowFromDC => WindowFromDC as *const (),
        ExtendedWin32Api::AddFontResourceA => AddFontResourceA as *const (),
        ExtendedWin32Api::AddFontResourceExA => AddFontResourceExA as *const (),
        ExtendedWin32Api::RemoveFontResourceA => RemoveFontResourceA as *const (),
        ExtendedWin32Api::CreateFontA => CreateFontA as *const (),
        ExtendedWin32Api::EnumFontFamiliesExA => EnumFontFamiliesExA as *const (),
        ExtendedWin32Api::ExtTextOutA => ExtTextOutA as *const (),
        ExtendedWin32Api::GetCharABCWidthsW => GetCharABCWidthsW as *const (),
        ExtendedWin32Api::GetViewportOrgEx => crate::win64_gdi::region::GetViewportOrgEx as *const (),
        ExtendedWin32Api::SetViewportOrgEx => crate::win64_gdi::region::SetViewportOrgEx as *const (),
        ExtendedWin32Api::Polyline => Polyline as *const (),
        ExtendedWin32Api::Polygon => Polygon as *const (),
        ExtendedWin32Api::Rectangle => Rectangle as *const (),
        ExtendedWin32Api::RoundRect => RoundRect as *const (),
        ExtendedWin32Api::CreateRoundRectRgn => CreateRoundRectRgn as *const (),
        ExtendedWin32Api::SetDCBrushColor => crate::win64_gdi::region::SetDCBrushColor as *const (),
        ExtendedWin32Api::SetRectRgn => crate::win64_gdi::region::SetRectRgn as *const (),
        ExtendedWin32Api::GdiAlphaBlend | ExtendedWin32Api::AlphaBlend => AlphaBlend as *const (),
        ExtendedWin32Api::GdiTransparentBlt | ExtendedWin32Api::TransparentBlt => TransparentBlt as *const (),
        ExtendedWin32Api::GradientFill => GradientFill as *const (),
        ExtendedWin32Api::ImmCreateContext => ImmCreateContext as *const (),
        ExtendedWin32Api::ImmDestroyContext => ImmDestroyContext as *const (),
        ExtendedWin32Api::ImmGetCandidateListCountW => ImmGetCandidateListCountW as *const (),
        ExtendedWin32Api::ImmGetConversionStatus => ImmGetConversionStatus as *const (),
        ExtendedWin32Api::ImmSetConversionStatus => ImmSetConversionStatus as *const (),
        ExtendedWin32Api::DragQueryFileA => DragQueryFileA as *const (),
        ExtendedWin32Api::SHAppBarMessage => SHAppBarMessage as *const (),
        ExtendedWin32Api::SHOpenWithDialog => SHOpenWithDialog as *const (),
        ExtendedWin32Api::CommDlgExtendedError => CommDlgExtendedError as *const (),
        ExtendedWin32Api::GetOpenFileNameW => GetOpenFileNameW as *const (),
        ExtendedWin32Api::GetSaveFileNameW => GetSaveFileNameW as *const (),
        ExtendedWin32Api::PlaySoundW => PlaySoundW as *const (),
        ExtendedWin32Api::timeSetEvent => timeSetEvent as *const (),
        ExtendedWin32Api::timeKillEvent => timeKillEvent as *const (),
        ExtendedWin32Api::CM_Get_Device_IDA => CM_Get_Device_IDA as *const (),
        ExtendedWin32Api::CM_Get_Parent => CM_Get_Parent as *const (),
        ExtendedWin32Api::ScriptFreeCache => ScriptFreeCache as *const (),
        ExtendedWin32Api::ScriptItemize => ScriptItemize as *const (),
        ExtendedWin32Api::ScriptShape => ScriptShape as *const (),
        ExtendedWin32Api::ScriptPlace => ScriptPlace as *const (),
        ExtendedWin32Api::MoInitMediaType => MoInitMediaType as *const (),
        ExtendedWin32Api::MoFreeMediaType => MoFreeMediaType as *const (),
        ExtendedWin32Api::wglCreateContext => wglCreateContext as *const (),
        ExtendedWin32Api::wglDeleteContext => wglDeleteContext as *const (),
        ExtendedWin32Api::wglGetCurrentContext => wglGetCurrentContext as *const (),
        ExtendedWin32Api::wglGetCurrentDC => wglGetCurrentDC as *const (),
        ExtendedWin32Api::wglGetProcAddress => wglGetProcAddress as *const (),
        ExtendedWin32Api::wglMakeCurrent => wglMakeCurrent as *const (),
        ExtendedWin32Api::wglShareLists => wglShareLists as *const (),
        ExtendedWin32Api::glGetString => glGetString as *const (),
        ExtendedWin32Api::glGetIntegerv => glGetIntegerv as *const (),
        ExtendedWin32Api::glIsTexture => glIsTexture as *const (),
        ExtendedWin32Api::glRenderMode => glRenderMode as *const (),
        ExtendedWin32Api::glGenTextures => glGenTextures as *const (),
        ExtendedWin32Api::glDeleteTextures => glDeleteTextures as *const (),
        ExtendedWin32Api::glBindTexture => glBindTexture as *const (),
        ExtendedWin32Api::glBegin => glBegin as *const (),
        ExtendedWin32Api::glEnd => glEnd as *const (),
        ExtendedWin32Api::glEnable => glEnable as *const (),
        ExtendedWin32Api::glDisable => glDisable as *const (),
        ExtendedWin32Api::glDisableClientState => glDisableClientState as *const (),
        ExtendedWin32Api::glBlendFunc => glBlendFunc as *const (),
        ExtendedWin32Api::glClear => glClear as *const (),
        ExtendedWin32Api::glMatrixMode => glMatrixMode as *const (),
        ExtendedWin32Api::glLoadIdentity => glLoadIdentity as *const (),
        ExtendedWin32Api::glShadeModel => glShadeModel as *const (),
        ExtendedWin32Api::glPixelStorei => glPixelStorei as *const (),
        ExtendedWin32Api::glViewport => glViewport as *const (),
        ExtendedWin32Api::glScissor => glScissor as *const (),
        ExtendedWin32Api::glOrtho => glOrtho as *const (),
        ExtendedWin32Api::glTranslatef => glTranslatef as *const (),
        ExtendedWin32Api::glVertex2f => glVertex2f as *const (),
        ExtendedWin32Api::glTexCoord2f => glTexCoord2f as *const (),
        ExtendedWin32Api::glColor4ub => glColor4ub as *const (),
        ExtendedWin32Api::glColor4fv => glColor4fv as *const (),
        ExtendedWin32Api::glLineWidth => glLineWidth as *const (),
        ExtendedWin32Api::glTexEnvf => glTexEnvf as *const (),
        ExtendedWin32Api::glTexParameterf => glTexParameterf as *const (),
        ExtendedWin32Api::glTexParameteri => glTexParameteri as *const (),
        ExtendedWin32Api::glTexImage2D => glTexImage2D as *const (),
        ExtendedWin32Api::glTexSubImage2D => glTexSubImage2D as *const (),
        _ => return None,
    })
}
