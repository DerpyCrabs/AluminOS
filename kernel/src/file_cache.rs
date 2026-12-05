#![forbid(unsafe_code)]
//! Unified inode-keyed kernel file page cache and asynchronous writeback
//! coordinator, shared by native ext4 (`ext4_native` / `ext4_libc`) and Win64.
//!
//! - Keyed by `(mount, inode)` (`InodeKey`) across 64 cache-line-aligned shards
//!   so parallel reads scale across all CPUs and renames/hardlinks never split
//!   cache identity (W7).
//! - Clean 64 KiB folios + optional whole-file `Arc<Vec<u8>>` views support
//!   lock-free-copy parallel reads and zero-copy `MapViewOfFile`.
//! - Dirty writeback follows desktop watermarks (32 MiB bg / 128 MiB throttle /
//!   5 s expire / 1 s owner tick / <= 4 MiB per inode per pass) driven directly
//!   by `ext4_service.rs` without spawning extra kernel threads.
extern crate alloc;

use alloc::sync::Arc;
use alloc::vec::Vec;
use aluminos_filesystem::Error as FsError;
pub use aluminos_filesystem::page_cache::{
    CleanPageBacking, DEFAULT_BG_THRESHOLD, DEFAULT_CLEAN_LIMIT, DEFAULT_DIRTY_EXPIRE_NS,
    DEFAULT_HARD_LIMIT, DEFAULT_PER_INODE_PASS_BYTES, DEFAULT_WRITEBACK_INTERVAL_NS, FOLIO_BYTES,
    FileCacheShard, FolioBytes, InodeKey, NUM_SHARDS, Policy, ReadResult, WritebackPlan,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

/// Root persistent ext4 mount identifier.
pub const ROOT_MOUNT: u64 = 1;

#[repr(align(64))]
struct AlignedMutex<T>(Mutex<T>);

impl<T> AlignedMutex<T> {
    const fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    #[inline]
    fn lock(&self) -> spin::MutexGuard<'_, T> {
        self.0.lock()
    }
}

static SHARDS: [AlignedMutex<FileCacheShard>; NUM_SHARDS] =
    [const { AlignedMutex::new(FileCacheShard::new()) }; NUM_SHARDS];
static DIRTY_BYTES: AtomicUsize = AtomicUsize::new(0);
static CLEAN_BYTES: AtomicUsize = AtomicUsize::new(0);
static EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);
static WB_CURSOR: AtomicUsize = AtomicUsize::new(0);

static STAT_CLEAN_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_DIRTY_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_WB_PLANS: AtomicU64 = AtomicU64::new(0);
static STAT_WB_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub clean_hits: u64,
    pub dirty_hits: u64,
    pub misses: u64,
    pub writeback_plans: u64,
    pub writeback_bytes: u64,
    pub dirty_bytes: usize,
    pub clean_bytes: usize,
}

#[inline]
pub fn stats() -> Stats {
    Stats {
        clean_hits: STAT_CLEAN_HITS.load(Ordering::Relaxed),
        dirty_hits: STAT_DIRTY_HITS.load(Ordering::Relaxed),
        misses: STAT_MISSES.load(Ordering::Relaxed),
        writeback_plans: STAT_WB_PLANS.load(Ordering::Relaxed),
        writeback_bytes: STAT_WB_BYTES.load(Ordering::Relaxed),
        dirty_bytes: DIRTY_BYTES.load(Ordering::Relaxed),
        clean_bytes: CLEAN_BYTES.load(Ordering::Relaxed),
    }
}

/// Compute heap-aware writeback & clean cache policy for this machine.
#[inline]
pub fn policy() -> Policy {
    let heap = crate::HEAP.capacity_bytes();
    let bg_threshold = (heap / 20).clamp(4 * 1024 * 1024, DEFAULT_BG_THRESHOLD);
    let hard_limit = (heap / 4).clamp(16 * 1024 * 1024, DEFAULT_HARD_LIMIT);
    let clean_limit = (heap / 4).clamp(16 * 1024 * 1024, DEFAULT_CLEAN_LIMIT);
    let clean_target = (clean_limit * 3) / 4;
    Policy {
        bg_threshold,
        hard_limit,
        clean_limit,
        clean_target,
        dirty_expire_ns: DEFAULT_DIRTY_EXPIRE_NS,
        writeback_interval_ns: DEFAULT_WRITEBACK_INTERVAL_NS,
        per_inode_pass_bytes: DEFAULT_PER_INODE_PASS_BYTES,
    }
}

