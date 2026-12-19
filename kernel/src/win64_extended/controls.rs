#![forbid(unsafe_code)]
use super::*;
use crate::{win64_gdi as gdi, win64_runtime as runtime};
pub(super) use aluminos_win64::derpl_ffi::window_desktop as wd;

pub(super) fn local(h: u64, op: u32) -> wd::LocalBlock {
    kernel(|_| wd::wwd_local(rt::pid(), op, h, 0, 0, 0))
}

fn read_words(p: u64, bytes: usize) -> Option<Vec<u16>> {
    aluminos_win64::window::read_utf16_bytes(p, bytes, |address, out| {
        runtime::guest_text_readable(address, out.len()) && read_bytes(address, out)
    })
}

pub(super) fn words(p: u64, n: usize) -> Vec<u16> {
    read_words(p, n.saturating_mul(2)).unwrap_or_default()
}

fn control(h: u64, msg: u32, w: u64, l: u64) -> i64 {
    let mut src = Vec::new();
    let mut dst = Vec::new();
    let mut area = wd::Rect::default();
    match msg {
        0xbc => {
            let p = LocalLock(w);
            if p == 0 {
                return 0;
            }
            let text = read_words(p, LocalSize(w));
            LocalUnlock(w);
            let Some(text) = text else { return 0 };
            src = text;
        }
        12 | 0xc2 => src.extend(wide(l).unwrap_or_default().encode_utf16()),
        0x40b if w & 0x1000 == 0 => src.extend(wide(l).unwrap_or_default().encode_utf16()),
        0x401 if w & 0x1000 == 0 => src.extend(ansi(l).unwrap_or_default().encode_utf16()),
        0x102 => match w {
            8 => (),
            13 => src.extend([13, 10]),
            9 | 32..=65535 => src.push(w as u16),
            _ => return 0,
        },
        0xb3 | 0xb4 => area = get(l).unwrap_or_default(),
        13 => dst.resize((w as usize).saturating_sub(1).min(32 * 1024 * 1024), 0),
        0xc4 => dst.resize(get::<u16>(l).unwrap_or_default() as usize, 0),
        _ => {}
    }
    let reply = wd::wwd_control(0, h, msg, w, l, area, &src, &mut dst);
    if reply.wake { runtime::wake_child_paint(); }
    match msg {
        13 | 0xc4 => {
            copy(l, &dst[..reply.value as usize]);
            if msg == 13 && w != 0 && l != 0 {
                put(l + reply.value * 2, 0u16);
            }
        }
        0xb0 => {
            put(w, reply.start as u32);
            put(l, reply.end as u32);
        }
        0xb2 => {
            put(l, reply.rect);
        }
        0xbd | 0xc2 | 0x102 | 0xc7 | 0x304 if msg != 0xbd || reply.handle == 0 => {
            let bytes = (reply.length + 1) * 2;
            let block = if reply.handle == 0 {
                LocalAlloc(0x42, bytes)
            } else {
                LocalReAlloc(reply.handle, bytes, 0x42)
            };
            if block == 0 {
                return 0;
            }
            let p = LocalLock(block);
            let mut buf = vec![0u16; reply.length + 1];
            wd::wwd_control(0, h, 13, 0, 0, area, &[], &mut buf);
            copy(p, &buf);
            LocalUnlock(block);
            wd::wwd_control(0, h, 0x10001, block, 0, area, &[], &mut []);
            if msg == 0xbd {
                return block as i64;
            }
        }
        _ => {}
    }
    if reply.immediate {
        gdi::flush_children(h, rt::full_tid());
    }
    reply.value as i64
}

fn images(op: u32, h: u64, x: i32, y: i32) -> wd::Images {
    kernel(|_| wd::wwd_images(rt::pid(), op, h, x, y))
}
fn child(h: u64, id: u32) -> u64 {
    rt::enum_windows(h, None)
        .into_iter()
        .find(|&c| GetDlgCtrlID(c) == id)
        .unwrap_or(0)
}

