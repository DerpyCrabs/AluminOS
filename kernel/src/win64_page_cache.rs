#![forbid(unsafe_code)]
//! Process-shared write-back + clean-read page cache and dentry/stat/readdir
//! cache for Win64 ext4 file I/O.
//!
//! Architecture:
//! - **Write-back layer (`DIRTY_SHARDS`)**: 64-way cache-line-aligned sharded
//!   dirty page cache and in-flight flush tracker. Coalesces small sequential
//!   and random writes across handles by normalized ext4 path, serves coherent
//!   reads without forcing disk flushes, discards dirty data on unlink/truncate,
//!   and flushes durably on explicit `FlushFileBuffers`, cache pressure, or
//!   clean OS shutdown (`join_shutdown`). Tracked by `DIRTY_FILE_COUNT` and
//!   `FLUSHING_COUNT` so pure-read workloads skip dirty-cache locks completely,
//!   while concurrent writers on different files never contend on one global lock.
//! - **Clean file content cache (`CLEAN_SHARDS`)**: 64-way cache-line-aligned
//!   sharded cache storing immutable `Arc<Vec<u8>>` buffers for unmodified
//!   files up to `CLEAN_FILE_MAX_BYTES` (32 MiB), bounded to `CLEAN_CACHE_LIMIT`
//!   (128 MiB) with shard-local LRU ticks and round-robin eviction to
//!   `CLEAN_CACHE_TARGET` (96 MiB). Enables lock-free-copy parallel reads and
//!   zero-copy read-only `MapViewOfFile` across all cores.
//! - **Metadata (`STAT_SHARDS`) & Directory Listing (`DIR_SHARDS`) caches**:
//!   64-way sharded dentry/stat/readdir caches with positive + negative lookups,
//!   authoritative parent-directory fallback (eliminating ext4 IPC for missing
//!   probes like `.gitignore`/`.ignore` and DLL searches), and strict O(1)
//!   generation-validated invalidation on every write, truncate, create,
//!   unlink, mkdir, rmdir, and rename.

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::{Mutex, RwLock};

/// Maximum dirty bytes retained across all cached files before LRU writeback.
pub const PAGE_CACHE_DIRTY_LIMIT: usize = 48 * 1024 * 1024;
/// Target dirty bytes after an LRU writeback pass.
pub const PAGE_CACHE_DIRTY_TARGET: usize = 32 * 1024 * 1024;
/// Maximum single clean file size eligible for the heap clean content cache (8 MiB).
/// Larger files stream via `file_cache` folio-pool / `Ext4FileBuf` outside the kernel heap.
pub const CLEAN_FILE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum total clean bytes retained across all clean shards (48 MiB).
pub const CLEAN_CACHE_LIMIT: usize = 48 * 1024 * 1024;
/// Target clean bytes after an LRU eviction sweep (32 MiB).
pub const CLEAN_CACHE_TARGET: usize = 32 * 1024 * 1024;

const NUM_SHARDS: usize = 64;
const STAT_PER_SHARD_LIMIT: usize = 512;
const DIR_PER_SHARD_LIMIT: usize = 64;

#[repr(align(64))]
struct AlignedMutex<T>(Mutex<T>);

struct MaskedMutexGuard<'a, T> {
    guard: spin::MutexGuard<'a, T>,
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
}

impl<T> core::ops::Deref for MaskedMutexGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> core::ops::DerefMut for MaskedMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> AlignedMutex<T> {
    const fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    #[inline]
    fn lock(&self) -> MaskedMutexGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.0.lock();
        MaskedMutexGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }
}

#[repr(align(64))]
struct AlignedRwLock<T>(RwLock<T>);

struct MaskedRwReadGuard<'a, T> {
    guard: spin::RwLockReadGuard<'a, T>,
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
}

impl<T> core::ops::Deref for MaskedRwReadGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.guard
    }
}

struct MaskedRwWriteGuard<'a, T> {
    guard: spin::RwLockWriteGuard<'a, T>,
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
}

impl<T> core::ops::Deref for MaskedRwWriteGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> core::ops::DerefMut for MaskedRwWriteGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> AlignedRwLock<T> {
    const fn new(value: T) -> Self {
        Self(RwLock::new(value))
    }

    #[inline]
    fn read(&self) -> MaskedRwReadGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.0.read();
        MaskedRwReadGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }

    #[inline]
    fn write(&self) -> MaskedRwWriteGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.0.write();
        MaskedRwWriteGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }
}

#[inline]
fn shard_index(path: &str) -> usize {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in path.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((hash ^ (hash >> 32)) as usize) & (NUM_SHARDS - 1)
}

/// Returns the normalized parent directory of a normalized ext4 path.
pub fn parent_dir(path: &str) -> &str {
    if path == "/" || path.is_empty() {
        return "/";
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/",
        Some(idx) => &trimmed[..idx],
    }
}

/// Joins a normalized directory path and a single child filename.
pub fn join_child_path(dir: &str, name: &str) -> String {
    if dir == "/" || dir.is_empty() {
        let mut s = String::with_capacity(1 + name.len());
        s.push('/');
        s.push_str(name);
        s
    } else {
        let mut s = String::with_capacity(dir.len() + 1 + name.len());
        s.push_str(dir);
        s.push('/');
        s.push_str(name);
        s
    }
}

/// Runs `f` with the joined child path using a 512-byte stack buffer for
/// typical paths, falling back to a heap `String` only when the result exceeds
/// 512 bytes.
fn with_child_path<R>(dir: &str, name: &str, f: impl FnOnce(&str) -> R) -> R {
    const STACK_CAP: usize = 512;
    let dir_bytes = dir.as_bytes();
    let name_bytes = name.as_bytes();
    let root_only = dir == "/" || dir.is_empty();
    let total = if root_only {
        1usize.saturating_add(name_bytes.len())
    } else {
        dir_bytes
            .len()
            .saturating_add(1)
            .saturating_add(name_bytes.len())
    };
    if total <= STACK_CAP {
        let mut buf = [0u8; STACK_CAP];
        if root_only {
            buf[0] = b'/';
            buf[1..1 + name_bytes.len()].copy_from_slice(name_bytes);
        } else {
            buf[..dir_bytes.len()].copy_from_slice(dir_bytes);
            buf[dir_bytes.len()] = b'/';
            buf[dir_bytes.len() + 1..total].copy_from_slice(name_bytes);
        }
        if let Ok(s) = core::str::from_utf8(&buf[..total]) {
            return f(s);
        }
    }
    let owned = join_child_path(dir, name);
    f(&owned)
}

fn join_child_path_arc(dir: &str, name: &str) -> Arc<str> {
    with_child_path(dir, name, |p| Arc::<str>::from(p))
}

// ============================================================================
// Layer 1: Write-back Dirty Page Cache
// ============================================================================

#[derive(Default)]
struct CachedFile {
    /// Merged contiguous dirty extents keyed by byte offset.
    dirty_extents: BTreeMap<u64, Vec<u8>>,
    /// Sum of lengths across `dirty_extents`.
    dirty_bytes: usize,
    /// Authoritative logical file size once modified in cache.
    logical_size: Option<u64>,
    /// Deferred truncate target to apply BEFORE writing `dirty_extents`.
    pending_truncate: Option<u64>,
    /// Monotonic touch counter for LRU eviction.
    lru_tick: u64,
}

impl CachedFile {
    fn is_dirty(&self) -> bool {
        !self.dirty_extents.is_empty() || self.pending_truncate.is_some()
    }

    #[cfg(test)]
    fn stage_write(&mut self, offset: u64, data: &[u8]) -> isize {
        self.try_stage_write(offset, data).unwrap_or(0)
    }

