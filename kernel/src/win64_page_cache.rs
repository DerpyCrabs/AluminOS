//! The VM engine owns file contents, metadata, generations and writeback tickets.
//! Keep normalized names for kernel callers and serialize multi-call snapshots.
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    sync::Arc,
    vec::Vec,
};
use aluminos_win64::derpl_ffi::vm_memory::*;
use spin::Mutex;
use aluminos_win64::{pe::{ParsedPe, PeImage, PeError}, derpl_ffi::pe_loader::wpe_cache_slot};

// VM teardown discards path keys and clean generations. Retain only immutable
// snapshots here, never addresses, patched imports, or per-process TLS.
const IMAGE_COUNT: usize = 8;
type Slot = aluminos_win64::derpl_ffi::pe_loader::WpeSlot;
struct Images {
    slots: [Slot; IMAGE_COUNT],
    files: [Option<Arc<ParsedPe>>; IMAGE_COUNT],
}
static IMAGES: AlignedMutex<Images> = AlignedMutex::new(Images {
    slots: [Slot { tag: 0, age: 0 }; IMAGE_COUNT],
    files: [const { None }; IMAGE_COUNT],
});

pub(crate) fn release_images() {
    let old = core::mem::take(&mut IMAGES.lock().files);
    drop(old);
}

pub(crate) fn parse_image<'a>(path: &str, bytes: &'a Arc<Vec<u8>>) -> Result<PeImage<'a>, PeError> {
    let (index, tag, cached) = {
        let mut images = IMAGES.lock();
        let i = wpe_cache_slot(path.as_bytes(), bytes.len(), &mut images.slots);
        if i >= IMAGE_COUNT {
            drop(images);
            return PeImage::parse(bytes);
        }
        (i, images.slots[i].tag, images.files[i].clone())
    };
    if let Some(image) = cached.and_then(|file| file.image_for(bytes)) {
        return Ok(image);
    }
    let file = Arc::new(ParsedPe::parse(bytes.clone())?);
    let image = file.image_for(bytes).ok_or(PeError::Invalid)?;
    let mut images = IMAGES.lock();
    if images.slots[index].tag == tag {
        let old = images.files[index].replace(file);
        drop(images);
        drop(old);
    }
    Ok(image)
}

/// Maximum dirty bytes retained across all cached files before LRU writeback.
pub const PAGE_CACHE_DIRTY_LIMIT: usize = 48 * 1024 * 1024;
/// Target dirty bytes after an LRU writeback pass.
pub const PAGE_CACHE_DIRTY_TARGET: usize = 32 * 1024 * 1024;
/// Maximum single clean file size eligible for the heap clean content cache (8 MiB).
/// Larger files stream via `file_cache` folio-pool / `Ext4FileBuf` outside the kernel heap.
pub const CLEAN_FILE_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum total clean bytes retained by the VM cache.
pub const CLEAN_CACHE_LIMIT: usize = 48 * 1024 * 1024;
/// Target clean bytes after an LRU eviction sweep (32 MiB).
pub const CLEAN_CACHE_TARGET: usize = 32 * 1024 * 1024;
const _: () = {
    assert!(CLEAN_FILE_MAX_BYTES <= CLEAN_CACHE_TARGET && CLEAN_CACHE_TARGET < CLEAN_CACHE_LIMIT);
    assert!(PAGE_CACHE_DIRTY_TARGET < PAGE_CACHE_DIRTY_LIMIT);
};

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
/// Returns the normalized parent directory of a normalized ext4 path.
pub fn parent_dir(path: &str) -> &str {
    if path == "/" || path.is_empty() {
        return "/";
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/",
        Some(idx) => &trimmed[..idx],
    }
}

/// Joins a normalized directory path and a single child filename.
pub fn join_child_path(dir: &str, name: &str) -> String {
    if dir == "/" || dir.is_empty() {
        let mut s = String::with_capacity(1 + name.len());
        s.push('/');
        s.push_str(name);
        s
    } else {
        let mut s = String::with_capacity(dir.len() + 1 + name.len());
        s.push_str(dir);
        s.push('/');
        s.push_str(name);
        s
    }
}

