#![forbid(unsafe_code)]
#![allow(non_snake_case, clippy::too_many_arguments)]
//! Extended `user32.dll` and `gdi32.dll` Win64 APIs used by Gecko/Firefox and
//! desktop Win64 applications (window properties, custom window messages,
//! system colors, DPI/metrics, regions, fonts, text metrics, and MsgWait).

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::window_desktop::{self as wd, safe};
use aluminos_win64::extended_abi::ExtendedWin32Api;
use aluminos_win64::security::Token;
use aluminos_win64::window::{INPUT_DESKTOP, SESSION_SID, WINDOW_STATION};
use spin::Mutex;

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::{
    WUO_DESKTOP_ALL, WUO_READ_CONTROL, WUO_STATION_ALL,
    wuo_close, wuo_commit_create, wuo_expand_access, wuo_probe_create, wuo_query_handle, wuo_reset,
    wuo_retire_process, wuo_select, wuo_station,
};
use crate::win64_extended::{copy, fail, get, kernel, put, wide, write_text};
use crate::win64_runtime::cp2077 as rt;

// Keep handle and security metadata commits atomic across the two engines.
static OBJECTS: Mutex<()> = Mutex::new(());

fn status(error: u32) -> Result<(), u32> {
    if error == 0 { Ok(()) } else { Err(error) }
}

fn security(id: u64, rights: u32, fields: u32) -> Result<Vec<u8>, u32> {
    let mut needed = 0;
    let error = safe::wwd_object_security(id, rights, fields, &mut [], &mut needed);
    if error != 122 { return Err(error); }
    let mut bytes = alloc::vec![0; needed];
    status(safe::wwd_object_security(id, rights, fields, &mut bytes, &mut needed))?;
    Ok(bytes)
}

pub(crate) fn user_object_station(pid: u32) -> u64 {
    wuo_station(pid, WINDOW_STATION)
}

pub(crate) fn retire_user_objects(pid: u32) {
    let _objects = OBJECTS.lock();
    let res = wuo_retire_process(pid);
    let count = (res.retired_count as usize).min(res.retired_objects.len());
    for i in 0..count {
        wd::wwd_object_forget(res.retired_objects[i]);
    }
}

pub(crate) fn user_object_info(pid: u32, h: u64) -> Result<(bool, String), u32> {
    let _objects = OBJECTS.lock();
    let (desktop, id) = match h {
        WINDOW_STATION => (false, 0),
        INPUT_DESKTOP => (true, 0),
        _ => {
            let info = wuo_query_handle(pid, h);
            status(info.error)?;
            (info.desktop, info.object_id)
        }
    };
    let mut bytes = [0; 1024];
    let n = safe::wwd_object_name(h, id, &mut bytes);
    Ok((desktop, String::from_utf8_lossy(&bytes[..n]).into_owned()))
}

pub(crate) fn user_object_descriptor(pid: u32, h: u64, fields: u32) -> Result<Vec<u8>, u32> {
    if matches!(h, WINDOW_STATION | INPUT_DESKTOP) {
        return aluminos_win64::window::user_object_descriptor(h, fields);
    }
    let _objects = OBJECTS.lock();
    let info = wuo_query_handle(pid, h);
    status(info.error)?;
    security(info.object_id, info.granted, fields)
}

pub(crate) fn user_object_set_security(
    pid: u32,
    h: u64,
    owner: Option<[u8; 12]>,
    dacl: Option<Vec<u8>>,
) -> Result<(), u32> {
    if matches!(h, WINDOW_STATION | INPUT_DESKTOP) { return Err(5); }
    let _objects = OBJECTS.lock();
    let info = wuo_query_handle(pid, h);
    status(info.error)?;
    let owner = owner.as_ref().map_or(&[][..], |v| v.as_slice());
    let merged = dacl.as_deref().map(|acl| aluminos_win64::security::merge_acl(Some(acl), &[])).transpose()?;
    status(safe::wwd_set_object_security(h, info.object_id, info.granted, owner,
        merged.as_deref().unwrap_or_default(), merged.is_some()))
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
    let _objects = OBJECTS.lock();
    let station = user_object_station(pid);
    let mut hash = 0;
    if let Some(s) = &name {
        status(safe::wwd_object_name_hash(s.as_bytes(), desktop, station, &mut hash))?;
    } else if desktop { return Err(123); }
    let probe = wuo_probe_create(pid, desktop, hash, name.is_some(), exclusive, WINDOW_STATION);
    status(probe.error)?;
    let mut service = [0; 34];
    let bytes = if let Some(s) = &name {
        s.as_bytes()
    } else {
        let n = safe::wwd_service_station_name(pid, probe.next_handle, &mut service);
        status(safe::wwd_object_name_hash(&service[..n], false, station, &mut hash))?;
        &service[..n]
    };
    let existing;
    let acl_slice = if probe.existing_object == 0 {
        dacl.as_slice()
    } else {
        existing = security(probe.existing_object, WUO_READ_CONTROL, 4)?;
        &existing[44..]
    };
    let all = if desktop { WUO_DESKTOP_ALL } else { WUO_STATION_ALL };
    let generic = [0x8000_0000, 0x4000_0000, 0x2000_0000, 0x1000_0000]
        .map(|bit| wuo_expand_access(bit, desktop));
    let permitted = token.allowed(acl_slice, generic)? & all;
    let creator_mgmt = !token.restricted && token.member(&SESSION_SID);
    let committed = wuo_commit_create(
        pid,
        desktop,
        hash,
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
        let error = safe::wwd_object_commit(committed.object_id, bytes, &dacl);
        if error != 0 {
            wuo_close(pid, committed.handle, desktop, WINDOW_STATION);
            return Err(error);
        }
    }
    Ok(committed.handle)
}

