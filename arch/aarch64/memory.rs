//! One-shot EL1 takeover. No safe activation authority or mutable store escapes.
//!
//! Exact unsafe ceiling: 16, including exclusive admission and range TLBI.
//! Scoped reviews are recorded under ADR0099; owned changes live in mapping_owner.
//! Architectural basis: Arm DDI 0595 (2021-09-30), MMFR0, SCTLR, TCR and
//! TTBR0/1 entries; Cortex-X925 TRM 102807_0001_05, A.5.17 (MMFR3).
//! https://documentation-service.arm.com/static/6166bfbaac265639eac59049
//! https://documentation-service.arm.com/static/665741bb876c8d213b78610b
//! The observed boot-state SCTLR baseline is intentionally narrower than the encoder.
//! MMFR3 extensions are rejected, including implementations of TCR2/SCTLR2;
//! there is no speculative access to optional, potentially trapped controls.

use super::{
    paging::{Format, Snapshot},
    transition,
};
use crate::{
    boot_memory::{BootManifest, Image, MAP_CAPACITY},
    boot_store::{self, Store},
};
use aluminos_acpi::{AcpiMemoryRegion, SerialKind, SerialPort};
use aluminos_memory::{
    Manifest, Mapping, MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
    tables::{InspectionReport, VerifiedTables},
};
#[cfg(not(test))]
use aluminos_memory::tables::build;
use core::arch::asm;

// Observations use only the already-initialized runtime clock. Bootstrap
// extensions pass None; no timer is constructed or raw counter read added here.
#[cfg(not(test))]
type MappingProfileClock = super::time::CounterReader;
#[cfg(not(test))]
fn mapping_profile_start(clock: Option<&MappingProfileClock>) -> Option<u64> {
    clock.and_then(|clock| clock.now_ticks().ok())
}
#[cfg(not(test))]
fn mapping_profile_end(clock: Option<&MappingProfileClock>, stage: u8, started: Option<u64>) {
    if let (Some(clock), Some(started)) = (clock, started) {
        if let Ok(now) = clock.now_ticks() {
            mapping_phase(stage, now.wrapping_sub(started), clock.frequency());
        }
    }
}

#[path = "mapping_owner.rs"]
pub mod owned;
#[cfg(not(test))]
#[path = "shared_mapping.rs"]
pub(crate) mod shared;
#[path = "owned_ranges.rs"]
mod owned_ranges;

pub type Error = &'static str;

#[allow(dead_code)]
pub(crate) fn is_recoverable_table_growth(error: &Error) -> bool {
    crate::boot_store::is_recoverable_table_growth_msg(*error)
}

const DEVICE_VA: u64 = 0x1000_0000;
const TRANSITION_VA: u64 = 0x2000_0000;
const SCTLR_BASELINE: u64 = 0x30d0_199d;
type FinalTables = aluminos_memory::tables::OwnedTables<Store, Format, { boot_store::TABLE_PAGES }, MAP_CAPACITY>;
type TransitionTables = VerifiedTables<Store, Format, 8, 1>;

pub struct Active {
    // Each successfully mapped owner contributes at least one intention.
    // Match the Google profile's admitted working set instead of discarding
    // retired holes after128 entries and growing VA/page-table highwater.
    owned_ranges: owned_ranges::Arena<MAP_CAPACITY>,
    low_owned_ranges: owned_ranges::Arena<16>,
    display: Option<super::display::Resource>,
    display_claimed: bool,
    _final_tables: Option<FinalTables>,
    publication: boot_store::Publication,
    retained: &'static BootManifest,
    mapping_state: State,
    _transition_tables: TransitionTables,
    report: InspectionReport,
    roots: [u64; 2],
    probe_used: crate::memory_probe::ProbeSet,
}
impl Active {
    // The current page-table policy has no write-combining RAM mapping.
    pub fn contains_wc_ram(&self, _range: aluminos_memory::PhysRange, _hhdm: u64) -> bool { false }

