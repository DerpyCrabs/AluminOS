//! Offline Xe-LPG four-level, 48-bit PPGTT construction in CPU-owned pages.
//! Intel gen12_pte_encode / gen8_pde_encode: 4-KiB system RAM, no local memory
//! or large pages. The caller must retain DMA ownership and publish only after
//! success. This does not edit a live address space or invalidate GPU TLBs.
#![forbid(unsafe_code)]
pub const PAGE:usize=4096;
const TWO_MIB: u64 = 2 * 1024 * 1024;
const PDE_PS_2M: u64 = 1 << 7;
const DMA_LIMIT:u64=1<<40; // admitted Intel DMA-domain limit
#[derive(Debug,Clone,Copy)]
pub struct Mapping{pub gpu:u64,pub dma:u64,pub bytes:u64,pub writable:bool,pub pat:u8}
/// Unallocated pages of this VA reservation read from one retained zero page.
/// The caller must zero that page before publication and never write it while
/// GPU-visible. Explicit mappings overlay it; fallback leaves are read-only.
#[derive(Debug,Clone,Copy)]
pub struct ZeroRange{pub gpu:u64,pub bytes:u64,pub page_dma:u64}
#[derive(Debug,PartialEq,Eq)]
pub enum Error{Arena,Address,Cache,Overlap,Capacity}
fn range(base:u64,bytes:u64,limit:u64)->Result<core::ops::Range<u64>,Error>{
    if base%4096!=0 || bytes==0 || bytes%4096!=0{return Err(Error::Address);}
    let end=base.checked_add(bytes).filter(|end|*end<=limit).ok_or(Error::Address)?;
    Ok(base..end)
}
fn word(bytes:&[u8],index:usize)->u64{u64::from_le_bytes(bytes[index*8..index*8+8].try_into().unwrap())}
fn put(bytes:&mut[u8],index:usize,value:u64){bytes[index*8..index*8+8].copy_from_slice(&value.to_le_bytes());}
fn overlaps(a:&core::ops::Range<u64>,b:&core::ops::Range<u64>)->bool{a.start<b.end && b.start<a.end}
/// `dma` is the contiguous arena's DMA address, not its CPU or GGTT address.
/// Returns the number of used table pages. Unmapped leaves remain not-present.
/// A Capacity error can leave a partial CPU-only tree; it must not be published.
pub fn build(arena:&mut[u8],dma:u64,mappings:&[Mapping])->Result<usize,Error>{
    build_with_zero(arena,dma,mappings,None)
}
/// Build a replacement CPU-only tree, optionally reserving a zero-backed VA
/// range for command prefetch. Publishing/replacing it still requires a
/// separately proven idle/TLB protocol; this function never edits live tables.
pub fn build_with_zero(arena:&mut[u8],dma:u64,mappings:&[Mapping],zero:Option<ZeroRange>)->Result<usize,Error>{
    let pages = build_tree(arena, dma, mappings, zero)?;
    arena[pages * PAGE..].fill(0);
    Ok(pages)
}

