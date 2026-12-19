#![forbid(unsafe_code)]
//! Kernel context for the shared VFS cache. Mask local interrupts before
//! choosing a CPU slot or entering any cache operation.

extern crate alloc;

use alloc::{sync::Arc, vec::Vec};
use aluminos_filesystem::page_cache::is_virtual_inode;
pub use aluminos_filesystem::vfs_cache::{
    CachedDirEntry, CompactName, DcacheValue, EntryKind, MAX_PENDING_NODES, MaterializeStep,
    MaterializeTarget, RemovedVirtual, ResolveOutcome, StatCacheProof, VfsPendingError,
};
use aluminos_filesystem::vfs_cache::{
    CachedMetadata, CachedTimestamp, IcacheHit, Lookup, PendingChange, Prepared, SharedCache,
};

pub const EXT4_ROOT_INODE: u32 = 2;

static CACHE: spin::Once<SharedCache> = spin::Once::new();

#[inline]
fn with_cache<R>(f: impl FnOnce(&SharedCache) -> R) -> R {
    #[cfg(not(test))]
    let _mask = crate::arch::runtime::LocalMask::new();
    f(CACHE.call_once(|| SharedCache::kernel(crate::HEAP.capacity_bytes())))
}

#[inline]
fn current_cpu_slot() -> usize {
    #[cfg(not(test))]
    {
        crate::arch::runtime::current_cpu_index().unwrap_or(0) & 63
    }
    #[cfg(test)]
    {
        0
    }
}

fn lookup(
    mount: u64,
    start: u32,
    path: &str,
    absolute: bool,
    follow: bool,
    uid: u32,
    gid: u32,
) -> Lookup<'_> {
    Lookup {
        mount,
        start,
        path,
        absolute,
        follow,
        uid,
        gid,
        cpu: current_cpu_slot(),
    }
}

// Writers can advance the inode and tree epochs together, and rename may
// also advance the tree separately. Serialize the observation of these
// deltas so two writers never publish the same change to the journal.
fn change<R>(f: impl FnOnce(&SharedCache) -> R) -> R {
    static WRITERS: spin::Mutex<()> = spin::Mutex::new(());
    with_cache(|cache| {
        let _writer = WRITERS.lock();
        let ns = cache.namespace_gen();
        let inode = cache.icache_epoch();
        let tree = cache.dir_tree_epoch();
        let result = f(cache);
        let names_changed = cache.namespace_gen() != ns;
        let inodes_changed = cache.icache_epoch() != inode;
        let tree_changes = cache.dir_tree_epoch() - tree;
        if !names_changed && !inodes_changed && tree_changes == 0 {
            return result;
        }
        if names_changed {
            let _ = crate::derpl_bridge::vj_epoch_bump(1);
        }
        if tree_changes > u64::from(inodes_changed) {
            let _ = crate::derpl_bridge::vj_epoch_bump(4);
        }
        if inodes_changed {
            let _ = crate::derpl_bridge::vj_epoch_bump(6);
        }

        // ext4 also advances the journal directly. Cache generations start
        // at one, so catch up each affected counter to its journal value + 1.
        let epochs = crate::derpl_bridge::vj_epoch_read();
        if names_changed {
            while cache.namespace_gen() <= epochs.dcache && cache.namespace_gen() != u64::MAX {
                cache.bump(1);
            }
        }
        if inodes_changed {
            while cache.icache_epoch() <= epochs.icache && cache.icache_epoch() != u64::MAX {
                cache.bump(2);
            }
        }
        if tree_changes != 0 {
            while cache.dir_tree_epoch() <= epochs.dircache && cache.dir_tree_epoch() != u64::MAX {
                cache.bump(4);
            }
        }
        result
    })
}

pub enum FastStatHit {
    Positive(aluminos_ext4::Metadata),
    NotFound,
}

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

#[derive(Clone, Copy)]
pub struct SinglePrep(Prepared);

#[derive(Clone, Copy)]
pub struct RenamePrep(Prepared);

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

