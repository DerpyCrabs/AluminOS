//! Trusted bridge from authentic retained Frames to the global heap.
//! No numeric ownership constructors, lifetime casts, or OOM callbacks.
extern crate alloc;

use self::alloc::vec::Vec;
use crate::{
    frame_owner::{self, Frames, Pages},
    heap::{BootstrapHeap, GrowError, Region},
};
use aluminos_memory::PAGE_SIZE;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Heap(GrowError),
    Frames(frame_owner::Error),
}

/// Add exactly `bytes` (a nonzero page multiple) to the existing allocator.
/// Each call needs one contiguous physical lease; separate calls may be disjoint.
/// No allocations can span regions. At most MAX_REGIONS additions are supported.
/// Metadata OOM and lease failures are recoverable, without publishing a region.
///
/// # Safety
/// Call on the sole bootstrap CPU with interrupts masked, outside Host callbacks
/// and allocator entry, with no ISR/fault/SMP allocation or reentrancy. `frames`
/// must be the authentic permanently retained FrameOwner's static borrow; its
/// verified normal WB RW/NX mappings must remain unchanged forever. `heap` must
/// be the initialized global allocator. No aliases may access the acquired RAM.
/// Keep these execution restrictions after growth; the heap lock is not an
/// IRQ masking or SMP ownership protocol.
pub unsafe fn grow(
    heap: &'static BootstrapHeap,
    frames: &'static Frames,
    bytes: usize,
) -> Result<(), Error> {
    let page = PAGE_SIZE as usize;
    if bytes == 0 || bytes % page != 0 || bytes > isize::MAX as usize {
        return Err(Error::Heap(GrowError::InvalidRange));
    }
    if heap.capacity_bytes() == 0 {
        return Err(Error::Heap(GrowError::NotReady));
    }
    // Fallible owner storage and bitmap preparation use the existing heap,
    // outside its lock. Keeping the actual Pages token also keeps its lease.
    let mut retained = Vec::<Pages<'static>>::new();
    retained
        .try_reserve_exact(1)
        .map_err(|_| Error::Heap(GrowError::Metadata))?;
    let mut pages = frames
        .allocate((bytes / page) as u64, 1)
        .map_err(Error::Frames)?;
    let backing = pages.as_bytes_mut();
    let region = Region::prepare(backing.as_mut_ptr(), backing.len()).map_err(Error::Heap)?;
    retained.push(pages);
    // SAFETY: the genuine Pages token owns the pointer's initialized RAM, with
    // no remaining slice borrows. On failure retained drops normally; on success
    // forget below keeps the token and its storage permanently, without another
    // allocation, callback, fallible operation, or unwind point after publication.
    unsafe { heap.publish(region) }.map_err(Error::Heap)?;
    core::mem::forget(retained);
    Ok(())
}
