//! Native whole-allocation virtual views. No POSIX flags or numeric authority.
//! Pages' RW HHDM stays mapped but is inaccessible through this owner. RO is a
//! property of the virtual view, not global physical immutability. Never execute.
use super::*;
use crate::frame_owner::Pages;
use aluminos_memory::{PAGE_SIZE, PhysRange, VirtAddr, VirtRange};
use core::mem::ManuallyDrop;

/// Preferred physical/virtual leaf alignment; exact-size allocation may fall back.
pub const PREFERRED_ALIGNMENT_PAGES: u64 = 1;
pub const RESERVATIONS_SUPPORTED: bool = false;
/// This architecture has no reservation constructor yet; eager owners remain
/// available. Uninhabited types keep unsupported capability paths explicit.
pub enum OwnedReservation {}
pub enum RetiredReservation {}
impl OwnedReservation {
    pub fn address(&self) -> u64 { match *self {} }
    pub fn bytes(&self) -> u64 { match *self {} }
    pub fn contains_committed(&self, _: u64, _: u64) -> bool { match *self {} }
    pub fn can_commit(&self, _: u64, _: u64) -> bool { match *self {} }
    pub(crate) fn prepare_commit(&mut self, _: u64, _: u64) -> Result<(), &'static str> { match *self {} }
}
impl RetiredReservation { pub fn release(self) { match self {} } }
/// Bounded owned journal including ancestors and base-page fallback.
pub const JOURNAL_WRITES: usize = super::super::paging::OWNED_JOURNAL_WRITES;
pub(super) const WINDOW_START: u64 = 0x0000_0400_0000_0000;
pub(super) const WINDOW_END: u64 = 0x0000_0500_0000_0000;
pub(super) fn overlaps_window(range: VirtRange) -> bool {
    range.start().get() < WINDOW_END && WINDOW_START < range.end().get()
}
// Leave eight entries for ancestors across page-table boundaries. Larger
// bounded chunks avoid exhausting intentions merely by splitting one owner.
const CHUNK_PAGES: u64 = boot_store::OWNED_EXTENSION_WRITES as u64 - 8;
// The admitted whole-allocation size remains 28 MiB.
pub const MAX_PAGES: u64 = 7168;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    ReadWrite,
}
impl Access {
    fn permissions(self) -> Permissions {
        match self {
            Self::ReadOnly => Permissions::ReadOnly,
            Self::ReadWrite => Permissions::ReadWrite,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Plain,
    Guarded,
    /// Exact backing with an aligned virtual base; no physical alignment claim.
    Aligned(u64),
}
impl Layout {
    /// Request numeric virtual alignment without granting backing authority.
    pub fn aligned(alignment:u64)->Result<Self,&'static str> {
        if alignment<PAGE_SIZE || !alignment.is_power_of_two(){return Err("owned alignment geometry");}
        Ok(Self::Aligned(alignment))
    }
}
/// Non-cloneable capability. Dropping leaks the lease deliberately: only verified
/// unmap may return it to Frames. No HHDM slice, pointer or Pages accessor exists.
pub struct OwnedMapping {
    pages: ManuallyDrop<Pages<'static>>,
    reservation: owned_ranges::Span,
    start: u64,
    length: u64,
    root: u64,
    access: Access,
    healthy: bool,
}
impl OwnedMapping {
    /// Numeric foreign-call address; dereference remains an unsafe caller act.
    pub fn address(&self) -> u64 {
        self.start
    }
    pub fn bytes(&self) -> u64 {
        self.length
    }
    pub fn access(&self) -> Access {
        self.access
    }
    fn mapping(&self, offset: u64, access: Access) -> Result<Mapping, Error> {
        let bytes = (self.length - offset).min(CHUNK_PAGES * PAGE_SIZE);
        Mapping::new(
            VirtRange::new(VirtAddr::new(self.start + offset), bytes)
                .map_err(|_| "owned virtual range")?,
            PhysRange::new(
                PhysAddr::new(self.pages.range().start().get() + offset),
                bytes,
            )
            .map_err(|_| "owned backing range")?,
            access.permissions(),
            MemoryKind::Normal,
        )
        .map_err(|_| "owned mapping geometry".into())
    }
    fn check(&self, active: &Active) -> Result<(), Error> {
        if !self.healthy || self.root != active.root || active._tables.is_none() {
            return Err("owned mapping poisoned or wrong root".into());
        }
        Ok(())
    }
}
impl Active {
    /// Called only inside Runtime's same-owner vector/mask guard.
    pub(crate) unsafe fn map_owned_inner(
        &mut self,
        pages: Pages<'static>,
        layout: Layout,
    ) -> Result<OwnedMapping, Error> {
        let length = pages.range().page_count() * PAGE_SIZE;
        if length == 0 || length / PAGE_SIZE > MAX_PAGES {
            return Err("owned allocation exceeds bound".into());
        }
        let guard = if layout == Layout::Guarded {
            PAGE_SIZE
        } else {
            0
        };
        let bytes = length.checked_add(guard * 2).ok_or("owned window overflow")?;
        let alignment=match layout {Layout::Aligned(value)=>value,_=>PAGE_SIZE};
        let span = self.owned_ranges.reserve_aligned(bytes,alignment)?;
        let reservation = VirtRange::new(VirtAddr::new(span.start()), span.end() - span.start())
            .map_err(|_| "owned reservation")?;
        let tables = self._tables.as_ref().ok_or("x86 mapping owner poisoned")?;
        // The stable-A/D private tree has remained exclusive since its full
        // admission audit. Preparation/readback still check every changed path.
        if !tables
            .intentions_vacant(reservation)
            .map_err(|_| "owned reservation inspection")?
        {
            return Err("owned virtual reservation overlaps mapping".into());
        }
        let start = span.start() + guard;
        // Only successfully unmapped owners return reservations. Failed maps
        // and dropped handles remain quarantined. Recheck guards before reuse.
        let mut owner = OwnedMapping {
            pages: ManuallyDrop::new(pages),
            reservation: span,
            start,
            length,
            root: self.root,
            access: Access::ReadWrite,
            healthy: false,
        };
        for offset in (0..length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: genuine consumed Pages; no alias access escapes. Entire
            // exclusive reservation was vacant; Runtime owns execution boundary.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(owner.mapping(offset, Access::ReadWrite)?) }?;
        }
        owner.healthy = true;
        Ok(owner)
    }
    pub(crate) unsafe fn protect_owned_inner(
        &mut self,
        owner: &mut OwnedMapping,
        access: Access,
    ) -> Result<(), Error> {
        owner.check(self)?;
        owner.healthy = false;
        for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: exact privately recorded chunks of this authentic owner.
            unsafe {
                self.change_owned(
                    owner.mapping(offset, owner.access)?,
                    Some(access.permissions()),
                )
            }?;
        }
        owner.access = access;
        owner.healthy = true;
        Ok(())
    }
    pub(crate) unsafe fn unmap_owned_inner(
        &mut self,
        mut owner: OwnedMapping,
    ) -> Result<Pages<'static>, Error> {
        owner.check(self)?;
        owner.healthy = false;
        for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: no safe access views exist; successful change includes CR3
            // retirement, changed-path readback and actual CR3 validation before
            // the next chunk/release.
            unsafe { self.change_owned(owner.mapping(offset, owner.access)?, None) }?;
        }
        // Every chunk completed all-home invalidation and actual-entry readback.
        // Check retained intentions for the entire reservation, including guards,
        // before making any VA
        // reusable. The consumed affine owner proves sole retirement; Runtime
        // retains its mask and the caller has ended all foreign/stack accesses.
        let range = VirtRange::new(VirtAddr::new(owner.reservation.start()),
            owner.reservation.end() - owner.reservation.start()).map_err(|_| "owned retirement range")?;
        if !self._tables.as_ref().ok_or("owned retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "owned retirement inspection")? {
            return Err("owned retirement not vacant".into());
        }
        // Full free metadata safely forgets only this vacant hole. It never
        // releases live reservations or weakens the physical lease contract.
        let _remembered = self.owned_ranges.release(owner.reservation)?;
        Ok(ManuallyDrop::into_inner(owner.pages))
    }
    #[inline(never)]
    unsafe fn change_owned(
        &mut self,
        original: Mapping,
        access: Option<Permissions>,
    ) -> Result<(), Error> {
        // This entry is private to authentic OwnedMapping methods: no safe
        // numeric caller can request removal/protection of kernel mappings.
        self.verify_mapping_faults()?;
        let before = mapping_capture(self.mapping_snapshot)?;
        self.check_mapping_state(&before)?;
        let tables = self._tables.as_mut().ok_or("x86 mapping owner poisoned")?;
        let allocated = tables.report().table_pages;
        let plan = tables.prepare_change::<{ boot_store::OWNED_EXTENSION_WRITES }>(original, access)
            .map_err(|_|"x86 incremental owned change preflight rejected")?;
        // SAFETY: permanent exclusive stable-A/D tree; the exact checked leaf
        // journal is broken and globally invalidated before replacements.
        let published=unsafe { plan.publish(|writes| {
            // SAFETY: verified same-owner leaves and checked controls, PGE and
            // PCIDE disabled. Reload even on failed publication. No nomem escape.
            {
                use aluminos_memory::tables::{ExtensionWrite,TableId,TableError};
                const W:usize=boot_store::OWNED_EXTENSION_WRITES;
                if writes.len()>W {return Err(TableError::Capacity);}
                let mut phase=[ExtensionWrite{table:TableId(0),table_address:PhysAddr::new(0),slot:0,expected:0,value:0};W];
                for (dst,src)in phase.iter_mut().zip(writes){*dst=ExtensionWrite{value:0,..*src};}
                // Preserve strict expected-word validation, break before make, and
                // complete remote invalidation even when publication fails.
                let broken=self.publication.replace_bounded::<W>(&phase[..writes.len()],allocated,0);
                invalidate(self.root);
                broken?;
                let mut count=0;
                for src in writes {if src.value!=0 {phase[count]=ExtensionWrite{expected:0,..*src};count+=1;}}
                let made=self.publication.publish_bounded::<W>(&phase[..count],allocated);
                invalidate(self.root);
                made
            }
        }) };
        let report=match published {
            Ok(report)=>report,
            Err(_)=>{self._tables=None;return Err("owned change publication failed; quarantined".into());}
        };
        let completed=(||->Result<(),Error>{
            let after = mapping_capture(self.mapping_snapshot)?;
            self.check_mapping_state(&after)?;
            if before.snapshot.cr0 != after.snapshot.cr0 || before.snapshot.cr4 != after.snapshot.cr4 {
                return Err("owned change controls changed".into());
            }
            self.verify_mapping_faults()?;
            self._tables.as_ref().ok_or("owned change owner poisoned")?
                .check_root_addresses(&[PhysAddr::new(after.root)])
                .map_err(|_|Error::from("owned change root changed; quarantined"))
        })();
        if let Err(error)=completed {
            self._tables=None;return Err(error);
        }
        self.report = report;
        Ok(())
    }
}
