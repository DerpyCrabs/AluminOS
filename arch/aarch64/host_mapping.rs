//! Host-facing mapping ownership; see ADR0116.
use super::{Active, owned::{Access, Backing, Layout, ReservationAccess, OwnedMapping, OwnedReservation, RetiredReservation, SharedPhysExtent}};
use alloc::sync::Arc;
use crate::{arch::runtime::{Runtime, Error}, frame_owner::{Frames, Pages}};
use aluminos_memory::{Mapping, tables::InspectionReport};
pub(crate) struct HostMappings(super::shared::SharedMappings);
impl HostMappings {
    pub(crate) fn reserve(&self, bytes: u64, alignment: u64) -> Result<OwnedReservation, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.reserve(bytes, alignment).map_err(Error::OwnedMemory)
    }
    pub(crate) fn reserve_at(&self, address: u64, bytes: u64) -> Result<OwnedReservation, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.reserve_at(address, bytes).map_err(Error::OwnedMemory)
    }
    pub(crate) fn commit(&self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.commit(owner, offset, Backing::Private(pages), ReservationAccess::ReadWrite).map_err(Error::OwnedMemory)
    }
    pub(crate) fn commit_huge(&self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), Error> {
        self.commit(owner, offset, pages)
    }
    pub(crate) fn commit_owned_batch(
        &self,
        owner: &mut OwnedReservation,
        specs: alloc::vec::Vec<(u64, Pages<'static>, bool)>,
    ) -> Result<(), Error> {
        for (offset, pages, huge) in specs {
            if huge {
                self.commit_huge(owner, offset, pages)?;
            } else {
                self.commit(owner, offset, pages)?;
            }
        }
        Ok(())
    }
    pub(crate) fn commit_shared(
        &self,
        owner: &mut OwnedReservation,
        offset: u64,
        extent: Arc<SharedPhysExtent>,
        phys_offset: u64,
        bytes: u64,
        access: ReservationAccess,
        _huge: bool,
    ) -> Result<(), Error> {
        let backing = Backing::Shared { extent, start: phys_offset, bytes };
        self.0.admit_current().map_err(Error::OwnedMemory)?.commit(owner, offset, backing, access).map_err(Error::OwnedMemory)
    }
    pub(crate) fn commit_shared_batch(
        &self,
        owner: &mut OwnedReservation,
        specs: alloc::vec::Vec<(u64, Arc<SharedPhysExtent>, u64, u64, ReservationAccess, bool)>,
    ) -> Result<(), Error> {
        for (offset, extent, start, bytes, access, huge) in specs {
            self.commit_shared(owner, offset, extent, start, bytes, access, huge)?;
        }
        Ok(())
    }
    // Inner-shareable invalidation covers all CPUs for either mask source.
    pub(crate) fn protect_reservation_masked(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess, _cpu_mask: u64) -> Result<(), Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.protect_reservation(owner, offset, bytes, access).map_err(Error::OwnedMemory)
    }
    pub(crate) fn protect_reservation_dynamic(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess, _cpu_mask: &core::sync::atomic::AtomicU64) -> Result<(), Error> {
        self.protect_reservation_masked(owner, offset, bytes, access, u64::MAX)
    }
    #[allow(dead_code)]
    pub(crate) fn decommit(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<RetiredReservation, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.decommit(owner, offset, bytes).map_err(Error::OwnedMemory)
    }
    pub(crate) fn decommit_masked(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, _cpu_mask: u64) -> Result<RetiredReservation, Error> {
        self.decommit(owner, offset, bytes)
    }
    pub(crate) fn decommit_dynamic(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, _cpu_mask: &core::sync::atomic::AtomicU64) -> Result<RetiredReservation, Error> {
        self.decommit(owner, offset, bytes)
    }
    #[allow(dead_code)]
    pub(crate) fn retire(&self, owner: OwnedReservation) -> Result<RetiredReservation, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.retire(owner).map_err(Error::OwnedMemory)
    }
    pub(crate) fn retire_masked(&self, owner: OwnedReservation, _cpu_mask: u64) -> Result<RetiredReservation, Error> {
        self.retire(owner)
    }
    pub(crate) fn retire_dynamic(&self, owner: OwnedReservation, _cpu_mask: &core::sync::atomic::AtomicU64) -> Result<RetiredReservation, Error> {
        self.retire(owner)
    }
    pub(crate) fn retire_batch_masked(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
        cpu_mask: u64,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        let mut retired = alloc::vec::Vec::with_capacity(owners.len());
        for owner in owners.drain(..) {
            retired.push(self.retire_masked(owner, cpu_mask)?);
        }
        Ok(retired)
    }
    pub(crate) fn retire_batch_deferred(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        self.retire_batch_masked(owners, u64::MAX)
    }
    pub(crate) fn flush_deferred_retires(&self) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        Ok(alloc::vec::Vec::new())
    }
    #[allow(dead_code)]
    pub(crate) fn retire_batch_dynamic(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
        _cpu_mask: &core::sync::atomic::AtomicU64,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        self.retire_batch_masked(owners, u64::MAX)
    }
    pub(crate) fn metrics(&self) -> [u64; 7] { self.0.metrics() }
    pub(crate) fn table_pages(&self) -> (usize, usize) { self.0.table_pages() }
    /// # Safety
    /// Permanently consumes the exclusive Active owner, after all bootstrap
    /// borrowers finish. Every CPU joins retained roots before parallel work.
    pub(crate) unsafe fn new(
        active: &'static mut Active,
        _runtime: &Runtime,
        frames: &'static Frames,
    ) -> Result<Self, &'static str> {
        // SAFETY: identical retained-owner and CPU-join contract.
        unsafe { super::shared::SharedMappings::new(active, frames) }.map(Self)
    }
    pub(crate) fn map(&self, pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, Error> {
        let clock = crate::arch::time::CounterReader::for_current().map_err(Error::Clock)?;
        let profile = Some(&clock);
        self.0.admit_current().map_err(Error::OwnedMemory)?.map_profiled(pages, layout, profile).map_err(Error::OwnedMemory)
    }
    pub(crate) fn protect(&self, owner: &mut OwnedMapping, access: Access) -> Result<(), Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.protect(owner, access).map_err(Error::OwnedMemory)
    }
    pub(crate) fn unmap(&self, owner: OwnedMapping) -> Result<Pages<'static>, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.unmap(owner).map_err(Error::OwnedMemory)
    }
    pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.normal_physical_extent(address,bytes).map_err(Error::OwnedMemory)
    }
    pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.normal_physical(address).map_err(Error::OwnedMemory)
    }
    pub(crate) fn with_display<R>(&self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, super::Error> {
        self.0.admit_current()?.with_display(operation)
    }
    /// # Safety
    /// Caller owns the permanent MMIO backing and virtual aperture, excludes all
    /// RAM/conflicting aliases, and maintains cache compatibility.
    pub(crate) unsafe fn extend(&self, mapping: Mapping) -> Result<InspectionReport, Error> {
        // SAFETY: authenticated caller resource; shared transaction owns tables.
        unsafe { self.0.admit_current().map_err(Error::OwnedMemory)?.extend(mapping) }.map_err(Error::OwnedMemory)
    }
}
