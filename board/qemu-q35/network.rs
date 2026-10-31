//! Finite v3 host-HTTPS fixture configuration, not arbitrary hardware policy.
//! ADR0053 qualifies RESET-relative TSC and the exact OVMF/Limine no-write path.
//! Host timestamp plus this interval is a coarse boot wall-clock estimate; it
//! does not claim one-second accuracy or survive host realtime jumps/VM pauses.
pub fn route(random_seed:u64)->aluminos_network::Config {
    aluminos_network::Config {address:[10,0,2,15],prefix_len:24,
        gateway:Some([10,0,2,2]),random_seed,connect_timeout_ms:30_000}
}
pub fn endpoint()->aluminos_network::Endpoint {
    aluminos_network::Endpoint {address:[10,0,2,2],port:if cfg!(feature="test-browser-desktop-media"){18444}else if cfg!(feature="test-browser-audio"){18443}else{8443}}
}
/// The closed v3 runner permits no reset, pause, migration, deterministic seed,
/// replay or external TSC changes. Keep the finite fixture inside five minutes;
/// the explicitly authenticated Browser owner below has its own finite450s
/// window. Longer-lived service needs a refreshed platform wall clock.
pub fn elapsed_ns(now_ns:u64)->Option<u64> {
    (now_ns<=300_000_000_000).then_some(now_ns)
}

pub fn wall_time(stamp: u64, now_ns: u64) -> Option<(u64, u32)> {
    let elapsed = elapsed_ns(now_ns)?;
    Some((stamp.checked_add(elapsed / 1_000_000_000)?, (elapsed % 1_000_000_000) as u32))
}

// Matches xtask::network's authenticated stamp-to-finish budgets. Browser
// admission is a separate finite450s profile, never an unbounded wall clock.
const OWNER_BUDGET_NS: u64 = if cfg!(feature="test-browser") {450_000_000_000} else {300_000_000_000};
fn owner_wall_time(stamp:u64,now_ns:u64)->Option<(u64,u32)> {
    if now_ns>OWNER_BUDGET_NS && !cfg!(feature="test-browser-local-desktop") {return None;}
    Some((stamp.checked_add(now_ns/1_000_000_000)?,(now_ns%1_000_000_000)as u32))
}
/// Owned wrapper retaining the qualified reset-relative x86 clock policy.
/// Browser uses the same450s bound independently checked by its host harness;
/// legacy network/CXX and wall_time() continue to enforce300s.
pub struct Clock { stamp: u64 }
impl Clock {
    pub fn new(stamp: u64, now_ns: u64) -> Option<Self> {
        // Retain fresh-launch admission even for the persistent local desktop.
        // Only later reads drop the finite diagnostic workload horizon.
        if now_ns>OWNER_BUDGET_NS {return None;}
        owner_wall_time(stamp, now_ns)?;
        Some(Self { stamp })
    }
    pub fn read(&self, now_ns: u64) -> Option<(u64, u32)> {
        owner_wall_time(self.stamp, now_ns)
    }
}
