#![forbid(unsafe_code)]
#![allow(non_snake_case, dead_code)]

use crate::arch::win64::win64_fn;
use crate::derpl_bridge::win64_crt_locale::{self as crt, Slot};
use crate::win64_extended::{WSASetLastError, copy, fail, get, kernel, put, read_bytes, recvfrom, sendto};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_user_gdi_ext::{user_object_info, user_object_station};
use alloc::{vec, vec::Vec};

fn guest_bytes(src: u64, len: i32, wide: bool) -> Option<Vec<u8>> {
    if src == 0 {
        return None;
    }
    if len >= 0 {
        let mut bytes = vec![0; len as usize * if wide { 2 } else { 1 }];
        return read_bytes(src, &mut bytes).then_some(bytes);
    }
    let mut bytes = Vec::new();
    loop {
        let p = src.checked_add(bytes.len() as u64)?;
        let c = if wide { get::<u16>(p)? } else { u16::from(get::<u8>(p)?) };
        bytes.push(c as u8);
        if wide {
            bytes.push((c >> 8) as u8);
        }
        if c == 0 {
            return Some(bytes);
        }
    }
}

fn publish(dst: u64, size: i32, stride: usize, call: impl Fn(&mut [u8]) -> crt::Reply) -> i32 {
    if size < 0 {
        return fail(87) as i32;
    }
    let r = call(&mut []);
    if r.error != 0 {
        return fail(r.error) as i32;
    }
    if size == 0 || r.value == 0 {
        return r.value as i32;
    }
    if dst == 0 || r.value > size as u64 {
        return fail(122) as i32;
    }
    let mut bytes = vec![0; stride * r.value as usize];
    let r = call(&mut bytes);
    if r.error != 0 {
        return fail(r.error) as i32;
    }
    if !copy(dst, &bytes) {
        return fail(122) as i32;
    }
    r.value as i32
}

fn format_value(value: u64, currency: bool, out: u64, len: i32) -> i32 {
    kernel(|_| {
        let Some(s) = guest_bytes(value, -1, true) else { return fail(87) as i32 };
        publish(out, len, 2, |dst| crt::locale(if currency { 4 } else { 3 }, 0, 0, &s, dst))
    })
}

fn user_object(obj: u64, index: i32, info: u64, len: u32, needed: u64, wide: bool) -> u32 {
    kernel(|_| {
        let (desktop, name) = match user_object_info(rt::pid(), obj) {
            Ok(pair) => pair,
            Err(code) => return fail(code),
        };
        let station = if index == 1 { obj == aluminos_win64::window::WINDOW_STATION } else { !desktop };
        let flags = u32::from(station) | (u32::from(wide) << 1);
        let mut bytes = vec![0; (len as usize).min(2 * name.len() + 32)];
        let r = crt::locale(11, index as u32, flags, name.as_bytes(), &mut bytes);
        if r.extra != 0 {
            put(needed, r.extra);
        }
        if r.error != 0 {
            return fail(r.error);
        }
        if !copy(info, &bytes[..r.extra as usize]) {
            return fail(122);
        }
        r.value as u32
    })
}

fn string_types(kind: u32, src: u64, len: i32, out: u64, wide: bool) -> u32 {
    if out == 0 || !matches!(kind, 1 | 2 | 4) || (wide && len == 0) {
        return fail(87);
    }
    kernel(|_| {
        let Some(bytes) = guest_bytes(src, len, wide) else { return fail(87) };
        let mut masks = vec![0; if wide { bytes.len() } else { bytes.len() * 2 }];
        if wide {
            // The W entry has distinct C1_DEFINED, bidi and alphabetic flags.
            let low: Vec<_> = bytes.chunks_exact(2).map(|p| p[0]).collect();
            let r = crt::locale(2, 1, 0, &low, &mut masks);
            if r.error != 0 {
                return fail(r.error);
            }
            for (unit, mask) in bytes.chunks_exact(2).zip(masks.chunks_exact_mut(2)) {
                let c = u16::from_le_bytes([unit[0], unit[1]]);
                let bits = u16::from_le_bytes([mask[0], mask[1]]);
                let value: u16 = match kind {
                    1 if c == 0xffff => 0,
                    1 if c > 127 => 0x200,
                    1 => bits | 0x200,
                    2 if c > 127 || bits & 0x100 != 0 => 1,
                    2 if bits & 4 != 0 => 2,
                    2 if bits & 8 != 0 && c != 11 => 8,
                    2 => 11,
                    4 if c <= 127 && bits & 0x100 != 0 => 0x8000,
                    _ => 0,
                };
                mask.copy_from_slice(&value.to_le_bytes());
            }
        } else {
            let r = crt::locale(2, kind, 0, &bytes, &mut masks);
            if r.error != 0 {
                return fail(r.error);
            }
        }
        u32::from(copy(out, &masks))
    })
}

