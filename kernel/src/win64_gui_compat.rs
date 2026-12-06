//! Additional Win32 GUI/multimedia/compatibility entry points (`msimg32.dll`,
//! `opengl32.dll`, `usp10.dll`, `msdmo.dll`, `comdlg32.dll`, `gdi32.dll`,
//! `imm32.dll`, `kernel32.dll`, `shell32.dll`, `user32.dll`, `winmm.dll`,
//! `cfgmgr32.dll`).
#![forbid(unsafe_code)]
#![allow(non_snake_case)]

use crate::arch::win64::win64_fn;
use crate::win64_extended::{get, put};
use crate::win64_runtime::cp2077 as rt;
use aluminos_win64::extended_abi::ExtendedWin32Api;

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
fn CopyImage(h: u64, _ty: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 { h }
fn DrawIconEx(
    _hdc: u64, _x: i32, _y: i32, _hicon: u64, _cx: i32, _cy: i32,
    _step: u32, _flicker: u64, _flags: u32,
) -> i32 { 1 }
fn FindWindowA(_class: u64, _name: u64) -> u64 { 0 }
fn FlashWindow(_hwnd: u64, _invert: i32) -> i32 { 0 }
fn GetCursor() -> u64 { 0x1001 }
fn GetPointerInfo(_id: u32, _info: u64) -> i32 { 0 }
fn LoadImageA(_inst: u64, _name: u64, _ty: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 { 0 }
fn RegisterDeviceNotificationA(_recipient: u64, _filter: u64, _flags: u32) -> u64 { 0x4600_0001 }
fn SetCoalescableTimer(_hwnd: u64, id: u64, _elapse: u32, _proc: u64, _tol: u32) -> u64 {
    if id != 0 { id } else { 1 }
}
fn SetWindowLongA(hwnd: u64, index: i32, new_val: i32) -> i32 {
    rt::set_window_long_ptr(hwnd, index, i64::from(new_val)) as i32
}
fn ShutdownBlockReasonCreate(_hwnd: u64, _reason: u64) -> i32 { 1 }
fn VkKeyScanExW(ch: u16, _hkl: u64) -> i16 {
    if ch < 128 { (ch as u8).to_ascii_uppercase() as i16 } else { -1 }
}
fn WindowFromDC(_hdc: u64) -> u64 { 0 }

// --- gdi32 ---
fn AddFontResourceA(_file: u64) -> i32 { 1 }
fn AddFontResourceExA(_file: u64, _fl: u32, _res: u64) -> i32 { 1 }
fn RemoveFontResourceA(_file: u64) -> i32 { 1 }
fn CreateFontA(
    _h: i32, _w: i32, _esc: i32, _ori: i32, _weight: i32, _italic: u32,
    _under: u32, _strike: u32, _charset: u32, _out: u32, _clip: u32,
    _qual: u32, _pitch: u32, _face: u64,
) -> u64 { 0x3100_0001 }
fn EnumFontFamiliesExA(_hdc: u64, _lf: u64, _proc: u64, _param: u64, _flags: u32) -> i32 { 1 }
fn ExtTextOutA(
    _hdc: u64, _x: i32, _y: i32, _opts: u32, _rect: u64, _str: u64, _cnt: u32, _dx: u64,
) -> i32 { 1 }
fn GetCharABCWidthsW(_hdc: u64, first: u32, last: u32, out: u64) -> i32 {
    if out == 0 || last < first {
        return 0;
    }
    let count = (last - first + 1).min(65536);
    for i in 0..count {
        let base = out.wrapping_add(u64::from(i) * 12);
        put(base, 0i32);      // abcA
        put(base + 4, 8u32);  // abcB
        put(base + 8, 0i32);  // abcC
    }
    1
}
fn GetViewportOrgEx(_hdc: u64, pt: u64) -> i32 {
    if pt != 0 {
        put(pt, 0i32);
        put(pt + 4, 0i32);
    }
    1
}
fn SetViewportOrgEx(_hdc: u64, _x: i32, _y: i32, prev: u64) -> i32 {
    if prev != 0 {
        put(prev, 0i32);
        put(prev + 4, 0i32);
    }
    1
}
fn Polyline(_hdc: u64, _pts: u64, _cnt: i32) -> i32 { 1 }
fn SetDCBrushColor(_hdc: u64, color: u32) -> u32 { color }
fn SetRectRgn(_hrgn: u64, _l: i32, _t: i32, _r: i32, _b: i32) -> i32 { 1 }

// --- msimg32 ---
fn AlphaBlend(
    _dst: u64, _dx: i32, _dy: i32, _dw: i32, _dh: i32,
    _src: u64, _sx: i32, _sy: i32, _sw: i32, _sh: i32, _blend: u32,
) -> i32 { 1 }
fn TransparentBlt(
    _dst: u64, _dx: i32, _dy: i32, _dw: i32, _dh: i32,
    _src: u64, _sx: i32, _sy: i32, _sw: i32, _sh: i32, _transparent: u32,
) -> i32 { 1 }
fn GradientFill(_hdc: u64, _vert: u64, _nvert: u32, _mesh: u64, _nmesh: u32, _mode: u32) -> i32 { 1 }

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
fn timeSetEvent(_delay: u32, _res: u32, _cb: u64, _user: u64, _ev: u32) -> u32 { 1 }
fn timeKillEvent(_id: u32) -> u32 { 0 }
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
        ExtendedWin32Api::GetViewportOrgEx => GetViewportOrgEx as *const (),
        ExtendedWin32Api::SetViewportOrgEx => SetViewportOrgEx as *const (),
        ExtendedWin32Api::Polyline => Polyline as *const (),
        ExtendedWin32Api::SetDCBrushColor => SetDCBrushColor as *const (),
        ExtendedWin32Api::SetRectRgn => SetRectRgn as *const (),
        ExtendedWin32Api::AlphaBlend => AlphaBlend as *const (),
        ExtendedWin32Api::TransparentBlt => TransparentBlt as *const (),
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
