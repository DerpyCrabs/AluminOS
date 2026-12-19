//! Frame classes and the shared file-cache pool. The inline stacks are also
//! used independently by kernel DMA callers.

use crate::fc_ffi::{Cache, Host, Pin, fc_class, fc_valid};
use crate::page_cache::CleanPageBacking;

/// Base hardware page size (4 KiB).
pub const PAGE_BYTES: usize = 4096;
/// Small folio size (4 KiB = 1 page).
pub const FOLIO_SMALL_BYTES: usize = 4096;
/// Large folio size (64 KiB = 16 contiguous pages, matching `page_cache::FOLIO_BYTES`).
pub const FOLIO_LARGE_BYTES: usize = 64 * 1024;
/// Maximum number of per-CPU magazine slots.
pub const MAX_CPUS: usize = 64;
/// Cached 4 KiB folios per CPU magazine (64 * 4 KiB = 256 KiB).
pub const SMALL_MAG_CAP: usize = 64;
/// Cached 64 KiB folios per CPU magazine (16 * 64 KiB = 1 MiB).
pub const LARGE_MAG_CAP: usize = 16;
/// Batch size transferred between a CPU magazine and a global overflow shard.
pub const SMALL_BATCH: usize = 16;
/// Batch size transferred between a CPU magazine and a global overflow shard.
pub const LARGE_BATCH: usize = 4;
/// Number of cache-line-aligned global overflow shards.
pub const GLOBAL_SHARDS: usize = 8;
/// Cached 4 KiB folios per global overflow shard (8 * 64 * 4 KiB = 2 MiB max).
pub const GLOBAL_SMALL_PER_SHARD: usize = 64;
/// Cached 64 KiB folios per global overflow shard (8 * 16 * 64 KiB = 8 MiB max).
pub const GLOBAL_LARGE_PER_SHARD: usize = 16;

/// Supported page-backed folio size classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolioClass {
    Small4K,
    Large64K,
}

impl FolioClass {
    #[inline]
    pub const fn bytes(self) -> usize {
        match self {
            Self::Small4K => FOLIO_SMALL_BYTES,
            Self::Large64K => FOLIO_LARGE_BYTES,
        }
    }

    #[inline]
    pub const fn pages(self) -> u64 {
        match self {
            Self::Small4K => 1,
            Self::Large64K => 16,
        }
    }

    #[inline]
    pub const fn preferred_align_pages(self) -> u64 {
        match self {
            Self::Small4K => 1,
            Self::Large64K => 16,
        }
    }

    #[inline]
    pub const fn batch_size(self) -> usize {
        match self {
            Self::Small4K => SMALL_BATCH,
            Self::Large64K => LARGE_BATCH,
        }
    }

    /// Select the smallest folio class able to hold `len` bytes.
    #[inline]
    pub const fn for_len(len: usize) -> Option<Self> {
        if len <= FOLIO_SMALL_BYTES {
            Some(Self::Small4K)
        } else if len <= FOLIO_LARGE_BYTES {
            Some(Self::Large64K)
        } else {
            None
        }
    }
}

/// Owned, physically contiguous, 4 KiB-aligned page block stored in the pool.
pub trait PageBlock: Send + Sync + 'static {
    /// Non-zero 4 KiB-aligned base physical address.
    fn phys_addr(&self) -> u64;
    /// Complete page-backed virtual byte slice.
    fn as_bytes(&self) -> &[u8];
    /// Mutable page-backed virtual byte slice (only while uniquely owned).
    fn as_bytes_mut(&mut self) -> &mut [u8];
}

/// Validate physical alignment, non-zero base, non-wrapping span, and exact size.
#[inline]
pub const fn is_valid_page_block(phys: u64, byte_len: usize, class: FolioClass) -> bool {
    phys != 0
        && phys % PAGE_BYTES as u64 == 0
        && byte_len == class.bytes()
        && phys.checked_add(byte_len as u64).is_some()
}

/// Fixed-capacity inline stack of page blocks. Never allocates from the heap.
pub struct Magazine<B, const CAP: usize> {
    slots: [Option<B>; CAP],
    len: usize,
}

