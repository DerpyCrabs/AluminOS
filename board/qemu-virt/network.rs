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
    if !HVC.load(core::sync::atomic::Ordering::Acquire) {
        let &(seconds, origin) = RTC.get()?;
        let elapsed = _now_ns.checked_sub(origin)?;
        return Some((seconds.checked_add(elapsed / 1_000_000_000)?, (elapsed % 1_000_000_000) as u32));
    }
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

static RTC: spin::Once<(u64, u64)> = spin::Once::new();
static HVC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
const PL031_BASE: u64 = 0x0901_0000;
pub(crate) fn rtc_resource(fadt: &[u8]) -> Option<crate::acpi_resources::Resource> {
    aluminos_acpi::parse_psci(fadt).ok()?;
    // The QEMU virt board fixes the RTC page alongside its PL011.
    Some(crate::acpi_resources::Resource { start: PL031_BASE, bytes: 4096, space: crate::acpi_resources::Space::Memory })
}
pub(crate) fn ps2_resources() -> [Option<crate::acpi_resources::Resource>; 2] {
    [None, None]
}
pub(crate) fn ec_resources() -> [Option<crate::acpi_resources::Resource>; 2] {
    [None, None]
}

pub(crate) fn capture_rtc(host: &crate::acpi_host::BootstrapHost, fadt: &[u8]) {
    use aluminos_acpi::host::Host;
    HVC.store(aluminos_acpi::parse_psci(fadt).is_ok_and(|p| p.compliant && p.use_hvc),
        core::sync::atomic::Ordering::Release);
    let sample = host.read_board_rtc(PL031_BASE);
    if let Some(seconds) = sample { RTC.call_once(|| (seconds, host.now_ns())); }
}

pub enum SystemClock { Ptp(Clock), Rtc { seconds: u64, origin: u64 }, Boot { seconds: u64, origin: u64 } }
impl SystemClock {
    pub fn start(stamp:u64,host:&'static crate::acpi_host::BootstrapHost,_frames:&'static crate::frame_owner::Frames)->Option<Self> {
        use aluminos_acpi::host::Host;
        if HVC.load(core::sync::atomic::Ordering::Acquire) {
            if let Some(clock) = Clock::new(stamp,host.now_ns()) { return Some(Self::Ptp(clock)); }
        }
        Some(match RTC.get().copied() {
            Some((seconds, origin)) => Self::Rtc { seconds, origin },
            None => Self::Boot { seconds: stamp, origin: host.now_ns() },
        })
    }
    pub fn read(&self, now_ns: u64) -> Option<(u64, u32)> {
        match self {
            Self::Ptp(clock) => clock.read(now_ns).or_else(|| crate::native_http::fallback_time(now_ns, RTC.get().copied())),
            Self::Rtc { seconds, origin } | Self::Boot { seconds, origin } =>
                crate::native_http::fallback_time(now_ns, Some((*seconds, *origin))),
        }
    }
    pub fn read_observed(&self,now_ns:u64,_report:impl FnOnce(core::fmt::Arguments<'_>))->Option<(u64,u32)> {
        self.read(now_ns)
    }
}