    /// Numeric metadata promotion only; call after the authentic heap is ready.
    /// Retained boot intentions, hardware tables and journals stay unchanged.
    pub(crate) fn enable_memory_backed_metadata(&mut self)->Result<(),&'static str> {
        self._final_tables.as_mut().ok_or("mapping owner poisoned")?
            .enable_memory_backed_metadata().map_err(|_|"mapping metadata allocation")?;
        self.low_owned_ranges.enable_memory_backed()?;
        self.owned_ranges.enable_memory_backed()
    }

    pub(super) fn reserve_diagnostic_metadata(&mut self, homes: usize) -> Result<(), &'static str> {
        // Each worker can commit both ends of a reservation and leave alignment padding.
        self._final_tables.as_mut().ok_or("mapping owner poisoned")?
            .reserve_intentions(2 * homes).map_err(|_|"mapping intention capacity")?;
        self.owned_ranges.reserve_holes(2 * homes)
    }
    pub(crate) fn normal_physical_extent(&self,address:aluminos_memory::VirtAddr,bytes:u64)->Option<aluminos_memory::PhysAddr> {
        self._final_tables.as_ref()?.normal_physical_extent(address,bytes)
    }
    pub(crate) fn normal_physical(&self, address: aluminos_memory::VirtAddr) -> Option<aluminos_memory::PhysAddr> {
        self._final_tables.as_ref()?.normal_physical(address)
    }

    /// The immutable final manifest was inspected from actual TTBRs at takeover.
    /// No safe API can alter those mappings while this owner is retained.
    pub fn contains_normal_ram(&self, range: PhysRange, hhdm: u64) -> bool {
        crate::boot_memory::hhdm_ram_mapping(range, hhdm).is_some_and(|mapping| {
            self._final_tables
                .as_ref()
                .is_some_and(|tables| tables.covers(mapping))
        })
    }
    /// Lend the exclusively retained mapping once; copied metadata grants no access.
    pub fn claim_display(&mut self) -> Result<super::display::BootDisplay<'_>, &'static str> {
        if self._final_tables.is_none() {
            return Err("ARM mapping owner poisoned");
        }
        if self.display_claimed {
            return Err("display already claimed".into());
        }
        self.display.ok_or("no owned display")?;
        self.display_claimed = true;
        self.borrow_display()
    }
    /// Scoped exclusive presentation through the retained mapping. This remains
    /// usable after the one-shot external handle is dropped; no writer escapes.
    pub fn present_display(&mut self, frame: &aluminos_scene::Frame) -> Result<(), Error> {
        use aluminos_display::DisplayOutput;
        self.borrow_display()?.present(frame).map_err(|_| "display presentation failed")
    }
    /// Scoped display-class access; no mapping or writer can escape.
    pub(crate) fn with_display<R>(&mut self, operation: impl FnOnce(&mut dyn aluminos_display::Display) -> R) -> Result<R, Error> {
        Ok(operation(&mut self.borrow_display()?))
    }
    fn borrow_display(&mut self) -> Result<super::display::BootDisplay<'_>, Error> {
        if self._final_tables.is_none() { return Err("ARM mapping owner poisoned"); }
        let resource = self.display.ok_or("no owned display")?;
        // SAFETY: inspected retained mappings and exclusive mutable Active borrow
        // exclude all other writers/publication for the handle's entire lifetime.
        Ok(unsafe { super::display::BootDisplay::new(self, resource) })
    }

    /// Last successful fresh actual-root inspection (also refreshed on extension).
    /// A poisoned owner retains this historical report; it cannot claim display.
    pub fn report(&self) -> InspectionReport {
        self.report
    }
    /// Actual TTBR0/TTBR1 readback, in lower/upper order, without masking fields.
    pub fn roots(&self) -> [u64; 2] {
        self.roots
    }
}

// Small mutations must not evict translations for the entire OS/browser.
// All-ASID, all-level VA invalidation includes ancestor walk caches; no TTL hint.
// Larger transactions retain the established whole-regime fallback. The initial
// crossover is deliberately bounded at 16 pages and measured by the mapping matrix.
fn invalidate_mapping(range: VirtRange) {
    // SAFETY: called under the exclusive mapping owner and local masked EL1
    // boundary (sole PE or SharedMappings transaction). This
    // performs translation maintenance, never grants backing access. DSB orders
    // all preceding table writes, completion precedes any reuse or next phase.
    unsafe {
        asm!("dsb ishst", options(nostack,preserves_flags));
        if range.page_count() <= 16 {
            for page in 0..range.page_count() {
                let operand=(range.page(page).expect("validated range").get() >> 12) & ((1u64 << 44)-1);
                asm!("tlbi vaae1is, {}", in(reg) operand, options(nostack,preserves_flags));
            }
        } else {
            asm!("tlbi vmalle1is", options(nostack,preserves_flags));
        }
        asm!("dsb ish", "isb", options(nostack,preserves_flags));
    }
}