pub fn fast_stat_lookup(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow: bool,
    uid: u32,
    gid: u32,
) -> Option<FastStatHit> {
    with_cache(|cache| {
        let sequences: [u64; crate::file_cache::NUM_SHARDS] =
            core::array::from_fn(crate::file_cache::shard_seq);
        Some(
            match cache.fast_stat(
                lookup(mount, start_inode, path, absolute, follow, uid, gid),
                &sequences,
            )? {
                Some(meta) => FastStatHit::Positive(from_cached_metadata(meta)),
                None => FastStatHit::NotFound,
            },
        )
    })
}

pub fn is_cached_dir_prefix(mount: u64, start_inode: u32, path: &str, uid: u32, gid: u32) -> bool {
    with_cache(|cache| cache.cached_prefix(lookup(mount, start_inode, path, true, true, uid, gid)))
}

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
    with_cache(|cache| {
        let (shard, current) = if fc_shard < crate::file_cache::NUM_SHARDS {
            (fc_shard, crate::file_cache::shard_seq(fc_shard))
        } else {
            (usize::from(u8::MAX), 0)
        };
        cache.cache_stat(
            lookup(mount, start_inode, path, absolute, follow, uid, gid),
            proof,
            Some(to_cached_metadata(meta)),
            shard,
            fc_seq,
            wb_seq,
            current,
        );
    });
}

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
    with_cache(|cache| {
        cache.cache_stat(
            lookup(mount, start_inode, path, absolute, follow, uid, gid),
            proof,
            None,
            0,
            0,
            0,
            0,
        );
    });
}

pub fn stats() -> Stats {
    with_cache(|c| Stats {
        dcache_hits: c.stats(0),
        dcache_neg_hits: c.stats(1),
        dcache_misses: c.stats(2),
        icache_hits: c.stats(3),
        icache_misses: c.stats(4),
        dircache_hits: c.stats(5),
        dircache_misses: c.stats(6),
        dircache_bytes: c.stats(7) as usize,
    })
}

pub fn namespace_gen() -> u64 {
    with_cache(SharedCache::namespace_gen)
}

pub fn bump_namespace_gen() -> u64 {
    change(|c| c.bump(1))
}

pub fn icache_epoch() -> u64 {
    with_cache(SharedCache::icache_epoch)
}

pub fn bump_icache_epoch() -> u64 {
    change(|c| c.bump(6))
}

#[allow(dead_code)]
pub fn dir_tree_epoch() -> u64 {
    with_cache(SharedCache::dir_tree_epoch)
}

#[allow(dead_code)]
pub fn bump_dir_tree_epoch() -> u64 {
    change(|c| c.bump(4))
}

pub fn writeback_seq() -> u64 {
    with_cache(SharedCache::writeback_seq)
}

#[allow(dead_code)]
pub fn bump_writeback_seq() -> u64 {
    with_cache(|c| c.bump(8))
}

pub fn has_pending_namespace() -> bool {
    pending_namespace_count() != 0
}

pub fn pending_namespace_count() -> usize {
    with_cache(SharedCache::pending_count)
}

pub fn has_linked_pending_nodes(mount: Option<u64>) -> bool {
    with_cache(|c| c.pending_count() != 0 && c.oldest_created_ns(mount).is_some())
}

pub fn resolve_live_inode(mount: u64, inode: u32) -> u32 {
    if !is_virtual_inode(inode) {
        return inode;
    }
    with_cache(|c| c.resolve_live_inode(mount, inode))
}

pub fn resolve_path_metadata(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
) -> ResolveOutcome {
    resolve_path_metadata_with_proof(mount, start_inode, path, absolute, follow_links, uid, gid).0
}

pub fn resolve_path_metadata_with_proof(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
) -> (ResolveOutcome, Option<StatCacheProof>) {
    with_cache(|c| {
        c.resolve(
            lookup(mount, start_inode, path, absolute, follow_links, uid, gid),
            false,
        )
    })
}

pub fn resolve_path_traversal(
    mount: u64,
    start_inode: u32,
    path: &str,
    absolute: bool,
    follow_links: bool,
    uid: u32,
    gid: u32,
) -> ResolveOutcome {
    with_cache(|c| {
        c.resolve(
            lookup(mount, start_inode, path, absolute, follow_links, uid, gid),
            true,
        )
        .0
    })
}

