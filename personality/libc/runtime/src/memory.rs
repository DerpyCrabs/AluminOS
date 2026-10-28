use crate::range_index::RangeIndex;
use crate::native::{Error, NativeServices, PageLease, Result};
use core::{mem::ManuallyDrop, ptr::NonNull};
pub const PAGE_BYTES: usize = 4096;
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
}
impl<P: PageLease, const N: usize> Default for Ledger<P, N> {
    fn default() -> Self {
        Self {
            slots: core::array::from_fn(|_| None),
            index: RangeIndex::new(),
        }
    }
}
impl<P: PageLease, const N: usize> Ledger<P, N> {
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
        if alignment_bytes < PAGE_BYTES || !alignment_bytes.is_power_of_two() {
            return Err(Error::Invalid);
        }
        if size == 0 {
            return Err(Error::Invalid);
        }
        if size > isize::MAX as usize {
            return Err(Error::Overflow);
        }
        let rounded = size.checked_add(PAGE_BYTES - 1).ok_or(Error::Overflow)? / PAGE_BYTES;
        let slot = self.index.vacant().map_err(|error| {
            backend.diagnostic(b"AluminOS: libc anonymous allocation ledger full\n");
            error
        })?;
        let lease = backend.allocate_aligned_pages(rounded, alignment_bytes / PAGE_BYTES)?;
        // NativeServices/PageLease are unsafe contracts: validate sizing anyway.
        if lease.bytes() != rounded * PAGE_BYTES
            || lease.bytes() % PAGE_BYTES != 0
            || lease.base().as_ptr() as usize % alignment_bytes != 0
        {
            return Err(Error::Io);
        }
        let pointer = lease.base();
        // Authentic PageLease ranges cannot overlap. Quarantine a violating
        // lease before fatal, never release memory that may alias a live owner.
        let lease = ManuallyDrop::new(lease);
        if self.index.insert(pointer.as_ptr() as usize, size) != Ok(slot) { backend.fatal(); }
        self.slots[slot] = Some(Allocation {
            lease,
            requested: size,
            pins: 0,
        });
        Ok(pointer)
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
