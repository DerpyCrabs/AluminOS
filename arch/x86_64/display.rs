//! Exclusive presentation through the retained, actually inspected CR3 mapping.
use aluminos_display::{CachePolicy, DisplayInfo, DisplayOutput, Error, ValidatedBootDisplay, present_words};
use aluminos_scene::Frame;
use super::memory::Active;

#[derive(Clone, Copy)]
pub(super) struct Resource { display: ValidatedBootDisplay }
impl Resource {
    pub(super) fn prepare(display: ValidatedBootDisplay) -> Self { Self { display } }
}
/// Noncloneable exclusive borrow; metadata cannot be used to construct a writer.
/// Active lends this externally once, or internally for one scoped presentation.
pub struct BootDisplay<'a> {
    _owner: &'a mut Active,
    resource: Resource,
}
impl<'a> BootDisplay<'a> {
    /// # Safety
    /// This resource belongs to the actually inspected active owner, has proven
    /// PAT5/effective WC coverage, and is exclusively borrowed. Controls and
    /// mappings remain stable for the entire borrowed lifetime.
    pub(super) unsafe fn new(owner: &'a mut Active, resource: Resource) -> Self {
        Self { _owner: owner, resource }
    }
}
impl DisplayOutput for BootDisplay<'_> {
    fn info(&self) -> DisplayInfo { self.resource.display.info() }
    fn cache_policy(&self) -> CachePolicy { CachePolicy::WriteCombining }
    fn present(&mut self, frame: &Frame) -> Result<(), Error> {
        let base = self.resource.display.virtual_base();
        present_words(self.info(), frame, |offset, word| {
            // SAFETY: checked geometry bounds aligned stores to visible pixels
            // inside exclusively owned RW/NX pages retained by the mutable borrow.
            unsafe { ((base + offset as u64) as *mut u32).write_volatile(word); }
        })?;
        // SAFETY: supported x86 CPU; complete WC stores before the caller's marker.
        // No nomem: compiler ordering includes the preceding volatile writes.
        unsafe { core::arch::asm!("sfence", options(nostack, preserves_flags)); }
        Ok(())
    }
}
