//! Pure-Rust `#![no_std]` + `alloc` Win64 Winsock2 (`ws2_32.dll`) ABI types,
//! constants, IPv4/IPv6 address parsing/formatting, byte-order helpers, and
//! socket option state machine.
#![forbid(unsafe_code)]

extern crate alloc;
pub mod adapters;
pub mod tcp_table;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem::{align_of, offset_of, size_of};

// ---------------------------------------------------------------------------
// Address families, socket types, protocols
// ---------------------------------------------------------------------------

pub const AF_UNSPEC: i32 = 0;
pub const AF_INET: i32 = 2;
pub const AF_INET6: i32 = 23;

pub const SOCK_STREAM: i32 = 1;
pub const SOCK_DGRAM: i32 = 2;
pub const SOCK_RAW: i32 = 3;

pub const IPPROTO_IP: i32 = 0;
pub const IPPROTO_TCP: i32 = 6;
pub const IPPROTO_UDP: i32 = 17;
pub const IPPROTO_IPV6: i32 = 41;

// ---------------------------------------------------------------------------
// Socket option levels & option names (winsock2.h / ws2def.h / ws2ipdef.h)
// ---------------------------------------------------------------------------

pub const SOL_SOCKET: i32 = 0xFFFF;

pub const SO_DEBUG: i32 = 0x0001;
pub const SO_ACCEPTCONN: i32 = 0x0002;
pub const SO_REUSEADDR: i32 = 0x0004;
pub const SO_EXCLUSIVEADDRUSE: i32 = -5;
pub const SO_KEEPALIVE: i32 = 0x0008;
pub const SO_DONTROUTE: i32 = 0x0010;
pub const SO_BROADCAST: i32 = 0x0020;
pub const SO_LINGER: i32 = 0x0080;
pub const SO_OOBINLINE: i32 = 0x0100;
pub const SO_SNDBUF: i32 = 0x1001;
pub const SO_RCVBUF: i32 = 0x1002;
pub const SO_SNDLOWAT: i32 = 0x1003;
pub const SO_RCVLOWAT: i32 = 0x1004;
pub const SO_SNDTIMEO: i32 = 0x1005;
pub const SO_RCVTIMEO: i32 = 0x1006;
pub const SO_ERROR: i32 = 0x1007;
pub const SO_TYPE: i32 = 0x1008;

pub const TCP_NODELAY: i32 = 0x0001;
pub const IPV6_V6ONLY: i32 = 27;

// ---------------------------------------------------------------------------
// ioctlsocket commands
// ---------------------------------------------------------------------------

pub const FIONBIO: u32 = 0x8004_667E;
pub const FIONREAD: u32 = 0x4004_667F;
pub const SIOCATMARK: u32 = 0x4004_7307;

// ---------------------------------------------------------------------------
// WSAPoll event bitflags (Windows winsock2.h values)
// ---------------------------------------------------------------------------

pub const POLLERR: i16 = 0x0001;
pub const POLLHUP: i16 = 0x0002;
pub const POLLNVAL: i16 = 0x0004;
pub const POLLWRNORM: i16 = 0x0010;
pub const POLLOUT: i16 = POLLWRNORM;
pub const POLLWRBAND: i16 = 0x0020;
pub const POLLRDNORM: i16 = 0x0100;
pub const POLLRDBAND: i16 = 0x0200;
pub const POLLIN: i16 = POLLRDNORM | POLLRDBAND;
pub const POLLPRI: i16 = 0x0400;

// ---------------------------------------------------------------------------
// shutdown(how), send/recv flags, getaddrinfo/getnameinfo flags, sentinels
// ---------------------------------------------------------------------------

pub const SD_RECEIVE: i32 = 0;
pub const SD_SEND: i32 = 1;
pub const SD_BOTH: i32 = 2;

pub const MSG_OOB: i32 = 0x1;
pub const MSG_PEEK: i32 = 0x2;
pub const MSG_DONTROUTE: i32 = 0x4;
pub const MSG_WAITALL: i32 = 0x8;

pub const AI_PASSIVE: i32 = 0x0001;
pub const AI_CANONNAME: i32 = 0x0002;
pub const AI_NUMERICHOST: i32 = 0x0004;
pub const AI_NUMERICSERV: i32 = 0x0008;
pub const AI_ALL: i32 = 0x0100;
pub const AI_V4MAPPED: i32 = 0x0800;

pub const NI_NOFQDN: i32 = 0x01;
pub const NI_NUMERICHOST: i32 = 0x02;
pub const NI_NAMEREQD: i32 = 0x04;
pub const NI_NUMERICSERV: i32 = 0x08;
pub const NI_DGRAM: i32 = 0x10;

pub const INVALID_SOCKET: u64 = u64::MAX;
pub const SOCKET_ERROR: i32 = -1;
pub const INADDR_ANY: u32 = 0x0000_0000;
pub const INADDR_NONE: u32 = 0xFFFF_FFFF;
pub const FD_SETSIZE: usize = 64;

pub const WSADESCRIPTION_LEN: usize = 256;
pub const WSASYS_STATUS_LEN: usize = 128;

// ---------------------------------------------------------------------------
// Standard Winsock2 error codes (winerror.h)
// ---------------------------------------------------------------------------

pub const WSAEINTR: i32 = 10004;
pub const WSAEACCES: i32 = 10013;
pub const WSAEFAULT: i32 = 10014;
pub const WSAEINVAL: i32 = 10022;
pub const WSAEMFILE: i32 = 10024;
pub const WSAEWOULDBLOCK: i32 = 10035;
pub const WSAEINPROGRESS: i32 = 10036;
pub const WSAEALREADY: i32 = 10037;
pub const WSAENOTSOCK: i32 = 10038;
pub const WSAEDESTADDRREQ: i32 = 10039;
pub const WSAEMSGSIZE: i32 = 10040;
pub const WSAEPROTOTYPE: i32 = 10041;
pub const WSAENOPROTOOPT: i32 = 10042;
pub const WSAEPROTONOSUPPORT: i32 = 10043;
pub const WSAESOCKTNOSUPPORT: i32 = 10044;
pub const WSAEOPNOTSUPP: i32 = 10045;
pub const WSAEAFNOSUPPORT: i32 = 10047;
pub const WSAEADDRINUSE: i32 = 10048;
pub const WSAEADDRNOTAVAIL: i32 = 10049;
pub const WSAENETDOWN: i32 = 10050;
pub const WSAENETUNREACH: i32 = 10051;
pub const WSAECONNABORTED: i32 = 10053;
pub const WSAECONNRESET: i32 = 10054;
pub const WSAENOBUFS: i32 = 10055;
pub const WSAEISCONN: i32 = 10056;
pub const WSAENOTCONN: i32 = 10057;
pub const WSAESHUTDOWN: i32 = 10058;
pub const WSAETIMEDOUT: i32 = 10060;
pub const WSAECONNREFUSED: i32 = 10061;
pub const WSAEHOSTUNREACH: i32 = 10065;
pub const WSASYSNOTREADY: i32 = 10091;
pub const WSAVERNOTSUPPORTED: i32 = 10092;
pub const WSANOTINITIALISED: i32 = 10093;
pub const WSATYPE_NOT_FOUND: i32 = 10109;
pub const WSAHOST_NOT_FOUND: i32 = 11001;
pub const WSATRY_AGAIN: i32 = 11002;
pub const WSANO_RECOVERY: i32 = 11003;
pub const WSANO_DATA: i32 = 11004;

