#![no_std]
//! Heap-free uACPI barebones bootstrap. No AML interpreter or device I/O.
//! See `INTERFACE.md` for mapping/lifetime requirements and board integration.

use core::{
    ffi::{c_char, c_int, c_void},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    AlreadyInitialized,
    Mapping,
    DeviceOverlapsMemory,
    InvalidSignature,
    InvalidLength,
    BadChecksum,
    InvalidGas,
    UnsupportedAddressSpace(u8),
    MissingTable([u8; 4]),
    Uacpi(i32),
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
    madt: &'static [u8],
    mcfg: &'static [u8],
    fadt: &'static [u8],
    spcr: Option<&'static [u8]>,
    summary: Summary,
}
impl Acpi {
    pub fn madt(&self) -> &[u8] {
        self.madt
    }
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

static STARTED: AtomicBool = AtomicBool::new(false);
// Written after acquiring STARTED and used synchronously during initialization.
static mut HHDM: u64 = 0;
static mut REGIONS: Option<&'static [AcpiMemoryRegion]> = None;

unsafe extern "C" {
    fn aluminos_uacpi_init(rsdp: u64) -> c_int;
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
    let address = unsafe { mapped_address(phys, len, HHDM, REGIONS) };
    address.map_or(usize::MAX as *mut c_void, |a| a as *mut c_void)
}

/// Initialize once, reserving ACPI RAM and uACPI metadata for the kernel lifetime.
///
/// # Safety
/// Call during single-threaded bootstrap with no other uACPI users. RSDP (at
/// least 36 readable bytes) and every table range reachable through firmware
/// pointers must be valid ACPI RAM mapped at `physical + hhdm_offset`, immutable,
/// and reserved forever. This includes DSDT/FACS references in FADT. The HHDM
/// offset does NOT establish that an arbitrary physical address is mapped.
/// Validate boot memory-map ranges first, or use `init_with_regions` to check
/// every mapping against an allowlist. Neither entry point maps device MMIO.
pub unsafe fn init(rsdp_phys: u64, hhdm_offset: u64) -> Result<Acpi, Error> {
    unsafe { initialize(rsdp_phys, hhdm_offset, None) }
}

/// Like `init`, but reject every table mapping outside the supplied RAM regions.
///
/// # Safety
/// Regions must describe readable, permanently reserved ACPI RAM with valid
/// HHDM mappings (not device MMIO). Contents must stay immutable. Single-threaded
/// bootstrap and lifetime requirements from `init` still apply. The allowlist
/// may conservatively reject a table crossing adjacent memory-map entries.
pub unsafe fn init_with_regions(
    rsdp_phys: u64,
    hhdm_offset: u64,
    regions: &'static [AcpiMemoryRegion],
) -> Result<Acpi, Error> {
    unsafe { initialize(rsdp_phys, hhdm_offset, Some(regions)) }
}

unsafe fn initialize(
    rsdp: u64,
    offset: u64,
    regions: Option<&'static [AcpiMemoryRegion]>,
) -> Result<Acpi, Error> {
    if STARTED.swap(true, Ordering::AcqRel) {
        return Err(Error::AlreadyInitialized);
    }
    // A failed attempt also consumes the one-shot initializer. No partial-state retry.
    unsafe {
        HHDM = offset;
        REGIONS = regions;
    }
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
    let status = unsafe { aluminos_uacpi_init(rsdp) };
    if status != 0 {
        return Err(Error::Uacpi(status));
    }
    let madt = unsafe { find(b"APIC") }?.ok_or(Error::MissingTable(*b"APIC"))?;
    let mcfg = unsafe { find(b"MCFG") }?.ok_or(Error::MissingTable(*b"MCFG"))?;
    let fadt = unsafe { find(b"FACP") }?.ok_or(Error::MissingTable(*b"FACP"))?;
    let spcr = unsafe { find(b"SPCR") }?;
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
        madt,
        mcfg,
        fadt,
        spcr,
        summary,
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
