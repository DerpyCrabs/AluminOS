//! Closed virt/KVM network route and real hypervisor wall clock.
pub fn route(random_seed: u64) -> aluminos_network::Config {
    aluminos_network::Config { address: [10,0,2,15], prefix_len: 24,
        gateway: Some([10,0,2,2]), random_seed, connect_timeout_ms: 30_000 }
}
pub fn endpoint() -> aluminos_network::Endpoint {
    aluminos_network::Endpoint { address: [10,0,2,2], port: 8443 }
}
/// The authenticated prelaunch timestamp bounds stale/mismatched clock inputs.
/// Actual time comes from KVM PTP, never the ARM counter's unspecified epoch.
pub fn wall_time(stamp: u64, _now_ns: u64) -> Option<(u64, u32)> {
    let ns = crate::arch::wall_clock::unix_nanos().ok()?;
    let seconds = ns / 1_000_000_000;
    (seconds.checked_sub(stamp)? <= 300)
        .then_some((seconds, (ns % 1_000_000_000) as u32))
}

/// Owned initial PTP/monotonic pairing. The anchor bounds drift, never supplies
/// returned wall time; every read requires a successful fresh hypervisor sample.
pub struct Clock {
    initial_ns: u64,
    initial_now_ns: u64,
}
impl Clock {
    pub fn new(stamp: u64, now_ns: u64) -> Option<Self> {
        let initial_ns = crate::arch::wall_clock::unix_nanos().ok()?;
        ((initial_ns / 1_000_000_000).checked_sub(stamp)? <= 300)
            .then_some(Self { initial_ns, initial_now_ns: now_ns })
    }
    pub fn read(&self, now_ns: u64) -> Option<(u64, u32)> {
        let elapsed = now_ns.checked_sub(self.initial_now_ns)?;
        let expected = self.initial_ns.checked_add(elapsed)?;
        let fresh = crate::arch::wall_clock::unix_nanos().ok()?;
        (fresh.abs_diff(expected) <= 300_000_000_000)
            .then_some((fresh / 1_000_000_000, (fresh % 1_000_000_000) as u32))
    }
}

pub type SystemClock = Clock;
impl SystemClock {
    pub fn start(stamp:u64,host:&'static crate::acpi_host::BootstrapHost,_frames:&'static crate::frame_owner::Frames)->Option<Self> {
        use aluminos_acpi::host::Host;
        Self::new(stamp,host.now_ns())
    }
    pub fn read_observed(&self,now_ns:u64,_report:impl FnOnce(core::fmt::Arguments<'_>))->Option<(u64,u32)> {
        self.read(now_ns)
    }
}