win64_fn! {
pub(super) fn LocalLock(h: u64) -> u64 {
    let b = local(h, 2);
    if b.handle != 0 {
        return b.address;
    }
    if rt::heap_size(h) != usize::MAX {
        h
    } else {
        fail(6);
        0
    }
}
pub(super) fn LocalUnlock(h: u64) -> u32 {
    let b = local(h, 3);
    if b.handle == 0 && rt::heap_size(h) == usize::MAX {
        return fail(158);
    }
    rt::error(0);
    u32::from(b.locks != 0)
}
pub(super) fn LocalSize(h: u64) -> usize {
    let b = local(h, 1);
    if b.handle != 0 {
        return b.bytes;
    }
    match rt::heap_size(h) {
        usize::MAX => 0,
        n => n,
    }
}
pub(super) fn SetWindowSubclass(h: u64, proc: u64, key: u64, data: u64) -> i32 {
    kernel(|_| i32::from(proc != 0 && wd::wwd_control_info(h, 1, proc, key, data).proc == proc))
}
pub(super) fn DefSubclassProc(h: u64, msg: u32, w: u64, l: u64) -> i64 {
    kernel(|_| {
        let proc = rt::wndproc(h);
        if proc == 0 && wd::wwd_control_info(h, 0, 0, 0, 0).kind != 0 {
            return control(h, msg, w, l);
        }
        CallWindowProcW(proc, h, msg, w, l)
    })
}
pub(super) fn CreateStatusWindowW(style: u32, text: u64, parent: u64, id: u32) -> u64 {
    let name: Vec<_> = "msctls_statusbar32\0".encode_utf16().collect();
    let r = kernel(|_| wd::wwd_client_rect(parent));
    runtime::win32_create_window_ex_w(
        0,
        name.as_ptr() as u64,
        text as *const _,
        style | 0x40000000,
        0,
        r.bottom - 23,
        r.right,
        23,
        parent,
        id as u64,
        0,
        0,
    )
}
pub(super) fn ImageList_Create(cx: i32, cy: i32, _flags: u32, _n: i32, _grow: i32) -> u64 {
    images(0, 0, cx, cy).handle
}
pub(super) fn ImageList_Destroy(h: u64) -> i32 {
    i32::from(images(1, h, 0, 0).handle != 0)
}
pub(super) fn ImageList_SetBkColor(h: u64, color: u32) -> u32 {
    images(2, h, color as i32, 0).color
}
pub(super) fn ImageList_ReplaceIcon(h: u64, index: i32, icon: u64) -> i32 {
    if icon == 0 {
        -1
    } else {
        images(3, h, index, 0).value
    }
}
pub(super) fn ImageList_GetIconSize(h: u64, x: u64, y: u64) -> i32 {
    let v = images(4, h, 0, 0);
    i32::from(v.handle != 0 && put(x, v.width) && put(y, v.height))
}
pub(super) fn ImageList_Draw(h: u64, index: u32, _dc: u64, _x: i32, _y: i32, _flags: u32) -> i32 {
    i32::from(index < images(4, h, 0, 0).count)
}
pub(super) fn LoadIconWithScaleDown(module: u64, name: u64, _cx: i32, _cy: i32, out: u64) -> u32 {
    let icon = FindResourceW(module, name, 14);
    if icon != 0 && put(out, icon) {
        0
    } else {
        0x80070490
    }
}
pub(super) fn LoadIconMetric(module: u64, name: u64, _metric: i32, out: u64) -> u32 {
    LoadIconWithScaleDown(module, name, 0, 0, out)
}
pub(super) fn LoadMenuW(module: u64, name: u64) -> u64 {
    FindResourceW(module, name, 4)
}
pub(crate) fn GetMenu(h: u64) -> u64 {
    kernel(|_| wd::wwd_info(h).menu)
}
pub(super) fn GetSubMenu(h: u64, pos: i32) -> u64 {
    if h == 0 || pos < 0 {
        0
    } else {
        h + pos as u64 + 1
    }
}
pub(super) fn GetDlgCtrlID(h: u64) -> u32 {
    kernel(|_| wd::wwd_control_info(h, 0, 0, 0, 0).id as u32)
}
pub(super) fn CheckDlgButton(h: u64, id: u32, state: u32) -> i32 {
    kernel(|_| {
        let c = child(h, id);
        wd::wwd_control_info(c, 3, state as u64, 0, 0);
        i32::from(c != 0)
    })
}
pub(super) fn CheckRadioButton(h: u64, first: u32, last: u32, id: u32) -> i32 {
    if last.saturating_sub(first) > 65535 {
        return 0;
    }
    for i in first..=last {
        CheckDlgButton(h, i, u32::from(i == id));
    }
    1
}
pub(super) fn IsDlgButtonChecked(h: u64, id: u32) -> u32 {
    kernel(|_| wd::wwd_control_info(child(h, id), 0, 0, 0, 0).checked)
}
pub(super) fn SetScrollPos(h: u64, _bar: i32, pos: i32, _redraw: i32) -> i32 {
    kernel(|_| wd::wwd_control_info(h, 2, pos as u64, 0, 0).scroll)
}
pub(super) fn SystemParametersInfoForDpi(
    action: u32,
    param: u32,
    out: u64,
    flags: u32,
    _dpi: u32,
) -> u32 {
    SystemParametersInfoW(action, param, out, flags)
}
pub(super) fn DrawTextExW(dc: u64, s: u64, n: i32, r: u64, flags: u32, _params: u64) -> i32 {
    kernel(|_| gdi::text::draw_text(dc, s, n, r, flags))
}
pub(super) fn DrawFocusRect(dc: u64, r: u64) -> i32 {
    gdi::FrameRect(dc, r, gdi::GetStockObject(4))
}
pub(super) fn EnumFontsW(dc: u64, _name: u64, proc: u64, param: u64) -> i32 {
    let filter = [0u8; 60];
    kernel(|teb| gdi::text::enumerate(dc, filter.as_ptr() as u64, proc, param, 0, teb))
}
pub(super) fn GetTextFaceW(_dc: u64, n: u32, p: u64) -> u32 {
    if p == 0 {
        12
    } else {
        write_text("DejaVu Sans", p, n)
    }
}
pub(super) fn LPtoDP(_dc: u64, p: u64, n: i32) -> i32 {
    i32::from(p != 0 && n >= 0)
}
pub(super) fn SetAbortProc(_dc: u64, _proc: u64) -> i32 {
    1
}
pub(super) fn SetViewportExtEx(_dc: u64, _x: i32, _y: i32, old: u64) -> i32 {
    put(old, [1i32, 1]);
    1
}
pub(super) fn SetWindowExtEx(dc: u64, x: i32, y: i32, old: u64) -> i32 {
    SetViewportExtEx(dc, x, y, old)
}
}