// A replacement publishes only the reachable prefix. Clear each page before
// inserting any entries so staging can be reused even after a failed build.
fn build_tree(arena:&mut[u8],dma:u64,mappings:&[Mapping],zero:Option<ZeroRange>)->Result<usize,Error>{
    if arena.len()<PAGE || arena.len()%PAGE!=0 || dma==0{return Err(Error::Arena);}
    let backing=range(dma,arena.len() as u64,DMA_LIMIT)?;
    let zero_page=if let Some(zero)=zero {
        range(zero.gpu,zero.bytes,1<<48)?;
        let page=range(zero.page_dma,PAGE as u64,DMA_LIMIT)?;
        if zero.page_dma==0{return Err(Error::Address);}
        if overlaps(&page,&backing){return Err(Error::Overlap);}
        Some(page)
    }else{None};
    let mut spans = alloc::vec::Vec::new();
    spans.try_reserve_exact(mappings.len()).map_err(|_| Error::Capacity)?;
    for m in mappings {
        let gpu = range(m.gpu, m.bytes, 1 << 48)?;
        let physical = range(m.dma, m.bytes, DMA_LIMIT)?;
        if m.dma == 0 { return Err(Error::Address); }
        // These are precisely the programmed PAT entries, not arbitrary PTE bits.
        if m.pat > 4 { return Err(Error::Cache); }
        if overlaps(&physical, &backing) { return Err(Error::Overlap); }
        if zero_page.as_ref().is_some_and(|page| overlaps(&physical, page)) { return Err(Error::Overlap); }
        spans.push((gpu.start, gpu.end));
    }
    spans.sort_unstable_by_key(|&(start, _)| start);
    for pair in spans.windows(2) {
        if pair[0].1 > pair[1].0 { return Err(Error::Overlap); }
    }
    arena[..PAGE].fill(0);let mut used=1;
    let mut shared_zero_table=None;
    if let Some(zero)=zero {
        let end=zero.gpu+zero.bytes;
        let mut gpu=zero.gpu;
        while gpu<end {
            let directory=directory_start(arena,dma,&mut used,gpu)?;
            let first=((gpu>>12)&511) as usize;
            let count=(512-first).min(((end-gpu)/4096) as usize);
            let table=if count==512 {
                if let Some(table)=shared_zero_table {
                    table
                } else {
                    let table=allocate_table(arena,&mut used)?;
                    shared_zero_table=Some(table);
                    for entry in 0..512 {put(arena,table*512+entry,zero.page_dma|0x19);}
                    table
                }
            } else {
                let table=allocate_table(arena,&mut used)?;
                for entry in first..first+count {put(arena,table*512+entry,zero.page_dma|0x19);}
                table
            };
            put(arena,directory+((gpu>>21)&511) as usize,dma+table as u64*4096|3);
            gpu+=count as u64*4096;
        }
    }
    for m in mappings {
        let pat=((m.pat as u64&1)<<3)|((m.pat as u64&2)<<3)|((m.pat as u64&4)<<5);
        let mut offset=0;
        while offset<m.bytes {
            let gpu=m.gpu+offset;
            let directory=directory_start(arena,dma,&mut used,gpu)?;
            let slot=directory+((gpu>>21)&511) as usize;
            let mut table=child_table(arena,dma,&mut used,slot)?;
            if Some(table)==shared_zero_table {
                let private=allocate_table(arena,&mut used)?;
                arena.copy_within(table*PAGE..(table+1)*PAGE,private*PAGE);
                put(arena,slot,dma+private as u64*4096|3);
                table=private;
            }
            let first=((gpu>>12)&511) as usize;
            let count=(512-first).min(((m.bytes-offset)/4096) as usize);
            for entry in first..first+count {
                put(arena,table*512+entry,(m.dma+offset)|pat|1|if m.writable{2}else{0});
                offset+=4096;
            }
        }
    }
    Ok(used)
}
fn allocate_table(arena:&mut[u8],used:&mut usize)->Result<usize,Error>{
    if *used>=arena.len()/PAGE{return Err(Error::Capacity);}
    let table=*used;
    arena[table*PAGE..(table+1)*PAGE].fill(0);
    *used+=1;
    Ok(table)
}
fn child_table(arena:&mut[u8],dma:u64,used:&mut usize,slot:usize)->Result<usize,Error>{
    let entry=word(arena,slot);
    if entry!=0{return Ok(((entry&!4095)-dma) as usize/PAGE);}
    let table=allocate_table(arena,used)?;
    put(arena,slot,dma+table as u64*4096|3);
    Ok(table)
}
fn directory_start(arena:&mut[u8],dma:u64,used:&mut usize,gpu:u64)->Result<usize,Error>{
    let mut table=0;
    for shift in [39,30] {
        table=child_table(arena,dma,used,table*512+((gpu>>shift)&511) as usize)?;
    }
    Ok(table*512)
}

/// Serialized owner protocol for replacing a retired context's address space.
/// Implementations retain both old and new payload backing, acknowledge context
/// disable, clean every reachable table page, and await heavy TLB invalidation.
/// Success leaves the context disabled; only the queue owner may resume it.
pub trait UpdateIo {
    type Error;
    type Disabled;
    type Invalidated;
    fn disable(&mut self)->Result<Self::Disabled,Self::Error>;
    fn publish(&mut self,tables:&[u8])->Result<(),Self::Error>;
    fn invalidate(&mut self)->Result<Self::Invalidated,Self::Error>;
}