impl<B, const CAP: usize> Magazine<B, CAP> {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; CAP],
            len: 0,
        }
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        CAP
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.len >= CAP
    }

    #[inline]
    pub fn pop(&mut self) -> Option<B> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        self.slots[self.len].take()
    }

    #[inline]
    pub fn push(&mut self, block: B) -> Result<(), B> {
        if self.len >= CAP {
            return Err(block);
        }
        self.slots[self.len] = Some(block);
        self.len += 1;
        Ok(())
    }

    /// Pop up to `count.min(N)` items into a stack array without allocating.
    pub fn pop_batch<const N: usize>(&mut self, count: usize) -> ([Option<B>; N], usize) {
        let mut out = [const { None }; N];
        let want = count.min(N).min(self.len);
        let mut taken = 0usize;
        while taken < want {
            if let Some(block) = self.pop() {
                out[taken] = Some(block);
                taken += 1;
            } else {
                break;
            }
        }
        (out, taken)
    }

    /// Push as many items as fit from `batch[..count]`. Returns the number
    /// accepted; remaining items stay in `batch[accepted..count]` for the
    /// caller to drop outside locks.
    pub fn push_batch<const N: usize>(
        &mut self,
        batch: &mut [Option<B>; N],
        count: usize,
    ) -> usize {
        let limit = count.min(N);
        let mut accepted = 0usize;
        while accepted < limit && self.len < CAP {
            if let Some(block) = batch[accepted].take() {
                self.slots[self.len] = Some(block);
                self.len += 1;
                accepted += 1;
            } else {
                break;
            }
        }
        accepted
    }

    /// Remove all cached blocks, returning the count removed.
    pub fn drain_all(&mut self, mut on_block: impl FnMut(B)) -> usize {
        let mut count = 0usize;
        while let Some(block) = self.pop() {
            on_block(block);
            count += 1;
        }
        count
    }
}

/// Cache-line-aligned per-CPU folio magazine caching free 4 KiB and 64 KiB blocks.
#[repr(align(64))]
pub struct CpuMagazine<B> {
    pub small: Magazine<B, SMALL_MAG_CAP>,
    pub large: Magazine<B, LARGE_MAG_CAP>,
}

impl<B> CpuMagazine<B> {
    pub const fn new() -> Self {
        Self {
            small: Magazine::new(),
            large: Magazine::new(),
        }
    }
}

/// Cache-line-aligned global overflow shard shared across CPUs on refill/spill.
#[repr(align(64))]
pub struct GlobalShard<B> {
    pub small: Magazine<B, GLOBAL_SMALL_PER_SHARD>,
    pub large: Magazine<B, GLOBAL_LARGE_PER_SHARD>,
}

impl<B> GlobalShard<B> {
    pub const fn new() -> Self {
        Self {
            small: Magazine::new(),
            large: Magazine::new(),
        }
    }
}

/// Snapshot of folio pool counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    pub small_hits: u64,
    pub large_hits: u64,
    pub small_shard_refills: u64,
    pub large_shard_refills: u64,
    pub small_frame_allocs: u64,
    pub large_frame_allocs: u64,
    pub small_spills: u64,
    pub large_spills: u64,
    pub small_frame_returns: u64,
    pub large_frame_returns: u64,
    pub cached_small: usize,
    pub cached_large: usize,
}

