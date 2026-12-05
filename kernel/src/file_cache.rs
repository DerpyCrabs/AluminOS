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
    DEFAULT_BG_THRESHOLD, DEFAULT_CLEAN_LIMIT, DEFAULT_DIRTY_EXPIRE_NS,
    DEFAULT_HARD_LIMIT, DEFAULT_PER_INODE_PASS_BYTES, DEFAULT_WRITEBACK_INTERVAL_NS, FOLIO_BYTES,
    FileCacheShard, FolioBytes, InodeKey, NUM_SHARDS, Policy, ReadResult, WritebackPlan,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::Mutex;

/// Root persistent ext4 mount identifier.
pub const ROOT_MOUNT: u64 = 1;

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
        // Mask local interrupts BEFORE acquiring the spinlock so a preempted
        // caller (e.g. Win64) can never block a masked ext4_native/ext4_service
        // caller on the same CPU. Rust drops `guard` before `_mask`.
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

static SHARDS: [AlignedMutex<FileCacheShard>; NUM_SHARDS] =
    [const { AlignedMutex::new(FileCacheShard::new()) }; NUM_SHARDS];
static DIRTY_BYTES: AtomicUsize = AtomicUsize::new(0);
static DIRTY_INODES: AtomicUsize = AtomicUsize::new(0);
static IN_FLIGHT_INODES: AtomicUsize = AtomicUsize::new(0);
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
        counter.fetch_add(delta as usize, Ordering::Release);
    } else if delta < 0 {
        let sub = (-delta) as usize;
        let _ = counter.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            Some(cur.saturating_sub(sub))
        });
    }
}

#[inline]
fn track_dirty_inode(was_dirty: bool, now_dirty: bool) -> bool {
    if !was_dirty && now_dirty {
        DIRTY_INODES.fetch_add(1, Ordering::AcqRel) == 0
    } else if was_dirty && !now_dirty {
        let _ = DIRTY_INODES.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            Some(cur.saturating_sub(1))
        });
        false
    } else {
        false
    }
}

#[inline]
pub fn dirty_bytes() -> usize {
    DIRTY_BYTES.load(Ordering::Acquire)
}

#[inline]
pub fn has_any_dirty() -> bool {
    DIRTY_INODES.load(Ordering::Acquire) != 0 || dirty_bytes() != 0
}

#[inline]
pub fn has_any_pending() -> bool {
    has_any_dirty() || IN_FLIGHT_INODES.load(Ordering::Acquire) != 0
}

#[inline]
pub fn bg_writeback_needed() -> bool {
    dirty_bytes() >= policy().bg_threshold
}

#[inline]
pub fn needs_throttle() -> bool {
    dirty_bytes() >= policy().hard_limit
}

