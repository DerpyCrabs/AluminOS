//! Unified inode-keyed file page cache and asynchronous writeback policy engine.
//!
//! Shared across all personalities (native ext4, libc, Win64) via the kernel's
//! 64-way sharded `kernel/src/file_cache.rs` wrapper. Keyed by `(mount, inode)`
//! rather than path so renames, hardlinks, and concurrent handles stay coherent
//! without path-based invalidation races.
extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use crate::{Error, xarray::XArray};

/// Folio granularity for positional clean reads (64 KiB).
pub const FOLIO_BYTES: usize = 64 * 1024;
/// Number of independent shards for lock-free-copy parallel scaling.
pub const NUM_SHARDS: usize = 64;
/// Maximum single clean file eligible for whole-file heap `Arc` caching (8 MiB).
/// Larger files stream through folio-pool `clean_folios` outside the kernel heap.
pub const MAX_WHOLE_CLEAN_BYTES: usize = 8 * 1024 * 1024;

/// Default background writeback threshold (128 MiB).
pub const DEFAULT_BG_THRESHOLD: usize = 128 * 1024 * 1024;
/// Default dirty hard limit where writers throttle (256 MiB).
pub const DEFAULT_HARD_LIMIT: usize = 256 * 1024 * 1024;
/// Default clean cache upper limit (128 MiB).
pub const DEFAULT_CLEAN_LIMIT: usize = 128 * 1024 * 1024;
/// Default clean cache eviction target (96 MiB).
pub const DEFAULT_CLEAN_TARGET: usize = 96 * 1024 * 1024;
/// Default dirty age before background writeback expires a dirty inode (5 s).
pub const DEFAULT_DIRTY_EXPIRE_NS: u64 = 5_000_000_000;
/// Default owner writeback scan interval (1 s).
pub const DEFAULT_WRITEBACK_INTERVAL_NS: u64 = 1_000_000_000;
/// Maximum bytes extracted per inode per writeback pass (4 MiB = ext4 MAX_WRITE_BYTES).
pub const DEFAULT_PER_INODE_PASS_BYTES: usize = 4 * 1024 * 1024;

/// Bit 31 marks a virtual (deferred write-back) inode that exists in the VFS
/// namespace cache and page cache prior to on-disk ext4 allocation.
pub const VIRTUAL_INODE_BIT: u32 = 0x8000_0000;