impl<H: Host> Cache<H> {
    /// Hold a private block until the caller returns it to its CPU magazine.
    pub fn alloc_folio(&self, cpu: usize, len: usize, zero: bool) -> Option<Pin<'_, H>> {
        let size = fc_class(len);
        if size == 0 {
            return None;
        }
        let block = self.allocate(cpu, size, zero)?;
        fc_valid(block.phys_addr()?, block.as_bytes().len(), size).then_some(block)
    }

    pub fn pool_stats(&self) -> PoolStats {
        PoolStats {
            small_hits: self.count(0),
            large_hits: self.count(1),
            small_shard_refills: self.count(2),
            large_shard_refills: self.count(3),
            small_frame_allocs: self.count(4),
            large_frame_allocs: self.count(5),
            small_spills: self.count(6),
            large_spills: self.count(7),
            small_frame_returns: self.count(8),
            large_frame_returns: self.count(9),
            cached_small: self.count(10) as usize,
            cached_large: self.count(11) as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{boxed::Box, sync::Arc, vec::Vec};
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    struct FakeFrameState {
        next_phys: AtomicU64,
        live_pages: AtomicUsize,
        total_allocs: AtomicUsize,
    }

    impl FakeFrameState {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                next_phys: AtomicU64::new(0x1000_0000),
                live_pages: AtomicUsize::new(0),
                total_allocs: AtomicUsize::new(0),
            })
        }
    }

    struct SafeFakeBlock {
        phys: u64,
        bytes: Vec<u8>,
        pages: usize,
        state: Arc<FakeFrameState>,
    }

    impl Drop for SafeFakeBlock {
        fn drop(&mut self) {
            self.state
                .live_pages
                .fetch_sub(self.pages, Ordering::Relaxed);
        }
    }

    impl PageBlock for SafeFakeBlock {
        fn phys_addr(&self) -> u64 {
            self.phys
        }
        fn as_bytes(&self) -> &[u8] {
            &self.bytes
        }
        fn as_bytes_mut(&mut self) -> &mut [u8] {
            &mut self.bytes
        }
    }

    fn alloc_safe_block(state: &Arc<FakeFrameState>, class: FolioClass) -> SafeFakeBlock {
        let pages = class.pages() as usize;
        let bytes = class.bytes();
        let align = class.preferred_align_pages() * PAGE_BYTES as u64;
        let phys = loop {
            let cur = state.next_phys.load(Ordering::Relaxed);
            let aligned = (cur + align - 1) & !(align - 1);
            let next = aligned + bytes as u64;
            if state
                .next_phys
                .compare_exchange(cur, next, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                break aligned;
            }
        };
        state.live_pages.fetch_add(pages, Ordering::Relaxed);
        state.total_allocs.fetch_add(1, Ordering::Relaxed);
        SafeFakeBlock {
            phys,
            bytes: alloc::vec![0u8; bytes],
            pages,
            state: Arc::clone(state),
        }
    }

    impl Host for Arc<FakeFrameState> {
        fn acquire(&self, pages: usize, _: usize) -> Option<Box<dyn PageBlock>> {
            let class = FolioClass::for_len(pages * PAGE_BYTES)?;
            Some(Box::new(alloc_safe_block(self, class)))
        }
    }

    #[test]
    fn magazine_alignment_and_per_cpu_hit_reuse() {
        assert!(core::mem::align_of::<CpuMagazine<SafeFakeBlock>>() >= 64);
        assert!(core::mem::align_of::<GlobalShard<SafeFakeBlock>>() >= 64);
        let frames = FakeFrameState::new();
        let pool = Cache::new(frames.clone(), 32 << 20, 0);

        let b1 = pool.alloc_folio(0, FOLIO_LARGE_BYTES, true).unwrap();
        let pa1 = b1.phys_addr().unwrap();
        assert_eq!(pa1 % FOLIO_LARGE_BYTES as u64, 0);
        assert_eq!(b1.as_bytes().len(), FOLIO_LARGE_BYTES);
        assert_eq!(frames.live_pages.load(Ordering::Relaxed), 16);

        drop(b1);
        let b2 = pool.alloc_folio(0, FOLIO_LARGE_BYTES, true).unwrap();
        assert_eq!(b2.phys_addr().unwrap(), pa1);
        assert_eq!(pool.pool_stats().large_hits, 1);
        assert_eq!(pool.pool_stats().large_frame_allocs, 1);
        assert_eq!(frames.total_allocs.load(Ordering::Relaxed), 1);

        // Return to pool and drain -> zero leaked pages!
        drop(b2);
        assert_eq!(pool.drain_pool(false), 1);
        assert_eq!(frames.live_pages.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn spill_to_global_shard_refill_on_other_cpu_and_overflow_release() {
        let frames = FakeFrameState::new();
        let pool = Cache::new(frames.clone(), 32 << 20, 0);

        // Allocate SMALL_MAG_CAP + GLOBAL_SMALL_PER_SHARD + 20 blocks on CPU 2.
        let total = SMALL_MAG_CAP + GLOBAL_SMALL_PER_SHARD + 20;
        let mut held = Vec::with_capacity(total);
        for _ in 0..total {
            let b = pool.alloc_folio(2, PAGE_BYTES, true).unwrap();
            assert_eq!(b.phys_addr().unwrap() % PAGE_BYTES as u64, 0);
            assert_eq!(b.as_bytes().len(), FOLIO_SMALL_BYTES);
            held.push(b);
        }
        assert_eq!(frames.live_pages.load(Ordering::Relaxed), total);
        assert_eq!(pool.pool_stats().small_frame_allocs, total as u64);

        // Free all on CPU 2: fills CPU 2 magazine, spills to shard 2, excess returns to FakeFrameState!
        for b in held {
            drop(b);
        }
        assert!(pool.pool_stats().small_spills >= 1);
        assert!(pool.pool_stats().small_frame_returns > 0);
        let live_after_free = frames.live_pages.load(Ordering::Relaxed);
        assert!(live_after_free <= SMALL_MAG_CAP + GLOBAL_SMALL_PER_SHARD);

        // Allocate on CPU 5 (empty local magazine): refills from global shard with ZERO new frame allocs!
        let allocs_before = frames.total_allocs.load(Ordering::Relaxed);
        let b_peer = pool.alloc_folio(5, PAGE_BYTES, true).unwrap();
        assert_eq!(frames.total_allocs.load(Ordering::Relaxed), allocs_before);
        assert_eq!(pool.pool_stats().small_shard_refills, 1);
        drop(b_peer);

        // Drain everything -> exact 0 live pages (zero leaks)!
        pool.drain_pool(false);
        assert_eq!(frames.live_pages.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn folio_class_selection_and_validation() {
        assert_eq!(FolioClass::for_len(0), Some(FolioClass::Small4K));
        assert_eq!(FolioClass::for_len(4096), Some(FolioClass::Small4K));
        assert_eq!(FolioClass::for_len(4097), Some(FolioClass::Large64K));
        assert_eq!(FolioClass::for_len(65536), Some(FolioClass::Large64K));
        assert_eq!(FolioClass::for_len(65537), None);

        assert!(!is_valid_page_block(0, 4096, FolioClass::Small4K));
        assert!(!is_valid_page_block(0x1001, 4096, FolioClass::Small4K));
        assert!(!is_valid_page_block(0x1000, 8192, FolioClass::Small4K));
        assert!(is_valid_page_block(0x1000, 4096, FolioClass::Small4K));
        assert!(is_valid_page_block(0x10000, 65536, FolioClass::Large64K));
    }
}
