//! Serialized table ownership with CPU-local execution guards (ADR0116).
//! No Host/Runtime reference or mutable table reference leaves this adapter.
use super::{Active, State, capture, capture_runtime, owned::{Access, Layout, OwnedMapping, OwnedReservation, RetiredReservation}};
use crate::frame_owner::Pages;
use core::{arch::asm, marker::PhantomData};
#[path="../../kernel/src/shared_mappings.rs"]
mod owner;

pub(crate) struct SharedMappings {
    owner: owner::SharedMappings<&'static mut Active>,
    expected: State,
}
impl SharedMappings {
    /// # Safety
    /// Every joining CPU has admitted these same roots and memory controls before
    /// the first operation. No later CPU may join from a stale root. The active
    /// owner and all boot resources remain permanent; no preexisting display or
    /// table borrows, alternate publication tokens, IRQ or fault service callers.
    pub(crate) unsafe fn new(active: &'static mut Active) -> Result<Self, &'static str> {
        if active._final_tables.is_none() { return Err("shared mapping owner poisoned"); }
        let expected = active.mapping_state;
        // SAFETY: this constructor consumes the unique retained Active; the
        // existing authenticated local boundary remains mandatory below.
        Ok(Self { owner: unsafe { owner::SharedMappings::new(active) }, expected })
    }
    // Read only after all workers publish DONE; fields are atomic regardless.
    pub(crate) fn metrics(&self) -> [u64; 7] {
        self.owner.metrics()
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
    pub(crate) fn commit(&mut self, owner: &mut OwnedReservation, offset: u64, pages: Pages<'static>) -> Result<(), &'static str> {
        owner.prepare_commit(offset, pages.range().page_count() * 4096)?;
        self.transaction(|active| {
            // SAFETY: current authenticated table transaction; prepared exclusive
            // capability and consumed initialized Pages, with no new byte alias.
            unsafe { active.commit_owned_inner(owner, offset, pages) }
        })
    }
    pub(crate) fn decommit(&mut self, owner: &mut OwnedReservation, offset: u64, bytes: u64) -> Result<RetiredReservation, &'static str> {
        let retired = owner.prepare_decommit(offset, bytes)?;
        self.transaction(|active| {
            // SAFETY: authenticated table transaction; backing partitions and
            // retirement metadata are prepared before publication locks.
            unsafe { active.decommit_owned_inner(owner, offset, bytes, retired) }
        })
    }
    pub(crate) fn retire(&mut self, owner: OwnedReservation) -> Result<RetiredReservation, &'static str> {
        self.transaction(|active| {
            // SAFETY: affine owner consumed within the same local/table boundary
            // as whole mappings; physical backing stays retained after revocation.
            unsafe { active.retire_reserved_inner(owner) }
        })
    }
    pub(crate) fn map(&mut self, pages: Pages<'static>, layout: Layout) -> Result<OwnedMapping, &'static str> {
        self.map_profiled(pages, layout, None)
    }
    pub(crate) fn map_profiled(&mut self, pages: Pages<'static>, layout: Layout,
        clock: Option<&super::MappingProfileClock>,
    ) -> Result<OwnedMapping, &'static str> {
        let owner = &self.shared.owner;
        self.transaction(|active| {
            // SAFETY: transaction owns the complete journal and local boundary;
            // consumed authentic Pages supplies exclusive initialized backing.
            let before = active.report().block_leaves;
            let result = unsafe { active.map_owned_inner(pages, layout, clock) };
            if result.is_ok() {
                owner.add_blocks((active.report().block_leaves - before) as u64);
            }
            result
        })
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
        self.transaction(|active| {
            // SAFETY: caller supplies backing authority; this transaction owns
            // the journal, local vector/mask boundary and broadcast completion.
            unsafe { active.extend_mapping_inner::<{ crate::boot_store::EXTENSION_WRITES }>(mapping, None) }
        })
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
    pub(crate) fn present(&mut self, frame: &aluminos_scene::Frame) -> Result<(), &'static str> {
        self.transaction(|active| active.present_display(frame))
    }
    fn transaction<R>(&mut self, operation: impl FnOnce(&mut Active) -> Result<R, &'static str>) -> Result<R, &'static str> {
        let boundary = Boundary::enter(self)?;
        // SAFETY: same CPU-local guard as before the shared-owner extraction;
        // private operations preserve ARM broadcast BBM and never expose Active.
        let result=unsafe{self.shared.owner.with_local(ticks,|active|operation(active))}
            .map_err(|error|match error {owner::Error::Poisoned=>"shared mapping poisoned",owner::Error::Operation(error)=>error});
        drop(boundary);
        result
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
