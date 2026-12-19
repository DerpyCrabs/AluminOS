#![allow(unsafe_code)]
//! Ownership and borrowing rules for the VFS C ABI.

use crate::vfs_cache::{CachedDirEntry, CompactName, EntryKind, Lookup, Mutation, PendingChange};
use alloc::vec::Vec;
use core::num::NonZeroUsize;

mod abi {
    include!(concat!(env!("OUT_DIR"), "/vfs_cache_ffi.rs"));
}

pub(crate) use abi::{
    ABORT, ACCESS, ALREADY, BACKEND, BUSY, BYTES, CHMOD, COMMIT, CREATE, CURSOR, Config, DCACHE,
    DENIED, DIRCACHE, DIRECTORY, DISCARD, DROP, Dentry, EXISTS, FULL, FastStat, Hit, IC, ICACHE,
    INVALID, IS_DIR, LINK, MISSING, MaterializeStep, Metadata, NEGATIVE, NODES, NOT_DIR,
    NOT_DIRECTORY, NOT_EMPTY, NS, OPEN_DIRECTORY, POSITIVE, Pair, Prep, Proof, REGULAR, REMOVE,
    RENAME, SIZE, STALE, STEP, SYMLINK, TREE, Timestamp, WAIT, WB, WRITEBACK,
};

// Only these owners construct handles. A call borrows its owner and any slices
// until it returns. Cache operations synchronize internally, radix writes
// require exclusive access, and only Drop consumes a handle.
macro_rules! call {
    ($function:ident($($arg:expr),* $(,)?)) => {{
        // SAFETY: the private adapters below pair each handle with its ABI
        // and derive all buffer lengths from live slices.
        unsafe { abi::$function($($arg),*) }
    }};
}

fn bytes(s: &[u8]) -> abi::Bytes {
    abi::Bytes {
        ptr: s.as_ptr(),
        len: s.len(),
    }
}

pub(crate) fn shard(mount: u64, parent: u32, name: &[u8]) -> usize {
    call!(vc_shard(mount, parent, bytes(name)))
}

fn path(q: Lookup<'_>) -> abi::Path {
    abi::Path {
        mount: q.mount,
        start: q.start,
        path: bytes(q.path.as_bytes()),
        absolute: q.absolute,
        follow: q.follow,
        uid: q.uid,
        gid: q.gid,
        cpu: q.cpu,
    }
}

struct Handle(NonZeroUsize);

impl Handle {
    fn new(ptr: *mut u8) -> Self {
        Self(NonZeroUsize::new(ptr.expose_provenance()).expect("VFS allocation failed"))
    }

    fn ptr(&self) -> *mut u8 {
        core::ptr::with_exposed_provenance_mut(self.0.get())
    }
}

/// A shared cache with internally synchronized shards.
pub struct SharedCache(Handle);

impl Drop for SharedCache {
    fn drop(&mut self) {
        call!(vc_destroy(self.0.ptr()));
    }
}

impl SharedCache {
    pub fn kernel(heap: usize) -> Self {
        Self(Handle::new(call!(vc_new_kernel(heap))))
    }

    pub(crate) fn configured(config: Config) -> Self {
        Self(Handle::new(call!(vc_new(config))))
    }

    pub(crate) fn counter(&self, index: usize) -> u64 {
        call!(vc_counter(self.0.ptr(), index))
    }

    pub fn bump(&self, mask: u32) -> u64 {
        call!(vc_bump(self.0.ptr(), mask))
    }

    pub fn stats(&self, index: usize) -> u64 {
        call!(vc_stats(self.0.ptr(), index))
    }

    pub(crate) fn count(&self, table: usize) -> usize {
        call!(vc_count(self.0.ptr(), table))
    }

    #[cfg(test)]
    pub(crate) fn sequence(&self, index: usize) -> u64 {
        call!(vc_seq(self.0.ptr(), index))
    }

    pub(crate) fn dget(
        &self,
        m: u64,
        parent: u32,
        name: &[u8],
        follow: bool,
        uid: u32,
        gid: u32,
        peek: bool,
    ) -> Dentry {
        call!(vc_dget(
            self.0.ptr(),
            m,
            parent,
            bytes(name),
            follow,
            uid,
            gid,
            peek
        ))
    }

    pub(crate) fn dput(&self, m: u64, parent: u32, name: &[u8], value: Dentry, ns: u64) -> bool {
        call!(vc_dput(self.0.ptr(), m, parent, bytes(name), value, ns))
    }

    pub(crate) fn iget(&self, m: u64, ino: u32, cpu: usize) -> Hit {
        call!(vc_iget(self.0.ptr(), m, ino, cpu))
    }

