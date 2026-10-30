//! Focused real-Host retirement protocol over the discovered immutable CPU set.
//! Only this module publishes probe addresses; no numeric-address API escapes.
use super::{
    memory::owned::{Access, Layout},
    smp::probe::{self as smp_probe, Access as Observed},
};
use crate::{acpi_host::BootstrapHost, frame_owner::Frames};
use aluminos_acpi::host::{Host, InterruptState};
use core::{
    fmt::Write,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
const ROUNDS: u64 = 32;
static STARTED: AtomicBool = AtomicBool::new(false);
static PHASE: AtomicU64 = AtomicU64::new(0);
static ADDRESS: AtomicU64 = AtomicU64::new(0);
static ACK: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicBool = AtomicBool::new(false);
static SEEN: [AtomicU64; super::CPU_CAPACITY] = [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
static PRIMED: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
static FAULTED: [AtomicU64; super::CPU_CAPACITY] =
    [const { AtomicU64::new(0) }; super::CPU_CAPACITY];
struct Mask(&'static BootstrapHost, Option<InterruptState>);
impl Drop for Mask {
    fn drop(&mut self) {
        self.0.restore_interrupts(self.1.take().unwrap());
    }
}
fn mask(host: &'static BootstrapHost) -> Mask {
    Mask(host, Some(host.disable_interrupts()))
}
/// Called only by this image's native dispatcher hook; never IRQ/task callbacks.
pub(crate) fn progress() {
    let phase = PHASE.load(Ordering::Acquire);
    if phase == 0 {
        return;
    }
    let cpu = super::runtime::current_cpu_index().expect("retirement CPU");
    assert!(crate::smp_runtime::dispatcher_stack().is_some());
    if SEEN[cpu].load(Ordering::Relaxed) == phase {
        return;
    }
    let address = ADDRESS.load(Ordering::Relaxed);
    // SAFETY: exercise exclusively publishes authentic live RO mappings or a
    // retired VA with retained backing. No task may map/reuse VA in this phase.
    // Owner/backing survives until every CPU ACKs after this probe returns. No
    // Rust reference aliases the access, which only reads Normal RAM. On timeout
    // the owner is retained and the image terminates without further mapping.
    let result = unsafe { smp_probe::access(address, false) };
    let valid = if phase & 1 != 0 {
        result == Ok(Observed::Value(0x71 ^ ((phase - 1) / 2) as u8))
    } else {
        result == Ok(Observed::TranslationFault)
    };
    if !valid {
        FAILED.store(true, Ordering::Release);
    } else if phase & 1 != 0 {
        PRIMED[cpu].fetch_add(1, Ordering::Relaxed);
    } else {
        FAULTED[cpu].fetch_add(1, Ordering::Relaxed);
    }
    SEEN[cpu].store(phase, Ordering::Relaxed);
    ACK.fetch_or(1u64 << cpu, Ordering::Release);
    crate::smp_runtime::notify_home(0);
}
fn phase(host: &BootstrapHost, cpus: usize, address: u64, phase: u64) -> Result<(), &'static str> {
    ADDRESS.store(address, Ordering::Relaxed);
    ACK.store(0, Ordering::Relaxed);
    PHASE.store(phase, Ordering::Release);
    for cpu in 1..cpus {
        crate::smp_runtime::notify_home(cpu);
    }
    let mask = u64::MAX >> (64 - cpus);
    let start = host.now_ns();
    while ACK.load(Ordering::Acquire) != mask {
        progress();
        if host.now_ns().saturating_sub(start) > 5_000_000_000 {
            return Err("retirement acknowledgements timed out");
        }
        core::hint::spin_loop();
    }
    if FAILED.load(Ordering::Acquire) {
        return Err("unexpected live read or retired translation");
    }
    Ok(())
}
/// All application tasks must already be joined. The only remaining mapping
/// operations are this primary owner; AP dispatchers only service progress().
pub(crate) fn exercise(
    host: &'static BootstrapHost,
    frames: &'static Frames,
    out: &mut impl Write,
) -> Result<(), &'static str> {
    assert_eq!(super::runtime::current_cpu_index(), Some(0));
    assert!(!STARTED.swap(true, Ordering::AcqRel));
    let cpus = crate::smp_runtime::homes().cpu_count();
    for round in 0..ROUNDS {
        let mapping = {
            let _mask = mask(host);
            let mut pages = frames.allocate(2, 1).map_err(|_| "retirement frames")?;
            pages.as_bytes_mut()[0] = 0x71 ^ (round as u8);
            let mut mapping = host
                .map_owned(pages, Layout::Guarded)
                .map_err(|_| "retirement map")?;
            host.protect_owned(&mut mapping, Access::ReadOnly)
                .map_err(|_| "retirement RO")?;
            mapping
        };
        let address = mapping.address();
        if let Err(error) = phase(host, cpus, address, round * 2 + 1) {
            core::mem::forget(mapping);
            return Err(error);
        }
        let pages = {
            let _mask = mask(host);
            host.unmap_owned(mapping).map_err(|_| "retirement unmap")?
        };
        if let Err(error) = phase(host, cpus, address, round * 2 + 2) {
            core::mem::forget(pages);
            return Err(error);
        }
        // Every primed CPU has observed translation failure. Only now may the
        // backing be freed or the next iteration reuse this virtual address.
        drop(pages);
    }
    PHASE.store(0, Ordering::Release);
    for cpu in 0..cpus {
        if PRIMED[cpu].load(Ordering::Acquire) != ROUNDS
            || FAULTED[cpu].load(Ordering::Acquire) != ROUNDS
        {
            return Err("retirement count");
        }
        writeln!(
            out,
            "AluminOS: SMP-RETIRE CPU id={cpu} primed=32 unmap-faults=32"
        )
        .map_err(|_| "console")?;
    }
    writeln!(out,"AluminOS: SMP-RETIRE PASS cpus={cpus} rounds=32 backing=retained-until-all-acks reuse=after-all-faults").map_err(|_|"console")?;
    Ok(())
}
