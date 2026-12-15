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
    dcache_shard_index, resolve_parent_with, resolve_path_with_dir_hook,
};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use spin::RwLock;

/// Ext4 root directory inode number.
pub const EXT4_ROOT_INODE: u32 = 2;

#[repr(align(64))]
struct AlignedAtomicU64(AtomicU64);

impl AlignedAtomicU64 {
    const fn new(v: u64) -> Self {
        Self(AtomicU64::new(v))
    }
}

impl core::ops::Deref for AlignedAtomicU64 {
    type Target = AtomicU64;
    #[inline]
    fn deref(&self) -> &AtomicU64 {
        &self.0
    }
}

#[repr(align(64))]
struct AlignedAtomicUsize(AtomicUsize);

impl AlignedAtomicUsize {
    const fn new(v: usize) -> Self {
        Self(AtomicUsize::new(v))
    }
}

impl core::ops::Deref for AlignedAtomicUsize {
    type Target = AtomicUsize;
    #[inline]
    fn deref(&self) -> &AtomicUsize {
        &self.0
    }
}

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
            seq: AlignedAtomicU64::new(1),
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

    /// Acquire a read guard when the caller already holds `LocalMask::new()`,
    /// avoiding repeated `pushfq; cli; popfq` pairs on every path component.
    #[inline]
    fn read_irq_masked(&self) -> spin::RwLockReadGuard<'_, T> {
        self.lock.read()
    }

    #[inline]
    fn write(&self) -> MaskedWriteGuard<'_, T> {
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
}

static DCACHE: [AlignedRwLock<DcacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(DcacheShard::new()) }; NUM_SHARDS];
static ICACHE: [AlignedRwLock<IcacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(IcacheShard::new()) }; NUM_SHARDS];
static DIRCACHE: [AlignedRwLock<DirCacheShard>; NUM_SHARDS] =
    [const { AlignedRwLock::new(DirCacheShard::new()) }; NUM_SHARDS];
static PENDING_NS: AlignedRwLock<PendingNamespace> =
    AlignedRwLock::new(PendingNamespace::new());
static PENDING_COUNT: AlignedAtomicUsize = AlignedAtomicUsize::new(0);

static NAMESPACE_GEN: AlignedAtomicU64 = AlignedAtomicU64::new(1);
static ICACHE_EPOCH: AlignedAtomicU64 = AlignedAtomicU64::new(1);
/// Monotonic epoch bumped whenever any directory, symlink, or permission
/// changes (rmdir, symlink unlink, rename, chmod, icache flush). Regular-file
/// create/unlink NEVER bumps this epoch, keeping per-CPU directory-prefix
/// lookups hot under concurrent sibling churn.
static DIR_TREE_EPOCH: AlignedAtomicU64 = AlignedAtomicU64::new(1);
static WRITEBACK_SEQ: AlignedAtomicU64 = AlignedAtomicU64::new(1);
static DIRCACHE_BYTES: AlignedAtomicUsize = AlignedAtomicUsize::new(0);
static DIRCACHE_EVICT_CURSOR: AlignedAtomicUsize = AlignedAtomicUsize::new(0);

const PER_CPU_DIR_SETS: usize = 128;
const PER_CPU_DIR_WAYS: usize = 2;
const PER_CPU_DIR_SLOTS: usize = PER_CPU_DIR_SETS * PER_CPU_DIR_WAYS;
const PER_CPU_DIR_MAX_LEN: usize = 192;

#[derive(Clone, Copy)]
struct DirPrefixSlot {
    epoch: u64,
    mount: u64,
    start_inode: u32,
    uid: u32,
    gid: u32,
    dir_inode: u32,
    hash: u64,
    len: u16,
    path: [u8; PER_CPU_DIR_MAX_LEN],
}

impl DirPrefixSlot {
    const fn empty() -> Self {
        Self {
            epoch: 0,
            mount: 0,
            start_inode: 0,
            uid: 0,
            gid: 0,
            dir_inode: 0,
            hash: 0,
            len: 0,
            path: [0u8; PER_CPU_DIR_MAX_LEN],
        }
    }
}

struct PerCpuDirTable {
    slots: [DirPrefixSlot; PER_CPU_DIR_SLOTS],
}

impl PerCpuDirTable {
    const fn new() -> Self {
        Self {
            slots: [const { DirPrefixSlot::empty() }; PER_CPU_DIR_SLOTS],
        }
    }

