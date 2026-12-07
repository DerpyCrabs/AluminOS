//! In-memory POSIX tmpfs mounted at `/tmp`, `/var/tmp`, `/usr/tmp`, and `/native/linux/tmp`.
//!
//! Keeps compiler scratch files (`.s`, `.o`, `.bc`, `.d`, `.rcgu.o`, `--target-dir=/tmp/...`)
//! completely in RAM without touching ext4, `PENDING_NS`, `NAMESPACE_GEN`, or NVMe writeback.
//! Per-directory `RwLock` locking allows concurrent operations across subdirectories and
//! parallel lock-free readers within the same directory.

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use aluminos_linux::abi::{
    DT_DIR, DT_LNK, DT_REG, EBUSY, EEXIST, EINVAL, EISDIR, ELOOP, ENOENT, ENOTDIR, ENOTEMPTY,
    EXDEV, LinuxStat, O_CREAT, O_DIRECTORY, O_EXCL, O_NOFOLLOW, O_RDONLY, O_RDWR, O_TRUNC,
    O_WRONLY, S_IFDIR, S_IFLNK, S_IFREG,
};

const TMPFS_DEV: u64 = 0x20;
const TMPFS_ROOT_INO: u64 = 0x7000_0001;
const MAX_SYMLINK_DEPTH: usize = 32;
const TMPFS_SMALL_BYTES: usize = 4 * 1024;
const TMPFS_CHUNK_BYTES: usize = 64 * 1024;

enum TmpfsBlock {
    Folio(crate::folio_pool::FolioBuf),
    Heap(Vec<u8>),
}

impl TmpfsBlock {
    fn alloc_4k(zero: bool) -> Self {
        let fb = if zero {
            crate::folio_pool::alloc_4k()
        } else {
            crate::folio_pool::alloc_for_dma(crate::folio_pool::FolioClass::Small4K)
        };
        match fb {
            Some(f) => Self::Folio(f),
            None => Self::Heap(alloc::vec![0u8; TMPFS_SMALL_BYTES]),
        }
    }

    fn alloc_64k(zero: bool) -> Self {
        let fb = if zero {
            crate::folio_pool::alloc_64k()
        } else {
            crate::folio_pool::alloc_for_dma(crate::folio_pool::FolioClass::Large64K)
        };
        match fb {
            Some(f) => Self::Folio(f),
            None => Self::Heap(alloc::vec![0u8; TMPFS_CHUNK_BYTES]),
        }
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Folio(f) => f.full_slice(),
            Self::Heap(v) => v.as_slice(),
        }
    }

    #[inline]
    fn as_mut_slice(&mut self) -> &mut [u8] {
        match self {
            Self::Folio(f) => f.full_slice_mut(),
            Self::Heap(v) => v.as_mut_slice(),
        }
    }
}

enum TmpfsStorage {
    Empty,
    /// Single 4 KiB page-backed folio for small scratch files (`<= 4 KiB`):
    /// allocates and recycles from per-CPU `folio_pool` magazines with zero `HEAP` lock.
    Small4K(TmpfsBlock),
    /// Sparse array of 64 KiB page-backed folios for files `> 4 KiB`: scales to
    /// multi-hundred-MiB linked binaries and `--target-dir=/tmp/...` with zero kernel-heap OOM.
    Chunks(Vec<Option<TmpfsBlock>>),
}

pub(crate) struct TmpfsData {
    len: usize,
    storage: TmpfsStorage,
}

impl TmpfsData {
    fn new() -> Self {
        Self {
            len: 0,
            storage: TmpfsStorage::Empty,
        }
    }

    fn upgrade_to_chunks(&mut self, min_chunks: usize) {
        match core::mem::replace(&mut self.storage, TmpfsStorage::Empty) {
            TmpfsStorage::Empty => {
                let mut chunks = Vec::with_capacity(min_chunks);
                chunks.resize_with(min_chunks, || None);
                self.storage = TmpfsStorage::Chunks(chunks);
            }
            TmpfsStorage::Small4K(small) => {
                let mut chunks = Vec::with_capacity(min_chunks.max(1));
                chunks.resize_with(min_chunks.max(1), || None);
                if self.len > 0 {
                    let mut big = TmpfsBlock::alloc_64k(true);
                    let n = self.len.min(TMPFS_SMALL_BYTES);
                    big.as_mut_slice()[..n].copy_from_slice(&small.as_slice()[..n]);
                    chunks[0] = Some(big);
                }
                self.storage = TmpfsStorage::Chunks(chunks);
            }
            TmpfsStorage::Chunks(mut chunks) => {
                if chunks.len() < min_chunks {
                    chunks.resize_with(min_chunks, || None);
                }
                self.storage = TmpfsStorage::Chunks(chunks);
            }
        }
    }

