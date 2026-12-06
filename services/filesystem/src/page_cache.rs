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
    pub pre_truncate: Option<u64>,
    pub runs: Vec<(u64, Arc<Vec<u8>>)>,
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

/// Zero-copy shared backing for a cached clean folio: either a heap `Arc<Vec<u8>>`
/// or page-aligned physical frames (`Arc<dyn CleanPageBacking>`).
#[derive(Clone)]
pub enum FolioBytes {
    Heap(Arc<Vec<u8>>),
    Pages(Arc<dyn CleanPageBacking>),
}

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
    dirty_extents: BTreeMap<u64, Vec<u8>>,
    in_flight_extents: BTreeMap<u64, Arc<Vec<u8>>>,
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
    open_handles: u32,
    errseq: u32,
    last_error: Option<Error>,
}

impl InodeEntry {
    fn is_dirty(&self) -> bool {
        !self.dirty_extents.is_empty() || self.pending_truncate.is_some()
    }

    fn has_pending_writes(&self) -> bool {
        self.is_dirty() || self.writeback_in_flight || !self.in_flight_extents.is_empty()
    }

    fn is_empty(&self) -> bool {
        self.clean_folios.is_empty()
            && self.whole_clean.is_none()
            && !self.is_dirty()
            && !self.writeback_in_flight
            && self.in_flight_extents.is_empty()
            && self.open_handles == 0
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
                    let target_cap = if data.len() < FOLIO_BYTES && prev_buf.len() < FOLIO_BYTES {
                        FOLIO_BYTES
                    } else {
                        MAX_COALESCE_BYTES
                    };
                    if prev_buf.capacity() < target_cap {
                        if target_cap == MAX_COALESCE_BYTES {
                            if let Some(mut pooled) = pool.pop() {
                                pooled.clear();
                                pooled.extend_from_slice(prev_buf);
                                pooled.extend_from_slice(data);
                                *prev_buf = pooled;
                                self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                                return (
                                    self.dirty_bytes as isize - prev_dirty as isize,
                                    -(clean_removed as isize),
                                );
                            }
                        }
                        let _ = prev_buf.try_reserve(target_cap - prev_buf.len());
                    }
                    prev_buf.extend_from_slice(data);
                    self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                    return (
                        self.dirty_bytes as isize - prev_dirty as isize,
                        -(clean_removed as isize),
                    );
                }
                if end <= prev_end {
                    let rel = (offset - prev_start) as usize;
                    prev_buf[rel..rel + data.len()].copy_from_slice(data);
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
            let mut v = if data.len() >= FOLIO_BYTES && data.len() <= MAX_COALESCE_BYTES {
                if let Some(mut pooled) = pool.pop() {
                    pooled.clear();
                    pooled.extend_from_slice(data);
                    pooled
                } else if data.len() < MAX_COALESCE_BYTES
                    && offset >= data.len() as u64
                    && !self.dirty_extents.is_empty()
                {
                    let mut buf = Vec::new();
                    if buf.try_reserve_exact(MAX_COALESCE_BYTES).is_err() {
                        let _ = buf.try_reserve_exact(data.len());
                    }
                    buf.extend_from_slice(data);
                    buf
                } else {
                    data.to_vec()
                }
            } else {
                data.to_vec()
            };
            let _ = &mut v;
            self.dirty_extents.insert(offset, v);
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
            merged[rel..rel + buf.len()].copy_from_slice(&buf);
        }
        let rel = (offset - merged_start) as usize;
        merged[rel..rel + data.len()].copy_from_slice(data);
        self.dirty_bytes = self
            .dirty_bytes
            .saturating_sub(removed_bytes)
            .saturating_add(merged_len);
        self.dirty_extents.insert(merged_start, merged);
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
    /// setting `pending_truncate` (caller immediately executes disk truncate).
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
        if size > FOLIO_BYTES as u64 {
            return false;
        }
        if self
            .clean_folios
            .get(0)
            .is_some_and(|f| f.bytes.len() as u64 >= size)
        {
            return true;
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

    fn take_writeback_plan(&mut self, key: InodeKey, max_bytes: usize) -> Option<(WritebackPlan, usize)> {
        if self.writeback_in_flight || self.unlinked || !self.is_dirty() {
            return None;
        }
        self.writeback_in_flight = true;
        self.in_flight_extents.clear();
        let pre_truncate = self.pending_truncate.take();
        let mut runs: Vec<(u64, Arc<Vec<u8>>)> = Vec::new();
        let mut taken_bytes = 0usize;
        let cap = max_bytes.max(4096);

        // Extract contiguous coalesced runs up to `cap` bytes (<= 4 MiB per pass).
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
                let tail = first_buf[cap..].to_vec();
                let head = first_buf[..cap].to_vec();
                self.dirty_extents.insert(first_start.saturating_add(cap as u64), tail);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(head.len());
                taken_bytes = taken_bytes.saturating_add(head.len());
                let arc = Arc::new(head);
                self.in_flight_extents.insert(first_start, Arc::clone(&arc));
                runs.push((first_start, arc));
                break;
            }

            // Cap each contiguous merged buffer at 1 MiB (NVMe max transfer) so
            // 4 MiB WriteBatch plans never require a single 4 MiB contiguous heap block.
            const MAX_RUN_BYTES: usize = 1024 * 1024;
            let mut run_end = first_start.saturating_add(first_buf.len() as u64);
            let mut merged_len = first_buf.len();
            let mut group = Vec::new();
            group.push(first_buf);

            while taken_bytes + merged_len < cap && merged_len < MAX_RUN_BYTES {
                let Some((&next_start, next_ref)) = self.dirty_extents.iter().next() else {
                    break;
                };
                if next_start != run_end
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

            let merged = if group.len() == 1 {
                group.pop().unwrap()
            } else {
                let mut out = Vec::with_capacity(merged_len);
                for g in group {
                    out.extend_from_slice(&g);
                }
                out
            };
            self.dirty_bytes = self.dirty_bytes.saturating_sub(merged.len());
            taken_bytes = taken_bytes.saturating_add(merged.len());
            let arc = Arc::new(merged);
            self.in_flight_extents.insert(first_start, Arc::clone(&arc));
            runs.push((first_start, arc));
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

/// One cache-line-aligned shard of the unified inode-keyed file cache.
pub struct FileCacheShard {
    entries: BTreeMap<InodeKey, InodeEntry>,
    tick: u64,
    free_1m_bufs: Vec<Vec<u8>>,
}

impl FileCacheShard {
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            tick: 0,
            free_1m_bufs: Vec::new(),
        }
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
        runs: Vec<(u64, Arc<Vec<u8>>)>,
        overflow: &mut Vec<Vec<u8>>,
        max_overflow: usize,
    ) {
        let local_cap = if max_overflow > 0 { 2 } else { 16 };
        const ONE_MIB: usize = 1024 * 1024;
        for (_, arc) in runs {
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

    pub fn recycle_writeback_runs(&mut self, runs: Vec<(u64, Arc<Vec<u8>>)>) {
        self.recycle_writeback_runs_with_overflow(runs, &mut Vec::new(), 0);
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    pub fn inode_generation(&self, key: InodeKey) -> u64 {
        self.entries.get(&key).map_or(0, |e| e.generation)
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
        e.open_handles = e.open_handles.saturating_add(1);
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
        e.open_handles = e.open_handles.saturating_add(1);
        (-(dirty_removed as isize), -(clean_removed as isize))
    }

    pub fn seed_known_size(&mut self, key: InodeKey, disk_size: u64) {
        let e = self.entries.entry(key).or_default();
        if e.logical_size.is_none() && !e.has_pending_writes() {
            e.logical_size = Some(disk_size);
        }
    }

    pub fn on_close(&mut self, key: InodeKey) -> (isize, isize) {
        let Some(e) = self.entries.get_mut(&key) else {
            return (0, 0);
        };
        e.open_handles = e.open_handles.saturating_sub(1);
        let mut dirty_removed = 0usize;
        let mut clean_removed = 0usize;
        if e.unlinked && e.open_handles == 0 {
            dirty_removed = e.clear_dirty();
            clean_removed = e.clear_clean();
            e.logical_size = None;
            e.unlinked = false;
        }
        if e.is_empty() {
            self.entries.remove(&key);
        }
        (-(dirty_removed as isize), -(clean_removed as isize))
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
                if all_present {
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
        if e.open_handles == 0 {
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
                mount.is_none_or(|m| k.mount == m)
                    && !e.writeback_in_flight
                    && !e.unlinked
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
        let Some(e) = self.entries.get_mut(&key) else {
            return;
        };
        e.writeback_in_flight = false;
        e.in_flight_extents.clear();
        if let Err(err) = result {
            e.errseq = e.errseq.wrapping_add(1);
            e.last_error = Some(err);
        }
        if !e.is_dirty() {
            e.first_dirty_ns = None;
            if !e.unlinked {
                e.logical_size = None;
            }
        }
        if e.is_empty() {
            self.entries.remove(&key);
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

    pub fn has_expired_or_dirty(&self, now_ns: u64, expire_ns: u64, any_dirty: bool) -> bool {
        self.entries.values().any(|e| {
            !e.writeback_in_flight
                && !e.unlinked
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
        self.shards[key.shard_index()].finish_writeback(key, result);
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
}
