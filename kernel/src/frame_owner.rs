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
    use super::alloc::sync::Arc;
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
    static PREZERO_2M_POOL: spin::Mutex<Vec<ledger::Cached>> = spin::Mutex::new(Vec::new());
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
                    return page.take();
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
            ledger::service_retirements();
            PREZERO_WAKE_PENDING.swap(false, Ordering::AcqRel)
        }
        /// Scrub a single 2 MiB aligned frame into the background pre-zeroed pool
        /// when running on the designated idle scrubber CPU on a high-RAM SMP host.
        /// Never runs while L3 compute cores are active so the LP-E SoC island
        /// stays in C10 and never steals package TDP during active compute.
        pub(crate) fn try_background_scrub_2m(&'static self, cpu: usize, cpus: usize) -> bool {
            ledger::service_retirements();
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
                    q.push(ledger::Cached::new(page));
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
                        q.push(ledger::Cached::new(page));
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
            ledger::acknowledge_local();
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
            let lease = if zero {
                Lease::Exclusive(lease)
            } else {
                let range = lease.range();
                match ledger::Pin::acquire(range) {
                    Ok(Some(pin)) => Lease::Pinned(
                        Arc::new(Pinned {
                            lease: Some(lease),
                            pin: Some(pin),
                        }),
                        range,
                    ),
                    Ok(None) => Lease::Exclusive(lease),
                    Err(Error::InvalidBacking) => {
                        lease.retain();
                        return Err(Error::InvalidBacking);
                    }
                    Err(error) => {
                        with_local_interrupts_masked(|| drop(lease));
                        return Err(error);
                    }
                }
            };
            Ok(Pages {
                lease: Some(lease),
                backing,
            })
        }
    }

    // The device owner must keep Pages through completion or a cancellation
    // fence. A split delays return of the original run until BOTH disjoint
    // slices have been released, without minting any new numeric authority.
    struct Pinned<'a> {
        lease: Option<FrameLease<'a, 0>>,
        pin: Option<ledger::Pin>,
    }

    impl Drop for Pinned<'_> {
        fn drop(&mut self) {
            if !self.pin.take().is_some_and(ledger::Pin::finish) {
                core::mem::forget(self.lease.take());
            }
        }
    }

    enum Lease<'a> {
        Exclusive(FrameLease<'a, 0>),
        Pinned(Arc<Pinned<'a>>, PhysRange),
    }

    /// Exclusive initialized bytes. Slice borrows keep this non-cloneable lease
    /// alive; dropping it returns the allocation only after all borrows end.
    pub struct Pages<'a> {
        lease: Option<Lease<'a>>,
        backing: Backing,
    }
    impl Drop for Pages<'_> {
        fn drop(&mut self) { with_local_interrupts_masked(||drop(self.lease.take())); }
    }
    impl<'a> Pages<'a> {
        /// Numeric projection of this authentic lease; no byte borrow or new ownership.
        pub fn address(&self) -> usize { self.backing.address }
        pub fn range(&self) -> PhysRange {
            match self.lease.as_ref().expect("live page lease") {
                Lease::Exclusive(lease) => lease.range(),
                Lease::Pinned(_, range) => *range,
            }
        }
        /// Split exclusive initialized backing without releasing either part.
        pub fn split_off(&mut self, prefix_pages: u64) -> Result<Pages<'a>, Error> {
            let lease = match self.lease.as_mut().expect("live page lease") {
                Lease::Exclusive(lease) => Lease::Exclusive(with_local_interrupts_masked(|| {
                    lease.split_off(prefix_pages)
                })?),
                Lease::Pinned(owner, range) => {
                    let (head, tail) = split_pinned(*range, prefix_pages)?;
                    *range = head;
                    Lease::Pinned(Arc::clone(owner), tail)
                }
            };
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

fn split_pinned(range: PhysRange, prefix: u64) -> Result<(PhysRange, PhysRange), Error> {
    if prefix == 0 || prefix >= range.page_count() {
        return Err(FrameError::InvalidRequest.into());
    }
    let head =
        PhysRange::new(range.start(), prefix * PAGE_SIZE).map_err(|_| Error::InvalidRange)?;
    let tail = PhysRange::new(head.end(), range.end().get() - head.end().get())
        .map_err(|_| Error::InvalidRange)?;
    Ok((head, tail))
}

fn frame_class(phys: u64, pages: u64) -> (u64, u64) {
    let class = if pages % 512 == 0 && phys % (512 * PAGE_SIZE) == 0 {
        512
    } else if pages % 16 == 0 {
        16
    } else {
        1
    };
    (class, pages / class)
}

// Include staged publishers. A process batch must never detach a sibling
// whose native descriptors are still present or being installed.
fn retirement_scope(active: &[u32], pid: u32, parts: usize) -> Option<bool> {
    let count = active.iter().filter(|&&owner| owner == pid).count();
    (pid != 0 && parts > 0 && parts <= count).then_some(parts == count)
}

fn translation_mask(cpus: usize) -> Option<u64> {
    (1..=64).contains(&cpus).then(|| u64::MAX >> (64 - cpus))
}

#[cfg(test)]
mod ledger_tests {
    use super::*;

    #[test]
    fn frame_classes_preserve_fragments_and_require_huge_alignment() {
        assert_eq!(frame_class(PAGE_SIZE, 17), (1, 17));
        assert_eq!(frame_class(PAGE_SIZE, 512), (16, 32));
        assert_eq!(frame_class(512 * PAGE_SIZE, 1024), (512, 2));
        for start in [PAGE_SIZE, 512 * PAGE_SIZE] {
            for pages in 1..=2048 {
                let (class, units) = frame_class(start, pages);
                assert_eq!(class * units, pages);
            }
        }
    }

    #[test]
    fn pinned_subranges_are_disjoint_and_cover_the_original() {
        let run = PhysRange::new(PhysAddr::new(PAGE_SIZE), 17 * PAGE_SIZE).unwrap();
        assert!(split_pinned(run, 0).is_err());
        assert!(split_pinned(run, 17).is_err());
        let (head, tail) = split_pinned(run, 16).unwrap();
        assert!(!head.overlaps(tail));
        assert_eq!(head.start(), run.start());
        assert_eq!(head.end(), tail.start());
        assert_eq!(tail.end(), run.end());
    }

    #[test]
    fn process_retirement_excludes_other_live_or_unpublished_views() {
        let active = [5, 6, 5, 0, 5];
        assert_eq!(retirement_scope(&active, 5, 2), Some(false));
        assert_eq!(retirement_scope(&active, 5, 3), Some(true));
        assert_eq!(retirement_scope(&active, 6, 1), Some(true));
        assert_eq!(retirement_scope(&active, 5, 4), None);
        assert_eq!(retirement_scope(&active, 0, 1), None);
        assert_eq!(retirement_scope(&active, 7, 0), None);
    }

    #[test]
    fn topology_includes_every_holder_without_shift_overflow() {
        assert_eq!(translation_mask(0), None);
        assert_eq!(translation_mask(1), Some(1));
        assert_eq!(translation_mask(5), Some(31));
        assert_eq!(translation_mask(64), Some(u64::MAX));
        assert_eq!(translation_mask(65), None);
    }
}

/// Physical owners and native reservations stay here. Only the ledger may
/// authorize reuse. No native mapping operation runs under the receipt lock.
#[cfg(not(test))]
pub(crate) mod ledger {
    use super::alloc::sync::Arc;
    use super::*;
    use crate::acpi_host::BootstrapHost;
    use crate::arch::memory::owned::{OwnedReservation, SharedPhysExtent};
    use crate::arch::runtime::{cpu_count, current_cpu_index, with_local_interrupts_masked};
    use crate::derpl_bridge as mf;
    use crate::local_lock::LocalLock;
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    const SLOTS: usize = 1024;
    // The permanent custodian is independent of the creator's process.
    // Win64 handles can outlive that process via inheritance or duplication.
    const CUSTODIAN: u32 = u32::MAX;
    const RW: u32 = 3;

    fn configure() -> Option<u64> {
        let mask = translation_mask(cpu_count())?;
        mf::mf_configure(mask).then_some(mask)
    }

    fn register(phys: u64, pages: u64) -> Option<u64> {
        let (class, units) = frame_class(phys, pages);
        let id = mf::mf_register(phys, class, units);
        (id != 0).then_some(id)
    }

    // Only the last Rust reference closes the root grant, after all view
    // receipts or the DMA completion. Serializing close + pop makes the
    // section receipt unambiguous even when another CPU drops a DMA buffer.
    static CLOSE: LocalLock<()> = LocalLock::new(());
    fn release(frame: u64, grant: u64) -> bool {
        if grant != 0 {
            let closed = CLOSE.with(|_| {
                if !mf::mf_section_close(CUSTODIAN, grant) {
                    return false;
                }
                let receipt = mf::mf_pop_section();
                receipt.section_id == grant && receipt.frame == frame
            });
            if !closed {
                return false;
            }
        }
        mf::mf_unregister(frame)
    }

    // The scrub cache can contain 1024 runs. Reserve only a bounded share
    // of the ledger for quarantined entries and keep overflow in the same
    // exclusive native cache. No page is ever owned by two caches.
    pub(super) struct Cached {
        page: Option<Pages<'static>>,
        frame: u64,
    }

    impl Cached {
        pub(super) fn new(page: Pages<'static>) -> Self {
            let range = page.range();
            let mut cached = Self {
                page: Some(page),
                frame: 0,
            };
            if crate::smp_runtime::admitted()
                && configure().is_some()
                && mf::mf_counts(512).quarantine < 16
            {
                if let Some(frame) = register(range.start().get(), range.page_count()) {
                    if mf::mf_quarantine(frame) {
                        cached.frame = frame;
                    } else if !mf::mf_unregister(frame) {
                        core::mem::forget(cached.page.take());
                    }
                }
            }
            cached
        }

        fn restore(&mut self) -> bool {
            let frame = core::mem::take(&mut self.frame);
            if frame != 0 && !(mf::mf_restore(frame) && mf::mf_unregister(frame)) {
                core::mem::forget(self.page.take());
                return false;
            }
            true
        }

        pub(super) fn take(mut self) -> Result<Pages<'static>, Error> {
            self.restore();
            self.page.take().ok_or(Error::InvalidBacking)
        }
    }

    impl Drop for Cached {
        fn drop(&mut self) {
            self.restore();
        }
    }

    // Hardware transfer buffers and file/ELF caches can live indefinitely.
    // Bound their share to half of the ledger even under sustained I/O.
    static DMA_RUNS: AtomicUsize = AtomicUsize::new(0);

    pub(super) struct Pin {
        frame: u64,
        grant: u64,
        ticket: u64,
    }

    impl Pin {
        pub(super) fn acquire(range: PhysRange) -> Result<Option<Self>, Error> {
            // Do not freeze the bootstrap CPU count before SMP joins. Long
            // lived cache and loader buffers share this allocator. Spill to
            // their original exclusive leases before they starve view slots.
            if !crate::smp_runtime::admitted() {
                return Ok(None);
            }
            configure().ok_or(Error::Capacity)?;
            if DMA_RUNS
                .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                    (n < SLOTS / 4).then_some(n + 1)
                })
                .is_err()
            {
                return Ok(None);
            }
            let Some(frame) = register(range.start().get(), range.page_count()) else {
                DMA_RUNS.fetch_sub(1, Ordering::Release);
                return Err(Error::Capacity);
            };
            let grant = mf::mf_section_create(CUSTODIAN, frame, range.page_count() * PAGE_SIZE, RW);
            let ticket = if grant == 0 { 0 } else { mf::mf_pin(frame) };
            if ticket == 0 {
                if !release(frame, grant) {
                    return Err(Error::InvalidBacking);
                }
                DMA_RUNS.fetch_sub(1, Ordering::Release);
                return Err(Error::Capacity);
            }
            Ok(Some(Self {
                frame,
                grant,
                ticket,
            }))
        }

        pub(super) fn finish(self) -> bool {
            if !mf::mf_unpin(self.ticket) || !release(self.frame, self.grant) {
                return false;
            }
            DMA_RUNS.fetch_sub(1, Ordering::Release);
            true
        }
    }

    pub(crate) struct Extent {
        backing: Option<Arc<SharedPhysExtent>>,
        frame: u64,
        grant: u64,
    }

    impl Extent {
        pub(crate) fn new(pages: Pages<'static>, shared_bytes: Option<u64>) -> Option<Arc<Self>> {
            configure()?;
            if !accounting_balanced() {
                return None;
            }
            let backing = SharedPhysExtent::new_data(pages)?;
            let frame = register(backing.phys_start(), backing.bytes() / PAGE_SIZE)?;
            let mut extent = Self {
                backing: Some(backing),
                frame,
                grant: 0,
            };
            if let Some(size) = shared_bytes {
                let grant = mf::mf_section_create(CUSTODIAN, frame, size, RW);
                if grant == 0 {
                    return None;
                }
                extent.grant = grant;
                let section = mf::mf_section_query(grant);
                if section.section_id != grant
                    || section.frame != frame
                    || section.size_bytes != size
                    || section.max_protect != RW
                {
                    return None;
                }
            }
            Some(Arc::new(extent))
        }

        pub(crate) fn backing(&self) -> &Arc<SharedPhysExtent> {
            self.backing.as_ref().expect("live frame owner")
        }
    }

    impl Drop for Extent {
        fn drop(&mut self) {
            if !release(self.frame, self.grant) {
                core::mem::forget(self.backing.take());
            }
        }
    }

    struct Part {
        _extent: Arc<Extent>,
        record: mf::MfMapping,
    }

    pub(crate) struct View {
        host: &'static BootstrapHost,
        owner: OwnedReservation,
        pid: u32,
        parts: Vec<Part>,
    }

    struct Retirements {
        // One slot per admitted mapping, including unpublished reservations.
        active: [u32; SLOTS],
        pending: [Option<View>; SLOTS],
    }

    static STORE: LocalLock<Retirements> = LocalLock::new(Retirements {
        active: [0; SLOTS],
        pending: [const { None }; SLOTS],
    });
    static REQUEST: AtomicU64 = AtomicU64::new(0);
    static ACK: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

    impl View {
        pub(crate) fn new(host: &'static BootstrapHost, owner: OwnedReservation, pid: u32) -> Self {
            Self {
                host,
                owner,
                pid,
                parts: Vec::new(),
            }
        }

        pub(crate) fn owner(&mut self) -> &mut OwnedReservation {
            &mut self.owner
        }

        pub(crate) fn admit(
            &mut self,
            extent: Arc<Extent>,
            dest: u64,
            offset: u64,
            bytes: u64,
            flags: u32,
        ) -> bool {
            let pid = self.pid;
            if pid == 0 || pid == CUSTODIAN || self.parts.try_reserve(1).is_err() {
                return false;
            }
            let Some(base) = self.owner.address().checked_add(dest) else {
                return false;
            };
            STORE.with(|store| {
                let Some(slot) = store.active.iter_mut().find(|p| **p == 0) else {
                    return false;
                };
                let (id, closed) = if extent.grant == 0 {
                    (mf::mf_map(pid, base, extent.frame, flags), true)
                } else {
                    // The Win64 handle check precedes this operation. Give
                    // the caller only its requested subset for this one map.
                    let grant = mf::mf_section_duplicate(CUSTODIAN, extent.grant, pid, flags);
                    if grant == 0 {
                        return false;
                    }
                    let id = mf::mf_map_view(pid, base, grant, offset, bytes, flags);
                    (id, mf::mf_section_close(pid, grant))
                };
                if id == 0 {
                    return false;
                }
                *slot = pid;
                let record = mf::mf_lookup(id);
                let valid = record.id == id
                    && record.frame == extent.frame
                    && record.section_id == extent.grant
                    && record.owner_pid == pid
                    && record.flags == flags
                    && record.base_va == base
                    && record.phys == extent.backing().phys_start() + offset
                    && record.page_count == bytes.div_ceil(PAGE_SIZE);
                self.parts.push(Part {
                    _extent: Arc::clone(&extent),
                    record,
                });
                valid && closed
            })
        }

        pub(crate) fn retire(mut self) {
            // A poisoned or partially published reservation must retain its
            // independent Arc even if the native commitment vector is dropped.
            let bytes = self.owner.bytes();
            if !self.owner.can_commit(0, bytes) {
                let Ok(retired) = self.host.decommit_owned(&mut self.owner, 0, bytes) else {
                    core::mem::forget(self);
                    return;
                };
                retired.release();
            }
            if self.parts.is_empty() {
                self.finish();
                return;
            }
            let pid = self.pid;
            let queued = STORE.with(|store| {
                let Some(slot) = store.pending.iter_mut().find(|s| s.is_none()) else {
                    core::mem::forget(self);
                    return false;
                };
                // All publishers take STORE. A process batch is safe only
                // when this reservation owns *all* its remaining active maps.
                let Some(last) = retirement_scope(&store.active, pid, self.parts.len()) else {
                    core::mem::forget(self);
                    return false;
                };
                let batch = last.then(|| mf::mf_retire_process(pid));
                let mut epoch = 0;
                for part in &mut self.parts {
                    epoch = batch.unwrap_or_else(|| mf::mf_unmap_begin(part.record.id));
                    if epoch == 0 {
                        core::mem::forget(self);
                        return false;
                    }
                    part.record.tlb_gen = epoch;
                    if let Some(active) = store.active.iter_mut().find(|p| **p == pid) {
                        *active = 0;
                    }
                }
                *slot = Some(self);
                REQUEST.store(epoch, Ordering::Release);
                true
            });
            if queued {
                service_retirements();
                if crate::smp_runtime::admitted() {
                    for cpu in 0..cpu_count() {
                        if ACK[cpu].load(Ordering::Acquire) < REQUEST.load(Ordering::Acquire) {
                            crate::smp_runtime::notify_home(cpu);
                        }
                    }
                }
            }
        }

        fn finish(self) {
            match self.host.retire_reserved(self.owner) {
                Ok(retired) => retired.release(),
                Err(_) => core::mem::forget(self.parts),
            }
        }
    }

    // Each class snapshot covers only registered runs. Never subtract
    // these units from the native free budget a second time.
    fn accounting_balanced() -> bool {
        [1, 16, 512].into_iter().all(|class| {
            let counts = mf::mf_counts(class);
            counts.total_registered
                == counts.free + counts.allocated + counts.pending + counts.quarantine
        })
    }

    // A native range invalidation can exclude sleeping peers. Only the
    // authenticated CPU after a full local catch-up may certify its bit.
    // Backends with broadcast TLBI complete that barrier inside decommit.
    pub(super) fn acknowledge_local() {
        let epoch = REQUEST.load(Ordering::Acquire);
        if epoch == 0 {
            return;
        }
        with_local_interrupts_masked(|| {
            let Some(cpu) = current_cpu_index() else {
                return;
            };
            let Some(ack) = ACK.get(cpu) else { return };
            if ack.load(Ordering::Acquire) < epoch {
                crate::arch::smp::flush_local_tlb();
                if mf::mf_shootdown_ack(1 << cpu, epoch) {
                    ack.store(epoch, Ordering::Release);
                }
            }
        })
    }

    pub(crate) fn service_retirements() {
        if REQUEST.load(Ordering::Acquire) == 0 {
            return;
        }
        acknowledge_local();
        loop {
            let completed = STORE.with(|store| {
                let receipt = mf::mf_pop_reclaimable();
                if receipt.id == 0 {
                    if store.pending.iter().all(Option::is_none) {
                        REQUEST.store(0, Ordering::Release);
                    }
                    return None;
                }
                for slot in &mut store.pending {
                    let Some(view) = slot else { continue };
                    if let Some(part) = view.parts.iter_mut().find(|p| p.record == receipt) {
                        part.record.id = 0;
                        if view.parts.iter().all(|p| p.record.id == 0) {
                            return Some(slot.take());
                        }
                        return Some(None);
                    }
                }
                None
            });
            match completed {
                Some(Some(view)) => view.finish(),
                Some(None) => continue,
                None => break,
            }
        }
    }
}