fn user_object_close(pid: u32, h: u64, desktop: bool) -> Result<(), u32> {
    let _objects = OBJECTS.lock();
    let res = wuo_close(pid, h, desktop, WINDOW_STATION);
    if res.error != 0 {
        return Err(res.error);
    }
    let count = (res.retired_count as usize).min(res.retired_objects.len());
    for i in 0..count {
        wd::wwd_object_forget(res.retired_objects[i]);
    }
    Ok(())
}

/// Clear process-scoped window properties, registered message atoms, timers,
/// and extended GDI handles between Win64 process runs.
pub fn reset() {
    let _objects = OBJECTS.lock();
    wuo_reset();
    wd::wwd_reset();
}

#[inline]
pub(crate) fn register_message(name: Option<String>) -> u32 {
    let Some(name) = name.filter(|s| !s.is_empty()) else { return fail(87); };
    match safe::wwd_register_message(name.as_bytes()) {
        0 => fail(8),
        id => id,
    }
}

pub fn has_active_timers() -> bool { wd::wwd_has_timers() }

/// Check whether any `SetTimer` timer owned by `caller_tid` is due at `now_ns`.
/// Returns `(any_due, any_unseen)` and marks due timers as seen when `mark_seen`
/// is true (matching Win32 `GetQueueStatus` HIWORD vs LOWORD semantics).
pub fn due_timer_status(caller_tid: u64, now_ns: u64, mark_seen: bool) -> (bool, bool) {
    let bits = wd::wwd_timer_status(caller_tid, now_ns, mark_seen);
    (bits >> 16 != 0, bits & 16 != 0)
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
    let mut msg = wd::Msg::default();
    wd::wwd_peek_timer(caller_tid, hwnd_filter, now_ns, remove, &mut msg)
        .then_some((msg.hwnd, msg.wparam, msg.lparam))
}

pub(crate) fn retire_timers(hwnd: Option<u64>, tid: u64) { wd::wwd_retire_timers(hwnd.unwrap_or(0), tid); }

pub(crate) fn set_timer(hwnd: u64, id: u64, elapse: u32, cb: u64, tolerance: u32) -> u64 {
    let mut result = 0;
    let error = wd::wwd_set_timer(rt::pid(), rt::full_tid(), hwnd, id, elapse, cb, tolerance, rt::now_ns(), &mut result);
    if error != 0 { return u64::from(fail(error)); }
    result
}

fn alloc_gdi_handle() -> u64 { wd::wwd_create_icon_indirect() }

pub(crate) fn find_window(parent: u64, after: u64, class: u64, title: u64, unicode: bool) -> u64 {
    let read = if unicode { wide } else { crate::win64_extended::ansi };
    let atom = u16::try_from(class).unwrap_or(0);
    let name = (class > 0xffff).then(|| read(class)).flatten();
    let text = (title != 0).then(|| read(title)).flatten();
    if (class > 0xffff && name.is_none()) || (title != 0 && text.is_none()) { return 0; }
    safe::wwd_find_window(parent, after, atom, name.as_deref().unwrap_or_default().as_bytes(),
        text.as_deref().unwrap_or_default().as_bytes(), text.is_some())
}

pub(crate) fn class_record(name: u64, dst: u64, extended: bool) -> u32 {
    if dst == 0 { return fail(87); }
    let info = if name <= 0xffff {
        safe::wwd_class_info(rt::pid(), name as u16, &[])
    } else {
        let Some(text) = wide(name) else { return fail(1411) };
        safe::wwd_class_info(rt::pid(), 0, text.as_bytes())
    };
    let mut wc = [0; 80];
    let error = safe::wwd_class_record(info, name, extended, &mut wc);
    if error != 0 { return fail(error); }
    copy(dst, &wc[..if extended { 80 } else { 72 }]);
    u32::from(info.atom)
}

