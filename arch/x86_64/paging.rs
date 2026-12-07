//! Pure owned four-level descriptors. See kernel/memory/ENCODER-VERIFICATION.md.
#![forbid(unsafe_code)]
/// Architecture-owned maximum journal size; numeric policy, not mapping authority.
pub const OWNED_JOURNAL_WRITES: usize = 520;

use aluminos_memory::tables::{Decoded, LeafAccess, Location, TableEncoder, TableError};
use aluminos_memory::{MemoryKind, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange};

/// Untrusted software report, not a register read or activation capability.
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub physical_bits: u8,
    pub pat: u64,
    pub normal_slot: u8,
    pub device_slot: u8,
    pub nx: bool,
    pub pat_supported: bool,
    pub cr0: u64,
    pub cr4: u64,
    pub efer: u64,
    /// Caller reports WB MTRR type throughout every table and Normal physical page.
    /// Framebuffer coverage requires a separate effective-WC proof.
    /// This encoder neither reads MTRRs nor establishes that assertion.
    pub uniform_wb_mtrrs: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct Format {
    mask: u64,
    normal: u8,
    device: u8,
    framebuffer: Option<u8>,
    device_wc: bool,
    stable_ad: bool,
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
    /// Fresh bootstrap Normal blocks only; runtime block admission stays disabled.
    /// Existing lower-level tables are never promoted by this policy.
    pub fn with_static_blocks(mut self) -> Self { self.static_blocks = true; self }
    /// Permit exact whole-span Normal RO/RW runtime 2 MiB blocks.
    pub fn with_owned_blocks(mut self) -> Self { self.owned_blocks = true; self }
    /// Fresh exact-word L3 inspection recipes; every actual word is still read.
    pub fn with_canonical_leaf_runs(mut self) -> Self { self.canonical_runs = true; self }
    /// Opt in to the pinned loader's distinct framebuffer slot; no hardware writes.
    pub fn new_with_framebuffer(s: Snapshot) -> Result<Self, TableError> {
        let mut format = Self::new(s)?;
        if s.normal_slot == 5 || s.device_slot == 5 || (s.pat >> 40) & 255 != 1 {
            return Err(TableError::Geometry);
        }
        format.framebuffer = Some(5);
        format.device_wc = true;
        Ok(format)
    }
    /// Enable distinct tagged WC device leaves only after PAT5 is proven WC.
    pub fn new_with_device_wc(s: Snapshot) -> Result<Self, TableError> {
        let mut format = Self::new(s)?;
        if s.normal_slot == 5 || s.device_slot == 5 || (s.pat >> 40) & 255 != 1 {
            return Err(TableError::Geometry);
        }
        format.device_wc = true;
        Ok(format)
    }
    pub fn new(s: Snapshot) -> Result<Self, TableError> {
        let required_cr0 = (1 << 31) | (1 << 16) | 1;
        let required_efer = (1 << 8) | (1 << 10) | (1 << 11);
        if !(32..=52).contains(&s.physical_bits) || !s.nx || !s.pat_supported
            || !s.uniform_wb_mtrrs || s.cr0 & required_cr0 != required_cr0
            || s.cr0 & ((1<<29)|(1<<30)) != 0 || s.cr4 & (1<<5) == 0
            // Reject LA57, PCID, globals, SMEP/SMAP, keys, CET and LASS.
            || s.cr4 & ((1<<12)|(1<<17)|(1<<7)|(1<<20)|(1<<21)|(1<<22)|(1<<23)|(1<<24)|(1<<27)) != 0
            || s.efer & required_efer != required_efer
            || s.normal_slot > 7 || s.device_slot > 7
            || (s.pat >> (8*s.normal_slot)) & 255 != 6
            || (s.pat >> (8*s.device_slot)) & 255 != 0
            // SDM 253668-085US 5.9.2: child-structure fetch uses
            // i=2*PCD+PWT from its parent entry (here zero). Root fetch
            // depends on CR3, which this pure format does not validate.
            || s.pat & 255 != 6
        {
            return Err(TableError::Geometry);
        }
        Ok(Self {
            mask: ((1u64 << s.physical_bits) - 1) & !4095,
            normal: s.normal_slot,
            device: s.device_slot,
            framebuffer: None,
            device_wc: false,
            stable_ad: false,
            static_blocks: false,
            owned_blocks: false,
            canonical_runs: false,
        })
    }
    /// Prevent hardware descriptor-value mutation in an exclusively owned tree.
    /// Every present ancestor starts accessed; every leaf starts accessed/dirty,
    /// including RO leaves (CET is rejected). Hardware only sets these bits.
    /// This mode rejects clearing either bit and provides no usage accounting.
    pub fn with_stable_ad(mut self) -> Self { self.stable_ad=true; self }
    fn slot_bits(slot: u8) -> u64 {
        ((slot as u64 & 3) << 3) | ((slot as u64 & 4) << 5)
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
        1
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
        let high = v >> 48;
        if high != if v & (1 << 47) == 0 { 0 } else { 0xffff } {
            return Err(TableError::Geometry);
        }
        Ok(Location {
            root: 0,
            indices: [39, 30, 21, 12].map(|s| ((v >> s) & 511) as usize),
        })
    }
    fn virtual_address(&self, root: usize, offset: u64) -> Result<VirtAddr, TableError> {
        if root != 0 || offset >> 48 != 0 {
            return Err(TableError::Geometry);
        }
        Ok(VirtAddr::new(
            offset
                | if offset & (1 << 47) != 0 {
                    0xffff000000000000
                } else {
                    0
                },
        ))
    }
    fn validate_physical(&self, pa: PhysAddr) -> Result<(), TableError> {
        if pa.get() & !self.mask != 0 {
            Err(TableError::Geometry)
        } else {
            Ok(())
        }
    }
    fn validate_span(&self, virtual_range: VirtRange, physical_range: PhysRange) -> Result<(), TableError> {
        if virtual_range.page_count() != physical_range.page_count() { return Err(TableError::Geometry); }
        let roundtrip = |va| -> Result<(), TableError> {
            let location = self.locate(va)?;
            let offset = location.indices.into_iter().fold(0u64, |n, i| (n << 9) | i as u64) << 12;
            if self.virtual_address(location.root, offset)? != va { return Err(TableError::Geometry); }
            Ok(())
        };
        if !self.static_blocks && !self.owned_blocks && !self.canonical_runs {
            for index in 0..virtual_range.page_count() {
                roundtrip(virtual_range.page(index).ok_or(TableError::Geometry)?)?;
                self.validate_physical(physical_range.page(index).ok_or(TableError::Geometry)?)?;
            }
            return Ok(());
        }
        // A canonical half is a contiguous affine 47-bit interval. Valid aligned
        // endpoints in the SAME half prove every interior location; unlike ARM,
        // both halves use one root, so root equality alone cannot exclude its hole.
        let first = virtual_range.start();
        let last = VirtAddr::new(virtual_range.end().get() - 4096);
        roundtrip(first)?; roundtrip(last)?;
        if first.get() >> 47 != last.get() >> 47 { return Err(TableError::Geometry); }
        // The contiguous PA mask proves the entire span, including final bytes.
        self.validate_physical(physical_range.start())?;
        self.validate_physical(PhysAddr::new(physical_range.end().get() - 4096))
    }
    fn bootstrap_block_pages(&self, p: Permissions, k: MemoryKind) -> Option<u64> {
        (self.static_blocks && k == MemoryKind::Normal
            && matches!(p, Permissions::ReadOnly | Permissions::ReadWrite | Permissions::ReadExecute)).then_some(512)
    }
    fn owned_block_pages(&self, p: Permissions, k: MemoryKind) -> Option<u64> {
        (self.owned_blocks && k == MemoryKind::Normal
            && matches!(p, Permissions::ReadWrite | Permissions::ReadOnly | Permissions::ReadExecute)).then_some(512)
    }
    fn encode_block(&self, level: usize, pa: PhysAddr, p: Permissions, k: MemoryKind) -> Result<u64, TableError> {
        if level != 2 || (self.bootstrap_block_pages(p, k) != Some(512) && self.owned_block_pages(p, k) != Some(512)) { return Err(TableError::Descriptor); }
        if pa.get() & ((1 << 21) - 1) != 0 { return Err(TableError::Geometry); }
        self.validate_physical(pa)?;
        self.validate_physical(pa.checked_add((1 << 21) - 4096).ok_or(TableError::Geometry)?)?;
        // Intel SDM 253668-085US Table5-18: PS=bit7, PAT=bit12,
        // PA[M-1:21], reserved[20:13]. CR4.PSE is irrelevant in long mode.
        let page = self.encode_leaf(pa, p, k)?;
        Ok((page & !(1 << 7)) | (1 << 7) | ((page & (1 << 7)) << 5))
    }
    fn leaf_pages(&self, level: usize) -> Option<u64> {
        match level { 2 if self.static_blocks || self.owned_blocks => Some(512), 3 => Some(1), _ => None }
    }
    fn encode_table(&self, level: usize, pa: PhysAddr) -> Result<u64, TableError> {
        if level >= 3 {
            return Err(TableError::Descriptor);
        }
        self.validate_physical(pa)?;
        Ok(pa.get() | 3 | if self.stable_ad {0x20} else {0})
    }
    fn encode_leaf(&self, pa: PhysAddr, p: Permissions, k: MemoryKind) -> Result<u64, TableError> {
        self.validate_physical(pa)?;
        let slot = match k {
            MemoryKind::DeviceWriteCombining | MemoryKind::DmaWriteCombining if !p.executable() && self.device_wc => 5,
            MemoryKind::Normal => self.normal,
            MemoryKind::BootFramebuffer if !p.executable() => {
                self.framebuffer.ok_or(TableError::Descriptor)?
            }
            MemoryKind::Device if !p.executable() => self.device,
            _ => return Err(TableError::Descriptor),
        };
        Ok(pa.get()
            | 1
            | if p.writable() { 2 } else { 0 }
            | if p.executable() { 0 } else { 1 << 63 }
            | Self::slot_bits(slot)
            | if k == MemoryKind::DmaWriteCombining { 1 << 10 } else { 0 }
            | if k == MemoryKind::DeviceWriteCombining { 1 << 9 } else { 0 }
            | if self.stable_ad {0x60} else {0})
    }
    fn decode(&self, level: usize, raw: u64, c: Context) -> Result<Decoded<Context>, TableError> {
        if level > 3 {
            return Err(TableError::Descriptor);
        }
        if raw == 0 {
            return Ok(Decoded::Invalid);
        }
        let block = (self.static_blocks || self.owned_blocks) && level == 2 && raw & (1 << 7) != 0;
        let address_mask = if block { self.mask & !((1 << 21) - 1) } else { self.mask };
        let stable = if level<3 && !block {0x20} else {0x60};
        if self.stable_ad && raw&stable!=stable {return Err(TableError::Descriptor);}
        let allowed = address_mask
            | if block {
                0x10ff | (1 << 63)
            } else if level < 3 {
                0x27 | (1 << 63)
            } else {
                0x6ff | (1 << 63)
            };
        if raw & 1 == 0 || raw & !allowed != 0 {
            return Err(TableError::Descriptor);
        }
        let address = PhysAddr::new(raw & address_mask);
        let context = Context {
            writable: c.writable && raw & 2 != 0,
            executable: c.executable && raw & (1 << 63) == 0,
            user: c.user && raw & 4 != 0,
        };
        if level < 3 && !block {
            return Ok(Decoded::Table { address, context });
        }
        let pat_shift = if block { 10 } else { 5 };
        let slot = (((raw >> 3) & 3) | ((raw >> pat_shift) & 4)) as u8;
        if block {
            self.validate_physical(address.checked_add((1 << 21) - 4096).ok_or(TableError::Descriptor)?)?;
            if slot != self.normal { return Err(TableError::Descriptor); }
        }
        let wc_tag = raw & (1 << 9) != 0;
        let kind = if raw & (1 << 10) != 0 && !block {
            if wc_tag || slot != 5 || !self.device_wc || raw & (1 << 63) == 0 {return Err(TableError::Descriptor);}
            MemoryKind::DmaWriteCombining
        } else if wc_tag {
            if slot != 5 || !self.device_wc || raw & (1 << 63) == 0 {
                return Err(TableError::Descriptor);
            }
            MemoryKind::DeviceWriteCombining
        } else if slot == self.normal {
            MemoryKind::Normal
        } else if Some(slot) == self.framebuffer {
            // Even a restrictive ancestor cannot excuse an executable scanout leaf.
            if raw & (1 << 63) == 0 {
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
                writable: context.writable,
                executable: context.executable,
                user: context.user,
            },
            kind,
        })
    }
}
