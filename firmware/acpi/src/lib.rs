#![no_std]
//! Retained early tables and an explicit full-interpreter/native Host transition.
//! See `INTERFACE.md` for mapping/lifetime requirements and board integration.

pub mod interrupts;
pub mod host;
mod callbacks;
pub mod pci;
pub mod dma;
mod shared;
pub use shared::{SharedFirmware,SharedFirmwarePages,shared_firmware_address};

use core::{
    ffi::{c_char, c_int, c_void},
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    AlreadyInitialized,
    Mapping,
    RegionCapacity,
    DeviceOverlapsMemory,
    SharedFirmwareOverlap,
    SharedFirmwareNotNvs,
    InvalidSignature,
    InvalidLength,
    BadChecksum,
    InvalidGas,
    UnsupportedAddressSpace(u8),
    MissingTable([u8; 4]),
    Uacpi(i32),
    PciRoot { status: i32, stage: pci::RootStage, node: [u8; 4] },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressSpace {
    SystemMemory,
    SystemIo,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialKind {
    Ns16550,
    Ns16550Subset,
    Pl011,
    Other(u8),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialPort {
    pub kind: SerialKind,
    pub base: u64,
    pub address_space: AddressSpace,
    pub register_bit_width: u8,
    pub register_bit_offset: u8,
    pub access_size: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Psci {
    pub compliant: bool,
    pub use_hvc: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub spcr: Option<SerialPort>,
    pub psci: Psci,
}

#[derive(Debug)]
pub struct Acpi {
    owner: PermanentOwner,
    madt: &'static [u8],
    mcfg: &'static [u8],
    fadt: &'static [u8],
    spcr: Option<&'static [u8]>,
    gtdt: Option<&'static [u8]>,
    iort: Option<&'static [u8]>,
    summary: Summary,
    shared_pages: Option<SharedFirmwarePages>,
    shared_attempted: bool,
}
impl Acpi {
    /// All allowlisted physical RAM must remain reserved, including nested tables.
    /// None identifies the legacy unchecked initializer, never an empty allowlist.
    pub fn retained_regions(&self) -> Option<&[AcpiMemoryRegion]> {
        self.owner.context.regions()
    }
    pub fn hhdm_offset(&self) -> u64 {
        self.owner.context.offset
    }

    pub fn madt(&self) -> &[u8] {
        self.madt
    }
    /// Optional timer description; absence never authorizes guessed resources.
    pub fn gtdt(&self) -> Option<&[u8]> { self.gtdt }
    /// Optional I/O topology. Node/mapping interpretation belongs to discovery;
    /// these retained bytes alone do not establish a direct DMA domain.
    pub fn iort(&self) -> Option<&[u8]> { self.iort }
    pub fn mcfg(&self) -> &[u8] {
        self.mcfg
    }
    pub fn fadt(&self) -> &[u8] {
        self.fadt
    }
    pub fn spcr(&self) -> Option<&[u8]> {
        self.spcr
    }
    pub fn summary(&self) -> Summary {
        self.summary
    }
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}
fn checksum(bytes: &[u8]) -> Result<(), Error> {
    if bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
        return Err(Error::BadChecksum);
    }
    Ok(())
}
fn table<'a>(bytes: &'a [u8], signature: &[u8; 4], min: usize) -> Result<&'a [u8], Error> {
    if bytes.len() < 36 {
        return Err(Error::InvalidLength);
    }
    if &bytes[..4] != signature {
        return Err(Error::InvalidSignature);
    }
    let len = u32_at(bytes, 4) as usize;
    if len < min || len > bytes.len() {
        return Err(Error::InvalidLength);
    }
    let bytes = &bytes[..len];
    checksum(bytes)?;
    Ok(bytes)
}

/// Parse SPCR without dereferencing or mapping the reported device address.
/// Unknown UART types are preserved; board drivers must reject unsupported types.
pub fn parse_spcr(bytes: &[u8]) -> Result<SerialPort, Error> {
    let b = table(bytes, b"SPCR", 80)?;
    if b[8] >= 4 && b.len() < 88 {
        return Err(Error::InvalidLength);
    }
    let address_space = match b[40] {
        0 => AddressSpace::SystemMemory,
        1 => AddressSpace::SystemIo,
        other => return Err(Error::UnsupportedAddressSpace(other)),
    };
    let base = u64_at(b, 44);
    if base == 0 || b[42] != 0 || b[43] > 4 || !matches!(b[41], 0 | 8 | 16 | 32 | 64) {
        return Err(Error::InvalidGas);
    }
    Ok(SerialPort {
        kind: match b[36] {
            0 => SerialKind::Ns16550,
            1 => SerialKind::Ns16550Subset,
            3 => SerialKind::Pl011,
            n => SerialKind::Other(n),
        },
        base,
        address_space,
        register_bit_width: b[41],
        register_bit_offset: b[42],
        access_size: b[43],
    })
}
/// ARM boot architecture flags are absent in older FADTs; report both false.
pub fn parse_psci(bytes: &[u8]) -> Result<Psci, Error> {
    let b = table(bytes, b"FACP", 116)?;
    let min = match b[8] {
        0 | 1 => 116,
        2 => 132,
        3 | 4 => 244,
        5 => 268,
        _ => 276,
    };
    if b.len() < min {
        return Err(Error::InvalidLength);
    }
    let flags = if b[8] >= 5 {
        u16::from_le_bytes([b[129], b[130]])
    } else {
        0
    };
    Ok(Psci {
        compliant: flags & 1 != 0,
        use_hvc: flags & 2 != 0,
    })
}

/// A physical RAM range validated by the caller against the boot memory map.
#[derive(Debug, Clone, Copy)]
pub struct AcpiMemoryRegion {
    pub start: u64,
    pub length: u64,
}

/// A firmware serial page checked against all retained RAM/framebuffer ranges.
/// This is a validated descriptor, not a general allocator or ownership registry.
#[derive(Debug)]
pub struct SerialMmioPage {
    physical: u64,
}
impl SerialMmioPage {
    pub fn physical(&self) -> u64 {
        self.physical
    }
}
impl SerialPort {
    /// Board bootstrap must supply every known RAM/image/ACPI/framebuffer range.
    /// Firmware nominates a resource; this rejects incompatible RAM aliases.
    pub fn validate_mmio_page(
        &self,
        protected: impl IntoIterator<Item = AcpiMemoryRegion>,
    ) -> Result<SerialMmioPage, Error> {
        if self.address_space != AddressSpace::SystemMemory
            || self.base == 0
            || self.base & 4095 != 0
            || self.base >> 48 != 0
        {
            return Err(Error::InvalidGas);
        }
        let end = self.base.checked_add(4096).ok_or(Error::InvalidGas)?;
        for region in protected {
            let limit = region
                .start
                .checked_add(region.length)
                .ok_or(Error::Mapping)?;
            if region.length != 0 && self.base < limit && region.start < end {
                return Err(Error::DeviceOverlapsMemory);
            }
        }
        Ok(SerialMmioPage {
            physical: self.base,
        })
    }
}

/// Maximum number of copied physical firmware reservations. Never truncated.
pub const MAX_REGIONS: usize = 256;
const METADATA_BYTES: usize = 16 * 1024;

#[repr(C, align(16))]
struct Metadata([u8; METADATA_BYTES]);

#[derive(Debug)]
struct CallbackContext {
    rsdp: u64,
    offset: u64,
    regions: [AcpiMemoryRegion; MAX_REGIONS],
    count: usize,
    checked: bool,
}
impl CallbackContext {
    fn regions(&self) -> Option<&[AcpiMemoryRegion]> {
        self.checked.then_some(&self.regions[..self.count])
    }
}

/// Unique acquisition token. Dropping it never releases storage or permits retry.
/// C retains metadata pointers even after failure; reclamation is unsupported.
#[derive(Debug)]
struct PermanentOwner {
    context: &'static CallbackContext,
}

static STARTED: AtomicBool = AtomicBool::new(false);
static CONTEXT: AtomicPtr<CallbackContext> = AtomicPtr::new(core::ptr::null_mut());
// Only the successful STARTED claimant writes these slots. Context becomes
// immutable before Release publication; metadata is exclusively mutated by C.
// Never form a Rust reference to metadata while C can retain its pointer.
static mut CONTEXT_STORAGE: MaybeUninit<CallbackContext> = MaybeUninit::uninit();
static mut METADATA: Metadata = Metadata([0; METADATA_BYTES]);

impl PermanentOwner {
    fn acquire(
        rsdp: u64,
        offset: u64,
        regions: Option<&[AcpiMemoryRegion]>,
    ) -> Result<Self, Error> {
        if STARTED.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyInitialized);
        }
        // Every failure consumes acquisition, including validation/capacity errors.
        let mut context = CallbackContext {
            rsdp,
            offset,
            regions: [AcpiMemoryRegion {
                start: 0,
                length: 0,
            }; MAX_REGIONS],
            count: 0,
            checked: regions.is_some(),
        };
        if let Some(regions) = regions {
            if regions.len() > MAX_REGIONS {
                return Err(Error::RegionCapacity);
            }
            if regions.is_empty()
                || regions
                    .iter()
                    .any(|r| r.length == 0 || r.start.checked_add(r.length).is_none())
            {
                return Err(Error::Mapping);
            }
            context.regions[..regions.len()].copy_from_slice(regions);
            context.count = regions.len();
        }
        let ptr = (&raw mut CONTEXT_STORAGE).cast::<CallbackContext>();
        // SAFETY: the one-shot claimant alone initializes permanent aligned storage.
        // Publication follows initialization, and no path mutates it afterwards.
        unsafe { ptr.write(context) };
        CONTEXT.store(ptr, Ordering::Release);
        Ok(Self {
            context: unsafe { &*ptr },
        })
    }
}

