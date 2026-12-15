//! MTL GGTT geometry and system-memory PTE encoding.
//! Register definitions: Intel MIT i915 intel_ggtt.c, intel_gtt.h and
//! include/drm/intel/i915_drm.h (Linux 7.3.1).
//! This module validates numbers, not DMA ownership. The caller must retain
//! admitted DMA buffers and program PAT before publishing these entries.
#![forbid(unsafe_code)]

pub const PAGE: u64 = 4096;
pub const TABLE_OFFSET: u64 = 8 << 20;
/// Plane buffers above the boot mappings share one GGTT across GPU clients.
#[cfg(test)]
#[derive(Default)]
pub struct ScanoutSlots(u16);
#[cfg(test)]
impl ScanoutSlots {
    const BASE: u32 = 256 << 20;
    const UNIT: u32 = 16 << 20;

    fn mask(bytes: u64) -> Option<u16> {
        let count = bytes.div_ceil(u64::from(Self::UNIT));
        if !(1..=16).contains(&count) { return None; }
        Some((u16::MAX as u32 >> (16-count)) as u16)
    }

    pub fn available(&self, bytes:u64) -> Option<u32> {
        let mask = Self::mask(bytes)?;
        (0..=mask.leading_zeros()).find(|index| self.0 & (mask << index) == 0)
            .map(|index| Self::BASE + index * Self::UNIT)
    }

    pub fn published(&mut self, base:u32, bytes:u64, installed:bool) {
        let index = (base - Self::BASE) / Self::UNIT;
        let mask = Self::mask(bytes).expect("admitted scanout extent") << index;
        if installed { self.0 |= mask; } else { self.0 &= !mask; }
    }
    #[cfg(test)]
    pub fn empty(&self)->bool{self.0==0}
}
const ADDRESS_MASK: u64 = ((1u64 << 46) - 1) & !(PAGE - 1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Geometry, Address, Pat, Range, Overlap }

