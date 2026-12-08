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
pub use reservations::{OwnedReservation, RetiredReservation, SharedPhysExtent};
pub(crate) use reservations::CommitmentBacking;
/// Bounded owned journal including ancestors and base-page fallback.
pub(super) fn overlaps_window(range: VirtRange) -> bool {
    range.start().get() < WINDOW_END && WINDOW_START < range.end().get()
}
#[path = "owned_bounds.rs"]
mod bounds;
use bounds::CHUNK_PAGES;
pub use bounds::MAX_PAGES;
pub(super) use bounds::{HUGE_WINDOW_START, LOW_WINDOW_END, LOW_WINDOW_START, WINDOW_END, WINDOW_START};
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
#[derive(Clone, Copy)]
pub(crate) enum ShootdownMask<'a> {
    Static(u64),
    /// Load atomically AFTER publishing PTEs and a SeqCst fence (Dekker
    /// ordering against a migrating thread that sets its bit before switching in).
    Dynamic(&'a core::sync::atomic::AtomicU64),
}

impl ShootdownMask<'_> {
    #[inline]
    pub(crate) fn resolve(self) -> u64 {
        match self {
            Self::Static(m) => m,
            Self::Dynamic(atom) => {
                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                atom.load(core::sync::atomic::Ordering::Acquire)
            }
        }
    }
}

