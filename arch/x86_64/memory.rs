//! x86 integration of the shared builder with trusted retained boot resources.
//! Unsafe-keyword ceiling: 20 (exclusive admission, local/SMP retirement boundary).
use super::{
    faults,
    paging::{Format, Snapshot},
    transition::{self, cache::Range},
};
use crate::{
    boot_memory::{BootManifest, Image, MAP_CAPACITY},
    boot_store::{self, Store, TABLE_PAGES},
};
use aluminos_memory::{
    Mapping, MemoryKind, Permissions, PhysAddr,
    tables::{InspectionReport, OwnedTables, build},
};

pub enum Error {
    Input(&'static str),
    State(transition::Error),
    Tables(&'static str, aluminos_memory::tables::TableError, InspectionReport),
}
impl core::fmt::Debug for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Input(message) => f.write_str(message),
            Self::State(error) => core::fmt::Debug::fmt(error, f),
            Self::Tables(stage, error, report) => write!(f, "{stage}: {error:?} (retained-tables={} retained-leaves={} table-capacity={})", report.table_pages, report.leaf_pages, TABLE_PAGES),
        }
    }
}
impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Input(message)
    }
}
pub(crate) fn is_recoverable_table_growth(error: &Error) -> bool {
    matches!(
        error,
        Error::Input(msg) if crate::boot_store::is_recoverable_table_growth_msg(msg)
    )
}
#[path = "owned_ranges.rs"]
mod owned_ranges;
#[path = "mapping_owner.rs"]
pub mod owned;

