//! One-shot ownership of usable boot RAM under the retained active mappings.
//! Unsafe-keyword ceiling: 4 (acquisition contract, zeroing, two slice views).
//! The pure helpers below classify numbers only; they cannot construct Frames.
extern crate alloc;

use self::alloc::vec::Vec;
use crate::boot_memory::Image;
use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange, frames::FrameError};

const MAP_LIMIT: usize = 256;
// The ARM-only Google profile needs occupied leases plus separating free
// fragments, not just MAP_CAPACITY entries. Reserve twice that bound plus512
// entries for permanent/unpublished leases and initial usable islands. This is
// a finite diagnostic allowance, not a guarantee for arbitrary fragmentation.
// Other images retain512; ownership/coalescing/failure semantics are unchanged.
const EXTENT_LIMIT: usize = if cfg!(feature = "test-browser-google") {
    2 * crate::boot_memory::MAP_CAPACITY + 2 * MAP_LIMIT
} else { 512 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyAcquired,
    Capacity,
    InvalidRange,
    Overlap,
    InvalidBacking,
    Unmapped,
    Allocation(FrameError),
}
impl From<FrameError> for Error {
    fn from(error: FrameError) -> Self {
        Self::Allocation(error)
    }
}

/// Numeric backing layout only. Neither this type nor its constructor authorizes
/// dereferencing an address. Production access additionally requires a lease
/// from the privately constructed, authentic boot owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Backing {
    pub(crate) address: usize,
    pub(crate) length: usize,
}
pub(crate) fn backing(range: PhysRange, hhdm: u64) -> Result<Backing, Error> {
    if hhdm % PAGE_SIZE != 0 {
        return Err(Error::InvalidBacking);
    }
    let start = range
        .start()
        .get()
        .checked_add(hhdm)
        .ok_or(Error::InvalidBacking)?;
    let end = range
        .end()
        .get()
        .checked_add(hhdm)
        .ok_or(Error::InvalidBacking)?;
    let address = usize::try_from(start).map_err(|_| Error::InvalidBacking)?;
    let length = usize::try_from(end - start).map_err(|_| Error::InvalidBacking)?;
    if address == 0 || length > isize::MAX as usize || usize::try_from(end).is_err() {
        return Err(Error::InvalidBacking);
    }
    Ok(Backing { address, length })
}

/// Pure classification, shared with host tests. `true` means exactly Limine
/// USABLE, never reclaimable/module/firmware/device memory. No authority escapes.
/// Validate even excluded entries so overlaps cannot disguise reservations.
pub(crate) fn usable_ranges(
    image: Image,
    entries: impl IntoIterator<Item = (u64, u64, bool)>,
) -> Result<Vec<PhysRange>, Error> {
    let image = image
        .physical_range(image.virtual_start, image.virtual_end)
        .ok_or(Error::InvalidRange)?;
    let mut all = Vec::<PhysRange>::new();
    let mut usable = Vec::new();
    all.try_reserve(MAP_LIMIT).map_err(|_| Error::Capacity)?;
    usable
        .try_reserve(MAP_LIMIT + 1)
        .map_err(|_| Error::Capacity)?;
    for (start, length, is_usable) in entries {
        if all.len() == MAP_LIMIT {
            return Err(Error::Capacity);
        }
        let range =
            PhysRange::new(PhysAddr::new(start), length).map_err(|_| Error::InvalidRange)?;
        if all.iter().any(|prior| prior.overlaps(range)) {
            return Err(Error::Overlap);
        }
        all.push(range);
        if !is_usable {
            continue;
        }
        if !range.overlaps(image) {
            usable.push(range);
            continue;
        }
        // Remove the whole linked image BEFORE checking RW HHDM coverage; its
        // text/rodata aliases are deliberately RO and must never be allocated.
        if range.start() < image.start() {
            usable.push(
                PhysRange::new(range.start(), image.start().get() - range.start().get())
                    .map_err(|_| Error::InvalidRange)?,
            );
        }
        if range.end() > image.end() {
            usable.push(
                PhysRange::new(image.end(), range.end().get() - image.end().get())
                    .map_err(|_| Error::InvalidRange)?,
            );
        }
    }
    Ok(usable)
}

// Host tests import only the real pure helpers, not a fake Active or a test
// constructor capable of minting physical-access authority. The production
// boundary is compiled for both kernel targets and exercised by guest smoke.
#[cfg(not(test))]
pub use owned::{FrameOwner, Frames, Pages};
#[cfg(not(test))]
mod owned {
    use super::*;
    use crate::arch::memory::Active;
    use aluminos_memory::frames::{FrameLease, NumericFramePool};
    use core::sync::atomic::{AtomicBool, Ordering};

    static ACQUIRED: AtomicBool = AtomicBool::new(false);