    fn read_at(&self, off: usize, dst: &mut [u8]) -> usize {
        if off >= self.len || dst.is_empty() {
            return 0;
        }
        let total = (self.len - off).min(dst.len());
        match &self.storage {
            TmpfsStorage::Empty => {
                dst[..total].fill(0);
            }
            TmpfsStorage::Small4K(block) => {
                let s = block.as_slice();
                let copy = total.min(s.len().saturating_sub(off));
                dst[..copy].copy_from_slice(&s[off..off + copy]);
                if copy < total {
                    dst[copy..total].fill(0);
                }
            }
            TmpfsStorage::Chunks(chunks) => {
                let mut done = 0usize;
                while done < total {
                    let pos = off + done;
                    let idx = pos / TMPFS_CHUNK_BYTES;
                    let in_chunk = pos % TMPFS_CHUNK_BYTES;
                    let take = (total - done).min(TMPFS_CHUNK_BYTES - in_chunk);
                    match chunks.get(idx).and_then(|c| c.as_ref()) {
                        Some(block) => {
                            dst[done..done + take]
                                .copy_from_slice(&block.as_slice()[in_chunk..in_chunk + take]);
                        }
                        None => {
                            dst[done..done + take].fill(0);
                        }
                    }
                    done += take;
                }
            }
        }
        total
    }

    fn write_at(&mut self, off: usize, src: &[u8]) -> usize {
        let end = off.saturating_add(src.len());
        if src.is_empty() {
            return end;
        }
        if end <= TMPFS_SMALL_BYTES && !matches!(self.storage, TmpfsStorage::Chunks(_)) {
            let block = match &mut self.storage {
                TmpfsStorage::Small4K(b) => b,
                TmpfsStorage::Empty => {
                    let full_overwrite = off == 0 && src.len() >= TMPFS_SMALL_BYTES;
                    self.storage = TmpfsStorage::Small4K(TmpfsBlock::alloc_4k(!full_overwrite));
                    match &mut self.storage {
                        TmpfsStorage::Small4K(b) => b,
                        _ => unreachable!(),
                    }
                }
                TmpfsStorage::Chunks(_) => unreachable!(),
            };
            let dst = block.as_mut_slice();
            if off > self.len {
                dst[self.len..off].fill(0);
            }
            dst[off..end].copy_from_slice(src);
            if end > self.len {
                self.len = end;
            }
            return end;
        }

        let need_chunks = end.div_ceil(TMPFS_CHUNK_BYTES);
        self.upgrade_to_chunks(need_chunks);
        let TmpfsStorage::Chunks(ref mut chunks) = self.storage else {
            unreachable!();
        };
        let mut done = 0usize;
        while done < src.len() {
            let pos = off + done;
            let idx = pos / TMPFS_CHUNK_BYTES;
            let in_chunk = pos % TMPFS_CHUNK_BYTES;
            let take = (src.len() - done).min(TMPFS_CHUNK_BYTES - in_chunk);
            let slot = &mut chunks[idx];
            if slot.is_none() {
                let full_overwrite = in_chunk == 0 && take == TMPFS_CHUNK_BYTES;
                *slot = Some(TmpfsBlock::alloc_64k(!full_overwrite));
            }
            let block = slot.as_mut().unwrap();
            block.as_mut_slice()[in_chunk..in_chunk + take]
                .copy_from_slice(&src[done..done + take]);
            done += take;
        }
        if end > self.len {
            self.len = end;
        }
        end
    }

    fn truncate(&mut self, target: usize) {
        if target == 0 {
            self.len = 0;
            self.storage = TmpfsStorage::Empty;
            return;
        }
        if target < self.len {
            match &mut self.storage {
                TmpfsStorage::Empty => {}
                TmpfsStorage::Small4K(block) => {
                    let clear_end = self.len.min(TMPFS_SMALL_BYTES);
                    if target < clear_end {
                        block.as_mut_slice()[target..clear_end].fill(0);
                    }
                }
                TmpfsStorage::Chunks(chunks) => {
                    let keep_chunks = target.div_ceil(TMPFS_CHUNK_BYTES);
                    chunks.truncate(keep_chunks);
                    let tail = target % TMPFS_CHUNK_BYTES;
                    if tail != 0 {
                        if let Some(Some(last)) = chunks.last_mut() {
                            last.as_mut_slice()[tail..TMPFS_CHUNK_BYTES].fill(0);
                        }
                    }
                }
            }
            self.len = target;
        } else if target > self.len {
            // Sparse extension: keep Small4K if still <= 4 KiB (zeroing tail),
            // otherwise upgrade to sparse Chunks with zero physical allocation for holes.
            if target <= TMPFS_SMALL_BYTES {
                if let TmpfsStorage::Small4K(ref mut block) = self.storage {
                    block.as_mut_slice()[self.len..target].fill(0);
                }
            } else if matches!(self.storage, TmpfsStorage::Small4K(_)) {
                self.upgrade_to_chunks(1);
            }
            self.len = target;
        }
    }
}