pub struct Active {
    owned_ranges: owned_ranges::Arena<128>,
    huge_owned_ranges: owned_ranges::Arena<128>,
    tainted_4k_ranges: owned_ranges::Arena<128>,
    sparse_ranges: owned_ranges::Arena<16>,
    low_owned_ranges: owned_ranges::Arena<16>,
    deferred_retire: alloc::vec::Vec<owned::OwnedReservation>,
    deferred_retire_pages: u64,
    display: Option<super::display::Resource>,
    display_claimed: bool,
    _tables: Option<OwnedTables<Store, Format, TABLE_PAGES, MAP_CAPACITY>>,
    publication: boot_store::Publication,
    retained: &'static BootManifest,
    mapping_snapshot: Snapshot,
    mapping_mtrrs: transition::cache::Mtrrs,
    _faults: faults::Installed,
    report: InspectionReport,
    root: u64,
}
impl Active {
    /// Numeric metadata promotion only; call after the authentic heap is ready.
    /// Retained boot intentions, hardware tables and journals stay unchanged.
    pub(crate) fn enable_memory_backed_metadata(&mut self)->Result<(),&'static str> {
        self._tables.as_mut().ok_or("mapping owner poisoned")?
            .enable_memory_backed_metadata().map_err(|_|"mapping metadata allocation")?;
        self.owned_ranges.enable_memory_backed()?;
        self.huge_owned_ranges.enable_memory_backed()?;
        self.tainted_4k_ranges.enable_memory_backed()?;
        self.sparse_ranges.enable_memory_backed()?;
        self.low_owned_ranges.enable_memory_backed()?;
        self.deferred_retire.try_reserve(320).map_err(|_| "deferred retire capacity")?;
        Ok(())
    }

    pub(crate) fn tables_healthy(&self) -> bool {
        self._tables.as_ref().is_some_and(|tables| tables.is_healthy())
    }

    pub(crate) fn table_capacity(&self) -> usize {
        self._tables.as_ref().map_or(TABLE_PAGES, |tables| tables.capacity())
    }

    pub(crate) fn table_headroom(&self) -> usize {
        self.table_capacity().saturating_sub(self.report.table_pages)
    }

    pub(crate) fn extent_count(&self) -> usize {
        self._tables.as_ref().map_or(0, |tables| tables.extent_count())
    }

    pub(crate) fn extent_capacity(&self) -> usize {
        self._tables.as_ref().map_or(0, |tables| {
            tables
                .extent_capacity()
                .min(tables.store_extent_capacity())
                .min(self.publication.extent_capacity())
        })
    }

    pub(crate) fn verify_table_chunk(&self, chunk: &boot_store::PreparedTableChunk) -> Result<(), Error> {
        if !self.tables_healthy() {
            return Err("x86 mapping owner poisoned".into());
        }
        let (start, end) = chunk.physical_range();
        self.mapping_mtrrs
            .verify(&[Range { start, end }])
            .map_err(|e| Error::State(e.into()))?;
        Ok(())
    }

    fn poison_tables(&mut self) {
        // Never drop OwnedTables (and its heap metadata) under MappingGuard.
        if let Some(tables) = self._tables.take() {
            core::mem::forget(tables);
        }
    }

    pub(crate) fn swap_extent_buffers(
        &mut self,
        buffers: boot_store::PreparedExtentBuffers,
    ) -> Result<boot_store::PreparedExtentBuffers, (Error, boot_store::PreparedExtentBuffers)> {
        if !self.tables_healthy() {
            return Err(("x86 mapping owner poisoned".into(), buffers));
        }
        let Some(tables) = self._tables.as_mut() else {
            return Err(("x86 mapping owner poisoned".into(), buffers));
        };
        let boot_store::PreparedExtentBuffers {
            owned_extents,
            owned_by_phys,
            store,
            publication,
        } = buffers;
        let (owned_extents, owned_by_phys) =
            tables.swap_extent_buffers(owned_extents, owned_by_phys);
        let store = match tables.swap_store_extent_buffer(store) {
            Ok(old) => old,
            Err(_) => {
                return Err((
                    "x86 store extent buffer swap".into(),
                    boot_store::PreparedExtentBuffers {
                        owned_extents,
                        owned_by_phys,
                        store: boot_store::empty_extents(),
                        publication,
                    },
                ));
            }
        };
        let publication = self.publication.swap_extent_buffer(publication);
        Ok(boot_store::PreparedExtentBuffers {
            owned_extents,
            owned_by_phys,
            store,
            publication,
        })
    }

    pub(crate) fn attach_table_chunk(
        &mut self,
        mut chunk: boot_store::PreparedTableChunk,
    ) -> Result<usize, (Error, Option<boot_store::PreparedTableChunk>)> {
        if let Err(error) = self.verify_table_chunk(&chunk) {
            return Err((error, Some(chunk)));
        }
        if !self.tables_healthy() {
            return Err(("x86 mapping owner poisoned".into(), Some(chunk)));
        }
        if self.extent_count() >= self.extent_capacity() {
            return Err(("x86 table extent capacity full".into(), Some(chunk)));
        }
        let pub_extent = chunk.publication_extent();
        let lease = chunk.detach_lease();
        let previous = self.report;
        let Some(tables) = self._tables.as_mut() else {
            chunk.reattach_lease(lease);
            return Err(("x86 mapping owner poisoned".into(), Some(chunk)));
        };
        let new_cap = match tables.attach_extent(chunk) {
            Ok(cap) => {
                lease.commit_permanent();
                cap
            }
            Err(error) => {
                if !tables.is_healthy() {
                    lease.commit_permanent();
                    self.poison_tables();
                    return Err((Error::Tables("x86 table extent attach", error, previous), None));
                }
                let recovered =
                    boot_store::PreparedTableChunk::from_publication_and_lease(pub_extent, lease);
                return Err((
                    Error::Tables("x86 table extent attach", error, previous),
                    Some(recovered),
                ));
            }
        };
        if self.publication.attach_extent(pub_extent).is_err() {
            self.poison_tables();
            return Err((
                "x86 publication extent attach failed; owner poisoned".into(),
                None,
            ));
        }
        Ok(new_cap)
    }

    pub(crate) fn secondary_boot(&self) -> Result<transition::SecondaryBoot, &'static str> {
        let now=mapping_capture(self.mapping_snapshot).map_err(|_|"secondary controls")?;
        self.check_mapping_state(&now).map_err(|_|"secondary mapping state")?;
        self._tables.as_ref().ok_or("secondary root poisoned")?
            .inspect_roots(&[PhysAddr::new(self.root)]).map_err(|_|"secondary root inspection")?;
        transition::SecondaryBoot::capture(self.root).map_err(|_|"secondary root capability")
    }

    fn verify_mapping_faults(&self)->Result<(),Error> {
        if super::smp::mappings_active() {
            let cpu=super::smp::current_cpu_index().ok_or("mapping CPU identity")?;
            return faults::verify_mapping_cpu(cpu).map_err(|_|"private mapping fault resources".into());
        }
        self._faults.verify_current().map_err(|_|"x86 fault resources changed".into())
    }
    pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)->Option<aluminos_memory::PhysAddr> {
        self._tables.as_ref()?.normal_physical_extent(address,bytes)
    }
    pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr) -> Option<aluminos_memory::PhysAddr> {
        self._tables.as_ref()?.normal_physical(address)
    }

    /// The immutable final manifest was inspected from actual CR3 at takeover.
    /// No safe API can alter those mappings while this owner is retained.
    pub fn contains_normal_ram(&self, range: aluminos_memory::PhysRange, hhdm: u64) -> bool {
        crate::boot_memory::hhdm_ram_mapping(range, hhdm).is_some_and(|mapping| {
            self._tables
                .as_ref()
                .is_some_and(|tables| tables.covers(mapping))
        })
    }
    pub fn contains_wc_ram(&self, range: aluminos_memory::PhysRange, hhdm: u64) -> bool {
        crate::boot_memory::hhdm_ram_mapping(range,hhdm).and_then(|m|
            Mapping::new(m.virtual_range(),range,Permissions::ReadWrite,MemoryKind::DmaWriteCombining).ok())
            .is_some_and(|m|self._tables.as_ref().is_some_and(|t|t.covers(m)))
    }
    /// Lend the exclusively retained mapping once; copied metadata grants no access.
    pub fn claim_display(&mut self) -> Result<super::display::BootDisplay<'_>, Error> {
        if self._tables.is_none() {
            return Err("x86 mapping owner poisoned".into());
        }
        if self.display_claimed {
            return Err("display already claimed".into());
        }
        self.display.ok_or("no owned display")?;
        self.display_claimed = true;
        self.borrow_display()
    }

    /// Present with a scoped exclusive borrow of the retained display mapping.
    /// Unlike the one-shot external claim, this owner operation may be repeated,
    /// including after that handle is dropped. No writer escapes the call.
    pub fn present_display(&mut self, frame: &aluminos_scene::Frame) -> Result<(), Error> {
        use aluminos_display::DisplayOutput;
        self.borrow_display()?.present(frame).map_err(|_| "display presentation failed".into())
    }

    /// Scoped display-class access; no mapping or writer can escape.
    pub(crate) fn with_display<R>(&mut self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, Error> {
        Ok(operation(&mut self.borrow_display()?))
    }
    fn borrow_display(&mut self) -> Result<super::display::BootDisplay<'_>, Error> {
        if self._tables.is_none() {
            return Err("x86 mapping owner poisoned".into());
        }
        let resource = self.display.ok_or("no owned display")?;
        // SAFETY: successful takeover inspected the actual roots and retains their
        // nonpoisoned owner. The exclusive mutable borrow excludes another writer
        // and mapping publication until this handle is dropped.
        Ok(unsafe { super::display::BootDisplay::new(self, resource) })
    }

    /// Last verified publication report; admission performed a full actual-root
    /// audit. Historical only if subsequent publication poisoned the owner.
    pub fn report(&self) -> InspectionReport {
        self.report
    }
    pub fn roots(&self) -> [u64; 2] {
        [self.root, 0]
    }
}
impl Active {
    /// Add bounded RW/NX pages; return the verified incremental publication report.
    /// Preflight failure restores the exact owner. Failure after staging poisons
    /// extension/display access; permanent arena storage is never released.
    ///
    /// # Safety
    /// Authentic CPL0 mapping CPU with IF=0, owned fatal resources, nontrapping
    /// control/MSR access, no concurrent control/cache/table changes or migration.
    /// All takeover ownership and retention obligations still hold. Authenticate
    /// backing: consume/retain Pages and forbid existing slice access before
    /// lending a new RAM alias. For Device reject ALL RAM, including unmapped RAM,
    /// authenticate MMIO ownership, and exclude incompatible physical aliases.
    /// Do extensions before lending long-lived display borrows.
    /// Either sole-CPU admission or the unique shared owner with every root holder
    /// admitted to IPI retirement. No caller may bypass the local mapping guard
    /// or common lock. On publication failure retain backing and fail closed.
    #[inline(never)]
    pub unsafe fn extend_mapping(&mut self, mapping: Mapping) -> Result<InspectionReport, Error> {
        if owned::overlaps_window(mapping.virtual_range()) {
            return Err("extension overlaps reserved owned-view window".into());
        }
        // SAFETY: same caller contract; the native owned path separately owns
        // its whole reserved window and calls this private shared implementation.
        unsafe { self.extend_mapping_inner::<{ boot_store::EXTENSION_WRITES }>(mapping, false, None, true) }
    }
    fn begin_checked_controls(&self) -> Result<MappingState, Error> {
        self.verify_mapping_faults()?;
        let before = mapping_capture_cached_mtrrs(self.mapping_snapshot);
        self.check_mapping_state(&before)?;
        Ok(before)
    }
    fn finish_checked_controls(&mut self, before: &MappingState) -> Result<(), Error> {
        let completed = (|| -> Result<(), Error> {
            let after = mapping_capture_cached_mtrrs(self.mapping_snapshot);
            self.check_mapping_state(&after)?;
            if before.snapshot.cr0 != after.snapshot.cr0 || before.snapshot.cr4 != after.snapshot.cr4 {
                return Err("x86 controls changed during publication; owner poisoned".into());
            }
            self.verify_mapping_faults()?;
            self._tables
                .as_ref()
                .ok_or("x86 extension owner poisoned")?
                .check_root_addresses(&[PhysAddr::new(after.root)])
                .map_err(|_| Error::from("x86 extension root changed; owner poisoned"))
        })();
        if let Err(error) = completed {
            self.poison_tables();
            return Err(error);
        }
        Ok(())
    }
    #[inline(never)]
    unsafe fn extend_mapping_inner<const W: usize>(&mut self, mapping: Mapping, retired_absence: bool, owned_remap: Option<u64>, check_controls: bool) -> Result<InspectionReport, Error> {
        if self._tables.is_none() {
            return Err("x86 mapping owner poisoned".into());
        }
        if owned_remap.is_some() {
            boot_store::owned_remap_allowed_bounded::<W>(self.retained, mapping)?;
        } else {
            boot_store::extension_allowed_bounded::<W>(self.retained, mapping)?;
        }
        let check_now = check_controls || mapping.kind() != MemoryKind::Normal;
        let before = if check_now {
            self.verify_mapping_faults()?;
            let s = if mapping.kind() == MemoryKind::Normal {
                mapping_capture_cached_mtrrs(self.mapping_snapshot)
            } else {
                mapping_capture(self.mapping_snapshot)?
            };
            self.check_mapping_state(&s)?;
            Some(s)
        } else {
            None
        };
        let range = Range {
            start: mapping.physical_range().start().get(),
            end: mapping.physical_range().end().get(),
        };
        let mtrrs = before.as_ref().and_then(|b| b.mtrrs.as_ref()).unwrap_or(&self.mapping_mtrrs);
        if mapping.kind() == MemoryKind::Normal {
            mtrrs
                .verify(&[range])
                .map_err(|e| Error::State(e.into()))?;
        } else if mapping.kind() == MemoryKind::DeviceWriteCombining {
            if (before.as_ref().unwrap().snapshot.pat >> 40) & 255 != 1 {
                return Err("x86 WC device requires PAT5 WC".into());
            }
            mtrrs.verify_framebuffer(&[range])
                .map_err(|e| Error::State(e.into()))?;
        } else {
            device_cache(mtrrs, before.as_ref().unwrap().snapshot.pat, range)?;
        }
        let tables = self._tables.as_mut().ok_or("x86 mapping owner poisoned")?;
        let previous = tables.report();
        let allocated = previous.table_pages;
        let plan=match owned_remap { Some(offset) => tables.prepare_owned_remap::<W>(mapping, offset), None => tables.prepare_extension::<W>(mapping) }
            .map_err(|error| Error::Tables("x86 incremental extension preflight", error, previous))?;
        // SAFETY: the arena was fully inspected at admission. Stable A/D bits
        // prevent hardware value changes; the shared owner excludes all software
        // writers. The callback changes only the exact listed entries.
        let published = unsafe { plan.publish(|writes| {
            // Publication validates the entire journal as zero-to-present,
            // leaves existing ancestors unchanged, and initializes new table
            // storage before making it reachable. Owned VA holes are fresh or
            // returned only after successful all-home removal/retirement.
            // x86 caches no non-present translation (Intel SDM 4.10.4.3).
            // Complete stores before the mapping capability can escape through
            // the mapping owner's release and the caller's cross-CPU handoff.
            // Other extension callers retain the conservative invalidation.
            let result = self.publication.publish_bounded::<W>(writes, allocated);
            if result.is_ok() && retired_absence {
                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            } else {
                // Error publication is quarantined; retain full maintenance even
                // if a future publisher can fail after some descriptor stores.
                invalidate(self.root);
            }
            result
        }) };
        let report=match published {
            Ok(report)=>report,
            Err(_)=>{self.poison_tables();return Err("x86 publication failed; owner poisoned".into());}
        };
        if let Some(ref before) = before {
            let completed=(||->Result<(),Error>{
                let after = if mapping.kind() == MemoryKind::Normal {
                    mapping_capture_cached_mtrrs(self.mapping_snapshot)
                } else {
                    mapping_capture(self.mapping_snapshot)?
                };
                self.check_mapping_state(&after)?;
                if before.snapshot.cr0 != after.snapshot.cr0 || before.snapshot.cr4 != after.snapshot.cr4 {
                    return Err("x86 controls changed during publication; owner poisoned".into());
                }
                self.verify_mapping_faults()?;
                self._tables.as_ref().ok_or("x86 extension owner poisoned")?
                    .check_root_addresses(&[PhysAddr::new(after.root)])
                    .map_err(|_|Error::from("x86 extension root changed; owner poisoned"))
            })();
            if let Err(error)=completed {
                self.poison_tables();return Err(error);
            }
        }
        self.report = report;
        Ok(report)
    }
    fn check_mapping_state(&self, state: &MappingState) -> Result<(), Error> {
        let base = self.mapping_snapshot;
        let now = state.snapshot;
        // FP setup clears CR0.EM/TS. The shared controls contract permits
        // monotonic OSFXSR/FSGSBASE and EFER.SCE enablement; paging controls stay frozen.
        let fp0 = (1 << 2) | (1 << 3);
        let cr4_preserved=aluminos_scheduler::context::controls_preserved(base.cr4,now.cr4);
        if state.root != self.root
            || state.flags & (1 << 9) != 0
            || now.cr0 & !fp0 != base.cr0 & !fp0
            || now.cr0 & fp0 & !base.cr0 != 0
            || !cr4_preserved
            || (now.efer & !1) != (base.efer & !1)
            || now.pat != base.pat
            || state.mtrrs.as_ref().is_some_and(|m| m != &self.mapping_mtrrs)
        {
            return Err("x86 mapping controls/cache/root changed".into());
        }
        let constructor = if self.display.is_some() {
            Format::new_with_framebuffer
        } else if (now.pat >> 40) & 255 == 1 {
            Format::new_with_device_wc
        } else {
            Format::new
        };
        constructor(now).map_err(|_| "x86 unsupported extension control state")?;
        Ok(())
    }
}
/// All publication paths converge here, including failed descriptor writes.
/// # Safety
/// The caller owns checked table publication with local IRQs masked and retains
/// its root. PGE/PCIDE are rejected by the admitted Format on every CPU.
unsafe fn invalidate(root: u64) {
    // SAFETY: full context invalidation across all admitted CPUs.
    unsafe { invalidate_range_masked(root, 0, 0, u64::MAX); }
}

