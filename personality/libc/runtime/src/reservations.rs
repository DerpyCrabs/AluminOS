//! Reserved VA is not accessible backing. Pins require committed coverage.
extern crate alloc;
use alloc::{boxed::Box, vec::Vec};
use crate::{activation::{Runtime, MemoryKind}, boundary::{code, valid}, native::*, range_index::RangeIndex};
use core::{ffi::c_void, mem::ManuallyDrop};

struct Entry<R> { owner: ManuallyDrop<R>, pins: usize, preparing: bool, healthy: bool }
pub(crate) struct Reservations<R: ReservationLease, const N: usize> {
    entries: Box<[Option<Entry<R>>]>, index: RangeIndex<N>, pending: usize,
}
impl<R: ReservationLease, const N: usize> Reservations<R,N> {
    #[cfg(test)]
    pub fn new() -> Self { Self::try_new().expect("reservation metadata allocation") }
    pub fn try_new() -> Result<Self> {
        let mut entries = Vec::new();
        entries.try_reserve_exact(N).map_err(|_| Error::Exhausted)?;
        entries.resize_with(N, || None);
        Ok(Self { entries: entries.into_boxed_slice(), index: RangeIndex::try_new()?, pending: 0 })
    }
    pub fn reserve(&mut self) -> Result<()> {
        if self.index.len() + self.pending >= N { return Err(Error::Exhausted); }
        self.pending += 1; Ok(())
    }
    pub fn cancel_reservation(&mut self) { self.pending = self.pending.checked_sub(1).expect("VA reservation capacity"); }
    fn insert(&mut self, owner: ManuallyDrop<R>) -> Result<()> {
        let slot = self.index.insert(owner.base().as_ptr() as usize, owner.bytes())?;
        self.entries[slot] = Some(Entry { owner, pins: 0, preparing: false, healthy: true }); Ok(())
    }
    fn begin(&mut self, address: usize, bytes: usize) -> Result<(usize,usize)> {
        let end = address.checked_add(bytes).ok_or(Error::Invalid)?;
        let slot = self.index.overlap(address, end).ok_or(Error::Invalid)?;
        let e = self.entries[slot].as_mut().ok_or(Error::Io)?;
        let offset = address.checked_sub(e.owner.base().as_ptr() as usize).ok_or(Error::Invalid)?;
        if !e.healthy { return Err(Error::Io); }
        if e.preparing { return Err(Error::Busy); }
        if !e.owner.vacant(offset, bytes) { return Err(Error::Invalid); }
        e.preparing = true; Ok((slot, offset))
    }
    fn cancel(&mut self, slot: usize) -> Result<()> {
        let e = self.entries.get_mut(slot).and_then(Option::as_mut).ok_or(Error::Io)?;
        if !e.preparing { return Err(Error::Io); }
        e.preparing = false; Ok(())
    }
    pub fn pin(&mut self, address: usize, bytes: usize) -> Result<Option<usize>> {
        let end = address.checked_add(bytes).ok_or(Error::Invalid)?;
        let Some(slot) = self.index.overlap(address, end) else { return Ok(None); };
        let e = self.entries[slot].as_mut().ok_or(Error::Io)?;
        let offset = address.checked_sub(e.owner.base().as_ptr() as usize).ok_or(Error::Invalid)?;
        if !e.healthy || !e.owner.committed(offset, bytes) { return Err(Error::Invalid); }
        e.pins = e.pins.checked_add(1).ok_or(Error::Overflow)?; Ok(Some(slot))
    }
    pub fn unpin(&mut self, slot: usize) -> Result<()> {
        let e = self.entries.get_mut(slot).and_then(Option::as_mut).ok_or(Error::Io)?;
        e.pins = e.pins.checked_sub(1).ok_or(Error::Io)?; Ok(())
    }
    fn decommit_entry(&mut self, address: usize, bytes: usize) -> Result<(usize, &mut Entry<R>)> {
        let end=address.checked_add(bytes).ok_or(Error::Invalid)?;
        let slot=self.index.overlap(address,end).ok_or(Error::Invalid)?;
        let e=self.entries[slot].as_mut().ok_or(Error::Io)?;
        let offset=address.checked_sub(e.owner.base().as_ptr() as usize).ok_or(Error::Invalid)?;
        if !e.healthy { return Err(Error::Io); }
        if e.preparing || e.pins != 0 { return Err(Error::Busy); }
        if !e.owner.committed(offset,bytes) { return Err(Error::Invalid); }
        Ok((offset,e))
    }
    fn remove(&mut self, address: usize, bytes: usize) -> Result<R> {
        let slot = self.index.exact(address).ok_or(Error::Invalid)?;
        let e = self.entries[slot].as_ref().ok_or(Error::Io)?;
        if e.owner.bytes() != bytes { return Err(Error::Invalid); }
        if !e.healthy { return Err(Error::Io); }
        if e.preparing || e.pins != 0 { return Err(Error::Busy); }
        let e = self.entries[slot].take().ok_or(Error::Io)?;
        self.index.remove(slot); Ok(ManuallyDrop::into_inner(e.owner))
    }
}
struct Preparing<'a, B: NativeServices + 'static, const F: usize, const M: usize, const T: usize> {
    runtime: &'a Runtime<B,F,M,T>, slot: usize, active: bool,
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Drop for Preparing<'_,B,F,M,T> {
    fn drop(&mut self) {
        if self.active && self.runtime.memory(|s| s.reservations.cancel(self.slot)).is_err() { self.runtime.backend.fatal(); }
    }
}
fn extent(bytes: usize) -> Result<()> {
    if bytes == 0 || bytes % 4096 != 0 || bytes > isize::MAX as usize { return Err(Error::Invalid); } Ok(())
}
impl<B: NativeServices, const F: usize, const M: usize, const T: usize> Runtime<B,F,M,T> {
    /// # Safety
    /// Output is exclusive writable storage. Returned VA is inaccessible until
    /// explicit commitment; caller retains exact reservation identity for release.
    pub unsafe fn anon_reserve(&self, bytes: usize, alignment: usize, out: *mut *mut c_void) -> i32 {
        self.check(); code((|| {
            valid(out,1)?; extent(bytes)?;
            if alignment < 4096 || !alignment.is_power_of_two() { return Err(Error::Invalid); }
            let pending = self.reserve_memory(MemoryKind::Reservation)?;
            let owner = ManuallyDrop::new(self.backend.reserve_address_space(bytes, alignment)?);
            let address = owner.base().as_ptr() as usize;
            if owner.bytes() != bytes || address % alignment != 0 { self.backend.fatal(); }
            pending.publish(|s| s.reservations.insert(owner)).unwrap_or_else(|_| self.backend.fatal());
            // SAFETY: exclusive validated output, complete capability published.
            unsafe { out.write(address as *mut c_void); } Ok(())
        })())
    }
    /// # Safety
    /// Pointer identifies a vacant page range in a live reservation. No caller
    /// accesses that range until success. Existing committed extents stay valid.
    pub unsafe fn anon_commit(&self, pointer: *mut c_void, bytes: usize) -> i32 {
        self.check(); code((|| {
            extent(bytes)?;
            let address = pointer as usize;
            if address == 0 || address % 4096 != 0 { return Err(Error::Invalid); }
            let (slot, offset) = self.memory(|s| {
                let (slot, offset) = s.reservations.begin(address, bytes)?;
                let e = s.reservations.entries[slot].as_mut().unwrap_or_else(|| self.backend.fatal());
                if let Err(error) = self.backend.prepare_commit_metadata(&mut e.owner, offset, bytes) {
                    e.preparing = false; return Err(error);
                }
                Ok((slot, offset))
            })?;
            let mut preparing = Preparing { runtime: self, slot, active: true };
            let pages = ManuallyDrop::new(self.backend.prepare_commit_pages(bytes / 4096)?);
            if pages.bytes() != bytes { self.backend.fatal(); }
            self.memory(|s| {
                let e = s.reservations.entries[slot].as_mut().unwrap_or_else(|| self.backend.fatal());
                if !e.preparing || !e.healthy { self.backend.fatal(); }
                preparing.active = false; e.preparing = false; e.healthy = false;
                self.backend.commit_address_space(&mut e.owner, offset, ManuallyDrop::into_inner(pages))?;
                if !e.owner.committed(offset, bytes) { self.backend.fatal(); }
                e.healthy = true; Ok(())
            })
        })())
    }
    /// # Safety
    /// The caller ended every access to this committed page range. The address
    /// remains reserved; subsequent commitment provides fresh-zero backing.
    pub unsafe fn anon_decommit(&self, pointer: *mut c_void, bytes: usize) -> i32 {
        self.check(); code((|| {
            extent(bytes)?;
            let address=pointer as usize;
            if address==0 || address%4096!=0 { return Err(Error::Invalid); }
            self.memory(|s| {
                let (offset,e)=s.reservations.decommit_entry(address,bytes)?;
                e.healthy=false;
                self.backend.decommit_address_space(&mut e.owner,offset,bytes)?;
                if !e.owner.vacant(offset,bytes) { self.backend.fatal(); }
                e.healthy=true;
                Ok(())
            })
        })())
    }
    /// # Safety
    /// Exact reservation; every foreign access has ended, including suspended
    /// threads, retained pointers and allocator headers. Pins reject retirement.
    pub unsafe fn anon_release(&self, pointer: *mut c_void, bytes: usize) -> i32 {
        self.check(); code((|| {
            extent(bytes)?;
            self.memory(|s| {
                let owner = s.reservations.remove(pointer as usize, bytes)?;
                // Keep the ledger transaction through VA retirement, preventing
                // publication of reused VA before the old index entry is gone.
                self.backend.release_address_space(owner)
            })
        })())
    }
}

