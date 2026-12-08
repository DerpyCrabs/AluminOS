//! Shared mapping facade with authenticated CPU-local vector boundaries (ADR0116).
use super::{Active, owned::{Access, CommitmentBacking, Layout, ReservationAccess, OwnedMapping, OwnedReservation, RetiredReservation, SharedPhysExtent}};
use alloc::sync::Arc;
use core::mem::ManuallyDrop;
use crate::{arch::runtime::{Runtime, Error, MappingContext}, frame_owner::{Frames, Pages}};
use aluminos_memory::{Mapping, tables::InspectionReport};
#[path="../../kernel/src/shared_mappings.rs"]
mod owner;
pub(crate) struct HostMappings {
    active: owner::SharedMappings<&'static mut Active>,
    context: MappingContext,
    frames: &'static Frames,
}
// SAFETY: the common owner serializes every table/journal access. MappingContext
// contains immutable numbers only and authenticates a distinct current-CPU
// boundary for every call; no primary Runtime or CPU-local token is lent to APs.
unsafe impl Sync for HostMappings {}
impl HostMappings {
    pub(crate) fn reserve(&self, bytes: u64, alignment: u64) -> Result<OwnedReservation, Error> {
        let first = self.transaction(|active| active.reserve_owned_inner(bytes, alignment)
            .map_err(|error| Error::OwnedMemory(error.into())))?;
        if let Ok(res) = first {
            return Ok(res);
        }
        if let Ok(flushed) = self.flush_deferred_retires() {
            for r in flushed {
                r.release();
            }
        }
        self.transaction(|active| active.reserve_owned_inner(bytes, alignment)
            .map_err(|error| Error::OwnedMemory(error.into())))?
            .map_err(|error| Error::OwnedMemory(error.into()))
    }
    pub(crate) fn reserve_at(&self, address: u64, bytes: u64) -> Result<OwnedReservation, Error> {
        let first = self.transaction(|active| active.reserve_owned_at_inner(address, bytes)
            .map_err(|error| Error::OwnedMemory(error.into())))?;
        if let Ok(res) = first {
            return Ok(res);
        }
        if let Ok(flushed) = self.flush_deferred_retires() {
            for r in flushed {
                r.release();
            }
        }
        self.transaction(|active| active.reserve_owned_at_inner(address, bytes)
            .map_err(|error| Error::OwnedMemory(error.into())))?
            .map_err(|error| Error::OwnedMemory(error.into()))
    }
    pub(crate) fn commit(&self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), Error> {
        let len = pages.range().page_count() * 4096;
        self.commit_backing_with_mode(
            owner,
            offset,
            len,
            CommitmentBacking::Owned(ManuallyDrop::new(pages)),
            ReservationAccess::ReadWrite,
            false,
        )
    }
    pub(crate) fn commit_huge(&self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), Error> {
        let len = pages.range().page_count() * 4096;
        self.commit_backing_with_mode(
            owner,
            offset,
            len,
            CommitmentBacking::Owned(ManuallyDrop::new(pages)),
            ReservationAccess::ReadWrite,
            true,
        )
    }
    pub(crate) fn commit_shared(
        &self,
        owner: &mut OwnedReservation,
        offset: u64,
        extent: Arc<SharedPhysExtent>,
        phys_offset: u64,
        bytes: u64,
        access: ReservationAccess,
        huge: bool,
    ) -> Result<(), Error> {
        if bytes == 0 || (phys_offset | bytes) % 4096 != 0 || phys_offset.checked_add(bytes).is_none_or(|e| e > extent.bytes()) {
            return Err(Error::OwnedMemory("shared extent geometry".into()));
        }
        self.commit_backing_with_mode(
            owner,
            offset,
            bytes,
            CommitmentBacking::Shared { extent, phys_offset, bytes },
            access,
            huge,
        )
    }
    pub(crate) fn commit_shared_batch(
        &self,
        owner: &mut OwnedReservation,
        specs: alloc::vec::Vec<(u64, Arc<SharedPhysExtent>, u64, u64, ReservationAccess, bool)>,
    ) -> Result<(), Error> {
        if specs.is_empty() {
            return Ok(());
        }
        let mut ranges: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::with_capacity(specs.len());
        let mut items: alloc::vec::Vec<Option<(u64, CommitmentBacking, ReservationAccess, bool)>> =
            alloc::vec::Vec::with_capacity(specs.len());
        let mut needed = 0usize;
        for (offset, extent, phys_offset, bytes, access, huge) in specs {
            if bytes == 0
                || (phys_offset | bytes) % 4096 != 0
                || phys_offset.checked_add(bytes).is_none_or(|e| e > extent.bytes())
            {
                return Err(Error::OwnedMemory("shared extent geometry".into()));
            }
            ranges.push((offset, bytes));
            needed = needed.saturating_add(crate::boot_store::worst_case_tables_for_mapping(bytes / 4096, huge));
            items.push(Some((
                offset,
                CommitmentBacking::Shared { extent, phys_offset, bytes },
                access,
                huge,
            )));
        }
        owner
            .prepare_commit_batch(&ranges)
            .map_err(|error| Error::OwnedMemory(error.into()))?;
        self.commit_prepared_batch(owner, &mut items, needed)
    }
    pub(crate) fn commit_owned_batch(
        &self,
        owner: &mut OwnedReservation,
        specs: alloc::vec::Vec<(u64, Pages<'static>, bool)>,
    ) -> Result<(), Error> {
        if specs.is_empty() {
            return Ok(());
        }
        let mut ranges: alloc::vec::Vec<(u64, u64)> = alloc::vec::Vec::with_capacity(specs.len());
        let mut items: alloc::vec::Vec<Option<(u64, CommitmentBacking, ReservationAccess, bool)>> =
            alloc::vec::Vec::with_capacity(specs.len());
        let mut needed = 0usize;
        for (offset, pages, huge) in specs {
            let bytes = pages.range().page_count() * 4096;
            if bytes == 0 || bytes % 4096 != 0 {
                for item in items.into_iter().flatten() {
                    item.1.release();
                }
                return Err(Error::OwnedMemory("owned extent geometry".into()));
            }
            ranges.push((offset, bytes));
            needed = needed.saturating_add(crate::boot_store::worst_case_tables_for_mapping(bytes / 4096, huge));
            items.push(Some((
                offset,
                CommitmentBacking::Owned(ManuallyDrop::new(pages)),
                ReservationAccess::ReadWrite,
                huge,
            )));
        }
        if let Err(error) = owner.prepare_commit_batch(&ranges) {
            for item in items.into_iter().flatten() {
                item.1.release();
            }
            return Err(Error::OwnedMemory(error.into()));
        }
        let res = self.commit_prepared_batch(owner, &mut items, needed);
        if res.is_err() {
            for item in items.into_iter().flatten() {
                item.1.release();
            }
        }
        res
    }
    fn commit_backing_with_mode(
        &self,
        owner: &mut OwnedReservation,
        offset: u64,
        bytes: u64,
        backing: CommitmentBacking,
        access: ReservationAccess,
        huge: bool,
    ) -> Result<(), Error> {
        // Metadata allocation precedes the table lock: allocation may map pages.
        owner.prepare_commit(offset, bytes)
            .map_err(|error| Error::OwnedMemory(error.into()))?;
        let needed = crate::boot_store::worst_case_tables_for_mapping(bytes / 4096, huge);
        let mut items = [Some((offset, backing, access, huge))];
        self.commit_prepared_batch(owner, &mut items, needed)
    }
    fn commit_prepared_batch(
        &self,
        owner: &mut OwnedReservation,
        items: &mut [Option<(u64, CommitmentBacking, ReservationAccess, bool)>],
        needed: usize,
    ) -> Result<(), Error> {
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let result = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err((Error::OwnedMemory("table capacity retry".into()), false));
                }
                // SAFETY: authenticated local boundary and exclusive table owner;
                // the reservation retains initialized backing before publication.
                let res = unsafe { active.commit_owned_batch_inner(owner, items) }
                    .map_err(|error| (Error::OwnedMemory(error.into()), true));
                self.active.set_table_pages(active.report().table_pages);
                res
            })?;
            match result {
                Ok(()) => return Ok(()),
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((_, false))) => continue,
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err(Error::OwnedMemory("table capacity retries exhausted".into()))
    }
    fn demote_huge_boundaries(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<(), Error> {
        let (blocks, count) = owner.isolate_huge_blocks(offset, bytes)
            .map_err(|error| Error::OwnedMemory(error.into()))?;
        if count == 0 {
            return Ok(());
        }
        for _ in 0..8 {
            self.ensure_table_capacity(count)?;
            let result = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if active.table_headroom() < count {
                    return Err((Error::OwnedMemory("table capacity retry".into()), false));
                }
                let res = active.demote_huge_blocks_inner(owner, &blocks, count)
                    .map_err(|error| (Error::OwnedMemory(error.into()), true));
                self.active.set_table_pages(active.report().table_pages);
                res
            })?;
            match result {
                Ok(()) => return Ok(()),
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((_, false))) => continue,
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err(Error::OwnedMemory("table capacity retries exhausted".into()))
    }
    pub(crate) fn protect_reservation_masked(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess, cpu_mask: u64) -> Result<(), Error> {
        self.protect_reservation_with_mask(owner, offset, bytes, access, super::owned::ShootdownMask::Static(cpu_mask))
    }
    pub(crate) fn protect_reservation_dynamic(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess, cpu_mask: &core::sync::atomic::AtomicU64) -> Result<(), Error> {
        self.protect_reservation_with_mask(owner, offset, bytes, access, super::owned::ShootdownMask::Dynamic(cpu_mask))
    }
    fn protect_reservation_with_mask(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, access: ReservationAccess, cpu_mask: super::owned::ShootdownMask<'_>) -> Result<(), Error> {
        self.demote_huge_boundaries(owner, offset, bytes)?;
        owner.prepare_protect(offset, bytes).map_err(|error| Error::OwnedMemory(error.into()))?;
        let needed = if access == ReservationAccess::NoAccess {
            0
        } else {
            crate::boot_store::worst_case_tables(bytes / 4096)
        };
        for _ in 0..8 {
            if needed > 0 {
                self.ensure_table_capacity(needed)?;
            }
            let result = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if needed > 0 && active.table_headroom() < needed {
                    return Err((Error::OwnedMemory("table capacity retry".into()), false));
                }
                // SAFETY: authenticated shared table transaction and exclusive reservation.
                let res = unsafe { active.protect_committed_inner(owner, offset, bytes, access, cpu_mask) }
                    .map_err(|error| (Error::OwnedMemory(error.into()), true));
                self.active.set_table_pages(active.report().table_pages);
                res
            })?;
            match result {
                Ok(()) => return Ok(()),
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((_, false))) => continue,
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err(Error::OwnedMemory("table capacity retries exhausted".into()))
    }
    #[allow(dead_code)]
    pub(crate) fn decommit(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<RetiredReservation, Error> {
        self.decommit_masked(owner, offset, bytes, u64::MAX)
    }
    pub(crate) fn decommit_masked(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, cpu_mask: u64) -> Result<RetiredReservation, Error> {
        self.decommit_with_mask(owner, offset, bytes, super::owned::ShootdownMask::Static(cpu_mask))
    }
    pub(crate) fn decommit_dynamic(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, cpu_mask: &core::sync::atomic::AtomicU64) -> Result<RetiredReservation, Error> {
        self.decommit_with_mask(owner, offset, bytes, super::owned::ShootdownMask::Dynamic(cpu_mask))
    }
    fn decommit_with_mask(&self, owner: &mut OwnedReservation, offset: u64, bytes: u64, cpu_mask: super::owned::ShootdownMask<'_>) -> Result<RetiredReservation, Error> {
        self.demote_huge_boundaries(owner, offset, bytes)?;
        let retired = owner.prepare_decommit(offset, bytes).map_err(|error| Error::OwnedMemory(error.into()))?;
        self.transaction(|active| {
            // SAFETY: authenticated boundary; caller ended all range accesses.
            unsafe { active.decommit_owned_inner(owner, offset, bytes, retired, cpu_mask) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })
    }
    #[allow(dead_code)]
    pub(crate) fn retire(&self, owner: OwnedReservation) -> Result<RetiredReservation, Error> {
        self.retire_masked(owner, u64::MAX)
    }
    pub(crate) fn retire_masked(&self, owner: OwnedReservation, cpu_mask: u64) -> Result<RetiredReservation, Error> {
        let mut batch = alloc::vec![owner];
        let mut retired = self.retire_batch_masked(&mut batch, cpu_mask)?;
        let last = retired.pop().ok_or_else(|| Error::OwnedMemory("retire batch returned empty".into()))?;
        for extra in retired {
            extra.release();
        }
        Ok(last)
    }
    pub(crate) fn retire_dynamic(&self, owner: OwnedReservation, cpu_mask: &core::sync::atomic::AtomicU64) -> Result<RetiredReservation, Error> {
        let mut batch = alloc::vec![owner];
        let mut retired = self.retire_batch_dynamic(&mut batch, cpu_mask)?;
        let last = retired.pop().ok_or_else(|| Error::OwnedMemory("retire batch returned empty".into()))?;
        for extra in retired {
            extra.release();
        }
        Ok(last)
    }
    pub(crate) fn retire_batch_masked(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
        cpu_mask: u64,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        self.retire_batch_with_mask(owners, super::owned::ShootdownMask::Static(cpu_mask), false)
    }
    pub(crate) fn retire_batch_deferred(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        self.retire_batch_with_mask(owners, super::owned::ShootdownMask::Static(u64::MAX), true)
    }
    pub(crate) fn flush_deferred_retires(&self) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        let mut empty = alloc::vec::Vec::new();
        self.retire_batch_with_mask(&mut empty, super::owned::ShootdownMask::Static(u64::MAX), false)
    }
    #[allow(dead_code)]
    pub(crate) fn retire_batch_dynamic(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
        cpu_mask: &core::sync::atomic::AtomicU64,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        self.retire_batch_with_mask(owners, super::owned::ShootdownMask::Dynamic(cpu_mask), false)
    }
    fn retire_batch_with_mask(
        &self,
        owners: &mut alloc::vec::Vec<OwnedReservation>,
        cpu_mask: super::owned::ShootdownMask<'_>,
        defer_tlb: bool,
    ) -> Result<alloc::vec::Vec<RetiredReservation>, Error> {
        if owners.is_empty() && defer_tlb {
            return Ok(alloc::vec::Vec::new());
        }
        let mut retired = alloc::vec::Vec::with_capacity(owners.len().saturating_add(320));
        self.transaction(|active| {
            // SAFETY: consumed affine reservations; caller ended foreign accesses.
            // Backing and VA spans stay quarantined until a batched all-CPU invalidation completes.
            unsafe { active.retire_reserved_batch_inner(owners, &mut retired, cpu_mask, defer_tlb) }
                .map_err(|error| Error::OwnedMemory(error.into()))
        })?;
        Ok(retired)
    }
    /// # Safety
    /// Permanent exclusive owner, no surviving borrower. All CPUs must join the
    /// same frozen root before parallel work. Runtime authenticates construction
    /// on CPU0; subsequent operations use their own locally admitted boundary.
    pub(crate) unsafe fn new(
        active: &'static mut Active,
        runtime: &Runtime,
        frames: &'static Frames,
    ) -> Result<Self, &'static str> {
        if active._tables.is_none(){return Err("retained mapping owner poisoned");}
        let context=runtime.mapping_context().map_err(|_|"mapping context")?;
        if !context.owns(active) {return Err("wrong retained mapping owner");}
        let used = active.report().table_pages;
        let cap = active.table_capacity();
        let ext_count = active.extent_count();
        let ext_cap = active.extent_capacity();
        // SAFETY: permanent unique Active; every operation below enters its
        // authenticated local boundary before acquiring the shared owner lock.
        let shared = unsafe { owner::SharedMappings::new(active) };
        shared.set_table_pages(used);
        shared.set_table_capacity(cap);
        shared.set_extent_stats(ext_count, ext_cap);
        Ok(Self { active: shared, context, frames })
    }
    fn transaction_checked<R, E>(
        &self,
        is_fatal: fn(&E) -> bool,
        f: impl FnOnce(&mut Active) -> Result<R, E>,
    ) -> Result<Result<R, owner::Error<E>>, Error> {
        self.context.with_local(|| {
            // SAFETY: authenticated local boundary remains held through lock
            // release. Private operations expose neither Active nor local tokens.
            unsafe {
                self.active.with_events_checked(
                    crate::arch::runtime::mapping_ticks,
                    mapping_event,
                    is_fatal,
                    |active| f(active),
                )
            }
        })
    }
    fn transaction<R>(&self, f: impl FnOnce(&mut Active) -> Result<R, Error>) -> Result<R, Error> {
        match self.transaction_checked(|_| true, f)? {
            Ok(value) => Ok(value),
            Err(owner::Error::Poisoned) => Err(Error::Poisoned),
            Err(owner::Error::Operation(error)) => Err(error),
        }
    }
    fn ensure_table_capacity(&self, needed_tables: usize) -> Result<(), Error> {
        let target = needed_tables.saturating_add(crate::boot_store::TABLE_LOW_WATERMARK);
        for _ in 0..256 {
            let (used, cap) = self.table_pages();
            if cap.saturating_sub(used) >= target {
                return Ok(());
            }
            let chunk = match crate::boot_store::allocate_table_chunk(self.frames) {
                Ok(chunk) => chunk,
                Err(_) => {
                    let (used, cap) = self.table_pages();
                    if cap.saturating_sub(used) >= needed_tables {
                        return Ok(());
                    }
                    return Err(Error::OwnedMemory("table chunk frame allocation".into()));
                }
            };
            let (ext_count, ext_cap) = self.active.extent_stats();
            let buffers = if ext_count + 1 > ext_cap {
                let new_cap = ext_cap.saturating_mul(2).max(16);
                match crate::boot_store::PreparedExtentBuffers::allocate(new_cap) {
                    Ok(bufs) => Some(bufs),
                    Err(_) => {
                        drop(chunk);
                        let (used, cap) = self.table_pages();
                        if cap.saturating_sub(used) >= needed_tables {
                            return Ok(());
                        }
                        return Err(Error::OwnedMemory("table extent buffer allocation".into()));
                    }
                }
            } else {
                None
            };
            let mut pending_chunk = Some(chunk);
            let mut pending_buffers = buffers;
            let mut retired_buffers: Option<crate::boot_store::PreparedExtentBuffers> = None;
            let outcome = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if !active.tables_healthy() {
                    return Err((Error::Poisoned, true));
                }
                if active.table_headroom() >= target {
                    return Ok(true);
                }
                if let Some(bufs) = pending_buffers.take() {
                    if bufs.capacity() > active.extent_capacity() {
                        match active.swap_extent_buffers(bufs) {
                            Ok(old) => {
                                retired_buffers = Some(old);
                                self.active.set_extent_stats(active.extent_count(), active.extent_capacity());
                            }
                            Err((error, returned)) => {
                                retired_buffers = Some(returned);
                                let fatal = !active.tables_healthy();
                                if !fatal && active.table_headroom() >= needed_tables {
                                    return Ok(true);
                                }
                                return Err((Error::OwnedMemory(error), fatal));
                            }
                        }
                    } else {
                        retired_buffers = Some(bufs);
                    }
                }
                if active.extent_count() >= active.extent_capacity() {
                    self.active.set_extent_stats(active.extent_count(), active.extent_capacity());
                    return Ok(false);
                }
                if let Some(ref chunk) = pending_chunk {
                    if let Err(error) = active.verify_table_chunk(chunk) {
                        let fatal = !active.tables_healthy();
                        if !fatal && active.table_headroom() >= needed_tables {
                            return Ok(true);
                        }
                        return Err((Error::OwnedMemory(error), fatal));
                    }
                }
                let Some(chunk) = pending_chunk.take() else {
                    return Ok(false);
                };
                match active.attach_table_chunk(chunk) {
                    Ok(new_cap) => {
                        self.active.set_table_capacity(new_cap);
                        self.active.set_extent_stats(active.extent_count(), active.extent_capacity());
                        Ok(active.table_headroom() >= target)
                    }
                    Err((error, unused)) => {
                        pending_chunk = unused;
                        let fatal = !active.tables_healthy();
                        if !fatal && active.table_headroom() >= needed_tables {
                            return Ok(true);
                        }
                        Err((Error::OwnedMemory(error), fatal))
                    }
                }
            })?;
            // Drop any unused chunk or retired buffers strictly outside MappingGuard.
            drop(pending_chunk);
            drop(pending_buffers);
            drop(retired_buffers);
            match outcome {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((error, false))) => {
                    let (used, cap) = self.table_pages();
                    if cap.saturating_sub(used) >= needed_tables {
                        return Ok(());
                    }
                    return Err(error);
                }
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        let (used, cap) = self.table_pages();
        if cap.saturating_sub(used) >= needed_tables {
            Ok(())
        } else {
            Err(Error::OwnedMemory("table capacity growth exhausted".into()))
        }
    }
    pub(crate) fn metrics(&self)->[u64;7] {self.active.metrics()}
    pub(crate) fn table_pages(&self)->(usize,usize) {(self.active.table_pages(), self.active.table_capacity())}

    pub(crate) fn map(&self, mut pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, Error> {
        let page_count = pages.range().page_count();
        let block_bytes = super::owned::PREFERRED_ALIGNMENT_PAGES * 4096;
        let layout_huge = match layout {
            Layout::Plain => true,
            Layout::Aligned(align) => align >= block_bytes,
            Layout::Guarded => false,
        };
        let huge_aligned = layout_huge
            && page_count >= super::owned::PREFERRED_ALIGNMENT_PAGES
            && page_count % super::owned::PREFERRED_ALIGNMENT_PAGES == 0
            && pages.range().start().get() % block_bytes == 0;
        let needed = crate::boot_store::worst_case_tables_for_mapping(page_count, huge_aligned);
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let mut slot = Some(pages);
            let result = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err((Error::OwnedMemory("table capacity retry".into()), false));
                }
                let pages = slot.take().ok_or((Error::OwnedMemory("missing pages".into()), true))?;
                let blocks = active.report().block_leaves;
                // SAFETY: exclusive owner, authenticated local boundary, real Pages.
                match unsafe { active.map_owned_inner(pages, layout) } {
                    Ok(mapping) => {
                        self.active.add_blocks((active.report().block_leaves - blocks) as u64);
                        self.active.set_table_pages(active.report().table_pages);
                        Ok(mapping)
                    }
                    Err(error) => {
                        self.active.set_table_pages(active.report().table_pages);
                        let fatal = !is_recoverable_capacity(&error, active);
                        Err((Error::OwnedMemory(error), fatal))
                    }
                }
            })?;
            match result {
                Ok(mapping) => return Ok(mapping),
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((_, false))) => {
                    if let Some(returned) = slot.take() {
                        pages = returned;
                        continue;
                    }
                    return Err(Error::OwnedMemory("table capacity exhausted".into()));
                }
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err(Error::OwnedMemory("table capacity retries exhausted".into()))
    }
    pub(crate) fn protect(&self, owner: &mut OwnedMapping, access: Access) -> Result<(), Error> {
        self.transaction(|active| {
            // SAFETY: exclusive mapping and local publication boundary.
            unsafe { active.protect_owned_inner(owner, access) }.map_err(Error::OwnedMemory)
        })
    }
    pub(crate) fn unmap(&self, owner: OwnedMapping) -> Result<Pages<'static>, Error> {
        self.transaction(|active| {
            // SAFETY: consumed owner, serialized journal and completed all-home
            // shootdown before backing or virtual reservations can be returned.
            unsafe { active.unmap_owned_inner(owner) }.map_err(Error::OwnedMemory)
        })
    }
    pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.transaction(|active|Ok(active.normal_physical_extent(address,bytes)))
    }
    pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr)
        -> Result<Option<aluminos_memory::PhysAddr>, Error> {
        self.transaction(|active| Ok(active.normal_physical(address)))
    }
    pub(crate) fn with_display<R>(&self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, super::Error> {
        self.transaction(|active| active.with_display(operation).map_err(Error::OwnedMemory))
            .map_err(|_| super::Error::Input("display mapping transaction"))
    }
    /// # Safety
    /// Caller authenticates permanent MMIO backing/aperture and excludes all RAM.
    pub(crate) unsafe fn extend(&self, mapping: Mapping) -> Result<InspectionReport, Error> {
        let needed = crate::boot_store::worst_case_tables(mapping.virtual_range().page_count());
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let result = self.transaction_checked(|err: &(Error, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err((Error::OwnedMemory("table capacity retry".into()), false));
                }
                // SAFETY: caller resource and the exclusive verified vector boundary.
                let res = unsafe { active.extend_mapping(mapping) };
                self.active.set_table_pages(active.report().table_pages);
                match res {
                    Ok(report) => Ok(report),
                    Err(error) => {
                        let fatal = !is_recoverable_capacity(&error, active);
                        Err((Error::OwnedMemory(error), fatal))
                    }
                }
            })?;
            match result {
                Ok(report) => return Ok(report),
                Err(owner::Error::Poisoned) => return Err(Error::Poisoned),
                Err(owner::Error::Operation((_, false))) => continue,
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err(Error::OwnedMemory("table capacity retries exhausted".into()))
    }
}

fn is_recoverable_capacity(error: &super::Error, active: &Active) -> bool {
    matches!(
        error,
        super::Error::Tables(_, aluminos_memory::tables::TableError::Capacity, _)
    ) && active.tables_healthy()
}

fn mapping_event(event:owner::Event) {
    crate::arch::smp::mapping_event(matches!(event,owner::Event::Acquired));
}