win64_fn! {

    pub(crate) fn MultiByteToWideChar(
        cp: u32,
        flags: u32,
        src: *const u8,
        len: i32,
        dst: *mut u16,
        size: i32,
    ) -> i32 {
        kernel(|_| {
            let Some(s) = guest_bytes(src as u64, len, false) else { return fail(87) as i32 };
            publish(dst as u64, size, 2, |out| crt::convert(0, cp, flags, 0, &s, out))
        })
    }
    pub(crate) fn WideCharToMultiByte(
        cp: u32,
        flags: u32,
        src: *const u16,
        len: i32,
        dst: *mut u8,
        size: i32,
        default_char: u64,
        used: u64,
    ) -> i32 {
        kernel(|_| {
            let Some(s) = guest_bytes(src as u64, len, true) else { return fail(87) as i32 };
            let subst = get::<u8>(default_char).unwrap_or(0) as u32;
            publish(dst as u64, size, 1, |out| {
                let r = crt::convert(1, cp, flags, subst, &s, out);
                if r.error == 0 {
                    put(used, r.extra);
                }
                r
            })
        })
    }
    pub(crate) fn CompareStringW(
        _locale: u32,
        flags: u32,
        s1: *const u16,
        c1: i32,
        s2: *const u16,
        c2: i32,
    ) -> i32 {
        kernel(|_| {
            let Some(mut a) = guest_bytes(s1 as u64, c1, true) else { return fail(87) as i32 };
            let Some(mut b) = guest_bytes(s2 as u64, c2, true) else { return fail(87) as i32 };
            if c1 < 0 {
                a.truncate(a.len() - 2);
            }
            if c2 < 0 {
                b.truncate(b.len() - 2);
            }
            let r = crt::compare(flags, &a, &b);
            if r.error == 0 { r.value as i32 } else { fail(r.error) as i32 }
        })
    }
    pub(crate) fn GetLocaleInfoA(locale: u32, kind: u32, buf: u64, size: i32) -> i32 {
        kernel(|_| publish(buf, size, 1, |out| crt::locale(0, kind, locale, &[], out)))
    }
    pub(crate) fn LCMapStringA(
        _locale: u32,
        flags: u32,
        src: u64,
        src_len: i32,
        dst: u64,
        dst_len: i32,
    ) -> i32 {
        kernel(|_| {
            let Some(s) = guest_bytes(src, src_len, false) else { return fail(87) as i32 };
            publish(dst, dst_len, 1, |out| crt::map(if src_len < 0 { 2 } else { 0 }, flags, &s, out))
        })
    }
    pub(crate) fn GetStringTypeA(_locale: u32, info_type: u32, src: u64, src_len: i32, char_type: u64) -> u32 {
        string_types(info_type, src, src_len, char_type, false)
    }
    pub(crate) fn GetStringTypeExA(locale: u32, info_type: u32, src: u64, src_len: i32, char_type: u64) -> u32 {
        GetStringTypeA(locale, info_type, src, src_len, char_type)
    }
    pub(crate) fn GetStringTypeW(info: u32, src: *const u16, count: i32, out: *mut u16) -> i32 {
        string_types(info, src as u64, count, out as u64, true) as i32
    }
    pub(crate) fn GetNumberFormatEx(
        _locale: u64,
        _flags: u32,
        value: u64,
        _fmt: u64,
        out: u64,
        out_len: i32,
    ) -> i32 {
        format_value(value, false, out, out_len)
    }
    pub(crate) fn GetCurrencyFormatEx(
        _locale: u64,
        _flags: u32,
        value: u64,
        _fmt: u64,
        out: u64,
        out_len: i32,
    ) -> i32 {
        format_value(value, true, out, out_len)
    }
    pub(crate) fn GetUserGeoID(_geo_class: u32) -> i32 { crt::locale(6, 0, 0, &[], &mut []).value as i32 }
    pub(crate) fn GetGeoInfoW(location: i32, geo_type: u32, data: u64, count: i32, _lang: u16) -> i32 {
        kernel(|_| publish(data, count, 2, |out| crt::locale(5, geo_type, location as u32, &[], out)))
    }
    pub(crate) fn EnumDisplayDevicesA(dev: u64, index: u32, out: u64, _flags: u32) -> u32 {
        let Some(size) = get::<u32>(out) else { return 0 };
        let mut bytes = [0; 424];
        bytes[..4].copy_from_slice(&size.to_le_bytes());
        let r = crt::locale(10, index, u32::from(dev != 0), &[], &mut bytes);
        if r.value != 0 {
            copy(out, &bytes);
        }
        r.value as u32
    }
    pub(crate) fn GetProcessWindowStation() -> u64 { kernel(|_| user_object_station(rt::pid())) }
    pub(crate) fn GetUserObjectInformationW(obj: u64, index: i32, info: u64, len: u32, needed: u64) -> u32 {
        user_object(obj, index, info, len, needed, true)
    }
    pub(crate) fn GetUserObjectInformationA(obj: u64, index: i32, info: u64, len: u32, needed: u64) -> u32 {
        user_object(obj, index, info, len, needed, false)
    }
    pub(crate) fn InternetGetConnectedState(flags_out: u64, _reserved: u32) -> u32 {
        let mut bytes = [0; 4];
        let r = crt::locale(12, 0, 0, &[], &mut bytes);
        copy(flags_out, &bytes);
        r.value as u32
    }
}