pub fn resolve_parent<'a>(
    mount: u64,
    start_inode: u32,
    path: &'a str,
    absolute: bool,
    follow_intermediate: bool,
    uid: u32,
    gid: u32,
) -> Option<(u32, &'a str)> {
    with_cache(|c| {
        c.resolve_parent(lookup(
            mount,
            start_inode,
            path,
            absolute,
            follow_intermediate,
            uid,
            gid,
        ))
    })
}

pub fn get_inode(mount: u64, inode: u32) -> Option<IcacheHit> {
    with_cache(|c| c.get_inode(mount, inode, current_cpu_slot()))
}

pub fn put_inode_if_gen(
    mount: u64,
    meta: aluminos_ext4::Metadata,
    file_cache_gen: u64,
    expected_ns_gen: u64,
    expected_epoch: u64,
) {
    with_cache(|c| {
        c.put_inode(
            mount,
            to_cached_metadata(meta),
            file_cache_gen,
            expected_ns_gen,
            expected_epoch,
        )
    });
}

pub fn put_dentry_if_gen(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    value: DcacheValue,
    expected_ns_gen: u64,
) {
    with_cache(|c| c.put_dentry(mount, parent_inode, name, value, expected_ns_gen));
}

#[allow(dead_code)]
pub fn invalidate_dentry(mount: u64, parent_inode: u32, name: &[u8]) {
    with_cache(|c| c.invalidate_dentry(mount, parent_inode, name));
}

pub fn invalidate_inode(mount: u64, inode: u32) {
    with_cache(|c| c.invalidate_inode(mount, inode));
}

pub fn on_writeback_complete(mount: u64, inode: u32, committed_size: Option<u64>, new_fc_gen: u64) {
    with_cache(|c| c.writeback(mount, inode, committed_size, new_fc_gen));
}

#[allow(dead_code)]
pub fn invalidate_dir_stat(mount: u64, inode: u32) {
    with_cache(|c| c.invalidate_dir_stat(mount, inode));
}

#[allow(dead_code)]
pub fn update_size(mount: u64, inode: u32, new_size: u64) {
    with_cache(|c| c.update_size(mount, inode, new_size));
}

pub fn get_dir(mount: u64, dir_inode: u32) -> Option<Arc<[CachedDirEntry]>> {
    with_cache(|c| c.get_dir(mount, dir_inode, current_cpu_slot()))
}

pub fn list_virtual_children(mount: u64, dir_inode: u32) -> Vec<CachedDirEntry> {
    with_cache(|c| {
        if c.pending_count() == 0 {
            Vec::new()
        } else {
            c.list_children(mount, dir_inode)
        }
    })
}

pub fn has_virtual_children(mount: u64, dir_inode: u32) -> bool {
    with_cache(|c| c.pending_count() != 0 && c.has_children(mount, dir_inode))
}

pub fn lookup_virtual_child(mount: u64, parent_ino: u32, name: &[u8]) -> Option<(u32, EntryKind)> {
    with_cache(|c| c.lookup_child(mount, parent_ino, name))
}

pub fn get_virtual_meta(mount: u64, vino: u32) -> Option<aluminos_ext4::Metadata> {
    with_cache(|c| c.get_meta(mount, vino).map(from_cached_metadata))
}

pub fn on_virtual_open(mount: u64, vino: u32) -> bool {
    is_virtual_inode(vino) && with_cache(|c| c.on_open(mount, vino))
}

pub fn on_virtual_close(mount: u64, vino: u32) -> bool {
    is_virtual_inode(vino) && with_cache(|c| c.on_close(mount, vino))
}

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
    with_cache(|cache| {
        cache
            .try_create(PendingChange {
                mount,
                parent: parent_ino,
                meta: to_cached_metadata(parent_meta),
                name,
                kind,
                perm: perm_bits,
                uid,
                gid,
                now: now_ns,
                ts: CachedTimestamp {
                    seconds: ts.seconds,
                    nanoseconds: ts.nanoseconds,
                },
                open: open_on_create,
                exclusive: exclusive_on_disk_check,
            })
            .map(|result| result.map(from_cached_metadata))
    })
}

