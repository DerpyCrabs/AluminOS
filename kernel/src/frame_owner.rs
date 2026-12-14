//! One-shot ownership of usable boot RAM under the retained active mappings.
//! Unsafe-keyword ceiling: 4 (acquisition contract, zeroing, two slice views).
//! The pure helpers below classify numbers only; they cannot construct Frames.
extern crate alloc;

use self::alloc::vec::Vec;
use crate::boot_memory::Image;
use aluminos_memory::{PAGE_SIZE, PhysAddr, PhysRange, frames::FrameError};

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
    for (start, length, is_usable) in entries {
        all.try_reserve(1).map_err(|_|Error::Capacity)?;
        usable.try_reserve(2).map_err(|_|Error::Capacity)?;
        let range =
            PhysRange::new(PhysAddr::new(start), length).map_err(|_| Error::InvalidRange)?;
        if all.iter().any(|prior| prior.overlaps(range)) {
            return Err(Error::Overlap);
        }
        all.push(range);
        if !is_usable {
            continue;
        }
        // Direct DMA devices may use address zero to mean an unconfigured queue.
        // Keep frame zero out of the general pool even when firmware offers it.
        let range = if start == 0 {
            if length == PAGE_SIZE { continue; }
            PhysRange::new(PhysAddr::new(PAGE_SIZE), length - PAGE_SIZE)
                .map_err(|_| Error::InvalidRange)?
        } else {
            range
        };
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
    use crate::arch::runtime::with_local_interrupts_masked;
    use aluminos_memory::frames::{FrameLease, NumericFramePool};
    use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    static ACQUIRED: AtomicBool = AtomicBool::new(false);
    const HUGE_2M_PAGES: u64 = 512;
    const PREZERO_2M_TARGET: usize = 1024; // Up to 2 GiB on high-RAM systems (>= 8 GiB free)
    const PREZERO_2M_LOW_WATER: usize = 384;
    const PREZERO_MIN_FREE_PAGES: u64 = 2_097_152; // Only active when >= 8 GiB RAM is free
    static PREZERO_2M_POOL: spin::Mutex<Vec<Pages<'static>>> = spin::Mutex::new(Vec::new());
    static PREZERO_SCRUBBER_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
    static PREZERO_WAKE_PENDING: AtomicBool = AtomicBool::new(false);
    static RECLAIMING: AtomicBool = AtomicBool::new(false);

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
            dma_wc: Option<PhysRange>,
        ) -> Result<Self, Error> {
            ACQUIRED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .map_err(|_| Error::AlreadyAcquired)?;
            let mut usable = usable_ranges(
                image,
                entries.iter().map(|entry| {
                    (
                        entry.base,
                        entry.length,
                        entry.type_ == limine::memmap::MEMMAP_USABLE,
                    )
                }),
            )?;
            let wc_pool = if let Some(wc) = dma_wc {
                let range=usable.iter_mut().find(|r|r.start()==wc.start() && r.end()>wc.end())
                    .ok_or(Error::InvalidBacking)?;
                *range=PhysRange::new(wc.end(),range.end().get()-wc.end().get()).map_err(|_|Error::InvalidBacking)?;
                if !active.contains_wc_ram(wc,hhdm) {return Err(Error::Unmapped);}
                Some(NumericFramePool::memory_backed(&[wc],&[])?)
            } else { None };
            for &range in &usable {
                backing(range, hhdm)?;
                if !active.contains_normal_ram(range, hhdm) {
                    return Err(Error::Unmapped);
                }
            }
            let pool = NumericFramePool::memory_backed(&usable, &[])?;
            Ok(Self {
                frames: Frames { pool, wc_pool, hhdm },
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
        pool: NumericFramePool<0>,
        wc_pool: Option<NumericFramePool<0>>,
        hhdm: u64,
    }
    impl Frames {
        pub(crate) fn reserve_extent_slots(&self, slots: usize) -> Result<(), Error> {
            with_local_interrupts_masked(|| self.pool.reserve_extent_slots(slots)).map_err(Error::from)
        }
        pub fn memory_budget(&self) -> (u64,u64) { self.pool.memory_budget() }
        /// Numeric extent count/free pages/largest free extent; no exposed lease.
        pub fn availability(&self) -> (usize,u64,u64) {with_local_interrupts_masked(||self.pool.availability())}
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
            if pages == HUGE_2M_PAGES && alignment_pages == HUGE_2M_PAGES {
                let popped = with_local_interrupts_masked(|| {
                    let mut q = PREZERO_2M_POOL.lock();
                    let page = q.pop()?;
                    Some((page, q.len()))
                });
                if let Some((page, rem)) = popped {
                    if rem <= PREZERO_2M_LOW_WATER {
                        PREZERO_WAKE_PENDING.store(true, Ordering::Release);
                    }
                    return Ok(page);
                }
            }
            match self.allocate_from(&self.pool, pages, alignment_pages, true) {
                Ok(p) => Ok(p),
                Err(Error::Allocation(FrameError::OutOfMemory)) => {
                    Self::reclaim_for_oom(pages, false);
                    match self.allocate_from(&self.pool, pages, alignment_pages, true) {
                        Ok(p) => Ok(p),
                        Err(Error::Allocation(FrameError::OutOfMemory)) => {
                            Self::reclaim_for_oom(pages, true);
                            self.allocate_from(&self.pool, pages, alignment_pages, true)
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            }
        }
        /// Allocate physically contiguous pages intended exclusively as a DMA
        /// read target that hardware will overwrite before any caller reads
        /// the bytes, avoiding redundant CPU zeroing on streaming NVMe reads.
        pub(crate) fn allocate_for_dma(&self, pages: u64, alignment_pages: u64) -> Result<Pages<'_>, Error> {
            match self.allocate_from(&self.pool, pages, alignment_pages, false) {
                Ok(p) => Ok(p),
                Err(Error::Allocation(FrameError::OutOfMemory)) => {
                    Self::reclaim_for_oom(pages, false);
                    match self.allocate_from(&self.pool, pages, alignment_pages, false) {
                        Ok(p) => Ok(p),
                        Err(Error::Allocation(FrameError::OutOfMemory)) => {
                            Self::reclaim_for_oom(pages, true);
                            self.allocate_from(&self.pool, pages, alignment_pages, false)
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(e) => Err(e),
            }
        }
        fn reclaim_for_oom(pages: u64, full: bool) {
            Self::drain_prezero_pool();
            if RECLAIMING
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let target_bytes = if full {
                    usize::MAX
                } else {
                    let needed_bytes = (pages as usize).saturating_mul(PAGE_SIZE as usize);
                    needed_bytes.saturating_mul(4).max(32 * 1024 * 1024)
                };
                let _ = crate::file_cache::reclaim_clean_pages(target_bytes);
                let _ = crate::folio_pool::try_drain();
                RECLAIMING.store(false, Ordering::Release);
            }
        }
        /// Returns `true` once when the pre-zero pool dropped below low-water
        /// and should be refilled on the idle scrubber CPU once compute cores sleep.
        pub(crate) fn take_scrub_wake(&self) -> bool {
            PREZERO_WAKE_PENDING.swap(false, Ordering::AcqRel)
        }
        /// Scrub a single 2 MiB aligned frame into the background pre-zeroed pool
        /// when running on the designated idle scrubber CPU on a high-RAM SMP host.
        /// Never runs while L3 compute cores are active so the LP-E SoC island
        /// stays in C10 and never steals package TDP during active compute.
        pub(crate) fn try_background_scrub_2m(&'static self, cpu: usize, cpus: usize) -> bool {
            if cpus < 4 || cpu != cpus - 1 {
                return false;
            }
            PREZERO_SCRUBBER_CPU.store(cpu, Ordering::Release);
            let mut active = crate::arch::smp::active_compute_cpu_count();
            if active == 1 {
                for _ in 0..32 {
                    core::hint::spin_loop();
                }
                active = crate::arch::smp::active_compute_cpu_count();
            }
            if active > 0 {
                // Re-arm so we refill as soon as all compute cores go idle.
                let cur_len = with_local_interrupts_masked(|| {
                    PREZERO_2M_POOL.try_lock().map_or(PREZERO_2M_TARGET, |q| q.len())
                });
                if cur_len < PREZERO_2M_TARGET {
                    PREZERO_WAKE_PENDING.store(true, Ordering::Release);
                }
                return false;
            }
            let (_, free_bytes) = self.memory_budget();
            if free_bytes < PREZERO_MIN_FREE_PAGES * PAGE_SIZE {
                PREZERO_WAKE_PENDING.store(false, Ordering::Release);
                return false;
            }
            let (_, free_pages, largest_free) = self.availability();
            if free_pages < PREZERO_MIN_FREE_PAGES || largest_free < HUGE_2M_PAGES * 2 {
                PREZERO_WAKE_PENDING.store(false, Ordering::Release);
                return false;
            }
            let cur_len = with_local_interrupts_masked(|| PREZERO_2M_POOL.lock().len());
            if cur_len >= PREZERO_2M_TARGET {
                PREZERO_WAKE_PENDING.store(false, Ordering::Release);
                return false;
            }
            let Ok(page) = self.allocate_from(&self.pool, HUGE_2M_PAGES, HUGE_2M_PAGES, true) else {
                PREZERO_WAKE_PENDING.store(false, Ordering::Release);
                return false;
            };
            with_local_interrupts_masked(|| {
                let mut q = PREZERO_2M_POOL.lock();
                if q.len() < PREZERO_2M_TARGET {
                    q.push(page);
                }
            });
            true
        }
        pub(crate) fn drain_prezero_pool() {
            let drained = with_local_interrupts_masked(|| {
                let mut q = PREZERO_2M_POOL.lock();
                core::mem::take(&mut *q)
            });
            drop(drained);
            PREZERO_WAKE_PENDING.store(false, Ordering::Release);
        }
        /// Recycle an untouched, already-zeroed 2 MiB-aligned page back into the
        /// pre-zero pool (e.g. after a speculative `#PF` allocation loses a lock race).
        pub(crate) fn recycle_zeroed_2m(page: Pages<'static>) {
            if page.range().page_count() != HUGE_2M_PAGES
                || (page.range().start().get() % (HUGE_2M_PAGES * PAGE_SIZE)) != 0
            {
                return;
            }
            let leftover = with_local_interrupts_masked(|| {
                if let Some(mut q) = PREZERO_2M_POOL.try_lock() {
                    if q.len() < PREZERO_2M_TARGET {
                        q.push(page);
                        return None;
                    }
                }
                Some(page)
            });
            drop(leftover);
        }
        pub fn allocate_wc(&self,pages:u64)->Result<Pages<'_>,Error>{
            self.allocate_wc_aligned(pages, 1)
        }
        pub fn allocate_wc_aligned(&self, pages: u64, alignment_pages: u64) -> Result<Pages<'_>, Error> {
            self.allocate_from(self.wc_pool.as_ref().ok_or(Error::InvalidBacking)?, pages, alignment_pages, true)
        }
        fn allocate_from<'a>(&'a self,pool:&'a NumericFramePool<0>,pages:u64,alignment_pages:u64,zero:bool)->Result<Pages<'a>,Error>{
            // A preempted holder cannot release the pool lock while another
            // task spins on this CPU. Mask only the metadata transaction.
            let (lease,backing) = with_local_interrupts_masked(|| -> Result<_,Error> {
                let lease = pool.allocate(pages, alignment_pages)?;
                let backing = backing(lease.range(), self.hhdm)?;
                Ok((lease,backing))
            })?;
            if zero {
                let pointer = core::ptr::with_exposed_provenance_mut::<u8>(backing.address);
                // SAFETY: private Frames construction acquired authentic, unaliased
                // usable RAM and checked its permanent Normal RW/NX HHDM mapping.
                // The lease exclusively owns this contiguous allocation. Backing
                // checks non-null, nonwrapping and isize-bounded byte extent. No
                // references exist yet; initialize every byte before exposing any.
                unsafe {
                    #[cfg(not(test))]
                    crate::native_memory_copy::aluminos_x86_zero_streaming(pointer, backing.length);
                    #[cfg(test)]
                    pointer.write_bytes(0, backing.length);
                }
            }
            Ok(Pages { lease:Some(lease), backing })
        }
    }

    /// Exclusive initialized bytes. Slice borrows keep this non-cloneable lease
    /// alive; dropping it returns the allocation only after all borrows end.
    pub struct Pages<'a> {
        lease: Option<FrameLease<'a, 0>>,
        backing: Backing,
    }
    impl Drop for Pages<'_> {
        fn drop(&mut self) { with_local_interrupts_masked(||drop(self.lease.take())); }
    }
    impl<'a> Pages<'a> {
        /// Numeric projection of this authentic lease; no byte borrow or new ownership.
        pub fn address(&self) -> usize { self.backing.address }
        pub fn range(&self) -> PhysRange {
            self.lease.as_ref().expect("live page lease").range()
        }
        /// Split exclusive initialized backing without releasing either part.
        pub fn split_off(&mut self, prefix_pages: u64) -> Result<Pages<'a>, Error> {
            let lease = with_local_interrupts_masked(||self.lease.as_mut().expect("live page lease").split_off(prefix_pages))?;
            let prefix_bytes = prefix_pages as usize * PAGE_SIZE as usize;
            let backing = Backing {
                address: self.backing.address + prefix_bytes,
                length: self.backing.length - prefix_bytes,
            };
            self.backing.length = prefix_bytes;
            Ok(Pages { lease:Some(lease), backing })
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
