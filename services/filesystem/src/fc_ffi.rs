#![allow(unsafe_code)]
//! Ownership boundary for the shared file cache. The handle owns its hooks,
//! pins borrow the handle, and each detached plan has one completion ticket.

use crate::Error;
use crate::folio_pool::PageBlock;
use crate::page_cache::{
    CleanPageBacking, FolioBytes, InodeKey, InodeStatOverlay, Policy, ReadResult, WritebackPlan,
};
use alloc::{boxed::Box, sync::Arc, vec, vec::Vec};
use core::{num::NonZeroUsize, ptr, slice};

#[allow(dead_code)]
mod abi {
    include!(concat!(env!("OUT_DIR"), "/file_cache_ffi.rs"));
}

pub use abi::{
    APPEND, DISCARD, IF_KNOWN, NEW_INODE, POSITIONAL, Pressure, SEED, State, Stats, THROUGH, TRIM,
    TRUNCATE, UNLINK, UNLINK_GEN, Write, Written,
};
pub(crate) use abi::{fc_class, fc_valid};

// SAFETY: Only this module supplies handles, tokens and pointers to the ABI.
// Each call borrows its inputs and derives lengths from the live slices.
macro_rules! call {
    ($function:ident($($arg:expr),* $(,)?)) => {{
        unsafe { abi::$function($($arg),*) }
    }};
}

impl From<InodeKey> for abi::Key {
    fn from(k: InodeKey) -> Self {
        Self {
            mount: k.mount,
            inode: k.inode,
        }
    }
}

impl abi::Size {
    fn value(self) -> Option<u64> {
        self.known.then_some(self.value)
    }
}

impl From<Option<u32>> for abi::Generation {
    fn from(g: Option<u32>) -> Self {
        Self {
            known: g.is_some(),
            value: g.unwrap_or_default(),
        }
    }
}

impl abi::State {
    fn overlay(self) -> InodeStatOverlay {
        InodeStatOverlay {
            pending: self.dirty || self.flight,
            logical_size: self.size.value(),
            generation: self.generation,
        }
    }
}

pub trait Host: Send + Sync + 'static {
    fn guard(&self) -> impl Sized {}
    fn acquire(&self, pages: usize, align: usize) -> Option<Box<dyn PageBlock>>;
    fn complete(&self, _key: InodeKey, _size: Option<u64>, _generation: u64) {}
    // The ABI exposes a view token, while whole-file users need the original Arc.
    fn remember(&self, _token: usize, _bytes: &Arc<Vec<u8>>) {}
    fn lookup(&self, _token: usize) -> Option<Arc<Vec<u8>>> {
        None
    }
    fn forget(&self, _token: usize) {}
}

enum Backing {
    Block(Box<dyn PageBlock>),
    Shared(FolioBytes, usize),
}

extern "C" fn acquire<H: Host>(ctx: usize, pages: usize, align: usize) -> abi::Frame {
    // SAFETY: the boxed host stays at this address through fc_destroy.
    let host = unsafe { &*ptr::with_exposed_provenance::<H>(ctx) };
    let Some(block) = host.acquire(pages, align) else {
        return abi::Frame::default();
    };
    let mut backing = Box::new(Backing::Block(block));
    let Backing::Block(block) = &mut *backing else {
        unreachable!()
    };
    let phys = block.phys_addr();
    let bytes = block.as_bytes_mut();
    let mut frame = abi::Frame {
        data: bytes.as_mut_ptr().expose_provenance(),
        bytes: bytes.len(),
        phys,
        token: 0,
    };
    frame.token = Box::into_raw(backing).expose_provenance();
    frame
}

extern "C" fn release<H: Host>(ctx: usize, frame: *const abi::Frame) -> abi::dl_callback_unit {
    // SAFETY: acquire and adopt transfer one box each. The final reference
    // returns that box exactly once while the boxed host is still live.
    let (host, backing) = unsafe {
        (
            &*ptr::with_exposed_provenance::<H>(ctx),
            Box::from_raw(ptr::with_exposed_provenance_mut::<Backing>((*frame).token)),
        )
    };
    if let Backing::Shared(FolioBytes::Heap(_), token) = &*backing
        && *token != 0
    {
        host.forget(*token);
    }
    abi::dl_callback_unit { value: 0 }
}

extern "C" fn complete<H: Host>(
    ctx: usize,
    key: *const abi::Key,
    size: *const abi::Size,
    generation: u64,
) -> abi::dl_callback_unit {
    // SAFETY: the caller holds the inode lock and both arguments are live for this call.
    let (host, k, size) = unsafe { (&*ptr::with_exposed_provenance::<H>(ctx), *key, *size) };
    host.complete(InodeKey::new(k.mount, k.inode), size.value(), generation);
    abi::dl_callback_unit { value: 0 }
}

