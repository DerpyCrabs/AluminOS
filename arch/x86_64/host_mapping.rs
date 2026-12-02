//! Shared mapping facade with authenticated CPU-local vector boundaries (ADR0116).
use super::{Active, owned::{Access, Layout, ReservationAccess, OwnedMapping, OwnedReservation, RetiredReservation}};
use crate::{arch::runtime::{Runtime, Error, MappingContext}, frame_owner::Pages};
use aluminos_memory::{Mapping, tables::InspectionReport};
#[path="../../kernel/src/shared_mappings.rs"]
mod owner;
pub(crate) struct HostMappings {
    active: owner::SharedMappings<&'static mut Active>,
    context: MappingContext,
}
// SAFETY: the common owner serializes every table/journal access. MappingContext
// contains immutable numbers only and authenticates a distinct current-CPU
// boundary for every call; no primary Runtime or CPU-local token is lent to APs.
unsafe impl Sync for HostMappings {}
impl HostMappings {
    pub(crate) fn reserve(&self, bytes: u64, alignment: u64) -> Result<OwnedReservation, Error> {
        self.transaction(|active| active.reserve_owned_inner(bytes, alignment)
            .map_err(|error| Error::OwnedMemory(error.into())))?
            .map_err(|error| Error::OwnedMemory(error.into()))
    }
    pub(crate) fn commit(&self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), Error> {
        // Metadata allocation precedes the table lock: allocation may map pages.
        owner.prepare_commit(offset, pages.range().page_count() * 4096)
            .map_err(|error| Error::OwnedMemory(error.into()))?;
        self.transaction(|active| {
            // SAFETY: authenticated local boundary and exclusive table owner;
            // the reservation retains initialized backing before publication.
            unsafe { active.commit_owned_inner(owner, offset, pages) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })
    }
    pub(crate) fn protect_reservation(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess) -> Result<(), Error> {
        owner.prepare_protect(offset, bytes).map_err(|error| Error::OwnedMemory(error.into()))?;
        self.transaction(|active| {
            // SAFETY: authenticated shared table transaction and exclusive reservation.
            unsafe { active.protect_committed_inner(owner, offset, bytes, access) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })
    }
    pub(crate) fn decommit(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<RetiredReservation, Error> {
        let retired = owner.prepare_decommit(offset, bytes).map_err(|error| Error::OwnedMemory(error.into()))?;
        self.transaction(|active| {
            // SAFETY: authenticated boundary; caller ended all range accesses.
            unsafe { active.decommit_owned_inner(owner, offset, bytes, retired) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })
    }
    pub(crate) fn retire(&self, owner: OwnedReservation) -> Result<RetiredReservation, Error> {
        self.transaction(|active| {
            // SAFETY: consumed affine reservation; the caller ended foreign
            // accesses. Backing stays retained until all-home invalidation.
            unsafe { active.retire_reserved_inner(owner) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })
    }
    /// # Safety
    /// Permanent exclusive owner, no surviving borrower. All CPUs must join the
    /// same frozen root before parallel work. Runtime authenticates construction
    /// on CPU0; subsequent operations use their own locally admitted boundary.
    pub(crate) unsafe fn new(active: &'static mut Active, runtime: &Runtime) -> Result<Self, &'static str> {
        if active._tables.is_none(){return Err("retained mapping owner poisoned");}
        let context=runtime.mapping_context().map_err(|_|"mapping context")?;
        if !context.owns(active) {return Err("wrong retained mapping owner");}
        // SAFETY: permanent unique Active; every operation below enters its
        // authenticated local boundary before acquiring the shared owner lock.
        Ok(Self {active:unsafe{owner::SharedMappings::new(active)},context})
    }
    fn transaction<R>(&self, f: impl FnOnce(&mut Active) -> Result<R, Error>) -> Result<R, Error> {
        self.context.with_local(|| {
            // SAFETY: authenticated local boundary remains held through lock
            // release. Private operations expose neither Active nor local tokens.
            unsafe{self.active.with_events(crate::arch::runtime::mapping_ticks,mapping_event,|active|f(active))}
                .map_err(|error|match error{owner::Error::Poisoned=>Error::Poisoned,owner::Error::Operation(error)=>error})
        })?
    }
    pub(crate) fn metrics(&self)->[u64;7] {self.active.metrics()}

    pub(crate) fn map(&self, pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, Error> {
        self.transaction(|active| {
            let blocks = active.report().block_leaves;
            // SAFETY: exclusive owner, authenticated local boundary, real Pages.
            let mapping = unsafe { active.map_owned_inner(pages, layout) }.map_err(Error::OwnedMemory)?;
            self.active.add_blocks((active.report().block_leaves - blocks) as u64);
            Ok(mapping)
        })
    }
    pub(crate) fn protect(&self, owner: &mut OwnedMapping, access: Access) -> Result<(), Error> {
        self.transaction(|active| {
            // SAFETY: exclusive mapping and local publication boundary.
            unsafe { active.protect_owned_inner(owner, access) }.map_err(Error::OwnedMemory)
        })
    }
    pub(crate) fn unmap(&self, owner: OwnedMapping) -> Result<Pages<'static>, Error> {
        self.transaction(|active| {
            // SAFETY: consumed owner, serialized journal and completed all-home
            // shootdown before backing or virtual reservations can be returned.
            unsafe { active.unmap_owned_inner(owner) }.map_err(Error::OwnedMemory)
        })
    }
    pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.transaction(|active|Ok(active.normal_physical_extent(address,bytes)))
    }
    pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.transaction(|active| Ok(active.normal_physical(address)))
    }
    pub(crate) fn with_display<R>(&self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, super::Error> {
        self.transaction(|active| active.with_display(operation).map_err(Error::OwnedMemory))
            .map_err(|_| super::Error::Input("display mapping transaction"))
    }
    /// # Safety
    /// Caller authenticates permanent MMIO backing/aperture and excludes all RAM.
    pub(crate) unsafe fn extend(&self, mapping: Mapping) -> Result<InspectionReport, Error> {
        self.transaction(|active| {
            // SAFETY: caller resource and the exclusive verified vector boundary.
            unsafe { active.extend_mapping(mapping) }.map_err(Error::OwnedMemory)
        })
    }
}

fn mapping_event(event:owner::Event) {
    crate::arch::smp::mapping_event(matches!(event,owner::Event::Acquired));
}
