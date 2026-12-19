//! Serialized table ownership with CPU-local execution guards (ADR0116).
//! No Host/Runtime reference or mutable table reference leaves this adapter.
use super::{Active, State, capture, capture_runtime, owned::{Access, Backing, Layout, OwnedMapping, OwnedReservation, ReservationAccess, RetiredReservation}};
use crate::frame_owner::{Frames, Pages};
use core::{arch::asm, marker::PhantomData};
#[path="../../kernel/src/shared_mappings.rs"]
mod owner;

pub(crate) struct SharedMappings {
    owner: owner::SharedMappings<&'static mut Active>,
    expected: State,
    frames: &'static Frames,
}
impl SharedMappings {
    /// # Safety
    /// Every joining CPU has admitted these same roots and memory controls before
    /// the first operation. No later CPU may join from a stale root. The active
    /// owner and all boot resources remain permanent; no preexisting display or
    /// table borrows, alternate publication tokens, IRQ or fault service callers.
    pub(crate) unsafe fn new(active: &'static mut Active, frames: &'static Frames) -> Result<Self, &'static str> {
        if active._final_tables.is_none() { return Err("shared mapping owner poisoned"); }
        let expected = active.mapping_state;
        let used = active.report().table_pages;
        let cap = active.table_capacity();
        let ext_count = active.extent_count();
        let ext_cap = active.extent_capacity();
        // SAFETY: this constructor consumes the unique retained Active; the
        // existing authenticated local boundary remains mandatory below.
        let owner = unsafe { owner::SharedMappings::new(active) };
        owner.set_table_pages(used);
        owner.set_table_capacity(cap);
        owner.set_extent_stats(ext_count, ext_cap);
        Ok(Self { owner, expected, frames })
    }
    // Read only after all workers publish DONE; fields are atomic regardless.
    pub(crate) fn metrics(&self) -> [u64; 7] {
        self.owner.metrics()
    }
    pub(crate) fn table_pages(&self) -> (usize, usize) {
        (self.owner.table_pages(), self.owner.table_capacity())
    }
    /// Authenticate the current CPU's privately registered IRQ vector and roots.
    /// No caller-provided pointer or CPU0 Runtime borrow grants this authority.
    pub(crate) fn admit_current(&self) -> Result<LocalMapping<'_>, &'static str> {
        let irq_vector = super::super::irq_local::current()
            .and_then(|local| local.vector()).map_err(|_| "mapping local IRQ admission")?;
        let irq = capture();
        let mut expected = self.expected;
        expected.vbar = irq_vector;
        expected.daif = irq.daif;
        if !irq.same_controls(expected) { return Err("mapping CPU admission"); }
        Ok(LocalMapping { shared: self, affinity: affinity(), irq, _local: PhantomData })
    }
}
pub(crate) struct LocalMapping<'a> {
    shared: &'a SharedMappings,
    affinity: u64,
    irq: State,
    // A local vector/mask context cannot be sent or shared between CPUs.
    _local: PhantomData<*mut ()>,
}
impl LocalMapping<'_> {
    pub(crate) fn reserve(&mut self, bytes: u64, alignment: u64) -> Result<OwnedReservation, &'static str> {
        self.transaction(|active| active.reserve_owned_inner(bytes, alignment))?
    }
    pub(crate) fn reserve_at(&mut self, address: u64, bytes: u64) -> Result<OwnedReservation, &'static str> {
        self.transaction(|active| active.reserve_owned_at_inner(address, bytes))?
    }
    pub(crate) fn commit(&mut self, owner: &mut OwnedReservation, offset: u64, mut backing: Backing,
        access: ReservationAccess) -> Result<(), &'static str> {
        if access == ReservationAccess::NoAccess || !backing.permits(access) {
            return Err("invalid initial backing access");
        }
        owner.prepare_commit(offset, backing.bytes())?;
        let needed = crate::boot_store::worst_case_tables(backing.bytes() / aluminos_memory::PAGE_SIZE);
        let shared = self.shared;
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let mut slot = Some(backing);
            let result = self.transaction_checked(|err: &(&'static str, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err(("table capacity retry", false));
                }
                let backing = slot.take().ok_or(("missing pages", true))?;
                // SAFETY: current authenticated table transaction; prepared exclusive
                // capability and retained private or access-checked shared backing.
                let res = unsafe { active.commit_owned_inner(owner, offset, backing, access) }
                    .map_err(|error| (error, true));
                shared.owner.set_table_pages(active.report().table_pages);
                res
            })?;
            match result {
                Ok(()) => return Ok(()),
                Err(owner::Error::Poisoned) => return Err("shared mapping poisoned"),
                Err(owner::Error::Operation((_, false))) => {
                    if let Some(returned) = slot.take() {
                        backing = returned;
                        continue;
                    }
                    return Err("table capacity exhausted");
                }
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err("table capacity retries exhausted")
    }
    pub(crate) fn protect_reservation(&mut self, owner: &mut OwnedReservation, offset: u64,
        bytes: u64, access: ReservationAccess) -> Result<(), &'static str> {
        owner.prepare_protect(offset, bytes, access)?;
        self.change_reservation(owner, offset, bytes, access, |_, _| Ok(()))
    }
    pub(crate) fn decommit(&mut self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        let retired = owner.prepare_decommit(offset, bytes)?;
        self.change_reservation(owner, offset, bytes, ReservationAccess::NoAccess, |active, owner| {
            active.decommit_owned_inner(owner, offset, bytes, retired)
        })
    }
    fn change_reservation<R>(&mut self, owner: &mut OwnedReservation, offset: u64, bytes: u64,
        access: ReservationAccess, finish: impl FnOnce(&mut Active, &mut OwnedReservation) -> Result<R, &'static str>)
        -> Result<R, &'static str> {
        self.transaction(|active| {
            // SAFETY: authenticated transaction, exclusive owner and prepared partitions.
            unsafe { active.protect_reservation_inner(owner, offset, bytes, access) }?;
            finish(active, owner)
        })
    }
    pub(crate) fn retire(&mut self, owner: OwnedReservation) -> Result<RetiredReservation, &'static str> {
        self.transaction(|active| {
            // SAFETY: affine owner consumed within the same local/table boundary
            // as whole mappings; physical backing stays retained after revocation.
            unsafe { active.retire_reserved_inner(owner) }
        })
    }
    pub(crate) fn map_profiled(&mut self, mut pages: Pages<'static>, layout: Layout,
        clock: Option<&super::MappingProfileClock>,
    ) -> Result<OwnedMapping, &'static str> {
        let page_count = pages.range().page_count();
        let block_bytes = super::owned::PREFERRED_ALIGNMENT_PAGES * 4096;
        let huge_aligned = !matches!(layout, Layout::Guarded)
            && page_count >= super::owned::PREFERRED_ALIGNMENT_PAGES
            && page_count % super::owned::PREFERRED_ALIGNMENT_PAGES == 0
            && pages.range().start().get() % block_bytes == 0;
        let needed = crate::boot_store::worst_case_tables_for_mapping(page_count, huge_aligned);
        let shared = self.shared;
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let mut slot = Some(pages);
            let result = self.transaction_checked(|err: &(&'static str, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err(("table capacity retry", false));
                }
                let pages = slot.take().ok_or(("missing pages", true))?;
                // SAFETY: transaction owns the complete journal and local boundary;
                // consumed authentic Pages supplies exclusive initialized backing.
                let before = active.report().block_leaves;
                let res = unsafe { active.map_owned_inner(pages, layout, clock) };
                shared.owner.set_table_pages(active.report().table_pages);
                match res {
                    Ok(mapping) => {
                        shared.owner.add_blocks((active.report().block_leaves - before) as u64);
                        Ok(mapping)
                    }
                    Err(error) => {
                        let fatal = !(error == "ARM extension preflight capacity" && active.tables_healthy());
                        Err((error, fatal))
                    }
                }
            })?;
            match result {
                Ok(mapping) => return Ok(mapping),
                Err(owner::Error::Poisoned) => return Err("shared mapping poisoned"),
                Err(owner::Error::Operation((_, false))) => {
                    if let Some(returned) = slot.take() {
                        pages = returned;
                        continue;
                    }
                    return Err("table capacity exhausted");
                }
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err("table capacity retries exhausted")
    }
    pub(crate) fn protect(&mut self, owner: &mut OwnedMapping, access: Access) -> Result<(), &'static str> {
        self.transaction(|active| {
            // SAFETY: exclusive owner and transaction; no access escapes here.
            unsafe { active.protect_owned_inner(owner, access) }
        })
    }
    pub(crate) fn unmap(&mut self, owner: OwnedMapping) -> Result<Pages<'static>, &'static str> {
        self.transaction(|active| {
            // SAFETY: owner consumed; backing returns only after broadcast TLBI
            // completion and ledger retirement. Any error quarantines the owner.
            unsafe { active.unmap_owned_inner(owner) }
        })
    }
    /// # Safety
    /// Caller authenticates permanently retained, cache-compatible MMIO backing,
    /// excludes all RAM and conflicting aliases, and owns the virtual aperture.
    pub(crate) unsafe fn extend(&mut self, mapping: aluminos_memory::Mapping)
        -> Result<aluminos_memory::tables::InspectionReport, &'static str> {
        if super::owned::overlaps_window(mapping.virtual_range()) {
            return Err("extension overlaps reserved owned-view window");
        }
        let needed = crate::boot_store::worst_case_tables(mapping.virtual_range().page_count());
        let shared = self.shared;
        for _ in 0..8 {
            self.ensure_table_capacity(needed)?;
            let result = self.transaction_checked(|err: &(&'static str, bool)| err.1, |active| {
                if active.table_headroom() < needed {
                    return Err(("table capacity retry", false));
                }
                // SAFETY: caller supplies backing authority; this transaction owns
                // the journal, local vector/mask boundary and broadcast completion.
                let res = unsafe { active.extend_mapping_inner::<{ crate::boot_store::EXTENSION_WRITES }>(mapping, None) };
                shared.owner.set_table_pages(active.report().table_pages);
                match res {
                    Ok(report) => Ok(report),
                    Err(error) => {
                        let fatal = !(error == "ARM extension preflight capacity" && active.tables_healthy());
                        Err((error, fatal))
                    }
                }
            })?;
            match result {
                Ok(report) => return Ok(report),
                Err(owner::Error::Poisoned) => return Err("shared mapping poisoned"),
                Err(owner::Error::Operation((_, false))) => continue,
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        Err("table capacity retries exhausted")
    }
    pub(crate) fn normal_physical_extent(&mut self,address:aluminos_memory::VirtAddr,bytes:u64)
        -> Result<Option<aluminos_memory::PhysAddr>, &'static str> {
        self.transaction(|active|Ok(active.normal_physical_extent(address,bytes)))
    }
    pub(crate) fn normal_physical(&mut self, address: aluminos_memory::VirtAddr)
        -> Result<Option<aluminos_memory::PhysAddr>, &'static str> {
        self.transaction(|active| Ok(active.normal_physical(address)))
    }
    pub(crate) fn with_display<R>(&mut self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, &'static str> {
        self.transaction(|active| active.with_display(operation))
    }
    fn ensure_table_capacity(&mut self, needed_tables: usize) -> Result<(), &'static str> {
        let target = needed_tables.saturating_add(crate::boot_store::TABLE_LOW_WATERMARK);
        let shared = self.shared;
        for _ in 0..256 {
            let (used, cap) = shared.table_pages();
            if cap.saturating_sub(used) >= target {
                return Ok(());
            }
            let chunk = match crate::boot_store::allocate_table_chunk(shared.frames) {
                Ok(chunk) => chunk,
                Err(_) => {
                    let (used, cap) = shared.table_pages();
                    if cap.saturating_sub(used) >= needed_tables {
                        return Ok(());
                    }
                    return Err("table chunk frame allocation");
                }
            };
            let (ext_count, ext_cap) = shared.owner.extent_stats();
            let buffers = if ext_count + 1 > ext_cap {
                let new_cap = ext_cap.saturating_mul(2).max(16);
                match crate::boot_store::PreparedExtentBuffers::allocate(new_cap) {
                    Ok(bufs) => Some(bufs),
                    Err(_) => {
                        drop(chunk);
                        let (used, cap) = shared.table_pages();
                        if cap.saturating_sub(used) >= needed_tables {
                            return Ok(());
                        }
                        return Err("table extent buffer allocation");
                    }
                }
            } else {
                None
            };
            let mut pending_chunk = Some(chunk);
            let mut pending_buffers = buffers;
            let mut retired_buffers: Option<crate::boot_store::PreparedExtentBuffers> = None;
            let outcome = self.transaction_checked(|err: &(&'static str, bool)| err.1, |active| {
                if !active.tables_healthy() {
                    return Err(("shared mapping poisoned", true));
                }
                if active.table_headroom() >= target {
                    return Ok(true);
                }
                if let Some(bufs) = pending_buffers.take() {
                    if bufs.capacity() > active.extent_capacity() {
                        match active.swap_extent_buffers(bufs) {
                            Ok(old) => {
                                retired_buffers = Some(old);
                                shared.owner.set_extent_stats(active.extent_count(), active.extent_capacity());
                            }
                            Err((error, returned)) => {
                                retired_buffers = Some(returned);
                                let fatal = !active.tables_healthy();
                                if !fatal && active.table_headroom() >= needed_tables {
                                    return Ok(true);
                                }
                                return Err((error, fatal));
                            }
                        }
                    } else {
                        retired_buffers = Some(bufs);
                    }
                }
                if active.extent_count() >= active.extent_capacity() {
                    shared.owner.set_extent_stats(active.extent_count(), active.extent_capacity());
                    return Ok(false);
                }
                let Some(chunk) = pending_chunk.take() else {
                    return Ok(false);
                };
                match active.attach_table_chunk(chunk) {
                    Ok(new_cap) => {
                        shared.owner.set_table_capacity(new_cap);
                        shared.owner.set_extent_stats(active.extent_count(), active.extent_capacity());
                        Ok(active.table_headroom() >= target)
                    }
                    Err((error, unused)) => {
                        pending_chunk = unused;
                        let fatal = !active.tables_healthy();
                        if !fatal && active.table_headroom() >= needed_tables {
                            return Ok(true);
                        }
                        Err((error, fatal))
                    }
                }
            })?;
            // Drop any unused chunk or retired buffers strictly outside Boundary.
            drop(pending_chunk);
            drop(pending_buffers);
            drop(retired_buffers);
            match outcome {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(owner::Error::Poisoned) => return Err("shared mapping poisoned"),
                Err(owner::Error::Operation((error, false))) => {
                    let (used, cap) = shared.table_pages();
                    if cap.saturating_sub(used) >= needed_tables {
                        return Ok(());
                    }
                    return Err(error);
                }
                Err(owner::Error::Operation((error, true))) => return Err(error),
            }
        }
        let (used, cap) = shared.table_pages();
        if cap.saturating_sub(used) >= needed_tables {
            Ok(())
        } else {
            Err("table capacity growth exhausted")
        }
    }
    fn transaction_checked<R, E>(
        &mut self,
        is_fatal: fn(&E) -> bool,
        operation: impl FnOnce(&mut Active) -> Result<R, E>,
    ) -> Result<Result<R, owner::Error<E>>, &'static str> {
        let boundary = Boundary::enter(self)?;
        // SAFETY: same CPU-local guard as before the shared-owner extraction;
        // private operations preserve ARM broadcast BBM and never expose Active.
        let result = unsafe {
            self.shared
                .owner
                .with_events_checked(ticks, |_| {}, is_fatal, |active| operation(active))
        };
        drop(boundary);
        Ok(result)
    }
    fn transaction<R>(&mut self, operation: impl FnOnce(&mut Active) -> Result<R, &'static str>) -> Result<R, &'static str> {
        match self.transaction_checked(|_| true, operation)? {
            Ok(value) => Ok(value),
            Err(owner::Error::Poisoned) => Err("shared mapping poisoned"),
            Err(owner::Error::Operation(error)) => Err(error),
        }
    }
}
struct Boundary { irq: State, fatal: State, saved: u64 }
impl Boundary {
    fn enter(context: &LocalMapping<'_>) -> Result<Self, &'static str> {
        let saved;
        // SAFETY: authenticated nontrapping EL1; this masks only the current CPU.
        unsafe { asm!("mrs {},daif", "msr daifset,#15", "isb", out(reg) saved, options(nostack)); }
        let mut irq = context.irq;
        irq.daif = 0x3c0;
        if affinity() != context.affinity || !capture_runtime(irq).same_controls(irq) {
            // Unknown context must never resume under a guessed vector/mask.
            super::super::halt();
        }
        let fatal = context.shared.expected;
        // SAFETY: vector is the original admitted retained fatal boundary, not a
        // caller pointer. Mapping code preserves all stack/vector/image mappings.
        unsafe { asm!("msr vbar_el1,{}", "isb", in(reg) fatal.vbar, options(nostack)); }
        if !capture_runtime(fatal).same_controls(fatal) { super::super::halt(); }
        Ok(Self { irq, fatal, saved })
    }
}
impl Drop for Boundary {
    fn drop(&mut self) {
        if !capture_runtime(self.fatal).same_controls(self.fatal) { super::super::halt(); }
        // SAFETY: restore this CPU's captured known vector before unmasking.
        unsafe { asm!("msr vbar_el1,{}", "isb", in(reg) self.irq.vbar, options(nostack)); }
        if !capture_runtime(self.irq).same_controls(self.irq) { super::super::halt(); }
        unsafe { asm!("msr daif,{}", "isb", in(reg) self.saved, options(nostack)); }
    }
}
fn affinity() -> u64 {
    let value;
    // SAFETY: nontrapping EL1 identity, not mutable shared state.
    unsafe { asm!("mrs {},mpidr_el1", out(reg) value, options(nostack,preserves_flags)); }
    value
}

fn ticks() -> u64 {
    let value;
    // SAFETY: same admitted nontrapping EL1 physical counter used at CPU startup.
    unsafe { asm!("isb", "mrs {},cntpct_el0", out(reg) value, options(nostack,preserves_flags)); }
    value
}
