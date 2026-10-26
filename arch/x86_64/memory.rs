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
    _tables: VerifiedTables<Store, Format, TABLE_PAGES, MAP_CAPACITY>,
    _faults: faults::Installed,
    report: InspectionReport,
    root: u64,
}
impl Active {
    pub fn report(&self) -> InspectionReport {
        self.report
    }
    pub fn roots(&self) -> [u64; 2] {
        [self.root, 0]
    }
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
    let prepared = prepare(manifest, image, port)?;
    let Prepared { manifest, normal, count, arenas, format } = prepared;
    let validated = transition::validate(&normal[..count], &arenas, 0, 3).map_err(Error::State)?;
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
    let after = transition::validate(&normal[..count], &arenas, 0, 3).map_err(Error::State)?;
    if after.inherited_root() != actual {
        return Err(Error::Input("x86 post-switch root changed"));
    }
    let report = tables
        .inspect_roots(&[PhysAddr::new(actual)])
        .map_err(|_| "x86 active tree inspection failed")?;
    Ok(Active {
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
    pub format: Format,
}
pub(super) fn prepare(manifest: BootManifest, image: Image, port: aluminos_acpi::SerialPort) -> Result<Prepared, Error> {
    if port.address_space != aluminos_acpi::AddressSpace::SystemIo {
        return Err(Error::Input("x86 takeover requires port console"));
    }
    let mut normal = [Range { start: 0, end: 0 }; MAP_CAPACITY];
    let mut count = 0;
    for mapping in manifest.iter() {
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
    let validated = transition::validate(&normal[..count], &arenas, 0, 3).map_err(Error::State)?;
    let format =
        Format::new(validated.snapshot()).map_err(|_| "unsupported x86 descriptor state")?;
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
    Ok(Prepared { manifest, normal, count, arenas, format })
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
