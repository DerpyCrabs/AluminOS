//! Intel GPU address spaces. The device owner retains the DMA arena and
//! publishes the page list returned by the tree operation.
#![forbid(unsafe_code)]
use crate::derpl_bridge::intel_gpu_exec as igpu;
use alloc::vec::Vec;
use igpu::{Sample, TreeCmd, TreeResult};

pub const PAGE: usize = igpu::PAGE as usize;
pub type Mapping = igpu::Mapping;

/// Unallocated pages of this VA reservation read from one retained zero page.
/// The caller must zero that page before publication and never write it while
/// GPU-visible. Explicit mappings overlay it; fallback leaves are read-only.
#[derive(Debug, Clone, Copy)]
pub struct ZeroRange {
    pub gpu: u64,
    pub bytes: u64,
    pub page_dma: u64,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Arena,
    Address,
    Cache,
    Overlap,
    Capacity,
}

fn zero_range(zero: Option<ZeroRange>) -> igpu::ZeroRange {
    zero.map_or_else(Default::default, |z| igpu::ZeroRange {
        enabled: true,
        gpu: z.gpu,
        bytes: z.bytes,
        page_dma: z.page_dma,
    })
}

fn check(code: u32) -> Result<(), Error> {
    Err(match code {
        0 => return Ok(()),
        igpu::ADDRESS => Error::Address,
        igpu::CACHE => Error::Cache,
        igpu::OVERLAP => Error::Overlap,
        igpu::CAPACITY | igpu::BUSY => Error::Capacity,
        _ => Error::Arena,
    })
}

struct Owner(u64);

impl Default for Owner {
    fn default() -> Self {
        Self(igpu::open())
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.0 != 0 {
            igpu::close(self.0, true);
        }
    }
}

fn no_update(_: u32, _: &[u8]) -> Sample {
    Sample { value: 0, fault: 1 }
}

pub fn build(arena: &mut [u8], dma: u64, mappings: &[Mapping]) -> Result<usize, Error> {
    build_with_zero(arena, dma, mappings, None)
}

pub fn build_with_zero(
    arena: &mut [u8],
    dma: u64,
    mappings: &[Mapping],
    zero: Option<ZeroRange>,
) -> Result<usize, Error> {
    let owner = Owner::default();
    let cmd = TreeCmd { op: igpu::BUILD, dma, zero: zero_range(zero), ..Default::default() };
    let r = igpu::tree_bytes(owner.0, cmd, arena, mappings, &mut [], &mut [], &mut no_update);
    check(r.code)?;
    Ok(r.used)
}

/// Serialized owner protocol for replacing a retired context's address space.
/// Implementations retain both old and new payload backing, acknowledge context
/// disable, clean every reachable table page, and await heavy TLB invalidation.
/// Success leaves the context disabled; only the queue owner may resume it.
pub trait UpdateIo {
    type Error;
    type Disabled;
    type Invalidated;
    fn disable(&mut self) -> Result<Self::Disabled, Self::Error>;
    fn publish(&mut self, tables: &[u8]) -> Result<(), Self::Error>;
    fn invalidate(&mut self) -> Result<Self::Invalidated, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateError<E> {
    Lost,
    Build(Error),
    Io(E),
}

/// A failed hardware transition is terminal, including an uncertain disable.
/// Validation failures occur before touching hardware and remain retryable.
#[derive(Default)]
pub struct Updates {
    owner: Owner,
}

impl Updates {
    pub fn replace<I: UpdateIo>(
        &mut self,
        io: &mut I,
        staging: &mut [u8],
        dma: u64,
        mappings: &[Mapping],
        zero: Option<ZeroRange>,
    ) -> Result<(I::Disabled, I::Invalidated), UpdateError<I::Error>> {
        let cmd = TreeCmd { op: igpu::REPLACE, dma, zero: zero_range(zero), ..Default::default() };
        let mut disabled = None;
        let mut invalidated = None;
        let mut error = None;
        let r =
            igpu::tree_bytes(self.owner.0, cmd, staging, mappings, &mut [], &mut [], &mut |op, tables| {
                let result = match op {
                    1 => io.disable().map(|reply| disabled = Some(reply)),
                    2 => io.publish(tables),
                    3 => io.invalidate().map(|reply| invalidated = Some(reply)),
                    _ => return Sample { value: 0, fault: 1 },
                };
                error = result.err();
                Sample { value: u64::from(op), fault: u32::from(error.is_some()) }
            });
        if let Some(error) = error {
            return Err(UpdateError::Io(error));
        }
        if matches!(r.code, igpu::LOST | igpu::IO) {
            return Err(UpdateError::Lost);
        }
        check(r.code).map_err(UpdateError::Build)?;
        disabled.zip(invalidated).ok_or(UpdateError::Lost)
    }
}

/// Four static DMA pages implementing Linux i915/xe's 4-level scratch hierarchy
/// (`pml4 -> scratch_pdp -> scratch_pd -> scratch_pt -> scratch_page`) so any
/// unmapped PPGTT read/write outside `ZeroRange` resolves to `scratch_page`
/// instead of raising a catastrophic `MEMORY_CAT_ERROR` (`0x6000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScratchTables {
    pub page_dma: u64,
    pub pt_dma: u64,
    pub pd_dma: u64,
    pub pdp_dma: u64,
}

