#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Extended `user32.dll` and `gdi32.dll` Win64 APIs used by Gecko/Firefox and
//! desktop Win64 applications (window properties, custom window messages,
//! system colors, DPI/metrics, regions, fonts, text metrics, and MsgWait).

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use aluminos_win64::extended_abi::ExtendedWin32Api;
use aluminos_win64::security::Token;
use aluminos_win64::window::{INPUT_DESKTOP, SESSION_SID, WINDOW_STATION, object_descriptor};
use spin::Mutex;

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{
    WUO_DESKTOP_ALL, WUO_READ_CONTROL, WUO_STATION_ALL, WUO_WRITE_DAC, WUO_WRITE_OWNER,
    wuo_close, wuo_commit_create, wuo_expand_access, wuo_probe_create, wuo_query_handle, wuo_reset,
    wuo_retire_process, wuo_select, wuo_station, wut_due_status, wut_has_active, wut_kill_timer,
    wut_peek_due, wut_reset, wut_retire_timers, wut_set_timer,
};
use crate::win64_extended::{copy, fail, get, kernel, put, wide, write_text};
use crate::win64_runtime::cp2077 as rt;

struct UserObjectMeta {
    name: String,
    dacl: Vec<u8>,
}

static USER_OBJECT_META: Mutex<BTreeMap<u64, UserObjectMeta>> = Mutex::new(BTreeMap::new());
static NEXT_WIN_MSG: AtomicU32 = AtomicU32::new(0xC000);
static REGISTERED_MSGS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());
static WINDOW_PROPS: Mutex<BTreeMap<(u64, String), u64>> = Mutex::new(BTreeMap::new());
static NEXT_GDI_HANDLE: AtomicU32 = AtomicU32::new(0x5200_0001);

