//! Real per-CPU DAIF/token checks; wrong opaque IDs never change hardware.
use core::{arch::asm, sync::atomic::{AtomicU64, Ordering}};
use super::irq_local;
use aluminos_acpi::host::{HostError, InterruptState};
use crate::{acpi_host::{disable_mask, restore_mask}, arch::smp_frames::{barrier, ROUNDS}};
static TOKEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static DONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn rounds(id: usize) -> u64 { DONE[id].load(Ordering::Acquire) }
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let local = irq_local::current().map_err(|_| "mask current CPU")?;
    let before = daif();
    let mut previous = 0;
    for round in 0..ROUNDS {
        let outer = disable_mask();
        let outer_id = outer.0;
        let inner = disable_mask();
        TOKEN[id].store(outer_id as u64, Ordering::Release);
        let phase = 14 * ROUNDS + 2 * round;
        barrier(id, phase + 1, ticks, frequency)?;
        let foreign = TOKEN[(id + 1) % 4].load(Ordering::Acquire) as usize;
        // Deliberate invalid-token tests. The expected rejection changes
        // no mask or stack; all real tokens remain locally owned for restoration.
        if restore_mask(InterruptState(foreign)) != Err(HostError::Denied)
            || restore_mask(InterruptState(outer_id)) != Err(HostError::Denied) {
            return Err("foreign/out-of-order mask accepted");
        }
        if round != 0 && restore_mask(InterruptState(previous)) != Err(HostError::Denied) {
            return Err("stale mask accepted");
        }
        if daif() != 0x3c0 || local.depth().map_err(|_| "mask depth")? != 2 {
            return Err("rejected mask changed state");
        }
        // Strict LIFO; no critical borrow or service lock survives here.
        restore_mask(inner).map_err(|_| "inner restore")?;
        if daif() != 0x3c0 { return Err("inner mask lost outer mask"); }
        restore_mask(outer).map_err(|_| "outer restore")?;
        if daif() != before || local.depth().map_err(|_| "final mask depth")? != 0 {
            return Err("outer mask restoration");
        }
        previous = outer_id;
        DONE[id].fetch_add(1, Ordering::Release);
        barrier(id, phase + 2, ticks, frequency)?;
    }
    Ok(())
}
fn daif() -> u64 {
    let value;
    // SAFETY: admitted EL1 CPU, read-only local mask observation.
    unsafe { asm!("mrs {},daif",out(reg) value,options(nostack,preserves_flags)); }
    value
}