pub(crate) fn enumerate(parent: u64, tid: u64, cb: u64, lparam: u64) -> u32 {
    if cb == 0 { return fail(87); }
    let teb = rt::callback_teb();
    let mut bytes = Vec::new();
    loop {
        let count = safe::wwd_enum_windows(parent, tid, &mut bytes);
        if count <= bytes.len() / 8 {
            bytes.truncate(count * 8);
            break;
        }
        bytes.resize(count * 8, 0);
    }
    u32::from(bytes.chunks_exact(8).all(|entry| {
        let h = u64::from_le_bytes(entry.try_into().unwrap());
        !wd::wwd_is_window(h) || crate::win64_extended::callback(cb, [h, lparam], teb) != 0
    }))
}

fn output_thread() -> u64 {
    let (width, height) = rt::physical_output_size();
    wd::wwd_set_output(wd::Size { width, height }, wd::wwd_dpi_for_monitor());
    rt::full_tid()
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
pub(crate) fn MonitorFromRect(rect: u64, flags: u32) -> u64 { kernel(|_| get(rect).map_or(0, |r| wd::wwd_monitor_from_rect(output_thread(), r, flags))) }
pub(crate) fn MonitorFromPoint(point: u64, flags: u32) -> u64 { kernel(|_| wd::wwd_monitor_from_point(output_thread(), wd::Point { x: point as i32, y: (point >> 32) as i32 }, flags)) }
pub(crate) fn MonitorFromWindow(hwnd: u64, flags: u32) -> u64 { kernel(|_| wd::wwd_monitor_from_window(output_thread(), hwnd, flags)) }
pub(crate) fn GetMonitorInfoW(monitor: u64, info: u64) -> u32 {
    kernel(|_| monitor_info(monitor, info, true))
}
pub(crate) fn GetMonitorInfoA(monitor: u64, info: u64) -> u32 {
    kernel(|_| monitor_info(monitor, info, false))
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
    kernel(|_| {
        let mut data = [0; 16];
        if pv_param == 0 || !safe::wwd_system_parameters_info(output_thread(), action, &mut data) { return 0; }
        copy(pv_param, &data[..if action == 48 { 16 } else { 4 }]);
        1
    })
}
}