win64_fn! {
pub(super) fn IsTextUnicode(p: u64, len: i32, flags: u64) -> i32 {
    if len < 2 || p == 0 {
        return 0;
    }
    let mut bytes = [0u8; 513];
    let n = if len > 512 {
        512 + (len as usize & 1)
    } else {
        len as usize
    };
    read_bytes(p, &mut bytes[..n]);
    let mut out = 0;
    let yes = wat::wat_unicode(&bytes[..n], get(flags).unwrap_or(u32::MAX), &mut out);
    put(flags, out);
    i32::from(yes)
}
pub(super) fn CoWaitForMultipleHandles(
    flags: u32,
    timeout: u32,
    n: u32,
    handles: u64,
    index: u64,
) -> u32 {
    let v = rt::wait_for_multiple_objects(n, handles, flags & 1 != 0, timeout);
    if v < n && put(index, v) {
        0
    } else if v == 258 {
        0x80010115
    } else {
        0x80070057
    }
}
pub(super) fn DelayLoadFailureHook(_name: u64, _proc: u64) -> u64 {
    0
}
pub(super) fn ResolveDelayLoadedAPI(
    base: u64,
    desc: u64,
    _failure: u64,
    _system: u64,
    slot: u64,
    _flags: u32,
) -> u64 {
    let Some([_, dll, module, iat, int, _, _, _]) = get::<[u32; 8]>(desc) else {
        return 0;
    };
    let Some(off) = slot.checked_sub(base + iat as u64) else {
        return 0;
    };
    let Some(thunk) = get::<u64>(base + int as u64 + off) else {
        return 0;
    };
    let h = runtime::win32_load_library_a((base + dll as u64) as *const u8);
    if h == 0 {
        return 0;
    }
    let name = if thunk >> 63 != 0 {
        thunk & 65535
    } else {
        base + thunk + 2
    };
    let target = runtime::win32_get_proc_address(h, name as *const u8);
    if target != 0 {
        if module != 0 {
            put(base + module as u64, h);
        }
        put(slot, target);
    }
    target
}
pub(super) fn FindNLSString(
    _locale: u32,
    flags: u32,
    s: u64,
    n: i32,
    t: u64,
    m: i32,
    out: u64,
) -> i32 {
    kernel(|_| {
        let a = if n < 0 {
            wide(s).unwrap_or_default().encode_utf16().collect()
        } else {
            words(s, n as usize)
        };
        let b = if m < 0 {
            wide(t).unwrap_or_default().encode_utf16().collect()
        } else {
            words(t, m as usize)
        };
        let pos = wat::wat_find_nls(flags, &a, &b);
        if pos >= 0 {
            put(out, b.len() as i32);
        }
        pos
    })
}
pub(super) fn PathIsFileSpecW(s: u64) -> i32 {
    kernel(|_| i32::from(wide(s).is_some_and(|s| !s.contains([':', '/', '\\']))))
}
pub(super) fn SHStrDupW(s: u64, out: u64) -> u32 {
    kernel(|_| {
        let Some(text) = wide(s) else {
            return 0x80070057;
        };
        let units: Vec<_> = text.encode_utf16().chain([0]).collect();
        let p = alloc_copy(&units);
        if put(out, p) && p != 0 { 0 } else { 0x8007000e }
    })
}
pub(super) fn SetRestrictedErrorInfo(_info: u64) -> u32 {
    0
}
pub(super) fn RoGetMatchingRestrictedErrorInfo(_code: i32, out: u64) -> u32 {
    put(out, 0u64);
    1
}
pub(super) fn GetFileTitleW(path: u64, out: u64, n: u16) -> i16 {
    kernel(|_| {
        let Some(s) = wide(path) else { return -1 };
        let name = s.rsplit(['/', '\\']).next().unwrap_or_default();
        let need = name.encode_utf16().count() + 1;
        if need > n as usize {
            return need as i16;
        }
        write_text(name, out, n as u32);
        0
    })
}
pub(super) fn CreateDialogIndirectParamW(
    _module: u64,
    _template: u64,
    _h: u64,
    _proc: u64,
    _arg: u64,
) -> u64 {
    fail(120);
    0
}
pub(super) fn DecryptFileW(_path: u64, _reserved: u32) -> u32 {
    fail(50)
}
pub(super) fn DuplicateEncryptionInfoFile(_a: u64, _b: u64, _c: u32, _d: u32, _e: u64) -> u32 {
    fail(50)
}
pub(super) fn ChooseFontW(_info: u64) -> u32 {
    0
}
pub(super) fn FindTextW(_info: u64) -> u64 {
    0
}
pub(super) fn PageSetupDlgW(_info: u64) -> u32 {
    0
}
pub(super) fn ReplaceTextW(_info: u64) -> u64 {
    0
}
pub(super) fn PSGetPropertyDescriptionListFromString(_a: u64, _b: u64, out: u64) -> u32 {
    put(out, 0u64);
    0x80004001
}
pub(super) fn PropVariantToStringVectorAlloc(_a: u64, out: u64, n: u64) -> u32 {
    put(out, 0u64);
    put(n, 0u32);
    0x80004001
}
pub(super) fn ShellAboutW(_h: u64, _a: u64, _b: u64, _icon: u64) -> i32 {
    0
}
pub(super) fn FindMimeFromData(
    _a: u64,
    _b: u64,
    _c: u64,
    _d: u32,
    _e: u64,
    _f: u32,
    out: u64,
    _g: u32,
) -> u32 {
    put(out, 0u64);
    0x80004001
}
pub(super) fn GetPrinterDriverW(
    _h: u64,
    _env: u64,
    _level: u32,
    _out: u64,
    _size: u32,
    needed: u64,
) -> u32 {
    put(needed, 0u32);
    fail(1801)
}
}