pub(super) enum ChangeMode<'a> {
    Update {
        access: Option<Permissions>,
        hhdm: Option<u64>,
        flush_tlb: bool,
        target_mask: ShootdownMask<'a>,
    },
    DemoteBlock,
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
                self.huge_owned_ranges.reserve_aligned(bytes, block_bytes)
                    .or_else(|_| self.owned_ranges.reserve_aligned(bytes, block_bytes))
                    .or_else(|_| self.owned_ranges.reserve_aligned(bytes, PAGE_SIZE))
            }
            Layout::Aligned(value) if value >= block_bytes && bytes >= block_bytes => {
                self.huge_owned_ranges.reserve_aligned(bytes, value)
                    .or_else(|_| self.owned_ranges.reserve_aligned(bytes, value))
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
        let before = self.begin_checked_controls()?;
        for offset in (0..length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: genuine consumed Pages; no alias access escapes. Entire
            // exclusive reservation was vacant; Runtime owns execution boundary.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(owner.mapping(offset, Access::ReadWrite)?, true, None, false) }?;
        }
        self.finish_checked_controls(&before)?;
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
        let before = self.begin_checked_controls()?;
        for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: exact privately recorded chunks of this authentic owner.
            unsafe {
                self.change_owned_inner(
                    owner.mapping(offset, owner.access)?,
                    ChangeMode::Update {
                        access: Some(access.permissions()),
                        hhdm: None,
                        flush_tlb: true,
                        target_mask: ShootdownMask::Static(u64::MAX),
                    },
                    false,
                )
            }?;
        }
        self.finish_checked_controls(&before)?;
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
        let before = self.begin_checked_controls()?;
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
                    .and_then(|m| {
                        self.change_owned_inner(
                            m,
                            ChangeMode::Update {
                                access: None,
                                hhdm: None,
                                flush_tlb: false,
                                target_mask: ShootdownMask::Static(u64::MAX),
                            },
                            false,
                        )
                    });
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
        self.finish_checked_controls(&before)?;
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
        let _remembered = if owner.reservation.start() >= HUGE_WINDOW_START {
            self.huge_owned_ranges.release(owner.reservation)?
        } else {
            self.owned_ranges.release(owner.reservation)?
        };
        Ok(ManuallyDrop::into_inner(owner.pages))
    }
    pub(super) unsafe fn change_owned_inner(&mut self, original: Mapping, mode: ChangeMode<'_>, check_controls: bool) -> Result<(), Error> {
        let pages = original.virtual_range().page_count();
        let is_huge_leaf = !matches!(mode, ChangeMode::DemoteBlock)
            && pages == 512
            && self
                ._tables
                .as_ref()
                .is_some_and(|t| t.is_block_leaf(original.virtual_range().start()).unwrap_or(false));
        // Dispatch small leaf changes and single 2 MiB PDE updates/unmaps to tight
        // stack-allocated plans instead of zeroing/copying a 22 KiB 540-entry plan.
        unsafe {
            if matches!(mode, ChangeMode::DemoteBlock) || (pages > 32 && !is_huge_leaf) {
                self.change_owned_bounded::<{ boot_store::OWNED_EXTENSION_WRITES }>(original, mode, check_controls)
            } else if is_huge_leaf || pages <= 4 {
                self.change_owned_bounded::<4>(original, mode, check_controls)
            } else {
                self.change_owned_bounded::<32>(original, mode, check_controls)
            }
        }
    }
    #[inline(never)]
    unsafe fn change_owned_bounded<const W: usize>(&mut self, original: Mapping, mode: ChangeMode<'_>, check_controls: bool) -> Result<(), Error> {
        // This entry is private to authentic OwnedMapping/OwnedReservation methods:
        // no safe numeric caller can request removal/protection of kernel mappings.
        let before = if check_controls {
            Some(self.begin_checked_controls()?)
        } else {
            None
        };
        let tables = self._tables.as_mut().ok_or("x86 mapping owner poisoned")?;
        tables.isolate_owned_intention(original).map_err(|_| "owned subrange identity mismatch")?;
        let allocated = tables.report().table_pages;
        let (flush_tlb, target_mask, fence_before) = match mode {
            ChangeMode::Update { access, flush_tlb, target_mask, .. } => {
                let mask = if access.is_some() { target_mask } else { ShootdownMask::Static(u64::MAX) };
                (flush_tlb, mask, false)
            }
            ChangeMode::DemoteBlock => (true, ShootdownMask::Static(u64::MAX), true),
        };
        let plan = match mode {
            ChangeMode::Update { access, hhdm: Some(offset), .. } => {
                tables.prepare_owned_change::<W>(original, access, Some(offset))
            }
            ChangeMode::Update { access, hhdm: None, .. } => {
                tables.prepare_change::<W>(original, access)
            }
            ChangeMode::DemoteBlock => {
                tables.prepare_owned_demote_block::<W>(original)
            }
        }
            .map_err(|_|"x86 incremental owned change preflight rejected")?;
        // SAFETY: permanent exclusive stable-A/D tree; for same-PA normal-memory
        // permission updates and 2 MiB -> 4 KiB demotion, atomic in-place PTE/PDE
        // replacement avoids transient non-present windows for concurrent readers,
        // followed immediately by TLB invalidation (masked INVLPG for scoped live
        // updates, full all-CPU shootdown for unmap/demote/error).
        let published=unsafe { plan.publish(|writes| {
            // SAFETY: verified same-owner leaves and checked controls, PGE and
            // PCIDE disabled. Invalidate even on failed publication. No nomem escape.
            {
                if fence_before {
                    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                }
                let result = self.publication.replace_bounded::<W>(writes, allocated, 0);
                if flush_tlb || result.is_err() {
                    let range = original.virtual_range();
                    let mask = if result.is_ok() {
                        match target_mask {
                            ShootdownMask::Static(m) => m,
                            ShootdownMask::Dynamic(atom) => {
                                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                                atom.load(core::sync::atomic::Ordering::SeqCst)
                            }
                        }
                    } else {
                        u64::MAX
                    };
                    invalidate_range_masked(self.root, range.start().get(), range.page_count(), mask);
                }
                result
            }
        }) };
        let report=match published {
            Ok(report)=>report,
            Err(_)=>{self._tables=None;return Err("owned change publication failed; quarantined".into());}
        };
        if let Some(ref before) = before {
            self.finish_checked_controls(before)?;
        }
        self.report = report;
        Ok(())
    }
}
