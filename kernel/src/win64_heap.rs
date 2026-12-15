//! Win64 process heap. DerpL owns the directory, extent leases and slot
//! transitions. Rust owns mappings, placement hints and requested lengths.
//! Never follow a guest TEB or payload link, even when freeing remotely.

extern crate alloc;

use crate::derpl_bridge as wh;
use alloc::vec::Vec;
use core::ptr;

pub(crate) const NUM_CLASSES: usize = 32;
pub(crate) const CLASS_SIZES: [usize; NUM_CLASSES] = [
    16, 32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 512, 640, 768, 1024, 1280,
    1536, 2048, 3072, 4096, 6144, 8192, 12288, 16384, 32768, 65536, 131072, 262144, 524288,
];
const CLASS_16K: usize = 26;
pub(crate) const MAX_SLAB_PAYLOAD: usize = CLASS_SIZES[NUM_CLASSES - 1]; // 512 KiB

const CHUNK_SHIFT: u32 = 21;
const CHUNK_BYTES: usize = 1 << CHUNK_SHIFT; // 2 MiB
#[cfg(not(test))]
const CHUNK_PAGES: u64 = (CHUNK_BYTES / 4096) as u64; // 512
const SUBPAGE_SHIFT: u32 = 14;
const SUBPAGE_BYTES: usize = 1 << SUBPAGE_SHIFT; // 16 KiB
const SUBPAGES_PER_CHUNK: usize = CHUNK_BYTES / SUBPAGE_BYTES; // 128
const TEB_SLICE_BYTES: usize = 256 * 1024; // 256 KiB per-thread slice out of 2 MiB chunk

const MAX_ACTIVE_CHUNKS: usize = 1024;
const SLICE_PAGES: usize = TEB_SLICE_BYTES / SUBPAGE_BYTES;
const SLICES: usize = CHUNK_BYTES / TEB_SLICE_BYTES;

#[repr(C)]
pub(crate) struct TebCache {
    pub free_heads: [u64; NUM_CLASSES],
    pub bump_cur: u64,
    pub bump_end: u64,
}

#[cfg(not(test))]
const _: () = {
    assert!(NUM_CLASSES == aluminos_win64::teb::TEB_HEAP_CLASSES);
    assert!(
        core::mem::size_of::<TebCache>()
            == core::mem::size_of::<aluminos_win64::teb::TebHeapCache>()
    );
    assert!(
        core::mem::align_of::<TebCache>()
            == core::mem::align_of::<aluminos_win64::teb::TebHeapCache>()
    );
};

#[inline]
pub(crate) fn class_for_size(size: usize) -> Option<usize> {
    let class = wh::wh_size_class(size as u64);
    (class < NUM_CLASSES).then_some(class)
}

#[inline]
const fn align_for_class(class: usize) -> usize {
    if class <= CLASS_16K {
        SUBPAGE_BYTES
    } else {
        let sz = CLASS_SIZES[class];
        if sz < 65536 { sz } else { 65536 }
    }
}

#[inline]
const fn need_bytes_for_class(class: usize) -> usize {
    if class <= CLASS_16K {
        SUBPAGE_BYTES
    } else {
        CLASS_SIZES[class]
    }
}

// A slot word is either its live requested length, or a tagged index into
// this page's quarantined slots. The vector length is the fresh cursor.
// Only a successful DerpL transition can publish a slot in either direction.
const FREE: u32 = 1 << 31;
const END: u32 = FREE - 1;

#[derive(Default)]
struct Page {
    id: u64,
    class: usize,
    slots: Vec<u32>,
    free: u32,
}

fn capacity(class: usize) -> usize {
    (SUBPAGE_BYTES / CLASS_SIZES[class]).max(1)
}

impl Page {
    fn available(&self) -> bool {
        self.id != 0 && (self.free != END || self.slots.len() < capacity(self.class))
    }

