//! Affine vacant VA and explicitly committed backing. No lazy fault authority.
use super::*;
use crate::frame_owner::Pages;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;

const MAX_COMMITMENTS: usize = 4096;
struct Commitment { offset: u64, pages: ManuallyDrop<Pages<'static>> }
impl Commitment {
    fn bytes(&self) -> u64 { self.pages.range().page_count() * PAGE_SIZE }
    fn mapping(&self, base: u64, offset: u64) -> Result<Mapping, &'static str> {
        let bytes = (self.bytes() - offset).min(CHUNK_PAGES * PAGE_SIZE);
        Mapping::new(
            VirtRange::new(VirtAddr::new(base + self.offset + offset), bytes).map_err(|_| "commit virtual range")?,
            PhysRange::new(PhysAddr::new(self.pages.range().start().get() + offset), bytes).map_err(|_| "commit backing range")?,
            Permissions::ReadWrite, MemoryKind::Normal,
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
    pub fn committed_bytes(&self) -> u64 { self.committed.iter().map(Commitment::bytes).sum() }
    /// A reservation alone grants no access. Require one complete committed
    /// extent; callers must separately retain/pin this owner across foreign use.
    pub fn contains_committed(&self, offset: u64, bytes: u64) -> bool {
        self.healthy && bytes != 0 && offset.checked_add(bytes).is_some_and(|end|
            self.committed.iter().any(|c| offset >= c.offset && end <= c.offset + c.bytes()))
    }
    pub fn can_commit(&self, offset: u64, bytes: u64) -> bool {
        let Some(end) = offset.checked_add(bytes) else { return false; };
        if !self.healthy || bytes == 0 || (offset | bytes) % PAGE_SIZE != 0 || end > self.bytes() {
            return false;
        }
        if self.committed.iter().any(|c| offset < c.offset + c.bytes() && c.offset < end) {
            return false;
        }
        self.committed.len() < MAX_COMMITMENTS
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
    /// # Safety
    /// Authenticated shared mapping transaction; caller prepared metadata and
    /// supplies exclusive, initialized Pages. No new range is exposed yet.
    pub(crate) unsafe fn commit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, pages: Pages<'static>) -> Result<(), &'static str> {
        owner.check(self)?;
        // Retain backing before the first PTE publication. Any subsequent error
        // quarantines both the capability and its physical pages, even on Drop.
        if owner.committed.len() == owner.committed.capacity() { return Err("commit slot not prepared"); }
        owner.healthy = false;
        owner.committed.push(Commitment { offset, pages: ManuallyDrop::new(pages) });
        let chunk = owner.committed.last().ok_or("commit slot absent")?;
        for at in (0..chunk.bytes()).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: prepared disjoint subrange of this authentic reservation;
            // retained initialized Pages and exclusive table publication guard.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(
                chunk.mapping(owner.address(), at)?) }.map_err(|_| "reservation commit publication failed")?;
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// Caller ended all foreign references and pins. Shared transaction owns
    /// tables and the authentic local mask; consumed owner is the sole retiree.
    pub(crate) unsafe fn retire_reserved_inner(&mut self, mut owner: OwnedReservation)
        -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        owner.healthy = false;
        for chunk in &owner.committed {
            for at in (0..chunk.bytes()).step_by((CHUNK_PAGES * PAGE_SIZE) as usize) {
                // SAFETY: exact retained owned mapping; change_owned completes
                // broadcast BBM invalidation and root verification before return.
                unsafe { self.change_owned(chunk.mapping(owner.address(), at)?, None) }.map_err(|_| "reservation retirement publication failed")?;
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