fn callback_context() -> Option<&'static CallbackContext> {
    let ptr = CONTEXT.load(Ordering::Acquire);
    // SAFETY: only fully initialized permanent immutable storage is published.
    unsafe { ptr.as_ref() }
}

unsafe extern "C" {
    fn aluminos_uacpi_init(storage: *mut c_void, size: usize) -> c_int;
    fn aluminos_uacpi_find(
        signature: *const c_char,
        bytes: *mut *const u8,
        len: *mut usize,
    ) -> c_int;
}

fn mapped_address(
    phys: u64,
    len: usize,
    offset: u64,
    regions: Option<&[AcpiMemoryRegion]>,
) -> Option<usize> {
    if phys == 0 || len == 0 || len > isize::MAX as usize {
        return None;
    }
    let end = phys.checked_add(len as u64)?;
    if let Some(regions) = regions {
        // A range must fit wholly in one validated RAM entry. This deliberately
        // rejects ranges straddling entries rather than accidentally spanning a hole.
        if !regions
            .iter()
            .any(|r| r.start <= phys && r.start.checked_add(r.length).is_some_and(|e| end <= e))
        {
            return None;
        }
    }
    let start = usize::try_from(phys.checked_add(offset)?).ok()?;
    let last = usize::try_from((end - 1).checked_add(offset)?).ok()?;
    if start == 0 || last == usize::MAX {
        return None;
    }
    Some(start)
}

