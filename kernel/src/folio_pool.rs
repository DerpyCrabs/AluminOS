#![forbid(unsafe_code)]
//! Per-CPU page-backed folio pool (4 KiB and 64 KiB) backed directly by
//! `frame_owner::Frames`, bypassing the global `HEAP` spinlock completely.
//!
//! - Fast path: per-CPU cache-line-aligned `CpuMagazine` (`MAX_CPUS = 64`),
//!   indexed by `arch::runtime::current_cpu_index()` under local IRQ masking.
//! - Overflow / refill path: 8 cache-line-aligned `GlobalShard`s transfer fixed
//!   stack batches without heap allocation; excess pages release back to
//!   `Frames` outside all pool locks.
//! - Every `FolioBuf` holds physically contiguous 4 KiB-aligned HHDM-mapped
//!   `Pages<'static>` and implements:
//!   - `aluminos_block::SharedPages` & `aluminos_block::DmaTarget`
//!   - `aluminos_filesystem::page_cache::CleanPageBacking`
//!
//! ### Integration Points for Parallel Tracks
//! - **Track 5 (`drivers/nvme`)**: implement `BlockDevice::supports_direct_read`
//!   (`true`) and `BlockDevice::try_read_into(sector, dst: DmaPageSpan)` using
//!   `dst.phys_addr()`, `dst.page_count()`, and `dst.page_phys_addr(k)` for
//!   NVMe PRP1/PRP2/PRP-list submission, then call `dst.into_read_buffer()`
//!   upon CQE completion to hand the exact same physical folio to `block::Cache`
//!   and `file_cache` with zero bounce-buffer copy.
//! - **Track 6 (`win64_runtime` / `win64_page_cache`)**: call
//!   `crate::file_cache::try_get_clean_folio(key, folio_idx)` to borrow a clean
//!   folio's `FolioBytes` (`Arc` clone, zero `memcpy`) for `ReadFile` /
//!   `MapViewOfFile`, and allocate 4 KiB / 64 KiB clean folios with
//!   `crate::folio_pool::alloc_64k()` / `alloc_4k()` +
//!   `crate::file_cache::put_clean_folio_bytes_if_gen(...)`.
#![allow(dead_code)]

extern crate alloc;

use alloc::{boxed::Box, sync::Arc};
use aluminos_block::{DmaPageSpan, DmaTarget, Error as BlockError, ReadBuffer, SharedPages};
pub use aluminos_filesystem::folio_pool::{
    FOLIO_LARGE_BYTES, FOLIO_SMALL_BYTES, FolioClass, GLOBAL_SHARDS, LARGE_BATCH, LARGE_MAG_CAP,
    MAX_CPUS, PAGE_BYTES, PoolStats, SMALL_BATCH, SMALL_MAG_CAP,
};
use aluminos_filesystem::folio_pool::{CpuMagazine, GlobalShard, is_valid_page_block};
use aluminos_filesystem::page_cache::{CleanPageBacking, DirtyBuf, DirtyPageBacking, FolioBytes};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, Ordering};
use spin::{Mutex, Once};

use crate::arch::runtime::{current_cpu_index, with_local_interrupts_masked};
use crate::frame_owner::{Frames, Pages};

static FRAMES: Once<&'static Frames> = Once::new();
static PHYS_MEM_BYTES: AtomicU64 = AtomicU64::new(0);