/// Each client keeps its own workspace when the shared DMA root changes.
pub struct LiveTree {
    owner: Owner,
    work: Vec<u64>,
    indices: Vec<usize>,
    view: TreeResult,
    pool_status: u32,
}

impl Default for LiveTree {
    fn default() -> Self {
        Self::new(1, 8192)
    }
}

fn grow<T: Default + Copy>(buffer: &mut Vec<T>, len: usize) -> Result<(), Error> {
    if len > buffer.len() {
        buffer.try_reserve_exact(len - buffer.len()).map_err(|_| Error::Capacity)?;
        buffer.resize(len, T::default());
    }
    Ok(())
}

impl LiveTree {
    pub fn new(pool_start: usize, pool_end: usize) -> Self {
        let mut tree = Self {
            owner: Owner::default(),
            work: Vec::new(),
            indices: Vec::new(),
            view: TreeResult::default(),
            pool_status: 0,
        };
        tree.set_pool(pool_start, pool_end);
        tree
    }

    fn control(&self, cmd: TreeCmd) -> TreeResult {
        igpu::tree_bytes(self.owner.0, cmd, &mut [], &[], &mut [], &mut [], &mut no_update)
    }

    pub fn page_counts(&self) -> (u64, u64) {
        (self.view.large, self.view.small)
    }

    /// Cumulative ends in publication order from PT through PML4.
    pub fn dirty_level_ends(&self) -> [usize; 4] {
        self.view.ends
    }

    pub fn overlaps_zero(&self, gpu: u64, bytes: u64) -> bool {
        let span = Mapping { gpu, bytes, ..Default::default() };
        self.control(TreeCmd { op: igpu::VIEW, span, ..Default::default() }).touched
    }

    pub fn set_scratch(&mut self, scratch: Option<ScratchTables>) {
        let scratch = scratch.map_or_else(Default::default, |s| igpu::Scratch {
            enabled: true,
            page: s.page_dma,
            pt: s.pt_dma,
            pd: s.pd_dma,
            pdp: s.pdp_dma,
        });
        self.view = self.control(TreeCmd { op: igpu::SET_SCRATCH, scratch, ..Default::default() });
    }

    pub fn scratch(&self) -> Option<ScratchTables> {
        let s = self.view.scratch;
        s.enabled.then_some(ScratchTables { page_dma: s.page, pt_dma: s.pt, pd_dma: s.pd, pdp_dma: s.pdp })
    }

    pub fn set_pool(&mut self, pool_start: usize, pool_end: usize) {
        self.view = self.control(TreeCmd {
            op: igpu::SET_POOL,
            first: pool_start,
            end: pool_end,
            ..Default::default()
        });
        // This setter cannot return errors. Do not use the old pool on rejection.
        self.pool_status = self.view.code;
    }

    pub fn is_initialized(&self) -> bool {
        self.pool_status == 0 && self.view.initialized
    }

    pub fn invalidate(&mut self) {
        self.view = self.control(TreeCmd { op: igpu::INVALIDATE, ..Default::default() });
    }

    pub fn save_root(&mut self, staging: &[u8]) {
        let Some(page) = staging.first_chunk::<PAGE>() else { return };
        let mut root = *page;
        let cmd = TreeCmd { op: igpu::SAVE, ..Default::default() };
        self.view =
            igpu::tree_bytes(self.owner.0, cmd, &mut root, &[], &mut self.work, &mut [], &mut no_update);
    }

    pub fn activate_root(&self, staging: &mut [u8]) -> bool {
        let Some(root) = staging.first_chunk_mut::<PAGE>() else { return false };
        let Some(mut work) = self.work.first_chunk::<{ PAGE / 8 }>().copied() else { return false };
        let cmd = TreeCmd { op: igpu::ACTIVATE, ..Default::default() };
        self.pool_status == 0
            && igpu::tree_bytes(self.owner.0, cmd, root, &[], &mut work, &mut [], &mut no_update).activated
    }

