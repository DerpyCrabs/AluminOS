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
pub struct Clock {
    stamp: u64,
}
#[cfg(feature="native-x86-kvm-wall-clock")]
pub type FreshSource = crate::arch::wall_clock::Source<crate::frame_owner::Pages<'static>,crate::arch::wall_clock::Hardware>;
#[cfg(feature="native-x86-kvm-wall-clock")]
pub enum FreshClock {
    Kvm(KvmClock),
    Firmware { seconds:u64, origin:u64 },
}
#[cfg(feature="native-x86-kvm-wall-clock")]
pub struct KvmClock {
    sources:crate::arch::wall_clock::Sources<crate::frame_owner::Pages<'static>,crate::arch::wall_clock::Hardware,64>,
    anchor:crate::arch::wall_clock::Anchor,
    host:&'static crate::acpi_host::BootstrapHost,
    frames:&'static crate::frame_owner::Frames,
}
#[cfg(feature="native-x86-kvm-wall-clock")]
fn fresh_source(frames:&'static crate::frame_owner::Frames)->Result<FreshSource,crate::arch::wall_clock::Error>{
    let hardware=crate::arch::wall_clock::Hardware::discover()?;
    let pages=frames.allocate(1,1).map_err(|_|crate::arch::wall_clock::Error::InvalidMemory)?;
    crate::arch::wall_clock::Source::new(pages,hardware)
}
// SAFETY: authentic Pages owns contiguous zeroed Normal RW/NX RAM and its
// permanent HHDM view. Consumed into Source; no slice/other DMA owner escapes.
#[cfg(feature="native-x86-kvm-wall-clock")]
unsafe impl crate::arch::wall_clock::Ram for crate::frame_owner::Pages<'static> {
    fn address(&self)->*mut u8 {core::ptr::with_exposed_provenance_mut(self.address())}
    fn gpa(&self)->u64 {self.range().start().get()}
    fn bytes(&self)->usize {(self.range().end().get()-self.range().start().get())as usize}
}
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

#[cfg(feature="native-x86-kvm-wall-clock")]
impl FreshClock {
    #[cfg(feature="native-x86-kvm-wall-clock")]
    pub fn with_kvm(stamp:u64,host:&'static crate::acpi_host::BootstrapHost,frames:&'static crate::frame_owner::Frames)->Option<Self> {
        use aluminos_acpi::host::Host;
        if matches!(crate::arch::wall_clock::Hardware::discover(),Err(crate::arch::wall_clock::Error::Unsupported)) {
            return Some(Self::Firmware{seconds:stamp,origin:host.now_ns()});
        }
        let sources=crate::arch::wall_clock::Sources::new();
        let cpu=crate::arch::runtime::current_cpu_index()?;
        let initial=sources.sample(cpu,||fresh_source(frames)).ok()?;
        let anchor=crate::arch::wall_clock::Anchor::new(stamp,initial).ok()?;
        Some(Self::Kvm(KvmClock{sources,anchor,host,frames}))
    }
    #[cfg(feature="native-x86-kvm-wall-clock")]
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
        if let Self::Firmware{seconds,origin}=self {
            let elapsed=now_ns.checked_sub(*origin)?;
            return Some((seconds.checked_add(elapsed/1_000_000_000)?,(elapsed%1_000_000_000) as u32))
        }
        let (sample,_)=self.fresh_sample()?;
        Some((sample.unix_ns/1_000_000_000,(sample.unix_ns%1_000_000_000)as u32))
    }
}
