// SPDX-License-Identifier: GPL-2.0
//! GA106 GMMU v2 for a single externally managed R615 NV_FERMI_VASPACE_A.
//!
//! The caller serializes edits with all users of the idle PDB. It authenticates
//! the memory object, pins each backing before map and retains it until unmap
//! and the TLB acknowledgement have succeeded. A numeric PA is never a pin.
//! Keep the entire Space through UNSET_PAGE_DIRECTORY, including on failure.
//!
//! The Space is the sole writer of the leaf tables. R615 receives an
//! EXTERNALLY_OWNED VA and a private PDB. The GMMU walks these entries
//! without writing accessed/dirty bits. Aliases, GR, SMSKED and explicit
//! UVM mappings share the same locked Space. A second writer (for example
//! a fault handler) would have to participate in this protocol.
#![forbid(unsafe_code)]

#[cfg(not(test))]
use super::gpu_vm as vm;
#[cfg(not(test))]
use kernel::prelude::{KVVec as List, GFP_KERNEL_ACCOUNT};
#[cfg(test)]
use std::vec::Vec as List;
#[cfg(test)]
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../kernel/src/nvidia/nvidia_gpu_vm.rs"]
mod vm;

const PAGE: u64 = 4096;
const BLOCK: u64 = 65536;
const HUGE: u64 = 2 << 20;
const SLOTS: usize = (BLOCK / PAGE) as usize;
const BIG_KEY: u32 = 1 << 31;
/// Private GR storage below the 40-bit engine limit. Keep the final 8 GiB
/// available to clients, including the ICD's fixed VA at 0xffffff0000.
pub const RM_GR_WINDOW: core::ops::Range<u64> =
    ((1u64 << 40) - (16 << 30))..((1u64 << 40) - (8 << 30));
// NV_MMU_VER2_PTE_PRIVILEGE. Hiding the range from NVOS32 alone would
// still let user-submitted GPU methods access kernel context state.
const PRIVILEGE: u64 = 1 << 5;
// NV_MMU_VER2_PTE_READ_ONLY (bit 6, dev_mmu.h).
const READ_ONLY: u64 = 1 << 6;
// R615 kgmmuFmtFamiliesInit_GM200: INVALID + VOL reads as zero.
// Plain invalid entries (0) must still fault. NV4K is only for ATS.
const SPARSE: u64 = 8;
use vm::LeafSize::{self, Big64K, Huge2M, Small4K};

/// One exclusively owned, scrubbed 64 KiB framebuffer allocation.
pub trait Block {
    /// Return its physical address only if it cannot be mapped by a client.
    fn private_base(&self) -> Option<u64>;
}

#[cfg(not(test))]
impl Block for crate::api::VramLease {
    fn private_base(&self) -> Option<u64> {
        (self.size() == BLOCK && self.bar_offset().is_none()).then_some(self.base())
    }
}

/// Failures while editing an external page directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Misaligned, out of range or unsupported page.
    Invalid,
    /// Already mapped, absent, or different from the expected binding.
    Overlap,
    /// No table storage or host metadata available.
    NoMemory,
    /// Backend failure before publication.
    Io,
    /// Ownership mismatch, uncertain publication or missing acknowledgement.
    /// Quarantine the address space and keep all potentially referenced pins.
    Poisoned,
}