/// Invalidate small ranges page by page on the initiating CPU and restrict
/// remote shootdowns to `target_mask` when permitted by the caller's contract.
/// # Safety
/// Caller holds the same active root and IRQ boundary as invalidate, and the
/// range covers all changed translations at canonical addresses.
pub(super) unsafe fn invalidate_range_masked(
    root: u64,
    start: u64,
    page_count: u64,
    target_mask: u64,
) {
    if super::smp::mappings_active() {
        // SAFETY: same verified owner/root; peers joined before work admission.
        unsafe { super::smp::invalidate_range_masked(root, start, page_count, target_mask) };
        return;
    }
    // SAFETY: original sole-CPU root/mask contract; invlpg for small canonical ranges.
    unsafe {
        if page_count > 0 && page_count <= 32 {
            for i in 0..page_count {
                let addr = start.wrapping_add(i.wrapping_mul(aluminos_memory::PAGE_SIZE));
                core::arch::asm!("invlpg [{}]", in(reg) addr, options(nostack, preserves_flags));
            }
        } else {
            core::arch::asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags));
        }
    }
}

/// Invalidate small local ranges page by page, otherwise flush the whole context.
/// # Safety
/// Caller holds the same active root and IRQ boundary as invalidate.
pub(super) unsafe fn invalidate_range(root: u64, start: u64, page_count: u64) {
    // SAFETY: full all-CPU mask for unmaps/decommits/retires.
    unsafe { invalidate_range_masked(root, start, page_count, u64::MAX); }
}