#[cfg(not(test))]
impl Active {
    pub(crate) fn tables_healthy(&self) -> bool {
        self._final_tables.as_ref().is_some_and(|tables| tables.is_healthy())
    }
    pub(crate) fn table_capacity(&self) -> usize {
        self._final_tables
            .as_ref()
            .map_or(boot_store::TABLE_PAGES, |tables| tables.capacity())
    }
    pub(crate) fn table_headroom(&self) -> usize {
        self.table_capacity().saturating_sub(self.report.table_pages)
    }
    pub(crate) fn extent_count(&self) -> usize {
        self._final_tables.as_ref().map_or(0, |tables| tables.extent_count())
    }
    pub(crate) fn extent_capacity(&self) -> usize {
        self._final_tables.as_ref().map_or(0, |tables| {
            tables
                .extent_capacity()
                .min(tables.store_extent_capacity())
                .min(self.publication.extent_capacity())
        })
    }
    fn poison_tables(&mut self) {
        // Never drop OwnedTables (and its heap metadata) under Boundary.
        if let Some(tables) = self._final_tables.take() {
            core::mem::forget(tables);
        }
    }
    pub(crate) fn swap_extent_buffers(
        &mut self,
        buffers: boot_store::PreparedExtentBuffers,
    ) -> Result<boot_store::PreparedExtentBuffers, (&'static str, boot_store::PreparedExtentBuffers)> {
        if !self.tables_healthy() {
            return Err(("ARM mapping owner poisoned", buffers));
        }
        let Some(tables) = self._final_tables.as_mut() else {
            return Err(("ARM mapping owner poisoned", buffers));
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
                    "ARM store extent buffer swap",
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
    ) -> Result<usize, (&'static str, Option<boot_store::PreparedTableChunk>)> {
        if !self.tables_healthy() {
            return Err(("ARM mapping owner poisoned", Some(chunk)));
        }
        if self.extent_count() >= self.extent_capacity() {
            return Err(("ARM table extent capacity full", Some(chunk)));
        }
        let pub_extent = chunk.publication_extent();
        let lease = chunk.detach_lease();
        let Some(tables) = self._final_tables.as_mut() else {
            chunk.reattach_lease(lease);
            return Err(("ARM mapping owner poisoned", Some(chunk)));
        };
        let new_cap = match tables.attach_extent(chunk) {
            Ok(cap) => {
                lease.commit_permanent();
                cap
            }
            Err(_) => {
                if !tables.is_healthy() {
                    lease.commit_permanent();
                    self.poison_tables();
                    return Err(("ARM table extent attach failed", None));
                }
                let recovered =
                    boot_store::PreparedTableChunk::from_publication_and_lease(pub_extent, lease);
                return Err(("ARM table extent attach failed", Some(recovered)));
            }
        };
        if self.publication.attach_extent(pub_extent).is_err() {
            self.poison_tables();
            return Err(("ARM publication extent attach failed; owner poisoned", None));
        }
        Ok(new_cap)
    }
    /// Add bounded RW/NX pages without replacing any existing mapping.
    /// Returns the fresh post-publication report. Preflight failures retain the
    /// exact owner; failures after staging poison this owner permanently.
    ///
    /// # Safety
    /// Sole PE at nontrapping EL1, DAIF fully masked, stable higher-EL/stage-2
    /// controls, coherent Inner Shareable WB table memory, no concurrent table or
    /// control access. All takeover ownership/retention obligations still hold.
    /// Caller authenticates new backing: retain/consume owned Pages and forbid
    /// existing slice access before lending a RAM alias; for Device exclude ALL
    /// RAM including unmapped RAM and authenticate the MMIO resource. Preserve
    /// physical cache compatibility of every surviving alias. No SMP/IRQ users.
    /// Perform extensions before lending long-lived display borrows.
    /// On a publication error keep all backing permanent and halt/fail closed.
    #[inline(never)]
    pub unsafe fn extend_mapping(
        &mut self,
        mapping: Mapping,
    ) -> Result<InspectionReport, &'static str> {
        if owned::overlaps_window(mapping.virtual_range()) {
            return Err("extension overlaps reserved owned-view window");
        }
        // SAFETY: identical caller contract; only the affine owned path may use
        // the separately reserved virtual window.
        unsafe { self.extend_mapping_inner::<{ boot_store::EXTENSION_WRITES }>(mapping, None) }
    }
    #[inline(never)]
    unsafe fn extend_mapping_inner<const W: usize>(
        &mut self,
        mapping: Mapping,
        profile_clock: Option<&MappingProfileClock>,
    ) -> Result<InspectionReport, &'static str> {
        if self._final_tables.is_none() {
            return Err("ARM mapping owner poisoned");
        }
        if mapping.kind() == MemoryKind::DeviceWriteCombining {
            return Err("ARM WC device mapping unsupported".into());
        }
        boot_store::extension_allowed_bounded::<W>(&self.retained, mapping)?;
        let before = capture_runtime(self.mapping_state);
        if !before.same_controls(self.mapping_state) || before.daif != 0x3c0 {
            return Err("ARM extension controls/root changed");
        }
        format_display(before, self.display.is_some())?;
        let tables = self._final_tables.as_mut().ok_or("ARM mapping owner poisoned")?;
        let allocated = tables.report().table_pages;
        let started = mapping_profile_start(profile_clock);
        let plan = tables.prepare_extension::<W>(mapping).map_err(|error| {
            crate::browser_guest::native_failure(format_args!("ARM incremental preflight error={error:?} tables={allocated}"));
            if matches!(error, aluminos_memory::tables::TableError::Capacity) {
                "ARM extension preflight capacity"
            } else {
                "ARM extension preflight rejected"
            }
        })?;
        mapping_profile_end(profile_clock, 1, started);
        let started = mapping_profile_start(profile_clock);
        // SAFETY: admitted concrete immutable Format/private arena; exclusive
        // table owner and locally masked PE. Callback writes only the exact listed reachable entries. New table
        // contents are initialized/read back before this ordered publication.
        let published = unsafe { plan.publish(|writes| {
            asm!("dsb ishst", options(nostack, preserves_flags));
            let result = self.publication.publish_bounded::<W>(writes, allocated);
            invalidate_mapping(mapping.virtual_range());
            result
        }) };
        mapping_profile_end(profile_clock, 2, started);
        let report = match published {
            Ok(report) => report,
            Err(_) => { self.poison_tables(); return Err("ARM extension publication failed; owner poisoned"); }
        };
        let after = capture_runtime(self.mapping_state);
        let started = mapping_profile_start(profile_clock);
        let valid = after.same_controls(before) && after.roots == self.roots
            && format_display(after, self.display.is_some()).is_ok()
            && self._final_tables.as_ref().is_some_and(|tables|
                tables.check_root_addresses(&after.roots.map(PhysAddr::new)).is_ok());
        mapping_profile_end(profile_clock, 3, started);
        if !valid { self.poison_tables(); return Err("ARM post-extension controls/root changed; owner poisoned"); }
        self.report = report;
        self.roots = after.roots;
        Ok(report)
    }

}