pub struct Cache<H: Host> {
    handle: NonZeroUsize,
    host: Box<H>,
}

impl<H: Host> Drop for Cache<H> {
    fn drop(&mut self) {
        assert!(call!(fc_destroy(self.ptr())));
    }
}

impl<H: Host> Cache<H> {
    pub fn new(host: H, heap: usize, ram: usize) -> Self {
        let host = Box::new(host);
        let hooks = abi::Hooks {
            ctx: ptr::from_ref(&*host).expose_provenance(),
            acquire: Some(acquire::<H>),
            release: Some(release::<H>),
            complete: Some(complete::<H>),
        };
        let raw = call!(fc_new(hooks, heap, ram));
        Self {
            handle: NonZeroUsize::new(raw.expose_provenance()).expect("file cache allocation"),
            host,
        }
    }

    fn ptr(&self) -> *mut u8 {
        ptr::with_exposed_provenance_mut(self.handle.get())
    }

    pub fn memory(&self, heap: usize, used: usize, ram: usize) {
        call!(fc_memory(self.ptr(), heap, used, ram))
    }

    pub fn stats(&self) -> Stats {
        call!(fc_stats(self.ptr()))
    }
    pub fn pressure(&self) -> Pressure {
        call!(fc_pressure(self.ptr()))
    }
    pub fn policy(&self) -> Policy {
        let p = call!(fc_policy(self.ptr()));
        Policy {
            bg_threshold: p.background,
            hard_limit: p.hard,
            clean_limit: p.clean,
            clean_target: p.target,
            dirty_expire_ns: p.expire,
            writeback_interval_ns: p.interval,
            per_inode_pass_bytes: p.pass,
        }
    }

    pub fn sequence(&self, shard: usize) -> u64 {
        call!(fc_seq(self.ptr(), shard))
    }
    pub fn epoch(&self, k: InodeKey) -> u64 {
        call!(fc_epoch(self.ptr(), k.into()))
    }
    pub fn rekey(&self, cpu: usize, old: InodeKey, new: InodeKey, generation: u32) {
        assert!(call!(fc_rekey(
            self.ptr(),
            cpu,
            old.into(),
            new.into(),
            generation
        )));
    }

    pub fn open(&self, cpu: usize, k: InodeKey, generation: Option<u32>, plain: bool) -> u32 {
        let r = call!(fc_open(self.ptr(), cpu, k.into(), generation.into(), plain));
        assert!(r.ok, "file cache open allocation");
        r.errseq
    }

    pub fn close(&self, cpu: usize, k: InodeKey) -> bool {
        call!(fc_close(self.ptr(), cpu, k.into()))
    }
    pub fn change(&self, cpu: usize, k: InodeKey, op: u32, a: u64, b: u64) {
        assert!(call!(fc_change(self.ptr(), cpu, k.into(), op, a, b)));
    }

    fn query(
        &self,
        k: InodeKey,
        mode: u32,
        disk: u64,
        ext: Option<u32>,
        expected: Option<u64>,
    ) -> State {
        let expected = abi::Size {
            known: expected.is_some(),
            value: expected.unwrap_or_default(),
        };
        call!(fc_query(
            self.ptr(),
            k.into(),
            mode,
            disk,
            ext.into(),
            expected
        ))
    }

    pub fn state(&self, k: InodeKey, disk: u64) -> State {
        self.query(k, abi::STATE, disk, None, None)
    }
    pub fn overlay(&self, k: InodeKey) -> InodeStatOverlay {
        self.query(k, abi::OVERLAY, 0, None, None).overlay()
    }
    pub fn known_size(&self, k: InodeKey) -> Option<u64> {
        self.query(k, abi::EFFECTIVE, 0, None, None).size.value()
    }
    pub fn try_open(
        &self,
        k: InodeKey,
        disk: u64,
        ext: Option<u32>,
        expected: Option<u64>,
    ) -> (InodeStatOverlay, bool, Option<u32>) {
        let r = self.query(k, abi::TRY_OPEN, disk, ext, expected);
        (r.overlay(), r.cached, r.opened.then_some(r.errseq))
    }

    pub fn read(&self, cpu: usize, k: InodeKey, offset: u64, dst: &mut [u8]) -> ReadResult {
        let r = call!(fc_read(
            self.ptr(),
            cpu,
            k.into(),
            offset,
            dst.as_mut_ptr(),
            dst.len()
        ));
        ReadResult {
            bytes: r.bytes,
            hit: r.hit,
            generation: r.generation,
            logical_size: r.size.value(),
            has_dirty: r.pending,
        }
    }

