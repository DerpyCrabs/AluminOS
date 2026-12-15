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
    DEFAULT_CLEAN_LIMIT, DEFAULT_DIRTY_EXPIRE_NS,
    DEFAULT_HARD_LIMIT, DEFAULT_PER_INODE_PASS_BYTES, DEFAULT_WRITEBACK_INTERVAL_NS, FOLIO_BYTES,
    FileCacheShard, FolioBytes, InodeKey, InodeStatOverlay, NUM_SHARDS, Policy, ReadResult,
    WritebackPlan, is_virtual_inode,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::{Mutex, RwLock};

const MAX_GLOBAL_1M_BUFS: usize = 64;
static GLOBAL_1M_BUFS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

#[inline]
fn maybe_seed_1m_buf(shard: &mut FileCacheShard) {
    if !shard.has_pooled_1m_buf() {
        if let Some(mut pool) = GLOBAL_1M_BUFS.try_lock() {
            if let Some(buf) = pool.pop() {
                shard.seed_1m_buf(buf);
            }
        }
    }
}

/// Root persistent ext4 mount identifier.
pub const ROOT_MOUNT: u64 = 1;

#[repr(align(64))]
struct AlignedAtomicU64(AtomicU64);

#[repr(align(64))]
struct AlignedRwLock<T> {
    lock: RwLock<T>,
    seq: AlignedAtomicU64,
}

struct MaskedReadGuard<'a, T> {
    guard: spin::RwLockReadGuard<'a, T>,
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
}

impl<T> core::ops::Deref for MaskedReadGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.guard
    }
}

struct MaskedWriteGuard<'a, T> {
    guard: spin::RwLockWriteGuard<'a, T>,
    seq: &'a AtomicU64,
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
}

impl<T> Drop for MaskedWriteGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.seq.fetch_add(1, Ordering::Release);
    }
}

impl<T> core::ops::Deref for MaskedWriteGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T> core::ops::DerefMut for MaskedWriteGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.guard
    }
}

impl<T> AlignedRwLock<T> {
    const fn new(value: T) -> Self {
        Self {
            lock: RwLock::new(value),
            seq: AlignedAtomicU64(AtomicU64::new(1)),
        }
    }

    #[inline]
    fn seq(&self) -> u64 {
        self.seq.0.load(Ordering::Acquire)
    }

    #[inline]
    fn read(&self) -> MaskedReadGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.lock.read();
        MaskedReadGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }

    #[inline]
    fn write(&self) -> MaskedWriteGuard<'_, T> {
        // Mask local interrupts BEFORE acquiring the spinlock so a preempted
        // caller (e.g. Win64) can never block a masked ext4_native/ext4_service
        // caller on the same CPU. Rust runs `Drop::drop` (bumping `seq` with
        // Release) before dropping `guard`, then `_mask`.
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.lock.write();
        MaskedWriteGuard {
            guard,
            seq: &self.seq.0,
            #[cfg(not(test))]
            _mask,
        }
    }

    #[inline]
    fn try_write(&self) -> Option<MaskedWriteGuard<'_, T>> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.lock.try_write()?;
        Some(MaskedWriteGuard {
            guard,
            seq: &self.seq.0,
            #[cfg(not(test))]
            _mask,
        })
    }
}

const STAT_CPUS: usize = 64;

#[repr(align(64))]
struct CpuStats {
    clean_hits: AtomicU64,
    dirty_hits: AtomicU64,
    misses: AtomicU64,
}