    fn try_stage_write(&mut self, offset: u64, data: &[u8]) -> Option<isize> {
        if data.is_empty() {
            return Some(0);
        }
        let end = offset.saturating_add(data.len() as u64);
        let prev_total = self.dirty_bytes;

        // Fast path: pure append (capped to avoid quadratic realloc on huge extents)
        // or in-place overwrite inside an immediate predecessor.
        const MAX_EAGER_EXTENT: usize = 256 * 1024;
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
                if prev_end == offset && prev_buf.len().saturating_add(data.len()) <= MAX_EAGER_EXTENT {
                    prev_buf.try_reserve(data.len()).ok()?;
                    prev_buf.extend_from_slice(data);
                    self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                    return Some(self.dirty_bytes as isize - prev_total as isize);
                }
                if end <= prev_end {
                    let rel = (offset - prev_start) as usize;
                    prev_buf[rel..rel + data.len()].copy_from_slice(data);
                    return Some(0);
                }
            }
        }

        // General merge path: coalesce ONLY strictly overlapping dirty extents.
        // Non-overlapping adjacent extents stay separate during writes (O(1))
        // and are coalesced linearly once inside `coalesce_dirty_runs` on flush.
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
            let mut copy = Vec::new();
            copy.try_reserve_exact(data.len()).ok()?;
            copy.extend_from_slice(data);
            self.dirty_extents.insert(offset, copy);
            self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
            return Some(self.dirty_bytes as isize - prev_total as isize);
        }

        let mut merged_start = offset;
        let mut merged_end = end;
        for &k in &keys {
            if let Some(buf) = self.dirty_extents.get(&k) {
                merged_start = merged_start.min(k);
                merged_end = merged_end.max(k.saturating_add(buf.len() as u64));
            }
        }
        let merged_len = usize::try_from(merged_end.saturating_sub(merged_start)).ok()?;
        let mut merged = Vec::new();
        merged.try_reserve_exact(merged_len).ok()?;
        merged.resize(merged_len, 0);
        let mut removed_bytes = 0usize;
        for k in keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                let rel = (k - merged_start) as usize;
                merged[rel..rel + buf.len()].copy_from_slice(&buf);
                removed_bytes = removed_bytes.saturating_add(buf.len());
            }
        }
        let rel = (offset - merged_start) as usize;
        merged[rel..rel + data.len()].copy_from_slice(data);
        self.dirty_bytes = self
            .dirty_bytes
            .saturating_sub(removed_bytes)
            .saturating_add(merged_len);
        self.dirty_extents.insert(merged_start, merged);
        Some(self.dirty_bytes as isize - prev_total as isize)
    }

    fn try_read_exact(&self, offset: u64, dst: &mut [u8]) -> bool {
        if dst.is_empty() {
            return true;
        }
        let Some(end) = offset.checked_add(dst.len() as u64) else {
            return false;
        };
        let Some((&first_start, first_buf)) = self.dirty_extents.range(..=offset).next_back() else {
            return false;
        };
        let first_end = first_start.saturating_add(first_buf.len() as u64);
        if first_end >= end {
            let rel = (offset - first_start) as usize;
            dst.copy_from_slice(&first_buf[rel..rel + dst.len()]);
            return true;
        }
        if first_end <= offset {
            return false;
        }
        // Check whether contiguous adjacent extents completely cover [offset, end).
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
        if covered < end {
            return false;
        }
        self.overlay_read(offset, dst);
        true
    }

    fn overlay_read(&self, offset: u64, dst: &mut [u8]) {
        if dst.is_empty() || self.dirty_extents.is_empty() {
            return;
        }
        let req_end = offset.saturating_add(dst.len() as u64);
        // Include any extent starting at or before `offset` that might span into `[offset, req_end)`.
        let start_key = self
            .dirty_extents
            .range(..=offset)
            .next_back()
            .map(|(&k, _)| k)
            .unwrap_or(offset);
        for (&ext_start, buf) in self.dirty_extents.range(start_key..req_end) {
            let ext_end = ext_start.saturating_add(buf.len() as u64);
            let ov_start = offset.max(ext_start);
            let ov_end = req_end.min(ext_end);
            if ov_start < ov_end {
                let len = (ov_end - ov_start) as usize;
                let dst_off = (ov_start - offset) as usize;
                let src_off = (ov_start - ext_start) as usize;
                dst[dst_off..dst_off + len].copy_from_slice(&buf[src_off..src_off + len]);
            }
        }
    }

    fn truncate(&mut self, new_size: u64) -> isize {
        let prev_total = self.dirty_bytes;
        // Drop extents starting at or beyond `new_size`.
        let tail_keys: Vec<u64> = self.dirty_extents.range(new_size..).map(|(&k, _)| k).collect();
        for k in tail_keys {
            if let Some(buf) = self.dirty_extents.remove(&k) {
                self.dirty_bytes = self.dirty_bytes.saturating_sub(buf.len());
            }
        }
        // Trim any extent straddling `new_size`.
        if let Some((&start, buf)) = self.dirty_extents.range_mut(..new_size).next_back() {
            let end = start.saturating_add(buf.len() as u64);
            if end > new_size {
                let keep = (new_size - start) as usize;
                let drop_bytes = buf.len() - keep;
                buf.truncate(keep);
                self.dirty_bytes = self.dirty_bytes.saturating_sub(drop_bytes);
            }
        }
        // Any bytes on disk past `new_size` must be truncated/zeroed before dirty runs apply.
        self.pending_truncate = Some(match self.pending_truncate {
            Some(prev) => prev.min(new_size),
            None => new_size,
        });
        self.logical_size = Some(new_size);
        self.dirty_bytes as isize - prev_total as isize
    }
}

/// Snapshot of deferred ext4 mutations for a single normalized path.
pub struct FlushPlan {
    /// If present, apply `truncate_file(path, size)` BEFORE writing `runs`.
    pub pre_truncate: Option<u64>,
    /// Contiguous `(offset, bytes)` runs to write in ascending offset order.
    pub runs: Vec<(u64, Vec<u8>)>,
    /// If present and greater than the highest written byte, grow/set final EOF.
    pub final_size: Option<u64>,
    /// Clean generation snapshot captured when this flush began; if another
    /// mutation bumped `CLEAN_GEN` mid-flush, post-flush clean repopulation is skipped.
    pub(crate) start_clean_gen: u64,
}

/// Read-coherency metadata for a path in the write-back cache.
pub struct ReadMeta {
    /// Authoritative logical size if modified in cache.
    pub logical_size: Option<u64>,
    /// If present, on-disk bytes at or above this offset have been logically truncated/zeroed.
    pub disk_valid_limit: Option<u64>,
}

#[derive(Default)]
struct PageCacheInner {
    files: BTreeMap<String, CachedFile>,
    total_dirty_bytes: usize,
    tick: u64,
}

impl PageCacheInner {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn apply_delta(&mut self, delta: isize) {
        if delta >= 0 {
            self.total_dirty_bytes = self.total_dirty_bytes.saturating_add(delta as usize);
        } else {
            self.total_dirty_bytes = self.total_dirty_bytes.saturating_sub((-delta) as usize);
        }
    }

    #[cfg(test)]
    fn stage_write(&mut self, path: &str, offset: u64, data: &[u8], base_size: u64) -> bool {
        self.try_stage_write(path, offset, data, base_size).unwrap_or(true)
    }

    fn try_stage_write(&mut self, path: &str, offset: u64, data: &[u8], base_size: u64) -> Option<bool> {
        let tick = self.next_tick();
        let end = offset.saturating_add(data.len() as u64);
        let existed = self.files.contains_key(path);
        let entry = self.files.entry(String::from(path)).or_default();
        let Some(delta) = entry.try_stage_write(offset, data) else {
            if !existed && !entry.is_dirty() {
                self.files.remove(path);
            }
            return None;
        };
        let cur_sz = entry.logical_size.unwrap_or(base_size);
        entry.logical_size = Some(cur_sz.max(end));
        entry.lru_tick = tick;
        self.apply_delta(delta);
        Some(self.total_dirty_bytes >= PAGE_CACHE_DIRTY_LIMIT)
    }

    fn try_read_exact(&mut self, path: &str, offset: u64, dst: &mut [u8]) -> bool {
        let Some(entry) = self.files.get_mut(path) else {
            return false;
        };
        if entry.try_read_exact(offset, dst) {
            let tick = self.tick.wrapping_add(1);
            self.tick = tick;
            if let Some(e) = self.files.get_mut(path) {
                e.lru_tick = tick;
            }
            true
        } else {
            false
        }
    }

    fn read_meta(&self, path: &str) -> ReadMeta {
        match self.files.get(path) {
            Some(entry) => ReadMeta {
                logical_size: entry.logical_size,
                disk_valid_limit: entry.pending_truncate,
            },
            None => ReadMeta {
                logical_size: None,
                disk_valid_limit: None,
            },
        }
    }

    fn overlay_read(&self, path: &str, offset: u64, dst: &mut [u8]) {
        if let Some(entry) = self.files.get(path) {
            entry.overlay_read(offset, dst);
        }
    }

    fn truncate(&mut self, path: &str, new_size: u64) {
        let tick = self.next_tick();
        let entry = self.files.entry(String::from(path)).or_default();
        let delta = entry.truncate(new_size);
        entry.lru_tick = tick;
        self.apply_delta(delta);
    }

    fn effective_size(&self, path: &str, fallback: u64) -> u64 {
        self.files
            .get(path)
            .and_then(|e| e.logical_size)
            .unwrap_or(fallback)
    }

    fn discard(&mut self, path: &str) {
        if let Some(entry) = self.files.remove(path) {
            self.total_dirty_bytes = self.total_dirty_bytes.saturating_sub(entry.dirty_bytes);
        }
    }

    fn rename(&mut self, src: &str, dst: &str) {
        if src == dst {
            return;
        }
        if let Some(old_dst) = self.files.remove(dst) {
            self.total_dirty_bytes = self.total_dirty_bytes.saturating_sub(old_dst.dirty_bytes);
        }
        if let Some(mut entry) = self.files.remove(src) {
            entry.lru_tick = self.next_tick();
            self.files.insert(String::from(dst), entry);
        }
    }

fn coalesce_dirty_runs(extents: BTreeMap<u64, Vec<u8>>) -> Vec<(u64, Vec<u8>)> {
    const MAX_COALESCE_RUN: usize = 1024 * 1024;
    let mut runs: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut iter = extents.into_iter().peekable();
    while let Some((start, first_buf)) = iter.next() {
        let mut end = start.saturating_add(first_buf.len() as u64);
        if first_buf.len() >= MAX_COALESCE_RUN
            || iter
                .peek()
                .is_none_or(|(next_start, next_buf)| {
                    *next_start != end
                        || first_buf.len().saturating_add(next_buf.len()) > MAX_COALESCE_RUN
                })
        {
            runs.push((start, first_buf));
            continue;
        }
        let mut group = Vec::new();
        let mut total = first_buf.len();
        group.push(first_buf);
        while let Some(&(next_start, ref next_buf)) = iter.peek() {
            if next_start != end || total.saturating_add(next_buf.len()) > MAX_COALESCE_RUN {
                break;
            }
            let (_, buf) = iter.next().unwrap();
            end = end.saturating_add(buf.len() as u64);
            total = total.saturating_add(buf.len());
            group.push(buf);
        }
        let mut merged = Vec::new();
        if merged.try_reserve_exact(total).is_ok() {
            for buf in group {
                merged.extend_from_slice(&buf);
            }
            runs.push((start, merged));
        } else {
            let mut cur = start;
            for buf in group {
                let next = cur.saturating_add(buf.len() as u64);
                runs.push((cur, buf));
                cur = next;
            }
        }
    }
    runs
}

    fn take_flush(&mut self, path: &str) -> Option<FlushPlan> {
        let entry = self.files.remove(path)?;
        self.total_dirty_bytes = self.total_dirty_bytes.saturating_sub(entry.dirty_bytes);
        if !entry.is_dirty() {
            return None;
        }
        let runs = Self::coalesce_dirty_runs(entry.dirty_extents);
        Some(FlushPlan {
            pre_truncate: entry.pending_truncate,
            runs,
            final_size: entry.logical_size,
            start_clean_gen: 0,
        })
    }

    fn take_oldest_dirty(&mut self) -> Option<(String, FlushPlan)> {
        let victim = self
            .files
            .iter()
            .filter(|(_, e)| e.is_dirty())
            .min_by_key(|(_, e)| e.lru_tick)
            .map(|(k, _)| k.clone())?;
        let plan = self.take_flush(&victim)?;
        Some((victim, plan))
    }

