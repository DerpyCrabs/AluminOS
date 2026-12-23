// SPDX-License-Identifier: GPL-2.0
//! Retained 4 KiB and 64 KiB mappings in an externally owned GA106 address space.
//! The caller holds the queue mutex from install through retirement and
//! removal, with both the GEM owners and their DMA mappings live. On any
//! failed edit or invalidation, stop using the VM and retain its backing.
#![forbid(unsafe_code)]

#[cfg(not(test))]
use super::gpu_vm as vm;
#[cfg(test)]
#[allow(dead_code)]
#[rustfmt::skip]
#[path = "../../kernel/src/nvidia/nvidia_gpu_vm.rs"]
mod vm;

const FIRST: u64 = 1 << 32;
const END: u64 = 1 << 39;
const PAGE: u64 = 4096;
const CHUNK: u64 = 1 << 20;
type WalkResult<T = ()> = core::result::Result<T, vm::Error>;

fn checked_extent(va: u64, offset: u64, bytes: u64) -> WalkResult<u64> {
    if va < FIRST
        || bytes == 0
        || (va | offset | bytes) & (PAGE - 1) != 0
        || va.checked_add(bytes).is_none_or(|end| end > END)
    {
        return Err(vm::Error::Address);
    }
    offset.checked_add(bytes).ok_or(vm::Error::Address)
}

// Clip the logical BO range to the DMA segments. A single mapped segment
// can represent many pages. Neither the SG offsets nor the DMA addresses
// are GPU addresses.
fn visit(
    mut va: u64,
    mut offset: u64,
    mut bytes: u64,
    sg: impl Iterator<Item = (u64, u32)>,
    mut run: impl FnMut(u64, u64, u64) -> WalkResult,
) -> WalkResult {
    checked_extent(va, offset, bytes)?;
    for (dma, len) in sg {
        let len = u64::from(len);
        if len == 0 || (dma | len) & (PAGE - 1) != 0 {
            return Err(vm::Error::Address);
        }
        if offset >= len {
            offset -= len;
            continue;
        }
        let start = dma.checked_add(offset).ok_or(vm::Error::Address)?;
        let take = bytes.min(len - offset);
        if start == 0 || start.checked_add(take).is_none_or(|end| end > 1 << 40) {
            return Err(vm::Error::Address);
        }
        run(va, start, take)?;
        va += take;
        bytes -= take;
        if bytes == 0 {
            return Ok(());
        }
        offset = 0;
    }
    Err(vm::Error::Bounds)
}

// Allocation order is ascending DMA address. Reject holes between chunks
// and even zeroed pages that have not yet been allocated to this tree.
fn locate<T>(
    chunks: &[T],
    base: impl Fn(&T) -> u64,
    used: u32,
    addr: u64,
) -> WalkResult<(usize, usize)> {
    let i = chunks
        .partition_point(|c| base(c) <= addr)
        .checked_sub(1)
        .ok_or(vm::Error::Bounds)?;
    let chunk = &chunks[i];
    let off = addr - base(chunk);
    if off >= CHUNK || off & 7 != 0 || i as u64 * CHUNK + off >= u64::from(used) * PAGE {
        return Err(vm::Error::Bounds);
    }
    Ok((i, (off / 8) as usize))
}

// Keep the RM SET_PAGE_DIRECTORY aperture and the PF invalidation port
// encoding together. Both select the same physical PDB for its lifetime.
struct Pdb {
    physical: u64,
    flags: u32,
    flush: [u32; 3],
}

impl Pdb {
    fn new(host: u64, local: Option<u64>) -> WalkResult<Self> {
        let physical = local.unwrap_or(host);
        let mut flush = vm::invalidate_pdb(physical)?;
        let mut flags = 9; // ALL_CHANNELS | APERTURE_SYSMEM_COH
        if local.is_some() {
            if physical >= 1 << 37 {
                return Err(vm::Error::Address);
            }
            flags = 8; // ALL_CHANNELS | APERTURE_VIDMEM
            flush[0] &= !2; // NV_TLB_FLUSH_ADDR.APERTURE = VID_MEM
        }
        Ok(Self {
            physical,
            flags,
            flush,
        })
    }
}

// CPU walks use the coherent shadow throughout. Only the GPU image has
// VIDMEM pointers. Valid PTEs (bit 0 set) retain their actual aperture.
fn local_pde(entry: u64, physical: impl FnOnce(u64) -> WalkResult<u64>) -> WalkResult<u64> {
    if entry == 0 || entry & 1 != 0 {
        return Ok(entry);
    }
    if entry & 255 != 12 || entry >> 36 != 0 {
        return Err(vm::Error::Address);
    }
    let phys = physical((entry & !255) << 4)?;
    if phys == 0 || phys & (PAGE - 1) != 0 || phys >= 1 << 37 {
        return Err(vm::Error::Address);
    }
    Ok((phys >> 4) | 2)
}

// Before the first channel is bound every table belongs to the initial
// image. Publish the entire rounded lease, including zeroed buddy padding.
fn publish_initial(
    image: &[u8],
    host: u64,
    local: u64,
    rounded: u64,
    mut store: impl FnMut(u64, u64) -> WalkResult,
) -> WalkResult<u64> {
    let len = image.len() as u64;
    if len == 0
        || len & (PAGE - 1) != 0
        || rounded < len
        || rounded & (PAGE - 1) != 0
        || local.checked_add(rounded).is_none_or(|end| end > 1 << 37)
    {
        return Err(vm::Error::Bounds);
    }
    let mut root_entry = 0;
    for (i, bytes) in image.chunks_exact(8).enumerate() {
        let entry = u64::from_le_bytes(bytes.try_into().map_err(|_| vm::Error::Bounds)?);
        let wire = local_pde(entry, |child| {
            let off = child.checked_sub(host).ok_or(vm::Error::Bounds)?;
            if off >= len || off == 0 {
                return Err(vm::Error::Bounds);
            }
            Ok(local + off)
        })?;
        if i == 0 {
            root_entry = wire;
        }
        store(i as u64 * 8, wire)?;
    }
    for off in (len..rounded).step_by(8) {
        store(off, 0)?;
    }
    Ok(root_entry)
}

fn replace(
    batch: &mut vm::LeafBatch<'_, impl vm::Tables>,
    va: u64,
    dma: u64,
    kind: u8,
    install: bool,
) -> WalkResult {
    let page = Some(vm::Page {
        kind,
        ..vm::Page::coherent(dma)
    });
    if install {
        batch.replace(va, None, page)
    } else {
        batch.replace(va, page, None)
    }
}

// One 512 MiB directory entry disconnects up to 131072 4 KiB PTEs.
// The two parent directories cover [0, 512 GiB). Their first eight slots
// in the lower half belong to the kernel and never pass through the cache.
const SHIFT: u32 = 29;
const SLOTS: usize = (END >> SHIFT) as usize;

#[cfg(not(test))]
use kernel::prelude::{KVVec as StorageVec, GFP_KERNEL_ACCOUNT};
#[cfg(test)]
use std::vec::Vec as StorageVec;

// Just a numeric description. No previous DMA mapping or GEM reference is
// used to authorize the next submission, even when the file owner changes.
#[derive(Clone, Copy)]
struct Run {
    va: u64,
    physical: u64,
    len: u64,
    kind: u8,
    aperture: vm::Aperture,
}

