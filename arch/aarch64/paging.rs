//! Pure EL1 stage-1 descriptors; no hardware or activation authority.
#![forbid(unsafe_code)]
use aluminos_memory::tables::{Decoded, LeafAccess, Location, TableEncoder, TableError};
use aluminos_memory::{MemoryKind, Permissions, PhysAddr, VirtAddr};

/// Software snapshot only. TCR must describe the exact supported baseline;
/// EL/security/virtualization state and storage identity remain trusted-layer work.
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub physical_bits: u8,
    pub mair: u64,
    pub normal_slot: u8,
    pub device_slot: u8,
    pub tcr: u64,
    pub sctlr: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Format {
    mask: u64,
    normal: u8,
    device: u8,
    framebuffer: Option<u8>,
}
#[derive(Clone, Copy, Debug)]
pub struct Context {
    writable: bool,
    executable: bool,
    user: bool,
}
impl Format {
    /// Opt in to the pinned loader's distinct framebuffer slot; no hardware writes.
    pub fn new_with_framebuffer(s: Snapshot) -> Result<Self, TableError> {
        let mut format = Self::new(s)?;
        if s.normal_slot == 1 || s.device_slot == 1 || !matches!((s.mair >> 8) & 255, 0xff | 0x44) {
            return Err(TableError::Geometry);
        }
        format.framebuffer = Some(1);
        Ok(format)
    }
    pub fn new(s: Snapshot) -> Result<Self, TableError> {
        let ips = match s.physical_bits {
            32 => 0,
            36 => 1,
            40 => 2,
            42 => 3,
            44 => 4,
            48 => 5,
            _ => return Err(TableError::Geometry),
        };
        // T0SZ=T1SZ=16; TG0=4K/TG1=4K; WBWA inner-shareable walks.
        // All other bits zero: no TBI, HA/HD, HPD, DS, E0PD or extensions.
        if s.tcr != 0xb5103510 | (ips<<32) || s.sctlr&1==0
            // WXN, EE and E0E would alter the supported permission/byte model.
            || s.sctlr&((1<<19)|(1<<24)|(1<<25))!=0
            || s.normal_slot>7 || s.device_slot>7
            || (s.mair>>(8*s.normal_slot))&255!=255
            || (s.mair>>(8*s.device_slot))&255!=0
        {
            return Err(TableError::Geometry);
        }
        Ok(Self {
            mask: ((1u64 << s.physical_bits) - 1) & !4095,
            normal: s.normal_slot,
            device: s.device_slot,
            framebuffer: None,
        })
    }
}
impl TableEncoder for Format {
    type Context = Context;
    fn root_count(&self) -> usize {
        2
    }
    fn root_context(&self, _: usize) -> Context {
        Context {
            writable: true,
            executable: true,
            user: true,
        }
    }
    fn invalid(&self) -> u64 {
        0
    }
    fn locate(&self, va: VirtAddr) -> Result<Location, TableError> {
        let v = va.get();
        let root = match v >> 48 {
            0 => 0,
            0xffff => 1,
            _ => return Err(TableError::Geometry),
        };
        Ok(Location {
            root,
            indices: [39, 30, 21, 12].map(|s| ((v >> s) & 511) as usize),
        })
    }
    fn virtual_address(&self, root: usize, offset: u64) -> Result<VirtAddr, TableError> {
        if root > 1 || offset >> 48 != 0 {
            return Err(TableError::Geometry);
        }
        Ok(VirtAddr::new(
            offset | if root == 1 { 0xffff000000000000 } else { 0 },
        ))
    }
    fn validate_physical(&self, pa: PhysAddr) -> Result<(), TableError> {
        if pa.get() & !self.mask != 0 {
            Err(TableError::Geometry)
        } else {
            Ok(())
        }
    }
    fn encode_table(&self, level: usize, pa: PhysAddr) -> Result<u64, TableError> {
        if level >= 3 {
            return Err(TableError::Descriptor);
        }
        self.validate_physical(pa)?;
        Ok(pa.get() | 3)
    }
    fn encode_leaf(&self, pa: PhysAddr, p: Permissions, k: MemoryKind) -> Result<u64, TableError> {
        self.validate_physical(pa)?;
        let slot = match k {
            MemoryKind::Normal => self.normal,
            MemoryKind::BootFramebuffer if !p.executable() =>
                self.framebuffer.ok_or(TableError::Descriptor)?,
            MemoryKind::Device if !p.executable() => self.device,
            _ => return Err(TableError::Descriptor),
        };
        Ok(pa.get()
            | 3
            | ((slot as u64) << 2)
            | (3 << 8)
            | (1 << 10)
            | (1 << 54)
            | if p.writable() { 0 } else { 1 << 7 }
            | if p.executable() { 0 } else { 1 << 53 })
    }
    fn decode(&self, level: usize, raw: u64, c: Context) -> Result<Decoded<Context>, TableError> {
        if level > 3 {
            return Err(TableError::Descriptor);
        }
        if raw == 0 {
            return Ok(Decoded::Invalid);
        }
        let allowed = self.mask
            | if level < 3 {
                3 | (15 << 59)
            } else {
                0x7df | (3 << 53)
            };
        if raw & 3 != 3 || raw & !allowed != 0 {
            return Err(TableError::Descriptor);
        }
        let address = PhysAddr::new(raw & self.mask);
        if level < 3 {
            return Ok(Decoded::Table {
                address,
                context: Context {
                    writable: c.writable && raw & (1 << 62) == 0,
                    executable: c.executable && raw & (1 << 59) == 0,
                    user: c.user && raw & (1 << 61) == 0,
                },
            });
        }
        // AF is pre-set; HA/HD disabled. Require the emitted shareability and UXN.
        if raw & (1 << 10) == 0 || (raw >> 8) & 3 != 3 || raw & (1 << 54) == 0 {
            return Err(TableError::Descriptor);
        }
        let slot = ((raw >> 2) & 7) as u8;
        let kind = if slot == self.normal {
            MemoryKind::Normal
        } else if Some(slot) == self.framebuffer {
            // Even a restrictive ancestor cannot excuse an executable scanout leaf.
            if raw & (1 << 53) == 0 { return Err(TableError::Descriptor); }
            MemoryKind::BootFramebuffer
        } else if slot == self.device {
            MemoryKind::Device
        } else {
            return Err(TableError::Descriptor);
        };
        Ok(Decoded::Leaf {
            address,
            access: LeafAccess {
                readable: true,
                writable: c.writable && raw & (1 << 7) == 0,
                executable: c.executable && raw & (1 << 53) == 0,
                user: c.user && raw & (1 << 6) != 0,
            },
            kind,
        })
    }
}

/// Checked PoC cache-clean envelope from CTR_EL0.DminLine. Numeric plan only.
/// Maintenance never addresses a line outside the exclusively retained pages.
pub fn framebuffer_clean_range(
    base: u64, bytes: usize, page_start: u64, page_end: u64, ctr: u64,
) -> Result<(u64, u64, u64), TableError> {
    let line = 4u64 << ((ctr >> 16) & 15);
    let end = base.checked_add(bytes as u64).ok_or(TableError::Geometry)?;
    let start = base & !(line - 1);
    let end = end.checked_add(line - 1).ok_or(TableError::Geometry)? & !(line - 1);
    if bytes == 0 || page_start & 4095 != 0 || page_end & 4095 != 0
        || start < page_start || end > page_end || start >= end {
        return Err(TableError::Geometry);
    }
    Ok((start, end, line))
}
