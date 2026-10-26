//! Namespace-derived PCI root descriptions. These are evidence, not DMA or MMIO leases.
use crate::{Acpi, Error, host};
use core::sync::atomic::{AtomicBool, Ordering};
static STARTED: AtomicBool = AtomicBool::new(false);
pub(crate) static ACTIVE: AtomicBool = AtomicBool::new(false);
const WINDOWS: usize = 16;
const ROOTS: usize = 16;
/// Failed extraction operation. Node is its four-byte ACPI NameSeg; Walk has no node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootStage {
    Walk, Hid, Cid, Sta, Capacity, Seg, Bbn, Crs, Cca, Dma, Unknown(u32),
}
impl RootStage {
    fn from_raw(value: u32) -> Self {
        match value {
            1 => Self::Walk, 2 => Self::Hid, 3 => Self::Cid, 4 => Self::Sta,
            5 => Self::Capacity, 6 => Self::Seg, 7 => Self::Bbn, 8 => Self::Crs,
            9 => Self::Cca, 10 => Self::Dma, other => Self::Unknown(other),
        }
    }
}
#[repr(C)]
#[derive(Default)]
struct RootDiagnostic { stage: u32, node: [u8; 4] }
const _: () = assert!(core::mem::size_of::<RootDiagnostic>() == 8);
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct RawWindow {
    minimum: u64,
    maximum: u64,
    translation: u64,
    length: u64,
    kind: u8,
    reserved: [u8; 7],
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawRoot {
    segment: u64,
    base_bus: u64,
    cca: u64,
    crs_count: u32,
    dma_count: u32,
    dma_present: u32,
    cca_present: u32,
    crs: [RawWindow; WINDOWS],
    dma: [RawWindow; WINDOWS],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Memory,
    Io,
    Bus,
}
#[derive(Debug, Clone, Copy)]
pub struct Window {
    pub kind: ResourceKind,
    pub bus_start: u64,
    pub length: u64,
    pub translation: u64,
}
impl Window {
    /// Translate a complete nonempty BAR extent, never just its starting address.
    pub fn translate(&self, start: u64, bytes: u64) -> Result<u64, Error> {
        if bytes == 0
            || start < self.bus_start
            || start.checked_add(bytes).ok_or(Error::InvalidLength)?
                > self
                    .bus_start
                    .checked_add(self.length)
                    .ok_or(Error::InvalidLength)?
        {
            return Err(Error::InvalidLength);
        }
        let cpu = start
            .checked_add(self.translation)
            .ok_or(Error::InvalidLength)?;
        cpu.checked_add(bytes).ok_or(Error::InvalidLength)?;
        Ok(cpu)
    }
}
impl RawWindow {
    fn checked(self) -> Result<Window, Error> {
        let kind = match self.kind {
            0 => ResourceKind::Memory,
            1 => ResourceKind::Io,
            2 => ResourceKind::Bus,
            _ => return Err(Error::Uacpi(8)),
        };
        if self.length == 0
            || self.minimum.checked_add(self.length - 1) != Some(self.maximum)
            || self.maximum.checked_add(self.translation).is_none()
            || (kind == ResourceKind::Bus && (self.maximum > 255 || self.translation != 0))
        {
            return Err(Error::InvalidLength);
        }
        Ok(Window {
            kind,
            bus_start: self.minimum,
            length: self.length,
            translation: self.translation,
        })
    }
}
#[derive(Clone, Copy)]
pub struct PciRoot {
    raw: RawRoot,
}
impl PciRoot {
    /// MCFG is bus-zero-relative. This yields a checked physical descriptor,
    /// never a mapping; callers still need owned device-map authorization.
    pub fn configuration_address(
        &self,
        mcfg: &[u8],
        a: host::PciAddress,
        offset: usize,
        width: host::Width,
    ) -> Result<u64, Error> {
        if a.segment != self.segment()
            || !self.windows().any(|w| {
                w.kind == ResourceKind::Bus
                    && w.bus_start <= a.bus as u64
                    && (a.bus as u64) < w.bus_start + w.length
            })
        {
            return Err(Error::InvalidLength);
        }
        Mcfg::parse(mcfg)?.configuration_address(a, offset, width)
    }
    pub fn segment(&self) -> u16 {
        self.raw.segment as u16
    }
    pub fn base_bus(&self) -> u8 {
        self.raw.base_bus as u8
    }
    pub fn coherent(&self) -> Option<bool> {
        (self.raw.cca_present != 0).then_some(self.raw.cca == 1)
    }
    pub fn windows(&self) -> impl Iterator<Item = Window> + '_ {
        self.raw.crs[..self.raw.crs_count as usize]
            .iter()
            .map(|w| w.checked().expect("validated root"))
    }
    /// None means no local _DMA, not proof of identity DMA. Ancestor DMA policy
    /// and IORT/DMAR/VIOT must also be resolved by the domain owner.
    pub fn dma_windows(&self) -> Option<impl Iterator<Item = Window> + '_> {
        (self.raw.dma_present != 0).then(|| {
            self.raw.dma[..self.raw.dma_count as usize]
                .iter()
                .map(|w| w.checked().expect("validated DMA resource"))
        })
    }
}
pub struct PciRoots {
    roots: [PciRoot; ROOTS],
    count: usize,
}
impl PciRoots {
    pub fn iter(&self) -> impl Iterator<Item = &PciRoot> {
        self.roots[..self.count].iter()
    }
}
/// Exclusive interpreter session; Acpi and all earlier getters remain intact.
/// No reset/deinit: dropping this view never tears down Host/IRQ/table ownership.
pub struct Interpreter<'a> {
    acpi: &'a mut Acpi,
}
unsafe extern "C" {
    fn aluminos_uacpi_start() -> i32;
    fn aluminos_uacpi_roots(out: *mut RawRoot, capacity: usize, count: *mut usize, diagnostic: *mut RootDiagnostic) -> i32;
}
impl Acpi {
    /// # Safety
    /// Parent has accepted both timer/IRQ backends, installed a real Host and
    /// retained all early reservations. A selected FACS must have an early
    /// SharedFirmware claim and Host-attested actual RW/NX Normal backing; no
    /// immutable alias may remain. Serialize with every interpreter caller.
    /// Firmware execution may access hardware and register SCI. Never call in host tests.
    pub unsafe fn start_interpreter(&mut self) -> Result<Interpreter<'_>, Error> {
        host::require_host().map_err(|e| Error::Uacpi(e.status()))?;
        // The unchecked legacy mapper cannot distinguish retained RAM from MMIO.
        if self.retained_regions().is_none() {
            return Err(Error::Mapping);
        }
        if crate::shared_firmware_address(self.fadt())?.is_some() && self.shared_firmware_pages().is_none() {
            return Err(Error::Mapping);
        }
        if STARTED.swap(true, Ordering::AcqRel) {
            return Err(Error::AlreadyInitialized);
        }
        ACTIVE.store(true, Ordering::Release);
        let s = unsafe { aluminos_uacpi_start() };
        if s != 0 {
            return Err(Error::Uacpi(s));
        }
        Ok(Interpreter { acpi: self })
    }
}
impl Interpreter<'_> {
    pub fn acpi(&self) -> &Acpi {
        self.acpi
    }
    pub fn pci_roots(&mut self) -> Result<PciRoots, Error> {
        let mut raw = [RawRoot::default(); ROOTS];
        let mut count = 0;
        let mut diagnostic = RootDiagnostic::default();
        let s = unsafe { aluminos_uacpi_roots(raw.as_mut_ptr(), ROOTS, &mut count, &mut diagnostic) };
        if s != 0 {
            return Err(Error::PciRoot {
                status: s,
                stage: RootStage::from_raw(diagnostic.stage),
                node: diagnostic.node,
            });
        }
        if count > ROOTS {
            return Err(Error::InvalidLength);
        }
        let mut result = PciRoots {
            roots: [PciRoot {
                raw: RawRoot::default(),
            }; ROOTS],
            count,
        };
        for (i, r) in raw[..count].iter().enumerate() {
            validate_root(r)?;
            result.roots[i] = PciRoot { raw: *r };
        }
        Ok(result)
    }
    /// Raw retained proof inputs. No presence/absence implies a DMA domain.
    pub fn dma_tables(&self) -> Result<DmaTables<'_>, Error> {
        Ok(DmaTables {
            iort: self.acpi.iort(),
            dmar: unsafe { crate::find(b"DMAR")? },
            viot: unsafe { crate::find(b"VIOT")? },
        })
    }
}
pub struct DmaTables<'a> {
    pub iort: Option<&'a [u8]>,
    pub dmar: Option<&'a [u8]>,
    pub viot: Option<&'a [u8]>,
}
fn validate_root(r: &RawRoot) -> Result<(), Error> {
    if r.segment > u16::MAX as u64
        || r.base_bus > 255
        || (r.cca_present != 0 && r.cca > 1)
        || r.crs_count as usize > WINDOWS
        || r.dma_count as usize > WINDOWS
    {
        return Err(Error::InvalidLength);
    }
    for list in [
        &r.crs[..r.crs_count as usize],
        &r.dma[..r.dma_count as usize],
    ] {
        for (i, raw) in list.iter().enumerate() {
            let w = raw.checked()?;
            for previous in &list[..i] {
                let p = previous.checked()?;
                if w.kind == p.kind
                    && ((w.bus_start <= previous.maximum && p.bus_start <= raw.maximum)
                        || (w.bus_start + w.translation <= previous.maximum + p.translation
                            && p.bus_start + p.translation <= raw.maximum + w.translation))
                {
                    return Err(Error::InvalidLength);
                }
            }
        }
    }
    if !r.crs[..r.crs_count as usize]
        .iter()
        .any(|w| w.kind == 2 && w.minimum <= r.base_bus && r.base_bus <= w.maximum)
    {
        return Err(Error::InvalidLength);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> RawRoot {
        let mut r = RawRoot {
            segment: 3,
            base_bus: 17,
            crs_count: 2,
            ..RawRoot::default()
        };
        r.crs[0] = RawWindow {
            minimum: 16,
            maximum: 31,
            length: 16,
            kind: 2,
            ..RawWindow::default()
        };
        r.crs[1] = RawWindow {
            minimum: 0x1000,
            maximum: 0x1fff,
            length: 0x1000,
            translation: 0x10000,
            kind: 0,
            ..RawWindow::default()
        };
        r
    }
    #[test]
    fn root_bounds_translation_and_nonzero_ecam_bus() {
        let r = root();
        validate_root(&r).unwrap();
        let root = PciRoot { raw: r };
        assert_eq!(
            root.windows()
                .nth(1)
                .unwrap()
                .translate(0x1100, 256)
                .unwrap(),
            0x11100
        );
        assert!(
            root.windows()
                .nth(1)
                .unwrap()
                .translate(0x1f00, 257)
                .is_err()
        );
        let mut mcfg = [0u8; 60];
        mcfg[..4].copy_from_slice(b"MCFG");
        mcfg[4..8].copy_from_slice(&60u32.to_le_bytes());
        mcfg[44..52].copy_from_slice(&0x40000000u64.to_le_bytes());
        mcfg[52..54].copy_from_slice(&3u16.to_le_bytes());
        mcfg[54] = 16;
        mcfg[55] = 31;
        mcfg[9] = 0u8.wrapping_sub(mcfg.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert_eq!(
            Mcfg::parse(&mcfg)
                .unwrap()
                .allocations()
                .next()
                .unwrap()
                .start_bus,
            16
        );
        let a = host::PciAddress::new(3, 17, 2, 1).unwrap();
        assert_eq!(
            root.configuration_address(&mcfg, a, 4, host::Width::U32)
                .unwrap(),
            0x41111004
        );
        assert!(
            root.configuration_address(
                &mcfg,
                host::PciAddress::new(3, 32, 0, 0).unwrap(),
                0,
                host::Width::U32
            )
            .is_err()
        );
        assert!(
            root.configuration_address(&mcfg, a, 3, host::Width::U32)
                .is_err()
        );
        assert_eq!(
            Mcfg::parse(&mcfg)
                .unwrap()
                .configuration_address(a, 4, host::Width::U32)
                .unwrap(),
            0x41111004
        );
        let mut bad = mcfg;
        bad[44] = 1;
        bad[9] = 0;
        bad[9] = 0u8.wrapping_sub(bad.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert!(Mcfg::parse(&bad).is_err());
        let mut overlap = [0u8; 76];
        overlap[..60].copy_from_slice(&mcfg);
        overlap[60..].copy_from_slice(&mcfg[44..]);
        overlap[4..8].copy_from_slice(&76u32.to_le_bytes());
        overlap[9] = 0;
        overlap[9] = 0u8.wrapping_sub(overlap.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        assert!(Mcfg::parse(&overlap).is_err());
        let mut r = r;
        r.crs[1].maximum = 0x2000;
        assert!(validate_root(&r).is_err());
        let mut r = root.raw;
        r.crs_count = 3;
        r.crs[2] = r.crs[1];
        assert!(validate_root(&r).is_err());
        let mut r = root.raw;
        r.cca_present = 1;
        r.cca = 2;
        assert!(validate_root(&r).is_err());
    }
}

/// Validated numeric ECAM allocation. No mapping or device-presence authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McfgAllocation {
    pub base: u64,
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}
/// Shared bootstrap/runtime MCFG decoder. Borrowed table storage must stay immutable.
pub struct Mcfg<'a> {
    entries: &'a [u8],
}
impl<'a> Mcfg<'a> {
    pub fn parse(table: &'a [u8]) -> Result<Self, Error> {
        let bytes = crate::table(table, b"MCFG", 44)?;
        if (bytes.len() - 44) % 16 != 0 || bytes[36..44].iter().any(|b| *b != 0) {
            return Err(Error::InvalidLength);
        }
        let result = Self {
            entries: &bytes[44..],
        };
        for (i, a) in result.allocations().enumerate() {
            if a.base == 0
                || a.base & ((1 << 20) - 1) != 0
                || a.start_bus > a.end_bus
                || a.base.checked_add(((a.end_bus as u64) + 1) << 20).is_none()
                || result.entries[i * 16 + 12..i * 16 + 16]
                    .iter()
                    .any(|b| *b != 0)
            {
                return Err(Error::InvalidLength);
            }
            let start = a.base + ((a.start_bus as u64) << 20);
            let end = a.base + (((a.end_bus as u64) + 1) << 20);
            for p in result.allocations().take(i) {
                if (p.segment == a.segment && a.start_bus <= p.end_bus && p.start_bus <= a.end_bus)
                    || (start < p.base + (((p.end_bus as u64) + 1) << 20)
                        && p.base + ((p.start_bus as u64) << 20) < end)
                {
                    return Err(Error::InvalidLength);
                }
            }
        }
        Ok(result)
    }
    pub fn allocations(&self) -> impl Iterator<Item = McfgAllocation> + '_ {
        self.entries.chunks_exact(16).map(|e| McfgAllocation {
            base: crate::u64_at(e, 0),
            segment: u16::from_le_bytes([e[8], e[9]]),
            start_bus: e[10],
            end_bus: e[11],
        })
    }
    pub fn configuration_address(
        &self,
        a: host::PciAddress,
        offset: usize,
        width: host::Width,
    ) -> Result<u64, Error> {
        if offset % width.bytes() != 0 || offset.checked_add(width.bytes()).is_none_or(|n| n > 4096)
        {
            return Err(Error::InvalidLength);
        }
        let allocation = self
            .allocations()
            .find(|e| e.segment == a.segment && e.start_bus <= a.bus && a.bus <= e.end_bus)
            .ok_or(Error::Mapping)?;
        Ok(allocation.base
            + ((a.bus as u64) << 20)
            + ((a.device() as u64) << 15)
            + ((a.function() as u64) << 12)
            + offset as u64)
    }
}
