//! Authenticated mutable firmware RAM: numeric evidence and a unique owner token.
//! No FACS reference/slice is ever exposed. Its hardware-shared words remain raw.
use crate::{Acpi, AcpiMemoryRegion, Error, mapped_address};
use core::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedFirmwarePages {
    start: u64,
    bytes: u64,
    facs: u64,
    facs_bytes: u32,
    hhdm: u64,
}
impl SharedFirmwarePages {
    pub fn physical_start(self) -> u64 {
        self.start
    }
    pub fn byte_length(self) -> u64 {
        self.bytes
    }
    pub fn facs_physical(self) -> u64 {
        self.facs
    }
    pub fn facs_byte_length(self) -> u32 {
        self.facs_bytes
    }
    pub fn hhdm_offset(self) -> u64 {
        self.hhdm
    }
}
/// Unique, non-Clone claim to the authenticated shared span. This token does not
/// attest page permissions: parent must retain it and verify actual RW/NX Normal
/// backing before handing it to a Host. Dropping it never grants a second claim.
#[derive(Debug)]
pub struct SharedFirmware {
    pages: SharedFirmwarePages,
}
impl SharedFirmware {
    pub fn pages(&self) -> SharedFirmwarePages {
        self.pages
    }
}

/// Pinned tables.c uses nonzero legacy firmware_ctrl in preference to x_firmware_ctrl.
/// Hardware-reduced firmware has no FACS use in this interpreter path.
pub fn shared_firmware_address(fadt: &[u8]) -> Result<Option<u64>, Error> {
    let fadt = crate::table(fadt, b"FACP", 116)?;
    crate::parse_psci(fadt)?;
    if crate::u32_at(fadt, 112) & (1 << 20) != 0 {
        return Ok(None);
    }
    let legacy = crate::u32_at(fadt, 36) as u64;
    let extended = if fadt.len() >= 140 {
        crate::u64_at(fadt, 132)
    } else {
        0
    };
    let physical = if legacy != 0 { legacy } else { extended };
    Ok((physical != 0).then_some(physical))
}
fn end(start: u64, bytes: u64) -> Result<u64, Error> {
    if bytes == 0 {
        return Err(Error::InvalidLength);
    }
    start.checked_add(bytes).ok_or(Error::InvalidLength)
}
fn overlaps(start: u64, bytes: u64, other: u64, length: u64) -> Result<bool, Error> {
    Ok(start < end(other, length)? && other < end(start, bytes)?)
}
fn covered(start: u64, bytes: u64, regions: &[AcpiMemoryRegion]) -> Result<bool, Error> {
    let finish = end(start, bytes)?;
    let mut cursor = start;
    for r in regions {
        end(r.start, r.length)?;
    }
    while cursor < finish {
        let next = regions
            .iter()
            .filter(|r| r.start <= cursor && cursor < r.start + r.length)
            .map(|r| r.start + r.length)
            .max();
        let Some(next) = next else {
            return Ok(false);
        };
        cursor = next.min(finish);
    }
    Ok(true)
}
unsafe extern "C" {
    fn aluminos_uacpi_shared_disjoint(physical: u64, bytes: u64) -> i32;
}
impl Acpi {
    pub fn shared_firmware_pages(&self) -> Option<SharedFirmwarePages> {
        self.shared_pages
    }
    /// Acquire before takeover/full initialization, once even on failure.
    /// # Safety
    /// Single bootstrap thread. validated_nvs comes ONLY from authentic retained
    /// ACPI NVS RAM entries (not reclaimable/Reserved/RAM guesses). All supplied
    /// pages and original HHDM mappings remain permanent. No outstanding Rust
    /// byte references, writers or other owners may alias the claimed page(s).
    /// Firmware may mutate shared FACS words; signature/length remain stable.
    /// Parent maps ONLY the returned pages RW/NX Normal RAM, retains the unique
    /// token and verifies that actual mapping before interpreter initialization.
    /// Every other firmware byte remains immutable/read-only. This explicitly
    /// refines the early initializer's blanket firmware immutability contract.
    pub unsafe fn claim_shared_firmware(
        &mut self,
        validated_nvs: &[AcpiMemoryRegion],
    ) -> Result<Option<SharedFirmware>, Error> {
        if self.shared_attempted || crate::pci::ACTIVE.load(Ordering::Acquire) {
            return Err(Error::AlreadyInitialized);
        }
        self.shared_attempted = true;
        let Some(physical) = shared_firmware_address(self.fadt())? else {
            return Ok(None);
        };
        if physical & 63 != 0 {
            return Err(Error::InvalidLength);
        }
        let context = self.owner.context;
        let regions = context.regions().ok_or(Error::Mapping)?;
        if !covered(physical, 8, validated_nvs)? {
            return Err(Error::SharedFirmwareNotNvs);
        }
        let header = mapped_address(physical, 8, context.offset, Some(regions))
            .ok_or(Error::Mapping)? as *const u8;
        // Copy fixed header scalars only; no reference to firmware-shared bytes.
        let signature = unsafe { header.cast::<[u8; 4]>().read_unaligned() };
        if signature != *b"FACS" {
            return Err(Error::InvalidSignature);
        }
        let length = u32::from_le(unsafe { header.add(4).cast::<u32>().read_unaligned() });
        if length < 64 {
            return Err(Error::InvalidLength);
        }
        let finish = end(physical, length as u64)?;
        let page_start = physical & !4095;
        let page_end = finish.checked_add(4095).ok_or(Error::InvalidLength)? & !4095;
        let page_bytes = page_end - page_start;
        if !covered(page_start, page_bytes, validated_nvs)? {
            return Err(Error::SharedFirmwareNotNvs);
        }
        if !covered(page_start, page_bytes, regions)? {
            return Err(Error::Mapping);
        }
        mapped_address(physical, length as usize, context.offset, Some(regions))
            .ok_or(Error::Mapping)?;
        page_end.checked_add(context.offset).ok_or(Error::Mapping)?;
        // Root tables/RSDP are not members of upstream's installed-table array.
        let rsdp_addr = mapped_address(context.rsdp, 36, context.offset, Some(regions))
            .ok_or(Error::Mapping)? as *const u8;
        let revision = unsafe { rsdp_addr.add(15).read() };
        let rsdp_length = if revision >= 2 {
            u32::from_le(unsafe { rsdp_addr.add(20).cast::<u32>().read_unaligned() }) as u64
        } else {
            20
        };
        if overlaps(page_start, page_bytes, context.rsdp, rsdp_length)? {
            return Err(Error::SharedFirmwareOverlap);
        }
        let rsdt = u32::from_le(unsafe { rsdp_addr.add(16).cast::<u32>().read_unaligned() }) as u64;
        let xsdt = if revision >= 2 {
            u64::from_le(unsafe { rsdp_addr.add(24).cast::<u64>().read_unaligned() })
        } else {
            0
        };
        for (address, signature) in [(rsdt, b"RSDT"), (xsdt, b"XSDT")] {
            if address == 0 {
                continue;
            }
            if overlaps(page_start, page_bytes, address, 36)? {
                return Err(Error::SharedFirmwareOverlap);
            }
            let pointer = mapped_address(address, 36, context.offset, Some(regions))
                .ok_or(Error::Mapping)? as *const u8;
            let length =
                u32::from_le(unsafe { pointer.add(4).cast::<u32>().read_unaligned() }) as usize;
            if length < 36 {
                return Err(Error::InvalidLength);
            }
            if overlaps(page_start, page_bytes, address, length as u64)? {
                return Err(Error::SharedFirmwareOverlap);
            }
            mapped_address(address, length, context.offset, Some(regions)).ok_or(Error::Mapping)?;
            // Proven disjoint immutable table, never a FACS slice.
            crate::table(
                unsafe { core::slice::from_raw_parts(pointer, length) },
                signature,
                36,
            )?;
        }
        // Includes DSDT/SSDT and unreferenced installed tables, not just Acpi getters.
        let status = unsafe { aluminos_uacpi_shared_disjoint(page_start, page_bytes) };
        match status {
            0 => {}
            20 => return Err(Error::SharedFirmwareOverlap),
            other => return Err(Error::Uacpi(other)),
        }
        let pages = SharedFirmwarePages {
            start: page_start,
            bytes: page_bytes,
            facs: physical,
            facs_bytes: length,
            hhdm: context.offset,
        };
        self.shared_pages = Some(pages);
        Ok(Some(SharedFirmware { pages }))
    }
}