    fn update(
        &mut self,
        cmd: TreeCmd,
        arena: &mut [u8],
        maps: &[Mapping],
        dirty: &mut Vec<usize>,
    ) -> Result<(), Error> {
        check(self.pool_status)?;
        let pages = arena.len() / PAGE;
        // The ABI retains the root, one word per page and up to 4096 free indices.
        grow(&mut self.work, PAGE / 8 + pages + pages.min(4096))?;
        grow(&mut self.indices, pages)?;
        dirty.try_reserve_exact(pages.saturating_sub(dirty.len())).map_err(|_| Error::Capacity)?;
        let r = igpu::tree_bytes(
            self.owner.0,
            cmd,
            arena,
            maps,
            &mut self.work,
            &mut self.indices,
            &mut no_update,
        );
        self.view = r;
        check(r.code)?;
        dirty.clear();
        dirty.extend_from_slice(&self.indices[..r.ends[3]]);
        Ok(())
    }

    pub fn rebuild(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        mappings: &[Mapping],
        zero: Option<ZeroRange>,
        dirty: &mut Vec<usize>,
    ) -> Result<(), Error> {
        let cmd = TreeCmd { op: igpu::REBUILD, dma, zero: zero_range(zero), ..Default::default() };
        self.update(cmd, arena, mappings, dirty)
    }

    pub fn map_incremental(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        m: Mapping,
        dirty: &mut Vec<usize>,
    ) -> Result<bool, Error> {
        let cmd = TreeCmd { op: igpu::MAP, dma, span: m, ..Default::default() };
        self.update(cmd, arena, &[], dirty)?;
        Ok(self.view.touched)
    }

