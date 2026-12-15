#![forbid(unsafe_code)]
#![allow(non_snake_case, dead_code)]

use crate::arch::win64::win64_fn;
use crate::win64_user_gdi_ext::{user_object_info, user_object_station};
use crate::win64_runtime::cp2077 as rt;
use crate::win64_extended::kernel;
use crate::win64_extended::{
    GetLocaleInfoW, WSASetLastError, copy, fail, get, put, read_bytes, recvfrom, sendto, wide,
    write_ansi, write_text,
};
use alloc::{format, string::String, vec, vec::Vec};
use core::net::Ipv4Addr;

fn ansi_bytes(src: u64, len: i32) -> Option<Vec<u8>> {
    if len >= 0 {
        let mut bytes = vec![0; len as usize];
        return read_bytes(src, &mut bytes).then_some(bytes);
    }
    let mut bytes = Vec::new();
    loop {
        let byte = get::<u8>(src.checked_add(bytes.len() as u64)?)?;
        bytes.push(byte);
        if byte == 0 {
            return Some(bytes);
        }
    }
}

fn character_type(byte: u8, kind: u32) -> u16 {
    let space = byte.is_ascii_whitespace() || byte == 0x0b;
    match kind {
        1 => {
            u16::from(byte.is_ascii_uppercase())
                | (u16::from(byte.is_ascii_lowercase()) << 1)
                | (u16::from(byte.is_ascii_digit()) << 2)
                | (u16::from(space) << 3)
                | (u16::from(byte.is_ascii_punctuation()) << 4)
                | (u16::from(byte.is_ascii_control()) << 5)
                | (u16::from(matches!(byte, b' ' | b'\t')) << 6)
                | (u16::from(byte.is_ascii_hexdigit()) << 7)
                | (u16::from(byte.is_ascii_alphabetic()) << 8)
        }
        2 if byte.is_ascii_alphabetic() => 1,
        2 if byte.is_ascii_digit() => 2,
        2 if space => 7,
        _ => 0,
    }
}

fn text_result(written: u32) -> i32 {
    if written == 0 {
        fail(122) as i32
    } else {
        written as i32
    }
}