    fn take_all_dirty(&mut self) -> Vec<(String, FlushPlan)> {
        let files = core::mem::take(&mut self.files);
        self.total_dirty_bytes = 0;
        let mut out = Vec::new();
        for (path, entry) in files {
            if entry.is_dirty() {
                out.push((
                    path,
                    FlushPlan {
                        pre_truncate: entry.pending_truncate,
                        runs: Self::coalesce_dirty_runs(entry.dirty_extents),
                        final_size: entry.logical_size,
                        start_clean_gen: 0,
                    },
                ));
            }
        }
        out
    }
}

struct DirtyShard {
    inner: PageCacheInner,
    /// Paths currently being flushed from this shard to ext4 (refcounted per path).
    flushing: BTreeMap<String, usize>,
}

impl DirtyShard {
    const fn new() -> Self {
        Self {
            inner: PageCacheInner {
                files: BTreeMap::new(),
                total_dirty_bytes: 0,
                tick: 0,
            },
            flushing: BTreeMap::new(),
        }
    }

    fn begin_flushing(&mut self, path: &str) {
        let before = self.flushing.len();
        *self.flushing.entry(String::from(path)).or_insert(0) += 1;
        apply_count_delta(&FLUSHING_COUNT, before, self.flushing.len());
    }

    fn end_flushing(&mut self, path: &str) {
        let before = self.flushing.len();
        if let Some(count) = self.flushing.get_mut(path) {
            if *count <= 1 {
                self.flushing.remove(path);
            } else {
                *count -= 1;
            }
        }
        apply_count_delta(&FLUSHING_COUNT, before, self.flushing.len());
    }
}

#[inline]
fn apply_count_delta(counter: &AtomicUsize, before: usize, after: usize) {
    if after > before {
        counter.fetch_add(after - before, Ordering::AcqRel);
    } else if before > after {
        counter.fetch_sub(before - after, Ordering::AcqRel);
    }
}

static DIRTY_SHARDS: [AlignedMutex<DirtyShard>; NUM_SHARDS] =
    [const { AlignedMutex::new(DirtyShard::new()) }; NUM_SHARDS];
static DIRTY_FILE_COUNT: AtomicUsize = AtomicUsize::new(0);
static DIRTY_TOTAL_BYTES: AtomicUsize = AtomicUsize::new(0);
static DIRTY_EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);
static FLUSHING_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(not(test))]
struct PathKeyInterner {
    next_key: u64,
    keys: BTreeMap<String, u64>,
}

#[cfg(not(test))]
impl PathKeyInterner {
    const fn new() -> Self {
        Self {
            next_key: 1,
            keys: BTreeMap::new(),
        }
    }
}

#[cfg(not(test))]
static DERPL_PATH_KEYS: AlignedMutex<PathKeyInterner> =
    AlignedMutex::new(PathKeyInterner::new());

#[cfg(not(test))]
fn intern_derpl_key(path: &str) -> u64 {
    let mut table = DERPL_PATH_KEYS.lock();
    if let Some(&key) = table.keys.get(path) {
        return key;
    }
    let key = table.next_key;
    table.next_key = table.next_key.saturating_add(1).max(1);
    table.keys.insert(String::from(path), key);
    key
}

#[cfg(not(test))]
fn lookup_derpl_key(path: &str) -> Option<u64> {
    DERPL_PATH_KEYS.lock().keys.get(path).copied()
}

fn bump_epochs(mask: u32) {
    #[cfg(not(test))]
    {
        crate::derpl_bridge::pc_invalidate(mask);
        if (mask & 1) != 0 {
            CLEAN_GEN.store(crate::derpl_bridge::pc_epoch(0), Ordering::Release);
        }
        if (mask & 2) != 0 {
            STAT_NEG_GEN.store(crate::derpl_bridge::pc_epoch(1), Ordering::Release);
        }
        if (mask & 4) != 0 {
            FS_META_GEN.store(crate::derpl_bridge::pc_epoch(2), Ordering::Release);
        }
    }
    #[cfg(test)]
    {
        if (mask & 1) != 0 {
            CLEAN_GEN.fetch_add(1, Ordering::Release);
        }
        if (mask & 2) != 0 {
            STAT_NEG_GEN.fetch_add(1, Ordering::Release);
        }
        if (mask & 4) != 0 {
            FS_META_GEN.fetch_add(1, Ordering::Release);
        }
    }
}

fn end_flushing_path(path: &str) {
    if FLUSHING_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    DIRTY_SHARDS[shard_index(path)].lock().end_flushing(path);
}

#[inline]
pub fn is_flushing_path(path: &str) -> bool {
    if FLUSHING_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    DIRTY_SHARDS[shard_index(path)]
        .lock()
        .flushing
        .contains_key(path)
}

#[inline]
pub fn has_dirty_files() -> bool {
    DIRTY_FILE_COUNT.load(Ordering::Acquire) != 0
}

#[inline]
pub fn dirty_stats() -> (usize, usize, usize) {
    (
        DIRTY_FILE_COUNT.load(Ordering::Acquire),
        DIRTY_TOTAL_BYTES.load(Ordering::Acquire),
        FLUSHING_COUNT.load(Ordering::Acquire),
    )
}

#[inline]
#[cfg(test)]
pub fn has_dirty_path(path: &str) -> bool {
    if !has_dirty_files() {
        return false;
    }
    DIRTY_SHARDS[shard_index(path)]
        .lock()
        .inner
        .files
        .contains_key(path)
}

#[inline]
pub fn has_pending_write(path: &str) -> bool {
    if DIRTY_FILE_COUNT.load(Ordering::Acquire) == 0 && FLUSHING_COUNT.load(Ordering::Acquire) == 0
    {
        return false;
    }
    let shard = DIRTY_SHARDS[shard_index(path)].lock();
    shard.inner.files.contains_key(path) || shard.flushing.contains_key(path)
}

// ============================================================================
// Layer 2: 64-Way Sharded Clean File Content Cache
// ============================================================================

struct CleanEntry {
    bytes: Arc<Vec<u8>>,
    tick: AtomicU64,
    all_gen: u64,
}

struct CleanShard {
    entries: BTreeMap<String, CleanEntry>,
    tick: AtomicU64,
}

impl CleanShard {
    const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            tick: AtomicU64::new(0),
        }
    }

    #[inline]
    fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }
}

static CLEAN_SHARDS: [AlignedRwLock<CleanShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(CleanShard::new()) }; NUM_SHARDS];
static CLEAN_TOTAL_BYTES: AtomicUsize = AtomicUsize::new(0);
static CLEAN_EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);
static CLEAN_GEN: AtomicU64 = AtomicU64::new(1);
static CLEAN_ALL_GEN: AtomicU64 = AtomicU64::new(1);

/// Generation counter bumped whenever any clean file entry is invalidated by a
/// filesystem mutation (write, truncate, unlink, rename, overwrite).
/// Read hits and insertions do NOT bump this counter.
#[inline]
pub fn clean_generation() -> u64 {
    CLEAN_GEN.load(Ordering::Acquire)
}

/// Release all cached clean file buffers back to the kernel heap (e.g. on Win64 process exit).
pub fn clear_clean_cache() {
    for shard in &CLEAN_SHARDS {
        let drained = {
            let mut guard = shard.write();
            core::mem::take(&mut guard.entries)
        };
        if !drained.is_empty() {
            let freed: usize = drained.values().map(|e| e.bytes.len()).sum();
            CLEAN_TOTAL_BYTES.fetch_sub(freed, Ordering::Relaxed);
        }
    }
    CLEAN_ALL_GEN.fetch_add(1, Ordering::AcqRel);
}

fn remove_clean_path(path: &str) {
    let mut shard = CLEAN_SHARDS[shard_index(path)].write();
    if let Some(old) = shard.entries.remove(path) {
        CLEAN_TOTAL_BYTES.fetch_sub(old.bytes.len(), Ordering::Relaxed);
    }
}

fn evict_clean_to_target(limit: usize, target: usize) {
    if CLEAN_TOTAL_BYTES.load(Ordering::Relaxed) <= limit {
        return;
    }
    let all_gen = CLEAN_ALL_GEN.load(Ordering::Acquire);
    let mut empty_streak = 0usize;
    while CLEAN_TOTAL_BYTES.load(Ordering::Relaxed) > target && empty_streak < NUM_SHARDS {
        let idx = CLEAN_EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let mut shard = CLEAN_SHARDS[idx].write();
        if shard.entries.is_empty() {
            empty_streak += 1;
            continue;
        }
        empty_streak = 0;
        // Prefer evicting any stale-generation entries first, else oldest tick.
        let victim = shard
            .entries
            .iter()
            .min_by_key(|(_, e)| (u8::from(e.all_gen == all_gen), e.tick.load(Ordering::Relaxed)))
            .map(|(k, _)| k.clone());
        if let Some(key) = victim {
            if let Some(old) = shard.entries.remove(&key) {
                CLEAN_TOTAL_BYTES.fetch_sub(old.bytes.len(), Ordering::Relaxed);
            }
        }
    }
}

/// Looks up an unmodified file's cached bytes without copying under lock.
/// Returns `Some((bytes, clean_gen))` only if the file has no dirty extents
/// and is not currently being flushed to disk.
pub fn try_get_clean(path: &str) -> Option<(Arc<Vec<u8>>, u64)> {
    if has_pending_write(path) {
        return None;
    }
    let clean_epoch = CLEAN_GEN.load(Ordering::Acquire);
    let all_gen = CLEAN_ALL_GEN.load(Ordering::Acquire);
    let idx = shard_index(path);
    let mut stale = false;
    let found = {
        let shard = CLEAN_SHARDS[idx].read();
        if let Some(entry) = shard.entries.get(path) {
            if entry.all_gen != all_gen {
                stale = true;
                None
            } else {
                entry.tick.store(shard.next_tick(), Ordering::Relaxed);
                Some(Arc::clone(&entry.bytes))
            }
        } else {
            None
        }
    };
    if stale {
        let mut shard = CLEAN_SHARDS[idx].write();
        if shard.entries.get(path).is_some_and(|e| e.all_gen != all_gen) {
            if let Some(old) = shard.entries.remove(path) {
                CLEAN_TOTAL_BYTES.fetch_sub(old.bytes.len(), Ordering::Relaxed);
            }
        }
        return None;
    }
    let bytes = found?;
    // Re-check dirty/flushing state after acquiring the Arc to close the concurrent-write window.
    if has_pending_write(path) || CLEAN_GEN.load(Ordering::Acquire) != clean_epoch {
        return None;
    }
    Some((bytes, clean_epoch))
}

