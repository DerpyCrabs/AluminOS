//! Affine vacant VA and explicitly committed backing. No lazy fault authority.
use super::*;
use crate::frame_owner::Pages;
use alloc::sync::Arc;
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

/// A shared extent is either immutable (RO/RX) or data (RO/RW, never
/// executable). Only the former can safely lend Rust slices after publication.
pub struct SharedPhysExtent {
    pages: Pages<'static>,
    data: bool,
}

impl SharedPhysExtent {
    pub fn new(pages: Pages<'static>) -> Arc<Self> {
        Arc::new(Self { pages, data: false })
    }
    pub fn new_data(pages: Pages<'static>) -> Option<Arc<Self>> {
        Some(Arc::new(Self { pages, data: true }))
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
        assert!(!self.data, "writable aliases cannot lend immutable slices");
        self.pages.as_bytes()
    }
}

pub(crate) enum CommitmentBacking {
    Owned(ManuallyDrop<Pages<'static>>),
    Shared {
        extent: Arc<SharedPhysExtent>,
        phys_offset: u64,
        bytes: u64,
    },
}

impl CommitmentBacking {
    #[inline]
    fn bytes(&self) -> u64 {
        match self {
            Self::Owned(p) => p.range().page_count() * PAGE_SIZE,
            Self::Shared { bytes, .. } => *bytes,
        }
    }
    #[inline]
    fn phys_start(&self) -> u64 {
        match self {
            Self::Owned(p) => p.range().start().get(),
            Self::Shared { extent, phys_offset, .. } => extent.phys_start() + *phys_offset,
        }
    }
    #[inline]
    fn hhdm(&self) -> u64 {
        match self {
            Self::Owned(p) => p.address() as u64 - p.range().start().get(),
            Self::Shared { extent, .. } => extent.hhdm(),
        }
    }
    fn permits(&self, access: ReservationAccess) -> bool {
        match self {
            Self::Owned(_) => true,
            Self::Shared { extent, .. } if extent.data => access != ReservationAccess::ReadExecute,
            Self::Shared { .. } => access != ReservationAccess::ReadWrite,
        }
    }
    #[inline]
    fn is_shared(&self) -> bool {
        matches!(self, Self::Shared { .. })
    }
    fn split_off(&mut self, byte_delta: u64) -> Result<Self, &'static str> {
        match self {
            Self::Owned(p) => {
                let tail = p.split_off(byte_delta / PAGE_SIZE).map_err(|_| "decommit backing metadata")?;
                Ok(Self::Owned(ManuallyDrop::new(tail)))
            }
            Self::Shared { extent, phys_offset, bytes } => {
                if byte_delta == 0 || byte_delta >= *bytes || byte_delta % PAGE_SIZE != 0 {
                    return Err("shared backing split geometry");
                }
                let tail_bytes = *bytes - byte_delta;
                let tail_off = *phys_offset + byte_delta;
                *bytes = byte_delta;
                Ok(Self::Shared {
                    extent: Arc::clone(extent),
                    phys_offset: tail_off,
                    bytes: tail_bytes,
                })
            }
        }
    }
    pub(crate) fn release(self) {
        match self {
            Self::Owned(p) => drop(ManuallyDrop::into_inner(p)),
            Self::Shared { extent, .. } => drop(extent),
        }
    }
}

