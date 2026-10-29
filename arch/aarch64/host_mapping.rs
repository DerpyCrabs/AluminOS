//! Host-facing mapping ownership; see ADR0116.
use super::{Active, owned::{Access, Layout, OwnedMapping}};
use crate::{arch::runtime::{Runtime, Error}, frame_owner::Pages};
use aluminos_memory::{Mapping, tables::InspectionReport};
pub(crate) struct HostMappings(super::shared::SharedMappings);
impl HostMappings {
    #[cfg(feature="test-smp-memory")]
    pub(crate) fn metrics(&self) -> [u64; 7] { self.0.metrics() }
    /// # Safety
    /// Permanently consumes the exclusive Active owner, after all bootstrap
    /// borrowers finish. Every CPU joins retained roots before parallel work.
    pub(crate) unsafe fn new(active: &'static mut Active, _runtime: &Runtime) -> Result<Self, &'static str> {
        // SAFETY: identical retained-owner and CPU-join contract.
        unsafe { super::shared::SharedMappings::new(active) }.map(Self)
    }
    pub(crate) fn map(&self, pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, Error> {
        #[cfg(feature="test-browser-google")]
        let clock = crate::arch::time::CounterReader::for_current().map_err(Error::Clock)?;
        #[cfg(feature="test-browser-google")]
        let profile = Some(&clock);
        #[cfg(not(feature="test-browser-google"))]
        let profile = None;
        self.0.admit_current().map_err(Error::OwnedMemory)?.map_profiled(pages, layout, profile).map_err(Error::OwnedMemory)
    }
    pub(crate) fn protect(&self, owner: &mut OwnedMapping, access: Access) -> Result<(), Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.protect(owner, access).map_err(Error::OwnedMemory)
    }
    pub(crate) fn unmap(&self, owner: OwnedMapping) -> Result<Pages<'static>, Error> {
        self.0.admit_current().map_err(Error::OwnedMemory)?.unmap(owner).map_err(Error::OwnedMemory)
    }
    pub(crate) fn present(&self, frame: &aluminos_scene::Frame) -> Result<(), super::Error> {
        self.0.admit_current()?.present(frame)
    }
    /// # Safety
    /// Caller owns the permanent MMIO backing and virtual aperture, excludes all
    /// RAM/conflicting aliases, and maintains cache compatibility.
    pub(crate) unsafe fn extend(&self, mapping: Mapping) -> Result<InspectionReport, Error> {
        // SAFETY: authenticated caller resource; shared transaction owns tables.
        unsafe { self.0.admit_current().map_err(Error::OwnedMemory)?.extend(mapping) }.map_err(Error::OwnedMemory)
    }
}
