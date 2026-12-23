// SPDX-License-Identifier: GPL-2.0
//! R615 nvos.h NVOS46 / NVOS47 on x86-64, NV50_MEMORY_VIRTUAL only.
//! Handle resolution, physical installation and lifetime belong to the
//! registry, not the wire decoder. Only aligned full pages are supported.
#![forbid(unsafe_code)]

pub(crate) const MAP: u8 = 0x57;
pub(crate) const UNMAP: u8 = 0x58;
pub(crate) const MAP_SIZE: usize = 64;
pub(crate) const UNMAP_SIZE: usize = 48;

const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_LIMIT: u32 = 0x2e;
const INVALID_OFFSET: u32 = 0x37;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const NOT_SUPPORTED: u32 = 0x56;

fn word(data: &[u8], at: usize) -> u32 {
    let mut bytes = [0; 4];
    bytes.copy_from_slice(&data[at..at + 4]);
    u32::from_le_bytes(bytes)
}

fn address(data: &[u8], at: usize) -> u64 {
    u64::from(word(data, at)) | (u64::from(word(data, at + 4)) << 32)
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Map {
    pub(crate) client: u32,
    pub(crate) device: u32,
    pub(crate) reservation: u32,
    pub(crate) memory: u32,
    pub(crate) offset: u64,
    pub(crate) size: u64,
    pub(crate) page_size: u32,
    pub(crate) snoop: bool,
    pub(crate) kernel_mapping: bool,
    pub(crate) virtual_kind: bool,
    fixed: bool,
    dma_offset: u64,
}

impl Map {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != MAP_SIZE {
            return Err(INVALID_PARAM_STRUCT);
        }
        let flags = word(data, 32);
        // No peer access, deferred TLB invalidation, overrides, or access
        // restrictions that the physical mapper would silently weaken.
        if flags & !0x8338 != 0 || word(data, 36) != 0 || word(data, 40) != 0 {
            return Err(NOT_SUPPORTED);
        }
        let page_size = match (flags >> 8) & 0xf {
            0 => 0,
            1 => 4096,
            2 => 65536,
            _ => return Err(NOT_SUPPORTED),
        };
        let offset = address(data, 16);
        let raw_size = address(data, 24);
        let dma_offset = address(data, 48);
        if raw_size == 0 {
            return Err(INVALID_ARGUMENT);
        }
        let size = if page_size == 0 && offset & 4095 == 0 {
            raw_size
                .checked_next_multiple_of(4096)
                .ok_or(INVALID_ARGUMENT)?
        } else {
            raw_size
        };
        if (offset | size) & (u64::from(page_size.max(4096)) - 1) != 0 {
            return Err(INVALID_ARGUMENT);
        }
        Ok(Self {
            client: word(data, 0),
            device: word(data, 4),
            reservation: word(data, 8),
            memory: word(data, 12),
            offset,
            size,
            page_size,
            snoop: flags & 0x10 != 0,
            kernel_mapping: flags & 0x20 != 0,
            virtual_kind: flags & 8 != 0,
            fixed: flags & 0x8000 != 0,
            dma_offset,
        })
    }

    /// Only non-CTXDMA is supported. A fixed DMA offset is absolute,
    /// otherwise it is relative to the reservation's start.
    pub(crate) fn resolve(&self, base: u64, length: u64, physical_size: u64) -> Result<u64, u32> {
        if self
            .offset
            .checked_add(self.size)
            .is_none_or(|end| end > physical_size)
        {
            return Err(INVALID_LIMIT);
        }
        let va = if self.fixed {
            self.dma_offset
        } else {
            base.checked_add(self.dma_offset).ok_or(INVALID_OFFSET)?
        };
        if va < base || va & (u64::from(self.page_size.max(4096)) - 1) != 0 {
            return Err(INVALID_OFFSET);
        }
        let end = base.checked_add(length).ok_or(INVALID_LIMIT)?;
        if va.checked_add(self.size).is_none_or(|v| v > end) {
            return Err(INVALID_LIMIT);
        }
        Ok(va)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Unmap {
    pub(crate) client: u32,
    pub(crate) device: u32,
    pub(crate) reservation: u32,
    pub(crate) memory: u32,
    pub(crate) va: u64,
    pub(crate) size: u64,
}

impl Unmap {
    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != UNMAP_SIZE {
            return Err(INVALID_PARAM_STRUCT);
        }
        if word(data, 16) != 0 {
            return Err(NOT_SUPPORTED); // no deferred invalidation
        }
        let va = address(data, 24);
        let raw_size = address(data, 32);
        let size = if raw_size == 0 {
            0
        } else {
            raw_size
                .checked_next_multiple_of(4096)
                .ok_or(INVALID_ARGUMENT)?
        };
        if va & 4095 != 0 || va.checked_add(size).is_none() {
            return Err(INVALID_ARGUMENT);
        }
        Ok(Self {
            client: word(data, 0),
            device: word(data, 4),
            reservation: word(data, 8),
            memory: word(data, 12),
            va,
            size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet() -> [u8; MAP_SIZE] {
        let mut data = [0; MAP_SIZE];
        for (i, w) in [0xc1d00014u32, 0xbeef0003, 0xcaf00004, 1, 0, 0, 0x20000]
            .into_iter()
            .enumerate()
        {
            data[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        data
    }

    #[test]
    fn nvos46_relative_and_absolute_ranges_check_both_allocations() {
        let mut data = packet();
        let base = 0x4000000;
        let req = Map::parse(&data).unwrap();
        assert_eq!(req.resolve(base, 0x20000, 0x20000), Ok(base));
        assert_eq!(req.resolve(base, 0x1ffff, 0x20000), Err(INVALID_LIMIT));
        assert_eq!(req.resolve(base, 0x20000, 0x1ffff), Err(INVALID_LIMIT));
        data[48..56].copy_from_slice(&4096u64.to_le_bytes());
        assert_eq!(
            Map::parse(&data).unwrap().resolve(base, 0x21000, 0x20000),
            Ok(base + 4096)
        );
        data[32..36].copy_from_slice(&0x8130u32.to_le_bytes());
        let req = Map::parse(&data).unwrap();
        assert!(req.kernel_mapping && req.snoop && req.page_size == 4096);
        assert_eq!(req.resolve(base, 0x21000, 0x20000), Err(INVALID_OFFSET));
        data[48..56].copy_from_slice(&(base + 4096).to_le_bytes());
        assert_eq!(
            Map::parse(&data).unwrap().resolve(base, 0x21000, 0x20000),
            Ok(base + 4096)
        );
        data[16..24].copy_from_slice(&(u64::MAX - 4095).to_le_bytes());
        assert_eq!(
            Map::parse(&data).unwrap().resolve(base, 0x21000, u64::MAX),
            Err(INVALID_LIMIT)
        );
    }

    #[test]
    fn rejects_bad_sizes_and_unhandled_modes() {
        assert_eq!((MAP, UNMAP), (0x57, 0x58));
        let mut data = packet();
        assert_eq!(Map::parse(&data[..63]), Err(INVALID_PARAM_STRUCT));
        assert_eq!(Unmap::parse(&data), Err(INVALID_PARAM_STRUCT));
        for f in [1u32, 2, 4, 0x40, 0x300, 0x10000, 1 << 31] {
            data[32..36].copy_from_slice(&f.to_le_bytes());
            assert_eq!(Map::parse(&data), Err(NOT_SUPPORTED));
        }
        data[32..36].copy_from_slice(&0x200u32.to_le_bytes());
        data[24..32].copy_from_slice(&4096u64.to_le_bytes());
        assert_eq!(Map::parse(&data), Err(INVALID_ARGUMENT));
        let mut unmap = [0; UNMAP_SIZE];
        unmap[24..32].copy_from_slice(&0xdf_fe00_0000u64.to_le_bytes());
        assert_eq!(Unmap::parse(&unmap).unwrap().va, 0xdf_fe00_0000);
        unmap[16] = 1;
        assert_eq!(Unmap::parse(&unmap), Err(NOT_SUPPORTED));
    }

    #[test]
    fn nvos46_subpage_default_size_rounds_up_to_page() {
        let mut data = packet();
        data[24..32].copy_from_slice(&0xb0u64.to_le_bytes());
        let req = Map::parse(&data).unwrap();
        assert_eq!(req.size, 4096);
        let mut unmap = [0u8; UNMAP_SIZE];
        unmap[24..32].copy_from_slice(&0x10_0000u64.to_le_bytes());
        unmap[32..40].copy_from_slice(&0xb0u64.to_le_bytes());
        assert_eq!(Unmap::parse(&unmap).unwrap().size, 4096);
    }
}
