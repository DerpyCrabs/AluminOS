#![forbid(unsafe_code)]
//! Parallel 64-way sharded VFS dentry cache, inode metadata cache, and
//! directory listing cache.
//!
//! Designed for lock-free/shared-read-lock scaling across SMP client CPUs:
//! - `DcacheShard` caches positive and negative `(mount, parent_inode, name)`
//!   lookups with bounded per-shard LRU capacity and generation-guarded inserts
//!   (`put_if_gen`) so slow backend lookups racing with create/unlink/rename can
//!   never install stale entries.
//! - `IcacheShard` caches full inode metadata keyed by `(mount, inode)` so
//!   hardlinks and renames share one coherent identity, with `stat_valid`
//!   separation so directory mtime/link mutations keep traversal `uid/gid/mode`
//!   warm until `chmod` invalidates the inode.
//! - `DirCacheShard` caches immutable `Arc<[CachedDirEntry]>` directory
//!   snapshots under a bounded global byte budget with deterministic LRU
//!   eviction.
extern crate alloc;

use crate::page_cache::{VIRTUAL_INODE_BIT, is_virtual_inode};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::borrow::Borrow;
use core::cmp::Ordering as CmpOrdering;
use core::hash::{Hash, Hasher};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// Number of independent cache shards across dcache, icache, and dircache.
pub const NUM_SHARDS: usize = 64;
/// Default maximum dentries per dcache shard (64 * 2048 = 131,072 dentries).
pub const DEFAULT_DCACHE_SHARD_CAP: usize = 2048;
/// Default maximum inodes per icache shard (64 * 1024 = 65,536 inodes).
pub const DEFAULT_ICACHE_SHARD_CAP: usize = 1024;
/// Default maximum total bytes cached across all directory listings (32 MiB).
pub const DEFAULT_DIRCACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Maximum single path component length in ext4/VFS.
pub const MAX_NAME_BYTES: usize = 255;
/// Maximum total path length in ext4/VFS.
pub const MAX_PATH_BYTES: usize = 4096;
/// Inline filename threshold (no heap allocation for names <= 23 bytes).
const INLINE_NAME_CAP: usize = 23;

/// Compact owned filename avoiding heap allocation for short names (<= 23 bytes).
#[derive(Clone, Debug)]
pub enum CompactName {
    Inline {
        len: u8,
        bytes: [u8; INLINE_NAME_CAP],
    },
    Heap(Box<[u8]>),
}

impl CompactName {
    /// Fallibly construct a `CompactName` from raw component bytes.
    pub fn try_from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() <= INLINE_NAME_CAP {
            let mut buf = [0u8; INLINE_NAME_CAP];
            buf[..bytes.len()].copy_from_slice(bytes);
            Some(Self::Inline {
                len: bytes.len() as u8,
                bytes: buf,
            })
        } else {
            let mut vec = Vec::new();
            vec.try_reserve_exact(bytes.len()).ok()?;
            vec.extend_from_slice(bytes);
            Some(Self::Heap(vec.into_boxed_slice()))
        }
    }

    /// Construct a `CompactName` from bytes.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.len() <= INLINE_NAME_CAP {
            let mut buf = [0u8; INLINE_NAME_CAP];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self::Inline {
                len: bytes.len() as u8,
                bytes: buf,
            }
        } else {
            Self::Heap(Box::from(bytes))
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Inline { len, bytes } => &bytes[..usize::from(*len)],
            Self::Heap(slice) => slice,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::Inline { .. } => 0,
            Self::Heap(slice) => slice.len(),
        }
    }
}

impl PartialEq for CompactName {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl Eq for CompactName {}

impl PartialOrd for CompactName {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for CompactName {
    #[inline]
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.as_bytes().cmp(other.as_bytes())
    }
}

impl Hash for CompactName {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_bytes().hash(state);
    }
}

/// File type stored in directory entries and inode metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Regular,
    Directory,
    Symlink,
}

impl EntryKind {
    /// Decode `EntryKind` from POSIX/ext4 inode mode bits (`mode & 0xf000`).
    #[inline]
    pub const fn from_mode(mode: u16) -> Option<Self> {
        match mode & 0xf000 {
            0x8000 => Some(Self::Regular),
            0x4000 => Some(Self::Directory),
            0xa000 => Some(Self::Symlink),
            _ => None,
        }
    }

    /// Decode `EntryKind` from ext4 directory entry `file_type`.
    #[inline]
    pub const fn from_ext4_file_type(file_type: u8) -> Option<Self> {
        match file_type {
            1 => Some(Self::Regular),
            2 => Some(Self::Directory),
            7 => Some(Self::Symlink),
            _ => None,
        }
    }
}

/// FNV-1a 64-bit shard hash for `(mount, parent_inode, name)`.
#[inline]
pub fn dcache_shard_index(mount: u64, parent_inode: u32, name: &[u8]) -> usize {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    h ^= mount;
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    h ^= u64::from(parent_inode);
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    for &b in name {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((h ^ (h >> 32)) as usize) & (NUM_SHARDS - 1)
}

/// Borrowable key view enabling zero-allocation lookups in `BTreeMap<DcacheKey, _>`.
trait DcacheKeyRef {
    fn mount(&self) -> u64;
    fn parent_inode(&self) -> u32;
    fn name(&self) -> &[u8];
}

impl PartialEq for dyn DcacheKeyRef + '_ {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.mount() == other.mount()
            && self.parent_inode() == other.parent_inode()
            && self.name() == other.name()
    }
}

impl Eq for dyn DcacheKeyRef + '_ {}

impl PartialOrd for dyn DcacheKeyRef + '_ {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for dyn DcacheKeyRef + '_ {
    #[inline]
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.mount()
            .cmp(&other.mount())
            .then_with(|| self.parent_inode().cmp(&other.parent_inode()))
            .then_with(|| self.name().cmp(other.name()))
    }
}

/// Owned dentry cache key: `(mount, parent_inode, name)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DcacheKey {
    pub mount: u64,
    pub parent_inode: u32,
    pub name: CompactName,
}

impl DcacheKey {
    #[inline]
    pub fn shard_index(&self) -> usize {
        dcache_shard_index(self.mount, self.parent_inode, self.name.as_bytes())
    }
}

impl DcacheKeyRef for DcacheKey {
    #[inline]
    fn mount(&self) -> u64 {
        self.mount
    }
    #[inline]
    fn parent_inode(&self) -> u32 {
        self.parent_inode
    }
    #[inline]
    fn name(&self) -> &[u8] {
        self.name.as_bytes()
    }
}

impl PartialOrd for DcacheKey {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for DcacheKey {
    #[inline]
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.mount
            .cmp(&other.mount)
            .then_with(|| self.parent_inode.cmp(&other.parent_inode))
            .then_with(|| self.name.as_bytes().cmp(other.name.as_bytes()))
    }
}

impl<'a> Borrow<dyn DcacheKeyRef + 'a> for DcacheKey {
    #[inline]
    fn borrow(&self) -> &(dyn DcacheKeyRef + 'a) {
        self
    }
}

struct LookupDcacheKey<'a> {
    mount: u64,
    parent_inode: u32,
    name: &'a [u8],
}

impl DcacheKeyRef for LookupDcacheKey<'_> {
    #[inline]
    fn mount(&self) -> u64 {
        self.mount
    }
    #[inline]
    fn parent_inode(&self) -> u32 {
        self.parent_inode
    }
    #[inline]
    fn name(&self) -> &[u8] {
        self.name
    }
}

/// Cached dentry value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcacheValue {
    /// Authoritative dirent (from `readdir`, `follow_links == false`, or creation).
    /// Valid for both `follow_links == true` and `follow_links == false`, and
    /// survives unrelated namespace mutations in other directories.
    Positive { inode: u32, kind: EntryKind },
    /// Authoritative absence (from `follow_links == false`).
    Negative,
    /// Result of a `follow_links == true` lookup where the dirent may be a symlink.
    /// Valid ONLY while `follow_links == true`, caller `(uid, gid)` matches, and
    /// `ns_gen == current_namespace_gen`. Never overwrites an authoritative entry.
    FollowedPositive {
        inode: u32,
        kind: EntryKind,
        ns_gen: u64,
        uid: u32,
        gid: u32,
    },
    /// Negative result of a `follow_links == true` lookup (could be a dangling symlink).
    /// Valid ONLY while `follow_links == true`, caller `(uid, gid)` matches, and
    /// `ns_gen == current_namespace_gen`.
    FollowedNegative { ns_gen: u64, uid: u32, gid: u32 },
}

impl DcacheValue {
    #[inline]
    const fn is_authoritative(self) -> bool {
        matches!(self, Self::Positive { .. } | Self::Negative)
    }
}

/// Result of querying a single `(mount, parent_inode, name)` in `DcacheShard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcacheLookup {
    HitPositive { inode: u32, kind: EntryKind },
    HitNegative,
    Miss,
}

struct DcacheSlot {
    value: DcacheValue,
    lru_tick: AtomicU64,
}

/// One shard of the 64-way dentry cache.
///
/// Read lookups take `&self` so callers can hold a shared `RwLock::read()` across
/// all CPUs concurrently. Hot-entry LRU updates avoid atomic writes whenever the
/// slot is already the most recently used entry in the shard.
pub struct DcacheShard {
    entries: BTreeMap<DcacheKey, DcacheSlot>,
    clock: AtomicU64,
    capacity: usize,
}

impl Default for DcacheShard {
    fn default() -> Self {
        Self::new()
    }
}

impl DcacheShard {
    pub const fn new() -> Self {
        Self::with_capacity(DEFAULT_DCACHE_SHARD_CAP)
    }

    pub const fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            clock: AtomicU64::new(0),
            capacity,
        }
    }

    #[inline]
    fn touch(&self, slot: &DcacheSlot) {
        let target = self.clock.load(Ordering::Relaxed) | 1;
        if slot.lru_tick.load(Ordering::Relaxed) != target {
            slot.lru_tick.store(target, Ordering::Relaxed);
        }
    }

    #[inline]
    fn next_write_tick(&self) -> u64 {
        self.clock.fetch_add(2, Ordering::Relaxed).wrapping_add(2)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up `(mount, parent_inode, name)` under a shared read lock.
    pub fn get(
        &self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        follow: bool,
        uid: u32,
        gid: u32,
        current_ns_gen: u64,
    ) -> DcacheLookup {
        self.get_lazy_gen(mount, parent_inode, name, follow, uid, gid, || current_ns_gen).0
    }

    /// Like `get`, lazily reading `namespace_gen` only when the matched slot is
    /// a `Followed*` symlink entry (avoiding shared `NAMESPACE_GEN` cache-line
    /// reads on normal positive/negative hits) and returning `true` in `.1` if a
    /// `Followed*` symlink entry was used.
    #[allow(clippy::too_many_arguments)]
    pub fn get_lazy_gen(
        &self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        follow: bool,
        uid: u32,
        gid: u32,
        get_ns_gen: impl FnOnce() -> u64,
    ) -> (DcacheLookup, bool) {
        let key = LookupDcacheKey {
            mount,
            parent_inode,
            name,
        };
        let Some(slot) = self.entries.get(&key as &dyn DcacheKeyRef) else {
            return (DcacheLookup::Miss, false);
        };
        match slot.value {
            DcacheValue::Positive { inode, kind } => {
                self.touch(slot);
                (DcacheLookup::HitPositive { inode, kind }, false)
            }
            DcacheValue::Negative => {
                self.touch(slot);
                (DcacheLookup::HitNegative, false)
            }
            DcacheValue::FollowedPositive {
                inode,
                kind,
                ns_gen,
                uid: e_uid,
                gid: e_gid,
            } => {
                if follow && e_uid == uid && e_gid == gid && ns_gen == get_ns_gen() {
                    self.touch(slot);
                    (DcacheLookup::HitPositive { inode, kind }, true)
                } else {
                    (DcacheLookup::Miss, false)
                }
            }
            DcacheValue::FollowedNegative {
                ns_gen,
                uid: e_uid,
                gid: e_gid,
            } => {
                if follow && e_uid == uid && e_gid == gid && ns_gen == get_ns_gen() {
                    self.touch(slot);
                    (DcacheLookup::HitNegative, true)
                } else {
                    (DcacheLookup::Miss, false)
                }
            }
        }
    }

    /// Inspect authoritative state of `(mount, parent_inode, name)` without touching LRU:
    /// - `Some(Some(inode))` => authoritative positive entry with known inode
    /// - `Some(None)` => authoritative negative entry (known absent)
    /// - `None` => miss or non-authoritative followed entry
    pub fn peek_authoritative(
        &self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
    ) -> Option<Option<u32>> {
        self.peek_authoritative_kind(mount, parent_inode, name)
            .map(|opt| opt.map(|(ino, _)| ino))
    }

    pub fn peek_authoritative_kind(
        &self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
    ) -> Option<Option<(u32, EntryKind)>> {
        let key = LookupDcacheKey {
            mount,
            parent_inode,
            name,
        };
        let slot = self.entries.get(&key as &dyn DcacheKeyRef)?;
        match slot.value {
            DcacheValue::Positive { inode, kind } => Some(Some((inode, kind))),
            DcacheValue::Negative => Some(None),
            DcacheValue::FollowedPositive { .. } | DcacheValue::FollowedNegative { .. } => None,
        }
    }

    /// Insert or update a dentry only if `expected_gen == current_gen`.
    /// Never downgrades an authoritative entry to a `Followed*` entry.
    pub fn put_if_gen(
        &mut self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        value: DcacheValue,
        expected_gen: u64,
        current_gen: u64,
    ) -> bool {
        if expected_gen != current_gen
            || self.capacity == 0
            || name.is_empty()
            || name.len() > MAX_NAME_BYTES
            || name == b"."
            || name == b".."
        {
            return false;
        }
        let lookup = LookupDcacheKey {
            mount,
            parent_inode,
            name,
        };
        if let Some(existing) = self.entries.get_mut(&lookup as &dyn DcacheKeyRef) {
            if existing.value.is_authoritative() && !value.is_authoritative() {
                return false;
            }
            let tick = self.clock.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            existing.value = value;
            existing.lru_tick.store(tick, Ordering::Relaxed);
            return true;
        }
        if self.entries.len() >= self.capacity {
            self.evict_one();
        }
        let Some(owned_name) = CompactName::try_from_bytes(name) else {
            return false;
        };
        let tick = self.next_write_tick();
        self.entries.insert(
            DcacheKey {
                mount,
                parent_inode,
                name: owned_name,
            },
            DcacheSlot {
                value,
                lru_tick: AtomicU64::new(tick),
            },
        );
        true
    }

    fn evict_one(&mut self) -> bool {
        let victim = self
            .entries
            .iter()
            .min_by_key(|(_, slot)| slot.lru_tick.load(Ordering::Relaxed))
            .map(|(k, _)| k.clone());
        if let Some(key) = victim {
            self.entries.remove(&key);
            true
        } else {
            false
        }
    }

    /// Remove a single dentry `(mount, parent_inode, name)`.
    pub fn invalidate(&mut self, mount: u64, parent_inode: u32, name: &[u8]) -> bool {
        let lookup = LookupDcacheKey {
            mount,
            parent_inode,
            name,
        };
        self.entries.remove(&lookup as &dyn DcacheKeyRef).is_some()
    }

    /// Remove all entries belonging to `mount`.
    pub fn invalidate_mount(&mut self, mount: u64) {
        self.entries.retain(|k, _| k.mount != mount);
    }
}