/// Inserts clean file contents into the cache if no mutation occurred since
/// `expected_clean_gen` was captured before reading from ext4.
pub fn put_clean_if_gen(path: &str, bytes: Arc<Vec<u8>>, expected_clean_gen: u64) {
    let len = bytes.len();
    if len > CLEAN_FILE_MAX_BYTES {
        return;
    }
    if CLEAN_GEN.load(Ordering::Acquire) != expected_clean_gen || has_pending_write(path) {
        return;
    }
    let all_gen = CLEAN_ALL_GEN.load(Ordering::Acquire);
    {
        let mut shard = CLEAN_SHARDS[shard_index(path)].write();
        if CLEAN_GEN.load(Ordering::Acquire) != expected_clean_gen || has_pending_write(path) {
            return;
        }
        let tick = shard.next_tick();
        if let Some(old) = shard.entries.insert(
            String::from(path),
            CleanEntry {
                bytes,
                tick: AtomicU64::new(tick),
                all_gen,
            },
        ) {
            CLEAN_TOTAL_BYTES.fetch_sub(old.bytes.len(), Ordering::Relaxed);
        }
        CLEAN_TOTAL_BYTES.fetch_add(len, Ordering::Relaxed);
    }
    evict_clean_to_target(CLEAN_CACHE_LIMIT, CLEAN_CACHE_TARGET);
}

// ============================================================================
// Layer 3: 64-Way Sharded Stat (Metadata + Negative) & Directory Listing Cache
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachedFileKind {
    Regular,
    Directory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedStat {
    pub kind: CachedFileKind,
    pub size: u64,
    /// Ext4 inode number (`0` if unknown / not yet fetched via metadata).
    pub inode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatLookup {
    /// Positive hit: resolved exact-case ext4 path and on-disk metadata.
    Present { resolved: Arc<str>, stat: CachedStat },
    /// Authoritative negative hit: path does not exist (even case-insensitively).
    NotFound,
}

/// Allocation-free metadata lookup result for `GetFileAttributes*` / `PathFileExists*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatMetaLookup {
    Present(CachedStat),
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedDirEntry {
    /// Creation, last access and last write in WIN32_FIND_DATA order.
    pub times: [u64; 3],
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Ext4 inode number (`0` if unknown).
    pub inode: u32,
}

enum StatValue {
    /// Exact-case match: the resolved path equals the map key (`Arc<str>`).
    Exact(CachedStat),
    /// Mixed-case alias pointing to a differently cased resolved ext4 path.
    Alias { resolved: Arc<str>, stat: CachedStat },
    /// Authoritative negative cache entry.
    NotFound,
}

struct StatEntry {
    value: StatValue,
    tick: AtomicU64,
    all_gen: u64,
    neg_gen: u64,
    /// True for `NotFound` entries and mixed-case aliases (`query != resolved`).
    volatile_on_create: bool,
}

struct StatShard {
    entries: BTreeMap<Arc<str>, StatEntry>,
    tick: AtomicU64,
}

impl StatShard {
    const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            tick: AtomicU64::new(0),
        }
    }

    #[inline]
    fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    fn insert_bounded(&mut self, key: Arc<str>, entry: StatEntry) {
        if !self.entries.contains_key(&key) && self.entries.len() >= STAT_PER_SHARD_LIMIT {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.tick.load(Ordering::Relaxed))
                .map(|(k, _)| Arc::clone(k))
            {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(key, entry);
    }
}

struct DirEntrySet {
    entries: Arc<Vec<CachedDirEntry>>,
    tick: AtomicU64,
    all_gen: u64,
}

struct DirShard {
    entries: BTreeMap<String, DirEntrySet>,
    tick: AtomicU64,
}

impl DirShard {
    const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            tick: AtomicU64::new(0),
        }
    }

    #[inline]
    fn next_tick(&self) -> u64 {
        self.tick.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    fn insert_bounded(&mut self, key: String, entry: DirEntrySet) {
        if !self.entries.contains_key(&key) && self.entries.len() >= DIR_PER_SHARD_LIMIT {
            if let Some(victim) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.tick.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&victim);
            }
        }
        self.entries.insert(key, entry);
    }
}

static STAT_SHARDS: [AlignedRwLock<StatShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(StatShard::new()) }; NUM_SHARDS];
static DIR_SHARDS: [AlignedRwLock<DirShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(DirShard::new()) }; NUM_SHARDS];

/// Monotonic generation bumped on any filesystem namespace/metadata mutation
/// (used to reject cold ext4 lookups that raced with a concurrent mutation).
static FS_META_GEN: AtomicU64 = AtomicU64::new(1);
/// Generation invalidated on create/mkdir/unlink/rmdir/rename for negative & alias stats.
static STAT_NEG_GEN: AtomicU64 = AtomicU64::new(1);
/// Generation invalidated on directory rename to drop all moved subtree stats in O(1).
static STAT_ALL_GEN: AtomicU64 = AtomicU64::new(1);
/// Generation invalidated on directory rename to drop all moved subtree dir listings in O(1).
static DIR_ALL_GEN: AtomicU64 = AtomicU64::new(1);

#[inline]
pub fn fs_meta_generation() -> u64 {
    FS_META_GEN.load(Ordering::Acquire)
}

fn remove_stat_path(path: &str) {
    STAT_SHARDS[shard_index(path)].write().entries.remove(path);
}

fn remove_dir_path(path: &str) {
    DIR_SHARDS[shard_index(path)].write().entries.remove(path);
}

/// Looks up a cached directory listing for a resolved normalized directory path.
pub fn get_dir(dir: &str) -> Option<Arc<Vec<CachedDirEntry>>> {
    let all_gen = DIR_ALL_GEN.load(Ordering::Acquire);
    let idx = shard_index(dir);
    let mut stale = false;
    let found = {
        let shard = DIR_SHARDS[idx].read();
        if let Some(entry) = shard.entries.get(dir) {
            if entry.all_gen != all_gen {
                stale = true;
                None
            } else {
                entry.tick.store(shard.next_tick(), Ordering::Relaxed);
                Some(Arc::clone(&entry.entries))
            }
        } else {
            None
        }
    };
    if stale {
        let mut shard = DIR_SHARDS[idx].write();
        if shard.entries.get(dir).is_some_and(|e| e.all_gen != all_gen) {
            shard.entries.remove(dir);
        }
        return None;
    }
    found
}

/// Caches a complete directory listing AND populates child entries in the stat
/// cache in one shot (skipping `.` and `..`), provided no filesystem mutation
/// raced since `expected_meta_gen`.
pub fn put_dir_and_child_stats(
    dir: &str,
    entries: Arc<Vec<CachedDirEntry>>,
    expected_meta_gen: u64,
) {
    if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
        return;
    }
    let dir_all_gen = DIR_ALL_GEN.load(Ordering::Acquire);
    let stat_all_gen = STAT_ALL_GEN.load(Ordering::Acquire);
    let stat_neg_gen = STAT_NEG_GEN.load(Ordering::Acquire);
    {
        let mut shard = DIR_SHARDS[shard_index(dir)].write();
        if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
            return;
        }
        let tick = shard.next_tick();
        shard.insert_bounded(
            String::from(dir),
            DirEntrySet {
                entries: Arc::clone(&entries),
                tick: AtomicU64::new(tick),
                all_gen: dir_all_gen,
            },
        );
    }
    // Populate child stat entries so immediate GetFileAttributes / CreateFile
    // calls on directory children hit RAM without ext4 IPC.
    for item in entries.iter() {
        if item.name == "." || item.name == ".." {
            continue;
        }
        if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
            return;
        }
        let full = join_child_path_arc(dir, &item.name);
        let stat = CachedStat {
            kind: if item.is_dir {
                CachedFileKind::Directory
            } else {
                CachedFileKind::Regular
            },
            size: item.size,
            inode: item.inode,
        };
        let mut shard = STAT_SHARDS[shard_index(&full)].write();
        if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
            return;
        }
        let tick = shard.next_tick();
        shard.insert_bounded(
            full,
            StatEntry {
                value: StatValue::Exact(stat),
                tick: AtomicU64::new(tick),
                all_gen: stat_all_gen,
                neg_gen: stat_neg_gen,
                volatile_on_create: false,
            },
        );
    }
}

/// Looks up metadata (positive or authoritative negative) for a normalized path.
/// Checks the stat shard first, then falls back to the parent directory's cached
/// listing so missing probes (e.g. `.gitignore`, `.ignore`, `.rgignore`) and
/// case-insensitive lookups in cached directories require zero ext4 IPC.
pub fn lookup_stat(path: &str) -> Option<StatLookup> {
    let all_gen = STAT_ALL_GEN.load(Ordering::Acquire);
    let neg_gen = STAT_NEG_GEN.load(Ordering::Acquire);
    let idx = shard_index(path);
    let mut stale = false;
    {
        let shard = STAT_SHARDS[idx].read();
        if let Some((key_arc, entry)) = shard.entries.get_key_value(path) {
            let valid = entry.all_gen == all_gen && (!entry.volatile_on_create || entry.neg_gen == neg_gen);
            if valid {
                entry.tick.store(shard.next_tick(), Ordering::Relaxed);
                return Some(match &entry.value {
                    StatValue::Exact(stat) => StatLookup::Present {
                        resolved: Arc::clone(key_arc),
                        stat: *stat,
                    },
                    StatValue::Alias { resolved, stat } => StatLookup::Present {
                        resolved: Arc::clone(resolved),
                        stat: *stat,
                    },
                    StatValue::NotFound => StatLookup::NotFound,
                });
            } else {
                stale = true;
            }
        }
    }
    if stale {
        let mut shard = STAT_SHARDS[idx].write();
        let still_stale = shard.entries.get(path).is_some_and(|e| {
            e.all_gen != all_gen || (e.volatile_on_create && e.neg_gen != neg_gen)
        });
        if still_stale {
            shard.entries.remove(path);
        }
    }

    // Fallback: if the exact parent directory is cached in `DIR_SHARDS`, we have
    // the authoritative list of every child inside it.
    if path != "/" {
        if let Some((parent_raw, leaf)) = path.rsplit_once('/') {
            if !leaf.is_empty() && leaf != "." && leaf != ".." {
                let parent = if parent_raw.is_empty() { "/" } else { parent_raw };
                if let Some(dir_entries) = get_dir(parent) {
                    let matched = dir_entries
                        .iter()
                        .find(|e| e.name == leaf)
                        .or_else(|| dir_entries.iter().find(|e| e.name.eq_ignore_ascii_case(leaf)));
                    return Some(match matched {
                        Some(item) => StatLookup::Present {
                            resolved: join_child_path_arc(parent, &item.name),
                            stat: CachedStat {
                                kind: if item.is_dir {
                                    CachedFileKind::Directory
                                } else {
                                    CachedFileKind::Regular
                                },
                                size: item.size,
                                inode: item.inode,
                            },
                        },
                        None => StatLookup::NotFound,
                    });
                }
            }
        }
    }

    None
}