fn user_object_name_hash(name: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

pub(crate) fn user_object_station(pid: u32) -> u64 {
    wuo_station(pid, WINDOW_STATION)
}

pub(crate) fn retire_user_objects(pid: u32) {
    let mut meta = USER_OBJECT_META.lock();
    let res = wuo_retire_process(pid);
    let count = (res.retired_count as usize).min(res.retired_objects.len());
    for i in 0..count {
        meta.remove(&res.retired_objects[i]);
    }
}

pub(crate) fn user_object_info(pid: u32, h: u64) -> Result<(bool, String), u32> {
    match h {
        WINDOW_STATION => Ok((false, String::from("WinSta0"))),
        INPUT_DESKTOP => Ok((true, String::from("Default"))),
        _ => {
            let meta = USER_OBJECT_META.lock();
            let info = wuo_query_handle(pid, h);
            if info.error != 0 {
                return Err(info.error);
            }
            let name = meta
                .get(&info.object_id)
                .map(|m| m.name.clone())
                .unwrap_or_default();
            Ok((info.desktop, name))
        }
    }
}

pub(crate) fn user_object_descriptor(pid: u32, h: u64, fields: u32) -> Result<Vec<u8>, u32> {
    if matches!(h, WINDOW_STATION | INPUT_DESKTOP) {
        return aluminos_win64::window::user_object_descriptor(h, fields);
    }
    let meta = USER_OBJECT_META.lock();
    let info = wuo_query_handle(pid, h);
    if info.error != 0 {
        return Err(info.error);
    }
    if info.granted & WUO_READ_CONTROL == 0 {
        return Err(5);
    }
    let obj = meta.get(&info.object_id).ok_or(6u32)?;
    object_descriptor(&obj.dacl, fields)
}

pub(crate) fn user_object_set_security(
    pid: u32,
    h: u64,
    owner: Option<[u8; 12]>,
    dacl: Option<Vec<u8>>,
) -> Result<(), u32> {
    if matches!(h, WINDOW_STATION | INPUT_DESKTOP) {
        return Err(5);
    }
    let mut meta = USER_OBJECT_META.lock();
    let info = wuo_query_handle(pid, h);
    if info.error != 0 {
        return Err(info.error);
    }
    if let Some(sid) = owner {
        if info.granted & WUO_WRITE_OWNER == 0 {
            return Err(5);
        }
        if sid != SESSION_SID {
            return Err(1307);
        }
    }
    if let Some(acl) = dacl {
        if info.granted & WUO_WRITE_DAC == 0 {
            return Err(5);
        }
        let merged = aluminos_win64::security::merge_acl(Some(&acl), &[])?;
        meta.get_mut(&info.object_id).ok_or(6u32)?.dacl = merged;
    }
    Ok(())
}

fn user_object_create(
    pid: u32,
    desktop: bool,
    name: Option<String>,
    exclusive: bool,
    access: u32,
    dacl: Vec<u8>,
    token: &Token,
) -> Result<u64, u32> {
    let mut meta = USER_OBJECT_META.lock();
    if desktop && wuo_station(pid, WINDOW_STATION) == WINDOW_STATION
        && name.as_ref().is_some_and(|s| s.eq_ignore_ascii_case("Default"))
    {
        return Err(5);
    }
    let (resolved_name, has_name, initial_hash) = match name {
        Some(s) if !s.is_empty() && !s.contains('\\') && s.encode_utf16().count() < 256 => {
            if !desktop && s.eq_ignore_ascii_case("WinSta0") {
                return Err(5);
            }
            let hash = user_object_name_hash(&s);
            (Some(s), true, hash)
        }
        None if !desktop => (None, false, 0),
        _ => return Err(123),
    };
    let probe = wuo_probe_create(pid, desktop, initial_hash, has_name, exclusive, WINDOW_STATION);
    if probe.error != 0 {
        return Err(probe.error);
    }
    let final_name = resolved_name
        .unwrap_or_else(|| format!("Service-{pid:x}-{:x}", probe.next_handle));
    let final_hash = if has_name { initial_hash } else { user_object_name_hash(&final_name) };
    let acl_slice: &[u8] = if probe.existing_object != 0 {
        meta.get(&probe.existing_object)
            .map_or(dacl.as_slice(), |m| m.dacl.as_slice())
    } else {
        dacl.as_slice()
    };
    let all = if desktop { WUO_DESKTOP_ALL } else { WUO_STATION_ALL };
    let generic = [0x8000_0000, 0x4000_0000, 0x2000_0000, 0x1000_0000]
        .map(|bit| wuo_expand_access(bit, desktop));
    let permitted = token.allowed(acl_slice, generic)? & all;
    let creator_mgmt = !token.restricted && token.member(&SESSION_SID);
    let committed = wuo_commit_create(
        pid,
        desktop,
        final_hash,
        exclusive,
        access,
        permitted,
        creator_mgmt,
        WINDOW_STATION,
    );
    if committed.error != 0 {
        return Err(committed.error);
    }
    if committed.created_new {
        meta.insert(
            committed.object_id,
            UserObjectMeta { name: final_name, dacl },
        );
    }
    Ok(committed.handle)
}

fn user_object_close(pid: u32, h: u64, desktop: bool) -> Result<(), u32> {
    let mut meta = USER_OBJECT_META.lock();
    let res = wuo_close(pid, h, desktop, WINDOW_STATION);
    if res.error != 0 {
        return Err(res.error);
    }
    let count = (res.retired_count as usize).min(res.retired_objects.len());
    for i in 0..count {
        meta.remove(&res.retired_objects[i]);
    }
    Ok(())
}

/// Clear process-scoped window properties, registered message atoms, timers,
/// and extended GDI handles between Win64 process runs.
pub fn reset() {
    USER_OBJECT_META.lock().clear();
    wuo_reset();
    NEXT_WIN_MSG.store(0xC000, Ordering::Relaxed);
    REGISTERED_MSGS.lock().clear();
    WINDOW_PROPS.lock().clear();
    NEXT_GDI_HANDLE.store(0x5200_0001, Ordering::Relaxed);
    wut_reset();
}

#[inline]
pub(crate) fn register_message(name: Option<String>) -> u32 {
    let Some(name) = name.filter(|s| !s.is_empty()) else { return fail(87); };
    let mut map = REGISTERED_MSGS.lock();
    if let Some(&id) = map.get(&name) { return id; }
    let id = NEXT_WIN_MSG.load(Ordering::Relaxed);
    if id > 0xffff { return fail(8); }
    NEXT_WIN_MSG.store(id + 1, Ordering::Relaxed);
    map.insert(name, id);
    id
}

pub fn has_active_timers() -> bool {
    wut_has_active()
}

/// Check whether any `SetTimer` timer owned by `caller_tid` is due at `now_ns`.
/// Returns `(any_due, any_unseen)` and marks due timers as seen when `mark_seen`
/// is true (matching Win32 `GetQueueStatus` HIWORD vs LOWORD semantics).
pub fn due_timer_status(caller_tid: u64, now_ns: u64, mark_seen: bool) -> (bool, bool) {
    let status = wut_due_status(caller_tid, now_ns, mark_seen);
    (status.any_due, status.any_unseen)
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
    let hit = wut_peek_due(caller_tid, hwnd_filter, now_ns, remove);
    hit.found.then_some((hit.hwnd, hit.id, hit.cb))
}

pub(crate) fn retire_timers(hwnd: Option<u64>, tid: u64) {
    if let Some(h) = hwnd {
        WINDOW_PROPS.lock().retain(|(owner, _), _| *owner != h);
    }
    wut_retire_timers(hwnd.is_some(), hwnd.unwrap_or(0), tid);
}

pub(crate) fn set_timer(hwnd: u64, id: u64, elapse: u32, cb: u64, tolerance: u32) -> u64 {
    let owner_tid = rt::full_tid();
    if !rt::user_queue() { return u64::from(fail(8)); }
    if hwnd != 0 && !rt::owns_window(hwnd, owner_tid) {
        return u64::from(fail(1400));
    }
    let mut out_id = 0u64;
    let err = wut_set_timer(owner_tid, hwnd, id, elapse, cb, tolerance, rt::now_ns(), &mut out_id);
    if err != 0 {
        return u64::from(fail(err));
    }
    out_id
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
    ($($vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block)*) => {
        win64_fn! {
            $($vis fn $name($($arg: $ty),*) $(-> $ret)? {
                kernel(|_| $body)
            })*
        }
    };
}

win64_fn! {
pub(crate) fn MonitorFromRect(rect: u64, flags: u32) -> u64 {
    kernel(|teb| get(rect).map_or(0, |r| primary_monitor(r, flags, teb)))
}
pub(crate) fn MonitorFromPoint(point: u64, flags: u32) -> u64 {
    let (x, y) = (point as i32, (point >> 32) as i32);
    kernel(|teb| primary_monitor([x, y, x.saturating_add(1), y.saturating_add(1)], flags, teb))
}
pub(crate) fn MonitorFromWindow(hwnd: u64, flags: u32) -> u64 {
    kernel(|teb| {
        let mut r = aluminos_win64::window::WinRect::default();
        if rt::rect(hwnd, &mut r) == 0 { return primary_monitor([0; 4], flags, teb); }
        let ptr = core::ptr::from_mut(&mut r) as u64;
        if rt::translate(hwnd, 0, ptr, 2).is_none() { return primary_monitor([0; 4], flags, teb); }
        let r = [
            crate::win64_runtime::scale_physical_to_thread(r.left, teb),
            crate::win64_runtime::scale_physical_to_thread(r.top, teb),
            crate::win64_runtime::scale_physical_to_thread(r.right, teb),
            crate::win64_runtime::scale_physical_to_thread(r.bottom, teb),
        ];
        primary_monitor(r, flags, teb)
    })
}
pub(crate) fn GetMonitorInfoW(monitor: u64, info: u64) -> u32 {
    kernel(|teb| monitor_info(monitor, info, true, teb))
}
pub(crate) fn GetMonitorInfoA(monitor: u64, info: u64) -> u32 {
    kernel(|teb| monitor_info(monitor, info, false, teb))
}
fn MsgWaitForMultipleObjects(count: u32, handles: u64, wait_all: u32, timeout_ms: u32, wake_mask: u32) -> u32 {
    rt::exit_if_cancelled();
    let flags = if wait_all != 0 { 1 } else { 0 };
    let res = kernel(|_| rt::msg_wait_multiple(count, handles, timeout_ms, wake_mask, flags));
    rt::exit_if_cancelled();
    res
}
fn MsgWaitForMultipleObjectsEx(count: u32, handles: u64, timeout_ms: u32, wake_mask: u32, flags: u32) -> u32 {
    rt::exit_if_cancelled();
    let res = kernel(|_| rt::msg_wait_multiple(count, handles, timeout_ms, wake_mask, flags));
    rt::exit_if_cancelled();
    res
}
fn SystemParametersInfoA(action: u32, _ui_param: u32, pv_param: u64, _win_ini: u32) -> u32 {
    match action {
        0x0030 => kernel(|teb| { // SPI_GETWORKAREA
            let (w, h) = crate::win64_runtime::thread_output_size(teb);
            if pv_param != 0 { put(pv_param, [0i32, 0, w as i32, h as i32]); }
            1
        }),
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
}

fn write_window_name(text:Option<String>,buf:u64,max:i32)->i32 {
    if buf==0 || max<=0 {return 0;}
    let Some(text)=text else {put(buf,0u16);return fail(1400) as i32;};
    let mut count=0;
    for unit in text.encode_utf16().take(max as usize-1) {
        put(buf+2*count,unit);
        count+=1;
    }
    put(buf+2*count,0u16);
    count as i32
}

// Preserve ordered ACEs, including explicit denials for restricted tokens.
fn user_acl(sa: u64, all: u32) -> Result<alloc::vec::Vec<u8>, u32> {
    let default = || aluminos_win64::window::owner_acl(all);
    if sa == 0 { return Ok(default()); }
    if get::<u32>(sa) != Some(24) { return Err(87); }
    if get::<u32>(sa + 16) != Some(0) { return Err(50); }
    let sd = get::<u64>(sa + 8).ok_or(87u32)?;
    if sd == 0 { return Ok(default()); }
    let control = get::<u16>(sd + 2).ok_or(1338u32)?;
    if get::<u8>(sd) != Some(1) || control & !0x800f != 0 { return Err(50); }
    let part = |index: u64| -> Result<u64, u32> {
        if control & 0x8000 == 0 { return get::<u64>(sd + 8 + index * 8).ok_or(1338); }
        match get::<u32>(sd + 4 + index * 4) {
            Some(0) => Ok(0),
            Some(off) if off >= 20 && off % 4 == 0 => sd.checked_add(u64::from(off)).ok_or(1338),
            _ => Err(1338),
        }
    };
    for index in 0..2 {
        let sid = part(index)?;
        if sid != 0 && get::<[u8; 12]>(sid) != Some(SESSION_SID) { return Err(50); }
    }
    if control & 4 == 0 { return Ok(default()); }
    crate::win64_security::read_acl(part(3)?)
}

fn create_user_object(desktop: bool, name: u64, flags: u32, access: u32, sa: u64) -> u64 {
    let acl = user_acl(sa, if desktop { WUO_DESKTOP_ALL } else { WUO_STATION_ALL });
    let result = acl.and_then(|dacl| {
        if flags > 1 || (desktop && flags != 0) { return Err(50); }
        let name = if name == 0 { None } else { Some(wide(name).ok_or(123u32)?) };
        let pid = rt::pid();
        user_object_create(pid, desktop, name, flags == 1, access, dacl, &crate::win64_security::session())
    });
    crate::browser_guest::wait_tracing::win64_event(format_args!(
        "user-object create desktop={desktop} flags={flags:#x} access={access:#x} result={result:?}"
    ));
    result.unwrap_or_else(|code| u64::from(fail(code)))
}

fn primary_monitor([left, top, right, bottom]: [i32; 4], flags: u32, teb: u64) -> u64 {
    let (width, height) = crate::win64_runtime::thread_output_size(teb);
    let intersects = left < right && top < bottom && right > 0 && bottom > 0
        && left < width as i32 && top < height as i32;
    u64::from(intersects || matches!(flags, 1 | 2))
}

fn monitor_info(monitor: u64, info: u64, unicode: bool, teb: u64) -> u32 {
    if monitor != 1 { return fail(1461); }
    let size = get::<u32>(info).unwrap_or(0);
    if size != 40 && size != (if unicode { 104 } else { 72 }) { return fail(87); }
    let (w, h) = crate::win64_runtime::thread_output_size(teb);
    let rect = [0i32, 0, w as i32, h as i32];
    put(info + 4, rect);
    put(info + 20, rect);
    put(info + 36, 1u32);
    if size > 40 {
        let device = r"\\.\DISPLAY1";
        if unicode { write_text(device, info + 40, 32); }
        else { crate::win64_extended::write_ansi(device, info + 40, 32); }
    }
    1
}

kwin64_fn! {
// --- user32.dll ---
fn CreateWindowStationW(name: u64, flags: u32, access: u32, sa: u64) -> u64 {
    create_user_object(false, name, flags, access, sa)
}
fn CreateDesktopW(name: u64, device: u64, mode: u64, flags: u32, access: u32, sa: u64) -> u64 {
    if device != 0 || mode != 0 { return u64::from(fail(87)); }
    create_user_object(true, name, flags, access, sa)
}
fn SetProcessWindowStation(h: u64) -> u32 {
    match wuo_select(rt::pid(), h, WINDOW_STATION) {
        0 => 1,
        code => fail(code),
    }
}
fn CloseWindowStation(h: u64) -> u32 {
    user_object_close(rt::pid(), h, false).map_or_else(fail, |_| 1)
}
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
    kernel(|_| register_message(wide(name)))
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
    kernel(|_| rt::queue_status(flags))
}
fn IsGUIThread(convert: u32) -> u32 {
    kernel(|_| u32::from(if convert != 0 { rt::user_queue() } else {
        crate::derpl_bridge::ww_has_queue(rt::pid(), rt::full_tid())
    }))
}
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
pub(crate) fn GetWindow(hwnd: u64, command: u32) -> u64 {
    kernel(|_| rt::related_window(hwnd, command)).unwrap_or_else(|e| u64::from(fail(e)))
}
fn CharLowerW(s:u64)->u64 { crate::win64_extended::case_string(s,false) }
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
    let pos = rt::cursor();
    put(ci + 4, 1u32); // CURSOR_SHOWING
    put(ci + 8, 1u64); // non-null HCURSOR
    put(ci + 16, [pos.x, pos.y]);
    1
}
fn GetAutoRotationState(state: u64) -> u32 {
    if state != 0 { put(state, 0x0000_0040u32); } // AR_NOT_SUPPORTED
    1
}
fn SetTimer(hwnd: u64, id: u64, elapse: u32, cb: u64) -> u64 {
    kernel(|_| set_timer(hwnd, id, elapse, cb, 0))
}
fn KillTimer(hwnd: u64, id: u64) -> u32 {
    u32::from(wut_kill_timer(rt::full_tid(), hwnd, id))
}
fn GetWindowTextW(hwnd:u64,buf:u64,max:i32)->i32 {
    kernel(|_|write_window_name(rt::window_title(hwnd),buf,max))
}
fn GetWindowTextLengthW(hwnd:u64)->i32 {
    kernel(|_|rt::window_title(hwnd).map_or(0,|s|s.encode_utf16().count() as i32))
}
fn GetClassNameW(hwnd:u64,buf:u64,max:i32)->i32 {
    kernel(|_|write_window_name(rt::window_class(hwnd),buf,max))
}
fn GetClassInfoW(_inst: u64, name: u64, wc: u64) -> u32 {
    if wc == 0 {
        return fail(87);
    }
    let Some((atom, style, wnd_proc, instance)) = kernel(|_| rt::class_info(name, true)) else {
        return fail(1411); // ERROR_CLASS_DOES_NOT_EXIST
    };
    copy(wc, &[0u8; 72]);
    put(wc, style);
    put(wc + 0x08, wnd_proc);
    put(wc + 0x18, instance);
    put(wc + 0x40, name);
    u32::from(atom)
}
pub(crate) fn UnregisterClassA(name: u64, _inst: u64) -> u32 {
    match kernel(|_| rt::unregister_class(name, false)) {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}
pub(crate) fn UnregisterClassW(name: u64, _inst: u64) -> u32 {
    match kernel(|_| rt::unregister_class(name, true)) {
        Ok(()) => 1,
        Err(code) => fail(code),
    }
}
fn GetClassLongPtrW(_hwnd: u64, _idx: i32) -> u64 { 0 }
fn SetClassLongPtrW(_hwnd: u64, _idx: i32, _val: u64) -> u64 { 0 }
fn GetClassWord(_hwnd: u64, _idx: i32) -> u16 { 0 }
fn GetAncestor(hwnd: u64, flags: u32) -> u64 { kernel(|_| rt::ancestor(hwnd, flags)) }
fn EnableWindow(hwnd: u64, enable: u32) -> u32 {
    let old = rt::window_long(hwnd, -16);
    let new = if enable == 0 { old | 0x0800_0000 } else { old & !0x0800_0000 };
    if new != old { rt::set_window_long_ptr(hwnd, -16, new); }
    u32::from(old & 0x0800_0000 != 0)
}
fn IsWindowEnabled(hwnd: u64) -> u32 {
    u32::from(rt::window_exists(hwnd) != 0 && rt::window_long(hwnd, -16) & 0x0800_0000 == 0)
}
fn IsIconic(_hwnd: u64) -> u32 { 0 }
fn IsChild(parent: u64, child: u64) -> u32 { kernel(|_| u32::from(rt::child_of(parent, child))) }
fn BringWindowToTop(hwnd: u64) -> u32 { kernel(|_| rt::raise_window(hwnd)) }
fn AnimateWindow(_hwnd: u64, _time: u32, _flags: u32) -> u32 { 1 }
fn BroadcastSystemMessageW(_flags: u32, _info: u64, _msg: u32, _w: u64, _l: u64) -> i32 { 1 }
fn CallNextHookEx(_hhk: u64, _code: i32, _w: u64, _l: u64) -> i64 { 0 }
fn CloseDesktop(h: u64) -> u32 {
    user_object_close(rt::pid(), h, true).map_or_else(fail, |_| 1)
}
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
fn EnumChildWindows(parent: u64, cb: u64, lparam: u64) -> u32 {
    if cb == 0 { return fail(87); }
    let teb = rt::callback_teb();
    u32::from(rt::enum_windows(parent, None).into_iter().all(|h|
        rt::window_exists(h) == 0 || crate::win64_extended::callback(cb, [h, lparam], teb) != 0))
}
fn EnumThreadWindows(tid: u32, cb: u64, lparam: u64) -> u32 {
    if cb == 0 { return fail(87); }
    let teb = rt::callback_teb();
    u32::from(rt::enum_windows(0, Some(tid)).into_iter().all(|h|
        rt::window_exists(h) == 0 || crate::win64_extended::callback(cb, [h, lparam], teb) != 0))
}
fn FindWindowW(class:u64,title:u64)->u64 { FindWindowExW(0,0,class,title) }
fn FindWindowExW(parent:u64,after:u64,class:u64,title:u64)->u64 { kernel(|_|rt::find_window(parent,after,class,title,true)) }
fn FlashWindowEx(_info: u64) -> u32 { 0 }
fn GetCapture() -> u64 { kernel(|_| rt::capture()) }
fn GetClipboardFormatNameW(_fmt: u32, _buf: u64, _max: i32) -> i32 { 0 }
fn GetClipboardSequenceNumber() -> u32 { 1 }
fn GetOpenClipboardWindow() -> u64 { 0 }
fn GetDlgItem(_dlg: u64, _id: i32) -> u64 { 0 }
fn GetGUIThreadInfo(tid: u32, info: u64) -> u32 {
    if get::<u32>(info) != Some(72) || info.checked_add(72).is_none() { return fail(87); }
    let Some(handles) = kernel(|_| rt::gui_thread_input(tid)) else { return fail(1444) };
    put(info + 4, 0u32);
    copy(info + 8, &handles);
    copy(info + 32, &[0u8; 40]);
    1
}
fn GetGestureInfo(_h: u64, _info: u64) -> u32 { 0 }
fn SetGestureConfig(_hwnd: u64, _res: u32, _cnt: u32, _cfg: u64, _cb: u32) -> u32 { 1 }
fn GetLayeredWindowAttributes(_hwnd: u64, _key: u64, _alpha: u64, _flags: u64) -> u32 { 0 }
fn UpdateLayeredWindow(_hwnd: u64, _dst: u64, _pt_dst: u64, _sz: u64, _src: u64, _pt_src: u64, _key: u32, _blend: u64, _flags: u32) -> u32 { 1 }
fn GetPointerFrameTouchInfo(_id: u32, _cnt: u64, _info: u64) -> u32 { 0 }
fn GetPointerDevices(count: u64, _devices: u64) -> u32 {
    // Mouse events arrive via raw input. No digitizers are enumerated yet.
    if count == 0 { return fail(87); }
    put(count, 0u32);
    1
}
fn GetPointerDevice(_device: u64, _info: u64) -> u32 { fail(6) }
fn GetPointerDeviceRects(_device: u64, _pointer: u64, _display: u64) -> u32 { fail(6) }
fn GetPointerPenInfo(_id: u32, _info: u64) -> u32 { fail(232) }
fn GetPointerPenInfoHistory(_id: u32, _count: u64, _info: u64) -> u32 { fail(232) }
fn GetPointerTouchInfo(_id: u32, _info: u64) -> u32 { fail(232) }
fn GetPointerTouchInfoHistory(_id: u32, _count: u64, _info: u64) -> u32 { fail(232) }
fn GetPointerType(id: u32, ty: u64) -> u32 {
    if id == aluminos_win64::window::POINTER_ID_MOUSE && ty != 0 {
        put(ty, aluminos_win64::window::PT_MOUSE);
        1
    } else {
        fail(87)
    }
}
fn EnableMouseInPointer(enable: i32) -> u32 {
    rt::enable_mouse_in_pointer(enable != 0)
}
fn IsMouseInPointerEnabled() -> u32 {
    rt::mouse_in_pointer_enabled()
}
fn GetKeyNameTextW(lparam: i32, buf: u64, size: i32) -> i32 {
    if buf == 0 || size <= 0 {
        return 0;
    }
    let scan = ((lparam as u32) >> 16) & 0xff;
    let label = match scan {
        0x01 => "Esc",
        0x0e => "Backspace",
        0x0f => "Tab",
        0x1c => "Enter",
        0x1d => "Ctrl",
        0x2a => "Shift",
        0x36 => "Right Shift",
        0x38 => "Alt",
        0x39 => "Space",
        0x3a => "Caps Lock",
        0x3b => "F1",
        0x3c => "F2",
        0x3d => "F3",
        0x3e => "F4",
        0x3f => "F5",
        0x40 => "F6",
        0x41 => "F7",
        0x42 => "F8",
        0x43 => "F9",
        0x44 => "F10",
        0x57 => "F11",
        0x58 => "F12",
        _ => "",
    };
    let text = if !label.is_empty() {
        String::from(label)
    } else {
        format!("Key{scan:02X}")
    };
    let written = write_text(&text, buf, size as u32);
    if written > 0 { (written - 1) as i32 } else { 0 }
}
fn raw_input_device_info(dev: u64, cmd: u32, data: u64, size: u64, wide: bool) -> u32 {
    const RIDI_PREPARSEDDATA: u32 = 0x2000_0005;
    const RIDI_DEVICENAME: u32 = 0x2000_0007;
    const RIDI_DEVICEINFO: u32 = 0x2000_000b;
    const RAW_MOUSE_HANDLE: u64 = 0x1001;
    const RAW_KBD_HANDLE: u64 = 0x1002;
    if size == 0 {
        return fail(87).wrapping_sub(1);
    }
    let Some(cap) = get::<u32>(size) else {
        return u32::MAX;
    };
    let is_mouse = dev == RAW_MOUSE_HANDLE;
    let is_kbd = dev == RAW_KBD_HANDLE;
    if !is_mouse && !is_kbd {
        return u32::MAX;
    }
    match cmd {
        RIDI_PREPARSEDDATA => {
            put(size, 0u32);
            0
        }
        RIDI_DEVICENAME => {
            let name = if is_mouse {
                r"\\?\HID#VID_0000&PID_0001#AluminOSMouse"
            } else {
                r"\\?\HID#VID_0000&PID_0002#AluminOSKeyboard"
            };
            let needed = (name.len() + 1) as u32;
            if data == 0 {
                put(size, needed);
                return 0;
            }
            if cap < needed {
                put(size, needed);
                return u32::MAX;
            }
            if wide {
                write_text(name, data, cap);
            } else {
                crate::win64_extended::write_ansi(name, data, cap);
            }
            put(size, needed);
            needed
        }
        RIDI_DEVICEINFO => {
            // sizeof(RID_DEVICE_INFO) == 32 bytes on Win64.
            const INFO_BYTES: u32 = 32;
            if data == 0 {
                put(size, INFO_BYTES);
                return 0;
            }
            if cap < INFO_BYTES {
                put(size, INFO_BYTES);
                return u32::MAX;
            }
            let mut buf = [0u8; 32];
            buf[0..4].copy_from_slice(&INFO_BYTES.to_le_bytes());
            if is_mouse {
                // dwType = RIM_TYPEMOUSE (0), dwId=1, dwNumberOfButtons=5, dwSampleRate=1000, fHasHorizontalWheel=1
                buf[4..8].copy_from_slice(&0u32.to_le_bytes());
                buf[8..12].copy_from_slice(&1u32.to_le_bytes());
                buf[12..16].copy_from_slice(&5u32.to_le_bytes());
                buf[16..20].copy_from_slice(&1000u32.to_le_bytes());
                buf[20..24].copy_from_slice(&1u32.to_le_bytes());
            } else {
                // dwType = RIM_TYPEKEYBOARD (1), dwType=4, dwSubType=0, dwKeyboardMode=1, dwNumberOfFunctionKeys=12, dwNumberOfIndicators=3, dwNumberOfKeysTotal=104
                buf[4..8].copy_from_slice(&1u32.to_le_bytes());
                buf[8..12].copy_from_slice(&4u32.to_le_bytes());
                buf[12..16].copy_from_slice(&0u32.to_le_bytes());
                buf[16..20].copy_from_slice(&1u32.to_le_bytes());
                buf[20..24].copy_from_slice(&12u32.to_le_bytes());
                buf[24..28].copy_from_slice(&3u32.to_le_bytes());
                buf[28..32].copy_from_slice(&104u32.to_le_bytes());
            }
            crate::win64_extended::copy(data, &buf);
            put(size, INFO_BYTES);
            INFO_BYTES
        }
        _ => u32::MAX,
    }
}
fn GetRawInputDeviceInfoA(dev: u64, cmd: u32, data: u64, size: u64) -> u32 {
    raw_input_device_info(dev, cmd, data, size, false)
}
fn GetRawInputDeviceInfoW(dev: u64, cmd: u32, data: u64, size: u64) -> u32 {
    raw_input_device_info(dev, cmd, data, size, true)
}
fn GetRawInputDeviceList(list: u64, num: u64, cb: u32) -> u32 {
    // sizeof(RAWINPUTDEVICELIST) == 16 on Win64: { HANDLE hDevice (8B); DWORD dwType (4B); pad (4B) }
    if num == 0 || cb != 16 {
        return fail(87).wrapping_sub(1);
    }
    const COUNT: u32 = 2;
    if list == 0 {
        put(num, COUNT);
        return 0;
    }
    let cap = get::<u32>(num).unwrap_or(0);
    if cap < COUNT {
        put(num, COUNT);
        let _ = fail(122); // ERROR_INSUFFICIENT_BUFFER
        return u32::MAX;
    }
    // Entry 0: RIM_TYPEMOUSE (0) — matches RawInputPacket::encode hDevice
    put(list, 0x1001u64);
    put(list + 8, 0u32);
    put(list + 12, 0u32);
    // Entry 1: RIM_TYPEKEYBOARD (1) — matches RawInputPacket::encode hDevice
    put(list + 16, 0x1002u64);
    put(list + 24, 1u32);
    put(list + 28, 0u32);
    put(num, COUNT);
    COUNT
}
fn GetSystemMenu(_hwnd: u64, _revert: u32) -> u64 { 0 }
fn SetMenuItemInfoW(_menu: u64, _item: u32, _by_pos: u32, _info: u64) -> u32 { 0 }
fn TrackPopupMenu(_menu: u64, _flags: u32, _x: i32, _y: i32, _res: i32, _hwnd: u64, _rect: u64) -> u32 { 0 }
fn GetThreadDesktop(_tid: u32) -> u64 { aluminos_win64::window::INPUT_DESKTOP }
fn SetThreadDesktop(h: u64) -> u32 {
    if h == INPUT_DESKTOP && user_object_station(rt::pid()) == WINDOW_STATION { 1 }
    else { fail(50) }
}
fn OpenInputDesktop(flags: u32, inherit: u32, access: u32) -> u64 {
    if flags != 0 || inherit != 0 || access & !0x0202_00c3 != 0
        || user_object_station(rt::pid()) != WINDOW_STATION { return u64::from(fail(5)); }
    INPUT_DESKTOP
}
fn GetTouchInputInfo(_h: u64, _cnt: u32, _inputs: u64, _cb: i32) -> u32 { 0 }
fn RegisterPointerDeviceNotifications(hwnd: u64, _notify_range: i32) -> u32 {
    // The native input path does not deliver digitizer arrival/range events.
    if rt::window_exists(hwnd) == 0 { fail(1400) } else { fail(50) }
}
fn RegisterTouchWindow(_hwnd: u64, _flags: u32) -> u32 { 1 }
fn GetUpdateRect(hwnd: u64, rect: u64, _erase: u32) -> u32 {
    let damage = rt::update_rect(hwnd, false);
    if rect != 0 && !put(rect, damage.unwrap_or_default().0) { return fail(87); }
    u32::from(damage.is_some())
}
fn GetWindowRgn(_hwnd: u64, _hrgn: u64) -> i32 { 0 }
fn MapWindowPoints(from:u64,to:u64,pts:u64,count:u32)->i32 {
    kernel(|_|rt::translate(from,to,pts,count)).map_or_else(||fail(87) as i32,
        |delta| i32::from(delta.x as u16) | (i32::from(delta.y as u16)<<16))
}
fn MessageBeep(_ty: u32) -> u32 { 1 }
fn NotifyWinEvent(_evt: u32, _hwnd: u64, _id_obj: i32, _id_child: i32) {}
fn PrintWindow(_hwnd: u64, _hdc: u64, _flags: u32) -> u32 { 0 }
fn RedrawWindow(hwnd: u64, rc: u64, rgn: u64, flags: u32) -> u32 {
    if rgn != 0 { return fail(50); }
    let rect = if rc == 0 { None } else { get(rc) };
    if rc != 0 && rect.is_none() { return fail(87); }
    if flags & 1 != 0 && !rt::invalidate(hwnd, rect, flags & 4 != 0) { return fail(1400); }
    if flags & 8 != 0 && !rt::validate(hwnd, rect) { return fail(1400); }
    if flags & 0x100 != 0 { return crate::win64_gdi::update_window(hwnd, rt::callback_teb()) as u32; }
    rt::window_exists(hwnd) as u32
}
fn RegisterPowerSettingNotification(_rec: u64, _guid: u64, _flags: u32) -> u64 { 0x5100_0002 }
fn UnregisterPowerSettingNotification(_h: u64) -> u32 { 1 }
fn SendInput(_cnt: u32, _inputs: u64, _cb: i32) -> u32 { 0 }
fn SendMessageTimeoutW(_hwnd: u64, _msg: u32, _w: u64, _l: u64, _flags: u32, _to: u32, res: u64) -> u64 {
    if res != 0 { put(res, 0u64); }
    1
}
fn SendNotifyMessageW(_hwnd: u64, _msg: u32, _w: u64, _l: u64) -> u32 { 1 }
fn SetParent(child: u64, new_parent: u64) -> u64 {
    kernel(|_| match rt::set_parent(child, new_parent) {
        Some(prev) => { rt::error(0); prev }
        None => { fail(1400); 0 }
    })
}
fn SetWinEventHook(_min: u32, _max: u32, _hmod: u64, _proc: u64, _pid: u32, _tid: u32, _flags: u32) -> u64 { 0x5100_0003 }
fn UnhookWinEvent(_h: u64) -> u32 { 1 }
fn SetWindowsHookExW(_id: i32, _proc: u64, _hmod: u64, _tid: u32) -> u64 { 0x5100_0004 }
fn UnhookWindowsHookEx(_h: u64) -> u32 { 1 }
fn WindowFromPoint(pt: u64) -> u64 {
    kernel(|_| rt::window_from_point(pt as i32, (pt >> 32) as i32))
}

// --- gdi32.dll ---
fn CreateDCW(_driver: u64, _dev: u64, _port: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
fn CreateICW(_driver: u64, _dev: u64, _port: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
fn CreateFontIndirectA(lf: u64) -> u64 {
    kernel(|_| {
        let Some(font) = get::<aluminos_win64::gdi::LOGFONTA>(lf) else { return 0 };
        let name = &font.lfFaceName;
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let face = String::from_utf8_lossy(&name[..len]);
        crate::win64_gdi::text::create_font_info(
            font.lfHeight, font.lfWeight, font.lfItalic != 0, font.lfUnderline != 0,
            font.lfStrikeOut != 0, font.lfCharSet, &face,
        )
    })
}
fn CreateFontIndirectW(lf: u64) -> u64 {
    kernel(|_| {
        let Some(font) = get::<aluminos_win64::gdi::LOGFONTW>(lf) else { return 0 };
        let name = &font.lfFaceName;
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let face = String::from_utf16_lossy(&name[..len]);
        crate::win64_gdi::text::create_font_info(
            font.lfHeight, font.lfWeight, font.lfItalic != 0, font.lfUnderline != 0,
            font.lfStrikeOut != 0, font.lfCharSet, &face,
        )
    })
}
fn CreateBitmap(w: i32, h: i32, planes: u32, bpp: u32, bits: u64) -> u64 {
    kernel(|_| crate::win64_gdi::bitmap(w, h, planes, bpp, bits))
}
fn CreateDIBitmap(hdc: u64, header: u64, init: u32, bits: u64, info: u64, usage: u32) -> u64 {
    kernel(|_| crate::win64_gdi::dibitmap(hdc, header, init, bits, info, usage))
}
fn ExtCreatePen(_style: u32, _w: u32, _lb: u64, _cnt: u32, _pat: u64) -> u64 { alloc_gdi_handle() }
fn GetTextMetricsW(hdc: u64, tm: u64) -> u32 {
    kernel(|_| {
        if tm == 0 { return 0; }
        let Some((height, ascent, px)) = crate::win64_gdi::text::metrics(hdc) else { return 0 };
        copy(tm, &[0u8; 60]);
        put(tm, [height, ascent, height-ascent, (height-px).max(0), 0, (px*6+5)/10, px*2, 400, 0, 96, 96]);
        put(tm + 44, [32u16, 0xffff, b'?' as u16, b' ' as u16]);
        put(tm + 55, 0x27u8);
        1
    })
}
fn GetTextMetricsA(hdc: u64, tm: u64) -> u32 {
    kernel(|_| {
        if tm == 0 { return 0; }
        let Some((height, ascent, px)) = crate::win64_gdi::text::metrics(hdc) else { return 0 };
        copy(tm, &[0u8; 56]);
        put(tm, [height, ascent, height-ascent, (height-px).max(0), 0, (px*6+5)/10, px*2, 400, 0, 96, 96]);
        put(tm + 44, [32u8, 255, b'?', b' ']);
        put(tm + 51, 0x27u8);
        1
    })
}
fn GetOutlineTextMetricsA(_hdc: u64, _cb: u32, _otm: u64) -> u32 { 0 }
fn GetCharWidth32A(hdc: u64, first: u32, last: u32, buf: u64) -> u32 {
    kernel(|_| crate::win64_gdi::text::advances(hdc, first, last, buf))
}
fn GetFontData(_hdc: u64, _table: u32, _off: u32, _buf: u64, _cj: u32) -> u32 { u32::MAX }
fn GetFontUnicodeRanges(_hdc: u64, _lpgs: u64) -> u32 { 0 }
fn GetGlyphIndicesW(hdc: u64, text: u64, count: i32, out: u64, flags: u32) -> u32 {
    kernel(|_| crate::win64_gdi::text::indices(hdc, text, count, out, flags))
}
fn GetGlyphOutlineW(hdc: u64, ch: u32, fmt: u32, gm: u64, cj: u32, buf: u64, _mat: u64) -> u32 {
    kernel(|_| crate::win64_gdi::text::outline(hdc, ch, fmt, gm, cj, buf))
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
fn SetTextAlign(hdc: u64, align: u32) -> u32 {
    kernel(|_| crate::win64_gdi::text::align(hdc, align))
}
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
fn GdiFlush() -> u32 { 1 }
fn GetRandomRgn(_hdc: u64, _rgn: u64, _i: i32) -> i32 { 0 }
fn SelectClipPath(_hdc: u64, _mode: i32) -> u32 { 1 }
fn ExtTextOutW(hdc: u64, x: i32, y: i32, opts: u32, rc: u64, text: u64, count: u32, dx: u64) -> u32 {
    kernel(|_| crate::win64_gdi::text::out(hdc, x, y, opts, rc, text, count, dx, true) as u32)
}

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
fn MoveToEx(hdc: u64, x: i32, y: i32, pt: u64) -> u32 {
    kernel(|_| crate::win64_gdi::move_to(hdc, x, y, pt))
}
fn LineTo(hdc: u64, x: i32, y: i32) -> u32 {
    kernel(|_| crate::win64_gdi::draw_dc(hdc, |gdi| gdi.line_to(hdc, x, y)) as u32)
}
fn PolyBezierTo(_hdc: u64, _pts: u64, _cnt: u32) -> u32 { 1 }
fn PolyDraw(_hdc: u64, _pts: u64, _types: u64, _cnt: i32) -> u32 { 1 }
fn ExtEscape(_hdc: u64, _esc: i32, _cb_in: i32, _in: u64, _cb_out: i32, _out: u64) -> i32 { 0 }
fn StartDocW(_hdc: u64, _di: u64) -> i32 { -1 }
fn EndDoc(_hdc: u64) -> i32 { 1 }
fn AbortDoc(_hdc: u64) -> i32 { 1 }
fn StartPage(_hdc: u64) -> i32 { 1 }
fn EndPage(_hdc: u64) -> i32 { 1 }
}

pub(crate) fn resolve(api: ExtendedWin32Api) -> Option<*const ()> {
    Some(match api {
        // user32
        ExtendedWin32Api::ActivateKeyboardLayout => ActivateKeyboardLayout as *const (),
        ExtendedWin32Api::AnimateWindow => AnimateWindow as *const (),
        ExtendedWin32Api::BringWindowToTop => BringWindowToTop as *const (),
        ExtendedWin32Api::BroadcastSystemMessageW => BroadcastSystemMessageW as *const (),
        ExtendedWin32Api::CallNextHookEx => CallNextHookEx as *const (),
        ExtendedWin32Api::CharLowerW => CharLowerW as *const (),
        ExtendedWin32Api::CreateWindowStationW => CreateWindowStationW as *const (),
        ExtendedWin32Api::CreateDesktopW => CreateDesktopW as *const (),
        ExtendedWin32Api::SetProcessWindowStation => SetProcessWindowStation as *const (),
        ExtendedWin32Api::CloseWindowStation => CloseWindowStation as *const (),
        ExtendedWin32Api::CloseDesktop => CloseDesktop as *const (),
        ExtendedWin32Api::CloseGestureInfoHandle => CloseGestureInfoHandle as *const (),
        ExtendedWin32Api::CloseTouchInputHandle => CloseTouchInputHandle as *const (),
        ExtendedWin32Api::CreateCaret => CreateCaret as *const (),
        ExtendedWin32Api::CreateIconIndirect => CreateIconIndirect as *const (),
        ExtendedWin32Api::CreateSyntheticPointerDevice => CreateSyntheticPointerDevice as *const (),
        ExtendedWin32Api::DestroyCaret => DestroyCaret as *const (),
        ExtendedWin32Api::DestroyIcon => DestroyIcon as *const (),
        ExtendedWin32Api::EnableWindow => EnableWindow as *const (),
        ExtendedWin32Api::EnumChildWindows => EnumChildWindows as *const (),
        ExtendedWin32Api::EnumDisplaySettingsExW => EnumDisplaySettingsExW as *const (),
        ExtendedWin32Api::EnumThreadWindows => EnumThreadWindows as *const (),
        ExtendedWin32Api::EqualRect => EqualRect as *const (),
        ExtendedWin32Api::FindWindowExW => FindWindowExW as *const (),
        ExtendedWin32Api::FindWindowW => FindWindowW as *const (),
        ExtendedWin32Api::FlashWindowEx => FlashWindowEx as *const (),
        ExtendedWin32Api::GetAncestor => GetAncestor as *const (),
        ExtendedWin32Api::GetAutoRotationState => GetAutoRotationState as *const (),
        ExtendedWin32Api::GetCapture => GetCapture as *const (),
        ExtendedWin32Api::GetCaretBlinkTime => GetCaretBlinkTime as *const (),
        ExtendedWin32Api::GetClassInfoW => GetClassInfoW as *const (),
        ExtendedWin32Api::GetClassLongPtrW => GetClassLongPtrW as *const (),
        ExtendedWin32Api::GetClassNameW => GetClassNameW as *const (),
        ExtendedWin32Api::GetClassWord => GetClassWord as *const (),
        ExtendedWin32Api::GetClipboardFormatNameW => GetClipboardFormatNameW as *const (),
        ExtendedWin32Api::GetClipboardSequenceNumber => GetClipboardSequenceNumber as *const (),
        ExtendedWin32Api::GetCursorInfo => GetCursorInfo as *const (),
        ExtendedWin32Api::GetDlgItem => GetDlgItem as *const (),
        ExtendedWin32Api::GetDoubleClickTime => GetDoubleClickTime as *const (),
        ExtendedWin32Api::GetGUIThreadInfo => GetGUIThreadInfo as *const (),
        ExtendedWin32Api::GetGestureInfo => GetGestureInfo as *const (),
        ExtendedWin32Api::GetIconInfo => GetIconInfo as *const (),
        ExtendedWin32Api::GetKeyboardLayout => GetKeyboardLayout as *const (),
        ExtendedWin32Api::GetKeyboardLayoutList => GetKeyboardLayoutList as *const (),
        ExtendedWin32Api::GetKeyboardLayoutNameA => GetKeyboardLayoutNameA as *const (),
        ExtendedWin32Api::GetKeyboardLayoutNameW => GetKeyboardLayoutNameW as *const (),
        ExtendedWin32Api::GetKeyboardState => GetKeyboardState as *const (),
        ExtendedWin32Api::GetLastInputInfo => GetLastInputInfo as *const (),
        ExtendedWin32Api::GetLayeredWindowAttributes => GetLayeredWindowAttributes as *const (),
        ExtendedWin32Api::GetMessageExtraInfo => GetMessageExtraInfo as *const (),
        ExtendedWin32Api::GetMessageTime => GetMessageTime as *const (),
        ExtendedWin32Api::GetOpenClipboardWindow => GetOpenClipboardWindow as *const (),
        ExtendedWin32Api::GetPointerFrameTouchInfo => GetPointerFrameTouchInfo as *const (),
        ExtendedWin32Api::GetPointerDevice => GetPointerDevice as *const (),
        ExtendedWin32Api::GetPointerDeviceRects => GetPointerDeviceRects as *const (),
        ExtendedWin32Api::GetPointerDevices => GetPointerDevices as *const (),
        ExtendedWin32Api::GetPointerPenInfo => GetPointerPenInfo as *const (),
        ExtendedWin32Api::GetPointerPenInfoHistory => GetPointerPenInfoHistory as *const (),
        ExtendedWin32Api::GetPointerTouchInfo => GetPointerTouchInfo as *const (),
        ExtendedWin32Api::GetPointerTouchInfoHistory => GetPointerTouchInfoHistory as *const (),
        ExtendedWin32Api::GetPointerType => GetPointerType as *const (),
        ExtendedWin32Api::EnableMouseInPointer => EnableMouseInPointer as *const (),
        ExtendedWin32Api::IsMouseInPointerEnabled => IsMouseInPointerEnabled as *const (),
        ExtendedWin32Api::GetKeyNameTextW => GetKeyNameTextW as *const (),
        ExtendedWin32Api::GetPropW => GetPropW as *const (),
        ExtendedWin32Api::GetQueueStatus => GetQueueStatus as *const (),
        ExtendedWin32Api::GetRawInputDeviceInfoA => GetRawInputDeviceInfoA as *const (),
        ExtendedWin32Api::GetRawInputDeviceInfoW => GetRawInputDeviceInfoW as *const (),
        ExtendedWin32Api::GetRawInputDeviceList => GetRawInputDeviceList as *const (),
        ExtendedWin32Api::GetSysColor => GetSysColor as *const (),
        ExtendedWin32Api::GetSystemMenu => GetSystemMenu as *const (),
        ExtendedWin32Api::GetThreadDesktop => GetThreadDesktop as *const (),
        ExtendedWin32Api::GetTouchInputInfo => GetTouchInputInfo as *const (),
        ExtendedWin32Api::GetUpdateRect => GetUpdateRect as *const (),
        ExtendedWin32Api::GetWindowPlacement => GetWindowPlacement as *const (),
        ExtendedWin32Api::GetWindowRgn => GetWindowRgn as *const (),
        ExtendedWin32Api::GetWindowTextLengthW => GetWindowTextLengthW as *const (),
        ExtendedWin32Api::GetWindowTextW => GetWindowTextW as *const (),
        ExtendedWin32Api::InSendMessage => InSendMessage as *const (),
        ExtendedWin32Api::InSendMessageEx => InSendMessageEx as *const (),
        ExtendedWin32Api::InflateRect => InflateRect as *const (),
        ExtendedWin32Api::InjectSyntheticPointerInput => InjectSyntheticPointerInput as *const (),
        ExtendedWin32Api::IsChild => IsChild as *const (),
        ExtendedWin32Api::IsGUIThread => IsGUIThread as *const (),
        ExtendedWin32Api::IsIconic => IsIconic as *const (),
        ExtendedWin32Api::IsRectEmpty => IsRectEmpty as *const (),
        ExtendedWin32Api::IsWindowEnabled => IsWindowEnabled as *const (),
        ExtendedWin32Api::KillTimer => KillTimer as *const (),
        ExtendedWin32Api::LoadImageW => LoadImageW as *const (),
        ExtendedWin32Api::LoadKeyboardLayoutA => LoadKeyboardLayoutA as *const (),
        ExtendedWin32Api::MapVirtualKeyExW => MapVirtualKeyExW as *const (),
        ExtendedWin32Api::MapWindowPoints => MapWindowPoints as *const (),
        ExtendedWin32Api::MessageBeep => MessageBeep as *const (),
        ExtendedWin32Api::MonitorFromRect => MonitorFromRect as *const (),
        ExtendedWin32Api::MsgWaitForMultipleObjects => MsgWaitForMultipleObjects as *const (),
        ExtendedWin32Api::MsgWaitForMultipleObjectsEx => MsgWaitForMultipleObjectsEx as *const (),
        ExtendedWin32Api::NotifyWinEvent => NotifyWinEvent as *const (),
        ExtendedWin32Api::OpenInputDesktop => OpenInputDesktop as *const (),
        ExtendedWin32Api::PrintWindow => PrintWindow as *const (),
        ExtendedWin32Api::PtInRect => PtInRect as *const (),
        ExtendedWin32Api::RedrawWindow => RedrawWindow as *const (),
        ExtendedWin32Api::RegisterPowerSettingNotification => RegisterPowerSettingNotification as *const (),
        ExtendedWin32Api::RegisterPointerDeviceNotifications => RegisterPointerDeviceNotifications as *const (),
        ExtendedWin32Api::RegisterTouchWindow => RegisterTouchWindow as *const (),
        ExtendedWin32Api::RegisterWindowMessageW => RegisterWindowMessageW as *const (),
        ExtendedWin32Api::RemovePropW => RemovePropW as *const (),
        ExtendedWin32Api::ReplyMessage => ReplyMessage as *const (),
        ExtendedWin32Api::SendInput => SendInput as *const (),
        ExtendedWin32Api::SendMessageTimeoutW => SendMessageTimeoutW as *const (),
        ExtendedWin32Api::SendNotifyMessageW => SendNotifyMessageW as *const (),
        ExtendedWin32Api::SetCaretPos => SetCaretPos as *const (),
        ExtendedWin32Api::SetClassLongPtrW => SetClassLongPtrW as *const (),
        ExtendedWin32Api::SetGestureConfig => SetGestureConfig as *const (),
        ExtendedWin32Api::SetKeyboardState => SetKeyboardState as *const (),
        ExtendedWin32Api::SetMenuItemInfoW => SetMenuItemInfoW as *const (),
        ExtendedWin32Api::SetParent => SetParent as *const (),
        ExtendedWin32Api::SetPropW => SetPropW as *const (),
        ExtendedWin32Api::SetRectEmpty => SetRectEmpty as *const (),
        ExtendedWin32Api::SetSysColors => SetSysColors as *const (),
        ExtendedWin32Api::SetThreadDesktop => SetThreadDesktop as *const (),
        ExtendedWin32Api::SetTimer => SetTimer as *const (),
        ExtendedWin32Api::SetWinEventHook => SetWinEventHook as *const (),
        ExtendedWin32Api::SetWindowPlacement => SetWindowPlacement as *const (),
        ExtendedWin32Api::SetWindowsHookExW => SetWindowsHookExW as *const (),
        ExtendedWin32Api::ShowCaret => ShowCaret as *const (),
        ExtendedWin32Api::SystemParametersInfoA => SystemParametersInfoA as *const (),
        ExtendedWin32Api::ToUnicodeEx => ToUnicodeEx as *const (),
        ExtendedWin32Api::TrackPopupMenu => TrackPopupMenu as *const (),
        ExtendedWin32Api::UnhookWinEvent => UnhookWinEvent as *const (),
        ExtendedWin32Api::UnhookWindowsHookEx => UnhookWindowsHookEx as *const (),
        ExtendedWin32Api::UnloadKeyboardLayout => UnloadKeyboardLayout as *const (),
        ExtendedWin32Api::UnregisterPowerSettingNotification => UnregisterPowerSettingNotification as *const (),
        ExtendedWin32Api::UpdateLayeredWindow => UpdateLayeredWindow as *const (),
        ExtendedWin32Api::WindowFromPoint => WindowFromPoint as *const (),
        ExtendedWin32Api::wsprintfW => wsprintfW as *const (),
        // gdi32
        ExtendedWin32Api::AbortDoc => AbortDoc as *const (),
        ExtendedWin32Api::BeginPath => BeginPath as *const (),
        ExtendedWin32Api::ChoosePixelFormat => ChoosePixelFormat as *const (),
        ExtendedWin32Api::CloseFigure => CloseFigure as *const (),
        ExtendedWin32Api::CreateBitmap => CreateBitmap as *const (),
        ExtendedWin32Api::CreateDCW => CreateDCW as *const (),
        ExtendedWin32Api::CreateDIBitmap => CreateDIBitmap as *const (),
        ExtendedWin32Api::CreateFontIndirectA => CreateFontIndirectA as *const (),
        ExtendedWin32Api::CreateFontIndirectW => CreateFontIndirectW as *const (),
        ExtendedWin32Api::CreateICW => CreateICW as *const (),
        ExtendedWin32Api::CreateRectRgnIndirect => crate::win64_gdi::region::CreateRectRgnIndirect as *const (),
        ExtendedWin32Api::PtInRegion => crate::win64_gdi::region::PtInRegion as *const (),
        ExtendedWin32Api::RectInRegion => crate::win64_gdi::region::RectInRegion as *const (),
        ExtendedWin32Api::EqualRgn => crate::win64_gdi::region::EqualRgn as *const (),
        ExtendedWin32Api::ExcludeClipRect => crate::win64_gdi::region::ExcludeClipRect as *const (),
        ExtendedWin32Api::SetDCPenColor => crate::win64_gdi::region::SetDCPenColor as *const (),
        ExtendedWin32Api::CreateRectRgn => crate::win64_gdi::region::CreateRectRgn as *const (),
        ExtendedWin32Api::EndDoc => EndDoc as *const (),
        ExtendedWin32Api::EndPage => EndPage as *const (),
        ExtendedWin32Api::EndPath => EndPath as *const (),
        ExtendedWin32Api::ExtCreatePen => ExtCreatePen as *const (),
        ExtendedWin32Api::ExtCreateRegion => crate::win64_gdi::region::ExtCreateRegion as *const (),
        ExtendedWin32Api::ExtEscape => ExtEscape as *const (),
        ExtendedWin32Api::ExtSelectClipRgn => crate::win64_gdi::region::ExtSelectClipRgn as *const (),
        ExtendedWin32Api::ExtTextOutW => ExtTextOutW as *const (),
        ExtendedWin32Api::FillPath => FillPath as *const (),
        ExtendedWin32Api::GdiFlush => GdiFlush as *const (),
        ExtendedWin32Api::GetCharWidth32A => GetCharWidth32A as *const (),
        ExtendedWin32Api::GetClipBox => crate::win64_gdi::region::GetClipBox as *const (),
        ExtendedWin32Api::GetClipRgn => crate::win64_gdi::region::GetClipRgn as *const (),
        ExtendedWin32Api::GetDIBits => crate::win64_gdi::GetDIBits as *const (),
        ExtendedWin32Api::GetFontData => GetFontData as *const (),
        ExtendedWin32Api::GetFontUnicodeRanges => GetFontUnicodeRanges as *const (),
        ExtendedWin32Api::GetGlyphIndicesW => GetGlyphIndicesW as *const (),
        ExtendedWin32Api::GetGlyphOutlineW => GetGlyphOutlineW as *const (),
        ExtendedWin32Api::GetGraphicsMode => GetGraphicsMode as *const (),
        ExtendedWin32Api::GetICMProfileW => GetICMProfileW as *const (),
        ExtendedWin32Api::GetOutlineTextMetricsA => GetOutlineTextMetricsA as *const (),
        ExtendedWin32Api::GetRandomRgn => GetRandomRgn as *const (),
        ExtendedWin32Api::GetRegionData => crate::win64_gdi::region::GetRegionData as *const (),
        ExtendedWin32Api::GetRgnBox => crate::win64_gdi::region::GetRgnBox as *const (),
        ExtendedWin32Api::GetTextMetricsA => GetTextMetricsA as *const (),
        ExtendedWin32Api::GetTextMetricsW => GetTextMetricsW as *const (),
        ExtendedWin32Api::GetWorldTransform => GetWorldTransform as *const (),
        ExtendedWin32Api::IntersectClipRect => crate::win64_gdi::region::IntersectClipRect as *const (),
        ExtendedWin32Api::LineTo => LineTo as *const (),
        ExtendedWin32Api::ModifyWorldTransform => ModifyWorldTransform as *const (),
        ExtendedWin32Api::MoveToEx => MoveToEx as *const (),
        ExtendedWin32Api::OffsetRgn => crate::win64_gdi::region::OffsetRgn as *const (),
        ExtendedWin32Api::PolyBezierTo => PolyBezierTo as *const (),
        ExtendedWin32Api::PolyDraw => PolyDraw as *const (),
        ExtendedWin32Api::RestoreDC => crate::win64_gdi::region::RestoreDC as *const (),
        ExtendedWin32Api::SaveDC => crate::win64_gdi::region::SaveDC as *const (),
        ExtendedWin32Api::SelectClipPath => SelectClipPath as *const (),
        ExtendedWin32Api::SelectClipRgn => crate::win64_gdi::region::SelectClipRgn as *const (),
        ExtendedWin32Api::SetBkMode => crate::win64_gdi::SetBkMode as *const (),
        ExtendedWin32Api::SetBrushOrgEx => SetBrushOrgEx as *const (),
        ExtendedWin32Api::SetGraphicsMode => SetGraphicsMode as *const (),
        ExtendedWin32Api::SetMapMode => SetMapMode as *const (),
        ExtendedWin32Api::SetMiterLimit => SetMiterLimit as *const (),
        ExtendedWin32Api::SetPixelFormat => SetPixelFormat as *const (),
        ExtendedWin32Api::SetPolyFillMode => SetPolyFillMode as *const (),
        ExtendedWin32Api::SetStretchBltMode => SetStretchBltMode as *const (),
        ExtendedWin32Api::SetTextAlign => SetTextAlign as *const (),
        ExtendedWin32Api::SetTextColor => crate::win64_gdi::SetTextColor as *const (),
        ExtendedWin32Api::SetWorldTransform => SetWorldTransform as *const (),
        ExtendedWin32Api::StartDocW => StartDocW as *const (),
        ExtendedWin32Api::StartPage => StartPage as *const (),
        ExtendedWin32Api::StrokeAndFillPath => StrokeAndFillPath as *const (),
        ExtendedWin32Api::StrokePath => StrokePath as *const (),
        ExtendedWin32Api::SwapBuffers => SwapBuffers as *const (),
        ExtendedWin32Api::WidenPath => WidenPath as *const (),
        _ => return crate::win64_desktop_ext::resolve(api),
    })
}
