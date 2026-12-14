//! Win64 IP_ADAPTER_ADDRESSES_LH. All linked records and strings live in
//! the caller's buffer. Windows reports IP addresses in network byte order.
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Adapter {
    pub ip: [u8; 4],
    pub prefix: u8,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
}

impl Adapter {
    pub fn netmask(self) -> [u8; 4] {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix.min(32)))
            .unwrap_or(0)
            .to_be_bytes()
    }

    pub fn broadcast(self) -> [u8; 4] {
        (u32::from_be_bytes(self.ip) | !u32::from_be_bytes(self.netmask())).to_be_bytes()
    }
}

const LOOPBACK: Adapter = Adapter {
    ip: [127, 0, 0, 1],
    prefix: 8,
    gateway: None,
    dns: None,
};

const HEADER: usize = 448;
const UNICAST: usize = HEADER;
const PREFIX: usize = UNICAST + 64 + 16;
const DNS: usize = PREFIX + 40 + 16;
const GATEWAY: usize = DNS + 32 + 16;
const NAME: usize = GATEWAY + 32 + 16;
const DESCRIPTION: usize = NAME + 16;
const EMPTY: usize = DESCRIPTION + 64;
const STRIDE: usize = EMPTY + 8;

fn word(b: &mut [u8], offset: usize, n: u32) {
    b[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
}

fn pointer(b: &mut [u8], offset: usize, n: u64) {
    b[offset..offset + 8].copy_from_slice(&n.to_le_bytes());
}

fn address(b: &mut [u8], base: u64, field: usize, at: usize, size: usize, ip: [u8; 4]) {
    pointer(b, field, base + at as u64);
    word(b, at, size as u32);
    pointer(b, at + 16, base + (at + size) as u64);
    word(b, at + 24, 16);
    word(b, at + size, 2);
    b[at + size + 4..at + size + 8].copy_from_slice(&ip);
}

pub fn required(config: Option<Adapter>) -> usize {
    if config.is_some() { 2 * STRIDE } else { STRIDE }
}

pub fn encode(config: Option<Adapter>, base: u64, flags: u32) -> Option<Vec<u8>> {
    let len = required(config);
    base.checked_add(len as u64)?;
    let mut bytes = vec![0; len];
    for (i, adapter) in config.into_iter().chain([LOOPBACK]).enumerate() {
        let start = i * STRIDE;
        let here = base + start as u64;
        let b = &mut bytes[start..start + STRIDE];
        let local = adapter.ip == LOOPBACK.ip;
        let (index, kind, name, description) = if local {
            (1, 24, "lo", "Loopback")
        } else {
            (2, 6, "eth0", "AluminOS Ethernet")
        };
        word(b, 0, HEADER as u32);
        word(b, 4, index);
        if !local {
            pointer(b, 8, here + STRIDE as u64);
        }
        b[NAME..NAME + name.len()].copy_from_slice(name.as_bytes());
        pointer(b, 16, here + NAME as u64);
        if flags & 1 == 0 {
            address(b, here, 24, UNICAST, 64, adapter.ip);
            word(b, UNICAST + 40, 4); // IpDadStatePreferred
            b[UNICAST + 44..UNICAST + 56].fill(0xff);
            b[UNICAST + 56] = adapter.prefix;
        }
        if flags & 8 == 0
            && let Some(server) = adapter.dns
        {
            address(b, here, 48, DNS, 32, server);
        }
        pointer(b, 56, here + EMPTY as u64);
        for (i, unit) in description.encode_utf16().enumerate() {
            let at = DESCRIPTION + 2 * i;
            b[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
        pointer(b, 64, here + DESCRIPTION as u64);
        if flags & 32 == 0 {
            pointer(b, 72, here + DESCRIPTION as u64);
        }
        word(b, 92, 0x80); // IP_ADAPTER_IPV4_ENABLED
        word(b, 96, if local { 65536 } else { 1500 });
        word(b, 100, kind);
        word(b, 104, 1); // IfOperStatusUp
        if flags & 16 != 0 {
            let mask = u32::MAX
                .checked_shl(32u32.checked_sub(adapter.prefix.into())?)
                .unwrap_or(0);
            let network = (u32::from_be_bytes(adapter.ip) & mask).to_be_bytes();
            address(b, here, 176, PREFIX, 40, network);
            word(b, PREFIX + 32, adapter.prefix.into());
        }
        if flags & 128 != 0
            && let Some(gateway) = adapter.gateway
        {
            address(b, here, 208, GATEWAY, 32, gateway);
        }
        pointer(b, 224, (u64::from(kind) << 48) | (u64::from(index) << 24));
        word(b, 268, 1); // NET_IF_CONNECTION_DEDICATED
    }
    Some(bytes)
}

#[test]
fn adapter_links_follow_the_callers_buffer_and_requested_fields() {
    let config = Some(Adapter {
        ip: [10, 2, 3, 4],
        prefix: 23,
        dns: Some([10, 2, 2, 3]),
        gateway: Some([10, 2, 2, 1]),
    });
    let base = 0x1_0000_1000;
    let bytes = encode(config, base, 16 | 128).unwrap();
    let ptr = |off| u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert_eq!(ptr(8), base + STRIDE as u64);
    assert_eq!(ptr(STRIDE + 8), 0);
    for (field, ip) in [
        (24, [10, 2, 3, 4]),
        (48, [10, 2, 2, 3]),
        (176, [10, 2, 2, 0]),
        (208, [10, 2, 2, 1]),
        (STRIDE + 24, [127, 0, 0, 1]),
    ] {
        let record = (ptr(field) - base) as usize;
        let addr = (ptr(record + 16) - base) as usize;
        assert_eq!(bytes[addr], 2);
        assert_eq!(bytes[addr + 4..addr + 8], ip);
    }
    let skip = encode(config, base, 1 | 8 | 32).unwrap();
    for field in [24, 48, 72, 176, 208] {
        assert_eq!(skip[field..field + 8], [0; 8]);
    }
    assert_eq!(encode(None, base, 0).unwrap().len(), STRIDE);
    assert!(encode(None, u64::MAX, 0).is_none());
}

fn ip_text(bytes: &mut [u8], offset: usize, ip: [u8; 4]) {
    let text = super::format_ipv4(ip);
    bytes[offset..offset + text.len()].copy_from_slice(text.as_bytes());
}

/// IP_ADAPTER_INFO on x64, with 48-byte IP_ADDR_STRING records.
pub fn adapter_info(adapter: Adapter) -> [u8; 704] {
    let mut b = [0; 704];
    b[12..16].copy_from_slice(b"eth0");
    b[272..289].copy_from_slice(b"AluminOS Ethernet");
    word(&mut b, 416, 2);
    word(&mut b, 420, 6);
    ip_text(&mut b, 448, adapter.ip);
    ip_text(&mut b, 464, adapter.netmask());
    ip_text(&mut b, 496, adapter.gateway.unwrap_or_default());
    b
}

/// FIXED_INFO_W2KSP1. CurrentDnsServer points into the caller's copy.
pub fn network_params(config: Option<Adapter>, base: u64) -> Option<[u8; 600]> {
    base.checked_add(600)?;
    let mut b = [0; 600];
    b[..8].copy_from_slice(b"AluminOS");
    word(&mut b, 320, 1); // BROADCAST_NODETYPE
    if let Some(server) = config.and_then(|a| a.dns) {
        pointer(&mut b, 264, base + 272);
        ip_text(&mut b, 280, server);
        word(&mut b, 592, 1);
    }
    Some(b)
}

/// WSAQUERYSETW with inline CSADDR_INFO and SOCKADDR_IN arrays.
/// The NLA provider describes a local interface, DNS returns remote endpoints.
pub fn lookup_result(
    base: u64,
    name: &str,
    ips: &[[u8; 4]],
    nla: bool,
    flags: u32,
) -> Option<Vec<u8>> {
    let mut b = vec![0; 120];
    word(&mut b, 0, 120);
    word(&mut b, 40, if nla { 15 } else { 12 });
    if flags & 0x100 != 0 && !ips.is_empty() {
        let start = 120 + ips.len() * 40;
        b.resize(start + ips.len() * 16, 0);
        word(&mut b, 88, ips.len() as u32);
        pointer(&mut b, 96, base.checked_add(120)?);
        for (i, ip) in ips.iter().enumerate() {
            let at = start + i * 16;
            let field = 120 + i * 40 + if nla { 0 } else { 16 };
            pointer(&mut b, field, base.checked_add(at as u64)?);
            word(&mut b, field + 8, 16);
            word(&mut b, at, 2);
            b[at + 4..at + 8].copy_from_slice(ip);
        }
    }
    if nla && flags & 0x200 != 0 {
        let blob = b.len();
        b.resize(blob + 16 + 25, 0);
        pointer(&mut b, 112, base.checked_add(blob as u64)?);
        word(&mut b, blob, 25);
        pointer(&mut b, blob + 8, base.checked_add(blob as u64 + 16)?);
        word(&mut b, blob + 16, 1); // NLA_INTERFACE
        word(&mut b, blob + 20, 25);
        word(&mut b, blob + 28, 6); // IF_TYPE_ETHERNET_CSMACD
        b[blob + 36..blob + 40].copy_from_slice(b"eth0");
        b.push(0); // WCHAR alignment
    }
    if flags & 16 != 0 {
        let offset = b.len() as u64;
        pointer(&mut b, 8, base.checked_add(offset)?);
        for unit in name.encode_utf16().chain([0]) {
            b.extend_from_slice(&unit.to_le_bytes());
        }
    }
    base.checked_add(b.len() as u64)?;
    Some(b)
}

#[test]
fn legacy_adapter_and_dns_use_the_same_snapshot() {
    let a = Adapter {
        ip: [10, 4, 5, 6],
        prefix: 21,
        gateway: Some([10, 4, 0, 1]),
        dns: Some([10, 4, 0, 2]),
    };
    assert_eq!(a.broadcast(), [10, 4, 7, 255]);
    assert_eq!(Adapter { prefix: 0, ..a }.netmask(), [0; 4]);
    assert_eq!(Adapter { prefix: 32, ..a }.broadcast(), a.ip);
    let b = adapter_info(a);
    assert_eq!(&b[448..457], b"10.4.5.6\0");
    assert_eq!(&b[464..478], b"255.255.248.0\0");
    assert_eq!(&b[496..505], b"10.4.0.1\0");
    let base = 0x1_0000_0000;
    let dns = network_params(Some(a), base).unwrap();
    assert_eq!(&dns[264..272], &(base + 272).to_le_bytes());
    assert_eq!(&dns[280..289], b"10.4.0.2\0");
    assert_eq!(dns[592], 1);
    let offline = network_params(None, base).unwrap();
    assert_eq!(&offline[264..272], &[0; 8]);
    assert_eq!(offline[592], 0);
}

#[test]
fn lookup_pointers_and_address_direction_match_provider() {
    let base = 0x1_0000_0000;
    let ips = [[10, 0, 0, 2], [10, 0, 0, 3]];
    let dns = lookup_result(base, "host", &ips, false, 0x110).unwrap();
    assert_eq!(dns[88], 2);
    assert_eq!(&dns[136..144], &(base + 200).to_le_bytes());
    assert_eq!(&dns[220..224], &ips[1]);
    let nla = lookup_result(base, "eth0", &ips[..1], true, 0x310).unwrap();
    assert_eq!(&nla[120..128], &(base + 160).to_le_bytes());
    assert_eq!(&nla[112..120], &(base + 176).to_le_bytes());
    assert_eq!(&nla[212..217], b"eth0\0");
    assert_eq!(&nla[218..], b"e\0t\0h\00\0\0\0");
    assert!(lookup_result(u64::MAX, "", &ips, false, 256).is_none());
}
