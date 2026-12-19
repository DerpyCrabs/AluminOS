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

use crate::derpl_ffi::winsock_net::*;
use core::sync::atomic::{AtomicBool, Ordering};

impl From<Adapter> for WwsAdapter {
    fn from(a: Adapter) -> Self {
        Self {
            ip: u32::from_be_bytes(a.ip),
            prefix: u32::from(a.prefix),
            gateway: a.gateway.map_or(0, u32::from_be_bytes),
            dns: a.dns.map_or(0, u32::from_be_bytes),
            present: true,
            has_gateway: a.gateway.is_some(),
            has_dns: a.dns.is_some(),
        }
    }
}

impl Adapter {
    pub fn current() -> Option<Self> {
        let a = wws_adapter();
        a.present.then(|| Self {
            ip: a.ip.to_be_bytes(),
            prefix: a.prefix as u8,
            gateway: a.has_gateway.then(|| a.gateway.to_be_bytes()),
            dns: a.has_dns.then(|| a.dns.to_be_bytes()),
        })
    }
}

// Standalone callers pass their snapshot by value. Once a network owner
// publishes a configuration, only that owner may change it.
static OWNER: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
struct Snapshot;
impl Snapshot {
    fn lock() -> Self {
        while BUSY
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        Self
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

pub fn publish(config: Option<Adapter>) -> WwsResult {
    let _guard = Snapshot::lock();
    OWNER.store(true, Ordering::Relaxed);
    wws_configure(config.map(Into::into).unwrap_or_default(), true)
}

fn snapshot<R>(config: Option<Adapter>, f: impl FnOnce() -> R) -> R {
    let _guard = Snapshot::lock();
    if OWNER.load(Ordering::Relaxed) {
        return f();
    }
    let previous = wws_adapter();
    wws_configure(config.map(Into::into).unwrap_or_default(), false);
    let output = f();
    wws_configure(previous, false);
    output
}

pub fn required(config: Option<Adapter>) -> usize {
    snapshot(config, || {
        wws_get_adapters_addresses(0, 0, 0, 0, &mut []).value as usize
    })
}

pub fn encode(config: Option<Adapter>, base: u64, flags: u32) -> Option<Vec<u8>> {
    snapshot(config, || {
        if Adapter::current().is_some() != config.is_some() {
            return None;
        }
        let mut bytes = vec![0; wws_get_adapters_addresses(0, flags, 0, 0, &mut []).value as usize];
        let r = wws_get_adapters_addresses(0, flags, 0, base, &mut bytes);
        (r.error == 0).then_some(bytes)
    })
}

pub fn adapter_info(adapter: Adapter) -> [u8; 704] {
    snapshot(Some(adapter), || {
        let mut b = [0; 704];
        wws_get_adapters_info(&mut b);
        b
    })
}

pub fn network_params(config: Option<Adapter>, base: u64) -> Option<[u8; 600]> {
    snapshot(config, || {
        let mut b = [0; 600];
        (wws_get_network_params(base, &mut b).error == 0).then_some(b)
    })
}

pub fn lookup_result(
    base: u64,
    name: &str,
    ips: &[[u8; 4]],
    nla: bool,
    flags: u32,
) -> Option<Vec<u8>> {
    let ips: Vec<_> = ips.iter().copied().map(u32::from_be_bytes).collect();
    let encode = |b: &mut [u8]| wws_lookup_result(name.as_bytes(), &ips, nla, flags, base, b);
    let mut b = vec![0; encode(&mut []).value as usize];
    (encode(&mut b).error == 0).then_some(b)
}

#[cfg(test)]
const STRIDE: usize = 768;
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
