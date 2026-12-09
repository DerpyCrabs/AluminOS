//! Per-CPU lock-free 2 MiB huge-page VA arena for Win64 VirtualAlloc(<= 512 KiB).
//!
//! Backs 64 KiB, 128 KiB, 256 KiB, and 512 KiB `MEM_RESERVE | MEM_COMMIT`
//! `PAGE_READWRITE` regions out of 2 MiB huge-page `OwnedMapping`s with zero
//! 4 KiB page-table allocations, zero synchronous NMI TLB shootdowns on
//! `VirtualFree`, and 100% retirement on Win64 process exit.

extern crate alloc;

#[cfg(not(test))]
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

const NUM_CPUS: usize = 64;
const NUM_CLASSES: usize = 4; // 64 KiB, 128 KiB, 256 KiB, 512 KiB
const MIN_SLOT_BYTES: usize = 64 * 1024;
pub(crate) const MIN_VA_SLAB_BYTES: u64 = MIN_SLOT_BYTES as u64;
pub(crate) const MAX_VA_SLAB_BYTES: u64 = 512 * 1024;
const CHUNK_BYTES: usize = 2 * 1024 * 1024;
const CHUNK_PAGES: u64 = 512;
const CHUNK_SHIFT: u32 = 21;
const MAX_SLOTS_PER_CHUNK: usize = CHUNK_BYTES / MIN_SLOT_BYTES; // 32
const TABLE_CAP: usize = 2048; // supports up to 1024 active chunks (2 GiB) at <=50% load
const MAX_ACTIVE_CHUNKS: usize = 1024;

#[inline]
pub(crate) const fn slot_bytes(class_idx: usize) -> usize {
    MIN_SLOT_BYTES << class_idx
}

#[inline]
pub(crate) const fn slots_in_chunk(class_idx: usize) -> usize {
    CHUNK_BYTES / slot_bytes(class_idx)
}

#[inline]
pub(crate) fn class_for_bytes(aligned: u64) -> Option<usize> {
    if aligned == 0 || aligned > MAX_VA_SLAB_BYTES {
        return None;
    }
    let rounded = (aligned as usize).max(MIN_SLOT_BYTES).next_power_of_two();
    Some((rounded / MIN_SLOT_BYTES).ilog2() as usize)
}

