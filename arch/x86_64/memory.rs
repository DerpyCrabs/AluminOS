//! x86 integration of the shared builder with trusted retained boot resources.
use super::{
    faults,
    paging::Format,
    transition::{self, cache::Range},
};
use crate::{
    boot_memory::{BootManifest, Image, MAP_CAPACITY},
    boot_store::{self, Store, TABLE_PAGES},
};
use aluminos_memory::{
    MemoryKind, Permissions, PhysAddr,
    tables::{InspectionReport, VerifiedTables, build},
};

pub enum Error {
    Input(&'static str),
    State(transition::Error),
}
impl core::fmt::Debug for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Input(message) => f.write_str(message),
            Self::State(error) => core::fmt::Debug::fmt(error, f),
        }
    }
}
impl From<&'static str> for Error {
    fn from(message: &'static str) -> Self {
        Self::Input(message)
    }
}
pub struct Active {
    display: Option<super::display::Resource>,
    display_claimed: bool,
    _tables: VerifiedTables<Store, Format, TABLE_PAGES, MAP_CAPACITY>,
    _faults: faults::Installed,
    report: InspectionReport,
    root: u64,
}
impl Active {
    /// The immutable final manifest was inspected from actual CR3 at takeover.
    /// No safe API can alter those mappings while this owner is retained.
    pub fn contains_normal_ram(&self, range: aluminos_memory::PhysRange, hhdm: u64) -> bool {
        crate::boot_memory::hhdm_ram_mapping(range, hhdm)
            .is_some_and(|mapping| self._tables.covers(mapping))
    }
    /// Lend the exclusively retained mapping once; copied metadata grants no access.
    pub fn claim_display(&mut self) -> Result<super::display::BootDisplay<'_>, Error> {
        if self.display_claimed { return Err("display already claimed".into()); }
        let resource = self.display.ok_or("no owned display")?;
        self.display_claimed = true;
        // SAFETY: successful takeover inspected the actual roots and retains their
        // owner. The one-shot claim and mutable borrow exclude another writer.
        Ok(unsafe { super::display::BootDisplay::new(self, resource) })
    }

    pub fn report(&self) -> InspectionReport {
        self.report
    }
    pub fn roots(&self) -> [u64; 2] {
        [self.root, 0]
    }
}
fn check_display(manifest: &BootManifest, display: Option<aluminos_display::ValidatedBootDisplay>)
    -> Result<(), &'static str> {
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
    if found != expected.is_some() { return Err("framebuffer resource missing from manifest"); }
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
    port: aluminos_acpi::SerialPort,
) -> Result<Active, Error> {
    // SAFETY: forwards the unchanged takeover contract with no display resource.
    unsafe { takeover_inner(manifest, image, port, None) }
}

/// Take ownership of a validated boot framebuffer as well as the retained image.
/// # Safety
/// All `takeover` obligations apply. The display must describe the authentic
/// exclusively owned loader framebuffer reservation, with no surviving writer or
/// conflicting inherited alias. Its page mapping must already be in the manifest.
/// Register/cache-maintenance access must remain nontrapping on the sole CPU.
pub unsafe fn takeover_display(
    manifest: BootManifest,
    image: Image,
    port: aluminos_acpi::SerialPort,
    display: aluminos_display::ValidatedBootDisplay,
) -> Result<Active, Error> {
    // SAFETY: forwards the caller's authentic exclusive framebuffer ownership.
    unsafe { takeover_inner(manifest, image, port, Some(display)) }
}