// Private C callback. Failure is (void*)-1, exactly UACPI_MAP_FAILED, not NULL.
#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_acpi_map(phys: u64, len: usize) -> *mut c_void {
    let address = callback_context().and_then(|c| mapped_address(phys, len, c.offset, c.regions()));
    if let Some(address) = address {
        return address as *mut c_void;
    }
    if !pci::ACTIVE.load(Ordering::Acquire)
        || phys == 0
        || len == 0
        || len > isize::MAX as usize
        || phys.checked_add(len as u64).is_none()
    {
        return usize::MAX as *mut c_void;
    }
    if callback_context().and_then(|c| c.regions()).is_some_and(|regions| {
        regions.iter().any(|r| phys < r.start + r.length && r.start < phys + len as u64)
    }) {
        return usize::MAX as *mut c_void;
    }
    host::get()
        .and_then(|h| h.map(phys, len))
        .map_or(usize::MAX as *mut c_void, |p| p.as_ptr().cast())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_acpi_unmap(pointer: *mut c_void, len: usize) {
    if let Some(c) = callback_context() {
        if let Some(phys) = (pointer as u64).checked_sub(c.offset) {
            if mapped_address(phys, len, c.offset, c.regions()) == Some(pointer as usize) {
                return;
            }
        }
    }
    if let Some(pointer) = core::ptr::NonNull::new(pointer.cast()) {
        // SAFETY: upstream releases the exact Host lease after final use.
        unsafe { host::required().unmap(pointer, len); }
    }
}