impl CpuStats {
    const fn new() -> Self {
        Self {
            clean_hits: AtomicU64::new(0),
            dirty_hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }
}

#[inline]
fn cpu_stat_slot() -> usize {
    #[cfg(not(test))]
    {
        crate::arch::runtime::current_cpu_index().unwrap_or(0) & (STAT_CPUS - 1)
    }
    #[cfg(test)]
    {
        0
    }
}

static SHARDS: [AlignedRwLock<FileCacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(FileCacheShard::new()) }; NUM_SHARDS];
static CPU_STATS: [CpuStats; STAT_CPUS] = [const { CpuStats::new() }; STAT_CPUS];
static DIRTY_BYTES: AtomicUsize = AtomicUsize::new(0);
static DIRTY_INODES: AtomicUsize = AtomicUsize::new(0);
static IN_FLIGHT_INODES: AtomicUsize = AtomicUsize::new(0);
static CLEAN_BYTES: AtomicUsize = AtomicUsize::new(0);
static WHOLE_CLEAN_BYTES: AtomicUsize = AtomicUsize::new(0);
static EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);
static WHOLE_CLEAN_EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);
static WB_CURSOR: AtomicUsize = AtomicUsize::new(0);
/// Global monotonic epoch bumped whenever clean cached data may be invalidated
/// or evicted (writes, truncates, discards, evictions). Lets read-only file
/// handles validate a single-folio cursor with two atomic loads and zero locks.
/// Per-shard invalidation epochs so writes on one inode never spuriously
/// invalidate sequential read windows on unrelated inodes in other shards.
static SHARD_INVAL_EPOCHS: [AtomicU64; NUM_SHARDS] = [const { AtomicU64::new(1) }; NUM_SHARDS];
static POLICY_SAMPLE_COUNT: AtomicUsize = AtomicUsize::new(0);
static CACHED_HEAP_CAP: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn read_shard_resolved(mut key: InodeKey) -> (InodeKey, MaskedReadGuard<'static, FileCacheShard>) {
    let shard = SHARDS[key.shard_index()].read();
    if is_virtual_inode(key.inode) {
        if let Some(real_key) = shard.lookup_rekey(key) {
            drop(shard);
            key = real_key;
            return (key, SHARDS[key.shard_index()].read());
        }
    }
    (key, shard)
}

#[inline]
fn write_shard_resolved(mut key: InodeKey) -> (InodeKey, MaskedWriteGuard<'static, FileCacheShard>) {
    let shard = SHARDS[key.shard_index()].write();
    if is_virtual_inode(key.inode) {
        if let Some(real_key) = shard.lookup_rekey(key) {
            drop(shard);
            key = real_key;
            return (key, SHARDS[key.shard_index()].write());
        }
    }
    (key, shard)
}

/// Atomically migrate all cached dirty/clean data and open-handle counts from
/// virtual `old_key` to materialized on-disk `new_key` under canonical lock
/// order, installing a redirect so any concurrent holder of `old_key` observes
/// `new_key` without gaps.
pub fn rekey_inode(old_key: InodeKey, new_key: InodeKey, ext4_gen: u32) {
    let old_idx = old_key.shard_index();
    let new_idx = new_key.shard_index();
    let outcome = if old_idx == new_idx {
        let mut shard = SHARDS[old_idx].write();
        let out = shard.rekey_in_place(old_key, new_key, ext4_gen);
        bump_clean_inval_epoch_for(old_key);
        out
    } else if old_idx < new_idx {
        let mut old_shard = SHARDS[old_idx].write();
        let mut new_shard = SHARDS[new_idx].write();
        let extracted = old_shard.take_for_rekey(old_key, new_key);
        let out = new_shard.absorb_rekeyed(new_key, ext4_gen, extracted);
        bump_clean_inval_epoch_for(old_key);
        bump_clean_inval_epoch_for(new_key);
        out
    } else {
        let mut new_shard = SHARDS[new_idx].write();
        let mut old_shard = SHARDS[old_idx].write();
        let extracted = old_shard.take_for_rekey(old_key, new_key);
        let out = new_shard.absorb_rekeyed(new_key, ext4_gen, extracted);
        bump_clean_inval_epoch_for(old_key);
        bump_clean_inval_epoch_for(new_key);
        out
    };
    apply_delta(&DIRTY_BYTES, outcome.dirty_bytes_delta);
    apply_delta(&CLEAN_BYTES, outcome.clean_bytes_delta);
    apply_delta(&DIRTY_INODES, outcome.dirty_inodes_delta);
}

#[inline]
pub fn clean_invalidation_epoch_for(key: InodeKey) -> u64 {
    let (key, _shard) = if is_virtual_inode(key.inode) {
        let s = SHARDS[key.shard_index()].read();
        let resolved = s.lookup_rekey(key).unwrap_or(key);
        (resolved, Some(s))
    } else {
        (key, None)
    };
    SHARD_INVAL_EPOCHS[key.shard_index()].load(Ordering::Acquire)
}

#[inline]
fn bump_clean_inval_epoch_for(key: InodeKey) {
    SHARD_INVAL_EPOCHS[key.shard_index()].fetch_add(1, Ordering::Release);
}

