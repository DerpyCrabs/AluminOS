//! Sole-CPU mapping facade; ADR0116 and HACKS X86-SMP-DEFERRED.
use super::{Active, owned::{Access, Layout, OwnedMapping, OwnedReservation, RetiredReservation}};
use crate::{arch::runtime::{Runtime, Error, MappingContext}, frame_owner::Pages};
use aluminos_memory::{Mapping, tables::InspectionReport};
use core::cell::{Cell, RefCell};
pub(crate) struct HostMappings {
    active: RefCell<&'static mut Active>,
    context: MappingContext,
    poisoned: Cell<bool>,
}
impl HostMappings {
    pub(crate) fn reserve(&self, _: u64, _: u64) -> Result<OwnedReservation, Error> {
        Err(Error::OwnedMemory("reservation unsupported".into()))
    }
    pub(crate) fn commit(&self, owner: &mut OwnedReservation, _: u64, _: Pages<'static>) -> Result<(), Error> {
        match *owner {}
    }
    pub(crate) fn retire(&self, owner: OwnedReservation) -> Result<RetiredReservation, Error> {
        match owner {}
    }
    /// # Safety
    /// Permanent exclusive owner; no concurrent CPU, IRQ or surviving borrower.
    /// Runtime belongs to this same retained Active and sole execution CPU.
    pub(crate) unsafe fn new(active: &'static mut Active, runtime: &Runtime) -> Result<Self, &'static str> {
        Ok(Self { active: RefCell::new(active), context: runtime.mapping_context().map_err(|_| "mapping context")?, poisoned: Cell::new(false) })
    }
    fn transaction<R>(&self, f: impl FnOnce(&mut Active) -> Result<R, Error>) -> Result<R, Error> {
        if self.poisoned.get() { return Err(Error::Poisoned); }
        let result = self.context.with_active(&mut self.active.borrow_mut(), f);
        if result.is_err() { self.poisoned.set(true); }
        result
    }
    pub(crate) fn map(&self, pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, Error> {
        self.transaction(|active| {
            // SAFETY: exclusive owner, authenticated local boundary, real Pages.
            unsafe { active.map_owned_inner(pages, layout) }.map_err(Error::OwnedMemory)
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
            // SAFETY: consumed owner, serialized journal and completed CR3 flush.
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
    pub(crate) fn present(&self, frame: &aluminos_scene::Frame) -> Result<(), super::Error> {
        self.transaction(|active| active.present_display(frame).map_err(Error::OwnedMemory))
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
