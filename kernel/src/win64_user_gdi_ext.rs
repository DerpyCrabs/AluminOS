#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Extended `user32.dll` and `gdi32.dll` Win64 APIs used by Gecko/Firefox and
//! desktop Win64 applications (window properties, custom window messages,
//! system colors, DPI/metrics, regions, fonts, text metrics, and MsgWait).

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use aluminos_win64::cp2077_abi::Cp2077Api;
use spin::Mutex;

use crate::arch::win64::win64_fn;
use crate::win64_cp2077::{copy, fail, get, kernel, put, wide, write_text};
use crate::win64_runtime::cp2077 as rt;

#[derive(Clone, Copy)]
struct Win32Timer {
    owner_tid: u64,
    hwnd: u64,
    id: u64,
    period_ns: u64,
    next_fire_ns: u64,
    cb: u64,
    seen: bool,
}

static NEXT_WIN_MSG: AtomicU32 = AtomicU32::new(0xC000);
static REGISTERED_MSGS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());
static WINDOW_PROPS: Mutex<BTreeMap<(u64, String), u64>> = Mutex::new(BTreeMap::new());
static NEXT_GDI_HANDLE: AtomicU32 = AtomicU32::new(0x5200_0001);
static NEXT_TIMER_ID: AtomicU64 = AtomicU64::new(0x1000);
static HAS_ACTIVE_TIMERS: AtomicBool = AtomicBool::new(false);
static WIN32_TIMERS: Mutex<BTreeMap<(u64, u64), Win32Timer>> = Mutex::new(BTreeMap::new());

/// Clear process-scoped window properties, registered message atoms, timers,
/// and extended GDI handles between Win64 process runs.
pub fn reset() {
    NEXT_WIN_MSG.store(0xC000, Ordering::Relaxed);
    REGISTERED_MSGS.lock().clear();
    WINDOW_PROPS.lock().clear();
    NEXT_GDI_HANDLE.store(0x5200_0001, Ordering::Relaxed);
    NEXT_TIMER_ID.store(0x1000, Ordering::Relaxed);
    WIN32_TIMERS.lock().clear();
    HAS_ACTIVE_TIMERS.store(false, Ordering::Release);
}

#[inline]
pub fn has_active_timers() -> bool {
    HAS_ACTIVE_TIMERS.load(Ordering::Acquire)
}

/// Check whether any `SetTimer` timer owned by `caller_tid` is due at `now_ns`.
/// Returns `(any_due, any_unseen)` and marks due timers as seen when `mark_seen`
/// is true (matching Win32 `GetQueueStatus` HIWORD vs LOWORD semantics).
pub fn due_timer_status(caller_tid: u64, now_ns: u64, mark_seen: bool) -> (bool, bool) {
    if !has_active_timers() {
        return (false, false);
    }
    let mut any_due = false;
    let mut any_unseen = false;
    let mut timers = WIN32_TIMERS.lock();
    for t in timers.values_mut() {
        if t.owner_tid == caller_tid && now_ns >= t.next_fire_ns {
            any_due = true;
            if !t.seen {
                any_unseen = true;
                if mark_seen {
                    t.seen = true;
                }
            }
        }
    }
    (any_due, any_unseen)
}

/// Synthesize one due `WM_TIMER` for `caller_tid` (optionally filtered by
/// `hwnd_filter`). Advances `next_fire_ns` only when `remove` is true
/// (matching Win32's low-priority synthesized `WM_TIMER` semantics).
pub fn peek_due_timer(
    caller_tid: u64,
    hwnd_filter: u64,
    now_ns: u64,
    remove: bool,
) -> Option<(u64, u64, u64)> {
    if !has_active_timers() {
        return None;
    }
    let mut timers = WIN32_TIMERS.lock();
    for t in timers.values_mut() {
        if t.owner_tid != caller_tid || now_ns < t.next_fire_ns {
            continue;
        }
        if hwnd_filter != 0 && hwnd_filter != u64::MAX && t.hwnd != hwnd_filter {
            continue;
        }
        if remove {
            t.next_fire_ns = now_ns.saturating_add(t.period_ns);
            t.seen = false;
        }
        return Some((t.hwnd, t.id, t.cb));
    }
    None
}

fn alloc_gdi_handle() -> u64 {
    u64::from(NEXT_GDI_HANDLE.fetch_add(1, Ordering::Relaxed))
}

fn prop_key(name: u64) -> String {
    if name < 0x10000 {
        alloc::format!("#{name}")
    } else {
        wide(name).unwrap_or_default().to_ascii_lowercase()
    }
}

