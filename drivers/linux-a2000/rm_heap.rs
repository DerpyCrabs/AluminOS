// SPDX-License-Identifier: GPL-2.0
//! R615 x86-64 NVOS32.AllocSize, RM_ALLOC physical memory and NVOS33 + Linux fd
//! (nvos.h, rmapi_deprecated_vidheapctrl.c, standard_mem.c, video_mem.c,
//! system_mem.c, escape.c). The caller must own the client,
//! verify the device, space and mapping fd, and retain the actual backing.
#![forbid(unsafe_code)]

const INVALID_ARGUMENT: u32 = 0x1f;
const INVALID_FLAGS: u32 = 0x29;
const INVALID_LIMIT: u32 = 0x2e;
const INVALID_OFFSET: u32 = 0x37;
const INVALID_OWNER: u32 = 0x39;
const INVALID_PARAM_STRUCT: u32 = 0x3a;
const NOT_SUPPORTED: u32 = 0x56;
const SMALL: u64 = 4096;
const BIG: u64 = 65536;
const END: u64 = 1 << 48;
const FORCE_ALIGNMENT: u32 = 0x100;
const FIXED: u32 = 0x10;
const SYSTEM_MEMORY: u32 = 0x3e;
const LOCAL_USER: u32 = 0x40;
const MAP_NOT_REQUIRED: u32 = 0x8000;
const Z_FIELDS: u32 = 0x003c_0007; // ZS_PACKING, Z_TYPE and DEPTH

// R615 memmgrChooseKindZ_TU102 and dev_mmu.h. Only accept the storage
// widths of the corresponding formats. Return kind and bytes per pixel.
// Z32 float uses generic memory.
fn depth_layout(attr: u32) -> Option<(u8, u64)> {
    let packing = (attr >> 19) & 7;
    let float = attr & (1 << 18) != 0;
    match (packing, float, attr & 7) {
        (7, false, 2) => Some((1, 2)),     // Z16
        (0, _, 1) => Some((2, 1)),         // S8
        (1 | 4, false, 4) => Some((3, 4)), // S8Z24, X8Z24
        (5, true, 5) => Some((4, 8)),      // ZF32_X24S8
        (0 | 3, false, 4) => Some((5, 4)), // Z24S8, Z24X8
        (2, true, 4) => Some((6, 4)),      // ZF32
        _ => None,
    }
}
// Only the user library places VMAs and preserves reservations. Return
// these bits unchanged without using the supplied VA as a kernel address.
const FIXED_RESERVE: u32 = 0xc0000;
const DIRECT: u32 = 1 << 15;
const REFLECTED: u32 = 2 << 15;

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}

