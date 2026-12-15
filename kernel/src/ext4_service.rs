#![forbid(unsafe_code)]
//! Fixed-home ext4 service. Device ownership stays here through task shutdown;
//! clients borrow only the channel, never the worker or its mounted session.
use crate::{acpi_host::BootstrapHost, ext4_channel::Channel};
use aluminos_block::BlockDevice;
use aluminos_acpi::host::Host;
use aluminos_ext4::{Error, ProgressState, mailbox::Worker, owner::Owner, service_progress::{Action, ReadyBurst}};
use aluminos_scheduler::{Thread, ThreadId};
use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicU64, Ordering};

// These callbacks are entered by the serialized filesystem owner. Its one
// in-flight batch is keyed by the non-wrapping ledger ID, never by JBD2's
// on-disk sequence. No guard survives a return to the device state machine.
#[allow(dead_code)]
pub(crate) mod transaction {
    use crate::derpl_bridge as core_fs;
    use aluminos_ext4::Error;

    struct Batch {
        tid: u64,
        lease: u64,
        pin: u64,
    }

    enum Allocation {
        Blocks(u64),
        Inode(u64),
    }

    struct WorkingSet {
        batch: Option<Batch>,
        groups: [Option<u32>; core_fs::EE_MAX_GROUPS],
        allocations: [Option<Allocation>; core_fs::EE_MAX_SLOTS],
    }

    static OWNER: spin::Mutex<WorkingSet> = spin::Mutex::new(WorkingSet {
        batch: None,
        groups: [None; core_fs::EE_MAX_GROUPS],
        allocations: [const { None }; core_fs::EE_MAX_SLOTS],
    });

    impl WorkingSet {
        fn reserve(&mut self, group: u32, first: u32, blocks: Option<u32>) -> Result<(), Error> {
            if self.batch.is_some() || core_fs::vj_read().aborted {
                return Err(Error::State);
            }
            let slot = self.groups.iter().position(|g| *g == Some(group))
                .or_else(|| self.groups.iter().position(Option::is_none))
                .ok_or(Error::Unsupported)?;
            let entry = self.allocations.iter_mut().find(|e| e.is_none()).ok_or(Error::Unsupported)?;
            let ticket = match blocks {
                Some(len) => core_fs::ee_alloc_blocks(slot as u32, first, len),
                None => core_fs::ee_alloc_inode(slot as u32, first),
            };
            if ticket == 0 {
                return Err(Error::Corrupt);
            }
            self.groups[slot] = Some(group);
            *entry = Some(if blocks.is_some() { Allocation::Blocks(ticket) } else { Allocation::Inode(ticket) });
            Ok(())
        }

        // Counts apply only to the reservation maps. The actual volume counters
        // continue to come from the checksummed ext4 metadata and its overlay.
        fn check_maps(&self) -> Result<(), Error> {
            for (slot, group) in self.groups.iter().enumerate() {
                if group.is_some() && !core_fs::ee_counts(slot as u32).valid {
                    return Err(Error::Corrupt);
                }
            }
            Ok(())
        }

        fn retire(&mut self) -> Result<(), Error> {
            for entry in &mut self.allocations {
                let retired = match entry {
                    Some(Allocation::Blocks(ticket)) => core_fs::ee_free_blocks(*ticket),
                    Some(Allocation::Inode(ticket)) => core_fs::ee_free_inode(*ticket),
                    None => continue,
                };
                if !retired {
                    return Err(Error::State);
                }
                *entry = None;
            }
            self.check_maps()?;
            self.groups = [None; core_fs::EE_MAX_GROUPS];
            clear_tree()
        }

        fn abort(&mut self) {
            core_fs::vj_io_failure();
            if let Some(batch) = &mut self.batch {
                if batch.lease != 0 && core_fs::vj_close(batch.tid, batch.lease) {
                    batch.lease = 0;
                }
                if batch.pin != 0 && core_fs::vj_quarantine(batch.tid, batch.pin, batch.tid) {
                    batch.pin = 0;
                }
            }
            // Keep the batch identity and indeterminate allocation tickets
            // quarantined. No local error path can authorize their reuse.
            let _ = clear_tree();
        }
    }

    pub(crate) fn reserve_blocks(group: u32, first: u32, len: u32) -> Result<(), Error> {
        OWNER.lock().reserve(group, first, Some(len))
    }

    pub(crate) fn reserve_inode(group: u32, index: u32) -> Result<(), Error> {
        OWNER.lock().reserve(group, index, None)
    }

    pub(crate) fn rollback_allocations() -> Result<(), Error> {
        let mut owner = OWNER.lock();
        if owner.batch.is_some() || core_fs::vj_read().aborted {
            return Err(Error::State);
        }
        owner.retire()
    }

    fn clear_tree() -> Result<(), Error> {
        if core_fs::ee_truncate(0) {
            let shape = core_fs::ee_validate_invariants();
            if shape.valid && shape.count == 0 {
                return Ok(());
            }
        }
        Err(Error::Corrupt)
    }

    /// Check a complete, ordered set of decoded ext4 mappings. The owner still
    /// validates disk node addresses and all retained leaves before any free.
    pub(crate) fn validate_extents(
        runs: &[(u64, u64, u64, bool)],
        keep: Option<u64>,
    ) -> Result<(), Error> {
        let owner = OWNER.lock();
        if owner.batch.is_some() || core_fs::vj_read().aborted {
            return Err(Error::State);
        }
        clear_tree()?;
        let result = check_tree(runs, keep);
        clear_tree()?;
        result
    }

    fn check_tree(runs: &[(u64, u64, u64, bool)], keep: Option<u64>) -> Result<(), Error> {
        if runs.len() > 16 {
            return Err(Error::Unsupported);
        }
        let mut end = 0;
        for &(logical, physical, len, unwritten) in runs {
            if logical < end || !core_fs::ee_insert_run(logical, physical, len, unwritten) {
                return Err(Error::Corrupt);
            }
            end = logical + len;
        }
        let shape = core_fs::ee_validate_invariants();
        if !shape.valid || shape.count as usize != runs.len() {
            return Err(Error::Corrupt);
        }
        // Coalesce representable neighbours before trimming. Never merge
        // across a hole, a physical discontinuity or an unwritten boundary.
        for &(logical, physical, len, unwritten) in runs.iter().skip(1) {
            let left = core_fs::ee_lookup(logical - 1);
            if left.len != 0 && left.physical + left.len == physical
                && left.unwritten == unwritten && left.len + len <= 32768 - u64::from(unwritten)
                && !core_fs::ee_merge_adjacent(left.logical)
            {
                return Err(Error::Corrupt);
            }
        }
        let limit = keep.unwrap_or(1 << 32);
        if let Some(cut) = keep {
            let hit = core_fs::ee_lookup(cut);
            // At full capacity truncate can trim the last retained run in place.
            if hit.len != 0 && hit.logical < cut && core_fs::ee_validate_invariants().count < 16
                && !core_fs::ee_split(cut)
            {
                return Err(Error::Corrupt);
            }
            if !core_fs::ee_truncate(cut) || core_fs::ee_lookup(cut).len != 0 {
                return Err(Error::Corrupt);
            }
        }
        for &(logical, physical, len, unwritten) in runs {
            let got = core_fs::ee_lookup(logical);
            if logical >= limit {
                if got.len != 0 { return Err(Error::Corrupt); }
            } else if got.len == 0 || got.logical > logical || got.unwritten != unwritten
                || got.physical + (logical - got.logical) != physical
                || got.logical + got.len < (logical + len).min(limit)
                || got.logical + got.len > limit
            {
                return Err(Error::Corrupt);
            }
        }
        core_fs::ee_validate_invariants().valid.then_some(()).ok_or(Error::Corrupt)
    }

    /// Called once for the admitted, immutable compound metadata batch, before
    /// issuing the first journal write. Deferred preparation has no such event.
    pub(crate) fn journal_begin() -> Result<u64, Error> {
        let mut owner = OWNER.lock();
        if owner.batch.is_some() { return Err(Error::State); }
        owner.check_maps()?;
        let tid = core_fs::vj_start();
        if tid == 0 { return Err(Error::State); }
        let lease = core_fs::vj_open(tid);
        let pin = if lease == 0 { 0 } else { core_fs::vj_dirty(tid, lease, tid) };
        owner.batch = Some(Batch { tid, lease, pin });
        if pin == 0 || !core_fs::vj_lock(tid) || !core_fs::vj_close(tid, lease) {
            owner.abort();
            return Err(Error::State);
        }
        owner.batch.as_mut().unwrap().lease = 0;
        if !core_fs::vj_begin_commit(tid) {
            owner.abort();
            return Err(Error::State);
        }
        Ok(tid)
    }

    pub(crate) fn journal_body_durable(tid: u64) -> Result<(), Error> {
        core_fs::vj_body_durable(tid).then_some(()).ok_or(Error::State)
    }

    pub(crate) fn journal_commit_durable(tid: u64) -> Result<(), Error> {
        let mut owner = OWNER.lock();
        if !core_fs::vj_commit_durable(tid) { return Err(Error::State); }
        owner.retire()
    }

    pub(crate) fn journal_checkpoint(tid: u64) -> Result<(), Error> {
        let mut owner = OWNER.lock();
        let batch = owner.batch.as_mut().ok_or(Error::State)?;
        if batch.tid != tid || !core_fs::vj_unpin(tid, batch.pin, tid) {
            return Err(Error::State);
        }
        batch.pin = 0;
        if !core_fs::vj_checkpoint(tid) {
            owner.abort();
            return Err(Error::State);
        }
        owner.batch = None;
        Ok(())
    }

    pub(crate) fn journal_abort() {
        OWNER.lock().abort();
    }

    pub(super) fn clean() -> bool {
        let owner = OWNER.lock();
        let journal = core_fs::vj_read();
        let tree = core_fs::ee_validate_invariants();
        !journal.aborted && journal.phase == 0 && journal.handles == 0 && journal.pins == 0
            && journal.running_tid == journal.checkpointed_tid && owner.batch.is_none()
            && owner.allocations.iter().all(Option::is_none) && tree.valid && tree.count == 0
    }
}

