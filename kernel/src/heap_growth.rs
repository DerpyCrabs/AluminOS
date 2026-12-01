//! Trusted bridge from authentic retained Frames to the global heap.
//! No numeric ownership constructors, lifetime casts, or OOM callbacks.
extern crate alloc;

use self::alloc::boxed::Box;
use crate::{
    frame_owner::{self, Frames},
    heap::{BootstrapHeap, GrowError, Region},
};
use aluminos_memory::PAGE_SIZE;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Heap(GrowError),
    Frames(frame_owner::Error),
}

/// Explicit admission for large byte buffers. Callers hold no allocator or
/// frame-pool lock. Both paths use the same initialized kernel heap.
pub(crate) fn ensure_bytes(frames: &'static Frames, bytes: usize) -> Result<(), Error> {
    let layout = core::alloc::Layout::array::<u8>(bytes).map_err(|_| Error::Heap(GrowError::InvalidRange))?;
    crate::arch::runtime::with_local_interrupts_masked(|| {
        if crate::HEAP.can_allocate(layout) { return Ok(()); }
        // SAFETY: frames is a retained kernel owner. This is an explicit task
        // admission point outside GlobalAlloc, with local interrupts masked.
        unsafe { grow(&crate::HEAP, frames, bytes, true) }
    })
}

/// Retry the actual reservation once. A concurrent allocator may consume
/// freshly published space before the requesting task resumes.
pub(crate) fn byte_buffer(bytes: usize) -> Option<alloc::vec::Vec<u8>> {
    let mut buffer = alloc::vec::Vec::new();
    if buffer.try_reserve_exact(bytes).is_err() {
        ensure_bytes(crate::application_runtime::services()?.frames, bytes).ok()?;
        buffer.try_reserve_exact(bytes).ok()?;
    }
    buffer.resize(bytes, 0);
    Some(buffer)
}

/// Add page-rounded storage for a nonzero byte request to the existing allocator.
/// Each call needs one contiguous physical lease; separate calls may be disjoint.
/// No allocations can span regions. Descriptor storage grows fallibly from RAM.
/// Metadata OOM and lease failures are recoverable, without publishing a region.
///
/// # Safety
/// Call with local interrupts masked, outside Host callbacks and allocator
/// entry, with no ISR/fault allocation, yield or reentrancy. Other CPUs may
/// allocate or grow concurrently: Frames grants disjoint exclusive leases and
/// heap publication serializes metadata changes with acquire/release exclusion. Native
/// service ABI entry is permitted with no Host/allocator lock held: growth must
/// invoke no foreign code and retain every incoming producer's ownership. `frames`
/// must be the authentic permanently retained FrameOwner's static borrow; its
/// verified normal WB RW/NX mappings must remain unchanged forever. `heap` must
/// be the initialized global allocator. No aliases may access the acquired RAM.
/// Every CPU must preserve the retained coherent mappings. The heap and frame
/// locks protect metadata, not callers holding external aliases into the RAM.
pub unsafe fn grow(
    heap: &'static BootstrapHeap,
    frames: &'static Frames,
    bytes: usize,
    reclaimable: bool,
) -> Result<(), Error> {
    let page = PAGE_SIZE as usize;
    let bytes=crate::heap::growth_bytes(bytes).map_err(Error::Heap)?;
    if !heap.has_growth_slot() {
        return Err(Error::Heap(if heap.capacity_bytes()==0 {GrowError::NotReady} else {GrowError::Capacity}));
    }
    crate::heap::grown_capacity(heap.capacity_bytes(), bytes).map_err(Error::Heap)?;
    let count=(bytes/page) as u64;
    let (_,free,largest)=frames.availability();
    if count>free || count>largest {
        return Err(Error::Frames(frame_owner::Error::Allocation(aluminos_memory::frames::FrameError::OutOfMemory)));
    }
    // Fallible owner storage and bitmap preparation use the existing heap,
    // outside its lock. Keeping the actual Pages token also keeps its lease.
    let mut pages = frames
        .allocate((bytes / page) as u64, 1)
        .map_err(Error::Frames)?;
    let backing = pages.as_bytes_mut();
    let mut region = Region::prepare(backing.as_mut_ptr(), backing.len()).map_err(Error::Heap)?;
    region.retain(Box::try_new(pages).map_err(|_| Error::Heap(GrowError::Metadata))?, reclaimable);
    // SAFETY: the descriptor now owns the exclusive Pages token. It releases
    // the lease only after removal under the heap lock, or on rejection.
    unsafe { heap.publish(region) }.map_err(Error::Heap)
}
