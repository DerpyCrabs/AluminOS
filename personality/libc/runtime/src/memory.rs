use crate::range_index::RangeIndex;
use crate::native::{Error, NativeServices, PageLease, Result};
use core::{mem::ManuallyDrop, ptr::NonNull};
pub const PAGE_BYTES: usize = 4096;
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
}

/// Fixed-capacity, allocation-free owner ledger. Dropping it deliberately leaks
/// outstanding leases: live C pointers must never be reclaimed by Rust teardown.
/// Reclaim only with an exact free after the caller has stopped using the range.
pub struct Ledger<P: PageLease, const N: usize> {
    slots: [Option<Allocation<P>>; N],
    index: RangeIndex<N>,
    pending: usize,
}
impl<P: PageLease, const N: usize> Default for Ledger<P, N> {
    fn default() -> Self {
        Self {
            slots: core::array::from_fn(|_| None),
            index: RangeIndex::new(),
            pending: 0,
        }
    }
}
impl<P: PageLease, const N: usize> Ledger<P, N> {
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
        self.slots[slot] = Some(Allocation { lease, requested: plan.requested, pins: 0 });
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
        let prepared = plan.prepare(backend);
        self.cancel_reservation();
        Ok(self.publish(backend, prepared?, plan))
    }
    /// # Safety
    /// All C/Rust accesses to this range have finished. No futex waiter, suspended
    /// task, stack, TLS, or other live pointer may still require it.
    pub unsafe fn free(&mut self, pointer: NonNull<u8>, size: usize) -> Result<()> {
        let index = self.index.exact(pointer.as_ptr() as usize).ok_or(Error::Invalid)?;
        let slot = &mut self.slots[index];
        if !slot.as_ref().is_some_and(|a| a.requested == size) { return Err(Error::Invalid); }
        if slot.as_ref().is_some_and(|a| a.pins != 0) {
            return Err(Error::Busy);
        }
        if let Some(allocation) = slot.take() {
            self.index.remove(index);
            drop(ManuallyDrop::into_inner(allocation.lease));
        }
        Ok(())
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