/// All offsets are bytes within the supplied block. Never dereference a
/// hardware PDE as an address. Only the CPU's private index selects a block.
pub(crate) trait Storage<T> {
    /// Return a fresh, zeroed block exclusive to this Space until drop.
    fn allocate(&mut self) -> Result<T, Error>;
    fn read(&mut self, block: &T, offset: u64) -> Result<u64, Error>;
    fn write(&mut self, block: &T, offset: u64, value: u64) -> Result<(), Error>;
    /// Contiguous entries in one table. Publish in descending order.
    /// No later directory pointer can be visible until these writes drain.
    fn write_run(&mut self, block: &T, offset: u64, values: &[u64]) -> Result<(), Error> {
        for (i, &v) in values.iter().enumerate().rev() {
            self.write(block, offset + i as u64 * 8, v)?;
        }
        Ok(())
    }
    /// Drain preceding writes, issue the PDB-specific TLB invalidation and
    /// wait for global acknowledgement before returning success.
    fn flush(&mut self, words: [u32; 3]) -> Result<(), Error>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Backing {
    Vram(u64),
    RawColor(u64),
    System(u64),
    // SYS_COH without VOL. Only for explicit GPU_CACHEABLE requests.
    CachedSystem(u64),
}

impl Backing {
    fn entry(self, kind: u8, size: LeafSize) -> Result<u64, Error> {
        let (physical, aperture) = match self {
            Self::RawColor(pa) if kind == 8 => (pa, vm::Aperture::Vram),
            Self::RawColor(_) => return Err(Error::Invalid),
            Self::Vram(pa) => (pa, vm::Aperture::Vram),
            Self::System(dma) | Self::CachedSystem(dma) => (dma, vm::Aperture::CoherentRam),
        };
        vm::Page {
            physical,
            aperture,
            kind,
            raw_compressed: matches!(self, Self::RawColor(_)),
        }
        .entry_for(size)
        // GMMU v2 NV_MMU_VER2_PTE_VOL is bit 3. Preserve the coherent
        // aperture and all address, format and access checks above.
        .map(|pte| if matches!(self, Self::CachedSystem(_)) { pte & !8 } else { pte })
        .map_err(|_| Error::Invalid)
    }
}

// The callback always resolves 4 KiB DMA pages. One aligned base alone
// cannot establish contiguity for the remaining fifteen pages in a BIG PTE.
fn big_entry(
    pages: &mut impl FnMut(u64) -> Result<Backing, Error>,
    offset: u64,
    kind: u8,
) -> Result<u64, Error> {
    let first = pages(offset)?;
    let value = first.entry(kind, Big64K)?;
    for i in 1..16 {
        let delta = i * PAGE;
        let expected = match first {
            Backing::RawColor(pa) => Backing::RawColor(pa + delta),
            Backing::Vram(pa) => Backing::Vram(pa + delta),
            Backing::System(pa) => Backing::System(pa + delta),
            Backing::CachedSystem(pa) => Backing::CachedSystem(pa + delta),
        };
        if pages(offset + delta)? != expected {
            return Err(Error::Invalid);
        }
    }
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Map,
    Unmap,
    MapPrivate,
    UnmapPrivate,
    Replace,
    Clear,
    Reserve,
    Release,
    Verify,
}

fn append<T>(list: &mut List<T>, item: T) -> Result<(), Error> {
    #[cfg(not(test))]
    list.push(item, GFP_KERNEL_ACCOUNT)
        .map_err(|_| Error::NoMemory)?;
    #[cfg(test)]
    {
        list.try_reserve(1).map_err(|_| Error::NoMemory)?;
        list.push(item);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Node {
    // Bits 48:21 plus two bits to distinguish the four child levels.
    key: u32,
    slot: u32,
}

struct Edit {
    slot: u32,
    offset: u32,
    value: u64,
    leaf_index: Option<u32>,
}

/// PDB and lazily allocated, private 4 KiB tables for a single RM space.
/// Empty paths stay owned until detach. No GPU may race table recycling.
#[must_use]
pub struct Space<T> {
    root: T,
    extra: List<T>,
    // Sorted by (VA prefix, level). Slot zero is the four-entry PDB.
    nodes: List<Node>,
    // Indexed by physical slot - 1, independent of the sorted index.
    // A directory has no software image. Retain the exact 64-bit PTEs
    // for each leaf, including page kind, privilege and sparse holes.
    leaves: List<List<u64>>,
    // An active mapping has the same PTE in a sparse or ordinary reservation.
    // Remember which empty state to restore even across partial unmaps.
    sparse: List<core::ops::Range<u64>>,
    base: u64,
    end: u64,
    flush: [u32; 3],
    poisoned: bool,
}

fn physical(block: &impl Block) -> Result<u64, Error> {
    block
        .private_base()
        .filter(|&p| p != 0 && p & (BLOCK - 1) == 0 && p < 1 << 37)
        .ok_or(Error::Invalid)
}

impl<T: Block> Space<T> {
    /// Adopt a freshly cleared, unbound root. The RM allocation determines
    /// the lower VA limit, which may be zero or below Mesa's reserved range.
    pub fn new(root: T, base: u64, size: u64) -> Result<Self, Error> {
        let end = base.checked_add(size).ok_or(Error::Invalid)?;
        if size == 0 || (base | size) & (PAGE - 1) != 0 || end > vm::VA_LIMIT {
            return Err(Error::Invalid);
        }
        let mut flush = vm::invalidate_pdb(physical(&root)?).map_err(|_| Error::Invalid)?;
        flush[0] &= !2; // PDB aperture VID_MEM, like SET_PAGE_DIRECTORY flags 8.
        Ok(Self {
            root,
            base,
            end,
            extra: List::new(),
            nodes: List::new(),
            leaves: List::new(),
            sparse: List::new(),
            flush,
            poisoned: false,
        })
    }

    /// Borrow the same PDB lease for RmChild::Space throughout its lifetime.
    pub fn root(&self) -> &T {
        &self.root
    }

    /// A failed hardware edit requires quiescence and confirmed detach.
    pub fn poisoned(&self) -> bool {
        self.poisoned
    }

    /// Physical identity of a pinned PDB, also for aliases of this space.
    pub(crate) fn identity(&self) -> Result<u64, Error> {
        physical(&self.root)
    }

    /// Install or retire kernel context pages. The backing is contiguous
    /// and retained by the GR pool, independent of all client heap objects.
    pub(crate) fn private(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        backing: Backing,
        install: bool,
    ) -> Result<(), Error> {
        self.private_with(io, va, bytes, backing, install, true)
    }

    /// Map or unmap a Falcon video context buffer in RM_GR_WINDOW.
    /// Ampere Falcon video engines (NVDEC/NVENC/OFA) access their context via
    /// non-privileged FBIF DMA (matching R615 kchannelMapEngineCtxBuf / ce_probe).
    pub(crate) fn private_video(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        backing: Backing,
        install: bool,
    ) -> Result<(), Error> {
        self.private_with(io, va, bytes, backing, install, false)
    }

    fn private_with(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        backing: Backing,
        install: bool,
        privileged: bool,
    ) -> Result<(), Error> {
        let op = if install {
            Change::MapPrivate
        } else {
            Change::UnmapPrivate
        };
        let priv_bit = if privileged { PRIVILEGE } else { 0 };
        self.change(io, va, bytes, Small4K, op, |offset| {
            let pa = |base: u64| base.checked_add(offset).ok_or(Error::Invalid);
            let page = match backing {
                Backing::RawColor(_) => return Err(Error::Invalid),
                Backing::Vram(base) => Backing::Vram(pa(base)?),
                Backing::System(base) => Backing::System(pa(base)?),
                Backing::CachedSystem(base) => Backing::CachedSystem(pa(base)?),
            };
            Ok(page.entry(0, Small4K)? | priv_bit)
        })
    }

    fn location(&self, slot: u32, offset: u32) -> (&T, u64) {
        let index = slot as usize / SLOTS;
        let block = if index == 0 {
            &self.root
        } else {
            &self.extra[index - 1]
        };
        (
            block,
            (slot as usize % SLOTS) as u64 * PAGE + u64::from(offset),
        )
    }

    fn owns(&self, address: u64) -> bool {
        let base = address & !(BLOCK - 1);
        self.root.private_base() == Some(base)
            || self.extra.iter().any(|b| b.private_base() == Some(base))
    }

    fn directory_word(
        &self,
        io: &mut impl Storage<T>,
        leaves_original: usize,
        slot: u32,
        offset: u32,
    ) -> Result<u64, Error> {
        // Slots are indexed by `self.leaves` (append-only and scrubbed before
        // adoption), which can exceed `self.nodes.len()` after Huge2M retires
        // empty leaf directories. Staged slots have never been written or linked.
        if slot as usize > leaves_original {
            return Ok(0);
        }
        let (block, off) = self.location(slot, offset);
        io.read(block, off)
    }

    fn leaf_word(&self, slot: u32, offset: u32) -> u64 {
        self.leaves[slot as usize - 1][offset as usize / 8]
    }

    fn allocate(&mut self, io: &mut impl Storage<T>, key: u32) -> Result<Node, Error> {
        let slot = u32::try_from(self.leaves.len() + 1).map_err(|_| Error::NoMemory)?;
        if slot as usize % SLOTS == 0 {
            let block = io.allocate()?;
            if self.owns(physical(&block)?) {
                return Err(Error::Invalid);
            }
            append(&mut self.extra, block)?;
        }
        let mut words = List::new();
        if key & 3 == 3 || key & 3 == 2 {
            // Level 3 leaf tables span 2 MiB (512 x 4K or 32 x 64K).
            // Level 2 PD0 tables span 512 MiB (256 dual-PDE slots, each
            // optionally holding a single 2 MiB Huge PTE in its low word).
            let count = if key & 3 == 2 {
                256
            } else {
                let page = if key & BIG_KEY == 0 { PAGE } else { BLOCK };
                ((1 << 21) / page) as usize
            };
            #[cfg(not(test))]
            words
                .resize(count, 0, GFP_KERNEL_ACCOUNT)
                .map_err(|_| Error::NoMemory)?;
            #[cfg(test)]
            {
                words.try_reserve(count).map_err(|_| Error::NoMemory)?;
                words.resize(count, 0);
            }
        }
        append(&mut self.leaves, words)?;
        let node = Node { key, slot };
        append(&mut self.nodes, node)?;
        Ok(node)
    }

    fn directory(&self, child: Node) -> Result<u64, Error> {
        let (block, off) = self.location(child.slot, 0);
        Ok(((physical(block)? + off) >> 4) | 2)
    }

    fn child(
        &self,
        io: &mut impl Storage<T>,
        original: usize,
        leaves_original: usize,
        slot: u32,
        offset: u32,
        key: u32,
    ) -> Result<Option<Node>, Error> {
        let node = self.nodes[..original]
            .binary_search_by_key(&key, |n| n.key)
            .ok()
            .map(|i| self.nodes[i]);
        let expected = match node {
            Some(n) => self.directory(n)?,
            None => 0,
        };
        if self.directory_word(io, leaves_original, slot, offset)? != expected {
            return Err(Error::Poisoned);
        }
        Ok(node)
    }

    /// GA10X PD0 holds two independent directories per 2 MiB. Both may be
    /// active, but the same VA may have at most one nonzero translation.
    /// Each ascending range visits a prefix only once, including staged nodes.
    fn path(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        original: usize,
        leaves_original: usize,
        branch: &mut [Option<Node>; 3],
        edits: &mut List<Edit>,
        size: LeafSize,
        create: bool,
    ) -> Result<(u32, Option<u32>), Error> {
        let mut slot = 0;
        let mut opposite = None;
        for (level, shift) in [47, 38, 29, 21].into_iter().enumerate() {
            if size == Huge2M && level == 3 {
                break;
            }
            let prefix = (va >> shift) as u32;
            let mut key = (prefix << 2) | level as u32;
            if level < 3 {
                if let Some(node) = branch[level].filter(|n| n.key == key) {
                    slot = node.slot;
                    continue;
                }
            }
            let offset = match level {
                0 => (prefix & 3) * 8,
                3 => {
                    // Reject installing or walking a Small4K/Big64K leaf table
                    // in a 2 MiB PD0 slot that currently holds a Huge2M PTE.
                    let pd0_idx = (prefix & 255) as usize;
                    if self.leaves[slot as usize - 1][pd0_idx] != 0 {
                        return Err(Error::Overlap);
                    }
                    let mut off = (prefix & 255) * 16;
                    if size == Big64K {
                        key |= BIG_KEY;
                    } else {
                        off += 8;
                    }
                    opposite = self
                        .child(io, original, leaves_original, slot, off ^ 8, key ^ BIG_KEY)?
                        .map(|other| other.slot);
                    off
                }
                _ => (prefix & 511) * 8,
            };
            let child = match self.child(io, original, leaves_original, slot, offset, key)? {
                Some(node) => node,
                None if !create => return Err(Error::Overlap),
                None => {
                    let node = self.allocate(io, key)?;
                    append(
                        edits,
                        Edit {
                            slot,
                            offset,
                            value: self.directory(node)?,
                            leaf_index: None,
                        },
                    )?;
                    node
                }
            };
            if level < 3 {
                branch[level] = Some(child);
            }
            slot = child.slot;
        }
        Ok((slot, opposite))
    }

    /// GA106 compute object message page. R615 kgrobjSetComputeMmio
    /// uses the physical channel ID in the ignored address field for
    /// diagnostics. Only the authenticated C7C0 path may emit this ChID.
    pub(crate) fn smsked(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        chid: u32,
        install: bool,
    ) -> Result<(), Error> {
        // USERD pages 8..512 are reserved for these diagnostic clients.
        if !(64..4096).contains(&chid) {
            return Err(Error::Invalid);
        }
        let entry = (0x0fu64 << 56) | (u64::from(chid) << 8) | 1;
        let op = if install { Change::Map } else { Change::Unmap };
        self.change(io, va, PAGE, Small4K, op, |_| Ok(entry))
    }

    /// R615 uvm_map_sked_reflected_range maps exactly one GPU page.
    /// Ampere inherits Turing's make_sked_reflected_pte: VALID and
    /// KIND_SMSKED_MESSAGE only, with neither a PFN nor a channel ID.
    pub(crate) fn sked_reflected(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        install: bool,
    ) -> Result<(), Error> {
        let size = match bytes {
            PAGE => Small4K,
            BLOCK => Big64K,
            _ => return Err(Error::Invalid),
        };
        // A BIG sparse reservation is owned by RM, even when its PTE
        // is an empty hole. UVM must not turn it into a message page.
        if self.sparse.iter().any(|r| r.contains(&va)) {
            return Err(Error::Overlap);
        }
        let op = if install { Change::Map } else { Change::Unmap };
        self.change(io, va, bytes, size, op, |_| Ok(0x0f00_0000_0000_0001))
    }

    /// The page callback is evaluated once per 4 KiB, at a byte offset
    /// relative to va. A scattered DMA mapping need not be physically linear.
    pub(crate) fn map(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Small4K, Change::Map, |off| {
            pages(off)?.entry(kind, Small4K)
        })
    }

    /// Remove only the supplied exact backing. Partial unmaps are permitted.
    pub(crate) fn unmap(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Small4K, Change::Unmap, |off| {
            pages(off)?.entry(kind, Small4K)
        })
    }

    /// NVOS46 PAGE_SIZE_BIG on a 64 KiB space. Never fall back to small PTEs.
    pub(crate) fn map_big(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Big64K, Change::Map, |off| {
            big_entry(&mut pages, off, kind)
        })
    }