const DIR_SHARDS: usize = 16;

#[repr(align(64))]
struct DirShard(spin::RwLock<BTreeMap<String, Arc<TmpfsNode>>>);

impl DirShard {
    fn new() -> Self {
        Self(spin::RwLock::new(BTreeMap::new()))
    }
}

#[inline]
fn dir_shard_idx(name: &str) -> usize {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in name.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    ((h ^ (h >> 32)) as usize) & (DIR_SHARDS - 1)
}

pub(crate) struct TmpfsDir {
    pub ino: u64,
    pub mode: AtomicU32,
    pub mtime_ns: AtomicU64,
    dir_subdirs: AtomicU32,
    shards: [DirShard; DIR_SHARDS],
}

impl TmpfsDir {
    fn new(ino: u64, mode: u32, mtime_ns: u64) -> Self {
        Self {
            ino,
            mode: AtomicU32::new(mode),
            mtime_ns: AtomicU64::new(mtime_ns),
            dir_subdirs: AtomicU32::new(0),
            shards: core::array::from_fn(|_| DirShard::new()),
        }
    }

    #[inline]
    fn shard_read(&self, name: &str) -> spin::RwLockReadGuard<'_, BTreeMap<String, Arc<TmpfsNode>>> {
        self.shards[dir_shard_idx(name)].0.read()
    }

    #[inline]
    fn shard_write(&self, name: &str) -> spin::RwLockWriteGuard<'_, BTreeMap<String, Arc<TmpfsNode>>> {
        self.shards[dir_shard_idx(name)].0.write()
    }

    fn is_empty(&self) -> bool {
        self.shards.iter().all(|s| s.0.read().is_empty())
    }
}

pub(crate) struct TmpfsFile {
    pub ino: u64,
    pub mode: AtomicU32,
    pub nlink: AtomicU32,
    pub mtime_ns: AtomicU64,
    pub size: AtomicU64,
    pub content_gen: AtomicU64,
    pub data: spin::RwLock<TmpfsData>,
}

impl TmpfsFile {
    #[inline]
    pub(crate) fn len(&self) -> u64 {
        self.size.load(Ordering::Acquire)
    }
}

pub(crate) struct TmpfsSymlink {
    pub ino: u64,
    pub mtime_ns: AtomicU64,
    pub target: String,
}

pub(crate) enum TmpfsNode {
    Dir(Arc<TmpfsDir>),
    File(Arc<TmpfsFile>),
    Symlink(Arc<TmpfsSymlink>),
}

impl TmpfsNode {
    pub fn ino(&self) -> u64 {
        match self {
            Self::Dir(d) => d.ino,
            Self::File(f) => f.ino,
            Self::Symlink(s) => s.ino,
        }
    }

    pub fn is_dir(&self) -> bool {
        matches!(self, Self::Dir(_))
    }

    pub fn dtype(&self) -> u8 {
        match self {
            Self::Dir(_) => DT_DIR,
            Self::File(_) => DT_REG,
            Self::Symlink(_) => DT_LNK,
        }
    }

