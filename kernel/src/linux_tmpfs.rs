//! Linux tmpfs handles and sparse, inode-shared file contents.

use alloc::{
    collections::{BTreeMap, btree_map::Entry},
    string::String,
    sync::Arc,
    vec::Vec,
};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use aluminos_acpi::host::Host;
use aluminos_linux::abi::{
    DT_DIR, DT_LNK, DT_REG, EINVAL, ELOOP, EXDEV, LinuxStat, O_NOFOLLOW, O_RDONLY, O_TRUNC,
    S_IFDIR, S_IFLNK, S_IFMT,
};
use spin::RwLock;

use crate::derpl_bridge::linux_tmpfs::{self as fs, TmpfsStat, TmpfsTime};

const UID: u32 = 1000;
const GID: u32 = 1000;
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
    Small4K(TmpfsBlock),
    /// Absent chunks read as zero.
    Chunks(Vec<Option<TmpfsBlock>>),
}

#[inline]
fn is_all_zero(slice: &[u8]) -> bool {
    let (words, suffix) = slice.as_chunks::<8>();
    for w in words {
        if u64::from_ne_bytes(*w) != 0 {
            return false;
        }
    }
    suffix.iter().all(|&b| b == 0)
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
                if copy != 0 {
                    dst[..copy].copy_from_slice(&s[off..off + copy]);
                }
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

    fn write_at(&mut self, off: usize, end: usize, src: &[u8]) {
        if src.is_empty() {
            return;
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
            return;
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
            let chunk_src = &src[done..done + take];
            if slot.is_none() {
                if chunk_src.len() == TMPFS_CHUNK_BYTES && is_all_zero(chunk_src) {
                    done += take;
                    continue;
                }
                let full_overwrite = in_chunk == 0 && take == TMPFS_CHUNK_BYTES;
                *slot = Some(TmpfsBlock::alloc_64k(!full_overwrite));
            }
            let block = slot.as_mut().unwrap();
            block.as_mut_slice()[in_chunk..in_chunk + take].copy_from_slice(chunk_src);
            done += take;
        }
        if end > self.len {
            self.len = end;
        }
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
                        if let Some(Some(last)) = chunks.get_mut(keep_chunks - 1) {
                            last.as_mut_slice()[tail..TMPFS_CHUNK_BYTES].fill(0);
                        }
                    }
                }
            }
            self.len = target;
        } else if target > self.len {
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

fn timestamp(ns: u64) -> TmpfsTime {
    TmpfsTime {
        sec: (ns / 1_000_000_000) as i64,
        nsec: (ns % 1_000_000_000) as i64,
    }
}

fn now() -> TmpfsTime {
    crate::application_runtime::services()
        .and_then(|s| s.clock.read(s.host.now_ns()))
        .map(|(sec, nsec)| TmpfsTime {
            sec: sec as i64,
            nsec: nsec.into(),
        })
        .unwrap_or_default()
}

fn linux_stat(s: TmpfsStat) -> LinuxStat {
    LinuxStat {
        st_dev: s.dev,
        st_ino: s.ino,
        st_nlink: s.nlink,
        st_mode: s.mode,
        st_uid: s.uid,
        st_gid: s.gid,
        st_size: s.size as i64,
        st_blksize: s.blksize as i64,
        st_blocks: s.blocks as i64,
        st_atime: s.atime.sec,
        st_atime_nsec: s.atime.nsec,
        st_mtime: s.mtime.sec,
        st_mtime_nsec: s.mtime.nsec,
        st_ctime: s.ctime.sec,
        st_ctime_nsec: s.ctime.nsec,
        ..Default::default()
    }
}

fn check(error: i64) -> Result<(), i64> {
    if error == 0 { Ok(()) } else { Err(error) }
}

// Errno-only callers leave the external path buffer empty.
fn status(error: i64, external: bool) -> Result<(), i64> {
    check(if external { EXDEV } else { error })
}

fn text(mut call: impl FnMut(&mut [u8]) -> fs::Reply<i64>) -> Result<String, i64> {
    let mut local = [0; 256];
    let mut large = Vec::new();
    let mut bytes = &mut local[..];
    loop {
        let reply = call(bytes);
        if reply.len > bytes.len() {
            large.resize(reply.len, 0);
            bytes = &mut large;
            continue;
        }
        // An external parent supplies the full path for executable resolution.
        if !reply.external {
            check(reply.result)?;
        }
        let name = core::str::from_utf8(&bytes[..reply.len]).map_err(|_| EINVAL)?;
        return Ok(String::from(name));
    }
}

fn fstat(ino: u64) -> TmpfsStat {
    let mut stat = TmpfsStat::default();
    let error = fs::fstat(ino, &mut stat);
    debug_assert_eq!(error, 0);
    stat
}

fn mtime_ns(ino: u64) -> u64 {
    let t = fstat(ino).mtime;
    t.sec as u64 * 1_000_000_000 + t.nsec as u64
}

/// Read a live inode field under the namespace lock.
pub(crate) struct TmpfsField<T>(u64, fn(u64) -> T);

impl<T> TmpfsField<T> {
    pub fn load(&self, _: Ordering) -> T {
        (self.1)(self.0)
    }
}

struct Handle(u64);

impl Drop for Handle {
    fn drop(&mut self) {
        let result = fs::close_handle(self.0);
        debug_assert_eq!(result.error, 0);
        if result.reclaim_ino != 0 {
            let removed = global().files.write().remove(&result.reclaim_ino);
            drop(removed);
        }
    }
}

#[allow(dead_code)]
pub(crate) struct TmpfsDir {
    pub ino: u64,
    pub mode: TmpfsField<u32>,
    pub mtime_ns: TmpfsField<u64>,
    _handle: Handle,
}

#[allow(dead_code)]
pub(crate) struct TmpfsBacking {
    pub mode: TmpfsField<u32>,
    pub nlink: TmpfsField<u32>,
    pub mtime_ns: TmpfsField<u64>,
    pub size: TmpfsField<u64>,
    pub content_gen: TmpfsField<u64>,
    pub mmap_count: AtomicU32,
    pub data: RwLock<TmpfsData>,
}

impl TmpfsBacking {
    fn new(ino: u64) -> Self {
        Self {
            mode: TmpfsField(ino, |i| fstat(i).mode & 0o7777),
            nlink: TmpfsField(ino, |i| fstat(i).nlink as u32),
            mtime_ns: TmpfsField(ino, mtime_ns),
            size: TmpfsField(ino, |i| fstat(i).size),
            content_gen: TmpfsField(ino, |i| {
                let mut generation = 0;
                let error = fs::content_gen(i, &mut generation);
                debug_assert_eq!(error, 0);
                generation
            }),
            mmap_count: AtomicU32::new(0),
            data: RwLock::new(TmpfsData::new()),
        }
    }
}

pub(crate) struct TmpfsFile {
    pub ino: u64,
    backing: Arc<TmpfsBacking>,
    _handle: Handle,
}

impl core::ops::Deref for TmpfsFile {
    type Target = TmpfsBacking;

    fn deref(&self) -> &TmpfsBacking {
        &self.backing
    }
}

impl TmpfsFile {
    pub(crate) fn len(&self) -> u64 {
        self.size.load(Ordering::Acquire)
    }

    pub(crate) fn is_empty_storage(&self) -> bool {
        matches!(self.data.read().storage, TmpfsStorage::Empty)
    }
}

#[allow(dead_code)]
pub(crate) struct TmpfsSymlink {
    pub ino: u64,
    pub mtime_ns: AtomicU64,
    pub target: String,
    stat: LinuxStat,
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

    #[allow(dead_code)]
    pub fn dtype(&self) -> u8 {
        match self {
            Self::Dir(_) => DT_DIR,
            Self::File(_) => DT_REG,
            Self::Symlink(_) => DT_LNK,
        }
    }

    pub fn stat(&self) -> LinuxStat {
        match self {
            Self::Symlink(s) => s.stat,
            _ => linux_stat(fstat(self.ino())),
        }
    }
}

pub(crate) struct Tmpfs {
    files: RwLock<BTreeMap<u64, Arc<TmpfsBacking>>>,
}

pub(crate) fn global() -> &'static Tmpfs {
    static TMPFS: Tmpfs = Tmpfs {
        files: RwLock::new(BTreeMap::new()),
    };
    &TMPFS
}