/// Kernel-heap cap for `whole_clean` (`Arc<Vec<u8>>`) entries, kept strictly
/// separate from the physical-RAM `folio_pool` `clean_limit` (which can reach
/// 2 GiB on 32 GiB machines).
const WHOLE_CLEAN_LIMIT: usize = 48 * 1024 * 1024;
const WHOLE_CLEAN_TARGET: usize = 32 * 1024 * 1024;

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
    let mut clean_hits = 0u64;
    let mut dirty_hits = 0u64;
    let mut misses = 0u64;
    for s in &CPU_STATS {
        clean_hits = clean_hits.wrapping_add(s.clean_hits.load(Ordering::Relaxed));
        dirty_hits = dirty_hits.wrapping_add(s.dirty_hits.load(Ordering::Relaxed));
        misses = misses.wrapping_add(s.misses.load(Ordering::Relaxed));
    }
    Stats {
        clean_hits,
        dirty_hits,
        misses,
        writeback_plans: STAT_WB_PLANS.load(Ordering::Relaxed),
        writeback_bytes: STAT_WB_BYTES.load(Ordering::Relaxed),
        dirty_bytes: DIRTY_BYTES.load(Ordering::Relaxed),
        clean_bytes: CLEAN_BYTES.load(Ordering::Relaxed),
    }
}

/// Compute memory-aware writeback & clean page cache policy for this machine.
/// Clean folios are backed by page-backed `folio_pool` physical frames (zero
/// kernel heap usage) once `folio_pool::init` runs, so large-RAM machines can
/// retain hot working sets of multi-hundred-MiB files (databases, archives,
/// shared libraries) without pressuring the kernel heap.
#[inline]
pub fn policy() -> Policy {
    let cached = CACHED_HEAP_CAP.load(Ordering::Relaxed);
    let heap = if cached == 0 || (POLICY_SAMPLE_COUNT.fetch_add(1, Ordering::Relaxed) & 255) == 0 {
        let h = crate::HEAP.capacity_bytes();
        CACHED_HEAP_CAP.store(h, Ordering::Relaxed);
        h
    } else {
        cached
    };
    let bg_threshold = (heap / 3).clamp(4 * 1024 * 1024, 192 * 1024 * 1024);
    let hard_limit = (heap / 2)
        .clamp(16 * 1024 * 1024, DEFAULT_HARD_LIMIT * 2)
        .max(bg_threshold);
    const FOLIO_CLEAN_MAX: usize = 4 * 1024 * 1024 * 1024;
    let clean_limit = match crate::folio_pool::physical_memory_bytes() {
        Some(phys) if phys >= 1024 * 1024 * 1024 => {
            ((phys / 12) as usize).clamp(DEFAULT_CLEAN_LIMIT, FOLIO_CLEAN_MAX)
        }
        _ => (heap / 4).clamp(16 * 1024 * 1024, DEFAULT_CLEAN_LIMIT),
    };
    let clean_target = (clean_limit * 3) / 4;
    let per_inode_pass_bytes = (heap / 8).clamp(DEFAULT_PER_INODE_PASS_BYTES, 64 * 1024 * 1024);
    Policy {
        bg_threshold,
        hard_limit,
        clean_limit,
        clean_target,
        dirty_expire_ns: DEFAULT_DIRTY_EXPIRE_NS,
        writeback_interval_ns: DEFAULT_WRITEBACK_INTERVAL_NS,
        per_inode_pass_bytes,
    }
}

#[inline]
fn apply_delta_prev(counter: &AtomicUsize, delta: isize) -> (usize, usize) {
    if delta > 0 {
        let prev = counter.fetch_add(delta as usize, Ordering::Release);
        (prev, prev.saturating_add(delta as usize))
    } else if delta < 0 {
        let sub = (-delta) as usize;
        let prev = counter
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some(cur.saturating_sub(sub))
            })
            .unwrap_or_else(|cur| cur);
        (prev, prev.saturating_sub(sub))
    } else {
        let cur = counter.load(Ordering::Relaxed);
        (cur, cur)
    }
}

#[inline]
fn apply_delta(counter: &AtomicUsize, delta: isize) {
    let _ = apply_delta_prev(counter, delta);
}