struct MappingState {
    snapshot: Snapshot,
    root: u64,
    flags: u64,
    mtrrs: Option<transition::cache::Mtrrs>,
}
fn mapping_msr(index: u32) -> u64 {
    let (lo, hi): (u32, u32);
    // SAFETY: private caller has the takeover's Intel/MSR/MTRR feature proof.
    unsafe {
        core::arch::asm!("rdmsr", in("ecx") index, out("eax") lo, out("edx") hi,
        options(nostack, preserves_flags));
    }
    ((hi as u64) << 32) | lo as u64
}
fn mapping_mtrrs(bits: u8) -> Result<transition::cache::Mtrrs, Error> {
    let cap = mapping_msr(0xfe);
    if !transition::cache::supports_ranges(cap) {
        return Err("x86 unsupported extension MTRRs".into());
    }
    let mut variable = [(0, 0); 16];
    for (i, pair) in variable.iter_mut().take((cap & 255) as usize).enumerate() {
        *pair = (
            mapping_msr(0x200 + 2 * i as u32),
            mapping_msr(0x201 + 2 * i as u32),
        );
    }
    Ok(transition::cache::Mtrrs {
        bits,
        cap,
        default: mapping_msr(0x2ff),
        variable,
        fixed: [
            0x250, 0x258, 0x259, 0x268, 0x269, 0x26a, 0x26b, 0x26c, 0x26d, 0x26e, 0x26f,
        ]
        .map(mapping_msr),
    })
}
fn mapping_capture_cached_mtrrs(base: Snapshot) -> MappingState {
    let (cr0, root, cr4, flags);
    // SAFETY: private readback under the unsafe entry's CPL0/retained-stack contract.
    unsafe {
        core::arch::asm!("mov {}, cr0", "mov {}, cr3", "mov {}, cr4", "pushfq", "pop {}",
        out(reg) cr0, out(reg) root, out(reg) cr4, out(reg) flags);
    }
    MappingState {
        snapshot: Snapshot {
            cr0,
            cr4,
            pat: mapping_msr(0x277),
            efer: mapping_msr(0xc0000080),
            ..base
        },
        root,
        flags,
        mtrrs: None,
    }
}
fn mapping_capture(base: Snapshot) -> Result<MappingState, Error> {
    let mtrrs = mapping_mtrrs(base.physical_bits)?;
    let mut state = mapping_capture_cached_mtrrs(base);
    state.mtrrs = Some(mtrrs);
    Ok(state)
}
fn device_cache(mtrrs: &transition::cache::Mtrrs, pat: u64, range: Range) -> Result<(), Error> {
    if (pat >> 24) & 255 != 0 {
        return Err("x86 Device requires PAT3 UC".into());
    }
    // Reuse the production bounded MTRR resolver's defined-overlap predicate.
    // Despite its framebuffer name this method's numeric proof is only that
    // resolution is defined. PAT UC combines with every defined MTRR type as UC
    // (Intel SDM Vol.3A table 13-7); it is not the UC-minus PAT encoding.
    mtrrs
        .verify_framebuffer(&[range])
        .map_err(|e| Error::State(e.into()))
}