#[cfg(test)]
mod decommit_tests {
    use super::*;
    use core::ptr::NonNull;
    struct Reservation;
    // Numeric fixture; no memory is accessed or native mapping minted.
    unsafe impl ReservationLease for Reservation {
        fn base(&self)->NonNull<u8> { NonNull::new(0x1000 as *mut u8).unwrap() }
        fn bytes(&self)->usize { 0x8000 }
        fn committed(&self,offset:usize,bytes:usize)->bool { bytes!=0 && offset>=0x1000 && offset.checked_add(bytes).is_some_and(|end|end<=0x4000) }
        fn vacant(&self,offset:usize,bytes:usize)->bool { bytes!=0 && offset.checked_add(bytes).is_some_and(|end|end<=0x8000 && (end<=0x1000 || offset>=0x4000)) }
    }
    #[test]
    fn decommit_rejects_pins_preparation_holes_and_poison() {
        let mut ledger=Reservations::<Reservation,2>::new();
        ledger.insert(ManuallyDrop::new(Reservation)).unwrap();
        assert!(ledger.decommit_entry(0x2000,4096).is_ok());
        for (address,bytes) in [(0x1000,4096),(0x4000,8192),(0x9000,4096),(usize::MAX,4096)] {
            assert!(ledger.decommit_entry(address,bytes).is_err());
        }
        let slot=ledger.pin(0x3000,4).unwrap().unwrap();
        assert!(matches!(ledger.decommit_entry(0x2000,4096),Err(Error::Busy)));
        ledger.unpin(slot).unwrap();
        ledger.entries[slot].as_mut().unwrap().preparing=true;
        assert!(matches!(ledger.decommit_entry(0x2000,4096),Err(Error::Busy)));
        let entry=ledger.entries[slot].as_mut().unwrap();entry.preparing=false;entry.healthy=false;
        assert!(matches!(ledger.decommit_entry(0x2000,4096),Err(Error::Io)));
    }
}
