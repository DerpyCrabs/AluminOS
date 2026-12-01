//! Exact personality reentry policy exercised by four admitted CPUs.
#![forbid(unsafe_code)]
use aluminos_libc_native_runtime::{admission::Admission, native::Error};
use crate::arch::smp_frames::{barrier, ROUNDS};
use core::sync::atomic::{AtomicU64, Ordering};
static ADMISSION: Admission = Admission::new();
static DONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    if crate::arch::runtime::current_cpu_index() != Some(id) { return Err("personality CPU admission"); }
    for round in 0..ROUNDS {
        let phase = 41 * ROUNDS + 2 * round;
        if !ADMISSION.is_idle(id) { return Err("personality entry leaked"); }
        let entry = ADMISSION.enter(id).map_err(|_| "peer falsely rejects personality entry")?;
        if ADMISSION.is_idle(id) || !matches!(ADMISSION.enter(id), Err(Error::Busy)) {
            return Err("personality same-CPU reentry accepted");
        }
        if ADMISSION.is_idle(64) || !matches!(ADMISSION.enter(64), Err(Error::Denied)) {
            return Err("personality invalid CPU accepted");
        }
        barrier(id, phase + 1, ticks, frequency)?;
        drop(entry);
        if !ADMISSION.is_idle(id) { return Err("personality entry not restored"); }
        DONE[id].fetch_add(1, Ordering::Release);
        barrier(id, phase + 2, ticks, frequency)?;
    }
    Ok(())
}
pub(crate) fn finish() -> bool {
    (0..4).all(|id| DONE[id].load(Ordering::Acquire) == ROUNDS && ADMISSION.is_idle(id))
}