// ---------------------------------------------------------------------------
// Win64 Winsock2 ABI structures (LLP64 x86_64 Windows SDK layouts)
// ---------------------------------------------------------------------------

/// `SOCKADDR_IN` (16 bytes, align 4).
#[repr(C, align(4))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SockAddrIn {
    pub sin_family: u16,
    pub sin_port: u16,
    pub sin_addr: [u8; 4],
    pub sin_zero: [u8; 8],
}

impl SockAddrIn {
    pub const fn new(ip: [u8; 4], port_host: u16) -> Self {
        Self {
            sin_family: AF_INET as u16,
            sin_port: htons(port_host),
            sin_addr: ip,
            sin_zero: [0; 8],
        }
    }

    pub const fn port(&self) -> u16 {
        ntohs(self.sin_port)
    }
}

/// `SOCKADDR_IN6` (28 bytes, align 4).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SockAddrIn6 {
    pub sin6_family: u16,
    pub sin6_port: u16,
    pub sin6_flowinfo: u32,
    pub sin6_addr: [u8; 16],
    pub sin6_scope_id: u32,
}

impl SockAddrIn6 {
    pub const fn new(addr: [u8; 16], port_host: u16, flowinfo: u32, scope_id: u32) -> Self {
        Self {
            sin6_family: AF_INET6 as u16,
            sin6_port: htons(port_host),
            sin6_flowinfo: flowinfo,
            sin6_addr: addr,
            sin6_scope_id: scope_id,
        }
    }

    pub const fn port(&self) -> u16 {
        ntohs(self.sin6_port)
    }

    /// Maps `::1` -> `127.0.0.1`, `::` -> `0.0.0.0`, and IPv4-mapped `::ffff:a.b.c.d` -> `[a,b,c,d]`.
    pub const fn to_mapped_ipv4(&self) -> Option<[u8; 4]> {
        let a = self.sin6_addr;
        if a[0] == 0
            && a[1] == 0
            && a[2] == 0
            && a[3] == 0
            && a[4] == 0
            && a[5] == 0
            && a[6] == 0
            && a[7] == 0
            && a[8] == 0
            && a[9] == 0
        {
            if a[10] == 0xff && a[11] == 0xff {
                return Some([a[12], a[13], a[14], a[15]]);
            }
            if a[10] == 0
                && a[11] == 0
                && a[12] == 0
                && a[13] == 0
                && a[14] == 0
                && a[15] == 0
            {
                return Some([0, 0, 0, 0]);
            }
            if a[10] == 0
                && a[11] == 0
                && a[12] == 0
                && a[13] == 0
                && a[14] == 0
                && a[15] == 1
            {
                return Some([127, 0, 0, 1]);
            }
        }
        None
    }
}

/// `ADDRINFOA` (48 bytes, align 8 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddrInfoA {
    pub ai_flags: i32,
    pub ai_family: i32,
    pub ai_socktype: i32,
    pub ai_protocol: i32,
    pub ai_addrlen: u64,
    pub ai_canonname: u64,
    pub ai_addr: u64,
    pub ai_next: u64,
}

/// `ADDRINFOW` (48 bytes, align 8 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddrInfoW {
    pub ai_flags: i32,
    pub ai_family: i32,
    pub ai_socktype: i32,
    pub ai_protocol: i32,
    pub ai_addrlen: u64,
    pub ai_canonname: u64,
    pub ai_addr: u64,
    pub ai_next: u64,
}

/// `struct timeval` on Win64 (`long` is 32-bit in LLP64 -> 8 bytes, align 4).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeVal {
    pub tv_sec: i32,
    pub tv_usec: i32,
}

impl TimeVal {
    /// Converts a Winsock `timeval` to microseconds, rejecting negative or out-of-range fields.
    pub const fn to_micros(self) -> Result<u64, i32> {
        if self.tv_sec < 0 || self.tv_usec < 0 || self.tv_usec >= 1_000_000 {
            return Err(WSAEINVAL);
        }
        let secs = self.tv_sec as u64;
        let usecs = self.tv_usec as u64;
        Ok(secs.saturating_mul(1_000_000).saturating_add(usecs))
    }
}

/// `WSAPOLLFD` (16 bytes, align 8 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WsaPollFd {
    pub socket: u64,
    pub events: i16,
    pub revents: i16,
    pub _pad: u32,
}

/// `WSABUF` (16 bytes, align 8 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WsaBuf {
    pub len: u32,
    pub _pad: u32,
    pub buf: u64,
}

/// `WSADATA` (408 bytes, align 8 on Win64 `_WIN64` layout).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct WsaData {
    pub w_version: u16,
    pub w_high_version: u16,
    pub i_max_sockets: u16,
    pub i_max_udp_dg: u16,
    pub lp_vendor_info: u64,
    pub sz_description: [u8; WSADESCRIPTION_LEN + 1],
    pub sz_system_status: [u8; WSASYS_STATUS_LEN + 1],
    pub _pad: [u8; 6],
}

impl WsaData {
    pub const fn zeroed() -> Self {
        Self {
            w_version: 0,
            w_high_version: 0,
            i_max_sockets: 0,
            i_max_udp_dg: 0,
            lp_vendor_info: 0,
            sz_description: [0; WSADESCRIPTION_LEN + 1],
            sz_system_status: [0; WSASYS_STATUS_LEN + 1],
            _pad: [0; 6],
        }
    }

    pub fn new(negotiated_version: u16, description: &[u8], status: &[u8]) -> Self {
        let mut data = Self::zeroed();
        data.w_version = negotiated_version;
        data.w_high_version = 0x0202;
        data.i_max_sockets = 32767;
        data.i_max_udp_dg = 65467;
        let dlen = description.len().min(WSADESCRIPTION_LEN);
        data.sz_description[..dlen].copy_from_slice(&description[..dlen]);
        let slen = status.len().min(WSASYS_STATUS_LEN);
        data.sz_system_status[..slen].copy_from_slice(&status[..slen]);
        data
    }
}

