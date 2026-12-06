#![forbid(unsafe_code)]
//! Parallel 64-way sharded kernel VFS cache (dcache, icache, dircache).
//!
//! Uses 64 cache-line-aligned `spin::RwLock` shards per table so concurrent
//! `stat`, `lstat`, `fstat`, path walks, and `readdir` snapshots scale in
//! parallel across all CPUs with zero `ext4_owner` IPC on cache hits.
//!
//! Callers MUST hold an interrupt mask (`crate::ext4_channel::Mask`) when
//! calling into this module so spinlocks and heap allocations never deadlock
//! against local IRQs. Only one shard lock is ever held at a time (strictly
//! deadlock-free).
extern crate alloc;

use alloc::sync::Arc;
pub use aluminos_filesystem::vfs_cache::{
    CachedDirEntry, CompactName, DcacheValue, EntryKind, ResolveOutcome,
};
use aluminos_filesystem::vfs_cache::{
    CachedMetadata, CachedTimestamp, DEFAULT_DIRCACHE_MAX_BYTES, DcacheLookup, DcacheShard,
    DirCacheShard, IcacheHit, IcacheShard, NUM_SHARDS, VfsInodeKey, dcache_shard_index,
    resolve_parent_with, resolve_path_with,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::RwLock;

/// Ext4 root directory inode number.
pub const EXT4_ROOT_INODE: u32 = 2;

#[repr(align(64))]
struct AlignedRwLock<T>(RwLock<T>);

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
    #[cfg(not(test))]
    _mask: crate::arch::runtime::LocalMask,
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
        Self(RwLock::new(value))
    }

    #[inline]
    fn read(&self) -> MaskedReadGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.0.read();
        MaskedReadGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }

    #[inline]
    fn write(&self) -> MaskedWriteGuard<'_, T> {
        #[cfg(not(test))]
        let _mask = crate::arch::runtime::LocalMask::new();
        let guard = self.0.write();
        MaskedWriteGuard {
            guard,
            #[cfg(not(test))]
            _mask,
        }
    }
}

static DCACHE: [AlignedRwLock<DcacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(DcacheShard::new()) }; NUM_SHARDS];
static ICACHE: [AlignedRwLock<IcacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(IcacheShard::new()) }; NUM_SHARDS];
static DIRCACHE: [AlignedRwLock<DirCacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(DirCacheShard::new()) }; NUM_SHARDS];

static NAMESPACE_GEN: AtomicU64 = AtomicU64::new(1);
static ICACHE_EPOCH: AtomicU64 = AtomicU64::new(1);
static DIRCACHE_BYTES: AtomicUsize = AtomicUsize::new(0);
static DIRCACHE_EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);

static STAT_DCACHE_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_DCACHE_NEG_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_DCACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_ICACHE_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_ICACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static STAT_DIRCACHE_HITS: AtomicU64 = AtomicU64::new(0);
static STAT_DIRCACHE_MISSES: AtomicU64 = AtomicU64::new(0);

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub dcache_hits: u64,
    pub dcache_neg_hits: u64,
    pub dcache_misses: u64,
    pub icache_hits: u64,
    pub icache_misses: u64,
    pub dircache_hits: u64,
    pub dircache_misses: u64,
    pub dircache_bytes: usize,
}

#[allow(dead_code)]
#[inline]
pub fn stats() -> Stats {
    Stats {
        dcache_hits: STAT_DCACHE_HITS.load(Ordering::Relaxed),
        dcache_neg_hits: STAT_DCACHE_NEG_HITS.load(Ordering::Relaxed),
        dcache_misses: STAT_DCACHE_MISSES.load(Ordering::Relaxed),
        icache_hits: STAT_ICACHE_HITS.load(Ordering::Relaxed),
        icache_misses: STAT_ICACHE_MISSES.load(Ordering::Relaxed),
        dircache_hits: STAT_DIRCACHE_HITS.load(Ordering::Relaxed),
        dircache_misses: STAT_DIRCACHE_MISSES.load(Ordering::Relaxed),
        dircache_bytes: DIRCACHE_BYTES.load(Ordering::Relaxed),
    }
}