/// Timestamp mirror matching `aluminos_ext4::Timestamp`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachedTimestamp {
    pub seconds: i64,
    pub nanoseconds: u32,
}

/// Lossless inode metadata mirror matching `aluminos_ext4::Metadata`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedMetadata {
    pub inode: u32,
    pub generation: u32,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub links: u32,
    pub size: u64,
    pub sectors: u64,
    pub accessed: CachedTimestamp,
    pub modified: CachedTimestamp,
    pub changed: CachedTimestamp,
    pub created: Option<CachedTimestamp>,
}

impl CachedMetadata {
    #[inline]
    pub const fn kind(&self) -> Option<EntryKind> {
        EntryKind::from_mode(self.mode)
    }

    /// Exact DAC permission check matching `aluminos_ext4::OpenAccess::permits`.
    /// No implicit uid-0 bypass.
    #[inline]
    pub const fn permits(&self, uid: u32, gid: u32, requested: u8) -> bool {
        let shift = if uid == self.uid {
            6
        } else if gid == self.gid {
            3
        } else {
            0
        };
        ((self.mode >> shift) as u8 & requested) == requested
    }
}

/// Inode metadata / directory cache key: `(mount, inode)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VfsInodeKey {
    pub mount: u64,
    pub inode: u32,
}

impl VfsInodeKey {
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

/// Snapshot returned from an `IcacheShard::get` hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IcacheHit {
    pub meta: CachedMetadata,
    pub meta_gen: u64,
    pub file_cache_gen: u64,
    /// When `false`, directory `mtime/ctime/links/size` changed (e.g. child
    /// created or removed), so terminal `stat()` must miss, while `uid/gid/mode`
    /// remain authoritative for intermediate directory traversal.
    pub stat_valid: bool,
}

struct IcacheSlot {
    meta: CachedMetadata,
    meta_gen: AtomicU64,
    epoch: u64,
    file_cache_gen: u64,
    stat_valid: AtomicBool,
    lru_tick: AtomicU64,
}

/// One shard of the 64-way inode metadata cache.
pub struct IcacheShard {
    entries: BTreeMap<VfsInodeKey, IcacheSlot>,
    clock: AtomicU64,
    capacity: usize,
}

impl Default for IcacheShard {
    fn default() -> Self {
        Self::new()
    }
}

impl IcacheShard {
    pub const fn new() -> Self {
        Self::with_capacity(DEFAULT_ICACHE_SHARD_CAP)
    }

    pub const fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            clock: AtomicU64::new(0),
            capacity,
        }
    }

    #[inline]
    fn touch(&self, slot: &IcacheSlot) {
        let target = self.clock.load(Ordering::Relaxed) | 1;
        if slot.lru_tick.load(Ordering::Relaxed) != target {
            slot.lru_tick.store(target, Ordering::Relaxed);
        }
    }

    #[inline]
    fn next_write_tick(&self) -> u64 {
        self.clock.fetch_add(2, Ordering::Relaxed).wrapping_add(2)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Look up inode metadata under a shared read lock.
    pub fn get(&self, key: VfsInodeKey, current_epoch: u64) -> Option<IcacheHit> {
        let slot = self.entries.get(&key)?;
        if slot.epoch != current_epoch {
            return None;
        }
        self.touch(slot);
        Some(IcacheHit {
            meta: slot.meta,
            meta_gen: slot.meta_gen.load(Ordering::Acquire),
            file_cache_gen: slot.file_cache_gen,
            stat_valid: slot.stat_valid.load(Ordering::Acquire),
        })
    }

    /// Insert or refresh inode metadata only if neither `namespace_gen` nor
    /// `icache_epoch` changed while the backend query was in flight.
    #[allow(clippy::too_many_arguments)]
    pub fn put_if_gen(
        &mut self,
        key: VfsInodeKey,
        meta: CachedMetadata,
        file_cache_gen: u64,
        expected_ns_gen: u64,
        current_ns_gen: u64,
        expected_epoch: u64,
        current_epoch: u64,
    ) -> bool {
        if expected_ns_gen != current_ns_gen
            || expected_epoch != current_epoch
            || self.capacity == 0
        {
            return false;
        }
        let tick = self.next_write_tick();
        if let Some(existing) = self.entries.get_mut(&key) {
            existing.meta = meta;
            existing.meta_gen.fetch_add(1, Ordering::Relaxed);
            existing.epoch = current_epoch;
            existing.file_cache_gen = file_cache_gen;
            existing.stat_valid.store(true, Ordering::Release);
            existing.lru_tick.store(tick, Ordering::Relaxed);
            return true;
        }
        if self.entries.len() >= self.capacity {
            self.evict_one();
        }
        self.entries.insert(
            key,
            IcacheSlot {
                meta,
                meta_gen: AtomicU64::new(1),
                epoch: current_epoch,
                file_cache_gen,
                stat_valid: AtomicBool::new(true),
                lru_tick: AtomicU64::new(tick),
            },
        );
        true
    }

    fn evict_one(&mut self) -> bool {
        let victim = self
            .entries
            .iter()
            .min_by_key(|(_, slot)| slot.lru_tick.load(Ordering::Relaxed))
            .map(|(&k, _)| k);
        if let Some(key) = victim {
            self.entries.remove(&key);
            true
        } else {
            false
        }
    }

    /// Completely remove an inode from this shard (chmod, unlink, truncate, etc.).
    pub fn invalidate(&mut self, key: VfsInodeKey) -> bool {
        self.entries.remove(&key).is_some()
    }

    /// Shared-read-lock fast path for marking a cached parent directory's stat
    /// fields stale without taking an exclusive write lock on the shard.
    /// Returns `Some(changed_or_present)` if handled under `&self`, or `None` if
    /// the entry exists as a non-directory and must be removed under `&mut self`.
    pub fn invalidate_dir_stat_shared(&self, key: VfsInodeKey) -> Option<bool> {
        let Some(slot) = self.entries.get(&key) else {
            return Some(false);
        };
        if slot.meta.kind() == Some(EntryKind::Directory) {
            if slot.stat_valid.load(Ordering::Relaxed) {
                slot.stat_valid.store(false, Ordering::Release);
                slot.meta_gen.fetch_add(1, Ordering::Relaxed);
            }
            Some(true)
        } else {
            None
        }
    }

    /// Mark a parent directory's stat fields stale (child created/removed) while
    /// preserving its `uid/gid/mode` for intermediate path traversal.
    pub fn invalidate_dir_stat(&mut self, key: VfsInodeKey) -> bool {
        if let Some(slot) = self.entries.get_mut(&key) {
            if slot.meta.kind() == Some(EntryKind::Directory) {
                if slot.stat_valid.load(Ordering::Relaxed) {
                    slot.stat_valid.store(false, Ordering::Release);
                    slot.meta_gen.fetch_add(1, Ordering::Relaxed);
                }
                return true;
            }
            self.entries.remove(&key);
            return true;
        }
        false
    }

    /// Update a cached inode's size in place (e.g. after write/truncate).
    pub fn update_size(&mut self, key: VfsInodeKey, new_size: u64) -> bool {
        if let Some(slot) = self.entries.get_mut(&key) {
            slot.meta.size = new_size;
            slot.meta_gen.fetch_add(1, Ordering::Relaxed);
            let tick = self.clock.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            slot.lru_tick.store(tick, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// Refresh a cached inode's committed size and `file_cache_gen` after a
    /// clean writeback completion without bumping the global `icache_epoch`.
    pub fn update_after_writeback(
        &mut self,
        key: VfsInodeKey,
        new_size: u64,
        new_file_cache_gen: u64,
        current_epoch: u64,
    ) -> bool {
        if let Some(slot) = self.entries.get_mut(&key) {
            if slot.epoch != current_epoch {
                self.entries.remove(&key);
                return false;
            }
            slot.meta.size = new_size;
            slot.file_cache_gen = new_file_cache_gen;
            slot.meta_gen.fetch_add(1, Ordering::Relaxed);
            let tick = self.clock.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            slot.lru_tick.store(tick, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// Remove all entries belonging to `mount`.
    pub fn invalidate_mount(&mut self, mount: u64) {
        self.entries.retain(|k, _| k.mount != mount);
    }
}

/// Compact owned directory entry stored inside `Arc<[CachedDirEntry]>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedDirEntry {
    pub inode: u32,
    pub kind: EntryKind,
    pub name: CompactName,
}

impl CachedDirEntry {
    #[inline]
    pub fn estimated_bytes(&self) -> usize {
        core::mem::size_of::<Self>() + self.name.heap_bytes()
    }
}

struct DirCacheSlot {
    entries: Arc<[CachedDirEntry]>,
    bytes: usize,
    lru_tick: AtomicU64,
}

/// One shard of the 64-way directory listing cache.
pub struct DirCacheShard {
    entries: BTreeMap<VfsInodeKey, DirCacheSlot>,
    bytes: usize,
    clock: AtomicU64,
}

impl Default for DirCacheShard {
    fn default() -> Self {
        Self::new()
    }
}

impl DirCacheShard {
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            bytes: 0,
            clock: AtomicU64::new(0),
        }
    }

    #[inline]
    fn touch(&self, slot: &DirCacheSlot) {
        let target = self.clock.load(Ordering::Relaxed) | 1;
        if slot.lru_tick.load(Ordering::Relaxed) != target {
            slot.lru_tick.store(target, Ordering::Relaxed);
        }
    }

    #[inline]
    fn next_write_tick(&self) -> u64 {
        self.clock.fetch_add(2, Ordering::Relaxed).wrapping_add(2)
    }

    #[inline]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Zero-copy shared directory snapshot lookup under a shared read lock.
    pub fn get(&self, key: VfsInodeKey) -> Option<Arc<[CachedDirEntry]>> {
        let slot = self.entries.get(&key)?;
        self.touch(slot);
        Some(Arc::clone(&slot.entries))
    }

    /// Estimate memory footprint of a cached directory listing slice.
    pub fn slice_bytes(entries: &[CachedDirEntry]) -> usize {
        let mut total = core::mem::size_of::<DirCacheSlot>() + 32;
        for e in entries {
            total = total.saturating_add(e.estimated_bytes());
        }
        total
    }

    /// Insert a directory listing snapshot if `expected_ns_gen == current_ns_gen`.
    /// Returns the signed change in cached bytes for global budget tracking.
    pub fn put_if_gen(
        &mut self,
        key: VfsInodeKey,
        entries: Arc<[CachedDirEntry]>,
        expected_ns_gen: u64,
        current_ns_gen: u64,
        max_single_bytes: usize,
    ) -> isize {
        if expected_ns_gen != current_ns_gen || max_single_bytes == 0 {
            return 0;
        }
        let new_bytes = Self::slice_bytes(&entries);
        if new_bytes > max_single_bytes {
            return 0;
        }
        let tick = self.next_write_tick();
        let old_bytes = self
            .entries
            .insert(
                key,
                DirCacheSlot {
                    entries,
                    bytes: new_bytes,
                    lru_tick: AtomicU64::new(tick),
                },
            )
            .map_or(0, |old| old.bytes);
        self.bytes = self.bytes.saturating_sub(old_bytes).saturating_add(new_bytes);
        new_bytes as isize - old_bytes as isize
    }

    /// Invalidate a directory listing, returning freed bytes.
    pub fn invalidate(&mut self, key: VfsInodeKey) -> usize {
        if let Some(old) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.bytes);
            old.bytes
        } else {
            0
        }
    }

    /// Update an already-cached directory snapshot in place by appending or
    /// updating `entry` (keeps small/medium directories authoritatively warm
    /// across creates instead of discarding the snapshot). Falls back to
    /// invalidation if the snapshot exceeds 512 entries or allocation fails.
    pub fn insert_entry(&mut self, key: VfsInodeKey, entry: CachedDirEntry) -> isize {
        const MAX_INPLACE_ENTRIES: usize = 512;
        let Some(slot) = self.entries.get(&key) else {
            return 0;
        };
        if slot.entries.len() >= MAX_INPLACE_ENTRIES {
            return -(self.invalidate(key) as isize);
        }
        let mut next = Vec::new();
        if next.try_reserve_exact(slot.entries.len() + 1).is_err() {
            return -(self.invalidate(key) as isize);
        }
        let mut replaced = false;
        for existing in slot.entries.iter() {
            if existing.name.as_bytes() == entry.name.as_bytes() {
                next.push(entry.clone());
                replaced = true;
            } else {
                next.push(existing.clone());
            }
        }
        if !replaced {
            next.push(entry);
        }
        let arc: Arc<[CachedDirEntry]> = Arc::from(next);
        let new_bytes = Self::slice_bytes(&arc);
        let tick = self.next_write_tick();
        let old_bytes = self
            .entries
            .insert(
                key,
                DirCacheSlot {
                    entries: arc,
                    bytes: new_bytes,
                    lru_tick: AtomicU64::new(tick),
                },
            )
            .map_or(0, |old| old.bytes);
        self.bytes = self.bytes.saturating_sub(old_bytes).saturating_add(new_bytes);
        new_bytes as isize - old_bytes as isize
    }

    /// Update an already-cached directory snapshot in place by removing `name`.
    pub fn remove_entry(&mut self, key: VfsInodeKey, name: &[u8]) -> isize {
        let Some(slot) = self.entries.get(&key) else {
            return 0;
        };
        if !slot.entries.iter().any(|e| e.name.as_bytes() == name) {
            return 0;
        }
        let mut next = Vec::new();
        if next
            .try_reserve_exact(slot.entries.len().saturating_sub(1))
            .is_err()
        {
            return -(self.invalidate(key) as isize);
        }
        for existing in slot.entries.iter() {
            if existing.name.as_bytes() != name {
                next.push(existing.clone());
            }
        }
        let arc: Arc<[CachedDirEntry]> = Arc::from(next);
        let new_bytes = Self::slice_bytes(&arc);
        let tick = self.next_write_tick();
        let old_bytes = self
            .entries
            .insert(
                key,
                DirCacheSlot {
                    entries: arc,
                    bytes: new_bytes,
                    lru_tick: AtomicU64::new(tick),
                },
            )
            .map_or(0, |old| old.bytes);
        self.bytes = self.bytes.saturating_sub(old_bytes).saturating_add(new_bytes);
        new_bytes as isize - old_bytes as isize
    }

    /// Evict the least recently used directory listing in this shard, returning freed bytes.
    pub fn evict_one(&mut self) -> usize {
        let victim = self
            .entries
            .iter()
            .min_by_key(|(_, slot)| slot.lru_tick.load(Ordering::Relaxed))
            .map(|(&k, _)| k);
        if let Some(key) = victim {
            self.invalidate(key)
        } else {
            0
        }
    }

    /// Remove all directory listings belonging to `mount`, returning freed bytes.
    pub fn invalidate_mount(&mut self, mount: u64) -> usize {
        let mut removed = 0usize;
        self.entries.retain(|k, slot| {
            if k.mount == mount {
                removed = removed.saturating_add(slot.bytes);
                false
            } else {
                true
            }
        });
        self.bytes = self.bytes.saturating_sub(removed);
        removed
    }
}

/// Outcome of a cached multi-component path resolution with DAC enforcement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveOutcome {
    /// Complete resolution hit in dcache + icache.
    Hit(IcacheHit),
    /// Proven absent via a cached negative dentry (after verifying parent `x` DAC).
    NotFound,
    /// Proven non-directory intermediate component.
    NotDirectory,
    /// Proven DAC execute denial on an intermediate directory.
    Denied,
    /// Cache miss, invalid/special path syntax, `".."`, or symlink requiring owner resolution.
    Miss,
}

