//! Affine vacant VA and explicitly committed backing. No lazy fault authority.
use super::*;
use crate::frame_owner::Pages;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;

// Reservations must remain splittable at any 4 KiB boundary unless committed
// explicitly as a 2 MiB huge-page commitment (`huge: true`).
const RESERVATION_CHUNK: u64 = (if CHUNK_PAGES < 512 { CHUNK_PAGES } else { 511 }) * PAGE_SIZE;
const HUGEPAGE_BYTES: u64 = 512 * PAGE_SIZE;
impl ReservationAccess {
    fn permissions(self) -> Option<Permissions> {
        match self {
            Self::NoAccess => None, Self::ReadOnly => Some(Permissions::ReadOnly),
            Self::ReadWrite => Some(Permissions::ReadWrite), Self::ReadExecute => Some(Permissions::ReadExecute),
        }
    }
}
struct Commitment { access: ReservationAccess, offset: u64, pages: ManuallyDrop<Pages<'static>>, huge: bool }
impl Commitment {
    fn bytes(&self) -> u64 { self.pages.range().page_count() * PAGE_SIZE }
    fn chunk_step(&self) -> u64 { if self.huge { HUGEPAGE_BYTES } else { RESERVATION_CHUNK } }
    fn mapping(&self, base: u64, offset: u64, permissions: Permissions) -> Result<Mapping, &'static str> {
        let bytes = (self.bytes() - offset).min(self.chunk_step());
        Mapping::new(
            VirtRange::new(VirtAddr::new(base + self.offset + offset), bytes).map_err(|_| "commit virtual range")?,
            PhysRange::new(PhysAddr::new(self.pages.range().start().get() + offset), bytes).map_err(|_| "commit backing range")?,
            permissions, MemoryKind::Normal,
        ).map_err(|_| "commit geometry")
    }
}
/// Only Active mints this owner. Drop intentionally retains mapped backing and
/// reserved VA; only completed retirement may return either resource for reuse.
pub struct OwnedReservation {
    span: owned_ranges::Span,
    root: u64,
    healthy: bool,
    committed: Vec<Commitment>,
}
impl OwnedReservation {
    pub fn address(&self) -> u64 { self.span.start() }
    pub fn bytes(&self) -> u64 { self.span.end() - self.span.start() }
    /// Pins may span adjacent committed extents, never a vacant gap.
    pub fn contains_committed(&self, offset: u64, bytes: u64) -> bool {
        let Some(end) = offset.checked_add(bytes) else { return false; };
        if !self.healthy || bytes == 0 || end > self.bytes() { return false; }
        let mut cursor = offset;
        while cursor < end {
            let Some(chunk) = self.committed.iter().find(|c| c.offset <= cursor && cursor < c.offset + c.bytes()) else { return false; };
            cursor = chunk.offset + chunk.bytes();
        }
        true
    }
    /// Partition backing before the table lock. Failure may leave finer extents,
    /// but never changes coverage or releases pages. All new metadata is prepared
    /// here so publication/retirement performs no allocator calls.
    pub(crate) fn prepare_protect(&mut self, offset: u64, bytes: u64) -> Result<(), &'static str> {
        if (offset | bytes) % PAGE_SIZE != 0 || !self.contains_committed(offset, bytes) {
            return Err("decommit range not fully committed");
        }
        self.committed.try_reserve(2).map_err(|_| "decommit metadata allocation")?;
        for boundary in [offset, offset + bytes] {
            if let Some(index) = self.committed.iter().position(|c| c.offset < boundary && boundary < c.offset + c.bytes()) {
                let chunk = &mut self.committed[index];
                if chunk.huge && (boundary - chunk.offset) % HUGEPAGE_BYTES != 0 {
                    return Err("cannot split huge reservation commitment");
                }
                let pages = chunk.pages.split_off((boundary - chunk.offset) / PAGE_SIZE).map_err(|_| "decommit backing metadata")?;
                let access = chunk.access;
                let huge = chunk.huge;
                self.committed.push(Commitment { access, offset: boundary, pages: ManuallyDrop::new(pages), huge });
            }
        }
        Ok(())
    }
    pub(crate) fn prepare_decommit(&mut self, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        self.prepare_protect(offset, bytes)?;
        let mut retired = RetiredReservation { committed: Vec::new() };
        retired.committed.try_reserve(self.committed.iter().filter(|c| c.offset >= offset && c.offset < offset + bytes).count())
            .map_err(|_| "decommit retirement metadata")?;
        Ok(retired)
    }
    pub fn can_commit(&self, offset: u64, bytes: u64) -> bool {
        let Some(end) = offset.checked_add(bytes) else { return false; };
        if !self.healthy || bytes == 0 || (offset | bytes) % PAGE_SIZE != 0 || end > self.bytes() {
            return false;
        }
        if self.committed.iter().any(|c| offset < c.offset + c.bytes() && c.offset < end) {
            return false;
        }
        true
    }
    pub(crate) fn prepare_commit(&mut self, offset: u64, bytes: u64) -> Result<(), &'static str> {
        if !self.can_commit(offset, bytes) { return Err("commit range or capacity"); }
        // Run before entering the shared mapping transaction. Publishing the
        // prepared owned chunk below cannot allocate or reenter the allocator.
        self.committed.try_reserve(1).map_err(|_| "commit metadata allocation")
    }
    fn check(&self, active: &Active) -> Result<(), &'static str> {
        if !self.healthy || self.root != active.root || active._tables.is_none() {
            return Err("reservation poisoned or wrong root");
        }
        Ok(())
    }
}
/// All virtual aliases have been revoked and checked. May retain physical
/// backing until peer fault probes finish, then release it outside table locks.
pub struct RetiredReservation { committed: Vec<Commitment> }
impl RetiredReservation {
    pub fn release(self) {
        for chunk in self.committed { drop(ManuallyDrop::into_inner(chunk.pages)); }
    }
}
impl Active {
    /// Outer error poisons the shared table service. Inner errors represent
    /// finite VA admission failure, which changes no published mapping.
    pub(crate) fn reserve_owned_inner(&mut self, bytes: u64, alignment: u64)
        -> Result<Result<OwnedReservation, &'static str>, &'static str> {
        if bytes == 0 || bytes % PAGE_SIZE != 0 || bytes / PAGE_SIZE > MAX_PAGES
            || alignment < PAGE_SIZE || !alignment.is_power_of_two() {
            return Ok(Err("reservation geometry"));
        }
        if self._tables.is_none() { return Err("reservation mapping owner poisoned"); }
        let span = match self.owned_ranges.reserve_aligned(bytes, alignment) {
            Ok(span) => span,
            Err(error) => return Ok(Err(error)),
        };
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation { span, root: self.root, healthy: true, committed: Vec::new() }))
    }
    pub(crate) fn reserve_owned_at_inner(&mut self, address: u64, bytes: u64)
        -> Result<Result<OwnedReservation, &'static str>, &'static str> {
        if bytes == 0 || bytes % PAGE_SIZE != 0 || address % PAGE_SIZE != 0 || bytes / PAGE_SIZE > MAX_PAGES {
            return Ok(Err("reservation geometry"));
        }
        if self._tables.is_none() { return Err("reservation mapping owner poisoned"); }
        let span = match self.owned_ranges.reserve_exact(address, bytes) {
            Ok(span) => span,
            Err(error) => return Ok(Err(error)),
        };
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation { span, root: self.root, healthy: true, committed: Vec::new() }))
    }
    /// # Safety
    /// Authenticated shared mapping transaction; caller prepared metadata and
    /// supplies exclusive, initialized Pages. No new range is exposed yet.
    pub(crate) unsafe fn commit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, pages: Pages<'static>, huge: bool) -> Result<(), &'static str> {
        owner.check(self)?;
        if huge {
            let bytes = pages.range().page_count() * PAGE_SIZE;
            if (owner.address() + offset) % HUGEPAGE_BYTES != 0
                || pages.range().start().get() % HUGEPAGE_BYTES != 0
                || bytes == 0
                || bytes % HUGEPAGE_BYTES != 0
            {
                return Err("huge reservation alignment");
            }
        }
        // Retain backing before the first PTE publication. Any subsequent error
        // quarantines both the capability and its physical pages, even on Drop.
        if owner.committed.len() == owner.committed.capacity() { return Err("commit slot not prepared"); }
        owner.healthy = false;
        owner.committed.push(Commitment { access: ReservationAccess::ReadWrite, offset, pages: ManuallyDrop::new(pages), huge });
        let chunk = owner.committed.last().ok_or("commit slot absent")?;
        for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
            // SAFETY: prepared disjoint subrange of this authentic reservation;
            // retained initialized Pages and exclusive table publication guard.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(
                chunk.mapping(owner.address(), at, Permissions::ReadWrite)?, true, None) }.map_err(|_| "reservation commit publication failed")?;
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// The caller holds the shared publication transaction and excludes accesses.
    pub(crate) unsafe fn protect_committed_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, access: ReservationAccess) -> Result<(), &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("uncommitted protection range"); }
        let base = owner.address();
        let end = offset + bytes;
        owner.healthy = false;
        for chunk in owner.committed.iter_mut().filter(|c| c.offset < end && offset < c.offset + c.bytes()) {
            if chunk.offset < offset || chunk.offset + chunk.bytes() > end { return Err("protection range not partitioned"); }
            if chunk.access == access { continue; }
            let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
            for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                if let Some(old) = chunk.access.permissions() {
                    unsafe { self.change_owned_inner(chunk.mapping(base, at, old)?, access.permissions(), Some(hhdm), true) }
                        .map_err(|_| "reservation protection publication failed")?;
                } else if let Some(new) = access.permissions() {
                    unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(
                        chunk.mapping(base, at, new)?, true, Some(hhdm)) }.map_err(|_| "reservation remap failed")?;
                }
            }
            chunk.access = access;
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// Caller excludes accesses and pins to this range. Boundary partitions and
    /// retirement slots were prepared outside the shared table transaction.
    pub(crate) unsafe fn decommit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, mut retired: RetiredReservation) -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("decommit coverage changed"); }
        let end = offset.checked_add(bytes).ok_or("decommit overflow")?;
        let count = owner.committed.iter().filter(|c| c.offset >= offset && c.offset < end).count();
        if count == 0 || retired.committed.capacity() < count { return Err("decommit not prepared"); }
        owner.healthy = false;
        for chunk in owner.committed.iter().filter(|c| c.offset >= offset && c.offset < end) {
            if chunk.offset + chunk.bytes() > end { return Err("decommit partition mismatch"); }
            for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                // SAFETY: retained backing and exact owned extent; this completes
                // all-CPU invalidation before any backing may become reusable.
                let Some(old) = chunk.access.permissions() else { break; };
                let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
                unsafe { self.change_owned_inner(chunk.mapping(owner.address(), at, old)?, None, Some(hhdm), true) }
                    .map_err(|_| "decommit publication failed")?;
            }
        }
        let range = VirtRange::new(VirtAddr::new(owner.address() + offset), bytes).map_err(|_| "decommit range")?;
        if !self._tables.as_ref().ok_or("decommit tables absent")?.intentions_vacant(range).map_err(|_| "decommit inspection")? {
            return Err("decommitted range not vacant");
        }
        let mut i = 0;
        while i < owner.committed.len() {
            if owner.committed[i].offset >= offset && owner.committed[i].offset < end {
                retired.committed.push(owner.committed.swap_remove(i));
            } else { i += 1; }
        }
        owner.healthy = true;
        Ok(retired)
    }
    /// # Safety
    /// Caller ended all foreign references and pins. Shared transaction owns
    /// tables and the authentic local mask; consumed owner is the sole retiree.
    pub(crate) unsafe fn retire_reserved_inner(&mut self, mut owner: OwnedReservation)
        -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        owner.healthy = false;
        for chunk in &owner.committed {
            for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                // SAFETY: exact retained owned mapping; change_owned completes
                // broadcast BBM invalidation and root verification before return.
                let Some(old) = chunk.access.permissions() else { break; };
                let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
                unsafe { self.change_owned_inner(chunk.mapping(owner.address(), at, old)?, None, Some(hhdm), true) }.map_err(|_| "reservation retirement publication failed")?;
            }
        }
        let range = VirtRange::new(VirtAddr::new(owner.address()), owner.bytes()).map_err(|_| "reservation retirement range")?;
        if !self._tables.as_ref().ok_or("reservation retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "reservation retirement inspection")? {
            return Err("retired reservation not vacant");
        }
        let _remembered = self.owned_ranges.release(owner.span)?;
        Ok(RetiredReservation { committed: owner.committed })
    }
}