    pub fn finish_read(
        &self,
        k: InodeKey,
        offset: u64,
        dst: &mut [u8],
        got: usize,
        generation: u64,
    ) -> (usize, bool) {
        let r = call!(fc_finish_read(
            self.ptr(),
            k.into(),
            offset,
            dst.as_mut_ptr(),
            dst.len(),
            got,
            generation
        ));
        (r.bytes, r.cacheable)
    }

    pub fn write(&self, cpu: usize, k: InodeKey, write: Write, src: &[u8]) -> Written {
        call!(fc_write(
            self.ptr(),
            cpu,
            k.into(),
            write,
            src.as_ptr(),
            src.len()
        ))
    }

    pub fn needed(&self, mount: u64, now: u64, failed: bool) -> bool {
        call!(fc_needed(self.ptr(), mount, now, failed))
    }

    pub fn reclaim(&self, cpu: usize, bytes: usize) -> usize {
        call!(fc_reclaim(self.ptr(), cpu, bytes))
    }
    pub(crate) fn count(&self, index: usize) -> u64 {
        call!(fc_pool_count(self.ptr(), index))
    }
    pub fn drain_pool(&self, nonblocking: bool) -> usize {
        call!(fc_pool_drain(self.ptr(), nonblocking))
    }
    pub(crate) fn allocate(&self, cpu: usize, n: usize, zero: bool) -> Option<Pin<'_, H>> {
        let view = call!(fc_alloc(self.ptr(), cpu, n, zero));
        self.pin(cpu, view)
    }

    fn pin(&self, cpu: usize, view: abi::View) -> Option<Pin<'_, H>> {
        (view.token != 0).then(|| Pin {
            cache: self,
            view,
            cpu,
        })
    }

    fn adopt(&self, bytes: FolioBytes) -> abi::View {
        let backing = Box::into_raw(Box::new(Backing::Shared(bytes, 0)));
        let token = backing.expose_provenance();
        // SAFETY: this new box is private until the first pin is published.
        // On rejection we return it through the same release hook.
        let Backing::Shared(bytes, id) = (unsafe { &mut *backing }) else {
            unreachable!()
        };
        let data = bytes.as_slice();
        let frame = abi::Frame {
            token,
            data: data.as_ptr().expose_provenance(),
            bytes: data.len(),
            phys: bytes
                .phys_addr()
                .filter(|p| p % 4096 == 0)
                .unwrap_or_default(),
        };
        let view = call!(fc_adopt(self.ptr(), frame, frame.bytes));
        if view.token != 0 {
            *id = view.token;
            if let FolioBytes::Heap(v) = bytes {
                self.host.remember(*id, v);
            }
        } else {
            release::<H>(ptr::from_ref(&*self.host).expose_provenance(), &frame);
        }
        view
    }

    pub fn put(
        &self,
        cpu: usize,
        k: InodeKey,
        index: u64,
        whole: bool,
        generation: u64,
        bytes: FolioBytes,
    ) -> bool {
        let Some(pin) = self.pin(cpu, self.adopt(bytes)) else {
            return false;
        };
        call!(fc_put(
            self.ptr(),
            cpu,
            k.into(),
            index,
            whole,
            generation,
            pin.view
        ))
    }

    pub fn put_batch(
        &self,
        cpu: usize,
        k: InodeKey,
        index: u64,
        generation: u64,
        slots: &mut [Option<FolioBytes>],
    ) -> usize {
        let mut views = vec![abi::View::default(); slots.len()];
        for (i, slot) in slots.iter().enumerate() {
            if let Some(bytes) = slot {
                views[i] = self.adopt(bytes.clone());
                if views[i].token == 0 {
                    for &held in &views[..i] {
                        drop(self.pin(cpu, held));
                    }
                    return 0;
                }
            }
        }
        let count = call!(fc_put_batch(
            self.ptr(),
            cpu,
            k.into(),
            index,
            generation,
            views.as_mut_ptr(),
            views.len()
        ));
        for (slot, view) in slots.iter_mut().zip(views) {
            if view.token == 0 {
                *slot = None;
            } else {
                drop(self.pin(cpu, view));
            }
        }
        count
    }

    pub fn get(&self, cpu: usize, k: InodeKey, index: u64, whole: bool) -> Option<Pin<'_, H>> {
        let mut view = abi::View::default();
        call!(fc_get(
            self.ptr(),
            cpu,
            k.into(),
            index,
            whole,
            &mut view,
            1
        ));
        self.pin(cpu, view)
    }

    pub fn get_batch(
        &'static self,
        cpu: usize,
        k: InodeKey,
        index: u64,
        out: &mut [Option<FolioBytes>],
    ) -> usize {
        let mut views = vec![abi::View::default(); out.len()];
        let n = call!(fc_get(
            self.ptr(),
            cpu,
            k.into(),
            index,
            false,
            views.as_mut_ptr(),
            views.len()
        ));
        for (slot, view) in out.iter_mut().zip(views).take(n) {
            *slot = Some(self.pin(cpu, view).unwrap().into_bytes());
        }
        n
    }

    pub fn check_errseq(&self, key: InodeKey, seen: u32) -> Option<(u32, Error)> {
        let event = call!(fc_check_errseq(self.ptr(), key.into(), seen));
        let error = match event.code {
            0 => return None,
            1 => Error::InvalidPath,
            2 => Error::NotFound,
            3 => Error::AlreadyExists,
            4 => Error::NotDirectory,
            5 => Error::IsDirectory,
            6 => Error::DirectoryNotEmpty,
            7 => Error::RootRemoval,
            8 => Error::FileTooLarge,
            9 => Error::NoSpace,
            10 => Error::ReadOnly,
            _ => Error::Io,
        };
        Some((event.sequence, error))
    }
}