#[allow(unused_imports)]
pub(crate) use transaction::{
    journal_abort, journal_begin, journal_body_durable, journal_checkpoint, journal_commit_durable,
    reserve_blocks, reserve_inode, rollback_allocations, validate_extents,
};

// The index holds only the Rust identities needed to find opaque ledger
// tickets. References, dependencies, orphan state and claim serials live in
// DerpL. Lock order is index -> pending namespace. Neither spans an RPC.
mod namespace {
    use crate::{derpl_bridge as vj, file_cache::is_virtual_inode, vfs_cache};
    use aluminos_ext4::{Error, Metadata};
    use vfs_cache::{EntryKind, MaterializeStep, VfsPendingError};

    struct Binding {
        ticket: u64,
        pending_unlink: bool,
        virtual_ino: u32,
        real_ino: u32,
        generation: u32,
    }

    struct Index([Option<Binding>; 64]);
    static INDEX: spin::Mutex<Index> = spin::Mutex::new(Index([const { None }; 64]));

    impl Index {
        fn find(&self, ino: u32) -> Option<&Binding> {
            self.0.iter().flatten().find(|b| ino != 0 && (b.virtual_ino == ino || b.real_ino == ino))
        }

        fn track(&mut self, ino: u32, parent: u64, directory: bool, opened: bool) -> Option<u64> {
            let slot = self.0.iter_mut().find(|s| s.is_none())?;
            let ticket = vj::vj_track(ino, parent, directory, opened);
            if ticket == 0 { return None; }
            *slot = Some(Binding {
                ticket,
                pending_unlink: false,
                virtual_ino: if is_virtual_inode(ino) { ino } else { 0 },
                real_ino: if is_virtual_inode(ino) { 0 } else { ino },
                generation: 0,
            });
            Some(ticket)
        }

        fn unlink(&mut self, ticket: u64) {
            if let Some(binding) = self.0.iter_mut().flatten().find(|b| b.ticket == ticket) {
                binding.pending_unlink = true;
            }
            self.retire(ticket);
        }

        fn retire(&mut self, mut ticket: u64) {
            // An unlinked open child still pins its parent. Finish a delayed
            // directory removal when the last such child is reaped.
            while ticket != 0 {
                let Some(slot) = self.0.iter_mut().find(|s| s.as_ref().is_some_and(|b| b.ticket == ticket))
                    else { return; };
                if let Some(binding) = slot && binding.pending_unlink {
                    if !vj::vj_unlink(ticket) { return; }
                    binding.pending_unlink = false;
                }
                let node = vj::vj_inspect(ticket);
                if node.ticket == 0 || node.refs != 0 || node.claim != 0 { return; }
                let removed = if node.orphan {
                    vj::vj_reap(ticket)
                } else {
                    node.real_ino != 0 && vj::vj_forget(ticket)
                };
                if !removed { return; }
                *slot = None;
                ticket = node.parent;
            }
        }
    }

    pub(crate) struct NodeRef(u64);

    impl NodeRef {
        pub(crate) fn open(ino: u32, generation: u32) -> Result<Option<Self>, Error> {
            let _mask = crate::arch::runtime::LocalMask::new();
            let index = INDEX.lock();
            let Some(binding) = index.find(ino) else {
                // A stale virtual cache hit cannot acquire an untracked handle.
                return if is_virtual_inode(ino) { Err(Error::NotFound) } else { Ok(None) };
            };
            if !is_virtual_inode(ino) && binding.generation != generation { return Ok(None); }
            if !vj::vj_get(binding.ticket) { return Err(Error::NotFound); }
            Ok(Some(Self(binding.ticket)))
        }

        pub(crate) fn live_inode(&self) -> Option<u32> {
            let real = vj::vj_inspect(self.0).real_ino;
            (real != 0).then_some(real)
        }

        pub(crate) fn orphan(&self) -> bool {
            vj::vj_inspect(self.0).orphan
        }
    }

    #[allow(dead_code)]
    pub(crate) fn pinned_redirect(mount: u64, vino: u32) -> Option<u32> {
        if mount != super::ACTIVE_MOUNT.load(super::Ordering::Acquire) || !is_virtual_inode(vino) {
            return None;
        }
        let _mask = crate::arch::runtime::LocalMask::new();
        let index = INDEX.lock();
        let node = vj::vj_inspect(index.find(vino)?.ticket);
        (node.refs != 0 && !node.orphan && node.real_ino != 0).then_some(node.real_ino)
    }

    impl Drop for NodeRef {
        fn drop(&mut self) {
            let _mask = crate::arch::runtime::LocalMask::new();
            let mut index = INDEX.lock();
            if vj::vj_put(self.0) {
                index.retire(self.0);
            } else {
                vj::vj_io_failure();
            }
        }
    }

    // Reserve room for both identities before entering the cache creation
    // path. The provisional open pins the redirect through File adoption.
    pub(crate) fn create_virtual(
        mount: u64,
        parent: u32,
        name: &[u8],
        directory: bool,
        create: impl FnOnce() -> Option<Result<Metadata, VfsPendingError>>,
    ) -> Option<Result<(Metadata, Option<NodeRef>), VfsPendingError>> {
        let mut index = INDEX.lock();
        if vj::vj_read().aborted { return Some(Err(VfsPendingError::Denied)); }
        let parent = vfs_cache::resolve_live_inode(mount, parent);
        // Capacity pressure can send a new name to the disk path. Do not
        // bypass an existing deferred name when the ledger fills.
        if vfs_cache::lookup_virtual_child(mount, parent, name).is_some() {
            return Some(Err(VfsPendingError::AlreadyExists));
        }
        let parent_ticket = match index.find(parent) {
            Some(b) => b.ticket,
            None if is_virtual_inode(parent) => return None,
            None => index.track(parent, 0, true, false)?,
        };
        if index.0.iter().all(Option::is_some) {
            index.retire(parent_ticket);
            return None;
        }
        let meta = match create() {
            Some(Ok(meta)) => meta,
            Some(Err(error)) => {
                index.retire(parent_ticket);
                return Some(Err(error));
            }
            None => {
                index.retire(parent_ticket);
                return None;
            }
        };
        let Some(ticket) = index.track(meta.inode, parent_ticket, directory, !directory) else {
            vj::vj_io_failure();
            return Some(Err(VfsPendingError::CapacityFull));
        };
        Some(Ok((meta, (!directory).then(|| NodeRef(ticket)))))
    }

    pub(crate) fn remove_virtual(
        remove: impl FnOnce() -> Option<Result<vfs_cache::RemovedVirtual, VfsPendingError>>,
    ) -> Option<Result<vfs_cache::RemovedVirtual, VfsPendingError>> {
        let mut index = INDEX.lock();
        if vj::vj_read().aborted { return Some(Err(VfsPendingError::Denied)); }
        let result = remove();
        if let Some(Ok(removed)) = &result {
            if let Some(ticket) = index.find(removed.vino).map(|b| b.ticket) {
                index.unlink(ticket);
            } else {
                vj::vj_io_failure();
            }
        }
        result
    }

    pub(crate) fn discard_virtual(vino: u32) {
        let _mask = crate::arch::runtime::LocalMask::new();
        let mut index = INDEX.lock();
        if let Some(ticket) = index.find(vino).map(|b| b.ticket) {
            index.unlink(ticket);
        }
    }

    /// The channel alone has the owner's last-alias and generation proof.
    /// A removed directory entry or rename victim number is insufficient.
    #[allow(dead_code)]
    pub(crate) fn last_unlinked(mount: u64, inode: u32, generation: u32) {
        if mount != super::ACTIVE_MOUNT.load(super::Ordering::Acquire) { return; }
        let mut index = INDEX.lock();
        let ticket = if let Some(binding) = index.find(inode) {
            if binding.generation != generation { return; }
            binding.ticket
        } else {
            // Already-real files use one reference for the entire file-cache
            // overlay. The session independently owns disk orphan reclamation.
            let key = crate::file_cache::InodeKey::new(mount, inode);
            let opened = crate::file_cache::has_open_handles(key);
            let Some(ticket) = index.track(inode, 0, false, opened) else { return; };
            let binding = index.0.iter_mut().flatten().find(|b| b.ticket == ticket).unwrap();
            binding.generation = generation;
            ticket
        };
        index.unlink(ticket);
    }

    pub(crate) fn release_overlay(inode: u32, generation: u32) {
        let mut index = INDEX.lock();
        let Some(binding) = index.find(inode) else { return; };
        if binding.virtual_ino != 0 || binding.generation != generation { return; }
        let ticket = binding.ticket;
        if vj::vj_inspect(ticket).orphan && vj::vj_put(ticket) {
            index.retire(ticket);
        }
    }

    pub(super) fn clean() -> bool {
        let _mask = crate::arch::runtime::LocalMask::new();
        INDEX.lock().0.iter().all(Option::is_none)
    }

    pub(crate) struct MaterializeClaim {
        ticket: u64,
        attempt: u64,
        parent: u64,
    }

    impl MaterializeClaim {
        pub(crate) fn new(step: &MaterializeStep) -> Result<Self, Error> {
            let _mask = crate::arch::runtime::LocalMask::new();
            let index = INDEX.lock();
            let binding = index.find(step.vino).ok_or(Error::State)?;
            let ticket = binding.ticket;
            let node = vj::vj_inspect(ticket);
            if node.directory != (step.kind == EntryKind::Directory)
                || vj::vj_inspect(node.parent).real_ino != step.parent_real_ino
            {
                return Err(Error::State);
            }
            let attempt = vj::vj_claim(ticket);
            if attempt == 0 { return Err(Error::State); }
            Ok(Self { ticket, attempt, parent: node.parent })
        }

        pub(crate) fn complete(mut self, real: u32, generation: u32) -> Result<(), Error> {
            let _mask = crate::arch::runtime::LocalMask::new();
            let mut index = INDEX.lock();
            let Some(binding) = index.0.iter_mut().flatten().find(|b| b.ticket == self.ticket)
                else { return Err(Error::State); };
            if real == 0 || !vj::vj_materialize(self.ticket, self.attempt, real) {
                // Disk creation succeeded. Never retry under a different inode.
                vj::vj_io_failure();
                return Err(Error::State);
            }
            self.attempt = 0;
            binding.real_ino = real;
            binding.generation = generation;
            index.retire(self.parent);
            index.retire(self.ticket);
            Ok(())
        }
    }