fn socket_error(code: i32) -> i32 {
    WSASetLastError(code);
    -1
}

fn address_bytes(addr: u64, len: u32) -> Option<[u8; 16]> {
    if len < 16 {
        return None;
    }
    get(addr)
}
fn socket_buffer(bufs: u64, index: u32) -> Result<(u64, usize), i32> {
    if bufs == 0 {
        return Err(10014);
    }
    let entry = bufs.checked_add(16 * u64::from(index)).ok_or(10014)?;
    let len = get::<u32>(entry).ok_or(10014)? as usize;
    let ptr = get::<u64>(entry.checked_add(8).ok_or(10014)?).ok_or(10014)?;
    if ptr == 0 && len != 0 {
        return Err(10014);
    }
    Ok((ptr, len))
}

fn transfer(receive: bool, bufs: u64, count: u32, done: u64, mut io: impl FnMut(&mut [u8]) -> i32) -> i32 {
    kernel(|_| {
        let mut spans = Vec::new();
        let mut space = 65536usize;
        for i in 0..count {
            let (addr, len) = match socket_buffer(bufs, i) {
                Ok(pair) => pair,
                Err(code) => return socket_error(code),
            };
            if !receive && len > space {
                return socket_error(10040);
            }
            let n = len.min(space);
            if n == 0 {
                continue;
            }
            let mut data = vec![0; n];
            if !receive && !read_bytes(addr, &mut data) {
                return socket_error(10014);
            }
            spans.push((addr, data));
            space -= n;
            if receive && space == 0 {
                break;
            }
        }
        let mut slots: Vec<_> = spans.iter_mut().map(|(addr, b)| Slot::buffer(*addr, b)).collect();
        let r = crt::buffers(u32::from(receive), &mut slots, &mut io);
        if r.error != 0 {
            return socket_error(r.error as i32);
        }
        if r.value == u64::MAX {
            return -1;
        }
        if receive {
            let mut remaining = r.extra as usize;
            for (addr, bytes) in spans {
                if remaining == 0 {
                    break;
                }
                let n = remaining.min(bytes.len());
                if !copy(addr, &bytes[..n]) {
                    return socket_error(10014);
                }
                remaining -= n;
            }
        }
        put(done, r.extra);
        0
    })
}