fn format_value(value: u64, currency: bool, out: u64, len: i32) -> i32 {
    let Some(input) = wide(value) else {
        return fail(87) as i32;
    };
    if len < 0 {
        return fail(87) as i32;
    }
    let unsigned = input.strip_prefix(['-', '+']).unwrap_or(&input);
    let (integer, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if (integer.is_empty() && fraction.is_empty())
        || !integer
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return fail(87) as i32;
    }
    let mut result = String::new();
    if unsigned.len() != input.len() {
        result.push(char::from(input.as_bytes()[0]));
    }
    if currency {
        result.push('$');
    }
    if integer.is_empty() {
        result.push('0');
    }
    for (i, digit) in integer.bytes().enumerate() {
        if i > 0 && (integer.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(char::from(digit));
    }
    result.push('.');
    result.push_str(fraction);
    for _ in fraction.len()..2 {
        result.push('0');
    }
    text_result(write_text(&result, out, len as u32))
}

win64_fn! {
    pub(crate) fn GetLocaleInfoA(locale: u32, kind: u32, buf: u64, size: i32) -> i32 {
        if size < 0 { return fail(87) as i32; }
        if kind & 0x2000_0000 != 0 {
            if size == 0 { return 4; }
            if size < 4 || buf == 0 { return fail(122) as i32; }
            let mut num = 0u32;
            if GetLocaleInfoW(locale, kind, &raw mut num as u64, 2) != 2 { return 0; }
            put(buf, num);
            return 4;
        }
        let count = GetLocaleInfoW(locale, kind, 0, 0);
        if count == 0 { return 0; }
        let mut units = vec![0u16; count as usize];
        if GetLocaleInfoW(locale, kind, units.as_mut_ptr() as u64, count) != count { return 0; }
        let text = String::from_utf16_lossy(&units[..units.len() - 1]);
        text_result(write_ansi(&text, buf, size as u32))
    }
    pub(crate) fn LCMapStringA(_locale: u32, flags: u32, src: u64, src_len: i32, dst: u64, dst_len: i32) -> i32 {
        if src == 0 || dst_len < 0 { return fail(87) as i32; }
        let Some(mut out) = ansi_bytes(src, src_len) else { return fail(87) as i32 };
        if flags & 0x400 != 0 {
            out.retain(|&b| b != 0);
            if flags & 1 != 0 { out.make_ascii_lowercase(); }
            out.push(0);
        } else if flags & 0x100 != 0 {
            out.make_ascii_lowercase();
        } else if flags & 0x200 != 0 {
            out.make_ascii_uppercase();
        }
        if dst_len != 0 && ((dst_len as usize) < out.len() || !copy(dst, &out)) {
            return fail(122) as i32;
        }
        out.len() as i32
    }
    pub(crate) fn GetStringTypeA(_locale: u32, info_type: u32, src: u64, src_len: i32, char_type: u64) -> u32 {
        if src == 0 || char_type == 0 || !matches!(info_type, 1 | 2 | 4) { return fail(87); }
        let Some(bytes) = ansi_bytes(src, src_len) else { return fail(87) };
        for (i, byte) in bytes.into_iter().enumerate() {
            put(char_type + 2 * i as u64, character_type(byte, info_type));
        }
        1
    }
    pub(crate) fn GetStringTypeExA(locale: u32, info_type: u32, src: u64, src_len: i32, char_type: u64) -> u32 {
        GetStringTypeA(locale, info_type, src, src_len, char_type)
    }
    pub(crate) fn GetNumberFormatEx(_locale: u64, _flags: u32, value: u64, _fmt: u64, out: u64, out_len: i32) -> i32 {
        format_value(value, false, out, out_len)
    }
    pub(crate) fn GetCurrencyFormatEx(_locale: u64, _flags: u32, value: u64, _fmt: u64, out: u64, out_len: i32) -> i32 {
        format_value(value, true, out, out_len)
    }
    pub(crate) fn GetUserGeoID(_geo_class: u32) -> i32 { 244 }
    pub(crate) fn GetGeoInfoW(location: i32, geo_type: u32, data: u64, count: i32, _lang: u16) -> i32 {
        if count < 0 { return fail(87) as i32; }
        let nation;
        let text = match geo_type {
            1 => { nation = format!("{location}"); &nation }
            5 => "USA",
            6 => "en-US",
            8 => "United States",
            9 => "United States of America",
            _ => "US",
        };
        text_result(write_text(text, data, count as u32))
    }
    pub(crate) fn EnumDisplayDevicesA(dev: u64, index: u32, out: u64, _flags: u32) -> u32 {
        if index != 0 || get::<u32>(out).unwrap_or(0) < 424 { return 0; }
        let (name, description) = if dev == 0 {
            (r"\\.\DISPLAY1", "Intel(R) Arc(TM) Graphics")
        } else {
            (r"\\.\DISPLAY1\Monitor0", "Generic PnP Monitor")
        };
        copy(out + 4, &[0u8; 420]);
        copy(out + 4, name.as_bytes());
        copy(out + 36, description.as_bytes());
        put(out + 164, 5u32);
        1
    }
    pub(crate) fn GetProcessWindowStation() -> u64 {
        kernel(|_| user_object_station(rt::pid()))
    }
    pub(crate) fn GetUserObjectInformationW(obj: u64, index: i32, info: u64, len: u32, needed: u64) -> u32 {
        let (desktop, object_name) = match kernel(|_| user_object_info(rt::pid(), obj)) {
            Ok(info) => info, Err(code) => return fail(code),
        };
        let visible = u32::from(obj == aluminos_win64::window::WINDOW_STATION);
        if index == 1 {
            put(needed, 12u32);
            if len < 12 || !copy(info, &[0u32, 0, visible]) { return fail(122); }
        } else {
            let name = match (index, desktop) {
                (2, _) => object_name.as_str(),
                (3, false) => "WindowStation", (3, true) => "Desktop",
                _ => return fail(87),
            };
            let bytes = 2 * write_text(name, 0, 0);
            put(needed, bytes);
            if len < bytes || write_text(name, info, len / 2) == 0 { return fail(122); }
        }
        1
    }
    pub(crate) fn GetUserObjectInformationA(obj: u64, index: i32, info: u64, len: u32, needed: u64) -> u32 {
        let (desktop, object_name) = match kernel(|_| user_object_info(rt::pid(), obj)) {
            Ok(info) => info, Err(code) => return fail(code),
        };
        let visible = u32::from(obj == aluminos_win64::window::WINDOW_STATION);
        if index == 1 {
            put(needed, 12u32);
            if len < 12 || !copy(info, &[0u32, 0, visible]) { return fail(122); }
        } else {
            let name = match (index, desktop) {
                (2, _) => object_name.as_str(),
                (3, false) => "WindowStation", (3, true) => "Desktop",
                _ => return fail(87),
            };
            let bytes = write_ansi(name, 0, 0);
            put(needed, bytes);
            if len < bytes || write_ansi(name, info, len) == 0 { return fail(122); }
        }
        1
    }
    pub(crate) fn InternetGetConnectedState(flags_out: u64, _reserved: u32) -> u32 {
        put(flags_out, 2u32);
        1
    }
}

fn socket_error(code: i32) -> i32 {
    WSASetLastError(code);
    -1
}

fn ipv4_address(addr: u64, len: u32) -> Result<(Ipv4Addr, u16), i32> {
    if addr == 0 || len < 16 {
        return Err(10014);
    }
    if get::<u16>(addr) != Some(2) {
        return Err(10047);
    }
    let port = u16::from_be(get::<u16>(addr + 2).ok_or(10014)?);
    let ip = Ipv4Addr::from(get::<[u8; 4]>(addr + 4).ok_or(10014)?);
    Ok((ip, port))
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

win64_fn! {
    pub(crate) fn WSAAddressToStringW(addr: u64, addr_len: u32, _proto: u64, out: u64, out_len: u64) -> i32 {
        let Some(cap) = get::<u32>(out_len) else { return socket_error(10014) };
        let (ip, port) = match ipv4_address(addr, addr_len) {
            Ok(pair) => pair,
            Err(code) => return socket_error(code),
        };
        let text = if port == 0 { format!("{ip}") } else { format!("{ip}:{port}") };
        let req = write_text(&text, 0, 0);
        put(out_len, req);
        if out == 0 || cap < req { return socket_error(10014); }
        write_text(&text, out, cap);
        0
    }
    pub(crate) fn WSAStringToAddressW(str_ptr: u64, af: i32, _proto: u64, addr: u64, addr_len: u64) -> i32 {
        if af != 2 { return socket_error(10047); }
        let Some(text) = wide(str_ptr) else { return socket_error(10014) };
        let (host, port) = match text.split_once(':') {
            Some((host, digits)) => match digits.parse::<u16>() {
                Ok(port) => (host, port),
                Err(_) => return socket_error(10022),
            },
            None => (text.as_str(), 0),
        };
        let Ok(ip) = host.parse::<Ipv4Addr>() else { return socket_error(10022) };
        if addr == 0 || get::<i32>(addr_len).unwrap_or(0) < 16 {
            put(addr_len, 16i32);
            return socket_error(10014);
        }
        put(addr, 2u16);
        put(addr + 2, port.to_be());
        copy(addr + 4, &ip.octets());
        put(addr + 8, 0u64);
        put(addr_len, 16i32);
        0
    }
    pub(crate) fn getnameinfo(sa: u64, salen: i32, host: u64, hostlen: u32, serv: u64, servlen: u32, _flags: i32) -> i32 {
        let (ip, port) = match ipv4_address(sa, salen.max(0) as u32) {
            Ok(pair) => pair,
            Err(code) => return code,
        };
        if host != 0 && (hostlen == 0 || write_ansi(&format!("{ip}"), host, hostlen) == 0) { return 10014; }
        if serv != 0 && (servlen == 0 || write_ansi(&format!("{port}"), serv, servlen) == 0) { return 10014; }
        0
    }
    pub(crate) fn WSASend(sock: u64, bufs: u64, count: u32, sent_out: u64, flags: u32, _overlapped: u64, _completion: u64) -> i32 {
        WSASendTo(sock, bufs, count, sent_out, flags, 0, 0, 0, 0)
    }
    pub(crate) fn WSASendTo(sock: u64, bufs: u64, count: u32, sent_out: u64, flags: u32, to: u64, tolen: i32, _overlapped: u64, _completion: u64) -> i32 {
        let mut flat = Vec::new();
        for index in 0..count {
            let (ptr, len) = match socket_buffer(bufs, index) {
                Ok(buf) => buf,
                Err(code) => return socket_error(code),
            };
            let start = flat.len();
            if len > 65536 - start { return socket_error(10040); }
            flat.resize(start + len, 0);
            if !read_bytes(ptr, &mut flat[start..]) { return socket_error(10014); }
        }
        let n = sendto(sock, flat.as_ptr() as u64, flat.len() as i32, flags as i32, to, tolen);
        if n < 0 { return -1; }
        put(sent_out, n as u32);
        0
    }
    pub(crate) fn WSARecv(sock: u64, bufs: u64, count: u32, recvd_out: u64, flags_ptr: u64, _overlapped: u64, _completion: u64) -> i32 {
        WSARecvFrom(sock, bufs, count, recvd_out, flags_ptr, 0, 0, 0, 0)
    }
    pub(crate) fn WSARecvFrom(sock: u64, bufs: u64, count: u32, recvd_out: u64, flags_ptr: u64, from: u64, fromlen: u64, _overlapped: u64, _completion: u64) -> i32 {
        let mut destinations = Vec::new();
        let mut total = 0;
        for index in 0..count {
            let (ptr, len) = match socket_buffer(bufs, index) {
                Ok(buf) => buf,
                Err(code) => return socket_error(code),
            };
            let capacity = len.min(65536 - total);
            if capacity > 0 { destinations.push((ptr, capacity)); }
            total += capacity;
            if total == 65536 { break; }
        }
        let mut tmp = vec![0u8; total];
        let flags = get::<u32>(flags_ptr).unwrap_or(0);
        let n = recvfrom(sock, tmp.as_mut_ptr() as u64, total as i32, flags as i32, from, fromlen);
        if n < 0 { return -1; }
        let mut remaining = &tmp[..n as usize];
        for (ptr, capacity) in destinations {
            if remaining.is_empty() { break; }
            let (chunk, tail) = remaining.split_at(capacity.min(remaining.len()));
            copy(ptr, chunk);
            remaining = tail;
        }
        put(recvd_out, n as u32);
        0
    }
    pub(crate) fn WSASendDisconnect(sock: u64, _out_buf: u64) -> i32 {
        if sock == u64::MAX { socket_error(10038) } else { 0 }
    }
    pub(crate) fn WSAIoctl(_sock: u64, code: u32, _in_buf: u64, _in_len: u32, out_buf: u64, out_len: u32, bytes_out: u64, _overlapped: u64, _completion: u64) -> i32 {
        let written = match code {
            0x9800_000c | 0x8004_667e => 0,
            0x4004_667f if out_len >= 4 && put(out_buf, 0u32) => 4,
            0x4004_667f => return socket_error(10014),
            _ => return socket_error(10045),
        };
        put(bytes_out, written);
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
        assert_eq!(
            WSAStringToAddressW(input.as_ptr() as u64, 2, 0, addr, &raw mut len as u64),
            0
        );
        assert_eq!(&sa[2..8], &[0x1f, 0x90, 192, 0, 2, 7]);
        assert_eq!(&sa[8..], &[0; 8]);
        let mut buf = [0u16; 32];
        let mut units = buf.len() as u32;
        assert_eq!(
            WSAAddressToStringW(addr, 16, 0, buf.as_mut_ptr() as u64, &raw mut units as u64),
            0
        );
        assert_eq!(&buf[..units as usize], input.as_slice());
        let mut host = [0xffu8; 10];
        let mut service = [0xffu8; 5];
        assert_eq!(
            getnameinfo(
                addr,
                16,
                host.as_mut_ptr() as u64,
                10,
                service.as_mut_ptr() as u64,
                5,
                0
            ),
            0
        );
        assert_eq!(host, *b"192.0.2.7\0");
        assert_eq!(service, *b"8080\0");
        assert_eq!(
            getnameinfo(addr, 16, 0, 0, service.as_mut_ptr() as u64, 4, 0),
            10014
        );
    }
}