// Private bridge callback; no caller-owned RSDP/HHDM/region references survive.
#[unsafe(no_mangle)]
extern "C" fn aluminos_acpi_rsdp() -> u64 {
    callback_context().map_or(0, |c| c.rsdp)
}

/// Initialize once, reserving ACPI RAM and uACPI metadata for the kernel lifetime.
///
/// # Safety
/// Call during single-threaded bootstrap with no other uACPI users. RSDP (at
/// least 36 readable bytes) and every table range reachable through firmware
/// pointers must be valid ACPI RAM mapped at `physical + hhdm_offset` and reserved
/// forever. RSDP/root/SDT bytes stay immutable. FADT's FACS RAM may become explicitly
/// shared mutable backing only through `claim_shared_firmware` before takeover,
/// with no escaping Rust byte references and verified RW/NX Normal ownership. The HHDM
/// offset does NOT establish that an arbitrary physical address is mapped.
/// Validate boot memory-map ranges first, or use `init_with_regions` to check
/// every mapping against an allowlist. Neither entry point maps device MMIO.
pub unsafe fn init(rsdp_phys: u64, hhdm_offset: u64) -> Result<Acpi, Error> {
    unsafe { initialize(rsdp_phys, hhdm_offset, None) }
}

/// Preferred owner-backed initializer; copies the borrowed validated allowlist.
/// Caller region storage may be dropped on return. More than MAX_REGIONS fails
/// with RegionCapacity; empty/invalid regions fail with Mapping. No retry.
/// Rejects every table mapping outside the supplied RAM regions.
///
/// # Safety
/// Regions must describe readable, permanently reserved ACPI RAM with valid
/// HHDM mappings (not device MMIO). Contents stay immutable except explicitly
/// acquired FACS shared pages; see `claim_shared_firmware`. Single-threaded
/// bootstrap and lifetime requirements from `init` still apply. The allowlist
/// may conservatively reject a table crossing adjacent memory-map entries.
pub unsafe fn init_with_regions(
    rsdp_phys: u64,
    hhdm_offset: u64,
    regions: &[AcpiMemoryRegion],
) -> Result<Acpi, Error> {
    unsafe { initialize(rsdp_phys, hhdm_offset, Some(regions)) }
}