macro_rules! kwin64_fn {
    ($(fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        win64_fn! {
            $(fn $name($($arg: $ty),*) $(-> $ret)? {
                kernel(|_| $body)
            })*
        }
    };
}

kwin64_fn! {
// --- user32.dll ---
fn GetSysColor(index: i32) -> u32 {
    match index {
        0 => 0x00C8_C8C8,  // COLOR_SCROLLBAR
        1 => 0x003A_6EA5,  // COLOR_BACKGROUND
        2 => 0x00D1_B499,  // COLOR_ACTIVECAPTION
        3 => 0x00DB_CD99,  // COLOR_INACTIVECAPTION
        4 => 0x00F0_F0F0,  // COLOR_MENU
        5 => 0x00FF_FFFF,  // COLOR_WINDOW
        6 => 0x0064_6464,  // COLOR_WINDOWFRAME
        7 => 0x0000_0000,  // COLOR_MENUTEXT
        8 => 0x0000_0000,  // COLOR_WINDOWTEXT
        9 => 0x0000_0000,  // COLOR_CAPTIONTEXT
        13 => 0x00D7_7800, // COLOR_HIGHLIGHT
        14 => 0x00FF_FFFF, // COLOR_HIGHLIGHTTEXT
        15 => 0x00F0_F0F0, // COLOR_BTNFACE
        16 => 0x00A0_A0A0, // COLOR_BTNSHADOW
        17 => 0x006D_6D6D, // COLOR_GRAYTEXT
        18 => 0x0000_0000, // COLOR_BTNTEXT
        20 => 0x00FF_FFFF, // COLOR_BTNHIGHLIGHT
        23 => 0x0000_0000, // COLOR_INFOTEXT
        24 => 0x00E1_FFFF, // COLOR_INFOBK
        26 => 0x00CC_6600, // COLOR_HOTLIGHT
        _ => 0x00F0_F0F0,
    }
}
fn SetSysColors(_count: i32, _elems: u64, _rgb: u64) -> u32 { 1 }
fn RegisterWindowMessageW(name: u64) -> u32 {
    let Some(s) = wide(name) else { return 0; };
    let mut map = REGISTERED_MSGS.lock();
    if let Some(&id) = map.get(&s) {
        return id;
    }
    let id = NEXT_WIN_MSG.fetch_add(1, Ordering::Relaxed);
    map.insert(s, id);
    id
}
fn GetPropW(hwnd: u64, name: u64) -> u64 {
    WINDOW_PROPS.lock().get(&(hwnd, prop_key(name))).copied().unwrap_or(0)
}
fn SetPropW(hwnd: u64, name: u64, data: u64) -> u32 {
    WINDOW_PROPS.lock().insert((hwnd, prop_key(name)), data);
    1
}
fn RemovePropW(hwnd: u64, name: u64) -> u64 {
    WINDOW_PROPS.lock().remove(&(hwnd, prop_key(name))).unwrap_or(0)
}
fn MsgWaitForMultipleObjects(count: u32, handles: u64, wait_all: u32, timeout_ms: u32, wake_mask: u32) -> u32 {
    let flags = if wait_all != 0 { 1 } else { 0 };
    rt::msg_wait_multiple(count, handles, timeout_ms, wake_mask, flags)
}
fn MsgWaitForMultipleObjectsEx(count: u32, handles: u64, timeout_ms: u32, wake_mask: u32, flags: u32) -> u32 {
    rt::msg_wait_multiple(count, handles, timeout_ms, wake_mask, flags)
}
fn GetDoubleClickTime() -> u32 { 500 }
fn GetCaretBlinkTime() -> u32 { 530 }
fn GetMessageTime() -> i32 { (rt::now_ns() / 1_000_000) as i32 }
fn GetMessageExtraInfo() -> i64 { 0 }
fn GetLastInputInfo(info: u64) -> u32 {
    if info == 0 { return fail(87); }
    put(info + 4, (rt::now_ns() / 1_000_000) as u32);
    1
}
fn GetQueueStatus(flags: u32) -> u32 {
    rt::queue_status(flags)
}
fn IsGUIThread(_convert: u32) -> u32 { 1 }
fn InSendMessage() -> u32 { 0 }
fn InSendMessageEx(_res: u64) -> u32 { 0 }
fn ReplyMessage(_res: i64) -> u32 { 0 }
fn EqualRect(a: u64, b: u64) -> u32 {
    if a == 0 || b == 0 { return 0; }
    let ra = get::<[i32; 4]>(a).unwrap_or([0; 4]);
    let rb = get::<[i32; 4]>(b).unwrap_or([0; 4]);
    u32::from(ra == rb)
}
fn InflateRect(r: u64, dx: i32, dy: i32) -> u32 {
    if r == 0 { return 0; }
    let mut rc = get::<[i32; 4]>(r).unwrap_or([0; 4]);
    rc[0] = rc[0].saturating_sub(dx);
    rc[1] = rc[1].saturating_sub(dy);
    rc[2] = rc[2].saturating_add(dx);
    rc[3] = rc[3].saturating_add(dy);
    put(r, rc);
    1
}
fn IsRectEmpty(r: u64) -> u32 {
    if r == 0 { return 1; }
    let rc = get::<[i32; 4]>(r).unwrap_or([0; 4]);
    u32::from(rc[2] <= rc[0] || rc[3] <= rc[1])
}
fn SetRectEmpty(r: u64) -> u32 {
    if r == 0 { return 0; }
    put(r, [0i32; 4]);
    1
}
fn PtInRect(r: u64, pt: u64) -> u32 {
    if r == 0 { return 0; }
    let rc = get::<[i32; 4]>(r).unwrap_or([0; 4]);
    let x = (pt & 0xFFFF_FFFF) as i32;
    let y = (pt >> 32) as i32;
    u32::from(x >= rc[0] && x < rc[2] && y >= rc[1] && y < rc[3])
}
fn MonitorFromRect(_rect: u64, _flags: u32) -> u64 { 1 }
fn CharLowerW(s: u64) -> u64 {
    if s < 0x10000 {
        let ch = (s as u16) as u32;
        return u64::from(char::from_u32(ch).map_or(ch, |c| c.to_ascii_lowercase() as u32));
    }
    let mut i = 0u64;
    while i < 65536 {
        let ch = get::<u16>(s + i * 2).unwrap_or(0);
        if ch == 0 { break; }
        if ch >= b'A' as u16 && ch <= b'Z' as u16 {
            put(s + i * 2, ch + 32);
        }
        i += 1;
    }
    s
}
fn wsprintfW(dst: u64, fmt: u64) -> i32 {
    if dst == 0 || fmt == 0 { return 0; }
    let s = wide(fmt).unwrap_or_default();
    let _ = write_text(&s, dst, 1024);
    s.encode_utf16().count() as i32
}
fn GetKeyboardLayout(_tid: u32) -> u64 { 0x0409_0409 }
fn GetKeyboardLayoutList(max: i32, list: u64) -> i32 {
    if max > 0 && list != 0 { put(list, 0x0409_0409u64); }
    1
}
fn GetKeyboardLayoutNameA(buf: u64) -> u32 {
    if buf != 0 { copy(buf, b"00000409\0"); }
    1
}
fn GetKeyboardLayoutNameW(buf: u64) -> u32 {
    if buf != 0 { let _ = write_text("00000409", buf, 16); }
    1
}
fn ActivateKeyboardLayout(hkl: u64, _flags: u32) -> u64 { hkl }
fn LoadKeyboardLayoutA(_name: u64, _flags: u32) -> u64 { 0x0409_0409 }
fn UnloadKeyboardLayout(_hkl: u64) -> u32 { 1 }
fn GetKeyboardState(buf: u64) -> u32 {
    if buf != 0 { copy(buf, &[0u8; 256]); }
    1
}
fn SetKeyboardState(_buf: u64) -> u32 { 1 }
fn MapVirtualKeyExW(code: u32, _map_type: u32, _hkl: u64) -> u32 { code }
fn ToUnicodeEx(_vk: u32, _scan: u32, _state: u64, _buf: u64, _cch: i32, _flags: u32, _hkl: u64) -> i32 { 0 }
fn SystemParametersInfoA(action: u32, _ui_param: u32, pv_param: u64, _win_ini: u32) -> u32 {
    match action {
        0x0030 => { // SPI_GETWORKAREA
            let (w, h) = rt::physical_output_size();
            if pv_param != 0 { put(pv_param, [0i32, 0, w as i32, h as i32]); }
            1
        }
        0x0068 => { // SPI_GETWHEELSCROLLLINES
            if pv_param != 0 { put(pv_param, 3u32); }
            1
        }
        0x006C => { // SPI_GETWHEELSCROLLCHARS
            if pv_param != 0 { put(pv_param, 3u32); }
            1
        }
        _ => 0,
    }
}
fn EnumDisplaySettingsExW(_dev: u64, _mode: u32, dm: u64, _flags: u32) -> u32 {
    if dm == 0 { return 0; }
    let (w, h) = rt::physical_output_size();
    put(dm + 168, 32u32); // dmBitsPerPel
    put(dm + 172, w);     // dmPelsWidth
    put(dm + 176, h);     // dmPelsHeight
    put(dm + 184, 60u32); // dmDisplayFrequency
    1
}
fn GetWindowPlacement(_hwnd: u64, wp: u64) -> u32 {
    if wp == 0 { return 0; }
    let (w, h) = rt::physical_output_size();
    put(wp, 44u32);
    put(wp + 4, 0u32);
    put(wp + 8, 1u32); // SW_SHOWNORMAL
    put(wp + 28, [0i32, 0, w as i32, h as i32]);
    1
}
fn SetWindowPlacement(_hwnd: u64, _wp: u64) -> u32 { 1 }
fn GetCursorInfo(ci: u64) -> u32 {
    if ci == 0 { return 0; }
    put(ci + 4, 1u32); // CURSOR_SHOWING
    put(ci + 8, 0u64);
    put(ci + 16, [0i32, 0]);
    1
}
fn GetAutoRotationState(state: u64) -> u32 {
    if state != 0 { put(state, 0x0000_0040u32); } // AR_NOT_SUPPORTED
    1
}
fn SetTimer(hwnd: u64, id: u64, elapse: u32, cb: u64) -> u64 {
    let owner_tid = u64::from(rt::tid());
    let timer_id = if hwnd == 0 && id == 0 {
        NEXT_TIMER_ID.fetch_add(1, Ordering::Relaxed)
    } else if id != 0 {
        id
    } else {
        1
    };
    let period_ms = elapse.clamp(10, 0x7FFF_FFFF);
    let period_ns = u64::from(period_ms).saturating_mul(1_000_000);
    let now_ns = rt::now_ns();
    WIN32_TIMERS.lock().insert(
        (hwnd, timer_id),
        Win32Timer {
            owner_tid,
            hwnd,
            id: timer_id,
            period_ns,
            next_fire_ns: now_ns.saturating_add(period_ns),
            cb,
            seen: false,
        },
    );
    HAS_ACTIVE_TIMERS.store(true, Ordering::Release);
    timer_id
}
fn KillTimer(hwnd: u64, id: u64) -> u32 {
    let mut timers = WIN32_TIMERS.lock();
    let removed = timers.remove(&(hwnd, id)).is_some();
    if timers.is_empty() {
        HAS_ACTIVE_TIMERS.store(false, Ordering::Release);
    }
    u32::from(removed)
}
fn GetWindowTextW(_hwnd: u64, buf: u64, max: i32) -> i32 {
    if buf != 0 && max > 0 { put(buf, 0u16); }
    0
}
fn GetWindowTextLengthW(_hwnd: u64) -> i32 { 0 }
fn GetClassNameW(_hwnd: u64, buf: u64, max: i32) -> i32 {
    if buf != 0 && max > 0 { let _ = write_text("MozillaWindowClass", buf, max as u32); }
    18
}
fn GetClassInfoW(_inst: u64, _name: u64, _wc: u64) -> u32 { 0 }
fn GetClassLongPtrW(_hwnd: u64, _idx: i32) -> u64 { 0 }
fn SetClassLongPtrW(_hwnd: u64, _idx: i32, _val: u64) -> u64 { 0 }
fn GetClassWord(_hwnd: u64, _idx: i32) -> u16 { 0 }
fn GetAncestor(hwnd: u64, _flags: u32) -> u64 { hwnd }
fn EnableWindow(_hwnd: u64, _en: u32) -> u32 { 0 }
fn IsWindowEnabled(_hwnd: u64) -> u32 { 1 }
fn IsIconic(_hwnd: u64) -> u32 { 0 }
fn IsChild(_parent: u64, _child: u64) -> u32 { 0 }
fn BringWindowToTop(_hwnd: u64) -> u32 { 1 }
fn AnimateWindow(_hwnd: u64, _time: u32, _flags: u32) -> u32 { 1 }
fn BroadcastSystemMessageW(_flags: u32, _info: u64, _msg: u32, _w: u64, _l: u64) -> i32 { 1 }
fn CallNextHookEx(_hhk: u64, _code: i32, _w: u64, _l: u64) -> i64 { 0 }
fn CloseDesktop(_h: u64) -> u32 { 1 }
fn CloseGestureInfoHandle(_h: u64) -> u32 { 1 }
fn CloseTouchInputHandle(_h: u64) -> u32 { 1 }
fn CreateCaret(_hwnd: u64, _hbmp: u64, _w: i32, _h: i32) -> u32 { 1 }
fn DestroyCaret() -> u32 { 1 }
fn SetCaretPos(_x: i32, _y: i32) -> u32 { 1 }
fn ShowCaret(_hwnd: u64) -> u32 { 1 }
fn CreateIconIndirect(_info: u64) -> u64 { alloc_gdi_handle() }
fn DestroyIcon(_h: u64) -> u32 { 1 }
fn GetIconInfo(_h: u64, info: u64) -> u32 {
    if info != 0 { copy(info, &[0u8; 32]); }
    0
}
fn LoadImageW(_inst: u64, _name: u64, _ty: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 { 0 }
fn CreateSyntheticPointerDevice(_ty: u32, _max: u32, _mode: u32) -> u64 { 0 }
fn InjectSyntheticPointerInput(_dev: u64, _info: u64, _cnt: u32) -> u32 { 0 }
fn EnumChildWindows(_parent: u64, _cb: u64, _lparam: u64) -> u32 { 1 }
fn EnumThreadWindows(_tid: u32, _cb: u64, _lparam: u64) -> u32 { 1 }
fn FindWindowW(_cls: u64, _title: u64) -> u64 { 0 }
fn FindWindowExW(_parent: u64, _after: u64, _cls: u64, _title: u64) -> u64 { 0 }
fn FlashWindowEx(_info: u64) -> u32 { 0 }
fn GetCapture() -> u64 { 0 }
fn GetClipboardFormatNameW(_fmt: u32, _buf: u64, _max: i32) -> i32 { 0 }
fn GetClipboardSequenceNumber() -> u32 { 1 }
fn GetOpenClipboardWindow() -> u64 { 0 }
fn GetDlgItem(_dlg: u64, _id: i32) -> u64 { 0 }
fn GetGUIThreadInfo(_tid: u32, info: u64) -> u32 {
    if info != 0 {
        let cb = get::<u32>(info).unwrap_or(0) as usize;
        if cb >= 4 && cb <= 128 {
            let z = alloc::vec![0u8; cb - 4];
            copy(info + 4, &z);
        }
    }
    0
}
fn GetGestureInfo(_h: u64, _info: u64) -> u32 { 0 }
fn SetGestureConfig(_hwnd: u64, _res: u32, _cnt: u32, _cfg: u64, _cb: u32) -> u32 { 1 }
fn GetLayeredWindowAttributes(_hwnd: u64, _key: u64, _alpha: u64, _flags: u64) -> u32 { 0 }
fn UpdateLayeredWindow(_hwnd: u64, _dst: u64, _pt_dst: u64, _sz: u64, _src: u64, _pt_src: u64, _key: u32, _blend: u64, _flags: u32) -> u32 { 1 }
fn GetPointerFrameTouchInfo(_id: u32, _cnt: u64, _info: u64) -> u32 { 0 }
fn GetPointerType(_id: u32, _ty: u64) -> u32 { 0 }
fn GetRawInputDeviceInfoA(_dev: u64, _cmd: u32, _data: u64, size: u64) -> u32 {
    if size != 0 { put(size, 0u32); }
    u32::MAX
}
fn GetRawInputDeviceInfoW(_dev: u64, _cmd: u32, _data: u64, size: u64) -> u32 {
    if size != 0 { put(size, 0u32); }
    u32::MAX
}
fn GetRawInputDeviceList(_list: u64, num: u64, _cb: u32) -> u32 {
    if num != 0 { put(num, 0u32); }
    0
}
fn GetSystemMenu(_hwnd: u64, _revert: u32) -> u64 { 0 }
fn SetMenuItemInfoW(_menu: u64, _item: u32, _by_pos: u32, _info: u64) -> u32 { 0 }
fn TrackPopupMenu(_menu: u64, _flags: u32, _x: i32, _y: i32, _res: i32, _hwnd: u64, _rect: u64) -> u32 { 0 }
fn GetThreadDesktop(_tid: u32) -> u64 { 0x5100_0001 }
fn SetThreadDesktop(_hdesk: u64) -> u32 { 1 }
fn OpenInputDesktop(_flags: u32, _inherit: u32, _access: u32) -> u64 { 0x5100_0001 }
fn GetTouchInputInfo(_h: u64, _cnt: u32, _inputs: u64, _cb: i32) -> u32 { 0 }
fn RegisterTouchWindow(_hwnd: u64, _flags: u32) -> u32 { 1 }
fn GetUpdateRect(_hwnd: u64, rect: u64, _erase: u32) -> u32 {
    if rect != 0 { put(rect, [0i32; 4]); }
    0
}
fn GetWindowRgn(_hwnd: u64, _hrgn: u64) -> i32 { 0 }
fn MapWindowPoints(_from: u64, _to: u64, _pts: u64, _cnt: u32) -> i32 { 0 }
fn MessageBeep(_ty: u32) -> u32 { 1 }
fn NotifyWinEvent(_evt: u32, _hwnd: u64, _id_obj: i32, _id_child: i32) {}
fn PrintWindow(_hwnd: u64, _hdc: u64, _flags: u32) -> u32 { 0 }
fn RedrawWindow(_hwnd: u64, _rc: u64, _rgn: u64, _flags: u32) -> u32 { 1 }
fn RegisterPowerSettingNotification(_rec: u64, _guid: u64, _flags: u32) -> u64 { 0x5100_0002 }
fn UnregisterPowerSettingNotification(_h: u64) -> u32 { 1 }
fn SendInput(_cnt: u32, _inputs: u64, _cb: i32) -> u32 { 0 }
fn SendMessageTimeoutW(_hwnd: u64, _msg: u32, _w: u64, _l: u64, _flags: u32, _to: u32, res: u64) -> u64 {
    if res != 0 { put(res, 0u64); }
    1
}
fn SendNotifyMessageW(_hwnd: u64, _msg: u32, _w: u64, _l: u64) -> u32 { 1 }
fn SetParent(_child: u64, _new_parent: u64) -> u64 { 0 }
fn SetWinEventHook(_min: u32, _max: u32, _hmod: u64, _proc: u64, _pid: u32, _tid: u32, _flags: u32) -> u64 { 0x5100_0003 }
fn UnhookWinEvent(_h: u64) -> u32 { 1 }
fn SetWindowsHookExW(_id: i32, _proc: u64, _hmod: u64, _tid: u32) -> u64 { 0x5100_0004 }
fn UnhookWindowsHookEx(_h: u64) -> u32 { 1 }
fn WindowFromPoint(_pt: u64) -> u64 { 0 }

// --- gdi32.dll ---
fn CreateDCW(_driver: u64, _dev: u64, _port: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
fn CreateICW(_driver: u64, _dev: u64, _port: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
fn CreateFontIndirectW(_lf: u64) -> u64 { alloc_gdi_handle() }
fn CreateBitmap(_w: i32, _h: i32, _planes: u32, _bpp: u32, _bits: u64) -> u64 { alloc_gdi_handle() }
fn CreateDIBitmap(_hdc: u64, _pbmih: u64, _init: u32, _bits: u64, _pbmi: u64, _usage: u32) -> u64 { alloc_gdi_handle() }
fn CreateRectRgn(_l: i32, _t: i32, _r: i32, _b: i32) -> u64 { alloc_gdi_handle() }
fn ExtCreatePen(_style: u32, _w: u32, _lb: u64, _cnt: u32, _pat: u64) -> u64 { alloc_gdi_handle() }
fn ExtCreateRegion(_xf: u64, _cnt: u32, _data: u64) -> u64 { alloc_gdi_handle() }
fn GetTextMetricsW(_hdc: u64, tm: u64) -> u32 {
    if tm == 0 { return 0; }
    copy(tm, &[0u8; 60]);
    put(tm, 16i32);      // tmHeight
    put(tm + 4, 13i32);  // tmAscent
    put(tm + 8, 3i32);   // tmDescent
    put(tm + 12, 2i32);  // tmInternalLeading
    put(tm + 20, 8i32);  // tmAveCharWidth
    put(tm + 24, 16i32); // tmMaxCharWidth
    put(tm + 28, 400i32);// tmWeight
    put(tm + 36, 96i32); // tmDigitizedAspectX
    put(tm + 40, 96i32); // tmDigitizedAspectY
    put(tm + 44, 32u16); // tmFirstChar
    put(tm + 46, 0xFFFFu16); // tmLastChar
    put(tm + 48, b'?' as u16); // tmDefaultChar
    put(tm + 50, b' ' as u16); // tmBreakChar
    1
}
fn GetTextMetricsA(_hdc: u64, tm: u64) -> u32 {
    if tm == 0 { return 0; }
    copy(tm, &[0u8; 56]);
    put(tm, 16i32);
    put(tm + 4, 13i32);
    put(tm + 8, 3i32);
    put(tm + 20, 8i32);
    put(tm + 24, 16i32);
    put(tm + 28, 400i32);
    put(tm + 36, 96i32);
    put(tm + 40, 96i32);
    1
}
fn GetOutlineTextMetricsA(_hdc: u64, _cb: u32, _otm: u64) -> u32 { 0 }
fn GetCharWidth32A(_hdc: u64, first: u32, last: u32, buf: u64) -> u32 {
    if buf != 0 && last >= first && (last - first) < 512 {
        for i in 0..=(last - first) {
            put(buf + u64::from(i) * 4, 8i32);
        }
    }
    1
}
fn GetFontData(_hdc: u64, _table: u32, _off: u32, _buf: u64, _cj: u32) -> u32 { u32::MAX }
fn GetFontUnicodeRanges(_hdc: u64, _lpgs: u64) -> u32 { 0 }
fn GetGlyphIndicesW(_hdc: u64, _str: u64, c: i32, pgi: u64, _fl: u32) -> u32 {
    if pgi != 0 && c > 0 && c < 4096 {
        for i in 0..(c as u64) {
            put(pgi + i * 2, 1u16);
        }
        return c as u32;
    }
    0
}
fn GetGlyphOutlineW(_hdc: u64, _ch: u32, _fmt: u32, gm: u64, _cj: u32, _buf: u64, _mat: u64) -> u32 {
    if gm != 0 { copy(gm, &[0u8; 20]); put(gm + 16, 8i16); }
    u32::MAX
}
fn GetWorldTransform(_hdc: u64, xf: u64) -> u32 {
    if xf != 0 {
        put(xf, [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0]);
    }
    1
}
fn SetWorldTransform(_hdc: u64, _xf: u64) -> u32 { 1 }
fn ModifyWorldTransform(_hdc: u64, _xf: u64, _mode: u32) -> u32 { 1 }
fn GetGraphicsMode(_hdc: u64) -> i32 { 1 }
fn SetGraphicsMode(_hdc: u64, _mode: i32) -> i32 { 1 }
fn SetMapMode(_hdc: u64, _mode: i32) -> i32 { 1 }
fn SetBkMode(_hdc: u64, _mode: i32) -> i32 { 1 }
fn SetTextColor(_hdc: u64, _color: u32) -> u32 { 0 }
fn SetTextAlign(_hdc: u64, _align: u32) -> u32 { 0 }
fn SetStretchBltMode(_hdc: u64, _mode: i32) -> i32 { 3 }
fn SetPolyFillMode(_hdc: u64, _mode: i32) -> i32 { 1 }
fn SetMiterLimit(_hdc: u64, _lim: f32, old: u64) -> u32 {
    if old != 0 { put(old, 10.0f32); }
    1
}
fn SetBrushOrgEx(_hdc: u64, _x: i32, _y: i32, pt: u64) -> u32 {
    if pt != 0 { put(pt, [0i32, 0]); }
    1
}
fn SaveDC(_hdc: u64) -> i32 { 1 }
fn RestoreDC(_hdc: u64, _saved: i32) -> u32 { 1 }
fn GdiFlush() -> u32 { 1 }
fn GetClipBox(_hdc: u64, rc: u64) -> i32 {
    let (w, h) = rt::physical_output_size();
    if rc != 0 { put(rc, [0i32, 0, w as i32, h as i32]); }
    2 // SIMPLEREGION
}
fn GetRgnBox(_rgn: u64, rc: u64) -> i32 {
    let (w, h) = rt::physical_output_size();
    if rc != 0 { put(rc, [0i32, 0, w as i32, h as i32]); }
    2
}
fn GetClipRgn(_hdc: u64, _rgn: u64) -> i32 { 0 }
fn GetRandomRgn(_hdc: u64, _rgn: u64, _i: i32) -> i32 { 0 }
fn GetRegionData(_rgn: u64, _cnt: u32, _data: u64) -> u32 { 0 }
fn SelectClipRgn(_hdc: u64, _rgn: u64) -> i32 { 2 }
fn ExtSelectClipRgn(_hdc: u64, _rgn: u64, _mode: i32) -> i32 { 2 }
fn SelectClipPath(_hdc: u64, _mode: i32) -> u32 { 1 }
fn IntersectClipRect(_hdc: u64, _l: i32, _t: i32, _r: i32, _b: i32) -> i32 { 2 }
fn OffsetRgn(_rgn: u64, _dx: i32, _dy: i32) -> i32 { 2 }
fn ExtTextOutW(_hdc: u64, _x: i32, _y: i32, _opts: u32, _rc: u64, _str: u64, _c: u32, _dx: u64) -> u32 { 1 }
fn GetDIBits(_hdc: u64, _hbm: u64, _start: u32, _lines: u32, _bits: u64, _bmi: u64, _usage: u32) -> i32 { 0 }
fn GetICMProfileW(_hdc: u64, _cch: u64, _name: u64) -> u32 { 0 }
fn ChoosePixelFormat(_hdc: u64, _pfd: u64) -> i32 { 1 }
fn SetPixelFormat(_hdc: u64, _fmt: i32, _pfd: u64) -> u32 { 1 }
fn SwapBuffers(_hdc: u64) -> u32 { 1 }
fn BeginPath(_hdc: u64) -> u32 { 1 }
fn EndPath(_hdc: u64) -> u32 { 1 }
fn CloseFigure(_hdc: u64) -> u32 { 1 }
fn FillPath(_hdc: u64) -> u32 { 1 }
fn StrokePath(_hdc: u64) -> u32 { 1 }
fn StrokeAndFillPath(_hdc: u64) -> u32 { 1 }
fn WidenPath(_hdc: u64) -> u32 { 1 }
fn MoveToEx(_hdc: u64, _x: i32, _y: i32, pt: u64) -> u32 {
    if pt != 0 { put(pt, [0i32, 0]); }
    1
}
fn LineTo(_hdc: u64, _x: i32, _y: i32) -> u32 { 1 }
fn PolyBezierTo(_hdc: u64, _pts: u64, _cnt: u32) -> u32 { 1 }
fn PolyDraw(_hdc: u64, _pts: u64, _types: u64, _cnt: i32) -> u32 { 1 }
fn ExtEscape(_hdc: u64, _esc: i32, _cb_in: i32, _in: u64, _cb_out: i32, _out: u64) -> i32 { 0 }
fn StartDocW(_hdc: u64, _di: u64) -> i32 { -1 }
fn EndDoc(_hdc: u64) -> i32 { 1 }
fn AbortDoc(_hdc: u64) -> i32 { 1 }
fn StartPage(_hdc: u64) -> i32 { 1 }
fn EndPage(_hdc: u64) -> i32 { 1 }
}

pub(crate) fn resolve(api: Cp2077Api) -> Option<*const ()> {
    Some(match api {
        // user32
        Cp2077Api::ActivateKeyboardLayout => ActivateKeyboardLayout as *const (),
        Cp2077Api::AnimateWindow => AnimateWindow as *const (),
        Cp2077Api::BringWindowToTop => BringWindowToTop as *const (),
        Cp2077Api::BroadcastSystemMessageW => BroadcastSystemMessageW as *const (),
        Cp2077Api::CallNextHookEx => CallNextHookEx as *const (),
        Cp2077Api::CharLowerW => CharLowerW as *const (),
        Cp2077Api::CloseDesktop => CloseDesktop as *const (),
        Cp2077Api::CloseGestureInfoHandle => CloseGestureInfoHandle as *const (),
        Cp2077Api::CloseTouchInputHandle => CloseTouchInputHandle as *const (),
        Cp2077Api::CreateCaret => CreateCaret as *const (),
        Cp2077Api::CreateIconIndirect => CreateIconIndirect as *const (),
        Cp2077Api::CreateSyntheticPointerDevice => CreateSyntheticPointerDevice as *const (),
        Cp2077Api::DestroyCaret => DestroyCaret as *const (),
        Cp2077Api::DestroyIcon => DestroyIcon as *const (),
        Cp2077Api::EnableWindow => EnableWindow as *const (),
        Cp2077Api::EnumChildWindows => EnumChildWindows as *const (),
        Cp2077Api::EnumDisplaySettingsExW => EnumDisplaySettingsExW as *const (),
        Cp2077Api::EnumThreadWindows => EnumThreadWindows as *const (),
        Cp2077Api::EqualRect => EqualRect as *const (),
        Cp2077Api::FindWindowExW => FindWindowExW as *const (),
        Cp2077Api::FindWindowW => FindWindowW as *const (),
        Cp2077Api::FlashWindowEx => FlashWindowEx as *const (),
        Cp2077Api::GetAncestor => GetAncestor as *const (),
        Cp2077Api::GetAutoRotationState => GetAutoRotationState as *const (),
        Cp2077Api::GetCapture => GetCapture as *const (),
        Cp2077Api::GetCaretBlinkTime => GetCaretBlinkTime as *const (),
        Cp2077Api::GetClassInfoW => GetClassInfoW as *const (),
        Cp2077Api::GetClassLongPtrW => GetClassLongPtrW as *const (),
        Cp2077Api::GetClassNameW => GetClassNameW as *const (),
        Cp2077Api::GetClassWord => GetClassWord as *const (),
        Cp2077Api::GetClipboardFormatNameW => GetClipboardFormatNameW as *const (),
        Cp2077Api::GetClipboardSequenceNumber => GetClipboardSequenceNumber as *const (),
        Cp2077Api::GetCursorInfo => GetCursorInfo as *const (),
        Cp2077Api::GetDlgItem => GetDlgItem as *const (),
        Cp2077Api::GetDoubleClickTime => GetDoubleClickTime as *const (),
        Cp2077Api::GetGUIThreadInfo => GetGUIThreadInfo as *const (),
        Cp2077Api::GetGestureInfo => GetGestureInfo as *const (),
        Cp2077Api::GetIconInfo => GetIconInfo as *const (),
        Cp2077Api::GetKeyboardLayout => GetKeyboardLayout as *const (),
        Cp2077Api::GetKeyboardLayoutList => GetKeyboardLayoutList as *const (),
        Cp2077Api::GetKeyboardLayoutNameA => GetKeyboardLayoutNameA as *const (),
        Cp2077Api::GetKeyboardLayoutNameW => GetKeyboardLayoutNameW as *const (),
        Cp2077Api::GetKeyboardState => GetKeyboardState as *const (),
        Cp2077Api::GetLastInputInfo => GetLastInputInfo as *const (),
        Cp2077Api::GetLayeredWindowAttributes => GetLayeredWindowAttributes as *const (),
        Cp2077Api::GetMessageExtraInfo => GetMessageExtraInfo as *const (),
        Cp2077Api::GetMessageTime => GetMessageTime as *const (),
        Cp2077Api::GetOpenClipboardWindow => GetOpenClipboardWindow as *const (),
        Cp2077Api::GetPointerFrameTouchInfo => GetPointerFrameTouchInfo as *const (),
        Cp2077Api::GetPointerType => GetPointerType as *const (),
        Cp2077Api::GetPropW => GetPropW as *const (),
        Cp2077Api::GetQueueStatus => GetQueueStatus as *const (),
        Cp2077Api::GetRawInputDeviceInfoA => GetRawInputDeviceInfoA as *const (),
        Cp2077Api::GetRawInputDeviceInfoW => GetRawInputDeviceInfoW as *const (),
        Cp2077Api::GetRawInputDeviceList => GetRawInputDeviceList as *const (),
        Cp2077Api::GetSysColor => GetSysColor as *const (),
        Cp2077Api::GetSystemMenu => GetSystemMenu as *const (),
        Cp2077Api::GetThreadDesktop => GetThreadDesktop as *const (),
        Cp2077Api::GetTouchInputInfo => GetTouchInputInfo as *const (),
        Cp2077Api::GetUpdateRect => GetUpdateRect as *const (),
        Cp2077Api::GetWindowPlacement => GetWindowPlacement as *const (),
        Cp2077Api::GetWindowRgn => GetWindowRgn as *const (),
        Cp2077Api::GetWindowTextLengthW => GetWindowTextLengthW as *const (),
        Cp2077Api::GetWindowTextW => GetWindowTextW as *const (),
        Cp2077Api::InSendMessage => InSendMessage as *const (),
        Cp2077Api::InSendMessageEx => InSendMessageEx as *const (),
        Cp2077Api::InflateRect => InflateRect as *const (),
        Cp2077Api::InjectSyntheticPointerInput => InjectSyntheticPointerInput as *const (),
        Cp2077Api::IsChild => IsChild as *const (),
        Cp2077Api::IsGUIThread => IsGUIThread as *const (),
        Cp2077Api::IsIconic => IsIconic as *const (),
        Cp2077Api::IsRectEmpty => IsRectEmpty as *const (),
        Cp2077Api::IsWindowEnabled => IsWindowEnabled as *const (),
        Cp2077Api::KillTimer => KillTimer as *const (),
        Cp2077Api::LoadImageW => LoadImageW as *const (),
        Cp2077Api::LoadKeyboardLayoutA => LoadKeyboardLayoutA as *const (),
        Cp2077Api::MapVirtualKeyExW => MapVirtualKeyExW as *const (),
        Cp2077Api::MapWindowPoints => MapWindowPoints as *const (),
        Cp2077Api::MessageBeep => MessageBeep as *const (),
        Cp2077Api::MonitorFromRect => MonitorFromRect as *const (),
        Cp2077Api::MsgWaitForMultipleObjects => MsgWaitForMultipleObjects as *const (),
        Cp2077Api::MsgWaitForMultipleObjectsEx => MsgWaitForMultipleObjectsEx as *const (),
        Cp2077Api::NotifyWinEvent => NotifyWinEvent as *const (),
        Cp2077Api::OpenInputDesktop => OpenInputDesktop as *const (),
        Cp2077Api::PrintWindow => PrintWindow as *const (),
        Cp2077Api::PtInRect => PtInRect as *const (),
        Cp2077Api::RedrawWindow => RedrawWindow as *const (),
        Cp2077Api::RegisterPowerSettingNotification => RegisterPowerSettingNotification as *const (),
        Cp2077Api::RegisterTouchWindow => RegisterTouchWindow as *const (),
        Cp2077Api::RegisterWindowMessageW => RegisterWindowMessageW as *const (),
        Cp2077Api::RemovePropW => RemovePropW as *const (),
        Cp2077Api::ReplyMessage => ReplyMessage as *const (),
        Cp2077Api::SendInput => SendInput as *const (),
        Cp2077Api::SendMessageTimeoutW => SendMessageTimeoutW as *const (),
        Cp2077Api::SendNotifyMessageW => SendNotifyMessageW as *const (),
        Cp2077Api::SetCaretPos => SetCaretPos as *const (),
        Cp2077Api::SetClassLongPtrW => SetClassLongPtrW as *const (),
        Cp2077Api::SetGestureConfig => SetGestureConfig as *const (),
        Cp2077Api::SetKeyboardState => SetKeyboardState as *const (),
        Cp2077Api::SetMenuItemInfoW => SetMenuItemInfoW as *const (),
        Cp2077Api::SetParent => SetParent as *const (),
        Cp2077Api::SetPropW => SetPropW as *const (),
        Cp2077Api::SetRectEmpty => SetRectEmpty as *const (),
        Cp2077Api::SetSysColors => SetSysColors as *const (),
        Cp2077Api::SetThreadDesktop => SetThreadDesktop as *const (),
        Cp2077Api::SetTimer => SetTimer as *const (),
        Cp2077Api::SetWinEventHook => SetWinEventHook as *const (),
        Cp2077Api::SetWindowPlacement => SetWindowPlacement as *const (),
        Cp2077Api::SetWindowsHookExW => SetWindowsHookExW as *const (),
        Cp2077Api::ShowCaret => ShowCaret as *const (),
        Cp2077Api::SystemParametersInfoA => SystemParametersInfoA as *const (),
        Cp2077Api::ToUnicodeEx => ToUnicodeEx as *const (),
        Cp2077Api::TrackPopupMenu => TrackPopupMenu as *const (),
        Cp2077Api::UnhookWinEvent => UnhookWinEvent as *const (),
        Cp2077Api::UnhookWindowsHookEx => UnhookWindowsHookEx as *const (),
        Cp2077Api::UnloadKeyboardLayout => UnloadKeyboardLayout as *const (),
        Cp2077Api::UnregisterPowerSettingNotification => UnregisterPowerSettingNotification as *const (),
        Cp2077Api::UpdateLayeredWindow => UpdateLayeredWindow as *const (),
        Cp2077Api::WindowFromPoint => WindowFromPoint as *const (),
        Cp2077Api::wsprintfW => wsprintfW as *const (),
        // gdi32
        Cp2077Api::AbortDoc => AbortDoc as *const (),
        Cp2077Api::BeginPath => BeginPath as *const (),
        Cp2077Api::ChoosePixelFormat => ChoosePixelFormat as *const (),
        Cp2077Api::CloseFigure => CloseFigure as *const (),
        Cp2077Api::CreateBitmap => CreateBitmap as *const (),
        Cp2077Api::CreateDCW => CreateDCW as *const (),
        Cp2077Api::CreateDIBitmap => CreateDIBitmap as *const (),
        Cp2077Api::CreateFontIndirectW => CreateFontIndirectW as *const (),
        Cp2077Api::CreateICW => CreateICW as *const (),
        Cp2077Api::CreateRectRgn => CreateRectRgn as *const (),
        Cp2077Api::EndDoc => EndDoc as *const (),
        Cp2077Api::EndPage => EndPage as *const (),
        Cp2077Api::EndPath => EndPath as *const (),
        Cp2077Api::ExtCreatePen => ExtCreatePen as *const (),
        Cp2077Api::ExtCreateRegion => ExtCreateRegion as *const (),
        Cp2077Api::ExtEscape => ExtEscape as *const (),
        Cp2077Api::ExtSelectClipRgn => ExtSelectClipRgn as *const (),
        Cp2077Api::ExtTextOutW => ExtTextOutW as *const (),
        Cp2077Api::FillPath => FillPath as *const (),
        Cp2077Api::GdiFlush => GdiFlush as *const (),
        Cp2077Api::GetCharWidth32A => GetCharWidth32A as *const (),
        Cp2077Api::GetClipBox => GetClipBox as *const (),
        Cp2077Api::GetClipRgn => GetClipRgn as *const (),
        Cp2077Api::GetDIBits => GetDIBits as *const (),
        Cp2077Api::GetFontData => GetFontData as *const (),
        Cp2077Api::GetFontUnicodeRanges => GetFontUnicodeRanges as *const (),
        Cp2077Api::GetGlyphIndicesW => GetGlyphIndicesW as *const (),
        Cp2077Api::GetGlyphOutlineW => GetGlyphOutlineW as *const (),
        Cp2077Api::GetGraphicsMode => GetGraphicsMode as *const (),
        Cp2077Api::GetICMProfileW => GetICMProfileW as *const (),
        Cp2077Api::GetOutlineTextMetricsA => GetOutlineTextMetricsA as *const (),
        Cp2077Api::GetRandomRgn => GetRandomRgn as *const (),
        Cp2077Api::GetRegionData => GetRegionData as *const (),
        Cp2077Api::GetRgnBox => GetRgnBox as *const (),
        Cp2077Api::GetTextMetricsA => GetTextMetricsA as *const (),
        Cp2077Api::GetTextMetricsW => GetTextMetricsW as *const (),
        Cp2077Api::GetWorldTransform => GetWorldTransform as *const (),
        Cp2077Api::IntersectClipRect => IntersectClipRect as *const (),
        Cp2077Api::LineTo => LineTo as *const (),
        Cp2077Api::ModifyWorldTransform => ModifyWorldTransform as *const (),
        Cp2077Api::MoveToEx => MoveToEx as *const (),
        Cp2077Api::OffsetRgn => OffsetRgn as *const (),
        Cp2077Api::PolyBezierTo => PolyBezierTo as *const (),
        Cp2077Api::PolyDraw => PolyDraw as *const (),
        Cp2077Api::RestoreDC => RestoreDC as *const (),
        Cp2077Api::SaveDC => SaveDC as *const (),
        Cp2077Api::SelectClipPath => SelectClipPath as *const (),
        Cp2077Api::SelectClipRgn => SelectClipRgn as *const (),
        Cp2077Api::SetBkMode => SetBkMode as *const (),
        Cp2077Api::SetBrushOrgEx => SetBrushOrgEx as *const (),
        Cp2077Api::SetGraphicsMode => SetGraphicsMode as *const (),
        Cp2077Api::SetMapMode => SetMapMode as *const (),
        Cp2077Api::SetMiterLimit => SetMiterLimit as *const (),
        Cp2077Api::SetPixelFormat => SetPixelFormat as *const (),
        Cp2077Api::SetPolyFillMode => SetPolyFillMode as *const (),
        Cp2077Api::SetStretchBltMode => SetStretchBltMode as *const (),
        Cp2077Api::SetTextAlign => SetTextAlign as *const (),
        Cp2077Api::SetTextColor => SetTextColor as *const (),
        Cp2077Api::SetWorldTransform => SetWorldTransform as *const (),
        Cp2077Api::StartDocW => StartDocW as *const (),
        Cp2077Api::StartPage => StartPage as *const (),
        Cp2077Api::StrokeAndFillPath => StrokeAndFillPath as *const (),
        Cp2077Api::StrokePath => StrokePath as *const (),
        Cp2077Api::SwapBuffers => SwapBuffers as *const (),
        Cp2077Api::WidenPath => WidenPath as *const (),
        _ => return None,
    })
}
