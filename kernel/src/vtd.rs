//! Legacy VT-d root/context tables and second-level translation for one owned
//! contiguous DMA buffer. Construct offline before publishing RTADDR.
const PAGE: u64 = 4096;
#[cfg(test)]
const ADDRESS_MASK: u64 = (1 << 52) - PAGE;

/// Compatibility-format MSI is usable when interrupt remapping is disabled.
/// GSTS.IRES is independent of DMA address translation (GSTS.TES).
pub(crate) fn compatible_msi(global_status: u32) -> bool {
    global_status & (1 << 25) == 0
}

#[test]
fn interrupt_remapping_gate_is_independent_of_dma_translation() {
    for status in [0, 1 << 31, 1 << 30] {
        assert!(compatible_msi(status));
        assert!(!compatible_msi(status | (1 << 25)));
    }
}

/// Offset of the register invalidation interface used with legacy root tables.
pub(crate) fn legacy_iotlb(version: u32, ecap: u64) -> Option<usize> {
    if version & !0xff != 0 || version >> 4 == 0 {
        return None;
    }
    let address = ((ecap >> 8) & 0x3ff) as usize * 16;
    (address >= 0x80 && address + 16 <= PAGE as usize).then_some(address + 8)
}

pub(crate) struct Layout {
    levels: usize,
    first: u64,
    last: u64,
    host_bits: u8,
}

impl Layout {
    pub(crate) fn new(cap: u64, host_bits: u8, physical: u64, bytes: u64) -> Option<Self> {
        if !(12..=52).contains(&host_bits) || bytes == 0 || bytes % PAGE != 0 || physical % PAGE != 0 {
            return None;
        }
        let end = physical.checked_add(bytes)?;
        if end > 1 << host_bits { return None; }
        let supported = (cap >> 8) & 0x1f;
        let levels = (2usize..=5).find(|&n| supported & (1 << (n-2)) != 0 && end <= 1 << (12 + 9*n))?;
        Some(Self { levels, first: physical / PAGE, last: (end - 1) / PAGE, host_bits })
    }

    // A level-1 page covers 512 frames, a level-2 page covers 512^2, etc.
    fn tables(&self, level: usize) -> u64 {
        (self.last >> (9 * level)) - (self.first >> (9 * level)) + 1
    }

    pub(crate) fn pages(&self) -> u64 {
        2 + (1..=self.levels).map(|level| self.tables(level)).sum::<u64>()
    }

    pub(crate) fn write(&self, storage: &mut [u8], base: u64, bus: u8, devfn: u8) -> Option<()> {
        let bytes = self.pages().checked_mul(PAGE)?;
        if base == 0 || base % PAGE != 0 || base.checked_add(bytes)? > 1 << self.host_bits
            || storage.len() as u64 != bytes { return None; }
        storage.fill(0);
        let mut entry = |table: u64, slot: u64, value: u64| {
            let offset = (table * PAGE + slot * 8) as usize;
            storage[offset..offset+8].copy_from_slice(&value.to_le_bytes());
        };
        entry(0, u64::from(bus)*2, (base + PAGE) | 1);
        entry(1, u64::from(devfn)*2, (base + 2*PAGE) | 1);
        entry(1, u64::from(devfn)*2+1, ((u64::from(devfn) + 1) << 8) | (self.levels as u64 - 2));
        let mut parent = 2;
        for level in (2..=self.levels).rev() {
            let child = parent + self.tables(level);
            let first_child = self.first >> (9*(level-1));
            for index in 0..self.tables(level-1) {
                let number = first_child + index;
                let table = parent + ((number >> 9) - (first_child >> 9));
                entry(table, number & 511, (base + (child+index)*PAGE) | 3);
            }
            parent = child;
        }
        for frame in self.first..=self.last {
            entry(parent + ((frame >> 9) - (self.first >> 9)), frame & 511, frame*PAGE | 3);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_register_window_on_mind() {
        assert_eq!(legacy_iotlb(0x70, 0x12ca9a00f0efde), Some(0xef8));
        assert_eq!(legacy_iotlb(0x70, 0x10000), None);
        assert_eq!(legacy_iotlb(0, 0xef00), None);
    }
    #[test]
    fn maps_only_requester_and_owned_frames_across_leaf_boundary() {
        let start = 0x3ff000;
        let base = 0x100000;
        let layout = Layout::new(1<<9, 39, start, 8192).unwrap();
        let mut storage = vec![0xff; (layout.pages()*PAGE) as usize];
        layout.write(&mut storage, base, 2, 24).unwrap();
        let read = |addr:u64, slot:u64| {
            let offset = (addr-base+slot*8) as usize;
            u64::from_le_bytes(storage[offset..offset+8].try_into().unwrap())
        };
        assert_eq!(read(base, 2), 0);
        let context = read(base, 4) & ADDRESS_MASK;
        assert_eq!(read(context, 46), 0);
        assert_eq!(read(context, 49), 0x1901);
        for (pa, expected) in [(start-PAGE, 0), (start, start|3), (start+PAGE, (start+PAGE)|3), (start+2*PAGE, 0)] {
            let mut table = read(context, 48) & ADDRESS_MASK;
            for shift in [30, 21] { table = read(table, (pa >> shift) & 511) & ADDRESS_MASK; }
            assert_eq!(read(table, (pa >> 12) & 511), expected);
        }
        assert!(Layout::new(1<<9, 39, 1<<39, PAGE).is_none());
    }
}

#[cfg(not(test))]
pub(crate) struct Translation {
    pub(crate) requester: aluminos_pci::Address,
    tables: crate::frame_owner::Pages<'static>,
    buffer: crate::frame_owner::Pages<'static>,
}

#[cfg(not(test))]
impl Translation {
    pub(crate) fn for_buffer(
        frames: &'static crate::frame_owner::Frames,
        buffer: crate::frame_owner::Pages<'static>,
        requester: aluminos_pci::Address,
        cap: u64,
        host_bits: u8,
    ) -> Result<Self, crate::dma::Error> {
        use crate::dma::Error;
        let range = buffer.range();
        let layout = Layout::new(cap, host_bits, range.start().get(), range.end().get() - range.start().get())
            .ok_or(Error::Aperture)?;
        let mut tables = frames.allocate(layout.pages(), 1).map_err(|_| Error::Bounds)?;
        let base = tables.range().start().get();
        layout.write(tables.as_bytes_mut(), base, requester.bus, requester.device() << 3 | requester.function())
            .ok_or(Error::Bounds)?;
        crate::arch::dma::clean_owned_pages(tables.as_bytes_mut())?;
        Ok(Self { requester, tables, buffer })
    }

    pub(crate) fn root_address(&self) -> u64 { self.tables.range().start().get() }
    pub(crate) fn into_parts(self) -> (crate::frame_owner::Pages<'static>, crate::frame_owner::Pages<'static>) {
        (self.tables, self.buffer)
    }
}

#[cfg(not(test))]
pub(crate) fn wait_for(mut complete: impl FnMut() -> bool) -> Result<(), aluminos_acpi::host::HostError> {
    for _ in 0..1_000_000 {
        if complete() { return Ok(()); }
        core::hint::spin_loop();
    }
    Err(aluminos_acpi::host::HostError::Mapping)
}