pub struct Pin<'a, H: Host> {
    cache: &'a Cache<H>,
    view: abi::View,
    cpu: usize,
}

impl<H: Host> Drop for Pin<'_, H> {
    fn drop(&mut self) {
        let _guard = self.cache.host.guard();
        call!(fc_unpin(self.cache.ptr(), self.cpu, self.view.token));
    }
}

impl<H: Host> CleanPageBacking for Pin<'_, H> {
    fn as_bytes(&self) -> &[u8] {
        // SAFETY: a pin retains the full backing until drop, including after eviction.
        unsafe {
            slice::from_raw_parts(ptr::with_exposed_provenance(self.view.data), self.view.len)
        }
    }
    fn phys_addr(&self) -> Option<u64> {
        (self.view.phys != 0).then_some(self.view.phys)
    }
}

impl<H: Host> Pin<'_, H> {
    pub fn generation(&self) -> u64 {
        self.view.generation
    }
    pub fn shared(&self) -> Option<Arc<Vec<u8>>> {
        if self.view.phys == 0 {
            self.cache.host.lookup(self.view.token)
        } else {
            None
        }
    }
}

impl<H: Host> Pin<'static, H> {
    pub fn into_bytes(self) -> FolioBytes {
        match self.shared() {
            Some(bytes) => FolioBytes::Heap(bytes),
            None => FolioBytes::Pages(Arc::new(self)),
        }
    }
}

pub enum Step<'a, H: Host> {
    Clean,
    Orphan,
    Wait,
    Flush(Ticket<'a, H>),
}

pub struct Ticket<'a, H: Host> {
    cache: &'a Cache<H>,
    cpu: usize,
    plan: abi::Plan,
}

impl<H: Host> Cache<H> {
    pub fn step(&self, cpu: usize, k: InodeKey) -> Step<'_, H> {
        let plan = call!(fc_step(self.ptr(), cpu, k.into()));
        match plan.status {
            abi::IDLE => Step::Clean,
            abi::ORPHAN => Step::Orphan,
            abi::WAIT => Step::Wait,
            abi::FLUSH => Step::Flush(Ticket {
                cache: self,
                cpu,
                plan,
            }),
            _ => panic!("writeback snapshot allocation"),
        }
    }

    pub fn batch(
        &self,
        cpu: usize,
        mount: u64,
        now: u64,
        force: bool,
        max: usize,
        bytes: usize,
    ) -> Vec<Ticket<'_, H>> {
        let mut plans = Vec::new();
        if plans.try_reserve_exact(max).is_err() {
            return Vec::new();
        }
        plans.resize(max, abi::Plan::default());
        let n = call!(fc_batch(
            self.ptr(),
            cpu,
            mount,
            now,
            force,
            plans.as_mut_ptr(),
            max,
            bytes
        ));
        plans
            .into_iter()
            .take(n)
            .map(|plan| Ticket {
                cache: self,
                cpu,
                plan,
            })
            .collect()
    }
}