#[derive(Clone, Copy)]
pub(super) struct State {
    el: u64,
    mmfr0: u64,
    mmfr3: u64,
    tcr: u64,
    sctlr: u64,
    mair: u64,
    pub(super) roots: [u64; 2],
    sp: u64,
    vbar: u64,
    daif: u64,
}
pub(super) fn capture() -> State { capture_with_identity(None) }
/// The admitted PE has immutable CPU feature identity. KVM traps ID reads;
/// repeat only mutable controls in the runtime. Boot/fault diagnostics retain a
/// full capture. No CPU migration, hotplug, or EL2 feature reconfiguration is
/// permitted by the platform ownership contract.
pub(super) fn capture_runtime(admitted: State) -> State {
    capture_with_identity(Some(admitted))
}
fn capture_with_identity(admitted: Option<State>) -> State {
    let (el, mmfr0, mmfr3, tcr, sctlr, mair, lower, upper, sp, vbar, daif);
    // SAFETY: nontrapping EL1, stable admitted PE. Feature identity was captured at
    // admission; mutable controls/root/vector/mask/SP are always read afresh.
    // No nomem: observations must not float across publication.
    unsafe {
        if let Some(state) = admitted {
            mmfr0=state.mmfr0; mmfr3=state.mmfr3;
        } else {
            asm!("mrs {}, id_aa64mmfr0_el1", "mrs {}, S3_0_C0_C7_3",
                out(reg) mmfr0, out(reg) mmfr3, options(nostack,preserves_flags));
        }
        asm!(
            "mrs {el}, CurrentEL", "mrs {tcr}, tcr_el1",
            "mrs {sctlr}, sctlr_el1", "mrs {mair}, mair_el1",
            "mrs {lower}, ttbr0_el1", "mrs {upper}, ttbr1_el1",
            "mov {sp}, sp", "mrs {vbar}, vbar_el1", "mrs {daif}, daif",
            el=out(reg) el, tcr=out(reg) tcr, sctlr=out(reg) sctlr, mair=out(reg) mair,
            lower=out(reg) lower, upper=out(reg) upper, sp=out(reg) sp,
            vbar=out(reg) vbar, daif=out(reg) daif,
            options(nostack, preserves_flags),
        );
    }
    State { el, mmfr0, mmfr3, tcr, sctlr, mair, roots:[lower,upper], sp, vbar, daif }
}

impl State {
    pub(super) fn same_controls(self, other: Self) -> bool {
        self.el == other.el
            && self.mmfr0 == other.mmfr0
            && self.mmfr3 == other.mmfr3
            && self.tcr == other.tcr
            && self.sctlr == other.sctlr
            && self.mair == other.mair
            && self.roots == other.roots
            && self.vbar == other.vbar
            && self.daif == other.daif
            && self.sp & 15 == 0
            && other.sp & 15 == 0
    }
}
impl Active {
    pub(super) fn begin_probe(&mut self, case: crate::memory_probe::PostCase) -> Result<State, crate::memory_probe::ProbeError> {
        use crate::memory_probe::ProbeError;
        self.probe_used.claim(case)?;
        let state = capture();
        if !state.same_controls(self.mapping_state) || state.daif != 0x3c0 || format_display(state, self.display.is_some()).is_err() {
            return Err(ProbeError::StateChanged);
        }
        self._final_tables
            .as_ref()
            .ok_or(ProbeError::StateChanged)?
            .inspect_roots(&state.roots.map(PhysAddr::new))
            .map_err(|_| ProbeError::StateChanged)?;
        Ok(state)
    }
    pub(super) fn end_probe(&self, before: State) -> Result<(), crate::memory_probe::ProbeError> {
        use crate::memory_probe::ProbeError;
        let state = capture();
        if !state.same_controls(before) {
            return Err(ProbeError::Restore(None));
        }
        self._final_tables
            .as_ref()
            .ok_or(ProbeError::StateChanged)?
            .inspect_roots(&state.roots.map(PhysAddr::new))
            .map_err(|_| ProbeError::StateChanged)?;
        Ok(())
    }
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

fn format(s: State) -> Result<Format, &'static str> {
    format_display(s, false)
}
fn format_display(s: State, display: bool) -> Result<Format, &'static str> {
    // Baseline has M/C/I set, WXN/EE/E0E/BT*/EnIA/EnIB/EnDA/EnDB/NMI clear.
    // Equality rejects unknown controls as well as known unsupported states.
    if s.el != 4 || s.sctlr != SCTLR_BASELINE || s.mmfr3 != 0 {
        return Err("ARM unsupported EL/SCTLR/extended controls");
    }
    let ips = (s.tcr >> 32) & 7;
    let implemented = s.mmfr0 & 15;
    let granule = (s.mmfr0 >> 28) & 15;
    let asid = (s.mmfr0 >> 4) & 15;
    if ips > 5 || implemented > 6 || ips > implemented || granule > 1 || !matches!(asid, 0 | 2) {
        return Err("ARM unsupported physical width/granule/ASID feature");
    }
    let bits = [32u8, 36, 40, 42, 44, 48][ips as usize];
    let mask = ((1u64 << bits) - 1) & !4095;
    if s.roots.iter().any(|root| root & !mask != 0) {
        return Err("ARM incoming TTBR has ASID/CnP/low bits or exceeds IPS");
    }
    // No attributes or geometry are rewritten. Slot 2 was set by legacy UART
    // construction; slot 0 is the inherited image/HHDM Normal WB attribute.
    let constructor = if display {
        Format::new_with_framebuffer
    } else {
        Format::new
    };
    constructor(Snapshot {
        physical_bits: bits,
        mair: s.mair,
        normal_slot: 0,
        device_slot: 2,
        tcr: s.tcr,
        sctlr: s.sctlr,
    })
    .map_err(|_| "ARM incompatible TCR/MAIR baseline")
}