    pub fn unmap_incremental(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        gpu_start: u64,
        bytes: u64,
        dirty: &mut Vec<usize>,
    ) -> Result<(), Error> {
        let span = Mapping { gpu: gpu_start, bytes, ..Default::default() };
        let cmd = TreeCmd { op: igpu::UNMAP, dma, span, ..Default::default() };
        self.update(cmd, arena, &[], dirty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TWO_MIB: u64 = igpu::LARGE;
    fn word(bytes: &[u8], index: usize) -> u64 {
        u64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap())
    }

    #[test]
    fn unaligned_publication_keeps_typed_replies_and_terminal_errors() {
        #[derive(Default)]
        struct Device {
            published: Vec<u8>,
            fail: bool,
        }

        impl UpdateIo for Device {
            type Error = &'static str;
            type Disabled = Option<u32>;
            type Invalidated = (u32, u32);
            fn disable(&mut self) -> Result<Self::Disabled, Self::Error> {
                Ok(None)
            }
            fn publish(&mut self, tables: &[u8]) -> Result<(), Self::Error> {
                self.published = tables.to_vec();
                Ok(())
            }
            fn invalidate(&mut self) -> Result<Self::Invalidated, Self::Error> {
                if self.fail { Err("invalidate") } else { Ok((7, 9)) }
            }
        }

        let mut bytes = alloc::vec![0xaa; 5 * PAGE + 8];
        let offset = bytes.as_ptr().align_offset(8) + 1;
        let arena = &mut bytes[offset..offset + 5 * PAGE];
        let map = Mapping { dma: 0x200000, bytes: PAGE as u64, ..Default::default() };
        let mut io = Device::default();
        for _ in 0..12 {
            let mut updates = Updates::default();
            io.fail = false;
            assert_eq!(updates.replace(&mut io, arena, 0x100000, &[map], None), Ok((None, (7, 9))));
            assert_eq!(io.published, arena[..4 * PAGE]);
            assert_eq!(word(&io.published, 3 * PAGE / 8), map.dma | 1);
            assert!(arena[4 * PAGE..].iter().all(|&b| b == 0xaa));
            io.fail = true;
            assert_eq!(
                updates.replace(&mut io, arena, 0x100000, &[], None),
                Err(UpdateError::Io("invalidate"))
            );
            assert_eq!(updates.replace(&mut io, &mut arena[..1], 0, &[], None), Err(UpdateError::Lost));
        }
    }

    #[test]
    fn invalid_arena_preserves_snapshot_and_failed_bind_requires_rebuild() {
        let mut arena = alloc::vec![0; 4 * PAGE];
        let mut dirty = Vec::new();
        let dma = 0x100000;
        let mut tree = LiveTree::new(1, 4);
        tree.rebuild(&mut arena, dma, &[], None, &mut dirty).unwrap();
        let map = Mapping { gpu: 0x1ff000, dma: 0x300000, bytes: 8192, ..Default::default() };
        assert_eq!(tree.map_incremental(&mut arena[..1], dma, map, &mut dirty), Err(Error::Arena));
        assert!(tree.is_initialized());
        assert_eq!(tree.map_incremental(&mut arena, dma, map, &mut dirty), Err(Error::Capacity));
        assert!(!tree.is_initialized());
        assert!(!tree.activate_root(&mut arena));
        assert_eq!(tree.dirty_level_ends(), [0; 4]);
        tree.rebuild(&mut arena, dma, &[], None, &mut dirty).unwrap();
        assert!(tree.is_initialized());
        tree.invalidate();
        assert!(!tree.is_initialized());
        assert!(!tree.activate_root(&mut arena));
    }

    #[test]
    fn incremental_bind_orders_dirty_pages_bottom_up_even_with_recycled_pt() {
        let dma = 0x1000_0000u64;
        let mut arena = alloc::vec![0u8; 32 * PAGE];
        let scratch = ScratchTables {
            page_dma: 0x0500_0000,
            pt_dma: 0x0500_1000,
            pd_dma: 0x0500_2000,
            pdp_dma: 0x0500_3000,
        };
        let mut tree = LiveTree::new(1, 32);
        tree.set_scratch(Some(scratch));
        assert_eq!(tree.scratch(), Some(scratch));
        let mut dirty = alloc::vec::Vec::new();
        let zero = ZeroRange { gpu: 0x80_0000_0000, bytes: 0x40_0000, page_dma: 0x0600_0000 };
        tree.rebuild(&mut arena, dma, &[], Some(zero), &mut dirty).unwrap();

        assert!(tree.overlaps_zero(0x80_0000_0000, 4096));
        assert!(tree.overlaps_zero(0x7f_ffff_f000, 8192));
        assert!(!tree.overlaps_zero(0x80_0040_0000, 4096));
        assert!(!tree.overlaps_zero(0x00_1000_0000, 4096));

        // Fresh non-overlapping 4 KiB mapping in a brand-new PML4 slot allocates
        // PDP, PD, and PT. Dirty pages must be ordered strictly L1(PT) -> L2(PD) -> L3(PDP) -> L4(PML4).
        let m1 =
            Mapping { gpu: (2u64 << 39) + 0x1000, dma: 0x2000_0000, bytes: 4096, writable: true, pat: 0 };
        assert!(!tree.map_incremental(&mut arena, dma, m1, &mut dirty).unwrap());
        let ends = tree.dirty_level_ends();
        assert_eq!(ends, [1, 2, 3, 4]);
        let pt1 = dirty[0];
        let pd1 = dirty[1];
        let pdp1 = dirty[2];
        let pml4 = dirty[3];
        assert_eq!(pml4, 0);
        assert_eq!(((word(&arena, 2) & !4095) - dma) as usize / PAGE, pdp1);
        assert_eq!(((word(&arena, pdp1 * 512) & !4095) - dma) as usize / PAGE, pd1);
        assert_eq!(((word(&arena, pd1 * 512) & !4095) - dma) as usize / PAGE, pt1);

        // Unmap m1 so pt1 is collapsed and pushed onto `free_pages` (lower page index than future PD/PDP).
        tree.unmap_incremental(&mut arena, dma, m1.gpu, m1.bytes, &mut dirty).unwrap();
        assert_eq!(dirty, alloc::vec![pd1]);

        // Map a new 4 KiB BO in a different PML4 slot (slot 3): it will allocate
        // PDP (recycles pt1!), PD (fresh higher index), PT (fresh higher index).
        // Regardless of page indices, dirty_level_ends must keep L1 < L2 < L3 < L4!
        let m2 =
            Mapping { gpu: (3u64 << 39) + 0x2000, dma: 0x2100_0000, bytes: 4096, writable: true, pat: 0 };
        assert!(!tree.map_incremental(&mut arena, dma, m2, &mut dirty).unwrap());
        let ends = tree.dirty_level_ends();
        assert_eq!(ends, [1, 2, 3, 4]);
        let pt2 = dirty[0];
        let pd2 = dirty[1];
        let pdp2 = dirty[2];
        assert_eq!(dirty[3], 0);
        assert_eq!(pdp2, pt1); // recycled lower index used for parent PDP
        assert!(pt2 > pdp2 && pd2 > pdp2);
        assert_eq!(((word(&arena, 3) & !4095) - dma) as usize / PAGE, pdp2);
        assert_eq!(((word(&arena, pdp2 * 512) & !4095) - dma) as usize / PAGE, pd2);
        assert_eq!(((word(&arena, pd2 * 512) & !4095) - dma) as usize / PAGE, pt2);

        // 2 MiB aligned mapping touches no L1 PT (ends[0] == 0), only L2(PD) -> L3(PDP) -> L4(PML4).
        let m3 = Mapping { gpu: (4u64 << 39), dma: 0x2200_0000, bytes: TWO_MIB, writable: true, pat: 0 };
        assert!(!tree.map_incremental(&mut arena, dma, m3, &mut dirty).unwrap());
        assert_eq!(tree.dirty_level_ends(), [0, 1, 2, 3]);
        assert_eq!(dirty[2], 0);
        assert_eq!(tree.page_counts(), (1, 1));
    }
}