fn lookup_stat_meta_inner(path: &str, apply_effective: bool) -> Option<StatMetaLookup> {
    let all_gen = STAT_ALL_GEN.load(Ordering::Acquire);
    let neg_gen = STAT_NEG_GEN.load(Ordering::Acquire);
    let dirty_active = apply_effective && has_dirty_files();
    let idx = shard_index(path);
    let mut stale = false;
    let hit = {
        let shard = STAT_SHARDS[idx].read();
        if let Some(entry) = shard.entries.get(path) {
            let valid = entry.all_gen == all_gen && (!entry.volatile_on_create || entry.neg_gen == neg_gen);
            if valid {
                entry.tick.store(shard.next_tick(), Ordering::Relaxed);
                Some(match &entry.value {
                    StatValue::Exact(stat) => (Some((*stat, None)), false),
                    StatValue::Alias { resolved, stat } => {
                        let alias = if dirty_active && stat.kind != CachedFileKind::Directory {
                            Some(Arc::clone(resolved))
                        } else {
                            None
                        };
                        (Some((*stat, alias)), false)
                    }
                    StatValue::NotFound => (None, true),
                })
            } else {
                stale = true;
                None
            }
        } else {
            None
        }
    };
    if stale {
        let mut shard = STAT_SHARDS[idx].write();
        let still_stale = shard.entries.get(path).is_some_and(|e| {
            e.all_gen != all_gen || (e.volatile_on_create && e.neg_gen != neg_gen)
        });
        if still_stale {
            shard.entries.remove(path);
        }
    }
    if let Some((present, is_not_found)) = hit {
        if is_not_found {
            return Some(StatMetaLookup::NotFound);
        }
        if let Some((mut stat, alias)) = present {
            if dirty_active && stat.kind != CachedFileKind::Directory {
                let target = alias.as_deref().unwrap_or(path);
                stat.size = effective_size(target, stat.size);
            }
            return Some(StatMetaLookup::Present(stat));
        }
    }

    if path != "/" {
        if let Some((parent_raw, leaf)) = path.rsplit_once('/') {
            if !leaf.is_empty() && leaf != "." && leaf != ".." {
                let parent = if parent_raw.is_empty() { "/" } else { parent_raw };
                if let Some(dir_entries) = get_dir(parent) {
                    let matched = dir_entries
                        .iter()
                        .find(|e| e.name == leaf)
                        .or_else(|| dir_entries.iter().find(|e| e.name.eq_ignore_ascii_case(leaf)));
                    return Some(match matched {
                        Some(item) => {
                            let size = if !dirty_active || item.is_dir {
                                item.size
                            } else {
                                effective_size_child(parent, &item.name, item.size)
                            };
                            StatMetaLookup::Present(CachedStat {
                                kind: if item.is_dir {
                                    CachedFileKind::Directory
                                } else {
                                    CachedFileKind::Regular
                                },
                                size,
                                inode: item.inode,
                            })
                        }
                        None => StatMetaLookup::NotFound,
                    });
                }
            }
        }
    }

    None
}

/// Zero-allocation metadata-only stat lookup (for `GetFileAttributes*`).
#[inline]
pub fn lookup_stat_meta(path: &str) -> Option<StatMetaLookup> {
    lookup_stat_meta_inner(path, false)
}

/// Zero-allocation metadata stat lookup with dirty write-back effective size
/// applied (for `GetFileAttributesEx*` / `PathFileExists*` / `file_metadata`).
#[inline]
pub fn lookup_stat_meta_effective(path: &str) -> Option<StatMetaLookup> {
    lookup_stat_meta_inner(path, true)
}

/// Inserts a positive stat result for `resolved` (and optional case-alias `query`),
/// guarded by `expected_meta_gen`.
pub fn put_stat_present(
    query: &str,
    resolved: &str,
    stat: CachedStat,
    expected_meta_gen: u64,
) {
    if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
        return;
    }
    let all_gen = STAT_ALL_GEN.load(Ordering::Acquire);
    let neg_gen = STAT_NEG_GEN.load(Ordering::Acquire);
    let resolved_arc = Arc::<str>::from(resolved);
    {
        let mut shard = STAT_SHARDS[shard_index(resolved)].write();
        if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
            return;
        }
        let tick = shard.next_tick();
        shard.insert_bounded(
            Arc::clone(&resolved_arc),
            StatEntry {
                value: StatValue::Exact(stat),
                tick: AtomicU64::new(tick),
                all_gen,
                neg_gen,
                volatile_on_create: false,
            },
        );
    }
    if query != resolved {
        let mut shard = STAT_SHARDS[shard_index(query)].write();
        if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
            return;
        }
        let tick = shard.next_tick();
        shard.insert_bounded(
            Arc::<str>::from(query),
            StatEntry {
                value: StatValue::Alias {
                    resolved: resolved_arc,
                    stat,
                },
                tick: AtomicU64::new(tick),
                all_gen,
                neg_gen,
                volatile_on_create: true,
            },
        );
    }
}

/// Inserts an authoritative negative stat entry for `query`, guarded by `expected_meta_gen`.
pub fn put_stat_not_found(query: &str, expected_meta_gen: u64) {
    if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
        return;
    }
    let all_gen = STAT_ALL_GEN.load(Ordering::Acquire);
    let neg_gen = STAT_NEG_GEN.load(Ordering::Acquire);
    let mut shard = STAT_SHARDS[shard_index(query)].write();
    if FS_META_GEN.load(Ordering::Acquire) != expected_meta_gen {
        return;
    }
    let tick = shard.next_tick();
    shard.insert_bounded(
        Arc::<str>::from(query),
        StatEntry {
            value: StatValue::NotFound,
            tick: AtomicU64::new(tick),
            all_gen,
            neg_gen,
            volatile_on_create: true,
        },
    );
}

// ============================================================================
// Unified Public API (Coherent across Dirty, Clean, Stat, and Dir Caches)
// ============================================================================

#[cfg(test)]
pub fn stage_write(path: &str, offset: u64, data: &[u8], base_size: u64) -> bool {
    try_stage_write(path, offset, data, base_size).unwrap_or(true)
}

pub fn try_stage_write(path: &str, offset: u64, data: &[u8], base_size: u64) -> Option<bool> {
    // Reject u64::MAX offset+len overflow atomically before mutating cache state.
    offset.checked_add(data.len() as u64)?;
    #[cfg(not(test))]
    let derpl_pressure = {
        let key = intern_derpl_key(path);
        let rc = crate::derpl_bridge::pc_write(key, offset, data.len(), base_size);
        if rc == crate::derpl_bridge::PC_INVALID {
            return None;
        }
        rc == crate::derpl_bridge::PC_FULL
    };
    #[cfg(test)]
    let derpl_pressure = false;
    let over_limit = {
        let mut shard = DIRTY_SHARDS[shard_index(path)].lock();
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        let res = shard.inner.try_stage_write(path, offset, data, base_size)?;
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
        res || derpl_pressure || DIRTY_TOTAL_BYTES.load(Ordering::Relaxed) >= PAGE_CACHE_DIRTY_LIMIT
    };
    bump_epochs(7);
    // Keep any clean base in CLEAN_SHARDS for coherent dirty-overlay reads and
    // in-RAM patching on flush; `try_get_clean` refuses paths present in
    // `DIRTY_SHARDS`, so clean readers can never see stale data.
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
    Some(over_limit)
}

/// Serves a coherent read of a dirty file entirely from RAM when its clean
/// on-disk base is present in `CLEAN_SHARDS` and no flush is in flight.
pub fn try_read_dirty_from_clean_base(path: &str, offset: u64, dst: &mut [u8]) -> Option<usize> {
    if is_flushing_path(path) {
        return None;
    }
    let all_gen = CLEAN_ALL_GEN.load(Ordering::Acquire);
    let base = {
        let shard = CLEAN_SHARDS[shard_index(path)].read();
        let entry = shard.entries.get(path)?;
        if entry.all_gen != all_gen {
            return None;
        }
        entry.tick.store(shard.next_tick(), Ordering::Relaxed);
        Arc::clone(&entry.bytes)
    };
    let dirty_shard = DIRTY_SHARDS[shard_index(path)].lock();
    if dirty_shard.flushing.contains_key(path) {
        return None;
    }
    let meta = dirty_shard.inner.read_meta(path);
    let disk_size = base.len() as u64;
    let effective_size = meta.logical_size.unwrap_or(disk_size);
    if offset >= effective_size {
        return Some(0);
    }
    let want = (effective_size - offset).min(dst.len() as u64) as usize;
    let disk_valid_end = meta.disk_valid_limit.map_or(disk_size, |l| l.min(disk_size));
    let copy_len = if offset < disk_valid_end {
        ((disk_valid_end - offset) as usize).min(want)
    } else {
        0
    };
    if copy_len > 0 {
        let s = offset as usize;
        dst[..copy_len].copy_from_slice(&base[s..s + copy_len]);
    }
    if copy_len < want {
        dst[copy_len..want].fill(0);
    }
    dirty_shard.inner.overlay_read(path, offset, &mut dst[..want]);
    Some(want)
}