/// Returns `true` if `inode` is a virtual (deferred write-back) inode number.
#[inline]
pub const fn is_virtual_inode(inode: u32) -> bool {
    (inode & VIRTUAL_INODE_BIT) != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InodeKey {
    pub mount: u64,
    pub inode: u32,
}

impl InodeKey {
    #[inline]
    pub const fn new(mount: u64, inode: u32) -> Self {
        Self { mount, inode }
    }

    #[inline]
    pub const fn shard_index(self) -> usize {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        h ^= self.mount;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        h ^= self.inode as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        ((h ^ (h >> 32)) as usize) & (NUM_SHARDS - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub bg_threshold: usize,
    pub hard_limit: usize,
    pub clean_limit: usize,
    pub clean_target: usize,
    pub dirty_expire_ns: u64,
    pub writeback_interval_ns: u64,
    pub per_inode_pass_bytes: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            bg_threshold: DEFAULT_BG_THRESHOLD,
            hard_limit: DEFAULT_HARD_LIMIT,
            clean_limit: DEFAULT_CLEAN_LIMIT,
            clean_target: DEFAULT_CLEAN_TARGET,
            dirty_expire_ns: DEFAULT_DIRTY_EXPIRE_NS,
            writeback_interval_ns: DEFAULT_WRITEBACK_INTERVAL_NS,
            per_inode_pass_bytes: DEFAULT_PER_INODE_PASS_BYTES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WritebackPlan {
    pub key: InodeKey,
    pub ext4_gen: Option<u32>,
    pub pre_truncate: Option<u64>,
    pub runs: Vec<(u64, FolioBytes)>,
    pub final_size: Option<u64>,
    pub taken_bytes: usize,
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
}

impl WritebackPlan {
    pub fn is_empty(&self) -> bool {
        self.pre_truncate.is_none() && self.runs.is_empty() && self.final_size.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadResult {
    pub bytes: usize,
    pub hit: bool,
    pub generation: u64,
    pub logical_size: Option<u64>,
    pub has_dirty: bool,
}

/// Immutable page-backed clean folio storage (implemented by `kernel::folio_pool::FolioBuf`
/// and shared DMA `ReadBuffer` adapters so clean folios bypass the global heap lock).
pub trait CleanPageBacking: Send + Sync {
    /// Logical byte slice of this folio (`<= FOLIO_BYTES`).
    fn as_bytes(&self) -> &[u8];
    /// Base physical address if backed by physically contiguous pages.
    fn phys_addr(&self) -> Option<u64> {
        None
    }
}

/// Mutable page-backed dirty buffer (implemented by `kernel::folio_pool`
/// 1 MiB contiguous DMA frames so streaming writes bypass the global heap
/// allocator and flow zero-copy into NVMe Direct-PRP writes).
pub trait DirtyPageBacking: Send + Sync {
    /// Active initialized bytes `[0..len())`.
    fn as_bytes(&self) -> &[u8];
    /// Full mutable backing slice `[0..capacity())`.
    fn capacity_bytes_mut(&mut self) -> &mut [u8];
    /// Current logical byte length (`<= capacity()`).
    fn len(&self) -> usize;
    /// Backing capacity in bytes.
    fn capacity(&self) -> usize;
    /// Update logical byte length (`<= capacity()`).
    fn set_len(&mut self, len: usize);
    /// Freeze exclusive mutable ownership into an immutable `CleanPageBacking`
    /// covering `[0..len())` with zero payload copy.
    fn into_clean(self: alloc::boxed::Box<Self>) -> Arc<dyn CleanPageBacking>;
}

/// Dirty extent buffer: either a heap `Vec<u8>` or physically contiguous
/// DMA-capable pages (`Box<dyn DirtyPageBacking>`).
pub enum DirtyBuf {
    Heap(Vec<u8>),
    Pages(alloc::boxed::Box<dyn DirtyPageBacking>),
}

impl DirtyBuf {
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Self::Heap(v) => v.as_slice(),
            Self::Pages(p) => p.as_bytes(),
        }
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        match self {
            Self::Heap(v) => v.as_mut_slice(),
            Self::Pages(p) => {
                let len = p.len();
                &mut p.capacity_bytes_mut()[..len]
            }
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Heap(v) => v.len(),
            Self::Pages(p) => p.len(),
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        match self {
            Self::Heap(v) => v.capacity(),
            Self::Pages(p) => p.capacity(),
        }
    }

    #[inline]
    pub fn truncate(&mut self, new_len: usize) {
        match self {
            Self::Heap(v) => v.truncate(new_len),
            Self::Pages(p) => {
                if new_len < p.len() {
                    p.set_len(new_len);
                }
            }
        }
    }

    #[inline]
    pub fn append_in_place(&mut self, data: &[u8]) -> bool {
        match self {
            Self::Heap(v) => {
                v.extend_from_slice(data);
                true
            }
            Self::Pages(p) => {
                let len = p.len();
                let new_len = len.saturating_add(data.len());
                if new_len > p.capacity() {
                    return false;
                }
                p.capacity_bytes_mut()[len..new_len].copy_from_slice(data);
                p.set_len(new_len);
                true
            }
        }
    }

    #[inline]
    pub fn into_folio_bytes(self) -> FolioBytes {
        match self {
            Self::Heap(v) => FolioBytes::Heap(Arc::new(v)),
            Self::Pages(p) => FolioBytes::Pages(p.into_clean()),
        }
    }
}

impl core::ops::Deref for DirtyBuf {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

/// Zero-copy shared backing for a cached clean folio: either a heap `Arc<Vec<u8>>`
/// or page-aligned physical frames (`Arc<dyn CleanPageBacking>`).
#[derive(Clone)]
pub enum FolioBytes {
    Heap(Arc<Vec<u8>>),
    Pages(Arc<dyn CleanPageBacking>),
}

impl core::fmt::Debug for FolioBytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Heap(v) => f
                .debug_struct("FolioBytes::Heap")
                .field("len", &v.len())
                .finish(),
            Self::Pages(p) => f
                .debug_struct("FolioBytes::Pages")
                .field("len", &p.as_bytes().len())
                .field("phys_addr", &p.phys_addr())
                .finish(),
        }
    }
}

impl PartialEq for FolioBytes {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for FolioBytes {}

impl core::ops::Deref for FolioBytes {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl AsRef<[u8]> for FolioBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl From<Arc<Vec<u8>>> for FolioBytes {
    #[inline]
    fn from(bytes: Arc<Vec<u8>>) -> Self {
        Self::Heap(bytes)
    }
}

impl From<Arc<dyn CleanPageBacking>> for FolioBytes {
    #[inline]
    fn from(pages: Arc<dyn CleanPageBacking>) -> Self {
        Self::Pages(pages)
    }
}

impl FolioBytes {
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Self::Heap(v) => v.as_slice(),
            Self::Pages(p) => p.as_bytes(),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn is_page_backed(&self) -> bool {
        matches!(self, Self::Pages(_))
    }

    #[inline]
    pub fn phys_addr(&self) -> Option<u64> {
        match self {
            Self::Heap(_) => None,
            Self::Pages(p) => p.phys_addr(),
        }
    }

    #[inline]
    pub fn as_heap_arc(&self) -> Option<&Arc<Vec<u8>>> {
        match self {
            Self::Heap(v) => Some(v),
            Self::Pages(_) => None,
        }
    }

    #[inline]
    pub fn into_heap_arc(self) -> Option<Arc<Vec<u8>>> {
        match self {
            Self::Heap(v) => Some(v),
            Self::Pages(_) => None,
        }
    }

    #[inline]
    pub fn strong_count(&self) -> usize {
        match self {
            Self::Heap(v) => Arc::strong_count(v),
            Self::Pages(p) => Arc::strong_count(p),
        }
    }
}

struct WholeClean {
    bytes: Arc<Vec<u8>>,
    lru_tick: u64,
    referenced: core::sync::atomic::AtomicBool,
}

impl WholeClean {
    #[inline]
    fn touch_read(&self) {
        if !self.referenced.load(core::sync::atomic::Ordering::Relaxed) {
            self.referenced.store(true, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

struct CleanFolio {
    bytes: FolioBytes,
    lru_tick: u64,
    referenced: core::sync::atomic::AtomicBool,
}

impl CleanFolio {
    #[inline]
    fn touch_read(&self) {
        if !self.referenced.load(core::sync::atomic::Ordering::Relaxed) {
            self.referenced.store(true, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[derive(Default)]
struct InodeEntry {
    clean_folios: XArray<CleanFolio>,
    whole_clean: Option<WholeClean>,
    clean_bytes: usize,
    dirty_extents: BTreeMap<u64, DirtyBuf>,
    in_flight_extents: BTreeMap<u64, FolioBytes>,
    in_flight_truncate: Option<u64>,
    writeback_invalidated: bool,
    retry_required: bool,
    dirty_bytes: usize,
    logical_size: Option<u64>,
    pending_truncate: Option<u64>,
    first_dirty_ns: Option<u64>,
    mtime_secs: u64,
    mtime_nanos: u32,
    lru_tick: u64,
    generation: u64,
    ext4_gen: Option<u32>,
    writeback_in_flight: bool,
    unlinked: bool,
    open_handles: core::sync::atomic::AtomicU32,
    errseq: u32,
    last_error: Option<Error>,
}

/// One decision made under the same shard lock as plan extraction.
pub enum Drain {
    Clean,
    Orphan,
    Wait,
    Flush(WritebackPlan),
}

impl InodeEntry {
    fn is_dirty(&self) -> bool {
        !self.dirty_extents.is_empty() || self.pending_truncate.is_some()
    }

    fn has_pending_writes(&self) -> bool {
        self.is_dirty() || self.writeback_in_flight || !self.in_flight_extents.is_empty()
    }

    fn has_cached_state(&self) -> bool {
        !self.clean_folios.is_empty()
            || self.whole_clean.is_some()
            || self.is_dirty()
            || self.writeback_in_flight
            || !self.in_flight_extents.is_empty()
    }

    fn is_empty(&self) -> bool {
        !self.has_cached_state()
            && self.open_handles.load(core::sync::atomic::Ordering::Relaxed) == 0
            && self.errseq == 0
    }

    fn clear_clean(&mut self) -> usize {
        let removed = self.clean_bytes;
        self.clean_folios.clear();
        self.whole_clean = None;
        self.clean_bytes = 0;
        removed
    }

    fn clear_dirty(&mut self) -> usize {
        let removed = self.dirty_bytes;
        self.dirty_extents.clear();
        // Outstanding plans own their buffers. Readers of a recycled inode
        // must never see the previous generation's in-flight overlay.
        self.in_flight_extents.clear();
        self.in_flight_truncate = None;
        self.writeback_invalidated = self.writeback_in_flight;
        self.retry_required = false;
        self.dirty_bytes = 0;
        self.pending_truncate = None;
        self.first_dirty_ns = None;
        removed
    }

    fn invalidate_clean_range(&mut self, start: u64, end: u64) -> usize {
        let mut removed = 0usize;
        if let Some(whole) = self.whole_clean.take() {
            removed = removed.saturating_add(whole.bytes.len());
            self.clean_bytes = self.clean_bytes.saturating_sub(whole.bytes.len());
        }
        if start < end && !self.clean_folios.is_empty() {
            let first_folio = start / FOLIO_BYTES as u64;
            let last_folio = (end - 1) / FOLIO_BYTES as u64;
            self.clean_folios
                .remove_range_with(first_folio, last_folio, |_idx, old| {
                    removed = removed.saturating_add(old.bytes.len());
                    self.clean_bytes = self.clean_bytes.saturating_sub(old.bytes.len());
                });
        }
        removed
    }

    fn stage_write_timed(
        &mut self,
        offset: u64,
        data: &[u8],
        disk_size: Option<u64>,
        now_ns: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
        pool: &mut Vec<Vec<u8>>,
        alloc_dirty: Option<fn(usize) -> Option<DirtyBuf>>,
    ) -> (isize, isize) {
        if data.is_empty() {
            return (0, 0);
        }
        if mtime_secs != 0 || mtime_nanos != 0 {
            self.mtime_secs = mtime_secs;
            self.mtime_nanos = mtime_nanos;
        }
        let end = offset.saturating_add(data.len() as u64);
        self.generation = self.generation.wrapping_add(1);
        let clean_removed = self.invalidate_clean_range(offset, end);

        let base_size = self.logical_size.or(disk_size).unwrap_or(0);
        if end > base_size {
            self.logical_size = Some(end);
        } else if self.logical_size.is_none() {
            self.logical_size = Some(base_size);
        }
        if self.first_dirty_ns.is_none() {
            self.first_dirty_ns = Some(now_ns);
        }

        let prev_dirty = self.dirty_bytes;
        let next_start = self
            .dirty_extents
            .range((offset.saturating_add(1))..)
            .next()
            .map(|(&k, _)| k);
        if next_start.is_none_or(|ns| ns >= end) {
            if let Some((&prev_start, prev_buf)) =
                self.dirty_extents.range_mut(..=offset).next_back()
            {
                let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
                // Eager-coalesce sequential appends up to 1 MiB (matching NVMe
                // max transfer and `MAX_RUN_BYTES`) so streaming 64 KiB writes
                // avoid per-call Vec/BTreeMap allocations and writeback merges.
                const MAX_COALESCE_BYTES: usize = 1024 * 1024;
                if prev_end == offset
                    && prev_buf.len().saturating_add(data.len()) <= MAX_COALESCE_BYTES
                {
                    // Fast path: page-backed buffer with room appends straight into
                    // physical DMA frames with zero heap lock and zero realloc.
                    if matches!(prev_buf, DirtyBuf::Pages(_))
                        && prev_buf.len().saturating_add(data.len()) <= prev_buf.capacity()
                    {
                        let _ = prev_buf.append_in_place(data);
                        self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                        return (
                            self.dirty_bytes as isize - prev_dirty as isize,
                            -(clean_removed as isize),
                        );
                    }
                    let target_cap = if data.len() < FOLIO_BYTES && prev_buf.len() < FOLIO_BYTES {
                        FOLIO_BYTES
                    } else {
                        MAX_COALESCE_BYTES
                    };
                    if prev_buf.capacity() < target_cap {
                        if target_cap == MAX_COALESCE_BYTES {
                            if let Some(mut pages) = alloc_dirty.and_then(|f| f(MAX_COALESCE_BYTES)) {
                                if pages.capacity() >= prev_buf.len().saturating_add(data.len()) {
                                    let _ = pages.append_in_place(prev_buf.as_slice());
                                    let _ = pages.append_in_place(data);
                                    *prev_buf = pages;
                                    self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                                    return (
                                        self.dirty_bytes as isize - prev_dirty as isize,
                                        -(clean_removed as isize),
                                    );
                                }
                            }
                            if let Some(mut pooled) = pool.pop() {
                                pooled.clear();
                                pooled.extend_from_slice(prev_buf.as_slice());
                                pooled.extend_from_slice(data);
                                *prev_buf = DirtyBuf::Heap(pooled);
                                self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                                return (
                                    self.dirty_bytes as isize - prev_dirty as isize,
                                    -(clean_removed as isize),
                                );
                            }
                        }
                        if let DirtyBuf::Heap(v) = prev_buf {
                            let _ = v.try_reserve(target_cap - v.len());
                        }
                    }
                    if prev_buf.append_in_place(data) {
                        self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                        return (
                            self.dirty_bytes as isize - prev_dirty as isize,
                            -(clean_removed as isize),
                        );
                    }
                }
                if end <= prev_end {
                    let rel = (offset - prev_start) as usize;
                    prev_buf.as_mut_slice()[rel..rel + data.len()].copy_from_slice(data);
                    return (0, -(clean_removed as isize));
                }
            }
        }

        let mut keys = Vec::new();
        if let Some((&prev_start, prev_buf)) = self.dirty_extents.range(..=offset).next_back() {
            if prev_start.saturating_add(prev_buf.len() as u64) > offset {
                keys.push(prev_start);
            }
        }
        for (&k, _) in self.dirty_extents.range((offset.saturating_add(1))..end) {
            keys.push(k);
        }
        if keys.is_empty() {
            const MAX_COALESCE_BYTES: usize = 1024 * 1024;
            let buf = if data.len() >= FOLIO_BYTES && data.len() <= MAX_COALESCE_BYTES {
                if let Some(mut pages) = alloc_dirty.and_then(|f| f(MAX_COALESCE_BYTES)) {
                    if pages.capacity() >= data.len() && pages.append_in_place(data) {
                        pages
                    } else {
                        DirtyBuf::Heap(data.to_vec())
                    }
                } else if let Some(mut pooled) = pool.pop() {
                    pooled.clear();
                    pooled.extend_from_slice(data);
                    DirtyBuf::Heap(pooled)
                } else if data.len() < MAX_COALESCE_BYTES
                    && offset >= data.len() as u64
                    && !self.dirty_extents.is_empty()
                {
                    let mut v = Vec::new();
                    if v.try_reserve_exact(MAX_COALESCE_BYTES).is_err() {
                        let _ = v.try_reserve_exact(data.len());
                    }
                    v.extend_from_slice(data);
                    DirtyBuf::Heap(v)
                } else {
                    DirtyBuf::Heap(data.to_vec())
                }
            } else {
                DirtyBuf::Heap(data.to_vec())
            };
            self.dirty_extents.insert(offset, buf);
            self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
            return (
                self.dirty_bytes as isize - prev_dirty as isize,
                -(clean_removed as isize),
            );
        }

        let mut merged_start = offset;
        let mut merged_end = end;
        let mut removed = Vec::with_capacity(keys.len());
        let mut removed_bytes = 0usize;
        for k in keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                merged_start = merged_start.min(k);
                merged_end = merged_end.max(k.saturating_add(buf.len() as u64));
                removed_bytes = removed_bytes.saturating_add(buf.len());
                removed.push((k, buf));
            }
        }
        let merged_len = (merged_end - merged_start) as usize;
        let mut merged = alloc::vec![0u8; merged_len];
        for (k, buf) in removed {
            let rel = (k - merged_start) as usize;
            merged[rel..rel + buf.len()].copy_from_slice(buf.as_slice());
        }
        let rel = (offset - merged_start) as usize;
        merged[rel..rel + data.len()].copy_from_slice(data);
        self.dirty_bytes = self
            .dirty_bytes
            .saturating_sub(removed_bytes)
            .saturating_add(merged_len);
        self.dirty_extents.insert(merged_start, DirtyBuf::Heap(merged));
        (
            self.dirty_bytes as isize - prev_dirty as isize,
            -(clean_removed as isize),
        )
    }

    fn truncate(&mut self, new_size: u64, now_ns: u64) -> (isize, isize) {
        self.generation = self.generation.wrapping_add(1);
        let prev_dirty = self.dirty_bytes;
        let mut clean_removed = 0usize;
        if let Some(whole) = self.whole_clean.take() {
            clean_removed = clean_removed.saturating_add(whole.bytes.len());
            self.clean_bytes = self.clean_bytes.saturating_sub(whole.bytes.len());
        }
        if !self.clean_folios.is_empty() {
            let first_drop = new_size / FOLIO_BYTES as u64;
            self.clean_folios.remove_from_with(first_drop, |_idx, old| {
                clean_removed = clean_removed.saturating_add(old.bytes.len());
                self.clean_bytes = self.clean_bytes.saturating_sub(old.bytes.len());
            });
        }

        // Drop or trim dirty extents beyond `new_size` (W4).
        let mut drop_keys = Vec::new();
        for (&k, _) in self.dirty_extents.range(new_size..) {
            drop_keys.push(k);
        }
        for k in drop_keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                self.dirty_bytes = self.dirty_bytes.saturating_sub(buf.len());
            }
        }
        if let Some((&prev_start, prev_buf)) = self.dirty_extents.range_mut(..new_size).next_back() {
            let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
            if prev_end > new_size {
                let keep = (new_size - prev_start) as usize;
                let cut = prev_buf.len() - keep;
                prev_buf.truncate(keep);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(cut);
            }
        }
        self.pending_truncate = Some(match self.pending_truncate {
            Some(existing) => existing.min(new_size),
            None => new_size,
        });
        self.logical_size = Some(new_size);
        if self.first_dirty_ns.is_none() {
            self.first_dirty_ns = Some(now_ns);
        }
        (
            self.dirty_bytes as isize - prev_dirty as isize,
            -(clean_removed as isize),
        )
    }

    /// Trim dirty extents beyond `new_size` and invalidate clean cache without
    /// setting `pending_truncate` (the disk truncate has committed).
    fn trim_dirty_tail(&mut self, new_size: u64) -> (isize, isize) {
        self.generation = self.generation.wrapping_add(1);
        let prev_dirty = self.dirty_bytes;
        let clean_removed = self.clear_clean();
        let mut drop_keys = Vec::new();
        for (&k, _) in self.dirty_extents.range(new_size..) {
            drop_keys.push(k);
        }
        for k in drop_keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                self.dirty_bytes = self.dirty_bytes.saturating_sub(buf.len());
            }
        }
        if let Some((&prev_start, prev_buf)) = self.dirty_extents.range_mut(..new_size).next_back() {
            let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
            if prev_end > new_size {
                let keep = (new_size - prev_start) as usize;
                let cut = prev_buf.len() - keep;
                prev_buf.truncate(keep);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(cut);
            }
        }
        self.pending_truncate = None;
        if self.dirty_extents.is_empty() {
            self.retry_required = false;
            self.first_dirty_ns = None;
            self.logical_size = None;
        } else {
            self.logical_size = Some(new_size);
        }
        (
            self.dirty_bytes as isize - prev_dirty as isize,
            -(clean_removed as isize),
        )
    }

    fn try_read_dirty_exact(&self, offset: u64, dst: &mut [u8]) -> bool {
        if dst.is_empty() {
            return true;
        }
        let Some(end) = offset.checked_add(dst.len() as u64) else {
            return false;
        };
        // Fast path: covered completely by `dirty_extents` alone.
        if let Some((&first_start, first_buf)) = self.dirty_extents.range(..=offset).next_back() {
            let first_end = first_start.saturating_add(first_buf.len() as u64);
            if first_end >= end {
                let rel = (offset - first_start) as usize;
                dst.copy_from_slice(&first_buf[rel..rel + dst.len()]);
                return true;
            }
            if first_end > offset && self.in_flight_extents.is_empty() {
                let mut covered = first_end;
                for (&k, buf) in self.dirty_extents.range((first_start.saturating_add(1))..end) {
                    if k != covered {
                        return false;
                    }
                    covered = covered.saturating_add(buf.len() as u64);
                    if covered >= end {
                        break;
                    }
                }
                if covered >= end {
                    self.overlay_dirty(offset, dst);
                    return true;
                }
                return false;
            }
        }
        if self.in_flight_extents.is_empty() {
            return false;
        }
        // Check coverage by the union of `in_flight_extents` and `dirty_extents`.
        let mut cursor = offset;
        while cursor < end {
            let mut next_cursor = cursor;
            if let Some((&s, buf)) = self.dirty_extents.range(..=cursor).next_back() {
                let e = s.saturating_add(buf.len() as u64);
                if e > next_cursor {
                    next_cursor = e;
                }
            }
            if let Some((&s, buf)) = self.in_flight_extents.range(..=cursor).next_back() {
                let e = s.saturating_add(buf.len() as u64);
                if e > next_cursor {
                    next_cursor = e;
                }
            }
            if next_cursor == cursor {
                return false;
            }
            cursor = next_cursor;
        }
        self.overlay_dirty(offset, dst);
        true
    }

    fn has_prefix_cached(&self, size: u64) -> bool {
        if size == 0 {
            return true;
        }
        const MAX_MULTI_FOLIO_PREFIX: u64 = 16 * 1024 * 1024;
        if size > MAX_MULTI_FOLIO_PREFIX {
            return false;
        }
        if let Some(ref w) = self.whole_clean {
            if w.bytes.len() as u64 >= size {
                return true;
            }
        }
        let needed_folios = size.div_ceil(FOLIO_BYTES as u64) as usize;
        if self.clean_folios.len() >= needed_folios {
            let mut all_clean = true;
            for fidx in 0..needed_folios as u64 {
                let want_len = if fidx + 1 == needed_folios as u64 {
                    (size - fidx * FOLIO_BYTES as u64) as usize
                } else {
                    FOLIO_BYTES
                };
                if !self
                    .clean_folios
                    .get(fidx)
                    .is_some_and(|f| f.bytes.len() >= want_len)
                {
                    all_clean = false;
                    break;
                }
            }
            if all_clean {
                return true;
            }
        }
        if size > FOLIO_BYTES as u64 {
            return false;
        }
        let mut cursor = 0u64;
        while cursor < size {
            let mut next = cursor;
            if let Some((&s, buf)) = self.dirty_extents.range(..=cursor).next_back() {
                let e = s.saturating_add(buf.len() as u64);
                if e > next {
                    next = e;
                }
            }
            if let Some((&s, buf)) = self.in_flight_extents.range(..=cursor).next_back() {
                let e = s.saturating_add(buf.len() as u64);
                if e > next {
                    next = e;
                }
            }
            if next == cursor {
                return false;
            }
            cursor = next;
        }
        true
    }

    fn overlay_map<T>(
        map: &BTreeMap<u64, T>,
        offset: u64,
        dst: &mut [u8],
        as_slice: impl Fn(&T) -> &[u8],
    ) {
        if dst.is_empty() || map.is_empty() {
            return;
        }
        let req_end = offset.saturating_add(dst.len() as u64);
        let start_key = map
            .range(..=offset)
            .next_back()
            .map(|(&k, _)| k)
            .unwrap_or(offset);
        for (&ext_start, buf) in map.range(start_key..req_end) {
            let slice = as_slice(buf);
            let ext_end = ext_start.saturating_add(slice.len() as u64);
            let ov_start = offset.max(ext_start);
            let ov_end = req_end.min(ext_end);
            if ov_start < ov_end {
                let len = (ov_end - ov_start) as usize;
                let dst_off = (ov_start - offset) as usize;
                let src_off = (ov_start - ext_start) as usize;
                dst[dst_off..dst_off + len].copy_from_slice(&slice[src_off..src_off + len]);
            }
        }
    }

    fn overlay_dirty(&self, offset: u64, dst: &mut [u8]) {
        // W3: overlay in-flight writeback snapshot FIRST, then newer dirty writes ON TOP.
        if !self.in_flight_extents.is_empty() {
            Self::overlay_map(&self.in_flight_extents, offset, dst, |b| b.as_slice());
        }
        if !self.dirty_extents.is_empty() {
            Self::overlay_map(&self.dirty_extents, offset, dst, |b| b.as_slice());
        }
    }

    // A partial transaction can have committed a prefix. Replay at the same
    // offsets, never as append, and only fill holes left by newer writes.
    fn restore_failed(&mut self, runs: BTreeMap<u64, FolioBytes>, truncate: Option<u64>) {
        for (start, bytes) in runs {
            let end = (start + bytes.len() as u64).min(self.pending_truncate.unwrap_or(u64::MAX));
            let mut cursor = start;
            while cursor < end {
                if let Some((&off, newer)) = self.dirty_extents.range(..=cursor).next_back() {
                    let through = off + newer.len() as u64;
                    if through > cursor { cursor = through; continue; }
                }
                let stop = self.dirty_extents.range(cursor..end).next().map_or(end, |(&off, _)| off);
                let data = &bytes.as_slice()[(cursor - start) as usize..(stop - start) as usize];
                self.dirty_extents.insert(cursor, DirtyBuf::Heap(data.to_vec()));
                self.dirty_bytes += data.len();
                cursor = stop;
            }
        }
        if let Some(size) = truncate {
            self.pending_truncate = Some(self.pending_truncate.map_or(size, |next| next.min(size)));
        }
        self.retry_required = self.is_dirty();
    }

    fn take_writeback_plan(&mut self, key: InodeKey, max_bytes: usize) -> Option<(WritebackPlan, usize)> {
        if self.writeback_in_flight || self.unlinked || !self.is_dirty() {
            return None;
        }
        self.writeback_in_flight = true;
        self.in_flight_extents.clear();
        let pre_truncate = self.pending_truncate.take();
        self.in_flight_truncate = pre_truncate;
        self.writeback_invalidated = false;
        let mut runs: Vec<(u64, FolioBytes)> = Vec::new();
        let mut taken_bytes = 0usize;
        let cap = max_bytes.max(4096);

        // Extract contiguous coalesced runs up to `cap` bytes.
        while taken_bytes < cap {
            let Some((&first_start, _)) = self.dirty_extents.iter().next() else {
                break;
            };
            let first_buf = self.dirty_extents.remove(&first_start).unwrap();
            let room = cap - taken_bytes;
            if first_buf.len() > room && !runs.is_empty() {
                self.dirty_extents.insert(first_start, first_buf);
                break;
            }
            if first_buf.len() > cap {
                // Split oversized extent cleanly at `cap` so every write fits MAX_WRITE_BYTES.
                let tail = DirtyBuf::Heap(first_buf[cap..].to_vec());
                let head = first_buf[..cap].to_vec();
                self.dirty_extents.insert(first_start.saturating_add(cap as u64), tail);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(head.len());
                taken_bytes = taken_bytes.saturating_add(head.len());
                let fb = FolioBytes::Heap(Arc::new(head));
                self.in_flight_extents.insert(first_start, fb.clone());
                runs.push((first_start, fb));
                break;
            }

            // Cap each contiguous merged buffer at 1 MiB (NVMe max transfer) so
            // large WriteBatch plans preserve page-backed 1 MiB DMA extents
            // zero-copy without allocating multi-MiB heap slabs.
            const MAX_RUN_BYTES: usize = 1024 * 1024;
            let mut run_end = first_start.saturating_add(first_buf.len() as u64);
            let mut merged_len = first_buf.len();
            let mut group = Vec::new();
            let first_is_pages = matches!(first_buf, DirtyBuf::Pages(_));
            group.push(first_buf);

            while !first_is_pages && taken_bytes + merged_len < cap && merged_len < MAX_RUN_BYTES {
                let Some((&next_start, next_ref)) = self.dirty_extents.iter().next() else {
                    break;
                };
                if next_start != run_end
                    || matches!(next_ref, DirtyBuf::Pages(_))
                    || taken_bytes + merged_len + next_ref.len() > cap
                    || merged_len + next_ref.len() > MAX_RUN_BYTES
                {
                    break;
                }
                let next_buf = self.dirty_extents.remove(&next_start).unwrap();
                run_end = run_end.saturating_add(next_buf.len() as u64);
                merged_len = merged_len.saturating_add(next_buf.len());
                group.push(next_buf);
            }

            let fb = if group.len() == 1 {
                group.pop().unwrap().into_folio_bytes()
            } else {
                let mut out = Vec::with_capacity(merged_len);
                for g in group {
                    out.extend_from_slice(g.as_slice());
                }
                FolioBytes::Heap(Arc::new(out))
            };
            self.dirty_bytes = self.dirty_bytes.saturating_sub(fb.len());
            taken_bytes = taken_bytes.saturating_add(fb.len());
            self.in_flight_extents.insert(first_start, fb.clone());
            runs.push((first_start, fb));
        }

        // Only apply final_size extension on the last pass (when no dirty extents remain).
        let final_size = if self.dirty_extents.is_empty() {
            self.logical_size
        } else {
            None
        };
        if self.dirty_extents.is_empty() && self.pending_truncate.is_none() {
            self.first_dirty_ns = None;
        }
        Some((
            WritebackPlan {
                key,
                ext4_gen: self.ext4_gen,
                pre_truncate,
                runs,
                final_size,
                taken_bytes,
                mtime_secs: self.mtime_secs,
                mtime_nanos: self.mtime_nanos,
            },
            taken_bytes,
        ))
    }
}

/// Atomic per-inode overlay snapshot returned by `FileCacheShard::stat_overlay`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InodeStatOverlay {
    pub pending: bool,
    pub logical_size: Option<u64>,
    pub generation: u64,
}

/// Result of `FileCacheShard::finish_writeback_and_promote`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WritebackFinishOutcome {
    pub was_in_flight: bool,
    pub restored_bytes: usize,
    pub clean_delta: isize,
    pub committed_size: Option<u64>,
    pub generation: u64,
}

/// Opaque transferred inode entry extracted during `rekey_inode(old_key, new_key)`.
pub struct RekeyedInodeEntry {
    entry: InodeEntry,
    was_dirty: bool,
}

/// Outcome of absorbing a rekeyed entry into a target shard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RekeyOutcome {
    pub dirty_bytes_delta: isize,
    pub clean_bytes_delta: isize,
    pub dirty_inodes_delta: isize,
}

/// One cache-line-aligned shard of the unified inode-keyed file cache.
pub struct FileCacheShard {
    entries: BTreeMap<InodeKey, InodeEntry>,
    rekeyed: BTreeMap<InodeKey, InodeKey>,
    tick: u64,
    free_1m_bufs: Vec<Vec<u8>>,
}

impl FileCacheShard {
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            rekeyed: BTreeMap::new(),
            tick: 0,
            free_1m_bufs: Vec::new(),
        }
    }

    #[inline]
    pub fn lookup_rekey(&self, key: InodeKey) -> Option<InodeKey> {
        self.rekeyed.get(&key).copied()
    }

    fn record_rekey(&mut self, old_key: InodeKey, new_key: InodeKey) {
        const MAX_REKEY_ENTRIES: usize = 2048;
        if self.rekeyed.len() >= MAX_REKEY_ENTRIES && !self.rekeyed.contains_key(&old_key) {
            if let Some(&oldest) = self.rekeyed.keys().next() {
                self.rekeyed.remove(&oldest);
            }
        }
        self.rekeyed.insert(old_key, new_key);
    }

    /// Extract `old_key`'s cached state and atomically install the redirect
    /// `old_key -> new_key` under this shard's write lock.
    pub fn take_for_rekey(
        &mut self,
        old_key: InodeKey,
        new_key: InodeKey,
    ) -> Option<RekeyedInodeEntry> {
        self.record_rekey(old_key, new_key);
        let entry = self.entries.remove(&old_key)?;
        let was_dirty = entry.is_dirty();
        Some(RekeyedInodeEntry { entry, was_dirty })
    }

    /// Install an extracted virtual inode entry under its materialized real
    /// `new_key`, discarding any stale pre-reuse data for `new_key`.
    pub fn absorb_rekeyed(
        &mut self,
        new_key: InodeKey,
        ext4_gen: u32,
        rekeyed: Option<RekeyedInodeEntry>,
    ) -> RekeyOutcome {
        let mut dirty_bytes_delta: isize = 0;
        let mut clean_bytes_delta: isize = 0;
        let mut dirty_inodes_delta: isize = 0;

        if let Some(old_target) = self.entries.remove(&new_key) {
            if old_target.is_dirty() {
                dirty_inodes_delta -= 1;
            }
            dirty_bytes_delta -= old_target.dirty_bytes as isize;
            clean_bytes_delta -= old_target.clean_bytes as isize;
        }

        if let Some(mut extracted) = rekeyed {
            extracted.entry.ext4_gen = Some(ext4_gen);
            extracted.entry.generation = extracted.entry.generation.wrapping_add(1);
            let now_dirty = extracted.entry.is_dirty();
            if extracted.was_dirty && !now_dirty {
                dirty_inodes_delta -= 1;
            } else if !extracted.was_dirty && now_dirty {
                dirty_inodes_delta += 1;
            }
            self.entries.insert(new_key, extracted.entry);
        } else {
            let mut fresh = InodeEntry::default();
            fresh.generation = 1;
            fresh.ext4_gen = Some(ext4_gen);
            self.entries.insert(new_key, fresh);
        }

        RekeyOutcome {
            dirty_bytes_delta,
            clean_bytes_delta,
            dirty_inodes_delta,
        }
    }

    /// Rekey `old_key -> new_key` when both keys hash to this same shard.
    pub fn rekey_in_place(
        &mut self,
        old_key: InodeKey,
        new_key: InodeKey,
        ext4_gen: u32,
    ) -> RekeyOutcome {
        let extracted = self.take_for_rekey(old_key, new_key);
        self.absorb_rekeyed(new_key, ext4_gen, extracted)
    }

    pub fn has_pooled_1m_buf(&self) -> bool {
        !self.free_1m_bufs.is_empty()
    }

    pub fn seed_1m_buf(&mut self, mut buf: Vec<u8>) {
        const MAX_POOLED_1M_BUFS: usize = 8;
        const ONE_MIB: usize = 1024 * 1024;
        if buf.capacity() == ONE_MIB && self.free_1m_bufs.len() < MAX_POOLED_1M_BUFS {
            buf.clear();
            if self.free_1m_bufs.try_reserve(1).is_ok() {
                self.free_1m_bufs.push(buf);
            }
        }
    }

    pub fn recycle_writeback_runs_with_overflow(
        &mut self,
        runs: Vec<(u64, FolioBytes)>,
        overflow: &mut Vec<Vec<u8>>,
        max_overflow: usize,
    ) {
        let local_cap = if max_overflow > 0 { 2 } else { 16 };
        const ONE_MIB: usize = 1024 * 1024;
        for (_, fb) in runs {
            if let Some(arc) = fb.into_heap_arc() {
                if let Ok(mut buf) = Arc::try_unwrap(arc) {
                    if buf.capacity() == ONE_MIB {
                        buf.clear();
                        if self.free_1m_bufs.len() < local_cap {
                            if self.free_1m_bufs.try_reserve(1).is_ok() {
                                self.free_1m_bufs.push(buf);
                            }
                        } else if overflow.len() < max_overflow && overflow.try_reserve(1).is_ok() {
                            overflow.push(buf);
                        }
                    }
                }
            }
        }
    }

    pub fn recycle_writeback_runs(&mut self, runs: Vec<(u64, FolioBytes)>) {
        self.recycle_writeback_runs_with_overflow(runs, &mut Vec::new(), 0);
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub fn inode_generation(&self, key: InodeKey) -> u64 {
        self.entries.get(&key).map_or(0, |e| e.generation)
    }

    /// Atomic snapshot of an inode's pending writeback state, logical size, and
    /// generation under a single shard read lock (eliminates TOCTOU between
    /// `is_dirty || is_writeback_in_flight` and `effective_size`).
    pub fn stat_overlay(&self, key: InodeKey) -> InodeStatOverlay {
        match self.entries.get(&key) {
            Some(e) => InodeStatOverlay {
                pending: e.is_dirty() || e.writeback_in_flight,
                logical_size: e.logical_size,
                generation: e.generation,
            },
            None => InodeStatOverlay {
                pending: false,
                logical_size: None,
                generation: 0,
            },
        }
    }

    pub fn known_logical_size(&self, key: InodeKey) -> Option<u64> {
        self.entries.get(&key).and_then(|e| e.logical_size)
    }

    pub fn effective_size(&self, key: InodeKey, disk_size: u64) -> u64 {
        self.entries
            .get(&key)
            .and_then(|e| e.logical_size)
            .unwrap_or(disk_size)
    }

    pub fn is_dirty(&self, key: InodeKey) -> bool {
        self.entries.get(&key).is_some_and(InodeEntry::is_dirty)
    }

    pub fn is_unlinked(&self, key: InodeKey) -> bool {
        self.entries.get(&key).is_some_and(|e| e.unlinked)
    }

    pub fn has_open_handles(&self, key: InodeKey) -> bool {
        self.entries
            .get(&key)
            .is_some_and(|e| e.open_handles.load(core::sync::atomic::Ordering::Relaxed) > 0)
    }

    /// Lock-free shared-read fast path for `on_open_with_gen`: succeeds under a
    /// shard read lock when the entry already exists with a matching generation.
    pub fn try_on_open_shared(&self, key: InodeKey, ext4_gen: Option<u32>) -> bool {
        let Some(e) = self.entries.get(&key) else {
            return false;
        };
        if let Some(new_gen) = ext4_gen {
            if e.ext4_gen != Some(new_gen) {
                return false;
            }
        }
        let _ = e.open_handles.try_update(
            core::sync::atomic::Ordering::Relaxed,
            core::sync::atomic::Ordering::Relaxed,
            |cur| Some(cur.saturating_add(1)),
        );
        true
    }

    /// Lock-free shared-read fast path for `on_close`: succeeds under a shard
    /// read lock whenever decrementing `open_handles` cannot trigger orphan reap
    /// or empty-entry removal.
    pub fn try_on_close_shared(&self, key: InodeKey) -> bool {
        let Some(e) = self.entries.get(&key) else {
            return true;
        };
        let can_stay = !e.unlinked && (e.has_cached_state() || e.errseq != 0);
        let mut cur = e.open_handles.load(core::sync::atomic::Ordering::Relaxed);
        loop {
            if cur == 0 {
                return can_stay;
            }
            if cur == 1 && !can_stay {
                return false;
            }
            match e.open_handles.compare_exchange_weak(
                cur,
                cur - 1,
                core::sync::atomic::Ordering::AcqRel,
                core::sync::atomic::Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(next) => cur = next,
            }
        }
    }

    pub fn is_writeback_in_flight(&self, key: InodeKey) -> bool {
        self.entries.get(&key).is_some_and(|e| e.writeback_in_flight)
    }

    pub fn has_prefix_cached(&self, key: InodeKey, size: u64) -> bool {
        if size == 0 {
            return true;
        }
        self.entries
            .get(&key)
            .is_some_and(|e| e.has_prefix_cached(size))
    }

    pub fn on_open(&mut self, key: InodeKey) {
        let e = self.entries.entry(key).or_default();
        let cur = *e.open_handles.get_mut();
        *e.open_handles.get_mut() = cur.saturating_add(1);
    }

    /// Record an open handle tagged with the filesystem's inode generation.
    /// If the inode number was reused for a different generation, discard
    /// stale cache state from the previous occupant before incrementing
    /// `open_handles` and stamping the new generation.
    pub fn on_open_with_gen(&mut self, key: InodeKey, ext4_gen: Option<u32>) -> (isize, isize) {
        let e = self.entries.entry(key).or_default();
        let mut dirty_removed = 0usize;
        let mut clean_removed = 0usize;
        if let Some(new_gen) = ext4_gen {
            if e.ext4_gen.is_some_and(|old| old != new_gen) {
                e.errseq = 0;
                e.last_error = None;
                e.generation = e.generation.wrapping_add(1);
                dirty_removed = e.clear_dirty();
                clean_removed = e.clear_clean();
                e.logical_size = None;
                e.unlinked = false;
                e.ext4_gen = Some(new_gen);
            } else if e.ext4_gen.is_none() {
                e.ext4_gen = Some(new_gen);
            }
        }
        let cur = *e.open_handles.get_mut();
        *e.open_handles.get_mut() = cur.saturating_add(1);
        (-(dirty_removed as isize), -(clean_removed as isize))
    }

    pub fn seed_known_size(&mut self, key: InodeKey, disk_size: u64) {
        let e = self.entries.entry(key).or_default();
        if e.logical_size.is_none() && !e.has_pending_writes() {
            e.logical_size = Some(disk_size);
        }
    }

    pub fn on_close(&mut self, key: InodeKey) -> (isize, isize) {
        let (dd, cd, _) = self.on_close_with_reap(key);
        (dd, cd)
    }

    /// Decrement `open_handles`. Returns `(dirty_delta, clean_delta, reaped_unlinked)`.
    pub fn on_close_with_reap(&mut self, key: InodeKey) -> (isize, isize, bool) {
        let Some(e) = self.entries.get_mut(&key) else {
            return (0, 0, false);
        };
        let next_handles = (*e.open_handles.get_mut()).saturating_sub(1);
        *e.open_handles.get_mut() = next_handles;
        let mut dirty_removed = 0usize;
        let mut clean_removed = 0usize;
        let mut reaped = false;
        if e.unlinked && next_handles == 0 {
            dirty_removed = e.clear_dirty();
            clean_removed = e.clear_clean();
            e.logical_size = None;
            e.unlinked = false;
            reaped = true;
        }
        if e.is_empty() {
            self.entries.remove(&key);
        }
        (-(dirty_removed as isize), -(clean_removed as isize), reaped)
    }

    pub fn try_get_whole_clean(&self, key: InodeKey) -> Option<(Arc<Vec<u8>>, u64)> {
        let e = self.entries.get(&key)?;
        if e.is_dirty() || e.writeback_in_flight || e.unlinked {
            return None;
        }
        let whole = e.whole_clean.as_ref()?;
        whole.touch_read();
        Some((Arc::clone(&whole.bytes), e.generation))
    }

    /// Zero-copy borrow of a single clean 64 KiB folio (`Arc` clone, no memcpy).
    /// Returns `None` if the inode has staged dirty data, active writeback,
    /// is unlinked, or the folio is absent.
    pub fn try_get_clean_folio(&self, key: InodeKey, folio_idx: u64) -> Option<(FolioBytes, u64)> {
        let e = self.entries.get(&key)?;
        if e.is_dirty() || e.writeback_in_flight || e.unlinked {
            return None;
        }
        let folio = e.clean_folios.get(folio_idx)?;
        folio.touch_read();
        Some((folio.bytes.clone(), e.generation))
    }

    /// Borrow up to `out.len()` contiguous clean folios starting at `start_idx`
    /// under one shard read lock, eliminating per-read RwLock contention on
    /// multi-threaded sequential readers.
    pub fn try_get_clean_folios_batch(
        &self,
        key: InodeKey,
        start_idx: u64,
        out: &mut [Option<FolioBytes>],
    ) -> usize {
        let Some(e) = self.entries.get(&key) else {
            return 0;
        };
        if e.is_dirty() || e.writeback_in_flight || e.unlinked {
            return 0;
        }
        let mut count = 0usize;
        for (i, slot) in out.iter_mut().enumerate() {
            let Some(folio) = e.clean_folios.get(start_idx.saturating_add(i as u64)) else {
                break;
            };
            folio.touch_read();
            *slot = Some(folio.bytes.clone());
            count += 1;
        }
        count
    }

    pub fn put_whole_clean_if_gen(
        &mut self,
        key: InodeKey,
        bytes: Arc<Vec<u8>>,
        expected_gen: u64,
    ) -> isize {
        if bytes.len() > MAX_WHOLE_CLEAN_BYTES {
            return 0;
        }
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        if e.generation != expected_gen || e.is_dirty() || e.writeback_in_flight || e.unlinked {
            return 0;
        }
        let old_len = e.whole_clean.as_ref().map_or(0, |c| c.bytes.len());
        let new_len = bytes.len();
        e.clean_bytes = e.clean_bytes.saturating_sub(old_len).saturating_add(new_len);
        e.whole_clean = Some(WholeClean {
            bytes,
            lru_tick: tick,
            referenced: core::sync::atomic::AtomicBool::new(false),
        });
        e.lru_tick = tick;
        new_len as isize - old_len as isize
    }

    pub fn put_clean_folio_if_gen(
        &mut self,
        key: InodeKey,
        folio_idx: u64,
        bytes: Arc<Vec<u8>>,
        expected_gen: u64,
    ) -> isize {
        self.put_clean_folio_bytes_if_gen(key, folio_idx, FolioBytes::Heap(bytes), expected_gen)
    }

    pub fn put_clean_folio_bytes_if_gen(
        &mut self,
        key: InodeKey,
        folio_idx: u64,
        bytes: FolioBytes,
        expected_gen: u64,
    ) -> isize {
        if bytes.len() > FOLIO_BYTES {
            return 0;
        }
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        if e.generation != expected_gen || e.unlinked || e.has_pending_writes() {
            return 0;
        }
        let new_len = bytes.len();
        let old_len = e
            .clean_folios
            .insert(
                folio_idx,
                CleanFolio {
                    bytes,
                    lru_tick: tick,
                    referenced: core::sync::atomic::AtomicBool::new(false),
                },
            )
            .map_or(0, |c| c.bytes.len());
        e.clean_bytes = e.clean_bytes.saturating_sub(old_len).saturating_add(new_len);
        e.lru_tick = tick;
        new_len as isize - old_len as isize
    }

    /// Insert a contiguous batch of clean folios starting at `start_folio_idx`
    /// under a single shard write lock if the inode is still clean, linked, and
    /// at `expected_gen`. Returns `(clean_bytes_delta, inserted_count)`.
    pub fn put_clean_folios_batch_if_gen(
        &mut self,
        key: InodeKey,
        start_folio_idx: u64,
        folios: &mut [Option<FolioBytes>],
        expected_gen: u64,
    ) -> (isize, usize) {
        if folios.is_empty() {
            return (0, 0);
        }
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        if e.generation != expected_gen || e.unlinked || e.has_pending_writes() {
            return (0, 0);
        }
        let mut delta: isize = 0;
        let mut inserted = 0usize;
        for (i, slot) in folios.iter_mut().enumerate() {
            let Some(bytes) = slot.take() else {
                continue;
            };
            if bytes.len() > FOLIO_BYTES {
                continue;
            }
            let new_len = bytes.len();
            let old_len = e
                .clean_folios
                .insert(
                    start_folio_idx.saturating_add(i as u64),
                    CleanFolio {
                        bytes,
                        lru_tick: tick,
                        referenced: core::sync::atomic::AtomicBool::new(false),
                    },
                )
                .map_or(0, |c| c.bytes.len());
            e.clean_bytes = e.clean_bytes.saturating_sub(old_len).saturating_add(new_len);
            delta += new_len as isize - old_len as isize;
            inserted += 1;
        }
        if inserted > 0 {
            e.lru_tick = tick;
        }
        (delta, inserted)
    }

    /// Attempt to serve `[offset..offset+dst.len())` purely from cached dirty
    /// extents, whole-file clean buffer, or 64 KiB clean folios (with dirty overlay).
    /// Takes `&self` with zero shared-state writes so concurrent readers on the
    /// same inode scale linearly under an `RwLock` read guard.
    pub fn try_read(&self, key: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
        let Some(e) = self.entries.get(&key) else {
            return ReadResult {
                bytes: 0,
                hit: false,
                generation: 0,
                logical_size: None,
                has_dirty: false,
            };
        };
        let generation = e.generation;
        let logical_size = e.logical_size;
        let has_dirty = e.has_pending_writes();
        if dst.is_empty() {
            return ReadResult {
                bytes: 0,
                hit: true,
                generation,
                logical_size,
                has_dirty,
            };
        }
        if let Some(sz) = logical_size {
            if offset >= sz {
                return ReadResult {
                    bytes: 0,
                    hit: true,
                    generation,
                    logical_size,
                    has_dirty,
                };
            }
        }
        let want = match logical_size {
            Some(sz) => dst.len().min((sz - offset) as usize),
            None => dst.len(),
        };
        if want == 0 {
            return ReadResult {
                bytes: 0,
                hit: true,
                generation,
                logical_size,
                has_dirty,
            };
        }
        // 1. Direct dirty hit (W3: dirty is always authoritative).
        if e.try_read_dirty_exact(offset, &mut dst[..want]) {
            return ReadResult {
                bytes: want,
                hit: true,
                generation,
                logical_size,
                has_dirty,
            };
        }
        // 2. Whole-file clean buffer hit.
        if let Some(whole) = e.whole_clean.as_ref() {
            whole.touch_read();
            let file_len = whole.bytes.len() as u64;
            if offset >= file_len {
                return ReadResult {
                    bytes: 0,
                    hit: true,
                    generation,
                    logical_size: Some(file_len),
                    has_dirty,
                };
            }
            let take = want.min((file_len - offset) as usize);
            dst[..take].copy_from_slice(&whole.bytes[offset as usize..offset as usize + take]);
            if has_dirty {
                e.overlay_dirty(offset, &mut dst[..take]);
            }
            return ReadResult {
                bytes: take,
                hit: true,
                generation,
                logical_size: Some(logical_size.unwrap_or(file_len)),
                has_dirty,
            };
        }
        // 3. 64 KiB clean folios hit (only if every folio spanning [offset..offset+want) is cached).
        if !e.clean_folios.is_empty() {
            let first_folio = offset / FOLIO_BYTES as u64;
            let last_folio = (offset + want as u64 - 1) / FOLIO_BYTES as u64;
            if first_folio == last_folio {
                // Fast path: single-folio read (all <= 64 KiB aligned reads).
                if let Some(folio) = e.clean_folios.get(first_folio) {
                    let rel_start = (offset - first_folio * FOLIO_BYTES as u64) as usize;
                    if rel_start < folio.bytes.len() {
                        let avail = folio.bytes.len() - rel_start;
                        let take = want.min(avail);
                        if take == want || folio.bytes.len() < FOLIO_BYTES {
                            folio.touch_read();
                            dst[..take].copy_from_slice(&folio.bytes[rel_start..rel_start + take]);
                            if has_dirty {
                                e.overlay_dirty(offset, &mut dst[..take]);
                            }
                            return ReadResult {
                                bytes: take,
                                hit: true,
                                generation,
                                logical_size,
                                has_dirty,
                            };
                        }
                    } else if folio.bytes.len() < FOLIO_BYTES {
                        return ReadResult {
                            bytes: 0,
                            hit: true,
                            generation,
                            logical_size,
                            has_dirty,
                        };
                    }
                }
            } else {
                let mut all_present = true;
                let mut total_copied = 0usize;
                for fidx in first_folio..=last_folio {
                    let Some(folio) = e.clean_folios.get(fidx) else {
                        all_present = false;
                        break;
                    };
                    let fbase = fidx * FOLIO_BYTES as u64;
                    let req_start = offset.max(fbase);
                    let rel_start = (req_start - fbase) as usize;
                    if rel_start >= folio.bytes.len() {
                        if folio.bytes.len() < FOLIO_BYTES {
                            break; // Reached cached EOF folio.
                        }
                        all_present = false;
                        break;
                    }
                    let avail = folio.bytes.len() - rel_start;
                    let need = want - total_copied;
                    let take = need.min(avail);
                    total_copied += take;
                    if take < need && folio.bytes.len() < FOLIO_BYTES {
                        break; // Short EOF folio covers the rest cleanly.
                    }
                }
                if all_present || total_copied > 0 {
                    let mut copied = 0usize;
                    for fidx in first_folio..=last_folio {
                        let Some(folio) = e.clean_folios.get(fidx) else {
                            break;
                        };
                        folio.touch_read();
                        let fbase = fidx * FOLIO_BYTES as u64;
                        let req_start = offset.max(fbase);
                        let rel_start = (req_start - fbase) as usize;
                        if rel_start >= folio.bytes.len() {
                            break;
                        }
                        let avail = folio.bytes.len() - rel_start;
                        let need = total_copied - copied;
                        let take = need.min(avail);
                        dst[copied..copied + take]
                            .copy_from_slice(&folio.bytes[rel_start..rel_start + take]);
                        copied += take;
                        if copied == total_copied {
                            break;
                        }
                    }
                    if has_dirty {
                        e.overlay_dirty(offset, &mut dst[..copied]);
                    }
                    return ReadResult {
                        bytes: copied,
                        hit: true,
                        generation,
                        logical_size,
                        has_dirty,
                    };
                }
            }
        }
        ReadResult {
            bytes: 0,
            hit: false,
            generation,
            logical_size,
            has_dirty,
        }
    }

    pub fn overlay_dirty(&self, key: InodeKey, offset: u64, dst: &mut [u8]) {
        if let Some(e) = self.entries.get(&key) {
            e.overlay_dirty(offset, dst);
        }
    }

    /// Reconcile a disk read miss with any concurrent/pending dirty or in-flight
    /// writes under the shard lock (W3). Returns `(final_len, can_cache_clean)`.
    pub fn finish_read_miss(
        &self,
        key: InodeKey,
        offset: u64,
        dst: &mut [u8],
        disk_got: usize,
        expected_gen: u64,
    ) -> (usize, bool) {
        let Some(e) = self.entries.get(&key) else {
            return (disk_got, expected_gen == 0);
        };
        let final_len = match e.logical_size {
            Some(sz) if sz > offset => {
                let want = dst.len().min((sz - offset) as usize);
                if want > disk_got {
                    dst[disk_got..want].fill(0);
                }
                want
            }
            Some(_) => 0,
            None => disk_got,
        };
        let pending = e.has_pending_writes();
        if pending && final_len > 0 {
            e.overlay_dirty(offset, &mut dst[..final_len]);
        }
        let can_cache_clean = !pending && !e.unlinked && e.generation == expected_gen;
        (final_len, can_cache_clean)
    }

    pub fn stage_write(
        &mut self,
        key: InodeKey,
        offset: u64,
        data: &[u8],
        disk_size: Option<u64>,
        now_ns: u64,
    ) -> (isize, isize) {
        self.stage_write_timed(key, offset, data, disk_size, now_ns, 0, 0)
    }

    pub fn stage_write_timed(
        &mut self,
        key: InodeKey,
        offset: u64,
        data: &[u8],
        disk_size: Option<u64>,
        now_ns: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
    ) -> (isize, isize) {
        self.stage_write_timed_with_alloc(key, offset, data, disk_size, now_ns, mtime_secs, mtime_nanos, None)
    }

    pub fn stage_write_timed_with_alloc(
        &mut self,
        key: InodeKey,
        offset: u64,
        data: &[u8],
        disk_size: Option<u64>,
        now_ns: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
        alloc_dirty: Option<fn(usize) -> Option<DirtyBuf>>,
    ) -> (isize, isize) {
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        e.lru_tick = tick;
        e.stage_write_timed(
            offset,
            data,
            disk_size,
            now_ns,
            mtime_secs,
            mtime_nanos,
            &mut self.free_1m_bufs,
            alloc_dirty,
        )
    }

    /// Atomically position an `O_APPEND` write at the inode's current effective EOF
    /// and stage it into the dirty cache. Returns `None` if the resulting end
    /// exceeds `max_file_size` or overflows `u64`.
    pub fn stage_append(
        &mut self,
        key: InodeKey,
        data: &[u8],
        disk_size: u64,
        now_ns: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
        max_file_size: u64,
    ) -> Option<(u64, isize, isize)> {
        self.stage_append_with_alloc(key, data, disk_size, now_ns, mtime_secs, mtime_nanos, max_file_size, None)
    }

    pub fn stage_append_with_alloc(
        &mut self,
        key: InodeKey,
        data: &[u8],
        disk_size: u64,
        now_ns: u64,
        mtime_secs: u64,
        mtime_nanos: u32,
        max_file_size: u64,
        alloc_dirty: Option<fn(usize) -> Option<DirtyBuf>>,
    ) -> Option<(u64, isize, isize)> {
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        let offset = e.logical_size.unwrap_or(disk_size);
        let end = offset.checked_add(data.len() as u64)?;
        if end > max_file_size {
            return None;
        }
        e.lru_tick = tick;
        let (dd, cd) = e.stage_write_timed(
            offset,
            data,
            Some(disk_size),
            now_ns,
            mtime_secs,
            mtime_nanos,
            &mut self.free_1m_bufs,
            alloc_dirty,
        );
        Some((end, dd, cd))
    }

    pub fn trim_dirty_tail(&mut self, key: InodeKey, new_size: u64) -> (isize, isize) {
        let Some(e) = self.entries.get_mut(&key) else {
            return (0, 0);
        };
        let res = e.trim_dirty_tail(new_size);
        if e.is_empty() {
            self.entries.remove(&key);
        }
        res
    }

    pub fn truncate(&mut self, key: InodeKey, new_size: u64, now_ns: u64) -> (isize, isize) {
        let tick = self.next_tick();
        let e = self.entries.entry(key).or_default();
        e.lru_tick = tick;
        e.truncate(new_size, now_ns)
    }

    /// W4: Mark inode unlinked. Drops dirty & clean pages immediately if no
    /// open handles remain; otherwise skips background writeback until last close.
    pub fn mark_unlinked(&mut self, key: InodeKey) -> (isize, isize) {
        self.mark_unlinked_inner(key, None)
    }

    /// Mark inode unlinked only if its cached filesystem generation matches
    /// `expected_gen` (or is unknown). Prevents a delayed post-unlink cache
    /// invalidation from wiping a newly allocated file that reused the same
    /// inode number.
    pub fn mark_unlinked_if_gen(&mut self, key: InodeKey, expected_gen: u32) -> (isize, isize) {
        self.mark_unlinked_inner(key, Some(expected_gen))
    }

    fn mark_unlinked_inner(&mut self, key: InodeKey, expected_gen: Option<u32>) -> (isize, isize) {
        let Some(e) = self.entries.get_mut(&key) else {
            return (0, 0);
        };
        if let (Some(expected), Some(current)) = (expected_gen, e.ext4_gen) {
            if current != expected {
                return (0, 0);
            }
        }
        e.generation = e.generation.wrapping_add(1);
        e.unlinked = true;
        let mut dirty_removed = 0usize;
        let mut clean_removed = 0usize;
        if *e.open_handles.get_mut() == 0 {
            dirty_removed = e.clear_dirty();
            clean_removed = e.clear_clean();
            e.logical_size = None;
        }
        if e.is_empty() {
            self.entries.remove(&key);
        }
        (-(dirty_removed as isize), -(clean_removed as isize))
    }

    pub fn discard(&mut self, key: InodeKey) -> (isize, isize) {
        let Some(e) = self.entries.get_mut(&key) else {
            return (0, 0);
        };
        e.generation = e.generation.wrapping_add(1);
        let dirty_removed = e.clear_dirty();
        let clean_removed = e.clear_clean();
        e.logical_size = None;
        e.unlinked = false;
        if e.is_empty() {
            self.entries.remove(&key);
        }
        (-(dirty_removed as isize), -(clean_removed as isize))
    }

    /// Discard any residual state for a newly created inode and stamp its
    /// filesystem generation so delayed unlinks for a prior occupant are ignored.
    pub fn discard_for_new_inode(&mut self, key: InodeKey, ext4_gen: u32) -> (isize, isize) {
        let e = self.entries.entry(key).or_default();
        // Another opener can already have staged writes after publication.
        if e.ext4_gen == Some(ext4_gen) { return (0, 0); }
        e.errseq = 0;
        e.last_error = None;
        e.generation = e.generation.wrapping_add(1);
        let dirty_removed = e.clear_dirty();
        let clean_removed = e.clear_clean();
        e.logical_size = None;
        e.unlinked = false;
        e.ext4_gen = Some(ext4_gen);
        (-(dirty_removed as isize), -(clean_removed as isize))
    }

    /// Invalidate cached clean folios overlapping `[offset..offset+len)` and
    /// bump the inode generation after a direct write-through mutation (W3).
    pub fn on_write_through(&mut self, key: InodeKey, offset: u64, len: usize) -> isize {
        let e = self.entries.entry(key).or_default();
        e.generation = e.generation.wrapping_add(1);
        let end = offset.saturating_add(len as u64);
        let removed = e.invalidate_clean_range(offset, end);
        if let Some(sz) = e.logical_size {
            if end > sz {
                e.logical_size = Some(end);
            }
        }
        -(removed as isize)
    }

    pub fn drain_step(&mut self, key: InodeKey, max_bytes: usize) -> Drain {
        let Some(e) = self.entries.get_mut(&key) else { return Drain::Clean };
        if e.writeback_in_flight { return Drain::Wait; }
        if e.unlinked { return Drain::Orphan; }
        match e.take_writeback_plan(key, max_bytes) {
            Some((plan, _)) => Drain::Flush(plan),
            None => Drain::Clean,
        }
    }

    pub fn take_writeback_plan(&mut self, key: InodeKey, max_bytes: usize) -> Option<(WritebackPlan, usize)> {
        let e = self.entries.get_mut(&key)?;
        e.take_writeback_plan(key, max_bytes)
    }

    pub fn take_eligible_plan(
        &mut self,
        mount: Option<u64>,
        now_ns: u64,
        force_all: bool,
        bg_active: bool,
        policy: &Policy,
    ) -> Option<(WritebackPlan, usize)> {
        self.take_eligible_plan_capped(mount, now_ns, force_all, bg_active, policy, policy.per_inode_pass_bytes)
    }

    pub fn take_eligible_plan_capped(
        &mut self,
        mount: Option<u64>,
        now_ns: u64,
        force_all: bool,
        bg_active: bool,
        policy: &Policy,
        max_bytes: usize,
    ) -> Option<(WritebackPlan, usize)> {
        let candidate = self
            .entries
            .iter()
            .filter(|(k, e)| {
                !is_virtual_inode(k.inode)
                    && mount.is_none_or(|m| k.mount == m)
                    && !e.writeback_in_flight
                    && !e.unlinked
                    && !e.retry_required
                    && e.is_dirty()
                    && (force_all
                        || bg_active
                        || e.first_dirty_ns
                            .is_some_and(|t| now_ns.saturating_sub(t) >= policy.dirty_expire_ns))
            })
            .min_by_key(|(_, e)| (e.first_dirty_ns.unwrap_or(u64::MAX), e.lru_tick))
            .map(|(&k, _)| k)?;
        self.take_writeback_plan(candidate, max_bytes.min(policy.per_inode_pass_bytes))
    }

    pub fn finish_writeback(&mut self, key: InodeKey, result: Result<(), Error>) {
        let _ = self.finish_writeback_and_promote(key, result, false);
    }

    /// Complete an in-flight writeback pass. When `allow_promote` is true and
    /// the writeback succeeded cleanly with no remaining dirty extents, eligible
    /// single-folio extents are promoted zero-copy into `clean_folios` so
    /// immediate post-writeback reads stay in RAM without NVMe re-reads.
    pub fn finish_writeback_and_promote(
        &mut self,
        key: InodeKey,
        result: Result<(), Error>,
        allow_promote: bool,
    ) -> WritebackFinishOutcome {
        let tick = self.next_tick();
        let Some(e) = self.entries.get_mut(&key) else {
            return WritebackFinishOutcome::default();
        };
        let was_in_flight = e.writeback_in_flight;
        e.writeback_in_flight = false;
        let mut in_flight = core::mem::take(&mut e.in_flight_extents);
        let truncate = e.in_flight_truncate.take();
        let before = e.dirty_bytes;
        let mut clean_delta: isize = 0;
        let mut committed_size: Option<u64> = None;

        if !was_in_flight || e.writeback_invalidated {
            // A late completion belongs to a discarded generation.
        } else if let Err(err) = result {
            e.errseq = e.errseq.wrapping_add(1);
            e.last_error = Some(err);
            e.restore_failed(core::mem::take(&mut in_flight), truncate);
        } else if e.unlinked {
            // The background open can race unlink and report NotFound.
            // Retain the overlay for still-live descriptors in either case.
            e.restore_failed(core::mem::take(&mut in_flight), truncate);
        } else {
            e.retry_required = false;
        }
        if was_in_flight && !e.writeback_invalidated && result.is_ok() && !e.unlinked && !e.is_dirty() {
            committed_size = e.logical_size;
            if allow_promote {
                for (off, fb) in in_flight {
                    if off % FOLIO_BYTES as u64 == 0
                        && !fb.is_empty()
                        && fb.len() <= FOLIO_BYTES
                        && (fb.len() == FOLIO_BYTES
                            || e.logical_size == Some(off.saturating_add(fb.len() as u64)))
                    {
                        let folio_idx = off / FOLIO_BYTES as u64;
                        let new_len = fb.len();
                        let old_len = e
                            .clean_folios
                            .insert(
                                folio_idx,
                                CleanFolio {
                                    bytes: fb,
                                    lru_tick: tick,
                                    referenced: core::sync::atomic::AtomicBool::new(false),
                                },
                            )
                            .map_or(0, |c| c.bytes.len());
                        e.clean_bytes = e.clean_bytes.saturating_sub(old_len).saturating_add(new_len);
                        clean_delta += new_len as isize - old_len as isize;
                    }
                }
            }
        }
        if !e.is_dirty() {
            e.first_dirty_ns = None;
            if !e.unlinked {
                e.logical_size = None;
            }
        }
        let restored_bytes = e.dirty_bytes.saturating_sub(before);
        let generation = if e.is_empty() {
            self.entries.remove(&key);
            0
        } else {
            e.lru_tick = tick;
            e.generation
        };
        WritebackFinishOutcome {
            was_in_flight,
            restored_bytes,
            clean_delta,
            committed_size,
            generation,
        }
    }

    pub fn errseq_snapshot(&self, key: InodeKey) -> u32 {
        self.entries.get(&key).map_or(0, |e| e.errseq)
    }

    pub fn check_errseq(&self, key: InodeKey, seen: u32) -> Option<(u32, Error)> {
        let e = self.entries.get(&key)?;
        if e.errseq != seen {
            Some((e.errseq, e.last_error.unwrap_or(Error::Io)))
        } else {
            None
        }
    }

    pub fn has_failed_writeback(&self, mount: u64) -> bool {
        self.entries.iter().any(|(key, e)| key.mount == mount && !e.unlinked && e.retry_required)
    }

    pub fn has_expired_or_dirty(&self, now_ns: u64, expire_ns: u64, any_dirty: bool) -> bool {
        self.entries.iter().any(|(k, e)| {
            !is_virtual_inode(k.inode)
                && !e.writeback_in_flight
                && !e.unlinked
                && !e.retry_required
                && e.is_dirty()
                && (any_dirty
                    || e.first_dirty_ns
                        .is_some_and(|t| now_ns.saturating_sub(t) >= expire_ns))
        })
    }

    pub fn evict_one_clean(&mut self) -> usize {
        // Pick the LRU clean item (second-chance CLOCK: unreferenced entries
        // are evicted before recently-read entries, ordered by insertion tick).
        let mut best: Option<((bool, u64), InodeKey, Option<u64>)> = None;
        for (&key, e) in &self.entries {
            if let Some(w) = &e.whole_clean {
                let rank = (
                    w.referenced.load(core::sync::atomic::Ordering::Relaxed),
                    w.lru_tick,
                );
                if best.is_none_or(|(r, _, _)| rank < r) {
                    best = Some((rank, key, None));
                }
            }
            e.clean_folios.for_each(|fidx, f| {
                let rank = (
                    f.referenced.load(core::sync::atomic::Ordering::Relaxed),
                    f.lru_tick,
                );
                if best.is_none_or(|(r, _, _)| rank < r) {
                    best = Some((rank, key, Some(fidx)));
                }
            });
        }
        let Some((_, key, folio_opt)) = best else {
            return 0;
        };
        let Some(e) = self.entries.get_mut(&key) else {
            return 0;
        };
        let removed = match folio_opt {
            None => e.whole_clean.take().map_or(0, |w| w.bytes.len()),
            Some(fidx) => e.clean_folios.remove(fidx).map_or(0, |f| f.bytes.len()),
        };
        e.clean_bytes = e.clean_bytes.saturating_sub(removed);
        if e.is_empty() {
            self.entries.remove(&key);
        }
        removed
    }

    /// Evict one heap-backed `whole_clean` entry (second-chance CLOCK) without
    /// touching folio-pool-backed `clean_folios`. Keeps kernel-heap residency
    /// bounded independently of the physical-RAM folio clean limit.
    pub fn evict_one_whole_clean(&mut self) -> usize {
        let mut best: Option<((bool, u64), InodeKey)> = None;
        for (&key, e) in &self.entries {
            if let Some(w) = &e.whole_clean {
                let rank = (
                    w.referenced.load(core::sync::atomic::Ordering::Relaxed),
                    w.lru_tick,
                );
                if best.is_none_or(|(r, _)| rank < r) {
                    best = Some((rank, key));
                }
            }
        }
        let Some((_, key)) = best else {
            return 0;
        };
        let Some(e) = self.entries.get_mut(&key) else {
            return 0;
        };
        let removed = e.whole_clean.take().map_or(0, |w| w.bytes.len());
        e.clean_bytes = e.clean_bytes.saturating_sub(removed);
        if e.is_empty() {
            self.entries.remove(&key);
        }
        removed
    }
}

/// Complete 64-shard `FileCache` container (used directly by host tests W1–W7).
pub struct FileCache {
    shards: Vec<FileCacheShard>,
    policy: Policy,
    dirty_bytes: usize,
    clean_bytes: usize,
    evict_cursor: usize,
    wb_cursor: usize,
}

impl FileCache {
    pub fn new(policy: Policy) -> Self {
        let mut shards = Vec::with_capacity(NUM_SHARDS);
        for _ in 0..NUM_SHARDS {
            shards.push(FileCacheShard::new());
        }
        Self {
            shards,
            policy,
            dirty_bytes: 0,
            clean_bytes: 0,
            evict_cursor: 0,
            wb_cursor: 0,
        }
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    pub fn dirty_bytes(&self) -> usize {
        self.dirty_bytes
    }

    pub fn clean_bytes(&self) -> usize {
        self.clean_bytes
    }

    pub fn needs_throttle(&self) -> bool {
        self.dirty_bytes >= self.policy.hard_limit
    }

    pub fn should_background_writeback(&self, now_ns: u64) -> bool {
        if self.dirty_bytes >= self.policy.bg_threshold {
            return true;
        }
        self.shards
            .iter()
            .any(|s| s.has_expired_or_dirty(now_ns, self.policy.dirty_expire_ns, false))
    }

    fn apply_deltas(&mut self, dirty_delta: isize, clean_delta: isize) {
        if dirty_delta >= 0 {
            self.dirty_bytes = self.dirty_bytes.saturating_add(dirty_delta as usize);
        } else {
            self.dirty_bytes = self.dirty_bytes.saturating_sub((-dirty_delta) as usize);
        }
        if clean_delta >= 0 {
            self.clean_bytes = self.clean_bytes.saturating_add(clean_delta as usize);
        } else {
            self.clean_bytes = self.clean_bytes.saturating_sub((-clean_delta) as usize);
        }
    }

    pub fn on_open(&mut self, key: InodeKey) {
        self.shards[key.shard_index()].on_open(key);
    }

    pub fn on_close(&mut self, key: InodeKey) {
        let (dd, cd) = self.shards[key.shard_index()].on_close(key);
        self.apply_deltas(dd, cd);
    }

    pub fn inode_generation(&self, key: InodeKey) -> u64 {
        self.shards[key.shard_index()].inode_generation(key)
    }

    pub fn try_read(&mut self, key: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
        self.shards[key.shard_index()].try_read(key, offset, dst)
    }

    pub fn try_get_clean_folio(&mut self, key: InodeKey, folio_idx: u64) -> Option<(FolioBytes, u64)> {
        self.shards[key.shard_index()].try_get_clean_folio(key, folio_idx)
    }

    pub fn put_clean_folio_if_gen(
        &mut self,
        key: InodeKey,
        folio_idx: u64,
        bytes: Arc<Vec<u8>>,
        expected_gen: u64,
    ) {
        let cd = self.shards[key.shard_index()].put_clean_folio_if_gen(key, folio_idx, bytes, expected_gen);
        self.apply_deltas(0, cd);
        self.evict_clean_if_needed();
    }

    pub fn put_clean_folio_bytes_if_gen(
        &mut self,
        key: InodeKey,
        folio_idx: u64,
        bytes: FolioBytes,
        expected_gen: u64,
    ) {
        let cd = self.shards[key.shard_index()].put_clean_folio_bytes_if_gen(
            key,
            folio_idx,
            bytes,
            expected_gen,
        );
        self.apply_deltas(0, cd);
        self.evict_clean_if_needed();
    }

    pub fn stage_write(
        &mut self,
        key: InodeKey,
        offset: u64,
        data: &[u8],
        disk_size: Option<u64>,
        now_ns: u64,
    ) {
        let (dd, cd) = self.shards[key.shard_index()].stage_write(key, offset, data, disk_size, now_ns);
        self.apply_deltas(dd, cd);
    }

    pub fn truncate(&mut self, key: InodeKey, new_size: u64, now_ns: u64) {
        let (dd, cd) = self.shards[key.shard_index()].truncate(key, new_size, now_ns);
        self.apply_deltas(dd, cd);
    }

    pub fn mark_unlinked(&mut self, key: InodeKey) {
        let (dd, cd) = self.shards[key.shard_index()].mark_unlinked(key);
        self.apply_deltas(dd, cd);
    }

    pub fn is_dirty(&self, key: InodeKey) -> bool {
        self.shards[key.shard_index()].is_dirty(key)
    }

    pub fn is_writeback_in_flight(&self, key: InodeKey) -> bool {
        self.shards[key.shard_index()].is_writeback_in_flight(key)
    }

    pub fn take_inode_plan(&mut self, key: InodeKey) -> Option<WritebackPlan> {
        let (plan, taken) =
            self.shards[key.shard_index()].take_writeback_plan(key, self.policy.per_inode_pass_bytes)?;
        self.dirty_bytes = self.dirty_bytes.saturating_sub(taken);
        Some(plan)
    }

    pub fn take_next_writeback_plan(&mut self, now_ns: u64, force_all: bool) -> Option<WritebackPlan> {
        let bg_active = self.dirty_bytes >= self.policy.bg_threshold;
        for _ in 0..NUM_SHARDS {
            let idx = self.wb_cursor & (NUM_SHARDS - 1);
            self.wb_cursor = self.wb_cursor.wrapping_add(1);
            if let Some((plan, taken)) =
                self.shards[idx].take_eligible_plan(None, now_ns, force_all, bg_active, &self.policy)
            {
                self.dirty_bytes = self.dirty_bytes.saturating_sub(taken);
                return Some(plan);
            }
        }
        None
    }

    pub fn finish_writeback(&mut self, key: InodeKey, result: Result<(), Error>) {
        let outcome = self.shards[key.shard_index()].finish_writeback_and_promote(key, result, false);
        self.dirty_bytes += outcome.restored_bytes;
    }

    pub fn errseq_snapshot(&self, key: InodeKey) -> u32 {
        self.shards[key.shard_index()].errseq_snapshot(key)
    }

    pub fn check_errseq(&self, key: InodeKey, seen: u32) -> Option<(u32, Error)> {
        self.shards[key.shard_index()].check_errseq(key, seen)
    }

    fn evict_clean_if_needed(&mut self) {
        if self.clean_bytes <= self.policy.clean_limit {
            return;
        }
        let mut empty_streak = 0usize;
        while self.clean_bytes > self.policy.clean_target && empty_streak < NUM_SHARDS {
            let idx = self.evict_cursor & (NUM_SHARDS - 1);
            self.evict_cursor = self.evict_cursor.wrapping_add(1);
            let removed = self.shards[idx].evict_one_clean();
            if removed == 0 {
                empty_streak += 1;
            } else {
                empty_streak = 0;
                self.clean_bytes = self.clean_bytes.saturating_sub(removed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_policy() -> Policy {
        Policy {
            bg_threshold: 256 * 1024,
            hard_limit: 512 * 1024,
            clean_limit: 256 * 1024,
            clean_target: 192 * 1024,
            dirty_expire_ns: 5_000_000_000,
            writeback_interval_ns: 1_000_000_000,
            per_inode_pass_bytes: 64 * 1024,
        }
    }

    #[test]
    fn w1_writeback_plan_coalesces_contiguous_runs_and_caps_per_pass_budget() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 100);
        // Stage 160 KiB in 4 KiB chunks -> exceeds 64 KiB per-pass budget.
        for i in 0..40u64 {
            let page = alloc::vec![(i as u8).wrapping_add(1); 4096];
            cache.stage_write(key, i * 4096, &page, Some(0), 1_000);
        }
        assert_eq!(cache.dirty_bytes(), 160 * 1024);

        let mut written = alloc::vec![0u8; 160 * 1024];
        let mut passes = 0usize;
        while let Some(plan) = cache.take_inode_plan(key) {
            assert!(plan.taken_bytes <= 64 * 1024, "each pass must obey per_inode_pass_bytes");
            assert_eq!(plan.runs.len(), 1, "contiguous dirty writes must coalesce into one run");
            let (off, bytes) = &plan.runs[0];
            written[*off as usize..*off as usize + bytes.len()].copy_from_slice(bytes);
            cache.finish_writeback(key, Ok(()));
            passes += 1;
        }
        assert_eq!(passes, 3); // 64K + 64K + 32K
        assert_eq!(cache.dirty_bytes(), 0);
        for i in 0..40usize {
            assert!(written[i * 4096..(i + 1) * 4096].iter().all(|&b| b == (i as u8).wrapping_add(1)));
        }
    }

    #[test]
    fn w2_fsync_waits_for_in_flight_writeback_without_duplicating_and_flushes_rest() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 200);
        cache.stage_write(key, 0, &alloc::vec![0xAA; 64 * 1024], Some(0), 1_000);
        cache.stage_write(key, 64 * 1024, &alloc::vec![0xBB; 32 * 1024], Some(64 * 1024), 1_000);

        // Background writeback starts pass 1 (64 KiB).
        let bg_plan = cache.take_next_writeback_plan(6_000_000_000, false).unwrap();
        assert_eq!(bg_plan.taken_bytes, 64 * 1024);
        assert!(cache.is_writeback_in_flight(key));

        // Concurrent fsync must NOT take a duplicate plan while writeback_in_flight is set!
        assert!(cache.take_inode_plan(key).is_none());

        // Once background writeback finishes, fsync picks up the remaining 32 KiB.
        cache.finish_writeback(key, Ok(()));
        assert!(!cache.is_writeback_in_flight(key));
        let sync_plan = cache.take_inode_plan(key).unwrap();
        assert_eq!(sync_plan.taken_bytes, 32 * 1024);
        assert_eq!(sync_plan.runs[0].0, 64 * 1024);
        cache.finish_writeback(key, Ok(()));
        assert!(!cache.is_dirty(key));
    }

    #[test]
    fn w3_dirty_coherence_and_generation_rejects_stale_clean_fill() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 300);

        // Reader misses and snapshots generation 0.
        let mut buf = [0u8; 4096];
        let miss = cache.try_read(key, 0, &mut buf);
        assert!(!miss.hit);
        let stale_gen = miss.generation;

        // Writer dirties bytes [0..4096) before the reader finishes its disk read.
        cache.stage_write(key, 0, &alloc::vec![0xCC; 4096], Some(4096), 100);

        // Stale clean folio fill MUST be rejected because generation bumped!
        cache.put_clean_folio_if_gen(key, 0, Arc::new(alloc::vec![0x11; 4096]), stale_gen);
        assert_eq!(cache.clean_bytes(), 0);

        // Subsequent read MUST observe the newer dirty bytes (0xCC).
        let hit = cache.try_read(key, 0, &mut buf);
        assert!(hit.hit);
        assert_eq!(hit.bytes, 4096);
        assert!(buf.iter().all(|&b| b == 0xCC));
    }

    #[test]
    fn w4_truncate_and_unlink_discard_dirty_pages_and_never_writeback_orphans() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 400);
        cache.stage_write(key, 0, &alloc::vec![0x55; 16384], Some(0), 100);
        assert_eq!(cache.dirty_bytes(), 16384);

        // Truncate to 4096 drops dirty tail [4096..16384) immediately.
        cache.truncate(key, 4096, 200);
        assert_eq!(cache.dirty_bytes(), 4096);
        let plan = cache.take_inode_plan(key).unwrap();
        assert_eq!(plan.pre_truncate, Some(4096));
        assert_eq!(plan.runs[0].1.len(), 4096);
        cache.finish_writeback(key, Ok(()));

        // Unlink while open: dirty bytes stay readable for open handle, NEVER written back,
        // and dropped completely on final close!
        let orphan = InodeKey::new(1, 401);
        cache.on_open(orphan);
        cache.stage_write(orphan, 0, b"temp-data", Some(0), 300);
        cache.mark_unlinked(orphan);
        assert!(cache.take_next_writeback_plan(10_000_000_000, true).is_none());
        let mut out = [0u8; 9];
        let r = cache.try_read(orphan, 0, &mut out);
        assert!(r.hit && &out == b"temp-data");
        cache.on_close(orphan);
        assert_eq!(cache.dirty_bytes(), 0);
    }

    #[test]
    fn drain_preserves_an_open_orphan_and_waits_only_for_a_real_writer() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 42);
        assert!(matches!(shard.drain_step(key, 4096), Drain::Clean));
        shard.on_open_with_gen(key, Some(12));
        shard.on_open_with_gen(key, Some(12));
        shard.stage_write(key, 0, b"before", Some(0), 1);
        assert!(matches!(shard.drain_step(key, 4096), Drain::Flush(_)));
        shard.mark_unlinked_if_gen(key, 12);
        assert!(matches!(shard.drain_step(key, 4096), Drain::Wait));
        shard.finish_writeback(key, Ok(()));
        shard.stage_write(key, 6, b"after", Some(0), 2);
        for _ in 0..2 { assert!(matches!(shard.drain_step(key, 4096), Drain::Orphan)); }
        let mut data = [0; 11];
        shard.overlay_dirty(key, 0, &mut data);
        assert_eq!(&data, b"beforeafter");
        assert_eq!(shard.on_close(key), (0, 0));
        shard.truncate(key, 3, 3);
        assert_eq!(shard.on_close_with_reap(key), (-3, 0, true));
        assert!(matches!(shard.drain_step(key, 4096), Drain::Clean));
    }

    #[test]
    fn failed_plan_is_retryable_without_overwriting_newer_bytes_or_spinning() {
        for error in [Error::Io, Error::NoSpace] {
            let key = InodeKey::new(1, 44);
            let mut cache = FileCache::new(test_policy());
            cache.stage_write(key, 0, b"abcdefg", Some(0), 1);
            let _old = cache.take_inode_plan(key).unwrap();
            cache.stage_write(key, 2, b"XY", Some(0), 2);
            cache.finish_writeback(key, Err(error));
            assert_eq!(cache.dirty_bytes(), 7);
            assert!(cache.take_next_writeback_plan(u64::MAX, true).is_none());
            let retry = cache.take_inode_plan(key).unwrap();
            let mut data = [0; 7];
            for (off, bytes) in retry.runs {
                data[off as usize..off as usize + bytes.len()].copy_from_slice(bytes.as_slice());
            }
            assert_eq!(&data, b"abXYefg");
            cache.finish_writeback(key, Ok(()));
            assert_eq!(cache.check_errseq(key, 0), Some((1, error)));
            assert_eq!(cache.dirty_bytes(), 0);
        }
    }

    #[test]
    fn failed_writeback_respects_generation_change_and_truncation() {
        let key = InodeKey::new(1, 45);
        let mut shard = FileCacheShard::new();
        shard.discard_for_new_inode(key, 1);
        shard.stage_write(key, 0, b"abcdefg", Some(0), 1);
        let _old = shard.take_writeback_plan(key, 4096).unwrap();
        shard.truncate(key, 2, 2);
        shard.finish_writeback(key, Err(Error::NoSpace));
        let (retry, _) = shard.take_writeback_plan(key, 4096).unwrap();
        assert_eq!(retry.pre_truncate, Some(2));
        assert_eq!(retry.taken_bytes, 2);
        shard.discard_for_new_inode(key, 2);
        let mut data = [0; 7];
        shard.overlay_dirty(key, 0, &mut data);
        assert_eq!(data, [0; 7]);
        shard.stage_write(key, 0, b"new", Some(0), 3);
        assert_eq!(shard.discard_for_new_inode(key, 2), (0, 0));
        shard.finish_writeback(key, Err(Error::Io));
        assert_eq!(shard.errseq_snapshot(key), 0);
        let (new, _) = shard.take_writeback_plan(key, 4096).unwrap();
        assert_eq!(new.runs[0].1.as_slice(), b"new");
    }

    #[test]
    fn w5_writeback_io_error_recorded_via_errseq_and_reported_to_fsync_observer() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 500);
        let seen = cache.errseq_snapshot(key);
        cache.stage_write(key, 0, b"payload", Some(0), 100);
        let plan = cache.take_inode_plan(key).unwrap();
        assert_eq!(plan.taken_bytes, 7);
        cache.finish_writeback(key, Err(Error::Io));

        let (new_seq, err) = cache.check_errseq(key, seen).expect("writeback error must not be lost");
        assert_eq!(err, Error::Io);
        assert_ne!(new_seq, seen);
        // Once observer advances `seen`, the old error is not re-reported.
        assert!(cache.check_errseq(key, new_seq).is_none());
    }

    #[test]
    fn w6_fake_clock_expire_watermarks_throttle_and_clean_shutdown_drain() {
        let mut cache = FileCache::new(test_policy());
        let k1 = InodeKey::new(1, 601);
        let k2 = InodeKey::new(1, 602);
        // Write 16 KiB at t = 1s (< 256 KiB bg threshold, not yet expired).
        cache.stage_write(k1, 0, &alloc::vec![1u8; 16384], Some(0), 1_000_000_000);
        assert!(!cache.should_background_writeback(5_999_999_999));
        assert!(cache.take_next_writeback_plan(5_999_999_999, false).is_none());

        // At t = 6s (age == 5s expire): background writeback activates!
        assert!(cache.should_background_writeback(6_000_000_000));
        let p = cache.take_next_writeback_plan(6_000_000_000, false).unwrap();
        assert_eq!(p.key, k1);
        cache.finish_writeback(k1, Ok(()));

        // Exceed hard limit (512 KiB) -> writer throttle engages!
        cache.stage_write(k2, 0, &alloc::vec![2u8; 512 * 1024], Some(0), 7_000_000_000);
        assert!(cache.needs_throttle());
        assert!(cache.should_background_writeback(7_000_000_000));

        // Shutdown (`force_all = true`) drains everything cleanly.
        while let Some(plan) = cache.take_next_writeback_plan(7_000_000_000, true) {
            cache.finish_writeback(plan.key, Ok(()));
        }
        assert_eq!(cache.dirty_bytes(), 0);
        assert!(!cache.needs_throttle());
    }

    #[test]
    fn w7_inode_key_survives_rename_and_prevents_concurrent_writeback_duplication() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 700);
        cache.stage_write(key, 0, b"before-rename", Some(0), 100);
        // Start writeback on inode 700.
        let plan = cache.take_inode_plan(key).unwrap();
        assert!(cache.is_writeback_in_flight(key));

        // Rename does not change inode 700; a new write while in flight stages cleanly
        // without duplicating the in-flight run, and reads see the newest bytes.
        cache.stage_write(key, 0, b"after--rename", Some(13), 200);
        assert!(cache.take_inode_plan(key).is_none());
        let mut out = [0u8; 13];
        assert!(cache.try_read(key, 0, &mut out).hit);
        assert_eq!(&out, b"after--rename");

        cache.finish_writeback(plan.key, Ok(()));
        let plan2 = cache.take_inode_plan(key).unwrap();
        assert_eq!(plan2.runs[0].1.as_slice(), b"after--rename");
        cache.finish_writeback(plan2.key, Ok(()));
        assert_eq!(cache.dirty_bytes(), 0);
    }

    #[test]
    fn w8_clean_folio_xarray_lookup_invalidation_truncate_and_lru_eviction() {
        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 800);
        let gen0 = cache.inode_generation(key);
        // Populate 4 clean folios (4 * 64 KiB = 256 KiB == clean_limit).
        for idx in 0..4u64 {
            let fill = (idx as u8) + 0x10;
            cache.put_clean_folio_if_gen(key, idx, Arc::new(alloc::vec![fill; FOLIO_BYTES]), gen0);
        }
        assert_eq!(cache.clean_bytes(), 4 * FOLIO_BYTES);

        // Cross-folio read spanning folios 1 and 2 must hit cleanly.
        let mut out = alloc::vec![0u8; 8192];
        let hit = cache.try_read(key, FOLIO_BYTES as u64 * 2 - 4096, &mut out);
        assert!(hit.hit && hit.bytes == 8192);
        assert!(out[..4096].iter().all(|&b| b == 0x11));
        assert!(out[4096..].iter().all(|&b| b == 0x12));

        // Adding a 5th folio exceeds clean_limit (256 KiB) and evicts oldest (0, 3) down to clean_target (192 KiB: folios 1, 2, 4).
        cache.put_clean_folio_if_gen(key, 4, Arc::new(alloc::vec![0x14; FOLIO_BYTES]), gen0);
        assert_eq!(cache.clean_bytes(), cache.policy().clean_target);

        // Truncate drops clean folios >= 2 (folios 2 and 4), leaving only folio 1 (64 KiB).
        cache.truncate(key, FOLIO_BYTES as u64 * 2, 1_000);
        assert_eq!(cache.clean_bytes(), FOLIO_BYTES);
        let mut probe = [0u8; 64];
        let eof = cache.try_read(key, FOLIO_BYTES as u64 * 2, &mut probe);
        assert!(eof.hit && eof.bytes == 0);
        let kept = cache.try_read(key, FOLIO_BYTES as u64, &mut probe);
        assert!(kept.hit && kept.bytes == 64 && probe.iter().all(|&b| b == 0x11));

        // Writing inside folio 1 invalidates that clean folio via XArray range removal.
        cache.stage_write(key, FOLIO_BYTES as u64 + 128, &[0x99; 64], None, 2_000);
        assert_eq!(cache.clean_bytes(), 0);
    }

    #[test]
    fn w8_zero_copy_clean_folio_borrows_heap_and_page_backed_arcs_without_copy() {
        struct FakePages {
            phys: u64,
            bytes: Vec<u8>,
        }
        impl CleanPageBacking for FakePages {
            fn as_bytes(&self) -> &[u8] {
                &self.bytes
            }
            fn phys_addr(&self) -> Option<u64> {
                Some(self.phys)
            }
        }

        let mut cache = FileCache::new(test_policy());
        let key = InodeKey::new(1, 800);
        let generation = cache.inode_generation(key);

        // 1. Page-backed folio inserted and borrowed zero-copy.
        let pages: Arc<dyn CleanPageBacking> = Arc::new(FakePages {
            phys: 0x3000_0000,
            bytes: alloc::vec![0xAB; FOLIO_BYTES],
        });
        let expected_ptr = pages.as_bytes().as_ptr();
        cache.put_clean_folio_bytes_if_gen(key, 0, FolioBytes::Pages(Arc::clone(&pages)), generation);
        assert_eq!(cache.clean_bytes(), FOLIO_BYTES);

        let (borrowed, got_gen) = cache.try_get_clean_folio(key, 0).unwrap();
        assert_eq!(got_gen, generation);
        assert!(borrowed.is_page_backed());
        assert_eq!(borrowed.phys_addr(), Some(0x3000_0000));
        assert_eq!(borrowed.as_slice().as_ptr(), expected_ptr);
        assert_eq!(borrowed.strong_count(), 3); // local `pages` + cache + `borrowed`

        // Regular positional `try_read` also reads seamlessly from page-backed folios.
        let mut scratch = [0u8; 64];
        let res = cache.try_read(key, 128, &mut scratch);
        assert!(res.hit && res.bytes == 64 && scratch.iter().all(|&b| b == 0xAB));

        // 2. Heap-backed folio borrowed zero-copy.
        let heap = Arc::new(alloc::vec![0xCD; 4096]);
        let heap_ptr = heap.as_ptr();
        cache.put_clean_folio_if_gen(key, 1, Arc::clone(&heap), generation);
        let (borrowed_heap, _) = cache.try_get_clean_folio(key, 1).unwrap();
        assert!(!borrowed_heap.is_page_backed());
        assert_eq!(borrowed_heap.as_slice().as_ptr(), heap_ptr);
        assert_eq!(borrowed_heap.strong_count(), 3);

        // 3. Staging a dirty write invalidates overlapping clean folio and prevents
        // stale clean zero-copy borrows while dirty.
        cache.stage_write(key, 0, b"dirty", Some(FOLIO_BYTES as u64), 100);
        assert!(cache.try_get_clean_folio(key, 0).is_none());
        assert!(cache.try_get_clean_folio(key, 1).is_none());
    }

    #[test]
    fn w8_in_flight_writeback_preserves_read_coherence_and_atomic_append() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 800);
        shard.on_open(key);
        let (end1, _, _) = shard.stage_append(key, b"HELLO-", 0, 100, 1700000001, 42, 1 << 30).unwrap();
        assert_eq!(end1, 6);
        let (end2, _, _) = shard.stage_append(key, b"WORLD", 0, 200, 1700000002, 99, 1 << 30).unwrap();
        assert_eq!(end2, 11);

        // Start writeback -> extents move to in_flight_extents while still readable!
        let (plan, taken) = shard.take_writeback_plan(key, 65536).unwrap();
        assert_eq!(taken, 11);
        assert_eq!((plan.mtime_secs, plan.mtime_nanos), (1700000002, 99));
        assert!(shard.is_writeback_in_flight(key));

        // Reader during in-flight writeback MUST still observe "HELLO-WORLD"!
        let mut out = [0u8; 11];
        let r = shard.try_read(key, 0, &mut out);
        assert!(r.hit && r.bytes == 11 && &out == b"HELLO-WORLD");

        // Newer write overlapping part of in-flight range MUST win on top of in-flight snapshot!
        shard.stage_write_timed(key, 6, b"EARTH", Some(11), 300, 1700000003, 7);
        let r2 = shard.try_read(key, 0, &mut out);
        assert!(r2.hit && r2.bytes == 11 && &out == b"HELLO-EARTH");

        // Finish pass 1: logical_size stays 11 while pass 2 is still dirty!
        shard.finish_writeback(key, Ok(()));
        assert_eq!(shard.effective_size(key, 0), 11);
        let (plan2, _) = shard.take_writeback_plan(key, 65536).unwrap();
        assert_eq!(plan2.runs[0].0, 6);
        assert_eq!(plan2.runs[0].1.as_slice(), b"EARTH");
        shard.finish_writeback(key, Ok(()));
        // Once completely clean, disk size is authoritative again.
        assert_eq!(shard.known_logical_size(key), None);
    }

    #[test]
    fn has_prefix_cached_covers_clean_dirty_and_inflight_ranges() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 901);
        assert!(shard.has_prefix_cached(key, 0));
        assert!(!shard.has_prefix_cached(key, 16));
        shard.stage_write(key, 0, b"0123456789abcdef", Some(0), 10);
        assert!(shard.has_prefix_cached(key, 16));
        assert!(!shard.has_prefix_cached(key, 17));
        assert!(!shard.has_prefix_cached(key, FOLIO_BYTES as u64 + 1));
        let _ = shard.take_writeback_plan(key, 65536).unwrap();
        assert!(shard.has_prefix_cached(key, 16));
        shard.finish_writeback(key, Ok(()));
        assert!(!shard.has_prefix_cached(key, 16));
        let clean_gen = shard.inode_generation(key);
        shard.put_clean_folio_if_gen(key, 0, Arc::new(b"0123456789abcdef".to_vec()), clean_gen);
        assert!(shard.has_prefix_cached(key, 16));
        // Multi-folio clean files (> 64 KiB) also report prefix cached when every folio is resident.
        let key2 = InodeKey::new(1, 902);
        let g2 = shard.inode_generation(key2);
        shard.put_clean_folio_if_gen(key2, 0, Arc::new(alloc::vec![0x11; FOLIO_BYTES]), g2);
        assert!(!shard.has_prefix_cached(key2, FOLIO_BYTES as u64 + 128));
        shard.put_clean_folio_if_gen(key2, 1, Arc::new(alloc::vec![0x22; 128]), g2);
        assert!(shard.has_prefix_cached(key2, FOLIO_BYTES as u64 + 128));
        assert!(!shard.has_prefix_cached(key2, FOLIO_BYTES as u64 + 129));
    }

    #[test]
    fn evict_one_whole_clean_preserves_clean_folios() {
        let mut shard = FileCacheShard::new();
        let k_whole = InodeKey::new(1, 910);
        let k_folio = InodeKey::new(1, 911);
        let g_whole = shard.inode_generation(k_whole);
        let g_folio = shard.inode_generation(k_folio);
        assert_eq!(
            shard.put_whole_clean_if_gen(k_whole, Arc::new(alloc::vec![0xabu8; 4096]), g_whole),
            4096
        );
        assert_eq!(
            shard.put_clean_folio_if_gen(k_folio, 0, Arc::new(alloc::vec![0xcdu8; 4096]), g_folio),
            4096
        );
        assert_eq!(shard.evict_one_whole_clean(), 4096);
        assert!(shard.try_get_whole_clean(k_whole).is_none());
        assert!(shard.try_get_clean_folio(k_folio, 0).is_some());
        assert_eq!(shard.evict_one_whole_clean(), 0);
    }

    #[test]
    fn sequential_64k_writes_coalesce_to_1m_and_seed_known_size() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 920);
        assert_eq!(shard.known_logical_size(key), None);
        shard.seed_known_size(key, 0);
        assert_eq!(shard.known_logical_size(key), Some(0));
        let chunk = alloc::vec![0x5au8; FOLIO_BYTES];
        for i in 0..16u64 {
            shard.stage_write(key, i * FOLIO_BYTES as u64, &chunk, Some(i * FOLIO_BYTES as u64), 100);
        }
        let (plan, taken) = shard.take_writeback_plan(key, 4 * 1024 * 1024).unwrap();
        assert_eq!(taken, 1024 * 1024);
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].0, 0);
        assert_eq!(plan.runs[0].1.len(), 1024 * 1024);
    }

    #[test]
    fn delayed_unlink_does_not_wipe_reused_inode_generation() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 524_533);

        // First file (ext4 generation 10) is opened, written, and closed.
        shard.on_open_with_gen(key, Some(10));
        shard.stage_write(key, 0, b"old-temp-file", Some(0), 100);
        shard.on_close(key);

        // Concurrent creator allocates the same inode number with generation 11,
        // stages 512 bytes, and closes the handle before the old unlink finishes
        // updating file_cache.
        shard.discard_for_new_inode(key, 11);
        shard.on_open_with_gen(key, Some(11));
        let payload = alloc::vec![0x42u8; 512];
        shard.stage_write(key, 0, &payload, Some(0), 200);
        shard.on_close(key);

        // Delayed unlink for generation 10 must be ignored.
        let (dd, cd) = shard.mark_unlinked_if_gen(key, 10);
        assert_eq!((dd, cd), (0, 0));
        assert!(shard.is_dirty(key));
        assert!(!shard.is_unlinked(key));
        assert_eq!(shard.effective_size(key, 0), 512);

        // Matching unlink for generation 11 must still drop the dirty payload.
        let (dd2, _) = shard.mark_unlinked_if_gen(key, 11);
        assert_eq!(dd2, -512);
        assert!(!shard.is_dirty(key));
    }

    #[test]
    fn stat_overlay_and_writeback_promotion_preserve_size_and_clean_data() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 930);

        shard.discard_for_new_inode(key, 7);
        shard.seed_known_size(key, 0);
        let payload = alloc::vec![0xA5u8; 512];
        shard.stage_write(key, 0, &payload, Some(0), 100);

        let ov_dirty = shard.stat_overlay(key);
        assert!(ov_dirty.pending);
        assert_eq!(ov_dirty.logical_size, Some(512));

        let (_plan, taken) = shard.take_writeback_plan(key, 65536).unwrap();
        assert_eq!(taken, 512);
        let ov_inflight = shard.stat_overlay(key);
        assert!(ov_inflight.pending);
        assert_eq!(ov_inflight.logical_size, Some(512));

        let out = shard.finish_writeback_and_promote(key, Ok(()), true);
        assert!(out.was_in_flight);
        assert_eq!(out.committed_size, Some(512));
        assert_eq!(out.clean_delta, 512);
        assert_ne!(out.generation, 0);

        // Post-writeback read must hit the promoted clean folio with zero disk I/O.
        let ov_clean = shard.stat_overlay(key);
        assert!(!ov_clean.pending);
        assert_eq!(ov_clean.generation, out.generation);
        assert!(shard.has_prefix_cached(key, 512));
        let mut buf = [0u8; 512];
        let rd = shard.try_read(key, 0, &mut buf);
        assert!(rd.hit);
        assert_eq!(rd.bytes, 512);
        assert_eq!(buf[0], 0xA5);

        // Partial overwrite of a larger file must NOT promote a short non-EOF extent.
        let key2 = InodeKey::new(1, 931);
        shard.stage_write(key2, 0, &payload, Some(8192), 200);
        let _ = shard.take_writeback_plan(key2, 65536).unwrap();
        let out2 = shard.finish_writeback_and_promote(key2, Ok(()), true);
        assert_eq!(out2.clean_delta, 0);
        assert_eq!(out2.committed_size, Some(8192));
        assert!(!shard.has_prefix_cached(key2, 512));
    }

    #[test]
    fn page_backed_dirty_writes_coalesce_and_preserve_phys_addr_in_writeback_plan() {
        struct MockDirtyPages {
            buf: Vec<u8>,
            len: usize,
            phys: u64,
        }
        impl CleanPageBacking for MockDirtyPages {
            fn as_bytes(&self) -> &[u8] {
                &self.buf[..self.len]
            }
            fn phys_addr(&self) -> Option<u64> {
                Some(self.phys)
            }
        }
        impl DirtyPageBacking for MockDirtyPages {
            fn as_bytes(&self) -> &[u8] {
                &self.buf[..self.len]
            }
            fn capacity_bytes_mut(&mut self) -> &mut [u8] {
                &mut self.buf
            }
            fn len(&self) -> usize {
                self.len
            }
            fn capacity(&self) -> usize {
                self.buf.len()
            }
            fn set_len(&mut self, len: usize) {
                self.len = len;
            }
            fn into_clean(self: alloc::boxed::Box<Self>) -> Arc<dyn CleanPageBacking> {
                let arc: Arc<Self> = Arc::from(self);
                arc
            }
        }
        fn alloc_mock(cap: usize) -> Option<DirtyBuf> {
            Some(DirtyBuf::Pages(alloc::boxed::Box::new(MockDirtyPages {
                buf: alloc::vec![0u8; cap],
                len: 0,
                phys: 0x4000_0000,
            })))
        }

        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 940);
        for i in 0..16u64 {
            let chunk = alloc::vec![(i as u8).wrapping_add(1); FOLIO_BYTES];
            shard.stage_write_timed_with_alloc(
                key,
                i * FOLIO_BYTES as u64,
                &chunk,
                Some(0),
                100 + i,
                10,
                0,
                Some(alloc_mock),
            );
        }
        let (plan, taken) = shard.take_writeback_plan(key, 4 * 1024 * 1024).unwrap();
        assert_eq!(taken, 1024 * 1024);
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].0, 0);
        assert!(plan.runs[0].1.is_page_backed());
        assert_eq!(plan.runs[0].1.phys_addr(), Some(0x4000_0000));
        assert_eq!(plan.runs[0].1.len(), 1024 * 1024);
        assert_eq!(plan.runs[0].1[0], 1);
        assert_eq!(plan.runs[0].1[15 * FOLIO_BYTES], 16);

        // Read-while-in-flight must hit the page-backed in-flight snapshot.
        let mut out = [0u8; 4096];
        let rd = shard.try_read(key, 15 * FOLIO_BYTES as u64, &mut out);
        assert!(rd.hit);
        assert_eq!(rd.bytes, 4096);
        assert_eq!(out[0], 16);
    }

    #[test]
    fn rekey_virtual_inode_migrates_dirty_and_skips_virtual_writeback() {
        let pol = Policy::default();
        let mut old_shard = FileCacheShard::new();
        let mut new_shard = FileCacheShard::new();

        let vino_key = InodeKey::new(1, VIRTUAL_INODE_BIT | 7);
        let real_key = InodeKey::new(1, 42);
        assert!(is_virtual_inode(vino_key.inode));
        assert!(!is_virtual_inode(real_key.inode));

        old_shard.on_open(vino_key);
        old_shard.stage_write(vino_key, 0, b"hello virtual world", Some(0), 100);

        // Background writeback must never pick up an unmaterialized virtual inode.
        assert!(!old_shard.has_expired_or_dirty(10_000_000_000, pol.dirty_expire_ns, true));
        assert!(old_shard
            .take_eligible_plan_capped(Some(1), 10_000_000_000, true, true, &pol, 4096)
            .is_none());

        // Seed stale pre-reuse data on `real_key` to ensure rekey discards it cleanly.
        new_shard.stage_write(real_key, 0, b"stale", Some(0), 50);

        let extracted = old_shard.take_for_rekey(vino_key, real_key);
        assert!(extracted.is_some());
        assert_eq!(old_shard.lookup_rekey(vino_key), Some(real_key));
        assert!(!old_shard.is_dirty(vino_key));

        let outcome = new_shard.absorb_rekeyed(real_key, 99, extracted);
        assert_eq!(outcome.dirty_bytes_delta, -5);
        assert_eq!(outcome.dirty_inodes_delta, -1);

        // Real inode now owns the migrated dirty data and is eligible for writeback.
        assert!(new_shard.is_dirty(real_key));
        let mut buf = [0u8; 19];
        let rd = new_shard.try_read(real_key, 0, &mut buf);
        assert!(rd.hit);
        assert_eq!(&buf[..rd.bytes], b"hello virtual world");

        let (plan, taken) = new_shard
            .take_eligible_plan_capped(Some(1), 10_000_000_000, true, true, &pol, 4096)
            .expect("materialized inode must be eligible for writeback");
        assert_eq!(plan.key, real_key);
        assert_eq!(taken, 19);
        assert_eq!(plan.runs[0].1.as_slice(), b"hello virtual world");
    }

    #[test]
    fn bounded_read_miss_chunk_never_zeroes_beyond_requested_window() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 77);
        shard.on_open(key);
        // Logical size is 2 MiB with a dirty tail write at 1.5 MiB.
        let tail_off = 1536 * 1024u64;
        shard.stage_write(key, tail_off, &[0xAB; 4096], Some(2 * 1024 * 1024), 10);

        // Simulate a caller reading a 2 MiB file in bounded 1 MiB `MAX_READ_BYTES` chunks.
        let chunk_len = 1024 * 1024usize;
        let mut full = alloc::vec![0x55u8; 2 * chunk_len];
        // First bounded 1 MiB chunk read from disk returns 1 MiB of 0x11 bytes.
        full[..chunk_len].fill(0x11);
        let (n0, _) = shard.finish_read_miss(key, 0, &mut full[..chunk_len], chunk_len, 0);
        assert_eq!(n0, chunk_len);
        assert!(full[..chunk_len].iter().all(|&b| b == 0x11));
        // Untouched second half of caller's buffer must NOT be zero-filled.
        assert!(full[chunk_len..].iter().all(|&b| b == 0x55));

        // Second bounded 1 MiB chunk returns 1 MiB of 0x22 from disk + dirty 0xAB overlay at 1.5 MiB.
        full[chunk_len..].fill(0x22);
        let (n1, _) = shard.finish_read_miss(key, chunk_len as u64, &mut full[chunk_len..], chunk_len, 0);
        assert_eq!(n1, chunk_len);
        let rel = (tail_off as usize) - chunk_len;
        assert!(full[chunk_len..chunk_len + rel].iter().all(|&b| b == 0x22));
        assert!(full[chunk_len + rel..chunk_len + rel + 4096].iter().all(|&b| b == 0xAB));
        assert!(full[chunk_len + rel + 4096..].iter().all(|&b| b == 0x22));
    }

    #[test]
    fn open_after_virtual_rekey_with_none_gen_preserves_dirty_data() {
        let mut old_shard = FileCacheShard::new();
        let mut new_shard = FileCacheShard::new();
        let vino_key = InodeKey::new(1, VIRTUAL_INODE_BIT | 19);
        let real_key = InodeKey::new(1, 512);

        old_shard.on_open_with_gen(vino_key, None);
        old_shard.stage_write(vino_key, 0, b"\x7fELFobject-payload", Some(0), 100);

        let extracted = old_shard.take_for_rekey(vino_key, real_key);
        let _ = new_shard.absorb_rekeyed(real_key, 0x4000_0055, extracted);

        // A concurrent reader that resolved `vino_key` just before materialization
        // follows the rekey redirect to `real_key` with `ext4_gen = None` and must
        // preserve all staged dirty bytes and logical size.
        let (dd, cd) = new_shard.on_open_with_gen(real_key, None);
        assert_eq!((dd, cd), (0, 0));
        let mut out = [0u8; 18];
        let rd = new_shard.try_read(real_key, 0, &mut out);
        assert!(rd.hit);
        assert_eq!(&out[..rd.bytes], b"\x7fELFobject-payload");
    }

    #[test]
    fn shared_read_lock_open_and_close_preserve_refcount_and_gen_safety() {
        let mut shard = FileCacheShard::new();
        let key = InodeKey::new(1, 77);
        assert!(!shard.try_on_open_shared(key, Some(42)));
        let _ = shard.on_open_with_gen(key, Some(42));
        // Matching generation hits shared fast path; mismatched generation falls back.
        assert!(shard.try_on_open_shared(key, Some(42)));
        assert!(!shard.try_on_open_shared(key, Some(43)));
        assert!(shard.has_open_handles(key));
        // First close (2 -> 1) stays on shared fast path; final close of empty entry falls back.
        assert!(shard.try_on_close_shared(key));
        assert!(shard.has_open_handles(key));
        assert!(!shard.try_on_close_shared(key));
        let _ = shard.on_close_with_reap(key);
        assert!(!shard.has_open_handles(key));
    }
}