unsafe fn initialize(
    rsdp: u64,
    offset: u64,
    regions: Option<&[AcpiMemoryRegion]>,
) -> Result<Acpi, Error> {
    let owner = PermanentOwner::acquire(rsdp, offset, regions)?;
    let regions = owner.context.regions();
    let address = mapped_address(rsdp, 36, offset, regions).ok_or(Error::Mapping)?;
    let root = unsafe { core::slice::from_raw_parts(address as *const u8, 36) };
    if &root[..8] != b"RSD PTR " {
        return Err(Error::InvalidSignature);
    }
    checksum(&root[..20])?;
    if root[15] >= 2 {
        let len = u32_at(root, 20) as usize;
        if len < 36 {
            return Err(Error::InvalidLength);
        }
        let address = mapped_address(rsdp, len, offset, regions).ok_or(Error::Mapping)?;
        checksum(unsafe { core::slice::from_raw_parts(address as *const u8, len) })?;
    }
    // SAFETY: unique claimant lends stable aligned permanent storage exclusively
    // to pinned uACPI. It is never moved, reset, or borrowed as Rust bytes.
    let status = unsafe { aluminos_uacpi_init((&raw mut METADATA).cast(), METADATA_BYTES) };
    if status != 0 {
        return Err(Error::Uacpi(status));
    }
    let madt = unsafe { find(b"APIC") }?.ok_or(Error::MissingTable(*b"APIC"))?;
    let mcfg = unsafe { find(b"MCFG") }?.ok_or(Error::MissingTable(*b"MCFG"))?;
    let fadt = unsafe { find(b"FACP") }?.ok_or(Error::MissingTable(*b"FACP"))?;
    let spcr = unsafe { find(b"SPCR") }?;
    // SAFETY: same unique early-table context and permanent retained RAM as
    // the required tables above; optional tables retain their uACPI references.
    let (gtdt, iort) = unsafe { (find(b"GTDT")?, find(b"IORT")?) };
    let gtdt = gtdt.map(|bytes| table(bytes, b"GTDT", 96)).transpose()?;
    let iort = iort.map(|bytes| table(bytes, b"IORT", 48)).transpose()?;
    let madt = table(madt, b"APIC", 44)?;
    // Validate variable MADT entries to prevent board-side zero-length loops.
    let mut pos = 44;
    while pos < madt.len() {
        if madt.len() - pos < 2 {
            return Err(Error::InvalidLength);
        }
        let len = madt[pos + 1] as usize;
        if len < 2 || len > madt.len() - pos {
            return Err(Error::InvalidLength);
        }
        pos += len;
    }
    let mcfg = table(mcfg, b"MCFG", 44)?;
    if (mcfg.len() - 44) % 16 != 0 {
        return Err(Error::InvalidLength);
    }
    let summary = Summary {
        spcr: spcr.map(parse_spcr).transpose()?,
        psci: parse_psci(fadt)?,
    };
    Ok(Acpi {
        owner,
        madt,
        mcfg,
        fadt,
        spcr,
        gtdt,
        iort,
        summary,
        shared_pages: None,
        shared_attempted: false,
    })
}
unsafe fn find(sig: &[u8; 4]) -> Result<Option<&'static [u8]>, Error> {
    let mut ptr = core::ptr::null();
    let mut len = 0;
    let status = unsafe { aluminos_uacpi_find(sig.as_ptr().cast(), &mut ptr, &mut len) };
    match status {
        0 => {
            if ptr.is_null() || len < 36 || len > isize::MAX as usize {
                return Err(Error::InvalidLength);
            }
            Ok(Some(unsafe { core::slice::from_raw_parts(ptr, len) }))
        }
        6 => Ok(None), // UACPI_STATUS_NOT_FOUND from the pinned status.h
        other => Err(Error::Uacpi(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permanent_owner_storage_is_stable_and_acquired_once() {
        let metadata = (&raw mut METADATA).cast::<u8>();
        assert_eq!(metadata as usize % 16, 0);
        assert_eq!(core::mem::size_of::<Metadata>(), 16384);
        let owner = {
            let regions = [AcpiMemoryRegion {
                start: 0x1000,
                length: 0x2000,
            }];
            PermanentOwner::acquire(0x1000, 0x10000, Some(&regions)).unwrap()
        };
        let context = owner.context as *const CallbackContext;
        let moved = Some(owner).unwrap();
        assert_eq!(moved.context as *const CallbackContext, context);
        assert_eq!(
            callback_context().unwrap() as *const CallbackContext,
            context
        );
        assert_eq!((&raw mut METADATA).cast::<u8>(), metadata);
        assert_eq!(moved.context.regions().unwrap()[0].length, 0x2000);
        drop(moved);
        assert_eq!(
            PermanentOwner::acquire(0, 0, None).unwrap_err(),
            Error::AlreadyInitialized
        );
        assert_eq!(
            callback_context().unwrap() as *const CallbackContext,
            context
        );
    }

    #[test]
    fn mapper_rejects_overflow_holes_and_mmio() {
        let regions = [AcpiMemoryRegion {
            start: 0x1000,
            length: 0x2000,
        }];
        assert_eq!(
            mapped_address(0x1234, 100, 0x10000, Some(&regions)),
            Some(0x11234)
        );
        assert_eq!(mapped_address(0x2fff, 2, 0, Some(&regions)), None);
        assert_eq!(mapped_address(0x9000000, 4, 0, Some(&regions)), None);
        assert_eq!(mapped_address(u64::MAX, 2, 0, None), None);
        assert_eq!(mapped_address(1, 1, u64::MAX, None), None);
        assert_eq!(mapped_address(0, 1, 0, None), None);
    }
}


/// Copies the retained prefix of uACPI warnings/errors (up to 4096 bytes).
/// Includes early access and AML load diagnostics even when upstream returns OK.
/// Returns bytes copied; a full output may be truncated. Never clears the log.
pub fn diagnostic_log(out: &mut [u8]) -> usize {
    unsafe extern "C" {
        fn aluminos_uacpi_log_copy(out: *mut u8, capacity: usize) -> usize;
    }
    // C serializes the bounded copy with logging and never retains this buffer.
    unsafe { aluminos_uacpi_log_copy(out.as_mut_ptr(), out.len()) }
}
