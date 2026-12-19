#![forbid(unsafe_code)]
//! VFS cache values, lifecycle and path lookup.

use crate::vfs_ffi as ffi;
pub use crate::vfs_ffi::SharedCache;
use alloc::{boxed::Box, collections::BTreeMap, sync::Arc, vec::Vec};
use core::{
    cmp::Ordering as CmpOrdering,
    hash::{Hash, Hasher},
};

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
    ffi::shard(mount, parent_inode, name)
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

/// Result of querying a single `(mount, parent_inode, name)` in `DcacheShard`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DcacheLookup {
    HitPositive { inode: u32, kind: EntryKind },
    HitNegative,
    Miss,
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
            if comp.is_empty() || comp.len() > MAX_NAME_BYTES || comp == "." || comp == ".." {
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
        if dir_hit.meta.kind() != Some(EntryKind::Directory) || !dir_hit.meta.permits(uid, gid, 1) {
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
            EntryKind::Regular | EntryKind::Symlink => (if self.unlinked { 0 } else { 1 }, 0, 0),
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

impl EntryKind {
    pub(crate) fn code(self) -> u32 {
        match self {
            Self::Regular => ffi::REGULAR,
            Self::Directory => ffi::DIRECTORY,
            Self::Symlink => ffi::SYMLINK,
        }
    }

    pub(crate) fn decode(code: u32) -> Self {
        Self::from_ext4_file_type(code as u8).expect("invalid VFS entry kind")
    }
}

impl From<CachedTimestamp> for ffi::Timestamp {
    fn from(t: CachedTimestamp) -> Self {
        Self {
            seconds: t.seconds,
            nanoseconds: t.nanoseconds,
        }
    }
}

impl From<ffi::Timestamp> for CachedTimestamp {
    fn from(t: ffi::Timestamp) -> Self {
        Self {
            seconds: t.seconds,
            nanoseconds: t.nanoseconds,
        }
    }
}

impl From<CachedMetadata> for ffi::Metadata {
    fn from(m: CachedMetadata) -> Self {
        Self {
            inode: m.inode,
            generation: m.generation,
            mode: m.mode,
            uid: m.uid,
            gid: m.gid,
            links: m.links,
            size: m.size,
            sectors: m.sectors,
            accessed: m.accessed.into(),
            modified: m.modified.into(),
            changed: m.changed.into(),
            created: m.created.unwrap_or_default().into(),
            has_created: m.created.is_some(),
        }
    }
}

impl From<ffi::Metadata> for CachedMetadata {
    fn from(m: ffi::Metadata) -> Self {
        Self {
            inode: m.inode,
            generation: m.generation,
            mode: m.mode,
            uid: m.uid,
            gid: m.gid,
            links: m.links,
            size: m.size,
            sectors: m.sectors,
            accessed: m.accessed.into(),
            modified: m.modified.into(),
            changed: m.changed.into(),
            created: m.has_created.then(|| m.created.into()),
        }
    }
}

impl From<ffi::Hit> for IcacheHit {
    fn from(h: ffi::Hit) -> Self {
        Self {
            meta: h.meta.into(),
            meta_gen: h.meta_gen,
            file_cache_gen: h.file_gen,
            stat_valid: h.stat_valid,
        }
    }
}

impl From<DcacheValue> for ffi::Dentry {
    fn from(v: DcacheValue) -> Self {
        use DcacheValue::*;
        let mut d = Self::default();
        match v {
            Positive { inode, kind } | FollowedPositive { inode, kind, .. } => {
                d.status = ffi::POSITIVE;
                d.inode = inode;
                d.kind = kind.code();
            }
            Negative | FollowedNegative { .. } => d.status = ffi::NEGATIVE,
        }
        if let FollowedPositive {
            ns_gen, uid, gid, ..
        }
        | FollowedNegative { ns_gen, uid, gid } = v
        {
            d.followed = true;
            d.ns = ns_gen;
            d.uid = uid;
            d.gid = gid;
        }
        d
    }
}

impl From<ffi::Dentry> for DcacheLookup {
    fn from(d: ffi::Dentry) -> Self {
        match d.status {
            ffi::POSITIVE => Self::HitPositive {
                inode: d.inode,
                kind: EntryKind::decode(d.kind),
            },
            ffi::NEGATIVE => Self::HitNegative,
            _ => Self::Miss,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Lookup<'a> {
    pub mount: u64,
    pub start: u32,
    pub path: &'a str,
    pub absolute: bool,
    pub follow: bool,
    pub uid: u32,
    pub gid: u32,
    pub cpu: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatCacheProof {
    pub dir_ep: u64,
    pub d_shard: usize,
    pub d_seq: u64,
    pub i_shard: usize,
    pub i_seq: u64,
}

impl From<StatCacheProof> for ffi::Proof {
    fn from(p: StatCacheProof) -> Self {
        Self {
            valid: true,
            tree: p.dir_ep,
            d_shard: p.d_shard,
            d_seq: p.d_seq,
            i_shard: p.i_shard,
            i_seq: p.i_seq,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Prepared(ffi::Prep);

#[derive(Default)]
pub(crate) struct Mutation<'a> {
    pub op: u32,
    pub mount: u64,
    pub parent: u32,
    pub name: &'a [u8],
    pub dst_parent: u32,
    pub dst_name: &'a [u8],
    pub inode: Option<u32>,
    pub other: u32,
    pub kind: Option<EntryKind>,
    pub known_regular: bool,
    pub files: [bool; 2],
}

pub struct PendingChange<'a> {
    pub mount: u64,
    pub parent: u32,
    pub meta: CachedMetadata,
    pub name: &'a [u8],
    pub kind: EntryKind,
    pub perm: u16,
    pub uid: u32,
    pub gid: u32,
    pub now: u64,
    pub ts: CachedTimestamp,
    pub open: bool,
    pub exclusive: bool,
}

impl SharedCache {
    fn new(config: VfsCacheConfig) -> Self {
        Self::configured(ffi::Config {
            dentries: config.dcache_shard_cap,
            inodes: config.icache_shard_cap,
            dir_bytes: config.dircache_max_bytes,
            kernel: false,
        })
    }

    pub fn namespace_gen(&self) -> u64 {
        self.counter(ffi::NS)
    }
    pub fn icache_epoch(&self) -> u64 {
        self.counter(ffi::IC)
    }
    pub fn dir_tree_epoch(&self) -> u64 {
        self.counter(ffi::TREE)
    }
    pub fn writeback_seq(&self) -> u64 {
        self.counter(ffi::WB)
    }
    pub fn pending_count(&self) -> usize {
        self.counter(ffi::NODES) as usize
    }

    pub fn resolve(
        &self,
        q: Lookup<'_>,
        traverse: bool,
    ) -> (ResolveOutcome, Option<StatCacheProof>) {
        let r = self.walk(q, traverse, false);
        let outcome = match r.status {
            ffi::POSITIVE => ResolveOutcome::Hit(r.hit.into()),
            ffi::NEGATIVE => ResolveOutcome::NotFound,
            ffi::NOT_DIRECTORY => ResolveOutcome::NotDirectory,
            ffi::DENIED => ResolveOutcome::Denied,
            _ => ResolveOutcome::Miss,
        };
        let p = r.proof;
        (
            outcome,
            p.valid.then_some(StatCacheProof {
                dir_ep: p.tree,
                d_shard: p.d_shard,
                d_seq: p.d_seq,
                i_shard: p.i_shard,
                i_seq: p.i_seq,
            }),
        )
    }

    pub fn resolve_parent<'a>(&self, q: Lookup<'a>) -> Option<(u32, &'a str)> {
        let r = self.walk(q, false, true);
        if r.status != ffi::POSITIVE {
            return None;
        }
        Some((r.parent, q.path.get(r.leaf..)?))
    }

    pub fn fast_stat(&self, q: Lookup<'_>, sequences: &[u64]) -> Option<Option<CachedMetadata>> {
        let stat = self.fast_get(q, sequences);
        match stat.status {
            ffi::POSITIVE => Some(Some(stat.meta.into())),
            ffi::NEGATIVE => Some(None),
            _ => None,
        }
    }

    pub fn cache_stat(
        &self,
        q: Lookup<'_>,
        proof: StatCacheProof,
        meta: Option<CachedMetadata>,
        fc_shard: usize,
        fc_seq: u64,
        wb: u64,
        current_fc: u64,
    ) -> bool {
        self.fast_put(
            q,
            ffi::FastStat {
                status: if meta.is_some() {
                    ffi::POSITIVE
                } else {
                    ffi::NEGATIVE
                },
                meta: meta.map(Into::into).unwrap_or_default(),
                proof: proof.into(),
                fc_shard,
                fc_seq,
                wb,
            },
            current_fc,
        )
    }

    pub fn get_inode(&self, mount: u64, inode: u32, cpu: usize) -> Option<IcacheHit> {
        let h = self.iget(mount, inode, cpu);
        h.found.then(|| h.into())
    }

    pub fn put_inode(
        &self,
        mount: u64,
        meta: CachedMetadata,
        fc: u64,
        ns: u64,
        epoch: u64,
    ) -> bool {
        self.iput(mount, meta.into(), fc, ns, epoch)
    }

    pub fn put_dentry(
        &self,
        mount: u64,
        parent: u32,
        name: &[u8],
        value: DcacheValue,
        ns: u64,
    ) -> bool {
        self.dput(mount, parent, name, value.into(), ns)
    }

    pub fn invalidate_dentry(&self, mount: u64, parent: u32, name: &[u8]) -> bool {
        self.invalidate(ffi::DCACHE, mount, parent, name) != 0
    }

    pub fn invalidate_inode(&self, mount: u64, inode: u32) -> bool {
        self.invalidate(ffi::ICACHE, mount, inode, &[]) != 0
    }

    pub fn invalidate_dir_stat(&self, mount: u64, inode: u32) -> bool {
        self.update(mount, inode, ffi::STALE, 0, 0)
    }

    pub fn update_size(&self, mount: u64, inode: u32, size: u64) -> bool {
        self.update(mount, inode, ffi::SIZE, size, 0)
    }

    pub fn writeback(&self, mount: u64, inode: u32, size: Option<u64>, fc: u64) -> bool {
        self.update(
            mount,
            inode,
            if size.is_some() {
                ffi::WRITEBACK
            } else {
                ffi::DROP
            },
            size.unwrap_or(0),
            fc,
        )
    }

    pub fn get_dir(&self, mount: u64, inode: u32, cpu: usize) -> Option<Arc<[CachedDirEntry]>> {
        Some(self.directory(mount, inode, cpu)?.entries().into())
    }

    pub fn put_dir(&self, mount: u64, inode: u32, entries: &[CachedDirEntry], ns: u64) -> isize {
        ffi::Snapshot::new(entries).map_or(0, |s| self.publish(mount, inode, &s, ns))
    }

    pub fn invalidate_dir(&self, mount: u64, inode: u32) -> usize {
        self.invalidate(ffi::DIRCACHE, mount, inode, &[])
    }

    pub fn prepare(
        &self,
        mount: u64,
        parent: u32,
        name: &[u8],
        dst: Option<(u32, &[u8])>,
    ) -> Prepared {
        Prepared(self.prepare_raw(mount, parent, name, dst))
    }

    pub fn create(
        &self,
        mount: u64,
        parent: u32,
        name: &[u8],
        inode: Option<u32>,
        kind: Option<EntryKind>,
    ) {
        self.mutate(
            Mutation {
                op: ffi::CREATE,
                mount,
                parent,
                name,
                inode,
                kind,
                ..Default::default()
            },
            ffi::Prep::default(),
        );
    }

    pub fn remove(&self, mount: u64, parent: u32, name: &[u8], inode: u32, prep: Prepared) {
        self.mutate(
            Mutation {
                op: ffi::REMOVE,
                mount,
                parent,
                name,
                inode: Some(inode),
                ..Default::default()
            },
            prep.0,
        );
    }

    pub fn link(&self, mount: u64, parent: u32, name: &[u8], inode: u32, prep: Prepared) {
        self.mutate(
            Mutation {
                op: ffi::LINK,
                mount,
                parent,
                name,
                inode: Some(inode),
                ..Default::default()
            },
            prep.0,
        );
    }

    pub fn rename(
        &self,
        mount: u64,
        src: (u32, &[u8]),
        dst: (u32, &[u8]),
        inodes: [u32; 2],
        prep: Prepared,
        known_regular: bool,
        files: [bool; 2],
    ) {
        self.mutate(
            Mutation {
                op: ffi::RENAME,
                mount,
                parent: src.0,
                name: src.1,
                dst_parent: dst.0,
                dst_name: dst.1,
                inode: Some(inodes[0]),
                other: inodes[1],
                known_regular,
                files,
                kind: None,
            },
            prep.0,
        );
    }

    pub fn chmod(&self, mount: u64, inode: u32) {
        self.mutate(
            Mutation {
                op: ffi::CHMOD,
                mount,
                inode: Some(inode),
                ..Default::default()
            },
            ffi::Prep::default(),
        );
    }

    pub fn lookup_child(&self, mount: u64, parent: u32, name: &[u8]) -> Option<(u32, EntryKind)> {
        let d = self.pending_lookup(mount, parent, name);
        (d.status == ffi::POSITIVE).then(|| (d.inode, EntryKind::decode(d.kind)))
    }

    pub fn get_meta(&self, mount: u64, vino: u32) -> Option<CachedMetadata> {
        let h = self.pending_meta(mount, vino);
        h.found.then(|| h.meta.into())
    }

    pub fn on_open(&self, mount: u64, vino: u32) -> bool {
        self.pending_handle(mount, vino, 1)
    }
    pub fn on_close(&self, mount: u64, vino: u32) -> bool {
        self.pending_handle(mount, vino, 2)
    }
    pub fn reap_unlinked(&self, mount: u64, vino: u32) -> bool {
        self.pending_handle(mount, vino, 3)
    }

    pub fn try_create(
        &self,
        request: PendingChange<'_>,
    ) -> Option<Result<CachedMetadata, VfsPendingError>> {
        let c = self.change(request, false);
        pending_result(c.error, || c.meta.into())
    }

    pub fn try_remove(
        &self,
        request: PendingChange<'_>,
    ) -> Option<Result<RemovedVirtual, VfsPendingError>> {
        let c = self.change(request, true);
        pending_result(c.error, || RemovedVirtual {
            vino: c.meta.inode,
            kind: CachedMetadata::from(c.meta).kind().unwrap(),
            discard_cache_now: c.discard,
        })
    }

    pub fn begin_target(&self, mount: u64, vino: u32) -> MaterializeTarget {
        let step = self.begin(mount, vino, false, 0, 0, false);
        match step.status {
            ffi::ALREADY => MaterializeTarget::AlreadyMaterialized(step.real),
            ffi::WAIT => MaterializeTarget::BusyWait,
            ffi::STEP => MaterializeTarget::Step(step.into()),
            _ => MaterializeTarget::UnlinkedOrMissing,
        }
    }

    pub fn begin_next(
        &self,
        mount: u64,
        now: u64,
        expiry: u64,
        force: bool,
    ) -> Option<MaterializeStep> {
        let step = self.begin(mount, 0, true, now, expiry, force);
        (step.status == ffi::STEP).then(|| step.into())
    }

    pub fn abort(&self, mount: u64, vino: u32) {
        self.finish(mount, vino, ffi::ABORT, ffi::Metadata::default(), 0);
    }

    pub fn discard(&self, mount: u64, vino: u32) -> Option<MaterializedCommit> {
        committed(self.finish(mount, vino, ffi::DISCARD, ffi::Metadata::default(), 0))
    }

    pub fn commit(
        &self,
        mount: u64,
        vino: u32,
        meta: CachedMetadata,
        fc: u64,
    ) -> Option<MaterializedCommit> {
        committed(self.finish(mount, vino, ffi::COMMIT, meta.into(), fc))
    }
}

fn pending_result<T>(code: u32, value: impl FnOnce() -> T) -> Option<Result<T, VfsPendingError>> {
    use VfsPendingError::*;
    Some(Err(match code {
        0 => return Some(Ok(value())),
        ffi::BACKEND => return None,
        ffi::EXISTS => AlreadyExists,
        ffi::MISSING => NotFound,
        ffi::NOT_DIR => NotDirectory,
        ffi::IS_DIR => IsDirectory,
        ffi::NOT_EMPTY => NotEmpty,
        ffi::ACCESS => Denied,
        ffi::INVALID => InvalidName,
        ffi::FULL => CapacityFull,
        ffi::BUSY => BusyMaterializing,
        ffi::OPEN_DIRECTORY => OpenDirectory,
        _ => panic!("invalid VFS change result"),
    }))
}

impl From<ffi::MaterializeStep> for MaterializeStep {
    fn from(s: ffi::MaterializeStep) -> Self {
        Self {
            mount: s.mount,
            vino: s.vino,
            parent_real_ino: s.parent,
            name: CompactName::from_bytes(&s.name[..s.len]),
            kind: EntryKind::decode(s.kind),
            mode: s.mode,
            uid: s.uid,
            gid: s.gid,
            ts: s.ts.into(),
        }
    }
}

fn committed(s: ffi::MaterializeStep) -> Option<MaterializedCommit> {
    (s.status == ffi::STEP).then(|| MaterializedCommit {
        parent_ino: s.parent,
        name: CompactName::from_bytes(&s.name[..s.len]),
        kind: EntryKind::decode(s.kind),
    })
}

/// Keep the caller's Arc while the native snapshot remains current.
struct DirectoryView {
    id: usize,
    entries: Arc<[CachedDirEntry]>,
}

pub struct VfsCache {
    cache: SharedCache,
    views: BTreeMap<VfsInodeKey, DirectoryView>,
}

impl Default for VfsCache {
    fn default() -> Self {
        Self::new(VfsCacheConfig::default())
    }
}

impl VfsCache {
    pub fn new(config: VfsCacheConfig) -> Self {
        Self {
            cache: SharedCache::new(config),
            views: BTreeMap::new(),
        }
    }

    pub fn namespace_gen(&self) -> u64 {
        self.cache.namespace_gen()
    }

    pub fn bump_namespace_gen(&self) -> u64 {
        self.cache.bump(1)
    }

    pub fn icache_epoch(&self) -> u64 {
        self.cache.icache_epoch()
    }

    pub fn bump_icache_epoch(&self) -> u64 {
        self.cache.bump(2)
    }

    pub fn dircache_bytes(&self) -> usize {
        self.cache.counter(ffi::BYTES) as usize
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
        self.cache
            .dget(mount, parent_inode, name, follow, uid, gid, false)
            .into()
    }

    pub fn put_dentry_if_gen(
        &mut self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        value: DcacheValue,
        expected_gen: u64,
    ) -> bool {
        self.cache
            .put_dentry(mount, parent_inode, name, value, expected_gen)
    }

    pub fn invalidate_dentry(&mut self, mount: u64, parent_inode: u32, name: &[u8]) -> bool {
        self.cache.invalidate_dentry(mount, parent_inode, name)
    }

    pub fn get_inode(&self, mount: u64, inode: u32) -> Option<IcacheHit> {
        self.cache.get_inode(mount, inode, 0)
    }

    pub fn put_inode_if_gen(
        &mut self,
        mount: u64,
        meta: CachedMetadata,
        file_cache_gen: u64,
        expected_ns_gen: u64,
        expected_epoch: u64,
    ) -> bool {
        self.cache
            .put_inode(mount, meta, file_cache_gen, expected_ns_gen, expected_epoch)
    }

    pub fn invalidate_inode(&mut self, mount: u64, inode: u32) -> bool {
        self.cache.invalidate_inode(mount, inode)
    }

    pub fn invalidate_dir_stat(&mut self, mount: u64, inode: u32) -> bool {
        self.cache.invalidate_dir_stat(mount, inode)
    }

    pub fn update_size(&mut self, mount: u64, inode: u32, new_size: u64) -> bool {
        self.cache.update_size(mount, inode, new_size)
    }

    pub fn get_dir(&self, mount: u64, dir_inode: u32) -> Option<Arc<[CachedDirEntry]>> {
        let snapshot = self.cache.directory(mount, dir_inode, 0)?;
        if let Some(view) = self.views.get(&VfsInodeKey::new(mount, dir_inode))
            && view.id == snapshot.id()
        {
            return Some(view.entries.clone());
        }
        Some(snapshot.entries().into())
    }

    pub fn put_dir_if_gen(
        &mut self,
        mount: u64,
        dir_inode: u32,
        entries: Arc<[CachedDirEntry]>,
        expected_ns_gen: u64,
    ) -> bool {
        self.publish(VfsInodeKey::new(mount, dir_inode), entries, expected_ns_gen) != 0
    }

    pub fn invalidate_dir(&mut self, mount: u64, dir_inode: u32) -> usize {
        self.views.remove(&VfsInodeKey::new(mount, dir_inode));
        self.cache.invalidate_dir(mount, dir_inode)
    }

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
        self.cache
            .resolve(
                Lookup {
                    mount,
                    start: start_inode,
                    path,
                    absolute,
                    follow: follow_links,
                    uid,
                    gid,
                    cpu: 0,
                },
                false,
            )
            .0
    }

    pub fn on_create(
        &mut self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        new_inode: Option<u32>,
    ) {
        self.cache
            .create(mount, parent_inode, name, new_inode, None);
        self.views.remove(&VfsInodeKey::new(mount, parent_inode));
    }

    pub fn on_remove(&mut self, mount: u64, parent_inode: u32, name: &[u8]) {
        let prep = self.cache.prepare(mount, parent_inode, name, None);
        self.cache.remove(mount, parent_inode, name, 0, prep);
        self.views.remove(&VfsInodeKey::new(mount, parent_inode));
    }

    pub fn on_rename(
        &mut self,
        mount: u64,
        src_parent: u32,
        old_name: &[u8],
        dst_parent: u32,
        new_name: &[u8],
    ) {
        let dst = (dst_parent, new_name);
        let prep = self.cache.prepare(mount, src_parent, old_name, Some(dst));
        self.cache.rename(
            mount,
            (src_parent, old_name),
            dst,
            [0; 2],
            prep,
            false,
            [false; 2],
        );
        self.views.remove(&VfsInodeKey::new(mount, src_parent));
        self.views.remove(&VfsInodeKey::new(mount, dst_parent));
    }

    pub fn on_chmod(&mut self, mount: u64, inode: u32) {
        self.cache.chmod(mount, inode);
    }

    pub fn dcache_total_entries(&self) -> usize {
        self.cache.count(ffi::DCACHE)
    }

    pub fn icache_total_entries(&self) -> usize {
        self.cache.count(ffi::ICACHE)
    }

    pub fn dircache_total_entries(&self) -> usize {
        self.cache.count(ffi::DIRCACHE)
    }

    fn publish(&mut self, key: VfsInodeKey, entries: Arc<[CachedDirEntry]>, ns: u64) -> isize {
        let Some(snapshot) = ffi::Snapshot::new(&entries) else {
            return 0;
        };
        let cursor = self.cache.counter(ffi::CURSOR);
        let delta = self.cache.publish(key.mount, key.inode, &snapshot, ns);
        let trimmed = cursor != self.cache.counter(ffi::CURSOR);
        if trimmed {
            // Eviction can retire views on any shard.
            self.views.clear();
        }
        if (!trimmed && delta != 0)
            || self
                .cache
                .directory(key.mount, key.inode, 0)
                .is_some_and(|s| s.id() == snapshot.id())
        {
            self.views.insert(
                key,
                DirectoryView {
                    id: snapshot.id(),
                    entries,
                },
            );
        }
        delta
    }
}

#[derive(Default)]
pub struct PendingNamespace {
    cache: Option<SharedCache>,
}

impl PendingNamespace {
    fn cache(&mut self) -> &SharedCache {
        self.cache
            .get_or_insert_with(|| SharedCache::new(VfsCacheConfig::default()))
    }

    pub const fn new() -> Self {
        Self { cache: None }
    }

    pub fn len(&self) -> usize {
        self.cache.as_ref().map_or(0, SharedCache::pending_count)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn has_linked_nodes(&self, mount: Option<u64>) -> bool {
        self.oldest_created_ns(mount).is_some()
    }

    pub fn oldest_created_ns(&self, mount: Option<u64>) -> Option<u64> {
        self.cache.as_ref()?.oldest_created_ns(mount)
    }

    pub fn resolve_live_inode(&self, mount: u64, inode: u32) -> u32 {
        self.cache
            .as_ref()
            .map_or(inode, |c| c.resolve_live_inode(mount, inode))
    }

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
        self.cache()
            .try_create(PendingChange {
                mount,
                parent: parent_ino,
                meta: parent_meta,
                name,
                kind,
                perm: perm_bits,
                uid,
                gid,
                now: now_ns,
                ts,
                open: open_on_create,
                exclusive: false,
            })
            .expect("standalone namespace")
    }

    pub fn lookup_child(
        &self,
        mount: u64,
        parent_ino: u32,
        name: &[u8],
    ) -> Option<(u32, EntryKind)> {
        self.cache.as_ref()?.lookup_child(mount, parent_ino, name)
    }

    pub fn get_meta(&self, mount: u64, vino: u32) -> Option<CachedMetadata> {
        self.cache.as_ref()?.get_meta(mount, vino)
    }

    pub fn list_children(&self, mount: u64, parent_ino: u32) -> Vec<CachedDirEntry> {
        self.cache
            .as_ref()
            .map_or_else(Vec::new, |c| c.list_children(mount, parent_ino))
    }

    pub fn has_children(&self, mount: u64, parent_ino: u32) -> bool {
        self.cache
            .as_ref()
            .is_some_and(|c| c.has_children(mount, parent_ino))
    }

    pub fn on_open(&mut self, mount: u64, vino: u32) -> bool {
        self.cache().on_open(mount, vino)
    }

    pub fn on_close(&mut self, mount: u64, vino: u32) -> bool {
        self.cache().on_close(mount, vino)
    }

    pub fn reap_unlinked(&mut self, mount: u64, vino: u32) -> bool {
        self.cache().reap_unlinked(mount, vino)
    }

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
        self.remove_virtual_ex(
            mount,
            parent_ino,
            parent_meta,
            name,
            directory,
            uid,
            gid,
            ts,
            false,
        )
    }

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
        self.cache()
            .try_remove(PendingChange {
                mount,
                parent: parent_ino,
                meta: parent_meta,
                name,
                kind: if directory {
                    EntryKind::Directory
                } else {
                    EntryKind::Regular
                },
                perm: 0,
                uid,
                gid,
                now: 0,
                ts,
                open: external_open_handles,
                exclusive: false,
            })
            .expect("standalone namespace")
    }

    pub fn begin_materialize_step_for_target(
        &mut self,
        mount: u64,
        target_vino: u32,
    ) -> MaterializeTarget {
        self.cache().begin_target(mount, target_vino)
    }

    pub fn begin_next_eligible_step(
        &mut self,
        mount: u64,
        now_ns: u64,
        expire_ns: u64,
        force_all: bool,
    ) -> Option<MaterializeStep> {
        self.cache().begin_next(mount, now_ns, expire_ns, force_all)
    }

    pub fn abort_materializing(&mut self, mount: u64, vino: u32) {
        self.cache().abort(mount, vino);
    }

    pub fn discard_unmaterializable(
        &mut self,
        mount: u64,
        vino: u32,
    ) -> Option<MaterializedCommit> {
        self.cache().discard(mount, vino)
    }

    pub fn commit_materialized(
        &mut self,
        mount: u64,
        vino: u32,
        real_ino: u32,
    ) -> Option<MaterializedCommit> {
        committed(self.cache().finish(
            mount,
            vino,
            ffi::COMMIT,
            ffi::Metadata {
                inode: real_ino,
                ..Default::default()
            },
            0,
        ))
    }
}

// The standalone shard interfaces accept keys from any native shard, with
// one capacity and caller-supplied generations across that entire key set.
// Only those interfaces need a shared eviction order. Values live in the ABI.
use core::sync::atomic::{AtomicU64, Ordering};

struct Access<K, V> {
    key: K,
    view: V,
    tick: AtomicU64,
}

struct Shard<K, V = u64> {
    cache: Option<SharedCache>,
    capacity: usize,
    writes: u64,
    order: Vec<Access<K, V>>,
}

impl<K: Eq, V> Shard<K, V> {
    const fn new(capacity: usize) -> Self {
        Self {
            cache: None,
            capacity,
            writes: 0,
            order: Vec::new(),
        }
    }

    fn cache(&mut self) -> &SharedCache {
        self.cache.get_or_insert_with(|| {
            SharedCache::configured(ffi::Config {
                dentries: usize::MAX,
                inodes: usize::MAX,
                dir_bytes: usize::MAX,
                kernel: false,
            })
        })
    }

    fn touch(&self, row: &Access<K, V>) {
        row.tick.store(self.writes | 1, Ordering::Relaxed);
    }

    fn record(&mut self, key: K, view: V) -> Option<K> {
        self.writes = self.writes.wrapping_add(2);
        let row = Access {
            key,
            view,
            tick: AtomicU64::new(self.writes),
        };
        if let Some(old) = self.order.iter_mut().find(|r| r.key == row.key) {
            *old = row;
            return None;
        }
        let victim = if self.order.len() == self.capacity {
            self.oldest()
        } else {
            None
        };
        self.order.push(row);
        victim
    }

    fn oldest(&mut self) -> Option<K> {
        let (i, _) = self
            .order
            .iter()
            .enumerate()
            .min_by_key(|(_, r)| r.tick.load(Ordering::Relaxed))?;
        Some(self.order.remove(i).key)
    }
}

pub struct DcacheShard(Shard<DcacheKey>);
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
        Self(Shard::new(capacity))
    }

    pub fn len(&self) -> usize {
        self.0.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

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
        self.get_lazy_gen(mount, parent_inode, name, follow, uid, gid, || {
            current_ns_gen
        })
        .0
    }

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
        let Some(cache) = &self.0.cache else {
            return (DcacheLookup::Miss, false);
        };
        let hit = cache.dget(mount, parent_inode, name, follow, uid, gid, false);
        if hit.status == 0 {
            return (DcacheLookup::Miss, false);
        }
        let row = self
            .0
            .order
            .iter()
            .find(|r| {
                r.key.mount == mount
                    && r.key.parent_inode == parent_inode
                    && r.key.name.as_bytes() == name
            })
            .unwrap();
        if hit.followed && get_ns_gen() != row.view {
            return (DcacheLookup::Miss, false);
        }
        self.0.touch(row);
        (hit.into(), hit.followed)
    }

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
        match self
            .0
            .cache
            .as_ref()?
            .dget(mount, parent_inode, name, false, 0, 0, true)
            .into()
        {
            DcacheLookup::HitPositive { inode, kind } => Some(Some((inode, kind))),
            DcacheLookup::HitNegative => Some(None),
            DcacheLookup::Miss => None,
        }
    }

    pub fn put_if_gen(
        &mut self,
        mount: u64,
        parent_inode: u32,
        name: &[u8],
        value: DcacheValue,
        expected_gen: u64,
        current_gen: u64,
    ) -> bool {
        if expected_gen != current_gen || self.0.capacity == 0 {
            return false;
        }
        let cache = self.0.cache();
        let mut d = ffi::Dentry::from(value);
        let generation = d.ns;
        d.ns = cache.namespace_gen();
        if !cache.dput(mount, parent_inode, name, d, d.ns) {
            return false;
        }
        let key = DcacheKey {
            mount,
            parent_inode,
            name: CompactName::from_bytes(name),
        };
        if let Some(old) = self.0.record(key, generation) {
            self.0
                .cache()
                .invalidate_dentry(old.mount, old.parent_inode, old.name.as_bytes());
        }
        true
    }

    pub fn invalidate(&mut self, mount: u64, parent_inode: u32, name: &[u8]) -> bool {
        self.0.order.retain(|r| {
            r.key.mount != mount
                || r.key.parent_inode != parent_inode
                || r.key.name.as_bytes() != name
        });
        self.0.cache().invalidate_dentry(mount, parent_inode, name)
    }

    pub fn invalidate_mount(&mut self, mount: u64) {
        let Some(cache) = &self.0.cache else { return };
        // A whole-cache mount flush also expires followed names on other mounts.
        self.0.order.retain(|r| {
            if r.key.mount != mount {
                return true;
            }
            cache.invalidate_dentry(mount, r.key.parent_inode, r.key.name.as_bytes());
            false
        });
    }
}

