//! Affine vacant VA and explicitly committed backing. No lazy fault authority.
use super::*;
use crate::frame_owner::Pages;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::mem::ManuallyDrop;

#[allow(dead_code)]
pub struct SharedPhysExtent {
    pages: Pages<'static>,
    kind: SharedKind,
}

#[allow(dead_code)]
impl SharedPhysExtent {
    pub fn new_data(pages: Pages<'static>) -> Option<Arc<Self>> {
        Some(Arc::new(Self { pages, kind: SharedKind::Data }))
    }
    pub fn new(pages: Pages<'static>) -> Arc<Self> {
        Arc::new(Self { pages, kind: SharedKind::Immutable })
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
        assert!(self.kind == SharedKind::Immutable, "writable aliases cannot lend immutable slices");
        self.pages.as_bytes()
    }
}

// Partial decommit requires base-page leaves. Keep reservation publications
// below a 2 MiB block; ordinary whole allocations retain block admission.
const RESERVATION_CHUNK_PAGES: u64 = 504;
impl ReservationAccess {
    fn permissions(self) -> Option<Permissions> {
        match self {
            Self::NoAccess => None,
            Self::ReadOnly => Some(Permissions::ReadOnly),
            Self::ReadWrite => Some(Permissions::ReadWrite),
            Self::ReadExecute => Some(Permissions::ReadExecute),
        }
    }
}

