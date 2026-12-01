//! Exercise the production Host heap bridge; foreign access stays in architecture.
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use crate::{acpi_host::{native::HostHeap, AllocationFailureReason}, arch::smp_frames::{barrier, ROUNDS}};
static HEAP: spin::Mutex<Option<Arc<HostHeap>>> = spin::Mutex::new(None);
static ELAPSED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static COMPLETED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
pub(crate) fn initialize() -> Result<(), &'static str> {
    let heap = Arc::new(HostHeap::new(&crate::HEAP));
    if heap.allocate(usize::MAX).is_ok()
        || !heap.failure().is_some_and(|f| f.reason == AllocationFailureReason::Layout && f.live_allocations == 0) {
        return Err("Host heap first failure");
    }
    *HEAP.lock() = Some(heap);
    Ok(())
}
pub(crate) fn finish() -> bool {
    let heap = HEAP.lock().take();
    let valid = heap.as_ref().is_some_and(|heap| Arc::strong_count(heap) == 1 && heap.live_allocations() == 0);
    drop(heap);
    valid
}
pub(crate) fn elapsed(id: usize) -> u64 { ELAPSED[id].load(Ordering::Acquire) }
pub(crate) fn rounds(id: usize) -> u64 { COMPLETED[id].load(Ordering::Acquire) }
pub(crate) fn exercise(id: usize, ticks: fn() -> u64, frequency: u64) -> Result<(), &'static str> {
    let heap = HEAP.lock().clone().ok_or("Host heap absent")?;
    let first = heap.failure();
    let started = ticks();
    for round in 0..ROUNDS {
        let bytes = if round % 32 == 0 { 0 } else { 1 + (round as usize * 257 + id * 503) % 16384 };
        let pointer = heap.allocate(bytes).map_err(|_| "Host heap allocation")?;
        if pointer.as_ptr() as usize % 16 != 0 { return Err("Host heap alignment"); }
        let value = (id + 1) as u8;
        // SAFETY: exact fresh allocation belongs exclusively to this CPU; no
        // foreign alias exists and this temporary borrow ends before the barrier.
        unsafe { core::slice::from_raw_parts_mut(pointer.as_ptr(), bytes).fill(value); }
        let phase = 21 * ROUNDS + 2 * round;
        barrier(id, phase + 1, ticks, frequency)?;
        // SAFETY: same retained allocation, no other CPU has its pointer.
        if unsafe { core::slice::from_raw_parts(pointer.as_ptr(), bytes) }.iter().any(|&b| b != value) {
            return Err("Host heap contents");
        }
        if heap.allocate(usize::MAX).is_ok() || heap.failure() != first {
            return Err("Host heap first failure changed");
        }
        // SAFETY: all accesses ended, exact size/pointer from this live owner.
        unsafe { heap.free(pointer, bytes); }
        barrier(id, phase + 2, ticks, frequency)?;
        COMPLETED[id].fetch_add(1, Ordering::Release);
    }
    ELAPSED[id].store(ticks().wrapping_sub(started), Ordering::Release);
    Ok(())
}
