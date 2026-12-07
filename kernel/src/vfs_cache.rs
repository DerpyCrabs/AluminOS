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
use alloc::vec::Vec;
pub use aluminos_filesystem::vfs_cache::{
    CachedDirEntry, CompactName, DcacheValue, EntryKind, MAX_PENDING_NODES, MaterializeStep,
    MaterializeTarget, RemovedVirtual, ResolveOutcome, VfsPendingError,
};
use aluminos_filesystem::page_cache::is_virtual_inode;
use aluminos_filesystem::vfs_cache::{
    CachedMetadata, CachedTimestamp, DEFAULT_DIRCACHE_MAX_BYTES, DcacheLookup, DcacheShard,
    DirCacheShard, IcacheHit, IcacheShard, NUM_SHARDS, PendingNamespace, VfsInodeKey,
    dcache_shard_index, resolve_parent_with, resolve_path_traversal_with, resolve_path_with,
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
static PENDING_NS: AlignedRwLock<PendingNamespace> =
    AlignedRwLock::new(PendingNamespace::new());
static PENDING_COUNT: AtomicUsize = AtomicUsize::new(0);

static NAMESPACE_GEN: AtomicU64 = AtomicU64::new(1);
static ICACHE_EPOCH: AtomicU64 = AtomicU64::new(1);
static WRITEBACK_SEQ: AtomicU64 = AtomicU64::new(1);
static DIRCACHE_BYTES: AtomicUsize = AtomicUsize::new(0);
static DIRCACHE_EVICT_CURSOR: AtomicUsize = AtomicUsize::new(0);

const STAT_CPUS: usize = 64;

#[repr(align(64))]
struct CpuStats {
    dcache_hits: AtomicU64,
    dcache_neg_hits: AtomicU64,
    dcache_misses: AtomicU64,
    icache_hits: AtomicU64,
    icache_misses: AtomicU64,
    dircache_hits: AtomicU64,
    dircache_misses: AtomicU64,
}

impl CpuStats {
    const fn new() -> Self {
        Self {
            dcache_hits: AtomicU64::new(0),
            dcache_neg_hits: AtomicU64::new(0),
            dcache_misses: AtomicU64::new(0),
            icache_hits: AtomicU64::new(0),
            icache_misses: AtomicU64::new(0),
            dircache_hits: AtomicU64::new(0),
            dircache_misses: AtomicU64::new(0),
        }
    }
}

#[inline]
fn cpu_stats() -> &'static CpuStats {
    #[cfg(not(test))]
    let idx = crate::arch::runtime::current_cpu_index().unwrap_or(0) & (STAT_CPUS - 1);
    #[cfg(test)]
    let idx = 0usize;
    &CPU_STATS[idx]
}

static CPU_STATS: [CpuStats; STAT_CPUS] = [const { CpuStats::new() }; STAT_CPUS];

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
    let mut out = Stats {
        dircache_bytes: DIRCACHE_BYTES.load(Ordering::Relaxed),
        ..Stats::default()
    };
    for s in &CPU_STATS {
        out.dcache_hits = out.dcache_hits.wrapping_add(s.dcache_hits.load(Ordering::Relaxed));
        out.dcache_neg_hits = out.dcache_neg_hits.wrapping_add(s.dcache_neg_hits.load(Ordering::Relaxed));
        out.dcache_misses = out.dcache_misses.wrapping_add(s.dcache_misses.load(Ordering::Relaxed));
        out.icache_hits = out.icache_hits.wrapping_add(s.icache_hits.load(Ordering::Relaxed));
        out.icache_misses = out.icache_misses.wrapping_add(s.icache_misses.load(Ordering::Relaxed));
        out.dircache_hits = out.dircache_hits.wrapping_add(s.dircache_hits.load(Ordering::Relaxed));
        out.dircache_misses = out.dircache_misses.wrapping_add(s.dircache_misses.load(Ordering::Relaxed));
    }
    out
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

#[inline]
pub fn writeback_seq() -> u64 {
    WRITEBACK_SEQ.load(Ordering::Acquire)
}