pub(crate) enum Backing {
    Private(Pages<'static>),
    Shared { extent: Arc<SharedPhysExtent>, start: u64, bytes: u64 },
}
impl Backing {
    pub(crate) fn bytes(&self) -> u64 {
        match self {
            Self::Private(pages) => pages.range().page_count() * PAGE_SIZE,
            Self::Shared { bytes, .. } => *bytes,
        }
    }
    fn phys_start(&self) -> u64 {
        match self {
            Self::Private(pages) => pages.range().start().get(),
            Self::Shared { extent, start, .. } => extent.phys_start() + start,
        }
    }
    fn hhdm(&self) -> u64 {
        match self {
            Self::Private(pages) => pages.address() as u64 - pages.range().start().get(),
            Self::Shared { extent, .. } => extent.hhdm(),
        }
    }
    pub(crate) fn permits(&self, access: ReservationAccess) -> bool {
        match self {
            Self::Private(_) => true,
            Self::Shared { extent, start, bytes } => extent.kind.permits(access)
                && start % PAGE_SIZE == 0 && start.checked_add(*bytes).is_some_and(|end| end <= extent.bytes()),
        }
    }
    fn split_off(&mut self, delta: u64) -> Result<Self, &'static str> {
        match self {
            Self::Private(pages) => pages.split_off(delta / PAGE_SIZE).map(Self::Private)
                .map_err(|_| "reservation backing metadata"),
            Self::Shared { extent, start, bytes } => {
                let tail = Self::Shared { extent: Arc::clone(extent), start: *start + delta, bytes: *bytes - delta };
                *bytes = delta;
                Ok(tail)
            }
        }
    }
}
struct Commitment {
    offset: u64,
    backing: ManuallyDrop<Backing>,
    permissions: Option<Permissions>,
}
impl Commitment {
    fn bytes(&self) -> u64 { self.backing.bytes() }
    fn mapping(&self, base: u64, offset: u64, permissions: Permissions) -> Result<Mapping, &'static str> {
        let bytes = (self.bytes() - offset).min(RESERVATION_CHUNK_PAGES * PAGE_SIZE);
        Mapping::new(
            VirtRange::new(VirtAddr::new(base + self.offset + offset), bytes).map_err(|_| "commit virtual range")?,
            PhysRange::new(PhysAddr::new(self.backing.phys_start() + offset), bytes).map_err(|_| "commit backing range")?,
            permissions, MemoryKind::Normal,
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
    pub(crate) fn prepare_protect(&mut self, offset: u64, bytes: u64, access: ReservationAccess) -> Result<(), &'static str> {
        if (offset | bytes) % PAGE_SIZE != 0 || !self.contains_committed(offset, bytes) {
            return Err("reservation range not fully committed");
        }
        let end = offset + bytes;
        if self.committed.iter().any(|c| c.offset < end && offset < c.offset + c.bytes() && !c.backing.permits(access)) {
            return Err("incompatible shared backing access");
        }
        self.committed.try_reserve(2).map_err(|_| "reservation metadata allocation")?;
        for boundary in [offset, end] {
            if let Some(chunk) = self.committed.iter_mut().find(|c| c.offset < boundary && boundary < c.offset + c.bytes()) {
                let permissions = chunk.permissions;
                let backing = ManuallyDrop::new(chunk.backing.split_off(boundary - chunk.offset)?);
                self.committed.push(Commitment { offset: boundary, backing, permissions });
            }
        }
        Ok(())
    }
    pub(crate) fn prepare_decommit(&mut self, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        self.prepare_protect(offset, bytes, ReservationAccess::NoAccess)?;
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
        for chunk in self.committed { drop(ManuallyDrop::into_inner(chunk.backing)); }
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
        self.finish_reservation(span)
    }
    pub(crate) fn reserve_owned_at_inner(&mut self, address: u64, bytes: u64)
        -> Result<Result<OwnedReservation, &'static str>, &'static str> {
        if self._final_tables.is_none() { return Err("reservation mapping owner poisoned"); }
        let span = if address < WINDOW_START {
            self.low_owned_ranges.reserve_exact(address, bytes)
        } else {
            self.owned_ranges.reserve_exact(address, bytes)
        };
        match span {
            Ok(span) => self.finish_reservation(span),
            Err(error) => Ok(Err(error)),
        }
    }
    fn finish_reservation(&self, span: owned_ranges::Span)
        -> Result<Result<OwnedReservation, &'static str>, &'static str> {
        let bytes = span.end() - span.start();
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._final_tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation { span, roots: self.roots, healthy: true, committed: Vec::new() }))
    }
    /// # Safety
    /// Authenticated table transaction with prepared, retained backing.
    pub(crate) unsafe fn commit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, backing: Backing, access: ReservationAccess) -> Result<(), &'static str> {
        owner.check(self)?;
        if owner.committed.len() == owner.committed.capacity() { return Err("commit slot not prepared"); }
        owner.healthy = false;
        let permissions = access.permissions();
        owner.committed.push(Commitment { offset, backing: ManuallyDrop::new(backing), permissions });
        let chunk = owner.committed.last().ok_or("commit slot absent")?;
        if let Some(p) = permissions {
            for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
                let mapping = chunk.mapping(owner.address(), at, p)?;
                // SAFETY: disjoint vacant subrange with backing retained before publication.
                unsafe {
                    match &*chunk.backing {
                        Backing::Private(_) => {
                            self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(mapping, None)?;
                        }
                        Backing::Shared { .. } => self.change_owned(mapping, Change::Map { hhdm: chunk.backing.hhdm() })?,
                    }
                }
            }
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// The caller holds the table transaction and excludes concurrent accesses.
    /// Both ends were partitioned before entering the transaction.
    pub(crate) unsafe fn protect_reservation_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, access: ReservationAccess) -> Result<(), &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("reservation coverage changed"); }
        let end = offset + bytes;
        let base = owner.address();
        let next = access.permissions();
        owner.healthy = false;
        for chunk in &mut owner.committed {
            if chunk.offset >= end || chunk.offset + chunk.bytes() <= offset { continue; }
            if chunk.offset < offset || chunk.offset + chunk.bytes() > end || !chunk.backing.permits(access) {
                return Err("reservation partition mismatch");
            }
            if chunk.permissions == next { continue; }
            let hhdm = chunk.backing.hhdm();
            for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
                let (p, change) = match chunk.permissions {
                    Some(old) => (old, Change::Reserved { access: next, hhdm }),
                    None => (next.ok_or("absent reservation access")?, Change::Map { hhdm }),
                };
                // SAFETY: current permissions and physical identity come from the retained lease.
                unsafe { self.change_owned(chunk.mapping(base, at, p)?, change) }?;
            }
            chunk.permissions = next;
        }
        owner.healthy = true;
        Ok(())
    }
    /// Detach only verified vacant chunks after revoking their mappings.
    pub(crate) fn decommit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, mut retired: RetiredReservation) -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        let end = offset.checked_add(bytes).ok_or("decommit overflow")?;
        let mut chunks = owner.committed.iter().filter(|c| c.offset >= offset && c.offset < end);
        let count = chunks.clone().count();
        if count == 0 || retired.committed.capacity() < count
            || chunks.any(|c| c.permissions.is_some() || c.offset + c.bytes() > end) {
            return Err("decommit not prepared");
        }
        owner.healthy = false;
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
            let Some(p) = chunk.permissions else { continue; };
            for at in (0..chunk.bytes()).step_by((RESERVATION_CHUNK_PAGES * PAGE_SIZE) as usize) {
                // SAFETY: exact retained owned mapping; change_owned completes
                // broadcast BBM invalidation and root verification before return.
                unsafe { self.change_owned(chunk.mapping(owner.address(), at, p)?,
                    Change::Reserved { access: None, hhdm: chunk.backing.hhdm() }) }?;
            }
        }
        let range = VirtRange::new(VirtAddr::new(owner.address()), owner.bytes()).map_err(|_| "reservation retirement range")?;
        if !self._final_tables.as_ref().ok_or("reservation retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "reservation retirement inspection")? {
            return Err("retired reservation not vacant");
        }
        if owner.address() < WINDOW_START {
            self.low_owned_ranges.release(owner.span)?;
        } else {
            self.owned_ranges.release(owner.span)?;
        }
        Ok(RetiredReservation { committed: owner.committed })
    }
}
