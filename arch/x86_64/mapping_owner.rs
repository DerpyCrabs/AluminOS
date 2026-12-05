//! Native whole-allocation virtual views. No POSIX flags or numeric authority.
//! Pages' RW HHDM stays mapped but is inaccessible through this owner. RO is a
//! property of the virtual view, not global physical immutability. Never execute.
use super::*;
use crate::frame_owner::Pages;
use aluminos_memory::{PAGE_SIZE, PhysRange, VirtAddr, VirtRange};
use core::mem::ManuallyDrop;

/// Preferred physical/virtual leaf alignment; exact-size allocation may fall back.
pub const PREFERRED_ALIGNMENT_PAGES: u64 = 512;
pub const RESERVATIONS_SUPPORTED: bool = true;
#[path = "reserved_mapping.rs"]
mod reservations;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservationAccess { NoAccess, ReadOnly, ReadWrite, ReadExecute }
pub use reservations::{OwnedReservation, RetiredReservation};
/// Bounded owned journal including ancestors and base-page fallback.
pub(super) fn overlaps_window(range: VirtRange) -> bool {
    range.start().get() < WINDOW_END && WINDOW_START < range.end().get()
}
#[path = "owned_bounds.rs"]
mod bounds;
use bounds::CHUNK_PAGES;
pub use bounds::MAX_PAGES;
pub(super) use bounds::{WINDOW_START, WINDOW_END};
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
        let bytes = self.length.checked_sub(offset).ok_or("owned offset overflow")?.min(CHUNK_PAGES * PAGE_SIZE);
        let virtual_start = self.start.checked_add(offset).ok_or("owned virtual overflow")?;
        let physical_start = self.pages.range().start().get().checked_add(offset).ok_or("owned backing overflow")?;
        Mapping::new(
            VirtRange::new(VirtAddr::new(virtual_start), bytes)
                .map_err(|_| "owned virtual range")?,
            PhysRange::new(
                PhysAddr::new(physical_start),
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
        let (length,bytes) = bounds::allocation(pages.range().page_count(),layout == Layout::Guarded)
            .ok_or("owned allocation exceeds address window")?;
        let guard = if layout == Layout::Guarded {
            PAGE_SIZE
        } else {
            0
        };
        let block_bytes = PREFERRED_ALIGNMENT_PAGES * PAGE_SIZE;
        let span = match layout {
            Layout::Plain if length >= block_bytes && pages.range().start().get() % block_bytes == 0 => {
                self.owned_ranges.reserve_aligned(bytes, block_bytes)
                    .or_else(|_| self.owned_ranges.reserve_aligned(bytes, PAGE_SIZE))
            }
            Layout::Aligned(value) => self.owned_ranges.reserve_aligned(bytes, value),
            Layout::Plain | Layout::Guarded => self.owned_ranges.reserve_aligned(bytes, PAGE_SIZE),
        }?;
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
        let start = span.start().checked_add(guard).ok_or("owned guard overflow")?;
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
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(owner.mapping(offset, Access::ReadWrite)?, true, None) }?;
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
        let mut unmap_err: Option<Error> = None;
        // SAFETY: unmapping only transitions present -> non-present PTEs while
        // MappingGuard holds the active root and IRQ mask. Defer global TLB
        // invalidation until all chunks are cleared so one shootdown retires
        // the entire OwnedMapping instead of one per 2 MiB chunk, and always
        // invalidate unconditionally even on partial failure.
        unsafe {
            for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
                let res = owner
                    .mapping(offset, owner.access)
                    .and_then(|m| self.change_owned_inner(m, None, None, false));
                if let Err(err) = res {
                    unmap_err = Some(err);
                    break;
                }
            }
            invalidate_range(self.root, owner.start, owner.length / PAGE_SIZE);
        }
        if let Some(err) = unmap_err {
            return Err(err);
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
        unsafe { self.change_owned_inner(original, access, None, true) }
    }
    unsafe fn change_owned_inner(&mut self, original: Mapping, access: Option<Permissions>, hhdm: Option<u64>, flush_tlb: bool) -> Result<(), Error> {
        // This entry is private to authentic OwnedMapping methods: no safe
        // numeric caller can request removal/protection of kernel mappings.
        self.verify_mapping_faults()?;
        let before = mapping_capture_cached_mtrrs(self.mapping_snapshot, &self.mapping_mtrrs);
        self.check_mapping_state(&before)?;
        let tables = self._tables.as_mut().ok_or("x86 mapping owner poisoned")?;
        tables.isolate_owned_intention(original).map_err(|_| "owned subrange identity mismatch")?;
        let allocated = tables.report().table_pages;
        let plan = match hhdm {
            Some(offset) => tables.prepare_owned_change::<{ boot_store::OWNED_EXTENSION_WRITES }>(original, access, Some(offset)),
            None => tables.prepare_change::<{ boot_store::OWNED_EXTENSION_WRITES }>(original, access),
        }
            .map_err(|_|"x86 incremental owned change preflight rejected")?;
        // SAFETY: permanent exclusive stable-A/D tree; the exact checked leaf
        // journal is broken and globally invalidated before replacements.
        let published=unsafe { plan.publish(|writes| {
            // SAFETY: verified same-owner leaves and checked controls, PGE and
            // PCIDE disabled. Invalidate even on failed publication. No nomem escape.
            {
                use aluminos_memory::tables::{ExtensionWrite,TableId,TableError};
                const W:usize=boot_store::OWNED_EXTENSION_WRITES;
                if writes.len()>W {return Err(TableError::Capacity);}
                let mut phase=[ExtensionWrite{table:TableId(0),table_address:PhysAddr::new(0),slot:0,expected:0,value:0};W];
                for (dst,src)in phase.iter_mut().zip(writes){*dst=ExtensionWrite{value:0,..*src};}
                // Preserve strict expected-word validation, break before make, and
                // complete remote invalidation even when publication fails.
                let broken=self.publication.replace_bounded::<W>(&phase[..writes.len()],allocated,0);
                if flush_tlb || access.is_some() {
                    let range = original.virtual_range();
                    invalidate_range(self.root, range.start().get(), range.page_count());
                }
                broken?;
                let mut count=0;
                for src in writes {if src.value!=0 {phase[count]=ExtensionWrite{expected:0,..*src};count+=1;}}
                if count > 0 {
                    // Intel SDM 4.10.4.3: non-present (P=0) PTEs written in the
                    // break phase are never cached by x86 TLBs, so the break
                    // shootdown above already invalidated all stale translations.
                    self.publication.publish_bounded::<W>(&phase[..count], allocated)
                } else {
                    Ok(())
                }
            }
        }) };
        let report=match published {
            Ok(report)=>report,
            Err(_)=>{self._tables=None;return Err("owned change publication failed; quarantined".into());}
        };
        let completed=(||->Result<(),Error>{
            let after = mapping_capture_cached_mtrrs(self.mapping_snapshot, &self.mapping_mtrrs);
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