impl Run {
    fn vram(va: u64, offset: u64, len: u64, kind: u8, base: u64, size: u64) -> WalkResult<Self> {
        // The entire linear lease must fit GA106's physical FB aperture.
        // Its logical subrange must fit before we add the offset to base.
        if checked_extent(va, offset, len)? > size
            || base == 0
            || (base | size) & (PAGE - 1) != 0
            || base.checked_add(size).is_none_or(|end| end > 1 << 37)
        {
            return Err(vm::Error::Address);
        }
        Ok(Self {
            va,
            physical: base + offset,
            len,
            kind,
            aperture: vm::Aperture::Vram,
        })
    }

    fn same_layout(self, other: Self) -> bool {
        self.kind == other.kind
            && core::mem::discriminant(&self.aperture) == core::mem::discriminant(&other.aperture)
    }

    fn end(self) -> u64 {
        self.va + self.len
    }

    fn page(self, va: u64) -> vm::Page {
        vm::Page {
            kind: self.kind,
            physical: self.physical + (va - self.va),
            aperture: self.aperture,
            raw_compressed: matches!(self.kind, 8 | 10..=14),
        }
    }
}

pub(super) struct Cache {
    root: u64,
    linked: bool,
    pub(super) large_bytes: u64,
    pdes: StorageVec<u64>,
    occupied: SlotMask,
    previous: StorageVec<Run>,
    next: StorageVec<Run>,
}

impl Cache {
    pub(super) fn resident(&self) -> bool {
        self.linked && !self.previous.is_empty() && self.next.is_empty()
    }

    pub(super) fn new() -> Self {
        Self {
            root: 0,
            linked: false,
            large_bytes: 0,
            pdes: StorageVec::new(),
            occupied: SlotMask::default(),
            previous: StorageVec::new(),
            next: StorageVec::new(),
        }
    }

    // visit() or Run::vram has already checked both complete extents.
    fn append(&mut self, run: Run) -> WalkResult {
        let page = run.page(run.va);
        if page.raw_compressed {
            if (run.va | run.len) & (LARGE - 1) != 0 {
                return Err(vm::Error::Address);
            }
            page.entry_for(vm::LeafSize::Big64K)?;
        } else {
            page.entry_for(vm::LeafSize::Small4K)?;
        }
        if let Some(last) = self.next.last_mut() {
            if run.va < last.end() {
                return Err(vm::Error::Overlap);
            }
            if run.va == last.end()
                && run.same_layout(*last)
                && run.physical == last.physical + last.len
            {
                last.len += run.len;
                return Ok(());
            }
        }
        #[cfg(not(test))]
        self.next
            .push(run, GFP_KERNEL_ACCOUNT)
            .map_err(|_| vm::Error::Bounds)?;
        #[cfg(test)]
        self.next.push(run);
        Ok(())
    }

    #[cfg(test)]
    fn switch(
        &mut self,
        tables: &mut impl vm::Tables,
        root: u64,
        install: bool,
        before_link: impl FnOnce(),
    ) -> WalkResult {
        self.transition(tables, root, install, false, before_link)
    }

    fn transition(
        &mut self,
        tables: &mut impl vm::Tables,
        root: u64,
        install: bool,
        reuse: bool,
        before_link: impl FnOnce(),
    ) -> WalkResult {
        if install == self.linked
            || (reuse && (!install || self.previous.is_empty() || !self.next.is_empty()))
            || root == 0
            || root & (PAGE - 1) != 0
            || root >= 1 << 40
            || (self.root != 0 && self.root != root)
        {
            return Err(vm::Error::Address);
        }
        if self.root == 0 {
            #[cfg(not(test))]
            self.pdes
                .resize(SLOTS, 0, GFP_KERNEL_ACCOUNT)
                .map_err(|_| vm::Error::Bounds)?;
            #[cfg(test)]
            self.pdes.resize(SLOTS, 0);
            self.root = root;
        }
        let pd2 = child(tables, root)?;
        let parents = [child(tables, pd2)?, child(tables, pd2 + 8)?];
        if pd2 == root
            || parents[0] == parents[1]
            || parents.contains(&root)
            || parents.contains(&pd2)
        {
            return Err(vm::Error::Overlap);
        }
        let entry = |slot: usize| parents[slot / 512] + (slot % 512) as u64 * 8;
        if reuse {
            // The file holds the original backing objects under its mapping
            // lock. Only reattach a detached, retired snapshot on this root.
            self.occupied.visit(|i| {
                if tables.read(entry(i))? != 0 {
                    return Err(vm::Error::Overlap);
                }
                Ok(())
            })?;
            before_link();
        } else if install {
            // Validate every incoming slot before editing any leaf. An
            // unexpected live subtree must not be silently adopted.
            let incoming = SlotMask::for_runs(&self.next)?;
            incoming.visit(|i| {
                if tables.read(entry(i))? != 0 {
                    return Err(vm::Error::Overlap);
                }
                Ok(())
            })?;
            let mut hidden = Detached {
                tables,
                parents,
                pdes: &mut self.pdes,
            };
            self.large_bytes = reconcile(&mut hidden, root, &self.previous, &self.next)?;
            before_link();
            core::mem::swap(&mut self.previous, &mut self.next);
            self.occupied = incoming;
            self.next.clear();
        }
        self.occupied.visit(|i| {
            let pde = self.pdes[i];
            if pde == 0 || (!install && tables.read(entry(i))? != pde) {
                return Err(vm::Error::Overlap);
            }
            tables.write(entry(i), if install { pde } else { 0 })
        })?;
        self.linked = install;
        Ok(())
    }
}

// Install only empty upper directories. Their coherent/volatile encoding
// matches the externally owned tree built by vm::build_reserved.
fn child(tables: &mut impl vm::Tables, addr: u64) -> WalkResult<u64> {
    let v = tables.read(addr)?;
    if v == 0 {
        let page = tables.allocate()?;
        if page == 0 || page & (PAGE - 1) != 0 || page >= 1 << 40 {
            return Err(vm::Error::Address);
        }
        tables.write(addr, (page >> 4) | 12)?;
        Ok(page)
    } else if v & 255 == 12 && v >> 36 == 0 && v >> 8 != 0 {
        Ok((v & !255) << 4)
    } else {
        Err(vm::Error::Address)
    }
}

// At most 1024 PD1 entries, even for thousands of discontiguous DMA runs.
// The mask belongs to the last reconciled snapshot. Reattach and detach
// still verify the actual parent entries on every use.
#[derive(Default)]
struct SlotMask([u64; SLOTS / 64]);

impl SlotMask {
    fn for_runs(runs: &[Run]) -> WalkResult<Self> {
        let mut mask = Self::default();
        let mut next = FIRST >> SHIFT;
        // append() established ordered, non-overlapping, nonempty extents.
        for run in runs {
            let last = (run.end() - 1) >> SHIFT;
            for i in next.max(run.va >> SHIFT)..=last {
                let word = mask.0.get_mut(i as usize / 64).ok_or(vm::Error::Address)?;
                *word |= 1 << (i % 64);
            }
            next = last + 1;
        }
        Ok(mask)
    }

    fn visit(&self, mut f: impl FnMut(usize) -> WalkResult) -> WalkResult {
        for (index, &word) in self.0.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                f(index * 64 + bits.trailing_zeros() as usize)?;
                bits &= bits - 1;
            }
        }
        Ok(())
    }
}

// The ordinary walker still checks all leaf transitions, allocations and
// directory ownership. Only client PD1 pointers live in detached storage.
struct Detached<'a, T> {
    tables: &'a mut T,
    parents: [u64; 2],
    pdes: &'a mut [u64],
}

