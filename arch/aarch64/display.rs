//! Exclusive presentation through the retained, actually inspected EL1 mapping.
use aluminos_display::{CachePolicy, DisplayInfo, Framebuffer, Error, ValidatedBootDisplay};
use super::memory::Active;

#[derive(Clone, Copy)]
pub(super) struct Resource {
    display: ValidatedBootDisplay,
    policy: CachePolicy,
    clean: Option<(u64, u64, u64)>,
}
impl Resource {
    pub(super) fn prepare(display: ValidatedBootDisplay, mair: u64) -> Result<Self, &'static str> {
        let policy = match (mair >> 8) & 255 {
            0xff => CachePolicy::WriteBack,
            0x44 => CachePolicy::NonCacheable,
            _ => return Err("unsupported ARM framebuffer MAIR1"),
        };
        let clean = if policy == CachePolicy::WriteBack {
            let ctr: u64;
            // SAFETY: called only during takeover under its nontrapping EL1
            // register/maintenance contract. CTR is observed, never changed.
            unsafe { core::arch::asm!("mrs {}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags)); }
            let pages = display.page_mapping().virtual_range();
            Some(super::paging::framebuffer_clean_range(display.virtual_base(), display.byte_len(),
                pages.start().get(), pages.end().get(), ctr)
                .map_err(|_| "ARM cache clean escapes owned framebuffer pages")?)
        } else { None };
        Ok(Self { display, policy, clean })
    }
}

/// Noncloneable one-shot borrow of the owner; no pointer or framebuffer slice escapes.
pub struct BootDisplay<'a> {
    _owner: &'a mut Active,
    resource: Resource,
}
impl<'a> BootDisplay<'a> {
    /// # Safety
    /// Resource belongs to this active owner, whose actual roots were inspected;
    /// it is exclusively claimed once and its mapping/cache controls stay stable.
    pub(super) unsafe fn new(owner: &'a mut Active, resource: Resource) -> Self {
        Self { _owner: owner, resource }
    }
}
impl Framebuffer for BootDisplay<'_> {
    fn info(&self) -> DisplayInfo { self.resource.display.info() }
    fn cache_policy(&self) -> CachePolicy { self.resource.policy }
    fn write_word(&mut self, offset: usize, word: u32) -> Result<(), Error> {
        let info = self.info();
        if offset % 4 != 0 || offset >= self.resource.display.byte_len()
            || offset % info.pitch() >= info.width() as usize * 4 {
            return Err(Error::OutsideFramebuffer);
        }
        let base = self.resource.display.virtual_base();

            // SAFETY: the bounds checks above constrain every aligned
            // store to visible pixels. The borrowed owner retains exclusive RW/NX
            // framebuffer pages, and no mutable reference to those bytes exists.
            unsafe { ((base + offset as u64) as *mut u32).write_volatile(word); }
        Ok(())
    }
    fn complete(&mut self) -> Result<(), Error> {
        if let Some((mut address, end, line)) = self.resource.clean {
            while address < end {
                // SAFETY: the checked cache-line envelope stays within owned
                // pages; takeover establishes nontrapping DC CVAC to PoC.
                unsafe { core::arch::asm!("dc cvac, {}", in(reg) address, options(nostack, preserves_flags)); }
                address += line;
            }
        }
        // SAFETY: completes WB cleans or NC writes before presentation returns.
        // No nomem: compiler must retain all framebuffer stores before this barrier.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)); }
        Ok(())
    }
}