    #[inline]
    const fn set_base(hash: u64) -> usize {
        ((hash as usize) & (PER_CPU_DIR_SETS - 1)) * PER_CPU_DIR_WAYS
    }

    #[inline]
    fn get(
        &mut self,
        epoch: u64,
        mount: u64,
        start_inode: u32,
        uid: u32,
        gid: u32,
        hash: u64,
        prefix: &[u8],
    ) -> Option<u32> {
        let len = prefix.len() as u16;
        let base = Self::set_base(hash);
        for w in 0..PER_CPU_DIR_WAYS {
            let idx = base + w;
            let s = &self.slots[idx];
            if s.epoch == epoch
                && s.hash == hash
                && s.len == len
                && s.mount == mount
                && s.start_inode == start_inode
                && s.uid == uid
                && s.gid == gid
                && &s.path[..prefix.len()] == prefix
            {
                let dir_inode = s.dir_inode;
                if w != 0 {
                    self.slots.swap(base, idx);
                }
                return Some(dir_inode);
            }
        }
        None
    }

    #[inline]
    fn insert(
        &mut self,
        epoch: u64,
        mount: u64,
        start_inode: u32,
        uid: u32,
        gid: u32,
        hash: u64,
        prefix: &[u8],
        dir_inode: u32,
    ) {
        if prefix.len() > PER_CPU_DIR_MAX_LEN {
            return;
        }
        let len = prefix.len() as u16;
        let base = Self::set_base(hash);
        let mut target = base + PER_CPU_DIR_WAYS - 1;
        for w in 0..PER_CPU_DIR_WAYS {
            let idx = base + w;
            let s = &self.slots[idx];
            if s.epoch != epoch
                || (s.hash == hash
                    && s.len == len
                    && s.mount == mount
                    && s.start_inode == start_inode
                    && s.uid == uid
                    && s.gid == gid
                    && &s.path[..prefix.len()] == prefix)
            {
                target = idx;
                break;
            }
        }
        let slot = &mut self.slots[target];
        slot.epoch = epoch;
        slot.mount = mount;
        slot.start_inode = start_inode;
        slot.uid = uid;
        slot.gid = gid;
        slot.dir_inode = dir_inode;
        slot.hash = hash;
        slot.len = len;
        slot.path[..prefix.len()].copy_from_slice(prefix);
        if target != base {
            self.slots.swap(base, target);
        }
    }
}

#[repr(align(64))]
struct AlignedPerCpuDirCache(spin::Mutex<PerCpuDirTable>);

impl AlignedPerCpuDirCache {
    const fn new() -> Self {
        Self(spin::Mutex::new(PerCpuDirTable::new()))
    }
}

static PER_CPU_DIR_CACHE: [AlignedPerCpuDirCache; STAT_CPUS] =
    [const { AlignedPerCpuDirCache::new() }; STAT_CPUS];

const PER_CPU_STAT_SETS: usize = 64;
const PER_CPU_STAT_WAYS: usize = 2;
const PER_CPU_STAT_SLOTS: usize = PER_CPU_STAT_SETS * PER_CPU_STAT_WAYS;
const PER_CPU_STAT_MAX_LEN: usize = 224;

#[derive(Clone, Copy)]
pub struct StatCacheProof {
    pub dir_ep: u64,
    pub d_shard: usize,
    pub d_seq: u64,
    pub i_shard: usize,
    pub i_seq: u64,
}

pub enum FastStatHit {
    Positive(aluminos_ext4::Metadata),
    NotFound,
}

#[derive(Clone, Copy)]
struct StatCacheSlot {
    valid: bool,
    is_positive: bool,
    absolute: bool,
    follow: bool,
    dir_ep: u64,
    mount: u64,
    start_inode: u32,
    uid: u32,
    gid: u32,
    d_shard: u8,
    i_shard: u8,
    fc_shard: u8,
    d_seq: u64,
    i_seq: u64,
    fc_seq: u64,
    hash: u64,
    len: u16,
    path: [u8; PER_CPU_STAT_MAX_LEN],
    meta: CachedMetadata,
}