/// `fd_set` (520 bytes, align 8 on Win64; `FD_SETSIZE = 64`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct FdSet {
    pub fd_count: u32,
    pub _pad: u32,
    pub fd_array: [u64; FD_SETSIZE],
}

impl FdSet {
    pub const fn empty() -> Self {
        Self {
            fd_count: 0,
            _pad: 0,
            fd_array: [0; FD_SETSIZE],
        }
    }
}

/// `struct hostent` (32 bytes, align 8 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostEnt {
    pub h_name: u64,
    pub h_aliases: u64,
    pub h_addrtype: i16,
    pub h_length: i16,
    pub _pad: u32,
    pub h_addr_list: u64,
}

/// `struct linger` (4 bytes, align 2 on Win64).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Linger {
    pub l_onoff: u16,
    pub l_linger: u16,
}

// Compile-time ABI layout verification (size, alignment, and critical field offsets).
const _: () = {
    assert!(size_of::<SockAddrIn>() == 16);
    assert!(align_of::<SockAddrIn>() == 4);
    assert!(offset_of!(SockAddrIn, sin_family) == 0);
    assert!(offset_of!(SockAddrIn, sin_port) == 2);
    assert!(offset_of!(SockAddrIn, sin_addr) == 4);
    assert!(offset_of!(SockAddrIn, sin_zero) == 8);

    assert!(size_of::<SockAddrIn6>() == 28);
    assert!(align_of::<SockAddrIn6>() == 4);
    assert!(offset_of!(SockAddrIn6, sin6_family) == 0);
    assert!(offset_of!(SockAddrIn6, sin6_port) == 2);
    assert!(offset_of!(SockAddrIn6, sin6_flowinfo) == 4);
    assert!(offset_of!(SockAddrIn6, sin6_addr) == 8);
    assert!(offset_of!(SockAddrIn6, sin6_scope_id) == 24);

    assert!(size_of::<AddrInfoA>() == 48);
    assert!(align_of::<AddrInfoA>() == 8);
    assert!(offset_of!(AddrInfoA, ai_flags) == 0);
    assert!(offset_of!(AddrInfoA, ai_family) == 4);
    assert!(offset_of!(AddrInfoA, ai_socktype) == 8);
    assert!(offset_of!(AddrInfoA, ai_protocol) == 12);
    assert!(offset_of!(AddrInfoA, ai_addrlen) == 16);
    assert!(offset_of!(AddrInfoA, ai_canonname) == 24);
    assert!(offset_of!(AddrInfoA, ai_addr) == 32);
    assert!(offset_of!(AddrInfoA, ai_next) == 40);

    assert!(size_of::<AddrInfoW>() == 48);
    assert!(align_of::<AddrInfoW>() == 8);
    assert!(offset_of!(AddrInfoW, ai_addrlen) == 16);
    assert!(offset_of!(AddrInfoW, ai_canonname) == 24);
    assert!(offset_of!(AddrInfoW, ai_addr) == 32);
    assert!(offset_of!(AddrInfoW, ai_next) == 40);

    assert!(size_of::<TimeVal>() == 8);
    assert!(align_of::<TimeVal>() == 4);
    assert!(offset_of!(TimeVal, tv_sec) == 0);
    assert!(offset_of!(TimeVal, tv_usec) == 4);

    assert!(size_of::<WsaPollFd>() == 16);
    assert!(align_of::<WsaPollFd>() == 8);
    assert!(offset_of!(WsaPollFd, socket) == 0);
    assert!(offset_of!(WsaPollFd, events) == 8);
    assert!(offset_of!(WsaPollFd, revents) == 10);

    assert!(size_of::<WsaBuf>() == 16);
    assert!(align_of::<WsaBuf>() == 8);
    assert!(offset_of!(WsaBuf, len) == 0);
    assert!(offset_of!(WsaBuf, buf) == 8);

    assert!(size_of::<WsaData>() == 408);
    assert!(align_of::<WsaData>() == 8);
    assert!(offset_of!(WsaData, w_version) == 0);
    assert!(offset_of!(WsaData, w_high_version) == 2);
    assert!(offset_of!(WsaData, i_max_sockets) == 4);
    assert!(offset_of!(WsaData, i_max_udp_dg) == 6);
    assert!(offset_of!(WsaData, lp_vendor_info) == 8);
    assert!(offset_of!(WsaData, sz_description) == 16);
    assert!(offset_of!(WsaData, sz_system_status) == 273);

    assert!(size_of::<FdSet>() == 520);
    assert!(align_of::<FdSet>() == 8);
    assert!(offset_of!(FdSet, fd_count) == 0);
    assert!(offset_of!(FdSet, fd_array) == 8);

    assert!(size_of::<HostEnt>() == 32);
    assert!(align_of::<HostEnt>() == 8);
    assert!(offset_of!(HostEnt, h_addr_list) == 24);

    assert!(size_of::<Linger>() == 4);
    assert!(align_of::<Linger>() == 2);
};

// ---------------------------------------------------------------------------
// Byte-order conversion helpers
// ---------------------------------------------------------------------------

pub const fn htons(hostshort: u16) -> u16 {
    hostshort.to_be()
}

pub const fn ntohs(netshort: u16) -> u16 {
    u16::from_be(netshort)
}

pub const fn htonl(hostlong: u32) -> u32 {
    hostlong.to_be()
}

pub const fn ntohl(netlong: u32) -> u32 {
    u32::from_be(netlong)
}

// ---------------------------------------------------------------------------
// IPv4 & IPv6 parsing and formatting (RFC 3986 / RFC 4291 / RFC 5952)
// ---------------------------------------------------------------------------

/// Strict RFC dotted-quad IPv4 parser (rejects leading zeros, hex/octal, <4 or >4 parts).
pub fn parse_ipv4(text: &str) -> Option<[u8; 4]> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes.len() > 15 {
        return None;
    }
    let mut out = [0u8; 4];
    let mut part = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if part >= 4 {
            return None;
        }
        let start = i;
        let mut val: u16 = 0;
        while i < bytes.len() && bytes[i] != b'.' {
            let b = bytes[i];
            if !b.is_ascii_digit() {
                return None;
            }
            val = val * 10 + u16::from(b - b'0');
            if val > 255 {
                return None;
            }
            i += 1;
        }
        let digits = i - start;
        if digits == 0 || digits > 3 {
            return None;
        }
        if digits > 1 && bytes[start] == b'0' {
            return None;
        }
        out[part] = val as u8;
        part += 1;
        if i < bytes.len() {
            // Must be '.' and cannot end with a trailing '.'
            i += 1;
            if i == bytes.len() {
                return None;
            }
        }
    }
    if part == 4 { Some(out) } else { None }
}

