//! Actual cross-CPU translation priming and revoked-access evidence (ADR0116).
use core::sync::atomic::{AtomicU64, Ordering};
use super::{memory::{owned::{Access, Layout}, host::HostMappings}, smp_probe::{self, Access as Probe}};
use crate::{frame_owner::Frames, personality_backend::NativeMapping, arch::smp_frames::{barrier, ROUNDS}};
static TRANSFER: spin::Mutex<[Option<NativeMapping>; 4]> = spin::Mutex::new([const { None }; 4]);
static ADDRESS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static INTERIORS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static FAULTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn interiors(id: usize) -> u64 { INTERIORS[id].load(Ordering::Acquire) }
pub(crate) fn faults(id: usize) -> u64 { FAULTS[id].load(Ordering::Acquire) }

pub(crate) fn exercise(id: usize, frames: &'static Frames, local: &HostMappings,
    ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    for round in 0..ROUNDS {
        let large = round % 32 == 0;
        let mut pages = frames.allocate_view(if large { 1537 } else { 1 + (round + id as u64) % 8 })
            .map_err(|_| "mapped backing allocation")?;
        let value = (id + 1) as u8;
        pages.as_bytes_mut().fill(value);
        let mut owner = local.map(pages, Layout::Plain).map_err(|_| "HostMappings map")?;
        ADDRESS[id].store(owner.address(), Ordering::Release);
        let samples: &[u64] = if large { &[0, 512 * 4096 + 4096, 1536 * 4096] } else { &[0] };
        let phase = 3 * ROUNDS + 8 * round;
        barrier(id, phase + 1, ticks, frequency)?;
        // SAFETY: all owners live, no writers, exact published base addresses.
        // No Rust byte references survive map. This primes every CPU's TLB.
        for peer in 0..4 {
            for &offset in samples {
                if unsafe { smp_probe::access(ADDRESS[peer].load(Ordering::Acquire) + offset, None)? } != Probe::Read((peer + 1) as u8) {
                    return Err("mapped peer contents");
                }
            }
        }
        barrier(id, phase + 2, ticks, frequency)?;
        local.protect(&mut owner, Access::ReadOnly).map_err(|_| "HostMappings read-only")?;
        barrier(id, phase + 3, ticks, frequency)?;
        // SAFETY: only this CPU attempts a store to its own backing. Unexpected
        // success remains race-free and is rejected as missing permission fault.
        if unsafe { smp_probe::access(owner.address(), Some(value))? } != Probe::PermissionFault {
            return Err("RO write did not fault");
        }
        barrier(id, phase + 4, ticks, frequency)?;
        local.protect(&mut owner, Access::ReadWrite).map_err(|_| "HostMappings read-write")?;
        // SAFETY: exclusive owned view; no peer accesses it in this phase.
        if unsafe { smp_probe::access(owner.address(), Some(value + 4))? } != Probe::Written {
            return Err("RW write faulted");
        }
        barrier(id, phase + 5, ticks, frequency)?;
        for peer in 0..4 {
            // SAFETY: every writer finished; all owners remain live until phase6.
            if unsafe { smp_probe::access(ADDRESS[peer].load(Ordering::Acquire), None)? } != Probe::Read((peer + 5) as u8) {
                return Err("RW publication visibility");
            }
        }
        // Move the authentic native owner; no copied pointer carries authority.
        TRANSFER.lock()[id] = Some(NativeMapping::new(owner));
        barrier(id, phase + 6, ticks, frequency)?;
        let owner = TRANSFER.lock()[(id + 1) % 4].take().ok_or("native owner transfer")?;
        let backing = local.unmap(owner.into_owner()).map_err(|_| "HostMappings cross-CPU unmap")?;
        barrier(id, phase + 7, ticks, frequency)?;
        for address in &ADDRESS {
            // SAFETY: every view is retired, all backing remains leased, and no
            // CPU allocates/remaps until phase8. Thus even a stale translation
            // observes live owned RAM without racing a writer or Rust reference.
            if unsafe { smp_probe::access(address.load(Ordering::Acquire), None)? } != Probe::TranslationFault {
                return Err("retired peer view did not fault");
            }
            FAULTS[id].fetch_add(1, Ordering::Release);
            for &offset in &samples[1..] {
                // SAFETY: same retired, unreused owned extent; these samples
                // cover a large-block interior and its exact base-page tail.
                if unsafe { smp_probe::access(address.load(Ordering::Acquire) + offset, None)? } != Probe::TranslationFault {
                    return Err("retired interior did not fault");
                }
                INTERIORS[id].fetch_add(1, Ordering::Release);
            }
        }
        barrier(id, phase + 8, ticks, frequency)?;
        drop(backing);
    }
    Ok(())
}