    pub(crate) fn iput(&self, m: u64, meta: Metadata, fc: u64, ns: u64, epoch: u64) -> bool {
        call!(vc_iput(self.0.ptr(), m, meta, fc, ns, epoch))
    }

    pub(crate) fn update(&self, m: u64, ino: u32, op: u32, size: u64, fc: u64) -> bool {
        call!(vc_update(self.0.ptr(), m, ino, op, size, fc))
    }

    pub(crate) fn invalidate(&self, table: usize, m: u64, ino: u32, name: &[u8]) -> usize {
        call!(vc_invalidate(self.0.ptr(), table, m, ino, bytes(name)))
    }

    pub(crate) fn invalidate_mount(&self, m: u64) {
        call!(vc_invalidate_mount(self.0.ptr(), m));
    }

    pub(crate) fn directory(&self, m: u64, ino: u32, cpu: usize) -> Option<Snapshot> {
        Snapshot::take(call!(vc_dir_get(self.0.ptr(), m, ino, cpu)))
    }

    pub(crate) fn publish(&self, m: u64, ino: u32, snapshot: &Snapshot, ns: u64) -> isize {
        call!(vc_dir_put(self.0.ptr(), m, ino, snapshot.0.ptr(), ns))
    }

    pub(crate) fn edit(&self, m: u64, ino: u32, entry: &CachedDirEntry, remove: bool) -> isize {
        call!(vc_dir_edit(self.0.ptr(), m, ino, raw_entry(entry), remove))
    }

    pub fn resolve_live_inode(&self, m: u64, ino: u32) -> u32 {
        call!(vc_live(self.0.ptr(), m, ino))
    }

    pub fn oldest_created_ns(&self, mount: Option<u64>) -> Option<u64> {
        let age = call!(vc_pending_oldest(
            self.0.ptr(),
            mount.unwrap_or(0),
            mount.is_none()
        ));
        age.found.then_some(age.created)
    }

    pub(crate) fn pending_lookup(&self, m: u64, parent: u32, name: &[u8]) -> Dentry {
        call!(vc_pending_lookup(self.0.ptr(), m, parent, bytes(name)))
    }

    pub(crate) fn pending_meta(&self, m: u64, ino: u32) -> Hit {
        call!(vc_pending_meta(self.0.ptr(), m, ino))
    }

    pub(crate) fn pending_handle(&self, m: u64, ino: u32, op: u32) -> bool {
        call!(vc_pending_handle(self.0.ptr(), m, ino, op))
    }

    pub fn list_children(&self, m: u64, parent: u32) -> Vec<CachedDirEntry> {
        Snapshot::take(call!(vc_pending_list(self.0.ptr(), m, parent)))
            .map_or_else(Vec::new, |s| s.entries())
    }

    pub fn has_children(&self, m: u64, parent: u32) -> bool {
        call!(vc_pending_children(self.0.ptr(), m, parent)) != 0
    }

    pub(crate) fn change(&self, r: PendingChange<'_>, remove: bool) -> abi::Change {
        let request = abi::Request {
            mount: r.mount,
            parent: r.parent,
            meta: r.meta.into(),
            name: bytes(r.name),
            kind: r.kind.code(),
            perm: r.perm,
            uid: r.uid,
            gid: r.gid,
            now: r.now,
            ts: r.ts.into(),
            open: r.open,
            exclusive: r.exclusive,
        };
        call!(vc_pending_change(self.0.ptr(), request, remove))
    }

    pub(crate) fn begin(
        &self,
        m: u64,
        ino: u32,
        next: bool,
        now: u64,
        expiry: u64,
        force: bool,
    ) -> MaterializeStep {
        call!(vc_begin(self.0.ptr(), m, ino, next, now, expiry, force))
    }

    pub(crate) fn finish(
        &self,
        m: u64,
        ino: u32,
        op: u32,
        meta: Metadata,
        fc: u64,
    ) -> MaterializeStep {
        call!(vc_finish(self.0.ptr(), m, ino, op, meta, fc))
    }

    pub(crate) fn prepare_raw(
        &self,
        m: u64,
        parent: u32,
        name: &[u8],
        dst: Option<(u32, &[u8])>,
    ) -> Prep {
        let (other, new_name) = dst.unwrap_or_default();
        call!(vc_prepare(
            self.0.ptr(),
            m,
            parent,
            bytes(name),
            other,
            bytes(new_name),
            dst.is_some()
        ))
    }

    pub(crate) fn mutate(&self, r: Mutation<'_>, prep: Prep) {
        let op = abi::Mutation {
            op: r.op,
            mount: r.mount,
            parent: r.parent,
            name: bytes(r.name),
            dst_parent: r.dst_parent,
            dst_name: bytes(r.dst_name),
            inode: r.inode.unwrap_or_default(),
            other: r.other,
            kind: r.kind.map_or(0, EntryKind::code),
            has_inode: r.inode.is_some(),
            known_regular: r.known_regular,
            src_file: r.files[0],
            dst_file: r.files[1],
        };
        call!(vc_mutate(self.0.ptr(), op, prep));
    }