#[inline]
pub fn bump_writeback_seq() -> u64 {
    WRITEBACK_SEQ.fetch_add(1, Ordering::AcqRel)
}

#[inline]
pub fn has_pending_namespace() -> bool {
    PENDING_COUNT.load(Ordering::Acquire) != 0
}

#[inline]
pub fn pending_namespace_count() -> usize {
    PENDING_COUNT.load(Ordering::Acquire)
}

#[inline]
pub fn has_linked_pending_nodes(mount: Option<u64>) -> bool {
    if !has_pending_namespace() {
        return false;
    }
    PENDING_NS.read().has_linked_nodes(mount)
}

#[inline]
pub fn resolve_live_inode(mount: u64, inode: u32) -> u32 {
    if !is_virtual_inode(inode) {
        return inode;
    }
    PENDING_NS.read().resolve_live_inode(mount, inode)
}

#[inline]
fn lookup_dcache_with_pending(
    m: u64,
    parent: u32,
    name: &[u8],
    fol: bool,
    u: u32,
    g: u32,
    gen_now: u64,
    has_pending: bool,
) -> DcacheLookup {
    let idx = dcache_shard_index(m, parent, name);
    let hit = DCACHE[idx].read().get(m, parent, name, fol, u, g, gen_now);
    if !matches!(hit, DcacheLookup::Miss) || !has_pending {
        return hit;
    }
    let ns = PENDING_NS.read();
    if let Some((vino, kind)) = ns.lookup_child(m, parent, name) {
        return DcacheLookup::HitPositive { inode: vino, kind };
    }
    let live_parent = ns.resolve_live_inode(m, parent);
    if is_virtual_inode(live_parent) {
        // Virtual directories have no on-disk children; absence in
        // PendingNamespace is authoritative NotFound.
        return DcacheLookup::HitNegative;
    }
    drop(ns);
    if live_parent != parent {
        let idx2 = dcache_shard_index(m, live_parent, name);
        return DCACHE[idx2]
            .read()
            .get(m, live_parent, name, fol, u, g, gen_now);
    }
    DcacheLookup::Miss
}

#[inline]
fn lookup_icache_with_pending(key: VfsInodeKey, epoch: u64) -> Option<IcacheHit> {
    if let Some(hit) = ICACHE[key.shard_index()].read().get(key, epoch) {
        return Some(hit);
    }
    if is_virtual_inode(key.inode) {
        let ns = PENDING_NS.read();
        if let Some(meta) = ns.get_meta(key.mount, key.inode) {
            return Some(IcacheHit {
                meta,
                meta_gen: 0,
                file_cache_gen: 0,
                stat_valid: true,
            });
        }
        let live = ns.resolve_live_inode(key.mount, key.inode);
        drop(ns);
        if !is_virtual_inode(live) {
            let real_key = VfsInodeKey::new(key.mount, live);
            return ICACHE[real_key.shard_index()].read().get(real_key, epoch);
        }
    }
    None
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
    let has_pending = has_pending_namespace();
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
            let res = lookup_dcache_with_pending(m, parent, name, fol, u, g, gen_now, has_pending);
            let cs = cpu_stats();
            match res {
                DcacheLookup::HitPositive { .. } => {
                    cs.dcache_hits.fetch_add(1, Ordering::Relaxed);
                }
                DcacheLookup::HitNegative => {
                    cs.dcache_neg_hits.fetch_add(1, Ordering::Relaxed);
                }
                DcacheLookup::Miss => {
                    cs.dcache_misses.fetch_add(1, Ordering::Relaxed);
                }
            }
            res
        },
        |key| {
            let res = lookup_icache_with_pending(key, epoch);
            let cs = cpu_stats();
            if res.is_some() {
                cs.icache_hits.fetch_add(1, Ordering::Relaxed);
            } else {
                cs.icache_misses.fetch_add(1, Ordering::Relaxed);
            }
            res
        },
    )
}

