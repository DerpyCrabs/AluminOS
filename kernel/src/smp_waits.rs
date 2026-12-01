//! Concurrent production wait-identity lifetime test, without scheduler parking.
#![forbid(unsafe_code)]
use alloc::sync::Arc;
use crate::personality_backend::WaitRegistry;
use aluminos_scheduler::WaitToken;
use core::sync::atomic::{AtomicU64, Ordering};
use crate::arch::smp_frames::{barrier, ROUNDS};
static REGISTRY: spin::Mutex<Option<WaitRegistry>> = spin::Mutex::new(None);
static RETAINED: spin::Mutex<[Option<Arc<WaitToken>>; 4]> = spin::Mutex::new([const { None }; 4]);
static COMPLETED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn initialize() {
    fn transferable<T: Send>() {}
    transferable::<WaitRegistry>();
    *REGISTRY.lock() = Some(WaitRegistry::new());
}
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let start = ticks();
    for round in 0..ROUNDS {
        let phase = 34 * ROUNDS + 6 * round;
        let token = REGISTRY.lock().as_mut().ok_or("wait registry absent")?.acquire(4096).map_err(|_| "wait identity acquire")?;
        RETAINED.lock()[id] = Some(Arc::clone(&token));
        barrier(id, phase + 1, ticks, frequency)?;
        if RETAINED.lock().iter().any(|p| !p.as_ref().is_some_and(|p| Arc::ptr_eq(p, &token))) {
            return Err("shared address has different wait identities");
        }
        let wake = REGISTRY.lock().as_ref().ok_or("wait registry absent")?.find(4096).ok_or("wake identity absent")?;
        if !Arc::ptr_eq(&wake, &token) { return Err("wake identity mismatch"); }
        barrier(id, phase + 2, ticks, frequency)?;
        REGISTRY.lock().as_mut().ok_or("wait registry absent")?.release(4096);
        barrier(id, phase + 3, ticks, frequency)?;
        if REGISTRY.lock().as_ref().ok_or("wait registry absent")?.find(4096).is_some() {
            return Err("wait identity not retired");
        }
        barrier(id, phase + 4, ticks, frequency)?;
        let replacement = REGISTRY.lock().as_mut().ok_or("wait registry absent")?.acquire(4096).map_err(|_| "wait identity reuse")?;
        if Arc::ptr_eq(&replacement, &wake) { return Err("retained wake aliases reused identity"); }
        barrier(id, phase + 5, ticks, frequency)?;
        REGISTRY.lock().as_mut().ok_or("wait registry absent")?.release(4096);
        RETAINED.lock()[id] = None;
        drop(replacement);
        drop(wake);
        drop(token);
        COMPLETED[id].fetch_add(1, Ordering::Release);
        barrier(id, phase + 6, ticks, frequency)?;
    }
    ELAPSED[id].store(ticks().wrapping_sub(start), Ordering::Release);
    Ok(())
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn finish() -> bool {
    let registry = REGISTRY.lock().take();
    registry.is_some_and(|r| r.is_empty())
        && RETAINED.lock().iter().all(Option::is_none)
        && (0..4).all(|id| COMPLETED[id].load(Ordering::Acquire) == ROUNDS)
}