/// Commits a flushed `FlushPlan` into the clean cache if the file's clean base
/// was already cached or the plan covers `0..final_disk_size` contiguously,
/// avoiding redundant NVMe re-reads after `FlushFileBuffers`.
pub fn on_file_flushed_with_plan(
    path: &str,
    mut plan: FlushPlan,
    final_disk_size: u64,
    inode: u32,
) {
    let existing = {
        let mut shard = CLEAN_SHARDS[shard_index(path)].write();
        shard.entries.remove(path).map(|old| {
            CLEAN_TOTAL_BYTES.fetch_sub(old.bytes.len(), Ordering::Relaxed);
            old
        })
    };
    let raced = plan.start_clean_gen != 0
        && CLEAN_GEN.load(Ordering::Acquire) != plan.start_clean_gen;
    bump_epochs(7);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
    end_flushing_path(path);

    if raced || has_pending_write(path) || final_disk_size > CLEAN_FILE_MAX_BYTES as u64 {
        return;
    }
    let target_len = final_disk_size as usize;
    let mut updated: Option<Vec<u8>> = if plan.runs.len() == 1
        && plan.runs[0].0 == 0
        && plan.runs[0].1.len() == target_len
    {
        Some(plan.runs.remove(0).1)
    } else if let Some(old) = existing
        && old.all_gen == CLEAN_ALL_GEN.load(Ordering::Acquire)
    {
        let mut buf = match Arc::try_unwrap(old.bytes) {
            Ok(v) => v,
            Err(arc) => {
                let mut copy = Vec::new();
                if copy.try_reserve_exact(arc.len().max(target_len)).is_err() {
                    return;
                }
                copy.extend_from_slice(&arc);
                copy
            }
        };
        if let Some(trunc) = plan.pre_truncate {
            let t = (trunc as usize).min(target_len);
            if buf.len() > t {
                buf.truncate(t);
            }
        }
        if buf.len() < target_len {
            if buf.try_reserve_exact(target_len - buf.len()).is_err() {
                return;
            }
            buf.resize(target_len, 0);
        } else if buf.len() > target_len {
            buf.truncate(target_len);
        }
        for (off, slice) in &plan.runs {
            let start = *off as usize;
            let end = start.saturating_add(slice.len());
            if end <= buf.len() {
                buf[start..end].copy_from_slice(slice);
            }
        }
        Some(buf)
    } else {
        None
    };

    if let Some(buf) = updated.take() {
        let clean_gen = clean_generation();
        let meta_gen = fs_meta_generation();
        put_clean_if_gen(path, Arc::new(buf), clean_gen);
        put_stat_present(
            path,
            path,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: final_disk_size,
                inode,
            },
            meta_gen,
        );
    }
}

pub fn try_read_exact(path: &str, offset: u64, dst: &mut [u8]) -> bool {
    if !has_dirty_files() {
        return false;
    }
    DIRTY_SHARDS[shard_index(path)]
        .lock()
        .inner
        .try_read_exact(path, offset, dst)
}

pub fn read_meta(path: &str) -> ReadMeta {
    if !has_dirty_files() {
        return ReadMeta {
            logical_size: None,
            disk_valid_limit: None,
        };
    }
    DIRTY_SHARDS[shard_index(path)].lock().inner.read_meta(path)
}

pub fn overlay_read(path: &str, offset: u64, dst: &mut [u8]) {
    if !has_dirty_files() {
        return;
    }
    DIRTY_SHARDS[shard_index(path)]
        .lock()
        .inner
        .overlay_read(path, offset, dst);
}

pub fn truncate(path: &str, new_size: u64) {
    #[cfg(not(test))]
    {
        let key = intern_derpl_key(path);
        let _ = crate::derpl_bridge::pc_truncate(key, new_size);
    }
    {
        let mut shard = DIRTY_SHARDS[shard_index(path)].lock();
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        shard.inner.truncate(path, new_size);
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
    }
    bump_epochs(7);
    remove_clean_path(path);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
}

pub fn effective_size(path: &str, fallback: u64) -> u64 {
    if !has_dirty_files() {
        return fallback;
    }
    DIRTY_SHARDS[shard_index(path)]
        .lock()
        .inner
        .effective_size(path, fallback)
}

/// Allocation-free `effective_size` for a directory child `(dir, name)`.
pub fn effective_size_child(dir: &str, name: &str, fallback: u64) -> u64 {
    if !has_dirty_files() {
        return fallback;
    }
    with_child_path(dir, name, |full| effective_size(full, fallback))
}

/// Invalidates dirty, clean, stat, and parent directory state for an unlinked or
/// directly overwritten file.
pub fn discard(path: &str) {
    #[cfg(not(test))]
    if let Some(key) = lookup_derpl_key(path) {
        let _ = crate::derpl_bridge::pc_discard(key);
    }
    if has_dirty_files() {
        let mut shard = DIRTY_SHARDS[shard_index(path)].lock();
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        shard.inner.discard(path);
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
    }
    bump_epochs(7);
    remove_clean_path(path);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
}

/// Invalidates cached metadata and parent directory listing when a file is created.
pub fn on_file_created(path: &str) {
    bump_epochs(7);
    remove_clean_path(path);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
}

/// Invalidates cached metadata and parent directory listing after a dirty flush
/// commits (or aborts) new file bytes/size to ext4, releasing its in-flight flush guard.
pub fn on_file_flushed(path: &str) {
    bump_epochs(7);
    remove_clean_path(path);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
    end_flushing_path(path);
}

/// Invalidates negative stats and parent directory listing after creating a directory.
pub fn on_dir_created(path: &str) {
    bump_epochs(6);
    remove_stat_path(path);
    remove_dir_path(parent_dir(path));
}

/// Invalidates stats and directory listings after removing a directory.
pub fn on_rmdir(path: &str) {
    bump_epochs(6);
    remove_stat_path(path);
    remove_dir_path(path);
    remove_dir_path(parent_dir(path));
}

/// Updates dirty write-back cache and invalidates clean/stat/dir caches on rename.
/// If `is_dir` is true (or unknown), bumps global subtree generations in O(1) so
/// no descendant path under the renamed directory can serve stale cache entries.
pub fn rename_entry(src: &str, dst: &str, is_dir: bool) {
    if src != dst && has_dirty_files() {
        let s_idx = shard_index(src);
        let d_idx = shard_index(dst);
        if s_idx == d_idx {
            let mut shard = DIRTY_SHARDS[s_idx].lock();
            let bf = shard.inner.files.len();
            let bb = shard.inner.total_dirty_bytes;
            shard.inner.rename(src, dst);
            apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
            apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
        } else {
            let (first_idx, second_idx) = if s_idx < d_idx {
                (s_idx, d_idx)
            } else {
                (d_idx, s_idx)
            };
            let mut first = DIRTY_SHARDS[first_idx].lock();
            let mut second = DIRTY_SHARDS[second_idx].lock();
            let (src_shard, dst_shard) = if s_idx < d_idx {
                (&mut *first, &mut *second)
            } else {
                (&mut *second, &mut *first)
            };
            let s_bf = src_shard.inner.files.len();
            let s_bb = src_shard.inner.total_dirty_bytes;
            let d_bf = dst_shard.inner.files.len();
            let d_bb = dst_shard.inner.total_dirty_bytes;
            if let Some(old_dst) = dst_shard.inner.files.remove(dst) {
                dst_shard.inner.total_dirty_bytes = dst_shard
                    .inner
                    .total_dirty_bytes
                    .saturating_sub(old_dst.dirty_bytes);
            }
            if let Some(mut entry) = src_shard.inner.files.remove(src) {
                src_shard.inner.total_dirty_bytes = src_shard
                    .inner
                    .total_dirty_bytes
                    .saturating_sub(entry.dirty_bytes);
                entry.lru_tick = dst_shard.inner.next_tick();
                dst_shard.inner.total_dirty_bytes = dst_shard
                    .inner
                    .total_dirty_bytes
                    .saturating_add(entry.dirty_bytes);
                dst_shard.inner.files.insert(String::from(dst), entry);
            }
            apply_count_delta(
                &DIRTY_FILE_COUNT,
                s_bf + d_bf,
                src_shard.inner.files.len() + dst_shard.inner.files.len(),
            );
            apply_count_delta(
                &DIRTY_TOTAL_BYTES,
                s_bb + d_bb,
                src_shard.inner.total_dirty_bytes + dst_shard.inner.total_dirty_bytes,
            );
        }
        // When renaming a directory, relocate all dirty child files under `src/`
        // across every dirty shard so they are never orphaned under the old prefix.
        if is_dir {
            let src_trim = src.trim_end_matches('/');
            let dst_trim = dst.trim_end_matches('/');
            let mut prefix = String::with_capacity(src_trim.len() + 1);
            prefix.push_str(src_trim);
            prefix.push('/');
            let mut moved = Vec::new();
            for shard_lock in &DIRTY_SHARDS {
                let mut shard = shard_lock.lock();
                let bf = shard.inner.files.len();
                let bb = shard.inner.total_dirty_bytes;
                let keys: Vec<String> = shard
                    .inner
                    .files
                    .keys()
                    .filter(|k| k.starts_with(&prefix))
                    .cloned()
                    .collect();
                for key in keys {
                    if let Some(entry) = shard.inner.files.remove(&key) {
                        shard.inner.total_dirty_bytes = shard
                            .inner
                            .total_dirty_bytes
                            .saturating_sub(entry.dirty_bytes);
                        let suffix = &key[src_trim.len()..];
                        let mut new_key = String::with_capacity(dst_trim.len() + suffix.len());
                        new_key.push_str(dst_trim);
                        new_key.push_str(suffix);
                        moved.push((new_key, entry));
                    }
                }
                apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
                apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
            }
            for (new_key, mut entry) in moved {
                let idx = shard_index(&new_key);
                let mut shard = DIRTY_SHARDS[idx].lock();
                let bf = shard.inner.files.len();
                let bb = shard.inner.total_dirty_bytes;
                if let Some(old) = shard.inner.files.remove(&new_key) {
                    shard.inner.total_dirty_bytes = shard
                        .inner
                        .total_dirty_bytes
                        .saturating_sub(old.dirty_bytes);
                }
                entry.lru_tick = shard.inner.next_tick();
                shard.inner.total_dirty_bytes = shard
                    .inner
                    .total_dirty_bytes
                    .saturating_add(entry.dirty_bytes);
                shard.inner.files.insert(new_key, entry);
                apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
                apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
            }
        }
    }
    #[cfg(not(test))]
    if src != dst && !is_dir {
        if let Some(src_key) = lookup_derpl_key(src) {
            let dst_key = intern_derpl_key(dst);
            let _ = crate::derpl_bridge::pc_rename(src_key, dst_key);
        } else if let Some(dst_key) = lookup_derpl_key(dst) {
            let _ = crate::derpl_bridge::pc_discard(dst_key);
        }
    }
    bump_epochs(7);
    if is_dir {
        CLEAN_ALL_GEN.fetch_add(1, Ordering::Release);
        STAT_ALL_GEN.fetch_add(1, Ordering::Release);
        DIR_ALL_GEN.fetch_add(1, Ordering::Release);
    } else {
        remove_clean_path(src);
        remove_clean_path(dst);
        remove_stat_path(src);
        remove_stat_path(dst);
        remove_dir_path(parent_dir(src));
        remove_dir_path(parent_dir(dst));
    }
}