impl<'a, H: Host> Ticket<'a, H> {
    fn run(&self, index: usize) -> (u64, Pin<'a, H>) {
        let cache = self.cache;
        let segment = call!(fc_run(cache.ptr(), self.plan.token, index));
        // A plan may be completed while ext4 still holds a DMA reference.
        let view = call!(fc_clone(cache.ptr(), segment.view));
        (
            segment.offset,
            cache.pin(self.cpu, view).expect("live writeback run"),
        )
    }

    pub fn finish(mut self, cpu: usize, result: Result<(), Error>) {
        self.cpu = cpu;
        self.resolve(result);
    }

    fn resolve(&mut self, result: Result<(), Error>) {
        let _guard = self.cache.host.guard();
        let code = result.err().map_or(0, |e| e as u32 + 1);
        let done = || {
            call!(fc_finish(
                self.cache.ptr(),
                self.cpu,
                self.plan.token,
                code,
                true
            ))
            .done
        };
        if !done() {
            // Restoring dirty holes may need memory. The same ticket is still live.
            self.cache.reclaim(self.cpu, usize::MAX);
            self.cache.drain_pool(true);
            assert!(done(), "writeback recovery allocation");
        }
        self.plan.token = 0;
    }
}

impl<H: Host> Ticket<'static, H> {
    pub fn plan(&self) -> WritebackPlan {
        let p = self.plan;
        let runs = (0..p.runs)
            .map(|i| {
                let (offset, pin) = self.run(i);
                (offset, pin.into_bytes())
            })
            .collect();
        WritebackPlan {
            key: InodeKey::new(p.key.mount, p.key.inode),
            ext4_gen: p.ext.known.then_some(p.ext.value),
            pre_truncate: p.pre_truncate.value(),
            final_size: p.final_size.value(),
            taken_bytes: p.bytes,
            mtime_secs: p.secs,
            mtime_nanos: p.nanos,
            runs,
        }
    }
}

impl<H: Host> Drop for Ticket<'_, H> {
    fn drop(&mut self) {
        if self.plan.token != 0 {
            self.resolve(Err(Error::Io));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::{AtomicUsize, Ordering};

    struct TestHost(Arc<AtomicUsize>);

    impl Host for TestHost {
        fn acquire(&self, _: usize, _: usize) -> Option<Box<dyn PageBlock>> {
            None
        }
        fn complete(&self, _: InodeKey, _: Option<u64>, _: u64) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn batch_generation_and_pin_lifetime() {
        let c = Cache::new(TestHost(Arc::default()), 32 << 20, 0);
        let k = InodeKey::new(1, 120);
        let bytes = Arc::new(vec![1, 2, 3]);
        let weak = Arc::downgrade(&bytes);
        let mut slots = [None, Some(FolioBytes::Heap(bytes))];
        assert_eq!(c.put_batch(5, k, 0, 1, &mut slots), 0);
        assert!(slots[1].is_some());
        assert_eq!(c.put_batch(5, k, 0, 0, &mut slots), 1);
        assert!(slots[1].is_none());
        let pin = c.get(3, k, 1, false).unwrap();
        assert_eq!(c.reclaim(1, 3), 3);
        assert!(c.get(2, k, 1, false).is_none());
        assert_eq!(pin.as_bytes(), [1, 2, 3]);
        drop(pin);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn abandoned_ticket_restores_only_unmodified_bytes() {
        let completions = Arc::new(AtomicUsize::new(0));
        let c = Cache::new(TestHost(completions.clone()), 32 << 20, 0);
        let k = InodeKey::new(1, 121);
        let seq = c.sequence(k.shard_index());
        let epoch = c.epoch(k);
        assert!(c.write(1, k, Write::default(), b"old").wake);
        assert!(c.sequence(k.shard_index()) > seq && c.epoch(k) > epoch);
        let Step::Flush(t) = c.step(2, k) else {
            panic!()
        };
        let (_, held) = t.run(0);
        assert!(matches!(c.step(3, k), Step::Wait));
        assert!(
            c.write(
                4,
                k,
                Write {
                    offset: 1,
                    ..Write::default()
                },
                b"XY"
            )
            .ok
        );
        drop(t);
        assert_eq!(c.check_errseq(k, 0), Some((1, Error::Io)));
        assert_eq!(c.check_errseq(k, 1), None);
        let mut dst = [0; 3];
        assert!(c.read(1, k, 0, &mut dst).hit);
        assert_eq!(&dst, b"oXY");
        let Step::Flush(t) = c.step(2, k) else {
            panic!()
        };
        t.finish(3, Ok(()));
        assert_eq!(held.as_bytes(), b"old");
        assert!(!c.pressure().pending);
        assert_eq!(completions.load(Ordering::Relaxed), 2);
    }
}
