//! Affine vacant VA and explicitly committed backing. No lazy fault authority.
use super::*;
use crate::frame_owner::Pages;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;

#[allow(dead_code)]
pub struct SharedPhysExtent {
    pages: Pages<'static>,
}

#[allow(dead_code)]
impl SharedPhysExtent {
    // This backend does not implement commit_shared_batch.
    pub fn new_data(_pages: Pages<'static>) -> Option<Arc<Self>> {
        None
    }
    pub fn new(pages: Pages<'static>) -> Arc<Self> {
        Arc::new(Self { pages })
    }
    #[inline]
    pub fn bytes(&self) -> u64 {
        self.pages.range().page_count() * PAGE_SIZE
    }
    #[inline]
    pub fn phys_start(&self) -> u64 {
        self.pages.range().start().get()
    }
    #[inline]
    pub fn hhdm(&self) -> u64 {
        self.pages.address() as u64 - self.pages.range().start().get()
    }
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        self.pages.as_bytes()
    }
}

// Partial decommit requires base-page leaves. Keep reservation publications
// below a 2 MiB block; ordinary whole allocations retain block admission.
const RESERVATION_CHUNK_PAGES: u64 = 504;
struct Commitment { offset: u64, pages: ManuallyDrop<Pages<'static>> }
impl Commitment {
    fn bytes(&self) -> u64 { self.pages.range().page_count() * PAGE_SIZE }
    fn mapping(&self, base: u64, offset: u64) -> Result<Mapping, &'static str> {
        let bytes = (self.bytes() - offset).min(RESERVATION_CHUNK_PAGES * PAGE_SIZE);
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
    roots: [u64; 2],
    healthy: bool,
    committed: Vec<Commitment>,
}
impl OwnedReservation {
    pub fn address(&self) -> u64 { self.span.start() }
    pub fn bytes(&self) -> u64 { self.span.end() - self.span.start() }
    pub fn committed_bytes(&self) -> u64 { self.committed.iter().map(Commitment::bytes).sum() }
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
    pub(crate) fn prepare_decommit(&mut self, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        if (offset | bytes) % PAGE_SIZE != 0 || !self.contains_committed(offset, bytes) {
            return Err("decommit range not fully committed");
        }
        self.committed.try_reserve(2).map_err(|_| "decommit metadata allocation")?;
        for boundary in [offset, offset + bytes] {
            if let Some(index) = self.committed.iter().position(|c| c.offset < boundary && boundary < c.offset + c.bytes()) {
                let chunk = &mut self.committed[index];
                let pages = chunk.pages.split_off((boundary - chunk.offset) / PAGE_SIZE).map_err(|_| "decommit backing metadata")?;
                self.committed.push(Commitment { offset: boundary, pages: ManuallyDrop::new(pages) });
            }
        }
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
        if !self.healthy || self.roots != active.roots || active._final_tables.is_none() {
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
        if self._final_tables.is_none() { return Err("reservation mapping owner poisoned"); }
        let span = match self.owned_ranges.reserve_aligned(bytes, alignment) {
            Ok(span) => span,
            Err(error) => return Ok(Err(error)),
        };
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._final_tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation { span, roots: self.roots, healthy: true, committed: Vec::new() }))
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
        for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
            // SAFETY: prepared disjoint subrange of this authentic reservation;
            // retained initialized Pages and exclusive table publication guard.
            unsafe { self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(
                chunk.mapping(owner.address(), at)?, None) }?;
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
            for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
                // SAFETY: retained backing and exact owned extent; this completes
                // all-CPU invalidation before any backing may become reusable.
                unsafe { self.change_owned(chunk.mapping(owner.address(), at)?, None) }
                    .map_err(|_| "decommit publication failed")?;
            }
        }
        let range = VirtRange::new(VirtAddr::new(owner.address() + offset), bytes).map_err(|_| "decommit range")?;
        if !self._final_tables.as_ref().ok_or("decommit tables absent")?.intentions_vacant(range).map_err(|_| "decommit inspection")? {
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
            for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
                // SAFETY: exact retained owned mapping; change_owned completes
                // broadcast BBM invalidation and root verification before return.
                unsafe { self.change_owned(chunk.mapping(owner.address(), at)?, None) }?;
            }
        }
        let range = VirtRange::new(VirtAddr::new(owner.address()), owner.bytes()).map_err(|_| "reservation retirement range")?;
        if !self._final_tables.as_ref().ok_or("reservation retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "reservation retirement inspection")? {
            return Err("retired reservation not vacant");
        }
        let _remembered = self.owned_ranges.release(owner.span)?;
        Ok(RetiredReservation { committed: owner.committed })
    }
}