pub fn take_flush(path: &str) -> Option<FlushPlan> {
    if !has_dirty_files() {
        return None;
    }
    let mut plan = {
        let mut shard = DIRTY_SHARDS[shard_index(path)].lock();
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        let plan = shard.inner.take_flush(path);
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
        if plan.is_some() {
            shard.begin_flushing(path);
        }
        plan
    };
    if let Some(ref mut p) = plan {
        p.start_clean_gen = CLEAN_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    }
    plan
}

pub fn take_lru_victims() -> Vec<(String, FlushPlan)> {
    if !has_dirty_files() || DIRTY_TOTAL_BYTES.load(Ordering::Acquire) <= PAGE_CACHE_DIRTY_TARGET {
        return Vec::new();
    }
    let mut victims = Vec::new();
    let mut empty_streak = 0usize;
    while DIRTY_TOTAL_BYTES.load(Ordering::Acquire) > PAGE_CACHE_DIRTY_TARGET
        && empty_streak < NUM_SHARDS
    {
        let idx = DIRTY_EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let mut shard = DIRTY_SHARDS[idx].lock();
        if shard.inner.files.is_empty() {
            empty_streak += 1;
            continue;
        }
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        if let Some((path, plan)) = shard.inner.take_oldest_dirty() {
            empty_streak = 0;
            apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
            apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
            shard.begin_flushing(&path);
            victims.push((path, plan));
        } else {
            empty_streak += 1;
        }
    }
    if !victims.is_empty() {
        let flush_gen = CLEAN_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        for (_, plan) in &mut victims {
            plan.start_clean_gen = flush_gen;
        }
    }
    victims
}

pub fn take_all_dirty() -> Vec<(String, FlushPlan)> {
    if !has_dirty_files() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for shard_mutex in &DIRTY_SHARDS {
        let mut shard = shard_mutex.lock();
        if shard.inner.files.is_empty() {
            continue;
        }
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        let drained = shard.inner.take_all_dirty();
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
        for (path, _) in &drained {
            shard.begin_flushing(path);
        }
        entries.extend(drained);
    }
    if !entries.is_empty() {
        let flush_gen = CLEAN_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        for (_, plan) in &mut entries {
            plan.start_clean_gen = flush_gen;
        }
    }
    entries
}

/// Restores a failed `FlushPlan` back into `DIRTY_SHARDS` without overwriting
/// any newer concurrent writes staged while the failed flush was in flight.
pub fn restore_failed_flush(path: &str, plan: FlushPlan) {
    {
        let mut shard = DIRTY_SHARDS[shard_index(path)].lock();
        let bf = shard.inner.files.len();
        let bb = shard.inner.total_dirty_bytes;
        let tick = shard.inner.next_tick();
        if let Some(newer) = shard.inner.files.remove(path) {
            shard.inner.total_dirty_bytes = shard
                .inner
                .total_dirty_bytes
                .saturating_sub(newer.dirty_bytes);
            let mut restored = CachedFile {
                dirty_extents: BTreeMap::new(),
                dirty_bytes: 0,
                logical_size: plan.final_size,
                pending_truncate: plan.pre_truncate,
                lru_tick: tick,
            };
            for (off, data) in plan.runs {
                let _ = restored.try_stage_write(off, &data);
            }
            if let Some(trunc) = newer.pending_truncate {
                let _ = restored.truncate(trunc);
            }
            for (off, data) in newer.dirty_extents {
                let _ = restored.try_stage_write(off, &data);
            }
            if let Some(sz) = newer.logical_size {
                restored.logical_size = Some(restored.logical_size.map_or(sz, |cur| cur.max(sz)));
            }
            shard.inner.total_dirty_bytes = shard
                .inner
                .total_dirty_bytes
                .saturating_add(restored.dirty_bytes);
            shard.inner.files.insert(String::from(path), restored);
        } else {
            let mut restored = CachedFile {
                dirty_extents: BTreeMap::new(),
                dirty_bytes: 0,
                logical_size: plan.final_size,
                pending_truncate: plan.pre_truncate,
                lru_tick: tick,
            };
            for (off, data) in plan.runs {
                let _ = restored.try_stage_write(off, &data);
            }
            shard.inner.total_dirty_bytes = shard
                .inner
                .total_dirty_bytes
                .saturating_add(restored.dirty_bytes);
            shard.inner.files.insert(String::from(path), restored);
        }
        apply_count_delta(&DIRTY_FILE_COUNT, bf, shard.inner.files.len());
        apply_count_delta(&DIRTY_TOTAL_BYTES, bb, shard.inner.total_dirty_bytes);
        shard.end_flushing(path);
    }
    bump_epochs(7);
}