    impl Drop for MaterializeClaim {
        fn drop(&mut self) {
            if self.attempt != 0 && !vj::vj_materialize(self.ticket, self.attempt, 0) {
                vj::vj_io_failure();
            }
        }
    }
}

#[allow(unused_imports)]
pub(crate) use namespace::{MaterializeClaim, NodeRef, create_virtual, last_unlinked, pinned_redirect, release_overlay, remove_virtual};
static ACTIVE_MOUNT: AtomicU64 = AtomicU64::new(0);

static DIAG_EXT4_STAGE: AtomicU64 = AtomicU64::new(0);
static DIAG_EXT4_OPS: AtomicU64 = AtomicU64::new(0);
static DIAG_IO_WAITS: AtomicU64 = AtomicU64::new(0);
static DIAG_IRQ_WAKES: AtomicU64 = AtomicU64::new(0);
static DIAG_SPIN_NS: AtomicU64 = AtomicU64::new(0);
static DIAG_SPIN_HITS: AtomicU64 = AtomicU64::new(0);
static DIAG_YIELDS: AtomicU64 = AtomicU64::new(0);
static DIAG_BUSY_NS: AtomicU64 = AtomicU64::new(0);
static DIAG_BLK_READS: AtomicU64 = AtomicU64::new(0);
static DIAG_BLK_WRITES: AtomicU64 = AtomicU64::new(0);
static DIAG_BLK_FLUSHES: AtomicU64 = AtomicU64::new(0);
static DIAG_DMA_READS: AtomicU64 = AtomicU64::new(0);
static DIAG_DMA_WRITES: AtomicU64 = AtomicU64::new(0);
static DIAG_TX_FLUSHES: AtomicU64 = AtomicU64::new(0);
static DIAG_CACHE_ASM_BYTES: AtomicU64 = AtomicU64::new(0);
static DIAG_PEAK_DEV_READS: AtomicU64 = AtomicU64::new(0);

/// Bounded hybrid poll before parking on the hardware completion IRQ event.
/// Disabled (`0`): on physical NVMe media/controller completions take ~25-80 us,
/// so spinning before parking burns CPU without improving tail latency while
/// hardware MSI-X IRQs wake the owner directly on completion.
const HYBRID_SPIN_NS: u64 = 0;

pub(crate) trait DiagDeviceStats {
    fn cache_stats(&self) -> Option<aluminos_block::cache::Stats> {
        None
    }
}

impl<T: BlockDevice> DiagDeviceStats for aluminos_block::cache::Cache<T> {
    fn cache_stats(&self) -> Option<aluminos_block::cache::Stats> {
        Some(self.stats())
    }
}

impl<T: BlockDevice> DiagDeviceStats for aluminos_block::partition::Partition<T> {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnerMetrics {
    pub io_waits: u64,
    pub irq_wakes: u64,
    pub spin_ns: u64,
    pub spin_hits: u64,
    pub yields: u64,
    pub busy_ns: u64,
    pub blk_reads: u64,
    pub blk_writes: u64,
    pub blk_flushes: u64,
    pub dma_reads: u64,
    pub dma_writes: u64,
    pub tx_flushes: u64,
    pub cache_assembly_bytes: u64,
    pub peak_device_reads: u64,
}

pub(crate) fn diag_ext4() -> (u64, u64) {
    (DIAG_EXT4_STAGE.load(Ordering::Relaxed), DIAG_EXT4_OPS.load(Ordering::Relaxed))
}

pub(crate) fn diag_metrics() -> OwnerMetrics {
    OwnerMetrics {
        io_waits: DIAG_IO_WAITS.load(Ordering::Relaxed),
        irq_wakes: DIAG_IRQ_WAKES.load(Ordering::Relaxed),
        spin_ns: DIAG_SPIN_NS.load(Ordering::Relaxed),
        spin_hits: DIAG_SPIN_HITS.load(Ordering::Relaxed),
        yields: DIAG_YIELDS.load(Ordering::Relaxed),
        busy_ns: DIAG_BUSY_NS.load(Ordering::Relaxed),
        blk_reads: DIAG_BLK_READS.load(Ordering::Relaxed),
        blk_writes: DIAG_BLK_WRITES.load(Ordering::Relaxed),
        blk_flushes: DIAG_BLK_FLUSHES.load(Ordering::Relaxed),
        dma_reads: DIAG_DMA_READS.load(Ordering::Relaxed),
        dma_writes: DIAG_DMA_WRITES.load(Ordering::Relaxed),
        tx_flushes: DIAG_TX_FLUSHES.load(Ordering::Relaxed),
        cache_assembly_bytes: DIAG_CACHE_ASM_BYTES.load(Ordering::Relaxed),
        peak_device_reads: DIAG_PEAK_DEV_READS.load(Ordering::Relaxed),
    }
}

#[derive(Clone,Copy,PartialEq,Eq)]
enum Phase { Ready, Running, Stopped }

struct WbItem {
    plan: crate::file_cache::WritebackPlan,
    file: Option<aluminos_ext4::FileId>,
    disk_size: u64,
    max_end: u64,
    pre_trunc_done: bool,
    runs_written: bool,
    final_trunc_done: bool,
    closed: bool,
    finished: bool,
    error: Option<aluminos_filesystem::Error>,
}

enum WbAction {
    Open(usize),
    PreTruncate(usize),
    BatchWrite(alloc::vec::Vec<usize>),
    SingleRun { item: usize, run_idx: usize, run_off: usize, chunk_len: usize },
    FinalTruncate(usize),
    Close(usize),
}

/// Owner-driven asynchronous group-commit writeback state machine (no extra
/// kernel threads). Commits multiple dirty runs across one or more inodes in
/// a single JBD2 transaction (`1 FLUSH + 1 FUA` on NVMe, `2 FLUSH` non-FUA).
struct WritebackJob {
    items: alloc::vec::Vec<WbItem>,
    group_fallback: bool,
    fb_item: usize,
    fb_run_idx: usize,
    fb_run_off: usize,
    in_flight: Option<WbAction>,
    pending: Option<(WbAction, aluminos_ext4::owner::Request)>,
}

impl Drop for WritebackJob {
    fn drop(&mut self) {
        // A terminal owner error can race a ready internal completion. Keep
        // the failed dirty data and publish errseq even if close never replied.
        if self.items.iter().any(|item| !item.finished) {
            let _mask = crate::arch::runtime::LocalMask::new();
            for item in &mut self.items {
                if !item.finished { item.error.get_or_insert(aluminos_filesystem::Error::Io); }
            }
            self.finish_remaining();
        }
    }
}

impl WritebackJob {
    fn new(plans: alloc::vec::Vec<crate::file_cache::WritebackPlan>) -> Self {
        let mut items = alloc::vec::Vec::new();
        let admitted = items.try_reserve_exact(plans.len()).is_ok();
        for plan in plans {
            if !admitted {
                crate::file_cache::finish_writeback_and_recycle(
                    plan.key, Err(aluminos_filesystem::Error::Io), plan.runs,
                );
                continue;
            }
            let runs_written = plan.runs.is_empty();
            items.push(WbItem {
                plan,
                file: None,
                disk_size: 0,
                max_end: 0,
                pre_trunc_done: false,
                runs_written,
                final_trunc_done: false,
                closed: false,
                finished: false,
                error: None,
            });
        }
        Self {
            items,
            group_fallback: false,
            fb_item: 0,
            fb_run_idx: 0,
            fb_run_off: 0,
            in_flight: None,
            pending: None,
        }
    }