#[inline]
fn apply_delta(counter: &AtomicUsize, delta: isize) {
    if delta > 0 {
        counter.fetch_add(delta as usize, Ordering::Relaxed);
    } else if delta < 0 {
        let sub = (-delta) as usize;
        let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
            Some(cur.saturating_sub(sub))
        });
    }
}

#[inline]
pub fn dirty_bytes() -> usize {
    DIRTY_BYTES.load(Ordering::Acquire)
}

#[inline]
pub fn has_any_dirty() -> bool {
    dirty_bytes() != 0
}

#[inline]
pub fn needs_throttle() -> bool {
    dirty_bytes() >= policy().hard_limit
}

pub fn should_background_writeback(now_ns: u64) -> bool {
    let dirty = dirty_bytes();
    if dirty == 0 {
        return false;
    }
    let pol = policy();
    if dirty >= pol.bg_threshold {
        return true;
    }
    for shard in &SHARDS {
        if shard
            .lock()
            .has_expired_or_dirty(now_ns, pol.dirty_expire_ns, false)
        {
            return true;
        }
    }
    false
}

fn evict_clean_if_needed() {
    let pol = policy();
    if CLEAN_BYTES.load(Ordering::Relaxed) <= pol.clean_limit {
        return;
    }
    let mut empty_streak = 0usize;
    while CLEAN_BYTES.load(Ordering::Relaxed) > pol.clean_target && empty_streak < NUM_SHARDS {
        let idx = EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let removed = SHARDS[idx].lock().evict_one_clean();
        if removed == 0 {
            empty_streak += 1;
        } else {
            empty_streak = 0;
            apply_delta(&CLEAN_BYTES, -(removed as isize));
        }
    }
}

pub fn on_open(key: InodeKey) {
    SHARDS[key.shard_index()].lock().on_open(key);
}