/// Validate path syntax matching `services/ext4/src/path.rs` (`prepare` / `prepare_relative`)
/// while bailing out (`None`) on `".."` or malformed paths so the ext4 owner
/// remains authoritative for error codes and on-disk `..` resolution.
fn validate_walk_path(path: &str, absolute: bool) -> Option<&str> {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.as_bytes().contains(&0) {
        return None;
    }
    if absolute {
        if path == "/" {
            return Some("");
        }
        if !path.starts_with('/') {
            return None;
        }
        let rest = &path[1..];
        for comp in rest.split('/') {
            if comp.is_empty()
                || comp.len() > MAX_NAME_BYTES
                || comp == "."
                || comp == ".."
            {
                return None;
            }
        }
        Some(rest)
    } else {
        if path.starts_with('/') {
            return None;
        }
        for comp in path.split('/') {
            if comp.is_empty() || comp.len() > MAX_NAME_BYTES || comp == ".." {
                return None;
            }
        }
        Some(path)
    }
}

/// Walk a multi-component path across sharded dcache + icache, enforcing ext4
/// DAC execute (`x`) permission on every traversed directory and bailing out to
/// the ext4 owner on any cache miss or followed symlink (V7).
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_with<FD, FI>(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    dcache_lookup: FD,
    icache_lookup: FI,
) -> ResolveOutcome
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
{
    resolve_path_inner(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        current_ns_gen,
        true,
        false,
        dcache_lookup,
        icache_lookup,
        |_, _, _| {},
    )
}

/// Like `resolve_path_with`, invoking `on_parent(dir_inode)` once the verified
/// real parent directory of the terminal component is resolved.
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_with_parent_hook<FD, FI, FP>(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    require_terminal_stat_valid: bool,
    dcache_lookup: FD,
    icache_lookup: FI,
    mut on_parent: FP,
) -> ResolveOutcome
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
    FP: FnMut(u32),
{
    resolve_path_inner(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        current_ns_gen,
        require_terminal_stat_valid,
        false,
        dcache_lookup,
        icache_lookup,
        |_, dir_inode, is_last| {
            if is_last {
                on_parent(dir_inode);
            }
        },
    )
}

/// Like `resolve_path_with_parent_hook`, invoking `on_dir(prefix_len, dir_inode, is_last)`
/// for every verified directory prefix along `path`. When `start_verified_dir` is true,
/// the caller proves `start_inode` was already verified as a `Directory` with `x` permission
/// for `(uid, gid)` under the current directory-tree epoch, skipping the initial `icache` read.
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_with_dir_hook<FD, FI, FDir>(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    require_terminal_stat_valid: bool,
    start_verified_dir: bool,
    dcache_lookup: FD,
    icache_lookup: FI,
    on_dir: FDir,
) -> ResolveOutcome
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
    FDir: FnMut(usize, u32, bool),
{
    resolve_path_inner(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        current_ns_gen,
        require_terminal_stat_valid,
        start_verified_dir,
        dcache_lookup,
        icache_lookup,
        on_dir,
    )
}