impl<T> Detached<'_, T> {
    fn slot(&self, addr: u64) -> Option<usize> {
        if addr & 7 != 0 {
            return None;
        }
        let bank = self.parents.iter().position(|&p| p == addr & !(PAGE - 1))?;
        let i = bank * 512 + ((addr % PAGE) / 8) as usize;
        (i >= (FIRST >> SHIFT) as usize).then_some(i)
    }
}

impl<T: vm::Tables> vm::Tables for Detached<'_, T> {
    fn read(&self, addr: u64) -> WalkResult<u64> {
        match self.slot(addr) {
            Some(i) => Ok(self.pdes[i]),
            None => self.tables.read(addr),
        }
    }

    fn write(&mut self, addr: u64, value: u64) -> WalkResult {
        if let Some(i) = self.slot(addr) {
            self.pdes[i] = value;
            Ok(())
        } else {
            self.tables.write(addr, value)
        }
    }

    fn allocate(&mut self) -> WalkResult<u64> {
        self.tables.allocate()
    }
}

// Sweep the two sorted snapshots. Split at either end of overlapping
// runs, skipping unchanged extents in constant time regardless of size.
// PD0 has one pair of leaf pointers per 2 MiB. Keep a single granularity
// within each pair, even when several independent leases share the window.
const WINDOW: u64 = 2 << 20;
const LARGE: u64 = 64 << 10;
fn granularity(runs: &[Run], start: u64) -> vm::LeafSize {
    if !runs.is_empty()
        && runs.iter().all(|r| {
            let first = r.va.max(start);
            matches!(r.aperture, vm::Aperture::Vram)
                && (first | r.page(first).physical | r.end().min(start + WINDOW)) & (LARGE - 1) == 0
        })
    {
        vm::LeafSize::Big64K
    } else {
        vm::LeafSize::Small4K
    }
}

// Both leaf formats use a private zeroed 4 KiB allocation here. Reuse
// that page when the window changes size instead of leaking a directory
// on every split and rebind. The entire subtree is detached at this point.
fn repoint(tables: &mut impl vm::Tables, root: u64, va: u64, size: vm::LeafSize) -> WalkResult {
    let l3 = child(tables, root)?;
    let l2 = child(tables, l3 + ((va >> 38) & 511) * 8)?;
    let l1 = child(tables, l2 + ((va >> 29) & 511) * 8)?;
    let pair = l1 + ((va >> 21) & 255) * 16;
    let desired = pair + if size == vm::LeafSize::Small4K { 8 } else { 0 };
    let other = desired ^ 8;
    let raw = tables.read(other)?;
    if raw != 0 {
        let leaf = child(tables, other)?;
        if tables.read(desired)? != 0 || [root, l3, l2, l1].contains(&leaf) {
            return Err(vm::Error::Overlap);
        }
        for i in 0..512 {
            if tables.read(leaf + i * 8)? != 0 {
                return Err(vm::Error::Overlap);
            }
        }
        tables.write(other, 0)?;
        tables.write(desired, raw)?;
    }
    Ok(())
}

fn reconcile(
    tables: &mut impl vm::Tables,
    root: u64,
    mut old: &[Run],
    mut new: &[Run],
) -> WalkResult<u64> {
    let mut cursor = FIRST;
    let mut large_bytes = 0;
    while !old.is_empty() || !new.is_empty() {
        let first = |runs: &[Run]| runs.first().map_or(END, |r| r.va);
        let start = cursor.max(first(old).min(first(new)) & !(WINDOW - 1));
        let end = start + WINDOW;
        // Visit each run once instead of binary-searching the entire
        // remaining VA space twice for each PD0 entry. An unchanged run
        // can span many complete windows with no neighbouring mappings.
        if let (Some(x), Some(y)) = (old.first(), new.first()) {
            if x.va <= start
                && x.end() >= end
                && x.va == y.va
                && x.len == y.len
                && x.physical == y.physical
                && x.same_layout(*y)
            {
                cursor = x.end() & !(WINDOW - 1);
                if granularity(&new[..1], start) == vm::LeafSize::Big64K {
                    large_bytes += cursor - start;
                }
                if cursor == x.end() {
                    old = &old[1..];
                    new = &new[1..];
                }
                continue;
            }
        }
        let count = |runs: &[Run]| runs.iter().take_while(|r| r.va < end).count();
        let a = &old[..count(old)];
        let b = &new[..count(new)];
        let from = granularity(a, start);
        let to = granularity(b, start);
        if to == vm::LeafSize::Big64K {
            large_bytes += b
                .iter()
                .map(|r| r.end().min(end) - r.va.max(start))
                .sum::<u64>();
        }
        let edit = |tables: &mut _, size: vm::LeafSize, before: &[Run], after: &[Run]| {
            let mut batch = vm::LeafBatch::with_size(tables, root, size)?;
            edit_window(&mut batch, before, after, start, end, size.bytes())
        };
        if !a.is_empty() && from != to {
            edit(tables, from, a, &[])?;
        }
        if !b.is_empty() && (a.is_empty() || from != to) {
            repoint(tables, root, start, to)?;
            edit(tables, to, &[], b)?;
        } else if from == to {
            edit(tables, to, a, b)?;
        }
        old = &old[a.len() - usize::from(a.last().is_some_and(|r| r.end() > end))..];
        new = &new[b.len() - usize::from(b.last().is_some_and(|r| r.end() > end))..];
        cursor = end;
    }
    Ok(large_bytes)
}

fn edit_window(
    batch: &mut vm::LeafBatch<'_, impl vm::Tables>,
    mut old: &[Run],
    mut new: &[Run],
    mut va: u64,
    limit: u64,
    step: u64,
) -> WalkResult {
    while va < limit && (!old.is_empty() || !new.is_empty()) {
        // Most edits leave thousands of complete runs untouched. Skip
        // equal runs before computing the boundaries of partial overlaps.
        if let (Some(x), Some(y)) = (old.first(), new.first()) {
            if x.va == y.va && x.len == y.len && x.physical == y.physical && x.same_layout(*y) {
                va = x.end();
                old = &old[1..];
                new = &new[1..];
                continue;
            }
        }
        let start = |runs: &[Run]| runs.first().map_or(END, |r| r.va);
        va = va.max(start(old).min(start(new)));
        let active = |runs: &[Run]| runs.first().copied().filter(|r| r.va <= va);
        let a = active(old);
        let b = active(new);
        let end = a
            .map_or_else(|| start(old), Run::end)
            .min(b.map_or_else(|| start(new), Run::end))
            .min(limit);
        let unchanged = a
            .zip(b)
            .is_some_and(|(x, y)| x.same_layout(y) && x.page(va).physical == y.page(va).physical);
        if !unchanged {
            for addr in (va..end).step_by(step as usize) {
                batch.replace(addr, a.map(|r| r.page(addr)), b.map(|r| r.page(addr)))?;
            }
        }
        if a.is_some_and(|r| r.end() == end) {
            old = &old[1..];
        }
        if b.is_some_and(|r| r.end() == end) {
            new = &new[1..];
        }
        va = end;
    }
    Ok(())
}

#[cfg(not(test))]
pub(super) use linux::Tables;

#[cfg(not(test))]
mod linux {
    use super::*;
    use crate::{
        api::{DmaBacking, DmaRange, VramLease},
        driver::Bar1,
        gsp::local::BarPool,
        mm::GpuMm,
    };
    use kernel::{
        device,
        dma::Coherent,
        io::{io_read, io_write, Io},
        prelude::*,
        sync::{
            atomic::{Atomic, Relaxed},
            barrier::{mb, Full},
        },
    };