#[inline]
fn should_wake_for_dirty(prev_dirty: usize, new_dirty: usize, bg_threshold: usize) -> bool {
    if new_dirty < bg_threshold {
        return false;
    }
    if prev_dirty < bg_threshold {
        return true;
    }
    // Wake once per 4 MiB writeback pass boundary rather than every 64 KiB write.
    const WAKE_STRIDE: usize = 4 * 1024 * 1024;
    (prev_dirty / WAKE_STRIDE) != (new_dirty / WAKE_STRIDE)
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

pub fn has_failed_writeback(mount: u64) -> bool {
    SHARDS.iter().any(|shard| shard.read().has_failed_writeback(mount))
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
            .read()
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
        let removed = SHARDS[idx].write().evict_one_clean();
        if removed == 0 {
            empty_streak += 1;
        } else {
            empty_streak = 0;
            apply_delta(&CLEAN_BYTES, -(removed as isize));
        }
    }
}

/// Non-blocking clean page-cache reclaim invoked under physical memory pressure
/// (e.g. from `frame_owner::Frames::allocate` on `OutOfMemory`). Uses `try_write`
/// on each shard so it can never deadlock even if the caller already holds a
/// shard lock or was invoked nested inside another cache path.
pub fn reclaim_clean_pages(target_bytes: usize) -> usize {
    if target_bytes == 0 || CLEAN_BYTES.load(Ordering::Relaxed) == 0 {
        return 0;
    }
    let mut reclaimed = 0usize;
    let mut empty_streak = 0usize;
    let mut steps = 0usize;
    let max_steps = NUM_SHARDS * 64;
    while reclaimed < target_bytes && empty_streak < NUM_SHARDS && steps < max_steps {
        steps += 1;
        let idx = EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let Some(mut shard) = SHARDS[idx].try_write() else {
            empty_streak += 1;
            continue;
        };
        let removed = shard.evict_one_clean();
        drop(shard);
        if removed == 0 {
            empty_streak += 1;
        } else {
            empty_streak = 0;
            reclaimed = reclaimed.saturating_add(removed);
            apply_delta(&CLEAN_BYTES, -(removed as isize));
        }
    }
    reclaimed
}

fn evict_whole_clean_if_needed() {
    if WHOLE_CLEAN_BYTES.load(Ordering::Relaxed) <= WHOLE_CLEAN_LIMIT {
        return;
    }
    let mut empty_streak = 0usize;
    while WHOLE_CLEAN_BYTES.load(Ordering::Relaxed) > WHOLE_CLEAN_TARGET
        && empty_streak < NUM_SHARDS
    {
        let idx = WHOLE_CLEAN_EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let removed = SHARDS[idx].write().evict_one_whole_clean();
        if removed == 0 {
            empty_streak += 1;
        } else {
            empty_streak = 0;
            apply_delta(&CLEAN_BYTES, -(removed as isize));
            apply_delta(&WHOLE_CLEAN_BYTES, -(removed as isize));
        }
    }
    if empty_streak >= NUM_SHARDS {
        WHOLE_CLEAN_BYTES.store(0, Ordering::Release);
    }
}

#[allow(dead_code)]
pub fn on_open(key: InodeKey) {
    let (key, mut shard) = write_shard_resolved(key);
    shard.on_open(key);
}

#[allow(dead_code)]
pub fn on_open_with_gen(key: InodeKey, ext4_gen: Option<u32>) {
    let _ = on_open_with_gen_errseq(key, ext4_gen);
}

pub fn on_open_with_gen_errseq(key: InodeKey, ext4_gen: Option<u32>) -> u32 {
    // A virtual inode carries a placeholder generation, never a real on-disk
    // ext4 generation. If it was concurrently materialized and rekeyed to its
    // real inode with a real `ext4_gen`, passing the placeholder generation
    // through `write_shard_resolved` would falsely trigger inode-reuse eviction
    // and discard all dirty data!
    let effective_gen = if is_virtual_inode(key.inode) {
        None
    } else {
        ext4_gen
    };
    {
        let (rkey, shard) = read_shard_resolved(key);
        if shard.try_on_open_shared(rkey, effective_gen) {
            return shard.errseq_snapshot(rkey);
        }
    }
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let gen_before = shard.inode_generation(key);
    let (dd, cd) = shard.on_open_with_gen(key, effective_gen);
    let now_dirty = shard.is_dirty(key);
    let errseq = shard.errseq_snapshot(key);
    if dd != 0 || cd != 0 || shard.inode_generation(key) != gen_before {
        bump_clean_inval_epoch_for(key);
    }
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    errseq
}