/// Walk a multi-component path for traversal identity `(inode, mode, uid, gid)`
/// where terminal directories with `stat_valid == false` (after child create or
/// unlink) remain valid hits.
#[allow(clippy::too_many_arguments)]
pub fn resolve_path_traversal_with<FD, FI>(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    dcache_lookup: FD,
    icache_lookup: FI,
) -> ResolveOutcome
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
{
    resolve_path_inner(
        mount,
        start_inode,
        path,
        absolute,
        follow_links,
        uid,
        gid,
        current_ns_gen,
        false,
        false,
        dcache_lookup,
        icache_lookup,
        |_, _, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_path_inner<FD, FI, FDir>(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    require_terminal_stat_valid: bool,
    start_verified_dir: bool,
    mut dcache_lookup: FD,
    mut icache_lookup: FI,
    mut on_dir: FDir,
) -> ResolveOutcome
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
    FDir: FnMut(usize, u32, bool),
{
    let Some(rest) = validate_walk_path(path, absolute) else {
        return ResolveOutcome::Miss;
    };

    if rest.is_empty() {
        // Exact "/" lookup.
        return match icache_lookup(VfsInodeKey::new(mount, start_inode)) {
            Some(hit) if !require_terminal_stat_valid || hit.stat_valid => ResolveOutcome::Hit(hit),
            _ => ResolveOutcome::Miss,
        };
    }

    let mut cur_inode = start_inode;
    let mut iter = rest.split('/').peekable();
    let mut first_step = true;
    let mut prefix_len = 0usize;

    while let Some(comp) = iter.next() {
        let is_last = iter.peek().is_none();

        if !(first_step && start_verified_dir) {
            // Check current directory inode for type + execute (x) permission BEFORE
            // consulting dcache for its children (never leak existence in a non-x dir).
            let Some(dir_hit) = icache_lookup(VfsInodeKey::new(mount, cur_inode)) else {
                return ResolveOutcome::Miss;
            };
            match dir_hit.meta.kind() {
                Some(EntryKind::Directory) => {
                    if !dir_hit.meta.permits(uid, gid, 1) {
                        return ResolveOutcome::Denied;
                    }
                }
                Some(EntryKind::Symlink) => return ResolveOutcome::Miss,
                Some(EntryKind::Regular) => return ResolveOutcome::NotDirectory,
                None => return ResolveOutcome::Miss,
            }
        }
        first_step = false;

        if comp == "." {
            // Relative "." stays on `cur_inode` after checking its `x` bit.
            continue;
        }
        if prefix_len > 0 || is_last {
            on_dir(prefix_len, cur_inode, is_last);
        }

        // Intermediate components always follow symlinks; terminal obeys `follow_links`.
        let step_follow = if is_last { follow_links } else { true };
        match dcache_lookup(
            mount,
            cur_inode,
            comp.as_bytes(),
            step_follow,
            uid,
            gid,
            current_ns_gen,
        ) {
            DcacheLookup::Miss => return ResolveOutcome::Miss,
            DcacheLookup::HitNegative => return ResolveOutcome::NotFound,
            DcacheLookup::HitPositive { inode, kind } => {
                if kind == EntryKind::Symlink && step_follow {
                    // Never falsely resolve a symlink as a regular file/dir when following.
                    return ResolveOutcome::Miss;
                }
                cur_inode = inode;
            }
        }
        if !is_last {
            prefix_len = if prefix_len == 0 {
                if absolute { 1 + comp.len() } else { comp.len() }
            } else {
                prefix_len + 1 + comp.len()
            };
        }
    }

    let Some(term_hit) = icache_lookup(VfsInodeKey::new(mount, cur_inode)) else {
        return ResolveOutcome::Miss;
    };
    if require_terminal_stat_valid && !term_hit.stat_valid {
        return ResolveOutcome::Miss;
    }
    if term_hit.meta.kind() == Some(EntryKind::Symlink) && follow_links {
        return ResolveOutcome::Miss;
    }
    ResolveOutcome::Hit(term_hit)
}

/// Walk all intermediate directory components of `path` to identify the cached
/// `(parent_inode, last_component)` pair for populating `dcache` after a backend miss.
///
/// Verifies every intermediate directory (including the returned `parent_inode`)
/// is a `Directory` with `x` permission for `(uid, gid)`, and bails out on any
/// symlink or cache miss.
#[allow(clippy::too_many_arguments)]
pub fn resolve_parent_with<'a, FD, FI>(
    mount: u64,
    start_inode: u32,
    path: &'a str,
    absolute: bool,
    follow_intermediate: bool,
    uid: u32,
    gid: u32,
    current_ns_gen: u64,
    mut dcache_lookup: FD,
    mut icache_lookup: FI,
) -> Option<(u32, &'a str)>
where
    FD: FnMut(u64, u32, &[u8], bool, u32, u32, u64) -> DcacheLookup,
    FI: FnMut(VfsInodeKey) -> Option<IcacheHit>,
{
    let rest = validate_walk_path(path, absolute)?;
    if rest.is_empty() {
        return None;
    }

    let mut cur_inode = start_inode;
    let mut iter = rest.split('/').peekable();

    while let Some(comp) = iter.next() {
        let is_last = iter.peek().is_none();
        if is_last {
            if comp == "." {
                return None;
            }
            let dir_hit = icache_lookup(VfsInodeKey::new(mount, cur_inode))?;
            if dir_hit.meta.kind() != Some(EntryKind::Directory)
                || !dir_hit.meta.permits(uid, gid, 1)
            {
                return None;
            }
            return Some((cur_inode, comp));
        }

        let dir_hit = icache_lookup(VfsInodeKey::new(mount, cur_inode))?;
        if dir_hit.meta.kind() != Some(EntryKind::Directory)
            || !dir_hit.meta.permits(uid, gid, 1)
        {
            return None;
        }
        if comp == "." {
            continue;
        }
        match dcache_lookup(
            mount,
            cur_inode,
            comp.as_bytes(),
            follow_intermediate,
            uid,
            gid,
            current_ns_gen,
        ) {
            DcacheLookup::HitPositive {
                inode,
                kind: EntryKind::Directory,
            } => {
                cur_inode = inode;
            }
            _ => return None,
        }
    }
    None
}

/// Configuration for a standalone `VfsCache` instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsCacheConfig {
    pub dcache_shard_cap: usize,
    pub icache_shard_cap: usize,
    pub dircache_max_bytes: usize,
}

impl Default for VfsCacheConfig {
    fn default() -> Self {
        Self {
            dcache_shard_cap: DEFAULT_DCACHE_SHARD_CAP,
            icache_shard_cap: DEFAULT_ICACHE_SHARD_CAP,
            dircache_max_bytes: DEFAULT_DIRCACHE_MAX_BYTES,
        }
    }
}

/// Standalone 64-shard VFS cache aggregating dcache, icache, and dircache.
pub struct VfsCache {
    dcache: [DcacheShard; NUM_SHARDS],
    icache: [IcacheShard; NUM_SHARDS],
    dircache: [DirCacheShard; NUM_SHARDS],
    namespace_gen: AtomicU64,
    icache_epoch: AtomicU64,
    dircache_bytes: AtomicUsize,
    dircache_max_bytes: usize,
    dircache_evict_cursor: AtomicUsize,
}

impl Default for VfsCache {
    fn default() -> Self {
        Self::new(VfsCacheConfig::default())
    }
}

impl VfsCache {
    pub fn new(config: VfsCacheConfig) -> Self {
        Self {
            dcache: core::array::from_fn(|_| DcacheShard::with_capacity(config.dcache_shard_cap)),
            icache: core::array::from_fn(|_| IcacheShard::with_capacity(config.icache_shard_cap)),
            dircache: core::array::from_fn(|_| DirCacheShard::new()),
            namespace_gen: AtomicU64::new(1),
            icache_epoch: AtomicU64::new(1),
            dircache_bytes: AtomicUsize::new(0),
            dircache_max_bytes: config.dircache_max_bytes,
            dircache_evict_cursor: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn namespace_gen(&self) -> u64 {
        self.namespace_gen.load(Ordering::Acquire)
    }

    #[inline]
    pub fn bump_namespace_gen(&self) -> u64 {
        self.namespace_gen.fetch_add(1, Ordering::AcqRel)
    }

    #[inline]
    pub fn icache_epoch(&self) -> u64 {
        self.icache_epoch.load(Ordering::Acquire)
    }

    #[inline]
    pub fn bump_icache_epoch(&self) -> u64 {
        self.icache_epoch.fetch_add(1, Ordering::AcqRel)
    }

    #[inline]
    pub fn dircache_bytes(&self) -> usize {
        self.dircache_bytes.load(Ordering::Relaxed)
    }

    #[inline]
    fn apply_dir_delta(&self, delta: isize) {
        if delta > 0 {
            self.dircache_bytes
                .fetch_add(delta as usize, Ordering::Relaxed);
        } else if delta < 0 {
            let sub = (-delta) as usize;
            let _ = self
                .dircache_bytes
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                    Some(cur.saturating_sub(sub))
                });
        }
    }

    fn evict_dircache_if_needed(&mut self) {
        let mut empty_streak = 0usize;
        while self.dircache_bytes.load(Ordering::Relaxed) > self.dircache_max_bytes
            && empty_streak < NUM_SHARDS
        {
            let idx =
                self.dircache_evict_cursor.fetch_add(1, Ordering::Relaxed) & (NUM_SHARDS - 1);
            let freed = self.dircache[idx].evict_one();
            if freed == 0 {
                empty_streak += 1;
            } else {
                empty_streak = 0;
                self.apply_dir_delta(-(freed as isize));
            }
        }
    }

    pub fn get_dentry(
        &self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        follow: bool,
        uid: u32,
        gid: u32,
    ) -> DcacheLookup {
        let idx = dcache_shard_index(mount, parent_inode, name);
        self.dcache[idx].get(
            mount,
            parent_inode,
            name,
            follow,
            uid,
            gid,
            self.namespace_gen(),
        )
    }

    pub fn put_dentry_if_gen(
        &mut self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        value: DcacheValue,
        expected_gen: u64,
    ) -> bool {
        let idx = dcache_shard_index(mount, parent_inode, name);
        let cur_gen = self.namespace_gen();
        self.dcache[idx].put_if_gen(mount, parent_inode, name, value, expected_gen, cur_gen)
    }

    pub fn invalidate_dentry(&mut self, mount: u64, parent_inode: u32, name: &[u8]) -> bool {
        let idx = dcache_shard_index(mount, parent_inode, name);
        self.dcache[idx].invalidate(mount, parent_inode, name)
    }

    pub fn get_inode(&self, mount: u64, inode: u32) -> Option<IcacheHit> {
        let key = VfsInodeKey::new(mount, inode);
        self.icache[key.shard_index()].get(key, self.icache_epoch())
    }

    pub fn put_inode_if_gen(
        &mut self,
        mount: u64,
        meta: CachedMetadata,
        file_cache_gen: u64,
        expected_ns_gen: u64,
        expected_epoch: u64,
    ) -> bool {
        let key = VfsInodeKey::new(mount, meta.inode);
        let cur_ns = self.namespace_gen();
        let cur_ep = self.icache_epoch();
        self.icache[key.shard_index()].put_if_gen(
            key,
            meta,
            file_cache_gen,
            expected_ns_gen,
            cur_ns,
            expected_epoch,
            cur_ep,
        )
    }

    pub fn invalidate_inode(&mut self, mount: u64, inode: u32) -> bool {
        let key = VfsInodeKey::new(mount, inode);
        self.icache[key.shard_index()].invalidate(key)
    }

    pub fn invalidate_dir_stat(&mut self, mount: u64, inode: u32) -> bool {
        let key = VfsInodeKey::new(mount, inode);
        self.icache[key.shard_index()].invalidate_dir_stat(key)
    }

    pub fn update_size(&mut self, mount: u64, inode: u32, new_size: u64) -> bool {
        let key = VfsInodeKey::new(mount, inode);
        self.icache[key.shard_index()].update_size(key, new_size)
    }

    pub fn get_dir(&self, mount: u64, dir_inode: u32) -> Option<Arc<[CachedDirEntry]>> {
        let key = VfsInodeKey::new(mount, dir_inode);
        self.dircache[key.shard_index()].get(key)
    }

    pub fn put_dir_if_gen(
        &mut self,
        mount: u64,
        dir_inode: u32,
        entries: Arc<[CachedDirEntry]>,
        expected_ns_gen: u64,
    ) -> bool {
        let key = VfsInodeKey::new(mount, dir_inode);
        let cur_ns = self.namespace_gen();
        let max_bytes = self.dircache_max_bytes;
        let delta = self.dircache[key.shard_index()].put_if_gen(
            key,
            entries,
            expected_ns_gen,
            cur_ns,
            max_bytes,
        );
        self.apply_dir_delta(delta);
        if delta > 0 {
            self.evict_dircache_if_needed();
        }
        delta != 0
    }

    pub fn invalidate_dir(&mut self, mount: u64, dir_inode: u32) -> usize {
        let key = VfsInodeKey::new(mount, dir_inode);
        let freed = self.dircache[key.shard_index()].invalidate(key);
        if freed > 0 {
            self.apply_dir_delta(-(freed as isize));
        }
        freed
    }

    /// Resolve a full path across shards with DAC checks.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_path(
        &self,
        mount: u64,
        start_inode: u32,
        path: &str,
        absolute: bool,
        follow_links: bool,
        uid: u32,
        gid: u32,
    ) -> ResolveOutcome {
        let ns_gen = self.namespace_gen();
        let epoch = self.icache_epoch();
        resolve_path_with(
            mount,
            start_inode,
            path,
            absolute,
            follow_links,
            uid,
            gid,
            ns_gen,
            |m, p, name, fol, u, g, gen_now| {
                self.dcache[dcache_shard_index(m, p, name)].get(m, p, name, fol, u, g, gen_now)
            },
            |key| self.icache[key.shard_index()].get(key, epoch),
        )
    }

    /// Targeted invalidation on create/mkdir/symlink in `parent_inode`.
    pub fn on_create(&mut self, mount: u64, parent_inode: u32, name: &[u8], new_inode: Option<u32>) {
        self.bump_namespace_gen();
        self.invalidate_dentry(mount, parent_inode, name);
        self.invalidate_dir(mount, parent_inode);
        self.invalidate_dir_stat(mount, parent_inode);
        if let Some(ino) = new_inode {
            self.invalidate_inode(mount, ino);
        }
    }

    /// Targeted invalidation on remove/unlink/rmdir in `parent_inode`.
    pub fn on_remove(&mut self, mount: u64, parent_inode: u32, name: &[u8]) {
        let state = self.dcache[dcache_shard_index(mount, parent_inode, name)]
            .peek_authoritative(mount, parent_inode, name);
        self.bump_namespace_gen();
        self.invalidate_dentry(mount, parent_inode, name);
        self.invalidate_dir(mount, parent_inode);
        self.invalidate_dir_stat(mount, parent_inode);
        match state {
            Some(Some(child_inode)) => {
                self.invalidate_inode(mount, child_inode);
            }
            Some(None) => {}
            None => {
                self.bump_icache_epoch();
            }
        }
    }

    /// Targeted invalidation on rename from `(src_parent, old_name)` to `(dst_parent, new_name)`.
    pub fn on_rename(
        &mut self,
        mount: u64,
        src_parent: u32,
        old_name: &[u8],
        dst_parent: u32,
        new_name: &[u8],
    ) {
        let old_state = self.dcache[dcache_shard_index(mount, src_parent, old_name)]
            .peek_authoritative(mount, src_parent, old_name);
        let new_state = self.dcache[dcache_shard_index(mount, dst_parent, new_name)]
            .peek_authoritative(mount, dst_parent, new_name);
        self.bump_namespace_gen();
        self.invalidate_dentry(mount, src_parent, old_name);
        self.invalidate_dentry(mount, dst_parent, new_name);
        self.invalidate_dir(mount, src_parent);
        if dst_parent != src_parent {
            self.invalidate_dir(mount, dst_parent);
        }
        self.invalidate_dir_stat(mount, src_parent);
        if dst_parent != src_parent {
            self.invalidate_dir_stat(mount, dst_parent);
        }
        match (old_state, new_state) {
            (Some(old_opt), Some(new_opt)) => {
                if let Some(ino) = old_opt {
                    self.invalidate_inode(mount, ino);
                }
                if let Some(ino) = new_opt {
                    self.invalidate_inode(mount, ino);
                }
            }
            _ => {
                self.bump_icache_epoch();
            }
        }
    }

    /// Targeted invalidation on chmod of `inode`.
    pub fn on_chmod(&mut self, mount: u64, inode: u32) {
        self.bump_namespace_gen();
        self.invalidate_inode(mount, inode);
    }

    pub fn dcache_total_entries(&self) -> usize {
        self.dcache.iter().map(|s| s.len()).sum()
    }

    pub fn icache_total_entries(&self) -> usize {
        self.icache.iter().map(|s| s.len()).sum()
    }

    pub fn dircache_total_entries(&self) -> usize {
        self.dircache.iter().map(|s| s.len()).sum()
    }
}

/// Maximum number of unmaterialized virtual namespace nodes kept in RAM before
/// new creations fall back to synchronous ext4 materialization / backpressure.
pub const MAX_PENDING_NODES: usize = 4096;

/// Error returned by virtual write-back namespace mutations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsPendingError {
    AlreadyExists,
    NotFound,
    NotDirectory,
    IsDirectory,
    NotEmpty,
    Denied,
    InvalidName,
    CapacityFull,
    BusyMaterializing,
    OpenDirectory,
}

/// One pending (unmaterialized) file or directory in the VFS write-back
/// namespace cache, analogous to a newly created Linux dcache/icache entry
/// awaiting background ext4/JBD2 commit.
#[derive(Clone, Debug)]
pub struct PendingNode {
    pub mount: u64,
    pub vino: u32,
    pub parent_ino: u32,
    pub name: CompactName,
    pub kind: EntryKind,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub created_ns: u64,
    pub ts: CachedTimestamp,
    pub open_handles: u32,
    pub unlinked: bool,
    pub child_count: u32,
    pub subdir_count: u32,
    pub materializing: bool,
}