#[repr(align(64))]
struct CpuSlot(Mutex<CpuMagazine<Pages<'static>>>);

impl CpuSlot {
    const fn new() -> Self {
        Self(Mutex::new(CpuMagazine::new()))
    }
}

#[repr(align(64))]
struct ShardSlot(Mutex<GlobalShard<Pages<'static>>>);

impl ShardSlot {
    const fn new() -> Self {
        Self(Mutex::new(GlobalShard::new()))
    }
}

static CPU_SLOTS: [CpuSlot; MAX_CPUS] = [const { CpuSlot::new() }; MAX_CPUS];
static SHARD_SLOTS: [ShardSlot; GLOBAL_SHARDS] = [const { ShardSlot::new() }; GLOBAL_SHARDS];

static STAT_SMALL_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_LARGE_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_SMALL_SHARD_REFILLS: AtomicU64 = AtomicU64::new(0);
static STAT_LARGE_SHARD_REFILLS: AtomicU64 = AtomicU64::new(0);
static STAT_SMALL_FRAME_ALLOCS: AtomicU64 = AtomicU64::new(0);
static STAT_LARGE_FRAME_ALLOCS: AtomicU64 = AtomicU64::new(0);
static STAT_SMALL_SPILLS: AtomicU64 = AtomicU64::new(0);
static STAT_LARGE_SPILLS: AtomicU64 = AtomicU64::new(0);
static STAT_SMALL_FRAME_RETURNS: AtomicU64 = AtomicU64::new(0);
static STAT_LARGE_FRAME_RETURNS: AtomicU64 = AtomicU64::new(0);

/// Bind the permanently retained physical frame owner once during boot.
/// Lazy: allocates zero frames during `init()` so boot frame-availability
/// baselines remain unchanged until callers allocate folios.
pub fn init(frames: &'static Frames) {
    FRAMES.call_once(|| {
        PHYS_MEM_BYTES.store(frames.memory_budget().0, Ordering::Release);
        frames
    });
}

#[inline]
pub fn is_initialized() -> bool {
    FRAMES.get().is_some()
}

/// Total physical RAM budget managed by the frame owner backing page-backed folios.
#[inline]
pub fn physical_memory_bytes() -> Option<u64> {
    let cached = PHYS_MEM_BYTES.load(Ordering::Acquire);
    if cached != 0 {
        return Some(cached);
    }
    let bytes = FRAMES.get()?.memory_budget().0;
    if bytes != 0 {
        PHYS_MEM_BYTES.store(bytes, Ordering::Release);
    }
    Some(bytes)
}

/// Live `(total_bytes, available_bytes)` physical RAM budget, counting
/// reclaimable clean file-cache pages as available (like Linux `MemAvailable`).
pub fn memory_budget() -> Option<(u64, u64)> {
    let (total, free) = FRAMES.get()?.memory_budget();
    let reclaimable = crate::file_cache::stats().clean_bytes as u64;
    let b = crate::derpl_bridge::vf_budget(total, free, reclaimable, 0);
    Some((total, b.available))
}

#[inline]
fn cpu_slot_index() -> usize {
    current_cpu_index().unwrap_or(0) % MAX_CPUS
}

/// Snapshot pool hit/refill/spill/cached statistics across all CPUs and shards.
pub fn stats() -> PoolStats {
    let mut cached_small = 0usize;
    let mut cached_large = 0usize;
    for slot in &CPU_SLOTS {
        with_local_interrupts_masked(|| {
            let mag = slot.0.lock();
            cached_small += mag.small.len();
            cached_large += mag.large.len();
        });
    }
    for shard in &SHARD_SLOTS {
        with_local_interrupts_masked(|| {
            let sh = shard.0.lock();
            cached_small += sh.small.len();
            cached_large += sh.large.len();
        });
    }
    PoolStats {
        small_hits: STAT_SMALL_HITS.load(Ordering::Relaxed),
        large_hits: STAT_LARGE_HITS.load(Ordering::Relaxed),
        small_shard_refills: STAT_SMALL_SHARD_REFILLS.load(Ordering::Relaxed),
        large_shard_refills: STAT_LARGE_SHARD_REFILLS.load(Ordering::Relaxed),
        small_frame_allocs: STAT_SMALL_FRAME_ALLOCS.load(Ordering::Relaxed),
        large_frame_allocs: STAT_LARGE_FRAME_ALLOCS.load(Ordering::Relaxed),
        small_spills: STAT_SMALL_SPILLS.load(Ordering::Relaxed),
        large_spills: STAT_LARGE_SPILLS.load(Ordering::Relaxed),
        small_frame_returns: STAT_SMALL_FRAME_RETURNS.load(Ordering::Relaxed),
        large_frame_returns: STAT_LARGE_FRAME_RETURNS.load(Ordering::Relaxed),
        cached_small,
        cached_large,
    }
}

/// Release all cached folios from every per-CPU magazine and global shard back
/// to `Frames` (e.g., under memory pressure or shutdown verification).
pub fn drain() -> usize {
    let mut returned = 0usize;
    for slot in &CPU_SLOTS {
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                slot.0.lock().small.pop_batch::<SMALL_BATCH>(SMALL_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_SMALL_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                slot.0.lock().large.pop_batch::<LARGE_BATCH>(LARGE_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_LARGE_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
    for shard in &SHARD_SLOTS {
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                shard.0.lock().small.pop_batch::<SMALL_BATCH>(SMALL_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_SMALL_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                shard.0.lock().large.pop_batch::<LARGE_BATCH>(LARGE_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_LARGE_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
    let mega = with_local_interrupts_masked(|| core::mem::take(&mut *MEGA_POOL.lock()));
    returned += mega.len();
    drop(mega);
    returned
}

/// Non-blocking drain of cached folios from unlocked per-CPU magazines and
/// global shards back to `Frames` under physical memory pressure.
pub fn try_drain() -> usize {
    let mut returned = 0usize;
    for slot in &CPU_SLOTS {
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                let Some(mut guard) = slot.0.try_lock() else {
                    return ([const { None }; SMALL_BATCH], 0);
                };
                guard.small.pop_batch::<SMALL_BATCH>(SMALL_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_SMALL_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                let Some(mut guard) = slot.0.try_lock() else {
                    return ([const { None }; LARGE_BATCH], 0);
                };
                guard.large.pop_batch::<LARGE_BATCH>(LARGE_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_LARGE_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
    for shard in &SHARD_SLOTS {
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                let Some(mut guard) = shard.0.try_lock() else {
                    return ([const { None }; SMALL_BATCH], 0);
                };
                guard.small.pop_batch::<SMALL_BATCH>(SMALL_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_SMALL_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
        loop {
            let (batch, count) = with_local_interrupts_masked(|| {
                let Some(mut guard) = shard.0.try_lock() else {
                    return ([const { None }; LARGE_BATCH], 0);
                };
                guard.large.pop_batch::<LARGE_BATCH>(LARGE_BATCH)
            });
            if count == 0 {
                break;
            }
            drop(batch);
            returned += count;
            STAT_LARGE_FRAME_RETURNS.fetch_add(count as u64, Ordering::Relaxed);
        }
    }
    let mega = with_local_interrupts_masked(|| {
        MEGA_POOL
            .try_lock()
            .map(|mut guard| core::mem::take(&mut *guard))
            .unwrap_or_default()
    });
    returned += mega.len();
    drop(mega);
    returned
}

fn alloc_from_frames(class: FolioClass) -> Option<Pages<'static>> {
    let frames = *FRAMES.get()?;
    let pages = class.pages();
    let preferred = class.preferred_align_pages();
    let lease = match frames.allocate(pages, preferred) {
        Ok(p) => p,
        Err(_) if preferred > 1 => frames.allocate(pages, 1).ok()?,
        Err(_) => return None,
    };
    let phys = lease.range().start().get();
    if !is_valid_page_block(phys, lease.as_bytes().len(), class) {
        return None;
    }
    match class {
        FolioClass::Small4K => {
            STAT_SMALL_FRAME_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        FolioClass::Large64K => {
            STAT_LARGE_FRAME_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
    }
    Some(lease)
}

fn pop_pages(class: FolioClass, zero_on_reuse: bool) -> Option<Pages<'static>> {
    let cpu = cpu_slot_index();
    let base_shard = cpu % GLOBAL_SHARDS;

    match class {
        FolioClass::Small4K => {
            let hit = with_local_interrupts_masked(|| CPU_SLOTS[cpu].0.lock().small.pop());
            if let Some(mut pages) = hit {
                STAT_SMALL_HITS.fetch_add(1, Ordering::Relaxed);
                if zero_on_reuse {
                    pages.as_bytes_mut().fill(0);
                }
                return Some(pages);
            }
            for step in 0..GLOBAL_SHARDS {
                let s = (base_shard + step) % GLOBAL_SHARDS;
                let (mut batch, count) = with_local_interrupts_masked(|| {
                    SHARD_SLOTS[s].0.lock().small.pop_batch::<SMALL_BATCH>(SMALL_BATCH)
                });
                if count > 0 {
                    STAT_SMALL_SHARD_REFILLS.fetch_add(1, Ordering::Relaxed);
                    let mut first = batch[0].take().unwrap();
                    if count > 1 {
                        let _ = with_local_interrupts_masked(|| {
                            let mut mag = CPU_SLOTS[cpu].0.lock();
                            for item in batch.iter_mut().take(count).skip(1) {
                                if let Some(p) = item.take() {
                                    if let Err(overflow) = mag.small.push(p) {
                                        *item = Some(overflow);
                                        break;
                                    }
                                }
                            }
                        });
                    }
                    // Any unaccepted items in `batch` drop here outside all locks.
                    drop(batch);
                    if zero_on_reuse {
                        first.as_bytes_mut().fill(0);
                    }
                    return Some(first);
                }
            }
            // Fresh frames from `Frames::allocate` are already zeroed.
            alloc_from_frames(FolioClass::Small4K)
        }
        FolioClass::Large64K => {
            let hit = with_local_interrupts_masked(|| CPU_SLOTS[cpu].0.lock().large.pop());
            if let Some(mut pages) = hit {
                STAT_LARGE_HITS.fetch_add(1, Ordering::Relaxed);
                if zero_on_reuse {
                    pages.as_bytes_mut().fill(0);
                }
                return Some(pages);
            }
            for step in 0..GLOBAL_SHARDS {
                let s = (base_shard + step) % GLOBAL_SHARDS;
                let (mut batch, count) = with_local_interrupts_masked(|| {
                    SHARD_SLOTS[s].0.lock().large.pop_batch::<LARGE_BATCH>(LARGE_BATCH)
                });
                if count > 0 {
                    STAT_LARGE_SHARD_REFILLS.fetch_add(1, Ordering::Relaxed);
                    let mut first = batch[0].take().unwrap();
                    if count > 1 {
                        let _ = with_local_interrupts_masked(|| {
                            let mut mag = CPU_SLOTS[cpu].0.lock();
                            for item in batch.iter_mut().take(count).skip(1) {
                                if let Some(p) = item.take() {
                                    if let Err(overflow) = mag.large.push(p) {
                                        *item = Some(overflow);
                                        break;
                                    }
                                }
                            }
                        });
                    }
                    drop(batch);
                    if zero_on_reuse {
                        first.as_bytes_mut().fill(0);
                    }
                    return Some(first);
                }
            }
            alloc_from_frames(FolioClass::Large64K)
        }
    }
}

fn free_pages(class: FolioClass, pages: Pages<'static>) {
    let cpu = cpu_slot_index();
    let shard = cpu % GLOBAL_SHARDS;
    match class {
        FolioClass::Small4K => {
            let spill = with_local_interrupts_masked(|| {
                let mut mag = CPU_SLOTS[cpu].0.lock();
                match mag.small.push(pages) {
                    Ok(()) => None,
                    Err(overflow) => {
                        let (batch, count) = mag.small.pop_batch::<SMALL_BATCH>(SMALL_BATCH);
                        let _ = mag.small.push(overflow);
                        Some((batch, count))
                    }
                }
            });
            if let Some((mut batch, count)) = spill {
                STAT_SMALL_SPILLS.fetch_add(1, Ordering::Relaxed);
                let accepted = with_local_interrupts_masked(|| {
                    SHARD_SLOTS[shard].0.lock().small.push_batch(&mut batch, count)
                });
                let returned = count.saturating_sub(accepted);
                if returned > 0 {
                    STAT_SMALL_FRAME_RETURNS.fetch_add(returned as u64, Ordering::Relaxed);
                }
                // Excess items drop outside all pool locks, returning to `Frames`.
                drop(batch);
            }
        }
        FolioClass::Large64K => {
            let spill = with_local_interrupts_masked(|| {
                let mut mag = CPU_SLOTS[cpu].0.lock();
                match mag.large.push(pages) {
                    Ok(()) => None,
                    Err(overflow) => {
                        let (batch, count) = mag.large.pop_batch::<LARGE_BATCH>(LARGE_BATCH);
                        let _ = mag.large.push(overflow);
                        Some((batch, count))
                    }
                }
            });
            if let Some((mut batch, count)) = spill {
                STAT_LARGE_SPILLS.fetch_add(1, Ordering::Relaxed);
                let accepted = with_local_interrupts_masked(|| {
                    SHARD_SLOTS[shard].0.lock().large.push_batch(&mut batch, count)
                });
                let returned = count.saturating_sub(accepted);
                if returned > 0 {
                    STAT_LARGE_FRAME_RETURNS.fetch_add(returned as u64, Ordering::Relaxed);
                }
                drop(batch);
            }
        }
    }
}

/// Allocate a zero-initialized 4 KiB page-aligned folio off the global heap.
pub fn alloc_4k() -> Option<FolioBuf> {
    let pages = pop_pages(FolioClass::Small4K, true)?;
    Some(FolioBuf {
        pages: Some(pages),
        class: FolioClass::Small4K,
        len: FOLIO_SMALL_BYTES,
    })
}

/// Allocate a zero-initialized 64 KiB physically contiguous, page-aligned folio
/// off the global heap.
pub fn alloc_64k() -> Option<FolioBuf> {
    let pages = pop_pages(FolioClass::Large64K, true)?;
    Some(FolioBuf {
        pages: Some(pages),
        class: FolioClass::Large64K,
        len: FOLIO_LARGE_BYTES,
    })
}

/// Allocate a 4 KiB or 64 KiB folio whose recycled bytes are not re-zeroed,
/// intended for direct full-span DMA reads (`BlockDevice::try_read_into`) that
/// overwrite every sector before exposing the buffer.
pub fn alloc_for_dma(class: FolioClass) -> Option<FolioBuf> {
    let pages = pop_pages(class, false)?;
    Some(FolioBuf {
        pages: Some(pages),
        class,
        len: class.bytes(),
    })
}

/// Allocate the smallest zero-initialized folio class covering `len` bytes
/// (`<= 64 KiB`) and set its logical length to `len`.
pub fn alloc_for_len(len: usize) -> Option<FolioBuf> {
    let class = FolioClass::for_len(len)?;
    let pages = pop_pages(class, true)?;
    Some(FolioBuf {
        pages: Some(pages),
        class,
        len,
    })
}

/// Page-aligned physical folio allocated from `Frames` via the per-CPU magazine
/// pool. Can be shared via `Arc<FolioBuf>`, cached directly in `file_cache`
/// (`FolioBytes::Pages`), or handed directly to DMA transports (`DmaPageSpan`).
///
/// Dropping the last owner returns its physical pages to the local CPU magazine.
pub struct FolioBuf {
    pages: Option<Pages<'static>>,
    class: FolioClass,
    len: usize,
}

impl Drop for FolioBuf {
    fn drop(&mut self) {
        if let Some(pages) = self.pages.take() {
            free_pages(self.class, pages);
        }
    }
}

impl Deref for FolioBuf {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl DerefMut for FolioBuf {
    #[inline]
    fn deref_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }
}

impl AsRef<[u8]> for FolioBuf {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl FolioBuf {
    /// Non-zero, 4 KiB page-aligned base physical address of this folio.
    #[inline]
    pub fn phys_addr(&self) -> u64 {
        self.pages
            .as_ref()
            .expect("live FolioBuf")
            .range()
            .start()
            .get()
    }

    /// Size class (`Small4K` or `Large64K`).
    #[inline]
    pub fn class(&self) -> FolioClass {
        self.class
    }

    /// Backing capacity in bytes (`4096` or `65536`).
    #[inline]
    pub fn capacity(&self) -> usize {
        self.class.bytes()
    }

    /// Active logical byte length (`<= capacity()`).
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Update logical length (`<= capacity()`). Returns `false` if out of bounds.
    #[inline]
    pub fn set_len(&mut self, new_len: usize) -> bool {
        if new_len > self.capacity() {
            return false;
        }
        self.len = new_len;
        true
    }

    /// Shrink logical length without releasing backing pages.
    #[inline]
    pub fn truncate(&mut self, new_len: usize) {
        self.len = self.len.min(new_len);
    }

    /// Immutable virtual byte slice over `[0..len)`.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.pages.as_ref().expect("live FolioBuf").as_bytes()[..self.len]
    }

    /// Mutable virtual byte slice over `[0..len)`.
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.pages.as_mut().expect("live FolioBuf").as_bytes_mut()[..self.len]
    }

    /// Full backing byte slice (`4 KiB` or `64 KiB`), regardless of logical `len`.
    #[inline]
    pub fn full_slice(&self) -> &[u8] {
        self.pages.as_ref().expect("live FolioBuf").as_bytes()
    }

    /// Full mutable backing byte slice (`4 KiB` or `64 KiB`).
    #[inline]
    pub fn full_slice_mut(&mut self) -> &mut [u8] {
        self.pages.as_mut().expect("live FolioBuf").as_bytes_mut()
    }

    /// Share this folio via `Arc<FolioBuf>` with zero payload copy.
    #[inline]
    pub fn into_arc(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Promote directly into `file_cache::FolioBytes::Pages` with zero copy.
    #[inline]
    pub fn into_folio_bytes(self) -> FolioBytes {
        let backing: Arc<dyn CleanPageBacking> = Arc::new(self);
        FolioBytes::Pages(backing)
    }

    /// Hand exclusive ownership of `[0..byte_len)` as a direct DMA read target
    /// for `BlockDevice::try_read_into`. `byte_len` must be a non-empty multiple
    /// of 512 bytes and `<= capacity()`.
    pub fn into_dma_span(mut self, byte_len: usize) -> Result<DmaPageSpan, BlockError> {
        if byte_len > self.capacity() {
            return Err(BlockError::Bounds);
        }
        self.len = byte_len;
        DmaPageSpan::new(Box::new(self), byte_len)
    }
}

impl SharedPages for FolioBuf {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.as_slice()
    }

    #[inline]
    fn capacity_bytes(&self) -> usize {
        self.capacity()
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        Some(self.phys_addr())
    }
}

impl DmaTarget for FolioBuf {
    #[inline]
    fn dma_phys_addr(&self) -> u64 {
        self.phys_addr()
    }

    #[inline]
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.as_mut_slice()
    }

    fn into_shared(self: Box<Self>) -> Arc<dyn SharedPages> {
        let arc: Arc<Self> = Arc::from(self);
        arc
    }
}

impl CleanPageBacking for FolioBuf {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.as_slice()
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        Some(self.phys_addr())
    }
}

/// Zero-copy adapter allowing any completed `aluminos_block::ReadBuffer`
/// (direct DMA page-backed or sliced clean block-cache view) to sit directly
/// inside `file_cache` as `FolioBytes::Pages` without copying payload bytes.
pub struct ReadBufferPages {
    buffer: ReadBuffer,
}

impl CleanPageBacking for ReadBufferPages {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.buffer.as_ref()
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        self.buffer.phys_addr()
    }
}

/// Convert a `ReadBuffer` into `FolioBytes`. Page-backed DMA buffers (NVMe)
/// transfer with zero copy; heap-backed buffers (e.g. VirtIO-blk) are promoted
/// into `folio_pool` physical frames so `file_cache` never pins kernel heap.
pub fn read_buffer_to_folio_bytes(buffer: ReadBuffer) -> FolioBytes {
    if !buffer.is_page_backed() {
        let bytes = buffer.as_ref();
        if !bytes.is_empty()
            && let Some(class) = FolioClass::for_len(bytes.len())
            && let Some(mut fb) = alloc_for_dma(class)
            && fb.set_len(bytes.len())
        {
            fb.as_mut_slice().copy_from_slice(bytes);
            return fb.into_folio_bytes();
        }
        if let Some(shared) = buffer.shared_vec() {
            if buffer.backing_range() == (0..shared.len()) {
                return FolioBytes::Heap(shared);
            }
        }
    }
    FolioBytes::Pages(Arc::new(ReadBufferPages { buffer }))
}

/// Recycled 1 MiB (`256 * 4 KiB`) physically contiguous DMA page buffers so
/// streaming 1 MiB NVMe direct-PRP reads and dirty writeback runs never pay
/// `Frames::allocate` zeroing (`memset(1 MiB)`) or touch the global `HEAP`.
const MEGA_BYTES: usize = 1024 * 1024;
const MEGA_POOL_CAP: usize = 256;
static MEGA_POOL: spin::Mutex<alloc::vec::Vec<Pages<'static>>> =
    spin::Mutex::new(alloc::vec::Vec::new());

/// Mutable 1 MiB physically contiguous page buffer backing coalesced dirty
/// writes in `file_cache`. On `into_clean()`, freezes zero-copy into
/// `FolioBytes::Pages` and flows straight into NVMe Direct-PRP writes.
/// Dropping the last reference recycles its pages into `MEGA_POOL`.
struct DirtyMegaPages {
    pages: Option<Pages<'static>>,
    len: usize,
}

impl Drop for DirtyMegaPages {
    fn drop(&mut self) {
        if let Some(pages) = self.pages.take() {
            if pages.as_bytes().len() == MEGA_BYTES {
                let overflow = with_local_interrupts_masked(|| {
                    let mut pool = MEGA_POOL.lock();
                    if pool.len() < MEGA_POOL_CAP && pool.try_reserve(1).is_ok() {
                        pool.push(pages);
                        None
                    } else {
                        Some(pages)
                    }
                });
                drop(overflow);
            }
        }
    }
}

impl DirtyPageBacking for DirtyMegaPages {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.pages.as_ref().expect("live DirtyMegaPages").as_bytes()[..self.len]
    }

    #[inline]
    fn capacity_bytes_mut(&mut self) -> &mut [u8] {
        self.pages
            .as_mut()
            .expect("live DirtyMegaPages")
            .as_bytes_mut()
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }

    #[inline]
    fn capacity(&self) -> usize {
        MEGA_BYTES
    }

    #[inline]
    fn set_len(&mut self, len: usize) {
        self.len = len.min(MEGA_BYTES);
    }

    fn into_clean(self: Box<Self>) -> Arc<dyn CleanPageBacking> {
        let arc: Arc<Self> = Arc::from(self);
        arc
    }
}

impl CleanPageBacking for DirtyMegaPages {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.pages.as_ref().expect("live DirtyMegaPages").as_bytes()[..self.len]
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        Some(
            self.pages
                .as_ref()
                .expect("live DirtyMegaPages")
                .range()
                .start()
                .get(),
        )
    }
}

/// Allocate a physically contiguous 1 MiB page-backed dirty buffer from
/// `MEGA_POOL` / `Frames::allocate_for_dma` for `file_cache` streaming writes.
pub fn alloc_dirty_buf(cap: usize) -> Option<DirtyBuf> {
    if cap == 0 || cap > MEGA_BYTES {
        return None;
    }
    let recycled = with_local_interrupts_masked(|| MEGA_POOL.lock().pop());
    let pages = match recycled {
        Some(p) => p,
        None => {
            let frames = *FRAMES.get()?;
            frames
                .allocate_for_dma((MEGA_BYTES / PAGE_BYTES) as u64, 1)
                .ok()?
        }
    };
    let phys = pages.range().start().get();
    if phys == 0
        || phys % PAGE_BYTES as u64 != 0
        || pages.as_bytes().len() != MEGA_BYTES
        || phys.checked_add(MEGA_BYTES as u64).is_none()
    {
        return None;
    }
    Some(DirtyBuf::Pages(Box::new(DirtyMegaPages {
        pages: Some(pages),
        len: 0,
    })))
}

struct CleanBackingSharedPages(Arc<dyn CleanPageBacking>);

impl SharedPages for CleanBackingSharedPages {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    #[inline]
    fn capacity_bytes(&self) -> usize {
        self.0.as_bytes().len()
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        self.0.phys_addr()
    }
}

/// Convert a `file_cache::FolioBytes` writeback run into `aluminos_ext4::owner::WriteBytes`
/// with zero payload copy, preserving physical page backing for NVMe Direct-PRP writes.
pub fn folio_bytes_to_write_bytes(fb: &FolioBytes) -> aluminos_ext4::owner::WriteBytes {
    match fb {
        FolioBytes::Heap(arc) => aluminos_ext4::owner::WriteBytes::Shared(Arc::clone(arc)),
        FolioBytes::Pages(backing) => {
            if backing.phys_addr().is_some() {
                let shared: Arc<dyn SharedPages> =
                    Arc::new(CleanBackingSharedPages(Arc::clone(backing)));
                aluminos_ext4::owner::WriteBytes::Buffer(ReadBuffer::from_shared_pages(shared))
            } else {
                aluminos_ext4::owner::WriteBytes::Owned(backing.as_bytes().to_vec())
            }
        }
    }
}

/// Exact-sized physically contiguous page span allocated directly from `Frames`
/// (or recycled through `MEGA_POOL` for 1 MiB spans) for multi-page direct-PRP
/// NVMe reads outside the 4 KiB / 64 KiB magazine classes.
struct ContigDmaPages {
    pages: Option<Pages<'static>>,
    len: usize,
    recycle_mega: bool,
}

impl Drop for ContigDmaPages {
    fn drop(&mut self) {
        if let Some(pages) = self.pages.take() {
            if self.recycle_mega && pages.as_bytes().len() == MEGA_BYTES {
                let overflow = with_local_interrupts_masked(|| {
                    let mut pool = MEGA_POOL.lock();
                    if pool.len() < MEGA_POOL_CAP && pool.try_reserve(1).is_ok() {
                        pool.push(pages);
                        None
                    } else {
                        Some(pages)
                    }
                });
                drop(overflow);
            }
        }
    }
}

impl SharedPages for ContigDmaPages {
    #[inline]
    fn as_bytes(&self) -> &[u8] {
        &self.pages.as_ref().expect("live ContigDmaPages").as_bytes()[..self.len]
    }

    #[inline]
    fn capacity_bytes(&self) -> usize {
        self.pages.as_ref().expect("live ContigDmaPages").as_bytes().len()
    }

    #[inline]
    fn phys_addr(&self) -> Option<u64> {
        Some(self.pages.as_ref().expect("live ContigDmaPages").range().start().get())
    }
}

impl DmaTarget for ContigDmaPages {
    #[inline]
    fn dma_phys_addr(&self) -> u64 {
        self.pages.as_ref().expect("live ContigDmaPages").range().start().get()
    }

    #[inline]
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.pages.as_mut().expect("live ContigDmaPages").as_bytes_mut()[..self.len]
    }

    fn into_shared(self: Box<Self>) -> Arc<dyn SharedPages> {
        let arc: Arc<Self> = Arc::from(self);
        arc
    }
}

/// Allocate a 4 KiB-aligned direct-DMA target span for `sectors` 512-byte
/// sectors (`sectors % 8 == 0`, up to 1 MiB / 2048 sectors).
///
/// - 4 KiB (`8` sectors) and 64 KiB (`128` sectors) come from the lock-free
///   per-CPU `folio_pool` magazines with zero re-zeroing overhead.
/// - 1 MiB (`2048` sectors) reuses physically contiguous spans from `MEGA_POOL`
///   without re-zeroing before NVMe DMA overwrites every byte.
/// - Other page-aligned spans (`16..2048` sectors) allocate exact contiguous
///   pages from `Frames`, bypassing the global kernel `HEAP` and NVMe bounce
///   buffers completely.
pub fn try_alloc_dma_span(sectors: u32) -> Option<DmaPageSpan> {
    if sectors == 0 || sectors % 8 != 0 || sectors > 2048 {
        return None;
    }
    let bytes = (sectors as usize).checked_mul(aluminos_block::SECTOR_BYTES)?;
    match bytes {
        FOLIO_SMALL_BYTES => alloc_for_dma(FolioClass::Small4K)?
            .into_dma_span(bytes)
            .ok(),
        FOLIO_LARGE_BYTES => alloc_for_dma(FolioClass::Large64K)?
            .into_dma_span(bytes)
            .ok(),
        MEGA_BYTES => {
            let recycled = with_local_interrupts_masked(|| MEGA_POOL.lock().pop());
            let pages = match recycled {
                Some(p) => p,
                None => {
                    let frames = *FRAMES.get()?;
                    frames.allocate_for_dma((MEGA_BYTES / PAGE_BYTES) as u64, 1).ok()?
                }
            };
            let phys = pages.range().start().get();
            if phys == 0
                || phys % PAGE_BYTES as u64 != 0
                || pages.as_bytes().len() != MEGA_BYTES
                || phys.checked_add(MEGA_BYTES as u64).is_none()
            {
                return None;
            }
            DmaPageSpan::new(
                Box::new(ContigDmaPages {
                    pages: Some(pages),
                    len: MEGA_BYTES,
                    recycle_mega: true,
                }),
                MEGA_BYTES,
            )
            .ok()
        }
        _ => {
            let frames = *FRAMES.get()?;
            let page_count = (bytes / PAGE_BYTES) as u64;
            let pages = frames.allocate_for_dma(page_count, 1).ok()?;
            let phys = pages.range().start().get();
            if phys == 0
                || phys % PAGE_BYTES as u64 != 0
                || pages.as_bytes().len() != bytes
                || phys.checked_add(bytes as u64).is_none()
            {
                return None;
            }
            DmaPageSpan::new(
                Box::new(ContigDmaPages {
                    pages: Some(pages),
                    len: bytes,
                    recycle_mega: false,
                }),
                bytes,
            )
            .ok()
        }
    }
}
