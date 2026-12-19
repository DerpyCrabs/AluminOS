#![forbid(unsafe_code)]
//! Kernel context for the inode cache. Mask interrupts before selecting
//! a CPU or entering a shard, including when releasing a borrowed view.
extern crate alloc;

use alloc::{boxed::Box, collections::BTreeMap, sync::Arc, vec::Vec};
#[allow(unused)]
pub use aluminos_filesystem::page_cache::{
    DEFAULT_CLEAN_LIMIT, DEFAULT_DIRTY_EXPIRE_NS, DEFAULT_HARD_LIMIT, DEFAULT_PER_INODE_PASS_BYTES,
    DEFAULT_WRITEBACK_INTERVAL_NS, FOLIO_BYTES, FileCacheShard, FolioBytes, InodeKey,
    InodeStatOverlay, NUM_SHARDS, Policy, ReadResult, WritebackPlan, is_virtual_inode,
};
use aluminos_filesystem::{Error as FsError, fc_ffi as fc, folio_pool::PageBlock};

pub use aluminos_filesystem::page_cache::Drain;
use spin::{Mutex, Once};

pub const ROOT_MOUNT: u64 = 1;

struct Kernel;

#[cfg(not(test))]
struct Frame(aluminos_block::DmaPageSpan);

#[cfg(not(test))]
impl PageBlock for Frame {
    fn phys_addr(&self) -> u64 {
        self.0.phys_addr()
    }
    fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
    fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.0.as_bytes_mut()
    }
}

static CACHE: Once<fc::Cache<Kernel>> = Once::new();
// Only host Arc identities and outstanding completion tickets live here.
// Inode lookup, dirty ranges, scheduling and eviction belong to the cache.
static HEAP_VIEWS: Mutex<BTreeMap<usize, alloc::sync::Weak<Vec<u8>>>> = Mutex::new(BTreeMap::new());
static TICKETS: Mutex<BTreeMap<InodeKey, fc::Ticket<'static, Kernel>>> =
    Mutex::new(BTreeMap::new());

impl fc::Host for Kernel {
    #[cfg(not(test))]
    fn guard(&self) -> impl Sized {
        crate::arch::runtime::LocalMask::new()
    }

    fn acquire(&self, pages: usize, _align: usize) -> Option<Box<dyn PageBlock>> {
        #[cfg(not(test))]
        {
            let sectors = u32::try_from(pages.checked_mul(8)?).ok()?;
            Some(Box::new(Frame(crate::folio_pool::try_alloc_dma_span(
                sectors,
            )?)))
        }
        #[cfg(test)]
        {
            let _ = pages;
            None
        }
    }

    fn complete(&self, key: InodeKey, size: Option<u64>, generation: u64) {
        crate::vfs_cache::on_writeback_complete(key.mount, key.inode, size, generation);
    }

    fn remember(&self, token: usize, bytes: &Arc<Vec<u8>>) {
        HEAP_VIEWS.lock().insert(token, Arc::downgrade(bytes));
    }

    fn lookup(&self, token: usize) -> Option<Arc<Vec<u8>>> {
        HEAP_VIEWS.lock().get(&token)?.upgrade()
    }

    fn forget(&self, token: usize) {
        HEAP_VIEWS.lock().remove(&token);
    }
}

fn ram() -> usize {
    crate::folio_pool::physical_memory_bytes().unwrap_or_default() as usize
}