impl PendingNode {
    /// Synthesize authoritative ext4-compatible `CachedMetadata` for this
    /// virtual inode (file size is overlaid from `file_cache` by callers).
    pub fn to_cached_metadata(&self) -> CachedMetadata {
        let (links, size, sectors) = match self.kind {
            EntryKind::Directory => (2u32.saturating_add(self.subdir_count), 4096u64, 8u64),
            EntryKind::Regular | EntryKind::Symlink => {
                (if self.unlinked { 0 } else { 1 }, 0, 0)
            }
        };
        CachedMetadata {
            inode: self.vino,
            generation: 1,
            mode: self.mode,
            uid: self.uid,
            gid: self.gid,
            links,
            size,
            sectors,
            accessed: self.ts,
            modified: self.ts,
            changed: self.ts,
            created: Some(self.ts),
        }
    }
}

/// Single top-down step handed to ext4 to materialize one virtual node whose
/// parent directory already exists on disk (`!is_virtual_inode(parent_real_ino)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializeStep {
    pub mount: u64,
    pub vino: u32,
    pub parent_real_ino: u32,
    pub name: CompactName,
    pub kind: EntryKind,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub ts: CachedTimestamp,
}

/// Outcome of requesting materialization for a specific virtual inode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaterializeTarget {
    /// The virtual inode was already materialized to this real inode number.
    AlreadyMaterialized(u32),
    /// The virtual inode is unlinked or no longer exists.
    UnlinkedOrMissing,
    /// The topmost unmaterialized ancestor is already being materialized by
    /// another actor (`ext4_owner` or another thread); caller should yield and retry.
    BusyWait,
    /// Claimed the topmost unmaterialized ancestor for immediate ext4 creation.
    Step(MaterializeStep),
}

/// Result of removing a virtual file or directory directly in RAM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemovedVirtual {
    pub vino: u32,
    pub kind: EntryKind,
    /// `true` when no open handles remain and `file_cache` state can be dropped immediately.
    pub discard_cache_now: bool,
}

/// Result of committing a materialized virtual node into real ext4.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedCommit {
    pub parent_ino: u32,
    pub name: CompactName,
    pub kind: EntryKind,
}

/// Deferred VFS write-back namespace table holding newly created files and
/// directories in RAM prior to background or explicit (`fsync`/complex op/shutdown)
/// ext4 materialization.
///
/// Ephemeral `mkdir`/`create`/`write`/`unlink`/`rmdir` lifecycles collapse
/// completely in RAM with zero disk/IPC traffic, while surviving nodes flush in
/// strict topological (parent-before-child) order on the 5-second writeback timer,
/// memory/capacity pressure, `fsync`, complex namespace operations, or clean shutdown.
pub struct PendingNamespace {
    nodes: BTreeMap<(u64, u32), PendingNode>,
    children: BTreeMap<(u64, u32), BTreeMap<CompactName, u32>>,
    redirects: BTreeMap<(u64, u32), u32>,
    next_vino: u32,
}