pub(crate) fn strip_tmpfs_prefix(norm: &str) -> Option<&str> {
    fs::strip_tmpfs_prefix(norm).ok()
}

impl Tmpfs {
    #[allow(dead_code)]
    pub(crate) fn total_bytes(&self) -> u64 {
        fs::total_bytes()
    }

    pub(crate) fn lookup(&self, rel: &str, follow_leaf: bool) -> Result<Arc<TmpfsNode>, i64> {
        let flags = if follow_leaf { O_RDONLY } else { O_NOFOLLOW };
        match self.open(rel, flags, 0, 0) {
            Err(ELOOP) if !follow_leaf => {
                // Symlinks have no open handle. Snapshot the name and metadata together.
                let _guard = self.files.read();
                let stat = self.stat(rel, false)?;
                if stat.st_mode & S_IFMT != S_IFLNK {
                    return Err(ELOOP);
                }
                Ok(Arc::new(TmpfsNode::Symlink(Arc::new(TmpfsSymlink {
                    ino: stat.st_ino,
                    mtime_ns: AtomicU64::new(
                        stat.st_mtime as u64 * 1_000_000_000 + stat.st_mtime_nsec as u64,
                    ),
                    target: self.readlink(rel)?,
                    stat,
                }))))
            }
            result => result,
        }
    }

    pub(crate) fn stat(&self, rel: &str, follow_leaf: bool) -> Result<LinuxStat, i64> {
        let mut stat = TmpfsStat::default();
        let reply = fs::stat(rel, follow_leaf, &mut stat, &mut []);
        status(reply.result, reply.external)?;
        Ok(linux_stat(stat))
    }

    pub(crate) fn readlink(&self, rel: &str) -> Result<String, i64> {
        text(|buf| fs::readlink(rel, buf))
    }

