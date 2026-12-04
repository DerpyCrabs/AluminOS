//! Real device transfer gate, before any foreign code or browser execution.
#![forbid(unsafe_code)]
use alloc::boxed::Box;
use aluminos_scheduler::{Scheduler, Task, Exit};
use crate::thread_runtime::{ClockIrq, PageStack, ProbeTls};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use aluminos_acpi::host::Host;
use aluminos_net::{FrameRef, FrameSink, NetworkDevice};
use crate::{acpi_host::BootstrapHost, boot_https, frame_owner::Frames,
    net_device::{FixedNet, NativeNet}};
// Deliberately differs from the former production CPU2 assumption.
pub(crate) const HOME: usize = 3;
struct Work { net: FixedNet, boot: boot_https::Config, seed: u64 }
static WORK: spin::Mutex<Option<Work>> = spin::Mutex::new(None);
static WRONG_HOME: AtomicBool = AtomicBool::new(false);
static NETWORK_ACTIVE: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);
static PASSED: AtomicBool = AtomicBool::new(false);
static PRIMARY: AtomicU64 = AtomicU64::new(0);
static PEERS: AtomicU64 = AtomicU64::new(0);
static PEER_PROGRESS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn progress() -> [u64; 3] {
    [PRIMARY.load(Ordering::Acquire), PEER_PROGRESS[1].load(Ordering::Acquire), PEER_PROGRESS[2].load(Ordering::Acquire)]
}
struct Sink(usize);
impl FrameSink for Sink { fn receive(&mut self, _: FrameRef<'_>) { self.0 += 1; } }
fn denied(net: &mut FixedNet) -> bool {
    let before = net.diagnostic();
    let mut sink = Sink(0);
    net.poll(1, &mut sink) == Err(aluminos_net::Error::Device)
        && net.transmit(FrameRef::new(&[0; 14]).expect("frame length")) == Err(aluminos_net::Error::Device)
        && net.diagnostic() == before && sink.0 == 0
}
pub(crate) fn initialize(net: NativeNet, config: &boot_https::Config) -> Result<(), &'static str> {
    let mut net = net.into_fixed(HOME).map_err(|_| "network transfer")?;
    if !net.probe_revoked() || !denied(&mut net) { return Err("old/wrong-home authority"); }
    let boot = boot_https::Config::parse(&config.unix_seconds(0).map_err(|_| "time")?.to_le_bytes(),
        config.root_der(), config.nonce().as_bytes()).map_err(|_| "retained HTTPS authority")?;
    crate::smp_http_probe::initialize(&boot)?;
    let mut seed = [0; 8];
    crate::arch::entropy::fill(&mut seed).map_err(|_| "entropy")?;
    *WORK.lock() = Some(Work { net, boot, seed: u64::from_le_bytes(seed) });
    Ok(())
}
pub(crate) struct Primary {
    display:Box<dyn aluminos_display::Display>,
    devices: alloc::vec::Vec<crate::input_device::NativeInput>,
    state: crate::input_guest::State,
    announced: bool,
    settled: bool,
    complete: bool,
    batches: u64,
    presents: u64,
}
impl Primary {
    pub(crate) fn new(host: &'static BootstrapHost, devices: alloc::vec::Vec<crate::input_device::NativeInput>,mut display:Box<dyn aluminos_display::Display>)
        -> Result<Self, &'static str> {
        let _mask = crate::virtio_device::Mask::new(host);
        let mut state = crate::input_guest::State::new().map_err(|_| "input scene")?;
        display.present(state.render()).map_err(|_| "input baseline")?;
        Ok(Self { display, devices, state, announced: false, settled: false, complete: false, batches: 0, presents: 0 })
    }
    fn poll(&mut self, host: &'static BootstrapHost) -> bool {
        use aluminos_input::InputSource;
        if !NETWORK_ACTIVE.load(Ordering::Acquire) { return true; }
        if !crate::smp_http_probe::deliver() { return false; }
        if !self.announced {
            crate::smp_foreign::diagnostic(format_args!("AluminOS: INPUT ready keyboard=1 pointer=1"));
            self.announced = true;
        }
        if self.complete { return true; }
        let mut received = 0;
        for device in &mut self.devices {
            let Ok(n) = device.poll(256, &mut self.state) else { return false; };
            received += n;
        }
        if received != 0 {
            self.batches += received as u64;
            let _mask = crate::virtio_device::Mask::new(host);
            if self.display.present(self.state.render()).is_err() { return false; }
            self.presents += 1;
        }
        if !self.settled && self.state.pointer_settled() {
            self.settled = true;
            crate::smp_foreign::diagnostic(format_args!("AluminOS: input pointer settled"));
        }
        if self.state.complete() {
            self.complete = true;
            crate::smp_foreign::diagnostic(format_args!("AluminOS: INPUT result keys=ab pointer=620,335 window=568,320 size=300x220"));
        }
        true
    }
}
pub(crate) fn exercise(cpu: usize, host: &'static BootstrapHost, frames: &'static Frames, mut primary: Option<&mut Primary>, scheduler: &'static Scheduler<'static, ClockIrq<'static>>) -> bool {
    let started = host.now_ns();
    if cpu == 1 {
        let Some(mut work) = WORK.lock().take() else { return false; };
        if !denied(&mut work.net) { return false; }
        *WORK.lock() = Some(work);
        WRONG_HOME.store(true, Ordering::Release);
    }
    if cpu == HOME {
        while !WRONG_HOME.load(Ordering::Acquire) {
            if host.now_ns().saturating_sub(started) > 5_000_000_000 { return false; }
            core::hint::spin_loop();
        }
        let Some(work) = WORK.lock().take() else { return false; };
        let primary_before = PRIMARY.load(Ordering::Acquire);
        let peers_before = PEERS.load(Ordering::Acquire);
        NETWORK_ACTIVE.store(true, Ordering::Release);
        let mut handle = {
            let _mask = crate::virtio_device::Mask::new(host);
            let stack = PageStack::allocate(frames, 256).expect("HTTP task stack");
            let tls = ProbeTls::allocate(frames, HOME).expect("HTTP task TLS");
            scheduler.spawn(Box::new(stack), Box::new(tls), Task::new(move |thread| {
                match crate::smp_http_probe::run(thread, scheduler, host, frames, work.net, &work.boot, work.seed) {
                    Ok(()) => Exit(42),
                    Err(e) => { crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-HTTP FAIL {e}")); Exit(1) }
                }
            })).expect("HTTP task spawn")
        };
        loop {
            if scheduler.run(1).is_err() { return false; }
            match scheduler.try_join(&mut handle) {
                Ok(Some(Exit(42))) => break,
                Ok(None) => {},
                _ => { DONE.store(true, Ordering::Release); return false; }
            }
            if host.now_ns().saturating_sub(started) > 65_000_000_000 { return false; }
        }
        if !FixedNet::probe_drop_denied() || PRIMARY.load(Ordering::Acquire) <= primary_before
            || PEERS.load(Ordering::Acquire) <= peers_before {
            DONE.store(true, Ordering::Release); return false;
        }
        PASSED.store(true, Ordering::Release);
        DONE.store(true, Ordering::Release);
        crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-NETWORK PASS home=3 revoked=cpu0 wrong-home=0,1 https=verified quarantine=sticky dma=retained primary-dispatch={}", PRIMARY.load(Ordering::Acquire) - primary_before));
    }
    while !DONE.load(Ordering::Acquire) {
        if cpu == 0 {
            if !primary.as_mut().is_some_and(|p| p.poll(host)) { return false; }
            if host.dispatch().is_err() { return false; }
            PRIMARY.fetch_add(1, Ordering::Release);
        } else { PEERS.fetch_add(1, Ordering::Release); PEER_PROGRESS[cpu].fetch_add(1, Ordering::Release); }
        if host.now_ns().saturating_sub(started) > 65_000_000_000 { return false; }
        core::hint::spin_loop();
    }
    if cpu == 0 {
        let Some(primary) = primary else { return false; };
        if !primary.complete || primary.batches == 0 || primary.presents == 0 { return false; }
        crate::smp_foreign::diagnostic(format_args!("AluminOS: SMP-NETWORK-PRIMARY PASS input-batches={} presents={} interval=https-pending", primary.batches, primary.presents));
    }
    PASSED.load(Ordering::Acquire)
}