#[inline]
fn with_cache<R>(f: impl FnOnce(&'static fc::Cache<Kernel>, usize) -> R) -> R {
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    #[cfg(not(test))]
    let cpu = crate::arch::runtime::current_cpu_index().unwrap_or(0);
    #[cfg(test)]
    let cpu = 0;
    f(
        CACHE.call_once(|| fc::Cache::new(Kernel, crate::HEAP.capacity_bytes(), ram())),
        cpu,
    )
}

fn refresh(cache: &fc::Cache<Kernel>) {
    cache.memory(
        crate::HEAP.capacity_bytes(),
        crate::HEAP.used_bytes(),
        ram(),
    );
}

fn publish(ticket: fc::Ticket<'static, Kernel>) -> WritebackPlan {
    let plan = ticket.plan();
    let previous = TICKETS.lock().insert(plan.key, ticket);
    assert!(previous.is_none(), "duplicate inode writeback");
    plan
}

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

pub fn rekey_inode(old_key: InodeKey, new_key: InodeKey, ext4_gen: u32) {
    with_cache(|c, cpu| c.rekey(cpu, old_key, new_key, ext4_gen))
}

#[inline]
pub fn clean_invalidation_epoch_for(key: InodeKey) -> u64 {
    with_cache(|c, _| c.epoch(key))
}

#[inline]
pub fn stats() -> Stats {
    let s = with_cache(|c, _| c.stats());
    Stats {
        clean_hits: s.clean_hits,
        dirty_hits: s.dirty_hits,
        misses: s.misses,
        writeback_plans: s.plans as u64,
        writeback_bytes: s.written as u64,
        dirty_bytes: s.dirty,
        clean_bytes: s.clean,
    }
}

#[inline]
pub fn policy() -> Policy {
    with_cache(|c, _| {
        refresh(c);
        c.policy()
    })
}

#[inline]
pub fn dirty_bytes() -> usize {
    with_cache(|c, _| c.pressure().bytes)
}

#[inline]
pub fn has_any_dirty() -> bool {
    with_cache(|c, _| c.pressure().dirty)
}

#[inline]
pub fn has_any_pending() -> bool {
    with_cache(|c, _| c.pressure().pending)
}

#[inline]
pub fn bg_writeback_needed() -> bool {
    with_cache(|c, _| c.pressure().background)
}

#[inline]
pub fn needs_throttle() -> bool {
    with_cache(|c, _| c.pressure().throttle)
}

pub fn has_failed_writeback(mount: u64) -> bool {
    with_cache(|c, _| c.needed(mount, 0, true))
}

pub fn should_background_writeback(now_ns: u64) -> bool {
    with_cache(|c, _| c.needed(0, now_ns, false))
}

pub fn reclaim_clean_pages(target_bytes: usize) -> usize {
    if target_bytes == 0 || CACHE.get().is_none() {
        return 0;
    }
    with_cache(|c, cpu| {
        let reclaimed = c.reclaim(cpu, target_bytes);
        c.drain_pool(true);
        reclaimed
    })
}

#[allow(dead_code)]
pub fn on_open(key: InodeKey) {
    with_cache(|c, cpu| {
        c.open(cpu, key, None, true);
    })
}

#[allow(dead_code)]
pub fn on_open_with_gen(key: InodeKey, ext4_gen: Option<u32>) {
    let _ = on_open_with_gen_errseq(key, ext4_gen);
}

pub fn on_open_with_gen_errseq(key: InodeKey, ext4_gen: Option<u32>) -> u32 {
    with_cache(|c, cpu| c.open(cpu, key, ext4_gen, false))
}

pub fn seed_known_size(key: InodeKey, disk_size: u64) {
    with_cache(|c, cpu| c.change(cpu, key, fc::SEED, disk_size, 0))
}

pub fn on_close(key: InodeKey) -> bool {
    with_cache(|c, cpu| c.close(cpu, key))
}

pub fn has_open_handles(key: InodeKey) -> bool {
    with_cache(|c, _| c.state(key, 0).handles != 0)
}

pub fn inode_generation(key: InodeKey) -> u64 {
    with_cache(|c, _| c.state(key, 0).generation)
}

#[inline]
pub fn shard_seq(shard: usize) -> u64 {
    with_cache(|c, _| c.sequence(shard))
}

pub fn stat_overlay(key: InodeKey) -> InodeStatOverlay {
    with_cache(|c, _| c.overlay(key))
}

pub fn stat_overlay_prefix_and_try_open(
    key: InodeKey,
    disk_size: u64,
    ext4_gen: Option<u32>,
    expected_fc_gen: Option<u64>,
) -> (InodeStatOverlay, bool, Option<u32>) {
    with_cache(|c, _| c.try_open(key, disk_size, ext4_gen, expected_fc_gen))
}

pub fn known_logical_size(key: InodeKey) -> Option<u64> {
    with_cache(|c, _| c.known_size(key))
}

pub fn effective_size(key: InodeKey, disk_size: u64) -> u64 {
    known_logical_size(key).unwrap_or(disk_size)
}

pub fn is_dirty(key: InodeKey) -> bool {
    with_cache(|c, _| c.state(key, 0).dirty)
}

pub fn is_writeback_in_flight(key: InodeKey) -> bool {
    with_cache(|c, _| c.state(key, 0).flight)
}

#[allow(dead_code)]
pub fn has_prefix_cached(key: InodeKey, size: u64) -> bool {
    with_cache(|c, _| c.state(key, size).cached)
}

pub fn try_read(key: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
    with_cache(|c, cpu| c.read(cpu, key, offset, dst))
}

pub fn finish_read_miss(
    key: InodeKey,
    offset: u64,
    dst: &mut [u8],
    disk_got: usize,
    expected_gen: u64,
) -> (usize, bool) {
    with_cache(|c, _| c.finish_read(key, offset, dst, disk_got, expected_gen))
}

pub fn try_get_whole_clean(key: InodeKey) -> Option<(Arc<Vec<u8>>, u64)> {
    with_cache(|c, cpu| {
        let pin = c.get(cpu, key, 0, true)?;
        Some((pin.shared()?, pin.generation()))
    })
}

#[allow(dead_code)]
pub fn try_get_clean_folio(key: InodeKey, folio_idx: u64) -> Option<(FolioBytes, u64)> {
    with_cache(|c, cpu| {
        let pin = c.get(cpu, key, folio_idx, false)?;
        let generation = pin.generation();
        Some((pin.into_bytes(), generation))
    })
}

pub fn try_get_clean_folios_batch(
    key: InodeKey,
    start_idx: u64,
    out: &mut [Option<FolioBytes>],
) -> usize {
    with_cache(|c, cpu| c.get_batch(cpu, key, start_idx, out))
}

pub fn put_whole_clean_if_gen(key: InodeKey, bytes: Arc<Vec<u8>>, expected_gen: u64) {
    with_cache(|c, cpu| {
        refresh(c);
        c.put(cpu, key, 0, true, expected_gen, FolioBytes::Heap(bytes));
    })
}

pub fn put_clean_folio_if_gen(
    key: InodeKey,
    folio_idx: u64,
    bytes: Arc<Vec<u8>>,
    expected_gen: u64,
) {
    put_clean_folio_bytes_if_gen(key, folio_idx, FolioBytes::Heap(bytes), expected_gen)
}

pub fn put_clean_folio_bytes_if_gen(
    key: InodeKey,
    folio_idx: u64,
    bytes: FolioBytes,
    expected_gen: u64,
) {
    with_cache(|c, cpu| {
        if matches!(bytes, FolioBytes::Heap(_)) {
            refresh(c);
        }
        c.put(cpu, key, folio_idx, false, expected_gen, bytes);
    })
}

pub fn put_clean_folios_batch_if_gen(
    key: InodeKey,
    start_folio_idx: u64,
    folios: &mut [Option<FolioBytes>],
    expected_gen: u64,
) -> usize {
    with_cache(|c, cpu| c.put_batch(cpu, key, start_folio_idx, expected_gen, folios))
}

#[allow(dead_code)]
pub fn stage_write(key: InodeKey, offset: u64, data: &[u8], disk_size: Option<u64>, now_ns: u64) {
    let _ = stage_write_timed(key, offset, data, disk_size, now_ns, 0, 0);
}

pub fn stage_write_timed(
    key: InodeKey,
    offset: u64,
    data: &[u8],
    disk_size: Option<u64>,
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
) -> bool {
    let w = fc::Write {
        mode: fc::POSITIONAL,
        offset,
        disk_size: disk_size.unwrap_or_default(),
        limit: u64::MAX,
        now: now_ns,
        secs: mtime_secs,
        nanos: mtime_nanos,
    };
    let r = with_cache(|c, cpu| c.write(cpu, key, w, data));
    assert!(r.ok, "file cache write allocation");
    r.wake
}

pub fn stage_write_if_known(
    key: InodeKey,
    offset: u64,
    data: &[u8],
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
) -> Option<bool> {
    let w = fc::Write {
        mode: fc::IF_KNOWN,
        offset,
        disk_size: 0,
        limit: u64::MAX,
        now: now_ns,
        secs: mtime_secs,
        nanos: mtime_nanos,
    };
    let r = with_cache(|c, cpu| c.write(cpu, key, w, data));
    r.ok.then_some(r.wake)
}

pub fn stage_append(
    key: InodeKey,
    data: &[u8],
    disk_size: u64,
    now_ns: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    max_file_size: u64,
) -> Option<(u64, bool)> {
    let w = fc::Write {
        mode: fc::APPEND,
        offset: 0,
        disk_size,
        limit: max_file_size,
        now: now_ns,
        secs: mtime_secs,
        nanos: mtime_nanos,
    };
    let r = with_cache(|c, cpu| c.write(cpu, key, w, data));
    r.ok.then_some((r.next, r.wake))
}

pub fn truncate(key: InodeKey, new_size: u64, now_ns: u64) {
    with_cache(|c, cpu| c.change(cpu, key, fc::TRUNCATE, new_size, now_ns))
}

pub fn trim_dirty_tail(key: InodeKey, new_size: u64) {
    with_cache(|c, cpu| c.change(cpu, key, fc::TRIM, new_size, 0))
}

pub fn mark_unlinked(key: InodeKey) {
    with_cache(|c, cpu| c.change(cpu, key, fc::UNLINK, 0, 0))
}

pub fn is_unlinked(key: InodeKey) -> bool {
    with_cache(|c, _| c.state(key, 0).unlinked)
}

pub fn mark_unlinked_if_gen(key: InodeKey, expected_gen: u32) {
    with_cache(|c, cpu| c.change(cpu, key, fc::UNLINK_GEN, expected_gen as u64, 0))
}

pub fn discard(key: InodeKey) {
    with_cache(|c, cpu| c.change(cpu, key, fc::DISCARD, 0, 0))
}

pub fn discard_for_new_inode(key: InodeKey, ext4_gen: u32) {
    with_cache(|c, cpu| c.change(cpu, key, fc::NEW_INODE, ext4_gen as u64, 0))
}

#[allow(dead_code)]
pub fn on_write_through(key: InodeKey, offset: u64, len: usize) {
    with_cache(|c, cpu| c.change(cpu, key, fc::THROUGH, offset, len as u64))
}

pub fn take_inode_plan(key: InodeKey) -> Option<WritebackPlan> {
    match drain_step(key) {
        Drain::Flush(plan) => Some(plan),
        _ => None,
    }
}

pub fn drain_step(key: InodeKey) -> Drain {
    with_cache(|c, cpu| match c.step(cpu, key) {
        fc::Step::Clean => Drain::Clean,
        fc::Step::Orphan => Drain::Orphan,
        fc::Step::Wait => Drain::Wait,
        fc::Step::Flush(ticket) => Drain::Flush(publish(ticket)),
    })
}

#[allow(dead_code)]
pub fn take_next_writeback_plan(mount: u64, now_ns: u64, force_all: bool) -> Option<WritebackPlan> {
    take_eligible_plans(mount, now_ns, force_all, 1, policy().per_inode_pass_bytes)
        .into_iter()
        .next()
}

pub fn take_eligible_plans(
    mount: u64,
    now_ns: u64,
    force_all: bool,
    max_plans: usize,
    max_bytes: usize,
) -> Vec<WritebackPlan> {
    with_cache(|c, cpu| {
        c.batch(cpu, mount, now_ns, force_all, max_plans, max_bytes)
            .into_iter()
            .map(publish)
            .collect()
    })
}

pub fn finish_writeback(key: InodeKey, result: Result<(), FsError>) {
    with_cache(|_, cpu| {
        let ticket = TICKETS.lock().remove(&key);
        if let Some(ticket) = ticket {
            ticket.finish(cpu, result);
        }
    })
}

pub fn finish_writeback_and_recycle(
    key: InodeKey,
    result: Result<(), FsError>,
    runs: Vec<(u64, FolioBytes)>,
) {
    drop(runs);
    finish_writeback(key, result);
}

#[allow(dead_code)]
pub fn errseq_snapshot(key: InodeKey) -> u32 {
    with_cache(|c, _| c.state(key, 0).errseq)
}

pub fn check_errseq(key: InodeKey, seen: u32) -> Option<(u32, FsError)> {
    with_cache(|c, _| c.check_errseq(key, seen))
}

#[cfg(test)]
mod tests {
    #[test]
    fn shared_views_and_batch_ownership() {
        use super::*;
        let key = InodeKey::new(10001, 42);
        let bytes = Arc::new(alloc::vec![4, 5, 6]);
        put_whole_clean_if_gen(key, bytes.clone(), 0);
        let (whole, generation) = try_get_whole_clean(key).unwrap();
        assert!(Arc::ptr_eq(&whole, &bytes));
        let mut inputs = [Some(FolioBytes::Heap(bytes.clone())), None];
        assert_eq!(
            put_clean_folios_batch_if_gen(key, 0, &mut inputs, generation),
            1
        );
        assert!(inputs[0].is_none());
        let mut out = [None, None];
        assert_eq!(try_get_clean_folios_batch(key, 0, &mut out), 1);
        discard(key);
        assert!(try_get_whole_clean(key).is_none());
        let Some(FolioBytes::Heap(folio)) = out[0].take() else {
            panic!()
        };
        assert!(Arc::ptr_eq(&folio, &bytes));
        assert_eq!(Arc::strong_count(&bytes), 3);
    }

    #[test]
    fn truncate_only_and_failed_batch_complete_by_inode() {
        use super::*;
        let key = InodeKey::new(10002, 43);
        on_open_with_gen(key, Some(17));
        truncate(key, 0, 100);
        let plan = take_inode_plan(key).unwrap();
        assert_eq!(plan.pre_truncate, Some(0));
        assert!(plan.runs.is_empty());
        finish_writeback(plan.key, Ok(()));
        assert!(!is_writeback_in_flight(key));
        stage_write(key, 0, b"pending", Some(0), 200);
        let mut plans = take_eligible_plans(key.mount, 201, true, 4, 4096);
        assert_eq!(plans.len(), 1);
        let p = plans.pop().unwrap();
        assert_eq!(p.ext4_gen, Some(17));
        let retained = p.runs[0].1.clone();
        finish_writeback_and_recycle(p.key, Err(FsError::NoSpace), p.runs);
        assert_eq!(check_errseq(key, 0), Some((1, FsError::NoSpace)));
        assert!(has_failed_writeback(key.mount));
        let retry = take_inode_plan(key).unwrap();
        finish_writeback_and_recycle(key, Ok(()), retry.runs);
        assert_eq!(retained.as_slice(), b"pending");
        assert!(!is_dirty(key));
        on_close(key);
        discard(key);
    }
}