pub fn reap_unlinked_virtual(mount: u64, vino: u32) {
    with_cache(|c| c.reap_unlinked(mount, vino));
}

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
    let (vino, kind) = lookup_virtual_child(mount, parent_ino, name)?;
    let open =
        |ino| crate::file_cache::has_open_handles(crate::file_cache::InodeKey::new(mount, ino));
    let external_open = kind == EntryKind::Regular && open(vino);
    let result = change(|cache| {
        cache.try_remove(PendingChange {
            mount,
            parent: parent_ino,
            meta: to_cached_metadata(parent_meta),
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
            ts: CachedTimestamp {
                seconds: ts.seconds,
                nanoseconds: ts.nanoseconds,
            },
            open: external_open,
            exclusive: false,
        })
    })?;
    // A regular file can be opened between the first probe and inode invalidation.
    Some(result.map(|mut removed| {
        if removed.discard_cache_now && removed.kind == EntryKind::Regular && open(removed.vino) {
            removed.discard_cache_now = false;
        }
        removed
    }))
}

pub fn begin_materialize_step_for_target(mount: u64, target_vino: u32) -> MaterializeTarget {
    with_cache(|c| c.begin_target(mount, target_vino))
}

pub fn begin_next_eligible_materialize_step(
    mount: u64,
    now_ns: u64,
    expire_ns: u64,
    force_all: bool,
) -> Option<MaterializeStep> {
    with_cache(|c| c.begin_next(mount, now_ns, expire_ns, force_all))
}

pub fn abort_materializing(mount: u64, vino: u32) {
    with_cache(|c| c.abort(mount, vino));
}

pub fn discard_unmaterializable(mount: u64, vino: u32) {
    change(|c| c.discard(mount, vino));
}

pub fn commit_materialized(mount: u64, vino: u32, real_meta: aluminos_ext4::Metadata, fc_gen: u64) {
    change(|c| c.commit(mount, vino, to_cached_metadata(real_meta), fc_gen));
}

pub fn put_dir_if_gen(
    mount: u64,
    dir_inode: u32,
    entries: Arc<[CachedDirEntry]>,
    expected_ns_gen: u64,
) {
    with_cache(|c| c.put_dir(mount, dir_inode, &entries, expected_ns_gen));
}

#[allow(dead_code)]
pub fn invalidate_dir(mount: u64, dir_inode: u32) {
    with_cache(|c| c.invalidate_dir(mount, dir_inode));
}

pub fn on_create(mount: u64, parent_inode: u32, name: &[u8], new_inode: Option<u32>) {
    change(|c| c.create(mount, parent_inode, name, new_inode, None));
}

pub fn on_create_with_kind(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    new_inode: u32,
    kind: EntryKind,
) {
    change(|c| c.create(mount, parent_inode, name, Some(new_inode), Some(kind)));
}

pub fn on_remove_prepare(mount: u64, parent_inode: u32, name: &[u8]) -> SinglePrep {
    SinglePrep(with_cache(|c| c.prepare(mount, parent_inode, name, None)))
}

pub fn on_remove_commit_inode(
    mount: u64,
    parent_inode: u32,
    name: &[u8],
    removed_inode: u32,
    prep: SinglePrep,
) {
    change(|c| c.remove(mount, parent_inode, name, removed_inode, prep.0));
}

pub fn on_rename_prepare(
    mount: u64,
    src_parent: u32,
    old_name: &[u8],
    dst_parent: u32,
    new_name: &[u8],
) -> RenamePrep {
    RenamePrep(with_cache(|c| {
        c.prepare(mount, src_parent, old_name, Some((dst_parent, new_name)))
    }))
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
    let files = inodes.map(|inode| {
        !known_regular
            && inode != 0
            && crate::file_cache::known_logical_size(crate::file_cache::InodeKey::new(mount, inode))
                .is_some()
    });
    change(|c| {
        c.rename(
            mount,
            (src_parent, old_name),
            (dst_parent, new_name),
            inodes,
            prep.0,
            known_regular,
            files,
        )
    });
}

pub fn on_link_prepare(mount: u64, src_parent: u32, old_name: &[u8]) -> SinglePrep {
    on_remove_prepare(mount, src_parent, old_name)
}

pub fn on_link_commit_inode(
    mount: u64,
    dst_parent: u32,
    new_name: &[u8],
    target_inode: u32,
    prep: SinglePrep,
) {
    change(|c| c.link(mount, dst_parent, new_name, target_inode, prep.0));
}

pub fn on_chmod(mount: u64, inode: u32) {
    change(|c| c.chmod(mount, inode));
}