/// Walk cached path components for directory traversal identity `(inode, mode, uid, gid)`
/// without requiring terminal `stat_valid == true`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_traversal(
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
    let has_pending = has_pending_namespace();
    resolve_path_traversal_with(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        ns_gen,
        |m, parent, name, fol, u, g, gen_now| {
            lookup_dcache_with_pending(m, parent, name, fol, u, g, gen_now, has_pending)
        },
        |key| lookup_icache_with_pending(key, epoch),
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
    let has_pending = has_pending_namespace();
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
            lookup_dcache_with_pending(m, parent, name, fol, u, g, gen_now, has_pending)
        },
        |key| lookup_icache_with_pending(key, epoch),
    )
}

#[inline]
pub fn get_inode(mount: u64, inode: u32) -> Option<IcacheHit> {
    let key = VfsInodeKey::new(mount, inode);
    let epoch = icache_epoch();
    let res = lookup_icache_with_pending(key, epoch);
    let cs = cpu_stats();
    if res.is_some() {
        cs.icache_hits.fetch_add(1, Ordering::Relaxed);
    } else {
        cs.icache_misses.fetch_add(1, Ordering::Relaxed);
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

pub fn on_writeback_complete(
    mount: u64,
    inode: u32,
    committed_size: Option<u64>,
    new_fc_gen: u64,
) {
    let key = VfsInodeKey::new(mount, inode);
    let epoch = icache_epoch();
    if let Some(sz) = committed_size {
        ICACHE[key.shard_index()]
            .write()
            .update_after_writeback(key, sz, new_fc_gen, epoch);
    } else {
        ICACHE[key.shard_index()].write().invalidate(key);
    }
    bump_writeback_seq();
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
    let live_dir = resolve_live_inode(mount, dir_inode);
    if is_virtual_inode(live_dir) {
        let entries = PENDING_NS.read().list_children(mount, live_dir);
        cpu_stats().dircache_hits.fetch_add(1, Ordering::Relaxed);
        return Some(Arc::from(entries.into_boxed_slice()));
    }
    let key = VfsInodeKey::new(mount, live_dir);
    let res = DIRCACHE[key.shard_index()].read().get(key);
    if let Some(base) = res {
        cpu_stats().dircache_hits.fetch_add(1, Ordering::Relaxed);
        if has_pending_namespace() {
            let extra = PENDING_NS.read().list_children(mount, live_dir);
            if !extra.is_empty() {
                let mut merged = Vec::with_capacity(base.len() + extra.len());
                merged.extend_from_slice(&base);
                merged.extend(extra);
                return Some(Arc::from(merged.into_boxed_slice()));
            }
        }
        Some(base)
    } else {
        cpu_stats().dircache_misses.fetch_add(1, Ordering::Relaxed);
        None
    }
}

pub fn list_virtual_children(mount: u64, dir_inode: u32) -> Vec<CachedDirEntry> {
    if !has_pending_namespace() {
        return Vec::new();
    }
    PENDING_NS.read().list_children(mount, dir_inode)
}

pub fn has_virtual_children(mount: u64, dir_inode: u32) -> bool {
    if !has_pending_namespace() {
        return false;
    }
    PENDING_NS.read().has_children(mount, dir_inode)
}

pub fn lookup_virtual_child(mount: u64, parent_ino: u32, name: &[u8]) -> Option<(u32, EntryKind)> {
    if !has_pending_namespace() {
        return None;
    }
    PENDING_NS.read().lookup_child(mount, parent_ino, name)
}

pub fn get_virtual_meta(mount: u64, vino: u32) -> Option<aluminos_ext4::Metadata> {
    if !is_virtual_inode(vino) || !has_pending_namespace() {
        return None;
    }
    PENDING_NS
        .read()
        .get_meta(mount, vino)
        .map(from_cached_metadata)
}

pub fn on_virtual_open(mount: u64, vino: u32) -> bool {
    if !is_virtual_inode(vino) || !has_pending_namespace() {
        return false;
    }
    PENDING_NS.write().on_open(mount, vino)
}

/// Decrement open-handle count on a virtual inode. Returns `true` if an
/// unlinked virtual node's final handle closed and its `file_cache` should be
/// discarded.
pub fn on_virtual_close(mount: u64, vino: u32) -> bool {
    if !is_virtual_inode(vino) || !has_pending_namespace() {
        return false;
    }
    let mut ns = PENDING_NS.write();
    let freed = ns.on_close(mount, vino);
    PENDING_COUNT.store(ns.len(), Ordering::Release);
    freed
}

/// Attempt to create a virtual file or directory directly in the VFS write-back
/// namespace cache. Returns:
/// - `Some(Ok(meta))` if created virtually in RAM with zero IPC;
/// - `Some(Err(err))` if a definitive POSIX/DAC/conflict error applies;
/// - `None` if on-disk absence cannot be proven (or capacity full) so caller
///   should fall back to synchronous ext4 IPC.
#[allow(clippy::too_many_arguments)]
pub fn try_create_virtual(
    mount: u64,
    parent_ino: u32,
    parent_meta: aluminos_ext4::Metadata,
    name: &[u8],
    kind: EntryKind,
    perm_bits: u16,
    uid: u32,
    gid: u32,
    now_ns: u64,
    ts: aluminos_ext4::Timestamp,
    open_on_create: bool,
    exclusive_on_disk_check: bool,
) -> Option<Result<aluminos_ext4::Metadata, VfsPendingError>> {
    let ns_gen = namespace_gen();
    let live_parent = resolve_live_inode(mount, parent_ino);
    if !is_virtual_inode(live_parent) {
        // Real parent: require authoritative proof that `name` does not exist on disk.
        let pkey = VfsInodeKey::new(mount, live_parent);
        if let Some(dir_entries) = DIRCACHE[pkey.shard_index()].read().get(pkey) {
            if dir_entries.iter().any(|e| e.name.as_bytes() == name) {
                return if exclusive_on_disk_check {
                    Some(Err(VfsPendingError::AlreadyExists))
                } else {
                    None
                };
            }
        } else {
            let idx = dcache_shard_index(mount, live_parent, name);
            match DCACHE[idx].read().peek_authoritative(mount, live_parent, name) {
                Some(None) => {}
                Some(Some(_)) => {
                    return if exclusive_on_disk_check {
                        Some(Err(VfsPendingError::AlreadyExists))
                    } else {
                        None
                    };
                }
                None => return None,
            }
        }
    }

    let cached_parent = to_cached_metadata(parent_meta);
    let cached_ts = CachedTimestamp {
        seconds: ts.seconds,
        nanoseconds: ts.nanoseconds,
    };
    let res = {
        let mut ns = PENDING_NS.write();
        if !is_virtual_inode(live_parent) && namespace_gen() != ns_gen {
            return None;
        }
        let r = ns.create_virtual(
            mount,
            live_parent,
            cached_parent,
            name,
            kind,
            perm_bits,
            uid,
            gid,
            now_ns,
            cached_ts,
            open_on_create,
        );
        if r.is_ok() {
            PENDING_COUNT.store(ns.len(), Ordering::Release);
        }
        r
    };
    match res {
        Ok(meta) => {
            let ext4_meta = from_cached_metadata(meta);
            let cur_ns = namespace_gen();
            let cur_ep = icache_epoch();
            put_inode_if_gen(mount, ext4_meta, 0, cur_ns, cur_ep);
            put_dentry_if_gen(
                mount,
                live_parent,
                name,
                DcacheValue::Positive {
                    inode: meta.inode,
                    kind,
                },
                cur_ns,
            );
            if !is_virtual_inode(live_parent) {
                invalidate_dir_stat(mount, live_parent);
            }
            Some(Ok(ext4_meta))
        }
        Err(VfsPendingError::CapacityFull) => None,
        Err(e) => Some(Err(e)),
    }
}

pub fn reap_unlinked_virtual(mount: u64, vino: u32) {
    if !is_virtual_inode(vino) || !has_pending_namespace() {
        return;
    }
    let mut ns = PENDING_NS.write();
    if ns.reap_unlinked(mount, vino) {
        PENDING_COUNT.store(ns.len(), Ordering::Release);
    }
}

/// Remove a virtual child in RAM if present under `(mount, parent_ino, name)`.
/// Returns `None` if `(parent_ino, name)` is NOT a virtual entry (so caller
/// proceeds with real on-disk removal).
#[allow(clippy::too_many_arguments)]
pub fn try_remove_virtual(
    mount: u64,
    parent_ino: u32,
    parent_meta: aluminos_ext4::Metadata,
    name: &[u8],
    directory: bool,
    uid: u32,
    gid: u32,
    ts: aluminos_ext4::Timestamp,
) -> Option<Result<RemovedVirtual, VfsPendingError>> {
    if !has_pending_namespace() {
        return None;
    }
    let live_parent = resolve_live_inode(mount, parent_ino);
    let child_probe = PENDING_NS.read().lookup_child(mount, live_parent, name)?;
    let external_open = if child_probe.1 == EntryKind::Regular {
        crate::file_cache::has_open_handles(crate::file_cache::InodeKey::new(mount, child_probe.0))
    } else {
        false
    };
    let cached_parent = to_cached_metadata(parent_meta);
    let cached_ts = CachedTimestamp {
        seconds: ts.seconds,
        nanoseconds: ts.nanoseconds,
    };
    let mut ns = PENDING_NS.write();
    let res = ns.remove_virtual_ex(
        mount,
        live_parent,
        cached_parent,
        name,
        directory,
        uid,
        gid,
        cached_ts,
        external_open,
    );
    match res {
        Ok(mut removed) => {
            PENDING_COUNT.store(ns.len(), Ordering::Release);
            drop(ns);
            invalidate_dentry(mount, live_parent, name);
            if live_parent != parent_ino {
                invalidate_dentry(mount, parent_ino, name);
            }
            invalidate_inode(mount, removed.vino);
            if !is_virtual_inode(live_parent) {
                invalidate_dir_stat(mount, live_parent);
            }
            // Guard against a concurrent regular-file open that incremented
            // `file_cache::open_handles` right before `ICACHE` invalidation.
            if removed.discard_cache_now
                && removed.kind == EntryKind::Regular
                && crate::file_cache::has_open_handles(crate::file_cache::InodeKey::new(
                    mount,
                    removed.vino,
                ))
            {
                removed.discard_cache_now = false;
            }
            Some(Ok(removed))
        }
        Err(VfsPendingError::NotFound) => None,
        Err(e) => Some(Err(e)),
    }
}

pub fn begin_materialize_step_for_target(mount: u64, target_vino: u32) -> MaterializeTarget {
    if !is_virtual_inode(target_vino) {
        return MaterializeTarget::AlreadyMaterialized(target_vino);
    }
    PENDING_NS
        .write()
        .begin_materialize_step_for_target(mount, target_vino)
}

pub fn begin_next_eligible_materialize_step(
    mount: u64,
    now_ns: u64,
    expire_ns: u64,
    force_all: bool,
) -> Option<MaterializeStep> {
    if !has_pending_namespace() {
        return None;
    }
    PENDING_NS
        .write()
        .begin_next_eligible_step(mount, now_ns, expire_ns, force_all)
}

pub fn abort_materializing(mount: u64, vino: u32) {
    PENDING_NS.write().abort_materializing(mount, vino);
}

pub fn commit_materialized(
    mount: u64,
    vino: u32,
    real_meta: aluminos_ext4::Metadata,
    fc_gen: u64,
) {
    let commit = {
        let mut ns = PENDING_NS.write();
        let c = ns.commit_materialized(mount, vino, real_meta.inode);
        PENDING_COUNT.store(ns.len(), Ordering::Release);
        c
    };
    if let Some(c) = commit {
        bump_namespace_gen();
        invalidate_inode(mount, vino);
        invalidate_dentry(mount, c.parent_ino, c.name.as_bytes());
        dircache_insert_entry(
            mount,
            c.parent_ino,
            CachedDirEntry {
                inode: real_meta.inode,
                kind: c.kind,
                name: c.name.clone(),
            },
        );
        invalidate_dir_stat(mount, c.parent_ino);
        let ns_gen = namespace_gen();
        let epoch = icache_epoch();
        put_inode_if_gen(mount, real_meta, fc_gen, ns_gen, epoch);
        put_dentry_if_gen(
            mount,
            c.parent_ino,
            c.name.as_bytes(),
            DcacheValue::Positive {
                inode: real_meta.inode,
                kind: c.kind,
            },
            ns_gen,
        );
        if c.kind == EntryKind::Directory {
            put_dir_if_gen(mount, real_meta.inode, Arc::from([]), ns_gen);
        }
    }
}

fn dircache_insert_entry(mount: u64, dir_inode: u32, entry: CachedDirEntry) {
    let key = VfsInodeKey::new(mount, dir_inode);
    let delta = DIRCACHE[key.shard_index()].write().insert_entry(key, entry);
    if delta != 0 {
        apply_delta(&DIRCACHE_BYTES, delta);
        if delta > 0 {
            evict_dircache_if_needed();
        }
    }
}

fn dircache_remove_entry(mount: u64, dir_inode: u32, name: &[u8]) {
    let key = VfsInodeKey::new(mount, dir_inode);
    let delta = DIRCACHE[key.shard_index()].write().remove_entry(key, name);
    if delta != 0 {
        apply_delta(&DIRCACHE_BYTES, delta);
    }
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

/// Variant of `on_create` that updates an already-cached parent `DIRCACHE`
/// snapshot in place when `(new_inode, kind)` is known, preserving authoritative
/// directory contents across creates without extra `readdir` round-trips.
pub fn on_create_with_kind(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    new_inode: u32,
    kind: EntryKind,
) {
    bump_namespace_gen();
    invalidate_dentry(mount, parent_inode, name);
    if let Some(cname) = CompactName::try_from_bytes(name) {
        dircache_insert_entry(
            mount,
            parent_inode,
            CachedDirEntry {
                inode: new_inode,
                kind,
                name: cname,
            },
        );
    } else {
        invalidate_dir(mount, parent_inode);
    }
    invalidate_dir_stat(mount, parent_inode);
    invalidate_inode(mount, new_inode);
}

pub fn on_remove_prepare(mount: u64, parent_inode: u32, name: &[u8]) -> SinglePrep {
    let ns_gen = namespace_gen();
    let entry = peek_authoritative(mount, parent_inode, name);
    SinglePrep { ns_gen, entry }
}

pub fn on_remove_commit_inode(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    removed_inode: u32,
    prep: SinglePrep,
) {
    let prev_gen = bump_namespace_gen();
    invalidate_dentry(mount, parent_inode, name);
    dircache_remove_entry(mount, parent_inode, name);
    invalidate_dir_stat(mount, parent_inode);
    if removed_inode != 0 {
        invalidate_inode(mount, removed_inode);
        return;
    }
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

pub fn on_rename_commit_inodes(
    mount: u64,
    src_parent: u32,
    old_name: &[u8],
    dst_parent: u32,
    new_name: &[u8],
    inodes: [u32; 2],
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
    if inodes[0] != 0 {
        invalidate_inode(mount, inodes[0]);
        if inodes[1] != 0 && inodes[1] != inodes[0] {
            invalidate_inode(mount, inodes[1]);
        }
        return;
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

pub fn on_link_commit_inode(
    mount: u64,
    dst_parent: u32,
    new_name: &[u8],
    target_inode: u32,
    prep: SinglePrep,
) {
    let prev_gen = bump_namespace_gen();
    invalidate_dentry(mount, dst_parent, new_name);
    invalidate_dir(mount, dst_parent);
    invalidate_dir_stat(mount, dst_parent);
    if target_inode != 0 {
        invalidate_inode(mount, target_inode);
        return;
    }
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