    fn allocate(&mut self, head: u64, size: usize) -> Option<u64> {
        let index = if self.free == END {
            self.slots.len()
        } else {
            self.free as usize
        };
        if index >= capacity(self.class) {
            return None;
        }
        let addr = head + (index * CLASS_SIZES[self.class]) as u64;
        if self.free != END {
            let link = *self.slots.get(index)?;
            if link & FREE == 0 {
                return None;
            }
            // Detach before recycling. A rejected candidate is never retried.
            self.free = link & !FREE;
            if !wh::wh_slot_recycle(self.id, addr) {
                return None;
            }
        }
        if !wh::wh_slot_alloc(self.id, addr).ok {
            return None;
        }
        if index == self.slots.len() {
            self.slots.push(size as u32); // reserved before claiming this page
        } else {
            self.slots[index] = size as u32;
        }
        Some(addr)
    }
}

struct Chunk {
    #[cfg(not(test))]
    mapping: crate::arch::memory::owned::OwnedMapping,
    base: u64,
    id: u64,
    pages: Vec<Page>,
    // Placement hints only. DerpL must accept every extent, including
    // previously skipped alignment gaps, before any cursor can advance.
    occupied: u128,
    owners: [u64; SLICES],
    partial: [u8; NUM_CLASSES],
}

fn extent_mask(class: usize, start: usize) -> u128 {
    let span = need_bytes_for_class(class) / SUBPAGE_BYTES;
    ((1u128 << span) - 1) << start
}

impl Chunk {
    fn head(&self, index: usize) -> u64 {
        self.base + (index * SUBPAGE_BYTES) as u64
    }

    // Favor the calling thread's 256 KiB slice. Slices confer no authority:
    // a free suffix can be used by another thread or a spanning allocation.
    // Alignment padding remains unclaimed and reusable, including as class 26.
    fn placement(&self, teb: u64, class: usize) -> Option<usize> {
        if self.occupied == u128::MAX {
            return None;
        }
        let span = need_bytes_for_class(class) / SUBPAGE_BYTES;
        let step = align_for_class(class) / SUBPAGE_BYTES;
        let fits = |&i: &usize| self.occupied & extent_mask(class, i) == 0;
        if span <= SLICE_PAGES && teb != 0 {
            for owner in [teb, 0] {
                for (i, &key) in self.owners.iter().enumerate() {
                    if key == owner {
                        let start = i * SLICE_PAGES;
                        if let Some(at) = (start..=start + SLICE_PAGES - span)
                            .step_by(step)
                            .find(fits)
                        {
                            return Some(at);
                        }
                    }
                }
            }
        }
        (0..=SUBPAGES_PER_CHUNK - span).step_by(step).find(fits)
    }

    fn claim(&mut self, index: usize, teb: u64, class: usize, spare: &mut Vec<u32>) -> Option<()> {
        let head = self.head(index);
        let page = &mut self.pages[index];
        if page.slots.capacity() < capacity(class) {
            if spare.capacity() < capacity(class) {
                return None;
            }
            core::mem::swap(&mut page.slots, spare);
        }
        let id = wh::wh_subpage_claim(self.id, head, class);
        if id == 0 {
            return None;
        }
        page.id = id;
        page.class = class;
        page.free = END;
        page.slots.clear();
        self.occupied |= extent_mask(class, index);
        self.owners[index / SLICE_PAGES] = teb;
        self.partial[class] += 1;
        Some(())
    }

    fn allocate(&mut self, index: usize, size: usize) -> Option<u64> {
        let head = self.head(index);
        let page = &mut self.pages[index];
        let result = page.allocate(head, size);
        if !page.available() {
            self.partial[page.class] -= 1;
        }
        result
    }