pub fn on_close(key: InodeKey) {
    let (dd, cd) = SHARDS[key.shard_index()].lock().on_close(key);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn inode_generation(key: InodeKey) -> u64 {
    SHARDS[key.shard_index()].lock().inode_generation(key)
}

pub fn effective_size(key: InodeKey, disk_size: u64) -> u64 {
    if !has_any_dirty() {
        return disk_size;
    }
    SHARDS[key.shard_index()].lock().effective_size(key, disk_size)
}

pub fn is_dirty(key: InodeKey) -> bool {
    if !has_any_dirty() {
        return false;
    }
    SHARDS[key.shard_index()].lock().is_dirty(key)
}

pub fn is_writeback_in_flight(key: InodeKey) -> bool {
    SHARDS[key.shard_index()].lock().is_writeback_in_flight(key)
}

pub fn try_read(key: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
    let res = SHARDS[key.shard_index()].lock().try_read(key, offset, dst);
    if res.hit {
        if res.has_dirty {
            STAT_DIRTY_HITS.fetch_add(1, Ordering::Relaxed);
        } else {
            STAT_CLEAN_HITS.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        STAT_MISSES.fetch_add(1, Ordering::Relaxed);
    }
    res
}

pub fn overlay_dirty(key: InodeKey, offset: u64, dst: &mut [u8]) {
    if !has_any_dirty() {
        return;
    }
    SHARDS[key.shard_index()].lock().overlay_dirty(key, offset, dst);
}

pub fn try_get_whole_clean(key: InodeKey) -> Option<(Arc<Vec<u8>>, u64)> {
    let found = SHARDS[key.shard_index()].lock().try_get_whole_clean(key);
    if found.is_some() {
        STAT_CLEAN_HITS.fetch_add(1, Ordering::Relaxed);
    }
    found
}

/// Zero-copy borrow of a single cached clean 64 KiB folio (`Arc` clone, no
/// `memcpy`). Callers (`ext4_native`, `win64_runtime`, browser loader) can
/// read directly from the shared `FolioBytes` (heap or page-backed `FolioBuf`).
#[allow(dead_code)]
pub fn try_get_clean_folio(key: InodeKey, folio_idx: u64) -> Option<(FolioBytes, u64)> {
    let found = SHARDS[key.shard_index()]
        .lock()
        .try_get_clean_folio(key, folio_idx);
    if found.is_some() {
        STAT_CLEAN_HITS.fetch_add(1, Ordering::Relaxed);
    }
    found
}

pub fn put_whole_clean_if_gen(key: InodeKey, bytes: Arc<Vec<u8>>, expected_gen: u64) {
    let cd = SHARDS[key.shard_index()]
        .lock()
        .put_whole_clean_if_gen(key, bytes, expected_gen);
    apply_delta(&CLEAN_BYTES, cd);
    if cd > 0 {
        evict_clean_if_needed();
    }
}

pub fn put_clean_folio_if_gen(
    key: InodeKey,
    folio_idx: u64,
    bytes: Arc<Vec<u8>>,
    expected_gen: u64,
) {
    put_clean_folio_bytes_if_gen(key, folio_idx, FolioBytes::Heap(bytes), expected_gen);
}

/// Insert a clean folio backed by either `FolioBytes::Heap` or zero-copy
/// page-aligned `FolioBytes::Pages` (from `crate::folio_pool`) if the inode
/// generation still matches `expected_gen`.
pub fn put_clean_folio_bytes_if_gen(
    key: InodeKey,
    folio_idx: u64,
    bytes: FolioBytes,
    expected_gen: u64,
) {
    let cd = SHARDS[key.shard_index()]
        .lock()
        .put_clean_folio_bytes_if_gen(key, folio_idx, bytes, expected_gen);
    apply_delta(&CLEAN_BYTES, cd);
    if cd > 0 {
        evict_clean_if_needed();
    }
}

// Buffered-write staging entrypoints (verified by aluminos_filesystem::page_cache W1-W7).
#[allow(dead_code)]
pub fn stage_write(key: InodeKey, offset: u64, data: &[u8], disk_size: Option<u64>, now_ns: u64) {
    let (dd, cd) = SHARDS[key.shard_index()]
        .lock()
        .stage_write(key, offset, data, disk_size, now_ns);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

#[allow(dead_code)]
pub fn truncate(key: InodeKey, new_size: u64, now_ns: u64) {
    let (dd, cd) = SHARDS[key.shard_index()]
        .lock()
        .truncate(key, new_size, now_ns);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

#[allow(dead_code)]
pub fn mark_unlinked(key: InodeKey) {
    let (dd, cd) = SHARDS[key.shard_index()].lock().mark_unlinked(key);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn discard(key: InodeKey) {
    let (dd, cd) = SHARDS[key.shard_index()].lock().discard(key);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn on_write_through(key: InodeKey, offset: u64, len: usize) {
    let cd = SHARDS[key.shard_index()]
        .lock()
        .on_write_through(key, offset, len);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn take_inode_plan(key: InodeKey) -> Option<WritebackPlan> {
    let pol = policy();
    let (plan, taken) = SHARDS[key.shard_index()]
        .lock()
        .take_writeback_plan(key, pol.per_inode_pass_bytes)?;
    apply_delta(&DIRTY_BYTES, -(taken as isize));
    STAT_WB_PLANS.fetch_add(1, Ordering::Relaxed);
    STAT_WB_BYTES.fetch_add(taken as u64, Ordering::Relaxed);
    Some(plan)
}

pub fn take_next_writeback_plan(mount: u64, now_ns: u64, force_all: bool) -> Option<WritebackPlan> {
    if !force_all && !has_any_dirty() {
        return None;
    }
    let pol = policy();
    let bg_active = dirty_bytes() >= pol.bg_threshold;
    for _ in 0..NUM_SHARDS {
        let idx = WB_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        if let Some((plan, taken)) = SHARDS[idx]
            .lock()
            .take_eligible_plan(Some(mount), now_ns, force_all, bg_active, &pol)
        {
            apply_delta(&DIRTY_BYTES, -(taken as isize));
            STAT_WB_PLANS.fetch_add(1, Ordering::Relaxed);
            STAT_WB_BYTES.fetch_add(taken as u64, Ordering::Relaxed);
            return Some(plan);
        }
    }
    None
}

pub fn finish_writeback(key: InodeKey, result: Result<(), FsError>) {
    SHARDS[key.shard_index()].lock().finish_writeback(key, result);
}

pub fn errseq_snapshot(key: InodeKey) -> u32 {
    SHARDS[key.shard_index()].lock().errseq_snapshot(key)
}

pub fn check_errseq(key: InodeKey, seen: u32) -> Option<(u32, FsError)> {
    SHARDS[key.shard_index()].lock().check_errseq(key, seen)
}