fn check_display(
    manifest: &BootManifest,
    display: Option<aluminos_display::ValidatedBootDisplay>,
) -> Result<(), &'static str> {
    let expected = display.map(|d| d.page_mapping());
    let mut found = false;
    for mapping in manifest.iter() {
        if mapping.kind() == MemoryKind::BootFramebuffer {
            if Some(*mapping) != expected || found {
                return Err("framebuffer manifest differs from exact resource");
            }
            found = true;
        } else if expected.is_some_and(|e| e.physical_range().overlaps(mapping.physical_range())) {
            return Err("framebuffer aliases another retained resource");
        }
    }
    if found != expected.is_some() {
        return Err("framebuffer resource missing from manifest");
    }
    Ok(())
}

fn covered(manifest: &BootManifest, start: u64, end: u64, permissions: Permissions) -> bool {
    start < end
        && manifest.iter().any(|m| {
            m.virtual_range().start().get() <= start
                && end <= m.virtual_range().end().get()
                && m.permissions() == permissions
                && m.kind() == MemoryKind::Normal
        })
}
/// # Safety
/// Sole bootstrap CPU, trusted Limine image identity and classified RAM map;
/// all image/bootloader/firmware backing stays permanently reserved. Caller owns
/// the port-I/O console and retains its handle. The inherited GDT must satisfy
/// faults::install_fault_resources's readable bootstrap descriptor contract.
/// Pinned Limine v12.9.4 places that GDT in bootloader RAM and sets GDTR to its
/// HHDM address (common/protos/limine.c, handoff preparation). No mapping or GDTR
/// changes precede installation; this premise does not extend to arbitrary loaders.
/// No concurrent hardware/control changes or mutable aliases of table storage.
/// Consumes the verified Store; no hardware root is loaded from a caller number.
pub unsafe fn takeover(
    manifest: BootManifest,
    image: Image,
    port: Option<aluminos_acpi::SerialPort>,
    display: Option<aluminos_display::ValidatedBootDisplay>,
    probe: Option<(crate::memory_probe::PreCase, &mut crate::board::Console)>,
    post_probe: bool,
) -> Result<Active, Error> {
    let prepared = prepare_display(manifest, image, port, display, post_probe)?;
    let display_resource = display.map(super::display::Resource::prepare);
    let Prepared {
        manifest,
        normal,
        count,
        arenas,
        framebuffer,
        format,
    } = prepared;
    let validated = transition::validate_display(
        &normal[..count],
        &arenas,
        &framebuffer[..usize::from(display.is_some())],
        0,
        3,
    )
    .map_err(Error::State)?;
    // SAFETY: both extents were checked within the bootloader-reported permanent image.
    let mut store =
        unsafe { boot_store::take(image.physical, image.virtual_start, image.virtual_end) }
            .map_err(|_| "final table arena acquisition failed")?;
    if let Some((case, console)) = probe {
        let id = case.id();
        crate::memory_probe::begin(console, crate::BOOT_ARCH_NAME, id).map_err(|_| "probe logging")?;
        let evidence = super::memory_probe::reject_before_activation(case, &mut store, format, manifest.clone())
            .map_err(|error| {
                crate::memory_probe::failed(console, crate::BOOT_ARCH_NAME, id, error).ok();
                "inactive memory rejection diagnostic"
            })?;
        crate::memory_probe::rejection(console, crate::BOOT_ARCH_NAME, &evidence.record()).map_err(|_| "probe logging")?;
        crate::memory_probe::passed(console, crate::BOOT_ARCH_NAME, id).map_err(|_| "probe logging")?;
    }
    let publication = store.publication();
    let retained = store
        .retain_manifest(&manifest)
        .map_err(|_| "retained coverage storage")?;
    let tables = build::<_, _, TABLE_PAGES, MAP_CAPACITY>(store, format, manifest)
        .map_err(|error| match error {
            aluminos_memory::tables::TableError::Capacity => "x86 table build capacity",
            aluminos_memory::tables::TableError::Descriptor => "x86 table build descriptor",
            aluminos_memory::tables::TableError::Geometry => "x86 table build geometry",
            _ => "x86 table build failed",
        })?
        .verify()
        .map_err(|_| "x86 inactive table verification failed")?;
    let root = tables
        .root_physical_address(0)
        .map_err(|_| "missing x86 root")?
        .get();
    // SAFETY: verified manifest retains complete owned descriptor/fatal resources;
    // bootstrap identity/descriptor readability and IF=0 are caller obligations.
    let installed = unsafe { faults::install_fault_resources() }
        .map_err(|_| "owned x86 fault resources failed")?;
    // SAFETY: verified tables own exact arena identities; cache/control validation
    // covers every Normal leaf and every arena page. All live image/stack/firmware
    // mappings and installed descriptor resources survive at their original VAs.
    let actual =
        unsafe { transition::activate(&validated, root, &installed) }.map_err(Error::State)?;
    let after = transition::validate_display(
        &normal[..count],
        &arenas,
        &framebuffer[..usize::from(display.is_some())],
        0,
        3,
    )
    .map_err(Error::State)?;
    if after.inherited_root() != actual {
        return Err(Error::Input("x86 post-switch root changed"));
    }
    let report = tables
        .inspect_roots(&[PhysAddr::new(actual)])
        .map_err(|_| "x86 active tree inspection failed")?;
    let mapping_snapshot = after.snapshot();
    let mapping_mtrrs = mapping_mtrrs(mapping_snapshot.physical_bits)?;
    // SAFETY: permanent contiguous private Store, full actual-root inspection
    // above and immutable stable-A/D Format. No descriptor value can be changed
    // by hardware; all later software writes use the serialized exact journal.
    let tables=unsafe { OwnedTables::admit(tables) }
        .map_err(|_|"x86 exclusive table admission")?;
    Ok(Active {
        owned_ranges: owned_ranges::Arena::new(owned::WINDOW_START, owned::HUGE_WINDOW_START),
        huge_owned_ranges: owned_ranges::Arena::new(owned::HUGE_WINDOW_START, owned::WINDOW_END),
        tainted_4k_ranges: owned_ranges::Arena::new_holes_only(owned::HUGE_WINDOW_START, owned::WINDOW_END),
        sparse_ranges: owned_ranges::Arena::new_holes_only(owned::HUGE_WINDOW_START, owned::WINDOW_END),
        low_owned_ranges: owned_ranges::Arena::new(owned::LOW_WINDOW_START, owned::LOW_WINDOW_END),
        deferred_retire: alloc::vec::Vec::new(),
        deferred_retire_pages: 0,
        display: display_resource,
        display_claimed: false,
        _tables: Some(tables),
        publication,
        retained,
        mapping_snapshot,
        mapping_mtrrs,
        _faults: installed,
        report,
        root: actual,
    })
}

