#![forbid(unsafe_code)]
//! Process-shared write-back page cache for Win64 ext4 file I/O.
//!
//! Coalesces small sequential and random writes across handles by normalized
//! ext4 path, serves coherent reads without forcing disk flushes, discards
//! dirty data on unlink/truncate, and flushes durably on explicit
//! `FlushFileBuffers`, cache pressure, or clean OS shutdown (`join_shutdown`).

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

/// Maximum dirty bytes retained across all cached files before LRU writeback.
pub const PAGE_CACHE_DIRTY_LIMIT: usize = 128 * 1024 * 1024;
/// Target dirty bytes after an LRU writeback pass.
pub const PAGE_CACHE_DIRTY_TARGET: usize = 96 * 1024 * 1024;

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

    fn stage_write(&mut self, offset: u64, data: &[u8]) -> isize {
        if data.is_empty() {
            return 0;
        }
        let end = offset.saturating_add(data.len() as u64);
        let prev_total = self.dirty_bytes;

        // Fast path: pure append or in-place overwrite on immediate predecessor.
        let next_start = self
            .dirty_extents
            .range((offset.saturating_add(1))..)
            .next()
            .map(|(&k, _)| k);
        if next_start.is_none_or(|ns| ns > end) {
            if let Some((&prev_start, prev_buf)) =
                self.dirty_extents.range_mut(..=offset).next_back()
            {
                let prev_end = prev_start.saturating_add(prev_buf.len() as u64);
                if prev_end == offset {
                    prev_buf.extend_from_slice(data);
                    self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
                    return self.dirty_bytes as isize - prev_total as isize;
                }
                if end <= prev_end {
                    let rel = (offset - prev_start) as usize;
                    prev_buf[rel..rel + data.len()].copy_from_slice(data);
                    return 0;
                }
            }
        }

        // General merge path: coalesce all overlapping/adjacent dirty extents.
        let mut keys = Vec::new();
        if let Some((&prev_start, prev_buf)) = self.dirty_extents.range(..=offset).next_back() {
            if prev_start.saturating_add(prev_buf.len() as u64) >= offset {
                keys.push(prev_start);
            }
        }
        for (&k, _) in self.dirty_extents.range((offset.saturating_add(1))..=end) {
            keys.push(k);
        }
        if keys.is_empty() {
            self.dirty_extents.insert(offset, data.to_vec());
            self.dirty_bytes = self.dirty_bytes.saturating_add(data.len());
            return self.dirty_bytes as isize - prev_total as isize;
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
        self.dirty_bytes as isize - prev_total as isize
    }

    fn try_read_exact(&self, offset: u64, dst: &mut [u8]) -> bool {
        if dst.is_empty() {
            return true;
        }
        let Some(end) = offset.checked_add(dst.len() as u64) else {
            return false;
        };
        let Some((&start, buf)) = self.dirty_extents.range(..=offset).next_back() else {
            return false;
        };
        if end > start.saturating_add(buf.len() as u64) {
            return false;
        }
        let rel = (offset - start) as usize;
        dst.copy_from_slice(&buf[rel..rel + dst.len()]);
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
}

/// Read-coherency metadata for a path in the page cache.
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

    fn stage_write(&mut self, path: &str, offset: u64, data: &[u8], base_size: u64) -> bool {
        let tick = self.next_tick();
        let end = offset.saturating_add(data.len() as u64);
        let entry = self
            .files
            .entry(String::from(path))
            .or_default();
        let delta = entry.stage_write(offset, data);
        let cur_sz = entry.logical_size.unwrap_or(base_size);
        entry.logical_size = Some(cur_sz.max(end));
        entry.lru_tick = tick;
        self.apply_delta(delta);
        self.total_dirty_bytes >= PAGE_CACHE_DIRTY_LIMIT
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
        let entry = self
            .files
            .entry(String::from(path))
            .or_default();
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

    fn take_flush(&mut self, path: &str) -> Option<FlushPlan> {
        let entry = self.files.remove(path)?;
        self.total_dirty_bytes = self.total_dirty_bytes.saturating_sub(entry.dirty_bytes);
        if !entry.is_dirty() {
            return None;
        }
        let runs: Vec<(u64, Vec<u8>)> = entry.dirty_extents.into_iter().collect();
        Some(FlushPlan {
            pre_truncate: entry.pending_truncate,
            runs,
            final_size: entry.logical_size,
        })
    }

    fn take_lru_victims(&mut self) -> Vec<(String, FlushPlan)> {
        let mut out = Vec::new();
        while self.total_dirty_bytes > PAGE_CACHE_DIRTY_TARGET {
            let victim = self
                .files
                .iter()
                .filter(|(_, e)| e.is_dirty())
                .min_by_key(|(_, e)| e.lru_tick)
                .map(|(k, _)| k.clone());
            let Some(path) = victim else {
                break;
            };
            if let Some(plan) = self.take_flush(&path) {
                out.push((path, plan));
            }
        }
        out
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
                        runs: entry.dirty_extents.into_iter().collect(),
                        final_size: entry.logical_size,
                    },
                ));
            }
        }
        out
    }
}

static PAGE_CACHE: Mutex<PageCacheInner> = Mutex::new(PageCacheInner {
    files: BTreeMap::new(),
    total_dirty_bytes: 0,
    tick: 0,
});

pub fn stage_write(path: &str, offset: u64, data: &[u8], base_size: u64) -> bool {
    PAGE_CACHE.lock().stage_write(path, offset, data, base_size)
}

pub fn try_read_exact(path: &str, offset: u64, dst: &mut [u8]) -> bool {
    PAGE_CACHE.lock().try_read_exact(path, offset, dst)
}

pub fn read_meta(path: &str) -> ReadMeta {
    PAGE_CACHE.lock().read_meta(path)
}

pub fn overlay_read(path: &str, offset: u64, dst: &mut [u8]) {
    PAGE_CACHE.lock().overlay_read(path, offset, dst);
}

pub fn truncate(path: &str, new_size: u64) {
    PAGE_CACHE.lock().truncate(path, new_size);
}

pub fn effective_size(path: &str, fallback: u64) -> u64 {
    PAGE_CACHE.lock().effective_size(path, fallback)
}

pub fn discard(path: &str) {
    PAGE_CACHE.lock().discard(path);
}

pub fn rename(src: &str, dst: &str) {
    PAGE_CACHE.lock().rename(src, dst);
}

pub fn take_flush(path: &str) -> Option<FlushPlan> {
    PAGE_CACHE.lock().take_flush(path)
}

pub fn take_lru_victims() -> Vec<(String, FlushPlan)> {
    PAGE_CACHE.lock().take_lru_victims()
}

pub fn take_all_dirty() -> Vec<(String, FlushPlan)> {
    PAGE_CACHE.lock().take_all_dirty()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
