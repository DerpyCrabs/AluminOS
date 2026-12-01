//! Four-CPU publication/removal checks against the production identity registry.
#![forbid(unsafe_code)]
use aluminos_libc_native_runtime::{threads::Registry, native::{Error, TaskId}};
use core::sync::atomic::{AtomicU64, Ordering};
use crate::arch::smp_frames::{barrier, ROUNDS};
static REGISTRY: Registry<4> = Registry::new();
static COMPLETED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
fn address(id: usize) -> usize { (id + 1) * 8 }
fn task(id: usize, round: u64) -> TaskId { TaskId::assigned(1 + round as u32 * 4 + id as u32).unwrap() }
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let start = ticks();
    for round in 0..ROUNDS {
        let phase = 26 * ROUNDS + 3 * round;
        REGISTRY.insert(address(id), task(id, round)).map_err(|_| "TCB identity insert")?;
        barrier(id, phase + 1, ticks, frequency)?;
        for peer in 0..4 {
            if REGISTRY.task(address(peer)) != Ok(task(peer, round)) { return Err("TCB identity publication"); }
        }
        if REGISTRY.insert(address(id), task(id, round)) != Err(Error::AlreadyExists)
            || REGISTRY.insert(128, task(id, round)) != Err(Error::AlreadyExists)
            || REGISTRY.insert(128, TaskId::assigned(100000).unwrap()) != Err(Error::HandleLimit) {
            return Err("TCB uniqueness/capacity");
        }
        barrier(id, phase + 2, ticks, frequency)?;
        // Each neighbor retires exactly one identity after every lookup finished.
        let peer = (id + 1) % 4;
        REGISTRY.remove(address(peer)).map_err(|_| "TCB cross-CPU removal")?;
        if REGISTRY.remove(address(peer)) != Err(Error::Missing)
            || REGISTRY.task(address(peer)) != Err(Error::Missing) { return Err("TCB retired identity"); }
        barrier(id, phase + 3, ticks, frequency)?;
        COMPLETED[id].fetch_add(1, Ordering::Release);
    }
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
pub(crate) fn finish() -> bool {
    (0..4).all(|id| COMPLETED[id].load(Ordering::Acquire) == ROUNDS
        && REGISTRY.task(address(id)) == Err(Error::Missing))
}