    pub fn stat(&self) -> LinuxStat {
        match self {
            Self::Dir(d) => {
                let mtime = d.mtime_ns.load(Ordering::Relaxed);
                let sec = (mtime / 1_000_000_000) as i64;
                let nsec = (mtime % 1_000_000_000) as i64;
                let nlink = 2u64.saturating_add(u64::from(d.dir_subdirs.load(Ordering::Relaxed)));
                LinuxStat {
                    st_dev: TMPFS_DEV,
                    st_ino: d.ino,
                    st_nlink: nlink,
                    st_mode: S_IFDIR | (d.mode.load(Ordering::Relaxed) & 0o7777),
                    st_uid: 1000,
                    st_gid: 1000,
                    st_size: 4096,
                    st_blksize: 4096,
                    st_blocks: 8,
                    st_atime: sec,
                    st_atime_nsec: nsec,
                    st_mtime: sec,
                    st_mtime_nsec: nsec,
                    st_ctime: sec,
                    st_ctime_nsec: nsec,
                    ..Default::default()
                }
            }
            Self::File(f) => {
                let mtime = f.mtime_ns.load(Ordering::Relaxed);
                let sec = (mtime / 1_000_000_000) as i64;
                let nsec = (mtime % 1_000_000_000) as i64;
                let len = f.len() as i64;
                LinuxStat {
                    st_dev: TMPFS_DEV,
                    st_ino: f.ino,
                    st_nlink: u64::from(f.nlink.load(Ordering::Relaxed)),
                    st_mode: S_IFREG | (f.mode.load(Ordering::Relaxed) & 0o7777),
                    st_uid: 1000,
                    st_gid: 1000,
                    st_size: len,
                    st_blksize: 4096,
                    st_blocks: (len + 511) / 512,
                    st_atime: sec,
                    st_atime_nsec: nsec,
                    st_mtime: sec,
                    st_mtime_nsec: nsec,
                    st_ctime: sec,
                    st_ctime_nsec: nsec,
                    ..Default::default()
                }
            }
            Self::Symlink(s) => {
                let mtime = s.mtime_ns.load(Ordering::Relaxed);
                let sec = (mtime / 1_000_000_000) as i64;
                let nsec = (mtime % 1_000_000_000) as i64;
                let len = s.target.len() as i64;
                LinuxStat {
                    st_dev: TMPFS_DEV,
                    st_ino: s.ino,
                    st_nlink: 1,
                    st_mode: S_IFLNK | 0o777,
                    st_uid: 1000,
                    st_gid: 1000,
                    st_size: len,
                    st_blksize: 4096,
                    st_blocks: 0,
                    st_atime: sec,
                    st_atime_nsec: nsec,
                    st_mtime: sec,
                    st_mtime_nsec: nsec,
                    st_ctime: sec,
                    st_ctime_nsec: nsec,
                    ..Default::default()
                }
            }
        }
    }
}

pub(crate) struct Tmpfs {
    root: Arc<TmpfsDir>,
    next_ino: AtomicU64,
    total_bytes: AtomicU64,
}

static TMPFS: spin::Once<Tmpfs> = spin::Once::new();

pub(crate) fn global() -> &'static Tmpfs {
    TMPFS.call_once(Tmpfs::new)
}

/// If `norm` (an already-normalized absolute POSIX path) falls inside `/tmp`, `/var/tmp`,
/// `/usr/tmp`, or `/native/linux/tmp`, returns the relative path inside tmpfs (`""` for root).
pub(crate) fn strip_tmpfs_prefix(norm: &str) -> Option<&str> {
    for prefix in ["/native/linux/tmp", "/var/tmp", "/usr/tmp", "/tmp"] {
        if norm == prefix {
            return Some("");
        }
        if let Some(rest) = norm.strip_prefix(prefix) {
            if let Some(rel) = rest.strip_prefix('/') {
                return Some(rel.trim_end_matches('/'));
            }
        }
    }
    None
}

fn split_parent_and_leaf(rel: &str) -> Option<(&str, &str)> {
    let trimmed = rel.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.rsplit_once('/') {
        Some((p, leaf)) => Some((p, leaf)),
        None => Some(("", trimmed)),
    }
}

fn resolve_symlink_target(parent_rel: &str, target: &str) -> Result<String, i64> {
    if target.starts_with('/') {
        let Some(rel) = strip_tmpfs_prefix(target) else {
            return Err(EXDEV);
        };
        return Ok(rel.to_string());
    }
    let mut parts: Vec<&str> = parent_rel.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(EXDEV);
                }
            }
            other => parts.push(other),
        }
    }
    Ok(parts.join("/"))
}

impl Tmpfs {
    fn new() -> Self {
        Self {
            root: Arc::new(TmpfsDir::new(TMPFS_ROOT_INO, 0o1777, 0)),
            next_ino: AtomicU64::new(TMPFS_ROOT_INO + 1),
            total_bytes: AtomicU64::new(0),
        }
    }