    fn free(&mut self, loc: Location, addr: u64) -> bool {
        let head = self.head(loc.page);
        let page = &mut self.pages[loc.page];
        let update = wh::wh_slot_free(page.id, addr);
        if !update.ok {
            return false;
        }
        let class = page.class;
        if update.subpage_empty {
            // Invalidate all cached candidates before consuming the lease.
            if page.available() {
                self.partial[class] -= 1;
            }
            let id = core::mem::take(&mut page.id);
            page.slots.clear();
            page.free = END;
            if wh::wh_subpage_release(id, head) {
                self.occupied &= !extent_mask(class, loc.page);
            }
        } else {
            if !page.available() {
                self.partial[class] += 1;
            }
            page.slots[loc.slot] = FREE | page.free;
            page.free = loc.slot as u32;
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Location {
    chunk: usize,
    page: usize,
    slot: usize,
    requested: usize,
    capacity: usize,
}

struct Arena {
    epoch: u64,
    // Monotonic chunk leases allow binary search without a second directory.
    chunks: Vec<Chunk>,
}

impl Arena {
    const fn new() -> Self {
        Self {
            epoch: 0,
            chunks: Vec::new(),
        }
    }

    fn register(&mut self, mut chunk: Chunk, owners: &mut Vec<Chunk>) -> Result<(), Chunk> {
        if self.chunks.capacity() == 0 {
            core::mem::swap(&mut self.chunks, owners);
        }
        if self.chunks.len() >= MAX_ACTIVE_CHUNKS || self.chunks.len() == self.chunks.capacity() {
            return Err(chunk);
        }
        let id = wh::wh_chunk_register(self.epoch, chunk.base);
        if id == 0 {
            return Err(chunk);
        }
        chunk.id = id;
        self.chunks.push(chunk);
        Ok(())
    }

    fn chunk_index(&self, addr: u64) -> Option<usize> {
        let id = wh::wh_chunk_lookup(addr);
        self.chunks.binary_search_by_key(&id, |c| c.id).ok()
    }

    fn locate(&self, addr: u64) -> Option<Location> {
        let p = wh::wh_validate_ptr(addr);
        if !p.valid {
            return None;
        }
        let chunk = self.chunk_index(addr)?;
        let owner = &self.chunks[chunk];
        let page = ((addr - p.chunk_base) >> SUBPAGE_SHIFT) as usize;
        let head = owner.pages.get(page)?;
        if owner.base != p.chunk_base
            || head.id == 0
            || head.class != p.size_class
            || CLASS_SIZES[head.class] != p.slot_size as usize
        {
            return None;
        }
        let requested = *head.slots.get(p.slot_index)? as usize;
        (requested <= p.slot_size as usize).then_some(Location {
            chunk,
            page,
            slot: p.slot_index,
            requested,
            capacity: p.slot_size as usize,
        })
    }

    fn range(&self, addr: u64, len: usize) -> Option<()> {
        if !wh::wh_contains_range(self.epoch, addr, len as u64) {
            return None;
        }
        // The ABI admits interior bytes up to class capacity. Recover the
        // containing head (at most 32 pages) and exclude requested-size slack.
        let chunk = &self.chunks[self.chunk_index(addr)?];
        let at = ((addr - chunk.base) >> SUBPAGE_SHIFT) as usize;
        let first = at.saturating_sub(MAX_SLAB_PAYLOAD / SUBPAGE_BYTES - 1);
        let index = (first..=at).rev().find(|&i| chunk.pages[i].id != 0)?;
        let width = CLASS_SIZES[chunk.pages[index].class];
        let offset = (addr - chunk.head(index)) as usize % width;
        let loc = self.locate(addr - offset as u64)?;
        (offset.checked_add(len)? <= loc.requested).then_some(())
    }

    fn allocate(
        &mut self,
        teb: u64,
        size: usize,
        class: usize,
        spare: &mut Vec<u32>,
    ) -> Option<u64> {
        if let Some(chunk) = self.chunks.iter_mut().rev().find(|c| c.partial[class] != 0) {
            let i = chunk
                .pages
                .iter()
                .position(|p| p.class == class && p.available())?;
            return chunk.allocate(i, size);
        }
        for chunk in self.chunks.iter_mut().rev() {
            if let Some(i) = chunk.placement(teb, class) {
                chunk.claim(i, teb, class, spare)?;
                return chunk.allocate(i, size);
            }
        }
        None
    }

    fn free(&mut self, addr: u64) -> bool {
        let Some(loc) = self.locate(addr) else {
            return false;
        };
        #[cfg(not(test))]
        if crate::win64_multiprocess::pipe_range_pinned(addr, loc.capacity) {
            return false;
        }
        self.chunks[loc.chunk].free(loc, addr)
    }

    fn realloc(
        &mut self,
        teb: u64,
        addr: u64,
        size: usize,
        zero: bool,
        in_place: bool,
    ) -> Option<u64> {
        let loc = self.locate(addr)?;
        #[cfg(not(test))]
        if crate::win64_multiprocess::pipe_range_pinned(addr, loc.capacity) {
            return None;
        }
        let size = size.max(1);
        let dest = if size <= loc.capacity {
            self.chunks[loc.chunk].pages[loc.page].slots[loc.slot] = size as u32;
            addr
        } else {
            if in_place {
                return None;
            }
            self.allocate(teb, size, class_for_size(size)?, &mut Vec::new())?
        };
        // SAFETY: the arena lock pins both live leases and mappings. A moved
        // allocation is disjoint and the copy never includes class padding.
        unsafe {
            if dest != addr {
                ptr::copy_nonoverlapping(addr as *const u8, dest as *mut u8, loc.requested);
            }
            if zero && size > loc.requested {
                ptr::write_bytes(
                    (dest as *mut u8).add(loc.requested),
                    0,
                    size - loc.requested,
                );
            }
        }
        if dest != addr && !self.chunks[loc.chunk].free(loc, addr) {
            self.free(dest);
            return None;
        }
        Some(dest)
    }

    fn flush(&mut self, teb: u64) {
        for chunk in &mut self.chunks {
            for owner in &mut chunk.owners {
                if *owner == teb {
                    *owner = 0;
                }
            }
        }
    }

    fn retire_idle(&mut self) -> Option<Chunk> {
        let i = self.chunks.iter().rposition(|c| c.occupied == 0)?;
        let chunk = &self.chunks[i];
        if !wh::wh_chunk_retire(chunk.id, chunk.base) {
            return None;
        }
        Some(self.chunks.remove(i))
    }

    fn reset(&mut self) -> Option<Vec<Chunk>> {
        if !wh::wh_reset_process(self.epoch) {
            return None;
        }
        self.epoch += 1;
        Some(core::mem::take(&mut self.chunks))
    }

    fn alloc_zeroed_if(
        &mut self,
        teb: u64,
        size: usize,
        class: usize,
        zero: bool,
        spare: &mut Vec<u32>,
    ) -> Option<u64> {
        let size = size.max(1);
        let addr = self.allocate(teb, size, class, spare)?;
        if zero {
            // SAFETY: allocation holds the mapping and the exclusive live slot
            // under the arena lock. A reclaimed extent can contain old bytes.
            unsafe { ptr::write_bytes(addr as *mut u8, 0, size) };
        }
        Some(addr)
    }

    fn consistent(&self) -> bool {
        for chunk in &self.chunks {
            if wh::wh_chunk_lookup(chunk.base) != chunk.id {
                return false;
            }
            let mut occupied = 0u128;
            let mut partial = [0u8; NUM_CLASSES];
            for (index, page) in chunk.pages.iter().enumerate() {
                if page.id == 0 {
                    continue;
                }
                if page.class >= NUM_CLASSES || page.slots.len() > capacity(page.class) {
                    return false;
                }
                let mask = extent_mask(page.class, index);
                if occupied & mask != 0 {
                    return false;
                }
                occupied |= mask;
                partial[page.class] += u8::from(page.available());
                let mut free = page.free;
                let mut remaining = page.slots.len();
                while free != END {
                    let Some(&next) = page.slots.get(free as usize) else {
                        return false;
                    };
                    if remaining == 0 || next & FREE == 0 {
                        return false;
                    }
                    remaining -= 1;
                    free = next & !FREE;
                }
                for (i, &length) in page.slots.iter().enumerate() {
                    let addr = chunk.head(index) + (i * CLASS_SIZES[page.class]) as u64;
                    if length & FREE != 0 {
                        if wh::wh_validate_ptr(addr).valid {
                            return false;
                        }
                    } else {
                        if remaining == 0 || length == 0 || self.locate(addr).is_none() {
                            return false;
                        }
                        remaining -= 1;
                    }
                }
                if remaining != 0 {
                    return false;
                }
            }
            if occupied != chunk.occupied || partial != chunk.partial {
                return false;
            }
        }
        true
    }
}

#[cfg(not(test))]
static STATE: spin::Mutex<Arena> = spin::Mutex::new(Arena::new());
#[cfg(test)]
static STATE: std::sync::Mutex<Arena> = std::sync::Mutex::new(Arena::new());

// Allocation-free critical sections serialize all producers with reset. The
// guest GS base can still be active here. Map, unmap and grow vectors outside.
fn with_arena<T>(epoch: u64, f: impl FnOnce(&mut Arena) -> Option<T>) -> Option<T> {
    #[cfg(not(test))]
    return crate::arch::runtime::with_local_interrupts_masked(|| {
        let mut arena = STATE.lock();
        if arena.epoch != epoch {
            return None;
        }
        f(&mut arena)
    });
    #[cfg(test)]
    {
        let mut arena = STATE.lock().unwrap();
        if arena.epoch != epoch {
            return None;
        }
        f(&mut arena)
    }
}

pub(crate) fn alloc_teb_fast(teb_va: u64, size: usize, zero: bool) -> Option<u64> {
    if teb_va == 0 {
        return None;
    }
    let epoch = wh::wh_generation();
    let class = class_for_size(size)?;
    with_arena(epoch, |a| {
        a.alloc_zeroed_if(teb_va, size, class, zero, &mut Vec::new())
    })
}

pub(crate) fn realloc_teb_fast(
    teb_va: u64,
    old_ptr: u64,
    new_size: usize,
    zero: bool,
) -> Option<u64> {
    if teb_va == 0 {
        return None;
    }
    with_arena(wh::wh_generation(), |a| {
        a.realloc(teb_va, old_ptr, new_size, zero, false)
    })
}

#[cfg(not(test))]
pub(crate) fn alloc_with_teb(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    teb_va: u64,
    size: usize,
    zero: bool,
) -> Option<u64> {
    let epoch = wh::wh_generation();
    let class = class_for_size(size)?;
    let mut spare = Vec::new();
    spare.try_reserve_exact(capacity(class)).ok()?;
    let (result, reserve_owners) = with_arena(epoch, |a| {
        let result = a.alloc_zeroed_if(teb_va, size, class, zero, &mut spare);
        if result.is_none()
            && (a.chunks.len() >= MAX_ACTIVE_CHUNKS
                || a.chunks
                    .iter()
                    .any(|c| c.placement(teb_va, class).is_some()))
        {
            return None;
        }
        Some((result, a.chunks.capacity() == 0))
    })?;
    if result.is_some() {
        return result;
    }

    // Frames::allocate guarantees zero-filled pages. Prepare every fallible
    // owner allocation before mapping or publishing anything in the directory.
    let mut owners = Vec::new();
    if reserve_owners {
        owners.try_reserve_exact(MAX_ACTIVE_CHUNKS).ok()?;
    }
    let mut pages = Vec::new();
    pages.try_reserve_exact(SUBPAGES_PER_CHUNK).ok()?;
    pages.resize_with(SUBPAGES_PER_CHUNK, Page::default);
    let phys = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address();
    if mapping.bytes() != CHUNK_BYTES as u64 || base & (CHUNK_BYTES as u64 - 1) != 0 {
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let mut pending = Some(Chunk {
        mapping,
        base,
        id: 0,
        pages,
        occupied: 0,
        owners: [0; SLICES],
        partial: [0; NUM_CLASSES],
    });
    let result = with_arena(epoch, |a| {
        // Another refiller can have published a suitable mapping meanwhile.
        if let Some(addr) = a.alloc_zeroed_if(teb_va, size, class, zero, &mut spare) {
            return Some(addr);
        }
        if let Err(chunk) = a.register(pending.take()?, &mut owners) {
            pending = Some(chunk);
            return None;
        }
        a.alloc_zeroed_if(teb_va, size, class, zero, &mut spare)
    });
    if let Some(chunk) = pending {
        let _ = host.unmap_owned(chunk.mapping);
    }
    result
}

pub(crate) fn free_teb_fast(_teb_va: u64, ptr_val: u64) -> bool {
    with_arena(wh::wh_generation(), |a| Some(a.free(ptr_val))).unwrap_or(false)
}

#[cfg(not(test))]
pub(crate) fn flush_teb(teb_va: u64) {
    if teb_va == 0 {
        return;
    }
    let epoch = wh::wh_generation();
    with_arena(epoch, |a| Some(a.flush(teb_va)));
    if let Some((host, _)) = crate::win64_runtime::isolated_host() {
        for _ in 0..MAX_ACTIVE_CHUNKS {
            let Some(chunk) = with_arena(epoch, Arena::retire_idle) else {
                break;
            };
            let _ = host.unmap_owned(chunk.mapping);
        }
    }
}

pub(crate) fn size(ptr_val: u64) -> Option<usize> {
    with_arena(wh::wh_generation(), |a| Some(a.locate(ptr_val)?.requested))
}

pub(crate) fn contains_range(addr: u64, len: usize) -> bool {
    with_arena(wh::wh_generation(), |a| a.range(addr, len)).is_some()
}

pub(crate) fn try_realloc_in_place(ptr_val: u64, new_size: usize, zero: bool) -> Option<u64> {
    with_arena(wh::wh_generation(), |a| {
        a.realloc(0, ptr_val, new_size, zero, true)
    })
}

/// Slab portion of HeapValidate. The runtime exposes one process heap and
/// must separately validate blocks in its other allocation backends.
#[cfg(not(test))]
#[allow(dead_code)]
pub(crate) fn validate(heap: u64, mem: u64) -> bool {
    if heap != crate::win64_runtime::cp2077::process_heap() {
        return false;
    }
    with_arena(wh::wh_generation(), |a| {
        Some(if mem == 0 {
            a.consistent()
        } else {
            a.locate(mem).is_some()
        })
    })
    .unwrap_or(false)
}

/// Called after workers and outstanding I/O have quiesced. A stale reset
/// cannot detach mappings and a stale refill cannot join the next process.
#[cfg(not(test))]
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    if let Some(chunks) = with_arena(wh::wh_generation(), Arena::reset) {
        for chunk in chunks {
            let _ = host.unmap_owned(chunk.mapping);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The linked DerpL registry is process-global. Keep backing alive until
    // reset has consumed the leases, even in tests that retire and reuse a VA.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn chunk(base: u64) -> Chunk {
        Chunk {
            base,
            id: 0,
            pages: (0..SUBPAGES_PER_CHUNK).map(|_| Page::default()).collect(),
            occupied: 0,
            owners: [0; SLICES],
            partial: [0; NUM_CLASSES],
        }
    }

    fn fixture(test: impl FnOnce(u64, &mut [u8])) {
        let _guard = SERIAL.lock().unwrap();
        let mut backing = alloc::vec![0u8; 2 * CHUNK_BYTES];
        let raw = backing.as_mut_ptr() as usize;
        let base = raw.next_multiple_of(CHUNK_BYTES);
        let epoch = wh::wh_generation();
        with_arena(epoch, |a| {
            a.register(chunk(base as u64), &mut Vec::with_capacity(2))
                .ok()
        })
        .unwrap();
        test(base as u64, &mut backing[base - raw..][..CHUNK_BYTES]);
        with_arena(wh::wh_generation(), |a| {
            assert!(a.consistent());
            a.reset()
        })
        .unwrap();
    }

    fn alloc(size: usize) -> u64 {
        let class = class_for_size(size).unwrap();
        let mut spare = Vec::with_capacity(capacity(class));
        with_arena(wh::wh_generation(), |a| {
            a.alloc_zeroed_if(1, size, class, false, &mut spare)
        })
        .unwrap()
    }

    #[test]
    fn class_for_size_exact_all_32_classes() {
        for size in 0..=MAX_SLAB_PAYLOAD {
            assert_eq!(
                class_for_size(size),
                Some(CLASS_SIZES.partition_point(|&v| v < size))
            );
        }
        assert_eq!(class_for_size(MAX_SLAB_PAYLOAD + 1), None);
        assert_eq!(class_for_size(usize::MAX), None);
    }

    #[test]
    fn exact_starts_and_ranges_across_classes() {
        fixture(|base, _| {
            assert!(!contains_range(base, 1));
            assert_eq!(size(0), None);
            assert!(!free_teb_fast(0, base));
            assert!(!contains_range(u64::MAX, 2));
            for (class, &bytes) in CLASS_SIZES.iter().enumerate() {
                let ptr = alloc(bytes);
                assert_eq!(ptr % align_for_class(class) as u64, 0);
                assert_eq!(size(ptr), Some(bytes));
                assert!(!contains_range(ptr, 0));
                assert!(contains_range(ptr + 1, bytes - 1));
                assert!(!contains_range(ptr + 1, bytes));
                assert_eq!(size(ptr + 1), None);
                for offset in (SUBPAGE_BYTES..bytes).step_by(SUBPAGE_BYTES) {
                    let interior = ptr + offset as u64;
                    assert!(contains_range(interior, bytes - offset));
                    assert_eq!(size(interior), None);
                    assert_eq!(realloc_teb_fast(1, interior, 1, false), None);
                    assert!(!free_teb_fast(1, interior));
                }
            }
            assert_eq!(alloc_teb_fast(1, MAX_SLAB_PAYLOAD + 1, true), None);
        });
    }

    #[test]
    fn remote_free_rejects_duplicate_stride_tail_and_forged_links() {
        fixture(|base, data| {
            let first = alloc(40);
            let second = alloc(48);
            assert_eq!(first, base);
            assert_eq!(second, first + 48);
            assert!(contains_range(first + 16, 24));
            assert!(!contains_range(first + 16, 25));
            assert!(!contains_range(first + 40, 1));
            for miss in [
                first + 16,
                first + 32,
                first + 96,
                first + 341 * 48,
                base - 16,
            ] {
                assert_eq!(size(miss), None);
                assert_eq!(try_realloc_in_place(miss, 8, false), None);
                assert!(!free_teb_fast(1, miss));
            }
            assert!(!contains_range(first + 47, 2));
            let winners = std::thread::scope(|s| {
                let a = s.spawn(|| free_teb_fast(2, first));
                let b = s.spawn(|| free_teb_fast(3, first));
                usize::from(a.join().unwrap()) + usize::from(b.join().unwrap())
            });
            assert_eq!(winners, 1);
            assert!(!free_teb_fast(4, first));
            assert_eq!(size(first), None);
            assert!(!contains_range(first, 1));
            data[..48].fill(0xff);
            let teb = TebCache {
                free_heads: [u64::MAX; NUM_CLASSES],
                bump_cur: 1,
                bump_end: u64::MAX,
            };
            let forged = core::ptr::from_ref(&teb) as u64;
            assert_eq!(alloc_teb_fast(forged, 41, true), Some(first));
            assert_eq!(&data[..41], &[0; 41]);
            assert_eq!(alloc_teb_fast(forged, 41, false), Some(first + 96));
            assert_eq!(size(second), Some(48));
            with_arena(wh::wh_generation(), |a| Some(a.flush(1))).unwrap();
            assert!(free_teb_fast(0, second));
        });
    }

    #[test]
    fn realloc_uses_requested_length_and_pins_both_slots() {
        fixture(|base, data| {
            let ptr = alloc(40);
            data[..48].fill(0xcc);
            assert_eq!(size(ptr), Some(40));
            assert_eq!(try_realloc_in_place(ptr, 20, false), Some(ptr));
            assert_eq!(try_realloc_in_place(ptr, 45, true), Some(ptr));
            assert_eq!(&data[20..45], &[0; 25]);
            assert_eq!(try_realloc_in_place(ptr, 49, false), None);
            assert_eq!(realloc_teb_fast(1, ptr, MAX_SLAB_PAYLOAD + 1, true), None);
            assert_eq!(size(ptr), Some(45));
            let _other = alloc(80);
            let fresh = alloc(80);
            let offset = (fresh - base) as usize;
            data[offset..offset + 80].fill(0xdd);
            assert!(free_teb_fast(2, fresh));
            assert_eq!(realloc_teb_fast(1, ptr, 79, true), Some(fresh));
            assert_eq!(&data[offset..offset + 20], &[0xcc; 20]);
            assert_eq!(&data[offset + 20..offset + 79], &[0; 59]);
            assert_eq!(data[offset + 79], 0xdd);
            assert_eq!(size(ptr), None);
            assert_eq!(size(fresh), Some(79));
            assert!(!free_teb_fast(1, ptr));
        });
    }

    #[test]
    fn release_retire_reset_and_stale_refill() {
        fixture(|base, _| {
            let epoch = wh::wh_generation();
            let addr = alloc(16);
            let old_page = with_arena(epoch, |a| {
                assert!(a.register(chunk(base), &mut Vec::new()).is_err());
                assert!(a.retire_idle().is_none());
                Some(a.chunks[0].pages[0].id)
            })
            .unwrap();
            assert!(free_teb_fast(1, addr));
            assert!(!wh::wh_slot_alloc(old_page, addr).ok);
            assert_eq!(alloc(65536), addr);
            assert!(free_teb_fast(1, addr));
            let old = with_arena(epoch, Arena::retire_idle).unwrap();
            assert_eq!(wh::wh_chunk_lookup(base), 0);
            with_arena(epoch, |a| a.register(old, &mut Vec::new()).ok()).unwrap();
            assert_eq!(alloc(32), addr);
            with_arena(epoch, Arena::reset).unwrap();
            assert_eq!(size(addr), None);
            assert_eq!(with_arena(epoch, |_| Some(())), None);
            assert!(!wh::wh_reset_process(epoch));
            with_arena(epoch + 1, |a| {
                a.register(chunk(base), &mut Vec::with_capacity(1)).ok()
            })
            .unwrap();
            assert_eq!(alloc(32), addr);
            assert!(!wh::wh_slot_free(old_page, addr).ok);
            assert_eq!(size(addr), Some(32));
        });
    }

    #[test]
    fn full_page_recycle_and_heap_wide_validation() {
        fixture(|base, _| {
            for i in 0..341 {
                assert_eq!(alloc(48), base + i * 48);
            }
            assert_eq!(alloc(48), base + SUBPAGE_BYTES as u64);
            for i in [3, 92, 340] {
                assert!(free_teb_fast(2, base + i * 48));
            }
            with_arena(wh::wh_generation(), |a| {
                assert!(a.consistent());
                let saved = a.chunks[0].pages[0].slots[340];
                a.chunks[0].pages[0].slots[340] = FREE | 340;
                assert!(!a.consistent());
                a.chunks[0].pages[0].slots[340] = saved;
                Some(())
            })
            .unwrap();
            // The newer page remains eligible, but the first page's freed
            // candidates must all be recycled before returning fresh slots.
            for i in [340, 92, 3] {
                assert_eq!(alloc_teb_fast(4, 48, false), Some(base + i * 48));
            }
        });
    }

    #[test]
    fn directory_rejection_does_not_publish_owner() {
        fixture(|base, _| {
            let epoch = wh::wh_generation();
            for i in 1..MAX_ACTIVE_CHUNKS {
                assert_ne!(wh::wh_chunk_register(epoch, (i * CHUNK_BYTES) as u64), 0);
            }
            let extra = (MAX_ACTIVE_CHUNKS * CHUNK_BYTES) as u64;
            with_arena(epoch, |a| {
                assert!(a.register(chunk(extra), &mut Vec::new()).is_err());
                assert_eq!(a.chunks.len(), 1);
                assert_eq!(wh::wh_chunk_lookup(extra), 0);
                Some(())
            })
            .unwrap();
            assert_eq!(alloc(0), base);
            assert_eq!(size(base), Some(1));
        });
    }
}