#[inline]
pub fn to_cached_metadata(src: aluminos_ext4::Metadata) -> CachedMetadata {
    let ts = |t: aluminos_ext4::Timestamp| CachedTimestamp {
        seconds: t.seconds,
        nanoseconds: t.nanoseconds,
    };
    CachedMetadata {
        inode: src.inode,
        generation: src.generation,
        mode: src.mode,
        uid: src.uid,
        gid: src.gid,
        links: src.links,
        size: src.size,
        sectors: src.sectors,
        accessed: ts(src.accessed),
        modified: ts(src.modified),
        changed: ts(src.changed),
        created: src.created.map(ts),
    }
}

#[inline]
pub fn from_cached_metadata(src: CachedMetadata) -> aluminos_ext4::Metadata {
    let ts = |t: CachedTimestamp| aluminos_ext4::Timestamp {
        seconds: t.seconds,
        nanoseconds: t.nanoseconds,
    };
    aluminos_ext4::Metadata {
        inode: src.inode,
        generation: src.generation,
        mode: src.mode,
        uid: src.uid,
        gid: src.gid,
        links: src.links,
        size: src.size,
        sectors: src.sectors,
        accessed: ts(src.accessed),
        modified: ts(src.modified),
        changed: ts(src.changed),
        created: src.created.map(ts),
    }
}

#[inline]
fn dircache_budget() -> usize {
    let heap = crate::HEAP.capacity_bytes();
    (heap / 32).clamp(1024 * 1024, DEFAULT_DIRCACHE_MAX_BYTES)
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

fn evict_dircache_if_needed() {
    let limit = dircache_budget();
    if DIRCACHE_BYTES.load(Ordering::Relaxed) <= limit {
        return;
    }
    let target = (limit * 3) / 4;
    let mut empty_streak = 0usize;
    while DIRCACHE_BYTES.load(Ordering::Relaxed) > target && empty_streak < NUM_SHARDS {
        let idx = DIRCACHE_EVICT_CURSOR.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
        let freed = DIRCACHE[idx].write().evict_one();
        if freed == 0 {
            empty_streak += 1;
        } else {
            empty_streak = 0;
            apply_delta(&DIRCACHE_BYTES, -(freed as isize));
        }
    }
}

#[inline]
pub fn namespace_gen() -> u64 {
    NAMESPACE_GEN.load(Ordering::Acquire)
}

#[inline]
pub fn bump_namespace_gen() -> u64 {
    NAMESPACE_GEN.fetch_add(1, Ordering::AcqRel)
}

#[inline]
pub fn icache_epoch() -> u64 {
    ICACHE_EPOCH.load(Ordering::Acquire)
}

#[inline]
pub fn bump_icache_epoch() -> u64 {
    ICACHE_EPOCH.fetch_add(1, Ordering::AcqRel)
}

/// Walk cached path components + check ext4 DAC permissions on client CPU
/// using only shared `RwLock::read()` locks (one shard at a time).
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_metadata(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
) -> ResolveOutcome {
    let ns_gen = namespace_gen();
    let epoch = icache_epoch();
    resolve_path_with(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        ns_gen,
        |m, parent, name, fol, u, g, gen_now| {
            let idx = dcache_shard_index(m, parent, name);
            let res = DCACHE[idx].read().get(m, parent, name, fol, u, g, gen_now);
            match res {
                DcacheLookup::HitPositive { .. } => {
                    STAT_DCACHE_HITS.fetch_add(1, Ordering::Relaxed);
                }
                DcacheLookup::HitNegative => {
                    STAT_DCACHE_NEG_HITS.fetch_add(1, Ordering::Relaxed);
                }
                DcacheLookup::Miss => {
                    STAT_DCACHE_MISSES.fetch_add(1, Ordering::Relaxed);
                }
            }
            res
        },
        |key| {
            let res = ICACHE[key.shard_index()].read().get(key, epoch);
            if res.is_some() {
                STAT_ICACHE_HITS.fetch_add(1, Ordering::Relaxed);
            } else {
                STAT_ICACHE_MISSES.fetch_add(1, Ordering::Relaxed);
            }
            res
        },
    )
}

/// Walk intermediate directories in cache to determine `(parent_inode, last_name)`
/// for populating `dcache` after a backend lookup miss.
pub fn resolve_parent<'a>(
    mount: u64,
    start_inode: u32,
    path: &'a str,
    absolute: bool,
    follow_intermediate: bool,
    uid: u32,
    gid: u32,
) -> Option<(u32, &'a str)> {
    let ns_gen = namespace_gen();
    let epoch = icache_epoch();
    resolve_parent_with(
        mount,
        start_inode,
        path,
        absolute,
        follow_intermediate,
        uid,
        gid,
        ns_gen,
        |m, parent, name, fol, u, g, gen_now| {
            let idx = dcache_shard_index(m, parent, name);
            DCACHE[idx].read().get(m, parent, name, fol, u, g, gen_now)
        },
        |key| ICACHE[key.shard_index()].read().get(key, epoch),
    )
}