struct Commitment { access: ReservationAccess, offset: u64, backing: CommitmentBacking, huge: bool }
impl Commitment {
    fn bytes(&self) -> u64 { self.backing.bytes() }
    fn chunk_step(&self) -> u64 { if self.huge { HUGEPAGE_BYTES } else { RESERVATION_CHUNK } }
    fn mapping(&self, base: u64, offset: u64, permissions: Permissions) -> Result<Mapping, &'static str> {
        let bytes = (self.bytes() - offset).min(self.chunk_step());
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
    root: u64,
    healthy: bool,
    from_tainted: bool,
    had_4k: bool,
    committed: Vec<Commitment>,
}
impl OwnedReservation {
    pub fn address(&self) -> u64 { self.span.start() }
    pub fn bytes(&self) -> u64 { self.span.end() - self.span.start() }
    fn split_chunk_at(&mut self, index: usize, boundary: u64) -> Result<(), &'static str> {
        let chunk = &mut self.committed[index];
        let backing = chunk.backing.split_off(boundary - chunk.offset)?;
        let access = chunk.access;
        let huge = chunk.huge;
        self.committed.insert(index + 1, Commitment { access, offset: boundary, backing, huge });
        Ok(())
    }
    /// Pins may span adjacent committed extents, never a vacant gap.
    pub fn contains_committed(&self, offset: u64, bytes: u64) -> bool {
        let Some(end) = offset.checked_add(bytes) else { return false; };
        if !self.healthy || bytes == 0 || end > self.bytes() { return false; }
        let mut idx = self.committed.partition_point(|c| c.offset + c.bytes() <= offset);
        let mut cursor = offset;
        while cursor < end {
            let Some(chunk) = self.committed.get(idx) else { return false; };
            if chunk.offset > cursor { return false; }
            cursor = chunk.offset + chunk.bytes();
            idx += 1;
        }
        true
    }
    /// Isolate any single 2 MiB huge commitments whose interior is cut by
    /// `offset` or `offset + bytes` at a non-2 MiB boundary, returning their
    /// offsets so the caller can demote them to 4 KiB PTEs before `prepare_protect`.
    /// Runs outside `MappingGuard` so `Pages::split_off` never nests locks.
    pub(crate) fn isolate_huge_blocks(&mut self, offset: u64, bytes: u64) -> Result<([Option<u64>; 2], usize), &'static str> {
        if (offset | bytes) % PAGE_SIZE != 0 || !self.contains_committed(offset, bytes) {
            return Err("decommit range not fully committed");
        }
        let mut blocks = [None; 2];
        let mut count = 0usize;
        self.committed.try_reserve(4).map_err(|_| "huge split metadata allocation")?;
        for boundary in [offset, offset + bytes] {
            let idx = self.committed.partition_point(|c| c.offset + c.bytes() <= boundary);
            if let Some(chunk) = self.committed.get(idx) {
                if chunk.offset < boundary
                    && boundary < chunk.offset + chunk.bytes()
                    && chunk.huge
                    && (boundary - chunk.offset) % HUGEPAGE_BYTES != 0
                {
                    let h_start = chunk.offset + ((boundary - chunk.offset) / HUGEPAGE_BYTES) * HUGEPAGE_BYTES;
                    let h_end = h_start + HUGEPAGE_BYTES;
                    let mut cur_idx = idx;
                    if chunk.offset < h_start {
                        self.split_chunk_at(cur_idx, h_start)?;
                        cur_idx += 1;
                    }
                    if h_end < self.committed[cur_idx].offset + self.committed[cur_idx].bytes() {
                        self.split_chunk_at(cur_idx, h_end)?;
                    }
                    if !blocks[..count].contains(&Some(h_start)) {
                        blocks[count] = Some(h_start);
                        count += 1;
                    }
                }
            }
        }
        Ok((blocks, count))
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
            let idx = self.committed.partition_point(|c| c.offset + c.bytes() <= boundary);
            if let Some(chunk) = self.committed.get(idx) {
                if chunk.offset < boundary && boundary < chunk.offset + chunk.bytes() {
                    if chunk.huge && (boundary - chunk.offset) % HUGEPAGE_BYTES != 0 {
                        return Err("cannot split huge reservation commitment");
                    }
                    self.split_chunk_at(idx, boundary)?;
                }
            }
        }
        Ok(())
    }
    pub(crate) fn prepare_decommit(&mut self, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        self.prepare_protect(offset, bytes)?;
        let mut retired = RetiredReservation { committed: Vec::new() };
        let start_idx = self.committed.partition_point(|c| c.offset < offset);
        let end = offset + bytes;
        let mut count = 0usize;
        while start_idx + count < self.committed.len() && self.committed[start_idx + count].offset < end {
            count += 1;
        }
        retired.committed.try_reserve(count).map_err(|_| "decommit retirement metadata")?;
        Ok(retired)
    }
    pub fn can_commit(&self, offset: u64, bytes: u64) -> bool {
        let Some(end) = offset.checked_add(bytes) else { return false; };
        if !self.healthy || bytes == 0 || (offset | bytes) % PAGE_SIZE != 0 || end > self.bytes() {
            return false;
        }
        let idx = self.committed.partition_point(|c| c.offset + c.bytes() <= offset);
        if let Some(chunk) = self.committed.get(idx) {
            if chunk.offset < end {
                return false;
            }
        }
        true
    }
    pub(crate) fn prepare_commit(&mut self, offset: u64, bytes: u64) -> Result<(), &'static str> {
        if !self.can_commit(offset, bytes) { return Err("commit range or capacity"); }
        // Run before entering the shared mapping transaction. Publishing the
        // prepared owned chunk below cannot allocate or reenter the allocator.
        self.committed.try_reserve(1).map_err(|_| "commit metadata allocation")
    }
    pub(crate) fn prepare_commit_batch(&mut self, ranges: &[(u64, u64)]) -> Result<(), &'static str> {
        if ranges.is_empty() {
            return Ok(());
        }
        let mut prev_end = 0u64;
        for (i, &(offset, bytes)) in ranges.iter().enumerate() {
            if !self.can_commit(offset, bytes) {
                return Err("commit range or capacity");
            }
            if i > 0 && offset < prev_end {
                return Err("commit batch order or overlap");
            }
            prev_end = offset.checked_add(bytes).ok_or("commit range overflow")?;
        }
        self.committed
            .try_reserve(ranges.len())
            .map_err(|_| "commit metadata allocation")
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
        for chunk in self.committed { chunk.backing.release(); }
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
        let (span, from_tainted) = if alignment >= HUGEPAGE_BYTES
            && bytes >= HUGEPAGE_BYTES
            && bytes % HUGEPAGE_BYTES == 0
        {
            match self
                .huge_owned_ranges
                .reserve_large(&mut self.sparse_ranges, bytes, alignment)
                .or_else(|_| self.owned_ranges.reserve_aligned(bytes, alignment))
            {
                Ok(span) => (span, false),
                Err(error) => return Ok(Err(error)),
            }
        } else if let Ok(span) = self.tainted_4k_ranges.reserve_aligned(bytes, alignment) {
            (span, true)
        } else {
            match self
                .owned_ranges
                .reserve_aligned(bytes, alignment)
                .or_else(|_| self.huge_owned_ranges.reserve_aligned(bytes, alignment))
            {
                Ok(span) => (span, false),
                Err(error) => return Ok(Err(error)),
            }
        };
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation {
            span,
            root: self.root,
            healthy: true,
            from_tainted,
            had_4k: false,
            committed: Vec::new(),
        }))
    }
    pub(crate) fn reserve_owned_at_inner(&mut self, address: u64, bytes: u64)
        -> Result<Result<OwnedReservation, &'static str>, &'static str> {
        if bytes == 0 || bytes % PAGE_SIZE != 0 || address % PAGE_SIZE != 0 || bytes / PAGE_SIZE > MAX_PAGES {
            return Ok(Err("reservation geometry"));
        }
        if self._tables.is_none() { return Err("reservation mapping owner poisoned"); }
        let (span, from_tainted) = if address < WINDOW_START {
            match self.low_owned_ranges.reserve_exact(address, bytes) {
                Ok(span) => (span, false),
                Err(error) => return Ok(Err(error)),
            }
        } else if address >= HUGE_WINDOW_START {
            if let Ok(span) = self.tainted_4k_ranges.reserve_exact(address, bytes)
                .or_else(|_| self.sparse_ranges.reserve_exact(address, bytes))
            {
                (span, true)
            } else {
                match self.huge_owned_ranges.reserve_exact(address, bytes) {
                    Ok(span) => (span, false),
                    Err(error) => return Ok(Err(error)),
                }
            }
        } else {
            match self.owned_ranges.reserve_exact(address, bytes) {
                Ok(span) => (span, false),
                Err(error) => return Ok(Err(error)),
            }
        };
        let range = VirtRange::new(VirtAddr::new(span.start()), bytes).map_err(|_| "reservation range")?;
        if !self._tables.as_ref().ok_or("reservation tables absent")?.intentions_vacant(range)
            .map_err(|_| "reservation inspection")? {
            return Err("reservation unexpectedly mapped");
        }
        Ok(Ok(OwnedReservation {
            span,
            root: self.root,
            healthy: true,
            from_tainted,
            had_4k: false,
            committed: Vec::new(),
        }))
    }
    /// # Safety
    /// Authenticated shared mapping transaction; caller prepared metadata and
    /// supplies exclusive, initialized Pages or access-checked SharedPhysExtents.
    /// No new range is exposed yet.
    pub(crate) unsafe fn commit_owned_batch_inner(
        &mut self,
        owner: &mut OwnedReservation,
        items: &mut [Option<(u64, CommitmentBacking, ReservationAccess, bool)>],
    ) -> Result<(), &'static str> {
        if items.is_empty() {
            return Ok(());
        }
        owner.check(self)?;
        if owner.committed.capacity().saturating_sub(owner.committed.len()) < items.len() {
            return Err("commit slot not prepared");
        }
        for item_opt in items.iter() {
            let Some(&(offset, ref backing, access, huge)) = item_opt.as_ref() else {
                return Err("missing batch commit item");
            };
            if access.permissions().is_none() {
                return Err("commit access requires present permissions");
            }
            if !backing.permits(access) {
                return Err("incompatible shared backing access");
            }
            let bytes = backing.bytes();
            if huge {
                if (owner.address() + offset) % HUGEPAGE_BYTES != 0
                    || backing.phys_start() % HUGEPAGE_BYTES != 0
                    || bytes == 0
                    || bytes % HUGEPAGE_BYTES != 0
                {
                    return Err("huge reservation alignment");
                }
            }
        }
        // Retain backing before the first PTE publication. Any subsequent error
        // quarantines both the capability and its physical pages, even on Drop.
        let before = self.begin_checked_controls().map_err(|_| "reservation control check failed")?;
        owner.healthy = false;
        for item_opt in items.iter_mut() {
            let (offset, backing, access, huge) = item_opt.take().ok_or("missing batch commit item")?;
            let perms = access.permissions().ok_or("commit access requires present permissions")?;
            let remap_hhdm = backing.is_shared().then(|| backing.hhdm());
            if !huge {
                owner.had_4k = true;
            }
            let pos = owner.committed.partition_point(|c| c.offset < offset);
            owner.committed.insert(pos, Commitment { access, offset, backing, huge });
            let chunk = &owner.committed[pos];
            for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                let m = chunk.mapping(owner.address(), at, perms)?;
                // SAFETY: prepared disjoint subrange of this authentic reservation;
                // retained initialized backing and exclusive table publication guard.
                // A 2 MiB huge commit over a vacant PD slot writes at most 4 entries
                // (PML4/PDPT/PD/PDE), avoiding a 22 KiB 540-entry stack plan; if the
                // PD slot already holds a 4 KiB PT, fall back to OWNED_EXTENSION_WRITES.
                let huge_vacant_pd = huge
                    && self
                        ._tables
                        .as_ref()
                        .is_some_and(|t| t.pd_slot_invalid(m.virtual_range().start()).unwrap_or(false));
                let res = unsafe {
                    if huge_vacant_pd {
                        self.extend_mapping_inner::<4>(m, true, remap_hhdm, false)
                    } else if !huge && m.virtual_range().page_count() <= 56 {
                        self.extend_mapping_inner::<{ boot_store::EXTENSION_WRITES }>(m, true, remap_hhdm, false)
                    } else if !huge && m.virtual_range().page_count() <= 128 {
                        self.extend_mapping_inner::<136>(m, true, remap_hhdm, false)
                    } else {
                        self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(m, true, remap_hhdm, false)
                    }
                };
                res.map_err(|_| "reservation commit publication failed")?;
            }
        }
        self.finish_checked_controls(&before).map_err(|_| "reservation post-commit control check failed")?;
        owner.healthy = true;
        Ok(())
    }
    /// Atomically demote isolated single-2MiB huge commitments to 512 x 4 KiB
    /// PTEs inside the shared table transaction so subsequent 4 KiB splits can
    /// proceed without unmapping live pages.
    pub(crate) fn demote_huge_blocks_inner(&mut self, owner: &mut OwnedReservation,
        blocks: &[Option<u64>; 2], count: usize) -> Result<(), &'static str> {
        owner.check(self)?;
        let base = owner.address();
        owner.healthy = false;
        for &blk_opt in &blocks[..count] {
            let Some(blk_off) = blk_opt else { continue; };
            let idx = owner.committed.partition_point(|c| c.offset < blk_off);
            let Some(chunk) = owner.committed.get_mut(idx) else { return Err("huge demote slot absent"); };
            if chunk.offset != blk_off || !chunk.huge || chunk.bytes() != HUGEPAGE_BYTES {
                return Err("huge demote geometry mismatch");
            }
            if let Some(old) = chunk.access.permissions() {
                let mapping = chunk.mapping(base, 0, old)?;
                let is_block = self._tables.as_ref().ok_or("x86 mapping owner poisoned")?
                    .is_block_leaf(mapping.virtual_range().start())
                    .map_err(|_| "huge reservation inspection failed")?;
                if is_block {
                    // SAFETY: exclusive table transaction; replaces 2 MiB leaf PDE with
                    // pre-populated 4 KiB PT of identical translations + global shootdown.
                    unsafe { self.change_owned_inner(mapping, ChangeMode::DemoteBlock, true) }
                        .map_err(|_| "huge reservation demotion failed")?;
                }
            }
            chunk.huge = false;
            owner.had_4k = true;
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// The caller holds the shared publication transaction and excludes accesses.
    pub(crate) unsafe fn protect_committed_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, access: ReservationAccess, target_mask: ShootdownMask<'_>) -> Result<(), &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("uncommitted protection range"); }
        let base = owner.address();
        let end = offset + bytes;
        let before = self.begin_checked_controls().map_err(|_| "protection control check failed")?;
        owner.healthy = false;
        let start_idx = owner.committed.partition_point(|c| c.offset + c.bytes() <= offset);
        let mut protect_err: Option<&'static str> = None;
        let mut changed_lo = u64::MAX;
        let mut changed_hi = 0u64;
        // SAFETY: exclusive shared publication transaction; batch all chunk PTE
        // permission updates and issue one single scoped/global TLB shootdown
        // unconditionally at the end (even on partial error).
        unsafe {
            'protect: for chunk in &mut owner.committed[start_idx..] {
                if chunk.offset >= end { break; }
                if chunk.offset < offset || chunk.offset + chunk.bytes() > end {
                    protect_err = Some("protection range not partitioned");
                    break;
                }
                if chunk.access == access { continue; }
                if !chunk.backing.permits(access) {
                    protect_err = Some("incompatible shared backing access");
                    break;
                }
                let hhdm = chunk.backing.hhdm();
                let chunk_va = base + chunk.offset;
                if chunk.access.permissions().is_some() {
                    changed_lo = changed_lo.min(chunk_va);
                    changed_hi = changed_hi.max(chunk_va + chunk.bytes());
                }
                for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                    if let Some(old) = chunk.access.permissions() {
                        let res = chunk.mapping(base, at, old).and_then(|m| {
                            self.change_owned_inner(
                                m,
                                ChangeMode::Update {
                                    access: access.permissions(),
                                    hhdm: Some(hhdm),
                                    flush_tlb: false,
                                    target_mask,
                                },
                                false,
                            ).map_err(|_| "reservation protection publication failed")
                        });
                        if let Err(err) = res {
                            protect_err = Some(err);
                            break 'protect;
                        }
                    } else if let Some(new) = access.permissions() {
                        let res = chunk.mapping(base, at, new).and_then(|m| {
                            self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(m, true, Some(hhdm), false)
                                .map_err(|_| "reservation remap failed")
                        });
                        if let Err(err) = res {
                            protect_err = Some(err);
                            break 'protect;
                        }
                    }
                }
                chunk.access = access;
            }
            if changed_lo < changed_hi {
                let mask = if protect_err.is_some() {
                    u64::MAX
                } else {
                    target_mask.resolve()
                };
                invalidate_range_masked(self.root, changed_lo, (changed_hi - changed_lo) / PAGE_SIZE, mask);
            }
        }
        if let Some(err) = protect_err {
            return Err(err);
        }
        self.finish_checked_controls(&before).map_err(|_| "protection post-check failed")?;
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// Caller excludes accesses and pins to this range. Boundary partitions and
    /// retirement slots were prepared outside the shared table transaction.
    pub(crate) unsafe fn decommit_owned_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, mut retired: RetiredReservation, target_mask: ShootdownMask<'_>) -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("decommit coverage changed"); }
        let end = offset.checked_add(bytes).ok_or("decommit overflow")?;
        let start_idx = owner.committed.partition_point(|c| c.offset < offset);
        let mut end_idx = start_idx;
        while end_idx < owner.committed.len() && owner.committed[end_idx].offset < end {
            end_idx += 1;
        }
        let count = end_idx - start_idx;
        if count == 0 || retired.committed.capacity() < count { return Err("decommit not prepared"); }
        let before = self.begin_checked_controls().map_err(|_| "decommit control check failed")?;
        owner.healthy = false;
        let mut unmap_err: Option<&'static str> = None;
        let mut unmapped_lo = u64::MAX;
        let mut unmapped_hi = 0u64;
        // SAFETY: retained backing and exact owned extent; defer TLB invalidation
        // until all chunks in [offset, end) are cleared so one shootdown covers the
        // entire decommit, and always invalidate unconditionally even on partial failure.
        unsafe {
            'decommit: for chunk in &owner.committed[start_idx..end_idx] {
                if chunk.offset + chunk.bytes() > end {
                    unmap_err = Some("decommit partition mismatch");
                    break;
                }
                let Some(old) = chunk.access.permissions() else { continue; };
                let hhdm = chunk.backing.hhdm();
                let chunk_va = owner.address() + chunk.offset;
                unmapped_lo = unmapped_lo.min(chunk_va);
                unmapped_hi = unmapped_hi.max(chunk_va + chunk.bytes());
                for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                    let res = chunk.mapping(owner.address(), at, old).and_then(|m| {
                        self.change_owned_inner(
                            m,
                            ChangeMode::Update {
                                access: None,
                                hhdm: Some(hhdm),
                                flush_tlb: false,
                                target_mask,
                            },
                            false,
                        ).map_err(|_| "decommit publication failed")
                    });
                    if let Err(err) = res {
                        unmap_err = Some(err);
                        break 'decommit;
                    }
                }
            }
            if unmapped_lo < unmapped_hi {
                let mask = if unmap_err.is_some() { u64::MAX } else { target_mask.resolve() };
                invalidate_range_masked(self.root, unmapped_lo, (unmapped_hi - unmapped_lo) / PAGE_SIZE, mask);
            }
        }
        if let Some(err) = unmap_err {
            return Err(err);
        }
        self.finish_checked_controls(&before).map_err(|_| "decommit post-check failed")?;
        let range = VirtRange::new(VirtAddr::new(owner.address() + offset), bytes).map_err(|_| "decommit range")?;
        if !self._tables.as_ref().ok_or("decommit tables absent")?.intentions_vacant(range).map_err(|_| "decommit inspection")? {
            return Err("decommitted range not vacant");
        }
        for chunk in owner.committed.drain(start_idx..end_idx) {
            retired.committed.push(chunk);
        }
        owner.healthy = true;
        Ok(retired)
    }
    /// # Safety
    /// Caller ended all foreign references and pins across all reservations in the batch.
    /// Shared transaction owns tables and the authentic local mask; `retired` has capacity
    /// for every owner so zero heap allocation occurs inside the mapping lock.
    pub(crate) unsafe fn retire_reserved_batch_inner(
        &mut self,
        owners: &mut Vec<OwnedReservation>,
        retired: &mut Vec<RetiredReservation>,
        target_mask: ShootdownMask<'_>,
        defer_tlb: bool,
    ) -> Result<(), &'static str> {
        if owners.is_empty() && (defer_tlb || self.deferred_retire.is_empty()) {
            return Ok(());
        }
        let needed_retired = owners.len().saturating_add(self.deferred_retire.len());
        if retired.capacity() - retired.len() < needed_retired {
            return Err("batch retirement capacity not prepared");
        }
        for owner in owners.iter() {
            owner.check(self)?;
        }
        let batch_len = owners.len();
        let before = self.begin_checked_controls().map_err(|_| "retire control check failed")?;
        let mut unmap_err: Option<&'static str> = None;
        let mut unmapped_lo = u64::MAX;
        let mut unmapped_hi = 0u64;
        let mut batch_pages = 0u64;
        let mut did_defer = false;
        let mut drain_deferred = false;
        // SAFETY: exact retained owned mappings; defer TLB invalidation until all
        // chunks across all reservations in the batch are cleared so one shootdown
        // retires the entire exiting process or deferred quarantine batch, and
        // always invalidate before releasing any span or physical frame.
        unsafe {
            'retire: for owner in owners.iter_mut() {
                owner.healthy = false;
                for chunk in &owner.committed {
                    let Some(old) = chunk.access.permissions() else { continue; };
                    let hhdm = chunk.backing.hhdm();
                    let chunk_va = owner.address() + chunk.offset;
                    unmapped_lo = unmapped_lo.min(chunk_va);
                    unmapped_hi = unmapped_hi.max(chunk_va + chunk.bytes());
                    if !chunk.backing.is_shared() {
                        batch_pages = batch_pages.saturating_add(chunk.bytes() / PAGE_SIZE);
                    }
                    for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
                        let res = chunk.mapping(owner.address(), at, old).and_then(|m| {
                            self.change_owned_inner(
                                m,
                                ChangeMode::Update {
                                    access: None,
                                    hhdm: Some(hhdm),
                                    flush_tlb: false,
                                    target_mask,
                                },
                                false,
                            ).map_err(|_| "reservation retirement publication failed")
                        });
                        if let Err(err) = res {
                            unmap_err = Some(err);
                            break 'retire;
                        }
                    }
                }
            }
            let has_unmapped = unmapped_lo < unmapped_hi;
            let has_deferred = !self.deferred_retire.is_empty();
            let can_defer = defer_tlb
                && unmap_err.is_none()
                && has_unmapped
                && self.deferred_retire.len().saturating_add(batch_len) < 256
                && self.deferred_retire_pages.saturating_add(batch_pages) < 32_768
                && self.deferred_retire.capacity() >= self.deferred_retire.len().saturating_add(batch_len);
            if can_defer {
                did_defer = true;
            } else if has_unmapped || (!defer_tlb && has_deferred) {
                let flush_deferred = has_deferred && (has_unmapped || !defer_tlb);
                let mask = if unmap_err.is_some() || flush_deferred {
                    u64::MAX
                } else {
                    target_mask.resolve()
                };
                let page_count = if batch_len == 1 && !flush_deferred {
                    (unmapped_hi - unmapped_lo) / PAGE_SIZE
                } else {
                    // Multiple disjoint reservations or quarantine drain: force full CR3 flush.
                    64
                };
                let flush_va = if has_unmapped { unmapped_lo } else { 0 };
                invalidate_range_masked(self.root, flush_va, page_count, mask);
                drain_deferred = flush_deferred;
            }
        }
        if let Some(err) = unmap_err {
            return Err(err);
        }
        self.finish_checked_controls(&before).map_err(|_| "retire post-check failed")?;
        let tables = self._tables.as_ref().ok_or("reservation retirement poisoned")?;
        for owner in owners.iter() {
            let range = VirtRange::new(VirtAddr::new(owner.address()), owner.bytes())
                .map_err(|_| "reservation retirement range")?;
            if !tables.intentions_vacant(range).map_err(|_| "reservation retirement inspection")? {
                return Err("retired reservation not vacant");
            }
        }
        if did_defer {
            self.deferred_retire.append(owners);
            self.deferred_retire_pages = self.deferred_retire_pages.saturating_add(batch_pages);
            return Ok(());
        }
        if drain_deferred {
            let mut drained = core::mem::take(&mut self.deferred_retire);
            self.deferred_retire_pages = 0;
            for owner in drained.drain(..) {
                self.release_retired_span(owner.span, owner.from_tainted, owner.had_4k)?;
                retired.push(RetiredReservation { committed: owner.committed });
            }
            self.deferred_retire = drained;
        }
        for owner in owners.drain(..) {
            self.release_retired_span(owner.span, owner.from_tainted, owner.had_4k)?;
            retired.push(RetiredReservation { committed: owner.committed });
        }
        Ok(())
    }

    /// Release a verified-vacant reservation span back to its arena. For spans
    /// from `huge_owned_ranges` that received any 4 KiB PT (via small commit or
    /// huge-page demotion), coalesce contiguous pristine and tainted 2 MiB PD
    /// runs so `huge_owned_ranges` stays 100% pristine for 2 MiB huge-page
    /// commits while minimizing arena release operations.
    fn release_retired_span(
        &mut self,
        span: owned_ranges::Span,
        from_tainted: bool,
        had_4k: bool,
    ) -> Result<(), &'static str> {
        if span.start() < WINDOW_START {
            let _ = self.low_owned_ranges.release(span)?;
            return Ok(());
        }
        // Splitting a sparse reservation at every populated PT strands the
        // untouched space between them. Preserve the whole vacant interval.
        // Commit checks each PD slot before selecting the huge leaf journal.
        if span.start() >= HUGE_WINDOW_START && span.end() - span.start() >= owned_ranges::SPARSE_BYTES {
            let _ = self.sparse_ranges.release(span)?;
            return Ok(());
        }
        if from_tainted {
            let _ = self.tainted_4k_ranges.release(span)?;
            return Ok(());
        }
        if span.start() < HUGE_WINDOW_START {
            let _ = self.owned_ranges.release(span)?;
            return Ok(());
        }
        if !had_4k {
            let _ = self.huge_owned_ranges.release(span)?;
            return Ok(());
        }
        let mut cur = span.start();
        let end = span.end();
        let mut run_start = cur;
        let mut run_pristine: Option<bool> = None;
        while cur < end {
            let next_boundary = ((cur / HUGEPAGE_BYTES) + 1) * HUGEPAGE_BYTES;
            let seg_end = end.min(next_boundary);
            let aligned_2m = (cur % HUGEPAGE_BYTES == 0) && (seg_end - cur == HUGEPAGE_BYTES);
            let pristine = aligned_2m
                && self
                    ._tables
                    .as_ref()
                    .is_some_and(|t| t.pd_slot_invalid(VirtAddr::new(cur)).unwrap_or(false));
            match run_pristine {
                Some(prev) if prev == pristine => {}
                Some(prev) => {
                    let run = owned_ranges::Span::new(run_start, cur);
                    if prev {
                        let _ = self.huge_owned_ranges.release(run)?;
                    } else {
                        let _ = self.tainted_4k_ranges.release(run)?;
                    }
                    run_start = cur;
                    run_pristine = Some(pristine);
                }
                None => {
                    run_start = cur;
                    run_pristine = Some(pristine);
                }
            }
            cur = seg_end;
        }
        if let Some(prev) = run_pristine {
            let run = owned_ranges::Span::new(run_start, end);
            if prev {
                let _ = self.huge_owned_ranges.release(run)?;
            } else {
                let _ = self.tainted_4k_ranges.release(run)?;
            }
        }
        Ok(())
    }
}