win64_fn! {

    pub(crate) fn WSAAddressToStringW(addr: u64, addr_len: u32, _proto: u64, out: u64, out_len: u64) -> i32 {
        kernel(|_| {
            let Some(cap) = get::<u32>(out_len) else { return socket_error(10014) };
            let Some(sa) = address_bytes(addr, addr_len) else { return socket_error(10014) };
            let mut text = [0; 44];
            let n = if out == 0 { 0 } else { text.len().min(2 * cap as usize) };
            let r = crt::address(1, 0, &sa, &mut text[..n]);
            if r.extra != 0 {
                put(out_len, r.extra);
            }
            if r.error != 0 {
                return socket_error(r.error as i32);
            }
            copy(out, &text[..2 * r.extra as usize]);
            0
        })
    }
    pub(crate) fn WSAStringToAddressW(str_ptr: u64, af: i32, _proto: u64, addr: u64, addr_len: u64) -> i32 {
        kernel(|_| {
            if af != 2 {
                return socket_error(10047);
            }
            let Some(s) = guest_bytes(str_ptr, -1, true) else { return socket_error(10014) };
            let mut sa = [0; 16];
            let n = if addr != 0 && get::<i32>(addr_len).unwrap_or(0) >= 16 { 16 } else { 0 };
            let r = crt::address(0, af as u32, &s, &mut sa[..n]);
            if r.extra != 0 {
                put(addr_len, r.extra);
            }
            if r.error != 0 {
                return socket_error(r.error as i32);
            }
            copy(addr, &sa);
            0
        })
    }
    pub(crate) fn getnameinfo(
        sa: u64,
        salen: i32,
        host: u64,
        hostlen: u32,
        serv: u64,
        servlen: u32,
        _flags: i32,
    ) -> i32 {
        kernel(|_| {
            let Some(sa) = address_bytes(sa, salen.max(0) as u32) else { return 10014 };
            for (op, addr, cap) in [(2, host, hostlen), (3, serv, servlen)] {
                let mut bytes = [0; 16];
                let n = if addr == 0 { bytes.len() } else { bytes.len().min(cap as usize) };
                let r = crt::address(op, 0, &sa, &mut bytes[..n]);
                if r.error != 0 {
                    return r.error as i32;
                }
                if addr != 0 {
                    copy(addr, &bytes[..r.extra as usize]);
                }
            }
            0
        })
    }
    pub(crate) fn WSASend(
        sock: u64,
        bufs: u64,
        count: u32,
        sent_out: u64,
        flags: u32,
        _overlapped: u64,
        _completion: u64,
    ) -> i32 {
        WSASendTo(sock, bufs, count, sent_out, flags, 0, 0, 0, 0)
    }
    pub(crate) fn WSASendTo(
        sock: u64,
        bufs: u64,
        count: u32,
        sent_out: u64,
        flags: u32,
        to: u64,
        tolen: i32,
        _overlapped: u64,
        _completion: u64,
    ) -> i32 {
        transfer(false, bufs, count, sent_out, |b| {
            sendto(sock, b.as_ptr() as u64, b.len() as i32, flags as i32, to, tolen)
        })
    }
    pub(crate) fn WSARecv(
        sock: u64,
        bufs: u64,
        count: u32,
        recvd_out: u64,
        flags_ptr: u64,
        _overlapped: u64,
        _completion: u64,
    ) -> i32 {
        WSARecvFrom(sock, bufs, count, recvd_out, flags_ptr, 0, 0, 0, 0)
    }
    pub(crate) fn WSARecvFrom(
        sock: u64,
        bufs: u64,
        count: u32,
        recvd_out: u64,
        flags_ptr: u64,
        from: u64,
        fromlen: u64,
        _overlapped: u64,
        _completion: u64,
    ) -> i32 {
        let flags = get::<u32>(flags_ptr).unwrap_or(0);
        transfer(true, bufs, count, recvd_out, |b| {
            recvfrom(sock, b.as_mut_ptr() as u64, b.len() as i32, flags as i32, from, fromlen)
        })
    }
    pub(crate) fn WSASendDisconnect(sock: u64, _out_buf: u64) -> i32 {
        let r = crt::address(4, u32::from(sock != u64::MAX), &[], &mut []);
        if r.error == 0 { 0 } else { socket_error(r.error as i32) }
    }
    pub(crate) fn WSAIoctl(
        _sock: u64,
        code: u32,
        _in_buf: u64,
        _in_len: u32,
        out_buf: u64,
        out_len: u32,
        bytes_out: u64,
        _overlapped: u64,
        _completion: u64,
    ) -> i32 {
        let mut bytes = [0; 4];
        let n = if out_buf == 0 { 0 } else { bytes.len().min(out_len as usize) };
        let r = crt::address(5, code, &[], &mut bytes[..n]);
        if r.error != 0 {
            return socket_error(r.error as i32);
        }
        if r.extra != 0 {
            copy(out_buf, &bytes[..r.extra as usize]);
        }
        put(bytes_out, r.extra);
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_ansi_bytes_including_terminator() {
        let input = b"Az9 \t!\0";
        let mut types = [0u16; 7];
        let src = input.as_ptr() as u64;
        let dst = types.as_mut_ptr() as u64;
        assert_eq!(GetStringTypeA(0, 1, src, -1, dst), 1);
        assert_eq!(types, [0x181, 0x102, 0x84, 0x48, 0x68, 0x10, 0x20]);
        assert_eq!(GetStringTypeExA(0, 2, src, -1, dst), 1);
        assert_eq!(types, [1, 1, 2, 7, 7, 0, 0]);
        assert_eq!(GetStringTypeA(0, 4, src, 7, dst), 1);
        assert_eq!(types, [0; 7]);
    }

    #[test]
    fn maps_explicit_lengths_and_terminated_sort_keys() {
        let src = b"aB\xff\0".as_ptr() as u64;
        let mut buf = [0xccu8; 4];
        let dst = buf.as_mut_ptr() as u64;
        assert_eq!(LCMapStringA(0, 0x200, src, 3, dst, 4), 3);
        assert_eq!(buf, *b"AB\xff\xcc");
        assert_eq!(LCMapStringA(0, 0x401, src, -1, 0, 0), 4);
        assert_eq!(LCMapStringA(0, 0x401, src, -1, dst, 4), 4);
        assert_eq!(buf, *b"ab\xff\0");
    }

    #[test]
    fn geo_info_counts_utf16_terminator() {
        let mut buf = [0xffffu16; 4];
        assert_eq!(GetGeoInfoW(244, 5, 0, 0, 0), 4);
        assert_eq!(GetGeoInfoW(244, 5, buf.as_mut_ptr() as u64, 4, 0), 4);
        assert_eq!(buf, [85, 83, 65, 0]);
    }

    #[test]
    fn enumerates_adapter_and_monitor() {
        for (dev, name, description) in [
            (0, r"\\.\DISPLAY1", "Intel(R) Arc(TM) Graphics"),
            (1, r"\\.\DISPLAY1\Monitor0", "Generic PnP Monitor"),
        ] {
            let mut device = [0xffu8; 424];
            let out = device.as_mut_ptr() as u64;
            put(out, 423u32);
            assert_eq!(EnumDisplayDevicesA(dev, 0, out, 0), 0);
            put(out, 424u32);
            assert_eq!(EnumDisplayDevicesA(dev, 0, out, 0), 1);
            assert_eq!(&device[4..4 + name.len()], name.as_bytes());
            assert_eq!(device[4 + name.len()], 0);
            assert_eq!(&device[36..36 + description.len()], description.as_bytes());
            assert_eq!(get::<u32>(out + 164), Some(5));
            assert!(device[168..].iter().all(|&b| b == 0));
            assert_eq!(EnumDisplayDevicesA(dev, 1, out, 0), 0);
        }
    }

    #[test]
    fn round_trips_numeric_ipv4_and_service() {
        let input: Vec<u16> = "192.0.2.7:8080\0".encode_utf16().collect();
        let mut sa = [0xffu8; 16];
        let addr = sa.as_mut_ptr() as u64;
        let mut len = 16i32;
        assert_eq!(WSAStringToAddressW(input.as_ptr() as u64, 2, 0, addr, &raw mut len as u64), 0);
        assert_eq!(&sa[2..8], &[0x1f, 0x90, 192, 0, 2, 7]);
        assert_eq!(&sa[8..], &[0; 8]);
        let mut buf = [0u16; 32];
        let mut units = buf.len() as u32;
        assert_eq!(WSAAddressToStringW(addr, 16, 0, buf.as_mut_ptr() as u64, &raw mut units as u64), 0);
        assert_eq!(&buf[..units as usize], input.as_slice());
        let mut host = [0xffu8; 10];
        let mut service = [0xffu8; 5];
        assert_eq!(
            getnameinfo(addr, 16, host.as_mut_ptr() as u64, 10, service.as_mut_ptr() as u64, 5, 0),
            0
        );
        assert_eq!(host, *b"192.0.2.7\0");
        assert_eq!(service, *b"8080\0");
        assert_eq!(getnameinfo(addr, 16, 0, 0, service.as_mut_ptr() as u64, 4, 0), 10014);
    }

    #[test]
    fn code_page_round_trip_and_wide_types() {
        let src = [0x80u8, b'A', 0];
        let mut w = [0xffffu16; 3];
        assert_eq!(MultiByteToWideChar(1252, 0, src.as_ptr(), -1, w.as_mut_ptr(), 3), 3);
        assert_eq!(w, [0x20ac, 65, 0]);
        let mut b = [0u8; 3];
        let mut used = 1u32;
        assert_eq!(
            WideCharToMultiByte(1252, 0, w.as_ptr(), -1, b.as_mut_ptr(), 3, 0, &raw mut used as u64),
            3
        );
        assert_eq!((b, used), (src, 0));
        assert_eq!(CompareStringW(0, 1, w.as_ptr(), -1, [0x20ac, 97].as_ptr(), 2), 2);
        let mut types = [0u16; 3];
        assert_eq!(GetStringTypeW(1, w.as_ptr(), -1, types.as_mut_ptr()), 1);
        assert_eq!(types, [0x200, 0x381, 0x220]);
    }

    #[test]
    fn currency_and_number_count_units() {
        let input: Vec<u16> = "-1234.5\0".encode_utf16().collect();
        let p = input.as_ptr() as u64;
        let mut b = [0xffffu16; 12];
        assert_eq!(GetCurrencyFormatEx(0, 0, p, 0, 0, 0), 11);
        assert_eq!(GetCurrencyFormatEx(0, 0, p, 0, b.as_mut_ptr() as u64, 11), 11);
        assert_eq!(&b[..11], "-\u{24}1,234.50\0".encode_utf16().collect::<Vec<_>>());
        assert_eq!(GetNumberFormatEx(0, 0, p, 0, b.as_mut_ptr() as u64, 10), 10);
        assert_eq!(&b[..10], "-1,234.50\0".encode_utf16().collect::<Vec<_>>());
        assert_eq!(b[11], 0xffff);
        let mut num = 0u32;
        assert_eq!(GetLocaleInfoA(0, 0x20000001, &raw mut num as u64, 4), 4);
        assert_eq!(num, 0x409);
    }

    #[test]
    fn ioctl_respects_output_size() {
        let mut n = 99u32;
        let mut value = 42u32;
        assert_eq!(WSAIoctl(1, 0x9800000c, 0, 0, 0, 0, &raw mut n as u64, 0, 0), 0);
        assert_eq!(n, 0);
        assert_eq!(WSAIoctl(1, 0x4004667f, 0, 0, &raw mut value as u64, 4, &raw mut n as u64, 0, 0), 0);
        assert_eq!((n, value), (4, 0));
    }
}