/// Executes a `FlushPlan` under DerpL's linear `FlushTicket`, committing on
/// `Some((final_disk_size, inode))` or rolling back both DerpL's ticket and
/// Rust's dirty extents on `None`.
pub fn execute_flush(
    path: &str,
    plan: FlushPlan,
    mut apply: impl FnMut(&FlushPlan) -> Option<(u64, u32)>,
) -> bool {
    let mut result: Option<(u64, u32)> = None;
    #[cfg(not(test))]
    let ran_via_derpl = if let Some(key) = lookup_derpl_key(path) {
        let mut invoked = false;
        let mut cb = || {
            invoked = true;
            result = apply(&plan);
            result.is_some()
        };
        let rc = crate::derpl_bridge::pc_flush(key, &mut cb);
        invoked || rc == crate::derpl_bridge::PC_OK || rc == crate::derpl_bridge::PC_IO
    } else {
        false
    };
    #[cfg(test)]
    let ran_via_derpl = false;

    if !ran_via_derpl {
        result = apply(&plan);
    }

    if let Some((final_disk_size, inode)) = result {
        on_file_flushed_with_plan(path, plan, final_disk_size, inode);
        true
    } else {
        restore_failed_flush(path, plan);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn coalesces_adjacent_and_overlapping_writes() {
        let mut cache = PageCacheInner::default();
        assert!(!cache.stage_write("/db/a", 0, b"hello ", 0));
        assert!(!cache.stage_write("/db/a", 6, b"world", 6));
        assert!(!cache.stage_write("/db/a", 3, b"LO_W", 11));
        assert_eq!(cache.effective_size("/db/a", 0), 11);
        let mut out = [0u8; 11];
        assert!(cache.try_read_exact("/db/a", 0, &mut out));
        assert_eq!(&out, b"helLO_World");
        let plan = cache.take_flush("/db/a").expect("dirty plan");
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].0, 0);
        assert_eq!(plan.runs[0].1, b"helLO_World");
        assert_eq!(cache.total_dirty_bytes, 0);
    }

    #[test]
    fn overlay_merges_sparse_dirty_extents_over_disk() {
        let mut cache = PageCacheInner::default();
        cache.stage_write("/db/b", 4, b"ABCD", 16);
        cache.stage_write("/db/b", 12, b"XY", 16);
        let mut buf = *b"0123456789abcdef";
        assert!(!cache.try_read_exact("/db/b", 0, &mut buf));
        cache.overlay_read("/db/b", 0, &mut buf);
        assert_eq!(&buf, b"0123ABCD89abXYef");
    }

    #[test]
    fn truncate_trims_dirty_and_sets_disk_limit() {
        let mut cache = PageCacheInner::default();
        cache.stage_write("/db/c", 0, b"0123456789", 10);
        cache.truncate("/db/c", 5);
        assert_eq!(cache.effective_size("/db/c", 100), 5);
        assert_eq!(cache.read_meta("/db/c").disk_valid_limit, Some(5));
        cache.stage_write("/db/c", 5, b"ZZZZ", 5);
        assert_eq!(cache.effective_size("/db/c", 100), 9);
        assert_eq!(cache.read_meta("/db/c").disk_valid_limit, Some(5));
        let plan = cache.take_flush("/db/c").expect("plan");
        assert_eq!(plan.pre_truncate, Some(5));
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].1, b"01234ZZZZ");
        assert_eq!(plan.final_size, Some(9));
    }

    #[test]
    fn discard_drops_dirty_without_flush() {
        let mut cache = PageCacheInner::default();
        cache.stage_write("/db/tmp", 0, b"journal", 0);
        assert_eq!(cache.total_dirty_bytes, 7);
        cache.discard("/db/tmp");
        assert_eq!(cache.total_dirty_bytes, 0);
        assert!(cache.take_flush("/db/tmp").is_none());
    }

    #[test]
    fn rename_moves_dirty_entry_without_flush() {
        let mut cache = PageCacheInner::default();
        cache.stage_write("/db/wal_old", 0, b"wal-bytes", 0);
        cache.stage_write("/db/wal_new", 0, b"stale", 0);
        cache.rename("/db/wal_old", "/db/wal_new");
        assert!(cache.take_flush("/db/wal_old").is_none());
        let mut out = [0u8; 9];
        assert!(cache.try_read_exact("/db/wal_new", 0, &mut out));
        assert_eq!(&out, b"wal-bytes");
        assert_eq!(cache.total_dirty_bytes, 9);
    }

    #[test]
    fn clean_cache_serves_hits_and_invalidates_on_write_and_truncate() {
        let path = "/test_clean/file1.rs";
        discard(path);
        let clean_epoch = clean_generation();
        put_clean_if_gen(path, Arc::new(b"fn main() {}".to_vec()), clean_epoch);
        let (got, hit_gen) = try_get_clean(path).expect("clean hit");
        assert_eq!(got.as_slice(), b"fn main() {}");
        assert_eq!(hit_gen, clean_epoch);

        // Writing invalidates clean cache and bumps clean_generation.
        let _ = stage_write(path, 0, b"FN", 12);
        assert!(try_get_clean(path).is_none());
        assert_ne!(clean_generation(), clean_epoch);
        // Inserting with stale generation or while dirty must be refused.
        put_clean_if_gen(path, Arc::new(b"stale".to_vec()), clean_epoch);
        put_clean_if_gen(path, Arc::new(b"stale".to_vec()), clean_generation());
        assert!(try_get_clean(path).is_none());

        // After flush/discard, clean cache can repopulate cleanly.
        discard(path);
        let gen2 = clean_generation();
        put_clean_if_gen(path, Arc::new(b"fresh".to_vec()), gen2);
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"fresh");

        // Truncate invalidates clean cache.
        truncate(path, 2);
        assert!(try_get_clean(path).is_none());
        discard(path);
    }

    #[test]
    fn dir_cache_populates_child_stats_and_authoritative_negatives() {
        let dir = "/test_dir_cache/proj";
        on_rmdir(dir);
        let meta_gen = fs_meta_generation();
        let entries = Arc::new(vec![
            CachedDirEntry {
                times: [0; 3],
                name: String::from("."),
                is_dir: true,
                size: 4096,
                inode: 10,
            },
            CachedDirEntry {
                times: [0; 3],
                name: String::from("lib.rs"),
                is_dir: false,
                size: 420,
                inode: 11,
            },
            CachedDirEntry {
                times: [0; 3],
                name: String::from("SubDir"),
                is_dir: true,
                size: 4096,
                inode: 12,
            },
        ]);
        put_dir_and_child_stats(dir, entries, meta_gen);

        // Exact child stat hit (with propagated inode).
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/lib.rs"),
            Some(StatLookup::Present {
                resolved: Arc::<str>::from("/test_dir_cache/proj/lib.rs"),
                stat: CachedStat {
                    kind: CachedFileKind::Regular,
                    size: 420,
                    inode: 11,
                },
            })
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/lib.rs"),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Regular,
                size: 420,
                inode: 11,
            }))
        );
        // Case-insensitive lookup resolves through cached parent directory.
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/SUBDIR"),
            Some(StatLookup::Present {
                resolved: Arc::<str>::from("/test_dir_cache/proj/SubDir"),
                stat: CachedStat {
                    kind: CachedFileKind::Directory,
                    size: 4096,
                    inode: 12,
                },
            })
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/SUBDIR"),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Directory,
                size: 4096,
                inode: 12,
            }))
        );
        // Missing ignore file in cached directory is an authoritative NotFound.
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/.gitignore"),
            Some(StatLookup::NotFound)
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/.gitignore"),
            Some(StatMetaLookup::NotFound)
        );

        // Creating a new file invalidates parent dir cache & negative lookups.
        on_file_created("/test_dir_cache/proj/.gitignore");
        assert!(get_dir(dir).is_none());
        assert_eq!(lookup_stat("/test_dir_cache/proj/.gitignore"), None);
        assert_eq!(lookup_stat_meta("/test_dir_cache/proj/.gitignore"), None);
    }

    #[test]
    fn dir_rename_invalidates_descendant_clean_stat_and_dir_entries() {
        let file = "/test_rename_tree/old/sub/a.txt";
        let sub = "/test_rename_tree/old/sub";
        let meta_gen = fs_meta_generation();
        let clean_gen = clean_generation();
        put_clean_if_gen(file, Arc::new(b"abc".to_vec()), clean_gen);
        put_stat_present(
            file,
            file,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 3,
                inode: 42,
            },
            meta_gen,
        );
        put_dir_and_child_stats(
            sub,
            Arc::new(vec![CachedDirEntry {
                times: [0; 3],
                name: String::from("a.txt"),
                is_dir: false,
                size: 3,
                inode: 42,
            }]),
            meta_gen,
        );
        assert!(try_get_clean(file).is_some());
        assert!(get_dir(sub).is_some());

        rename_entry("/test_rename_tree/old", "/test_rename_tree/new", true);
        assert!(try_get_clean(file).is_none());
        assert!(get_dir(sub).is_none());
        assert_eq!(lookup_stat(file), None);
    }

    #[test]
    fn parent_dir_and_join_child_handle_root_and_nested_paths() {
        assert_eq!(parent_dir("/"), "/");
        assert_eq!(parent_dir("/foo"), "/");
        assert_eq!(parent_dir("/foo/bar"), "/foo");
        assert_eq!(parent_dir("/foo/bar/"), "/foo");
        assert_eq!(join_child_path("/", "a"), "/a");
        assert_eq!(join_child_path("/foo", "bar"), "/foo/bar");
    }

    #[test]
    fn sharded_dirty_rename_and_effective_size_child_preserve_coherency() {
        let src = "/test_sharded_dirty/src_a.db";
        let dst = "/test_sharded_dirty/dst_b.db";
        discard(src);
        discard(dst);
        assert_ne!(shard_index(src), shard_index(dst));
        let _ = stage_write(src, 0, b"sqlite-page", 0);
        assert_eq!(effective_size_child("/test_sharded_dirty", "src_a.db", 0), 11);
        rename_entry(src, dst, false);
        assert!(!has_dirty_path(src));
        assert!(has_dirty_path(dst));
        assert_eq!(effective_size_child("/test_sharded_dirty", "dst_b.db", 0), 11);
        let mut buf = [0u8; 11];
        assert!(try_read_exact(dst, 0, &mut buf));
        assert_eq!(&buf, b"sqlite-page");
        discard(dst);
        assert!(!has_dirty_path(dst));
    }

    #[test]
    fn inflight_flush_blocks_clean_reads_and_stale_insertions_until_complete() {
        let path = "/test_inflight/db.sqlite";
        discard(path);
        let gen0 = clean_generation();
        put_clean_if_gen(path, Arc::new(b"old-data".to_vec()), gen0);
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"old-data");

        let _ = stage_write(path, 0, b"NEW-DATA", 8);
        let plan = take_flush(path).expect("flush plan");
        assert!(is_flushing_path(path));
        // While flushing, clean lookups and stale insertions must be rejected.
        assert!(try_get_clean(path).is_none());
        let mid_gen = clean_generation();
        put_clean_if_gen(path, Arc::new(b"stale-disk".to_vec()), mid_gen);
        assert!(try_get_clean(path).is_none());
        let mut tmp = [0u8; 8];
        assert!(try_read_dirty_from_clean_base(path, 0, &mut tmp).is_none());

        on_file_flushed_with_plan(path, plan, 8, 4242);
        assert!(!is_flushing_path(path));
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"NEW-DATA");
        assert_eq!(
            lookup_stat_meta(path),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Regular,
                size: 8,
                inode: 4242,
            }))
        );
        discard(path);
    }

    #[test]
    fn directory_rename_relocates_dirty_children_across_shards() {
        let old_dir = "/test_dir_rename_old";
        let new_dir = "/test_dir_rename_new";
        let old_a = "/test_dir_rename_old/sub/a.bin";
        let old_b = "/test_dir_rename_old/b.bin";
        let new_a = "/test_dir_rename_new/sub/a.bin";
        let new_b = "/test_dir_rename_new/b.bin";
        discard(old_a);
        discard(old_b);
        discard(new_a);
        discard(new_b);

        let _ = stage_write(old_a, 0, b"alpha123", 0);
        let _ = stage_write(old_b, 4, b"beta", 4);
        assert!(has_pending_write(old_a));
        assert!(has_pending_write(old_b));

        rename_entry(old_dir, new_dir, true);

        assert!(!has_pending_write(old_a));
        assert!(!has_pending_write(old_b));
        assert!(has_pending_write(new_a));
        assert!(has_pending_write(new_b));
        let mut buf_a = [0u8; 8];
        assert!(try_read_exact(new_a, 0, &mut buf_a));
        assert_eq!(&buf_a, b"alpha123");
        let mut buf_b = [0u8; 4];
        assert!(try_read_exact(new_b, 4, &mut buf_b));
        assert_eq!(&buf_b, b"beta");

        discard(new_a);
        discard(new_b);
    }

    #[test]
    fn write_and_truncate_invalidate_mixed_case_stat_aliases() {
        let exact = "/test_alias/DataFile.Bin";
        let alias = "/test_alias/datafile.bin";
        discard(exact);
        let meta_gen = fs_meta_generation();
        put_stat_present(
            alias,
            exact,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 4,
                inode: 77,
            },
            meta_gen,
        );
        assert!(lookup_stat(alias).is_some());

        let _ = stage_write(exact, 0, b"01234567", 4);
        assert_eq!(lookup_stat(alias), None);
        assert_eq!(lookup_stat(exact), None);

        let meta_gen2 = fs_meta_generation();
        put_stat_present(
            alias,
            exact,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 8,
                inode: 77,
            },
            meta_gen2,
        );
        assert!(lookup_stat(alias).is_some());
        truncate(exact, 2);
        assert_eq!(lookup_stat(alias), None);
        discard(exact);
    }

    #[test]
    fn coalesce_dirty_runs_caps_single_run_to_one_mib() {
        let mut extents = BTreeMap::new();
        let chunk = 256 * 1024usize;
        for i in 0..10usize {
            extents.insert((i * chunk) as u64, alloc::vec![i as u8; chunk]);
        }
        let runs = DirtyPageCache::coalesce_dirty_runs(extents);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].0, 0);
        assert_eq!(runs[0].1.len(), 1024 * 1024);
        assert_eq!(runs[1].0, 1024 * 1024);
        assert_eq!(runs[1].1.len(), 1024 * 1024);
        assert_eq!(runs[2].0, 2 * 1024 * 1024);
        assert_eq!(runs[2].1.len(), 512 * 1024);
    }
}
