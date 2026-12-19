//! Native whole-allocation virtual views. No POSIX flags or numeric authority.
//! Pages' RW HHDM stays mapped but is inaccessible through this owner. RO is a
//! property of the virtual view, not global physical immutability. Never execute.
use super::*;
use aluminos_memory::{PAGE_SIZE, VirtRange};
#[cfg(not(test))]
use aluminos_memory::{PhysRange, VirtAddr};

/// Preferred physical/virtual leaf alignment; exact-size allocation may fall back.
pub const PREFERRED_ALIGNMENT_PAGES: u64 = 512;
pub const RESERVATIONS_SUPPORTED: bool = true;
/// Bounded owned journal including ancestors and base-page fallback.
#[path = "owned_bounds.rs"]
mod bounds;
pub(super) use bounds::{WINDOW_START, WINDOW_END};
#[cfg(not(test))]
pub use bounds::MAX_PAGES;
// Final TTBR0 starts with the UART at DEVICE_VA. Keep fixed images below it.
pub(super) const LOW_WINDOW_START: u64 = 0x0020_0000;
pub(super) fn overlaps_window(range: VirtRange) -> bool {
    (range.start().get() < DEVICE_VA && LOW_WINDOW_START < range.end().get())
        || (range.start().get() < WINDOW_END && WINDOW_START < range.end().get())
}
const CHUNK_PAGES: u64 = 512;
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
    /// Plain exact backing with an aligned virtual base, not physical backing.
    Aligned(u64),
}
impl Layout {
    /// Request numeric virtual alignment without granting backing authority.
    pub fn aligned(alignment:u64)->Result<Self,&'static str> {
        if alignment<PAGE_SIZE || !alignment.is_power_of_two(){return Err("owned alignment geometry");}
        Ok(Self::Aligned(alignment))
    }
}
// Match frame_owner's existing fixture boundary: numeric policy is testable
// without manufacturing physical Pages. Actual owner code remains in guest
// compilation and the native mapping smoke; host tests grant no access authority.
#[cfg(not(test))]
pub use hardware::OwnedMapping;
#[cfg(not(test))]
#[path = "reserved_mapping.rs"]
mod reserved;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReservationAccess { NoAccess, ReadOnly, ReadWrite, ReadExecute }
#[derive(Clone, Copy, PartialEq, Eq)]
enum SharedKind { Immutable, Data }
impl SharedKind {
    fn permits(self, access: ReservationAccess) -> bool {
        match self {
            Self::Immutable => access != ReservationAccess::ReadWrite,
            Self::Data => access != ReservationAccess::ReadExecute,
        }
    }
}
#[test]
fn shared_data_allows_writable_and_read_only_aliases_without_execution() {
    use ReservationAccess::*;
    for kind in [SharedKind::Immutable, SharedKind::Data] {
        assert!(kind.permits(ReadOnly));
        assert!(kind.permits(NoAccess));
    }
    assert!(SharedKind::Data.permits(ReadWrite));
    assert!(!SharedKind::Data.permits(ReadExecute));
    assert!(!SharedKind::Immutable.permits(ReadWrite));
    assert!(SharedKind::Immutable.permits(ReadExecute));
}
#[cfg(not(test))]
pub(crate) use reserved::Backing;
#[cfg(not(test))]
pub use reserved::{OwnedReservation, RetiredReservation, SharedPhysExtent};
#[cfg(not(test))]
enum Change {
    View(Option<Permissions>),
    Reserved { access: Option<Permissions>, hhdm: u64 },
    Map { hhdm: u64 },
}
#[cfg(not(test))]
mod hardware {
use super::*;
use crate::frame_owner::Pages;
use core::mem::ManuallyDrop;

/// Non-cloneable capability. Dropping leaks the lease deliberately: only verified
/// unmap may return it to Frames. No HHDM slice, pointer or Pages accessor exists.
pub struct OwnedMapping {
    pages: ManuallyDrop<Pages<'static>>,
    reservation: owned_ranges::Span,
    start: u64,
    length: u64,
    roots: [u64; 2],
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
    fn mapping(&self, offset: u64, access: Access) -> Result<Mapping, &'static str> {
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
    fn check(&self, active: &Active) -> Result<(), &'static str> {
        if !self.healthy || self.roots != active.roots || active._final_tables.is_none() {
            return Err("owned mapping poisoned or wrong root".into());
        }
        Ok(())
    }
}
impl Active {
    /// Called only inside the authenticated CPU-local vector/mask guard with
    /// exclusive ownership of the entire Active transaction.
    pub(crate) unsafe fn map_owned_inner(
        &mut self,
        pages: Pages<'static>,
        layout: Layout,
        profile_clock: Option<&MappingProfileClock>,
    ) -> Result<OwnedMapping, &'static str> {
        let length = pages.range().page_count() * PAGE_SIZE;
        if length == 0 || length / PAGE_SIZE > MAX_PAGES {
            return Err("owned allocation exceeds bound".into());
        }
        let started = mapping_profile_start(profile_clock);
        let guard = if layout == Layout::Guarded {
            PAGE_SIZE
        } else {
            0
        };
        let bytes = length.checked_add(guard * 2).ok_or("owned window overflow")?;
        // Prefer matching large physical/virtual alignment without rounding the
        // owned backing or reservation. If aligned VA admission lacks metadata
        // or space, retain the caller's original alignment and page fallback.
        let requested_alignment = match layout { Layout::Aligned(a)=>a, _=>PAGE_SIZE };
        let preferred = if guard==0 && length>=512*PAGE_SIZE
            && pages.range().start().get()%(512*PAGE_SIZE)==0 {
            requested_alignment.max(512*PAGE_SIZE)
        } else { requested_alignment };
        let span = match self.owned_ranges.reserve_aligned(bytes, preferred) {
            Ok(span)=>span,
            Err(_) if preferred!=requested_alignment=>self.owned_ranges.reserve_aligned(bytes,requested_alignment)?,
            Err(error)=>return Err(error),
        };
        let reservation = VirtRange::new(VirtAddr::new(span.start()), span.end() - span.start())
            .map_err(|_| "owned reservation")?;
        let tables = self._final_tables.as_ref().ok_or("ARM mapping owner poisoned")?;
        // The private tree remains exclusively held since its last full
        // inspection. Preflight and publication still inspect actual entries.
        let vacant = tables.intentions_vacant(reservation);
        mapping_profile_end(profile_clock, 0, started);
        if !vacant.map_err(|_| "owned reservation inspection")? {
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
            roots: self.roots,
            access: Access::ReadWrite,
            healthy: false,
        };
        for offset in (0..length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: genuine consumed Pages; no alias access escapes. Entire
            // exclusive reservation was vacant; Runtime owns execution boundary.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(owner.mapping(offset, Access::ReadWrite)?, profile_clock) }?;
        }
        owner.healthy = true;
        if !crate::browser_diagnostics::measuring_memory() {
            use core::sync::atomic::{AtomicU64,Ordering};
            static MAPS: AtomicU64 = AtomicU64::new(0);
            let count=MAPS.fetch_add(1,Ordering::Relaxed)+1;
            if count%256==0 {
                crate::browser_guest::native_failure(format_args!("owned-va maps={count} end={:#x} tables={}",span.end(),self._final_tables.as_ref().ok_or("owned map poisoned")?.report().table_pages));
            }
        }
        Ok(owner)
    }
    pub(crate) unsafe fn protect_owned_inner(
        &mut self,
        owner: &mut OwnedMapping,
        access: Access,
    ) -> Result<(), &'static str> {
        owner.check(self)?;
        owner.healthy = false;
        for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: exact privately recorded chunks of this authentic owner.
            unsafe {
                self.change_owned(
                    owner.mapping(offset, owner.access)?,
                    Change::View(Some(access.permissions())),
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
    ) -> Result<Pages<'static>, &'static str> {
        owner.check(self)?;
        owner.healthy = false;
        for offset in (0..owner.length).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: no safe access views exist; successful change includes completed ARM BBM
            // invalidation and actual-root verification before the next chunk/release.
            unsafe { self.change_owned(owner.mapping(offset, owner.access)?, Change::View(None)) }?;
        }
        // Every chunk completed ARM invalidation and actual-root inspection.
        // Check the entire reservation, including guards, before making any VA
        // reusable. The consumed affine owner proves sole retirement; Runtime
        // retains its mask and the caller has ended all foreign/stack accesses.
        let range = VirtRange::new(VirtAddr::new(owner.reservation.start()),
            owner.reservation.end() - owner.reservation.start()).map_err(|_| "owned retirement range")?;
        if !self._final_tables.as_ref().ok_or("owned retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "owned retirement inspection")? {
            return Err("owned retirement not vacant".into());
        }
        // Full free metadata safely forgets only this vacant hole. It never
        // releases live reservations or weakens the physical lease contract.
        let _remembered = self.owned_ranges.release(owner.reservation)?;
        if !_remembered && !crate::browser_diagnostics::measuring_memory() {
            use core::sync::atomic::{AtomicU64,Ordering};
            static FORGOTTEN: AtomicU64 = AtomicU64::new(0);
            let count=FORGOTTEN.fetch_add(1,Ordering::Relaxed)+1;
            if count.is_power_of_two() {
                crate::browser_guest::native_failure(format_args!("owned-va forgotten-hole count={count} start={:#x} end={:#x}",owner.reservation.start(),owner.reservation.end()));
            }
        }
        Ok(ManuallyDrop::into_inner(owner.pages))
    }
    #[inline(never)]
    pub(super) unsafe fn change_owned(
        &mut self,
        mapping: Mapping,
        change: Change,
    ) -> Result<(), &'static str> {
        // This entry is private to authentic OwnedMapping methods: no safe
        // numeric caller can request removal/protection of kernel mappings.
        let before = capture_runtime(self.mapping_state);
        if !before.same_controls(self.mapping_state) || before.daif != 0x3c0 {
            return Err("ARM owned change controls/root changed");
        }
        format_display(before, self.display.is_some())?;
        const W: usize = boot_store::OWNED_EXTENSION_WRITES;
        let range = mapping.virtual_range();
        let tables = self._final_tables.as_mut().ok_or("ARM mapping owner poisoned")?;
        let allocated = tables.report().table_pages;
        let (plan, access) = match change {
            Change::Map { hhdm } => {
                boot_store::owned_remap_allowed_bounded::<W>(self.retained, mapping)?;
                (tables.prepare_owned_remap::<W>(mapping, hhdm), Some(mapping.permissions()))
            }
            Change::Reserved { access, hhdm } => {
                tables.isolate_owned_intention(mapping).map_err(|_| "owned subrange identity mismatch")?;
                (tables.prepare_owned_change::<W>(mapping, access, Some(hhdm)), access)
            }
            Change::View(access) => {
                tables.isolate_owned_intention(mapping).map_err(|_| "owned subrange identity mismatch")?;
                (tables.prepare_change::<W>(mapping, access), access)
            }
        };
        let plan = plan.map_err(|_| "ARM owned change preflight rejected")?;
        // SAFETY: same admitted exclusive arena, locally masked PE. Exact old
        // leaves are broken/invalidated before replacement; no other writes.
        let published = unsafe { plan.publish(|writes| {
            use aluminos_memory::tables::{ExtensionWrite, TableError};
            if writes.len() > W { return Err(TableError::Capacity); }
            if matches!(change, Change::Map { .. }) {
                asm!("dsb ishst", options(nostack, preserves_flags));
                let made = self.publication.publish_bounded::<W>(writes, allocated);
                invalidate_mapping(range);
                return made;
            }
            let mut phase = [ExtensionWrite { table: aluminos_memory::tables::TableId(0), table_address: PhysAddr::new(0), slot: 0, expected: 0, value: 0 }; W];
            for (dst, src) in phase.iter_mut().zip(writes) {
                *dst = ExtensionWrite { value: 0, ..*src };
            }
            // SAFETY: exclusive table transaction and admitted local roots; exact owned leaves only.
            // HA/HD are disabled by Format. Break all old descriptors, complete
            // invalidation even on failure, and only then publish replacements.
            // Execution, stack, vectors and arena remain in unchanged high RAM.
            {
                let broken = self.publication.replace_bounded::<W>(&phase[..writes.len()], allocated, 0);
                invalidate_mapping(range);
                broken?;
                let mut count = 0;
                for src in writes {
                    if src.value != 0 {
                        phase[count] = ExtensionWrite { expected: 0, ..*src };
                        count += 1;
                    }
                }
                let made = self.publication.publish_bounded::<W>(&phase[..count], allocated);
                invalidate_mapping(range);
                made
            }
        }).inspect(|_| {
            if access.is_some_and(Permissions::executable) {
                // All leaves are readable and verified. Complete data cleans to
                // PoU before discarding stale instructions on all sharing CPUs.
                let ctr: u64;
                asm!("mrs {}, ctr_el0", out(reg) ctr, options(nostack, preserves_flags));
                let line = 4usize << ((ctr >> 16) & 15);
                for va in (range.start().get()..range.end().get()).step_by(line) {
                    asm!("dc cvau, {}", in(reg) va, options(nostack, preserves_flags));
                }
                asm!("dsb ish", "ic ialluis", "dsb ish", "isb", options(nostack, preserves_flags));
            }
        }) };
        let report = match published {
            Ok(report) => report,
            Err(_) => { self._final_tables=None; return Err("ARM owned publication failed; quarantined"); }
        };
        let after = capture_runtime(self.mapping_state);
        if !after.same_controls(before) || after.roots != self.roots
            || format_display(after, self.display.is_some()).is_err()
            || !self._final_tables.as_ref().is_some_and(|tables|
                tables.check_root_addresses(&after.roots.map(PhysAddr::new)).is_ok()) {
            self._final_tables=None;
            return Err("ARM owned change controls/root changed; quarantined");
        }
        self.report = report;
        Ok(())
    }
}

}