fn parse_legacy_part(part: &str) -> Option<u32> {
    if part.is_empty() {
        return None;
    }
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(hex, 16).ok()
    } else if part.len() > 1 && part.starts_with('0') {
        if !part.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        u32::from_str_radix(part, 8).ok()
    } else {
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<u32>().ok()
    }
}

/// Legacy Winsock `inet_addr` parser supporting 1..4 dot-separated decimal/octal/hex parts.
pub fn parse_ipv4_legacy(text: &str) -> Option<[u8; 4]> {
    if text.is_empty() {
        return None;
    }
    let mut parts = [0u32; 4];
    let mut count = 0usize;
    for seg in text.split('.') {
        if count >= 4 {
            return None;
        }
        parts[count] = parse_legacy_part(seg)?;
        count += 1;
    }
    let host_val = match count {
        1 => parts[0],
        2 => {
            if parts[0] > 0xff || parts[1] > 0x00ff_ffff {
                return None;
            }
            (parts[0] << 24) | parts[1]
        }
        3 => {
            if parts[0] > 0xff || parts[1] > 0xff || parts[2] > 0xffff {
                return None;
            }
            (parts[0] << 24) | (parts[1] << 16) | parts[2]
        }
        4 => {
            if parts[0] > 0xff || parts[1] > 0xff || parts[2] > 0xff || parts[3] > 0xff {
                return None;
            }
            (parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3]
        }
        _ => return None,
    };
    Some(host_val.to_be_bytes())
}

/// Formats an IPv4 address as canonical dotted-quad text (`"a.b.c.d"`).
pub fn format_ipv4(octets: [u8; 4]) -> String {
    format!("{}.{}.{}.{}", octets[0], octets[1], octets[2], octets[3])
}

/// Winsock `inet_addr`: returns network-order `u32` (stored as `[a,b,c,d]` in memory), or `INADDR_NONE`.
pub fn inet_addr(text: &str) -> u32 {
    match parse_ipv4_legacy(text) {
        Some(octets) => u32::from_ne_bytes(octets),
        None => INADDR_NONE,
    }
}

/// Winsock `inet_ntoa`: formats network-order `u32` (`in_addr`) to dotted-quad ASCII.
pub fn inet_ntoa(addr: u32) -> String {
    format_ipv4(addr.to_ne_bytes())
}

fn parse_hextet(seg: &str) -> Option<u16> {
    if seg.is_empty() || seg.len() > 4 || !seg.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(seg, 16).ok()
}

fn parse_ipv6_half(text: &str, allow_ipv4_tail: bool) -> Option<Vec<u16>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let segments: Vec<&str> = text.split(':').collect();
    for (idx, &seg) in segments.iter().enumerate() {
        if seg.is_empty() {
            return None;
        }
        let is_last = idx + 1 == segments.len();
        if allow_ipv4_tail && is_last && seg.contains('.') {
            let v4 = parse_ipv4(seg)?;
            out.push(u16::from_be_bytes([v4[0], v4[1]]));
            out.push(u16::from_be_bytes([v4[2], v4[3]]));
        } else {
            out.push(parse_hextet(seg)?);
        }
        if out.len() > 8 {
            return None;
        }
    }
    Some(out)
}

/// Strict RFC 4291 / RFC 5952 IPv6 parser supporting `::` compression and embedded IPv4 suffix.
pub fn parse_ipv6(text: &str) -> Option<[u8; 16]> {
    if text.is_empty() || text.len() > 45 {
        return None;
    }
    let mut groups = [0u16; 8];
    if let Some(split_pos) = text.find("::") {
        let head = &text[..split_pos];
        let tail = &text[split_pos + 2..];
        // Reject a second "::", or triple colons (head ending with ':' or tail starting with ':').
        if tail.contains("::") || head.ends_with(':') || tail.starts_with(':') {
            return None;
        }
        let left = parse_ipv6_half(head, false)?;
        let right = parse_ipv6_half(tail, true)?;
        // "::" must represent at least one 16-bit zero group.
        if left.len() + right.len() >= 8 {
            return None;
        }
        for (i, &g) in left.iter().enumerate() {
            groups[i] = g;
        }
        let right_start = 8 - right.len();
        for (i, &g) in right.iter().enumerate() {
            groups[right_start + i] = g;
        }
    } else {
        if text.starts_with(':') || text.ends_with(':') {
            return None;
        }
        let all = parse_ipv6_half(text, true)?;
        if all.len() != 8 {
            return None;
        }
        groups.copy_from_slice(&all);
    }

    let mut out = [0u8; 16];
    for (i, &g) in groups.iter().enumerate() {
        let be = g.to_be_bytes();
        out[i * 2] = be[0];
        out[i * 2 + 1] = be[1];
    }
    Some(out)
}

/// Canonical RFC 5952 IPv6 formatter (longest zero run >= 2 compressed to `::`,
/// leftmost tie-break, lowercase hex, IPv4-mapped `::ffff:a.b.c.d` notation).
pub fn format_ipv6(bytes: [u8; 16]) -> String {
    let mut h = [0u16; 8];
    for i in 0..8 {
        h[i] = u16::from_be_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
    }

    // IPv4-mapped IPv6 address (::ffff:a.b.c.d)
    if h[0] == 0 && h[1] == 0 && h[2] == 0 && h[3] == 0 && h[4] == 0 && h[5] == 0xffff {
        return format!(
            "::ffff:{}.{}.{}.{}",
            bytes[12], bytes[13], bytes[14], bytes[15]
        );
    }

    // Find longest consecutive run of zero hextets of length >= 2 (leftmost wins ties).
    let mut best_start = 8usize;
    let mut best_len = 0usize;
    let mut cur_start = 0usize;
    let mut cur_len = 0usize;
    for (i, &val) in h.iter().enumerate() {
        if val == 0 {
            if cur_len == 0 {
                cur_start = i;
            }
            cur_len += 1;
            if cur_len > best_len {
                best_start = cur_start;
                best_len = cur_len;
            }
        } else {
            cur_len = 0;
        }
    }
    if best_len < 2 {
        best_start = 8;
        best_len = 0;
    }

    let mut out = String::new();
    let mut i = 0usize;
    while i < 8 {
        if i == best_start {
            out.push_str("::");
            i += best_len;
            continue;
        }
        if i > 0 && i != best_start + best_len {
            out.push(':');
        }
        out.push_str(&format!("{:x}", h[i]));
        i += 1;
    }
    out
}

/// Parsed address returned by `inet_pton`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParsedAddr {
    V4([u8; 4]),
    V6([u8; 16]),
}