fn wide(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

// Size-only sparse views have no dimensions. Validate a supplied width
// and height against the unrounded allocation, before page padding.
fn sparse_extent(data: &[u8], pixel_bytes: u64) -> bool {
    let width = u64::from(word(data, 76));
    let height = u64::from(word(data, 80));
    (width == 0 && height == 0)
        || (width != 0 && height != 0 && width * height <= wide(data, 88) / pixel_bytes)
}

fn put(data: &mut [u8], at: usize, n: u32) {
    data[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

fn put64(data: &mut [u8], at: usize, n: u64) {
    data[at..at + 8].copy_from_slice(&n.to_le_bytes());
}

/// NVOS32.AllocOsDesc with a writable, cacheable host pointer. No fd,
/// DMA-BUF, physical-address or I/O-space descriptors are accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HostRange {
    pub(crate) client: u32,
    pub(crate) device: u32,
    pub(crate) memory: u32,
    pub(crate) start: usize,
    pub(crate) size: usize,
}

impl HostRange {
    // NVOS02 on the linked GPU file. Only a cached user VA in the
    // calling process is supported. Never interpret it as a physical PA.
    pub(crate) fn from_nvos02(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 56 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if word(data, 12) != 0x71
            || !matches!(
                word(data, 16),
                0x4000_1010 | 0x4004_1010 | 0x4001_1010 | 0x4005_1010 | 0x4000_2010 | 0x4004_2010
            )
            || word(data, 48) != u32::MAX
        {
            return Err(NOT_SUPPORTED);
        }
        let (client, device, memory) = (word(data, 0), word(data, 4), word(data, 8));
        if client == 0 || device == 0 || memory == 0 {
            return Err(INVALID_ARGUMENT);
        }
        let size = wide(data, 32).checked_add(1).ok_or(INVALID_LIMIT)?;
        if size % SMALL != 0 {
            return Err(INVALID_LIMIT);
        }
        Self::checked(client, device, memory, wide(data, 24), size)
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 184 || word(data, 8) != 27 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let client = word(data, 0);
        let device = word(data, 4);
        let memory = word(data, 40);
        if client == 0 || device == 0 || memory == 0 {
            return Err(INVALID_ARGUMENT);
        }
        if word(data, 12) != 0
            || word(data, 16) != 0
            || word(data, 44) != 0
            || word(data, 48) != 0x400d
            || word(data, 52) != 0x2a80_0000
            || word(data, 56) != 4
            || word(data, 80) != 0
        {
            return Err(NOT_SUPPORTED);
        }
        let start = wide(data, 64);
        let size = wide(data, 72)
            .checked_add(1)
            .and_then(|n| n.checked_next_multiple_of(SMALL))
            .ok_or(INVALID_LIMIT)?;
        Self::checked(client, device, memory, start, size)
    }

    fn checked(client: u32, device: u32, memory: u32, start: u64, size: u64) -> Result<Self, u32> {
        if start == 0
            || start & (SMALL - 1) != 0
            || size > 2 << 30
            || start.checked_add(size).is_none_or(|end| end > 1 << 47)
        {
            return Err(INVALID_ARGUMENT);
        }
        Ok(Self {
            client,
            device,
            memory,
            start: start as usize,
            size: size as usize,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    System,
    Vram,
    Virtual,
    Sparse,
}

// Both allocation ABIs negotiate the same real page size and physicality.
// VRAM leases are contiguous. System memory uses individual host pages.
fn physical_layout(attr: u32) -> Result<(Kind, u64, u32), u32> {
    match attr {
        0x2200_0000 | 0x2280_0000 | 0x4200_0000 | 0x4280_0000 | 0x2a00_0000 | 0x2a80_0000
        | 0x4a00_0000 | 0x4a80_0000 => Ok((Kind::System, SMALL, attr | 0x0880_0000)),
        0x4b00_0000 => Ok((Kind::System, BIG, attr)),
        0x0080_0000 | 0x2080_0000 | 0x4080_0000 => Ok((Kind::Vram, SMALL, 0x1080_0000)),
        // COMPR_ANY permits untagged backing. A non-contiguous request
        // also permits adjacent pages. Report the actual single extent.
        // Discrete VIDMEM maps write-combined on BAR1 regardless of the
        // caller's CACHED/WC/UNCACHED coherency hint (e.g. CUDA VMM cuMemCreate).
        0 | 0x0100_0000 | 0x0100_2000 | 0x0900_0000 | 0x0900_2000 | 0x2000_0000
        | 0x2100_0000 | 0x2100_2000 | 0x2900_0000 | 0x2900_2000 | 0x4000_0000
        | 0x4100_0000 | 0x4100_2000 | 0x4900_0000 | 0x4900_2000 => {
            Ok((Kind::Vram, BIG, 0x1100_0000))
        }
        _ => Err(NOT_SUPPORTED),
    }
}

fn geometry(request: u64, align: u64, page: u64, flags: u32) -> Result<(u64, u64), u32> {
    let size = request
        .checked_next_multiple_of(page)
        .ok_or(INVALID_LIMIT)?;
    if size == 0 || size > END {
        return Err(INVALID_LIMIT);
    }
    if flags & FORCE_ALIGNMENT != 0 {
        if !align.is_power_of_two() || align > END {
            return Err(INVALID_ARGUMENT);
        }
    } else if align != 0 {
        return Err(INVALID_ARGUMENT);
    }
    Ok((size, align.max(page)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Allocation {
    pub(crate) client: u32,
    pub(crate) device: u32,
    pub(crate) space: u32,
    pub(crate) memory: u32,
    pub(crate) kind: Kind,
    // GMMU kind. S8, Z24S8 and ordinary textures can share
    // identical attr bits, so retain the result of decoding the input type.
    pub(crate) page_kind: u8,
    pub(crate) size: u64,
    pub(crate) alignment: u64,
    pub(crate) offset: Option<u64>,
    pub(crate) range: Option<(u64, u64)>,
    pub(crate) wc: bool,
    pub(crate) gpu_cacheable: bool,
    pub(crate) attr: u32,
    attr2: u32,
    flags: u32,
}

impl Allocation {
    /// NVKMS GEM has no RM client handle until imported by a GPU client.
    /// Keep smaller sub-page and CPU/NO_SCANOUT surfaces on shmem.
    pub(crate) fn scanout(bytes: u64, block: bool, no_scanout: bool) -> Option<Self> {
        if !block || no_scanout || bytes == 0 || bytes % BIG != 0 || bytes > 16 << 20 {
            return None;
        }
        Some(Self {
            client: 0,
            device: 0,
            space: 0,
            memory: 0,
            kind: Kind::Vram,
            page_kind: 6,
            size: bytes,
            alignment: BIG,
            offset: None,
            range: None,
            wc: true,
            gpu_cacheable: true,
            attr: 0x1102_0004,
            attr2: 5,
            flags: MAP_NOT_REQUIRED,
        })
    }

    pub(crate) fn cpu_visible(&self) -> bool {
        self.flags & MAP_NOT_REQUIRED == 0
    }

    #[cfg(test)]
    fn parse(data: &[u8]) -> Result<Self, u32> {
        Self::parse_for(data, false)
    }

    pub(crate) fn parse_for(data: &[u8], raw64k: bool) -> Result<Self, u32> {
        if data.len() != 184 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let client = word(data, 0);
        let device = word(data, 4);
        let space = word(data, 12);
        let memory = word(data, 44);
        let flags = word(data, 52);
        let attr = word(data, 56);
        let attr2 = word(data, 144);
        if client == 0 || device == 0 {
            return Err(INVALID_ARGUMENT);
        }
        // The ICD also reserves a block-linear 32-bit texture to query the
        // sparse format. No physical backing or compression tags are created
        // by this operation. Keep dimensions out of every physical request.
        // Sparse reservations carry no physical allocation. Their virtual
        // image layout is identical for a list of pages and a single extent.
        let layout = if flags == 0x040a_c10d && attr & 0x1800_0000 == 0x0800_0000 {
            attr & !0x0800_0000
        } else {
            attr
        };
        let ty = word(data, 48);
        // A depth/stencil surface may opt out of compression.
        // Strip COMPR_ANY in the reply and never claim tag backing. Type 0
        // VA requests can repeat a physical result with explicit Z fields.
        let depth = match (ty, flags, layout & !Z_FIELDS) {
            (1 | 16, 0xc00d | 0xc10d, 0x20000 | 0x22000 | 0x1020000 | 0x1022000)
            | (1 | 16, 0x040a_c10d, 0x1020000 | 0x1022000)
            | (1 | 16, 0xa0000 | 0xa0100, 0x1102_0000) => true,
            (0, 0xa0000 | 0xa0100, 0x1102_0000) => attr & (Z_FIELDS & !7) != 0,
            _ => false,
        };
        let z_kind = if depth {
            let (k, pixel_bytes) = depth_layout(layout).ok_or(NOT_SUPPORTED)?;
            let size_valid = if flags == 0x040a_c10d {
                sparse_extent(data, pixel_bytes)
            } else {
                wide(data, 76) == 0
            };
            if (ty == 16 && k != 2) || !size_valid {
                return Err(NOT_SUPPORTED);
            }
            Some(k)
        } else {
            None
        };
        let texture = ty == 2
            && flags == 0x040a_c10d
            && match layout {
                0x0102_2004 => sparse_extent(data, 4),
                // Size-only image bindings have no width or height. The
                // ICD reserves both the system and local view of a tile.
                0x4202_0004 | 0x0102_0004 => wide(data, 76) == 0,
                _ => false,
            };
        // Only dedicated, non-exportable NVOS32_TYPE_TEXTURE with
        // COMPR_ANY. Shared pools and sparse aliases use a separate
        // mapping contract, including FORCE_COMPRESSED_MAP.
        let raw_image = raw64k
            && ty == 2
            && flags == 0xc00d
            && attr & 0x3000 == 0x2000
            && attr2 == 4;
        let raw_view = raw64k
            && ty == 0
            && flags == 0xa0000
            && matches!(attr, 0x1102_1001..=0x1102_1006)
            && attr2 == 5;
        // WSI exports NVOS32_TYPE_IMAGE with explicit pixel dimensions.
        // Its size includes tile padding. The entire image must fit.
        // X11/XWayland WSI (e.g., Mesa Zink) sets FORCE_ALIGNMENT (0xc100)
        // and NVOS32_ATTR2_ISO (0x40000).
        let iso = attr2 & 0x40000;
        let attr2_base = attr2 & !0x40000;
        let scanout = ty == 0
            && matches!(flags, 0xc000 | 0xc100)
            && attr == 0x20004
            && attr2_base == 4
            && word(data, 76) != 0
            && sparse_extent(data, 4);
        let local_image = scanout
            || ty == 2
                && wide(data, 76) == 0
                && (1..=6).contains(&(attr & 7))
                && matches!(attr & !0x2007, 0x0002_0000 | 0x0102_0000 | 0x0802_0000)
                && matches!(flags, 0xc00d | 0xc10d);
        if word(data, 8) != 2
            || data[16..18] != [0; 2]
            || (!texture && !local_image && !depth && (ty != 0 || wide(data, 76) != 0))
            || data[60..68].iter().any(|&b| b != 0)
            || word(data, 148) != 0
            || !matches!(word(data, 152), 0 | u32::MAX)
        {
            return Err(NOT_SUPPORTED);
        }
        let lo = wide(data, 128);
        let hi = wide(data, 136);
        let (kind, page, result_attr, result_attr2, range) = match flags {
            // SPARSE | VIRTUAL | USE_BEGIN_END | MEMORY_HANDLE_PROVIDED.
            // R615 requests a high-to-low allocation in BIG-page units.
            0x040a_c10d
                if space != 0
                    && memory != 0
                    && (texture || depth || matches!(attr, 0x0100_0000 | 0x0900_0000))
                    && matches!(attr2, 4 | 8) =>
            {
                if lo > hi || hi >= END {
                    return Err(INVALID_LIMIT);
                }
                let result = match layout {
                    _ if depth => 0x1702_0000 | (layout & Z_FIELDS),
                    0x4202_0004 => 0x5602_0004,
                    // Size-only binding has no compression tags. Negotiate
                    // generic block-linear as for COMPR_NONE.
                    0x0102_2004 if wide(data, 76) == 0 => 0x1702_0004,
                    0x0102_0004 | 0x0102_2004 => 0x1600_0000 | layout,
                    _ => 0x1700_0000,
                };
                (Kind::Sparse, BIG, result, attr2 | 1, Some((lo, hi)))
            }
            // Fixed virtual reservation. MEMORY_HANDLE_PROVIDED is clear.
            0x80110 if space != 0 && attr == 0 && attr2 == 0 => {
                (Kind::Virtual, SMALL, 0x1600_0000, 5, None)
            }
            // External block-linear GBM images are backed by shmem. Their
            // virtual view must work even for discontiguous 4 KiB DMA pages.
            0xa0000 if space != 0 && attr == 0x4202_0004 && attr2 == 4 => {
                if lo > hi || hi >= END {
                    return Err(INVALID_LIMIT);
                }
                (Kind::Virtual, SMALL, 0x5682_0004, attr2 | 1, Some((lo, hi)))
            }
            // USE_BEGIN_END. The upper bound is inclusive.
            0xa0000 | 0xa0100
                if space != 0
                    && ((matches!(attr2_base, 5 | 9)
                        && (iso == 0 || matches!(attr, 0x1102_0001..=0x1102_0006)))
                        || (attr == 0x2a80_0000 && attr2 == 4)) =>
            {
                let page = match attr {
                    0x2a80_0000 | 0x4a80_0000 | 0x1080_0000 => SMALL,
                    0x1100_0000 | 0x1102_0001..=0x1102_0006 | 0x4b00_0000 => BIG,
                    _ if raw_view => BIG,
                    _ if depth => BIG,
                    _ => return Err(NOT_SUPPORTED),
                };
                if lo > hi || hi >= END {
                    return Err(INVALID_LIMIT);
                }
                (
                    Kind::Virtual,
                    page,
                    (attr & (0xe182_0000 | Z_FIELDS)) | 0x1600_0000 | if raw_view { 0x1000 } else { 0 },
                    attr2 | 1,
                    Some((lo, hi)),
                )
            }
            // FORCE_ALIGN_HOST_PAGE, MEMORY_HANDLE_PROVIDED and the ICD's
            // optional MAP_NOT_REQUIRED / PERSISTENT_VIDMEM variants.
            0xc000 | 0xc100 | 0x400d | 0x410d | 0xc00d | 0xc10d | 0x1400d | 0x1410d | 0x1c00d
            | 0x1c10d
                if space == 0
                    && matches!(attr2_base, 4 | 8)
                    && (iso == 0 || scanout)
                    && (!matches!(flags, 0xc000 | 0xc100) || scanout) =>
            {
                if memory == 0 {
                    return Err(INVALID_ARGUMENT);
                }
                let (kind, page, result) = if local_image && raw_image {
                    (Kind::Vram, BIG, 0x1102_1000 | (attr & 7))
                } else if local_image || depth {
                    (Kind::Vram, BIG, 0x1102_0000 | (attr & Z_FIELDS))
                } else {
                    physical_layout(attr)?
                };
                (kind, page, result, attr2 | 1, None)
            }
            _ => return Err(INVALID_FLAGS),
        };
        let (size, alignment) = geometry(wide(data, 88), wide(data, 96), page, flags)?;
        let offset = (flags & FIXED != 0).then(|| wide(data, 104));
        if let Some(base) = offset {
            if base % alignment != 0 || base > END - size {
                return Err(INVALID_OFFSET);
            }
        } else if wide(data, 104) != 0 {
            return Err(INVALID_OFFSET);
        }
        if let Some((lo, hi)) = range {
            let start = (lo + alignment - 1) & !(alignment - 1);
            if start + size - 1 > hi {
                return Err(INVALID_LIMIT);
            }
        }
        Ok(Self {
            client,
            device,
            space,
            memory: if kind == Kind::Virtual { 0 } else { memory },
            kind,
            page_kind: z_kind.unwrap_or(if raw_image || raw_view {
                8
            } else if result_attr & 0x30000 == 0x20000 {
                6
            } else {
                0
            }),
            size,
            alignment,
            offset,
            range,
            wc: kind == Kind::Vram || attr >> 29 == 2,
            gpu_cacheable: result_attr2 & 12 == 4,
            attr: result_attr,
            attr2: result_attr2,
            flags,
        })
    }

    /// x86-64 NV_MEMORY_ALLOCATION_PARAMS. The outer RM_ALLOC supplies
    /// the namespace. The inner owner is an allocation tag, never authority.
    pub(crate) fn parse_rm(
        client: u32,
        device: u32,
        memory: u32,
        class: u32,
        data: &[u8],
    ) -> Result<Self, u32> {
        const HANDLE_PROVIDED: u32 = 0x4000;
        const PERSISTENT: u32 = 0x10000;
        const PHYSICALITY: u32 = 0x1800_0000;
        if data.len() != 128 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if matches!(word(data, 0), 0 | u32::MAX | 0xdeaf0000..=0xdeaf0003) {
            return Err(INVALID_OWNER);
        }
        let flags = word(data, 8);
        if client == 0
            || device == 0
            || (memory == 0 && flags & HANDLE_PROVIDED != 0)
            || word(data, 112) != 0
            || wide(data, 64) == 0
        {
            return Err(INVALID_ARGUMENT);
        }
        // IGNORE_BANK_PLACEMENT, FORCE_ALIGN_HOST_PAGE and the same
        // high-to-low placement hint as the NVOS32 physical path. No
        // fixed/range placement, protected memory or virtual allocations.
        if flags & !(0xd | FORCE_ALIGNMENT | HANDLE_PROVIDED | MAP_NOT_REQUIRED | PERSISTENT) != 0 {
            return Err(INVALID_FLAGS);
        }
        // Raw size-only allocations. No surface layout, compression
        // metadata, VA attachment, NUMA policy or placement constraints.
        // NVOS32_TYPE_NOTIFIER uses a normal writable system page.
        // NVOS32_TYPE_DMA (6) on LOCAL_USER allocates USERD / pushbuffer VRAM.
        let notifier = word(data, 4) == 13
            && class == SYSTEM_MEMORY
            && wide(data, 64) == SMALL
            && word(data, 24) == 0x3a00_0000;
        let dma = word(data, 4) == 6 && class == LOCAL_USER;
        if (word(data, 4) != 0 && !notifier && !dma)
            || data[12..24].iter().any(|&v| v != 0)
            || wide(data, 32) != 0
            || wide(data, 48) != 0
            || wide(data, 56) != 0
            || wide(data, 80) != 0
            || wide(data, 104) != 0
            || !matches!(word(data, 120), 0 | u32::MAX)
        {
            return Err(NOT_SUPPORTED);
        }
        let attr = word(data, 24);
        // ALLOW_NONCONTIGUOUS permits the single extent supplied by
        // VramLease. A system allocation cannot promise contiguous RAM.
        if class == SYSTEM_MEMORY && attr & PHYSICALITY == 0x1000_0000 {
            return Err(NOT_SUPPORTED);
        }
        let (kind, page, result, page_kind) = if class == LOCAL_USER
            && (1..=6).contains(&(attr & 7))
            && matches!(
                attr & !(PHYSICALITY | 0x6000_0007),
                0x0002_0000 | 0x0102_0000
            )
        {
            (Kind::Vram, BIG, 0x1102_0000 | (attr & 7), 6)
        } else {
            let (kind, page, result) = physical_layout(attr & !PHYSICALITY)?;
            (kind, page, result, 0)
        };
        if !matches!(
            (class, kind),
            (LOCAL_USER, Kind::Vram) | (SYSTEM_MEMORY, Kind::System)
        ) {
            return Err(INVALID_ARGUMENT);
        }
        let (size, alignment) = geometry(wide(data, 64), wide(data, 72), page, flags)?;
        if kind == Kind::System && alignment > (2 << 20) {
            return Err(NOT_SUPPORTED);
        }
        // R615 video_mem.c and mem.c default to GPU caching only in VRAM.
        // NVOS32_ATTR2_MEMORY_PROTECTION_UNPROTECTED (2 << 25 = 0x0400_0000) is normal memory.
        const UNPROTECTED: u32 = 0x0400_0000;
        let gpu_cacheable = match word(data, 28) & !UNPROTECTED {
            0 => kind == Kind::Vram,
            4 => true,
            8 => false,
            _ => return Err(NOT_SUPPORTED),
        };
        Ok(Self {
            client,
            device,
            memory,
            space: 0,
            kind,
            page_kind,
            size,
            alignment,
            offset: None,
            range: None,
            wc: kind == Kind::Vram || attr >> 29 == 2,
            gpu_cacheable,
            attr: result,
            attr2: if gpu_cacheable { 5 } else { 9 },
            flags,
        })
    }

    pub(crate) fn from_nvos02_system(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 56 {
            return Err(INVALID_PARAM_STRUCT);
        }
        if word(data, 12) != SYSTEM_MEMORY {
            return Err(NOT_SUPPORTED);
        }
        let client = word(data, 0);
        let device = word(data, 4);
        let memory = word(data, 8);
        let flags = word(data, 16);
        if client == 0 || device == 0 || memory == 0 || wide(data, 24) != 0 {
            return Err(INVALID_ARGUMENT);
        }
        // PCI location (bits 11:8 == 0), contiguous or non-contiguous (bit 4),
        // coherency uncached/cached/WC/WT/WB (bits 15:12 in {0,1,2,3,5}), optional
        // GPU_CACHEABLE (bit 18), UNPROTECTED (bits 26:25 == 2), MAPPING_NO_MAP (bits 31:30 in 0..=1).
        const ALLOWED: u32 = 0x4404_7010;
        let coh = (flags >> 12) & 0xf;
        let map_mode = flags >> 30;
        if flags & !ALLOWED != 0 || !matches!(coh, 0 | 1 | 2 | 3 | 5) || map_mode > 1 {
            return Err(INVALID_FLAGS);
        }
        if map_mode == 0 && word(data, 48) > i32::MAX as u32 {
            return Err(INVALID_ARGUMENT);
        }
        let size = wide(data, 32)
            .checked_add(1)
            .and_then(|n| n.checked_next_multiple_of(SMALL))
            .ok_or(INVALID_LIMIT)?;
        if size == 0 || size > 256 << 20 {
            return Err(INVALID_LIMIT);
        }
        let wc = coh == 2;
        let gpu_cacheable = flags & 0x40000 != 0;
        Ok(Self {
            client,
            device,
            space: 0,
            memory,
            kind: Kind::System,
            page_kind: 0,
            size,
            alignment: SMALL,
            offset: None,
            range: None,
            wc,
            gpu_cacheable,
            attr: if wc { 0x4a80_0000 } else { 0x2a80_0000 },
            attr2: if gpu_cacheable { 5 } else { 9 },
            flags: if map_mode == 1 { MAP_NOT_REQUIRED } else { 0 },
        })
    }

    pub(crate) fn reply_rm(&self, data: &mut [u8], handle: u32, offset: u64) -> Result<(), u32> {
        let class = match self.kind {
            Kind::System => SYSTEM_MEMORY,
            Kind::Vram => LOCAL_USER,
            _ => return Err(INVALID_ARGUMENT),
        };
        let request = Self::parse_rm(self.client, self.device, self.memory, class, data)?;
        self.validate_reply(request, handle, offset)?;
        // stdmemValidateParams suppresses automatic CPU mappings. Return
        // only the FB-relative offset or zero for system pages.
        put(data, 8, self.flags | MAP_NOT_REQUIRED);
        put(data, 24, self.attr);
        put(data, 28, self.attr2);
        put(data, 32, 6);
        put(data, 40, 0);
        put64(data, 64, self.size);
        put64(data, 80, offset);
        put64(data, 88, self.size - 1);
        put64(data, 96, 0);
        Ok(())
    }

    fn validate_reply(&self, request: Self, handle: u32, offset: u64) -> Result<(), u32> {
        if request != *self || handle == 0 || (self.memory != 0 && self.memory != handle) {
            return Err(INVALID_ARGUMENT);
        }
        if offset % self.alignment != 0
            || offset > END - self.size
            || (self.kind == Kind::System && offset != 0)
            || self.offset.is_some_and(|base| offset != base)
            || self
                .range
                .is_some_and(|(lo, hi)| offset < lo || offset + self.size - 1 > hi)
        {
            return Err(INVALID_OFFSET);
        }
        Ok(())
    }

    /// Commit only after backing or reservation was installed. offset is zero
    /// for PCI, a framebuffer-relative byte offset for VRAM, or the reserved VA.
    pub(crate) fn reply(&self, data: &mut [u8], handle: u32, offset: u64) -> Result<(), u32> {
        self.validate_reply(Self::parse_for(data, self.page_kind == 8)?, handle, offset)?;
        data[20..40].fill(0);
        put(data, 44, handle);
        put(data, 56, self.attr);
        // The sparse format query can report a compressible texture even
        // though the eventual physical backing has no compression tags.
        put(
            data,
            60,
            match (self.attr, self.page_kind) {
                (0x1702_2004, _) => 8,
                (_, 0) => 6,
                (_, kind) => u32::from(kind),
            },
        );
        put(data, 68, 0);
        put(data, 72, 256);
        put64(data, 88, self.size);
        put64(data, 104, offset);
        put64(data, 112, self.size - 1);
        put64(data, 120, 0);
        put(data, 144, self.attr2);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Map {
    pub(crate) client: u32,
    pub(crate) subdevice: u32,
    pub(crate) memory: u32,
    pub(crate) fd: u32,
    pub(crate) size: u64,
    flags: u32,
}

impl Map {
    pub(crate) fn for_nvos02(
        client: u32,
        subdevice: u32,
        memory: u32,
        fd: u32,
        size: u64,
    ) -> Self {
        Self {
            client,
            subdevice,
            memory,
            fd,
            size,
            flags: DIRECT,
        }
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, u32> {
        if data.len() != 56 {
            return Err(INVALID_PARAM_STRUCT);
        }
        let raw_size = wide(data, 24);
        let size = if raw_size == 512 && wide(data, 16) == 0 && wide(data, 32) == 0 {
            SMALL
        } else {
            raw_size
        };
        let m = Self {
            client: word(data, 0),
            subdevice: word(data, 4),
            memory: word(data, 8),
            fd: word(data, 48),
            size,
            flags: word(data, 44),
        };
        if m.client == 0
            || m.subdevice == 0
            || m.memory == 0
            || m.fd > i32::MAX as u32
            || (wide(data, 32) != 0
                && (m.flags & FIXED_RESERVE != FIXED_RESERVE
                    || wide(data, 32) % SMALL != 0
                    || wide(data, 32)
                        .checked_add(m.size)
                        .is_none_or(|v| v > 1 << 47)))
        {
            return Err(INVALID_ARGUMENT);
        }
        if wide(data, 16) != 0 {
            return Err(INVALID_OFFSET);
        }
        if m.size == 0 || m.size % SMALL != 0 || m.size > END {
            return Err(INVALID_LIMIT);
        }
        if !matches!(m.flags & !FIXED_RESERVE, 0 | DIRECT) || m.flags & FIXED_RESERVE == 0x40000 {
            return Err(INVALID_FLAGS);
        }
        Ok(m)
    }

    /// The registry must first match the entire m.size to the pinned allocation
    /// and validate the target fd (ctl for PCI, GPU for BAR1). mmap offset is 0.
    pub(crate) fn reply(&self, data: &mut [u8], kind: Kind, token: u64) -> Result<(), u32> {
        if Self::parse(data)? != *self
            || token == 0
            || token % SMALL != 0
            || token.checked_add(self.size).is_none()
        {
            return Err(INVALID_ARGUMENT);
        }
        let flags = match kind {
            Kind::System => DIRECT | (6 << 23), // default cache policy from allocation
            Kind::Vram if self.flags == 0 || self.flags & DIRECT != 0 || self.flags == FIXED_RESERVE => {
                REFLECTED | (2 << 23)
            } // BAR1 WC
            Kind::Vram => return Err(INVALID_FLAGS),
            Kind::Virtual | Kind::Sparse => return Err(NOT_SUPPORTED),
        };
        put64(data, 32, token);
        put(data, 40, 0);
        put(data, 44, flags | (self.flags & FIXED_RESERVE));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(flags: u32, attr: u32, attr2: u32, size: u64) -> [u8; 184] {
        let mut d = [0; 184];
        put(&mut d, 0, 0xc1d0_0014);
        put(&mut d, 4, 0xbeef_0003);
        put(&mut d, 8, 2);
        if flags & 0x80000 != 0 {
            put(&mut d, 12, 0xbeef_0300);
            put(&mut d, 40, 0xc1d0_0014);
        } else {
            put(&mut d, 40, 0x474c_0000);
            put(&mut d, 44, 1);
            put64(&mut d, 136, u64::MAX);
        }
        put(&mut d, 52, flags);
        put(&mut d, 56, attr);
        put64(&mut d, 88, size);
        put(&mut d, 144, attr2);
        d
    }

    #[test]
    fn block_linear_display_gem_is_private_and_never_rounded_past_the_handle() {
        let bytes = 1920 * 1280 * 4;
        let a = Allocation::scanout(bytes, true, false).unwrap();
        assert_eq!((a.kind, a.size, a.page_kind), (Kind::Vram, bytes, 6));
        assert!(!a.cpu_visible());
        assert!(Allocation::scanout(bytes, false, false).is_none());
        assert!(Allocation::scanout(bytes, true, true).is_none());
        for len in [0, 8192, bytes - 4096, (16 << 20) + BIG] {
            assert!(Allocation::scanout(len, true, false).is_none());
        }
    }

    #[test]
    fn nvos02_user_va_requires_nonempty_whole_pages_and_no_fd() {
        let mut d = [0; 56];
        for (off, value) in [(0, 1), (4, 2), (8, 3), (12, 0x71), (48, u32::MAX)] {
            put(&mut d, off, value);
        }
        put64(&mut d, 24, 0x10004600000);
        put64(&mut d, 32, 0x1fffff);
        for flags in [0x40001010, 0x40041010] {
            put(&mut d, 16, flags);
            let r = HostRange::from_nvos02(&d).unwrap();
            assert_eq!((r.memory, r.start, r.size), (3, 0x10004600000, 2097152));
        }
        for (off, value) in [
            (48, 3),
            (16, 0x1010),
            (16, 0x40001011),
            (12, 0x3e),
            (24, 1),
            (32, 0),
            (8, 0),
            (28, 0x8000),
        ] {
            let mut bad = d;
            put(&mut bad, off, value);
            assert!(HostRange::from_nvos02(&bad).is_err());
        }
        put64(&mut d, 32, u64::MAX);
        assert!(HostRange::from_nvos02(&d).is_err());
    }

    #[test]
    fn os_descriptor_uses_its_own_union_and_inclusive_limit() {
        let mut d = [0; 184];
        for (off, v) in [
            (0, 1),
            (4, 2),
            (8, 27),
            (40, 0x163),
            (48, 0x400d),
            (52, 0x2a80_0000),
            (56, 4),
        ] {
            put(&mut d, off, v);
        }
        put64(&mut d, 64, 0x77e2_0000_0000);
        put64(&mut d, 72, 65535);
        let r = HostRange::parse(&d).unwrap();
        assert_eq!((r.memory, r.size), (0x163, 65536));
        put64(&mut d, 72, 65536);
        assert_eq!(HostRange::parse(&d).unwrap().size, 69632);
        for (offset, value) in [
            (0, 0),
            (4, 0),
            (8, 2),
            (40, 0),
            (48, 0),
            (52, 0x1000000),
            (56, 0x400004),
            (64, 1),
            (68, 0x8000),
            (76, u32::MAX),
            (80, 1),
        ] {
            let mut bad = d;
            put(&mut bad, offset, value);
            assert!(HostRange::parse(&bad).is_err());
        }
        put64(&mut d, 72, u64::MAX);
        assert_eq!(HostRange::parse(&d), Err(INVALID_LIMIT));
        assert!(HostRange::parse(&d[..80]).is_err());
    }

    #[test]
    fn cuda_notifier_needs_a_full_host_page() {
        let mut d = [0; 128];
        for (off, value) in [
            (0, 0x5c000001),
            (4, 13),
            (8, 0xc001),
            (24, 0x3a00_0000),
            (64, 4096),
        ] {
            put(&mut d, off, value);
        }
        let a = Allocation::parse_rm(1, 2, 3, SYSTEM_MEMORY, &d).unwrap();
        assert_eq!((a.kind, a.size, a.wc), (Kind::System, SMALL, false));
        assert!(Allocation::parse_rm(1, 2, 3, LOCAL_USER, &d).is_err());
        put(&mut d, 64, 8192);
        assert!(Allocation::parse_rm(1, 2, 3, SYSTEM_MEMORY, &d).is_err());
    }

    #[test]
    fn cuda_physical_rm_alloc_keeps_two_mib_alignment_and_reports_actual_extent() {
        // libcuda 615.78.08 cuCtxCreate_v2 on GA106.
        let client = 0xc1d0_0001;
        let mut d = [0; 128];
        let size = 2 << 20;
        put(&mut d, 0, client);
        put(&mut d, 8, 0x1c101);
        put(&mut d, 24, 0x1800_0000);
        put64(&mut d, 64, size);
        put64(&mut d, 72, size);
        let a = Allocation::parse_rm(client, 2, 10, LOCAL_USER, &d).unwrap();
        assert_eq!((a.kind, a.size, a.alignment), (Kind::Vram, size, size));
        assert_eq!((a.client, a.device, a.memory, a.space), (client, 2, 10, 0));
        assert!(a.gpu_cacheable && !a.cpu_visible());
        let input = d;
        let base = 0x1_0020_0000;
        assert_eq!(a.reply_rm(&mut d, 10, base + BIG), Err(INVALID_OFFSET));
        assert_eq!(a.reply_rm(&mut d, 11, base), Err(INVALID_ARGUMENT));
        assert_eq!(a.reply_rm(&mut d, 10, END), Err(INVALID_OFFSET));
        assert_eq!(d, input);
        a.reply_rm(&mut d, 10, base).unwrap();
        assert_eq!(word(&d, 24), 0x1100_0000);
        assert_eq!((word(&d, 28), word(&d, 32)), (5, 6));
        assert_eq!((wide(&d, 64), wide(&d, 72)), (size, size));
        assert_eq!((wide(&d, 80), wide(&d, 88)), (base, size - 1));
        assert_eq!(wide(&d, 96), 0);
    }

    #[test]
    fn system_rm_alloc_uses_small_pages_and_never_exposes_a_cpu_or_dma_address() {
        for (attr, attr2, wc, cached) in [
            (0x2200_0000, 0, false, false),
            (0x4280_0000, 4, true, true),
            (0x4a80_0000, 8, true, false),
        ] {
            let mut d = [0; 128];
            put(&mut d, 0, 0x474c_0000);
            put(&mut d, 24, attr);
            put(&mut d, 28, attr2);
            put64(&mut d, 64, SMALL + 1);
            put64(&mut d, 96, u64::MAX);
            let a = Allocation::parse_rm(1, 2, 0, SYSTEM_MEMORY, &d).unwrap();
            assert_eq!((a.kind, a.size, a.alignment), (Kind::System, 8192, SMALL));
            assert_eq!((a.wc, a.gpu_cacheable), (wc, cached));
            let before = d;
            assert_eq!(a.reply_rm(&mut d, 17, SMALL), Err(INVALID_OFFSET));
            assert_eq!(d, before);
            a.reply_rm(&mut d, 17, 0).unwrap();
            assert_eq!(word(&d, 8), MAP_NOT_REQUIRED);
            assert_eq!(word(&d, 24), attr | 0x0880_0000);
            assert_eq!(word(&d, 28), if cached { 5 } else { 9 });
            assert_eq!((wide(&d, 80), wide(&d, 88), wide(&d, 96)), (0, 8191, 0));
        }
    }

    #[test]
    fn rm_alloc_rejects_bad_owners_privileged_modes_and_mismatched_classes() {
        let mut d = [0; 128];
        put(&mut d, 0, 1);
        put64(&mut d, 64, BIG);
        let parse = |d: &[u8]| Allocation::parse_rm(1, 2, 3, LOCAL_USER, d);
        assert_eq!(parse(&d[..127]), Err(INVALID_PARAM_STRUCT));
        assert_eq!(parse(&[0; 129]), Err(INVALID_PARAM_STRUCT));
        for owner in [0, u32::MAX, 0xdeaf0000, 0xdeaf0003] {
            let mut bad = d;
            put(&mut bad, 0, owner);
            assert_eq!(parse(&bad), Err(INVALID_OWNER));
        }
        for (at, v) in [
            (4, 13),
            (8, FIXED),
            (8, 0x80000),
            (8, 0x1000000),
            (12, 1),
            (20, 1),
            (24, 0x2200_0000),
            (24, 0x1000),
            (28, 12),
            (28, 0x8000_0000),
            (32, 1),
            (36, 1),
            (48, 1),
            (56, 1),
            (64, 0),
            (72, 1),
            (80, 1),
            (104, 1),
            (108, 1),
            (112, 1),
            (120, 1),
        ] {
            let mut bad = d;
            put(&mut bad, at, v);
            assert!(parse(&bad).is_err(), "offset {at} = {v:#x}");
        }
        assert!(Allocation::parse_rm(1, 2, 3, SYSTEM_MEMORY, &d).is_err());
        assert!(Allocation::parse_rm(1, 2, 3, 0x3f, &d).is_err());
        put64(&mut d, 64, u64::MAX);
        assert_eq!(parse(&d), Err(INVALID_LIMIT));
        put64(&mut d, 64, BIG);
        put(&mut d, 24, 0x3200_0000);
        let system = |d: &[u8]| Allocation::parse_rm(1, 2, 3, SYSTEM_MEMORY, d);
        assert_eq!(system(&d), Err(NOT_SUPPORTED));
        put(&mut d, 24, 0x2200_0000);
        put(&mut d, 8, FORCE_ALIGNMENT);
        put64(&mut d, 72, BIG);
        assert!(system(&d).is_ok());
        put64(&mut d, 72, 4 << 20);
        assert_eq!(system(&d), Err(NOT_SUPPORTED));
    }

    #[test]
    fn external_image_uses_small_pages_and_inclusive_va_bounds() {
        let mut d = request(0xa0000, 0x4202_0004, 4, 9830400);
        put64(&mut d, 128, SMALL);
        put64(&mut d, 136, SMALL + 9830400 - 1);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!(
            (a.kind, a.size, a.alignment),
            (Kind::Virtual, 9830400, SMALL)
        );
        assert_eq!(a.reply(&mut d, 1, 0), Err(INVALID_OFFSET));
        a.reply(&mut d, 1, SMALL).unwrap();
        assert_eq!(word(&d, 56), 0x5682_0004);
        assert_eq!(word(&d, 60), 6);
        assert_eq!(word(&d, 144), 5);
    }

    #[test]
    fn optional_compression_negotiates_untagged_big_pages() {
        for attr in [0x0100_2000, 0x0900_0000, 0x0900_2000] {
            let mut d = request(0xc10d, attr, 4, BIG + 1);
            put64(&mut d, 96, BIG);
            let a = Allocation::parse(&d).unwrap();
            assert_eq!((a.kind, a.size, a.alignment), (Kind::Vram, 2 * BIG, BIG));
            a.reply(&mut d, 1, BIG).unwrap();
            assert_eq!(word(&d, 56), 0x1100_0000);
        }
        let mut required = request(0xc10d, 0x0100_1000, 4, BIG);
        put64(&mut required, 96, BIG);
        assert_eq!(Allocation::parse(&required), Err(NOT_SUPPORTED));
    }

    #[test]
    fn depth_images_preserve_uncompressed_kind_across_nvos32_views() {
        // The first row is the 2 MiB Z16 allocation and sparse binding
        // issued by R615 during Cyberpunk startup.
        for (ty, image, kind) in [
            (1, 0x003a_0002, 1),  // Z16
            (16, 0x0002_0001, 2), // S8
            (1, 0x000a_0004, 3),  // S8Z24
            (1, 0x0022_0004, 3),  // X8Z24
            (1, 0x002e_0005, 4),  // ZF32_X24S8
            (1, 0x0002_0004, 5),  // Z24S8
            (1, 0x001a_0004, 5),  // Z24X8
            (1, 0x0016_0004, 6),  // ZF32
        ] {
            for compression in [0x2000, 0] {
                let mut d = request(0xc00d, image | compression, 4, 2 << 20);
                put(&mut d, 48, ty);
                let a = Allocation::parse(&d).unwrap();
                assert_eq!((a.kind, a.page_kind, a.alignment), (Kind::Vram, kind, BIG));
                a.reply(&mut d, 1, BIG).unwrap();
                assert_eq!(
                    (word(&d, 56), word(&d, 60)),
                    (0x1100_0000 | image, kind.into())
                );

                let mut v = request(0xa0000, a.attr, a.attr2, a.size);
                put(&mut v, 48, ty);
                put64(&mut v, 136, END - 1);
                let r = Allocation::parse(&v).unwrap();
                assert_eq!(
                    (r.kind, r.page_kind, r.attr),
                    (Kind::Virtual, kind, 0x1700_0000 | image)
                );
                if image & 0x003c_0000 != 0 {
                    put(&mut v, 48, 0);
                    assert_eq!(Allocation::parse(&v).unwrap(), r);
                }

                for page in [0x0100_0000, 0x0900_0000] {
                    let mut s = request(0x040a_c10d, page | image | compression, 4, a.size);
                    put(&mut s, 44, 7);
                    put(&mut s, 48, ty);
                    put64(&mut s, 96, BIG);
                    put64(&mut s, 136, END - 1);
                    if kind == 1 {
                        put(&mut s, 76, 1024);
                        put(&mut s, 80, 1024);
                    }
                    let sparse = Allocation::parse(&s).unwrap();
                    assert_eq!((sparse.kind, sparse.page_kind), (Kind::Sparse, kind));
                    sparse.reply(&mut s, 7, BIG).unwrap();
                    assert_eq!((word(&s, 56), word(&s, 60)), (r.attr, kind.into()));
                }
            }
        }
    }

    #[test]
    fn z16_dimensions_must_fit_the_requested_sparse_extent() {
        let mut d = request(0x040a_c10d, 0x013a_2002, 4, 2 << 20);
        put(&mut d, 44, 7);
        put(&mut d, 48, 1);
        put64(&mut d, 96, BIG);
        put64(&mut d, 136, END - 1);
        for (w, h) in [(0, 1), (1024, 0), (1024, 1025), (u32::MAX, u32::MAX)] {
            put(&mut d, 76, w);
            put(&mut d, 80, h);
            assert!(Allocation::parse(&d).is_err());
        }
        put(&mut d, 76, 1024);
        put(&mut d, 80, 1024);
        put64(&mut d, 88, (2 << 20) - 1);
        assert!(Allocation::parse(&d).is_err());
        put64(&mut d, 88, 2 << 20);
        assert_eq!(Allocation::parse(&d).unwrap().page_kind, 1);
    }

    #[test]
    fn reject_unknown_depth_formats_instead_of_mapping_as_generic() {
        for (ty, image) in [
            (1, 0x003a_1002),  // compression required
            (1, 0x003e_0002),  // Z16 floating point
            (1, 0x003a_0004),  // wrong storage width
            (1, 0x0032_0005),  // X8Z24_X24S8
            (1, 0x0038_0002),  // not block-linear
            (2, 0x003a_0002),  // texture with Z selector
            (16, 0x003a_0002), // not stencil
        ] {
            let mut d = request(0xc00d, image, 4, BIG);
            put(&mut d, 48, ty);
            assert!(Allocation::parse(&d).is_err());
            let mut s = request(0x040a_c10d, image | 0x0100_0000, 4, BIG);
            put(&mut s, 44, 7);
            put(&mut s, 48, ty);
            put64(&mut s, 96, BIG);
            put64(&mut s, 136, END - 1);
            assert!(Allocation::parse(&s).is_err());
        }
    }

    #[test]
    fn wsi_block_linear_backing_includes_the_tile_padding() {
        let mut d = request(0xc000, 0x20004, 4, 1 << 20);
        for (w, h) in [(0, 0), (500, 0), (513, 512), (u32::MAX, u32::MAX)] {
            put(&mut d, 76, w);
            put(&mut d, 80, h);
            assert!(Allocation::parse(&d).is_err());
        }
        put(&mut d, 76, 500);
        put(&mut d, 80, 500);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!((a.kind, a.size, a.page_kind), (Kind::Vram, 1 << 20, 6));
        a.reply(&mut d, 1, 0x86e0000).unwrap();
        assert_eq!(
            (word(&d, 56), word(&d, 60), word(&d, 144)),
            (0x11020004, 6, 5)
        );
    }

    #[test]
    fn raw_color_uses_the_same_kind_for_the_dedicated_texture_and_its_view() {
        for attr in [0x22001, 0x22004, 0x08022006] {
            let mut d = request(0xc00d, attr, 4, 12 << 20);
            put(&mut d, 48, 2);
            let a = Allocation::parse_for(&d, true).unwrap();
            assert!(!a.cpu_visible());
            assert_eq!(a.page_kind, 8);
            assert_eq!(Allocation::parse(&d).unwrap().page_kind, 6);
            a.reply(&mut d, 1, 0x8600000).unwrap();
            assert_eq!((word(&d, 56), word(&d, 60)), (0x1102_1000 | (attr & 7), 8));
            let mut v = request(0xa0000, a.attr, a.attr2, a.size);
            put64(&mut v, 136, END - 1);
            assert!(Allocation::parse(&v).is_err());
            let r = Allocation::parse_for(&v, true).unwrap();
            assert_eq!((r.kind, r.page_kind, r.alignment), (Kind::Virtual, 8, BIG));
            r.reply(&mut v, 1, 0x6000000).unwrap();
            assert_eq!((word(&v, 56), word(&v, 60)), (0x1702_1000 | (attr & 7), 8));
        }
        let mut d = request(0xc00d, 0x20004, 4, BIG);
        put(&mut d, 48, 2);
        assert_eq!(Allocation::parse_for(&d, true).unwrap().page_kind, 6);
        let pool = request(0xc00d, 0x0100_2000, 4, BIG);
        assert_eq!(Allocation::parse_for(&pool, true).unwrap().page_kind, 0);
    }

    #[test]
    fn large_noncontiguous_textures_and_host_big_pages_keep_their_aperture() {
        for attr in [0x08022004, 0x08022002, 0x08020006] {
            let mut d = request(0xc00d, attr, 4, 16 << 20);
            put(&mut d, 48, 2);
            let a = Allocation::parse(&d).unwrap();
            assert_eq!((a.kind, a.page_kind, a.alignment), (Kind::Vram, 6, BIG));
            assert_eq!(a.attr, 0x1102_0000 | (attr & 7));
        }
        let mut d = request(0xc10d, 0x4b00_0000, 4, 16 << 20);
        put64(&mut d, 96, BIG);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!(
            (a.kind, a.alignment, a.attr),
            (Kind::System, BIG, 0x4b00_0000)
        );
        assert!(a.wc && a.gpu_cacheable);
        a.reply(&mut d, 1, 0).unwrap();
        let mut v = request(0xa0000, a.attr, a.attr2, a.size);
        put64(&mut v, 136, END - 1);
        assert_eq!(Allocation::parse(&v).unwrap().alignment, BIG);
    }

    #[test]
    fn local_block_images_preserve_depth_through_virtual_reservation() {
        for depth in 1..=6 {
            for compression in [0, 0x2000] {
                let mut d = request(0xc00d, 0x20000 | depth | compression, 4, BIG);
                put(&mut d, 48, 2);
                let a = Allocation::parse(&d).unwrap();
                assert_eq!(a.page_kind, 6);
                assert_eq!(a.attr, 0x1102_0000 | depth);
                let mut v = request(0xa0000, a.attr, a.attr2, BIG);
                put64(&mut v, 136, END - 1);
                let r = Allocation::parse(&v).unwrap();
                assert_eq!(
                    (r.kind, r.attr, r.alignment),
                    (Kind::Virtual, 0x1702_0000 | depth, BIG)
                );
            }
        }
    }

    #[test]
    fn os_descriptor_va_and_local_optional_compression() {
        let mut d = request(0xa0000, 0x2a80_0000, 4, BIG);
        put64(&mut d, 136, END - 1);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!((a.kind, a.attr2, a.alignment), (Kind::Virtual, 5, SMALL));
        let mut d = request(0xc00d, 0x22004, 4, 12 << 20);
        put(&mut d, 48, 2);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!(
            (a.kind, a.attr, a.size),
            (Kind::Vram, 0x1102_0004, 12 << 20)
        );
        a.reply(&mut d, 1, BIG).unwrap();
        assert_eq!(word(&d, 60), 6);
        put(&mut d, 56, 0x21004);
        assert!(Allocation::parse(&d).is_err());
    }

    #[test]
    fn host_mappable_vram_can_require_big_page_alignment() {
        let mut d = request(0x410d, 0x0100_0000, 4, BIG);
        put64(&mut d, 96, BIG);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!((a.kind, a.size, a.alignment), (Kind::Vram, BIG, BIG));
        assert!(a.cpu_visible());
    }

    #[test]
    fn pci_and_framebuffer_allocations_keep_cache_and_page_size_separate() {
        for (flags, attr, attr2, requested, size, offset, result, wc) in [
            (
                0x400d,
                0x4200_0000,
                8,
                0x20000,
                0x20000,
                0,
                0x4a80_0000,
                true,
            ),
            (
                0x400d,
                0x2280_0000,
                4,
                0x2100,
                0x3000,
                0,
                0x2a80_0000,
                false,
            ),
            (
                0x1400d,
                0,
                4,
                0x80000,
                0x80000,
                0x2310000,
                0x1100_0000,
                true,
            ),
            (
                0x400d,
                0x0080_0000,
                4,
                0x1000,
                0x1000,
                0x23c0000,
                0x1080_0000,
                true,
            ),
            (0xc00d, 0, 4, 0x78600, 0x80000, 0x23d0000, 0x1100_0000, true),
            (
                0x400d,
                0x4a00_0000,
                4,
                1 << 27,
                1 << 27,
                0,
                0x4a80_0000,
                true,
            ),
            (
                0x400d,
                0x2a00_0000,
                4,
                1 << 27,
                1 << 27,
                0,
                0x2a80_0000,
                false,
            ),
            (0x1c00d, 0, 4, 286776, 0x50000, 0x23d0000, 0x1100_0000, true),
        ] {
            let input = request(flags, attr, attr2, requested);
            let mut d = input;
            let a = Allocation::parse(&d).unwrap();
            assert_eq!(
                a.kind,
                if offset == 0 {
                    Kind::System
                } else {
                    Kind::Vram
                }
            );
            assert_eq!((a.size, a.wc, a.gpu_cacheable), (size, wc, attr2 == 4));
            assert_eq!((a.memory, a.offset, a.range), (1, None, None));
            assert_eq!(a.reply(&mut d, 2, offset), Err(INVALID_ARGUMENT));
            assert_eq!(a.reply(&mut d, 1, offset + 1), Err(INVALID_OFFSET));
            assert_eq!(d, input);
            a.reply(&mut d, 1, offset).unwrap();
            assert_eq!(
                (
                    word(&d, 20),
                    word(&d, 56),
                    word(&d, 60),
                    word(&d, 72),
                    word(&d, 144)
                ),
                (0, result, 6, 256, attr2 | 1)
            );
            assert_eq!(
                (wide(&d, 88), wide(&d, 104), wide(&d, 112), wide(&d, 120)),
                (size, offset, size - 1, 0)
            );
        }
    }

    #[test]
    fn fixed_reservation_at_end_of_one_tib_and_dynamic_range() {
        let mut d = request(0x80110, 0, 0, BIG);
        put64(&mut d, 96, BIG);
        let last = (1 << 40) - BIG;
        put64(&mut d, 104, last);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!(
            (a.kind, a.memory, a.space, a.offset),
            (Kind::Virtual, 0, 0xbeef_0300, Some(last))
        );
        assert_eq!(
            a.reply(&mut d, 0xcaf0_0000, last - BIG),
            Err(INVALID_OFFSET)
        );
        a.reply(&mut d, 0xcaf0_0000, last).unwrap();
        assert_eq!(
            (word(&d, 44), word(&d, 56), wide(&d, 112), word(&d, 144)),
            (0xcaf0_0000, 0x1600_0000, 0xffff, 5)
        );
        for (flags, attr, attr2, align, expected) in [
            (0xa0000, 0x4a80_0000, 9, 0, 0x5680_0000),
            (0xa0100, 0x1100_0000, 5, 0x200, 0x1700_0000),
        ] {
            let mut d = request(flags, attr, attr2, 0x80000);
            let (lo, hi) = (0x4000000, 0xdfff_ffffff);
            put64(&mut d, 96, align);
            put64(&mut d, 128, lo);
            put64(&mut d, 136, hi);
            let a = Allocation::parse(&d).unwrap();
            assert_eq!(a.range, Some((lo, hi)));
            assert_eq!(a.offset, None);
            assert_eq!(a.reply(&mut d, 42, lo - SMALL), Err(INVALID_OFFSET));
            assert_eq!(a.reply(&mut d, 42, hi + 1 - 0x70000), Err(INVALID_OFFSET));
            a.reply(&mut d, 42, hi + 1 - 0x80000).unwrap();
            assert_eq!(word(&d, 56), expected);
            assert_eq!(wide(&d, 96), align);
        }
    }

    #[test]
    fn aligned_system_backing_and_size_only_image_aliases() {
        let mut d = request(0xc10d, 0x4200_0000, 4, BIG);
        put64(&mut d, 96, BIG);
        let a = Allocation::parse(&d).unwrap();
        assert_eq!((a.kind, a.size, a.alignment), (Kind::System, BIG, BIG));
        a.reply(&mut d, 1, 0).unwrap();
        assert_eq!(word(&d, 56), 0x4a80_0000);
        for (attr, out) in [
            (0x4202_0004, 0x5602_0004),
            (0x0102_0004, 0x1702_0004),
            (0x0902_2004, 0x1702_0004),
            (0x0902_0004, 0x1702_0004),
        ] {
            let mut d = request(0x040a_c10d, attr, 4, BIG);
            put(&mut d, 44, 2);
            put(&mut d, 48, 2);
            put64(&mut d, 96, BIG);
            put64(&mut d, 136, END - 1);
            let mut bad = d;
            put(&mut bad, 80, 8);
            assert!(Allocation::parse(&bad).is_err());
            let a = Allocation::parse(&d).unwrap();
            assert_eq!(a.kind, Kind::Sparse);
            a.reply(&mut d, 2, BIG).unwrap();
            assert_eq!((word(&d, 56), word(&d, 60)), (out, 6));
        }
    }

    #[test]
    fn sparse_texture_preserves_geometry_and_requires_unbacked_va() {
        let mut d = request(0x040a_c10d, 0x0102_2004, 4, BIG);
        for (off, value) in [(44, 0x63), (48, 2), (76, 8), (80, 8)] {
            put(&mut d, off, value);
        }
        put64(&mut d, 96, BIG);
        put64(&mut d, 128, 64 << 20);
        put64(&mut d, 136, 0xdf_ffff_ffff);
        for (off, value) in [
            (48, 0),
            (52, 0x400d),
            (56, 0x0102_1004),
            (76, 0),
            (80, u32::MAX),
        ] {
            let mut bad = d;
            put(&mut bad, off, value);
            assert!(Allocation::parse(&bad).is_err());
        }
        let a = Allocation::parse(&d).unwrap();
        assert_eq!(a.kind, Kind::Sparse);
        a.reply(&mut d, 0x63, 0xdf_9e15_0000).unwrap();
        assert_eq!(
            (word(&d, 56), word(&d, 60), word(&d, 144)),
            (0x1702_2004, 8, 5)
        );
        assert_eq!((word(&d, 76), word(&d, 80)), (8, 8));

        let mut size_only = request(0x040a_c10d, 0x0102_2004, 4, BIG);
        put(&mut size_only, 44, 1);
        put(&mut size_only, 48, 2);
        put64(&mut size_only, 96, BIG);
        put64(&mut size_only, 136, END - 1);
        let a = Allocation::parse(&size_only).unwrap();
        a.reply(&mut size_only, 1, BIG).unwrap();
        assert_eq!(
            (word(&size_only, 56), word(&size_only, 60)),
            (0x1702_0004, 6)
        );
    }

    #[test]
    fn sparse_reservations_need_a_named_object_big_pages_and_an_inclusive_window() {
        for (attr, size) in [(0x0900_0000, 32 << 20), (0x0100_0000, 2 * BIG)] {
            let mut d = request(0x040a_c10d, attr, 4, size);
            let end = 0xe0_0000_0000;
            put64(&mut d, 96, BIG);
            put64(&mut d, 128, 64 << 20);
            put64(&mut d, 136, end - 1);
            assert!(Allocation::parse(&d).is_err());
            put(&mut d, 44, 0x48);
            let a = Allocation::parse(&d).unwrap();
            assert_eq!((a.kind, a.memory, a.alignment), (Kind::Sparse, 0x48, BIG));
            assert_eq!(a.reply(&mut d, 0x49, end - size), Err(INVALID_ARGUMENT));
            assert_eq!(a.reply(&mut d, 0x48, end - size + BIG), Err(INVALID_OFFSET));
            assert_eq!(
                a.reply(&mut d, 0x48, end - size - SMALL),
                Err(INVALID_OFFSET)
            );
            a.reply(&mut d, 0x48, end - size).unwrap();
            assert_eq!(
                (wide(&d, 104), word(&d, 44), word(&d, 144)),
                (end - size, 0x48, 5)
            );
        }
    }

    #[test]
    fn rejected_placement_and_privileged_flags_never_commit() {
        let input = request(0x400d, 0x4200_0000, 8, 4096);
        for n in 0..184 {
            assert_eq!(Allocation::parse(&input[..n]), Err(INVALID_PARAM_STRUCT));
        }
        for (at, value) in [
            (0, 0),
            (4, 0),
            (8, 14),
            (12, 1),
            (16, 1),
            (44, 0),
            (48, 1),
            (52, 0x4000400d),
            (52, 0x40ac10d),
            (56, 0x62000000),
            (60, 4),
            (64, 1),
            (76, 1),
            (88, 0),
            (96, 64),
            (104, 1),
            (144, 0x80004),
            (148, 1),
            (152, 1),
        ] {
            let mut d = input;
            put(&mut d, at, value);
            assert!(Allocation::parse(&d).is_err(), "field {at}");
        }
        let mut d = input;
        put64(&mut d, 88, u64::MAX);
        assert_eq!(Allocation::parse(&d), Err(INVALID_LIMIT));
        let mut d = request(0xa0100, 0x1100_0000, 5, BIG);
        put64(&mut d, 96, BIG - 1);
        assert_eq!(Allocation::parse(&d), Err(INVALID_ARGUMENT));
        put64(&mut d, 96, BIG);
        put64(&mut d, 128, 1);
        put64(&mut d, 136, BIG);
        assert_eq!(Allocation::parse(&d), Err(INVALID_LIMIT));
    }

    #[test]
    fn nvos33_only_entire_default_or_direct_mappings_with_a_valid_fd() {
        let mut input = [0; 56];
        for (at, v) in [
            (0, 0xc1d0_0014),
            (4, 0xbeef_0004),
            (8, 1),
            (24, 0x20000),
            (48, 17),
        ] {
            put(&mut input, at, v);
        }
        for (kind, flags, expected) in [
            (Kind::System, 0, 0x3008000),
            (Kind::System, DIRECT, 0x3008000),
            (Kind::System, FIXED_RESERVE, 0x30c8000),
            (Kind::Vram, DIRECT, 0x1010000),
            (Kind::Vram, FIXED_RESERVE, 0x10d0000),
        ] {
            let mut d = input;
            put(&mut d, 44, flags);
            let m = Map::parse(&d).unwrap();
            assert_eq!((m.fd, m.memory, m.size), (17, 1, 0x20000));
            assert_eq!(m.reply(&mut d, Kind::Virtual, SMALL), Err(NOT_SUPPORTED));
            assert_eq!(m.reply(&mut d, kind, 0), Err(INVALID_ARGUMENT));
            m.reply(&mut d, kind, 0x135416000).unwrap();
            assert_eq!(
                (wide(&d, 32), word(&d, 40), word(&d, 44)),
                (0x135416000, 0, expected)
            );
        }
        for (at, v) in [
            (0, 0),
            (4, 0),
            (8, 0),
            (16, 4096),
            (24, 0),
            (24, 4095),
            (32, 1),
            (44, 1),
            (44, 0x100),
            (44, REFLECTED),
            (48, u32::MAX),
        ] {
            let mut d = input;
            put(&mut d, at, v);
            assert!(Map::parse(&d).is_err());
        }
        assert_eq!(Map::parse(&input[..48]), Err(INVALID_PARAM_STRUCT));
    }

    #[test]
    fn cuda_vmm_cumemcreate_accepts_cached_noncontiguous_vram() {
        let mut p = [0u8; 128];
        put(&mut p, 0, 0xc1d0_0005); // owner
        put(&mut p, 8, 0x0001_c101); // PERSISTENT | MAP_NOT_REQUIRED | HANDLE_PROVIDED | FORCE_ALIGNMENT | HIGH_TO_LOW
        put(&mut p, 24, 0x3800_0000); // COHERENCY_CACHED | PHYSICALITY_ALLOW_NONCONTIGUOUS | VIDMEM
        put64(&mut p, 64, 2 << 20);
        put64(&mut p, 72, 2 << 20);
        let a = Allocation::parse_rm(0xc1d0_0005, 0x5c00_0001, 0x5c00_0099, LOCAL_USER, &p).unwrap();
        assert_eq!((a.kind, a.size, a.alignment, a.wc, a.gpu_cacheable), (Kind::Vram, 2 << 20, 2 << 20, true, true));
        a.reply_rm(&mut p, 0x5c00_0099, 4 << 20).unwrap();
        assert_eq!(wide(&p, 80), 4 << 20);
    }

    #[test]
    fn zink_xwayland_wsi_iso_scanout_image_and_va_roundtrip() {
        let mut p = [0u8; 184];
        put(&mut p, 0, 0xc1d0_001d);
        put(&mut p, 4, 0xbee9_0001);
        put(&mut p, 8, 2); // ALLOC_SIZE
        put(&mut p, 44, 0xbee9_5001);
        put(&mut p, 48, 0); // TYPE_IMAGE
        put(&mut p, 52, 0xc100); // MAP_NOT_REQUIRED | HANDLE_PROVIDED | FORCE_ALIGNMENT
        put(&mut p, 56, 0x20004); // BLOCK_LINEAR | DEPTH_32
        put(&mut p, 76, 932);
        put(&mut p, 80, 564);
        put64(&mut p, 88, 2_416_640);
        put64(&mut p, 96, SMALL);
        put(&mut p, 144, 0x40004); // ISO_YES | GPU_CACHEABLE_YES
        let a = Allocation::parse(&p).unwrap();
        assert_eq!(
            (a.kind, a.page_kind, a.size, a.alignment, a.attr, a.attr2, a.gpu_cacheable),
            (Kind::Vram, 6, 2_424_832, BIG, 0x1102_0004, 0x40005, true)
        );
        a.reply(&mut p, 0xbee9_5001, BIG * 4).unwrap();
        assert_eq!((word(&p, 56), word(&p, 60), word(&p, 144)), (0x1102_0004, 6, 0x40005));

        // 100x100 swapchain image (57344 bytes < 64 KiB) rounds up to BIG page.
        let mut small = [0u8; 184];
        put(&mut small, 0, 0xc1d0_001d);
        put(&mut small, 4, 0xbee9_0001);
        put(&mut small, 8, 2);
        put(&mut small, 44, 0xbee9_5002);
        put(&mut small, 52, 0xc100);
        put(&mut small, 56, 0x20004);
        put(&mut small, 76, 100);
        put(&mut small, 80, 100);
        put64(&mut small, 88, 57_344);
        put64(&mut small, 96, SMALL);
        put(&mut small, 144, 0x40004);
        let b = Allocation::parse(&small).unwrap();
        assert_eq!((b.kind, b.size, b.alignment), (Kind::Vram, BIG, BIG));

        // Echoed ISO_YES attr2 on the matching block-linear virtual reservation succeeds.
        let mut va = request(0xa0000, 0x1102_0004, 0x40005, 2_424_832);
        put64(&mut va, 128, BIG * 16);
        put64(&mut va, 136, (1 << 40) - 1);
        let v = Allocation::parse(&va).unwrap();
        assert_eq!((v.kind, v.page_kind, v.attr, v.attr2), (Kind::Virtual, 6, 0x1702_0004, 0x40005));
        v.reply(&mut va, 1, BIG * 16).unwrap();

        // ISO_YES on non-scanout physical allocation stays rejected.
        let mut bad = request(0xc10d, 0x0100_0000, 0x40004, BIG);
        put(&mut bad, 12, 0);
        put64(&mut bad, 96, SMALL);
        assert_eq!(Allocation::parse(&bad), Err(INVALID_FLAGS));
    }

    #[test]
    fn nvenc_block_linear_vram_rm_alloc_roundtrip() {
        let mut p = [0u8; 128];
        put(&mut p, 0, 0xc1d0_0021);
        put(&mut p, 8, 0x0001_c101);
        put(&mut p, 24, 0x1802_0004); // ALLOW_NONCONTIGUOUS | BLOCK_LINEAR | DEPTH_32
        put64(&mut p, 64, 2 << 20);
        put64(&mut p, 72, 2 << 20);
        let a = Allocation::parse_rm(0xc1d0_0021, 0x5c00_0001, 0x5c00_0088, LOCAL_USER, &p).unwrap();
        assert_eq!(
            (a.kind, a.page_kind, a.size, a.alignment, a.attr),
            (Kind::Vram, 6, 2 << 20, 2 << 20, 0x1102_0004)
        );
        a.reply_rm(&mut p, 0x5c00_0088, 6 << 20).unwrap();
        assert_eq!((word(&p, 24), wide(&p, 80)), (0x1102_0004, 6 << 20));
    }

    #[test]
    fn nvos02_system_memory_supports_multipage_cached_and_wc() {
        let mut p = [0u8; 56];
        put(&mut p, 0, 0xc1d0_0022);
        put(&mut p, 4, 0x8000_0001);
        put(&mut p, 8, 0x8000_0009);
        put(&mut p, 12, SYSTEM_MEMORY);
        put(&mut p, 16, 0x0000_1010); // NONCONTIGUOUS | CACHED | immediate map
        put64(&mut p, 32, (64 << 10) - 1);
        put(&mut p, 48, 42);
        let a = Allocation::from_nvos02_system(&p).unwrap();
        assert_eq!((a.kind, a.size, a.wc, a.gpu_cacheable), (Kind::System, 64 << 10, false, false));
        let m = Map::for_nvos02(a.client, a.device, a.memory, 42, a.size);
        assert_eq!((m.fd, m.size), (42, 64 << 10));

        // NVENC allocates a small write-back (5 << 12) non-contiguous page.
        put(&mut p, 16, 0x0000_5010);
        put64(&mut p, 32, 0xaf);
        let b = Allocation::from_nvos02_system(&p).unwrap();
        assert_eq!((b.kind, b.size, b.wc), (Kind::System, SMALL, false));
    }
}
