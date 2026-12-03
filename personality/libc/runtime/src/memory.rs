extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
use crate::range_index::RangeIndex;
use crate::native::{Error, NativeServices, PageLease, Result};
use core::{mem::ManuallyDrop, ptr::NonNull};
pub const PAGE_BYTES: usize = 4096;
/// Independent of live allocation capacity: retain at most this many retired
/// backing owners and bytes, never a live foreign allocation or a pin.
pub const CACHE_ENTRIES: usize = 64;
pub const CACHE_BYTES: usize = 128 * 1024 * 1024;
#[derive(Clone, Copy)]
pub(crate) struct Plan { requested: usize, pages: usize, alignment: usize }
impl Plan {
    pub(crate) fn new(size: usize, alignment: usize) -> Result<Self> {
        if alignment < PAGE_BYTES || !alignment.is_power_of_two() || size == 0 {
            return Err(Error::Invalid);
        }
        if size > isize::MAX as usize { return Err(Error::Overflow); }
        let pages = size.checked_add(PAGE_BYTES - 1).ok_or(Error::Overflow)? / PAGE_BYTES;
        Ok(Self { requested: size, pages, alignment })
    }
    pub(crate) fn prepare<B: NativeServices>(&self, backend: &B) -> Result<B::Pages> {
        let lease = backend.allocate_aligned_pages(self.pages, self.alignment / PAGE_BYTES)?;
        if lease.bytes() != self.pages * PAGE_BYTES
            || lease.bytes() % PAGE_BYTES != 0
            || lease.base().as_ptr() as usize % self.alignment != 0 {
            return Err(Error::Io);
        }
        Ok(lease)
    }
}
struct Allocation<P> {
    lease: ManuallyDrop<P>,
    requested: usize,
    pins: usize,
    alignment: usize,
}
struct Cached<P> { lease: ManuallyDrop<P>, alignment: usize }
/// Only the cache can mint this affine unpublished owner. Its consumed
/// preparation runs after Runtime releases metadata locks and masks.
pub(crate) struct Reusable<P>(P);
impl<P: PageLease> Reusable<P> {
    pub(crate) fn into_zeroed(self) -> P {
        // SAFETY: only take_cached constructs this wrapper, after completed
        // foreign access and removal from both the live index and cache. Its
        // affine owner has no pins. Clear padding too, matching fresh pages.
        unsafe { self.0.base().as_ptr().write_bytes(0, self.0.bytes()); }
        self.0
    }
}
/// Detached owners must be dropped outside Runtime metadata locks/masks.
pub struct Retired<P> { leases: [Option<P>; CACHE_ENTRIES + 1], count: usize }
impl<P> Retired<P> {
    fn new() -> Self { Self { leases: core::array::from_fn(|_| None), count: 0 } }
    fn push(&mut self, lease: P) { self.leases[self.count] = Some(lease); self.count += 1; }
}