/// Pure-Rust `inet_pton`:
/// - `Ok(Some(addr))` on valid address
/// - `Ok(None)` on syntactically invalid address (Winsock returns `0` without setting error)
/// - `Err(WSAEAFNOSUPPORT)` on unsupported address family (Winsock sets error and returns `-1`)
pub fn inet_pton(family: i32, text: &str) -> Result<Option<ParsedAddr>, i32> {
    match family {
        AF_INET => Ok(parse_ipv4(text).map(ParsedAddr::V4)),
        AF_INET6 => Ok(parse_ipv6(text).map(ParsedAddr::V6)),
        _ => Err(WSAEAFNOSUPPORT),
    }
}

/// Pure-Rust `inet_ntop`: formats binary IPv4 (4B) or IPv6 (16B) address to text.
pub fn inet_ntop(family: i32, bytes: &[u8]) -> Result<String, i32> {
    match family {
        AF_INET => {
            if bytes.len() < 4 {
                return Err(WSAEFAULT);
            }
            Ok(format_ipv4([bytes[0], bytes[1], bytes[2], bytes[3]]))
        }
        AF_INET6 => {
            if bytes.len() < 16 {
                return Err(WSAEFAULT);
            }
            let mut arr = [0u8; 16];
            arr.copy_from_slice(&bytes[..16]);
            Ok(format_ipv6(arr))
        }
        _ => Err(WSAEAFNOSUPPORT),
    }
}

// Common services shared by getaddrinfo and the legacy SERVENT entry points.
const SERVICES: &[(&str, u16, &str)] = &[
    ("http", 80, "tcp"),
    ("https", 443, "tcp"),
    ("https", 443, "udp"),
    ("domain", 53, "udp"),
    ("domain", 53, "tcp"),
    ("ftp", 21, "tcp"),
    ("ssh", 22, "tcp"),
    ("smtp", 25, "tcp"),
    ("ntp", 123, "udp"),
    ("irc", 6667, "tcp"),
    ("mysql", 3306, "tcp"),
    ("postgresql", 5432, "tcp"),
    ("redis", 6379, "tcp"),
];

pub fn service_entry(
    name: Option<&str>,
    port: Option<u16>,
    protocol: Option<&str>,
) -> Option<(&'static str, u16, &'static str)> {
    if name.is_none() && port.is_none() {
        return None;
    }
    let name = name.map(|n| match n {
        n if n.eq_ignore_ascii_case("ws") => "http",
        n if n.eq_ignore_ascii_case("wss") => "https",
        n if n.eq_ignore_ascii_case("dns") => "domain",
        n if n.eq_ignore_ascii_case("postgres") => "postgresql",
        _ => n,
    });
    SERVICES.iter().copied().find(|&(key, number, proto)| {
        name.is_none_or(|n| key.eq_ignore_ascii_case(n))
            && port.is_none_or(|p| p == number)
            && protocol.is_none_or(|p| proto.eq_ignore_ascii_case(p))
    })
}

/// Parses a `getaddrinfo` service string (numeric port or common well-known service name).
pub fn parse_service_port(service: &str, numeric_only: bool) -> Option<u16> {
    if let Ok(port) = service.parse::<u16>() {
        return Some(port);
    }
    if numeric_only {
        return None;
    }
    service_entry(Some(service), None, None).map(|(_, port, _)| port)
}

#[test]
fn service_lookups_match_transport_and_network_order() {
    assert_eq!(service_entry(Some("WSS"), None, Some("TCP")), Some(("https", 443, "tcp")));
    assert_eq!(service_entry(None, Some(ntohs(0x3500)), Some("udp")), Some(("domain", 53, "udp")));
    assert_eq!(service_entry(Some("ssh"), None, Some("udp")), None);
    assert_eq!(parse_service_port("dns", true), None);
}

/// Negotiates a Winsock2 version word (low byte = major, high byte = minor).
pub const fn negotiate_wsa_version(requested: u16) -> Result<u16, i32> {
    let major = (requested & 0x00ff) as u8;
    let minor = (requested >> 8) as u8;
    match major {
        0 => Err(WSAVERNOTSUPPORTED),
        1 => {
            let negotiated_minor = if minor <= 1 { minor } else { 1 };
            Ok(1u16 | ((negotiated_minor as u16) << 8))
        }
        2 => {
            let negotiated_minor = if minor <= 2 { minor } else { 2 };
            Ok(2u16 | ((negotiated_minor as u16) << 8))
        }
        _ => Ok(0x0202),
    }
}

// ---------------------------------------------------------------------------
// Socket options state machine
// ---------------------------------------------------------------------------

pub const DEFAULT_SO_BUF_BYTES: i32 = 512 * 1024;
pub const MIN_SO_BUF_BYTES: i32 = 4_096;
pub const MAX_SO_BUF_BYTES: i32 = 1_048_576;

/// Encoded value returned by `SocketOptions::get_option`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptValue {
    Int(i32),
    U32(u32),
    Linger(Linger),
}

impl OptValue {
    pub const fn byte_len(self) -> usize {
        match self {
            Self::Int(_) | Self::U32(_) | Self::Linger(_) => 4,
        }
    }

    pub const fn to_le_bytes(self) -> [u8; 4] {
        match self {
            Self::Int(v) => v.to_le_bytes(),
            Self::U32(v) => v.to_le_bytes(),
            Self::Linger(l) => {
                let a = l.l_onoff.to_le_bytes();
                let b = l.l_linger.to_le_bytes();
                [a[0], a[1], b[0], b[1]]
            }
        }
    }
}

/// Per-socket Winsock2 option & shutdown state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocketOptions {
    pub non_blocking: bool,
    pub send_timeout_ms: u32,
    pub recv_timeout_ms: u32,
    pub tcp_nodelay: bool,
    pub reuse_addr: bool,
    pub exclusive_addr_use: bool,
    pub keep_alive: bool,
    pub broadcast: bool,
    pub dont_route: bool,
    pub oob_inline: bool,
    pub rcv_buf: i32,
    pub snd_buf: i32,
    pub linger: Linger,
    pub ipv6_v6only: bool,
    pub last_error: i32,
    pub shutdown_recv: bool,
    pub shutdown_send: bool,
}

impl Default for SocketOptions {
    fn default() -> Self {
        Self::new()
    }
}

fn read_opt_bool(bytes: &[u8]) -> Result<bool, i32> {
    if bytes.len() >= 4 {
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) != 0)
    } else if bytes.len() == 1 {
        Ok(bytes[0] != 0)
    } else {
        Err(WSAEINVAL)
    }
}