#[derive(Debug,PartialEq,Eq)]
pub enum UpdateError<E>{Lost,Build(Error),Io(E)}

/// A failed hardware transition is terminal, including an uncertain disable.
/// Validation failures occur before touching hardware and remain retryable.
#[derive(Default)]
pub struct Updates{lost:bool}
impl Updates {
    pub fn replace<I:UpdateIo>(&mut self,io:&mut I,staging:&mut[u8],dma:u64,
        mappings:&[Mapping],zero:Option<ZeroRange>)
        ->Result<(I::Disabled,I::Invalidated),UpdateError<I::Error>> {
        if self.lost{return Err(UpdateError::Lost);}
        let pages=build_tree(staging,dma,mappings,zero).map_err(UpdateError::Build)?;
        // Set before the first possible hardware side effect. Neither a failed
        // publish nor a missing acknowledgment permits retry or reclamation.
        self.lost=true;
        let disabled=io.disable().map_err(UpdateError::Io)?;
        io.publish(&staging[..pages*PAGE]).map_err(UpdateError::Io)?;
        let invalidated=io.invalidate().map_err(UpdateError::Io)?;
        self.lost=false;
        Ok((disabled,invalidated))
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

impl ScratchTables {
    fn leaf_pte(self) -> u64 {
        // PAT[0] (WB) + PRESENT + WRITABLE, matching i915/xe scratch PTEs.
        self.page_dma | 3
    }
    fn table_dma_for_level(self, level: u8) -> u64 {
        match level {
            3 => self.pdp_dma,
            2 => self.pd_dma,
            1 => self.pt_dma,
            _ => self.page_dma,
        }
    }
    fn fill_word_for_level(self, level: u8) -> u64 {
        match level {
            3 => self.pdp_dma | 3,
            2 => self.pd_dma | 3,
            1 => self.pt_dma | 3,
            _ => self.leaf_pte(),
        }
    }
    fn overlaps_range(self, physical: &core::ops::Range<u64>) -> bool {
        for base in [self.page_dma, self.pt_dma, self.pd_dma, self.pdp_dma] {
            if overlaps(physical, &(base..base + PAGE as u64)) {
                return true;
            }
        }
        false
    }
}

/// Persistent per-client 4-level PPGTT page-table state sharing page 0 (live
/// hardware PML4) while owning a disjoint sub-tree page pool `[pool_start..pool_end)`
/// inside the hardware PPGTT arena.
pub struct LiveTree {
    pml4: alloc::boxed::Box<[u8; PAGE]>,
    pool_start: usize,
    pool_end: usize,
    next_page: usize,
    free_pages: alloc::vec::Vec<usize>,
    level_dirty: [alloc::vec::Vec<usize>; 4],
    dirty_level_ends: [usize; 4],
    mapped_2m: u64,
    mapped_4k: u64,
    shared_zero_table: Option<usize>,
    zero: Option<ZeroRange>,
    scratch: Option<ScratchTables>,
    initialized: bool,
}

impl Default for LiveTree {
    fn default() -> Self {
        Self::new(1, 8192)
    }
}

impl LiveTree {
    pub fn new(pool_start: usize, pool_end: usize) -> Self {
        Self {
            pml4: alloc::boxed::Box::new([0u8; PAGE]),
            pool_start,
            pool_end,
            next_page: pool_start,
            free_pages: alloc::vec::Vec::new(),
            level_dirty: [
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
                alloc::vec::Vec::new(),
            ],
            dirty_level_ends: [0; 4],
            mapped_2m: 0,
            mapped_4k: 0,
            shared_zero_table: None,
            zero: None,
            scratch: None,
            initialized: false,
        }
    }

    pub fn page_counts(&self) -> (u64, u64) {
        (self.mapped_2m, self.mapped_4k)
    }

    /// Cumulative slice ends inside the last emitted `dirty` vector for levels
    /// 1 (PT), 2 (PD), 3 (PDP), and 4 (PML4) in bottom-up publication order.
    pub fn dirty_level_ends(&self) -> [usize; 4] {
        self.dirty_level_ends
    }

    /// Returns `true` if `[gpu, gpu + bytes)` overlaps the active `ZeroRange`.
    pub fn overlaps_zero(&self, gpu: u64, bytes: u64) -> bool {
        let Some(z) = self.zero else { return false; };
        let Some(end) = gpu.checked_add(bytes) else { return false; };
        gpu < z.gpu + z.bytes && z.gpu < end
    }

    fn clear_level_dirty(&mut self) {
        for bucket in &mut self.level_dirty {
            bucket.clear();
        }
        self.dirty_level_ends = [0; 4];
    }

    fn mark_dirty(&mut self, level: u8, page: usize) {
        debug_assert!((1..=4).contains(&level));
        self.level_dirty[(level - 1) as usize].push(page);
    }

    fn finish_dirty(&mut self, dirty: &mut alloc::vec::Vec<usize>) {
        dirty.clear();
        for lvl in 0..4 {
            let bucket = &mut self.level_dirty[lvl];
            bucket.sort_unstable();
            bucket.dedup();
            dirty.extend_from_slice(bucket);
            self.dirty_level_ends[lvl] = dirty.len();
            bucket.clear();
        }
    }

    pub fn set_scratch(&mut self, scratch: Option<ScratchTables>) {
        self.scratch = scratch;
        self.initialized = false;
    }

    pub fn scratch(&self) -> Option<ScratchTables> {
        self.scratch
    }

    pub fn set_pool(&mut self, pool_start: usize, pool_end: usize) {
        self.pool_start = pool_start;
        self.pool_end = pool_end;
        self.next_page = pool_start;
        self.free_pages.clear();
        self.mapped_2m = 0;
        self.mapped_4k = 0;
        self.shared_zero_table = None;
        self.initialized = false;
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn invalidate(&mut self) {
        self.initialized = false;
    }

    pub fn save_root(&mut self, staging: &[u8]) {
        if self.initialized && staging.len() >= PAGE {
            self.pml4.copy_from_slice(&staging[..PAGE]);
        }
    }

    /// Swap this client's retained 4 KiB PML4 root page into `staging[0..PAGE]`.
    /// Returns `true` if the retained tree is ready (only page 0 needs flushing).
    pub fn activate_root(&self, staging: &mut [u8]) -> bool {
        if !self.initialized || staging.len() < PAGE {
            return false;
        }
        staging[..PAGE].copy_from_slice(&self.pml4[..]);
        true
    }

    fn alloc_page_filled(&mut self, arena: &mut [u8], fill_word: u64) -> Result<usize, Error> {
        let limit = self.pool_end.min(arena.len() / PAGE);
        let table = if let Some(recycled) = self.free_pages.pop() {
            recycled
        } else {
            if self.next_page >= limit {
                return Err(Error::Capacity);
            }
            let t = self.next_page;
            self.next_page += 1;
            t
        };
        if fill_word == 0 {
            arena[table * PAGE..(table + 1) * PAGE].fill(0);
        } else {
            for entry in 0..512 {
                put(arena, table * 512 + entry, fill_word);
            }
        }
        Ok(table)
    }

    fn is_scratch_or_empty(&self, entry: u64, child_level: u8) -> bool {
        if entry == 0 {
            return true;
        }
        self.scratch.is_some_and(|s| (entry & !4095) == s.table_dma_for_level(child_level))
    }

    fn child_page(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        parent_table: usize,
        index: usize,
        child_level: u8,
    ) -> Result<usize, Error> {
        let slot = parent_table * 512 + index;
        let entry = word(arena, slot);
        if !self.is_scratch_or_empty(entry, child_level) {
            return Ok(((entry & !4095) - dma) as usize / PAGE);
        }
        // Each entry inside the newly allocated child page points to the next
        // lower scratch level (`child_level - 1`), or 0 when no scratch is set.
        let fill = self.scratch.map_or(0, |s| s.fill_word_for_level(child_level - 1));
        let table = self.alloc_page_filled(arena, fill)?;
        put(arena, slot, (dma + table as u64 * 4096) | 3);
        self.mark_dirty(child_level + 1, parent_table);
        self.mark_dirty(child_level, table);
        Ok(table)
    }

    fn ensure_pd(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        gpu: u64,
    ) -> Result<usize, Error> {
        let pdp = self.child_page(arena, dma, 0, ((gpu >> 39) & 511) as usize, 3)?;
        self.child_page(arena, dma, pdp, ((gpu >> 30) & 511) as usize, 2)
    }

    /// Full build inside this partition's pool, returning the dirty page list
    /// ordered bottom-up by PPGTT level (L1 PT -> L2 PD -> L3 PDP -> L4 PML4).
    pub fn rebuild(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        mappings: &[Mapping],
        zero: Option<ZeroRange>,
        dirty: &mut alloc::vec::Vec<usize>,
    ) -> Result<(), Error> {
        if arena.len() < PAGE || arena.len() % PAGE != 0 || dma == 0 {
            return Err(Error::Arena);
        }
        let backing = range(dma, arena.len() as u64, DMA_LIMIT)?;
        if let Some(sc) = self.scratch {
            for base in [sc.page_dma, sc.pt_dma, sc.pd_dma, sc.pdp_dma] {
                if base == 0 { return Err(Error::Address); }
                range(base, PAGE as u64, DMA_LIMIT)?;
            }
            if sc.overlaps_range(&backing) { return Err(Error::Overlap); }
        }
        let zero_page = if let Some(z) = zero {
            range(z.gpu, z.bytes, 1 << 48)?;
            let page = range(z.page_dma, PAGE as u64, DMA_LIMIT)?;
            if z.page_dma == 0 { return Err(Error::Address); }
            if overlaps(&page, &backing) { return Err(Error::Overlap); }
            if self.scratch.is_some_and(|sc| sc.overlaps_range(&page)) { return Err(Error::Overlap); }
            Some(page)
        } else { None };
        let mut spans = alloc::vec::Vec::new();
        spans.try_reserve_exact(mappings.len()).map_err(|_| Error::Capacity)?;
        for m in mappings {
            let gpu = range(m.gpu, m.bytes, 1 << 48)?;
            let physical = range(m.dma, m.bytes, DMA_LIMIT)?;
            if m.dma == 0 { return Err(Error::Address); }
            if m.pat > 4 { return Err(Error::Cache); }
            if overlaps(&physical, &backing) { return Err(Error::Overlap); }
            if zero_page.as_ref().is_some_and(|p| overlaps(&physical, p)) { return Err(Error::Overlap); }
            if self.scratch.is_some_and(|sc| sc.overlaps_range(&physical)) { return Err(Error::Overlap); }
            spans.push((gpu.start, gpu.end));
        }
        spans.sort_unstable_by_key(|&(start, _)| start);
        for pair in spans.windows(2) {
            if pair[0].1 > pair[1].0 { return Err(Error::Overlap); }
        }

        self.initialized = false;
        let root_fill = self.scratch.map_or(0, |s| s.fill_word_for_level(3));
        if root_fill == 0 {
            arena[..PAGE].fill(0);
        } else {
            for entry in 0..512 {
                put(arena, entry, root_fill);
            }
        }
        self.next_page = self.pool_start;
        self.free_pages.clear();
        self.mapped_2m = 0;
        self.mapped_4k = 0;
        self.shared_zero_table = None;
        self.zero = zero;
        self.clear_level_dirty();
        self.mark_dirty(4, 0);

        if let Some(z) = zero {
            let leaf_fill = self.scratch.map_or(0, |s| s.leaf_pte());
            let end = z.gpu + z.bytes;
            let mut gpu = z.gpu;
            while gpu < end {
                let pd = self.ensure_pd(arena, dma, gpu)?;
                let first = ((gpu >> 12) & 511) as usize;
                let count = (512 - first).min(((end - gpu) / 4096) as usize);
                let table = if count == 512 {
                    if let Some(t) = self.shared_zero_table {
                        t
                    } else {
                        let t = self.alloc_page_filled(arena, z.page_dma | 0x19)?;
                        self.shared_zero_table = Some(t);
                        self.mark_dirty(1, t);
                        t
                    }
                } else {
                    let t = self.alloc_page_filled(arena, leaf_fill)?;
                    for entry in first..first + count {
                        put(arena, t * 512 + entry, z.page_dma | 0x19);
                    }
                    self.mark_dirty(1, t);
                    t
                };
                put(arena, pd * 512 + ((gpu >> 21) & 511) as usize, (dma + table as u64 * 4096) | 3);
                self.mark_dirty(2, pd);
                gpu += count as u64 * 4096;
            }
        }

        for &m in mappings {
            self.write_mapping_unchecked(arena, dma, m)?;
        }
        self.pml4.copy_from_slice(&arena[..PAGE]);
        self.initialized = true;
        self.finish_dirty(dirty);
        Ok(())
    }

    fn write_mapping_unchecked(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        m: Mapping,
    ) -> Result<(), Error> {
        let pat = ((m.pat as u64 & 1) << 3) | ((m.pat as u64 & 2) << 3) | ((m.pat as u64 & 4) << 5);
        let flags = pat | 1 | if m.writable { 2 } else { 0 };
        let pat_2m = ((m.pat as u64 & 1) << 3) | ((m.pat as u64 & 2) << 3) | ((m.pat as u64 & 4) << 10);
        let flags_2m = pat_2m | PDE_PS_2M | 1 | if m.writable { 2 } else { 0 };
        let mut offset = 0u64;
        while offset < m.bytes {
            let gpu = m.gpu + offset;
            let pd = self.ensure_pd(arena, dma, gpu)?;
            let pd_idx = ((gpu >> 21) & 511) as usize;
            let pd_slot = pd * 512 + pd_idx;
            let cur_pde = word(arena, pd_slot);
            // Emit a 2 MiB leaf PDE (GEN8_PDE_PS_2M) whenever both GPU VA and
            // physical DMA address are 2 MiB-aligned, at least 2 MiB remains,
            // and the PD slot holds no private 4 KiB page table.
            if ((gpu | (m.dma + offset)) & (TWO_MIB - 1)) == 0
                && (m.bytes - offset) >= TWO_MIB
                && (cur_pde & PDE_PS_2M) == 0
                && (self.is_scratch_or_empty(cur_pde, 1)
                    || self.shared_zero_table.is_some_and(|zt| {
                        (cur_pde & !4095) == dma + zt as u64 * 4096
                    }))
            {
                put(arena, pd_slot, (m.dma + offset) | flags_2m);
                self.mark_dirty(2, pd);
                self.mapped_2m += 1;
                offset += TWO_MIB;
                continue;
            }
            let mut table = self.child_page(arena, dma, pd, pd_idx, 1)?;
            if Some(table) == self.shared_zero_table {
                let private = self.alloc_page_filled(arena, 0)?;
                arena.copy_within(table * PAGE..(table + 1) * PAGE, private * PAGE);
                put(arena, pd_slot, (dma + private as u64 * 4096) | 3);
                self.mark_dirty(2, pd);
                self.mark_dirty(1, private);
                table = private;
            }
            let first = ((gpu >> 12) & 511) as usize;
            let count = (512 - first).min(((m.bytes - offset) / 4096) as usize);
            for entry in first..first + count {
                put(arena, table * 512 + entry, (m.dma + offset) | flags);
                offset += 4096;
            }
            self.mapped_4k += count as u64;
            self.mark_dirty(1, table);
        }
        Ok(())
    }

    /// Incrementally map one new non-overlapping BO into the live tree.
    /// Returns `Ok(touched_zero)` (`true` if any page overlapped `self.zero`).
    /// Emits `dirty` strictly bottom-up by level (L1 PT -> L2 PD -> L3 PDP -> L4 PML4).
    pub fn map_incremental(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        m: Mapping,
        dirty: &mut alloc::vec::Vec<usize>,
    ) -> Result<bool, Error> {
        if !self.initialized || arena.len() < PAGE || arena.len() % PAGE != 0 || dma == 0 {
            return Err(Error::Arena);
        }
        let backing = range(dma, arena.len() as u64, DMA_LIMIT)?;
        let gpu_span = range(m.gpu, m.bytes, 1 << 48)?;
        let physical = range(m.dma, m.bytes, DMA_LIMIT)?;
        if m.dma == 0 { return Err(Error::Address); }
        if m.pat > 4 { return Err(Error::Cache); }
        if overlaps(&physical, &backing) { return Err(Error::Overlap); }
        if self.scratch.is_some_and(|sc| sc.overlaps_range(&physical)) { return Err(Error::Overlap); }
        let touched_zero = if let Some(z) = self.zero {
            let zpage = range(z.page_dma, PAGE as u64, DMA_LIMIT)?;
            if overlaps(&physical, &zpage) { return Err(Error::Overlap); }
            overlaps(&gpu_span, &(z.gpu..z.gpu + z.bytes))
        } else { false };
        self.clear_level_dirty();
        if let Err(error) = self.write_mapping_unchecked(arena, dma, m) {
            self.clear_level_dirty();
            self.invalidate();
            return Err(error);
        }
        self.pml4.copy_from_slice(&arena[..PAGE]);
        self.finish_dirty(dirty);
        Ok(touched_zero)
    }

    /// Incrementally unmap one previously bound BO, restoring `ZeroRange`
    /// fallback PTEs where applicable or the writable scratch PTE elsewhere.
    pub fn unmap_incremental(
        &mut self,
        arena: &mut [u8],
        dma: u64,
        gpu_start: u64,
        bytes: u64,
        dirty: &mut alloc::vec::Vec<usize>,
    ) -> Result<(), Error> {
        if !self.initialized || arena.len() < PAGE || arena.len() % PAGE != 0 || dma == 0 {
            return Err(Error::Arena);
        }
        range(gpu_start, bytes, 1 << 48)?;
        self.clear_level_dirty();
        let scratch_leaf = self.scratch.map_or(0, |s| s.leaf_pte());
        let mut offset = 0u64;
        while offset < bytes {
            let gpu = gpu_start + offset;
            let e0 = word(arena, ((gpu >> 39) & 511) as usize);
            if self.is_scratch_or_empty(e0, 3) { offset = (offset + (1 << 39)).min(bytes); continue; }
            let pdp = ((e0 & !4095) - dma) as usize / PAGE;
            let e1 = word(arena, pdp * 512 + ((gpu >> 30) & 511) as usize);
            if self.is_scratch_or_empty(e1, 2) { offset = (offset + (1 << 30)).min(bytes); continue; }
            let pd = ((e1 & !4095) - dma) as usize / PAGE;
            let pd_idx = ((gpu >> 21) & 511) as usize;
            let e2 = word(arena, pd * 512 + pd_idx);
            if self.is_scratch_or_empty(e2, 1) { offset = (offset + TWO_MIB).min(bytes); continue; }
            let first = ((gpu >> 12) & 511) as usize;
            let count = (512 - first).min(((bytes - offset) / 4096) as usize);
            let pt = if (e2 & PDE_PS_2M) != 0 {
                if first == 0 && count == 512 {
                    let zero_full = self.zero.is_some_and(|z| gpu >= z.gpu && gpu + TWO_MIB <= z.gpu + z.bytes);
                    let restore = if zero_full {
                        if let Some(zt) = self.shared_zero_table {
                            (dma + zt as u64 * 4096) | 3
                        } else {
                            let z = self.zero.unwrap();
                            let t = self.alloc_page_filled(arena, z.page_dma | 0x19)?;
                            self.shared_zero_table = Some(t);
                            self.mark_dirty(1, t);
                            (dma + t as u64 * 4096) | 3
                        }
                    } else {
                        self.scratch.map_or(0, |s| s.fill_word_for_level(1))
                    };
                    put(arena, pd * 512 + pd_idx, restore);
                    self.mark_dirty(2, pd);
                    self.mapped_2m = self.mapped_2m.saturating_sub(1);
                    offset += TWO_MIB;
                    continue;
                }
                // Partial unmap of a 2 MiB leaf: split into a private 4 KiB PT.
                let base_dma = e2 & !(TWO_MIB - 1) & ((1u64 << 48) - 1);
                let pat = ((e2 >> 3) & 1) | (((e2 >> 4) & 1) << 1) | (((e2 >> 12) & 1) << 2);
                let leaf_flags = ((pat & 1) << 3) | ((pat & 2) << 3) | ((pat & 4) << 5) | (e2 & 3);
                let split_pt = self.alloc_page_filled(arena, 0)?;
                for entry in 0..512usize {
                    put(arena, split_pt * 512 + entry, (base_dma + entry as u64 * 4096) | leaf_flags);
                }
                put(arena, pd * 512 + pd_idx, (dma + split_pt as u64 * 4096) | 3);
                self.mark_dirty(2, pd);
                self.mapped_2m = self.mapped_2m.saturating_sub(1);
                self.mapped_4k += 512;
                split_pt
            } else {
                ((e2 & !4095) - dma) as usize / PAGE
            };
            for entry in first..first + count {
                let page_gpu = gpu_start + offset;
                let fallback = match self.zero {
                    Some(z) if page_gpu >= z.gpu && page_gpu < z.gpu + z.bytes => z.page_dma | 0x19,
                    _ => scratch_leaf,
                };
                put(arena, pt * 512 + entry, fallback);
                offset += 4096;
            }
            self.mapped_4k = self.mapped_4k.saturating_sub(count as u64);
            // Collapse an all-scratch or all-shared-zero private 4 KiB PT back
            // to its scratch/shared-zero PDE so future 2 MiB BOs mapped into
            // this VA slot can use 2 MiB leaf PDEs instead of permanent 4 KiB PTs.
            if Some(pt) != self.shared_zero_table {
                let slot_base = gpu & !(TWO_MIB - 1);
                let zero_full = self.zero.is_some_and(|z| slot_base >= z.gpu && slot_base + TWO_MIB <= z.gpu + z.bytes);
                let collapsed = if zero_full {
                    let z = self.zero.unwrap();
                    let z_pte = z.page_dma | 0x19;
                    if let Some(zt) = self.shared_zero_table && (0..512usize).all(|i| word(arena, pt * 512 + i) == z_pte) {
                        put(arena, pd * 512 + pd_idx, (dma + zt as u64 * 4096) | 3);
                        true
                    } else {
                        false
                    }
                } else if (0..512usize).all(|i| word(arena, pt * 512 + i) == scratch_leaf) {
                    let restore = self.scratch.map_or(0, |s| s.fill_word_for_level(1));
                    put(arena, pd * 512 + pd_idx, restore);
                    true
                } else {
                    false
                };
                if collapsed {
                    self.mark_dirty(2, pd);
                    if self.free_pages.len() < 4096 {
                        self.free_pages.push(pt);
                    }
                } else {
                    self.mark_dirty(1, pt);
                }
            } else {
                self.mark_dirty(1, pt);
            }
        }
        self.finish_dirty(dirty);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut dirty = alloc::vec::Vec::new();
        let zero = ZeroRange { gpu: 0x80_0000_0000, bytes: 0x40_0000, page_dma: 0x0600_0000 };
        tree.rebuild(&mut arena, dma, &[], Some(zero), &mut dirty).unwrap();

        assert!(tree.overlaps_zero(0x80_0000_0000, 4096));
        assert!(tree.overlaps_zero(0x7f_ffff_f000, 8192));
        assert!(!tree.overlaps_zero(0x80_0040_0000, 4096));
        assert!(!tree.overlaps_zero(0x00_1000_0000, 4096));

        // Fresh non-overlapping 4 KiB mapping in a brand-new PML4 slot allocates
        // PDP, PD, and PT. Dirty pages must be ordered strictly L1(PT) -> L2(PD) -> L3(PDP) -> L4(PML4).
        let m1 = Mapping { gpu: (2u64 << 39) + 0x1000, dma: 0x2000_0000, bytes: 4096, writable: true, pat: 0 };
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
        let m2 = Mapping { gpu: (3u64 << 39) + 0x2000, dma: 0x2100_0000, bytes: 4096, writable: true, pat: 0 };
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