    pub struct FrameOwner {
        frames: Frames,
        active: Active,
    }
    impl FrameOwner {
        /// Consume the verified mapping owner and acquire usable RAM once.
        /// Failure also permanently consumes the one-shot acquisition.
        ///
        /// # Safety
        /// `entries`, `image`, and `hhdm` must be authentic, unchanged Limine
        /// inputs for this exact Active, with complete disjoint map coverage.
        /// Every USABLE byte outside the image must be unowned RAM, with no
        /// live references, stack, heap, page tables, DMA or firmware users.
        /// The current bootstrap heap must already be initialized and lie in
        /// retained image/non-USABLE storage. Bootloader/firmware/module/device
        /// entries must retain their authentic classifications. The sole CPU
        /// must have interrupts masked, and no other allocator may acquire this
        /// RAM. The retained HHDM must remain valid Normal RW/NX RAM with the
        /// checked physical identity for the entire owner/lease lifetime. No
        /// external raw access may alias pages issued through this owner.
        pub unsafe fn acquire(
            active: Active,
            hhdm: u64,
            image: Image,
            entries: &[&limine::memmap::Entry],
        ) -> Result<Self, Error> {
            ACQUIRED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| Error::AlreadyAcquired)?;
            if entries.len() > MAP_LIMIT {
                return Err(Error::Capacity);
            }
            let usable = usable_ranges(
                image,
                entries.iter().map(|entry| {
                    (
                        entry.base,
                        entry.length,
                        entry.type_ == limine::memmap::MEMMAP_USABLE,
                    )
                }),
            )?;
            for &range in &usable {
                backing(range, hhdm)?;
                if !active.contains_normal_ram(range, hhdm) {
                    return Err(Error::Unmapped);
                }
            }
            let pool = NumericFramePool::new(&usable, &[])?;
            Ok(Self {
                frames: Frames { pool, hhdm },
                active,
            })
        }

        /// Borrow the separate RAM and display/active resources together.
        /// Active's safe operations must preserve all leased RAM mappings.
        pub fn split(&mut self) -> (&Frames, &mut Active) {
            (&self.frames, &mut self.active)
        }
    }

    /// Only FrameOwner can construct this authority. Pool metadata uses an
    /// acquire/release mutex; zeroing uses the exclusive lease after unlocking.
    /// No internal metadata or mutable mapping owner escapes to callers.
    pub struct Frames {
        pool: NumericFramePool<EXTENT_LIMIT>,
        hhdm: u64,
    }
    impl Frames {
        /// Numeric extent count/free pages/largest free extent; no exposed lease.
        pub fn availability(&self) -> (usize,u64,u64) {self.pool.availability()}
        /// Exact-size backing for a virtual view. Prefer large-leaf alignment
        /// on ARM; fragmentation or metadata pressure falls back to base pages.
        /// Alignment is an optimization, never an extra allocation requirement.
        pub fn allocate_view(&self, pages: u64) -> Result<Pages<'_>, Error> {
            let alignment=crate::arch::memory::owned::PREFERRED_ALIGNMENT_PAGES;
            if alignment>1 && pages>=alignment {
                match self.allocate(pages,alignment) {
                    Ok(lease)=>return Ok(lease),
                    Err(Error::Allocation(FrameError::OutOfMemory | FrameError::Capacity))=>{},
                    Err(error)=>return Err(error),
                }
            }
            self.allocate(pages,1)
        }
        /// Allocate exclusive pages with every byte initialized to zero.
        pub fn allocate(&self, pages: u64, alignment_pages: u64) -> Result<Pages<'_>, Error> {
            let lease = self.pool.allocate(pages, alignment_pages)?;
            let backing = backing(lease.range(), self.hhdm)?;
            let pointer = core::ptr::with_exposed_provenance_mut::<u8>(backing.address);
            // SAFETY: private Frames construction acquired authentic, unaliased
            // usable RAM and checked its permanent Normal RW/NX HHDM mapping.
            // The lease exclusively owns this contiguous allocation. Backing
            // checks non-null, nonwrapping and isize-bounded byte extent. No
            // references exist yet; initialize every byte before exposing any.
            unsafe {
                pointer.write_bytes(0, backing.length);
            }
            Ok(Pages { lease, backing })
        }
    }

    /// Exclusive initialized bytes. Slice borrows keep this non-cloneable lease
    /// alive; dropping it returns the allocation only after all borrows end.
    pub struct Pages<'a> {
        lease: FrameLease<'a, EXTENT_LIMIT>,
        backing: Backing,
    }
    impl Pages<'_> {
        /// Numeric projection of this authentic lease; no byte borrow or new ownership.
        pub fn address(&self) -> usize { self.backing.address }
        pub fn range(&self) -> PhysRange {
            self.lease.range()
        }
        pub fn as_bytes(&self) -> &[u8] {
            // SAFETY: acquisition/zeroing established the backing allocation;
            // &self permits only shared views and prevents drop/mutable access.
            unsafe {
                core::slice::from_raw_parts(
                    core::ptr::with_exposed_provenance(self.backing.address),
                    self.backing.length,
                )
            }
        }
        pub fn as_bytes_mut(&mut self) -> &mut [u8] {
            // SAFETY: the lease owns initialized mapped bytes exclusively and
            // &mut self excludes every other view for this slice's lifetime.
            unsafe {
                core::slice::from_raw_parts_mut(
                    core::ptr::with_exposed_provenance_mut(self.backing.address),
                    self.backing.length,
                )
            }
        }
    }
}