/// Fixed-capacity owner ledger; metadata is allocated once at construction.
/// Later operations never grow metadata. Dropping it deliberately leaks
/// outstanding leases: live C pointers must never be reclaimed by Rust teardown.
/// Exact free ends foreign ownership; bounded cached backing is released by
/// explicit retire_cached before native mapping/frame-owner shutdown. Without
/// that shutdown boundary, cached owners also remain deliberately retained.
pub struct Ledger<P: PageLease, const N: usize> {
    slots: Box<[Option<Allocation<P>>]>,
    index: RangeIndex<N>,
    pending: usize,
    cached: [Option<Cached<P>>; CACHE_ENTRIES],
    cached_len: usize,
    cached_bytes: usize,
}
impl<P: PageLease, const N: usize> Default for Ledger<P, N> {
    fn default() -> Self {
        Self::try_new().expect("owner-ledger metadata allocation")
    }
}
impl<P: PageLease, const N: usize> Ledger<P, N> {
    /// Allocate the bounded metadata before any foreign allocation is published.
    pub fn try_new() -> Result<Self> {
        let mut slots = Vec::new();
        slots.try_reserve_exact(N).map_err(|_| Error::Exhausted)?;
        slots.resize_with(N, || None);
        Ok(Self { slots: slots.into_boxed_slice(), index: RangeIndex::try_new()?, pending: 0,
            cached: core::array::from_fn(|_| None), cached_len: 0, cached_bytes: 0 })
    }
    /// Runtime's affine reservation guard owns each increment until publication
    /// or rollback. Prepared owners have not escaped to foreign callers.
    pub(crate) fn reserve(&mut self) -> Result<()> {
        if self.index.len() + self.pending >= N { return Err(Error::Exhausted); }
        self.pending += 1;
        Ok(())
    }
    pub(crate) fn cancel_reservation(&mut self) {
        self.pending = self.pending.checked_sub(1).expect("anonymous reservation");
    }
    pub(crate) fn publish<B: NativeServices<Pages=P>>(&mut self, backend: &B,
        lease: P, plan: Plan) -> NonNull<u8> {
        let pointer = lease.base();
        // Quarantine a violating native lease before fatal, never drop an
        // owner which may alias a published foreign allocation.
        let lease = ManuallyDrop::new(lease);
        let slot = self.index.insert(pointer.as_ptr() as usize, plan.requested)
            .unwrap_or_else(|_| backend.fatal());
        self.slots[slot] = Some(Allocation { lease, requested: plan.requested, pins: 0, alignment: plan.alignment });
        pointer
    }
    pub fn allocate<B: NativeServices<Pages = P>>(
        &mut self,
        backend: &B,
        size: usize,
    ) -> Result<NonNull<u8>> {
        self.allocate_aligned(backend, size, PAGE_BYTES)
    }
    pub fn allocate_aligned<B: NativeServices<Pages = P>>(
        &mut self,
        backend: &B,
        size: usize,
        alignment_bytes: usize,
    ) -> Result<NonNull<u8>> {
        let plan = Plan::new(size, alignment_bytes)?;
        self.reserve().map_err(|error| {
            backend.diagnostic(b"AluminOS: libc anonymous allocation ledger full\n");
            error
        })?;
        let prepared = match self.take_cached(plan) {
            Some(lease) => Ok(lease.into_zeroed()),
            None => plan.prepare(backend),
        };
        self.cancel_reservation();
        Ok(self.publish(backend, prepared?, plan))
    }
    /// # Safety
    /// All C/Rust accesses to this range have finished. No futex waiter, suspended
    /// task, stack, TLS, or other live pointer may still require it.
    pub unsafe fn free(&mut self, pointer: NonNull<u8>, size: usize) -> Result<()> {
        // SAFETY: forwards the caller's completed-access obligation.
        drop(unsafe { self.retire(pointer, size) }?);
        Ok(())
    }
    /// Detach retirement work without invoking native destructors. Runtime drops
    /// the returned owners only after releasing its metadata lock and mask.
    /// # Safety
    /// Same completed-access obligation as free; pins must already be released.
    pub(crate) unsafe fn retire(&mut self, pointer: NonNull<u8>, size: usize) -> Result<Retired<P>> {
        let index = self.index.exact(pointer.as_ptr() as usize).ok_or(Error::Invalid)?;
        let allocation = self.slots[index].as_ref().ok_or(Error::Invalid)?;
        if allocation.requested != size { return Err(Error::Invalid); }
        if allocation.pins != 0 { return Err(Error::Busy); }
        let allocation = self.slots[index].take().ok_or(Error::Io)?;
        self.index.remove(index);
        let mut retired = Retired::new();
        let bytes = allocation.lease.bytes();
        if bytes > CACHE_BYTES {
            retired.push(ManuallyDrop::into_inner(allocation.lease));
        } else {
            // Oldest retained owners leave first. Both limits are independent
            // of outstanding()/pending publication capacity.
            while self.cached_len == CACHE_ENTRIES || self.cached_bytes > CACHE_BYTES - bytes {
                retired.push(self.remove_cached(0));
            }
            self.cached[self.cached_len] = Some(Cached { lease: allocation.lease, alignment: allocation.alignment });
            self.cached_len += 1;
            self.cached_bytes += bytes;
        }
        Ok(retired)
    }
    fn remove_cached(&mut self, index: usize) -> P {
        let cached = self.cached[index].take().expect("cached anonymous owner");
        self.cached_bytes -= cached.lease.bytes();
        self.cached_len -= 1;
        for slot in index..self.cached_len { self.cached[slot] = self.cached[slot + 1].take(); }
        ManuallyDrop::into_inner(cached.lease)
    }
    pub(crate) fn take_cached(&mut self, plan: Plan) -> Option<Reusable<P>> {
        let index = self.cached[..self.cached_len].iter().position(|entry| {
            entry.as_ref().is_some_and(|owner| owner.lease.bytes() == plan.pages * PAGE_BYTES
                && owner.alignment == plan.alignment)
        })?;
        Some(Reusable(self.remove_cached(index)))
    }
    /// Detach only unpublished cache owners for explicit shutdown retirement.
    /// Outstanding foreign pointers and their pin/index identities stay live.
    /// Drop the result before shutting down the native mapping/frame owners.
    pub fn retire_cached(&mut self) -> Retired<P> {
        let mut retired = Retired::new();
        while self.cached_len != 0 { retired.push(self.remove_cached(0)); }
        retired
    }
    pub fn pin(&mut self, address: usize, bytes: usize) -> Result<Option<usize>> {
        let end = address.checked_add(bytes).ok_or(Error::Invalid)?;
        if let Some(index) = self.index.overlap(address, end) {
            let a = self.slots[index].as_mut().ok_or(Error::Io)?;
            let base = a.lease.base().as_ptr() as usize;
            let limit = base.checked_add(a.requested).ok_or(Error::Overflow)?;
            if address < base || end > limit { return Err(Error::Invalid); }
            a.pins = a.pins.checked_add(1).ok_or(Error::Overflow)?;
            return Ok(Some(index));
        }
        Ok(None) // Image/stack storage remains the trusted caller's lifetime obligation.
    }
    pub fn unpin(&mut self, index: usize) -> Result<()> {
        let a = self
            .slots
            .get_mut(index)
            .and_then(Option::as_mut)
            .ok_or(Error::Invalid)?;
        a.pins = a.pins.checked_sub(1).ok_or(Error::Invalid)?;
        Ok(())
    }
    pub fn outstanding(&self) -> usize {
        self.index.len()
    }
}