    fn next_action(&mut self) -> Option<(WbAction, aluminos_ext4::owner::Request)> {
        use aluminos_ext4::owner::{Request, WriteBatchEntry, WriteRun};

        // 1. Open all target inodes.
        for (idx, item) in self.items.iter().enumerate() {
            if !item.finished && item.file.is_none() {
                return Some((WbAction::Open(idx), Request::OpenInode(item.plan.key.inode)));
            }
        }

        // 2. Apply any pre-truncates before writing dirty runs.
        for (idx, item) in self.items.iter_mut().enumerate() {
            if !item.finished && item.error.is_none() && !item.pre_trunc_done {
                item.pre_trunc_done = true;
                if let Some(sz) = item.plan.pre_truncate {
                    if sz != item.disk_size {
                        if let Some(file) = item.file {
                            item.disk_size = sz;
                            item.max_end = sz;
                            return Some((
                                WbAction::PreTruncate(idx),
                                Request::Truncate {
                                    file,
                                    size: sz,
                                    seconds: item.plan.mtime_secs,
                                    nanos: item.plan.mtime_nanos,
                                },
                            ));
                        }
                    }
                }
            }
        }

        // 3. Group-commit ALL dirty runs across ALL open inodes in ONE JBD2 transaction!
        if !self.group_fallback {
            let mut indices = alloc::vec::Vec::new();
            let mut entries = alloc::vec::Vec::new();
            let mut max_ts = (0u64, 0u32);
            let mut oom = false;
            for (idx, item) in self.items.iter().enumerate() {
                if item.finished || item.error.is_some() || item.runs_written || item.plan.runs.is_empty() {
                    continue;
                }
                let Some(file) = item.file else { continue };
                let mut runs = alloc::vec::Vec::new();
                if runs.try_reserve_exact(item.plan.runs.len()).is_err()
                    || entries.try_reserve(1).is_err()
                    || indices.try_reserve(1).is_err()
                {
                    oom = true;
                    break;
                }
                for (offset, buf) in &item.plan.runs {
                    runs.push(WriteRun {
                        offset: *offset,
                        bytes: crate::folio_pool::folio_bytes_to_write_bytes(buf),
                    });
                }
                if oom {
                    break;
                }
                let ts = (item.plan.mtime_secs, item.plan.mtime_nanos);
                if ts > max_ts {
                    max_ts = ts;
                }
                let min_size = item.plan.final_size.filter(|&sz| sz > item.disk_size);
                entries.push(WriteBatchEntry { file, runs, min_size });
                indices.push(idx);
            }
            if oom {
                self.group_fallback = true;
            } else if !entries.is_empty() {
                return Some((
                    WbAction::BatchWrite(indices),
                    Request::WriteBatch {
                        entries,
                        seconds: max_ts.0,
                        nanos: max_ts.1,
                    },
                ));
            }
        }

        // 3b. Per-run fallback if a combined group WriteBatch hit Unsupported/NoSpace/OOM.
        if self.group_fallback {
            while self.fb_item < self.items.len() {
                let idx = self.fb_item;
                let item = &mut self.items[idx];
                if item.finished || item.error.is_some() || item.runs_written {
                    self.fb_item += 1;
                    self.fb_run_idx = 0;
                    self.fb_run_off = 0;
                    continue;
                }
                if self.fb_run_idx >= item.plan.runs.len() {
                    item.runs_written = true;
                    self.fb_item += 1;
                    self.fb_run_idx = 0;
                    self.fb_run_off = 0;
                    continue;
                }
                let Some(file) = item.file else {
                    item.runs_written = true;
                    self.fb_item += 1;
                    self.fb_run_idx = 0;
                    self.fb_run_off = 0;
                    continue;
                };
                let (base, ref buf) = item.plan.runs[self.fb_run_idx];
                let rem = buf.len() - self.fb_run_off;
                let take = rem.min(aluminos_ext4::MAX_WRITE_BYTES);
                let mut chunk = alloc::vec::Vec::new();
                if chunk.try_reserve_exact(take).is_err() {
                    item.error = Some(aluminos_filesystem::Error::Io);
                    item.runs_written = true;
                    self.fb_item += 1;
                    self.fb_run_idx = 0;
                    self.fb_run_off = 0;
                    continue;
                }
                chunk.extend_from_slice(&buf[self.fb_run_off..self.fb_run_off + take]);
                let offset = base.saturating_add(self.fb_run_off as u64);
                let action = WbAction::SingleRun {
                    item: idx,
                    run_idx: self.fb_run_idx,
                    run_off: self.fb_run_off,
                    chunk_len: take,
                };
                return Some((
                    action,
                    Request::Write {
                        file,
                        offset: Some(offset),
                        bytes: chunk,
                        seconds: item.plan.mtime_secs,
                        nanos: item.plan.mtime_nanos,
                    },
                ));
            }
        }

        // 4. Final sparse size extension for items without runs or after fallback.
        for (idx, item) in self.items.iter_mut().enumerate() {
            if !item.finished && item.error.is_none() && !item.final_trunc_done {
                item.final_trunc_done = true;
                if let Some(final_sz) = item.plan.final_size {
                    if final_sz > item.max_end {
                        if let Some(file) = item.file {
                            item.max_end = final_sz;
                            return Some((
                                WbAction::FinalTruncate(idx),
                                Request::Truncate {
                                    file,
                                    size: final_sz,
                                    seconds: item.plan.mtime_secs,
                                    nanos: item.plan.mtime_nanos,
                                },
                            ));
                        }
                    }
                }
            }
        }

        // 5. Close all open handles and mark writeback finished.
        for (idx, item) in self.items.iter_mut().enumerate() {
            if !item.closed {
                if let Some(file) = item.file {
                    item.closed = true;
                    return Some((WbAction::Close(idx), Request::Close(file)));
                }
            }
        }
        None
    }

    fn finish_remaining(&mut self) {
        for item in &mut self.items {
            if !item.finished {
                item.finished = true;
                let res = match item.error {
                    None => Ok(()),
                    Some(e) => Err(e),
                };
                let runs = core::mem::take(&mut item.plan.runs);
                crate::file_cache::finish_writeback_and_recycle(item.plan.key, res, runs);
            }
        }
    }

    fn on_reply(&mut self, action: WbAction, reply: Result<aluminos_ext4::SessionEvent, Error>) {
        match action {
            WbAction::Open(idx) => {
                let item = &mut self.items[idx];
                match reply {
                    Ok(aluminos_ext4::SessionEvent::Opened(file, meta)) => {
                        item.file = Some(file);
                        // OpenInode may have raced the last unlink and reuse.
                        // Close the new handle without ever writing an old plan.
                        if item.plan.ext4_gen.is_some_and(|generation| generation != meta.generation) {
                            item.error = Some(aluminos_filesystem::Error::Io);
                        }
                        item.disk_size = meta.size;
                        item.max_end = meta.size;
                    }
                    Err(Error::NotFound) => {
                        // The unlink reply can still be in transit. Preserve
                        // the overlay for any open orphan before retiring it.
                        item.finished = true;
                        let result = if let Some(generation) = item.plan.ext4_gen {
                            crate::file_cache::mark_unlinked_if_gen(item.plan.key, generation);
                            Ok(())
                        } else {
                            Err(aluminos_filesystem::Error::Io)
                        };
                        crate::file_cache::finish_writeback(item.plan.key, result);
                    }
                    Err(e) => {
                        crate::application_runtime::log_line(format_args!(
                            "AluminOS: ext4-wb-err action=open ino={} err={e:?}",
                            item.plan.key.inode
                        ));
                        item.finished = true;
                        crate::file_cache::finish_writeback(
                            item.plan.key,
                            Err(aluminos_filesystem::Error::Io),
                        );
                    }
                    Ok(_) => {
                        item.finished = true;
                        crate::file_cache::finish_writeback(
                            item.plan.key,
                            Err(aluminos_filesystem::Error::Io),
                        );
                    }
                }
            }
            WbAction::PreTruncate(idx) | WbAction::FinalTruncate(idx) => {
                let item = &mut self.items[idx];
                if !matches!(reply, Ok(aluminos_ext4::SessionEvent::Truncated { file, size })
                    if Some(file) == item.file && size == item.max_end)
                {
                    if item.error.is_none() {
                        item.error = Some(match reply.err().unwrap_or(Error::Corrupt) {
                            Error::NoSpace => aluminos_filesystem::Error::NoSpace,
                            Error::Io(aluminos_block::Error::ReadOnly) => {
                                aluminos_filesystem::Error::ReadOnly
                            }
                            _ => aluminos_filesystem::Error::Io,
                        });
                    }
                }
            }
            WbAction::BatchWrite(indices) => match reply {
                Ok(aluminos_ext4::SessionEvent::WrittenBatch { bytes })
                    if indices.iter().flat_map(|&idx| &self.items[idx].plan.runs)
                        .try_fold(0usize, |total, (_, buf)| total.checked_add(buf.len())) == Some(bytes) => {
                    for idx in indices {
                        let item = &mut self.items[idx];
                        item.runs_written = true;
                        for (base, buf) in &item.plan.runs {
                            item.max_end = item.max_end.max(base.saturating_add(buf.len() as u64));
                        }
                        if let Some(final_sz) = item.plan.final_size {
                            item.max_end = item.max_end.max(final_sz);
                        }
                        item.final_trunc_done = true;
                    }
                }
                Err(Error::NoSpace | Error::Unsupported) => {
                    // Retry per-inode / per-run so one constrained inode cannot fail neighbors.
                    self.group_fallback = true;
                }
                Err(e) => {
                    let st = crate::file_cache::stats();
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: ext4-wb-err action=batch count={} err={e:?} heap_used={} heap_cap={} dirty={} clean={}",
                        indices.len(),
                        crate::HEAP.used_bytes(),
                        crate::HEAP.capacity_bytes(),
                        st.dirty_bytes,
                        st.clean_bytes,
                    ));
                    for idx in indices {
                        let item = &mut self.items[idx];
                        if item.error.is_none() {
                            item.error = Some(aluminos_filesystem::Error::Io);
                        }
                        item.runs_written = true;
                    }
                }
                Ok(_) => {
                    for idx in indices {
                        let item = &mut self.items[idx];
                        if item.error.is_none() {
                            item.error = Some(aluminos_filesystem::Error::Io);
                        }
                        item.runs_written = true;
                    }
                }
            },
            WbAction::SingleRun { item: idx, run_idx, run_off, chunk_len } => {
                let item = &mut self.items[idx];
                let (base, ref buf) = item.plan.runs[run_idx];
                if matches!(reply, Ok(aluminos_ext4::SessionEvent::Written { file, bytes, next })
                    if Some(file) == item.file && bytes == chunk_len
                        && base.checked_add((run_off + chunk_len) as u64) == Some(next))
                {
                    item.max_end = item
                        .max_end
                        .max(base.saturating_add((run_off + chunk_len) as u64));
                    let next_off = run_off + chunk_len;
                    if next_off >= buf.len() {
                        self.fb_run_idx = run_idx + 1;
                        self.fb_run_off = 0;
                        if self.fb_run_idx >= item.plan.runs.len() {
                            item.runs_written = true;
                        }
                    } else {
                        self.fb_run_off = next_off;
                    }
                } else {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: ext4-wb-err action=single ino={} err={:?}",
                        item.plan.key.inode,
                        reply.as_ref().err()
                    ));
                    if item.error.is_none() {
                        item.error = Some(match reply {
                            Err(Error::NoSpace) => aluminos_filesystem::Error::NoSpace,
                            Err(Error::Io(aluminos_block::Error::ReadOnly)) => {
                                aluminos_filesystem::Error::ReadOnly
                            }
                            _ => aluminos_filesystem::Error::Io,
                        });
                    }
                    item.runs_written = true;
                }
            }
            WbAction::Close(idx) => {
                let item = &mut self.items[idx];
                if !matches!(reply, Ok(aluminos_ext4::SessionEvent::Closed(file)) if Some(file) == item.file) {
                    item.error.get_or_insert(aluminos_filesystem::Error::Io);
                }
                item.file = None;
                if !item.finished {
                    item.finished = true;
                    let res = match item.error {
                        None => Ok(()),
                        Some(e) => Err(e),
                    };
                    let runs = core::mem::take(&mut item.plan.runs);
                    crate::file_cache::finish_writeback_and_recycle(item.plan.key, res, runs);
                }
            }
        }
    }

    /// Drive submission/reply for this writeback job. Returns `true` when finished.
    fn step<D: BlockDevice>(&mut self, worker: &mut Worker<D>) -> bool {
        if let Some((action, req)) = self.pending.take() {
            match worker.submit_internal(req) {
                Ok(()) => {
                    self.in_flight = Some(action);
                }
                Err((_, returned)) => {
                    self.pending = Some((action, returned));
                    return false;
                }
            }
        }
        if self.in_flight.is_some() {
            let Some(reply) = worker.take_internal() else {
                return false;
            };
            let action = self.in_flight.take().unwrap();
            self.on_reply(action, reply);
        }
        if let Some((action, req)) = self.next_action() {
            match worker.submit_internal(req) {
                Ok(()) => {
                    self.in_flight = Some(action);
                }
                Err((_, returned)) => {
                    self.pending = Some((action, returned));
                }
            }
            false
        } else {
            self.finish_remaining();
            true
        }
    }
}