#[derive(Debug,PartialEq,Eq)]
pub enum ReadbackError<E>{Io(E),Clock,Timeout{observed:u64}}
/// Posted table stores may not be visible on the first read. Never rewrite the
/// entry or accept a different value; a stalled clock still has a finite budget.
pub fn await_readback<E>(expected:u64,mut read:impl FnMut()->Result<u64,E>,
    mut now:impl FnMut()->u64)->Result<u32,ReadbackError<E>>{
    let mut observed=read().map_err(ReadbackError::Io)?;
    if observed==expected{return Ok(0);}
    let start=now();let mut previous=start;
    for retry in 1..=4096 {
        let time=now();if time<previous{return Err(ReadbackError::Clock);}previous=time;
        if time-start>=1_000_000 {break;}
        observed=read().map_err(ReadbackError::Io)?;
        if observed==expected{return Ok(retry);}
        core::hint::spin_loop();
    }
    Err(ReadbackError::Timeout{observed})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry { table_bytes: u64, address_bytes: u64 }
impl Geometry {
    pub fn table_bytes(self) -> u64 { self.table_bytes }
    pub fn address_bytes(self) -> u64 { self.address_bytes }
    pub fn decode(gmch_control: u16, bar_bytes: u64) -> Result<Self, Error> {
        let ggms = (gmch_control >> 6) & 3;
        if ggms == 0 || bar_bytes != 16 << 20 { return Err(Error::Geometry); }
        let table_bytes = (1u64 << ggms) << 20;
        Ok(Self { table_bytes, address_bytes: table_bytes / 8 * PAGE })
    }

    pub fn entry_offset(self, address: u64) -> Result<u64, Error> {
        if address % PAGE != 0 || address >= self.address_bytes { return Err(Error::Range); }
        Ok(TABLE_OFFSET + address / PAGE * 8)
    }
}

pub fn system_pte(address: u64, pat: u8) -> Result<u64, Error> {
    if address & !ADDRESS_MASK != 0 { return Err(Error::Address); }
    if pat > 3 { return Err(Error::Pat); }
    // Bit 1 (local memory) stays clear. PAT occupies bits 53:52, unlike PPGTT.
    Ok(address | 1 | ((pat as u64) << 52))
}

#[derive(Debug, Clone, Copy)]
pub struct Mapping { pub gpu: u64, pub dma: u64, pub bytes: u64, pub pat: u8 }

/// Validate the entire batch before any MMIO write. Page zero remains a guard;
/// aliases of backing memory are deliberately excluded from this boot mapping.
pub fn validate(geometry: Geometry, mappings: &[Mapping]) -> Result<(), Error> {
    for (index, mapping) in mappings.iter().enumerate() {
        if mapping.gpu == 0 || mapping.bytes == 0 || mapping.bytes % PAGE != 0 {
            return Err(Error::Range);
        }
        geometry.entry_offset(mapping.gpu)?;
        let end = mapping.gpu.checked_add(mapping.bytes).ok_or(Error::Range)?;
        if end > geometry.address_bytes { return Err(Error::Range); }
        system_pte(mapping.dma, mapping.pat)?;
        let dma_end = mapping.dma.checked_add(mapping.bytes).ok_or(Error::Address)?;
        system_pte(dma_end - PAGE, mapping.pat)?;
        for other in &mappings[..index] {
            if (mapping.gpu < other.gpu + other.bytes && other.gpu < end)
                || (mapping.dma < other.dma + other.bytes && other.dma < dma_end) {
                return Err(Error::Overlap);
            }
        }
    }
    Ok(())
}

pub trait TableBus {
    type Fault;
    /// An uncached, aligned 64-bit MMIO store, never a WC burst or memcpy.
    fn write_pte(&mut self, bar_offset: u64, value: u64) -> Result<(), Self::Fault>;
    fn publish(&mut self);
    /// GuC is still reset: write GEN12_GUC_TLB_INV_CR (0xcee8), bit 0.
    /// Once GuC CT invalidation is enabled, this boot-only method is unsuitable.
    fn invalidate_boot_guc(&mut self) -> Result<(), Self::Fault>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum InstallError<E> { Layout(Error), Io(E) }

/// Replace one validated GGTT range. The caller owns its virtual address and
/// keeps all backing alive until both GuCs acknowledge the invalidation.
pub fn write_range<B:TableBus>(bus:&mut B, geometry:Geometry, mapping:Mapping,
    scratch:Option<u64>) -> Result<(),InstallError<B::Fault>> {
    validate(geometry,core::slice::from_ref(&mapping)).map_err(InstallError::Layout)?;
    let first=geometry.entry_offset(mapping.gpu).map_err(InstallError::Layout)?;
    for page in 0..mapping.bytes/PAGE {
        let dma=scratch.unwrap_or(mapping.dma+page*PAGE);
        let pte=system_pte(dma,mapping.pat).map_err(InstallError::Layout)?;
        bus.write_pte(first+page*8,pte).map_err(InstallError::Io)?;
    }
    bus.publish();
    Ok(())
}

/// Replace inherited translations before starting engines. The caller holds the
/// reset function, forcewake, PAT configuration and all admitted DMA buffers,
/// including a dedicated zeroed scratch page. Bus mastering for aperture access
/// must use the admitted domain. On failure retain backing and do not start
/// engines: a partially written hardware table is not rolled back.
pub fn install_boot<B: TableBus>(bus: &mut B, geometry: Geometry,
    scratch_dma: u64, scratch_pat: u8, mappings: &[Mapping]) -> Result<(), InstallError<B::Fault>> {
    validate(geometry, mappings).map_err(InstallError::Layout)?;
    let scratch = system_pte(scratch_dma, scratch_pat).map_err(InstallError::Layout)?;
    for m in mappings {
        if scratch_dma >= m.dma && scratch_dma < m.dma + m.bytes {
            return Err(InstallError::Layout(Error::Overlap));
        }
    }
    // Fill every entry, not only the new allocations: FLR need not erase GGTT.
    for offset in (0..geometry.table_bytes).step_by(8) {
        bus.write_pte(TABLE_OFFSET + offset, scratch).map_err(InstallError::Io)?;
    }
    for m in mappings {
        let first = geometry.entry_offset(m.gpu).map_err(InstallError::Layout)?;
        for page in 0..m.bytes / PAGE {
            let pte = system_pte(m.dma + page * PAGE, m.pat).map_err(InstallError::Layout)?;
            bus.write_pte(first + page * 8, pte).map_err(InstallError::Io)?;
        }
    }
    bus.publish();
    bus.invalidate_boot_guc().map_err(InstallError::Io)
}