fn write_window_name(hwnd: u64, class: bool, buf: u64, max: i32) -> i32 {
    if buf == 0 || max <= 0 { return 0; }
    let mut error = 0;
    let len = safe::wwd_window_text_w(hwnd, class, &mut [], &mut error);
    let mut bytes = alloc::vec![0; 2 * (len + 1).min(max as usize)];
    let n = safe::wwd_window_text_w(hwnd, class, &mut bytes, &mut error);
    copy(buf, &bytes[..2 * (n + 1)]);
    if error != 0 { return fail(error) as i32; }
    n as i32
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

fn monitor_info(monitor: u64, info: u64, unicode: bool) -> u32 {
    let size = get::<u32>(info).unwrap_or(0) as usize;
    let mut data = [0; 104];
    let Some(record) = data.get_mut(..size) else { return fail(87) };
    let error = safe::wwd_get_monitor_info(output_thread(), monitor, unicode, record);
    if error != 0 { return fail(error); }
    u32::from(copy(info, record))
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
fn GetSysColor(index: i32) -> u32 { wd::wwd_sys_color(index) }
fn SetSysColors(_count: i32, _elems: u64, _rgb: u64) -> u32 { wd::wwd_set_sys_colors() }
fn RegisterWindowMessageW(name: u64) -> u32 {
    kernel(|_| register_message(wide(name)))
}
fn GetPropW(hwnd: u64, name: u64) -> u64 {
    if name < 65536 { return wd::wwd_atom_prop(hwnd, name as u16, 0, 0); }
    wide(name).map_or(0, |key| safe::wwd_get_prop(hwnd, key.as_bytes()))
}
fn SetPropW(hwnd: u64, name: u64, data: u64) -> u32 {
    if name < 65536 { return wd::wwd_atom_prop(hwnd, name as u16, 1, data) as u32; }
    wide(name).map_or(0, |key| u32::from(safe::wwd_set_prop(hwnd, key.as_bytes(), data)))
}
fn RemovePropW(hwnd: u64, name: u64) -> u64 {
    if name < 65536 { return wd::wwd_atom_prop(hwnd, name as u16, 2, 0); }
    wide(name).map_or(0, |key| safe::wwd_remove_prop(hwnd, key.as_bytes()))
}
fn GetDoubleClickTime() -> u32 { wd::wwd_get_double_click_time() }
fn GetCaretBlinkTime() -> u32 { wd::wwd_get_caret_blink_time() }
fn GetMessageTime() -> i32 { wd::wwd_message_time(rt::now_ns()) }
fn GetMessageExtraInfo() -> i64 { wd::wwd_get_message_extra_info() }
fn GetLastInputInfo(info: u64) -> u32 {
    let Some(mut data) = get::<[u8; 8]>(info) else { return fail(87) };
    let error = safe::wwd_get_last_input_info(rt::now_ns(), &mut data);
    if error != 0 { return fail(error); }
    u32::from(put(info, data))
}
fn GetQueueStatus(flags: u32) -> u32 {
    kernel(|_| rt::queue_status(flags))
}
fn IsGUIThread(convert: u32) -> u32 {
    let (pid, tid) = (rt::pid(), rt::full_tid());
    u32::from(if convert != 0 { wd::wwd_ensure_queue(pid, tid) } else { wd::wwd_has_queue(pid, tid) })
}
fn InSendMessage() -> u32 { wd::wwd_in_send_message() }
fn InSendMessageEx(_res: u64) -> u32 { wd::wwd_in_send_message_ex() }
fn ReplyMessage(_res: i64) -> u32 { wd::wwd_reply_message() }
fn EqualRect(a: u64, b: u64) -> u32 { get(a).zip(get(b)).map_or(0, |(a,b)| u32::from(wd::wwd_equal_rect(a, b))) }
fn InflateRect(r: u64, dx: i32, dy: i32) -> u32 { get(r).map_or(0, |v| u32::from(put(r, wd::wwd_inflate_rect(v, dx, dy)))) }
fn IsRectEmpty(r: u64) -> u32 { u32::from(get(r).is_none_or(|v| wd::wwd_empty_rect(v))) }
fn SetRectEmpty(r: u64) -> u32 { u32::from(put(r, wd::Rect::default())) }
fn PtInRect(r: u64, pt: u64) -> u32 { u32::from(get(r).is_some_and(|v| wd::wwd_contains(v, wd::Point { x: pt as i32, y: (pt >> 32) as i32 }))) }
pub(crate) fn GetWindow(hwnd: u64, command: u32) -> u64 {
    if !wd::wwd_is_window(hwnd) { return u64::from(fail(1400)); }
    if command > 5 { return u64::from(fail(87)); }
    wd::wwd_related_window(hwnd, command)
}
fn CharLowerW(s:u64)->u64 { crate::win64_extended::case_string(s,false) }
fn wsprintfW(dst: u64, fmt: u64) -> i32 {
    if dst == 0 || fmt == 0 { return 0; }
    let s = wide(fmt).unwrap_or_default();
    let _ = write_text(&s, dst, 1024);
    s.encode_utf16().count() as i32
}
fn GetKeyboardLayout(_tid: u32) -> u64 { wd::wwd_keyboard_layout() }
fn GetKeyboardLayoutList(max: i32, list: u64) -> i32 {
    if max > 0 && list != 0 { put(list, wd::wwd_keyboard_layout()); }
    1
}
fn GetKeyboardLayoutNameA(buf: u64) -> u32 {
    let mut bytes = [0; 9];
    let n = safe::wwd_keyboard_layout_name(false, &mut bytes);
    u32::from(copy(buf, &bytes[..n]))
}
fn GetKeyboardLayoutNameW(buf: u64) -> u32 {
    let mut bytes = [0; 18];
    let n = safe::wwd_keyboard_layout_name(true, &mut bytes);
    u32::from(copy(buf, &bytes[..n]))
}
fn ActivateKeyboardLayout(hkl: u64, _flags: u32) -> u64 { wd::wwd_activate_keyboard_layout(hkl) }
fn LoadKeyboardLayoutA(_name: u64, _flags: u32) -> u64 { wd::wwd_keyboard_layout() }
fn UnloadKeyboardLayout(_hkl: u64) -> u32 { wd::wwd_unload_keyboard_layout() }
fn GetKeyboardState(buf: u64) -> u32 {
    let mut bytes = [0; 256];
    u32::from(wd::wwd_keyboard_snapshot(&mut bytes) && copy(buf, &bytes))
}
fn SetKeyboardState(_buf: u64) -> u32 { get::<[u8; 256]>(_buf).map_or(0, |bytes| u32::from(wd::wwd_set_keyboard_state(&bytes))) }
fn MapVirtualKeyExW(code: u32, _map_type: u32, _hkl: u64) -> u32 { wd::wwd_map_virtual_key_ex_w(code) }
fn ToUnicodeEx(_vk: u32, _scan: u32, _state: u64, _buf: u64, _cch: i32, _flags: u32, _hkl: u64) -> i32 {
    let ch = wd::wwd_to_unicode(_vk);
    i32::from(_cch > 0 && ch != 0 && put(_buf, ch))
}
fn EnumDisplaySettingsExW(_dev: u64, _mode: u32, dm: u64, _flags: u32) -> u32 {
    output_thread();
    let mut data = [0; 188];
    if dm == 0 || dm.checked_add(188).is_none() || !safe::wwd_enum_display_settings_w(_mode, &mut data, true) { return 0; }
    u32::from(copy(dm + 168, &data[168..180]) && copy(dm + 184, &data[184..]))
}
fn GetWindowPlacement(_hwnd: u64, wp: u64) -> u32 {
    output_thread();
    let mut record = [0; 44];
    if wp == 0 || wp.checked_add(44).is_none() || !safe::wwd_get_window_placement(&mut record) { return 0; }
    u32::from(copy(wp, &record[..12]) && copy(wp + 28, &record[28..]))
}
fn SetWindowPlacement(_hwnd: u64, _wp: u64) -> u32 { wd::wwd_set_window_placement() }
fn GetCursorInfo(ci: u64) -> u32 {
    let mut record = [0; 24];
    u32::from(ci != 0 && ci.checked_add(24).is_some() && safe::wwd_get_cursor_info(&mut record) && copy(ci + 4, &record[4..]))
}
fn GetAutoRotationState(state: u64) -> u32 {
    put(state, wd::wwd_auto_rotation_state());
    1
}
fn SetTimer(hwnd: u64, id: u64, elapse: u32, cb: u64) -> u64 {
    kernel(|_| set_timer(hwnd, id, elapse, cb, 0))
}
fn KillTimer(hwnd: u64, id: u64) -> u32 {
    u32::from(wd::wwd_kill_timer(rt::full_tid(), hwnd, id))
}
fn GetWindowTextW(hwnd:u64,buf:u64,max:i32)->i32 {
    if kernel(|_| wd::wwd_control_info(hwnd,0,0,0,0).kind == 1) {
        return crate::win64_extended::SendMessageW(hwnd,13,max.max(0) as u64,buf) as i32;
    }
    write_window_name(hwnd, false, buf, max)
}
fn GetWindowTextLengthW(hwnd:u64)->i32 {
    if kernel(|_| wd::wwd_control_info(hwnd,0,0,0,0).kind == 1) {
        return crate::win64_extended::SendMessageW(hwnd,14,0,0) as i32;
    }
    safe::wwd_window_text_w(hwnd, false, &mut [], &mut 0) as i32
}
fn GetClassNameW(hwnd:u64,buf:u64,max:i32)->i32 { write_window_name(hwnd, true, buf, max) }
fn GetClassInfoW(_inst: u64, name: u64, wc: u64) -> u32 { class_record(name, wc, false) }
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
fn GetClassLongPtrW(_hwnd: u64, _idx: i32) -> u64 { wd::wwd_class_long(_hwnd, _idx, false, 0) }
fn SetClassLongPtrW(_hwnd: u64, _idx: i32, _val: u64) -> u64 { wd::wwd_class_long(_hwnd, _idx, true, _val) }
fn GetClassWord(_hwnd: u64, _idx: i32) -> u16 { wd::wwd_class_long(_hwnd, _idx, false, 0) as u16 }
fn GetAncestor(hwnd: u64, flags: u32) -> u64 { wd::wwd_ancestor(hwnd, flags) }
fn EnableWindow(hwnd: u64, enable: u32) -> u32 { u32::from(wd::wwd_enable_window(hwnd, enable != 0)) }
fn IsWindowEnabled(hwnd: u64) -> u32 { u32::from(wd::wwd_is_window_enabled(hwnd)) }
fn IsIconic(_hwnd: u64) -> u32 { wd::wwd_is_iconic() }
fn IsChild(parent: u64, child: u64) -> u32 { u32::from(wd::wwd_is_child(parent, child)) }
fn BringWindowToTop(hwnd: u64) -> u32 { u32::from(wd::wwd_set_z_order(hwnd, 0)) }
fn AnimateWindow(_hwnd: u64, _time: u32, _flags: u32) -> u32 { wd::wwd_animate_window() }
fn BroadcastSystemMessageW(_flags: u32, _info: u64, _msg: u32, _w: u64, _l: u64) -> i32 { wd::wwd_broadcast_system_message_w() }
fn CallNextHookEx(_hhk: u64, _code: i32, _w: u64, _l: u64) -> i64 { wd::wwd_call_next_hook_ex() }
fn CloseDesktop(h: u64) -> u32 {
    user_object_close(rt::pid(), h, true).map_or_else(fail, |_| 1)
}
fn CloseGestureInfoHandle(_h: u64) -> u32 { wd::wwd_close_gesture_info_handle() }
fn CloseTouchInputHandle(_h: u64) -> u32 { wd::wwd_close_touch_input_handle() }
fn CreateCaret(_hwnd: u64, _hbmp: u64, _w: i32, _h: i32) -> u32 { wd::wwd_create_caret() }
fn DestroyCaret() -> u32 { wd::wwd_destroy_caret() }
fn SetCaretPos(_x: i32, _y: i32) -> u32 { wd::wwd_set_caret_pos() }
fn ShowCaret(_hwnd: u64) -> u32 { wd::wwd_show_caret() }
fn CreateIconIndirect(_info: u64) -> u64 { wd::wwd_create_icon_indirect() }
fn DestroyIcon(_h: u64) -> u32 { wd::wwd_destroy_icon() }
fn GetIconInfo(_h: u64, info: u64) -> u32 {
    let mut bytes = [0; 32];
    let result = wd::wwd_get_icon_info(&mut bytes);
    copy(info, &bytes);
    result
}
fn LoadImageW(_inst: u64, _name: u64, _ty: u32, _cx: i32, _cy: i32, _flags: u32) -> u64 {
    if _inst != 0 && _name != 0 && _flags & 16 == 0 {
        let resource = crate::win64_extended::FindResourceW(_inst, _name, match _ty { 0 => 2, 1 => 14, _ => 12 });
        if resource != 0 { return resource; }
    }
    wd::wwd_load_image_w()
}
fn CreateSyntheticPointerDevice(_ty: u32, _max: u32, _mode: u32) -> u64 { wd::wwd_create_synthetic_pointer_device() }
fn InjectSyntheticPointerInput(_dev: u64, _info: u64, _cnt: u32) -> u32 { wd::wwd_inject_synthetic_pointer_input() }
fn EnumChildWindows(parent: u64, cb: u64, lparam: u64) -> u32 { enumerate(parent, 0, cb, lparam) }
fn EnumThreadWindows(tid: u32, cb: u64, lparam: u64) -> u32 { enumerate(0, u64::from(tid), cb, lparam) }
fn FindWindowW(class:u64,title:u64)->u64 { FindWindowExW(0,0,class,title) }
fn FindWindowExW(parent:u64,after:u64,class:u64,title:u64)->u64 { find_window(parent, after, class, title, true) }
fn FlashWindowEx(_info: u64) -> u32 { wd::wwd_flash_window_ex() }
fn GetCapture() -> u64 { wd::wwd_input().capture }
fn GetClipboardFormatNameW(_fmt: u32, _buf: u64, _max: i32) -> i32 { wd::wwd_get_clipboard_format_name_w() }
fn GetClipboardSequenceNumber() -> u32 { wd::wwd_get_clipboard_sequence_number() }
fn GetOpenClipboardWindow() -> u64 { wd::wwd_get_open_clipboard_window() }
fn GetDlgItem(_dlg: u64, _id: i32) -> u64 { wd::wwd_get_dlg_item() }
fn GetGUIThreadInfo(tid: u32, info: u64) -> u32 {
    if get::<u32>(info) != Some(72) || info.checked_add(72).is_none() { return fail(87); }
    let mut handles = wd::Input::default();
    let error = wd::wwd_gui_thread_info(u64::from(tid), &mut handles);
    if error != 0 { return fail(error); }
    put(info + 4, 0u32);
    put(info + 8, handles);
    put(info + 32, [0u8; 40]);
    1
}
fn GetGestureInfo(_h: u64, _info: u64) -> u32 { wd::wwd_get_gesture_info() }
fn SetGestureConfig(_hwnd: u64, _res: u32, _cnt: u32, _cfg: u64, _cb: u32) -> u32 { wd::wwd_set_gesture_config() }
fn GetLayeredWindowAttributes(_hwnd: u64, _key: u64, _alpha: u64, _flags: u64) -> u32 { wd::wwd_get_layered_window_attributes() }
fn UpdateLayeredWindow(_hwnd: u64, _dst: u64, _pt_dst: u64, _sz: u64, _src: u64, _pt_src: u64, _key: u32, _blend: u64, _flags: u32) -> u32 { wd::wwd_update_layered_window() }
fn GetPointerFrameTouchInfo(_id: u32, _cnt: u64, _info: u64) -> u32 { wd::wwd_get_pointer_frame_touch_info() }
fn GetPointerDevices(count: u64, _devices: u64) -> u32 { if put(count, wd::wwd_pointer_device_count()) { 1 } else { fail(87) } }
fn GetPointerDevice(_device: u64, _info: u64) -> u32 { fail(wd::wwd_pointer_error(true)) }
fn GetPointerDeviceRects(_device: u64, _pointer: u64, _display: u64) -> u32 { fail(wd::wwd_pointer_error(true)) }
fn GetPointerPenInfo(_id: u32, _info: u64) -> u32 { fail(wd::wwd_pointer_error(false)) }
fn GetPointerPenInfoHistory(_id: u32, _count: u64, _info: u64) -> u32 { fail(wd::wwd_pointer_error(false)) }
fn GetPointerTouchInfo(_id: u32, _info: u64) -> u32 { fail(wd::wwd_pointer_error(false)) }
fn GetPointerTouchInfoHistory(_id: u32, _count: u64, _info: u64) -> u32 { fail(wd::wwd_pointer_error(false)) }
fn GetPointerType(id: u32, ty: u64) -> u32 {
    let mut kind = 0;
    let error = wd::wwd_get_pointer_type(id, &mut kind);
    if error != 0 || !put(ty, kind) { return fail(87); }
    1
}
fn EnableMouseInPointer(enable: i32) -> u32 {
    u32::from(wd::wwd_enable_mouse_in_pointer(enable != 0))
}
fn IsMouseInPointerEnabled() -> u32 { u32::from(wd::wwd_cursor().pointer) }
fn GetKeyNameTextW(lparam: i32, buf: u64, size: i32) -> i32 {
    let mut bytes = [0; 32];
    let n = safe::wwd_key_name_w(lparam as u32, &mut bytes);
    if size <= n as i32 || !copy(buf, &bytes[..2 * (n + 1)]) { return 0; }
    n as i32
}
fn raw_input_device_info(dev: u64, cmd: u32, data: u64, size: u64, wide: bool) -> u32 {
    let Some(cap) = get::<u32>(size) else { fail(87); return u32::MAX };
    let mut record = [0; 128];
    let mut needed = 0;
    let result = safe::wwd_raw_device_info(dev, cmd, wide, &mut record, &mut needed);
    if result == u32::MAX { fail(87); return result; }
    put(size, needed);
    if data == 0 { return 0; }
    if cap < needed { fail(122); return u32::MAX; }
    let stride = if wide && cmd == 0x20000007 { 2 } else { 1 };
    if copy(data, &record[..needed as usize * stride]) { result } else { fail(87); u32::MAX }
}
fn GetRawInputDeviceInfoA(dev: u64, cmd: u32, data: u64, size: u64) -> u32 {
    raw_input_device_info(dev, cmd, data, size, false)
}
fn GetRawInputDeviceInfoW(dev: u64, cmd: u32, data: u64, size: u64) -> u32 {
    raw_input_device_info(dev, cmd, data, size, true)
}
fn GetRawInputDeviceList(list: u64, num: u64, cb: u32) -> u32 {
    let Some(cap) = get::<u32>(num) else { fail(87); return u32::MAX };
    let mut bytes = [0; 32];
    let mut count = 0;
    let result = safe::wwd_raw_device_list(cb, &mut bytes, &mut count);
    if result == u32::MAX { fail(87); return result; }
    put(num, count);
    if list == 0 { return 0; }
    if cap < count { fail(122); return u32::MAX; }
    if copy(list, &bytes) { result } else { fail(87); u32::MAX }
}
fn GetSystemMenu(_hwnd: u64, _revert: u32) -> u64 { wd::wwd_get_system_menu() }
fn SetMenuItemInfoW(_menu: u64, _item: u32, _by_pos: u32, _info: u64) -> u32 { wd::wwd_set_menu_item_info_w() }
fn TrackPopupMenu(_menu: u64, _flags: u32, _x: i32, _y: i32, _res: i32, _hwnd: u64, _rect: u64) -> u32 { wd::wwd_track_popup_menu() }
fn GetThreadDesktop(_tid: u32) -> u64 { wd::wwd_get_thread_desktop() }
fn SetThreadDesktop(h: u64) -> u32 { match wd::wwd_set_thread_desktop(h, user_object_station(rt::pid())) { 0 => 1, e => fail(e) } }
fn OpenInputDesktop(flags: u32, inherit: u32, access: u32) -> u64 {
    match wd::wwd_open_input_desktop(flags, inherit, access, user_object_station(rt::pid())) {
        0 => u64::from(fail(5)), h => h,
    }
}
fn GetTouchInputInfo(_h: u64, _cnt: u32, _inputs: u64, _cb: i32) -> u32 { wd::wwd_get_touch_input_info() }
fn RegisterPointerDeviceNotifications(hwnd: u64, _notify_range: i32) -> u32 { fail(wd::wwd_register_pointer_device_notifications(hwnd)) }
fn RegisterTouchWindow(_hwnd: u64, _flags: u32) -> u32 { wd::wwd_register_touch_window() }
fn GetUpdateRect(hwnd: u64, rect: u64, _erase: u32) -> u32 {
    let damage = wd::wwd_update_rect(hwnd, false);
    if rect != 0 && !put(rect, damage.area) { return fail(87); }
    u32::from(!wd::wwd_empty_rect(damage.area))
}
fn GetWindowRgn(_hwnd: u64, _hrgn: u64) -> i32 { wd::wwd_get_window_rgn() }
fn MapWindowPoints(from:u64,to:u64,pts:u64,count:u32)->i32 {
    let mut delta = wd::Point::default();
    if pts == 0 || count == 0 || pts.checked_add(u64::from(count) * 8).is_none()
        || !wd::wwd_translation(from, to, &mut delta) { return fail(87) as i32; }
    for i in 0..u64::from(count) {
        let addr = pts + i * 8;
        let Some(mut pt) = get::<wd::Point>(addr) else { return fail(87) as i32; };
        pt.x = pt.x.wrapping_add(delta.x);
        pt.y = pt.y.wrapping_add(delta.y);
        if !put(addr, pt) { return fail(87) as i32; }
    }
    i32::from(delta.x as u16) | (i32::from(delta.y as u16) << 16)
}
fn MessageBeep(_ty: u32) -> u32 { wd::wwd_message_beep() }
fn NotifyWinEvent(_evt: u32, _hwnd: u64, _id_obj: i32, _id_child: i32) { wd::wwd_notify_win_event() }
fn PrintWindow(_hwnd: u64, _hdc: u64, _flags: u32) -> u32 { wd::wwd_print_window() }
fn RedrawWindow(hwnd: u64, rc: u64, rgn: u64, flags: u32) -> u32 {
    if rgn != 0 { return fail(50); }
    let rect = if rc == 0 { None } else { get(rc) };
    if rc != 0 && rect.is_none() { return fail(87); }
    if flags & 1 != 0 && !rt::invalidate(hwnd, rect, flags & 4 != 0) { return fail(1400); }
    if flags & 8 != 0 && !rt::validate(hwnd, rect) { return fail(1400); }
    if flags & 0x100 != 0 { return crate::win64_gdi::update_window(hwnd, rt::callback_teb()) as u32; }
    if flags & 0x200 != 0 { crate::win64_gdi::flush_children(hwnd, rt::full_tid()); }
    u32::from(wd::wwd_is_window(hwnd))
}
fn RegisterPowerSettingNotification(_rec: u64, _guid: u64, _flags: u32) -> u64 { wd::wwd_register_power_setting_notification() }
fn UnregisterPowerSettingNotification(_h: u64) -> u32 { wd::wwd_unregister_power_setting_notification() }
fn SendInput(_cnt: u32, _inputs: u64, _cb: i32) -> u32 { wd::wwd_send_input() }
fn SendMessageTimeoutW(_hwnd: u64, _msg: u32, _w: u64, _l: u64, _flags: u32, _to: u32, res: u64) -> u64 {
    let mut result = 0;
    let ok = wd::wwd_send_message_timeout(&mut result);
    put(res, result);
    u64::from(ok)
}
fn SendNotifyMessageW(_hwnd: u64, _msg: u32, _w: u64, _l: u64) -> u32 { u32::from(wd::wwd_send_notify_message()) }
fn SetParent(child: u64, new_parent: u64) -> u64 {
    kernel(|_| match rt::set_parent(child, new_parent) {
        Some(prev) => { rt::error(0); prev }
        None => { fail(1400); 0 }
    })
}
fn SetWinEventHook(_min: u32, _max: u32, _hmod: u64, _proc: u64, _pid: u32, _tid: u32, _flags: u32) -> u64 { wd::wwd_set_win_event_hook() }
fn UnhookWinEvent(_h: u64) -> u32 { wd::wwd_unhook_win_event() }
fn SetWindowsHookExW(_id: i32, _proc: u64, _hmod: u64, _tid: u32) -> u64 { wd::wwd_set_windows_hook_ex_w() }
fn UnhookWindowsHookEx(_h: u64) -> u32 { wd::wwd_unhook_windows_hook_ex() }
fn WindowFromPoint(pt: u64) -> u64 { wd::wwd_window_from_point(wd::Point { x: pt as i32, y: (pt >> 32) as i32 }) }

// --- gdi32.dll ---
fn CreateDCW(_driver: u64, _dev: u64, _device_name: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
fn CreateICW(_driver: u64, _dev: u64, _device_name: u64, _dm: u64) -> u64 { alloc_gdi_handle() }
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