pub fn seed_known_size(key: InodeKey, disk_size: u64) {
    let (key, mut shard) = write_shard_resolved(key);
    shard.seed_known_size(key, disk_size);
}

pub fn on_close(key: InodeKey) -> bool {
    {
        let (rkey, shard) = read_shard_resolved(key);
        if shard.try_on_close_shared(rkey) {
            return false;
        }
    }
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd, reaped) = shard.on_close_with_reap(key);
    let now_dirty = shard.is_dirty(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    reaped
}

pub fn has_open_handles(key: InodeKey) -> bool {
    let (key, shard) = read_shard_resolved(key);
    shard.has_open_handles(key)
}

pub fn inode_generation(key: InodeKey) -> u64 {
    let (key, shard) = read_shard_resolved(key);
    shard.inode_generation(key)
}

#[inline]
pub fn shard_seq(shard: usize) -> u64 {
    SHARDS[shard & (NUM_SHARDS - 1)].seq()
}

pub fn stat_overlay(key: InodeKey) -> InodeStatOverlay {
    if !is_virtual_inode(key.inode)
        && !has_any_pending()
        && SHARD_INVAL_EPOCHS[key.shard_index()].load(Ordering::Acquire) == 1
    {
        return InodeStatOverlay::default();
    }
    let (key, shard) = read_shard_resolved(key);
    shard.stat_overlay(key)
}

/// Fused single-lock read-only open probe: fetches `stat_overlay`, checks
/// `has_prefix_cached`, and (when `prefix_cached` holds and `expected_fc_gen`
/// matches or is omitted) increments `open_handles` via `try_on_open_shared`
/// in the same shared shard read lock, returning `Some(errseq)` when opened.
pub fn stat_overlay_prefix_and_try_open(
    key: InodeKey,
    disk_size: u64,
    ext4_gen: Option<u32>,
    expected_fc_gen: Option<u64>,
) -> (InodeStatOverlay, bool, Option<u32>) {
    let effective_gen = if is_virtual_inode(key.inode) {
        None
    } else {
        ext4_gen
    };
    let (rkey, shard) = read_shard_resolved(key);
    let ov = shard.stat_overlay(rkey);
    let eff = if ov.pending {
        ov.logical_size.unwrap_or(disk_size)
    } else {
        disk_size
    };
    let cached = eff == 0 || shard.has_prefix_cached(rkey, eff);
    let gen_ok = ov.pending || expected_fc_gen.is_none_or(|g| ov.generation == g);
    let opened_errseq = if cached && gen_ok && shard.try_on_open_shared(rkey, effective_gen) {
        Some(shard.errseq_snapshot(rkey))
    } else {
        None
    };
    (ov, cached, opened_errseq)
}

pub fn known_logical_size(key: InodeKey) -> Option<u64> {
    if !has_any_pending() {
        return None;
    }
    let (key, shard) = read_shard_resolved(key);
    shard.known_logical_size(key)
}

pub fn effective_size(key: InodeKey, disk_size: u64) -> u64 {
    if !has_any_pending() {
        return disk_size;
    }
    let (key, shard) = read_shard_resolved(key);
    shard.effective_size(key, disk_size)
}

pub fn is_dirty(key: InodeKey) -> bool {
    if !has_any_dirty() {
        return false;
    }
    let (key, shard) = read_shard_resolved(key);
    shard.is_dirty(key)
}

pub fn is_writeback_in_flight(key: InodeKey) -> bool {
    if IN_FLIGHT_INODES.load(Ordering::Acquire) == 0 {
        return false;
    }
    let (key, shard) = read_shard_resolved(key);
    shard.is_writeback_in_flight(key)
}

#[allow(dead_code)]
pub fn has_prefix_cached(key: InodeKey, size: u64) -> bool {
    if size == 0 {
        return true;
    }
    let (key, shard) = read_shard_resolved(key);
    shard.has_prefix_cached(key, size)
}