    fn alloc_ino(&self) -> u64 {
        self.next_ino.fetch_add(1, Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub(crate) fn total_bytes(&self) -> u64 {
        self.total_bytes.load(Ordering::Relaxed)
    }

    fn walk_dir(&self, rel: &str, depth: usize) -> Result<Arc<TmpfsDir>, i64> {
        if depth > MAX_SYMLINK_DEPTH {
            return Err(ELOOP);
        }
        let trimmed = rel.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(self.root.clone());
        }
        let mut cur = self.root.clone();
        let bytes = trimmed.as_bytes();
        let mut pos = 0usize;
        let mut walked_override: Option<String> = None;
        while pos < bytes.len() {
            while pos < bytes.len() && bytes[pos] == b'/' {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let seg_start = pos;
            while pos < bytes.len() && bytes[pos] != b'/' {
                pos += 1;
            }
            let seg = &trimmed[seg_start..pos];
            let child = {
                let g = cur.shard_read(seg);
                g.get(seg).cloned()
            };
            let Some(node) = child else {
                return Err(ENOENT);
            };
            match node.as_ref() {
                TmpfsNode::Dir(d) => {
                    if let Some(ref mut w) = walked_override {
                        if !w.is_empty() {
                            w.push('/');
                        }
                        w.push_str(seg);
                    }
                    cur = d.clone();
                }
                TmpfsNode::Symlink(s) => {
                    let parent_prefix = match walked_override {
                        Some(ref w) => w.as_str(),
                        None => trimmed[..seg_start].trim_end_matches('/'),
                    };
                    let next_rel = resolve_symlink_target(parent_prefix, &s.target)?;
                    cur = self.walk_dir(&next_rel, depth + 1)?;
                    walked_override = Some(next_rel);
                }
                TmpfsNode::File(_) => return Err(ENOTDIR),
            }
        }
        Ok(cur)
    }

    pub(crate) fn lookup(&self, rel: &str, follow_leaf: bool) -> Result<Arc<TmpfsNode>, i64> {
        self.lookup_depth(rel, follow_leaf, 0)
    }

    fn lookup_depth(&self, rel: &str, follow_leaf: bool, depth: usize) -> Result<Arc<TmpfsNode>, i64> {
        if depth > MAX_SYMLINK_DEPTH {
            return Err(ELOOP);
        }
        let trimmed = rel.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(Arc::new(TmpfsNode::Dir(self.root.clone())));
        }
        let (parent_rel, leaf) = split_parent_and_leaf(trimmed).ok_or(ENOENT)?;
        let parent = self.walk_dir(parent_rel, depth)?;
        let node = {
            let g = parent.shard_read(leaf);
            g.get(leaf).cloned().ok_or(ENOENT)?
        };
        if follow_leaf {
            if let TmpfsNode::Symlink(s) = node.as_ref() {
                let next_rel = resolve_symlink_target(parent_rel, &s.target)?;
                return self.lookup_depth(&next_rel, true, depth + 1);
            }
        }
        Ok(node)
    }

    pub(crate) fn stat(&self, rel: &str, follow_leaf: bool) -> Result<LinuxStat, i64> {
        Ok(self.lookup(rel, follow_leaf)?.stat())
    }

    pub(crate) fn readlink(&self, rel: &str) -> Result<String, i64> {
        let node = self.lookup(rel, false)?;
        match node.as_ref() {
            TmpfsNode::Symlink(s) => Ok(s.target.clone()),
            _ => Err(EINVAL),
        }
    }

    pub(crate) fn open(&self, rel: &str, flags: u32, mode: u32, now_ns: u64) -> Result<Arc<TmpfsNode>, i64> {
        let trimmed = rel.trim_matches('/');
        let acc = flags & 3;
        let want_write = acc == O_WRONLY || acc == O_RDWR;
        let create = (flags & O_CREAT) != 0;
        let excl = (flags & O_EXCL) != 0;
        let trunc = (flags & O_TRUNC) != 0;
        let dir_only = (flags & O_DIRECTORY) != 0;
        let nofollow = (flags & O_NOFOLLOW) != 0;

        if trimmed.is_empty() {
            if want_write || (create && excl) {
                return Err(if create && excl { EEXIST } else { EISDIR });
            }
            return Ok(Arc::new(TmpfsNode::Dir(self.root.clone())));
        }

        let (parent_rel, leaf) = split_parent_and_leaf(trimmed).ok_or(ENOENT)?;
        let parent = self.walk_dir(parent_rel, 0)?;

        // Fast path for non-creating opens: only take directory shard read lock.
        if !create {
            let node = {
                let g = parent.shard_read(leaf);
                g.get(leaf).cloned().ok_or(ENOENT)?
            };
            let resolved = if let TmpfsNode::Symlink(s) = node.as_ref() {
                if nofollow {
                    return Err(ELOOP);
                }
                let next_rel = resolve_symlink_target(parent_rel, &s.target)?;
                self.lookup_depth(&next_rel, true, 1)?
            } else {
                node
            };
            return self.finish_open(resolved, want_write, trunc, dir_only, now_ns);
        }

        let mut entries = parent.shard_write(leaf);
        if let Some(existing) = entries.get(leaf).cloned() {
            if excl {
                return Err(EEXIST);
            }
            drop(entries);
            let resolved = if let TmpfsNode::Symlink(s) = existing.as_ref() {
                if nofollow {
                    return Err(ELOOP);
                }
                let next_rel = resolve_symlink_target(parent_rel, &s.target)?;
                return self.open(&next_rel, flags & !O_EXCL, mode, now_ns);
            } else {
                existing
            };
            return self.finish_open(resolved, want_write, trunc, dir_only, now_ns);
        }

        if dir_only {
            return Err(ENOTDIR);
        }
        let file = Arc::new(TmpfsFile {
            ino: self.alloc_ino(),
            mode: AtomicU32::new(mode & 0o7777),
            nlink: AtomicU32::new(1),
            mtime_ns: AtomicU64::new(now_ns),
            size: AtomicU64::new(0),
            content_gen: AtomicU64::new(1),
            data: spin::RwLock::new(TmpfsData::new()),
        });
        let node = Arc::new(TmpfsNode::File(file));
        entries.insert(leaf.to_string(), node.clone());
        parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        Ok(node)
    }

    fn finish_open(
        &self,
        node: Arc<TmpfsNode>,
        want_write: bool,
        trunc: bool,
        dir_only: bool,
        now_ns: u64,
    ) -> Result<Arc<TmpfsNode>, i64> {
        match node.as_ref() {
            TmpfsNode::Dir(_) => {
                if want_write || trunc {
                    return Err(EISDIR);
                }
                Ok(node)
            }
            TmpfsNode::File(f) => {
                if dir_only {
                    return Err(ENOTDIR);
                }
                if trunc && want_write {
                    self.truncate_file(f, 0, now_ns);
                }
                Ok(node)
            }
            TmpfsNode::Symlink(_) => Err(ELOOP),
        }
    }

    pub(crate) fn mkdir(&self, rel: &str, mode: u32, now_ns: u64) -> Result<(), i64> {
        let Some((parent_rel, leaf)) = split_parent_and_leaf(rel) else {
            return Err(EEXIST);
        };
        let parent = self.walk_dir(parent_rel, 0)?;
        let mut entries = parent.shard_write(leaf);
        if entries.contains_key(leaf) {
            return Err(EEXIST);
        }
        let dir = Arc::new(TmpfsDir::new(self.alloc_ino(), mode & 0o7777, now_ns));
        entries.insert(leaf.to_string(), Arc::new(TmpfsNode::Dir(dir)));
        parent.dir_subdirs.fetch_add(1, Ordering::Relaxed);
        parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn rmdir(&self, rel: &str, now_ns: u64) -> Result<(), i64> {
        let Some((parent_rel, leaf)) = split_parent_and_leaf(rel) else {
            return Err(EBUSY);
        };
        let parent = self.walk_dir(parent_rel, 0)?;
        let mut entries = parent.shard_write(leaf);
        let Some(node) = entries.get(leaf) else {
            return Err(ENOENT);
        };
        match node.as_ref() {
            TmpfsNode::Dir(d) => {
                if !d.is_empty() {
                    return Err(ENOTEMPTY);
                }
            }
            _ => return Err(ENOTDIR),
        }
        entries.remove(leaf);
        parent.dir_subdirs.fetch_sub(1, Ordering::Relaxed);
        parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn unlink(&self, rel: &str, now_ns: u64) -> Result<(), i64> {
        let Some((parent_rel, leaf)) = split_parent_and_leaf(rel) else {
            return Err(EISDIR);
        };
        let parent = self.walk_dir(parent_rel, 0)?;
        let mut entries = parent.shard_write(leaf);
        let Some(node) = entries.get(leaf) else {
            return Err(ENOENT);
        };
        if node.is_dir() {
            return Err(EISDIR);
        }
        let removed = entries.remove(leaf);
        parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        drop(entries);
        if let Some(n) = removed {
            if let TmpfsNode::File(f) = n.as_ref() {
                if f.nlink.fetch_sub(1, Ordering::AcqRel) == 1 {
                    let len = f.len();
                    self.total_bytes.fetch_sub(len.min(self.total_bytes.load(Ordering::Relaxed)), Ordering::Relaxed);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn link(&self, old_rel: &str, new_rel: &str, now_ns: u64) -> Result<(), i64> {
        let node = self.lookup(old_rel, false)?;
        let TmpfsNode::File(ref f) = *node else {
            return Err(EISDIR);
        };
        let Some((dst_parent_rel, dst_leaf)) = split_parent_and_leaf(new_rel) else {
            return Err(EEXIST);
        };
        let dst_parent = self.walk_dir(dst_parent_rel, 0)?;
        let mut entries = dst_parent.shard_write(dst_leaf);
        if entries.contains_key(dst_leaf) {
            return Err(EEXIST);
        }
        f.nlink.fetch_add(1, Ordering::AcqRel);
        entries.insert(dst_leaf.to_string(), node);
        dst_parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn symlink(&self, target: &str, link_rel: &str, now_ns: u64) -> Result<(), i64> {
        let Some((parent_rel, leaf)) = split_parent_and_leaf(link_rel) else {
            return Err(EEXIST);
        };
        let parent = self.walk_dir(parent_rel, 0)?;
        let mut entries = parent.shard_write(leaf);
        if entries.contains_key(leaf) {
            return Err(EEXIST);
        }
        let sym = Arc::new(TmpfsSymlink {
            ino: self.alloc_ino(),
            mtime_ns: AtomicU64::new(now_ns),
            target: target.to_string(),
        });
        entries.insert(leaf.to_string(), Arc::new(TmpfsNode::Symlink(sym)));
        parent.mtime_ns.store(now_ns, Ordering::Relaxed);
        Ok(())
    }

    pub(crate) fn rename(&self, old_rel: &str, new_rel: &str, now_ns: u64) -> Result<(), i64> {
        let Some((old_parent_rel, old_leaf)) = split_parent_and_leaf(old_rel) else {
            return Err(EBUSY);
        };
        let Some((new_parent_rel, new_leaf)) = split_parent_and_leaf(new_rel) else {
            return Err(EBUSY);
        };
        let src_dir = self.walk_dir(old_parent_rel, 0)?;
        let dst_dir = self.walk_dir(new_parent_rel, 0)?;
        let src_sh = dir_shard_idx(old_leaf);
        let dst_sh = dir_shard_idx(new_leaf);

        let same_dir = Arc::ptr_eq(&src_dir, &dst_dir);
        let victim = if same_dir && old_leaf == new_leaf {
            return if src_dir.shards[src_sh].0.read().contains_key(old_leaf) {
                Ok(())
            } else {
                Err(ENOENT)
            };
        } else if same_dir && src_sh == dst_sh {
            let mut entries = src_dir.shards[src_sh].0.write();
            let Some(src_node) = entries.get(old_leaf).cloned() else {
                return Err(ENOENT);
            };
            if let Some(dst_node) = entries.get(new_leaf) {
                validate_rename_replace(&src_node, dst_node)?;
            }
            entries.remove(old_leaf);
            let replaced = entries.insert(new_leaf.to_string(), src_node);
            if replaced.as_ref().is_some_and(|n| n.is_dir()) {
                src_dir.dir_subdirs.fetch_sub(1, Ordering::Relaxed);
            }
            src_dir.mtime_ns.store(now_ns, Ordering::Relaxed);
            replaced
        } else {
            // Deterministic lock ordering by (dir.ino, shard_idx) prevents deadlocks.
            let src_key = (src_dir.ino, src_sh);
            let dst_key = (dst_dir.ino, dst_sh);
            let (mut g_first, mut g_second, src_is_first) = if src_key < dst_key {
                (src_dir.shards[src_sh].0.write(), dst_dir.shards[dst_sh].0.write(), true)
            } else {
                (dst_dir.shards[dst_sh].0.write(), src_dir.shards[src_sh].0.write(), false)
            };
            let (src_entries, dst_entries) = if src_is_first {
                (&mut *g_first, &mut *g_second)
            } else {
                (&mut *g_second, &mut *g_first)
            };
            let Some(src_node) = src_entries.get(old_leaf).cloned() else {
                return Err(ENOENT);
            };
            if let Some(dst_node) = dst_entries.get(new_leaf) {
                validate_rename_replace(&src_node, dst_node)?;
            }
            let moving_dir = src_node.is_dir();
            src_entries.remove(old_leaf);
            let replaced = dst_entries.insert(new_leaf.to_string(), src_node);
            if !same_dir && moving_dir {
                src_dir.dir_subdirs.fetch_sub(1, Ordering::Relaxed);
                if replaced.as_ref().is_none_or(|n| !n.is_dir()) {
                    dst_dir.dir_subdirs.fetch_add(1, Ordering::Relaxed);
                }
            } else if same_dir && replaced.as_ref().is_some_and(|n| n.is_dir()) {
                src_dir.dir_subdirs.fetch_sub(1, Ordering::Relaxed);
            }
            src_dir.mtime_ns.store(now_ns, Ordering::Relaxed);
            dst_dir.mtime_ns.store(now_ns, Ordering::Relaxed);
            replaced
        };

        if let Some(v) = victim {
            if let TmpfsNode::File(f) = v.as_ref() {
                if f.nlink.fetch_sub(1, Ordering::AcqRel) == 1 {
                    let len = f.len();
                    self.total_bytes.fetch_sub(len.min(self.total_bytes.load(Ordering::Relaxed)), Ordering::Relaxed);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn chmod(&self, rel: &str, mode: u32) -> Result<(), i64> {
        let node = self.lookup(rel, true)?;
        Self::chmod_node(&node, mode);
        Ok(())
    }

    pub(crate) fn chmod_node(node: &TmpfsNode, mode: u32) {
        match node {
            TmpfsNode::Dir(d) => d.mode.store(mode & 0o7777, Ordering::Relaxed),
            TmpfsNode::File(f) => f.mode.store(mode & 0o7777, Ordering::Relaxed),
            TmpfsNode::Symlink(_) => {}
        }
    }

    pub(crate) fn read_at(file: &TmpfsFile, off: u64, dst: &mut [u8]) -> usize {
        let data = file.data.read();
        data.read_at(off as usize, dst)
    }

    pub(crate) fn write_at(
        &self,
        file: &TmpfsFile,
        off: u64,
        src: &[u8],
        append: bool,
        now_ns: u64,
    ) -> (usize, u64) {
        let mut data = file.data.write();
        let old_len = data.len;
        let start = if append { old_len } else { off as usize };
        let end = data.write_at(start, src);
        let new_len = data.len;
        if new_len > old_len {
            self.total_bytes.fetch_add((new_len - old_len) as u64, Ordering::Relaxed);
        }
        file.size.store(new_len as u64, Ordering::Release);
        file.content_gen.fetch_add(1, Ordering::AcqRel);
        file.mtime_ns.store(now_ns, Ordering::Relaxed);
        (src.len(), end as u64)
    }

    pub(crate) fn truncate_file(&self, file: &TmpfsFile, new_len: u64, now_ns: u64) {
        let mut data = file.data.write();
        let old_len = data.len;
        let target = new_len as usize;
        data.truncate(target);
        if target < old_len {
            let freed = (old_len - target) as u64;
            self.total_bytes
                .fetch_sub(freed.min(self.total_bytes.load(Ordering::Relaxed)), Ordering::Relaxed);
        } else if target > old_len {
            self.total_bytes.fetch_add((target - old_len) as u64, Ordering::Relaxed);
        }
        file.size.store(data.len as u64, Ordering::Release);
        file.content_gen.fetch_add(1, Ordering::AcqRel);
        file.mtime_ns.store(now_ns, Ordering::Relaxed);
    }

    pub(crate) fn readdir(dir: &TmpfsDir) -> Vec<(u64, u8, String)> {
        let mut out = Vec::new();
        out.push((dir.ino, DT_DIR, String::from(".")));
        out.push((dir.ino, DT_DIR, String::from("..")));
        for shard in &dir.shards {
            let g = shard.0.read();
            for (name, node) in g.iter() {
                out.push((node.ino(), node.dtype(), name.clone()));
            }
        }
        out
    }

    /// Unused-flag sanity helper for read-only probe.
    #[allow(dead_code)]
    pub(crate) fn access(&self, rel: &str) -> Result<(), i64> {
        let _ = O_RDONLY;
        let _ = self.lookup(rel, true)?;
        Ok(())
    }
}

fn validate_rename_replace(src: &TmpfsNode, dst: &TmpfsNode) -> Result<(), i64> {
    match (src, dst) {
        (TmpfsNode::Dir(_), TmpfsNode::Dir(d)) => {
            if !d.is_empty() {
                return Err(ENOTEMPTY);
            }
            Ok(())
        }
        (TmpfsNode::Dir(_), _) => Err(ENOTDIR),
        (_, TmpfsNode::Dir(_)) => Err(EISDIR),
        _ => Ok(()),
    }
}