// Check contiguous image coverage, exact linear PA identity and optional access.
fn image_span(
    manifest: &BootManifest,
    image: Image,
    start: u64,
    end: u64,
    permissions: Option<Permissions>,
) -> Result<PhysRange, &'static str> {
    let physical = image
        .physical_range(start, end)
        .ok_or("ARM extent outside image")?;
    let mut cursor = start;
    while cursor < end {
        let m = manifest
            .iter()
            .find(|m| m.virtual_range().contains(VirtAddr::new(cursor)))
            .ok_or("ARM image extent missing from manifest")?;
        let pa = m
            .physical_range()
            .start()
            .get()
            .checked_add(cursor - m.virtual_range().start().get());
        if m.kind() != MemoryKind::Normal
            || pa != physical.start().get().checked_add(cursor - start)
            || permissions.is_some_and(|p| m.permissions() != p)
        {
            return Err("ARM image identity/access mismatch");
        }
        cursor = end.min(m.virtual_range().end().get());
    }
    Ok(physical)
}
fn stack(manifest: &BootManifest, sp: u64) -> Result<(), &'static str> {
    if sp & 15 != 0 || sp >> 48 != 0xffff {
        return Err("ARM invalid high SP");
    }
    // SP can be at the exclusive top. Full live-stack extent and old PA identity
    // remain caller obligations: a numeric SP sample cannot prove either.
    if !manifest.iter().any(|m| {
        m.virtual_range().contains(VirtAddr::new(sp - 1))
            && m.kind() == MemoryKind::Normal
            && m.permissions() == Permissions::ReadWrite
    }) {
        return Err("ARM stack absent from writable retained RAM");
    }
    Ok(())
}
fn add_uart(manifest: &mut BootManifest, port: SerialPort) -> Result<(), &'static str> {
    if port.kind != SerialKind::Pl011
        || port.register_bit_width != 32
        || port.register_bit_offset != 0
        || !matches!(port.access_size, 0 | 3)
    {
        return Err("ARM unsupported UART GAS");
    }
    let page = port
        .validate_mmio_page(
            manifest
                .iter()
                .filter(|m| m.kind() == MemoryKind::Normal)
                .map(|m| AcpiMemoryRegion {
                    start: m.physical_range().start().get(),
                    length: m.physical_range().end().get() - m.physical_range().start().get(),
                }),
        )
        .map_err(|_| "ARM invalid UART MMIO or RAM overlap")?;
    manifest
        .insert(
            Mapping::new(
                VirtRange::new(VirtAddr::new(DEVICE_VA), 4096).map_err(|_| "ARM UART VA")?,
                PhysRange::new(PhysAddr::new(page.physical()), 4096).map_err(|_| "ARM UART PA")?,
                Permissions::ReadWrite,
                MemoryKind::Device,
            )
            .map_err(|_| "ARM UART mapping")?,
        )
        .map_err(|_| "ARM UART manifest conflict")
}

pub(super) struct Prepared {
    pub(super) before: State,
    pub(super) encoder: Format,
    pub(super) manifest: BootManifest,
    temporary: Manifest<1>,
    low_entry: u64,
    low_vectors: u64,
    vectors: u64,
}
// Shared production input validation, with no arena acquisition or activation.
#[cfg(not(test))]
fn prepare_display(
    mut manifest: BootManifest,
    image: Image,
    port: SerialPort,
    display: Option<aluminos_display::ValidatedBootDisplay>,
    post_probe: bool,
) -> Result<Prepared, &'static str> {
    check_display(&manifest, display)?;
    let before = capture();
    let encoder = format_display(before, display.is_some())?;
    stack(&manifest, before.sp)?;
    if image.virtual_start >> 48 != 0xffff
        || image.virtual_end <= image.virtual_start
        || manifest.iter().any(|m| {
            m.virtual_range().start().get() >> 48 != 0xffff
                || (m.virtual_range().end().get() - 1) >> 48 != 0xffff
        })
    {
        return Err("ARM final input must contain only retained high mappings");
    }
    image_span(
        &manifest,
        image,
        image.virtual_start,
        image.virtual_end,
        None,
    )?;
    if post_probe {
        for (start, end, permission) in super::memory_probe::image_extents() {
            image_span(&manifest, image, start, end, Some(permission))?;
        }
    }
    let (start, end, entry, vectors) = {
        // Address-only linked symbols, no references or dereferences.
        (
            core::ptr::addr_of!(transition::__aluminos_transition_start) as u64,
            core::ptr::addr_of!(transition::__aluminos_transition_end) as u64,
            core::ptr::addr_of!(transition::__aluminos_transition_low_entry) as u64,
            core::ptr::addr_of!(transition::__aluminos_transition_vectors) as u64,
        )
    };
    let code = image_span(&manifest, image, start, end, Some(Permissions::ReadExecute))?;
    if entry < start
        || entry >= end
        || vectors < start
        || vectors & 2047 != 0
        || vectors.checked_add(2048).is_none_or(|v| v > end)
    {
        return Err("ARM invalid linked transition symbols");
    }
    let temporary_va = VirtRange::new(VirtAddr::new(TRANSITION_VA), end - start)
        .map_err(|_| "ARM invalid transition alias")?;
    let low_entry = TRANSITION_VA
        .checked_add(entry - start)
        .ok_or("ARM alias overflow")?;
    let low_vectors = TRANSITION_VA
        .checked_add(vectors - start)
        .ok_or("ARM vector overflow")?;
    // Whole-image coverage includes both all-code continuation and static data;
    // additionally check this Rust entry is RX rather than trusting image presence.
    let pc = takeover as *const () as u64 & !4095;
    image_span(
        &manifest,
        image,
        pc,
        pc.checked_add(4096).ok_or("ARM code overflow")?,
        Some(Permissions::ReadExecute),
    )?;
    let (a, b) = boot_store::arena_virtual_extent();
    let final_arena = image_span(&manifest, image, a, b, Some(Permissions::ReadWrite))?;
    let (a, b) = boot_store::transition_virtual_extent();
    let temp_arena = image_span(&manifest, image, a, b, Some(Permissions::ReadWrite))?;
    if final_arena.overlaps(temp_arena)
        || final_arena.overlaps(code)
        || temp_arena.overlaps(code)
        || before.roots.iter().any(|r| {
            final_arena.contains(PhysAddr::new(*r)) || temp_arena.contains(PhysAddr::new(*r))
        })
    {
        return Err("ARM table arenas overlap live roots/code");
    }
    add_uart(&mut manifest, port)?;
    // Insertion of the RX alias into a separate manifest is safe only because
    // high code is RX and the FINAL manifest already forbids writable physical
    // aliases of it. Final lower space consists of precisely the UART page.
    let mut temporary = Manifest::<1>::new();
    temporary
        .insert(
            Mapping::new(
                temporary_va,
                code,
                Permissions::ReadExecute,
                MemoryKind::Normal,
            )
            .map_err(|_| "ARM transition mapping")?,
        )
        .map_err(|_| "ARM transition manifest")?;
    Ok(Prepared {
        before,
        encoder,
        manifest,
        temporary,
        low_entry,
        low_vectors,
        vectors,
    })
}