pub struct IcacheShard(Shard<VfsInodeKey>);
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
        Self(Shard::new(capacity))
    }

    pub fn len(&self) -> usize {
        self.0.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, key: VfsInodeKey, current_epoch: u64) -> Option<IcacheHit> {
        let row = self
            .0
            .order
            .iter()
            .find(|r| r.key == key && r.view == current_epoch)?;
        let hit = self.0.cache.as_ref()?.get_inode(key.mount, key.inode, 0)?;
        self.0.touch(row);
        Some(hit)
    }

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
            || self.0.capacity == 0
            || meta.inode != key.inode
        {
            return false;
        }
        let cache = self.0.cache();
        if !cache.put_inode(
            key.mount,
            meta,
            file_cache_gen,
            cache.namespace_gen(),
            cache.icache_epoch(),
        ) {
            return false;
        }
        if let Some(old) = self.0.record(key, current_epoch) {
            self.0.cache().invalidate_inode(old.mount, old.inode);
        }
        true
    }

    pub fn invalidate(&mut self, key: VfsInodeKey) -> bool {
        self.0.order.retain(|r| r.key != key);
        self.0.cache().invalidate_inode(key.mount, key.inode)
    }

    pub fn invalidate_dir_stat_shared(&self, key: VfsInodeKey) -> Option<bool> {
        let Some(cache) = &self.0.cache else {
            return Some(false);
        };
        let Some(hit) = cache.get_inode(key.mount, key.inode, 0) else {
            return Some(false);
        };
        (hit.meta.kind() == Some(EntryKind::Directory))
            .then(|| cache.invalidate_dir_stat(key.mount, key.inode))
    }

    pub fn invalidate_dir_stat(&mut self, key: VfsInodeKey) -> bool {
        self.invalidate_dir_stat_shared(key)
            .unwrap_or_else(|| self.invalidate(key))
    }

    pub fn update_size(&mut self, key: VfsInodeKey, new_size: u64) -> bool {
        let Some(row) = self.0.order.iter().find(|r| r.key == key) else {
            return false;
        };
        self.0.touch(row);
        self.0.cache().update_size(key.mount, key.inode, new_size)
    }

    pub fn update_after_writeback(
        &mut self,
        key: VfsInodeKey,
        new_size: u64,
        new_file_cache_gen: u64,
        current_epoch: u64,
    ) -> bool {
        if self.get(key, current_epoch).is_none() {
            self.invalidate(key);
            return false;
        }
        self.0
            .cache()
            .writeback(key.mount, key.inode, Some(new_size), new_file_cache_gen)
    }

    pub fn invalidate_mount(&mut self, mount: u64) {
        self.0.order.retain(|r| r.key.mount != mount);
        self.0.cache().invalidate_mount(mount);
    }
}