#[derive(Clone, Copy)]
enum MatAction {
    OpenParent,
    Create,
    CloseParent,
}

/// Owner-driven non-blocking state machine that materializes one deferred VFS
/// namespace node (`PendingNode`) into real ext4 using `worker.submit_internal`.
struct MaterializeJob {
    step: crate::vfs_cache::MaterializeStep,
    claim: Option<MaterializeClaim>,
    generation: u32,
    parent_file: Option<aluminos_ext4::FileId>,
    create_sent: bool,
    closed: bool,
    committed: bool,
    failed: bool,
    permanent_fail: bool,
    in_flight: Option<MatAction>,
    pending: Option<(MatAction, aluminos_ext4::owner::Request)>,
}

impl MaterializeJob {
    fn new(step: crate::vfs_cache::MaterializeStep) -> Self {
        let claim = MaterializeClaim::new(&step).ok();
        Self {
            failed: claim.is_none(),
            permanent_fail: false,
            claim,
            step,
            generation: crate::ext4_channel::next_materialize_generation(),
            parent_file: None,
            create_sent: false,
            closed: false,
            committed: false,
            in_flight: None,
            pending: None,
        }
    }

    fn next_action(&mut self) -> Option<(MatAction, aluminos_ext4::owner::Request)> {
        use aluminos_ext4::owner::Request;
        if !self.failed && !self.committed && self.parent_file.is_none() {
            return Some((
                MatAction::OpenParent,
                Request::OpenInode(self.step.parent_real_ino),
            ));
        }
        if !self.failed && !self.committed && !self.create_sent {
            if let Some(dir_id) = self.parent_file {
                self.create_sent = true;
                let Ok(name_str) = core::str::from_utf8(self.step.name.as_bytes()) else {
                    self.failed = true;
                    return self.next_action();
                };
                let mut name = alloc::string::String::new();
                if name.try_reserve_exact(name_str.len()).is_err() {
                    self.failed = true;
                    return self.next_action();
                }
                name.push_str(name_str);
                let options = crate::ext4_channel::materialize_step_create_options(
                    &self.step,
                    self.generation,
                );
                return Some((
                    MatAction::Create,
                    Request::Create {
                        directory: dir_id,
                        name,
                        options,
                    },
                ));
            }
        }
        if !self.closed {
            if let Some(dir_id) = self.parent_file {
                self.closed = true;
                return Some((MatAction::CloseParent, Request::Close(dir_id)));
            }
        }
        None
    }

    fn on_reply(&mut self, action: MatAction, reply: Result<aluminos_ext4::SessionEvent, Error>) {
        match action {
            MatAction::OpenParent => match reply {
                Ok(aluminos_ext4::SessionEvent::Opened(dir_id, meta)) => {
                    self.parent_file = Some(dir_id);
                    self.failed = meta.inode != self.step.parent_real_ino || meta.mode & 0xf000 != 0x4000;
                }
                Err(e) => {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: ext4-mat-err action=open-parent parent={} vino={} err={e:?}",
                        self.step.parent_real_ino, self.step.vino
                    ));
                    self.failed = true;
                }
                Ok(_) => {
                    self.failed = true;
                }
            },
            MatAction::Create => match reply {
                Ok(aluminos_ext4::SessionEvent::Created { inode: real_ino, directory }) => {
                    self.committed = true;
                    if Some(directory) != self.parent_file || real_ino == 0 {
                        self.failed = true;
                        journal_abort();
                        return;
                    }
                    let real_meta = crate::ext4_channel::materialize_step_metadata(
                        &self.step,
                        real_ino,
                        self.generation,
                    );
                    let old_key = crate::file_cache::InodeKey::new(self.step.mount, self.step.vino);
                    let new_key = crate::file_cache::InodeKey::new(self.step.mount, real_ino);
                    crate::file_cache::rekey_inode(old_key, new_key, self.generation);
                    if self.claim.take().is_none_or(|claim| claim.complete(real_ino, self.generation).is_err()) {
                        self.failed = true;
                        journal_abort();
                        return;
                    }
                    let fc_gen = if self.step.kind == crate::vfs_cache::EntryKind::Regular {
                        crate::file_cache::inode_generation(new_key)
                    } else {
                        0
                    };
                    crate::vfs_cache::commit_materialized(
                        self.step.mount,
                        self.step.vino,
                        real_meta,
                        fc_gen,
                    );
                }
                Err(e) => {
                    crate::application_runtime::log_line(format_args!(
                        "AluminOS: ext4-mat-err action=create parent={} vino={} err={e:?}",
                        self.step.parent_real_ino, self.step.vino
                    ));
                    if matches!(
                        e,
                        Error::Unsupported
                            | Error::Exists
                            | Error::NotFound
                            | Error::NotDirectory
                            | Error::TooManyLinks
                    ) {
                        self.permanent_fail = true;
                    }
                    self.failed = true;
                }
                Ok(_) => {
                    self.failed = true;
                }
            },
            MatAction::CloseParent => {
                if !matches!(reply, Ok(aluminos_ext4::SessionEvent::Closed(file)) if Some(file) == self.parent_file) {
                    self.failed = true;
                }
                self.parent_file = None;
            }
        }
    }

    fn finish_if_aborted(&mut self) {
        if !self.committed {
            drop(self.claim.take());
            if self.permanent_fail {
                namespace::discard_virtual(self.step.vino);
                crate::vfs_cache::discard_unmaterializable(self.step.mount, self.step.vino);
            } else {
                crate::vfs_cache::abort_materializing(self.step.mount, self.step.vino);
            }
        }
    }

    /// Drive submission/reply for this materialization job. Returns `true` when finished.
    fn step<D: BlockDevice>(&mut self, worker: &mut Worker<D>) -> bool {
        if let Some((action, req)) = self.pending.take() {
            match worker.submit_internal(req) {
                Ok(()) => {
                    self.in_flight = Some(action);
                }
                Err((_, returned)) => {
                    self.pending = Some((action, returned));
                    return false;
                }
            }
        }
        if self.in_flight.is_some() {
            let Some(reply) = worker.take_internal() else {
                return false;
            };
            let action = self.in_flight.take().unwrap();
            self.on_reply(action, reply);
        }
        if let Some((action, req)) = self.next_action() {
            match worker.submit_internal(req) {
                Ok(()) => {
                    self.in_flight = Some(action);
                }
                Err((_, returned)) => {
                    self.pending = Some((action, returned));
                }
            }
            false
        } else {
            self.finish_if_aborted();
            true
        }
    }
}

