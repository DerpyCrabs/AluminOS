//! Finite v3 host-HTTPS fixture configuration, not arbitrary hardware policy.
//! ADR0053 qualifies RESET-relative TSC and the exact OVMF/Limine no-write path.
//! Host timestamp plus this interval is a coarse boot wall-clock estimate; it
//! does not claim one-second accuracy or survive host realtime jumps/VM pauses.
pub fn route(random_seed:u64)->aluminos_network::Config {
    aluminos_network::Config {address:[10,0,2,15],prefix_len:24,
        gateway:Some([10,0,2,2]),random_seed,connect_timeout_ms:30_000}
}
pub fn endpoint()->aluminos_network::Endpoint {
    aluminos_network::Endpoint {address:[10,0,2,2],port:8443}
}
/// The closed v3 runner permits no reset, pause, migration, deterministic seed,
/// replay or external TSC changes. Keep the finite fixture inside five minutes;
/// longer-lived browser service needs a refreshed platform wall clock.
pub fn elapsed_ns(now_ns:u64)->Option<u64> {
    (now_ns<=300_000_000_000).then_some(now_ns)
}

pub fn wall_time(stamp: u64, now_ns: u64) -> Option<(u64, u32)> {
    let elapsed = elapsed_ns(now_ns)?;
    Some((stamp.checked_add(elapsed / 1_000_000_000)?, (elapsed % 1_000_000_000) as u32))
}

/// Owned wrapper retaining the existing qualified finite x86 clock policy.
pub struct Clock { stamp: u64 }
impl Clock {
    pub fn new(stamp: u64, now_ns: u64) -> Option<Self> {
        wall_time(stamp, now_ns)?;
        Some(Self { stamp })
    }
    pub fn read(&self, now_ns: u64) -> Option<(u64, u32)> {
        wall_time(self.stamp, now_ns)
    }
}