/// Runs `f` with the joined child path using a 512-byte stack buffer for
/// typical paths, falling back to a heap `String` only when the result exceeds
/// 512 bytes.
fn with_child_path<R>(dir: &str, name: &str, f: impl FnOnce(&str) -> R) -> R {
    const STACK_CAP: usize = 512;
    let dir_bytes = dir.as_bytes();
    let name_bytes = name.as_bytes();
    let root_only = dir == "/" || dir.is_empty();
    let total = if root_only {
        1usize.saturating_add(name_bytes.len())
    } else {
        dir_bytes
            .len()
            .saturating_add(1)
            .saturating_add(name_bytes.len())
    };
    if total <= STACK_CAP {
        let mut buf = [0u8; STACK_CAP];
        if root_only {
            buf[0] = b'/';
            buf[1..1 + name_bytes.len()].copy_from_slice(name_bytes);
        } else {
            buf[..dir_bytes.len()].copy_from_slice(dir_bytes);
            buf[dir_bytes.len()] = b'/';
            buf[dir_bytes.len() + 1..total].copy_from_slice(name_bytes);
        }
        if let Ok(s) = core::str::from_utf8(&buf[..total]) {
            return f(s);
        }
    }
    let owned = join_child_path(dir, name);
    f(&owned)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachedFileKind {
    Regular,
    Directory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedStat {
    pub kind: CachedFileKind,
    pub size: u64,
    /// Ext4 inode number (`0` if unknown / not yet fetched via metadata).
    pub inode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatLookup {
    /// Positive hit: resolved exact-case ext4 path and on-disk metadata.
    Present {
        resolved: Arc<str>,
        stat: CachedStat,
    },
    /// Authoritative negative hit: path does not exist (even case-insensitively).
    NotFound,
}

/// Allocation-free metadata lookup result for `GetFileAttributes*` / `PathFileExists*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatMetaLookup {
    Present(CachedStat),
    NotFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedDirEntry {
    /// Creation, last access and last write in WIN32_FIND_DATA order.
    pub times: [u64; 3],
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Ext4 inode number (`0` if unknown).
    pub inode: u32,
}

pub struct FlushPlan {
    key: u64,
    pub pre_truncate: Option<u64>,
    pub runs: Vec<(u64, Vec<u8>)>,
    pub final_size: Option<u64>,
    pub(crate) start_clean_gen: u64,
}
/// Read-coherency metadata for a path in the write-back cache.
pub struct ReadMeta {
    /// Authoritative logical size if modified in cache.
    pub logical_size: Option<u64>,
    /// If present, on-disk bytes at or above this offset have been logically truncated/zeroed.
    pub disk_valid_limit: Option<u64>,
}

struct Paths {
    keys: BTreeMap<Arc<str>, u64>,
    names: Vec<Arc<str>>,
    active: BTreeSet<u64>,
    flushing: BTreeSet<u64>,
}
static PATHS: AlignedMutex<Paths> = AlignedMutex::new(Paths {
    keys: BTreeMap::new(),
    names: Vec::new(),
    active: BTreeSet::new(),
    flushing: BTreeSet::new(),
});
// Cache and slab calls enter the same nonblocking VM lock.
pub(crate) fn with_vm<R>(f: impl FnOnce() -> R) -> R {
    let _guard = PATHS.lock();
    f()
}

impl Paths {
    fn key(&mut self, path: &str) -> Option<u64> {
        if let Some(key) = self.keys.get(path) {
            return Some(*key);
        }
        let mut parent = 0;
        // Bind ancestors first without recursing on guest-controlled path depth.
        let mut missing = Vec::new();
        let mut current = path;
        loop {
            if let Some(key) = self.keys.get(current) {
                parent = *key;
                break;
            }
            missing.push(current);
            if current == "/" {
                break;
            }
            current = parent_dir(current);
        }
        for item in missing.into_iter().rev() {
            let key = self.names.len() as u64 + 1;
            let name = if item == "/" {
                item
            } else {
                item.rsplit('/').next()?
            };
            if wvm_path_bind(key, parent, name.as_bytes()).error != 0 {
                return None;
            }
            let owned = Arc::<str>::from(item);
            self.keys.insert(owned.clone(), key);
            self.names.push(owned);
            parent = key;
        }
        Some(parent)
    }
    fn name(&self, key: u64) -> Option<&Arc<str>> {
        self.names.get(key.checked_sub(1)? as usize)
    }
    fn remove(&mut self, key: u64) {
        if wvm_cache_rename(key, 0).error == 0 {
            self.active.remove(&key);
        }
    }
    fn begin(&mut self, key: u64, pressure: bool) -> Option<FlushPlan> {
        let r = wvm_cache_begin(key, pressure);
        if r.error == 170 && key != 0 {
            return Some(FlushPlan {
                key,
                pre_truncate: None,
                runs: Vec::new(),
                final_size: None,
                start_clean_gen: 0,
            });
        }
        if r.error != 0 || r.value == 0 {
            return None;
        }
        let (key, ticket) = (r.extra, r.value);
        let plan = (|| {
            let m = meta(key, true);
            let mut left = m.dirty as usize;
            let mut runs = Vec::new();
            let mut off = 0;
            let mut data = Vec::new();
            while left != 0 {
                let len = left.min(1024 * 1024);
                data.try_reserve_exact(len).ok()?;
                data.resize(len, 0);
                let next = wvm_cache_next(key, ticket, off, &mut data);
                if next.error != 0 || next.value == 0 {
                    return None;
                }
                let n = next.value as usize;
                runs.try_reserve(1).ok()?;
                let run = if n == len {
                    core::mem::take(&mut data)
                } else {
                    let mut run = Vec::new();
                    run.try_reserve_exact(n).ok()?;
                    run.extend_from_slice(&data[..n]);
                    run
                };
                runs.push((next.extra, run));
                data.clear();
                left -= n;
                off = next.extra + next.value;
            }
            Some(FlushPlan {
                key,
                pre_truncate: m.truncated.then_some(m.cut),
                runs,
                final_size: Some(m.eof),
                start_clean_gen: ticket,
            })
        })();
        if plan.is_some() {
            self.active.remove(&key);
            self.flushing.insert(key);
        } else {
            wvm_cache_finish(key, ticket, false);
        }
        plan
    }
    fn finish(&mut self, path: &str, plan: &FlushPlan, success: bool) -> bool {
        if plan.start_clean_gen == 0 || self.keys.get(path) != Some(&plan.key) {
            return false;
        }
        let r = wvm_cache_finish(plan.key, plan.start_clean_gen, success);
        if r.error != 0 {
            return false;
        }
        self.flushing.remove(&plan.key);
        if !success {
            self.active.insert(plan.key);
        }
        true
    }
}
fn meta(key: u64, plan: bool) -> CacheMeta {
    let mut m = CacheMeta::default();
    wvm_cache_info(key, plan, &mut m);
    m
}
#[allow(dead_code)]
pub fn is_flushing_path(path: &str) -> bool {
    let p = PATHS.lock();
    p.keys.get(path).is_some_and(|k| p.flushing.contains(k))
}
pub fn has_dirty_files() -> bool {
    !PATHS.lock().active.is_empty()
}
pub fn dirty_stats() -> (usize, usize, usize) {
    let p = PATHS.lock();
    (
        p.active.len(),
        wvm_cache_stats().value as usize,
        p.flushing.len(),
    )
}
#[cfg(test)]
pub fn has_dirty_path(path: &str) -> bool {
    let p = PATHS.lock();
    p.keys.get(path).is_some_and(|k| p.active.contains(k))
}
pub fn has_pending_write(path: &str) -> bool {
    let p = PATHS.lock();
    p.keys
        .get(path)
        .is_some_and(|k| p.active.contains(k) || p.flushing.contains(k))
}
pub fn clean_generation() -> u64 {
    let _p = PATHS.lock();
    wvm_cache_generation().value
}
pub fn fs_meta_generation() -> u64 {
    let _p = PATHS.lock();
    wvm_cache_generation().extra
}
#[cfg(not(test))]
pub(crate) fn shutdown() {
    let mut p = PATHS.lock();
    if wvm_shutdown().error == 0 {
        p.names.clear();
        p.keys.clear();
        p.active.clear();
        p.flushing.clear();
    }
}

pub fn clear_clean_cache() {
    let mut p = PATHS.lock();
    wvm_invalidate(0, true);
    // Shutdown drops the VM path directory after writeback has finished.
    if !p.names.is_empty() && wvm_path_component(1, &mut []).error == 2 {
        p.names.clear();
        p.keys.clear();
    }
}
pub fn try_get_clean(path: &str) -> Option<(Arc<Vec<u8>>, u64)> {
    let p = PATHS.lock();
    let key = *p.keys.get(path)?;
    let m = meta(key, false);
    if !m.valid || m.active || m.ticket != 0 {
        return None;
    }
    let mut data = Vec::new();
    data.try_reserve_exact(m.clean as usize).ok()?;
    data.resize(m.clean as usize, 0);
    let r = wvm_cache_read(key, 0, &mut data, 2);
    (r.error == 0 && r.value == m.clean).then(|| (Arc::new(data), wvm_cache_generation().value))
}
pub fn put_clean_if_gen(path: &str, bytes: Arc<Vec<u8>>, expected_clean_gen: u64) {
    let mut p = PATHS.lock();
    if let Some(k) = p.key(path) {
        wvm_cache_put(k, &bytes, expected_clean_gen);
    }
}
fn stat(s: FileStat) -> CachedStat {
    CachedStat {
        kind: if s.kind == 1 {
            CachedFileKind::Regular
        } else {
            CachedFileKind::Directory
        },
        size: s.size,
        inode: s.inode,
    }
}
pub fn get_dir(dir: &str) -> Option<Arc<Vec<CachedDirEntry>>> {
    let p = PATHS.lock();
    let key = *p.keys.get(dir)?;
    let mut entries = Vec::new();
    loop {
        let mut st = FileStat::default();
        let r = wvm_dir_entry(key, entries.len(), &mut st);
        if r.error != 0 {
            return None;
        }
        if r.value == 0 {
            return Some(Arc::new(entries));
        }
        let name = String::from(p.name(st.key)?.rsplit('/').next()?);
        entries.push(CachedDirEntry {
            times: [st.created, st.accessed, st.written],
            name,
            is_dir: st.kind == 2,
            size: st.size,
            inode: st.inode,
        });
    }
}
pub fn put_dir_and_child_stats(
    dir: &str,
    entries: Arc<Vec<CachedDirEntry>>,
    expected_meta_gen: u64,
) {
    let mut p = PATHS.lock();
    let Some(key) = p.key(dir) else { return };
    let mut list = Vec::new();
    if list.try_reserve_exact(entries.len()).is_err() {
        return;
    }
    for e in entries.iter() {
        let Some(key) = with_child_path(dir, &e.name, |s| p.key(s)) else {
            return;
        };
        list.push(FileStat {
            key,
            size: e.size,
            inode: e.inode,
            kind: if e.is_dir { 2 } else { 1 },
            created: e.times[0],
            accessed: e.times[1],
            written: e.times[2],
        });
    }
    wvm_put_dir(key, &list, expected_meta_gen);
}
fn lookup(p: &mut Paths, path: &str, effective: bool) -> Option<FileStat> {
    let mut st = FileStat::default();
    let r = wvm_lookup_stat(p.key(path)?, effective, &mut st);
    (r.error == 0 && r.value != 0).then_some(st)
}
pub fn lookup_stat(path: &str) -> Option<StatLookup> {
    let mut p = PATHS.lock();
    let s = lookup(&mut p, path, false)?;
    Some(if s.kind == 0 {
        StatLookup::NotFound
    } else {
        StatLookup::Present {
            resolved: p.name(s.key)?.clone(),
            stat: stat(s),
        }
    })
}
fn lookup_stat_meta_inner(path: &str, effective: bool) -> Option<StatMetaLookup> {
    let s = lookup(&mut PATHS.lock(), path, effective)?;
    Some(if s.kind == 0 {
        StatMetaLookup::NotFound
    } else {
        StatMetaLookup::Present(stat(s))
    })
}
pub fn lookup_stat_meta(path: &str) -> Option<StatMetaLookup> {
    lookup_stat_meta_inner(path, false)
}
pub fn lookup_stat_meta_effective(path: &str) -> Option<StatMetaLookup> {
    lookup_stat_meta_inner(path, true)
}
pub fn put_stat_present(query: &str, resolved: &str, stat: CachedStat, expected_meta_gen: u64) {
    let mut p = PATHS.lock();
    if let (Some(q), Some(key)) = (p.key(query), p.key(resolved)) {
        wvm_put_stat(
            q,
            FileStat {
                key,
                size: stat.size,
                inode: stat.inode,
                kind: if stat.kind == CachedFileKind::Regular {
                    1
                } else {
                    2
                },
                ..Default::default()
            },
            expected_meta_gen,
        );
    }
}
pub fn put_stat_not_found(query: &str, expected_meta_gen: u64) {
    let mut p = PATHS.lock();
    if let Some(q) = p.key(query) {
        wvm_put_stat(q, FileStat::default(), expected_meta_gen);
    }
}
#[cfg(test)]
pub fn stage_write(path: &str, offset: u64, data: &[u8], base_size: u64) -> bool {
    try_stage_write(path, offset, data, base_size).unwrap_or(true)
}
pub fn try_stage_write(path: &str, offset: u64, data: &[u8], base_size: u64) -> Option<bool> {
    let mut p = PATHS.lock();
    let k = p.key(path)?;
    let r = wvm_cache_write(k, offset, data, base_size);
    if r.error != 0 {
        return None;
    }
    if !data.is_empty() {
        p.active.insert(k);
    }
    Some(r.extra != 0)
}
fn read(path: &str, offset: u64, dst: &mut [u8], mode: u32) -> Option<usize> {
    let p = PATHS.lock();
    let k = *p.keys.get(path)?;
    if mode == 3 && !p.active.contains(&k) {
        return None;
    }
    let r = wvm_cache_read(k, offset, dst, mode);
    (r.error == 0).then_some(r.value as usize)
}
pub fn try_read_dirty_from_clean_base(path: &str, offset: u64, dst: &mut [u8]) -> Option<usize> {
    read(path, offset, dst, 3)
}
pub fn try_read_exact(path: &str, offset: u64, dst: &mut [u8]) -> bool {
    read(path, offset, dst, 0) == Some(dst.len())
}
pub fn overlay_read(path: &str, offset: u64, dst: &mut [u8]) {
    read(path, offset, dst, 1);
}
pub fn read_meta(path: &str) -> ReadMeta {
    let p = PATHS.lock();
    let m = p
        .keys
        .get(path)
        .map(|&k| meta(k, false))
        .unwrap_or_default();
    ReadMeta {
        logical_size: m.active.then_some(m.eof),
        disk_valid_limit: m.truncated.then_some(m.cut),
    }
}
pub fn truncate(path: &str, new_size: u64) {
    let mut p = PATHS.lock();
    if let Some(k) = p.key(path)
        && wvm_cache_truncate(k, new_size).error == 0
    {
        p.active.insert(k);
    }
}
pub fn effective_size(path: &str, fallback: u64) -> u64 {
    read_meta(path).logical_size.unwrap_or(fallback)
}
pub fn effective_size_child(dir: &str, name: &str, fallback: u64) -> u64 {
    with_child_path(dir, name, |s| effective_size(s, fallback))
}
pub fn discard(path: &str) {
    let mut p = PATHS.lock();
    if let Some(k) = p.key(path) {
        p.remove(k);
    }
}
fn invalidate(path: &str, tree: bool) {
    let mut p = PATHS.lock();
    if let Some(k) = p.key(path) {
        wvm_invalidate(k, tree);
    }
}
pub fn on_file_created(path: &str) {
    invalidate(path, false)
}
pub fn on_file_flushed(path: &str) {
    invalidate(path, false)
}
pub fn on_dir_created(path: &str) {
    invalidate(path, false)
}
pub fn on_rmdir(path: &str) {
    invalidate(path, true)
}
pub fn rename_entry(src: &str, dst: &str, is_dir: bool) {
    if src == dst {
        return;
    }
    let mut p = PATHS.lock();
    let mut moves = Vec::new();
    if is_dir {
        wvm_invalidate(0, true);
        for &k in &p.active {
            if let Some(tail) = p
                .name(k)
                .and_then(|s| s.strip_prefix(src))
                .filter(|s| s.starts_with('/'))
            {
                moves.push((k, alloc::format!("{dst}{tail}")));
            }
        }
    }
    if let Some(key) = p.key(src) {
        moves.push((key, String::from(dst)));
    }
    for (a, path) in moves {
        if let Some(b) = p.key(&path)
            && wvm_cache_rename(a, b).error == 0
        {
            p.active.remove(&b);
            if p.active.remove(&a) {
                p.active.insert(b);
            }
        }
    }
}
pub fn take_flush(path: &str) -> Option<FlushPlan> {
    let mut p = PATHS.lock();
    let k = *p.keys.get(path)?;
    p.begin(k, false)
}
fn victims(pressure: bool) -> Vec<(String, FlushPlan)> {
    let mut p = PATHS.lock();
    let mut plans = Vec::new();
    while let Some(plan) = p.begin(0, pressure) {
        let name = String::from(p.name(plan.key).expect("bound file key").as_ref());
        plans.push((name, plan));
    }
    plans
}
pub fn take_lru_victims() -> Vec<(String, FlushPlan)> {
    victims(true)
}
pub fn take_all_dirty() -> Vec<(String, FlushPlan)> {
    victims(false)
}
pub fn restore_failed_flush(path: &str, plan: FlushPlan) {
    PATHS.lock().finish(path, &plan, false);
}
pub fn on_file_flushed_with_plan(path: &str, plan: FlushPlan, final_disk_size: u64, inode: u32) {
    let mut p = PATHS.lock();
    let fresh = plan.start_clean_gen == wvm_cache_generation().value;
    if p.finish(path, &plan, true) && fresh && !p.active.contains(&plan.key) {
        if plan.final_size != Some(final_disk_size) {
            wvm_invalidate(plan.key, false);
        }
        wvm_put_stat(
            plan.key,
            FileStat {
                key: plan.key,
                size: final_disk_size,
                inode,
                kind: 1,
                ..Default::default()
            },
            wvm_cache_generation().extra,
        );
    }
}
pub fn execute_flush(
    path: &str,
    plan: FlushPlan,
    mut apply: impl FnMut(&FlushPlan) -> Option<(u64, u32)>,
) -> bool {
    {
        let p = PATHS.lock();
        if plan.start_clean_gen == 0
            || p.keys.get(path) != Some(&plan.key)
            || meta(plan.key, true).ticket != plan.start_clean_gen
        {
            return false;
        }
    }
    if let Some((size, inode)) = apply(&plan) {
        on_file_flushed_with_plan(path, plan, size, inode);
        true
    } else {
        restore_failed_flush(path, plan);
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn rejected_ticket_never_authorizes_direct_io() {
        let path = "/test_rejected";
        stage_write(path, 0, b"x", 0);
        let plan = take_flush(path).unwrap();
        let blocked = take_flush(path).unwrap();
        assert!(!execute_flush(path, blocked, |_| panic!("rejected ticket")));
        restore_failed_flush(path, plan);
        discard(path);
    }

    #[test]
    fn failed_flush_preserves_newer_truncate_and_write_for_retry() {
        let path = "/test_retry/deferred";
        assert_eq!(try_stage_write(path, 0, b"old-data", 0), Some(false));
        let plan = take_flush(path).unwrap();
        let plan_ticket = plan.start_clean_gen;
        assert!(!execute_flush(path, plan, |_| {
            truncate(path, 3);
            assert_eq!(try_stage_write(path, 1, b"XY", 3), Some(false));
            let blocked = take_flush(path).unwrap();
            assert!(!execute_flush(path, blocked, |_| panic!(
                "concurrent flush"
            )));
            assert!(is_flushing_path(path));
            None
        }));
        assert!(!is_flushing_path(path));
        let retry = take_flush(path).unwrap();
        assert_ne!(retry.start_clean_gen, plan_ticket);
        assert_eq!(retry.pre_truncate, Some(3));
        assert_eq!(retry.final_size, Some(3));
        assert_eq!(retry.runs, vec![(0, b"oXY".to_vec())]);
        assert!(execute_flush(path, retry, |_| Some((3, 1))));
        assert!(!has_pending_write(path));
        discard(path);
    }

    #[test]
    fn coalesces_adjacent_and_overlapping_writes() {
        assert!(!stage_write("/db/a", 0, b"hello ", 0));
        assert!(!stage_write("/db/a", 6, b"world", 6));
        assert!(!stage_write("/db/a", 3, b"LO_W", 11));
        assert_eq!(effective_size("/db/a", 0), 11);
        let mut out = [0u8; 11];
        assert!(try_read_exact("/db/a", 0, &mut out));
        assert_eq!(&out, b"helLO_World");
        let plan = take_flush("/db/a").expect("dirty plan");
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].0, 0);
        assert_eq!(plan.runs[0].1, b"helLO_World");
        assert_eq!(dirty_stats().1, 0);
        restore_failed_flush("/db/a", plan);
        discard("/db/a");
    }

    #[test]
    fn overlay_merges_sparse_dirty_extents_over_disk() {
        stage_write("/db/b", 4, b"ABCD", 16);
        stage_write("/db/b", 12, b"XY", 16);
        let mut buf = *b"0123456789abcdef";
        assert!(!try_read_exact("/db/b", 0, &mut buf));
        overlay_read("/db/b", 0, &mut buf);
        assert_eq!(&buf, b"0123ABCD89abXYef");
        discard("/db/b");
    }

    #[test]
    fn truncate_trims_dirty_and_sets_disk_limit() {
        stage_write("/db/c", 0, b"0123456789", 10);
        truncate("/db/c", 5);
        assert_eq!(effective_size("/db/c", 100), 5);
        assert_eq!(read_meta("/db/c").disk_valid_limit, Some(5));
        stage_write("/db/c", 5, b"ZZZZ", 5);
        assert_eq!(effective_size("/db/c", 100), 9);
        assert_eq!(read_meta("/db/c").disk_valid_limit, Some(5));
        let plan = take_flush("/db/c").expect("plan");
        assert_eq!(plan.pre_truncate, Some(5));
        assert_eq!(plan.runs.len(), 1);
        assert_eq!(plan.runs[0].1, b"01234ZZZZ");
        assert_eq!(plan.final_size, Some(9));
        restore_failed_flush("/db/c", plan);
        discard("/db/c");
    }

    #[test]
    fn discard_drops_dirty_without_flush() {
        stage_write("/db/tmp", 0, b"journal", 0);
        assert_eq!(dirty_stats().1, 7);
        discard("/db/tmp");
        assert_eq!(dirty_stats().1, 0);
        assert!(take_flush("/db/tmp").is_none());
    }

    #[test]
    fn rename_moves_dirty_entry_without_flush() {
        stage_write("/db/wal_old", 0, b"wal-bytes", 0);
        stage_write("/db/wal_new", 0, b"stale", 0);
        rename_entry("/db/wal_old", "/db/wal_new", false);
        assert!(take_flush("/db/wal_old").is_none());
        let mut out = [0u8; 9];
        assert!(try_read_exact("/db/wal_new", 0, &mut out));
        assert_eq!(&out, b"wal-bytes");
        assert_eq!(dirty_stats().1, 9);
        discard("/db/wal_new");
    }

    #[test]
    fn clean_cache_serves_hits_and_invalidates_on_write_and_truncate() {
        let path = "/test_clean/file1.rs";
        discard(path);
        let clean_epoch = clean_generation();
        put_clean_if_gen(path, Arc::new(b"fn main() {}".to_vec()), clean_epoch);
        let (got, hit_gen) = try_get_clean(path).expect("clean hit");
        assert_eq!(got.as_slice(), b"fn main() {}");
        assert_eq!(hit_gen, clean_epoch);

        // Writing invalidates clean cache and bumps clean_generation.
        let _ = stage_write(path, 0, b"FN", 12);
        assert!(try_get_clean(path).is_none());
        assert_ne!(clean_generation(), clean_epoch);
        // Inserting with stale generation or while dirty must be refused.
        put_clean_if_gen(path, Arc::new(b"stale".to_vec()), clean_epoch);
        put_clean_if_gen(path, Arc::new(b"stale".to_vec()), clean_generation());
        assert!(try_get_clean(path).is_none());

        // After flush/discard, clean cache can repopulate cleanly.
        discard(path);
        let gen2 = clean_generation();
        put_clean_if_gen(path, Arc::new(b"fresh".to_vec()), gen2);
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"fresh");

        // Truncate invalidates clean
        truncate(path, 2);
        assert!(try_get_clean(path).is_none());
        discard(path);
    }

    #[test]
    fn dir_cache_populates_child_stats_and_authoritative_negatives() {
        let dir = "/test_dir_cache/proj";
        on_rmdir(dir);
        let meta_gen = fs_meta_generation();
        let entries = Arc::new(vec![
            CachedDirEntry {
                times: [0; 3],
                name: String::from("."),
                is_dir: true,
                size: 4096,
                inode: 10,
            },
            CachedDirEntry {
                times: [0; 3],
                name: String::from("lib.rs"),
                is_dir: false,
                size: 420,
                inode: 11,
            },
            CachedDirEntry {
                times: [0; 3],
                name: String::from("SubDir"),
                is_dir: true,
                size: 4096,
                inode: 12,
            },
        ]);
        put_dir_and_child_stats(dir, entries, meta_gen);

        // Exact child stat hit (with propagated inode).
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/lib.rs"),
            Some(StatLookup::Present {
                resolved: Arc::<str>::from("/test_dir_cache/proj/lib.rs"),
                stat: CachedStat {
                    kind: CachedFileKind::Regular,
                    size: 420,
                    inode: 11,
                },
            })
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/lib.rs"),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Regular,
                size: 420,
                inode: 11,
            }))
        );
        // Case-insensitive lookup resolves through cached parent directory.
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/SUBDIR"),
            Some(StatLookup::Present {
                resolved: Arc::<str>::from("/test_dir_cache/proj/SubDir"),
                stat: CachedStat {
                    kind: CachedFileKind::Directory,
                    size: 4096,
                    inode: 12,
                },
            })
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/SUBDIR"),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Directory,
                size: 4096,
                inode: 12,
            }))
        );
        // Missing ignore file in cached directory is an authoritative NotFound.
        assert_eq!(
            lookup_stat("/test_dir_cache/proj/.gitignore"),
            Some(StatLookup::NotFound)
        );
        assert_eq!(
            lookup_stat_meta("/test_dir_cache/proj/.gitignore"),
            Some(StatMetaLookup::NotFound)
        );

        // Creating a new file invalidates parent dir cache & negative lookups.
        on_file_created("/test_dir_cache/proj/.gitignore");
        assert!(get_dir(dir).is_none());
        assert_eq!(lookup_stat("/test_dir_cache/proj/.gitignore"), None);
        assert_eq!(lookup_stat_meta("/test_dir_cache/proj/.gitignore"), None);
    }

    #[test]
    fn dir_rename_invalidates_descendant_clean_stat_and_dir_entries() {
        let file = "/test_rename_tree/old/sub/a.txt";
        let sub = "/test_rename_tree/old/sub";
        let meta_gen = fs_meta_generation();
        let clean_gen = clean_generation();
        put_clean_if_gen(file, Arc::new(b"abc".to_vec()), clean_gen);
        put_stat_present(
            file,
            file,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 3,
                inode: 42,
            },
            meta_gen,
        );
        put_dir_and_child_stats(
            sub,
            Arc::new(vec![CachedDirEntry {
                times: [0; 3],
                name: String::from("a.txt"),
                is_dir: false,
                size: 3,
                inode: 42,
            }]),
            meta_gen,
        );
        assert!(try_get_clean(file).is_some());
        assert!(get_dir(sub).is_some());

        rename_entry("/test_rename_tree/old", "/test_rename_tree/new", true);
        assert!(try_get_clean(file).is_none());
        assert!(get_dir(sub).is_none());
        assert_eq!(lookup_stat(file), None);
    }

    #[test]
    fn parent_dir_and_join_child_handle_root_and_nested_paths() {
        assert_eq!(parent_dir("/"), "/");
        assert_eq!(parent_dir("/foo"), "/");
        assert_eq!(parent_dir("/foo/bar"), "/foo");
        assert_eq!(parent_dir("/foo/bar/"), "/foo");
        assert_eq!(join_child_path("/", "a"), "/a");
        assert_eq!(join_child_path("/foo", "bar"), "/foo/bar");
    }

    #[test]
    fn sharded_dirty_rename_and_effective_size_child_preserve_coherency() {
        let src = "/test_sharded_dirty/src_a.db";
        let dst = "/test_sharded_dirty/dst_b.db";
        discard(src);
        discard(dst);

        let _ = stage_write(src, 0, b"sqlite-page", 0);
        assert_eq!(
            effective_size_child("/test_sharded_dirty", "src_a.db", 0),
            11
        );
        rename_entry(src, dst, false);
        assert!(!has_dirty_path(src));
        assert!(has_dirty_path(dst));
        assert_eq!(
            effective_size_child("/test_sharded_dirty", "dst_b.db", 0),
            11
        );
        let mut buf = [0u8; 11];
        assert!(try_read_exact(dst, 0, &mut buf));
        assert_eq!(&buf, b"sqlite-page");
        discard(dst);
        assert!(!has_dirty_path(dst));
    }

    #[test]
    fn inflight_flush_blocks_clean_reads_and_stale_insertions_until_complete() {
        let path = "/test_inflight/db.sqlite";
        discard(path);
        let gen0 = clean_generation();
        put_clean_if_gen(path, Arc::new(b"old-data".to_vec()), gen0);
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"old-data");

        let _ = stage_write(path, 0, b"NEW-DATA", 8);
        let plan = take_flush(path).expect("flush plan");
        assert!(is_flushing_path(path));
        // While flushing, clean lookups and stale insertions must be rejected.
        assert!(try_get_clean(path).is_none());
        let mid_gen = clean_generation();
        put_clean_if_gen(path, Arc::new(b"stale-disk".to_vec()), mid_gen);
        assert!(try_get_clean(path).is_none());
        let mut tmp = [0u8; 8];
        assert!(try_read_dirty_from_clean_base(path, 0, &mut tmp).is_none());

        on_file_flushed_with_plan(path, plan, 8, 4242);
        assert!(!is_flushing_path(path));
        assert_eq!(try_get_clean(path).unwrap().0.as_slice(), b"NEW-DATA");
        assert_eq!(
            lookup_stat_meta(path),
            Some(StatMetaLookup::Present(CachedStat {
                kind: CachedFileKind::Regular,
                size: 8,
                inode: 4242,
            }))
        );
        discard(path);
    }

    #[test]
    fn directory_rename_relocates_dirty_children_across_shards() {
        let old_dir = "/test_dir_rename_old";
        let new_dir = "/test_dir_rename_new";
        let old_a = "/test_dir_rename_old/sub/a.bin";
        let old_b = "/test_dir_rename_old/b.bin";
        let new_a = "/test_dir_rename_new/sub/a.bin";
        let new_b = "/test_dir_rename_new/b.bin";
        discard(old_a);
        discard(old_b);
        discard(new_a);
        discard(new_b);

        let _ = stage_write(old_a, 0, b"alpha123", 0);
        let _ = stage_write(old_b, 4, b"beta", 4);
        assert!(has_pending_write(old_a));
        assert!(has_pending_write(old_b));

        rename_entry(old_dir, new_dir, true);

        assert!(!has_pending_write(old_a));
        assert!(!has_pending_write(old_b));
        assert!(has_pending_write(new_a));
        assert!(has_pending_write(new_b));
        let mut buf_a = [0u8; 8];
        assert!(try_read_exact(new_a, 0, &mut buf_a));
        assert_eq!(&buf_a, b"alpha123");
        let mut buf_b = [0u8; 4];
        assert!(try_read_exact(new_b, 4, &mut buf_b));
        assert_eq!(&buf_b, b"beta");

        discard(new_a);
        discard(new_b);
    }

    #[test]
    fn write_and_truncate_invalidate_mixed_case_stat_aliases() {
        let exact = "/test_alias/DataFile.Bin";
        let alias = "/test_alias/datafile.bin";
        discard(exact);
        let meta_gen = fs_meta_generation();
        put_stat_present(
            alias,
            exact,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 4,
                inode: 77,
            },
            meta_gen,
        );
        assert!(lookup_stat(alias).is_some());

        let _ = stage_write(exact, 0, b"01234567", 4);
        assert_eq!(lookup_stat(alias), None);
        assert_eq!(lookup_stat(exact), None);

        let meta_gen2 = fs_meta_generation();
        put_stat_present(
            alias,
            exact,
            CachedStat {
                kind: CachedFileKind::Regular,
                size: 8,
                inode: 77,
            },
            meta_gen2,
        );
        assert!(lookup_stat(alias).is_some());
        truncate(exact, 2);
        assert_eq!(lookup_stat(alias), None);
        discard(exact);
    }

    #[test]
    fn coalesce_dirty_runs_caps_single_run_to_one_mib() {
        let path = "/db/large";
        let chunk = 256 * 1024usize;
        for i in 0..10usize {
            stage_write(path, (i * chunk) as u64, &vec![i as u8; chunk], 0);
        }
        let plan = take_flush(path).unwrap();
        let runs = &plan.runs;
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].0, 0);
        assert_eq!(runs[0].1.len(), 1024 * 1024);
        assert_eq!(runs[1].0, 1024 * 1024);
        assert_eq!(runs[1].1.len(), 1024 * 1024);
        assert_eq!(runs[2].0, 2 * 1024 * 1024);
        assert_eq!(runs[2].1.len(), 512 * 1024);
        restore_failed_flush("/db/large", plan);
        discard("/db/large");
    }
}