/// Retain this owner for the full mount lifetime. It can be stack-owned for a
/// bounded invocation or permanently allocated by the runtime before dispatch.
/// Its borrowing API does not extend lifetimes or permit cross-CPU access.
pub struct Service<'h,D:BlockDevice> {
    channel:Channel<'h>,
    home:ThreadId,
    host:&'h BootstrapHost,
    worker:RefCell<Option<Worker<D>>>,
    phase:Cell<Phase>,
    io_waits:Cell<u64>,
    irq_wakes:Cell<u64>,
    spin_ns:Cell<u64>,
    spin_hits:Cell<u64>,
    yields:Cell<u64>,
    busy_ns:Cell<u64>,
}
impl<'h,D:BlockDevice> Service<'h,D> {
    /// Construction is performed under the caller's allocator mask. A failed
    /// setup returns the original device owner instead of abandoning it.
    pub fn new(host:&'h BootstrapHost,home:ThreadId,owner:Owner<D>)->Result<Self,(Error,Owner<D>)>{
        let channel=match Channel::new(host,home){Ok(channel)=>channel,Err(error)=>return Err((error,owner))};
        let worker=Worker::new(owner).map_err(|owner|(Error::State,owner))?;
        Ok(Self{channel,home,host,worker:RefCell::new(Some(worker)),phase:Cell::new(Phase::Ready),
            io_waits:Cell::new(0),irq_wakes:Cell::new(0),spin_ns:Cell::new(0),
            spin_hits:Cell::new(0),yields:Cell::new(0),busy_ns:Cell::new(0)})
    }
    pub(crate) fn set_completion_event(&mut self,event:alloc::sync::Arc<crate::completion_event::Event>){self.channel.set_completion_event(event);}
    pub(crate) fn metrics(&self)->OwnerMetrics{
        OwnerMetrics {
            io_waits: self.io_waits.get(),
            irq_wakes: self.irq_wakes.get(),
            spin_ns: self.spin_ns.get(),
            spin_hits: self.spin_hits.get(),
            yields: self.yields.get(),
            busy_ns: self.busy_ns.get(),
            blk_reads: DIAG_BLK_READS.load(Ordering::Relaxed),
            blk_writes: DIAG_BLK_WRITES.load(Ordering::Relaxed),
            blk_flushes: DIAG_BLK_FLUSHES.load(Ordering::Relaxed),
            dma_reads: DIAG_DMA_READS.load(Ordering::Relaxed),
            dma_writes: DIAG_DMA_WRITES.load(Ordering::Relaxed),
            tx_flushes: DIAG_TX_FLUSHES.load(Ordering::Relaxed),
            cache_assembly_bytes: DIAG_CACHE_ASM_BYTES.load(Ordering::Relaxed),
            peak_device_reads: DIAG_PEAK_DEV_READS.load(Ordering::Relaxed),
        }
    }
    pub fn failure(&self) -> Option<(&'static str, Error)> {
        self.worker.borrow().as_ref().and_then(Worker::failure)
    }
    pub fn channel(&self)->&Channel<'h>{&self.channel}
    /// Installed only after retained publication. Moving/dropping this owner
    /// while its channel can invoke it is prevented by the borrow lifetime.
    pub(crate) fn enable_local_progress(&'h self) where D:'h {self.channel.set_local_progress(self);}
    pub fn share(&mut self,clients:&'static crate::personality_backend::NativeSchedulerAccess)->Result<(),Error>{
        if self.phase.get()!=Phase::Ready{return Err(Error::State)}
        self.channel.share(clients)
    }
    /// Run on the retained home scheduler without an outer IRQ mask. The caller
    /// asks to stop only after it has stopped publishing new client work. Live
    /// handles, accepted requests and deferred closes still prevent shutdown.
    /// A false predicate runs for the lifetime of a permanent mount.
    pub fn run(&self,thread:&dyn Thread,mut stopping:impl FnMut()->bool)->Result<(),Error>
    where
        D: DiagDeviceStats,
    {
        if thread.scheduler_id()!=self.home||self.phase.get()!=Phase::Ready{return Err(Error::State)}
        let mount = self.channel.mount_id();
        ACTIVE_MOUNT.compare_exchange(0, mount, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::State)?;
        self.phase.set(Phase::Running);
        let result = self.run_owner(thread, &mut stopping);
        if result.is_err() { journal_abort(); }
        ACTIVE_MOUNT.store(0, Ordering::Release);
        result
    }

    fn run_owner(&self, thread: &dyn Thread, stopping: &mut impl FnMut() -> bool) -> Result<(), Error>
    where D: DiagDeviceStats,
    {
        let mut blocked_since=None;
        let mut idle_since: Option<u64> = None;
        let mut next_wb_tick: u64 = self.host.now_ns().saturating_add(crate::file_cache::DEFAULT_WRITEBACK_INTERVAL_NS);
        let mut wb_job: Option<WritebackJob> = None;
        let mut mat_job: Option<MaterializeJob> = None;
        let mut shutdown_mat_failed = false;
        let mount_id = self.channel.mount_id();
        let mut burst=ReadyBurst::default();
        let mut published_streak: usize = 0;
        loop {
            if crate::derpl_bridge::vj_read().aborted { return Err(Error::State); }
            let observed=self.channel.completion_event().map(|event|event.snapshot());
            // Drive periodic/pressure/shutdown deferred namespace materialization
            // and file_cache group writeback inside the owner task.
            let is_stopping = stopping();
            // Keep kernel heap headroom even during pure-read bursts (such as
            // Steam BVerifyInstalledFiles) so ext4 metadata/read lanes never hit Io(Resources).
            {
                let cap = crate::HEAP.capacity_bytes();
                let used = crate::HEAP.used_bytes();
                let low_headroom = cap.saturating_sub(used) < 96 * 1024 * 1024;
                if low_headroom {
                    crate::win64_page_cache::clear_clean_cache();
                    if let Some(svc) = crate::application_runtime::services() {
                        if crate::heap_growth::ensure_bytes(svc.frames, 128 * 1024 * 1024).is_err() {
                            let _ = crate::heap_growth::ensure_bytes(svc.frames, 32 * 1024 * 1024);
                        }
                    }
                }
            }
            let has_pending_ns = crate::vfs_cache::has_linked_pending_nodes(Some(mount_id));
            if mat_job.is_some()
                || wb_job.is_some()
                || has_pending_ns
                || crate::file_cache::has_any_dirty()
                || is_stopping
            {
                if mat_job.is_none() && wb_job.is_none() {
                    let cap = crate::HEAP.capacity_bytes();
                    let used = crate::HEAP.used_bytes();
                    let need_grow = cap.saturating_sub(used) < 128 * 1024 * 1024
                        || core::alloc::Layout::array::<u8>(16 * 1024 * 1024)
                            .is_ok_and(|l| !crate::HEAP.can_allocate(l));
                    if need_grow {
                        if let Some(svc) = crate::application_runtime::services() {
                            if crate::heap_growth::ensure_bytes(svc.frames, 128 * 1024 * 1024).is_err() {
                                let _ = crate::heap_growth::ensure_bytes(svc.frames, 32 * 1024 * 1024);
                            }
                        }
                    }
                }
                let now = self.host.now_ns();
                let _mask = crate::ext4_channel::Mask::new(self.host);
                let mut wb_borrowed = self.worker.borrow_mut();
                if let Some(worker) = wb_borrowed.as_mut() {
                    if let Some(job) = mat_job.as_mut() {
                        let had_reply = worker.internal_active();
                        if job.step(worker) {
                            if job.failed && is_stopping {
                                shutdown_mat_failed = true;
                            }
                            mat_job = None;
                            blocked_since = None;
                        } else if had_reply && !worker.internal_active() {
                            blocked_since = None;
                        }
                    }
                    if let Some(job) = wb_job.as_mut() {
                        let had_reply = worker.internal_active();
                        if job.step(worker) {
                            wb_job = None;
                            self.channel.writeback_done(thread);
                            blocked_since = None;
                        } else if had_reply && !worker.internal_active() {
                            blocked_since = None;
                        }
                    }
                    if mat_job.is_none() && wb_job.is_none() && !worker.failed() && !worker.internal_active() {
                        let force_shutdown = is_stopping && self.channel.retirement_status().0 == 0 && self.channel.idle();
                        let tick_due = now >= next_wb_tick;
                        if tick_due {
                            next_wb_tick = now.saturating_add(crate::file_cache::DEFAULT_WRITEBACK_INTERVAL_NS);
                        }
                        let bg_pressure = crate::file_cache::bg_writeback_needed();
                        let throttle = crate::file_cache::needs_throttle();
                        let ns_pressure = crate::vfs_cache::pending_namespace_count()
                            >= (crate::vfs_cache::MAX_PENDING_NODES * 3) / 4;
                        if has_pending_ns
                            && !shutdown_mat_failed
                            && (force_shutdown || throttle || bg_pressure || ns_pressure || tick_due)
                        {
                            if let Some(step) = crate::vfs_cache::begin_next_eligible_materialize_step(
                                mount_id,
                                now,
                                crate::file_cache::DEFAULT_DIRTY_EXPIRE_NS,
                                force_shutdown || throttle || bg_pressure || ns_pressure,
                            ) {
                                let mut job = MaterializeJob::new(step);
                                if !job.step(worker) {
                                    mat_job = Some(job);
                                } else if job.failed && is_stopping {
                                    shutdown_mat_failed = true;
                                }
                            }
                        }
                        if mat_job.is_none()
                            && (force_shutdown
                                || throttle
                                || bg_pressure
                                || (tick_due && crate::file_cache::should_background_writeback(now)))
                        {
                            let plans = crate::file_cache::take_eligible_plans(
                                mount_id,
                                now,
                                force_shutdown,
                                aluminos_ext4::MAX_GROUP_INODES,
                                aluminos_ext4::MAX_WRITE_BYTES,
                            );
                            if !plans.is_empty() {
                                let mut job = WritebackJob::new(plans);
                                if !job.step(worker) {
                                    wb_job = Some(job);
                                }
                            }
                        }
                    }
                }
            }
            let req_before_step = self.channel.request_epoch();
            // step never switches tasks; no RefCell borrow survives a wait.
            DIAG_EXT4_STAGE.store(1, Ordering::Relaxed);
            let step_start = self.host.now_ns();
            let published=self.channel.step(thread,self.worker.borrow_mut().as_mut().ok_or(Error::State)?);
            let step_elapsed = self.host.now_ns().saturating_sub(step_start);
            self.busy_ns.set(self.busy_ns.get().saturating_add(step_elapsed));
            DIAG_BUSY_NS.fetch_add(step_elapsed, Ordering::Relaxed);
            if published {
                idle_since = None;
                blocked_since = None;
                DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                published_streak += 1;
                // Drain remote/queued bursts before yielding CPU 0 so a high-rate
                // metadata or I/O storm from worker CPUs does not context-switch
                // into unrelated foreground tasks on every single reply.
                if published_streak >= 256
                    && burst.after_step(ProgressState::Ready, true) == Action::Yield
                {
                    published_streak = 0;
                    blocked_since = None;
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();
                    continue;
                }
            }
            let (background, uncheckpointed) = {
                let worker=self.worker.borrow();
                let worker=worker.as_ref().ok_or(Error::State)?;
                if worker.failed(){return Err(Error::State)}
                if published || wb_job.is_some() || mat_job.is_some() {
                    if let Some(st) = worker.device().cache_stats() {
                        DIAG_BLK_READS.store(st.device_reads, Ordering::Relaxed);
                        DIAG_BLK_WRITES.store(st.device_writes, Ordering::Relaxed);
                        DIAG_BLK_FLUSHES.store(st.flushes, Ordering::Relaxed);
                        DIAG_DMA_READS.store(st.direct_dma_reads, Ordering::Relaxed);
                        DIAG_DMA_WRITES.store(st.direct_dma_writes, Ordering::Relaxed);
                        DIAG_CACHE_ASM_BYTES.store(st.cache_assembly_bytes, Ordering::Relaxed);
                        DIAG_PEAK_DEV_READS.store(st.peak_device_reads as u64, Ordering::Relaxed);
                    }
                    DIAG_TX_FLUSHES.store(worker.tx_flushes(), Ordering::Relaxed);
                    let (vol_total, vol_free) = worker.volume_space_bytes();
                    crate::ext4_mount::update_volume_space(vol_total, vol_free);
                }
                (worker.has_background_work() || wb_job.is_some() || mat_job.is_some(), worker.has_uncheckpointed_journal())
            };
            if self.channel.idle()&&!background{
                burst.reset();published_streak = 0;blocked_since=None;
                if stopping()&&self.channel.retirement_status().0==0{
                    // Materialize all pending virtual namespace nodes in topological
                    // order before draining dirty file_cache data and checkpointing JBD2.
                    if !shutdown_mat_failed {
                        let started_mat = {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            if let Some(step) = crate::vfs_cache::begin_next_eligible_materialize_step(
                                mount_id,
                                self.host.now_ns(),
                                0,
                                true,
                            ) {
                                let mut job = MaterializeJob::new(step);
                                let mut wb_borrowed = self.worker.borrow_mut();
                                let worker = wb_borrowed.as_mut().ok_or(Error::State)?;
                                if !job.step(worker) {
                                    mat_job = Some(job);
                                } else if job.failed {
                                    shutdown_mat_failed = true;
                                }
                                true
                            } else {
                                false
                            }
                        };
                        if started_mat {
                            idle_since = None;
                            continue;
                        }
                    }
                    // W6: Drain all remaining file_cache dirty inodes in group commits before final journal checkpoint.
                    let started_wb = {
                        let _mask = crate::ext4_channel::Mask::new(self.host);
                        let plans = crate::file_cache::take_eligible_plans(
                            mount_id,
                            self.host.now_ns(),
                            true,
                            aluminos_ext4::MAX_GROUP_INODES,
                            aluminos_ext4::MAX_WRITE_BYTES,
                        );
                        if !plans.is_empty() {
                            let mut job = WritebackJob::new(plans);
                            let mut wb_borrowed = self.worker.borrow_mut();
                            let worker = wb_borrowed.as_mut().ok_or(Error::State)?;
                            if !job.step(worker) {
                                wb_job = Some(job);
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if started_wb {
                        idle_since = None;
                        continue;
                    }
                    if shutdown_mat_failed
                        || {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            crate::file_cache::has_failed_writeback(mount_id)
                                || crate::vfs_cache::has_linked_pending_nodes(Some(mount_id))
                        }
                    {
                        return Err(Error::State);
                    }
                    if uncheckpointed {
                        let started = {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            self.worker.borrow_mut().as_mut().ok_or(Error::State)?.begin_checkpoint(true)?
                        };
                        if started {
                            idle_since = None;
                            continue;
                        }
                    }
                    if uncheckpointed || !transaction::clean() || !namespace::clean() {
                        return Err(Error::State);
                    }
                    self.channel.seal(thread)?;
                    self.phase.set(Phase::Stopped);return Ok(())
                }
                let now = self.host.now_ns();
                let mut wake_at: Option<u64> = None;
                let idle_epoch = self.channel.request_epoch();
                let has_pending_ns_now = crate::vfs_cache::has_linked_pending_nodes(Some(mount_id));
                if crate::file_cache::has_any_dirty() || has_pending_ns_now {
                    if now >= next_wb_tick
                        || crate::vfs_cache::pending_namespace_count()
                            >= (crate::vfs_cache::MAX_PENDING_NODES * 3) / 4
                    {
                        continue;
                    }
                    wake_at = Some(next_wb_tick);
                }
                if uncheckpointed {
                    let since = *idle_since.get_or_insert(now);
                    let checkpoint_at = since.saturating_add(5_000_000_000);
                    if now >= checkpoint_at {
                        let started = {
                            let _mask = crate::ext4_channel::Mask::new(self.host);
                            self.worker.borrow_mut().as_mut().ok_or(Error::State)?.begin_checkpoint(true)?
                        };
                        idle_since = None;
                        if started {
                            continue;
                        }
                    } else {
                        wake_at = Some(wake_at.map_or(checkpoint_at, |w| w.min(checkpoint_at)));
                    }
                } else {
                    idle_since = None;
                }
                DIAG_EXT4_STAGE.store(0, Ordering::Relaxed);
                // Bounded lock-free 40 us idle spin on `request_epoch` so
                // sequential bursts from remote CPUs (e.g. create/stat/unlink
                // loops) avoid paying an MWAIT C-state exit on every RPC.
                if !stopping() {
                    let req_before = self.channel.request_epoch();
                    let spin_until = self.host.now_ns().saturating_add(40_000);
                    let mut woke_early = false;
                    while self.host.now_ns() < spin_until {
                        if self.channel.request_epoch() != req_before
                            || crate::vfs_cache::pending_namespace_count()
                                >= (crate::vfs_cache::MAX_PENDING_NODES * 3) / 4
                        {
                            woke_early = true;
                            break;
                        }
                        core::hint::spin_loop();
                    }
                    if woke_early {
                        continue;
                    }
                }
                let sleep_without_wb_timer = wake_at.is_none();
                self.channel.wait_for_work_until(thread, wake_at, &mut || {
                    (stopping() && self.channel.retirement_status().0 == 0)
                        || (sleep_without_wb_timer
                            && (crate::file_cache::has_any_dirty()
                                || crate::vfs_cache::has_linked_pending_nodes(Some(mount_id))))
                        || self.channel.request_epoch() != idle_epoch
                        || crate::vfs_cache::pending_namespace_count()
                            >= (crate::vfs_cache::MAX_PENDING_NODES * 3) / 4
                });
            }else{
                idle_since = None;
                // Without a completion event there is no arming contract.
                // Preserve cooperative polling rather than poisoning a native
                // transport whose notification route was never configured.
                let (Some(event),Some(observed))=(self.channel.completion_event(),observed) else {
                    let spin_start = self.host.now_ns();
                    let spin_until = spin_start.saturating_add(250_000);
                    let mut made_progress = false;
                    while self.host.now_ns() < spin_until {
                        core::hint::spin_loop();
                        if self.channel.step(thread, self.worker.borrow_mut().as_mut().ok_or(Error::State)?) {
                            DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                            made_progress = true;
                            break;
                        }
                        let bg = {
                            let worker = self.worker.borrow();
                            let worker = worker.as_ref().ok_or(Error::State)?;
                            if worker.failed() { return Err(Error::State) }
                            worker.has_background_work()
                        };
                        if self.channel.idle() && !bg {
                            made_progress = true;
                            break;
                        }
                    }
                    let spun = self.host.now_ns().saturating_sub(spin_start);
                    self.spin_ns.set(self.spin_ns.get().saturating_add(spun));
                    DIAG_SPIN_NS.fetch_add(spun, Ordering::Relaxed);
                    if made_progress {
                        self.spin_hits.set(self.spin_hits.get().saturating_add(1));
                        DIAG_SPIN_HITS.fetch_add(1, Ordering::Relaxed);
                        if burst.after_step(ProgressState::Ready, true) == Action::Yield {
                            blocked_since = None;
                            self.yields.set(self.yields.get().saturating_add(1));
                            DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                            thread.yield_now();
                        }
                    } else {
                        burst.reset();
                        blocked_since = None;
                        self.yields.set(self.yields.get().saturating_add(1));
                        DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                        thread.yield_now();
                    }
                    continue
                };
                let ready={
                    let _mask=crate::ext4_channel::Mask::new(self.host);
                    self.worker.borrow_mut().as_mut().ok_or(Error::State)?.prepare_progress()
                };
                // A native arming error poisons the transport. Let the next
                // owner poll publish its normal errors to admitted callers;
                // returning here would strand clients on the reply token.
                let progress=match ready{Ok(progress)=>progress,Err(_)=>{
                    burst.reset();blocked_since=None;
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();continue
                }};
                match burst.after_step(progress,false) {
                    Action::Continue=>{blocked_since=None;continue},
                    Action::Yield=>{
                        // When only remote CPUs hold untaken replies (`Cooperative`
                        // with no queued work and no local-CPU caller waiting),
                        // spin briefly for the remote CPU to take its reply and
                        // submit the next RPC instead of surrendering CPU 0 for
                        // ~160 us on every single RPC.
                        if progress == ProgressState::Cooperative
                            && !stopping()
                            && !self.channel.has_local_outstanding()
                        {
                            let req_before = self.channel.request_epoch();
                            let spin_until = self.host.now_ns().saturating_add(40_000);
                            let mut woke_early = false;
                            while self.host.now_ns() < spin_until {
                                if self.channel.request_epoch() != req_before
                                    || self.channel.idle()
                                    || self.channel.has_local_outstanding()
                                    || stopping()
                                {
                                    woke_early = true;
                                    break;
                                }
                                core::hint::spin_loop();
                            }
                            if woke_early {
                                blocked_since = None;
                                burst.reset();
                                continue;
                            }
                        }
                        blocked_since=None;
                        self.yields.set(self.yields.get().saturating_add(1));
                        DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                        thread.yield_now();continue
                    },
                    Action::Wait=>{},
                }
                // The producer arms/rechecks before parking. Software requests
                // share this event, and queued work is inspected without moving it.
                let deadline=*blocked_since.get_or_insert_with(||self.host.now_ns().saturating_add(5_000_000_000));
                if self.host.now_ns()>=deadline{crate::component_runtime::fatal("ext4 device completion timeout")}
                if self.channel.request_epoch() == req_before_step && !stopping() {
                    if HYBRID_SPIN_NS > 0 {
                        // Optional bounded hybrid poll before paying a context switch + IRQ wake.
                        let spin_start = self.host.now_ns();
                        let spin_until = spin_start.saturating_add(HYBRID_SPIN_NS).min(deadline);
                        let mut spin_hit = false;
                        while self.host.now_ns() < spin_until {
                            if event.snapshot() != observed
                                || self.channel.request_epoch() != req_before_step
                                || stopping()
                            {
                                break;
                            }
                            core::hint::spin_loop();
                            if self.channel.step(thread, self.worker.borrow_mut().as_mut().ok_or(Error::State)?) {
                                DIAG_EXT4_OPS.fetch_add(1, Ordering::Relaxed);
                                spin_hit = true;
                                break;
                            }
                            let bg = {
                                let worker = self.worker.borrow();
                                let worker = worker.as_ref().ok_or(Error::State)?;
                                if worker.failed() { return Err(Error::State) }
                                worker.has_background_work()
                            };
                            if self.channel.idle() && !bg {
                                spin_hit = true;
                                break;
                            }
                        }
                        let spun = self.host.now_ns().saturating_sub(spin_start);
                        self.spin_ns.set(self.spin_ns.get().saturating_add(spun));
                        DIAG_SPIN_NS.fetch_add(spun, Ordering::Relaxed);
                        if spin_hit {
                            self.spin_hits.set(self.spin_hits.get().saturating_add(1));
                            DIAG_SPIN_HITS.fetch_add(1, Ordering::Relaxed);
                            blocked_since = None;
                            if burst.after_step(ProgressState::Ready, true) == Action::Yield {
                                self.yields.set(self.yields.get().saturating_add(1));
                                DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                                thread.yield_now();
                            }
                            continue;
                        }
                        if self.channel.request_epoch() != req_before_step || stopping() {
                            continue;
                        }
                    }
                    // Re-snapshot BEFORE re-arming: `channel.step` during the
                    // spin may have consumed an intermediate completion and
                    // issued a follow-up I/O whose IRQ edge we must not miss.
                    self.channel.mark_owner_parked_event();
                    let observed = event.snapshot();
                    let ready = {
                        let _mask = crate::ext4_channel::Mask::new(self.host);
                        self.worker.borrow_mut().as_mut().ok_or(Error::State)?.prepare_progress()
                    };
                    if !matches!(ready, Ok(ProgressState::Pending))
                        || self.channel.request_epoch() != req_before_step
                        || stopping()
                    {
                        self.channel.mark_owner_active();
                        continue;
                    }
                    DIAG_EXT4_STAGE.store(2, Ordering::Relaxed);
                    self.io_waits.set(self.io_waits.get().saturating_add(1));
                    DIAG_IO_WAITS.fetch_add(1, Ordering::Relaxed);
                    event.wait(observed,deadline);
                    self.channel.mark_owner_active();
                    if event.snapshot() != observed {
                        blocked_since = None;
                        self.irq_wakes.set(self.irq_wakes.get().saturating_add(1));
                        DIAG_IRQ_WAKES.fetch_add(1, Ordering::Relaxed);
                    }
                } else if self.channel.request_epoch() != req_before_step && !stopping() {
                    // A new client request arrived while `step()` ran; admit it
                    // immediately instead of surrendering CPU 0 via `yield_now()`.
                    continue;
                } else {
                    self.yields.set(self.yields.get().saturating_add(1));
                    DIAG_YIELDS.fetch_add(1, Ordering::Relaxed);
                    thread.yield_now();
                }
            }
        }
    }
    /// A permanent service allocation may return its device after shutdown;
    /// stale channel references remain sealed. Extraction succeeds only once.
    pub fn take_owner(&self)->Result<Owner<D>,Error>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(Error::State)}
        let worker=self.worker.borrow_mut().take().ok_or(Error::State)?;
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(Error::State)}}
    }
    /// Call after joining the service task. Borrowed channels/files prevent
    /// moving the service while in use. Incomplete shutdown returns ownership
    /// intact; a failed owner must not be turned into an apparently clean mount.
    pub fn into_owner(self)->Result<Owner<D>,Self>{
        if self.phase.get()!=Phase::Stopped||!self.channel.idle()||self.channel.retirement_status()!=(0,None){return Err(self)}
        let Some(worker)=self.worker.borrow_mut().take()else{return Err(self)};
        match worker.into_owner(){Ok(owner)=>Ok(owner),Err(worker)=>{*self.worker.borrow_mut()=Some(worker);Err(self)}}
    }
}