    // 2048 directory/table pages cover ~4 GiB of dense small-page BOs per
    // client (8 clients x 8 MiB = 64 MiB total BAR1 mirror, leaving 160 MiB
    // of BAR1 free for concurrent R615 and NVK workloads).
    const CHUNKS: usize = 8;
    type Storage<'dev> = Coherent<'dev, [u64]>;

    struct Mirror<'dev> {
        bar: Bar1<'dev>,
        offset: usize,
        lease: VramLease,
    }

    impl<'dev> Mirror<'dev> {
        fn new(bar: Bar1<'dev>, lease: VramLease) -> Result<Self> {
            let offset =
                usize::try_from(lease.bar_offset().ok_or(EINVAL)?).map_err(|_| EOVERFLOW)?;
            Ok(Self { bar, offset, lease })
        }

        fn initial(
            mm: &mut GpuMm<'_>,
            pool: &BarPool,
            bar: Bar1<'dev>,
            host: u64,
            image: &[u8],
        ) -> Result<Self> {
            // The private display CE is not running yet. This small, fixed
            // tree must be in FB before RM's one-time external PDB bind.
            let lease = VramLease::allocate_visible(pool, mm, image.len() as u64, |mm, lease| {
                let start = lease.bar_offset().ok_or(EINVAL)?;
                let expected =
                    publish_initial(image, host, lease.base(), lease.size(), |off, value| {
                        let pos = start.checked_add(off).ok_or(vm::Error::Bounds)?;
                        bar.try_write64(value, pos as usize)
                            .map_err(|_| vm::Error::Address)
                    })
                    .map_err(|_| EINVAL)?;
                mb(Full);
                // PRAMIN, independent of BAR1, also drains posted writes.
                if expected == 0 || mm.sample_vram(lease.base())? != expected {
                    return Err(EIO);
                }
                Ok(())
            })?;
            Self::new(bar, lease)
        }
    }

    pub(in super::super) struct Tables<'dev> {
        pdb: Pdb,
        initial_mirror: Option<Mirror<'dev>>,
        dynamic_mirror: Option<Mirror<'dev>>,
        initial: Storage<'dev>,
        chunks: KVec<Storage<'dev>>,
        // The enclosing queue mutex serializes all access to this cursor.
        used: Atomic<u32>,
    }

    struct Walk<'a, 'dev>(&'a Tables<'dev>);

    impl<'dev> Tables<'dev> {
        pub(in super::super) fn new(
            dev: &'dev device::Device<device::Bound>,
            ranges: &[vm::Mapping],
            mm: &mut GpuMm<'_>,
            local: Option<(&BarPool, Bar1<'dev>)>,
        ) -> Result<Self> {
            let reserved = [vm::Reservation {
                va: FIRST,
                bytes: END - FIRST,
            }];
            let size = vm::table_bytes_reserved(ranges, &reserved).map_err(|_| EINVAL)?;
            let initial = Coherent::<u64>::zeroed_slice(dev, size / 8, GFP_KERNEL)?;
            let mut bytes = KVVec::new();
            bytes.resize(size, 0, GFP_KERNEL)?;
            vm::build_reserved(&mut bytes, initial.dma_address(), ranges, &reserved)
                .map_err(|_| EINVAL)?;
            for (i, b) in bytes.chunks_exact(8).enumerate() {
                io_write!(initial, [try: i], u64::from_le_bytes(b.try_into().map_err(|_| EINVAL)?));
            }
            let mut chunks = KVec::with_capacity(CHUNKS, GFP_KERNEL)?;
            for _ in 0..CHUNKS {
                let part = Coherent::<u64>::zeroed_slice(dev, CHUNK as usize / 8, GFP_KERNEL)?;
                let addr = part.dma_address();
                if addr == 0 || addr & (PAGE - 1) != 0 || addr > (1 << 40) - CHUNK {
                    return Err(EINVAL);
                }
                chunks.push(part, GFP_KERNEL)?;
            }
            chunks.sort_unstable_by_key(|part| part.dma_address());
            let host = initial.dma_address();
            let initial_mirror = match local {
                Some((pool, bar)) => Some(Mirror::initial(mm, pool, bar, host, &bytes)?),
                None => None,
            };
            let pdb = Pdb::new(host, initial_mirror.as_ref().map(|m| m.lease.base()))
                .map_err(|_| EINVAL)?;
            mb(Full);
            Ok(Self {
                pdb,
                initial_mirror,
                dynamic_mirror: None,
                initial,
                chunks,
                used: Atomic::new(0),
            })
        }

        pub(in super::super) const MIRROR_BYTES: u64 = CHUNKS as u64 * CHUNK;

        pub(in super::super) fn enable_mirror(
            &mut self,
            bar: Bar1<'dev>,
            lease: VramLease,
        ) -> Result {
            if self.initial_mirror.is_none()
                || self.dynamic_mirror.is_some()
                || self.used.load(Relaxed) != 0
                || lease.size() != Self::MIRROR_BYTES
            {
                return Err(EINVAL);
            }
            self.dynamic_mirror = Some(Mirror::new(bar, lease)?);
            Ok(())
        }

        /// Re-populate the VRAM initial and dynamic page-table mirrors from CPU
        /// coherent backing after system suspend/resume (when VRAM may be lost).
        pub(in super::super) fn restore_mirrors(&self, mm: &mut GpuMm<'_>) -> Result {
            if let Some(ref m) = self.initial_mirror {
                let n = self.initial.size();
                let mut bytes = KVVec::new();
                bytes.resize(n, 0u8, GFP_KERNEL)?;
                for i in 0..(n / 8) {
                    let w: u64 = io_read!(self.initial, [try: i]);
                    bytes[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
                }
                let start = m.offset as u64;
                let expected = publish_initial(
                    &bytes,
                    self.initial.dma_address(),
                    m.lease.base(),
                    m.lease.size(),
                    |off, value| {
                        let pos = start.checked_add(off).ok_or(vm::Error::Bounds)?;
                        m.bar
                            .try_write64(value, pos as usize)
                            .map_err(|_| vm::Error::Address)
                    },
                )
                .map_err(|_| EINVAL)?;
                mb(Full);
                if expected == 0 || mm.sample_vram(m.lease.base())? != expected {
                    return Err(EIO);
                }
            }
            if let Some(ref d) = self.dynamic_mirror {
                let words = (d.lease.size() / 8) as usize;
                for i in 0..words {
                    d.bar.try_write64(0, d.offset + i * 8)?;
                }
                mb(Full);
            }
            Ok(())
        }

        pub(in super::super) fn directory(&self) -> (u64, u32) {
            (self.pdb.physical, self.pdb.flags)
        }

        fn edit(
            &self,
            mm: &mut GpuMm<'_>,
            f: impl FnOnce(&mut vm::LeafBatch<'_, Walk<'_, 'dev>>) -> WalkResult,
        ) -> Result {
            let root = self.initial.dma_address();
            let mut walk = Walk(self);
            let mut batch = vm::LeafBatch::with_size(&mut walk, root, vm::LeafSize::Small4K)
                .map_err(|_| EINVAL)?;
            f(&mut batch).map_err(|err| match err {
                vm::Error::Bounds => ENOSPC,
                _ => EIO,
            })?;
            mb(Full);
            mm.tlb().flush_external(self.pdb.flush)
        }

        pub(in super::super) fn map<'a>(
            &self,
            mm: &mut GpuMm<'_>,
            spans: impl ExactSizeIterator<Item = Result<DmaRange<'a>>>,
            install: bool,
            cache: &mut Cache,
        ) -> Result {
            let reuse = install && spans.len() == 0;
            if install {
                for s in spans {
                    let s = s?;
                    match &s.backing {
                        DmaBacking::System(table) => visit(
                            s.va,
                            s.offset,
                            s.bytes,
                            table.iter().map(|e| (e.dma_address(), e.dma_len())),
                            |va, dma, len| {
                                cache.append(Run {
                                    va,
                                    physical: dma,
                                    len,
                                    kind: s.kind,
                                    aperture: vm::Aperture::CoherentRam,
                                })
                            },
                        ),
                        DmaBacking::Vram(lease) => {
                            Run::vram(s.va, s.offset, s.bytes, s.kind, lease.base(), lease.size())
                                .and_then(|run| cache.append(run))
                        }
                    }
                    .map_err(|_| EINVAL)?;
                }
            }
            let root = self.initial.dma_address();
            cache
                .transition(&mut Walk(self), root, install, reuse, || mb(Full))
                .map_err(|err| match err {
                    vm::Error::Bounds => ENOSPC,
                    _ => EIO,
                })?;
            mb(Full);
            mm.tlb().flush_external(self.pdb.flush)
        }

        /// Map or unmap a pinned physical VRAM extent at a private kernel VA
        /// (used for S3 VRAM save/restore via the display CE).
        pub(in super::super) fn map_phys_vram(
            &self,
            mm: &mut GpuMm<'_>,
            va: u64,
            phys_base: u64,
            bytes: u64,
            install: bool,
            cache: &mut Cache,
        ) -> Result {
            if install {
                Run::vram(va, 0, bytes, 0, phys_base, bytes)
                    .and_then(|run| cache.append(run))
                    .map_err(|_| EINVAL)?;
            }
            let root = self.initial.dma_address();
            cache
                .transition(&mut Walk(self), root, install, false, || mb(Full))
                .map_err(|err| match err {
                    vm::Error::Bounds => ENOSPC,
                    _ => EIO,
                })?;
            mb(Full);
            mm.tlb().flush_external(self.pdb.flush)
        }

        // The low windows of the synchronous GEM_COPY path share the same
        // table owner and flush protocol but are never valid VM_BIND ranges.
        pub(in super::super) fn update(
            &self,
            mm: &mut GpuMm<'_>,
            pairs: impl Iterator<Item = (u64, u64)>,
            install: bool,
        ) -> Result {
            use super::super::direct::{DST, SRC};
            self.edit(mm, |batch| {
                for (va, dma) in pairs {
                    if ![SRC, DST]
                        .iter()
                        .any(|&base| (base..base + 33 * PAGE).contains(&va))
                    {
                        return Err(vm::Error::Address);
                    }
                    replace(batch, va, dma, 0, install)?;
                }
                Ok(())
            })
        }
    }

    impl<'dev> Walk<'_, 'dev> {
        fn word(
            &self,
            addr: u64,
        ) -> WalkResult<(&Storage<'dev>, usize, Option<(&Mirror<'dev>, u64)>)> {
            let initial = &self.0.initial;
            if let Some(off) = addr.checked_sub(initial.dma_address()) {
                if off < initial.size() as u64 && off & 7 == 0 {
                    return Ok((
                        initial,
                        (off / 8) as usize,
                        self.0.initial_mirror.as_ref().map(|m| (m, off)),
                    ));
                }
            }
            let (n, i) = locate(
                &self.0.chunks,
                |c| c.dma_address(),
                self.0.used.load(Relaxed),
                addr,
            )?;
            let off = n as u64 * CHUNK + (i * 8) as u64;
            Ok((
                &self.0.chunks[n],
                i,
                self.0.dynamic_mirror.as_ref().map(|m| (m, off)),
            ))
        }
    }

    impl vm::Tables for Walk<'_, '_> {
        fn read(&self, addr: u64) -> WalkResult<u64> {
            let (part, i, _) = self.word(addr)?;
            (|| -> Result<u64> { Ok(io_read!(part, [try: i])) })().map_err(|_| vm::Error::Address)
        }

        fn write(&mut self, addr: u64, value: u64) -> WalkResult {
            let (part, i, mirror) = self.word(addr)?;
            if let Some((m, off)) = mirror {
                let wire = local_pde(value, |child| {
                    let (target, rel) = self.word(child)?.2.ok_or(vm::Error::Bounds)?;
                    target
                        .lease
                        .base()
                        .checked_add(rel)
                        .ok_or(vm::Error::Bounds)
                })?;
                let pos = m
                    .offset
                    .checked_add(off as usize)
                    .ok_or(vm::Error::Bounds)?;
                m.bar
                    .try_write64(wire, pos)
                    .map_err(|_| vm::Error::Address)?;
            }
            (|| -> Result {
                io_write!(part, [try: i], value);
                Ok(())
            })()
            .map_err(|_| vm::Error::Address)
        }

        fn allocate(&mut self) -> WalkResult<u64> {
            if self.0.initial_mirror.is_some() && self.0.dynamic_mirror.is_none() {
                return Err(vm::Error::Bounds);
            }
            let n = self.0.used.load(Relaxed);
            let off = u64::from(n) * PAGE;
            let part = self
                .0
                .chunks
                .get((off / CHUNK) as usize)
                .ok_or(vm::Error::Bounds)?;
            self.0.used.store(n + 1, Relaxed);
            Ok(part.dma_address() + off % CHUNK)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_both_ends_and_crosses_segments() {
        let mut runs = Vec::new();
        visit(
            FIRST,
            3 * PAGE,
            4 * PAGE,
            [(0x1000, 8192), (0x60000, 12288), (0x10000, 16384)].into_iter(),
            |va, dma, bytes| {
                runs.push((va, dma, bytes));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            runs,
            [(FIRST, 0x61000, 8192), (FIRST + 8192, 0x10000, 8192)]
        );
    }

    #[test]
    fn enforces_client_window_and_dma_limits() {
        let last = (1 << 40) - PAGE;
        let ok = |va, off, bytes, dma, n| {
            visit(va, off, bytes, core::iter::once((dma, n)), |_, _, _| Ok(())).is_ok()
        };
        assert!(ok(END - PAGE, 0, PAGE, last, 4096));
        assert!(!ok(FIRST - PAGE, 0, PAGE, last, 4096));
        assert!(!ok(END, 0, PAGE, last, 4096));
        assert!(!ok(END - PAGE, 0, PAGE * 2, 4096, 8192));
        assert!(!ok(FIRST, u64::MAX - PAGE + 1, PAGE, last, 4096));
        assert!(!ok(FIRST, PAGE, PAGE, last, 4096));
        assert!(!ok(FIRST, 0, PAGE, 0, 4096));
        assert!(!ok(FIRST, 0, 0, last, 4096));
        assert!(!ok(FIRST, 0, PAGE * 2, last, 8192));
        assert!(!ok(FIRST + 1, 0, PAGE, last, 4096));
        assert!(!ok(FIRST, 1, PAGE, last, 4096));
        assert!(!ok(FIRST, 0, PAGE - 1, last, 4096));
        assert!(!ok(FIRST, 0, PAGE, last - 1, 4096));
        assert!(!ok(FIRST, 0, PAGE, last, 4097));
    }

    #[test]
    fn bind_and_flush_select_the_same_aperture() {
        let host = 0xff_2345_6000;
        let local = 0x1f_1234_5000;
        let display = Pdb::new(host, None).unwrap();
        assert_eq!((display.physical, display.flags), (host, 9));
        assert_eq!(display.flush, [0xff23_4562, 0, 0x8000_00c1]);
        let graphics = Pdb::new(host, Some(local)).unwrap();
        assert_eq!((graphics.physical, graphics.flags), (local, 8));
        assert_eq!(graphics.flush, [0x1f12_3450, 0, 0x8000_00c1]);
        for bad in [0, PAGE - 1, 1 << 37, u64::MAX] {
            assert!(Pdb::new(host, Some(bad)).is_err());
        }
    }

    #[test]
    fn vram_table_links_only_target_owned_pages_without_rewriting_leaves() {
        let chunks = [3 * CHUNK, 9 * CHUNK];
        let base = 1 << 32;
        let to_vram = |entry| {
            local_pde(entry, |addr| {
                let (n, word) = locate(&chunks, |&c| c, 258, addr)?;
                Ok(base + n as u64 * CHUNK + word as u64 * 8)
            })
        };
        for (dma, off) in [
            (chunks[0], 0),
            (chunks[0] + CHUNK - PAGE, CHUNK - PAGE),
            (chunks[1], CHUNK),
            (chunks[1] + PAGE, CHUNK + PAGE),
        ] {
            let wire = to_vram((dma >> 4) | 12).unwrap();
            assert_eq!(vm::vram_directory(wire, 1 << 37), Ok(Some(base + off)));
        }
        for word in [0, 1, 7, 0x20000000d, 0x700000000000001] {
            assert_eq!(to_vram(word), Ok(word));
        }
        for bad in [
            2,
            12,
            0x100c,
            (chunks[0] >> 4) | (1 << 36) | 12,
            ((chunks[1] + 2 * PAGE) >> 4) | 12,
        ] {
            assert!(to_vram(bad).is_err());
        }
        for invalid in [0, 1, PAGE + 1, 1 << 37] {
            assert!(local_pde(0x100c, |_| Ok(invalid)).is_err());
        }
    }

    #[test]
    fn initial_mirror_rejects_directory_references_into_padding() {
        let mut bytes = vec![0; PAGE as usize];
        let host = 3 * PAGE;
        let rounded = 16 * PAGE;
        for bad in [host - PAGE, host, host + PAGE, host + rounded] {
            bytes[..8].copy_from_slice(&((bad >> 4) | 12).to_le_bytes());
            assert!(publish_initial(&bytes, host, CHUNK, rounded, |_, _| panic!()).is_err());
        }
    }

    #[test]
    fn discontiguous_tables_only_admit_allocated_pages() {
        let chunks = [CHUNK, 3 * CHUNK, 6 * CHUNK];
        let word = |addr| locate(&chunks, |&b| b, 257, addr);
        assert_eq!(word(2 * CHUNK - 8), Ok((0, CHUNK as usize / 8 - 1)));
        assert_eq!(word(3 * CHUNK + PAGE - 8), Ok((1, 511)));
        for bad in [
            0,
            CHUNK + 1,
            2 * CHUNK,
            3 * CHUNK + PAGE,
            6 * CHUNK,
            u64::MAX,
        ] {
            assert!(word(bad).is_err());
        }
    }

    struct Mock(Vec<u64>, usize);
    impl vm::Tables for Mock {
        fn read(&self, addr: u64) -> WalkResult<u64> {
            self.0
                .get((addr / 8) as usize)
                .copied()
                .ok_or(vm::Error::Address)
        }
        fn write(&mut self, addr: u64, value: u64) -> WalkResult {
            self.1 += 1;
            self.0[(addr / 8) as usize] = value;
            Ok(())
        }
        fn allocate(&mut self) -> WalkResult<u64> {
            let n = self.0.len();
            self.0.resize(n + 512, 0);
            Ok((n * 8) as u64)
        }
    }

    #[test]
    fn removes_only_matching_leaves_and_reuses_all_directories() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut edit = |dma, install| -> WalkResult<usize> {
            let mut batch = vm::LeafBatch::with_size(&mut tables, PAGE, vm::LeafSize::Small4K)?;
            // Cross a 2 MiB boundary, then address another upper-level directory.
            for (i, va) in [FIRST + (1 << 21) - PAGE, FIRST + (1 << 21), END - PAGE]
                .into_iter()
                .enumerate()
            {
                replace(&mut batch, va, dma + i as u64 * PAGE, 0, install)?;
            }
            Ok(tables.0.len())
        };
        let pages = edit(0x200000, true).unwrap();
        assert_eq!(edit(0x500000, true), Err(vm::Error::Overlap));
        assert_eq!(edit(0x500000, false), Err(vm::Error::Overlap));
        assert_eq!(edit(0x200000, false), Ok(pages));
        assert_eq!(edit(0x500000, true), Ok(pages));
        assert_eq!(edit(0x500000, false), Ok(pages));
    }
    fn run(va: u64, dma: u64, len: u64, kind: u8) -> Run {
        Run {
            va,
            physical: dma,
            len,
            kind,
            aperture: vm::Aperture::CoherentRam,
        }
    }

    fn lookup(tables: &mut Mock, va: u64) -> u64 {
        vm::lookup_leaf(tables, PAGE, va)
            .unwrap()
            .map_or(0, |at| tables.0[(at / 8) as usize])
    }

    #[test]
    fn vram_walk_keeps_initial_and_dynamic_tables_across_rebind_and_reuse() {
        const ROOT: u64 = 0x1_8000_0000;
        const DYNAMIC: u64 = 0x1_0000_0000;
        let fixed = [vm::Mapping {
            va: vm::VA_BASE,
            physical: 0x60_0000,
            bytes: PAGE,
            aperture: vm::Aperture::CoherentRam,
        }];
        let mut bytes = vec![0; vm::table_bytes(&fixed).unwrap()];
        vm::build(&mut bytes, PAGE, &fixed).unwrap();
        let size = bytes.len() as u64;
        let mut initial = vec![u64::MAX; 8192];
        let first = publish_initial(&bytes, PAGE, ROOT, 65536, |off, word| {
            initial[(off / 8) as usize] = word;
            Ok(())
        })
        .unwrap();
        assert_eq!(first, ((ROOT + PAGE) >> 4) | 2);
        assert!(initial[bytes.len() / 8..].iter().all(|&x| x == 0));

        let mut cpu = Mock(vec![0; 512], 0);
        cpu.0.extend(
            bytes
                .chunks_exact(8)
                .map(|w| u64::from_le_bytes(w.try_into().unwrap())),
        );
        // Resolve shadow table addresses to two disjoint physical leases.
        let physical = |child: u64| {
            let off = child - PAGE;
            Ok(if off < size {
                ROOT + off
            } else {
                DYNAMIC + off - size
            })
        };
        let mut cache = Cache::new();
        let low_copy = 0x300000;
        for dma in [0x100000, 0x900000] {
            for va in [FIRST, 1 << 38] {
                cache.append(run(va, dma, PAGE, 2)).unwrap();
            }
            for (install, reuse) in [(true, false), (false, false), (true, true), (false, false)] {
                replace(
                    &mut vm::LeafBatch::new(&mut cpu, PAGE).unwrap(),
                    low_copy,
                    dma,
                    0,
                    install,
                )
                .unwrap();
                cache
                    .transition(&mut cpu, PAGE, install, reuse, || ())
                    .unwrap();
                let mut device = initial.clone();
                let mut dynamic = Vec::new();
                for (i, &entry) in cpu.0[512..].iter().enumerate() {
                    let wire = local_pde(entry, physical).unwrap();
                    if i * 8 < bytes.len() {
                        if bytes[i * 8..i * 8 + 8] == entry.to_le_bytes() {
                            assert_eq!(device[i], wire);
                        }
                        device[i] = wire;
                    } else {
                        dynamic.push(wire);
                    }
                }
                let read = |addr: u64| {
                    if addr >= ROOT {
                        device[((addr - ROOT) / 8) as usize]
                    } else {
                        dynamic[((addr - DYNAMIC) / 8) as usize]
                    }
                };
                for va in [vm::VA_BASE, low_copy, FIRST, 1 << 38] {
                    let mut table = Some(ROOT);
                    for (shift, mask, step, half) in [
                        (47, 3, 8, 0),
                        (38, 511, 8, 0),
                        (29, 511, 8, 0),
                        (21, 255, 16, 8),
                    ] {
                        let Some(p) = table else { break };
                        table = vm::vram_directory(
                            read(p + ((va >> shift) & mask) * step + half),
                            1 << 37,
                        )
                        .unwrap();
                    }
                    let actual = table.map_or(0, |p| read(p + ((va >> 12) & 511) * 8));
                    assert_eq!(actual, lookup(&mut cpu, va));
                    assert_eq!(actual != 0, install || va == vm::VA_BASE);
                }
            }
        }
    }

    #[test]
    fn lease_bounds_are_checked_before_adding_offsets() {
        let valid = |va, offset, len, base, size| Run::vram(va, offset, len, 0, base, size).is_ok();
        let top = 1 << 37;
        assert!(valid(END - PAGE, PAGE, PAGE, top - 2 * PAGE, 2 * PAGE));
        assert!(valid(FIRST, 0, 1 << 32, PAGE, 1 << 32));
        for (va, offset, len, base, size) in [
            (FIRST, 0, PAGE, 0, PAGE),
            (FIRST, 0, PAGE, PAGE + 1, PAGE),
            (FIRST, 0, PAGE, PAGE, PAGE + 1),
            (FIRST, 0, 0, PAGE, PAGE),
            (FIRST, PAGE, PAGE, PAGE, PAGE),
            (FIRST, PAGE - 1, PAGE, PAGE, 2 * PAGE),
            (FIRST, 0, PAGE, top - PAGE, 2 * PAGE),
            (FIRST, 0, PAGE, u64::MAX - PAGE + 1, PAGE),
            (FIRST, u64::MAX - PAGE + 1, PAGE, PAGE, PAGE),
            (FIRST - PAGE, 0, PAGE, PAGE, PAGE),
            (END - PAGE, 0, 2 * PAGE, PAGE, 2 * PAGE),
        ] {
            assert!(!valid(va, offset, len, base, size));
        }
    }

    #[test]
    fn equal_addresses_in_system_and_vram_produce_distinct_leaves() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let base = 0x200000;
        let system = run(FIRST, base, PAGE, 0);
        let local = Run::vram(FIRST, 0, PAGE, 0, base, 2 * PAGE).unwrap();
        for (r, flags) in [(system, 13), (local, 1), (system, 13)] {
            cache.append(r).unwrap();
            cache
                .append(Run::vram(FIRST + PAGE, PAGE, PAGE, 0, base, 2 * PAGE).unwrap())
                .unwrap();
            assert_eq!(cache.next.len(), if flags == 1 { 1 } else { 2 });
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            assert_eq!(lookup(&mut tables, FIRST), (base >> 4) | flags);
            assert_eq!(lookup(&mut tables, FIRST + PAGE), ((base + PAGE) >> 4) | 1);
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        }
    }

    #[test]
    fn resident_reuse_leaves_the_tree_unchanged_until_detach() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        assert!(!cache.resident());
        cache.append(run(FIRST, 0x200000, PAGE, 0)).unwrap();
        assert!(!cache.resident());
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        let writes = tables.1;
        for _ in 0..4 {
            assert!(cache.resident());
            assert_eq!(lookup(&mut tables, FIRST), (0x200000 >> 4) | 13);
            assert_eq!(tables.1, writes);
        }
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        assert!(!cache.resident());
        assert_eq!(vm::lookup_leaf(&mut tables, PAGE, FIRST), Ok(None));
    }

    #[test]
    fn reuse_requires_a_retired_snapshot_without_pending_edits() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let reuse = |c: &mut Cache, t: &mut Mock| c.transition(t, PAGE, true, true, || ());
        assert!(reuse(&mut cache, &mut tables).is_err());
        cache.append(run(FIRST, 0x200000, PAGE, 0)).unwrap();
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        assert!(reuse(&mut cache, &mut tables).is_err());
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        assert_eq!(vm::lookup_leaf(&mut tables, PAGE, FIRST), Ok(None));
        let writes = tables.1;
        reuse(&mut cache, &mut tables).unwrap();
        assert_eq!(tables.1 - writes, 1);
        assert_eq!(lookup(&mut tables, FIRST), (0x200000 >> 4) | 13);
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        cache.append(run(FIRST, 0x300000, PAGE, 0)).unwrap();
        assert!(reuse(&mut cache, &mut tables).is_err());
    }

    #[test]
    fn reuse_tracks_only_occupied_slots_across_banks_and_replacement() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let span = 1u64 << SHIFT;
        let runs = [
            run(FIRST, PAGE, PAGE, 0),
            run(FIRST + 2 * PAGE, PAGE, PAGE, 0),
            run(64 * span - PAGE, PAGE, 2 * PAGE, 0),
            run(512 * span - PAGE, PAGE, 2 * PAGE, 0),
            run(END - PAGE, PAGE, PAGE, 0),
        ];
        for (incoming, expected) in [
            (&runs[..], &[8, 63, 64, 511, 512, 1023][..]),
            (&runs[2..3], &[63, 64][..]),
        ] {
            for &r in incoming {
                cache.append(r).unwrap();
            }
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            let mut active = Vec::new();
            cache
                .occupied
                .visit(|index| {
                    active.push(index);
                    Ok(())
                })
                .unwrap();
            assert_eq!(active, expected);
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            let before = tables.1;
            cache
                .transition(&mut tables, PAGE, true, true, || ())
                .unwrap();
            for r in runs {
                for va in [r.va, r.end() - PAGE] {
                    let present = expected.contains(&((va >> SHIFT) as usize));
                    assert_eq!(lookup(&mut tables, va) != 0, present);
                }
            }
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            assert_eq!(tables.1 - before, 2 * expected.len());
        }
        // A stale or foreign PDE must still prevent reattachment.
        let pd2 = child(&mut tables, PAGE).unwrap();
        let lower = child(&mut tables, pd2).unwrap();
        tables.0[(lower / 8) as usize + 64] = 12;
        assert_eq!(
            cache.transition(&mut tables, PAGE, true, true, || panic!()),
            Err(vm::Error::Overlap)
        );
        assert!(!cache.linked);
    }

    #[test]
    fn vram_aliases_keep_independent_kinds_and_lifetimes() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let alias = FIRST + (1 << SHIFT);
        let base = 0x100000;
        let a = Run::vram(FIRST, PAGE, PAGE, 0, base, 2 * PAGE).unwrap();
        let b = Run::vram(alias, PAGE, PAGE, 6, base, 2 * PAGE).unwrap();
        cache.append(a).unwrap();
        cache.append(b).unwrap();
        let raw = ((base + PAGE) >> 4) | 1;
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        assert_eq!(lookup(&mut tables, FIRST), raw);
        assert_eq!(lookup(&mut tables, alias), raw | (6 << 56));
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        cache.append(b).unwrap();
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        assert_eq!(vm::lookup_leaf(&mut tables, PAGE, FIRST), Ok(None));
        assert_eq!(lookup(&mut tables, alias), raw | (6 << 56));
    }

    #[test]
    fn dedicated_raw_images_keep_kind_and_physical_tags_across_reuse() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let base = 0x900000;
        for kind in [8, 10, 11, 12, 13, 14] {
            let r = Run::vram(FIRST, 0, WINDOW + LARGE, kind, base, 2 * WINDOW).unwrap();
            assert!(cache.append(Run { len: PAGE, ..r }).is_err());
            for _ in 0..2 {
                cache.append(r).unwrap();
                cache.switch(&mut tables, PAGE, true, || ()).unwrap();
                assert_eq!(cache.large_bytes, WINDOW + LARGE);
                let at = vm::walk_leaf_sized(
                    &mut tables,
                    PAGE,
                    FIRST + WINDOW,
                    false,
                    vm::LeafSize::Big64K,
                )
                .unwrap();
                assert_eq!(
                    vm::Tables::read(&tables, at.unwrap()).unwrap(),
                    (u64::from(kind) << 56) | (1 << 36) | ((base + WINDOW) >> 4) | 1
                );
                cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            }
        }
    }

    #[test]
    fn large_leaves_survive_reuse_and_demote_on_a_partial_alias_without_leaking() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let base = 0x900000;
        let large = Run::vram(FIRST, 0, WINDOW + LARGE, 6, base, 2 * WINDOW).unwrap();
        let mut cap = None;
        for _ in 0..3 {
            cache.append(large).unwrap();
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            assert_eq!(cache.large_bytes, WINDOW + LARGE);
            let at = vm::walk_leaf_sized(
                &mut tables,
                PAGE,
                FIRST + WINDOW,
                false,
                vm::LeafSize::Big64K,
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                tables.0[(at / 8) as usize],
                ((base + WINDOW) >> 4) | 1 | (6 << 56)
            );
            assert_eq!(tables.0[(at / 8) as usize + 1], 0);
            assert_eq!(tables.0.len(), *cap.get_or_insert(tables.0.len()));
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            cache.append(large).unwrap();
            cache
                .append(run(FIRST + WINDOW + LARGE, PAGE, PAGE, 0))
                .unwrap();
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            assert_eq!(cache.large_bytes, WINDOW);
            assert_eq!(
                lookup(&mut tables, FIRST + WINDOW + LARGE),
                (PAGE >> 4) | 13
            );
            assert_eq!(
                lookup(&mut tables, FIRST + WINDOW + PAGE),
                ((base + WINDOW + PAGE) >> 4) | 1 | (6 << 56)
            );
            assert_eq!(tables.0.len(), cap.unwrap());
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        }
    }

    #[test]
    fn matching_runs_do_not_hide_layout_changes_or_a_split() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let at = |i| FIRST + i * PAGE;
        let mut next = [run(FIRST, PAGE, PAGE, 0); 6];
        for (i, r) in next.iter_mut().enumerate() {
            *r = run(at(i as u64 * 4), PAGE * (8 + 4 * i as u64), 3 * PAGE, 0);
            cache.append(*r).unwrap();
        }
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        next[1].kind = 6;
        next[2].aperture = vm::Aperture::Vram;
        next[3].len = PAGE;
        next[5].physical += PAGE;
        for r in next {
            cache.append(r).unwrap();
        }
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        for r in next {
            assert_eq!(lookup(&mut tables, r.va), r.page(r.va).entry().unwrap());
        }
        assert_eq!(lookup(&mut tables, at(13)), 0);
        assert_eq!(lookup(&mut tables, at(14)), 0);
    }

    #[test]
    fn unchanged_snapshot_only_toggles_the_used_directory_entries() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let lower = FIRST - PAGE;
        replace(
            &mut vm::LeafBatch::new(&mut tables, PAGE).unwrap(),
            lower,
            PAGE,
            0,
            true,
        )
        .unwrap();
        let low_entry = lookup(&mut tables, lower);
        let runs = [
            run(FIRST, 0x100000, 4 << 20, 2),
            run((1 << 38) - PAGE, PAGE, 2 * PAGE, 0),
            run(END - PAGE, 0x8000, PAGE, 6),
        ];
        for i in 0..2 {
            for r in runs {
                cache.append(r).unwrap();
            }
            let start = tables.1;
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            if i == 1 {
                assert_eq!(tables.1 - start, 4);
            }
            assert!(cache.switch(&mut tables, PAGE, true, || ()).is_err());
            for r in runs {
                for va in [r.va, r.end() - PAGE] {
                    assert_eq!(lookup(&mut tables, va), r.page(va).entry().unwrap());
                }
            }
            let start = tables.1;
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            assert_eq!(tables.1 - start, 4);
            for r in runs {
                assert_eq!(vm::lookup_leaf(&mut tables, PAGE, r.va).unwrap(), None);
                assert_eq!(
                    vm::lookup_leaf(&mut tables, PAGE, r.end() - PAGE).unwrap(),
                    None
                );
            }
            assert_eq!(lookup(&mut tables, lower), low_entry);
        }
    }

    #[test]
    fn next_owner_gets_exactly_its_mappings_including_gaps_and_kinds() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        let mut seed = 41u32;
        for generation in 0..80 {
            let mut expected = [0; 64];
            for (i, pte) in expected.iter_mut().enumerate() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let va = FIRST + i as u64 * PAGE;
                if seed >> 28 <= 4 || generation == 25 {
                    continue;
                }
                let dma = (i as u64 + 1 + u64::from(seed >> 30 == 2)) * PAGE;
                let r = run(va, dma, PAGE, u8::from(seed >> 30 == 3));
                cache.append(r).unwrap();
                *pte = r.page(va).entry().unwrap();
            }
            cache.switch(&mut tables, PAGE, true, || ()).unwrap();
            for (i, &pte) in expected.iter().enumerate() {
                assert_eq!(lookup(&mut tables, FIRST + i as u64 * PAGE), pte);
            }
            cache.switch(&mut tables, PAGE, false, || ()).unwrap();
            assert_eq!(vm::lookup_leaf(&mut tables, PAGE, FIRST).unwrap(), None);
        }
    }

    #[test]
    fn failed_replacement_never_links_the_incomplete_tree() {
        let mut tables = Mock(vec![0; 1024], 0);
        let mut cache = Cache::new();
        cache.append(run(FIRST, PAGE, PAGE, 0)).unwrap();
        cache.append(run(FIRST + PAGE, 2 * PAGE, PAGE, 0)).unwrap();
        assert_eq!(cache.next.len(), 1);
        assert!(cache.append(run(FIRST, PAGE, PAGE, 1)).is_err());
        assert!(cache.append(run(FIRST + PAGE * 2, PAGE, PAGE, 7)).is_err());
        cache.switch(&mut tables, PAGE, true, || ()).unwrap();
        let bad = vm::lookup_leaf(&mut tables, PAGE, FIRST + PAGE)
            .unwrap()
            .unwrap();
        cache.switch(&mut tables, PAGE, false, || ()).unwrap();
        tables.0[(bad / 8) as usize] ^= 1 << 56;
        cache.append(run(FIRST, 4 * PAGE, 2 * PAGE, 1)).unwrap();
        cache.append(run(END - PAGE, PAGE, PAGE, 0)).unwrap();
        let previous_mask = cache.occupied.0;
        assert!(cache
            .switch(&mut tables, 2 * PAGE, true, || panic!())
            .is_err());
        assert_eq!(
            cache.switch(&mut tables, PAGE, true, || panic!()),
            Err(vm::Error::Overlap)
        );
        assert_eq!(vm::lookup_leaf(&mut tables, PAGE, FIRST).unwrap(), None);
        assert_eq!(cache.occupied.0, previous_mask);
    }
}