impl Default for PendingNamespace {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingNamespace {
    pub const fn new() -> Self {
        Self {
            nodes: BTreeMap::new(),
            children: BTreeMap::new(),
            redirects: BTreeMap::new(),
            next_vino: VIRTUAL_INODE_BIT | 1,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns `true` if any live (non-unlinked) virtual node exists for `mount`.
    pub fn has_linked_nodes(&self, mount: Option<u64>) -> bool {
        self.nodes
            .values()
            .any(|n| !n.unlinked && mount.is_none_or(|m| n.mount == m))
    }

    /// Returns the oldest `created_ns` among live (non-unlinked) virtual nodes.
    pub fn oldest_created_ns(&self, mount: Option<u64>) -> Option<u64> {
        self.nodes
            .values()
            .filter(|n| !n.unlinked && mount.is_none_or(|m| n.mount == m))
            .map(|n| n.created_ns)
            .min()
    }

    /// Follow `redirects` if `inode` is a virtual inode that has already been
    /// materialized to a real ext4 inode.
    #[inline]
    pub fn resolve_live_inode(&self, mount: u64, inode: u32) -> u32 {
        if !is_virtual_inode(inode) {
            return inode;
        }
        self.redirects.get(&(mount, inode)).copied().unwrap_or(inode)
    }

    fn alloc_vino(&mut self, mount: u64) -> u32 {
        loop {
            let candidate = self.next_vino;
            let next_low = (candidate & !VIRTUAL_INODE_BIT).wrapping_add(1);
            self.next_vino = VIRTUAL_INODE_BIT | if next_low == 0 { 1 } else { next_low };
            if !self.nodes.contains_key(&(mount, candidate))
                && !self.redirects.contains_key(&(mount, candidate))
            {
                return candidate;
            }
        }
    }

    fn validate_component(name: &[u8]) -> Result<CompactName, VfsPendingError> {
        if name.is_empty()
            || name.len() > MAX_NAME_BYTES
            || name == b"."
            || name == b".."
            || name.contains(&0)
            || name.contains(&b'/')
        {
            return Err(VfsPendingError::InvalidName);
        }
        CompactName::try_from_bytes(name).ok_or(VfsPendingError::CapacityFull)
    }

    /// Create a virtual regular file or directory under `parent_ino`.
    /// Caller MUST have already verified that `name` does not exist on disk
    /// (automatic when `is_virtual_inode(parent_ino)`, or via authoritative
    /// `DIRCACHE`/`DCACHE` negative proof when `parent_ino` is real).
    #[allow(clippy::too_many_arguments)]
    pub fn create_virtual(
        &mut self,
        mount: u64,
        parent_ino: u32,
        parent_meta: CachedMetadata,
        name: &[u8],
        kind: EntryKind,
        perm_bits: u16,
        uid: u32,
        gid: u32,
        now_ns: u64,
        ts: CachedTimestamp,
        open_on_create: bool,
    ) -> Result<CachedMetadata, VfsPendingError> {
        if self.nodes.len() >= MAX_PENDING_NODES {
            return Err(VfsPendingError::CapacityFull);
        }
        let compact = Self::validate_component(name)?;
        let parent_ino = self.resolve_live_inode(mount, parent_ino);
        if parent_meta.kind() != Some(EntryKind::Directory) {
            return Err(VfsPendingError::NotDirectory);
        }
        if !parent_meta.permits(uid, gid, 3) {
            return Err(VfsPendingError::Denied);
        }
        if is_virtual_inode(parent_ino) {
            let Some(pnode) = self.nodes.get(&(mount, parent_ino)) else {
                return Err(VfsPendingError::NotFound);
            };
            if pnode.unlinked {
                return Err(VfsPendingError::NotFound);
            }
        }
        if self
            .children
            .get(&(mount, parent_ino))
            .is_some_and(|m| m.contains_key(&compact))
        {
            return Err(VfsPendingError::AlreadyExists);
        }

        let sgid = (parent_meta.mode & 0o2000) != 0;
        let effective_gid = if sgid { parent_meta.gid } else { gid };
        let type_bits = match kind {
            EntryKind::Regular => 0o100000u16,
            EntryKind::Directory => 0o040000u16,
            EntryKind::Symlink => 0o120000u16,
        };
        let extra_sgid = if kind == EntryKind::Directory && sgid {
            0o2000u16
        } else {
            0u16
        };
        let mode = type_bits | (perm_bits & 0o7777) | extra_sgid;
        let vino = self.alloc_vino(mount);

        let node = PendingNode {
            mount,
            vino,
            parent_ino,
            name: compact.clone(),
            kind,
            mode,
            uid,
            gid: effective_gid,
            created_ns: now_ns,
            ts,
            open_handles: if open_on_create { 1 } else { 0 },
            unlinked: false,
            child_count: 0,
            subdir_count: 0,
            materializing: false,
        };
        let meta = node.to_cached_metadata();
        self.nodes.insert((mount, vino), node);
        self.children
            .entry((mount, parent_ino))
            .or_default()
            .insert(compact, vino);
        if is_virtual_inode(parent_ino) {
            if let Some(parent_node) = self.nodes.get_mut(&(mount, parent_ino)) {
                parent_node.child_count = parent_node.child_count.saturating_add(1);
                if kind == EntryKind::Directory {
                    parent_node.subdir_count = parent_node.subdir_count.saturating_add(1);
                }
                parent_node.ts = ts;
            }
        }
        Ok(meta)
    }

    /// Look up a virtual child of `parent_ino` by component name.
    pub fn lookup_child(&self, mount: u64, parent_ino: u32, name: &[u8]) -> Option<(u32, EntryKind)> {
        let parent_ino = self.resolve_live_inode(mount, parent_ino);
        let compact = CompactName::try_from_bytes(name)?;
        let &vino = self.children.get(&(mount, parent_ino))?.get(&compact)?;
        let node = self.nodes.get(&(mount, vino))?;
        Some((vino, node.kind))
    }

    /// Return synthesized metadata for a virtual inode.
    pub fn get_meta(&self, mount: u64, vino: u32) -> Option<CachedMetadata> {
        self.nodes
            .get(&(mount, vino))
            .map(PendingNode::to_cached_metadata)
    }

    /// Collect all live virtual children of `parent_ino` (real or virtual).
    pub fn list_children(&self, mount: u64, parent_ino: u32) -> Vec<CachedDirEntry> {
        let parent_ino = self.resolve_live_inode(mount, parent_ino);
        let Some(map) = self.children.get(&(mount, parent_ino)) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(map.len());
        for (name, &vino) in map {
            if let Some(node) = self.nodes.get(&(mount, vino)) {
                out.push(CachedDirEntry {
                    inode: vino,
                    kind: node.kind,
                    name: name.clone(),
                });
            }
        }
        out
    }

    /// Returns `true` if `parent_ino` (real or virtual) currently has any pending
    /// virtual children.
    pub fn has_children(&self, mount: u64, parent_ino: u32) -> bool {
        let parent_ino = self.resolve_live_inode(mount, parent_ino);
        self.children
            .get(&(mount, parent_ino))
            .is_some_and(|m| !m.is_empty())
    }

    /// Increment open-handle count on a virtual inode.
    pub fn on_open(&mut self, mount: u64, vino: u32) -> bool {
        if let Some(node) = self.nodes.get_mut(&(mount, vino)) {
            node.open_handles = node.open_handles.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Decrement open-handle count on a virtual inode. Returns `true` when an
    /// unlinked virtual node's final handle closed and the node was freed.
    pub fn on_close(&mut self, mount: u64, vino: u32) -> bool {
        let Some(node) = self.nodes.get_mut(&(mount, vino)) else {
            return false;
        };
        node.open_handles = node.open_handles.saturating_sub(1);
        if node.unlinked && node.open_handles == 0 {
            self.nodes.remove(&(mount, vino));
            true
        } else {
            false
        }
    }

    /// Reap an unlinked virtual regular file whose final external (`file_cache`)
    /// open handle just closed.
    pub fn reap_unlinked(&mut self, mount: u64, vino: u32) -> bool {
        if let Some(node) = self.nodes.get(&(mount, vino)) {
            if node.unlinked && node.open_handles == 0 {
                self.nodes.remove(&(mount, vino));
                return true;
            }
        }
        false
    }

    /// Unlink (`directory == false`) or rmdir (`directory == true`) a virtual
    /// child directly in RAM.
    #[allow(clippy::too_many_arguments)]
    pub fn remove_virtual(
        &mut self,
        mount: u64,
        parent_ino: u32,
        parent_meta: CachedMetadata,
        name: &[u8],
        directory: bool,
        uid: u32,
        gid: u32,
        ts: CachedTimestamp,
    ) -> Result<RemovedVirtual, VfsPendingError> {
        self.remove_virtual_ex(mount, parent_ino, parent_meta, name, directory, uid, gid, ts, false)
    }

    /// Variant of `remove_virtual` that accepts an external open-handle check
    /// (from 64-way sharded `file_cache`) so regular-file open/close never
    /// contends on the namespace write lock.
    #[allow(clippy::too_many_arguments)]
    pub fn remove_virtual_ex(
        &mut self,
        mount: u64,
        parent_ino: u32,
        parent_meta: CachedMetadata,
        name: &[u8],
        directory: bool,
        uid: u32,
        gid: u32,
        ts: CachedTimestamp,
        external_open_handles: bool,
    ) -> Result<RemovedVirtual, VfsPendingError> {
        let compact = Self::validate_component(name)?;
        let parent_ino = self.resolve_live_inode(mount, parent_ino);
        if parent_meta.kind() != Some(EntryKind::Directory) {
            return Err(VfsPendingError::NotDirectory);
        }
        if !parent_meta.permits(uid, gid, 3) {
            return Err(VfsPendingError::Denied);
        }
        let Some(&vino) = self
            .children
            .get(&(mount, parent_ino))
            .and_then(|m| m.get(&compact))
        else {
            return Err(VfsPendingError::NotFound);
        };
        let Some(child) = self.nodes.get(&(mount, vino)) else {
            return Err(VfsPendingError::NotFound);
        };
        if (parent_meta.mode & 0o1000) != 0 && uid != parent_meta.uid && uid != child.uid {
            return Err(VfsPendingError::Denied);
        }
        if child.materializing {
            return Err(VfsPendingError::BusyMaterializing);
        }
        match (directory, child.kind) {
            (true, EntryKind::Directory) => {
                if child.child_count > 0 {
                    return Err(VfsPendingError::NotEmpty);
                }
            }
            (true, _) => return Err(VfsPendingError::NotDirectory),
            (false, EntryKind::Directory) => return Err(VfsPendingError::IsDirectory),
            (false, _) => {}
        }

        let child_kind = child.kind;
        let retain_open = child.open_handles > 0
            || (child_kind == EntryKind::Regular && external_open_handles);
        if let Some(map) = self.children.get_mut(&(mount, parent_ino)) {
            map.remove(&compact);
            if map.is_empty() {
                self.children.remove(&(mount, parent_ino));
            }
        }
        if is_virtual_inode(parent_ino) {
            if let Some(pnode) = self.nodes.get_mut(&(mount, parent_ino)) {
                pnode.child_count = pnode.child_count.saturating_sub(1);
                if child_kind == EntryKind::Directory {
                    pnode.subdir_count = pnode.subdir_count.saturating_sub(1);
                }
                pnode.ts = ts;
            }
        }
        if retain_open {
            if let Some(cnode) = self.nodes.get_mut(&(mount, vino)) {
                cnode.unlinked = true;
            }
            Ok(RemovedVirtual {
                vino,
                kind: child_kind,
                discard_cache_now: false,
            })
        } else {
            self.nodes.remove(&(mount, vino));
            self.children.remove(&(mount, vino));
            Ok(RemovedVirtual {
                vino,
                kind: child_kind,
                discard_cache_now: true,
            })
        }
    }

    /// Claim the topmost unmaterialized ancestor of `target_vino` (whose parent
    /// is already a real ext4 inode) for top-down materialization.
    pub fn begin_materialize_step_for_target(
        &mut self,
        mount: u64,
        target_vino: u32,
    ) -> MaterializeTarget {
        if !is_virtual_inode(target_vino) {
            return MaterializeTarget::AlreadyMaterialized(target_vino);
        }
        if let Some(&real_ino) = self.redirects.get(&(mount, target_vino)) {
            return MaterializeTarget::AlreadyMaterialized(real_ino);
        }
        let mut cur = target_vino;
        for _ in 0..=MAX_PENDING_NODES {
            let Some(node) = self.nodes.get(&(mount, cur)) else {
                return MaterializeTarget::UnlinkedOrMissing;
            };
            if node.unlinked {
                return MaterializeTarget::UnlinkedOrMissing;
            }
            let parent = self.resolve_live_inode(mount, node.parent_ino);
            if !is_virtual_inode(parent) {
                let node_mut = self.nodes.get_mut(&(mount, cur)).unwrap();
                node_mut.parent_ino = parent;
                if node_mut.materializing {
                    return MaterializeTarget::BusyWait;
                }
                node_mut.materializing = true;
                return MaterializeTarget::Step(MaterializeStep {
                    mount,
                    vino: node_mut.vino,
                    parent_real_ino: parent,
                    name: node_mut.name.clone(),
                    kind: node_mut.kind,
                    mode: node_mut.mode,
                    uid: node_mut.uid,
                    gid: node_mut.gid,
                    ts: node_mut.ts,
                });
            }
            cur = parent;
        }
        MaterializeTarget::UnlinkedOrMissing
    }

    /// Claim the oldest eligible root pending node (whose parent is already a
    /// real ext4 inode) for background or shutdown materialization.
    pub fn begin_next_eligible_step(
        &mut self,
        mount: u64,
        now_ns: u64,
        expire_ns: u64,
        force_all: bool,
    ) -> Option<MaterializeStep> {
        let pressure = self.nodes.len() >= (MAX_PENDING_NODES * 3) / 4;
        let candidate = self
            .nodes
            .values()
            .filter(|n| {
                n.mount == mount
                    && !n.unlinked
                    && !n.materializing
                    && !is_virtual_inode(self.resolve_live_inode(mount, n.parent_ino))
                    && (force_all
                        || pressure
                        || now_ns.saturating_sub(n.created_ns) >= expire_ns)
            })
            .min_by_key(|n| (n.created_ns, n.vino))
            .map(|n| n.vino)?;
        let parent_real = self.resolve_live_inode(mount, self.nodes[&(mount, candidate)].parent_ino);
        let node = self.nodes.get_mut(&(mount, candidate))?;
        node.parent_ino = parent_real;
        node.materializing = true;
        Some(MaterializeStep {
            mount,
            vino: node.vino,
            parent_real_ino: parent_real,
            name: node.name.clone(),
            kind: node.kind,
            mode: node.mode,
            uid: node.uid,
            gid: node.gid,
            ts: node.ts,
        })
    }

    /// Release the `materializing` claim if ext4 creation failed transiently.
    pub fn abort_materializing(&mut self, mount: u64, vino: u32) {
        if let Some(node) = self.nodes.get_mut(&(mount, vino)) {
            node.materializing = false;
        }
    }

    /// Permanently discard an unmaterializable virtual inode (e.g., `Unsupported`
    /// in an ext4 htree directory) and any virtual descendants so the background
    /// materializer never enters an infinite retry loop.
    pub fn discard_unmaterializable(
        &mut self,
        mount: u64,
        vino: u32,
    ) -> Option<MaterializedCommit> {
        let node = self.nodes.remove(&(mount, vino))?;
        let parent_ino = self.resolve_live_inode(mount, node.parent_ino);
        if let Some(map) = self.children.get_mut(&(mount, parent_ino)) {
            map.remove(&node.name);
            if map.is_empty() {
                self.children.remove(&(mount, parent_ino));
            }
        }
        let mut stack = alloc::vec::Vec::new();
        if let Some(sub) = self.children.remove(&(mount, vino)) {
            for &child in sub.values() {
                stack.push(child);
            }
        }
        while let Some(child_vino) = stack.pop() {
            self.nodes.remove(&(mount, child_vino));
            if let Some(sub) = self.children.remove(&(mount, child_vino)) {
                for &grandchild in sub.values() {
                    stack.push(grandchild);
                }
            }
        }
        Some(MaterializedCommit {
            parent_ino,
            name: node.name,
            kind: node.kind,
        })
    }

    /// Finalize materialization of `vino` into on-disk `real_ino`:
    /// removes `vino` from `nodes`, installs `vino -> real_ino` redirect, and
    /// reparents any virtual children of `vino` directly onto `real_ino`.
    pub fn commit_materialized(
        &mut self,
        mount: u64,
        vino: u32,
        real_ino: u32,
    ) -> Option<MaterializedCommit> {
        let node = self.nodes.remove(&(mount, vino))?;
        let parent_ino = self.resolve_live_inode(mount, node.parent_ino);
        if let Some(map) = self.children.get_mut(&(mount, parent_ino)) {
            map.remove(&node.name);
            if map.is_empty() {
                self.children.remove(&(mount, parent_ino));
            }
        }
        const MAX_REDIRECTS: usize = 4096;
        if self.redirects.len() >= MAX_REDIRECTS && !self.redirects.contains_key(&(mount, vino)) {
            if let Some(&oldest) = self.redirects.keys().next() {
                self.redirects.remove(&oldest);
            }
        }
        self.redirects.insert((mount, vino), real_ino);

        if let Some(subchildren) = self.children.remove(&(mount, vino)) {
            for &child_vino in subchildren.values() {
                if let Some(child) = self.nodes.get_mut(&(mount, child_vino)) {
                    child.parent_ino = real_ino;
                }
            }
            if !subchildren.is_empty() {
                let target_map = self.children.entry((mount, real_ino)).or_default();
                for (cname, cvino) in subchildren {
                    target_map.insert(cname, cvino);
                }
            }
        }

        Some(MaterializedCommit {
            parent_ino,
            name: node.name,
            kind: node.kind,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn make_meta(inode: u32, mode: u16, uid: u32, gid: u32, size: u64, links: u32) -> CachedMetadata {
        CachedMetadata {
            inode,
            generation: 1,
            mode,
            uid,
            gid,
            links,
            size,
            sectors: size.div_ceil(512),
            accessed: CachedTimestamp { seconds: 100, nanoseconds: 0 },
            modified: CachedTimestamp { seconds: 100, nanoseconds: 0 },
            changed: CachedTimestamp { seconds: 100, nanoseconds: 0 },
            created: None,
        }
    }

    fn dir_meta(inode: u32, perm: u16) -> CachedMetadata {
        make_meta(inode, 0x4000 | perm, 1000, 1000, 4096, 2)
    }

    fn file_meta(inode: u32, perm: u16, size: u64, links: u32) -> CachedMetadata {
        make_meta(inode, 0x8000 | perm, 1000, 1000, size, links)
    }

    fn symlink_meta(inode: u32) -> CachedMetadata {
        make_meta(inode, 0xa000 | 0o777, 1000, 1000, 12, 1)
    }

    #[test]
    fn v1_positive_negative_dentry_and_multi_component_path_walk() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();
        let ep = cache.icache_epoch();

        // Populate / -> a -> b -> c across shards.
        assert!(cache.put_inode_if_gen(1, dir_meta(2, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, dir_meta(10, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, dir_meta(20, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file_meta(30, 0o644, 1234, 1), 0, ns, ep));

        assert!(cache.put_dentry_if_gen(1, 2, b"a", DcacheValue::Positive { inode: 10, kind: EntryKind::Directory }, ns));
        assert!(cache.put_dentry_if_gen(1, 10, b"b", DcacheValue::Positive { inode: 20, kind: EntryKind::Directory }, ns));
        assert!(cache.put_dentry_if_gen(1, 20, b"c", DcacheValue::Positive { inode: 30, kind: EntryKind::Regular }, ns));
        assert!(cache.put_dentry_if_gen(1, 20, b"missing.dll", DcacheValue::Negative, ns));

        // Positive multi-component hit.
        match cache.resolve_path(1, 2, "/a/b/c", true, true, 1000, 1000) {
            ResolveOutcome::Hit(hit) => {
                assert_eq!(hit.meta.inode, 30);
                assert_eq!(hit.meta.size, 1234);
            }
            other => panic!("expected Hit, got {:?}", other),
        }

        // Negative hit (DLL probe style).
        assert_eq!(
            cache.resolve_path(1, 2, "/a/b/missing.dll", true, true, 1000, 1000),
            ResolveOutcome::NotFound
        );

        // Uncached component is a Miss.
        assert_eq!(
            cache.resolve_path(1, 2, "/a/b/uncached.dll", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );

        // Traversing through a regular file returns NotDirectory.
        assert_eq!(
            cache.resolve_path(1, 2, "/a/b/c/child", true, true, 1000, 1000),
            ResolveOutcome::NotDirectory
        );

        // DAC execute check: non-executable intermediate dir denies EVEN negative entries.
        assert!(cache.put_inode_if_gen(1, dir_meta(20, 0o600), 0, ns, ep));
        assert_eq!(
            cache.resolve_path(1, 2, "/a/b/missing.dll", true, true, 1000, 1000),
            ResolveOutcome::Denied
        );
        assert_eq!(
            cache.resolve_path(1, 2, "/a/b/c", true, true, 2000, 2000),
            ResolveOutcome::Denied
        );
    }

    #[test]
    fn v2_generation_guarded_put_rejects_stale_lookup_racing_with_mutation() {
        let mut cache = VfsCache::default();
        let stale_ns = cache.namespace_gen();
        let stale_ep = cache.icache_epoch();

        // Concurrent create bumps namespace_gen before slow lookup completes.
        cache.on_create(1, 2, b"race.txt", None);
        assert_ne!(cache.namespace_gen(), stale_ns);

        // Slow lookup's stale Negative dentry MUST be rejected!
        assert!(!cache.put_dentry_if_gen(1, 2, b"race.txt", DcacheValue::Negative, stale_ns));
        assert_eq!(cache.get_dentry(1, 2, b"race.txt", true, 1000, 1000), DcacheLookup::Miss);

        // Stale icache fill with old namespace_gen MUST also be rejected!
        assert!(!cache.put_inode_if_gen(1, file_meta(50, 0o644, 10, 1), 0, stale_ns, stale_ep));
        assert!(cache.get_inode(1, 50).is_none());

        // Stale dircache fill with old namespace_gen MUST also be rejected!
        let listing: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
            inode: 2,
            kind: EntryKind::Directory,
            name: CompactName::from_bytes(b"."),
        }]);
        assert!(!cache.put_dir_if_gen(1, 2, listing, stale_ns));
        assert!(cache.get_dir(1, 2).is_none());

        // Fresh generation succeeds.
        let fresh_ns = cache.namespace_gen();
        let fresh_ep = cache.icache_epoch();
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"race.txt",
            DcacheValue::Positive { inode: 50, kind: EntryKind::Regular },
            fresh_ns,
        ));
        assert!(cache.put_inode_if_gen(1, file_meta(50, 0o644, 42, 1), 0, fresh_ns, fresh_ep));
        assert_eq!(
            cache.get_dentry(1, 2, b"race.txt", true, 1000, 1000),
            DcacheLookup::HitPositive { inode: 50, kind: EntryKind::Regular }
        );
    }

    #[test]
    fn v3_create_unlink_rename_invalidate_exact_targets_preserving_unrelated_dirs() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();
        let ep = cache.icache_epoch();

        // Two directories: /dir_a (10) and /dir_b (11).
        assert!(cache.put_inode_if_gen(1, dir_meta(2, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, dir_meta(10, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, dir_meta(11, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file_meta(100, 0o644, 5, 1), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file_meta(101, 0o644, 7, 1), 0, ns, ep));

        assert!(cache.put_dentry_if_gen(1, 2, b"dir_a", DcacheValue::Positive { inode: 10, kind: EntryKind::Directory }, ns));
        assert!(cache.put_dentry_if_gen(1, 2, b"dir_b", DcacheValue::Positive { inode: 11, kind: EntryKind::Directory }, ns));
        assert!(cache.put_dentry_if_gen(1, 10, b"f1", DcacheValue::Positive { inode: 100, kind: EntryKind::Regular }, ns));
        assert!(cache.put_dentry_if_gen(1, 11, b"keep", DcacheValue::Positive { inode: 101, kind: EntryKind::Regular }, ns));
        assert!(cache.put_dentry_if_gen(1, 10, b"f2", DcacheValue::Negative, ns));

        let dir_a_snap: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
            inode: 100,
            kind: EntryKind::Regular,
            name: CompactName::from_bytes(b"f1"),
        }]);
        let dir_b_snap: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
            inode: 101,
            kind: EntryKind::Regular,
            name: CompactName::from_bytes(b"keep"),
        }]);
        assert!(cache.put_dir_if_gen(1, 10, dir_a_snap, ns));
        assert!(cache.put_dir_if_gen(1, 11, dir_b_snap, ns));

        // Rename /dir_a/f1 -> /dir_a/f2 (both authoritative in dcache, so icache_epoch does NOT bump!).
        cache.on_rename(1, 10, b"f1", 10, b"f2");

        // dir_a entries and dircache invalidated; dir_a stat invalidated while traversal stays warm.
        assert_eq!(cache.get_dentry(1, 10, b"f1", true, 1000, 1000), DcacheLookup::Miss);
        assert_eq!(cache.get_dentry(1, 10, b"f2", true, 1000, 1000), DcacheLookup::Miss);
        assert!(cache.get_dir(1, 10).is_none());
        assert!(cache.get_inode(1, 100).is_none());
        assert_eq!(cache.resolve_path(1, 2, "/dir_a", true, true, 1000, 1000), ResolveOutcome::Miss);

        // Unrelated /dir_b dentry, icache, AND dircache remain 100% hot!
        assert!(cache.get_dir(1, 11).is_some());
        match cache.resolve_path(1, 2, "/dir_b/keep", true, true, 1000, 1000) {
            ResolveOutcome::Hit(hit) => assert_eq!(hit.meta.inode, 101),
            other => panic!("unrelated /dir_b/keep should remain warm, got {:?}", other),
        }

        // Unlink /dir_b/keep invalidates only /dir_b/keep, inode 101, and dir_b listing.
        cache.on_remove(1, 11, b"keep");
        assert_eq!(cache.get_dentry(1, 11, b"keep", true, 1000, 1000), DcacheLookup::Miss);
        assert!(cache.get_inode(1, 101).is_none());
        assert!(cache.get_dir(1, 11).is_none());
        // Root / and /dir_b dentry are still warm.
        assert_eq!(
            cache.get_dentry(1, 2, b"dir_b", true, 1000, 1000),
            DcacheLookup::HitPositive { inode: 11, kind: EntryKind::Directory }
        );
    }

    #[test]
    fn v4_hardlink_inode_metadata_updates_reflect_across_all_paths() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();
        let ep = cache.icache_epoch();

        assert!(cache.put_inode_if_gen(1, dir_meta(2, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file_meta(77, 0o644, 100, 2), 0, ns, ep));
        // Two paths point to the exact same inode 77.
        assert!(cache.put_dentry_if_gen(1, 2, b"link_a", DcacheValue::Positive { inode: 77, kind: EntryKind::Regular }, ns));
        assert!(cache.put_dentry_if_gen(1, 2, b"link_b", DcacheValue::Positive { inode: 77, kind: EntryKind::Regular }, ns));

        // Update size via `(mount, inode)` identity.
        assert!(cache.update_size(1, 77, 4096));

        for path in ["/link_a", "/link_b"] {
            match cache.resolve_path(1, 2, path, true, true, 1000, 1000) {
                ResolveOutcome::Hit(hit) => {
                    assert_eq!(hit.meta.inode, 77);
                    assert_eq!(hit.meta.size, 4096);
                }
                other => panic!("expected Hit for {}, got {:?}", path, other),
            }
        }

        // Invalidating inode 77 invalidates BOTH hardlink paths simultaneously.
        assert!(cache.invalidate_inode(1, 77));
        assert_eq!(cache.resolve_path(1, 2, "/link_a", true, true, 1000, 1000), ResolveOutcome::Miss);
        assert_eq!(cache.resolve_path(1, 2, "/link_b", true, true, 1000, 1000), ResolveOutcome::Miss);
    }

    #[test]
    fn v5_directory_listing_cache_zero_copy_snapshot_and_parent_invalidation() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();

        let entries: Arc<[CachedDirEntry]> = Arc::from([
            CachedDirEntry { inode: 2, kind: EntryKind::Directory, name: CompactName::from_bytes(b".") },
            CachedDirEntry { inode: 2, kind: EntryKind::Directory, name: CompactName::from_bytes(b"..") },
            CachedDirEntry {
                inode: 42,
                kind: EntryKind::Regular,
                name: CompactName::from_bytes(b"very_long_filename_exceeding_inline_cap_23.txt"),
            },
        ]);
        assert!(cache.put_dir_if_gen(1, 2, Arc::clone(&entries), ns));

        let snap1 = cache.get_dir(1, 2).expect("dircache hit 1");
        let snap2 = cache.get_dir(1, 2).expect("dircache hit 2");
        // Zero-copy shared Arc pointer identity!
        assert!(Arc::ptr_eq(&snap1, &snap2));
        assert!(Arc::ptr_eq(&entries, &snap1));
        assert_eq!(snap1.len(), 3);
        assert_eq!(snap1[2].name.as_bytes(), b"very_long_filename_exceeding_inline_cap_23.txt");

        // Parent mutation invalidates dircache while existing snapshots stay valid.
        cache.on_create(1, 2, b"new_child", Some(99));
        assert!(cache.get_dir(1, 2).is_none());
        assert_eq!(cache.dircache_bytes(), 0);
        assert_eq!(snap1.len(), 3);
    }