pub struct DirCacheShard(Shard<VfsInodeKey, DirectoryView>);
impl Default for DirCacheShard {
    fn default() -> Self {
        Self::new()
    }
}

impl DirCacheShard {
    pub const fn new() -> Self {
        Self(Shard::new(usize::MAX))
    }

    pub fn bytes(&self) -> usize {
        self.0
            .cache
            .as_ref()
            .map_or(0, |c| c.counter(ffi::BYTES) as usize)
    }

    pub fn len(&self) -> usize {
        self.0.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, key: VfsInodeKey) -> Option<Arc<[CachedDirEntry]>> {
        let row = self.0.order.iter().find(|r| r.key == key)?;
        let current = self.0.cache.as_ref()?.directory(key.mount, key.inode, 0)?;
        self.0.touch(row);
        (current.id() == row.view.id).then(|| row.view.entries.clone())
    }

    pub fn slice_bytes(entries: &[CachedDirEntry]) -> usize {
        entries
            .iter()
            .fold(64usize, |n, e| n.saturating_add(e.estimated_bytes()))
    }

    pub fn put_if_gen(
        &mut self,
        key: VfsInodeKey,
        entries: Arc<[CachedDirEntry]>,
        expected_ns_gen: u64,
        current_ns_gen: u64,
        max_single_bytes: usize,
    ) -> isize {
        if expected_ns_gen != current_ns_gen || Self::slice_bytes(&entries) > max_single_bytes {
            return 0;
        }
        let cache = self.0.cache();
        let Some(snapshot) = ffi::Snapshot::new(&entries) else {
            return 0;
        };
        let delta = cache.publish(key.mount, key.inode, &snapshot, cache.namespace_gen());
        if delta != 0
            || cache
                .directory(key.mount, key.inode, 0)
                .is_some_and(|s| s.id() == snapshot.id())
        {
            self.0.record(
                key,
                DirectoryView {
                    id: snapshot.id(),
                    entries,
                },
            );
        }
        delta
    }