pub fn should_background_writeback(now_ns: u64) -> bool {
    if !has_any_dirty() {
        return false;
    }
    let pol = policy();
    if dirty_bytes() >= pol.bg_threshold {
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
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.on_close(key);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn inode_generation(key: InodeKey) -> u64 {
    SHARDS[key.shard_index()].lock().inode_generation(key)
}

pub fn known_logical_size(key: InodeKey) -> Option<u64> {
    if !has_any_pending() {
        return None;
    }
    SHARDS[key.shard_index()].lock().known_logical_size(key)
}

pub fn effective_size(key: InodeKey, disk_size: u64) -> u64 {
    if !has_any_pending() {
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

pub fn is_unlinked(key: InodeKey) -> bool {
    SHARDS[key.shard_index()].lock().is_unlinked(key)
}

pub fn is_writeback_in_flight(key: InodeKey) -> bool {
    if IN_FLIGHT_INODES.load(Ordering::Acquire) == 0 {
        return false;
    }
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

pub fn finish_read_miss(
    key: InodeKey,
    offset: u64,
    dst: &mut [u8],
    disk_got: usize,
    expected_gen: u64,
) -> (usize, bool) {
    SHARDS[key.shard_index()]
        .lock()
        .finish_read_miss(key, offset, dst, disk_got, expected_gen)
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

// Buffered-write staging entrypoints (verified by aluminos_filesystem::page_cache W1-W8).
#[allow(dead_code)]
pub fn stage_write(key: InodeKey, offset: u64, data: &[u8], disk_size: Option<u64>, now_ns: u64) {
    let _ = stage_write_timed(key, offset, data, disk_size, now_ns, 0, 0);
}

/// Stage a positional write into the dirty page cache with its wall-clock
/// timestamp. Returns `true` when the ext4 owner should be woken (first dirty
/// inode transition or background watermark reached).
pub fn stage_write_timed(
    key: InodeKey,
    offset: u64,
    data: &[u8],
    disk_size: Option<u64>,
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
) -> bool {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.stage_write_timed(key, offset, data, disk_size, now_ns, mtime_secs, mtime_nanos);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    let became_dirty = track_dirty_inode(was_dirty, now_dirty);
    became_dirty || bg_writeback_needed()
}

/// Atomically position and stage an `O_APPEND` write under the inode shard lock.
/// Returns `Some((next_offset, should_wake_owner))` or `None` on overflow/limit.
pub fn stage_append(
    key: InodeKey,
    data: &[u8],
    disk_size: u64,
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    max_file_size: u64,
) -> Option<(u64, bool)> {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (next, dd, cd) = shard.stage_append(key, data, disk_size, now_ns, mtime_secs, mtime_nanos, max_file_size)?;
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    let became_dirty = track_dirty_inode(was_dirty, now_dirty);
    Some((next, became_dirty || bg_writeback_needed()))
}

pub fn truncate(key: InodeKey, new_size: u64, now_ns: u64) {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.truncate(key, new_size, now_ns);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn trim_dirty_tail(key: InodeKey, new_size: u64) {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.trim_dirty_tail(key, new_size);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn mark_unlinked(key: InodeKey) {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.mark_unlinked(key);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn discard(key: InodeKey) {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.discard(key);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

#[allow(dead_code)]
pub fn on_write_through(key: InodeKey, offset: u64, len: usize) {
    let cd = SHARDS[key.shard_index()]
        .lock()
        .on_write_through(key, offset, len);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn take_inode_plan(key: InodeKey) -> Option<WritebackPlan> {
    let pol = policy();
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_dirty = shard.is_dirty(key);
    let (plan, taken) = shard.take_writeback_plan(key, pol.per_inode_pass_bytes)?;
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    IN_FLIGHT_INODES.fetch_add(1, Ordering::AcqRel);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, -(taken as isize));
    STAT_WB_PLANS.fetch_add(1, Ordering::Relaxed);
    STAT_WB_BYTES.fetch_add(taken as u64, Ordering::Relaxed);
    Some(plan)
}

#[allow(dead_code)]
pub fn take_next_writeback_plan(mount: u64, now_ns: u64, force_all: bool) -> Option<WritebackPlan> {
    take_eligible_plans(mount, now_ns, force_all, 1, policy().per_inode_pass_bytes)
        .into_iter()
        .next()
}

/// Extract up to `max_plans` eligible dirty inodes for `mount` whose cumulative
/// payload fits within `max_bytes`, enabling multi-inode JBD2 group commit.
pub fn take_eligible_plans(
    mount: u64,
    now_ns: u64,
    force_all: bool,
    max_plans: usize,
    max_bytes: usize,
) -> Vec<WritebackPlan> {
    let mut out = Vec::new();
    if max_plans == 0 || (!force_all && !has_any_dirty()) {
        return out;
    }
    let pol = policy();
    let bg_active = dirty_bytes() >= pol.bg_threshold;
    let mut remaining_bytes = max_bytes.max(4096);
    while out.len() < max_plans && remaining_bytes >= 4096 {
        let mut found = None;
        for _ in 0..NUM_SHARDS {
            let idx = WB_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
            let mut shard = SHARDS[idx].lock();
            if let Some((plan, taken)) =
                shard.take_eligible_plan_capped(Some(mount), now_ns, force_all, bg_active, &pol, remaining_bytes)
            {
                let still_dirty = shard.is_dirty(plan.key);
                drop(shard);
                IN_FLIGHT_INODES.fetch_add(1, Ordering::AcqRel);
                track_dirty_inode(true, still_dirty);
                apply_delta(&DIRTY_BYTES, -(taken as isize));
                STAT_WB_PLANS.fetch_add(1, Ordering::Relaxed);
                STAT_WB_BYTES.fetch_add(taken as u64, Ordering::Relaxed);
                found = Some((plan, taken));
                break;
            }
        }
        let Some((plan, taken)) = found else {
            break;
        };
        remaining_bytes = remaining_bytes.saturating_sub(taken);
        out.push(plan);
    }
    out
}

pub fn finish_writeback(key: InodeKey, result: Result<(), FsError>) {
    let mut shard = SHARDS[key.shard_index()].lock();
    let was_in_flight = shard.is_writeback_in_flight(key);
    shard.finish_writeback(key, result);
    drop(shard);
    if was_in_flight {
        let _ = IN_FLIGHT_INODES.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            Some(cur.saturating_sub(1))
        });
    }
}

pub fn errseq_snapshot(key: InodeKey) -> u32 {
    SHARDS[key.shard_index()].lock().errseq_snapshot(key)
}

pub fn check_errseq(key: InodeKey, seen: u32) -> Option<(u32, FsError)> {
    SHARDS[key.shard_index()].lock().check_errseq(key, seen)
}