    pub(crate) fn open(
        &self,
        rel: &str,
        flags: u32,
        mode: u32,
        now_ns: u64,
    ) -> Result<Arc<TmpfsNode>, i64> {
        // Keep the path stable while locking the payload before O_TRUNC changes its size.
        let mut files = self.files.write();
        let mut ino = 0;
        let existing = if flags & O_TRUNC != 0
            && fs::lookup(rel, flags & O_NOFOLLOW == 0, &mut ino, &mut []).result == 0
        {
            files.get(&ino).cloned()
        } else {
            None
        };
        let data = existing.as_ref().map(|b| b.data.write());
        let reply = fs::open(rel, flags, mode, UID, GID, timestamp(now_ns), &mut []);
        let opened = reply.result;
        status(opened.error, reply.external)?;
        let handle = Handle(opened.handle_id);
        let ino = opened.ino;
        let backing = match files.entry(ino) {
            Entry::Occupied(entry) => entry.get().clone(),
            Entry::Vacant(_) if !opened.created && fstat(ino).mode & S_IFMT == S_IFDIR => {
                return Ok(Arc::new(TmpfsNode::Dir(Arc::new(TmpfsDir {
                    ino,
                    mode: TmpfsField(ino, |i| fstat(i).mode & 0o7777),
                    mtime_ns: TmpfsField(ino, mtime_ns),
                    _handle: handle,
                }))));
            }
            Entry::Vacant(entry) => entry.insert(Arc::new(TmpfsBacking::new(ino))).clone(),
        };
        drop(files);
        if opened.truncated {
            data.unwrap_or_else(|| backing.data.write()).truncate(0);
        }
        Ok(Arc::new(TmpfsNode::File(Arc::new(TmpfsFile {
            ino,
            backing,
            _handle: handle,
        }))))
    }

    fn mutate(&self, call: impl FnOnce() -> fs::Reply<fs::TmpfsMutResult>) -> Result<(), i64> {
        let mut files = self.files.write();
        let reply = call();
        let ino = reply.result.reclaim_ino;
        if ino != 0 {
            let removed = files.remove(&ino);
            drop(files);
            drop(removed);
        }
        status(reply.result.error, reply.external)
    }

    pub(crate) fn mkdir(&self, rel: &str, mode: u32, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::mkdir(rel, mode, UID, GID, timestamp(now_ns), &mut []))
    }

    pub(crate) fn rmdir(&self, rel: &str, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::rmdir(rel, timestamp(now_ns), &mut []))
    }

    pub(crate) fn unlink(&self, rel: &str, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::unlink(rel, timestamp(now_ns), &mut []))
    }

    pub(crate) fn link(&self, old_rel: &str, new_rel: &str, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::link(old_rel, new_rel, timestamp(now_ns), &mut []))
    }

    pub(crate) fn symlink(&self, target: &str, link_rel: &str, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::symlink(target, link_rel, UID, GID, timestamp(now_ns), &mut []))
    }

    pub(crate) fn rename(&self, old_rel: &str, new_rel: &str, now_ns: u64) -> Result<(), i64> {
        self.mutate(|| fs::rename(old_rel, new_rel, 0, timestamp(now_ns), &mut []))
    }

    pub(crate) fn chmod(&self, rel: &str, mode: u32) -> Result<(), i64> {
        let reply = fs::chmod(rel, mode, now(), &mut []);
        status(reply.result, reply.external)
    }

    pub(crate) fn chmod_node(node: &TmpfsNode, mode: u32) {
        let _ = fs::fchmod(node.ino(), mode, now());
    }

    pub(crate) fn read_at(file: &TmpfsFile, off: u64, dst: &mut [u8]) -> usize {
        file.data.read().read_at(off as usize, dst)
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
        let start = if append { data.len } else { off as usize };
        let Some(end) = start.checked_add(src.len()) else {
            return (0, start as u64);
        };
        let size = if src.is_empty() {
            data.len
        } else {
            data.len.max(end)
        };
        if fs::set_size(file.ino, size as u64, timestamp(now_ns)) != 0 {
            return (0, start as u64);
        }
        data.write_at(start, end, src);
        (src.len(), end as u64)
    }

    pub(crate) fn truncate_file(&self, file: &TmpfsFile, new_len: u64, now_ns: u64) {
        let mut data = file.data.write();
        if fs::set_size(file.ino, new_len, timestamp(now_ns)) == 0 {
            data.truncate(new_len as usize);
        }
    }

    pub(crate) fn readdir(dir: &TmpfsDir) -> Vec<(u64, u8, String)> {
        let mut out = Vec::new();
        let mut cursor = 0;
        loop {
            let mut entry = fs::TmpfsDirEntry::default();
            let Ok(name) = text(|buf| fs::readdir(dir.ino, cursor, &mut entry, buf)) else {
                break;
            };
            if entry.ino == 0 {
                break;
            }
            out.push((entry.ino, entry.d_type, name));
            cursor = entry.next;
        }
        out
    }

    #[allow(dead_code)]
    pub(crate) fn access(&self, rel: &str) -> Result<(), i64> {
        let reply = fs::access(rel, &mut []);
        status(reply.result, reply.external)
    }
}