    pub fn invalidate(&mut self, key: VfsInodeKey) -> usize {
        self.0.order.retain(|r| r.key != key);
        self.0.cache().invalidate_dir(key.mount, key.inode)
    }

    pub fn insert_entry(&mut self, key: VfsInodeKey, entry: CachedDirEntry) -> isize {
        self.edit(key, &entry, false)
    }

    pub fn remove_entry(&mut self, key: VfsInodeKey, name: &[u8]) -> isize {
        self.edit(
            key,
            &CachedDirEntry {
                inode: 0,
                kind: EntryKind::Regular,
                name: CompactName::from_bytes(name),
            },
            true,
        )
    }

    pub fn evict_one(&mut self) -> usize {
        let Some(key) = self.0.oldest() else { return 0 };
        self.0.cache().invalidate_dir(key.mount, key.inode)
    }

    pub fn invalidate_mount(&mut self, mount: u64) -> usize {
        let before = self.bytes();
        self.0.order.retain(|r| r.key.mount != mount);
        self.0.cache().invalidate_mount(mount);
        before - self.bytes()
    }

    fn edit(&mut self, key: VfsInodeKey, entry: &CachedDirEntry, remove: bool) -> isize {
        let cache = self.0.cache();
        let delta = cache.edit(key.mount, key.inode, entry, remove);
        if let Some(snapshot) = cache.directory(key.mount, key.inode, 0) {
            if !self
                .0
                .order
                .iter()
                .any(|r| r.key == key && r.view.id == snapshot.id())
            {
                self.0.record(
                    key,
                    DirectoryView {
                        id: snapshot.id(),
                        entries: snapshot.entries().into(),
                    },
                );
            }
        } else {
            self.0.order.retain(|r| r.key != key);
        }
        delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_cache::is_virtual_inode;
    use alloc::format;

    fn make_meta(
        inode: u32,
        mode: u16,
        uid: u32,
        gid: u32,
        size: u64,
        links: u32,
    ) -> CachedMetadata {
        CachedMetadata {
            inode,
            generation: 1,
            mode,
            uid,
            gid,
            links,
            size,
            sectors: size.div_ceil(512),
            accessed: CachedTimestamp {
                seconds: 100,
                nanoseconds: 0,
            },
            modified: CachedTimestamp {
                seconds: 100,
                nanoseconds: 0,
            },
            changed: CachedTimestamp {
                seconds: 100,
                nanoseconds: 0,
            },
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
    fn standalone_mount_flush_and_snapshot_refresh_are_local() {
        let mut names = DcacheShard::new();
        let followed = DcacheValue::FollowedNegative {
            ns_gen: 12,
            uid: 3,
            gid: 4,
        };
        for mount in [1, 2] {
            assert!(names.put_if_gen(mount, 2, b"x", followed, 12, 12));
        }
        names.invalidate_mount(1);
        assert_eq!(names.get(1, 2, b"x", true, 3, 4, 12), DcacheLookup::Miss);
        assert_eq!(
            names.get(2, 2, b"x", true, 3, 4, 12),
            DcacheLookup::HitNegative
        );
        assert_eq!(names.get(2, 2, b"x", true, 3, 4, 13), DcacheLookup::Miss);

        let key = VfsInodeKey::new(1, 2);
        let mut dirs = DirCacheShard::new();
        let old: Arc<[CachedDirEntry]> = Arc::from([CachedDirEntry {
            inode: 10,
            name: CompactName::from_bytes(b"x"),
            kind: EntryKind::Regular,
        }]);
        assert!(dirs.put_if_gen(key, old.clone(), 12, 12, 512) > 0);
        assert!(Arc::ptr_eq(&old, &dirs.get(key).unwrap()));
        assert_eq!(
            dirs.insert_entry(
                key,
                CachedDirEntry {
                    inode: 11,
                    ..old[0].clone()
                }
            ),
            0
        );
        assert_eq!(dirs.get(key).unwrap()[0].inode, 11);
        assert_eq!(old[0].inode, 10);
        assert!(dirs.remove_entry(key, b"x") < 0);
        assert!(dirs.get(key).unwrap().is_empty());
        assert_eq!(dirs.evict_one(), 64);
        assert!(dirs.is_empty());
    }

    #[test]
    fn shared_stat_proofs_check_cpu_and_file_sequences() {
        let c = SharedCache::kernel(32 << 20);
        let mut file = file_meta(20, 0o644, 17, 1);
        file.created = Some(CachedTimestamp {
            seconds: -12,
            nanoseconds: 345,
        });
        for meta in [dir_meta(2, 0o755), dir_meta(10, 0o755), file] {
            assert!(c.put_inode(1, meta, 3, 1, 1));
        }
        assert!(c.put_dentry(
            1,
            2,
            b"a",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Directory
            },
            1
        ));
        assert!(c.put_dentry(
            1,
            10,
            b"f",
            DcacheValue::Positive {
                inode: 20,
                kind: EntryKind::Regular
            },
            1
        ));
        let q = Lookup {
            mount: 1,
            start: 2,
            path: "/a/f",
            absolute: true,
            follow: true,
            uid: 1000,
            gid: 1000,
            cpu: 7,
        };
        assert!(c.resolve(q, false).1.is_none());
        let proof = c.resolve(q, false).1.unwrap();
        assert_eq!(c.resolve_parent(q), Some((10, "f")));
        assert!(!c.cache_stat(q, proof, Some(file), 1, 9, 1, 10));
        assert!(c.cache_stat(q, proof, Some(file), 1, 9, 1, 9));
        assert_eq!(c.fast_stat(Lookup { cpu: 6, ..q }, &[0, 9]), None);
        assert_eq!(c.fast_stat(q, &[0, 9]), Some(Some(file)));
        assert_eq!(c.fast_stat(q, &[0, 10]), None);
        assert!(c.writeback(1, 20, Some(99), 4));
        assert_eq!(c.writeback_seq(), 2);
        assert!(!c.cache_stat(q, proof, Some(file), 1, 9, 1, 9));
    }

    #[test]
    fn shared_pending_commit_merges_and_redirects() {
        let c = SharedCache::kernel(32 << 20);
        let root = dir_meta(2, 0o755);
        let request = || PendingChange {
            mount: 1,
            parent: 2,
            meta: root,
            name: b"directory-with-a-long-component",
            kind: EntryKind::Directory,
            perm: 0o755,
            uid: 1000,
            gid: 1000,
            now: 44,
            ts: root.created.unwrap_or(root.modified),
            open: false,
            exclusive: true,
        };
        assert_eq!(c.try_create(request()), None);
        assert!(c.put_dir(1, 2, &[], 1) > 0);
        let virtual_dir = c.try_create(request()).unwrap().unwrap();
        let merged = c.get_dir(1, 2, 0).unwrap();
        assert_eq!(merged[0].inode, virtual_dir.inode);
        assert_eq!(c.oldest_created_ns(None), Some(44));
        let step = c.begin_next(1, 45, 99, true).unwrap();
        assert_eq!(step.name.as_bytes(), request().name);
        assert_eq!(c.begin_target(1, step.vino), MaterializeTarget::BusyWait);
        let real = dir_meta(42, 0o755);
        c.commit(1, step.vino, real, 9).unwrap();
        assert_eq!(c.pending_count(), 0);
        assert_eq!(c.resolve_live_inode(1, step.vino), 42);
        assert_eq!(c.get_inode(1, 42, 0).unwrap().file_cache_gen, 9);
        assert_eq!(c.get_dir(1, 2, 0).unwrap()[0].inode, 42);
        assert!(c.get_dir(1, 42, 0).unwrap().is_empty());
        assert_eq!(
            c.try_create(request()),
            Some(Err(VfsPendingError::AlreadyExists))
        );
        assert_eq!(merged[0].inode, virtual_dir.inode);
    }

    #[test]
    fn snapshot_pages_pin_names_across_cache_teardown() {
        let c = SharedCache::kernel(32 << 20);
        let entries: Vec<_> = (0..70)
            .map(|inode| CachedDirEntry {
                inode,
                kind: EntryKind::Regular,
                name: CompactName::from_bytes(format!("file-{inode}").as_bytes()),
            })
            .collect();
        assert!(c.put_dir(1, 2, &entries, 1) > 0);
        let snapshot = c.directory(1, 2, 0).unwrap();
        drop(c);
        assert_eq!(snapshot.entries(), entries);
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

        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"a",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Directory
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            10,
            b"b",
            DcacheValue::Positive {
                inode: 20,
                kind: EntryKind::Directory
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            20,
            b"c",
            DcacheValue::Positive {
                inode: 30,
                kind: EntryKind::Regular
            },
            ns
        ));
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
        assert_eq!(
            cache.get_dentry(1, 2, b"race.txt", true, 1000, 1000),
            DcacheLookup::Miss
        );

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
            DcacheValue::Positive {
                inode: 50,
                kind: EntryKind::Regular
            },
            fresh_ns,
        ));
        assert!(cache.put_inode_if_gen(1, file_meta(50, 0o644, 42, 1), 0, fresh_ns, fresh_ep));
        assert_eq!(
            cache.get_dentry(1, 2, b"race.txt", true, 1000, 1000),
            DcacheLookup::HitPositive {
                inode: 50,
                kind: EntryKind::Regular
            }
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

        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"dir_a",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Directory
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"dir_b",
            DcacheValue::Positive {
                inode: 11,
                kind: EntryKind::Directory
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            10,
            b"f1",
            DcacheValue::Positive {
                inode: 100,
                kind: EntryKind::Regular
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            11,
            b"keep",
            DcacheValue::Positive {
                inode: 101,
                kind: EntryKind::Regular
            },
            ns
        ));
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
        assert_eq!(
            cache.get_dentry(1, 10, b"f1", true, 1000, 1000),
            DcacheLookup::Miss
        );
        assert_eq!(
            cache.get_dentry(1, 10, b"f2", true, 1000, 1000),
            DcacheLookup::Miss
        );
        assert!(cache.get_dir(1, 10).is_none());
        assert!(cache.get_inode(1, 100).is_none());
        assert_eq!(
            cache.resolve_path(1, 2, "/dir_a", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );

        // Unrelated /dir_b dentry, icache, AND dircache remain 100% hot!
        assert!(cache.get_dir(1, 11).is_some());
        match cache.resolve_path(1, 2, "/dir_b/keep", true, true, 1000, 1000) {
            ResolveOutcome::Hit(hit) => assert_eq!(hit.meta.inode, 101),
            other => panic!("unrelated /dir_b/keep should remain warm, got {:?}", other),
        }

        // Unlink /dir_b/keep invalidates only /dir_b/keep, inode 101, and dir_b listing.
        cache.on_remove(1, 11, b"keep");
        assert_eq!(
            cache.get_dentry(1, 11, b"keep", true, 1000, 1000),
            DcacheLookup::Miss
        );
        assert!(cache.get_inode(1, 101).is_none());
        assert!(cache.get_dir(1, 11).is_none());
        // Root / and /dir_b dentry are still warm.
        assert_eq!(
            cache.get_dentry(1, 2, b"dir_b", true, 1000, 1000),
            DcacheLookup::HitPositive {
                inode: 11,
                kind: EntryKind::Directory
            }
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
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"link_a",
            DcacheValue::Positive {
                inode: 77,
                kind: EntryKind::Regular
            },
            ns
        ));
        assert!(cache.put_dentry_if_gen(
            1,
            2,
            b"link_b",
            DcacheValue::Positive {
                inode: 77,
                kind: EntryKind::Regular
            },
            ns
        ));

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
        assert_eq!(
            cache.resolve_path(1, 2, "/link_a", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );
        assert_eq!(
            cache.resolve_path(1, 2, "/link_b", true, true, 1000, 1000),
            ResolveOutcome::Miss
        );
    }

    #[test]
    fn v5_directory_listing_cache_zero_copy_snapshot_and_parent_invalidation() {
        let mut cache = VfsCache::default();
        let ns = cache.namespace_gen();

        let entries: Arc<[CachedDirEntry]> = Arc::from([
            CachedDirEntry {
                inode: 2,
                kind: EntryKind::Directory,
                name: CompactName::from_bytes(b"."),
            },
            CachedDirEntry {
                inode: 2,
                kind: EntryKind::Directory,
                name: CompactName::from_bytes(b".."),
            },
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
        assert_eq!(
            snap1[2].name.as_bytes(),
            b"very_long_filename_exceeding_inline_cap_23.txt"
        );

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
        assert!(dshard.put_if_gen(
            1,
            2,
            b"a",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        assert!(dshard.put_if_gen(
            1,
            2,
            b"b",
            DcacheValue::Positive {
                inode: 11,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        // Touch "a" so "b" becomes LRU.
        assert_eq!(
            dshard.get(1, 2, b"a", true, 1000, 1000, 1),
            DcacheLookup::HitPositive {
                inode: 10,
                kind: EntryKind::Regular
            }
        );
        // Inserting "c" must deterministically evict "b", keeping "a" and "c".
        assert!(dshard.put_if_gen(
            1,
            2,
            b"c",
            DcacheValue::Positive {
                inode: 12,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        assert_eq!(dshard.len(), 2);
        assert_eq!(
            dshard.get(1, 2, b"b", true, 1000, 1000, 1),
            DcacheLookup::Miss
        );
        assert_eq!(
            dshard.get(1, 2, b"a", true, 1000, 1000, 1),
            DcacheLookup::HitPositive {
                inode: 10,
                kind: EntryKind::Regular
            }
        );
        assert_eq!(
            dshard.get(1, 2, b"c", true, 1000, 1000, 1),
            DcacheLookup::HitPositive {
                inode: 12,
                kind: EntryKind::Regular
            }
        );

        let mut ishard = IcacheShard::with_capacity(2);
        assert!(ishard.put_if_gen(
            VfsInodeKey::new(1, 1),
            file_meta(1, 0o644, 1, 1),
            0,
            1,
            1,
            1,
            1
        ));
        assert!(ishard.put_if_gen(
            VfsInodeKey::new(1, 2),
            file_meta(2, 0o644, 2, 1),
            0,
            1,
            1,
            1,
            1
        ));
        assert!(ishard.get(VfsInodeKey::new(1, 1), 1).is_some());
        assert!(ishard.put_if_gen(
            VfsInodeKey::new(1, 3),
            file_meta(3, 0o644, 3, 1),
            0,
            1,
            1,
            1,
            1
        ));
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
            DcacheValue::Positive {
                inode: 49,
                kind: EntryKind::Symlink
            },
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
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Directory
            },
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
            |m, p, n, fol, u, g, _| cache.get_dentry(m, p, n, fol, u, g),
            |k| cache.get_inode(k.mount, k.inode),
        );
        assert!(matches!(trav, ResolveOutcome::Hit(h) if h.meta.inode == 10 && !h.stat_valid));

        // In-place writeback update refreshes file size + file_cache_gen without bumping icache_epoch.
        let ep_before = cache.icache_epoch();
        let fkey = VfsInodeKey::new(1, 20);
        assert!(cache.put_inode_if_gen(1, file, 1, ns2, ep_before));
        assert!(cache.cache.writeback(fkey.mount, fkey.inode, Some(512), 2));
        assert_eq!(cache.icache_epoch(), ep_before);
        let hit = cache.get_inode(1, 20).unwrap();
        assert_eq!(hit.meta.size, 512);
        assert_eq!(hit.file_cache_gen, 2);
    }

    #[test]
    fn pending_namespace_lifecycle_dac_unlinked_open_and_topological_materialization() {
        let mut ns = PendingNamespace::new();
        let ts = CachedTimestamp {
            seconds: 1000,
            nanoseconds: 0,
        };
        let real_root = make_meta(2, 0x4000 | 0o755, 1000, 1000, 4096, 2);
        let ro_root = make_meta(3, 0x4000 | 0o555, 1000, 1000, 4096, 2);
        let sgid_sticky_root = make_meta(4, 0x4000 | 0o3777, 0, 2000, 4096, 2);

        // DAC: non-writable parent denies create.
        assert_eq!(
            ns.create_virtual(
                1,
                3,
                ro_root,
                b"nope",
                EntryKind::Regular,
                0o644,
                1000,
                1000,
                10,
                ts,
                false
            ),
            Err(VfsPendingError::Denied)
        );

        // SGID + sticky bit inheritance and removal restriction.
        let sticky_child = ns
            .create_virtual(
                1,
                4,
                sgid_sticky_root,
                b"owned_by_1000",
                EntryKind::Regular,
                0o644,
                1000,
                1000,
                20,
                ts,
                false,
            )
            .unwrap();
        assert_eq!(sticky_child.gid, 2000);
        assert_eq!(
            ns.remove_virtual(
                1,
                4,
                sgid_sticky_root,
                b"owned_by_1000",
                false,
                1001,
                1001,
                ts
            ),
            Err(VfsPendingError::Denied)
        );
        let rem = ns
            .remove_virtual(
                1,
                4,
                sgid_sticky_root,
                b"owned_by_1000",
                false,
                1000,
                1000,
                ts,
            )
            .unwrap();
        assert!(rem.discard_cache_now);
        assert!(ns.is_empty());

        // Create nested virtual dir d0 -> virtual file f0 + ephemeral open file f_open.
        let d0 = ns
            .create_virtual(
                1,
                2,
                real_root,
                b"d0",
                EntryKind::Directory,
                0o755,
                1000,
                1000,
                100,
                ts,
                false,
            )
            .unwrap();
        assert!(is_virtual_inode(d0.inode));
        assert_eq!(
            ns.create_virtual(
                1,
                2,
                real_root,
                b"d0",
                EntryKind::Directory,
                0o755,
                1000,
                1000,
                101,
                ts,
                false
            ),
            Err(VfsPendingError::AlreadyExists)
        );
        let f0 = ns
            .create_virtual(
                1,
                d0.inode,
                d0,
                b"f0",
                EntryKind::Regular,
                0o644,
                1000,
                1000,
                200,
                ts,
                false,
            )
            .unwrap();
        let f_open = ns
            .create_virtual(
                1,
                d0.inode,
                d0,
                b"f_open",
                EntryKind::Regular,
                0o644,
                1000,
                1000,
                210,
                ts,
                true,
            )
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
        let MaterializeTarget::Step(step_d0) = ns.begin_materialize_step_for_target(1, f0.inode)
        else {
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
        let MaterializeTarget::Step(step_f0) = ns.begin_materialize_step_for_target(1, f0.inode)
        else {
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
        assert!(shard.put_if_gen(
            1,
            2,
            b"a",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        assert!(shard.put_if_gen(
            1,
            2,
            b"b",
            DcacheValue::Positive {
                inode: 11,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        let clock_after_inserts = shard.0.writes;
        let sequence = || {
            shard
                .0
                .cache
                .as_ref()
                .unwrap()
                .sequence(dcache_shard_index(1, 2, b"a"))
        };
        let before = sequence();
        for _ in 0..32 {
            assert!(matches!(
                shard.get(1, 2, b"a", true, 0, 0, 1),
                DcacheLookup::HitPositive { inode: 10, .. }
            ));
        }
        // Read hits must never mutate the shared shard clock counter.
        assert_eq!(shard.0.writes, clock_after_inserts);
        assert_eq!(sequence(), before);
        // Yet "a" was touched since the last insert, so inserting "c" must still evict "b".
        assert!(shard.put_if_gen(
            1,
            2,
            b"c",
            DcacheValue::Positive {
                inode: 12,
                kind: EntryKind::Regular
            },
            1,
            1
        ));
        assert!(matches!(
            shard.get(1, 2, b"a", true, 0, 0, 1),
            DcacheLookup::HitPositive { inode: 10, .. }
        ));
        assert_eq!(shard.get(1, 2, b"b", true, 0, 0, 1), DcacheLookup::Miss);
        assert!(matches!(
            shard.get(1, 2, b"c", true, 0, 0, 1),
            DcacheLookup::HitPositive { inode: 12, .. }
        ));
    }

    #[test]
    fn resolve_path_with_dir_hook_records_ancestors_and_resumes_from_verified_dir() {
        let mut dc = DcacheShard::with_capacity(16);
        let mut ic = IcacheShard::with_capacity(16);
        ic.put_if_gen(VfsInodeKey::new(1, 2), dir_meta(2, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(VfsInodeKey::new(1, 10), dir_meta(10, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(VfsInodeKey::new(1, 20), dir_meta(20, 0o755), 0, 1, 1, 1, 1);
        ic.put_if_gen(
            VfsInodeKey::new(1, 30),
            file_meta(30, 0o644, 64, 1),
            0,
            1,
            1,
            1,
            1,
        );
        dc.put_if_gen(
            1,
            2,
            b"native",
            DcacheValue::Positive {
                inode: 10,
                kind: EntryKind::Directory,
            },
            1,
            1,
        );
        dc.put_if_gen(
            1,
            10,
            b"work",
            DcacheValue::Positive {
                inode: 20,
                kind: EntryKind::Directory,
            },
            1,
            1,
        );
        dc.put_if_gen(
            1,
            20,
            b"main.rs",
            DcacheValue::Positive {
                inode: 30,
                kind: EntryKind::Regular,
            },
            1,
            1,
        );

        let full = "/native/work/main.rs";
        let mut seen = alloc::vec::Vec::new();
        let out = resolve_path_with_dir_hook(
            1,
            2,
            full,
            true,
            true,
            1000,
            1000,
            1,
            true,
            false,
            |m, p, n, f, u, g, ns_gen| dc.get(m, p, n, f, u, g, ns_gen),
            |k| ic.get(k, 1),
            |plen, ino, is_last| seen.push((&full[..plen], ino, is_last)),
        );
        assert!(matches!(out, ResolveOutcome::Hit(h) if h.meta.inode == 30));
        assert_eq!(
            seen,
            alloc::vec![("/native", 10, false), ("/native/work", 20, true)]
        );

        // Resuming from verified ancestor "/native" (inode 10) must skip icache[10].
        let mut ic_calls = alloc::vec::Vec::new();
        let mut seen2 = alloc::vec::Vec::new();
        let sub = &full["/native".len() + 1..];
        let out2 = resolve_path_with_dir_hook(
            1,
            10,
            sub,
            false,
            true,
            1000,
            1000,
            1,
            true,
            true,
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
                CachedTimestamp {
                    seconds: 100,
                    nanoseconds: 0,
                },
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