    pub(crate) fn unmap_big(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Big64K, Change::Unmap, |off| {
            big_entry(&mut pages, off, kind)
        })
    }

    /// 2 MiB Huge PTEs written directly into PD0 dual-PDE low words
    /// (NV_MMU_VER2_DUAL_PDE_IS_PTE_TRUE). Caller must supply 2 MiB-aligned
    /// contiguous VRAM backings; callback is evaluated once per 2 MiB page.
    pub(crate) fn map_huge(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Huge2M, Change::Map, |off| {
            pages(off)?.entry(kind, Huge2M)
        })
    }

    pub(crate) fn unmap_huge(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        kind: u8,
        mut pages: impl FnMut(u64) -> Result<Backing, Error>,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Huge2M, Change::Unmap, |off| {
            pages(off)?.entry(kind, Huge2M)
        })
    }

    /// NVOS32 SPARSE | VIRTUAL with ATTR_PAGE_SIZE_BIG. Populate all holes
    /// immediately. Neither a real zero page nor a fault handler is involved.
    pub(crate) fn reserve_sparse(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Big64K, Change::Reserve, |_| Ok(SPARSE))
    }

    /// Revert a complete, unbound reservation to the ordinary faulting state.
    pub(crate) fn release_sparse(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Big64K, Change::Release, |_| Ok(SPARSE))
    }

    /// NVOS47 can target a hole before the first physical bind. Only an
    /// already sparse range is a no-op, and every affected PTE must agree.
    pub(crate) fn verify_sparse(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Big64K, Change::Verify, |_| Ok(SPARSE))
    }

    /// Install or update a single 4 KiB GPU PTE in-place for UVM/HMM fault
    /// servicing or migration (e.g. invalid -> RO/RW, RO -> RW, RAM <-> VRAM).
    pub(crate) fn replace_page(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        backing: Backing,
        read_only: bool,
    ) -> Result<(), Error> {
        let mut pte = backing.entry(0, Small4K)?;
        if read_only {
            pte |= READ_ONLY;
        }
        self.change(io, va, PAGE, Small4K, Change::Replace, |_| Ok(pte))
    }

    /// Clear a single 4 KiB GPU PTE (e.g. CPU fault eviction or HMM
    /// mmu_interval_notifier invalidation). Succeeds as a no-op if the page
    /// or its leaf table is already absent. Returns true when a live PTE was
    /// cleared and its TLB flush completed.
    pub(crate) fn clear_page(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
    ) -> Result<bool, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if va & (PAGE - 1) != 0
            || va < self.base
            || va.checked_add(PAGE).is_none_or(|e| e > self.end)
            || (va < RM_GR_WINDOW.end && RM_GR_WINDOW.start < va + PAGE)
        {
            return Err(Error::Invalid);
        }
        let key = (((va >> 21) as u32) << 2) | 3;
        let Ok(idx) = self.nodes.binary_search_by_key(&key, |n| n.key) else {
            return Ok(false);
        };
        let slot = self.nodes[idx].slot;
        let leaf_index = ((va & 0x1f_ffff) / PAGE) as usize;
        if self.leaves[slot as usize - 1][leaf_index] == 0 {
            return Ok(false);
        }
        self.change(io, va, PAGE, Small4K, Change::Clear, |_| Ok(0))?;
        Ok(true)
    }

    /// Atomically replace a contiguous 4 KiB-aligned VRAM range `[va, va + bytes)`
    /// with a single batched PTE update and single TLB flush.
    pub(crate) fn replace_vram_range(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        phys_base: u64,
        bytes: u64,
        read_only: bool,
    ) -> Result<(), Error> {
        self.change(io, va, bytes, Small4K, Change::Replace, |off| {
            let mut pte = Backing::Vram(phys_base.checked_add(off).ok_or(Error::Invalid)?)
                .entry(0, Small4K)?;
            if read_only {
                pte |= READ_ONLY;
            }
            Ok(pte)
        })
    }

    /// Atomically replace a contiguous range of 4 KiB system-memory DMA pages
    /// with a single batched PTE update and single TLB flush.
    pub(crate) fn replace_system_pages(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        dmas: &[u64],
        read_only: bool,
    ) -> Result<(), Error> {
        let bytes = (dmas.len() as u64).checked_mul(PAGE).ok_or(Error::Invalid)?;
        self.change(io, va, bytes, Small4K, Change::Replace, |off| {
            let idx = (off / PAGE) as usize;
            let mut pte = Backing::System(dmas[idx]).entry(0, Small4K)?;
            if read_only {
                pte |= READ_ONLY;
            }
            Ok(pte)
        })
    }

    /// Clear all live 4 KiB GPU PTEs in `[va, va + bytes)` without allocating
    /// absent leaf tables, issuing at most one TLB flush per 2 MiB leaf span.
    pub(crate) fn clear_range(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
    ) -> Result<bool, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        let end = va.checked_add(bytes).ok_or(Error::Invalid)?;
        if bytes == 0
            || (va | bytes) & (PAGE - 1) != 0
            || va < self.base
            || end > self.end
            || (va < RM_GR_WINDOW.end && RM_GR_WINDOW.start < end)
        {
            return Err(Error::Invalid);
        }
        let mut cleared_any = false;
        let mut cur = va;
        while cur < end {
            let limit = end.min(((cur >> 21) + 1) << 21);
            let key = (((cur >> 21) as u32) << 2) | 3;
            if let Ok(idx) = self.nodes.binary_search_by_key(&key, |n| n.key) {
                let slot = self.nodes[idx].slot;
                let first = ((cur & 0x1f_ffff) / PAGE) as usize;
                let last = (((limit - 1) & 0x1f_ffff) / PAGE) as usize;
                if self.leaves[slot as usize - 1][first..=last]
                    .iter()
                    .any(|&w| w != 0)
                {
                    self.change(io, cur, limit - cur, Small4K, Change::Clear, |_| Ok(0))?;
                    cleared_any = true;
                }
            }
            cur = limit;
        }
        Ok(cleared_any)
    }

    fn change(
        &mut self,
        io: &mut impl Storage<T>,
        va: u64,
        bytes: u64,
        size: LeafSize,
        op: Change,
        mut entry: impl FnMut(u64) -> Result<u64, Error>,
    ) -> Result<(), Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        let end = va.checked_add(bytes).ok_or(Error::Invalid)?;
        if bytes == 0 || (va | bytes) & (size.bytes() - 1) != 0 {
            return Err(Error::Invalid);
        }
        if matches!(op, Change::MapPrivate | Change::UnmapPrivate) {
            if va < RM_GR_WINDOW.start || end > RM_GR_WINDOW.end {
                return Err(Error::Invalid);
            }
        } else if va < self.base
            || end > self.end
            || (va < RM_GR_WINDOW.end && RM_GR_WINDOW.start < end)
        {
            return Err(Error::Invalid);
        }
        let sparse = self.sparse.iter().position(|r| va < r.end && r.start < end);
        if let Some(i) = sparse {
            let r = &self.sparse[i];
            if size != Big64K
                || op == Change::Reserve
                || va < r.start
                || end > r.end
                || (op == Change::Release && *r != (va..end))
            {
                return Err(Error::Overlap);
            }
        } else if matches!(op, Change::Release | Change::Verify) {
            return Err(Error::Overlap);
        }
        let empty = if sparse.is_some() { SPARSE } else { 0 };
        let create = matches!(
            op,
            Change::Map | Change::MapPrivate | Change::Replace | Change::Reserve
        );
        let original = self.nodes.len();
        let leaves_original = self.leaves.len();
        let blocks = self.extra.len();
        let mut edits = List::new();
        let mut retired = List::<u32>::new();
        let prepare = (|| {
            let mut branch = [None; 3];
            let mut at = va;
            while at < end {
                let (slot, opposite) = self.path(
                    io,
                    at,
                    original,
                    leaves_original,
                    &mut branch,
                    &mut edits,
                    size,
                    create,
                )?;
                let limit = if size == Huge2M {
                    end.min(((at >> 29) + 1) << 29)
                } else {
                    end.min(((at >> 21) + 1) << 21)
                };
                if let Some(other) = opposite {
                    // Ignore unrelated entries in the other half. Check all
                    // sixteen small PTEs covered by each new BIG mapping.
                    let step = if size == Big64K { PAGE } else { BLOCK };
                    let first = (at & 0x1f_ffff) / step;
                    let last = ((limit - 1) & 0x1f_ffff) / step;
                    for idx in first..=last {
                        if self.leaf_word(other, idx as u32 * 8) != 0 {
                            return Err(Error::Overlap);
                        }
                    }
                }
                while at < limit {
                    let (offset, leaf_index, clear_small) = if size == Huge2M {
                        let prefix = (at >> 21) as u32;
                        let pd0_idx = prefix & 255;
                        let small_key = (prefix << 2) | 3;
                        let big_key = small_key | BIG_KEY;
                        let off = pd0_idx * 16;
                        let mut has_small = false;
                        for (child_key, child_off, is_small) in
                            [(big_key, off, false), (small_key, off + 8, true)]
                        {
                            if let Ok(idx) =
                                self.nodes[..original].binary_search_by_key(&child_key, |n| n.key)
                            {
                                let child = self.nodes[idx];
                                // Only retire an empty leaf table on Huge2M install.
                                // A non-empty table or an unmap request is an Overlap.
                                if !create
                                    || self.leaves[child.slot as usize - 1]
                                        .iter()
                                        .any(|&w| w != 0)
                                {
                                    return Err(Error::Overlap);
                                }
                                let expected_dir = self.directory(child)?;
                                if self.directory_word(io, leaves_original, slot, child_off)?
                                    != expected_dir
                                {
                                    return Err(Error::Poisoned);
                                }
                                append(&mut retired, child_key)?;
                                if is_small {
                                    has_small = true;
                                }
                            } else if is_small
                                && self.directory_word(io, leaves_original, slot, child_off)? != 0
                            {
                                return Err(Error::Poisoned);
                            }
                        }
                        (off, pd0_idx, has_small)
                    } else {
                        let idx = ((at & 0x1f_ffff) / size.bytes()) as u32;
                        (idx * 8, idx, false)
                    };
                    let value = entry(at - va)?;
                    let (check_expected, expected, value) = match op {
                        Change::Map | Change::MapPrivate | Change::Reserve => (true, empty, value),
                        Change::Unmap | Change::UnmapPrivate => (true, value, empty),
                        Change::Replace => (false, 0, value),
                        Change::Clear => (false, 0, empty),
                        Change::Release => (true, value, 0),
                        Change::Verify => (true, value, value),
                    };
                    if check_expected
                        && self.leaves[slot as usize - 1][leaf_index as usize] != expected
                    {
                        return Err(Error::Overlap);
                    }
                    if op != Change::Verify {
                        // Edits are written in reverse order; push the Huge2M low
                        // word first and the Small4K upper-word clear second so
                        // hardware clears the upper PDE half before setting IS_PTE.
                        append(
                            &mut edits,
                            Edit {
                                slot,
                                offset,
                                value,
                                leaf_index: Some(leaf_index),
                            },
                        )?;
                        if clear_small {
                            append(
                                &mut edits,
                                Edit {
                                    slot,
                                    offset: offset + 8,
                                    value: 0,
                                    leaf_index: None,
                                },
                            )?;
                        }
                    }
                    at += size.bytes();
                }
            }
            // Check even the blocks allocated after an earlier leaf was
            // prepared. No client mapping may expose any part of the tree.
            if matches!(op, Change::Map | Change::MapPrivate | Change::Replace) {
                let mut last = None;
                for edit in &edits[..] {
                    if edit.value & 7 != 1 {
                        continue; // Directory or SYS_COH leaf.
                    }
                    let base = ((edit.value << 4) & ((1 << 37) - 1)) & !(BLOCK - 1);
                    if Some(base) != last && self.owns(base) {
                        return Err(Error::Invalid);
                    }
                    last = Some(base);
                }
            }
            if op == Change::Reserve {
                append(&mut self.sparse, va..end)?;
            }
            Ok(())
        })();
        if let Err(err) = prepare {
            self.nodes.truncate(original);
            self.leaves.truncate(leaves_original);
            self.extra.truncate(blocks);
            self.poisoned = err == Error::Poisoned;
            return Err(err);
        }
        if op == Change::Verify {
            return Ok(());
        }
        if self.nodes.len() != original {
            self.nodes.sort_unstable_by_key(|n| n.key);
        }
        // No allocations or callbacks into the mapping owner after the
        // first store. Install children before publishing parent pointers.
        self.poisoned = true;
        // Each PRAMIN read drains posted writes across the link. Retain
        // the ordering point between tables, not between adjacent PTEs.
        let mut words = [0u64; 32];
        let mut end = edits.len();
        while end != 0 {
            let mut first = end - 1;
            let slot = edits[first].slot;
            while first > 0 && end - first < words.len()
                && edits[first - 1].slot == slot
                && edits[first - 1].offset + 8 == edits[first].offset
            {
                first -= 1;
            }
            let run = &mut words[..end - first];
            for (dst, edit) in run.iter_mut().zip(&edits[first..end]) {
                *dst = edit.value;
            }
            let (block, offset) = self.location(slot, edits[first].offset);
            io.write_run(block, offset, run).map_err(|_| Error::Poisoned)?;
            end = first;
        }
        io.flush(self.flush).map_err(|_| Error::Poisoned)?;
        // No change to the committed leaf image before all stores and
        // the invalidate are acknowledged. On uncertainty the PDB and
        // every table stay pinned and poisoned, never used for a retry.
        for edit in &edits[..] {
            if let Some(idx) = edit.leaf_index {
                self.leaves[edit.slot as usize - 1][idx as usize] = edit.value;
            }
        }
        // Retired empty leaf directories keep their VRAM blocks in `extra`
        // until Space drop; detach only their lookup entries so Huge2M owns
        // the PD0 slot cleanly and future Small4K/Big64K maps allocate fresh.
        if !retired.is_empty() {
            let mut dst = 0usize;
            for src in 0..self.nodes.len() {
                let node = self.nodes[src];
                if !retired.iter().any(|&k| k == node.key) {
                    self.nodes[dst] = node;
                    dst += 1;
                }
            }
            self.nodes.truncate(dst);
        }
        if let (Change::Release, Some(index)) = (op, sparse) {
            let last = self.sparse.len() - 1;
            self.sparse.swap(index, last);
            self.sparse.truncate(last);
        }
        self.poisoned = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    const ROOT: u64 = 0x1_0001_0000;
    const LOCAL: u64 = 0x1000_0000;
    const HOST: u64 = 0x80_0000_0000;

    struct Lease {
        base: u64,
        words: RefCell<Vec<u64>>,
        live: Rc<Cell<usize>>,
    }

    impl Block for Lease {
        fn private_base(&self) -> Option<u64> {
            Some(self.base)
        }
    }

    impl Drop for Lease {
        fn drop(&mut self) {
            self.live.set(self.live.get() - 1);
        }
    }

    #[derive(Default)]
    struct Io {
        live: Rc<Cell<usize>>,
        next: u64,
        reads: usize,
        writes: Vec<u64>,
        runs: Vec<usize>,
        flushes: Vec<[u32; 3]>,
        fail_alloc: bool,
        fail_read: bool,
        fail_write: Option<usize>,
        fail_flush: bool,
    }

    impl Io {
        fn lease(&self, base: u64) -> Lease {
            self.live.set(self.live.get() + 1);
            Lease {
                base,
                words: RefCell::new(vec![0; BLOCK as usize / 8]),
                live: Rc::clone(&self.live),
            }
        }
    }

    impl Storage<Lease> for Io {
        fn allocate(&mut self) -> Result<Lease, Error> {
            if self.fail_alloc {
                return Err(Error::NoMemory);
            }
            let base = self.next;
            self.next += BLOCK * 3;
            Ok(self.lease(base))
        }

        fn read(&mut self, block: &Lease, offset: u64) -> Result<u64, Error> {
            assert!(offset < BLOCK && offset & 7 == 0);
            self.reads += 1;
            if self.fail_read {
                return Err(Error::Io);
            }
            Ok(block.words.borrow()[offset as usize / 8])
        }

        fn write(&mut self, block: &Lease, offset: u64, value: u64) -> Result<(), Error> {
            assert!(offset < BLOCK && offset & 7 == 0);
            self.writes.push(block.base + offset);
            block.words.borrow_mut()[offset as usize / 8] = value;
            if self.fail_write == Some(self.writes.len()) {
                return Err(Error::Io);
            }
            Ok(())
        }

        fn write_run(&mut self, block: &Lease, offset: u64, values: &[u64]) -> Result<(), Error> {
            assert_eq!(offset / PAGE, (offset + values.len() as u64 * 8 - 1) / PAGE);
            self.runs.push(values.len());
            for (i, &value) in values.iter().enumerate().rev() {
                self.write(block, offset + i as u64 * 8, value)?;
            }
            Ok(())
        }

        fn flush(&mut self, words: [u32; 3]) -> Result<(), Error> {
            self.flushes.push(words);
            if self.fail_flush {
                Err(Error::Io)
            } else {
                Ok(())
            }
        }
    }

    fn setup() -> (Space<Lease>, Io) {
        let io = Io {
            next: ROOT + 7 * BLOCK,
            ..Io::default()
        };
        (Space::new(io.lease(ROOT), 0, vm::VA_LIMIT).unwrap(), io)
    }

    // Decode the written wire image independently of the private slot index.
    fn word(s: &Space<Lease>, address: u64) -> u64 {
        let b = core::iter::once(&s.root)
            .chain(s.extra.iter())
            .find(|b| address.wrapping_sub(b.base) < BLOCK)
            .unwrap();
        b.words.borrow()[((address - b.base) / 8) as usize]
    }

    fn leaf(s: &Space<Lease>, va: u64) -> u64 {
        decode(s, va, false)
    }

    fn big(s: &Space<Lease>, va: u64) -> u64 {
        decode(s, va, true)
    }

    fn decode(s: &Space<Lease>, va: u64, big: bool) -> u64 {
        let mut table = s.root().base;
        for (shift, mask) in [(47, 3), (38, 511), (29, 511), (21, 255)] {
            let index = (va >> shift) & mask;
            let at = if shift == 21 {
                table + index * 16 + if big { 0 } else { 8 }
            } else {
                table + index * 8
            };
            let pde = word(s, at);
            if pde == 0 {
                return 0;
            }
            assert_eq!(pde & 255, 2);
            table = (pde & !255) << 4;
        }
        let index = if big { va >> 16 & 31 } else { va >> 12 & 511 };
        word(s, table + index * 8)
    }

    fn local(offset: u64) -> Result<Backing, Error> {
        Ok(Backing::Vram(LOCAL + offset))
    }

    #[test]
    fn rm_cache_policy_only_changes_gmmu_v2_volatile_bit() {
        for size in [Small4K, Big64K] {
            for kind in [0,6] {
                let cached = Backing::CachedSystem(0x200000).entry(kind, size).unwrap();
                let streaming = Backing::System(0x200000).entry(kind, size).unwrap();
                assert_eq!(cached & 0xf, 5);
                assert_eq!(streaming ^ cached, 8);
                assert!(Backing::CachedSystem(0x200001).entry(kind, size).is_err());
            }
        }
        let mixed = big_entry(&mut |off| Ok(if off == 4096 {
            Backing::System(0x200000 + off)
        } else {
            Backing::CachedSystem(0x200000 + off)
        }), 0, 0);
        assert!(mixed.is_err());
    }

    #[test]
    fn gr_window_is_exclusive_and_protected_even_in_a_short_space() {
        let (mut s, mut io) = setup();
        let va = RM_GR_WINDOW.start;
        let end = RM_GR_WINDOW.end;
        for at in [va - BLOCK, va, end - BLOCK] {
            assert_eq!(s.map(&mut io, at, BLOCK * 2, 0, local), Err(Error::Invalid));
            assert_eq!(
                s.unmap(&mut io, at, BLOCK * 2, 0, local),
                Err(Error::Invalid)
            );
            assert_eq!(
                s.map_big(&mut io, at, BLOCK * 2, 0, local),
                Err(Error::Invalid)
            );
            assert_eq!(
                s.unmap_big(&mut io, at, BLOCK * 2, 0, local),
                Err(Error::Invalid)
            );
            assert_eq!(
                s.reserve_sparse(&mut io, at, BLOCK * 2),
                Err(Error::Invalid)
            );
        }
        assert!(io.writes.is_empty());
        s.map(&mut io, va - PAGE, PAGE, 0, local).unwrap();
        s.map(&mut io, end, PAGE, 0, local).unwrap();
        s.map(&mut io, 0xffffff0000, BLOCK, 0, local).unwrap();
        assert_eq!(leaf(&s, 0xffffff0000), LOCAL >> 4 | 1);
        drop(s);

        let mut s = Space::new(io.lease(ROOT), 1 << 20, PAGE).unwrap();
        assert_eq!(s.identity(), Ok(ROOT));
        let vram = Backing::Vram(LOCAL);
        let sys = Backing::System(LOCAL);
        assert_eq!(
            s.private(&mut io, va - PAGE, 2 * PAGE, vram, true),
            Err(Error::Invalid)
        );
        assert_eq!(
            s.private(&mut io, end, PAGE, sys, true),
            Err(Error::Invalid)
        );
        assert_eq!(
            s.private(&mut io, va, PAGE, Backing::Vram(ROOT), true),
            Err(Error::Invalid)
        );
        s.private(&mut io, va, PAGE, vram, true).unwrap();
        s.private(&mut io, va + PAGE, PAGE, sys, true).unwrap();
        assert_eq!(leaf(&s, va), LOCAL >> 4 | 0x21);
        assert_eq!(leaf(&s, va + PAGE), LOCAL >> 4 | 0x2d);
        assert_eq!(
            s.private(&mut io, va, PAGE, sys, false),
            Err(Error::Overlap)
        );
        s.private(&mut io, va, PAGE, vram, false).unwrap();
        s.private(&mut io, va + PAGE, PAGE, sys, false).unwrap();
        assert_eq!(leaf(&s, va), 0);
        assert_eq!(leaf(&s, va + PAGE), 0);
    }

    #[test]
    fn smsked_belongs_to_one_compute_channel_and_never_uses_user_kinds() {
        let (mut s, mut io) = setup();
        for ch in [0, 63, 4096, u32::MAX] {
            assert_eq!(s.smsked(&mut io, PAGE, ch, true), Err(Error::Invalid));
        }
        assert_eq!(
            s.map(&mut io, PAGE, PAGE, 15, |_| Ok(Backing::Vram(LOCAL))),
            Err(Error::Invalid)
        );
        s.smsked(&mut io, PAGE, 104, true).unwrap();
        assert_eq!(leaf(&s, PAGE), 0x0f00_0000_0000_6801);
        assert_eq!(s.smsked(&mut io, PAGE, 105, false), Err(Error::Overlap));
        assert_eq!(s.smsked(&mut io, PAGE, 104, true), Err(Error::Overlap));
        s.smsked(&mut io, PAGE, 104, false).unwrap();
        assert_eq!(leaf(&s, PAGE), 0);
    }

    #[test]
    fn reflected_scheduler_has_no_chid_or_address_and_requires_one_leaf() {
        let (mut s, mut io) = setup();
        let va = 4 * BLOCK;
        for (addr, size) in [(va, 0), (va, 2 * PAGE), (va + PAGE, BLOCK),
            (va, 2 << 20), (RM_GR_WINDOW.start, PAGE)] {
            assert_eq!(s.sked_reflected(&mut io, addr, size, true), Err(Error::Invalid));
        }
        assert!(io.writes.is_empty());
        s.sked_reflected(&mut io, va, PAGE, true).unwrap();
        assert_eq!(leaf(&s, va), 0x0f00_0000_0000_0001);
        assert_eq!(s.smsked(&mut io, va, 64, false), Err(Error::Overlap));
        assert_eq!(s.sked_reflected(&mut io, va, BLOCK, true), Err(Error::Overlap));
        assert_eq!(s.sked_reflected(&mut io, va, PAGE, true), Err(Error::Overlap));
        assert_eq!(s.map(&mut io, va, PAGE, 0, |_| Ok(Backing::System(HOST))), Err(Error::Overlap));
        s.sked_reflected(&mut io, va, PAGE, false).unwrap();
        assert_eq!(leaf(&s, va), 0);
        s.sked_reflected(&mut io, va, BLOCK, true).unwrap();
        assert_eq!(big(&s, va), 0x0f00_0000_0000_0001);
        assert_eq!(s.sked_reflected(&mut io, va + PAGE, PAGE, true), Err(Error::Overlap));
        s.sked_reflected(&mut io, va, BLOCK, false).unwrap();
        assert_eq!(big(&s, va), 0);
        assert_eq!(io.flushes, vec![s.flush; 4]);
        s.reserve_sparse(&mut io, va, BLOCK).unwrap();
        assert_eq!(s.sked_reflected(&mut io, va, BLOCK, true), Err(Error::Overlap));
        s.release_sparse(&mut io, va, BLOCK).unwrap();
        s.smsked(&mut io, va, 104, true).unwrap();
        assert_eq!(s.sked_reflected(&mut io, va, PAGE, false), Err(Error::Overlap));
    }

    #[test]
    fn reflected_scheduler_unmap_needs_a_tlb_acknowledgement() {
        let (mut s, mut io) = setup();
        s.sked_reflected(&mut io, PAGE, PAGE, true).unwrap();
        io.fail_flush = true;
        assert_eq!(s.sked_reflected(&mut io, PAGE, PAGE, false), Err(Error::Poisoned));
        assert!(s.poisoned());
        io.fail_flush = false;
        assert_eq!(s.sked_reflected(&mut io, PAGE, PAGE, true), Err(Error::Poisoned));
    }

    #[test]
    fn wire_image_mixed_sg_and_fixed_pdb() {
        let (mut s, mut io) = setup();
        let mut offsets = vec![];
        s.map(&mut io, 0, 3 * PAGE, 3, |off| {
            offsets.push(off);
            Ok(match off {
                0 => Backing::System(HOST),
                PAGE => Backing::Vram(LOCAL),
                _ => Backing::System(HOST - PAGE * 17),
            })
        })
        .unwrap();
        assert_eq!(offsets, [0, PAGE, 2 * PAGE]);
        assert_eq!(s.nodes.len(), 4);
        assert!(s.extra.is_empty());
        assert_eq!(io.writes.last(), Some(&ROOT));
        assert_eq!(word(&s, ROOT), ((ROOT + PAGE) >> 4) | 2);
        assert_eq!(leaf(&s, 0), (3 << 56) | (HOST >> 4) | 13);
        assert_eq!(leaf(&s, PAGE), (3 << 56) | (LOCAL >> 4) | 1);
        assert_eq!(
            leaf(&s, 2 * PAGE),
            (3 << 56) | ((HOST - PAGE * 17) >> 4) | 13
        );
        assert_eq!(leaf(&s, 3 * PAGE), 0);
        assert_eq!(io.flushes, [[(ROOT >> 8) as u32, 0, 0x800000c1]]);
    }

    #[test]
    fn sparse_crossings_at_all_levels_and_last_va() {
        let (mut s, mut io) = setup();
        for boundary in [1 << 47, 1 << 21, 1 << 38, 1 << 29, 3 << 47] {
            s.map(&mut io, boundary - PAGE, PAGE * 2, 0, local).unwrap();
            assert_eq!(leaf(&s, boundary - PAGE), LOCAL >> 4 | 1);
            assert_eq!(leaf(&s, boundary), (LOCAL + PAGE) >> 4 | 1);
            assert_eq!(leaf(&s, boundary + PAGE), 0);
        }
        s.map(&mut io, vm::VA_LIMIT - PAGE, PAGE, 0, local).unwrap();
        assert_eq!(leaf(&s, vm::VA_LIMIT - PAGE), LOCAL >> 4 | 1);
        assert_eq!(s.extra.len(), 1);
        assert_eq!(io.live.get(), 2);
        drop(s);
        assert_eq!(io.live.get(), 0);
    }

    #[test]
    fn reservations_alignment_bounds_and_unsupported_kinds() {
        let (_, mut io) = setup();
        for root in [0, ROOT + PAGE, 1 << 37] {
            assert!(matches!(
                Space::new(io.lease(root), 0, PAGE),
                Err(Error::Invalid)
            ));
        }
        for (base, size) in [
            (1, PAGE),
            (0, 0),
            (0, 1),
            (vm::VA_LIMIT, PAGE),
            (PAGE, u64::MAX),
        ] {
            assert!(matches!(
                Space::new(io.lease(ROOT), base, size),
                Err(Error::Invalid)
            ));
        }
        let base = 1 << 20;
        let mut s = Space::new(io.lease(ROOT), base, 2 * PAGE).unwrap();
        for (va, bytes) in [
            (0, PAGE),
            (base, 0),
            (base, 1),
            (base + 1, PAGE),
            (base + PAGE, 2 * PAGE),
            (u64::MAX - PAGE + 1, PAGE),
        ] {
            assert_eq!(s.map(&mut io, va, bytes, 0, local), Err(Error::Invalid));
        }
        for p in [
            Backing::System(0),
            Backing::System(1 << 40),
            Backing::System(HOST + 1),
            Backing::Vram(0),
            Backing::Vram(1 << 37),
            Backing::Vram(ROOT + 15 * PAGE),
        ] {
            assert_eq!(
                s.map(&mut io, base, PAGE, 0, |_| Ok(p)),
                Err(Error::Invalid)
            );
        }
        assert_eq!(s.map(&mut io, base, PAGE, 8, local), Err(Error::Invalid));
        assert!(s.nodes.is_empty() && io.writes.is_empty() && io.flushes.is_empty());
        s.map(&mut io, base, 2 * PAGE, 0, local).unwrap();
        assert_eq!(leaf(&s, base), (LOCAL >> 4) | 1);
    }

    #[test]
    fn exact_unmap_partial_unmap_alias_and_reuse() {
        let (mut s, mut io) = setup();
        s.map(&mut io, 0, PAGE * 3, 5, local).unwrap();
        s.map(&mut io, 1 << 38, PAGE, 5, local).unwrap();
        let count = s.nodes.len();
        let writes = io.writes.len();
        for (p, kind) in [
            (Backing::System(LOCAL), 5),
            (Backing::Vram(LOCAL), 4),
            (Backing::Vram(LOCAL + PAGE), 5),
        ] {
            assert_eq!(
                s.unmap(&mut io, 0, PAGE, kind, |_| Ok(p)),
                Err(Error::Overlap)
            );
        }
        assert_eq!(s.map(&mut io, 0, PAGE, 5, local), Err(Error::Overlap));
        assert_eq!(s.unmap(&mut io, 0, 4 * PAGE, 5, local), Err(Error::Overlap));
        assert_eq!(
            s.unmap(&mut io, 1 << 47, PAGE, 5, local),
            Err(Error::Overlap)
        );
        assert_eq!(io.writes.len(), writes);
        assert_eq!(io.flushes.len(), 2);
        s.unmap(&mut io, PAGE, PAGE, 5, |off| local(off + PAGE))
            .unwrap();
        assert_eq!(leaf(&s, PAGE), 0);
        assert_ne!(leaf(&s, 0), 0);
        assert_ne!(leaf(&s, PAGE * 2), 0);
        s.map(&mut io, PAGE, PAGE, 0, |_| Ok(Backing::System(HOST)))
            .unwrap();
        assert_eq!(s.nodes.len(), count);
        assert_eq!(leaf(&s, PAGE), HOST >> 4 | 13);
        s.unmap(&mut io, 0, PAGE, 5, local).unwrap();
        assert_eq!(leaf(&s, 0), 0);
        assert_ne!(leaf(&s, 1 << 38), 0);
        assert_eq!(io.flushes.len(), 5);
    }

    #[test]
    fn reusing_a_leaf_table_reads_only_the_five_directory_entries() {
        let (mut s, mut io) = setup();
        let bytes = 1 << 21;
        s.map(&mut io, 0, bytes, 0, local).unwrap();
        io.reads = 0;
        s.unmap(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(io.reads, 5);
        assert_eq!(leaf(&s, bytes - PAGE), 0);
        io.reads = 0;
        s.map_big(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(io.reads, 5);
        assert_eq!(big(&s, bytes - BLOCK), (LOCAL + bytes - BLOCK) >> 4 | 1);
        io.reads = 0;
        s.unmap_big(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(io.reads, 5);
        io.reads = 0;
        s.map(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(io.reads, 5);
        assert_eq!(leaf(&s, bytes - PAGE), (LOCAL + bytes - PAGE) >> 4 | 1);
        assert_eq!(big(&s, bytes - BLOCK), 0);
        assert_eq!(io.flushes.len(), 5);
    }

    #[test]
    fn leaf_images_follow_slots_across_directory_sort_and_preflight_rollback() {
        let (mut s, mut io) = setup();
        let high = 1 << 47;
        s.map(&mut io, high, PAGE, 3, local).unwrap();
        s.reserve_sparse(&mut io, 0, BLOCK).unwrap();
        // Adding a lower prefix and a BIG table reordered the nodes.
        // Check both through the public path and the actual wire image.
        s.verify_sparse(&mut io, 0, BLOCK).unwrap();
        assert_eq!(s.unmap(&mut io, high, PAGE, 0, local), Err(Error::Overlap));
        s.unmap(&mut io, high, PAGE, 3, local).unwrap();
        let slots = s.nodes.len();
        let writes = io.writes.len();
        // Stage a change in an existing leaf and allocate another table.
        // Losing the backing on the final page must roll both back.
        let start = high + (1 << 21) - PAGE;
        assert_eq!(
            s.map(&mut io, start, 2 * PAGE, 1, |off| {
                if off == 0 {
                    local(off)
                } else {
                    Err(Error::Io)
                }
            }),
            Err(Error::Io)
        );
        assert_eq!((s.nodes.len(), s.leaves.len()), (slots, slots));
        assert_eq!(io.writes.len(), writes);
        assert_eq!(leaf(&s, start), 0);
        s.map(&mut io, start, 2 * PAGE, 1, local).unwrap();
        assert_eq!(leaf(&s, start), (1 << 56) | LOCAL >> 4 | 1);
        assert_eq!(big(&s, 0), SPARSE);
        s.unmap(&mut io, start, 2 * PAGE, 1, local).unwrap();
        s.release_sparse(&mut io, 0, BLOCK).unwrap();
    }

    #[test]
    fn failed_publication_keeps_last_acknowledged_values_and_quarantines_the_tree() {
        for fail_store in [false, true] {
            let (mut s, mut io) = setup();
            s.map(&mut io, 0, 2 * PAGE, 0, local).unwrap();
            let slot = s.nodes.iter().find(|n| n.key == 3).unwrap().slot;
            let initial = [leaf(&s, 0), leaf(&s, PAGE)];
            if fail_store {
                io.fail_write = Some(io.writes.len() + 1);
            } else {
                io.fail_flush = true;
            }
            assert_eq!(
                s.unmap(&mut io, 0, 2 * PAGE, 0, local),
                Err(Error::Poisoned)
            );
            // The mock has already committed at least the last PTE.
            assert_eq!(leaf(&s, PAGE), 0);
            assert_eq!([s.leaf_word(slot, 0), s.leaf_word(slot, 8)], initial);
            let reads = io.reads;
            assert_eq!(s.map(&mut io, PAGE, PAGE, 0, local), Err(Error::Poisoned));
            assert_eq!(io.reads, reads);
            assert_eq!(io.live.get(), 1);
        }
    }

    #[test]
    fn late_overlap_and_callback_error_do_not_publish_a_prefix() {
        let (mut s, mut io) = setup();
        let boundary = 1 << 47;
        s.map(&mut io, boundary, PAGE, 0, local).unwrap();
        let writes = io.writes.len();
        assert_eq!(
            s.map(&mut io, boundary - PAGE, 2 * PAGE, 0, local),
            Err(Error::Overlap)
        );
        assert_eq!(
            s.map(&mut io, 0, 2 * PAGE, 0, |off| {
                if off == 0 {
                    local(off)
                } else {
                    Err(Error::Io)
                }
            }),
            Err(Error::Io)
        );
        io.fail_read = true;
        assert_eq!(s.map(&mut io, 0, PAGE, 0, local), Err(Error::Io));
        assert_eq!(s.nodes.len(), 4);
        assert_eq!(io.writes.len(), writes);
        assert_eq!(io.flushes.len(), 1);
        assert_eq!(leaf(&s, boundary - PAGE), 0);
        assert_eq!(leaf(&s, boundary), LOCAL >> 4 | 1);
        assert!(!s.poisoned());
    }

    #[test]
    fn table_allocation_failures_and_data_alias_roll_back_before_publication() {
        let (mut s, mut io) = setup();
        // One PD0 plus its parents and 13 distinct small leaf tables.
        let bytes = (12 << 21) + PAGE;
        io.fail_alloc = true;
        assert_eq!(s.map(&mut io, 0, bytes, 0, local), Err(Error::NoMemory));
        io.fail_alloc = false;
        io.next = ROOT;
        assert_eq!(s.map(&mut io, 0, bytes, 0, local), Err(Error::Invalid));
        io.next = LOCAL;
        assert_eq!(s.map(&mut io, 0, bytes, 0, local), Err(Error::Invalid));
        assert!(
            s.nodes.is_empty() && s.leaves.is_empty() && s.extra.is_empty() && io.writes.is_empty()
        );
        assert_eq!(io.live.get(), 1);
        io.next = ROOT + BLOCK;
        io.reads = 0;
        s.map(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(io.reads, 1); // Only the already published PDB.
        assert_eq!(io.live.get(), 2);
        assert_eq!(leaf(&s, bytes - PAGE), (LOCAL + bytes - PAGE) >> 4 | 1);
        s.unmap(&mut io, 0, bytes, 0, local).unwrap();
        assert_eq!(leaf(&s, bytes - PAGE), 0);
        assert_eq!(io.live.get(), 2);
        drop(s);
        assert_eq!(io.live.get(), 0);
    }

    #[test]
    fn forged_directories_and_dual_page_conflicts_are_never_followed() {
        for (off, value) in [
            (0, ((ROOT + 2 * PAGE) >> 4) | 2),
            (0, (HOST >> 4) | 12),
            (3 * PAGE, (ROOT >> 4) | 2),
        ] {
            let (mut s, mut io) = setup();
            s.map(&mut io, 0, PAGE, 0, local).unwrap();
            s.root.words.borrow_mut()[(off / 8) as usize] = value;
            let writes = io.writes.len();
            assert_eq!(s.map(&mut io, PAGE, PAGE, 0, local), Err(Error::Poisoned));
            assert!(s.poisoned());
            assert_eq!(io.writes.len(), writes);
        }
    }

    #[test]
    fn uncertain_write_or_flush_blocks_reuse_and_keeps_table_pins() {
        for fail_write in [Some(3), None] {
            let (mut s, mut io) = setup();
            io.fail_write = fail_write;
            io.fail_flush = true;
            assert_eq!(
                s.map(&mut io, 0, (12 << 21) + PAGE, 0, local),
                Err(Error::Poisoned)
            );
            assert_eq!(io.live.get(), 2);
            assert!(s.poisoned());
            let writes = io.writes.len();
            io.fail_write = None;
            io.fail_flush = false;
            assert_eq!(
                s.map(&mut io, 1 << 47, PAGE, 0, local),
                Err(Error::Poisoned)
            );
            assert_eq!(s.unmap(&mut io, 0, PAGE, 0, local), Err(Error::Poisoned));
            assert_eq!(io.writes.len(), writes);
        }
        let (mut s, mut io) = setup();
        s.map(&mut io, 0, PAGE, 0, local).unwrap();
        io.fail_flush = true;
        assert_eq!(s.unmap(&mut io, 0, PAGE, 0, local), Err(Error::Poisoned));
        assert!(s.poisoned());
    }

    #[test]
    fn icd_big_and_small_share_pd0_without_covering_the_same_bytes() {
        let (mut s, mut io) = setup();
        // KvbEt781 NVOS46 calls for caf00055, caf00056, caf00057.
        let small = 0x51c0000;
        let va = 0x51d0000;
        s.map(&mut io, small, PAGE, 0, local).unwrap();
        s.map_big(&mut io, va, BLOCK, 0, local).unwrap();
        s.map_big(&mut io, va + BLOCK, BLOCK, 0, |off| local(off + BLOCK))
            .unwrap();
        assert_eq!(s.nodes.len(), 5);
        assert_eq!(leaf(&s, small), LOCAL >> 4 | 1);
        assert_eq!(big(&s, small), 0);
        assert_eq!(big(&s, va), LOCAL >> 4 | 1);
        assert_eq!(big(&s, va + BLOCK), (LOCAL + BLOCK) >> 4 | 1);
        for i in 0..16 {
            assert_eq!(leaf(&s, va + i * PAGE), 0);
        }
        let writes = io.writes.len();
        assert_eq!(
            s.map(&mut io, va + 15 * PAGE, PAGE, 0, local),
            Err(Error::Overlap)
        );
        assert_eq!(
            s.map_big(&mut io, small, BLOCK, 0, local),
            Err(Error::Overlap)
        );
        assert_eq!(s.unmap(&mut io, va, PAGE, 0, local), Err(Error::Overlap));
        assert_eq!(
            s.unmap_big(&mut io, va, PAGE, 0, local),
            Err(Error::Invalid)
        );
        assert_eq!(io.writes.len(), writes);
        s.unmap_big(&mut io, va, BLOCK, 0, local).unwrap();
        assert_eq!(big(&s, va), 0);
        s.map(&mut io, va + 15 * PAGE, PAGE, 0, local).unwrap();
        assert_eq!(s.map_big(&mut io, va, BLOCK, 0, local), Err(Error::Overlap));
        s.unmap(&mut io, va + 15 * PAGE, PAGE, 0, local).unwrap();
        s.map_big(&mut io, va, BLOCK, 0, local).unwrap();
        assert_eq!(s.nodes.len(), 5);
        assert_eq!(leaf(&s, small), LOCAL >> 4 | 1);
        assert!(!s.poisoned());
    }

    #[test]
    fn posted_writes_stop_at_leaf_boundaries_and_partial_failure_quarantines() {
        let (mut s, mut io) = setup();
        let va = (1 << 21) - 6 * PAGE;
        s.map(&mut io, va, 40 * PAGE, 0, local).unwrap();
        assert_eq!(&io.runs[..3], &[32, 2, 1]);
        assert!(io.runs.contains(&6));
        io.runs.clear();
        io.fail_write = Some(io.writes.len() + 16);
        assert_eq!(s.unmap(&mut io, va, 40 * PAGE, 0, local), Err(Error::Poisoned));
        assert!(s.poisoned());
        assert_eq!(io.runs, [32]);
        assert_eq!(io.flushes.len(), 1);
    }

    #[test]
    fn raw_color_requires_matching_big_pinned_storage() {
        let (mut s, mut io) = setup();
        let raw = |off| Ok(Backing::RawColor(LOCAL + off));
        let va = 1 << 21;
        assert_eq!(s.map(&mut io, va, BLOCK, 8, raw), Err(Error::Invalid));
        assert_eq!(s.map_big(&mut io, va, BLOCK, 6, raw), Err(Error::Invalid));
        assert_eq!(s.map_big(&mut io, va, BLOCK, 8, local), Err(Error::Invalid));
        s.map_big(&mut io, va, BLOCK, 8, raw).unwrap();
        assert_eq!(big(&s, va), (8 << 56) | (1 << 36) | (LOCAL >> 4) | 1);
        assert_eq!(s.unmap_big(&mut io, va, BLOCK, 6, local), Err(Error::Overlap));
        s.unmap_big(&mut io, va, BLOCK, 8, raw).unwrap();
    }

    #[test]
    fn big_requires_sixteen_aligned_contiguous_pages_in_one_aperture() {
        let (mut s, mut io) = setup();
        let va = (1 << 29) - BLOCK;
        for (addr, bytes) in [(va + PAGE, BLOCK), (va, BLOCK + PAGE), (va, 0)] {
            assert_eq!(
                s.map_big(&mut io, addr, bytes, 0, local),
                Err(Error::Invalid)
            );
        }
        assert_eq!(
            s.map_big(&mut io, va, BLOCK, 0, |o| local(o + PAGE)),
            Err(Error::Invalid)
        );
        for wrong in [
            Backing::System(LOCAL + 31 * PAGE),
            Backing::Vram(LOCAL + 32 * PAGE),
        ] {
            assert_eq!(
                s.map_big(&mut io, va, 2 * BLOCK, 0, |o| {
                    if o == 31 * PAGE {
                        Ok(wrong)
                    } else {
                        local(o)
                    }
                }),
                Err(Error::Invalid)
            );
        }
        assert_eq!(s.map_big(&mut io, va, BLOCK, 8, local), Err(Error::Invalid));
        assert_eq!(
            s.map_big(&mut io, va, BLOCK, 0, |o| Ok(Backing::Vram(ROOT + o))),
            Err(Error::Invalid)
        );
        assert!(s.nodes.is_empty() && io.writes.is_empty() && io.flushes.is_empty());
        let mut cursor = 0;
        s.map_big(&mut io, va, 2 * BLOCK, 3, |o| {
            assert_eq!(o, cursor);
            cursor += PAGE;
            if o < BLOCK {
                local(o)
            } else {
                Ok(Backing::System(HOST + o - BLOCK))
            }
        })
        .unwrap();
        assert_eq!(cursor, 2 * BLOCK);
        assert_eq!(big(&s, va), (3 << 56) | LOCAL >> 4 | 1);
        assert_eq!(big(&s, va + BLOCK), (3 << 56) | HOST >> 4 | 13);
        assert_eq!(
            s.unmap_big(&mut io, va, 2 * BLOCK, 3, local),
            Err(Error::Overlap)
        );
        assert_ne!(big(&s, va), 0);
        s.unmap_big(&mut io, va + BLOCK, BLOCK, 3, |o| {
            Ok(Backing::System(HOST + o))
        })
        .unwrap();
        assert_eq!(big(&s, va + BLOCK), 0);
    }

    #[test]
    fn icd_sparse_zero_on_reserve_and_unmap_fault_on_release() {
        let (mut s, mut io) = setup();
        // R615 NVOS32 allocation 48, initial NVOS47 with hMemory=0, then
        // physical object 49 is aliased at the first page by NVOS46 flags=8.
        let va = 0xdf_fe00_0000;
        let bytes = 0x2000000;
        assert_eq!(s.verify_sparse(&mut io, va, BLOCK), Err(Error::Overlap));
        s.reserve_sparse(&mut io, va, bytes).unwrap();
        for index in 0..bytes / BLOCK {
            assert_eq!(big(&s, va + index * BLOCK), 8);
        }
        assert_eq!(big(&s, va - BLOCK), 0);
        assert_eq!(big(&s, va + bytes), 0);
        assert_eq!(leaf(&s, va), 0);
        let writes = io.writes.len();
        s.verify_sparse(&mut io, va, BLOCK).unwrap();
        assert_eq!(io.writes.len(), writes);
        assert_eq!(io.flushes.len(), 1);
        s.map_big(&mut io, va, BLOCK, 0, local).unwrap();
        assert_eq!(big(&s, va), LOCAL >> 4 | 1);
        assert_eq!(s.verify_sparse(&mut io, va, BLOCK), Err(Error::Overlap));
        assert_eq!(s.release_sparse(&mut io, va, bytes), Err(Error::Overlap));
        assert_eq!(big(&s, va + BLOCK), 8);
        s.unmap_big(&mut io, va, BLOCK, 0, local).unwrap();
        assert_eq!(big(&s, va), 8);
        s.release_sparse(&mut io, va, bytes).unwrap();
        assert_eq!(io.flushes.len(), 4);
        for index in 0..bytes / BLOCK {
            assert_eq!(big(&s, va + index * BLOCK), 0);
        }
        s.map_big(&mut io, va, BLOCK, 0, local).unwrap();
        s.unmap_big(&mut io, va, BLOCK, 0, local).unwrap();
        assert_eq!(big(&s, va), 0);
    }

    #[test]
    fn sparse_requires_explicit_disjoint_big_reservations() {
        let (mut s, mut io) = setup();
        let va = 0xdf_fdfe_0000;
        let end = va + 2 * BLOCK;
        assert_eq!(s.reserve_sparse(&mut io, va, PAGE), Err(Error::Invalid));
        assert_eq!(
            s.reserve_sparse(&mut io, va + PAGE, BLOCK),
            Err(Error::Invalid)
        );
        s.map(&mut io, va + PAGE, PAGE, 0, local).unwrap();
        assert_eq!(
            s.reserve_sparse(&mut io, va, 2 * BLOCK),
            Err(Error::Overlap)
        );
        assert!(s.sparse.is_empty());
        s.unmap(&mut io, va + PAGE, PAGE, 0, local).unwrap();
        s.reserve_sparse(&mut io, va, 2 * BLOCK).unwrap();
        s.reserve_sparse(&mut io, end, BLOCK).unwrap();
        let writes = io.writes.len();
        assert_eq!(
            s.reserve_sparse(&mut io, va - BLOCK, 2 * BLOCK),
            Err(Error::Overlap)
        );
        assert_eq!(s.release_sparse(&mut io, va, BLOCK), Err(Error::Overlap));
        assert_eq!(s.map(&mut io, va, PAGE, 0, local), Err(Error::Overlap));
        assert_eq!(
            s.map_big(&mut io, va - BLOCK, 2 * BLOCK, 0, local),
            Err(Error::Overlap)
        );
        assert_eq!(
            s.map_big(&mut io, va, 3 * BLOCK, 0, local),
            Err(Error::Overlap)
        );
        assert_eq!(s.verify_sparse(&mut io, va, 3 * BLOCK), Err(Error::Overlap));
        assert_eq!(io.writes.len(), writes);
        s.release_sparse(&mut io, va, 2 * BLOCK).unwrap();
        s.verify_sparse(&mut io, end, BLOCK).unwrap();
        s.release_sparse(&mut io, end, BLOCK).unwrap();
        assert!(s.sparse.is_empty());
    }

    #[test]
    fn sparse_release_failure_keeps_ownership_and_stops_pdb() {
        let (mut s, mut io) = setup();
        let va = vm::VA_LIMIT - 2 * BLOCK;
        s.reserve_sparse(&mut io, va, 2 * BLOCK).unwrap();
        s.map_big(&mut io, va + BLOCK, BLOCK, 0, local).unwrap();
        let writes = io.writes.len();
        assert_eq!(
            s.release_sparse(&mut io, va, 2 * BLOCK),
            Err(Error::Overlap)
        );
        assert_eq!(io.writes.len(), writes);
        assert_eq!(big(&s, va), 8);
        s.unmap_big(&mut io, va + BLOCK, BLOCK, 0, local).unwrap();
        io.fail_flush = true;
        assert_eq!(
            s.release_sparse(&mut io, va, 2 * BLOCK),
            Err(Error::Poisoned)
        );
        assert_eq!(s.sparse.len(), 1);
        assert!(s.poisoned());
    }

    #[test]
    fn huge_2m_maps_unmaps_across_512m_boundary_and_rejects_overlap() {
        let (mut s, mut io) = setup();
        // Straddle a 512 MiB PD0 boundary (0x2000_0000).
        let va = 0x1fe0_0000u64;
        let bytes = 3 * HUGE;
        let phys = |off: u64| Ok(Backing::Vram(LOCAL + off));
        // Misaligned VA, size, or physical base must fail before any write.
        assert_eq!(s.map_huge(&mut io, va + BLOCK, HUGE, 0, phys), Err(Error::Invalid));
        assert_eq!(s.map_huge(&mut io, va, BLOCK, 0, phys), Err(Error::Invalid));
        assert_eq!(
            s.map_huge(&mut io, va, HUGE, 0, |off| Ok(Backing::Vram(LOCAL + BLOCK + off))),
            Err(Error::Invalid)
        );
        assert!(io.writes.is_empty());

        // Map 3 x 2 MiB across two PD0 tables.
        s.map_huge(&mut io, va, bytes, 0, phys).unwrap();
        assert_eq!(io.flushes.len(), 1);
        // Verify hardware PD0 words have VALID=1 (NV_MMU_VER2_DUAL_PDE_IS_PTE)
        // in low word and 0 in upper word.
        let pd0_key_0 = (((va >> 29) as u32) << 2) | 2;
        let pd0_slot_0 = s.nodes.iter().find(|n| n.key == pd0_key_0).unwrap().slot;
        let pd0_key_1 = ((((va + HUGE) >> 29) as u32) << 2) | 2;
        let pd0_slot_1 = s.nodes.iter().find(|n| n.key == pd0_key_1).unwrap().slot;
        {
            let (blk0, off0) = s.location(pd0_slot_0, 255 * 16);
            assert_eq!(io.read(blk0, off0).unwrap(), (LOCAL >> 4) | 1);
            assert_eq!(io.read(blk0, off0 + 8).unwrap(), 0);
            let (blk1, off1) = s.location(pd0_slot_1, 0);
            assert_eq!(io.read(blk1, off1).unwrap(), ((LOCAL + HUGE) >> 4) | 1);
            assert_eq!(io.read(blk1, off1 + 8).unwrap(), 0);
        }

        // Reject double-map, Small4K/Big64K/sparse overlap on any covered 2 MiB slot.
        let writes = io.writes.len();
        assert_eq!(s.map_huge(&mut io, va, HUGE, 0, phys), Err(Error::Overlap));
        assert_eq!(s.map(&mut io, va, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + off))), Err(Error::Overlap));
        assert_eq!(s.map_big(&mut io, va + HUGE, BLOCK, 0, |off| Ok(Backing::Vram(LOCAL + off))), Err(Error::Overlap));
        assert_eq!(s.reserve_sparse(&mut io, va + 2 * HUGE, BLOCK), Err(Error::Overlap));
        assert_eq!(io.writes.len(), writes);

        // Adjacent Small4K/Big64K in the same PD0 at a different 2 MiB slot works.
        let adj = va + bytes;
        s.map_big(&mut io, adj, BLOCK, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        // Cannot place Huge2M on a 2 MiB slot that has a live Big64K mapping.
        assert_eq!(s.map_huge(&mut io, adj, HUGE, 0, phys), Err(Error::Overlap));
        // Once the Big64K/Small4K mappings in that 2 MiB slot are unmapped,
        // Huge2M retires the empty leaf directories cleanly and maps the slot.
        s.map(&mut io, adj + BLOCK, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + 5 * HUGE + off))).unwrap();
        s.unmap_big(&mut io, adj, BLOCK, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        assert_eq!(s.map_huge(&mut io, adj, HUGE, 0, phys), Err(Error::Overlap));
        s.unmap(&mut io, adj + BLOCK, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + 5 * HUGE + off))).unwrap();
        s.map_huge(&mut io, adj, HUGE, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        s.unmap_huge(&mut io, adj, HUGE, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        // Re-mapping Small4K after retiring and unmapping Huge2M allocates a fresh leaf table.
        s.map(&mut io, adj, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        s.unmap(&mut io, adj, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + 4 * HUGE + off))).unwrap();
        // Regression: after Huge2M retired leaf nodes (`leaves.len() > nodes.len()`),
        // subsequent demand-fault `replace_page` in a fresh 512 MiB region must NOT
        // treat committed `slot > nodes.len()` tables as unwritten and poison the PDB.
        let high = 0x7f57_2000_0000u64;
        s.replace_page(&mut io, high, Backing::Vram(LOCAL), false).unwrap();
        s.replace_page(&mut io, high + PAGE, Backing::Vram(LOCAL + PAGE), false).unwrap();
        assert_eq!(leaf(&s, high), (LOCAL >> 4) | 1);
        assert_eq!(leaf(&s, high + PAGE), ((LOCAL + PAGE) >> 4) | 1);
        assert_eq!(s.clear_page(&mut io, high), Ok(true));
        assert_eq!(s.clear_page(&mut io, high + PAGE), Ok(true));

        // Unmap Huge2M restores PD0 entries to 0 and allows subsequent Small4K/Big64K.
        s.unmap_huge(&mut io, va, bytes, 0, phys).unwrap();
        {
            let (blk0, off0) = s.location(pd0_slot_0, 255 * 16);
            let (blk1, off1) = s.location(pd0_slot_1, 0);
            assert_eq!(io.read(blk0, off0).unwrap(), 0);
            assert_eq!(io.read(blk1, off1).unwrap(), 0);
        }
        s.map(&mut io, va, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + off))).unwrap();
        s.unmap(&mut io, va, PAGE, 0, |off| Ok(Backing::Vram(LOCAL + off))).unwrap();
    }

    #[test]
    fn fault_replace_and_clear_page_upgrades_ro_and_migrates_idempotently() {
        let (mut s, mut io) = setup();
        let va = 0x10_0000_0000u64;
        // Clear on an unmapped page is an idempotent no-op.
        assert_eq!(s.clear_page(&mut io, va), Ok(false));
        let flushes = io.flushes.len();
        // Fault in a read-only system page.
        s.replace_page(&mut io, va, Backing::System(LOCAL), true).unwrap();
        assert_eq!(io.flushes.len(), flushes + 1);
        assert_eq!(leaf(&s, va), (LOCAL >> 4) | 0x4d);
        // Upgrade in-place from RO system page to RW system page.
        s.replace_page(&mut io, va, Backing::System(LOCAL), false).unwrap();
        assert_eq!(leaf(&s, va), (LOCAL >> 4) | 0x0d);
        // Migrate in-place from RW system page to RW VRAM page.
        s.replace_page(&mut io, va, Backing::Vram(LOCAL), false).unwrap();
        assert_eq!(leaf(&s, va), (LOCAL >> 4) | 0x01);
        // Clear removes the PTE and flushes TLB; second clear is a no-op.
        assert_eq!(s.clear_page(&mut io, va), Ok(true));
        assert_eq!(leaf(&s, va), 0);
        assert_eq!(s.clear_page(&mut io, va), Ok(false));
    }

    #[test]
    fn private_video_maps_in_gr_window_without_privilege_bit() {
        let (mut s, mut io) = setup();
        let va_gr = RM_GR_WINDOW.start;
        let va_vid = RM_GR_WINDOW.start + (256 << 20);
        // Reject mapping outside RM_GR_WINDOW.
        assert_eq!(
            s.private_video(&mut io, 0x10_0000_0000, PAGE, Backing::Vram(LOCAL), true),
            Err(Error::Invalid)
        );
        // GR private mapping sets PRIVILEGE bit (1 << 5); video Falcon omits it.
        s.private(&mut io, va_gr, PAGE, Backing::Vram(LOCAL), true)
            .unwrap();
        s.private_video(&mut io, va_vid, PAGE, Backing::Vram(LOCAL + BLOCK), true)
            .unwrap();
        assert_ne!(leaf(&s, va_gr) & PRIVILEGE, 0);
        assert_eq!(leaf(&s, va_vid) & PRIVILEGE, 0);
        assert_eq!(leaf(&s, va_vid), ((LOCAL + BLOCK) >> 4) | 1);
        // Unmap cleans up both cleanly.
        s.private_video(&mut io, va_vid, PAGE, Backing::Vram(LOCAL + BLOCK), false)
            .unwrap();
        s.private(&mut io, va_gr, PAGE, Backing::Vram(LOCAL), false)
            .unwrap();
        assert_eq!(leaf(&s, va_vid), 0);
        assert_eq!(leaf(&s, va_gr), 0);
    }
}