unsafe fn takeover_inner(
    manifest: BootManifest,
    image: Image,
    port: aluminos_acpi::SerialPort,
    display: Option<aluminos_display::ValidatedBootDisplay>,
) -> Result<Active, Error> {
    let prepared = prepare_display(manifest, image, port, display)?;
    let display_resource = display.map(super::display::Resource::prepare);
    let Prepared { manifest, normal, count, arenas, framebuffer, format } = prepared;
    let validated = transition::validate_display(&normal[..count], &arenas, &framebuffer[..usize::from(display.is_some())], 0, 3).map_err(Error::State)?;
    // SAFETY: both extents were checked within the bootloader-reported permanent image.
    let store = unsafe { boot_store::take(image.physical, image.virtual_start, image.virtual_end) }
        .map_err(|_| "final table arena acquisition failed")?;
    let tables = build::<_, _, TABLE_PAGES, MAP_CAPACITY>(store, format, manifest)
        .map_err(|_| "x86 table build failed")?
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
    let after = transition::validate_display(&normal[..count], &arenas, &framebuffer[..usize::from(display.is_some())], 0, 3).map_err(Error::State)?;
    if after.inherited_root() != actual {
        return Err(Error::Input("x86 post-switch root changed"));
    }
    let report = tables
        .inspect_roots(&[PhysAddr::new(actual)])
        .map_err(|_| "x86 active tree inspection failed")?;
    Ok(Active {
        display: display_resource,
        display_claimed: false,
        _tables: tables,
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
pub(super) fn prepare(manifest: BootManifest, image: Image, port: aluminos_acpi::SerialPort) -> Result<Prepared, Error> {
    prepare_display(manifest, image, port, None)
}
fn prepare_display(manifest: BootManifest, image: Image, port: aluminos_acpi::SerialPort,
    display: Option<aluminos_display::ValidatedBootDisplay>) -> Result<Prepared, Error> {
    check_display(&manifest, display)?;
    let framebuffer = [display.map(|d| Range {
        start: d.page_mapping().physical_range().start().get(),
        end: d.page_mapping().physical_range().end().get(),
    }).unwrap_or(Range { start: 0, end: 0 })];
    if port.address_space != aluminos_acpi::AddressSpace::SystemIo {
        return Err(Error::Input("x86 takeover requires port console"));
    }
    let mut normal = [Range { start: 0, end: 0 }; MAP_CAPACITY];
    let mut count = 0;
    for mapping in manifest.iter() {
        if mapping.kind() == MemoryKind::BootFramebuffer { continue; }
        if mapping.kind() != MemoryKind::Normal {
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
    let validated = transition::validate_display(&normal[..count], &arenas, &framebuffer[..usize::from(display.is_some())], 0, 3).map_err(Error::State)?;
    let constructor = if display.is_some() { Format::new_with_framebuffer } else { Format::new };
    let format = constructor(validated.snapshot()).map_err(|_| "unsupported x86 descriptor state")?;
    #[cfg(feature = "test-memory")]
    for (start, end, permissions) in super::memory_probe::image_extents() {
        if !covered(&manifest, start, end, permissions) {
            return Err(Error::Input("missing x86 probe image resource"));
        }
    }
    #[cfg(feature = "test-memory")]
    if manifest.iter().any(|m| m.virtual_range().start().get() <= 0x2000_0000
        && 0x2000_0000 < m.virtual_range().end().get()) {
        return Err(Error::Input("x86 absent probe address is mapped"));
    }
    Ok(Prepared { manifest, normal, count, arenas, framebuffer, format })
}

#[cfg(feature = "test-memory")]
impl Active {
    pub(super) fn check_probe(&self) -> Result<(), crate::memory_probe::ProbeError> {
        use crate::memory_probe::ProbeError;
        self._faults.verify_current().map_err(|_| ProbeError::Restore)?;
        let actual = super::memory_probe::current_root();
        if actual != self.root { return Err(ProbeError::StateChanged); }
        self._tables.inspect_roots(&[PhysAddr::new(actual)]).map_err(|_| ProbeError::StateChanged)?;
        Ok(())
    }
    pub(super) fn probe(&mut self, case: crate::memory_probe::PostCase) -> Result<super::memory_probe::Raw, crate::memory_probe::ProbeError> {
        self._faults.probe(case)
    }
}