impl<D:BlockDevice> crate::ext4_channel::LocalProgress for Service<'_,D> {
    fn quiescent(&self,thread:&dyn Thread)->bool {
        if thread.scheduler_id()!=self.home{return false}
        let _mask=crate::ext4_channel::Mask::new(self.host);
        if self.phase.get()!=Phase::Running{return false}
        let Ok(borrowed)=self.worker.try_borrow() else{return false};
        let Some(worker)=borrowed.as_ref() else{return false};
        self.channel.idle()&&worker.quiescent()
    }
    fn ready_step(&self,thread:&dyn Thread)->bool {
        if thread.scheduler_id()!=self.home{return false}
        let _mask=crate::ext4_channel::Mask::new(self.host);
        if self.phase.get()!=Phase::Running{return false}
        let Ok(mut borrowed)=self.worker.try_borrow_mut() else{return false};
        let Some(worker)=borrowed.as_mut() else{return false};
        if worker.failed() || crate::derpl_bridge::vj_read().aborted { return false; }
        self.channel.ready_step(thread,worker)
    }
}

#[cfg(test)]
mod ledger_tests {
    use super::*;
    use crate::derpl_bridge as fs;

    #[test]
    fn bounded_tree_and_one_durable_batch() {
        let mut runs = [(0, 0, 0, false); 16];
        for (i, run) in runs.iter_mut().enumerate() {
            *run = (i as u64 * 8, 32 + i as u64 * 8, 5, i % 2 == 0);
        }
        validate_extents(&runs, Some(122)).unwrap();
        runs[4].1 = runs[0].1 + 1;
        assert_eq!(validate_extents(&runs, None), Err(Error::Corrupt));
        assert_eq!(fs::ee_validate_invariants().count, 0);
        validate_extents(&[(0, 30, 2, false), (2, 32, 4, false)], Some(3)).unwrap();
        assert_eq!(fs::ee_validate_invariants().count, 0);

        let before = fs::ee_counts(0);
        reserve_blocks(7, 17, 4).unwrap();
        assert!(reserve_blocks(7, 20, 2).is_err());
        reserve_inode(32, 17).unwrap();
        for g in 100..114 {
            reserve_inode(g, 1).unwrap();
        }
        assert_eq!(reserve_inode(200, 1), Err(Error::Unsupported));
        rollback_allocations().unwrap();
        assert_eq!(fs::ee_counts(0).total_free_blocks, before.total_free_blocks);
        assert_eq!(fs::ee_counts(1).total_free_inodes, before.total_free_inodes);

        reserve_blocks(8, 17, 2).unwrap();
        let tid = journal_begin().unwrap();
        assert!(journal_begin().is_err());
        assert!(rollback_allocations().is_err());
        assert!(journal_commit_durable(tid).is_err());
        assert!(journal_checkpoint(tid).is_err());
        assert_eq!(fs::vj_read().pins, 1);
        journal_body_durable(tid).unwrap();
        journal_commit_durable(tid).unwrap();
        assert_eq!(fs::ee_counts(0).total_free_blocks, before.total_free_blocks);
        assert!(journal_checkpoint(tid + 1).is_err());
        journal_checkpoint(tid).unwrap();
        assert!(transaction::clean());
    }