#[inline]
pub fn get_inode(mount: u64, inode: u32) -> Option<IcacheHit> {
    let key = VfsInodeKey::new(mount, inode);
    let epoch = icache_epoch();
    let res = ICACHE[key.shard_index()].read().get(key, epoch);
    if res.is_some() {
        STAT_ICACHE_HITS.fetch_add(1, Ordering::Relaxed);
    } else {
        STAT_ICACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    }
    res
}

pub fn put_inode_if_gen(
    mount: u64,
    meta: aluminos_ext4::Metadata,
    file_cache_gen: u64,
    expected_ns_gen: u64,
    expected_epoch: u64,
) {
    let key = VfsInodeKey::new(mount, meta.inode);
    let mut shard = ICACHE[key.shard_index()].write();
    let cur_ns = namespace_gen();
    let cur_ep = icache_epoch();
    shard.put_if_gen(
        key,
        to_cached_metadata(meta),
        file_cache_gen,
        expected_ns_gen,
        cur_ns,
        expected_epoch,
        cur_ep,
    );
}

pub fn put_dentry_if_gen(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    value: DcacheValue,
    expected_ns_gen: u64,
) {
    let idx = dcache_shard_index(mount, parent_inode, name);
    let mut shard = DCACHE[idx].write();
    let cur_ns = namespace_gen();
    shard.put_if_gen(mount, parent_inode, name, value, expected_ns_gen, cur_ns);
}

pub fn invalidate_dentry(mount: u64, parent_inode: u32, name: &[u8]) {
    let idx = dcache_shard_index(mount, parent_inode, name);
    DCACHE[idx].write().invalidate(mount, parent_inode, name);
}

pub fn invalidate_inode(mount: u64, inode: u32) {
    let key = VfsInodeKey::new(mount, inode);
    ICACHE[key.shard_index()].write().invalidate(key);
}

pub fn on_writeback_complete(mount: u64, inode: u32) {
    bump_icache_epoch();
    invalidate_inode(mount, inode);
}

pub fn invalidate_dir_stat(mount: u64, inode: u32) {
    let key = VfsInodeKey::new(mount, inode);
    ICACHE[key.shard_index()].write().invalidate_dir_stat(key);
}

#[allow(dead_code)]
pub fn update_size(mount: u64, inode: u32, new_size: u64) {
    let key = VfsInodeKey::new(mount, inode);
    ICACHE[key.shard_index()].write().update_size(key, new_size);
}

pub fn get_dir(mount: u64, dir_inode: u32) -> Option<Arc<[CachedDirEntry]>> {
    let key = VfsInodeKey::new(mount, dir_inode);
    let res = DIRCACHE[key.shard_index()].read().get(key);
    if res.is_some() {
        STAT_DIRCACHE_HITS.fetch_add(1, Ordering::Relaxed);
    } else {
        STAT_DIRCACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    }
    res
}

pub fn put_dir_if_gen(
    mount: u64,
    dir_inode: u32,
    entries: Arc<[CachedDirEntry]>,
    expected_ns_gen: u64,
) {
    let key = VfsInodeKey::new(mount, dir_inode);
    let max_single = dircache_budget() / 2;
    let delta = {
        let mut shard = DIRCACHE[key.shard_index()].write();
        let cur_ns = namespace_gen();
        shard.put_if_gen(key, entries, expected_ns_gen, cur_ns, max_single)
    };
    apply_delta(&DIRCACHE_BYTES, delta);
    if delta > 0 {
        evict_dircache_if_needed();
    }
}

pub fn invalidate_dir(mount: u64, dir_inode: u32) {
    let key = VfsInodeKey::new(mount, dir_inode);
    let freed = DIRCACHE[key.shard_index()].write().invalidate(key);
    if freed > 0 {
        apply_delta(&DIRCACHE_BYTES, -(freed as isize));
    }
}

fn peek_authoritative(mount: u64, parent_inode: u32, name: &[u8]) -> Option<Option<u32>> {
    let idx = dcache_shard_index(mount, parent_inode, name);
    DCACHE[idx].read().peek_authoritative(mount, parent_inode, name)
}

