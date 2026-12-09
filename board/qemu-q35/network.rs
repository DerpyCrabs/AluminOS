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
/// the explicitly authenticated Browser owner below has its own finite450s
/// window. Longer-lived service needs a refreshed platform wall clock.
pub fn elapsed_ns(now_ns:u64)->Option<u64> {
    (now_ns<=300_000_000_000).then_some(now_ns)
}

pub fn wall_time(stamp: u64, now_ns: u64) -> Option<(u64, u32)> {
    let elapsed = elapsed_ns(now_ns)?;
    Some((stamp.checked_add(elapsed / 1_000_000_000)?, (elapsed % 1_000_000_000) as u32))
}

pub type FreshSource = crate::arch::wall_clock::Source<crate::frame_owner::Pages<'static>,crate::arch::wall_clock::Hardware>;

static RTC: spin::Once<(u64, u64)> = spin::Once::new();
pub(crate) fn rtc_resource(fadt: &[u8]) -> Option<crate::acpi_resources::Resource> {
    // FADT IA-PC boot flags bit 5 declares the CMOS RTC absent.
    aluminos_acpi::parse_psci(fadt).ok()?;
    if fadt[109] & 0x20 != 0 { return None; }
    Some(crate::acpi_resources::Resource { start: 0x70, bytes: 2, space: crate::acpi_resources::Space::Port })
}
pub(crate) fn ps2_resources() -> [Option<crate::acpi_resources::Resource>; 2] {
    [
        Some(crate::acpi_resources::Resource { start: 0x60, bytes: 1, space: crate::acpi_resources::Space::Port }),
        Some(crate::acpi_resources::Resource { start: 0x64, bytes: 1, space: crate::acpi_resources::Space::Port }),
    ]
}
pub(crate) fn ec_resources() -> [Option<crate::acpi_resources::Resource>; 2] {
    [
        Some(crate::acpi_resources::Resource { start: 0x62, bytes: 1, space: crate::acpi_resources::Space::Port }),
        Some(crate::acpi_resources::Resource { start: 0x66, bytes: 1, space: crate::acpi_resources::Space::Port }),
    ]
}

pub(crate) fn capture_rtc(host: &crate::acpi_host::BootstrapHost, fadt: &[u8]) {
    use aluminos_acpi::host::{Host, Width};
    if rtc_resource(fadt).is_none() { return; }
    let Ok(range) = host.io_map(0x70, 2) else { return; };
    let century = (0x0e..0x80).contains(&fadt[108]).then_some(fadt[108]);
    let sample = crate::arch::wall_clock::cmos_seconds(century, |reg| {
        host.io_write(&range, 0, Width::U8, u32::from(reg)).ok()?;
        host.io_read(&range, 1, Width::U8).ok().map(|value| value as u8)
    });
    host.io_unmap(range);
    if let Some(seconds) = sample { RTC.call_once(|| (seconds, host.now_ns())); }
}

pub enum SystemClock {
    Kvm(KvmClock),
    Firmware { seconds:u64, origin:u64 },
}

pub struct KvmClock {
    sources:crate::arch::wall_clock::Sources<crate::frame_owner::Pages<'static>,crate::arch::wall_clock::Hardware,64>,
    anchor:crate::arch::wall_clock::Anchor,
    host:&'static crate::acpi_host::BootstrapHost,
    frames:&'static crate::frame_owner::Frames,
}

fn fresh_source(frames:&'static crate::frame_owner::Frames)->Result<FreshSource,crate::arch::wall_clock::Error>{
    let hardware=crate::arch::wall_clock::Hardware::discover()?;
    let pages=frames.allocate(1,1).map_err(|_|crate::arch::wall_clock::Error::InvalidMemory)?;
    crate::arch::wall_clock::Source::new(pages,hardware)
}
// SAFETY: authentic Pages owns contiguous zeroed Normal RW/NX RAM and its
// permanent HHDM view. Consumed into Source; no slice/other DMA owner escapes.

unsafe impl crate::arch::wall_clock::Ram for crate::frame_owner::Pages<'static> {
    fn address(&self)->*mut u8 {core::ptr::with_exposed_provenance_mut(self.address())}
    fn gpa(&self)->u64 {self.range().start().get()}
    fn bytes(&self)->usize {(self.range().end().get()-self.range().start().get())as usize}
}
impl SystemClock {

    pub fn start(stamp:u64,host:&'static crate::acpi_host::BootstrapHost,frames:&'static crate::frame_owner::Frames)->Option<Self> {
        use aluminos_acpi::host::Host;
        if matches!(crate::arch::wall_clock::Hardware::discover(),Err(crate::arch::wall_clock::Error::Unsupported)) {
            let (seconds, origin) = RTC.get().copied().unwrap_or_else(|| (stamp, host.now_ns()));
            return Some(Self::Firmware { seconds, origin });
        }
        let sources=crate::arch::wall_clock::Sources::new();
        let cpu=crate::arch::runtime::current_cpu_index()?;
        let anchor = match sources.sample(cpu, || fresh_source(frames))
            .and_then(|initial| crate::arch::wall_clock::Anchor::new(stamp, initial)) {
            Ok(anchor) => anchor,
            Err(_) => {
                let (seconds, origin) = RTC.get().copied()?;
                return Some(Self::Firmware { seconds, origin });
            }
        };
        Some(Self::Kvm(KvmClock{sources,anchor,host,frames}))
    }

    pub fn read_observed(&self, now_ns:u64, report:impl FnOnce(core::fmt::Arguments<'_>))->Option<(u64,u32)> {
        static CADENCE:crate::arch::wall_clock::Cadence=crate::arch::wall_clock::Cadence::new();
        if matches!(self, Self::Firmware { .. }) { return self.read(now_ns); }
        let Some((sample,origin)) = self.fresh_sample() else { return crate::native_http::fallback_time(now_ns, RTC.get().copied()); };
        let reason=CADENCE.due(sample.paired_ns.checked_sub(origin)?);
        if reason!=0 {
            report(format_args!("AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns={} paired-ns={} received-ns={} origin-ns={} reason={}",sample.unix_ns,sample.paired_ns,sample.received_ns,origin,reason));
        }
        Some((sample.unix_ns/1_000_000_000,(sample.unix_ns%1_000_000_000) as u32))
    }
    pub fn fresh_sample(&self)->Option<(crate::arch::wall_clock::Sample,u64)> {
        use aluminos_acpi::host::Host;
        let Self::Kvm(fresh)=self else{return None};
        // Initialization allocates only once on each CPU under the native
        // allocator mask; later calls reuse that CPU's exclusive pairing page.
        let saved=fresh.host.disable_interrupts();
        let result=(||{
            let cpu=crate::arch::runtime::current_cpu_index()?;
            let sample=fresh.sources.sample(cpu,||fresh_source(fresh.frames)).ok()?;
            fresh.anchor.read(sample).ok()?;
            Some((sample,fresh.anchor.origin_ns()))
        })();
        fresh.host.restore_interrupts(saved);
        result
    }
    pub fn read(&self,now_ns:u64)->Option<(u64,u32)> {
        match self {
            Self::Firmware { seconds, origin } => crate::native_http::fallback_time(now_ns, Some((*seconds, *origin))),
            Self::Kvm(_) => self.fresh_sample()
                .map(|(sample, _)| (sample.unix_ns / 1_000_000_000, (sample.unix_ns % 1_000_000_000) as u32))
                .or_else(|| crate::native_http::fallback_time(now_ns, RTC.get().copied())),
        }
    }
}