    #[test]
    fn failed_close_and_interrupted_owner_publish_errseq() {
        use crate::file_cache as cache;
        for inode in [19, 20] {
            let key = cache::InodeKey::new(72, inode);
            let seen = cache::on_open_with_gen_errseq(key, Some(1));
            cache::truncate(key, 1, 100);
            let cache::Drain::Flush(plan) = cache::drain_step(key) else { panic!() };
            let mut job = WritebackJob::new(alloc::vec![plan]);
            if inode == 19 { job.on_reply(WbAction::Close(0), Err(Error::State)); }
            drop(job);
            assert!(!cache::is_writeback_in_flight(key));
            assert!(matches!(cache::check_errseq(key, seen), Some((_, aluminos_filesystem::Error::Io))));
            cache::on_close(key);
            cache::discard(key);
        }
    }

    #[test]
    fn namespace_claim_redirect_and_last_put() {
        use aluminos_filesystem::vfs_cache::{CachedTimestamp, CompactName, EntryKind, MaterializeStep};
        let step = MaterializeStep {
            mount: 42, vino: 0x80000002, parent_real_ino: 2,
            name: CompactName::from_bytes(b"f"), kind: EntryKind::Regular,
            mode: 0o100600, uid: 0, gid: 0,
            ts: CachedTimestamp { seconds: 0, nanoseconds: 0 },
        };
        let meta = crate::ext4_channel::materialize_step_metadata(&step, step.vino, 1);
        let (_, pin) = create_virtual(42, 2, b"f", false, || Some(Ok(meta))).unwrap().unwrap();
        let alias = NodeRef::open(step.vino, 1).unwrap().unwrap();
        let claim = MaterializeClaim::new(&step).unwrap();
        assert!(MaterializeClaim::new(&step).is_err());
        drop(claim);
        MaterializeClaim::new(&step).unwrap().complete(16, 5).unwrap();
        assert_eq!(alias.live_inode(), Some(16));
        ACTIVE_MOUNT.store(42, Ordering::Release);
        assert_eq!(pinned_redirect(42, step.vino), Some(16));
        last_unlinked(42, 16, 4);
        assert!(!alias.orphan());
        last_unlinked(42, 16, 5);
        assert!(alias.orphan());
        assert_eq!(pinned_redirect(42, step.vino), None);
        drop(pin);
        assert!(!namespace::clean());
        drop(alias);
        assert!(namespace::clean());
        let key = crate::file_cache::InodeKey::new(42, 18);
        crate::file_cache::on_open_with_gen(key, Some(11));
        crate::file_cache::mark_unlinked_if_gen(key, 11);
        last_unlinked(42, 18, 11);
        assert!(!namespace::clean());
        assert!(crate::file_cache::on_close(key));
        release_overlay(18, 11);
        assert!(namespace::clean());
        ACTIVE_MOUNT.store(0, Ordering::Release);

        let mut dir = meta;
        dir.inode += 1;
        dir.mode = 0o40755;
        create_virtual(42, 2, b"d", true, || Some(Ok(dir))).unwrap().unwrap();
        let (_, child) = create_virtual(42, dir.inode, b"f", false, || Some(Ok(meta))).unwrap().unwrap();
        for (vino, kind) in [(meta.inode, EntryKind::Regular), (dir.inode, EntryKind::Directory)] {
            remove_virtual(|| Some(Ok(crate::vfs_cache::RemovedVirtual {
                vino, kind, discard_cache_now: false,
            }))).unwrap().unwrap();
        }
        assert!(child.as_ref().unwrap().orphan());
        drop(child);
        assert!(namespace::clean());
    }
}