impl StatCacheSlot {
    const fn empty() -> Self {
        Self {
            valid: false,
            is_positive: false,
            absolute: false,
            follow: false,
            dir_ep: 0,
            mount: 0,
            start_inode: 0,
            uid: 0,
            gid: 0,
            d_shard: 0,
            i_shard: 0,
            fc_shard: 0,
            d_seq: 0,
            i_seq: 0,
            fc_seq: 0,
            hash: 0,
            len: 0,
            path: [0u8; PER_CPU_STAT_MAX_LEN],
            meta: CachedMetadata {
                inode: 0,
                generation: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                links: 0,
                size: 0,
                sectors: 0,
                accessed: CachedTimestamp { seconds: 0, nanoseconds: 0 },
                modified: CachedTimestamp { seconds: 0, nanoseconds: 0 },
                changed: CachedTimestamp { seconds: 0, nanoseconds: 0 },
                created: None,
            },
        }
    }
}

struct PerCpuStatTable {
    slots: [StatCacheSlot; PER_CPU_STAT_SLOTS],
}

impl PerCpuStatTable {
    const fn new() -> Self {
        Self {
            slots: [const { StatCacheSlot::empty() }; PER_CPU_STAT_SLOTS],
        }
    }

    #[inline]
    fn set_base(hash: u64) -> usize {
        (((hash ^ (hash >> 16)) as usize) & (PER_CPU_STAT_SETS - 1)) * PER_CPU_STAT_WAYS
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn lookup(
        &mut self,
        dir_ep: u64,
        mount: u64,
        start_inode: u32,
        absolute: bool,
        follow: bool,
        uid: u32,
        gid: u32,
        hash: u64,
        path: &[u8],
    ) -> Option<FastStatHit> {
        let len = path.len() as u16;
        let base = Self::set_base(hash);
        for w in 0..PER_CPU_STAT_WAYS {
            let i = base + w;
            let s = &self.slots[i];
            if !s.valid
                || s.dir_ep != dir_ep
                || s.hash != hash
                || s.len != len
                || s.mount != mount
                || s.start_inode != start_inode
                || s.absolute != absolute
                || (!s.is_positive && s.follow != follow)
                || s.uid != uid
                || s.gid != gid
                || &s.path[..path.len()] != path
            {
                continue;
            }
            if DCACHE[s.d_shard as usize].seq() != s.d_seq {
                self.slots[i].valid = false;
                return None;
            }
            if s.is_positive {
                if ICACHE[s.i_shard as usize].seq() != s.i_seq
                    || (s.fc_shard != u8::MAX
                        && crate::file_cache::shard_seq(s.fc_shard as usize) != s.fc_seq)
                {
                    self.slots[i].valid = false;
                    return None;
                }
                let meta = from_cached_metadata(s.meta);
                if w != 0 {
                    self.slots.swap(base, i);
                }
                return Some(FastStatHit::Positive(meta));
            }
            if w != 0 {
                self.slots.swap(base, i);
            }
            return Some(FastStatHit::NotFound);
        }
        None
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn insert(
        &mut self,
        is_positive: bool,
        mount: u64,
        start_inode: u32,
        absolute: bool,
        follow: bool,
        uid: u32,
        gid: u32,
        hash: u64,
        path: &[u8],
        proof: StatCacheProof,
        fc_shard: usize,
        fc_seq: u64,
        meta: CachedMetadata,
    ) {
        if path.len() > PER_CPU_STAT_MAX_LEN {
            return;
        }
        let len = path.len() as u16;
        let base = Self::set_base(hash);
        let mut target = base + PER_CPU_STAT_WAYS - 1;
        for w in 0..PER_CPU_STAT_WAYS {
            let i = base + w;
            let s = &self.slots[i];
            if !s.valid {
                target = i;
                break;
            }
            if s.hash == hash
                && s.len == len
                && s.mount == mount
                && s.start_inode == start_inode
                && s.absolute == absolute
                && s.follow == follow
                && s.uid == uid
                && s.gid == gid
                && &s.path[..path.len()] == path
            {
                target = i;
                break;
            }
        }
        let s = &mut self.slots[target];
        s.valid = true;
        s.is_positive = is_positive;
        s.absolute = absolute;
        s.follow = follow;
        s.dir_ep = proof.dir_ep;
        s.mount = mount;
        s.start_inode = start_inode;
        s.uid = uid;
        s.gid = gid;
        s.d_shard = proof.d_shard as u8;
        s.d_seq = proof.d_seq;
        s.i_shard = proof.i_shard as u8;
        s.i_seq = proof.i_seq;
        s.fc_shard = fc_shard as u8;
        s.fc_seq = fc_seq;
        s.hash = hash;
        s.len = len;
        s.path[..path.len()].copy_from_slice(path);
        s.meta = meta;
        if target != base {
            self.slots.swap(base, target);
        }
    }
}

#[repr(align(64))]
struct AlignedPerCpuStatCache(spin::Mutex<PerCpuStatTable>);

impl AlignedPerCpuStatCache {
    const fn new() -> Self {
        Self(spin::Mutex::new(PerCpuStatTable::new()))
    }
}

static PER_CPU_STAT_CACHE: [AlignedPerCpuStatCache; STAT_CPUS] =
    [const { AlignedPerCpuStatCache::new() }; STAT_CPUS];

/// Lock-free-validated per-CPU `stat()` fast path: validates against
/// `DIR_TREE_EPOCH` + per-shard write sequence numbers with plain Acquire loads
/// (zero shared `RwLock` atomic RMWs across CPUs).
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn fast_stat_lookup(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow: bool,
    uid: u32,
    gid: u32,
) -> Option<FastStatHit> {
    let bytes = path.as_bytes();
    if bytes.is_empty() || bytes.len() > PER_CPU_STAT_MAX_LEN {
        return None;
    }
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    let dir_ep = dir_tree_epoch();
    let cpu = current_cpu_slot();
    let hash = hash_dir_prefix(bytes);
    PER_CPU_STAT_CACHE[cpu].0.lock().lookup(
        dir_ep,
        mount,
        start_inode,
        absolute,
        follow,
        uid,
        gid,
        hash,
        bytes,
    )
}

/// Instant per-CPU check for whether an absolute `path` is already cached as a
/// verified real non-symlink directory in `PER_CPU_DIR_CACHE` (used by `readlink`
/// to reject `fs::canonicalize()` directory probes with `EINVAL` in ~30 ns and
/// zero shared locks).
#[inline]
pub fn is_cached_dir_prefix(
    mount: u64,
    start_inode: u32,
    path: &str,
    uid: u32,
    gid: u32,
) -> bool {
    let bytes = path.as_bytes();
    if bytes.is_empty() || bytes.len() > PER_CPU_DIR_MAX_LEN || bytes[0] != b'/' {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    let dir_ep = dir_tree_epoch();
    let cpu = current_cpu_slot();
    let hash = hash_dir_prefix(bytes);
    PER_CPU_DIR_CACHE[cpu]
        .0
        .lock()
        .get(dir_ep, mount, start_inode, uid, gid, hash, bytes)
        .is_some()
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn fast_stat_insert_positive(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow: bool,
    uid: u32,
    gid: u32,
    proof: StatCacheProof,
    fc_shard: usize,
    fc_seq: u64,
    wb_seq: u64,
    meta: aluminos_ext4::Metadata,
) {
    let bytes = path.as_bytes();
    if bytes.is_empty() || bytes.len() > PER_CPU_STAT_MAX_LEN {
        return;
    }
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    if dir_tree_epoch() != proof.dir_ep
        || DCACHE[proof.d_shard].seq() != proof.d_seq
        || ICACHE[proof.i_shard].seq() != proof.i_seq
        || (fc_shard < crate::file_cache::NUM_SHARDS
            && crate::file_cache::shard_seq(fc_shard) != fc_seq)
        || writeback_seq() != wb_seq
    {
        return;
    }
    let cpu = current_cpu_slot();
    let hash = hash_dir_prefix(bytes);
    let stored_fc_shard = if fc_shard < crate::file_cache::NUM_SHARDS {
        fc_shard
    } else {
        u8::MAX as usize
    };
    PER_CPU_STAT_CACHE[cpu].0.lock().insert(
        true,
        mount,
        start_inode,
        absolute,
        follow,
        uid,
        gid,
        hash,
        bytes,
        proof,
        stored_fc_shard,
        fc_seq,
        to_cached_metadata(meta),
    );
}

#[allow(clippy::too_many_arguments)]
#[inline]
pub fn fast_stat_insert_negative(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow: bool,
    uid: u32,
    gid: u32,
    proof: StatCacheProof,
) {
    let bytes = path.as_bytes();
    if bytes.is_empty() || bytes.len() > PER_CPU_STAT_MAX_LEN {
        return;
    }
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    if dir_tree_epoch() != proof.dir_ep || DCACHE[proof.d_shard].seq() != proof.d_seq {
        return;
    }
    let cpu = current_cpu_slot();
    let hash = hash_dir_prefix(bytes);
    PER_CPU_STAT_CACHE[cpu].0.lock().insert(
        false,
        mount,
        start_inode,
        absolute,
        follow,
        uid,
        gid,
        hash,
        bytes,
        proof,
        0,
        0,
        StatCacheSlot::empty().meta,
    );
}

#[inline]
fn hash_dir_prefix(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Split `path` into `(dir_prefix, leaf)` if it is eligible for the per-CPU
/// directory-prefix cache (no `//`, no `.` or `..` components, bounded length,
/// and at least one parent directory component).
#[inline]
fn split_cacheable_dir_prefix(path: &str, absolute: bool) -> Option<(&[u8], &[u8], u64)> {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if absolute {
        if bytes[0] != b'/' {
            return None;
        }
    } else if bytes[0] == b'/' {
        return None;
    }
    let last_slash = bytes.iter().rposition(|&b| b == b'/')?;
    let prefix = &bytes[..last_slash];
    let leaf = &bytes[last_slash + 1..];
    if prefix.is_empty()
        || prefix.len() > PER_CPU_DIR_MAX_LEN
        || leaf.is_empty()
        || leaf == b"."
        || leaf == b".."
    {
        return None;
    }
    // Reject `//`, trailing `/`, or any `.`/`..` segment inside `prefix`.
    let scan = if absolute { &prefix[1..] } else { prefix };
    if scan.is_empty() {
        return None;
    }
    for seg in scan.split(|&b| b == b'/') {
        if seg.is_empty() || seg == b"." || seg == b".." {
            return None;
        }
    }
    Some((prefix, leaf, hash_dir_prefix(prefix)))
}

#[inline]
fn current_cpu_slot() -> usize {
    #[cfg(not(test))]
    {
        crate::arch::runtime::current_cpu_index().unwrap_or(0) & (STAT_CPUS - 1)
    }
    #[cfg(test)]
    {
        0
    }
}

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
    let prev = NAMESPACE_GEN.load(Ordering::Acquire);
    let _ = crate::derpl_bridge::vj_epoch_bump(1);
    let e = crate::derpl_bridge::vj_epoch_read();
    NAMESPACE_GEN.fetch_max(e.dcache.saturating_add(1), Ordering::AcqRel);
    prev
}

#[inline]
pub fn icache_epoch() -> u64 {
    ICACHE_EPOCH.load(Ordering::Acquire)
}

#[inline]
pub fn bump_icache_epoch() -> u64 {
    let prev = ICACHE_EPOCH.load(Ordering::Acquire);
    let _ = crate::derpl_bridge::vj_epoch_bump(6);
    let e = crate::derpl_bridge::vj_epoch_read();
    DIR_TREE_EPOCH.fetch_max(e.dircache.saturating_add(1), Ordering::AcqRel);
    ICACHE_EPOCH.fetch_max(e.icache.saturating_add(1), Ordering::AcqRel);
    prev
}

#[inline]
pub fn dir_tree_epoch() -> u64 {
    DIR_TREE_EPOCH.load(Ordering::Acquire)
}

#[inline]
pub fn bump_dir_tree_epoch() -> u64 {
    let prev = DIR_TREE_EPOCH.load(Ordering::Acquire);
    let _ = crate::derpl_bridge::vj_epoch_bump(4);
    let e = crate::derpl_bridge::vj_epoch_read();
    DIR_TREE_EPOCH.fetch_max(e.dircache.saturating_add(1), Ordering::AcqRel);
    prev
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
fn lookup_dcache_with_pending_masked(
    m: u64,
    parent: u32,
    name: &[u8],
    fol: bool,
    u: u32,
    g: u32,
    has_pending: bool,
    saw_followed: &mut bool,
) -> DcacheLookup {
    let idx = dcache_shard_index(m, parent, name);
    let (hit, followed) = DCACHE[idx]
        .read_irq_masked()
        .get_lazy_gen(m, parent, name, fol, u, g, namespace_gen);
    if followed {
        *saw_followed = true;
    }
    if !matches!(hit, DcacheLookup::Miss) || !has_pending {
        return hit;
    }
    let ns = PENDING_NS.read_irq_masked();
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
        let (hit2, followed2) = DCACHE[idx2]
            .read_irq_masked()
            .get_lazy_gen(m, live_parent, name, fol, u, g, namespace_gen);
        if followed2 {
            *saw_followed = true;
        }
        return hit2;
    }
    DcacheLookup::Miss
}

#[inline]
fn lookup_icache_with_pending_masked(key: VfsInodeKey, epoch: u64) -> Option<IcacheHit> {
    if let Some(hit) = ICACHE[key.shard_index()].read_irq_masked().get(key, epoch) {
        return Some(hit);
    }
    if is_virtual_inode(key.inode) {
        let ns = PENDING_NS.read_irq_masked();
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
            return ICACHE[real_key.shard_index()].read_irq_masked().get(real_key, epoch);
        }
    }
    None
}

#[inline]
fn lookup_icache_with_pending(key: VfsInodeKey, epoch: u64) -> Option<IcacheHit> {
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    lookup_icache_with_pending_masked(key, epoch)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn resolve_path_fast_core(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    require_terminal_stat_valid: bool,
    record_stats: bool,
) -> (ResolveOutcome, Option<StatCacheProof>) {
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    let epoch = icache_epoch();
    let has_pending = has_pending_namespace();
    let dir_ep = dir_tree_epoch();
    let cpu = current_cpu_slot();

    let split = split_cacheable_dir_prefix(path, absolute);
    let mut anc_hit: Option<(usize, u32)> = None;
    if let Some((prefix, leaf, hash)) = split {
        let cached_parent = {
            let mut tbl = PER_CPU_DIR_CACHE[cpu].0.lock();
            if let Some(dir_inode) = tbl.get(dir_ep, mount, start_inode, uid, gid, hash, prefix) {
                Some(dir_inode)
            } else {
                // Walk upward through ancestor prefixes inside `prefix` to resume from
                // the deepest locally cached directory (avoiding shared RwLock contention
                // on hot top-level prefixes like `/native/linux/work/AluminOS/vendor`).
                let mut cur_end = prefix.len();
                while let Some(slash) = prefix[..cur_end].iter().rposition(|&b| b == b'/') {
                    if slash == 0 {
                        break;
                    }
                    let anc = &prefix[..slash];
                    let ah = hash_dir_prefix(anc);
                    if let Some(aino) = tbl.get(dir_ep, mount, start_inode, uid, gid, ah, anc) {
                        anc_hit = Some((slash, aino));
                        break;
                    }
                    cur_end = slash;
                }
                None
            }
        };
        if let Some(dir_inode) = cached_parent {
            let d_shard = dcache_shard_index(mount, dir_inode, leaf);
            let d_seq = DCACHE[d_shard].seq();
            let mut leaf_followed = false;
            let res = lookup_dcache_with_pending_masked(
                mount,
                dir_inode,
                leaf,
                follow_links,
                uid,
                gid,
                has_pending,
                &mut leaf_followed,
            );
            if record_stats {
                let cs = &CPU_STATS[cpu];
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
            }
            return match res {
                DcacheLookup::Miss => (ResolveOutcome::Miss, None),
                DcacheLookup::HitNegative => {
                    let proof = (!leaf_followed).then_some(StatCacheProof {
                        dir_ep,
                        d_shard,
                        d_seq,
                        i_shard: 0,
                        i_seq: 0,
                    });
                    (ResolveOutcome::NotFound, proof)
                }
                DcacheLookup::HitPositive { inode, kind } => {
                    if kind == EntryKind::Symlink && follow_links {
                        return (ResolveOutcome::Miss, None);
                    }
                    let ikey = VfsInodeKey::new(mount, inode);
                    let i_shard = ikey.shard_index();
                    let i_seq = ICACHE[i_shard].seq();
                    let term = lookup_icache_with_pending_masked(ikey, epoch);
                    if record_stats {
                        let cs = &CPU_STATS[cpu];
                        if term.is_some() {
                            cs.icache_hits.fetch_add(1, Ordering::Relaxed);
                        } else {
                            cs.icache_misses.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let Some(term_hit) = term else {
                        return (ResolveOutcome::Miss, None);
                    };
                    if require_terminal_stat_valid && !term_hit.stat_valid {
                        return (ResolveOutcome::Miss, None);
                    }
                    if term_hit.meta.kind() == Some(EntryKind::Symlink) && follow_links {
                        return (ResolveOutcome::Miss, None);
                    }
                    let proof = (!leaf_followed
                        && matches!(kind, EntryKind::Regular | EntryKind::Directory)
                        && term_hit.meta.kind() == Some(kind)
                        && !is_virtual_inode(inode))
                    .then_some(StatCacheProof {
                        dir_ep,
                        d_shard,
                        d_seq,
                        i_shard,
                        i_seq,
                    });
                    (ResolveOutcome::Hit(term_hit), proof)
                }
            };
        }
    }

    let (walk_start, walk_path, walk_abs, walk_base, start_verified) =
        if let Some((anc_end, anc_ino)) = anc_hit {
            (anc_ino, &path[anc_end + 1..], false, anc_end + 1, true)
        } else {
            (start_inode, path, absolute, 0usize, false)
        };
    let mut rec_dirs: [(usize, u32); 16] = [(0, 0); 16];
    let mut rec_len = 0usize;
    let saw_followed = core::cell::Cell::new(false);
    let outcome = resolve_path_with_dir_hook(
        mount,
        walk_start,
        walk_path,
        walk_abs,
        follow_links,
        uid,
        gid,
        0,
        require_terminal_stat_valid,
        start_verified,
        |m, parent, name, fol, u, g, _gen_now| {
            let mut step_followed = false;
            let res = lookup_dcache_with_pending_masked(
                m,
                parent,
                name,
                fol,
                u,
                g,
                has_pending,
                &mut step_followed,
            );
            if step_followed {
                saw_followed.set(true);
            }
            if record_stats {
                let cs = &CPU_STATS[cpu];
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
            }
            res
        },
        |key| {
            let res = lookup_icache_with_pending_masked(key, epoch);
            if record_stats {
                let cs = &CPU_STATS[cpu];
                if res.is_some() {
                    cs.icache_hits.fetch_add(1, Ordering::Relaxed);
                } else {
                    cs.icache_misses.fetch_add(1, Ordering::Relaxed);
                }
            }
            res
        },
        |rel_prefix_len, dir_ino, _is_last| {
            if split.is_some()
                && rel_prefix_len > 0
                && !saw_followed.get()
                && !is_virtual_inode(dir_ino)
                && rec_len < rec_dirs.len()
            {
                rec_dirs[rec_len] = (walk_base + rel_prefix_len, dir_ino);
                rec_len += 1;
            }
        },
    );
    if rec_len > 0 && dir_tree_epoch() == dir_ep {
        let pbytes = path.as_bytes();
        let mut tbl = PER_CPU_DIR_CACHE[cpu].0.lock();
        for &(abs_end, dir_ino) in &rec_dirs[..rec_len] {
            if abs_end <= pbytes.len() && abs_end <= PER_CPU_DIR_MAX_LEN {
                let p = &pbytes[..abs_end];
                let h = hash_dir_prefix(p);
                tbl.insert(dir_ep, mount, start_inode, uid, gid, h, p, dir_ino);
            }
        }
    }
    (outcome, None)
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
    resolve_path_fast_core(mount, start_inode, path, absolute, follow_links, uid, gid, true, true).0
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_path_metadata_with_proof(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
) -> (ResolveOutcome, Option<StatCacheProof>) {
    resolve_path_fast_core(mount, start_inode, path, absolute, follow_links, uid, gid, true, true)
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
    resolve_path_fast_core(mount, start_inode, path, absolute, follow_links, uid, gid, false, false).0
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
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    let dir_ep = dir_tree_epoch();
    let cpu = current_cpu_slot();
    let split = if follow_intermediate {
        split_cacheable_dir_prefix(path, absolute)
    } else {
        None
    };
    if let Some((prefix, leaf, hash)) = split {
        if let Some(dir_inode) = PER_CPU_DIR_CACHE[cpu]
            .0
            .lock()
            .get(dir_ep, mount, start_inode, uid, gid, hash, prefix)
        {
            let leaf_str = &path[prefix.len() + 1..];
            debug_assert_eq!(leaf_str.as_bytes(), leaf);
            return Some((dir_inode, leaf_str));
        }
    }
    let epoch = icache_epoch();
    let has_pending = has_pending_namespace();
    let mut saw_followed = false;
    let res = resolve_parent_with(
        mount,
        start_inode,
        path,
        absolute,
        follow_intermediate,
        uid,
        gid,
        0,
        |m, parent, name, fol, u, g, _gen_now| {
            lookup_dcache_with_pending_masked(
                m,
                parent,
                name,
                fol,
                u,
                g,
                has_pending,
                &mut saw_followed,
            )
        },
        |key| lookup_icache_with_pending_masked(key, epoch),
    );
    if let (Some((prefix, _, hash)), Some((dir_inode, _))) = (split, res) {
        if !saw_followed && !is_virtual_inode(dir_inode) && dir_tree_epoch() == dir_ep {
            PER_CPU_DIR_CACHE[cpu].0.lock().insert(
                dir_ep,
                mount,
                start_inode,
                uid,
                gid,
                hash,
                prefix,
                dir_inode,
            );
        }
    }
    res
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
    let shard = key.shard_index();
    if ICACHE[shard].read().invalidate_dir_stat_shared(key).is_some() {
        return;
    }
    ICACHE[shard].write().invalidate_dir_stat(key);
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
        let cur_ns = namespace_gen();
        let cur_ep = icache_epoch();
        r.map(|meta| (meta, cur_ns, cur_ep))
    };
    match res {
        Ok((meta, cur_ns, cur_ep)) => {
            let ext4_meta = from_cached_metadata(meta);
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
            let _ = bump_namespace_gen();
            if removed.kind != EntryKind::Regular {
                bump_dir_tree_epoch();
            }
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

pub fn discard_unmaterializable(mount: u64, vino: u32) {
    let discarded = {
        let mut ns = PENDING_NS.write();
        let d = ns.discard_unmaterializable(mount, vino);
        PENDING_COUNT.store(ns.len(), Ordering::Release);
        d
    };
    if let Some(d) = discarded {
        bump_namespace_gen();
        if d.kind != EntryKind::Regular {
            bump_dir_tree_epoch();
        }
        invalidate_inode(mount, vino);
        invalidate_dentry(mount, d.parent_ino, d.name.as_bytes());
        invalidate_dir_stat(mount, d.parent_ino);
    }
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
        if c.kind != EntryKind::Regular {
            bump_dir_tree_epoch();
        }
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
    old_is_regular: bool,
    new_is_regular_or_missing: bool,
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
    // Per-CPU directory-prefix cache stores only pure authoritative on-disk
    // directory prefixes (zero symlinks), so regular-file/symlink `unlink()`
    // never invalidates it; `rmdir()` bumps `DIR_TREE_EPOCH` explicitly.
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
    let old_idx = dcache_shard_index(mount, src_parent, old_name);
    let (old_lookup, _) = DCACHE[old_idx]
        .read()
        .get_lazy_gen(mount, src_parent, old_name, false, 0, 0, || ns_gen);
    let (old_entry, old_is_regular) = match old_lookup {
        DcacheLookup::HitPositive { inode, kind } => (Some(Some(inode)), kind == EntryKind::Regular),
        DcacheLookup::HitNegative => (Some(None), false),
        DcacheLookup::Miss => (None, false),
    };
    let new_idx = dcache_shard_index(mount, dst_parent, new_name);
    let (new_lookup, _) = DCACHE[new_idx]
        .read()
        .get_lazy_gen(mount, dst_parent, new_name, false, 0, 0, || ns_gen);
    let (new_entry, new_is_regular_or_missing) = match new_lookup {
        DcacheLookup::HitPositive { inode, kind } => (Some(Some(inode)), kind == EntryKind::Regular),
        DcacheLookup::HitNegative => (Some(None), true),
        DcacheLookup::Miss => (None, false),
    };
    RenamePrep {
        ns_gen,
        old_entry,
        new_entry,
        old_is_regular,
        new_is_regular_or_missing,
    }
}

#[inline]
fn is_proven_regular_inode(mount: u64, inode: u32) -> bool {
    if inode == 0 {
        return false;
    }
    let key = VfsInodeKey::new(mount, inode);
    let epoch = icache_epoch();
    if let Some(hit) = ICACHE[key.shard_index()].read().get(key, epoch) {
        return hit.meta.kind() == Some(EntryKind::Regular);
    }
    // Only regular files ever have entries in `file_cache`.
    crate::file_cache::known_logical_size(crate::file_cache::InodeKey::new(mount, inode)).is_some()
}

pub fn on_rename_commit_inodes(
    mount: u64,
    src_parent: u32,
    old_name: &[u8],
    dst_parent: u32,
    new_name: &[u8],
    inodes: [u32; 2],
    prep: RenamePrep,
    known_regular: bool,
) {
    let prev_gen = bump_namespace_gen();
    let fresh_prep = prev_gen == prep.ns_gen;
    let src_is_regular = known_regular
        || (fresh_prep && prep.old_is_regular)
        || (inodes[0] != 0 && is_proven_regular_inode(mount, inodes[0]));
    let dst_is_regular_or_none = known_regular
        || inodes[1] == 0
        || (fresh_prep && prep.new_is_regular_or_missing)
        || is_proven_regular_inode(mount, inodes[1]);
    let pure_regular_rename = src_is_regular && dst_is_regular_or_none;
    if !pure_regular_rename {
        bump_dir_tree_epoch();
    }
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
    if fresh_prep {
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
    bump_dir_tree_epoch();
    invalidate_inode(mount, inode);
}