pub(super) struct Prepared {
    pub manifest: BootManifest,
    normal: [Range; MAP_CAPACITY],
    count: usize,
    arenas: [Range; 2],
    framebuffer: [Range; 1],
    pub format: Format,
}
fn prepare_display(
    manifest: BootManifest,
    image: Image,
    port: Option<aluminos_acpi::SerialPort>,
    display: Option<aluminos_display::ValidatedBootDisplay>,
    post_probe: bool,
) -> Result<Prepared, Error> {
    check_display(&manifest, display)?;
    let framebuffer = [display
        .map(|d| Range {
            start: d.page_mapping().physical_range().start().get(),
            end: d.page_mapping().physical_range().end().get(),
        })
        .unwrap_or(Range { start: 0, end: 0 })];
    if port.is_some_and(|p| p.address_space != aluminos_acpi::AddressSpace::SystemIo) {
        return Err(Error::Input("x86 takeover requires port console"));
    }
    let mut normal = [Range { start: 0, end: 0 }; MAP_CAPACITY];
    let mut count = 0;
    for mapping in manifest.iter() {
        if mapping.kind() == MemoryKind::BootFramebuffer {
            continue;
        }
        if !matches!(mapping.kind(), MemoryKind::Normal | MemoryKind::DmaWriteCombining) {
            return Err(Error::Input("unsupported x86 device mapping"));
        }
        normal[count] = Range {
            start: mapping.physical_range().start().get(),
            end: mapping.physical_range().end().get(),
        };
        count += 1;
    }
    let (arena_start, arena_end) = boot_store::arena_virtual_extent();
    let (temporary_start, temporary_end) = boot_store::transition_virtual_extent();
    let a = image
        .physical_range(arena_start, arena_end)
        .ok_or("final arena outside image")?;
    let t = image
        .physical_range(temporary_start, temporary_end)
        .ok_or("temporary arena outside image")?;
    let arenas = [
        Range {
            start: a.start().get(),
            end: a.end().get(),
        },
        Range {
            start: t.start().get(),
            end: t.end().get(),
        },
    ];
    let (fault_start, fault_end) = faults::storage_extent();
    let fatal = faults::fatal_address();
    let sp: u64;
    // SAFETY: read-only current bootstrap stack sample; extent retained separately.
    unsafe {
        core::arch::asm!("mov {}, rsp",out(reg) sp,options(nostack,preserves_flags));
    }
    if !covered(&manifest, arena_start, arena_end, Permissions::ReadWrite)
        || !covered(
            &manifest,
            temporary_start,
            temporary_end,
            Permissions::ReadWrite,
        )
        || !covered(&manifest, fault_start, fault_end, Permissions::ReadWrite)
        || !covered(
            &manifest,
            fatal,
            fatal.checked_add(1).ok_or("fatal address overflow")?,
            Permissions::ReadExecute,
        )
        || !covered(
            &manifest,
            sp,
            sp.checked_add(8).ok_or("stack address overflow")?,
            Permissions::ReadWrite,
        )
    {
        return Err(Error::Input("missing retained x86 activation resource"));
    }
    // Actual PAT slot 0 WB / slot 3 UC is a validated boot contract, not rewritten.
    let validated = transition::validate_display(
        &normal[..count],
        &arenas,
        &framebuffer[..usize::from(display.is_some())],
        0,
        3,
    )
    .map_err(Error::State)?;
    let constructor = if display.is_some() {
        Format::new_with_framebuffer
    } else if (validated.snapshot().pat >> 40) & 255 == 1 {
        Format::new_with_device_wc
    } else {
        Format::new
    };
    // transition validated effective WB MTRRs over every full Normal interval.
    // Bootstrap blocks preserve those exact intervals/permissions; devices and
    // scanout remain 4 KiB.
    let format = constructor(validated.snapshot())
        .map_err(|_| "unsupported x86 descriptor state")?
        .with_stable_ad()
        .with_static_blocks()
        .with_owned_blocks()
        .with_canonical_leaf_runs();
    if post_probe {
        for (start, end, permissions) in super::memory_probe::image_extents() {
            if !covered(&manifest, start, end, permissions) {
                return Err(Error::Input("missing x86 probe image resource"));
            }
        }
        if manifest.iter().any(|m| {
            m.virtual_range().start().get() <= 0x2000_0000
                && 0x2000_0000 < m.virtual_range().end().get()
        }) {
            return Err(Error::Input("x86 absent probe address is mapped"));
        }
    }
    Ok(Prepared {
        manifest,
        normal,
        count,
        arenas,
        framebuffer,
        format,
    })
}

impl Active {
    pub(super) fn check_probe(&self) -> Result<(), crate::memory_probe::ProbeError> {
        use crate::memory_probe::ProbeError;
        self._faults
            .verify_current()
            .map_err(|_| ProbeError::Restore(None))?;
        let actual = super::memory_probe::current_root();
        if actual != self.root {
            return Err(ProbeError::StateChanged);
        }
        self._tables
            .as_ref()
            .ok_or(ProbeError::StateChanged)?
            .inspect_roots(&[PhysAddr::new(actual)])
            .map_err(|_| ProbeError::StateChanged)?;
        Ok(())
    }
    pub(super) fn probe(
        &mut self,
        case: crate::memory_probe::PostCase,
    ) -> Result<super::memory_probe::Raw, crate::memory_probe::ProbeError> {
        self._faults.probe(case)
    }
}

#[cfg(not(test))]
#[path = "host_mapping.rs"]
pub(crate) mod host;

// The x86 page-table owner has no per-stage timing source.
pub(crate) fn mapping_profile_report() {}