/// Snapshot captured before a `remove` or `link` IPC so targeted inode
/// invalidation stays exact without over-flushing unrelated inodes.
#[derive(Clone, Copy)]
pub struct SinglePrep {
    ns_gen: u64,
    entry: Option<Option<u32>>,
}

/// Snapshot captured before a `rename` IPC.
#[derive(Clone, Copy)]
pub struct RenamePrep {
    ns_gen: u64,
    old_entry: Option<Option<u32>>,
    new_entry: Option<Option<u32>>,
}

/// Invalidate caches after creating a file, directory, or symlink inside `parent_inode`.
pub fn on_create(mount: u64, parent_inode: u32, name: &[u8], new_inode: Option<u32>) {
    bump_namespace_gen();
    invalidate_dentry(mount, parent_inode, name);
    invalidate_dir(mount, parent_inode);
    invalidate_dir_stat(mount, parent_inode);
    if let Some(ino) = new_inode {
        invalidate_inode(mount, ino);
    }
}

pub fn on_remove_prepare(mount: u64, parent_inode: u32, name: &[u8]) -> SinglePrep {
    let ns_gen = namespace_gen();
    let entry = peek_authoritative(mount, parent_inode, name);
    SinglePrep { ns_gen, entry }
}

pub fn on_remove_commit(mount: u64, parent_inode: u32, name: &[u8], prep: SinglePrep) {
    let prev_gen = bump_namespace_gen();
    invalidate_dentry(mount, parent_inode, name);
    invalidate_dir(mount, parent_inode);
    invalidate_dir_stat(mount, parent_inode);
    if prev_gen == prep.ns_gen {
        match prep.entry {
            Some(Some(child_inode)) => invalidate_inode(mount, child_inode),
            Some(None) => {}
            None => {
                bump_icache_epoch();
            }
        }
    } else {
        bump_icache_epoch();
    }
}

pub fn on_rename_prepare(
    mount: u64,
    src_parent: u32,
    old_name: &[u8],
    dst_parent: u32,
    new_name: &[u8],
) -> RenamePrep {
    let ns_gen = namespace_gen();
    let old_entry = peek_authoritative(mount, src_parent, old_name);
    let new_entry = peek_authoritative(mount, dst_parent, new_name);
    RenamePrep {
        ns_gen,
        old_entry,
        new_entry,
    }
}

pub fn on_rename_commit(
    mount: u64,
    src_parent: u32,
    old_name: &[u8],
    dst_parent: u32,
    new_name: &[u8],
    prep: RenamePrep,
) {
    let prev_gen = bump_namespace_gen();
    invalidate_dentry(mount, src_parent, old_name);
    invalidate_dentry(mount, dst_parent, new_name);
    invalidate_dir(mount, src_parent);
    if dst_parent != src_parent {
        invalidate_dir(mount, dst_parent);
    }
    invalidate_dir_stat(mount, src_parent);
    if dst_parent != src_parent {
        invalidate_dir_stat(mount, dst_parent);
    }
    if prev_gen == prep.ns_gen {
        match (prep.old_entry, prep.new_entry) {
            (Some(old_opt), Some(new_opt)) => {
                if let Some(ino) = old_opt {
                    invalidate_inode(mount, ino);
                }
                if let Some(ino) = new_opt {
                    invalidate_inode(mount, ino);
                }
            }
            _ => {
                bump_icache_epoch();
            }
        }
    } else {
        bump_icache_epoch();
    }
}

pub fn on_link_prepare(mount: u64, src_parent: u32, old_name: &[u8]) -> SinglePrep {
    let ns_gen = namespace_gen();
    let entry = peek_authoritative(mount, src_parent, old_name);
    SinglePrep { ns_gen, entry }
}

pub fn on_link_commit(mount: u64, dst_parent: u32, new_name: &[u8], prep: SinglePrep) {
    let prev_gen = bump_namespace_gen();
    invalidate_dentry(mount, dst_parent, new_name);
    invalidate_dir(mount, dst_parent);
    invalidate_dir_stat(mount, dst_parent);
    if prev_gen == prep.ns_gen {
        match prep.entry {
            Some(Some(target_inode)) => invalidate_inode(mount, target_inode),
            _ => {
                bump_icache_epoch();
            }
        }
    } else {
        bump_icache_epoch();
    }
}

pub fn on_chmod(mount: u64, inode: u32) {
    bump_namespace_gen();
    invalidate_inode(mount, inode);
}