    pub(crate) fn fast_get(&self, q: Lookup<'_>, sequences: &[u64]) -> FastStat {
        call!(vc_fast_get(
            self.0.ptr(),
            path(q),
            sequences.as_ptr(),
            sequences.len()
        ))
    }

    pub(crate) fn fast_put(&self, q: Lookup<'_>, stat: FastStat, current_fc: u64) -> bool {
        call!(vc_fast_put(self.0.ptr(), path(q), stat, current_fc))
    }

    pub fn cached_prefix(&self, q: Lookup<'_>) -> bool {
        call!(vc_cached_prefix(self.0.ptr(), path(q)))
    }

    pub(crate) fn walk(&self, q: Lookup<'_>, traverse: bool, parent: bool) -> abi::Resolution {
        call!(vc_resolve(self.0.ptr(), path(q), traverse, parent))
    }
}

fn raw_entry(e: &CachedDirEntry) -> abi::Entry {
    abi::Entry {
        inode: e.inode,
        kind: e.kind.code(),
        name: bytes(e.name.as_bytes()),
    }
}

pub(crate) struct Snapshot(Handle);

impl Drop for Snapshot {
    fn drop(&mut self) {
        call!(vc_snapshot_drop(self.0.ptr()));
    }
}

impl Snapshot {
    fn take(p: *mut u8) -> Option<Self> {
        (!p.is_null()).then(|| Self(Handle::new(p)))
    }

    pub(crate) fn new(entries: &[CachedDirEntry]) -> Option<Self> {
        let rows: Vec<_> = entries.iter().map(raw_entry).collect();
        Self::take(call!(vc_snapshot_new(rows.as_ptr(), rows.len())))
    }

    pub(crate) fn id(&self) -> usize {
        self.0.0.get()
    }

    pub(crate) fn entries(&self) -> Vec<CachedDirEntry> {
        let len = call!(vc_snapshot_len(self.0.ptr()));
        let mut result = Vec::with_capacity(len);
        let mut page = [abi::Entry {
            inode: 0,
            kind: 0,
            name: bytes(&[]),
        }; 32];
        while result.len() < len {
            let count = call!(vc_snapshot_page(
                self.0.ptr(),
                result.len(),
                page.as_mut_ptr(),
                page.len()
            ));
            assert!(count > 0);
            for e in &page[..count] {
                // SAFETY: the snapshot pins every name through the copy.
                let name = if e.name.len == 0 {
                    &[][..]
                } else {
                    unsafe { core::slice::from_raw_parts(e.name.ptr, e.name.len) }
                };
                result.push(CachedDirEntry {
                    inode: e.inode,
                    kind: EntryKind::decode(e.kind),
                    name: CompactName::from_bytes(name),
                });
            }
        }
        result
    }
}

pub(crate) struct Radix(Handle);

impl Drop for Radix {
    fn drop(&mut self) {
        call!(vc_xa_destroy(self.0.ptr()));
    }
}

impl Radix {
    pub(crate) fn new() -> Self {
        Self(Handle::new(call!(vc_xa_new())))
    }

    pub(crate) fn shape(&self) -> abi::Shape {
        call!(vc_xa_shape(self.0.ptr()))
    }

    pub(crate) fn get(&self, index: u64) -> Option<usize> {
        let p = call!(vc_xa_get(self.0.ptr(), index));
        p.found.then_some(p.value as usize)
    }

    pub(crate) fn put(&mut self, index: u64, token: usize) -> Option<usize> {
        let p = call!(vc_xa_put(self.0.ptr(), index, token as u64));
        assert!(!p.failed, "VFS radix allocation failed");
        p.found.then_some(p.value as usize)
    }

    pub(crate) fn remove(&mut self, index: u64) -> Option<usize> {
        let p = call!(vc_xa_remove(self.0.ptr(), index));
        p.found.then_some(p.value as usize)
    }

    pub(crate) fn read(&self, start: u64, end: u64, out: &mut [Pair]) -> usize {
        call!(vc_xa_range(
            self.0.ptr(),
            start,
            end,
            out.as_mut_ptr(),
            out.len(),
            false
        ))
    }

    pub(crate) fn drain(&mut self, start: u64, end: u64, out: &mut [Pair]) -> usize {
        call!(vc_xa_range(
            self.0.ptr(),
            start,
            end,
            out.as_mut_ptr(),
            out.len(),
            true
        ))
    }
}