/// Replace both roots once, leaving DAIF masked and image-owned fatal vectors.
/// Errors are bounded diagnostics; an error after the switch does not undo it.
///
/// # Safety
/// Caller establishes TRANSITION.md's sole-PE, stable higher-EL/stage-2/VMID,
/// nontrapping register/maintenance access, coherent RAM and no-debugger contract.
/// Image is the authentic live linear image; inherited surviving aliases have
/// compatible Normal WB/Inner Shareable attributes. Both static arenas are unused
/// and disjoint from inherited tables, executable pages and the entire stack.
/// The manifest retains the ENTIRE live stack (including builder frames), code,
/// caller continuation, image globals, boot and ACPI/uACPI graph at unchanged
/// VA/PA. Firmware reservations must come from the checked retained allowlist;
/// absence of such evidence is not an empty reservation set. SP/image spot checks
/// below cannot derive firmware provenance or the full stack from this API.
/// Caller already owns/validated SPCR against ALL RAM, created its sole UART
/// handle at DEVICE_VA with the legacy mapper, and never invokes that mapper or
/// dereferences discarded lower pointers again. No allocation, IRQ or SMP work
/// may occur; do not unmask interrupts without a permanent vector policy.
#[cfg(not(test))]
pub unsafe fn takeover(
    manifest: BootManifest,
    image: Image,
    port: Option<aluminos_acpi::SerialPort>,
    display: Option<aluminos_display::ValidatedBootDisplay>,
    probe: Option<(crate::memory_probe::PreCase, &mut crate::board::Console)>,
    post_probe: bool,
) -> Result<Active, &'static str> {
    let port = port.ok_or("PL011 console required")?;
    let Prepared {
        before,
        encoder,
        manifest,
        temporary,
        low_entry,
        low_vectors,
        vectors,
    } = prepare_display(manifest, image, port, display, post_probe)?;
    let display_resource = display
        .map(|d| super::display::Resource::prepare(d, before.mair))
        .transpose()?;
    // SAFETY: checked full-span image mappings plus caller's authentic identity,
    // retention/coherency/exclusivity obligations. Tokens are consumed immediately.
    let mut store =
        unsafe { boot_store::take(image.physical, image.virtual_start, image.virtual_end) }
            .map_err(|_| "ARM final store acquisition")?;
    if let Some((case, console)) = probe {
        let id = case.id();
        crate::memory_probe::begin(console, crate::BOOT_ARCH_NAME, id).map_err(|_| "probe logging")?;
        let evidence = super::memory_probe::reject_before_activation(case, &mut store, encoder.with_static_blocks().with_owned_blocks(), manifest.clone())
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
    // Immutable bootstrap Normal RAM/image leaves keep their exact RW/RO/RX
    // permissions. This is the ARM platform policy, independent of applications.
    // The transition and all owned mutations stay 4 KiB.
    let final_encoder = encoder.with_static_blocks().with_owned_blocks();
    let final_encoder = final_encoder.with_canonical_leaf_runs();
    let final_tables =
        build::<_, _, { boot_store::TABLE_PAGES }, MAP_CAPACITY>(store, final_encoder, manifest)
            .and_then(|t| t.verify())
            .map_err(|e| match e {
                aluminos_memory::tables::TableError::Capacity => "ARM final build/verification capacity",
                aluminos_memory::tables::TableError::Geometry => "ARM final build/verification geometry",
                aluminos_memory::tables::TableError::Mismatch => "ARM final build/verification mismatch",
                _ => "ARM final build/verification",
            })?;
    let store = unsafe {
        boot_store::take_transition(image.physical, image.virtual_start, image.virtual_end)
    }
    .map_err(|_| "ARM transition store acquisition")?;
    let transition_tables = build::<_, _, 8, 1>(store, encoder, temporary)
        .and_then(|t| t.verify())
        .map_err(|_| "ARM transition build/verification")?;
    let root = |index| {
        final_tables
            .root_physical_address(index)
            .map(|p| p.get())
            .map_err(|_| "ARM final root identity")
    };
    let roots = [root(0)?, root(1)?];
    let temporary_root = transition_tables
        .root_physical_address(0)
        .map_err(|_| "ARM temporary root identity")?
        .get();
    // Generic verification proves empty upper manifest coverage AND all allocated
    // pages reachable. Root 1 is a real owned all-invalid page, not literal zero.
    let empty = transition_tables
        .root_physical_address(1)
        .map_err(|_| "ARM empty root identity")?
        .get();
    // SAFETY: verified immutable disjoint owners, exact symbol-derived aliases,
    // validated controls, retained high image/stack and caller's full contract.
    // Only audited assembly runs low; no Rust frame or high data access occurs.
    unsafe {
        transition::switch_roots(
            empty,
            temporary_root,
            roots[1],
            roots[0],
            low_entry,
            low_vectors,
        );
    }
    let after = capture();
    if after.el != before.el
        || after.mmfr0 != before.mmfr0
        || after.mmfr3 != before.mmfr3
        || after.tcr != before.tcr
        || after.sctlr != before.sctlr
        || after.mair != before.mair
        || after.vbar != vectors
        || after.daif != (before.daif | 0x3c0)
        || after.roots != roots
    {
        return Err("ARM post-switch register mismatch");
    }
    let report = final_tables
        .inspect_roots(&after.roots.map(PhysAddr::new))
        .map_err(|_| "ARM post-switch actual-root inspection")?;
    // SAFETY: Store is the one-shot private permanent contiguous arena; Format
    // is immutable and rejects HA/HD. The sole PE retains masked publication,
    // no aliases escape, and every future write uses the owned transaction API.
    let final_tables = unsafe { FinalTables::admit(final_tables) }
        .map_err(|_| "ARM exclusive table admission")?;
    Ok(Active {
        owned_ranges: owned_ranges::Arena::new(owned::WINDOW_START, owned::WINDOW_END),
        low_owned_ranges: owned_ranges::Arena::new(owned::LOW_WINDOW_START, DEVICE_VA),
        display: display_resource,
        display_claimed: false,
        _final_tables: Some(final_tables),
        publication,
        retained,
        mapping_state: after,
        _transition_tables: transition_tables,
        report,
        roots: after.roots,
        probe_used: crate::memory_probe::ProbeSet::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn baseline() -> State {
        State {
            el: 4,
            mmfr0: 0x2100022200101122,
            mmfr3: 0,
            tcr: 0x2b5103510,
            sctlr: SCTLR_BASELINE,
            mair: 0xff,
            roots: [0x5fa50000, 0x5fa4f000],
            sp: 0xffff00005fa60df0,
            vbar: 0,
            daif: 0,
        }
    }
    #[test]
    fn audited_geometry_and_fail_closed_controls() {
        assert!(format(baseline()).is_ok());
        for bit in 0..64 {
            let mut s = baseline();
            s.tcr ^= 1 << bit;
            // IPS 40 -> 32 is compatible with these physical roots and MMFR0.
            if bit != 33 {
                assert!(format(s).is_err(), "TCR bit {bit}");
            }
            let mut s = baseline();
            s.sctlr ^= 1 << bit;
            assert!(format(s).is_err(), "SCTLR bit {bit}");
        }
        for bit in 0..64 {
            let mut s = baseline();
            s.mmfr3 = 1 << bit;
            assert!(format(s).is_err());
        }
        for root in 0..2 {
            for bit in (0..12).chain(40..64) {
                let mut s = baseline();
                s.roots[root] |= 1 << bit;
                assert!(format(s).is_err(), "TTBR{root} bit {bit}");
            }
        }
        for mmfr0 in [0x2100022200101121, 0x21000222f0101122, 0x2100022200101132] {
            let mut s = baseline();
            s.mmfr0 = mmfr0;
            assert!(format(s).is_err());
        }
        let mut s = baseline();
        s.mair |= 0xff << 16;
        assert!(format(s).is_err());
    }
    fn mapping(va: u64, pa: u64, p: Permissions) -> Mapping {
        Mapping::new(
            VirtRange::new(VirtAddr::new(va), 4096).unwrap(),
            PhysRange::new(PhysAddr::new(pa), 4096).unwrap(),
            p,
            MemoryKind::Normal,
        )
        .unwrap()
    }
    #[test]
    fn image_checks_gaps_identity_and_permissions() {
        let image = Image {
            physical: 0x400000,
            virtual_start: 0xffffffff80000000,
            virtual_end: 0xffffffff80002000,
        };
        let mut m = BootManifest::new();
        m.insert(mapping(
            image.virtual_start,
            image.physical,
            Permissions::ReadExecute,
        ))
        .unwrap();
        assert!(image_span(&m, image, image.virtual_start, image.virtual_end, None).is_err());
        m.insert(mapping(
            image.virtual_start + 4096,
            image.physical + 4096,
            Permissions::ReadWrite,
        ))
        .unwrap();
        assert!(image_span(&m, image, image.virtual_start, image.virtual_end, None).is_ok());
        assert!(
            image_span(
                &m,
                image,
                image.virtual_start,
                image.virtual_end,
                Some(Permissions::ReadExecute)
            )
            .is_err()
        );
        let wrong = Image {
            physical: image.physical + 4096,
            ..image
        };
        assert!(image_span(&m, wrong, image.virtual_start, image.virtual_end, None).is_err());
        assert!(stack(&m, image.virtual_end).is_ok());
        assert!(stack(&m, image.virtual_start + 4096).is_err());
        assert!(stack(&m, image.virtual_end - 1).is_err());
    }
    #[test]
    fn uart_rejects_ram_overlap_and_bad_gas() {
        let port = SerialPort {
            kind: SerialKind::Pl011,
            base: 0x9000000,
            address_space: aluminos_acpi::AddressSpace::SystemMemory,
            register_bit_width: 32,
            register_bit_offset: 0,
            access_size: 3,
        };
        let mut m = BootManifest::new();
        m.insert(mapping(
            0xffff000009000000,
            port.base,
            Permissions::ReadWrite,
        ))
        .unwrap();
        assert!(add_uart(&mut m, port).is_err());
        assert!(
            add_uart(
                &mut BootManifest::new(),
                SerialPort {
                    base: port.base + 1,
                    ..port
                }
            )
            .is_err()
        );
        assert!(
            add_uart(
                &mut BootManifest::new(),
                SerialPort {
                    address_space: aluminos_acpi::AddressSpace::SystemIo,
                    ..port
                }
            )
            .is_err()
        );
        let mut m = BootManifest::new();
        add_uart(&mut m, port).unwrap();
        let uart = m.iter().next().unwrap();
        assert_eq!(uart.virtual_range().start().get(), DEVICE_VA);
        assert_eq!(uart.kind(), MemoryKind::Device);
        assert_eq!(uart.permissions(), Permissions::ReadWrite);
    }
}

/// Immutable handoff to secondary CPUs; source owners remain permanently retained.
/// No mapping mutation is permitted until every joining CPU acknowledges entry.
#[derive(Clone, Copy)]
pub(crate) struct SecondaryBoot {
    expected: State,
    empty: u64,
    temporary: u64,
    low_entry: u64,
    low_vectors: u64,
    retained: &'static BootManifest,
}
impl Active {
    pub(crate) fn secondary_boot(&self) -> Result<SecondaryBoot, Error> {
        if self._final_tables.is_none() { return Err("poisoned secondary roots"); }
        let start = core::ptr::addr_of!(transition::__aluminos_transition_start) as u64;
        Ok(SecondaryBoot {
            expected: self.mapping_state,
            empty: self._transition_tables.root_physical_address(1).map_err(|_| "empty root")?.get(),
            temporary: self._transition_tables.root_physical_address(0).map_err(|_| "temporary root")?.get(),
            low_entry: TRANSITION_VA + core::ptr::addr_of!(transition::__aluminos_transition_low_entry) as u64 - start,
            low_vectors: TRANSITION_VA + core::ptr::addr_of!(transition::__aluminos_transition_vectors) as u64 - start,
            retained: self.retained,
        })
    }
}
impl SecondaryBoot {
    /// # Safety
    /// Authentic Limine AP, image-owned stack and enabled SIMD, IRQs masked.
    /// CPU0 published this immutable handoff and freezes all table mutation.
    /// Old boot memory and every table/image backing remain permanently retained.
    pub(crate) unsafe fn enter(self) -> Result<(), Error> {
        let before = capture();
        format(before)?;
        stack(self.retained, before.sp)?;
        let e = self.expected;
        if before.el != e.el || before.mmfr0 != e.mmfr0 || before.mmfr3 != e.mmfr3
            || before.tcr != e.tcr || before.sctlr != e.sctlr || before.mair != e.mair
            || before.daif != 0x3c0 { return Err("secondary controls differ"); }
        // SAFETY: same immutable verified transition/empty trees as BSP. Each PE
        // changes only its own roots; broadcast invalidations do not mutate any
        // other PE's tables. All peers retain their roots and executable aliases.
        unsafe { transition::switch_roots(self.empty, self.temporary, e.roots[1],
            e.roots[0], self.low_entry, self.low_vectors); }
        let after = capture();
        if !after.same_controls(e) { return Err("secondary root readback"); }
        Ok(())
    }
}

#[cfg(not(test))]
#[path = "host_mapping.rs"]
pub(crate) mod host;

#[cfg(not(test))]
use core::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(test))]
static MAPPING_PHASE_TOTAL:[AtomicU64;4]=[const {AtomicU64::new(0)};4];
#[cfg(not(test))]
static MAPPING_PHASE_COUNT:[AtomicU64;4]=[const {AtomicU64::new(0)};4];
#[cfg(not(test))]
pub(crate) fn mapping_profile_report() {
    for stage in 0..4 {
        crate::browser_guest::native_failure(format_args!("mapping-profile stage={stage} count={} total-ns={}",
            MAPPING_PHASE_COUNT[stage].load(Ordering::Relaxed), MAPPING_PHASE_TOTAL[stage].load(Ordering::Relaxed)));
    }
}
/// Read-only timing observations from the authenticated ARM timer owner.
#[cfg(not(test))]
fn mapping_phase(stage:u8,ticks:u64,hz:u64) {

    let index=usize::from(stage);
    if index>=MAPPING_PHASE_TOTAL.len() || hz==0 {return;}
    let ns=(u128::from(ticks)*1_000_000_000/u128::from(hz)).min(u128::from(u64::MAX)) as u64;
    let total=MAPPING_PHASE_TOTAL[index].fetch_add(ns,Ordering::Relaxed)+ns;
    let count=MAPPING_PHASE_COUNT[index].fetch_add(1,Ordering::Relaxed)+1;
    if crate::browser_diagnostics::verbose_diagnostics() && !crate::browser_diagnostics::measuring_memory() && count%64==0 {
        crate::browser_guest::native_failure(format_args!("mapping-phase stage={stage} count={count} total-ns={total} last-ns={ns}"));
    }
}
