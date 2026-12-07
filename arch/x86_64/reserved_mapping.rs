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
    fn split_chunk_at(&mut self, index: usize, boundary: u64) -> Result<(), &'static str> {
        let chunk = &mut self.committed[index];
        let pages = chunk.pages.split_off((boundary - chunk.offset) / PAGE_SIZE).map_err(|_| "decommit backing metadata")?;
        let access = chunk.access;
        let huge = chunk.huge;
        self.committed.insert(index + 1, Commitment { access, offset: boundary, pages: ManuallyDrop::new(pages), huge });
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
        let span = if address < WINDOW_START {
            match self.low_owned_ranges.reserve_exact(address, bytes) {
                Ok(span) => span,
                Err(error) => return Ok(Err(error)),
            }
        } else {
            match self.owned_ranges.reserve_exact(address, bytes) {
                Ok(span) => span,
                Err(error) => return Ok(Err(error)),
            }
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
        let pos = owner.committed.partition_point(|c| c.offset < offset);
        owner.committed.insert(pos, Commitment { access: ReservationAccess::ReadWrite, offset, pages: ManuallyDrop::new(pages), huge });
        let chunk = &owner.committed[pos];
        for at in (0..chunk.bytes()).step_by(chunk.chunk_step() as usize) {
            let m = chunk.mapping(owner.address(), at, Permissions::ReadWrite)?;
            // SAFETY: prepared disjoint subrange of this authentic reservation;
            // retained initialized Pages and exclusive table publication guard.
            let res = unsafe {
                if !huge && m.virtual_range().page_count() <= 56 {
                    self.extend_mapping_inner::<{ boot_store::EXTENSION_WRITES }>(m, true, None)
                } else {
                    self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(m, true, None)
                }
            };
            res.map_err(|_| "reservation commit publication failed")?;
        }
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
                    unsafe { self.change_owned_inner(mapping, ChangeMode::DemoteBlock) }
                        .map_err(|_| "huge reservation demotion failed")?;
                }
            }
            chunk.huge = false;
        }
        owner.healthy = true;
        Ok(())
    }
    /// # Safety
    /// The caller holds the shared publication transaction and excludes accesses.
    pub(crate) unsafe fn protect_committed_inner(&mut self, owner: &mut OwnedReservation,
        offset: u64, bytes: u64, access: ReservationAccess, target_mask: ShootdownMask) -> Result<(), &'static str> {
        owner.check(self)?;
        if !owner.contains_committed(offset, bytes) { return Err("uncommitted protection range"); }
        let base = owner.address();
        let end = offset + bytes;
        owner.healthy = false;
        let start_idx = owner.committed.partition_point(|c| c.offset + c.bytes() <= offset);
        let mut protect_err: Option<&'static str> = None;
        let mut changed_lo = u64::MAX;
        let mut changed_hi = 0u64;
        let mut force_global = false;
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
                let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
                let chunk_va = base + chunk.offset;
                if chunk.access.permissions().is_some() {
                    changed_lo = changed_lo.min(chunk_va);
                    changed_hi = changed_hi.max(chunk_va + chunk.bytes());
                    if access.permissions().is_none() {
                        force_global = true;
                    }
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
                            ).map_err(|_| "reservation protection publication failed")
                        });
                        if let Err(err) = res {
                            protect_err = Some(err);
                            break 'protect;
                        }
                    } else if let Some(new) = access.permissions() {
                        let res = chunk.mapping(base, at, new).and_then(|m| {
                            self.extend_mapping_inner::<{ boot_store::OWNED_EXTENSION_WRITES }>(m, true, Some(hhdm))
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
                let mask = if force_global || protect_err.is_some() {
                    u64::MAX
                } else {
                    match target_mask {
                        ShootdownMask::Static(m) => m,
                        ShootdownMask::Dynamic(atom) => {
                            core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
                            atom.load(core::sync::atomic::Ordering::Acquire)
                        }
                    }
                };
                invalidate_range_masked(self.root, changed_lo, (changed_hi - changed_lo) / PAGE_SIZE, mask);
            }
        }
        if let Some(err) = protect_err {
            return Err(err);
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
        let start_idx = owner.committed.partition_point(|c| c.offset < offset);
        let mut end_idx = start_idx;
        while end_idx < owner.committed.len() && owner.committed[end_idx].offset < end {
            end_idx += 1;
        }
        let count = end_idx - start_idx;
        if count == 0 || retired.committed.capacity() < count { return Err("decommit not prepared"); }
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
                let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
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
                                target_mask: ShootdownMask::Static(u64::MAX),
                            },
                        ).map_err(|_| "decommit publication failed")
                    });
                    if let Err(err) = res {
                        unmap_err = Some(err);
                        break 'decommit;
                    }
                }
            }
            if unmapped_lo < unmapped_hi {
                invalidate_range(self.root, unmapped_lo, (unmapped_hi - unmapped_lo) / PAGE_SIZE);
            }
        }
        if let Some(err) = unmap_err {
            return Err(err);
        }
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
    /// Caller ended all foreign references and pins. Shared transaction owns
    /// tables and the authentic local mask; consumed owner is the sole retiree.
    pub(crate) unsafe fn retire_reserved_inner(&mut self, mut owner: OwnedReservation)
        -> Result<RetiredReservation, &'static str> {
        owner.check(self)?;
        owner.healthy = false;
        let mut unmap_err: Option<&'static str> = None;
        let mut unmapped_lo = u64::MAX;
        let mut unmapped_hi = 0u64;
        // SAFETY: exact retained owned mappings; defer TLB invalidation until all
        // chunks are cleared so one shootdown retires the entire OwnedReservation,
        // and always invalidate unconditionally even on partial failure.
        unsafe {
            'retire: for chunk in &owner.committed {
                let Some(old) = chunk.access.permissions() else { continue; };
                let hhdm = chunk.pages.address() as u64 - chunk.pages.range().start().get();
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
                                target_mask: ShootdownMask::Static(u64::MAX),
                            },
                        ).map_err(|_| "reservation retirement publication failed")
                    });
                    if let Err(err) = res {
                        unmap_err = Some(err);
                        break 'retire;
                    }
                }
            }
            if unmapped_lo < unmapped_hi {
                invalidate_range(self.root, unmapped_lo, (unmapped_hi - unmapped_lo) / PAGE_SIZE);
            }
        }
        if let Some(err) = unmap_err {
            return Err(err);
        }
        let range = VirtRange::new(VirtAddr::new(owner.address()), owner.bytes()).map_err(|_| "reservation retirement range")?;
        if !self._tables.as_ref().ok_or("reservation retirement poisoned")?.intentions_vacant(range)
            .map_err(|_| "reservation retirement inspection")? {
            return Err("retired reservation not vacant");
        }
        let _remembered = if owner.span.start() < WINDOW_START {
            self.low_owned_ranges.release(owner.span)?
        } else {
            self.owned_ranges.release(owner.span)?
        };
        Ok(RetiredReservation { committed: owner.committed })
    }
}
