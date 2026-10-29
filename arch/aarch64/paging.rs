//! Pure EL1 stage-1 descriptors; no hardware or activation authority.
#![forbid(unsafe_code)]
/// Architecture-owned maximum journal size; numeric policy, not mapping authority.
pub const OWNED_JOURNAL_WRITES: usize = 520;

use aluminos_memory::tables::{Decoded, LeafAccess, Location, TableEncoder, TableError};
use aluminos_memory::{MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange};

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
    static_blocks: bool,
    owned_blocks: bool,
    canonical_runs: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Context {
    writable: bool,
    executable: bool,
    user: bool,
}
impl Format {
    /// Independently opt in to fresh exact-raw L3 run verification.
    pub fn with_canonical_leaf_runs(mut self) -> Self {
        self.canonical_runs = true;
        self
    }
    /// Opt in only the inactive bootstrap builder's exact-permission Normal 2MiB format.
    /// Owned runtime block admission is a separate policy.
    pub fn with_static_blocks(mut self) -> Self {
        self.static_blocks = true;
        self
    }
    /// Permit exact whole-span Normal RO/RW runtime blocks. Existing L3 tables
    /// remain pages; this does not grant promotion or partial-block mutation.
    pub fn with_owned_blocks(mut self) -> Self {
        self.owned_blocks = true;
        self
    }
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
            static_blocks: false,
            owned_blocks: false,
            canonical_runs: false,
        })
    }
}
impl TableEncoder for Format {
    type Context = Context;
    fn canonical_leaf_runs(&self) -> bool {
        self.canonical_runs
    }
    fn canonical_leaf_run(
        &self,
        virtual_range: VirtRange,
        physical_range: PhysRange,
        permissions: Permissions,
        kind: MemoryKind,
        context: Context,
    ) -> Result<Option<u64>, TableError> {
        if !self.canonical_runs || kind != MemoryKind::Normal {
            return Ok(None);
        }
        self.validate_span(virtual_range, physical_range)?;
        let first = self.encode_leaf(physical_range.start(), permissions, kind)?;
        let last_pa = physical_range
            .page(physical_range.page_count() - 1)
            .ok_or(TableError::Geometry)?;
        let delta = (physical_range.page_count() - 1)
            .checked_mul(4096)
            .ok_or(TableError::Geometry)?;
        let last = first.checked_add(delta).ok_or(TableError::Geometry)?;
        // PA bits form one contiguous aligned field. The fully validated
        // monotonic span's last word must retain EVERY non-PA bit; therefore
        // no interior stride can carry into descriptor attributes either.
        if first & self.mask != physical_range.start().get()
            || last & self.mask != last_pa.get()
            || last & !self.mask != first & !self.mask
        {
            return Err(TableError::Descriptor);
        }
        match self.decode(3, first, context)? {
            Decoded::Leaf {
                address,
                access,
                kind: actual_kind,
            } if address == physical_range.start()
                && actual_kind == kind
                && access.readable
                && !access.user
                && access.writable == permissions.writable()
                && access.executable == permissions.executable() =>
            {
                Ok(Some(first))
            }
            _ => Err(TableError::Mismatch),
        }
    }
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
    fn bootstrap_block_pages(&self, p: Permissions, k: MemoryKind) -> Option<u64> {
        (self.static_blocks && k == MemoryKind::Normal
            && matches!(p, Permissions::ReadWrite | Permissions::ReadOnly | Permissions::ReadExecute))
            .then_some(512)
    }
    fn owned_block_pages(&self, p: Permissions, k: MemoryKind) -> Option<u64> {
        (self.owned_blocks && k == MemoryKind::Normal
            && matches!(p, Permissions::ReadWrite | Permissions::ReadOnly)).then_some(512)
    }
    fn encode_block(
        &self,
        level: usize,
        pa: PhysAddr,
        p: Permissions,
        k: MemoryKind,
    ) -> Result<u64, TableError> {
        if level != 2 || (self.bootstrap_block_pages(p, k) != Some(512)
            && self.owned_block_pages(p, k) != Some(512)) {
            return Err(TableError::Descriptor);
        }
        if pa.get() & ((1 << 21) - 1) != 0 {
            return Err(TableError::Geometry);
        }
        self.validate_physical(pa)?;
        self.validate_physical(
            pa.checked_add((1 << 21) - 4096)
                .ok_or(TableError::Geometry)?,
        )?;
        // ARM 4K stage-1 level2 block is raw type01; leaf attributes match pages.
        Ok(self.encode_leaf(pa, p, k)? & !2)
    }
    fn leaf_pages(&self, level: usize) -> Option<u64> {
        match level {
            2 if self.static_blocks || self.owned_blocks => Some(512),
            3 => Some(1),
            _ => None,
        }
    }
    fn validate_span(
        &self,
        virtual_range: VirtRange,
        physical_range: PhysRange,
    ) -> Result<(), TableError> {
        if virtual_range.page_count() != physical_range.page_count() {
            return Err(TableError::Geometry);
        }
        let roundtrip = |va| -> Result<usize, TableError> {
            let location = self.locate(va)?;
            let offset = location
                .indices
                .into_iter()
                .fold(0u64, |n, i| (n << 9) | i as u64)
                << 12;
            if self.virtual_address(location.root, offset)? != va {
                return Err(TableError::Geometry);
            }
            Ok(location.root)
        };
        if !self.static_blocks && !self.owned_blocks && !self.canonical_runs {
            for index in 0..virtual_range.page_count() {
                roundtrip(virtual_range.page(index).ok_or(TableError::Geometry)?)?;
                self.validate_physical(physical_range.page(index).ok_or(TableError::Geometry)?)?;
            }
            return Ok(());
        }
        // Validated nonempty ranges are affine, aligned, and cannot wrap. Each
        // locate/virtual_address pair is a bijection within one of the two
        // supported contiguous 48-bit TTBR intervals. Same-root valid endpoints
        // therefore prove every interior 4K address, excluding the canonical hole.
        let last_va = VirtAddr::new(virtual_range.end().get() - 4096);
        if roundtrip(virtual_range.start())? != roundtrip(last_va)? {
            return Err(TableError::Geometry);
        }
        // The PA mask is one contiguous low-bit interval with a 4K-aligned power
        // of two limit. Valid first/last page bases prove the entire half-open
        // physical span, including the last page's bytes, without per-page work.
        self.validate_physical(physical_range.start())?;
        self.validate_physical(PhysAddr::new(physical_range.end().get() - 4096))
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
            MemoryKind::BootFramebuffer if !p.executable() => {
                self.framebuffer.ok_or(TableError::Descriptor)?
            }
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
        let block = (self.static_blocks || self.owned_blocks) && level == 2 && raw & 3 == 1;
        let address_mask = if block {
            self.mask & !((1 << 21) - 1)
        } else {
            self.mask
        };
        let allowed = address_mask
            | if level < 3 && !block {
                3 | (15 << 59)
            } else {
                0x7df | (3 << 53)
            };
        if raw & 3 != (if block { 1 } else { 3 }) || raw & !allowed != 0 {
            return Err(TableError::Descriptor);
        }
        let address = PhysAddr::new(raw & address_mask);
        if level < 3 && !block {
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
        if block {
            self.validate_physical(
                address
                    .checked_add((1 << 21) - 4096)
                    .ok_or(TableError::Descriptor)?,
            )?;
            if slot != self.normal {
                return Err(TableError::Descriptor);
            }
        }
        let kind = if slot == self.normal {
            MemoryKind::Normal
        } else if Some(slot) == self.framebuffer {
            // Even a restrictive ancestor cannot excuse an executable scanout leaf.
            if raw & (1 << 53) == 0 {
                return Err(TableError::Descriptor);
            }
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
    base: u64,
    bytes: usize,
    page_start: u64,
    page_end: u64,
    ctr: u64,
) -> Result<(u64, u64, u64), TableError> {
    let line = 4u64 << ((ctr >> 16) & 15);
    let end = base.checked_add(bytes as u64).ok_or(TableError::Geometry)?;
    let start = base & !(line - 1);
    let end = end.checked_add(line - 1).ok_or(TableError::Geometry)? & !(line - 1);
    if bytes == 0
        || page_start & 4095 != 0
        || page_end & 4095 != 0
        || start < page_start
        || end > page_end
        || start >= end
    {
        return Err(TableError::Geometry);
    }
    Ok((start, end, line))
}