fn read_opt_i32(bytes: &[u8]) -> Result<i32, i32> {
    if bytes.len() < 4 {
        return Err(WSAEINVAL);
    }
    Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_opt_u32(bytes: &[u8]) -> Result<u32, i32> {
    if bytes.len() < 4 {
        return Err(WSAEINVAL);
    }
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl SocketOptions {
    pub const fn new() -> Self {
        Self {
            non_blocking: false,
            send_timeout_ms: 0,
            recv_timeout_ms: 0,
            tcp_nodelay: false,
            reuse_addr: false,
            exclusive_addr_use: false,
            keep_alive: false,
            broadcast: false,
            dont_route: false,
            oob_inline: false,
            rcv_buf: DEFAULT_SO_BUF_BYTES,
            snd_buf: DEFAULT_SO_BUF_BYTES,
            linger: Linger {
                l_onoff: 0,
                l_linger: 0,
            },
            ipv6_v6only: true,
            last_error: 0,
            shutdown_recv: false,
            shutdown_send: false,
        }
    }

    pub fn set_last_error(&mut self, err: i32) {
        self.last_error = err;
    }

    pub fn take_last_error(&mut self) -> i32 {
        let err = self.last_error;
        self.last_error = 0;
        err
    }

    pub fn apply_shutdown(&mut self, how: i32) -> Result<(), i32> {
        match how {
            SD_RECEIVE => {
                self.shutdown_recv = true;
                Ok(())
            }
            SD_SEND => {
                self.shutdown_send = true;
                Ok(())
            }
            SD_BOTH => {
                self.shutdown_recv = true;
                self.shutdown_send = true;
                Ok(())
            }
            _ => Err(WSAEINVAL),
        }
    }

    pub fn set_option(&mut self, level: i32, optname: i32, bytes: &[u8]) -> Result<(), i32> {
        match (level, optname) {
            (SOL_SOCKET, SO_REUSEADDR) => {
                let val = read_opt_bool(bytes)?;
                self.reuse_addr = val;
                if val {
                    self.exclusive_addr_use = false;
                }
                Ok(())
            }
            (SOL_SOCKET, SO_EXCLUSIVEADDRUSE) => {
                let val = read_opt_bool(bytes)?;
                self.exclusive_addr_use = val;
                if val {
                    self.reuse_addr = false;
                }
                Ok(())
            }
            (SOL_SOCKET, SO_KEEPALIVE) => {
                self.keep_alive = read_opt_bool(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_BROADCAST) => {
                self.broadcast = read_opt_bool(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_DONTROUTE) => {
                self.dont_route = read_opt_bool(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_OOBINLINE) => {
                self.oob_inline = read_opt_bool(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_RCVBUF) => {
                let v = read_opt_i32(bytes)?;
                if v < 0 {
                    return Err(WSAEINVAL);
                }
                self.rcv_buf = v.clamp(MIN_SO_BUF_BYTES, MAX_SO_BUF_BYTES);
                Ok(())
            }
            (SOL_SOCKET, SO_SNDBUF) => {
                let v = read_opt_i32(bytes)?;
                if v < 0 {
                    return Err(WSAEINVAL);
                }
                self.snd_buf = v.clamp(MIN_SO_BUF_BYTES, MAX_SO_BUF_BYTES);
                Ok(())
            }
            (SOL_SOCKET, SO_RCVTIMEO) => {
                // On Windows, SO_RCVTIMEO is a DWORD in milliseconds.
                self.recv_timeout_ms = read_opt_u32(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_SNDTIMEO) => {
                // On Windows, SO_SNDTIMEO is a DWORD in milliseconds.
                self.send_timeout_ms = read_opt_u32(bytes)?;
                Ok(())
            }
            (SOL_SOCKET, SO_LINGER) => {
                if bytes.len() < 4 {
                    return Err(WSAEINVAL);
                }
                self.linger = Linger {
                    l_onoff: u16::from_le_bytes([bytes[0], bytes[1]]),
                    l_linger: u16::from_le_bytes([bytes[2], bytes[3]]),
                };
                Ok(())
            }
            (SOL_SOCKET, SO_ERROR | SO_TYPE | SO_ACCEPTCONN) => Err(WSAENOPROTOOPT),
            (IPPROTO_TCP, TCP_NODELAY) => {
                self.tcp_nodelay = read_opt_bool(bytes)?;
                Ok(())
            }
            (IPPROTO_IPV6, IPV6_V6ONLY) => {
                self.ipv6_v6only = read_opt_bool(bytes)?;
                Ok(())
            }
            _ => Err(WSAENOPROTOOPT),
        }
    }

    pub fn get_option(
        &mut self,
        level: i32,
        optname: i32,
        sock_type: i32,
        listening: bool,
    ) -> Result<OptValue, i32> {
        match (level, optname) {
            (SOL_SOCKET, SO_REUSEADDR) => Ok(OptValue::Int(i32::from(self.reuse_addr))),
            (SOL_SOCKET, SO_EXCLUSIVEADDRUSE) => {
                Ok(OptValue::Int(i32::from(self.exclusive_addr_use)))
            }
            (SOL_SOCKET, SO_KEEPALIVE) => Ok(OptValue::Int(i32::from(self.keep_alive))),
            (SOL_SOCKET, SO_BROADCAST) => Ok(OptValue::Int(i32::from(self.broadcast))),
            (SOL_SOCKET, SO_DONTROUTE) => Ok(OptValue::Int(i32::from(self.dont_route))),
            (SOL_SOCKET, SO_OOBINLINE) => Ok(OptValue::Int(i32::from(self.oob_inline))),
            (SOL_SOCKET, SO_RCVBUF) => Ok(OptValue::Int(self.rcv_buf)),
            (SOL_SOCKET, SO_SNDBUF) => Ok(OptValue::Int(self.snd_buf)),
            (SOL_SOCKET, SO_RCVTIMEO) => Ok(OptValue::U32(self.recv_timeout_ms)),
            (SOL_SOCKET, SO_SNDTIMEO) => Ok(OptValue::U32(self.send_timeout_ms)),
            (SOL_SOCKET, SO_LINGER) => Ok(OptValue::Linger(self.linger)),
            (SOL_SOCKET, SO_ERROR) => Ok(OptValue::Int(self.take_last_error())),
            (SOL_SOCKET, SO_TYPE) => Ok(OptValue::Int(sock_type)),
            (SOL_SOCKET, SO_ACCEPTCONN) => Ok(OptValue::Int(i32::from(listening))),
            (IPPROTO_TCP, TCP_NODELAY) => Ok(OptValue::Int(i32::from(self.tcp_nodelay))),
            (IPPROTO_IPV6, IPV6_V6ONLY) => Ok(OptValue::Int(i32::from(self.ipv6_v6only))),
            _ => Err(WSAENOPROTOOPT),
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_struct_sizes_and_alignments() {
        assert_eq!(size_of::<SockAddrIn>(), 16);
        assert_eq!(align_of::<SockAddrIn>(), 4);
        assert_eq!(size_of::<SockAddrIn6>(), 28);
        assert_eq!(align_of::<SockAddrIn6>(), 4);
        assert_eq!(size_of::<AddrInfoA>(), 48);
        assert_eq!(align_of::<AddrInfoA>(), 8);
        assert_eq!(size_of::<AddrInfoW>(), 48);
        assert_eq!(align_of::<AddrInfoW>(), 8);
        assert_eq!(size_of::<TimeVal>(), 8);
        assert_eq!(align_of::<TimeVal>(), 4);
        assert_eq!(size_of::<WsaPollFd>(), 16);
        assert_eq!(align_of::<WsaPollFd>(), 8);
        assert_eq!(size_of::<WsaBuf>(), 16);
        assert_eq!(align_of::<WsaBuf>(), 8);
        assert_eq!(size_of::<WsaData>(), 408);
        assert_eq!(align_of::<WsaData>(), 8);
        assert_eq!(size_of::<FdSet>(), 520);
        assert_eq!(align_of::<FdSet>(), 8);
        assert_eq!(size_of::<HostEnt>(), 32);
        assert_eq!(align_of::<HostEnt>(), 8);
    }

    #[test]
    fn byte_order_roundtrips() {
        assert_eq!(ntohs(htons(0x1234)), 0x1234);
        assert_eq!(htons(80).to_ne_bytes(), [0x00, 0x50]);
        assert_eq!(ntohl(htonl(0x1234_5678)), 0x1234_5678);
        assert_eq!(htonl(0x7f00_0001).to_ne_bytes(), [127, 0, 0, 1]);
    }

    #[test]
    fn ipv4_parse_format_and_legacy_inet_addr() {
        let cases = [
            ("0.0.0.0", [0, 0, 0, 0]),
            ("127.0.0.1", [127, 0, 0, 1]),
            ("10.0.2.15", [10, 0, 2, 15]),
            ("192.168.1.254", [192, 168, 1, 254]),
            ("255.255.255.255", [255, 255, 255, 255]),
        ];
        for (text, octets) in cases {
            assert_eq!(parse_ipv4(text), Some(octets));
            assert_eq!(format_ipv4(octets), text);
            assert_eq!(inet_pton(AF_INET, text), Ok(Some(ParsedAddr::V4(octets))));
            assert_eq!(inet_ntop(AF_INET, &octets).as_deref(), Ok(text));
            let packed = inet_addr(text);
            assert_eq!(inet_ntoa(packed), text);
        }

        // Strict inet_pton rejects leading zeros, short forms, out-of-range, garbage.
        for bad in [
            "",
            "1.2.3",
            "1.2.3.4.5",
            "256.0.0.1",
            "01.2.3.4",
            "1.2.3.",
            ".1.2.3",
            "1.2.3.-1",
            "1.2.3.a",
            "1.2.3. 4",
        ] {
            assert_eq!(parse_ipv4(bad), None, "should reject {bad:?}");
            assert_eq!(inet_pton(AF_INET, bad), Ok(None));
        }

        // Legacy inet_addr supports 1/2/3-part and hex forms.
        assert_eq!(parse_ipv4_legacy("127.1"), Some([127, 0, 0, 1]));
        assert_eq!(parse_ipv4_legacy("10.0.515"), Some([10, 0, 2, 3]));
        assert_eq!(parse_ipv4_legacy("0x7f000001"), Some([127, 0, 0, 1]));
        assert_eq!(inet_addr("not.an.ip"), INADDR_NONE);
    }

    #[test]
    fn ipv6_parse_format_and_compression_edge_cases() {
        let cases: &[(&str, &str)] = &[
            ("::", "::"),
            ("0:0:0:0:0:0:0:0", "::"),
            ("::1", "::1"),
            ("0:0:0:0:0:0:0:1", "::1"),
            ("fe80::", "fe80::"),
            ("fe80:0:0:0:0:0:0:0", "fe80::"),
            ("2001:0db8:0000:0000:0000:0000:0000:0001", "2001:db8::1"),
            ("2001:db8::1", "2001:db8::1"),
            // Single zero group MUST NOT be compressed (RFC 5952 §4.2.2).
            ("2001:db8:0:1:1:1:1:1", "2001:db8:0:1:1:1:1:1"),
            // Longest run wins (RFC 5952 §4.2.3).
            ("2001:0:0:1:0:0:0:1", "2001:0:0:1::1"),
            // Equal-length tie goes to leftmost run (RFC 5952 §4.2.3).
            ("2001:db8:0:0:1:0:0:1", "2001:db8::1:0:0:1"),
            // Uppercase input normalized to lowercase.
            ("2001:0DB8:85A3::8A2E:0370:7334", "2001:db8:85a3::8a2e:370:7334"),
            // IPv4-mapped IPv6 roundtrip.
            ("::ffff:192.0.2.128", "::ffff:192.0.2.128"),
            ("0:0:0:0:0:ffff:c000:0280", "::ffff:192.0.2.128"),
            // Embedded IPv4 in general IPv6 prefix.
            ("64:ff9b::192.0.2.33", "64:ff9b::c000:221"),
            // Full 8 non-zero groups.
            ("1:2:3:4:5:6:7:8", "1:2:3:4:5:6:7:8"),
        ];

        for &(input, canonical) in cases {
            let parsed = parse_ipv6(input).unwrap_or_else(|| panic!("failed to parse {input}"));
            assert_eq!(format_ipv6(parsed), canonical, "format mismatch for {input}");
            // Canonical form must also round-trip identically.
            let reparsed = parse_ipv6(canonical).expect("canonical must parse");
            assert_eq!(parsed, reparsed);
            assert_eq!(
                inet_pton(AF_INET6, input),
                Ok(Some(ParsedAddr::V6(parsed)))
            );
            assert_eq!(inet_ntop(AF_INET6, &parsed).as_deref(), Ok(canonical));
        }

        // Invalid IPv6 syntax edge cases.
        for bad in [
            "",
            ":",
            ":::",
            ":1",
            "1:",
            "2001::db8::1",
            "2001:::1",
            "1:2:3:4:5:6:7",
            "1:2:3:4:5:6:7:8:9",
            "1:2:3:4:5:6:7:8::",
            "00001::1",
            "2001:db8::1g",
            "::ffff:256.0.0.1",
            "::ffff:01.2.3.4",
            "fe80::1%eth0",
        ] {
            assert_eq!(parse_ipv6(bad), None, "should reject invalid IPv6 {bad:?}");
            assert_eq!(inet_pton(AF_INET6, bad), Ok(None));
        }

        // Unsupported family errors.
        assert_eq!(inet_pton(99, "127.0.0.1"), Err(WSAEAFNOSUPPORT));
        assert_eq!(inet_ntop(99, &[0; 16]), Err(WSAEAFNOSUPPORT));
    }

    #[test]
    fn socket_options_state_transitions() {
        let mut opts = SocketOptions::new();
        assert!(!opts.non_blocking);
        assert!(!opts.tcp_nodelay);
        assert!(!opts.reuse_addr);
        assert_eq!(opts.rcv_buf, DEFAULT_SO_BUF_BYTES);
        assert_eq!(opts.snd_buf, DEFAULT_SO_BUF_BYTES);
        assert_eq!(opts.recv_timeout_ms, 0);
        assert_eq!(opts.send_timeout_ms, 0);
        assert!(!opts.shutdown_recv);
        assert!(!opts.shutdown_send);

        // Set & get boolean and integer options.
        opts.set_option(SOL_SOCKET, SO_REUSEADDR, &1i32.to_le_bytes())
            .unwrap();
        opts.set_option(SOL_SOCKET, SO_KEEPALIVE, &1i32.to_le_bytes())
            .unwrap();
        opts.set_option(SOL_SOCKET, SO_RCVTIMEO, &2500u32.to_le_bytes())
            .unwrap();
        opts.set_option(SOL_SOCKET, SO_SNDTIMEO, &1500u32.to_le_bytes())
            .unwrap();
        opts.set_option(SOL_SOCKET, SO_RCVBUF, &131_072i32.to_le_bytes())
            .unwrap();
        opts.set_option(SOL_SOCKET, SO_SNDBUF, &32_768i32.to_le_bytes())
            .unwrap();
        opts.set_option(IPPROTO_TCP, TCP_NODELAY, &[1u8]).unwrap();

        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_REUSEADDR, SOCK_STREAM, false),
            Ok(OptValue::Int(1))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_KEEPALIVE, SOCK_STREAM, false),
            Ok(OptValue::Int(1))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_RCVTIMEO, SOCK_STREAM, false),
            Ok(OptValue::U32(2500))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_SNDTIMEO, SOCK_STREAM, false),
            Ok(OptValue::U32(1500))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_RCVBUF, SOCK_STREAM, false),
            Ok(OptValue::Int(131_072))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_SNDBUF, SOCK_STREAM, false),
            Ok(OptValue::Int(32_768))
        );
        assert_eq!(
            opts.get_option(IPPROTO_TCP, TCP_NODELAY, SOCK_STREAM, false),
            Ok(OptValue::Int(1))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_TYPE, SOCK_STREAM, false),
            Ok(OptValue::Int(SOCK_STREAM))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_ACCEPTCONN, SOCK_STREAM, true),
            Ok(OptValue::Int(1))
        );

        // SO_EXCLUSIVEADDRUSE (-5) used by NSPR / Firefox server sockets.
        opts.set_option(SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &1i32.to_le_bytes())
            .unwrap();
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_EXCLUSIVEADDRUSE, SOCK_STREAM, false),
            Ok(OptValue::Int(1))
        );
        opts.set_option(SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &0i32.to_le_bytes())
            .unwrap();
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_EXCLUSIVEADDRUSE, SOCK_STREAM, false),
            Ok(OptValue::Int(0))
        );
        assert_eq!(
            opts.set_option(SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &[]),
            Err(WSAEINVAL)
        );

        // SO_ERROR reads and atomically clears pending error.
        opts.set_last_error(WSAECONNREFUSED);
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_ERROR, SOCK_STREAM, false),
            Ok(OptValue::Int(WSAECONNREFUSED))
        );
        assert_eq!(
            opts.get_option(SOL_SOCKET, SO_ERROR, SOCK_STREAM, false),
            Ok(OptValue::Int(0))
        );

        // Read-only options reject setsockopt; short buffers reject with WSAEINVAL.
        assert_eq!(
            opts.set_option(SOL_SOCKET, SO_ERROR, &0i32.to_le_bytes()),
            Err(WSAENOPROTOOPT)
        );
        assert_eq!(
            opts.set_option(SOL_SOCKET, SO_RCVBUF, &[1, 2]),
            Err(WSAEINVAL)
        );

        // Shutdown transitions.
        assert_eq!(opts.apply_shutdown(99), Err(WSAEINVAL));
        assert_eq!(opts.apply_shutdown(SD_RECEIVE), Ok(()));
        assert!(opts.shutdown_recv && !opts.shutdown_send);
        assert_eq!(opts.apply_shutdown(SD_SEND), Ok(()));
        assert!(opts.shutdown_recv && opts.shutdown_send);

        let mut opts2 = SocketOptions::new();
        assert_eq!(opts2.apply_shutdown(SD_BOTH), Ok(()));
        assert!(opts2.shutdown_recv && opts2.shutdown_send);
    }

    #[test]
    fn timeval_and_wsa_version_validation() {
        assert_eq!(TimeVal { tv_sec: 1, tv_usec: 500_000 }.to_micros(), Ok(1_500_000));
        assert_eq!(TimeVal { tv_sec: 0, tv_usec: 0 }.to_micros(), Ok(0));
        assert_eq!(TimeVal { tv_sec: -1, tv_usec: 0 }.to_micros(), Err(WSAEINVAL));
        assert_eq!(TimeVal { tv_sec: 0, tv_usec: 1_000_000 }.to_micros(), Err(WSAEINVAL));

        assert_eq!(negotiate_wsa_version(0x0202), Ok(0x0202));
        assert_eq!(negotiate_wsa_version(0x0101), Ok(0x0101));
        assert_eq!(negotiate_wsa_version(0x0000), Err(WSAVERNOTSUPPORTED));
        assert_eq!(negotiate_wsa_version(0x0303), Ok(0x0202));
    }

    #[test]
    fn sockaddr_in6_ipv4_mapping_and_service_ports() {
        let mapped = SockAddrIn6::new(parse_ipv6("::ffff:10.0.2.2").unwrap(), 443, 0, 0);
        assert_eq!(mapped.port(), 443);
        assert_eq!(mapped.to_mapped_ipv4(), Some([10, 0, 2, 2]));

        let loop6 = SockAddrIn6::new(parse_ipv6("::1").unwrap(), 8080, 0, 0);
        assert_eq!(loop6.to_mapped_ipv4(), Some([127, 0, 0, 1]));

        let any6 = SockAddrIn6::new(parse_ipv6("::").unwrap(), 0, 0, 0);
        assert_eq!(any6.to_mapped_ipv4(), Some([0, 0, 0, 0]));

        let global6 = SockAddrIn6::new(parse_ipv6("2001:db8::1").unwrap(), 80, 0, 0);
        assert_eq!(global6.to_mapped_ipv4(), None);

        assert_eq!(parse_service_port("8080", true), Some(8080));
        assert_eq!(parse_service_port("https", false), Some(443));
        assert_eq!(parse_service_port("https", true), None);
    }
}