pub fn try_read(key: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
    let (key, shard) = read_shard_resolved(key);
    let res = shard.try_read(key, offset, dst);
    drop(shard);
    let slot = &CPU_STATS[cpu_stat_slot()];
    if res.hit {
        if res.has_dirty {
            slot.dirty_hits.fetch_add(1, Ordering::Relaxed);
        } else {
            slot.clean_hits.fetch_add(1, Ordering::Relaxed);
        }
    } else {
        slot.misses.fetch_add(1, Ordering::Relaxed);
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
    let (key, shard) = read_shard_resolved(key);
    shard.finish_read_miss(key, offset, dst, disk_got, expected_gen)
}

pub fn try_get_whole_clean(key: InodeKey) -> Option<(Arc<Vec<u8>>, u64)> {
    let (key, shard) = read_shard_resolved(key);
    let found = shard.try_get_whole_clean(key);
    drop(shard);
    if found.is_some() {
        CPU_STATS[cpu_stat_slot()].clean_hits.fetch_add(1, Ordering::Relaxed);
    }
    found
}

/// Zero-copy borrow of a single cached clean 64 KiB folio (`Arc` clone, no
/// `memcpy`). Callers (`ext4_native`, `win64_runtime`, browser loader) can
/// read directly from the shared `FolioBytes` (heap or page-backed `FolioBuf`).
#[allow(dead_code)]
pub fn try_get_clean_folio(key: InodeKey, folio_idx: u64) -> Option<(FolioBytes, u64)> {
    let (key, shard) = read_shard_resolved(key);
    let found = shard.try_get_clean_folio(key, folio_idx);
    drop(shard);
    if found.is_some() {
        CPU_STATS[cpu_stat_slot()].clean_hits.fetch_add(1, Ordering::Relaxed);
    }
    found
}

/// Zero-copy batch borrow of up to `out.len()` contiguous clean 64 KiB folios
/// under a single shard read lock.
pub fn try_get_clean_folios_batch(
    key: InodeKey,
    start_idx: u64,
    out: &mut [Option<FolioBytes>],
) -> usize {
    let (key, shard) = read_shard_resolved(key);
    let count = shard.try_get_clean_folios_batch(key, start_idx, out);
    drop(shard);
    if count > 0 {
        CPU_STATS[cpu_stat_slot()]
            .clean_hits
            .fetch_add(count as u64, Ordering::Relaxed);
    }
    count
}

#[inline]
fn heap_clean_budget_allows(add_bytes: usize) -> bool {
    let cap = crate::HEAP.capacity_bytes();
    let used = crate::HEAP.used_bytes();
    used.saturating_add(add_bytes) <= (cap / 8).saturating_mul(5)
}

pub fn put_whole_clean_if_gen(key: InodeKey, bytes: Arc<Vec<u8>>, expected_gen: u64) {
    if !heap_clean_budget_allows(bytes.len()) {
        return;
    }
    let (key, mut shard) = write_shard_resolved(key);
    let cd = shard.put_whole_clean_if_gen(key, bytes, expected_gen);
    drop(shard);
    apply_delta(&CLEAN_BYTES, cd);
    apply_delta(&WHOLE_CLEAN_BYTES, cd);
    if cd > 0 {
        evict_whole_clean_if_needed();
        evict_clean_if_needed();
    }
}

pub fn put_clean_folio_if_gen(
    key: InodeKey,
    folio_idx: u64,
    bytes: Arc<Vec<u8>>,
    expected_gen: u64,
) {
    if !heap_clean_budget_allows(bytes.len()) {
        return;
    }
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
    let (key, mut shard) = write_shard_resolved(key);
    let cd = shard.put_clean_folio_bytes_if_gen(key, folio_idx, bytes, expected_gen);
    drop(shard);
    apply_delta(&CLEAN_BYTES, cd);
    if cd > 0 {
        evict_clean_if_needed();
    }
}

/// Insert up to `folios.len()` contiguous clean folios under a single shard
/// write lock (amortizing lock, atomic counter, and eviction checks across a
/// full 1 MiB readahead fill). Returns the number of folios inserted.
pub fn put_clean_folios_batch_if_gen(
    key: InodeKey,
    start_folio_idx: u64,
    folios: &mut [Option<FolioBytes>],
    expected_gen: u64,
) -> usize {
    let (key, mut shard) = write_shard_resolved(key);
    let (cd, inserted) = shard.put_clean_folios_batch_if_gen(key, start_folio_idx, folios, expected_gen);
    drop(shard);
    if cd != 0 {
        apply_delta(&CLEAN_BYTES, cd);
        if cd > 0 {
            evict_clean_if_needed();
        }
    }
    inserted
}

// Buffered-write staging entrypoints (verified by aluminos_filesystem::page_cache W1-W8).
#[allow(dead_code)]
pub fn stage_write(key: InodeKey, offset: u64, data: &[u8], disk_size: Option<u64>, now_ns: u64) {
    let _ = stage_write_timed(key, offset, data, disk_size, now_ns, 0, 0);
}

/// Stage a positional write into the dirty page cache with its wall-clock
/// timestamp. Returns `true` when the ext4 owner should be woken (first dirty
/// inode transition or background watermark crossed).
pub fn stage_write_timed(
    key: InodeKey,
    offset: u64,
    data: &[u8],
    disk_size: Option<u64>,
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
) -> bool {
    let (key, mut shard) = write_shard_resolved(key);
    maybe_seed_1m_buf(&mut shard);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.stage_write_timed_with_alloc(
        key,
        offset,
        data,
        disk_size,
        now_ns,
        mtime_secs,
        mtime_nanos,
        Some(crate::folio_pool::alloc_dirty_buf),
    );
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    let (prev_dirty, new_dirty) = apply_delta_prev(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    let became_dirty = track_dirty_inode(was_dirty, now_dirty);
    became_dirty || should_wake_for_dirty(prev_dirty, new_dirty, policy().bg_threshold)
}

/// Fast single-lock positional write when the inode's logical size is already
/// known in the shard. Returns `None` on first write to an uncached inode so
/// the caller can query `disk_size` once and fall back to `stage_write_timed`.
pub fn stage_write_if_known(
    key: InodeKey,
    offset: u64,
    data: &[u8],
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
) -> Option<bool> {
    let (key, mut shard) = write_shard_resolved(key);
    let known = shard.known_logical_size(key)?;
    maybe_seed_1m_buf(&mut shard);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.stage_write_timed_with_alloc(
        key,
        offset,
        data,
        Some(known),
        now_ns,
        mtime_secs,
        mtime_nanos,
        Some(crate::folio_pool::alloc_dirty_buf),
    );
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    let (prev_dirty, new_dirty) = apply_delta_prev(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    let became_dirty = track_dirty_inode(was_dirty, now_dirty);
    Some(became_dirty || should_wake_for_dirty(prev_dirty, new_dirty, policy().bg_threshold))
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
    let (key, mut shard) = write_shard_resolved(key);
    maybe_seed_1m_buf(&mut shard);
    let was_dirty = shard.is_dirty(key);
    let (next, dd, cd) = shard.stage_append_with_alloc(
        key,
        data,
        disk_size,
        now_ns,
        mtime_secs,
        mtime_nanos,
        max_file_size,
        Some(crate::folio_pool::alloc_dirty_buf),
    )?;
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    let (prev_dirty, new_dirty) = apply_delta_prev(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
    let became_dirty = track_dirty_inode(was_dirty, now_dirty);
    Some((next, became_dirty || should_wake_for_dirty(prev_dirty, new_dirty, policy().bg_threshold)))
}

pub fn truncate(key: InodeKey, new_size: u64, now_ns: u64) {
    resize(key, |shard, key| shard.truncate(key, new_size, now_ns));
}

pub fn trim_dirty_tail(key: InodeKey, new_size: u64) {
    resize(key, |shard, key| shard.trim_dirty_tail(key, new_size));
}

fn resize(key: InodeKey, change: impl FnOnce(&mut FileCacheShard, InodeKey) -> (isize, isize)) {
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = change(&mut shard, key);
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn mark_unlinked(key: InodeKey) {
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.mark_unlinked(key);
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn is_unlinked(key: InodeKey) -> bool {
    let (key, shard) = read_shard_resolved(key);
    shard.is_unlinked(key)
}

pub fn mark_unlinked_if_gen(key: InodeKey, expected_gen: u32) {
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.mark_unlinked_if_gen(key, expected_gen);
    let now_dirty = shard.is_dirty(key);
    if dd != 0 || cd != 0 {
        bump_clean_inval_epoch_for(key);
    }
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn discard(key: InodeKey) {
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.discard(key);
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

pub fn discard_for_new_inode(key: InodeKey, ext4_gen: u32) {
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let (dd, cd) = shard.discard_for_new_inode(key, ext4_gen);
    let now_dirty = shard.is_dirty(key);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, dd);
    apply_delta(&CLEAN_BYTES, cd);
}

#[allow(dead_code)]
pub fn on_write_through(key: InodeKey, offset: u64, len: usize) {
    let (key, mut shard) = write_shard_resolved(key);
    let cd = shard.on_write_through(key, offset, len);
    bump_clean_inval_epoch_for(key);
    drop(shard);
    apply_delta(&CLEAN_BYTES, cd);
}

pub use aluminos_filesystem::page_cache::Drain;

pub fn take_inode_plan(key: InodeKey) -> Option<WritebackPlan> {
    match drain_step(key) {
        Drain::Flush(plan) => Some(plan),
        _ => None,
    }
}

pub fn drain_step(key: InodeKey) -> Drain {
    let pol = policy();
    let (key, mut shard) = write_shard_resolved(key);
    let was_dirty = shard.is_dirty(key);
    let step = shard.drain_step(key, pol.per_inode_pass_bytes);
    let Drain::Flush(plan) = &step else { return step; };
    let taken = plan.taken_bytes;
    let now_dirty = shard.is_dirty(key);
    // Increment IN_FLIGHT_INODES before releasing the shard lock so concurrent
    // readers/stat callers can never observe a gap where both dirty and
    // in-flight counters appear zero while writeback is active.
    IN_FLIGHT_INODES.fetch_add(1, Ordering::AcqRel);
    drop(shard);
    track_dirty_inode(was_dirty, now_dirty);
    apply_delta(&DIRTY_BYTES, -(taken as isize));
    STAT_WB_PLANS.fetch_add(1, Ordering::Relaxed);
    STAT_WB_BYTES.fetch_add(taken as u64, Ordering::Relaxed);
    step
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
            let mut shard = SHARDS[idx].write();
            if let Some((plan, taken)) =
                shard.take_eligible_plan_capped(Some(mount), now_ns, force_all, bg_active, &pol, remaining_bytes)
            {
                let still_dirty = shard.is_dirty(plan.key);
                IN_FLIGHT_INODES.fetch_add(1, Ordering::AcqRel);
                drop(shard);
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
    finish_writeback_and_recycle(key, result, Vec::new());
}

pub fn finish_writeback_and_recycle(
    key: InodeKey,
    result: Result<(), FsError>,
    runs: Vec<(u64, FolioBytes)>,
) {
    let allow_promote = CLEAN_BYTES.load(Ordering::Relaxed) < policy().clean_limit;
    let mut shard = SHARDS[key.shard_index()].write();
    let was_dirty = shard.is_dirty(key);
    let outcome = shard.finish_writeback_and_promote(key, result, allow_promote);
    track_dirty_inode(was_dirty, shard.is_dirty(key));
    apply_delta(&DIRTY_BYTES, outcome.restored_bytes as isize);
    // Update the single inode's icache entry (or invalidate it on error/still-dirty)
    // and bump `writeback_seq` while still holding the file_cache shard lock, so no
    // concurrent `stat()` can observe `!pending` with a stale pre-writeback size
    // without wiping unrelated inodes via `icache_epoch`.
    crate::vfs_cache::on_writeback_complete(
        key.mount,
        key.inode,
        outcome.committed_size,
        outcome.generation,
    );
    let mut overflow = Vec::new();
    if !runs.is_empty() {
        shard.recycle_writeback_runs_with_overflow(runs, &mut overflow, MAX_GLOBAL_1M_BUFS);
    }
    drop(shard);
    if !overflow.is_empty() {
        let mut pool = GLOBAL_1M_BUFS.lock();
        let avail = MAX_GLOBAL_1M_BUFS.saturating_sub(pool.len());
        for buf in overflow.into_iter().take(avail) {
            if pool.try_reserve(1).is_err() {
                break;
            }
            pool.push(buf);
        }
    }
    if outcome.was_in_flight {
        let _ = IN_FLIGHT_INODES.try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
            Some(cur.saturating_sub(1))
        });
    }
    if outcome.clean_delta != 0 {
        apply_delta(&CLEAN_BYTES, outcome.clean_delta);
        if outcome.clean_delta > 0 {
            evict_clean_if_needed();
        }
    }
}

#[allow(dead_code)]
pub fn errseq_snapshot(key: InodeKey) -> u32 {
    let (key, shard) = read_shard_resolved(key);
    shard.errseq_snapshot(key)
}

pub fn check_errseq(key: InodeKey, seen: u32) -> Option<(u32, FsError)> {
    let (key, shard) = read_shard_resolved(key);
    shard.check_errseq(key, seen)
}
