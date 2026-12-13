//! Win64 IP_ADAPTER_ADDRESSES_LH. All linked records and strings live in
//! the caller's buffer. Windows reports IP addresses in network byte order.
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy)]
pub struct Adapter {
    pub ip: [u8; 4],
    pub prefix: u8,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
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