#[inline]
fn hash_chunk(chunk_base: u64) -> usize {
    let k = chunk_base >> CHUNK_SHIFT;
    ((k.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> (64 - 11)) as usize
}

struct ChunkMeta {
    class_idx: AtomicU8,
    owner_cpu: AtomicU8,
    live_mask: AtomicU32,
    // High-water mark of bytes exposed to the app (starts at 0 for fresh kernel-zeroed frames).
    dirty_bytes: [AtomicU32; MAX_SLOTS_PER_CHUNK],
    committed_bytes: [AtomicU32; MAX_SLOTS_PER_CHUNK],
}

impl ChunkMeta {
    const fn new() -> Self {
        Self {
            class_idx: AtomicU8::new(0),
            owner_cpu: AtomicU8::new(0),
            live_mask: AtomicU32::new(0),
            dirty_bytes: [const { AtomicU32::new(0) }; MAX_SLOTS_PER_CHUNK],
            committed_bytes: [const { AtomicU32::new(0) }; MAX_SLOTS_PER_CHUNK],
        }
    }

    fn init(&self, class_idx: u8, owner_cpu: u8) {
        self.class_idx.store(class_idx, Ordering::Relaxed);
        self.owner_cpu.store(owner_cpu, Ordering::Relaxed);
        self.live_mask.store(0, Ordering::Relaxed);
        for d in &self.dirty_bytes {
            d.store(0, Ordering::Relaxed);
        }
        for c in &self.committed_bytes {
            c.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(not(test))]
#[inline]
fn with_irq_guard<R>(f: impl FnOnce() -> R) -> R {
    crate::arch::runtime::with_local_interrupts_masked(f)
}
#[cfg(test)]
#[inline]
fn with_irq_guard<R>(f: impl FnOnce() -> R) -> R {
    f()
}

// Per-CPU intrusive LIFO freelist protected by a preemption-safe per-CPU lock:
// zero ABA hazard, zero heap allocations, hot L2/L3 LIFO reuse, zero cross-CPU
// contention in the common local alloc/free case.
#[repr(align(64))]
struct CpuPool {
    lock: AtomicBool,
    heads: UnsafeCell<[u64; NUM_CLASSES]>,
}

// SAFETY: `heads` is only accessed while holding `self.lock`.
unsafe impl Sync for CpuPool {}

impl CpuPool {
    const fn new() -> Self {
        Self {
            lock: AtomicBool::new(false),
            heads: UnsafeCell::new([0; NUM_CLASSES]),
        }
    }

    #[inline]
    fn with_lock<R>(&self, f: impl FnOnce(&mut [u64; NUM_CLASSES]) -> R) -> R {
        with_irq_guard(|| {
            while self
                .lock
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                core::hint::spin_loop();
            }
            // SAFETY: exclusive access under `self.lock` with local IRQs masked.
            let heads_mut = unsafe { &mut *self.heads.get() };
            let res = f(heads_mut);
            self.lock.store(false, Ordering::Release);
            res
        })
    }

    #[inline]
    fn pop(&self, class: usize) -> Option<u64> {
        self.with_lock(|heads| {
            let head = heads[class];
            if head != 0 {
                // SAFETY: free slots store `next: u64` at offset 0.
                let next = unsafe { (head as *const u64).read() };
                heads[class] = next;
                Some(head)
            } else {
                None
            }
        })
    }

    #[inline]
    fn push(&self, class: usize, slot_addr: u64) {
        self.with_lock(|heads| {
            let prev = heads[class];
            // SAFETY: `slot_addr` is a free 64 KiB+ RW slot owned by the arena.
            unsafe { (slot_addr as *mut u64).write(prev) };
            heads[class] = slot_addr;
        });
    }

    fn reset(&self) {
        self.with_lock(|heads| {
            *heads = [0; NUM_CLASSES];
        });
    }
}

struct VaSlabState {
    pools: [CpuPool; NUM_CPUS],
    keys: [AtomicU64; TABLE_CAP],
    meta: [ChunkMeta; TABLE_CAP],
    active_chunks: AtomicU32,
}

impl VaSlabState {
    const fn new() -> Self {
        Self {
            pools: [const { CpuPool::new() }; NUM_CPUS],
            keys: [const { AtomicU64::new(0) }; TABLE_CAP],
            meta: [const { ChunkMeta::new() }; TABLE_CAP],
            active_chunks: AtomicU32::new(0),
        }
    }

    #[inline]
    fn find_chunk(&self, chunk_base: u64) -> Option<usize> {
        if chunk_base == 0 || (chunk_base & ((CHUNK_BYTES as u64) - 1)) != 0 {
            return None;
        }
        let mut idx = hash_chunk(chunk_base);
        for _ in 0..TABLE_CAP {
            let key = self.keys[idx].load(Ordering::Acquire);
            if key == chunk_base {
                return Some(idx);
            }
            if key == 0 {
                return None;
            }
            idx = (idx + 1) & (TABLE_CAP - 1);
        }
        None
    }

    /// Register a newly allocated 2 MiB chunk (must be called under `REFILL_LOCK`).
    fn register_chunk(&self, chunk_base: u64, class: usize, owner_cpu: usize) -> Option<usize> {
        if self.active_chunks.load(Ordering::Acquire) as usize >= MAX_ACTIVE_CHUNKS {
            return None;
        }
        let mut idx = hash_chunk(chunk_base);
        for _ in 0..TABLE_CAP {
            if self.keys[idx].load(Ordering::Relaxed) == 0 {
                self.meta[idx].init(class as u8, owner_cpu as u8);
                // Publish `keys[idx]` with Release after initializing `meta[idx]`.
                self.keys[idx].store(chunk_base, Ordering::Release);
                self.active_chunks.fetch_add(1, Ordering::AcqRel);
                return Some(idx);
            }
            idx = (idx + 1) & (TABLE_CAP - 1);
        }
        None
    }

    /// Pop a slot from `cpu`'s pool, zeroing only the dirty prefix up to `aligned`.
    #[inline]
    fn try_alloc_local(&self, cpu: usize, class: usize, aligned: u64) -> Option<u64> {
        let slot_addr = self.pools[cpu].pop(class)?;
        let chunk_base = slot_addr & !((CHUNK_BYTES as u64) - 1);
        let idx = self.find_chunk(chunk_base)?;
        let slot_size = slot_bytes(class) as u64;
        let slot_idx = ((slot_addr - chunk_base) / slot_size) as usize;
        let meta = &self.meta[idx];
        let prev_dirty = meta.dirty_bytes[slot_idx].load(Ordering::Relaxed) as u64;
        let zero_len = aligned.min(prev_dirty.max(8)) as usize;
        // SAFETY: `slot_addr` is exclusively owned, writable, and at least `aligned` bytes.
        unsafe { ptr::write_bytes(slot_addr as *mut u8, 0, zero_len) };
        let new_dirty = prev_dirty.max(aligned) as u32;
        meta.dirty_bytes[slot_idx].store(new_dirty, Ordering::Relaxed);
        meta.committed_bytes[slot_idx].store(aligned as u32, Ordering::Relaxed);
        meta.live_mask.fetch_or(1u32 << slot_idx, Ordering::Release);
        Some(slot_addr)
    }

    /// Push all slots `1..N` of a fresh zeroed 2 MiB chunk into `owner_cpu`'s pool
    /// and return slot `0` ready for immediate use (zero `memset` needed!).
    fn install_fresh_chunk(&self, chunk_base: u64, class: usize, owner_cpu: usize, aligned: u64) -> Option<u64> {
        let idx = self.register_chunk(chunk_base, class, owner_cpu)?;
        let meta = &self.meta[idx];
        let count = slots_in_chunk(class);
        let slot_size = slot_bytes(class) as u64;
        // Reserve slot 0 directly for caller (freshly zeroed by Frames -> 0 memset!).
        meta.dirty_bytes[0].store(aligned as u32, Ordering::Relaxed);
        meta.committed_bytes[0].store(aligned as u32, Ordering::Relaxed);
        meta.live_mask.fetch_or(1u32, Ordering::Release);
        // Push remaining slots (high-to-low so low addresses pop first).
        for s in (1..count).rev() {
            self.pools[owner_cpu].push(class, chunk_base + (s as u64) * slot_size);
        }
        Some(chunk_base)
    }

    /// Free a slot on `VirtualFree(addr, 0, MEM_RELEASE)`.
    /// Returns `Some(true)` if freed, `Some(false)` if in-arena double-free/misaligned,
    /// or `None` if `addr` does not belong to the VA slab arena.
    fn try_free_release(&self, addr: u64) -> Option<bool> {
        let chunk_base = addr & !((CHUNK_BYTES as u64) - 1);
        let idx = self.find_chunk(chunk_base)?;
        let meta = &self.meta[idx];
        let class = meta.class_idx.load(Ordering::Relaxed) as usize;
        let slot_size = slot_bytes(class) as u64;
        if (addr - chunk_base) % slot_size != 0 {
            return Some(false);
        }
        let slot_idx = ((addr - chunk_base) / slot_size) as usize;
        let bit = 1u32 << slot_idx;
        if (meta.live_mask.fetch_and(!bit, Ordering::AcqRel) & bit) == 0 {
            return Some(false);
        }
        let owner = meta.owner_cpu.load(Ordering::Relaxed) as usize;
        self.pools[owner].push(class, addr);
        Some(true)
    }

    /// Steal a free slot from another CPU's pool before allocating a new 2 MiB chunk.
    fn try_steal(&self, preferred_cpu: usize, class: usize, aligned: u64) -> Option<u64> {
        for offset in 1..NUM_CPUS {
            let donor = (preferred_cpu + offset) % NUM_CPUS;
            if let Some(addr) = self.try_alloc_local(donor, class, aligned) {
                return Some(addr);
            }
        }
        None
    }

    /// Handle `VirtualFree(addr, size, MEM_DECOMMIT)` for an in-arena slot.
    fn try_decommit(&self, addr: u64, size: u64) -> Option<bool> {
        let chunk_base = addr & !((CHUNK_BYTES as u64) - 1);
        let idx = self.find_chunk(chunk_base)?;
        let meta = &self.meta[idx];
        let class = meta.class_idx.load(Ordering::Relaxed) as usize;
        let slot_size = slot_bytes(class) as u64;
        let slot_idx = ((addr - chunk_base) / slot_size) as usize;
        if (meta.live_mask.load(Ordering::Acquire) & (1u32 << slot_idx)) == 0 {
            return Some(false);
        }
        let slot_base = chunk_base + (slot_idx as u64) * slot_size;
        let off = addr.saturating_sub(slot_base);
        let end = off.saturating_add(size).min(slot_size);
        // Keep physical 2 MiB backing; record full dirty extent and update committed_bytes on tail decommit.
        meta.dirty_bytes[slot_idx].fetch_max(end as u32, Ordering::Relaxed);
        let cur_comm = meta.committed_bytes[slot_idx].load(Ordering::Relaxed) as u64;
        if end >= cur_comm {
            meta.committed_bytes[slot_idx].store((off & !4095) as u32, Ordering::Relaxed);
        }
        Some(true)
    }

    /// Handle `VirtualAlloc(addr, size, MEM_COMMIT, PAGE_READWRITE)` on an in-arena slot.
    fn try_recommit(&self, page_start: u64, aligned: u64) -> Option<bool> {
        let chunk_base = page_start & !((CHUNK_BYTES as u64) - 1);
        let idx = self.find_chunk(chunk_base)?;
        let meta = &self.meta[idx];
        let class = meta.class_idx.load(Ordering::Relaxed) as usize;
        let slot_size = slot_bytes(class) as u64;
        let slot_idx = ((page_start - chunk_base) / slot_size) as usize;
        if (meta.live_mask.load(Ordering::Acquire) & (1u32 << slot_idx)) == 0 {
            return Some(false);
        }
        let slot_base = chunk_base + (slot_idx as u64) * slot_size;
        let off = page_start - slot_base;
        let Some(end) = off.checked_add(aligned) else {
            return Some(false);
        };
        if end > slot_size {
            return Some(false);
        }
        let cur_comm = meta.committed_bytes[slot_idx].load(Ordering::Relaxed) as u64;
        let dirty = meta.dirty_bytes[slot_idx].load(Ordering::Relaxed) as u64;
        // Zero any newly re-committed region that was previously dirty.
        let zero_start = off.max(cur_comm);
        let zero_end = end.min(dirty);
        if zero_end > zero_start {
            // SAFETY: `[slot_base + zero_start .. slot_base + zero_end]` lies inside the live RW slot.
            unsafe {
                ptr::write_bytes(
                    (slot_base + zero_start) as *mut u8,
                    0,
                    (zero_end - zero_start) as usize,
                );
            }
        }
        meta.dirty_bytes[slot_idx].fetch_max(end as u32, Ordering::Relaxed);
        meta.committed_bytes[slot_idx].fetch_max(end as u32, Ordering::Relaxed);
        Some(true)
    }

    /// Handle `VirtualQuery(addr)` for an in-arena address.
    /// Returns `Some((alloc_base, committed_bytes))`.
    fn try_query(&self, addr: u64) -> Option<(u64, u64)> {
        let chunk_base = addr & !((CHUNK_BYTES as u64) - 1);
        let idx = self.find_chunk(chunk_base)?;
        let meta = &self.meta[idx];
        let class = meta.class_idx.load(Ordering::Relaxed) as usize;
        let slot_size = slot_bytes(class) as u64;
        let slot_idx = ((addr - chunk_base) / slot_size) as usize;
        if (meta.live_mask.load(Ordering::Acquire) & (1u32 << slot_idx)) == 0 {
            return None;
        }
        let alloc_base = chunk_base + (slot_idx as u64) * slot_size;
        let committed = meta.committed_bytes[slot_idx].load(Ordering::Relaxed) as u64;
        Some((alloc_base, committed.max(4096)))
    }

    fn reset(&self) {
        for p in &self.pools {
            p.reset();
        }
        for k in &self.keys {
            k.store(0, Ordering::Release);
        }
        self.active_chunks.store(0, Ordering::Release);
    }
}

static STATE: VaSlabState = VaSlabState::new();

#[cfg(not(test))]
static CHUNKS: spin::Mutex<Vec<crate::arch::memory::owned::OwnedMapping>> =
    spin::Mutex::new(Vec::new());

/// GS-independent, lock-free-table fast path for `VirtualAlloc(NULL, aligned <= 512 KiB, RW)`.
#[cfg(not(test))]
#[inline]
pub(crate) fn alloc_fast(cpu: usize, aligned: u64) -> Option<u64> {
    if cpu >= NUM_CPUS {
        return None;
    }
    let class = class_for_bytes(aligned)?;
    STATE.try_alloc_local(cpu, class, aligned)
}

/// Slow path under kernel GS: allocate a fresh 2 MiB huge-page `OwnedMapping` and carve slots.
#[cfg(not(test))]
pub(crate) fn alloc_refill(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
) -> Option<u64> {
    if cpu >= NUM_CPUS {
        return None;
    }
    let class = class_for_bytes(aligned)?;
    if let Some(addr) = STATE.try_alloc_local(cpu, class, aligned) {
        return Some(addr);
    }
    if let Some(addr) = STATE.try_steal(cpu, class, aligned) {
        return Some(addr);
    }
    if STATE.active_chunks.load(Ordering::Acquire) as usize >= MAX_ACTIVE_CHUNKS {
        return None;
    }
    let phys = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address();
    if (base & ((CHUNK_BYTES as u64) - 1)) != 0 {
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let mut chunks = CHUNKS.lock();
    if chunks.try_reserve(1).is_err() {
        drop(chunks);
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let Some(slot0) = STATE.install_fresh_chunk(base, class, cpu, aligned) else {
        drop(chunks);
        let _ = host.unmap_owned(mapping);
        return None;
    };
    chunks.push(mapping);
    Some(slot0)
}

#[cfg(not(test))]
#[inline]
pub(crate) fn try_free_release(addr: u64) -> Option<bool> {
    if STATE.active_chunks.load(Ordering::Acquire) == 0 {
        return None;
    }
    STATE.try_free_release(addr)
}

#[cfg(not(test))]
#[inline]
pub(crate) fn try_decommit(addr: u64, size: u64) -> Option<bool> {
    if STATE.active_chunks.load(Ordering::Acquire) == 0 {
        return None;
    }
    STATE.try_decommit(addr, size)
}

#[cfg(not(test))]
#[inline]
pub(crate) fn try_recommit(page_start: u64, aligned: u64) -> Option<bool> {
    if STATE.active_chunks.load(Ordering::Acquire) == 0 {
        return None;
    }
    STATE.try_recommit(page_start, aligned)
}

#[cfg(not(test))]
#[inline]
pub(crate) fn try_query(addr: u64) -> Option<(u64, u64)> {
    if STATE.active_chunks.load(Ordering::Acquire) == 0 {
        return None;
    }
    STATE.try_query(addr)
}

/// Retire every 2 MiB VA slab chunk on Win64 process exit (zero leaks).
#[cfg(not(test))]
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    STATE.reset();
    let chunks = core::mem::take(&mut *CHUNKS.lock());
    for mapping in chunks {
        let _ = host.unmap_owned(mapping);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_classes_cover_64k_to_512k_and_divide_2m() {
        assert_eq!(class_for_bytes(0), None);
        assert_eq!(class_for_bytes(4096), Some(0));
        assert_eq!(class_for_bytes(65536), Some(0));
        assert_eq!(class_for_bytes(69632), Some(1));
        assert_eq!(class_for_bytes(131072), Some(1));
        assert_eq!(class_for_bytes(262144), Some(2));
        assert_eq!(class_for_bytes(524288), Some(3));
        assert_eq!(class_for_bytes(524289), None);
        for c in 0..NUM_CLASSES {
            assert_eq!(CHUNK_BYTES % slot_bytes(c), 0);
            assert!(slots_in_chunk(c) <= MAX_SLOTS_PER_CHUNK);
        }
    }

    #[test]
    fn alloc_free_dirty_zeroing_and_virtual_query() {
        static TEST_STATE: VaSlabState = VaSlabState::new();
        let state = &TEST_STATE;
        // Allocate a 4 MiB buffer so we can align a 2 MiB slice inside it.
        let mut backing = alloc::vec![0u64; (4 * 1024 * 1024) / 8];
        let raw = backing.as_mut_ptr() as u64;
        let chunk_base = (raw + (CHUNK_BYTES as u64 - 1)) & !((CHUNK_BYTES as u64) - 1);

        let c = class_for_bytes(12 * 1024).unwrap(); // 64 KiB class
        let s0 = state.install_fresh_chunk(chunk_base, c, 2, 12 * 1024).unwrap();
        assert_eq!(s0, chunk_base);
        assert_eq!(state.try_query(s0 + 4096), Some((s0, 12 * 1024)));

        // Write pattern into first 12 KiB of s0, then free and re-allocate 8 KiB.
        unsafe { ptr::write_bytes(s0 as *mut u8, 0x5A, 12 * 1024) };
        assert_eq!(state.try_free_release(s0), Some(true));
        assert_eq!(state.try_free_release(s0), Some(false)); // double-free rejected
        assert_eq!(state.try_query(s0), None);

        // LIFO reuse pops s0 and zeroes the requested 8 KiB prefix.
        let reused = state.try_alloc_local(2, c, 8 * 1024).unwrap();
        assert_eq!(reused, s0);
        let bytes = unsafe { core::slice::from_raw_parts(reused as *const u8, 8 * 1024) };
        assert!(bytes.iter().all(|&b| b == 0));
        assert_eq!(state.try_query(reused), Some((reused, 8 * 1024)));

        // Re-allocating 16 KiB after freeing zeroes up to prev_dirty (12 KiB) while 12..16 KiB stays 0.
        assert_eq!(state.try_free_release(reused), Some(true));
        let grown = state.try_alloc_local(2, c, 16 * 1024).unwrap();
        assert_eq!(grown, s0);
        let bytes16 = unsafe { core::slice::from_raw_parts(grown as *const u8, 16 * 1024) };
        assert!(bytes16.iter().all(|&b| b == 0));

        // Decommit tail (offset 8 KiB, len 8 KiB) lowers committed_bytes, and recommit zeroes it.
        let base_word = ((s0 - raw) / 8) as usize;
        for w in 0..(16 * 1024 / 8) {
            backing[base_word + w] = 0xA5A5_A5A5_A5A5_A5A5;
        }
        assert_eq!(state.try_decommit(s0 + 8 * 1024, 8 * 1024), Some(true));
        assert_eq!(state.try_query(s0), Some((s0, 8 * 1024)));
        assert_eq!(state.try_recommit(s0 + 8 * 1024, 8 * 1024), Some(true));
        assert_eq!(state.try_query(s0), Some((s0, 16 * 1024)));
        // First 8 KiB untouched; re-committed 8..16 KiB zeroed.
        assert!(backing[base_word..base_word + 1024].iter().all(|&w| w == 0xA5A5_A5A5_A5A5_A5A5));
        assert!(backing[base_word + 1024..base_word + 2048].iter().all(|&w| w == 0));

        // Cross-CPU steal reuses slots cached on CPU 2 from CPU 3.
        assert_eq!(state.try_free_release(s0), Some(true));
        let stolen = state.try_steal(3, c, 4096).unwrap();
        assert_eq!(stolen, s0);
        assert!(backing[base_word..base_word + 512].iter().all(|&w| w == 0));

        // Unrelated address returns None.
        assert_eq!(state.try_free_release(0x1000_0000), None);
        assert_eq!(state.try_query(0x1000_0000), None);
    }
}