    #[test]
    fn v6_bounded_lru_eviction_enforces_memory_caps_deterministically() {
        // Test single-shard deterministic LRU on dcache and icache directly.
        let mut dshard = DcacheShard::with_capacity(2);
        assert!(dshard.put_if_gen(1, 2, b"a", DcacheValue::Positive { inode: 10, kind: EntryKind::Regular }, 1, 1));
        assert!(dshard.put_if_gen(1, 2, b"b", DcacheValue::Positive { inode: 11, kind: EntryKind::Regular }, 1, 1));
        // Touch "a" so "b" becomes LRU.
        assert_eq!(
            dshard.get(1, 2, b"a", true, 1000, 1000, 1),
            DcacheLookup::HitPositive { inode: 10, kind: EntryKind::Regular }
        );
        // Inserting "c" must deterministically evict "b", keeping "a" and "c".
        assert!(dshard.put_if_gen(1, 2, b"c", DcacheValue::Positive { inode: 12, kind: EntryKind::Regular }, 1, 1));
        assert_eq!(dshard.len(), 2);
        assert_eq!(dshard.get(1, 2, b"b", true, 1000, 1000, 1), DcacheLookup::Miss);
        assert_eq!(
            dshard.get(1, 2, b"a", true, 1000, 1000, 1),
            DcacheLookup::HitPositive { inode: 10, kind: EntryKind::Regular }
        );
        assert_eq!(
            dshard.get(1, 2, b"c", true, 1000, 1000, 1),
            DcacheLookup::HitPositive { inode: 12, kind: EntryKind::Regular }
        );

        let mut ishard = IcacheShard::with_capacity(2);
        assert!(ishard.put_if_gen(VfsInodeKey::new(1, 1), file_meta(1, 0o644, 1, 1), 0, 1, 1, 1, 1));
        assert!(ishard.put_if_gen(VfsInodeKey::new(1, 2), file_meta(2, 0o644, 2, 1), 0, 1, 1, 1, 1));
        assert!(ishard.get(VfsInodeKey::new(1, 1), 1).is_some());
        assert!(ishard.put_if_gen(VfsInodeKey::new(1, 3), file_meta(3, 0o644, 3, 1), 0, 1, 1, 1, 1));
        assert_eq!(ishard.len(), 2);
        assert!(ishard.get(VfsInodeKey::new(1, 2), 1).is_none());
        assert!(ishard.get(VfsInodeKey::new(1, 1), 1).is_some());
        assert!(ishard.get(VfsInodeKey::new(1, 3), 1).is_some());

        // Test global dircache byte budget eviction across shards.
        let one_entry: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
            inode: 10,
            kind: EntryKind::Regular,
            name: CompactName::from_bytes(b"entry"),
        }]);
        let one_size = DirCacheShard::slice_bytes(&one_entry);
        let max_bytes = one_size * 3;
        let mut cache = VfsCache::new(VfsCacheConfig {
            dcache_shard_cap: 2,
            icache_shard_cap: 2,
            dircache_max_bytes: max_bytes,
        });
        let ns = cache.namespace_gen();
        for dir_ino in 1u32..=20u32 {
            let snap: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
                inode: dir_ino + 100,
                kind: EntryKind::Regular,
                name: CompactName::from_bytes(format!("f{}", dir_ino).as_bytes()),
            }]);
            cache.put_dir_if_gen(1, dir_ino, snap, ns);
            assert!(
                cache.dircache_bytes() <= max_bytes,
                "dircache exceeded byte cap: {} > {}",
                cache.dircache_bytes(),
                max_bytes
            );
        }
        assert!(cache.dircache_total_entries() <= 3);
    }

    #[test]
    fn v7_symlinks_never_falsely_resolved_when_follow_links_true() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();
        let ep = cache.icache_epoch();

        assert!(cache.put_inode_if_gen(1, dir_meta(2, 0o755), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, symlink_meta(49), 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file_meta(50, 0o644, 99, 1), 0, ns, ep));

        // Authoritative symlink dentry (e.g. from readdir or lstat).
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"soft",
            DcacheValue::Positive { inode: 49, kind: EntryKind::Symlink },
            ns,
        ));

        // follow_links == true MUST bail out to ext4 owner (Miss), never return symlink or fake regular file!
        assert_eq!(
            cache.resolve_path(1, 2, "/soft", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );
        // Intermediate symlink ALWAYS bails out regardless of follow_links!
        assert_eq!(
            cache.resolve_path(1, 2, "/soft/child", true, false, 1000, 1000),
            ResolveOutcome::Miss
        );
        assert_eq!(
            cache.resolve_path(1, 2, "/soft/child", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );
        // follow_links == false (lstat) CAN resolve the terminal symlink metadata directly!
        match cache.resolve_path(1, 2, "/soft", true, false, 1000, 1000) {
            ResolveOutcome::Hit(hit) => {
                assert_eq!(hit.meta.inode, 49);
                assert_eq!(hit.meta.kind(), Some(EntryKind::Symlink));
            }
            other => panic!("expected symlink Hit for follow=false, got {:?}", other),
        }

        // FollowedPositive MUST NOT overwrite an authoritative Symlink entry!
        assert!(!cache.put_dentry_if_gen(
            1,
            2,
            b"soft",
            DcacheValue::FollowedPositive {
                inode: 50,
                kind: EntryKind::Regular,
                ns_gen: ns,
                uid: 1000,
                gid: 1000,
            },
            ns,
        ));
        assert_eq!(
            cache.resolve_path(1, 2, "/soft", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );

        // FollowedPositive on an uncached name: hits for follow=true & same uid/gid,
        // misses for follow=false (lstat), different uid/gid, or after any mutation/chmod!
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"soft2",
            DcacheValue::FollowedPositive {
                inode: 50,
                kind: EntryKind::Regular,
                ns_gen: ns,
                uid: 1000,
                gid: 1000,
            },
            ns,
        ));
        assert!(matches!(
            cache.resolve_path(1, 2, "/soft2", true, true, 1000, 1000),
            ResolveOutcome::Hit(hit) if hit.meta.inode == 50
        ));
        // lstat MUST miss FollowedPositive!
        assert_eq!(
            cache.resolve_path(1, 2, "/soft2", true, false, 1000, 1000),
            ResolveOutcome::Miss
        );
        // Different caller uid MUST miss FollowedPositive (preserves symlink target dir DAC)!
        assert_eq!(
            cache.resolve_path(1, 2, "/soft2", true, true, 2000, 2000),
            ResolveOutcome::Miss
        );
        // chmod bumps namespace_gen and expires FollowedPositive immediately!
        cache.on_chmod(1, 999);
        assert_eq!(
            cache.resolve_path(1, 2, "/soft2", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );

        // Compile-time proof that shards are Send + Sync for spin::RwLock statics.
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<DcacheShard>();
        assert_send_sync::<IcacheShard>();
        assert_send_sync::<DirCacheShard>();
    }

    #[test]
    fn update_after_writeback_and_traversal_survive_child_mutations() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();
        let ep = cache.icache_epoch();
        let dir = CachedMetadata {
            inode: 2,
            generation: 1,
            mode: 0x4000 | 0o755,
            uid: 1000,
            gid: 1000,
            links: 2,
            size: 4096,
            sectors: 8,
            accessed: CachedTimestamp::default(),
            modified: CachedTimestamp::default(),
            changed: CachedTimestamp::default(),
            created: None,
        };
        let sub = CachedMetadata { inode: 10, ..dir };
        let file = CachedMetadata {
            inode: 20,
            mode: 0x8000 | 0o644,
            links: 1,
            size: 0,
            sectors: 0,
            ..dir
        };
        assert!(cache.put_inode_if_gen(1, dir, 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, sub, 0, ns, ep));
        assert!(cache.put_inode_if_gen(1, file, 1, ns, ep));
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"d0",
            DcacheValue::Positive { inode: 10, kind: EntryKind::Directory },
            ns
        ));

        // Child create invalidates d0's stat_valid, but traversal still hits d0!
        cache.on_create(1, 10, b"f0.dat", Some(20));
        let ns2 = cache.namespace_gen();
        assert_eq!(
            cache.resolve_path(1, 2, "/d0", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );
        let trav = resolve_path_traversal_with(
            1,
            2,
            "/d0",
            true,
            true,
            1000,
            1000,
            ns2,
            |m, p, n, fol, u, g, gn| cache.dcache[dcache_shard_index(m, p, n)].get(m, p, n, fol, u, g, gn),
            |k| cache.icache[k.shard_index()].get(k, cache.icache_epoch()),
        );
        assert!(matches!(trav, ResolveOutcome::Hit(h) if h.meta.inode == 10 && !h.stat_valid));

        // In-place writeback update refreshes file size + file_cache_gen without bumping icache_epoch.
        let ep_before = cache.icache_epoch();
        let fkey = VfsInodeKey::new(1, 20);
        assert!(cache.put_inode_if_gen(1, file, 1, ns2, ep_before));
        assert!(cache.icache[fkey.shard_index()].update_after_writeback(fkey, 512, 2, ep_before));
        assert_eq!(cache.icache_epoch(), ep_before);
        let hit = cache.get_inode(1, 20).unwrap();
        assert_eq!(hit.meta.size, 512);
        assert_eq!(hit.file_cache_gen, 2);
    }

    #[test]
    fn pending_namespace_lifecycle_dac_unlinked_open_and_topological_materialization() {
        let mut ns = PendingNamespace::new();
        let ts = CachedTimestamp { seconds: 1000, nanoseconds: 0 };
        let real_root = make_meta(2, 0x4000 | 0o755, 1000, 1000, 4096, 2);
        let ro_root = make_meta(3, 0x4000 | 0o555, 1000, 1000, 4096, 2);
        let sgid_sticky_root = make_meta(4, 0x4000 | 0o3777, 0, 2000, 4096, 2);

        // DAC: non-writable parent denies create.
        assert_eq!(
            ns.create_virtual(1, 3, ro_root, b"nope", EntryKind::Regular, 0o644, 1000, 1000, 10, ts, false),
            Err(VfsPendingError::Denied)
        );

        // SGID + sticky bit inheritance and removal restriction.
        let sticky_child = ns
            .create_virtual(1, 4, sgid_sticky_root, b"owned_by_1000", EntryKind::Regular, 0o644, 1000, 1000, 20, ts, false)
            .unwrap();
        assert_eq!(sticky_child.gid, 2000);
        assert_eq!(
            ns.remove_virtual(1, 4, sgid_sticky_root, b"owned_by_1000", false, 1001, 1001, ts),
            Err(VfsPendingError::Denied)
        );
        let rem = ns
            .remove_virtual(1, 4, sgid_sticky_root, b"owned_by_1000", false, 1000, 1000, ts)
            .unwrap();
        assert!(rem.discard_cache_now);
        assert!(ns.is_empty());

        // Create nested virtual dir d0 -> virtual file f0 + ephemeral open file f_open.
        let d0 = ns
            .create_virtual(1, 2, real_root, b"d0", EntryKind::Directory, 0o755, 1000, 1000, 100, ts, false)
            .unwrap();
        assert!(is_virtual_inode(d0.inode));
        assert_eq!(
            ns.create_virtual(1, 2, real_root, b"d0", EntryKind::Directory, 0o755, 1000, 1000, 101, ts, false),
            Err(VfsPendingError::AlreadyExists)
        );
        let f0 = ns
            .create_virtual(1, d0.inode, d0, b"f0", EntryKind::Regular, 0o644, 1000, 1000, 200, ts, false)
            .unwrap();
        let f_open = ns
            .create_virtual(1, d0.inode, d0, b"f_open", EntryKind::Regular, 0o644, 1000, 1000, 210, ts, true)
            .unwrap();

        // Non-empty rmdir fails; unlink of directory fails; rmdir of file fails.
        assert_eq!(
            ns.remove_virtual(1, 2, real_root, b"d0", true, 1000, 1000, ts),
            Err(VfsPendingError::NotEmpty)
        );
        assert_eq!(
            ns.remove_virtual(1, 2, real_root, b"d0", false, 1000, 1000, ts),
            Err(VfsPendingError::IsDirectory)
        );
        assert_eq!(
            ns.remove_virtual(1, d0.inode, d0, b"f0", true, 1000, 1000, ts),
            Err(VfsPendingError::NotDirectory)
        );

        // Unlinking an open virtual file removes its name immediately but retains
        // the node until the final open handle closes.
        let rem_open = ns
            .remove_virtual(1, d0.inode, d0, b"f_open", false, 1000, 1000, ts)
            .unwrap();
        assert!(!rem_open.discard_cache_now);
        assert!(ns.lookup_child(1, d0.inode, b"f_open").is_none());
        assert!(ns.get_meta(1, f_open.inode).is_some());
        assert!(ns.on_close(1, f_open.inode));
        assert!(ns.get_meta(1, f_open.inode).is_none());

        // Topological materialization of f0 must yield parent d0 first.
        let MaterializeTarget::Step(step_d0) = ns.begin_materialize_step_for_target(1, f0.inode) else {
            panic!("expected parent d0 step first");
        };
        assert_eq!(step_d0.vino, d0.inode);
        assert_eq!(step_d0.parent_real_ino, 2);
        assert_eq!(
            ns.begin_materialize_step_for_target(1, f0.inode),
            MaterializeTarget::BusyWait
        );
        assert_eq!(
            ns.remove_virtual(1, 2, real_root, b"d0", true, 1000, 1000, ts),
            Err(VfsPendingError::BusyMaterializing)
        );

        let committed_d0 = ns.commit_materialized(1, d0.inode, 100).unwrap();
        assert_eq!(committed_d0.parent_ino, 2);
        assert_eq!(ns.resolve_live_inode(1, d0.inode), 100);

        // Next step yields f0 directly under reparented real inode 100.
        let MaterializeTarget::Step(step_f0) = ns.begin_materialize_step_for_target(1, f0.inode) else {
            panic!("expected child f0 step next");
        };
        assert_eq!(step_f0.vino, f0.inode);
        assert_eq!(step_f0.parent_real_ino, 100);
        let committed_f0 = ns.commit_materialized(1, f0.inode, 101).unwrap();
        assert_eq!(committed_f0.parent_ino, 100);
        assert_eq!(
            ns.begin_materialize_step_for_target(1, f0.inode),
            MaterializeTarget::AlreadyMaterialized(101)
        );
        assert!(ns.is_empty());
    }

    #[test]
    fn read_hits_do_not_advance_shard_clock_while_preserving_lru() {
        let mut shard = DcacheShard::with_capacity(2);
        assert!(shard.put_if_gen(1, 2, b"a", DcacheValue::Positive { inode: 10, kind: EntryKind::Regular }, 1, 1));
        assert!(shard.put_if_gen(1, 2, b"b", DcacheValue::Positive { inode: 11, kind: EntryKind::Regular }, 1, 1));
        let clock_after_inserts = shard.clock.load(Ordering::Relaxed);
        for _ in 0..32 {
            assert!(matches!(
                shard.get(1, 2, b"a", true, 0, 0, 1),
                DcacheLookup::HitPositive { inode: 10, .. }
            ));
        }
        // Read hits must never mutate the shared shard clock counter.
        assert_eq!(shard.clock.load(Ordering::Relaxed), clock_after_inserts);
        // Yet "a" was touched since the last insert, so inserting "c" must still evict "b".
        assert!(shard.put_if_gen(1, 2, b"c", DcacheValue::Positive { inode: 12, kind: EntryKind::Regular }, 1, 1));
        assert!(matches!(shard.get(1, 2, b"a", true, 0, 0, 1), DcacheLookup::HitPositive { inode: 10, .. }));
        assert_eq!(shard.get(1, 2, b"b", true, 0, 0, 1), DcacheLookup::Miss);
        assert!(matches!(shard.get(1, 2, b"c", true, 0, 0, 1), DcacheLookup::HitPositive { inode: 12, .. }));
    }

    #[test]
    fn resolve_path_with_dir_hook_records_ancestors_and_resumes_from_verified_dir() {
        let mut dc = DcacheShard::with_capacity(16);
        let mut ic = IcacheShard::with_capacity(16);
        ic.put_if_gen(VfsInodeKey::new(1, 2), dir_meta(2, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(VfsInodeKey::new(1, 10), dir_meta(10, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(VfsInodeKey::new(1, 20), dir_meta(20, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(VfsInodeKey::new(1, 30), file_meta(30, 0o644, 64, 1), 0, 1, 1, 1, 1);
        dc.put_if_gen(1, 2, b"native", DcacheValue::Positive { inode: 10, kind: EntryKind::Directory }, 1, 1);
        dc.put_if_gen(1, 10, b"work", DcacheValue::Positive { inode: 20, kind: EntryKind::Directory }, 1, 1);
        dc.put_if_gen(1, 20, b"main.rs", DcacheValue::Positive { inode: 30, kind: EntryKind::Regular }, 1, 1);

        let full = "/native/work/main.rs";
        let mut seen = alloc::vec::Vec::new();
        let out = resolve_path_with_dir_hook(
            1, 2, full, true, true, 1000, 1000, 1, true, false,
            |m, p, n, f, u, g, ns_gen| dc.get(m, p, n, f, u, g, ns_gen),
            |k| ic.get(k, 1),
            |plen, ino, is_last| seen.push((&full[..plen], ino, is_last)),
        );
        assert!(matches!(out, ResolveOutcome::Hit(h) if h.meta.inode == 30));
        assert_eq!(seen, alloc::vec![("/native", 10, false), ("/native/work", 20, true)]);

        // Resuming from verified ancestor "/native" (inode 10) must skip icache[10].
        let mut ic_calls = alloc::vec::Vec::new();
        let mut seen2 = alloc::vec::Vec::new();
        let sub = &full["/native".len() + 1..];
        let out2 = resolve_path_with_dir_hook(
            1, 10, sub, false, true, 1000, 1000, 1, true, true,
            |m, p, n, f, u, g, ns_gen| dc.get(m, p, n, f, u, g, ns_gen),
            |k| {
                ic_calls.push(k.inode);
                ic.get(k, 1)
            },
            |plen, ino, is_last| seen2.push((&sub[..plen], ino, is_last)),
        );
        assert!(matches!(out2, ResolveOutcome::Hit(h) if h.meta.inode == 30));
        assert_eq!(ic_calls, alloc::vec![20, 30]);
        assert_eq!(seen2, alloc::vec![("work", 20, true)]);
    }

    #[test]
    fn discard_unmaterializable_stops_infinite_retry() {
        let mut ns = PendingNamespace::new();
        let meta = ns
            .create_virtual(
                1,
                26293,
                dir_meta(26293, 0o700),
                b"f_000083",
                EntryKind::Regular,
                0o600,
                1000,
                1000,
                10,
                CachedTimestamp { seconds: 100, nanoseconds: 0 },
                true,
            )
            .expect("create virtual file");
        let step = ns
            .begin_next_eligible_step(1, 100, 0, true)
            .expect("step must be eligible");
        assert_eq!(step.vino, meta.inode);
        let discarded = ns.discard_unmaterializable(1, meta.inode);
        assert!(discarded.is_some());
        assert_eq!(ns.len(), 0);
        assert!(ns.begin_next_eligible_step(1, 200, 0, true).is_none());
    }
}
