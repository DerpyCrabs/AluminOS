//! Thread-local + per-CPU lock-free slab allocator for Win64 HeapAlloc/malloc
//! backed by 2 MiB huge-page `OwnedMapping`s with zero inline headers.
//!
//! - 32 fine size classes (`16 B .. 512 KiB`) with natural alignment for every
//!   power-of-two size (16 B, 32 B AVX2, 64 B cache-line, 4 KiB page, 64 KiB).
//! - Out-of-line per-16 KiB-subpage metadata stored in a lock-free 2 MiB chunk
//!   hash table (`TABLE_CAP = 2048`, up to 1024 active chunks = 2 GiB).
//! - Each Win64 thread caches its own per-size-class freelists and bump slice
//!   directly inside its private TEB (`TebHeapCache`). Because a thread can never
//!   preempt itself, the common `HeapAlloc`/`HeapFree` fast path executes with
//!   **zero `with_kernel_gs`**, **zero `cli`/`popfq`**, and **zero atomics**.
//! - Cross-thread frees push lock-free onto the owning CPU's `remote_free` list,
//!   and thread exit flushes its TEB cache back into the shared pool.

extern crate alloc;

use alloc::vec::Vec;
#[cfg(not(test))]
use core::cell::UnsafeCell;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

const NUM_CPUS: usize = 64;
pub(crate) const NUM_CLASSES: usize = 32;
pub(crate) const CLASS_SIZES: [usize; NUM_CLASSES] = [
    16, 32, 48, 64, 80, 96, 112, 128,
    160, 192, 224, 256, 320, 384, 512, 640,
    768, 1024, 1280, 1536, 2048, 3072, 4096, 6144,
    8192, 12288, 16384, 32768, 65536, 131072, 262144, 524288,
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

const TABLE_BITS: u32 = 11;
const TABLE_CAP: usize = 1 << TABLE_BITS; // 2048 slots (<= 50% load for 1024 active chunks = 2 GiB)
const MAX_ACTIVE_CHUNKS: usize = 1024;

const SMALL_LUT_MAX: usize = 1024;
const SMALL_LUT: [u8; SMALL_LUT_MAX / 16] = {
    let mut lut = [0u8; SMALL_LUT_MAX / 16];
    let mut i = 0;
    while i < lut.len() {
        let sz = (i + 1) * 16;
        let mut c = 0;
        while CLASS_SIZES[c] < sz {
            c += 1;
        }
        lut[i] = c as u8;
        i += 1;
    }
    lut
};

const _: () = {
    assert!(CLASS_SIZES[CLASS_16K] == SUBPAGE_BYTES);
    assert!(MAX_SLAB_PAYLOAD == 512 * 1024);
    assert!(TABLE_CAP == 2048);
    assert!(SUBPAGES_PER_CHUNK == 128);
};

#[cfg(not(test))]
const TEB_TID_OFFSET: u64 = 0x48;
#[cfg(not(test))]
const TEB_HOME_CPU_OFFSET: u64 = aluminos_win64::teb::TEB_HOME_CPU_OFFSET;
#[cfg(not(test))]
const TEB_HEAP_CACHE_OFFSET: u64 = aluminos_win64::teb::TEB_HEAP_CACHE_OFFSET;

#[repr(C)]
pub(crate) struct TebCache {
    pub free_heads: [u64; NUM_CLASSES],
    pub bump_cur: u64,
    pub bump_end: u64,
}

impl TebCache {
    const fn zeroed() -> Self {
        Self {
            free_heads: [0; NUM_CLASSES],
            bump_cur: 0,
            bump_end: 0,
        }
    }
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

/// O(1), loop-free size-to-class mapping for `0..=512 KiB`.
#[inline]
pub(crate) fn class_for_size(size: usize) -> Option<usize> {
    if size > MAX_SLAB_PAYLOAD {
        return None;
    }
    let s = size.max(1);
    if s <= SMALL_LUT_MAX {
        return Some(SMALL_LUT[(s - 1) >> 4] as usize);
    }
    if s <= 2048 {
        return Some(if s <= 1280 {
            18
        } else if s <= 1536 {
            19
        } else {
            20
        });
    }
    let k = (s - 1).ilog2() as usize;
    if s <= SUBPAGE_BYTES {
        // k in 11..=13 (2049..=16384): each octave has 1.5*2^k and 2*2^k.
        let base = 21 + (k - 11) * 2;
        let mid = 3usize << (k - 1);
        Some(if s <= mid { base } else { base + 1 })
    } else {
        // k in 14..=18 (16385..=524288): pure powers of two (32K..512K).
        Some(13 + k)
    }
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

#[inline]
fn hash_chunk(chunk_base: u64) -> usize {
    let k = chunk_base >> CHUNK_SHIFT;
    ((k.wrapping_mul(0x9E37_79B9_7F4A_7C15)) >> (64 - TABLE_BITS)) as usize
}

/// Pack per-subpage metadata into a single `u64`:
/// - bit 0: `live` (1 = initialized)
/// - bits 1..=7: `class_idx` (0..31)
/// - bits 8..=15: `owner_cpu` (0..63)
/// - bits 16..=47: `owner_tid` (`u32`)
#[inline]
const fn pack_subpage(class: usize, owner_cpu: usize, owner_tid: u32) -> u64 {
    1u64
        | (((class as u64) & 0x7F) << 1)
        | (((owner_cpu as u64) & 0xFF) << 8)
        | ((owner_tid as u64) << 16)
}

#[inline]
const fn unpack_subpage(packed: u64) -> (usize, usize, u32) {
    let class = ((packed >> 1) & 0x7F) as usize;
    let owner_cpu = ((packed >> 8) & 0xFF) as usize;
    let owner_tid = ((packed >> 16) & 0xFFFF_FFFF) as u32;
    (class, owner_cpu, owner_tid)
}

struct ChunkMeta {
    subpages: [AtomicU64; SUBPAGES_PER_CHUNK],
}

impl ChunkMeta {
    const fn new() -> Self {
        Self {
            subpages: [const { AtomicU64::new(0) }; SUBPAGES_PER_CHUNK],
        }
    }

    fn clear(&self) {
        for sub in &self.subpages {
            sub.store(0, Ordering::Relaxed);
        }
    }
}

#[repr(align(64))]
struct CpuSlab {
    #[cfg(not(test))]
    local_cache: UnsafeCell<TebCache>,
    remote_free: [AtomicPtr<u8>; NUM_CLASSES],
}

// SAFETY: `local_cache` is only accessed by the owning CPU with local interrupts
// masked (or during single-threaded `reset_process`); `remote_free` is lock-free atomic.
unsafe impl Sync for CpuSlab {}

impl CpuSlab {
    const fn new() -> Self {
        Self {
            #[cfg(not(test))]
            local_cache: UnsafeCell::new(TebCache::zeroed()),
            remote_free: [const { AtomicPtr::new(ptr::null_mut()) }; NUM_CLASSES],
        }
    }

    #[cfg(not(test))]
    #[inline]
    fn with_local_cache<R>(&self, f: impl FnOnce(&mut TebCache) -> R) -> R {
        // SAFETY: caller masks local interrupts on the owning CPU (or runs during
        // quiescent `reset_process`), guaranteeing exclusive non-reentrant access.
        let cache = unsafe { &mut *self.local_cache.get() };
        f(cache)
    }

    #[cfg(not(test))]
    fn reset(&self) {
        self.with_local_cache(|cache| {
            *cache = TebCache::zeroed();
        });
        for atom in &self.remote_free {
            atom.store(ptr::null_mut(), Ordering::Release);
        }
    }
}

#[cfg(not(test))]
type ChunkLock<T> = spin::Mutex<T>;
#[cfg(test)]
struct ChunkLock<T>(std::sync::Mutex<T>);
#[cfg(test)]
impl<T> ChunkLock<T> {
    const fn new(v: T) -> Self {
        Self(std::sync::Mutex::new(v))
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap()
    }
}

struct SlabState {
    cpus: [CpuSlab; NUM_CPUS],
    keys: [AtomicU64; TABLE_CAP],
    meta: [ChunkMeta; TABLE_CAP],
    active_chunks: AtomicU32,
    free_chunks: ChunkLock<Vec<(usize, usize)>>,
}

impl SlabState {
    const fn new() -> Self {
        Self {
            cpus: [const { CpuSlab::new() }; NUM_CPUS],
            keys: [const { AtomicU64::new(0) }; TABLE_CAP],
            meta: [const { ChunkMeta::new() }; TABLE_CAP],
            active_chunks: AtomicU32::new(0),
            free_chunks: ChunkLock::new(Vec::new()),
        }
    }

    #[inline]
    fn find_chunk(&self, chunk_base: u64) -> Option<usize> {
        if self.active_chunks.load(Ordering::Acquire) == 0
            || chunk_base == 0
            || (chunk_base & ((CHUNK_BYTES as u64) - 1)) != 0
        {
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

    fn contains_range(&self, addr: u64, len: usize) -> bool {
        if len == 0 || addr == 0 {
            return false;
        }
        let Some(end) = addr.checked_add(len as u64) else {
            return false;
        };
        let first_chunk = addr & !((CHUNK_BYTES as u64) - 1);
        let last_chunk = (end - 1) & !((CHUNK_BYTES as u64) - 1);
        first_chunk == last_chunk && self.find_chunk(first_chunk).is_some()
    }

    /// Register a newly allocated 2 MiB chunk (must be serialized by caller, e.g. `CHUNKS` lock).
    fn register_chunk(&self, chunk_base: u64) -> Option<usize> {
        if chunk_base == 0
            || (chunk_base & ((CHUNK_BYTES as u64) - 1)) != 0
            || self.active_chunks.load(Ordering::Acquire) as usize >= MAX_ACTIVE_CHUNKS
        {
            return None;
        }
        let mut idx = hash_chunk(chunk_base);
        for _ in 0..TABLE_CAP {
            let key = self.keys[idx].load(Ordering::Relaxed);
            if key == 0 {
                self.meta[idx].clear();
                // Publish `keys[idx]` with Release after zeroing all 128 subpage entries.
                self.keys[idx].store(chunk_base, Ordering::Release);
                self.active_chunks.fetch_add(1, Ordering::AcqRel);
                #[cfg(not(test))]
                {
                    let epoch = crate::derpl_bridge::wh_generation();
                    let _ = crate::derpl_bridge::wh_chunk_register(epoch, chunk_base);
                }
                return Some(idx);
            }
            if key == chunk_base {
                return Some(idx);
            }
            idx = (idx + 1) & (TABLE_CAP - 1);
        }
        None
    }

    /// Push a singly-linked list `[head .. tail]` lock-free onto `cpus[owner_cpu].remote_free[class]`.
    #[inline]
    fn push_remote_list(&self, owner_cpu: usize, class: usize, head: *mut u8, tail: *mut u8) {
        let stack = &self.cpus[owner_cpu].remote_free[class];
        let mut cur_head = stack.load(Ordering::Acquire);
        loop {
            // SAFETY: `head..=tail` is exclusively owned until CAS succeeds; every slot is
            // >= 16 bytes and 16-byte aligned; consumers drain with `swap(null)` (no ABA).
            unsafe { *(tail as *mut *mut u8) = cur_head };
            match stack.compare_exchange_weak(cur_head, head, Ordering::Release, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(observed) => cur_head = observed,
            }
        }
    }

    /// Carve a slice of at least `need_bytes` (aligned to `align`) from `free_chunks`.
    fn take_free_slice(&self, need_bytes: usize, align: usize) -> Option<(usize, usize)> {
        let slice_bytes = need_bytes.max(TEB_SLICE_BYTES);
        let mut free = self.free_chunks.lock();
        let pos = free.iter().rposition(|&(b, e)| {
            let Some(aligned_b) = b.checked_add(align - 1).map(|v| v & !(align - 1)) else {
                return false;
            };
            e.saturating_sub(aligned_b) >= need_bytes
        })?;
        let (b, e) = free[pos];
        let aligned_b = (b + align - 1) & !(align - 1);
        let take_end = aligned_b.saturating_add(slice_bytes).min(e);
        if e.saturating_sub(take_end) >= SUBPAGE_BYTES {
            free[pos] = (take_end, e);
            Some((b, take_end))
        } else {
            free.swap_remove(pos);
            Some((b, e))
        }
    }

    /// Zero-`cli`, zero-lock thread-local allocation using the caller's private `TebCache`.
    /// Returns `Some((slot_ptr, from_freelist))`: `from_freelist == false` means freshly carved
    /// from a zeroed 2 MiB `OwnedMapping` (no `memset` needed for `HEAP_ZERO_MEMORY`).
    #[inline]
    fn try_alloc_teb(
        &self,
        cache: &mut TebCache,
        cpu: usize,
        tid: u32,
        class: usize,
    ) -> Option<(*mut u8, bool)> {
        let slot = cache.free_heads[class] as *mut u8;
        if !slot.is_null() {
            // SAFETY: `slot` came from this thread's private freelist (>= 16 B, 16 B aligned).
            let next = unsafe { *(slot as *const *mut u8) };
            cache.free_heads[class] = next as u64;
            return Some((slot, true));
        }

        let drained = self.cpus[cpu].remote_free[class].swap(ptr::null_mut(), Ordering::AcqRel);
        if !drained.is_null() {
            // SAFETY: `drained` is a valid singly-linked list of freed slots of `class`.
            let next = unsafe { *(drained as *const *mut u8) };
            cache.free_heads[class] = next as u64;
            return Some((drained, true));
        }

        let cur = cache.bump_cur as usize;
        let end = cache.bump_end as usize;
        let slot_size = CLASS_SIZES[class];
        if class <= CLASS_16K {
            if end.saturating_sub(cur) < SUBPAGE_BYTES {
                return None;
            }
            let chunk_base = (cur as u64) & !((CHUNK_BYTES as u64) - 1);
            let chunk_idx = self.find_chunk(chunk_base)?;
            let sub_idx = ((cur as u64 - chunk_base) >> SUBPAGE_SHIFT) as usize;
            let packed = pack_subpage(class, cpu, tid);
            self.meta[chunk_idx].subpages[sub_idx].store(packed, Ordering::Release);
            cache.bump_cur = (cur + SUBPAGE_BYTES) as u64;

            let count = SUBPAGE_BYTES / slot_size;
            if count > 1 {
                let mut head = cache.free_heads[class] as *mut u8;
                for i in (1..count).rev() {
                    let node = (cur + i * slot_size) as *mut u8;
                    // SAFETY: `node` lies inside this thread's newly carved 16 KiB subpage.
                    unsafe { *(node as *mut *mut u8) = head };
                    head = node;
                }
                cache.free_heads[class] = head as u64;
            }
            Some((cur as *mut u8, false))
        } else {
            let align = align_for_class(class);
            let aligned = cur.checked_add(align - 1)? & !(align - 1);
            if end.saturating_sub(aligned) < slot_size {
                return None;
            }
            let chunk_base = (aligned as u64) & !((CHUNK_BYTES as u64) - 1);
            let chunk_idx = self.find_chunk(chunk_base)?;

            // Recycle skipped 16 KiB alignment padding subpages into `CLASS_16K`.
            if aligned > cur {
                let pad_packed = pack_subpage(CLASS_16K, cpu, tid);
                let mut pad = cur;
                let mut head16 = cache.free_heads[CLASS_16K] as *mut u8;
                while pad < aligned {
                    let pad_sub = ((pad as u64 - chunk_base) >> SUBPAGE_SHIFT) as usize;
                    self.meta[chunk_idx].subpages[pad_sub].store(pad_packed, Ordering::Release);
                    let pad_ptr = pad as *mut u8;
                    // SAFETY: `pad_ptr` is an exclusively owned 16 KiB subpage inside the slice.
                    unsafe { *(pad_ptr as *mut *mut u8) = head16 };
                    head16 = pad_ptr;
                    pad += SUBPAGE_BYTES;
                }
                cache.free_heads[CLASS_16K] = head16 as u64;
            }

            let n_sub = slot_size >> SUBPAGE_SHIFT;
            let start_sub = ((aligned as u64 - chunk_base) >> SUBPAGE_SHIFT) as usize;
            let packed = pack_subpage(class, cpu, tid);
            for k in 0..n_sub {
                self.meta[chunk_idx].subpages[start_sub + k].store(packed, Ordering::Release);
            }
            cache.bump_cur = (aligned + slot_size) as u64;
            Some((aligned as *mut u8, false))
        }
    }

    /// Zero-`cli` free path: looks up out-of-line subpage metadata. Same-thread frees push
    /// directly onto `cache.free_heads[class]` with zero atomics; cross-thread frees push
    /// lock-free onto `cpus[owner_cpu].remote_free[class]`.
    #[inline]
    fn free_slot(&self, cache: Option<&mut TebCache>, cur_tid: u32, ptr_val: u64) -> bool {
        if ptr_val == 0 || (ptr_val & 15) != 0 {
            return false;
        }
        let chunk_base = ptr_val & !((CHUNK_BYTES as u64) - 1);
        let Some(chunk_idx) = self.find_chunk(chunk_base) else {
            return false;
        };
        let sub_idx = ((ptr_val - chunk_base) >> SUBPAGE_SHIFT) as usize;
        let packed = self.meta[chunk_idx].subpages[sub_idx].load(Ordering::Acquire);
        if (packed & 1) == 0 {
            return false;
        }
        let (class, owner_cpu, owner_tid) = unpack_subpage(packed);
        if class >= NUM_CLASSES || owner_cpu >= NUM_CPUS {
            return false;
        }
        if class > CLASS_16K {
            let align = align_for_class(class) as u64;
            if (ptr_val & (align - 1)) != 0 {
                return false;
            }
        }
        if let Some(cache) = cache
            && owner_tid == cur_tid
            && cur_tid != 0
        {
            let head = cache.free_heads[class] as *mut u8;
            // SAFETY: `ptr_val` is an exclusively owned slab slot (>= 16 B, 16 B aligned).
            unsafe { *(ptr_val as *mut *mut u8) = head };
            cache.free_heads[class] = ptr_val;
            return true;
        }
        let slot = ptr_val as *mut u8;
        self.push_remote_list(owner_cpu, class, slot, slot);
        true
    }

    /// Flush a departing thread's TEB cache back to its CPU's remote freelists and shared chunk pool.
    fn flush_teb(&self, cache: &mut TebCache, home_cpu: usize) {
        let cpu = home_cpu.min(NUM_CPUS - 1);
        let cur = cache.bump_cur as usize;
        let end = cache.bump_end as usize;
        cache.bump_cur = 0;
        cache.bump_end = 0;
        if end.saturating_sub(cur) >= SUBPAGE_BYTES {
            self.free_chunks.lock().push((cur, end));
        }
        for c in 0..NUM_CLASSES {
            let head = cache.free_heads[c] as *mut u8;
            cache.free_heads[c] = 0;
            if !head.is_null() {
                let mut tail = head;
                loop {
                    // SAFETY: `tail` belongs to this thread's exclusive freelist.
                    let next = unsafe { *(tail as *const *mut u8) };
                    if next.is_null() {
                        break;
                    }
                    tail = next;
                }
                self.push_remote_list(cpu, c, head, tail);
            }
        }
    }

    #[cfg(not(test))]
    fn try_alloc_local(&self, cpu: usize, class: usize) -> Option<(*mut u8, bool)> {
        self.cpus[cpu].with_local_cache(|cache| self.try_alloc_teb(cache, cpu, 0, class))
    }

    #[cfg(not(test))]
    fn install_chunk_on_cpu(&self, cpu: usize, base: usize, end: usize) -> Option<(usize, usize)> {
        self.cpus[cpu].with_local_cache(|cache| {
            let old_cur = cache.bump_cur as usize;
            let old_end = cache.bump_end as usize;
            cache.bump_cur = base as u64;
            cache.bump_end = end as u64;
            if old_end.saturating_sub(old_cur) >= SUBPAGE_BYTES {
                Some((old_cur, old_end))
            } else {
                None
            }
        })
    }

    #[inline]
    fn try_size(&self, ptr_val: u64) -> Option<usize> {
        if ptr_val == 0 || (ptr_val & 15) != 0 {
            return None;
        }
        let chunk_base = ptr_val & !((CHUNK_BYTES as u64) - 1);
        let chunk_idx = self.find_chunk(chunk_base)?;
        let sub_idx = ((ptr_val - chunk_base) >> SUBPAGE_SHIFT) as usize;
        let packed = self.meta[chunk_idx].subpages[sub_idx].load(Ordering::Acquire);
        if (packed & 1) == 0 {
            return None;
        }
        let (class, _, _) = unpack_subpage(packed);
        if class < NUM_CLASSES {
            Some(CLASS_SIZES[class])
        } else {
            None
        }
    }

    #[inline]
    fn realloc_slot(
        &self,
        cache: &mut TebCache,
        cpu: usize,
        tid: u32,
        ptr_val: u64,
        new_size: usize,
        zero: bool,
    ) -> Option<u64> {
        if ptr_val == 0 || (ptr_val & 15) != 0 {
            return None;
        }
        let chunk_base = ptr_val & !((CHUNK_BYTES as u64) - 1);
        let chunk_idx = self.find_chunk(chunk_base)?;
        let sub_idx = ((ptr_val - chunk_base) >> SUBPAGE_SHIFT) as usize;
        let packed = self.meta[chunk_idx].subpages[sub_idx].load(Ordering::Acquire);
        if (packed & 1) == 0 {
            return None;
        }
        let (old_class, owner_cpu, owner_tid) = unpack_subpage(packed);
        if old_class >= NUM_CLASSES || owner_cpu >= NUM_CPUS {
            return None;
        }
        if old_class > CLASS_16K {
            let align = align_for_class(old_class) as u64;
            if (ptr_val & (align - 1)) != 0 {
                return None;
            }
        }
        let old_cap = CLASS_SIZES[old_class];
        let want = new_size.max(1);
        if !zero && want <= old_cap {
            return Some(ptr_val);
        }
        let new_class = class_for_size(want)?;
        let (fresh, from_freelist) = self.try_alloc_teb(cache, cpu, tid, new_class)?;
        let copy_len = old_cap.min(new_size);
        // SAFETY: `ptr_val` is exclusively owned for `old_cap` bytes and `fresh`
        // is a disjoint freshly allocated slot of at least `want` bytes;
        // pushing `ptr_val` back onto the thread's own freelist is single-owner.
        unsafe {
            if copy_len > 0 {
                ptr::copy_nonoverlapping(ptr_val as *const u8, fresh, copy_len);
            }
            if zero && from_freelist && want > copy_len {
                ptr::write_bytes(fresh.add(copy_len), 0, want - copy_len);
            }
            if owner_tid == tid && tid != 0 {
                let head = cache.free_heads[old_class] as *mut u8;
                *(ptr_val as *mut *mut u8) = head;
                cache.free_heads[old_class] = ptr_val;
            } else {
                let slot = ptr_val as *mut u8;
                self.push_remote_list(owner_cpu, old_class, slot, slot);
            }
        }
        Some(fresh as u64)
    }

    #[inline]
    fn try_realloc_in_place(&self, ptr_val: u64, new_size: usize, zero: bool) -> Option<u64> {
        if zero {
            return None;
        }
        let cap = self.try_size(ptr_val)?;
        if new_size <= cap { Some(ptr_val) } else { None }
    }

    fn reset_table(&self) {
        for key in &self.keys {
            key.store(0, Ordering::Release);
        }
        self.active_chunks.store(0, Ordering::Release);
    }
}

#[cfg(not(test))]
static STATE: SlabState = SlabState::new();

#[cfg(not(test))]
static CHUNKS: spin::Mutex<Vec<crate::arch::memory::owned::OwnedMapping>> =
    spin::Mutex::new(Vec::new());

#[cfg(not(test))]
fn refill_chunk(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    need_bytes: usize,
    align: usize,
) -> Option<(usize, usize)> {
    if let Some(slice) = STATE.take_free_slice(need_bytes, align) {
        return Some(slice);
    }
    if STATE.active_chunks.load(Ordering::Acquire) as usize >= MAX_ACTIVE_CHUNKS {
        return None;
    }
    let pages = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(pages, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address() as usize;
    let len = mapping.bytes() as usize;
    if len != CHUNK_BYTES || (base & (CHUNK_BYTES - 1)) != 0 {
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let mut chunks = CHUNKS.lock();
    if chunks.try_reserve(1).is_err() || STATE.register_chunk(base as u64).is_none() {
        drop(chunks);
        let _ = host.unmap_owned(mapping);
        return None;
    }
    chunks.push(mapping);
    drop(chunks);

    let slice_bytes = need_bytes.max(TEB_SLICE_BYTES).min(CHUNK_BYTES);
    let split = base + slice_bytes;
    let end = base + CHUNK_BYTES;
    if end > split {
        STATE.free_chunks.lock().push((split, end));
    }
    Some((base, split))
}

#[cfg(not(test))]
#[inline]
fn teb_heap_parts(teb_va: u64) -> (usize, u32, &'static mut TebCache) {
    // SAFETY: `teb_va` is the current thread's exclusively owned `Teb`.
    unsafe {
        let cpu = ((teb_va + TEB_HOME_CPU_OFFSET) as *const u32).read() as usize;
        let tid = ((teb_va + TEB_TID_OFFSET) as *const u64).read() as u32;
        let cache = &mut *((teb_va + TEB_HEAP_CACHE_OFFSET) as *mut TebCache);
        (cpu, tid, cache)
    }
}

/// Zero-`cli`, zero-`with_kernel_gs`, zero-atomic thread-local allocation fast path.
#[cfg(not(test))]
#[inline]
pub(crate) fn alloc_teb_fast(teb_va: u64, size: usize, zero: bool) -> Option<u64> {
    if teb_va == 0 {
        return None;
    }
    let class = class_for_size(size)?;
    let (cpu, tid, cache) = teb_heap_parts(teb_va);
    if cpu >= NUM_CPUS {
        return None;
    }
    let (p, from_freelist) = STATE.try_alloc_teb(cache, cpu, tid, class)?;
    if zero && from_freelist {
        // SAFETY: `p` is exclusively owned with at least `size.max(1)` writable bytes.
        unsafe { ptr::write_bytes(p, 0, size.max(1)) };
    }
    Some(p as u64)
}

/// Single-lookup thread-local realloc fast path (handles both in-place reuse
/// and grow+copy+free without redundant chunk hash lookups or `with_kernel_gs`).
#[cfg(not(test))]
#[inline]
pub(crate) fn realloc_teb_fast(teb_va: u64, old_ptr: u64, new_size: usize, zero: bool) -> Option<u64> {
    if teb_va == 0 || old_ptr == 0 || (old_ptr & 15) != 0 {
        return None;
    }
    let (cpu, tid, cache) = teb_heap_parts(teb_va);
    if cpu >= NUM_CPUS {
        return None;
    }
    STATE.realloc_slot(cache, cpu, tid, old_ptr, new_size, zero)
}

/// Slow path under kernel GS: refill a slice from `free_chunks` or a fresh 2 MiB chunk.
#[cfg(not(test))]
pub(crate) fn alloc_with_teb(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    teb_va: u64,
    size: usize,
    zero: bool,
) -> Option<u64> {
    let class = class_for_size(size)?;
    let need_bytes = need_bytes_for_class(class);
    let align = align_for_class(class);
    let alloc_size = size.max(1);
    if teb_va != 0 {
        let (cpu, tid, cache) = teb_heap_parts(teb_va);
        if cpu < NUM_CPUS {
            for _ in 0..2 {
                if let Some((p, from_freelist)) = STATE.try_alloc_teb(cache, cpu, tid, class) {
                    if zero && from_freelist {
                        // SAFETY: `p` is exclusively owned with at least `alloc_size` writable bytes.
                        unsafe { ptr::write_bytes(p, 0, alloc_size) };
                    }
                    return Some(p as u64);
                }
                let (base, end) = refill_chunk(host, frames, need_bytes, align)?;
                let old_cur = cache.bump_cur as usize;
                let old_end = cache.bump_end as usize;
                cache.bump_cur = base as u64;
                cache.bump_end = end as u64;
                if old_end.saturating_sub(old_cur) >= SUBPAGE_BYTES {
                    STATE.free_chunks.lock().push((old_cur, old_end));
                }
            }
            return None;
        }
    }
    for _ in 0..2 {
        let got = crate::arch::runtime::with_local_interrupts_masked(|| {
            let cpu = crate::arch::runtime::current_cpu_index()?;
            if cpu >= NUM_CPUS {
                return None;
            }
            STATE.try_alloc_local(cpu, class)
        });
        if let Some((p, from_freelist)) = got {
            if zero && from_freelist {
                // SAFETY: `p` is exclusively owned with at least `alloc_size` writable bytes.
                unsafe { ptr::write_bytes(p, 0, alloc_size) };
            }
            return Some(p as u64);
        }
        let (base, end) = refill_chunk(host, frames, need_bytes, align)?;
        let leftover = crate::arch::runtime::with_local_interrupts_masked(|| {
            match crate::arch::runtime::current_cpu_index() {
                Some(cpu) if cpu < NUM_CPUS => STATE.install_chunk_on_cpu(cpu, base, end),
                _ => Some((base, end)),
            }
        });
        if let Some(chunk) = leftover {
            STATE.free_chunks.lock().push(chunk);
        }
    }
    None
}

/// Zero-`cli`, zero-`with_kernel_gs` free path using out-of-line metadata + private TEB cache.
#[cfg(not(test))]
#[inline]
pub(crate) fn free_teb_fast(teb_va: u64, ptr_val: u64) -> bool {
    if teb_va == 0 {
        return STATE.free_slot(None, 0, ptr_val);
    }
    let (_, tid, cache) = teb_heap_parts(teb_va);
    STATE.free_slot(Some(cache), tid, ptr_val)
}

/// Flush a departing Win64 thread's TEB heap cache back into the shared pool.
#[cfg(not(test))]
pub(crate) fn flush_teb(teb_va: u64) {
    if teb_va == 0 {
        return;
    }
    let (cpu, _, cache) = teb_heap_parts(teb_va);
    STATE.flush_teb(cache, cpu);
}

#[cfg(not(test))]
pub(crate) fn size(ptr_val: u64) -> Option<usize> {
    STATE.try_size(ptr_val)
}

#[cfg(not(test))]
pub(crate) fn contains_range(addr: u64, len: usize) -> bool {
    STATE.contains_range(addr, len)
}

#[cfg(not(test))]
pub(crate) fn try_realloc_in_place(ptr_val: u64, new_size: usize, zero: bool) -> Option<u64> {
    STATE.try_realloc_in_place(ptr_val, new_size, zero)
}

/// Retire every slab chunk after all Win64 worker threads have exited.
#[cfg(not(test))]
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    crate::arch::runtime::with_local_interrupts_masked(|| {
        for cpu in &STATE.cpus {
            cpu.reset();
        }
    });
    STATE.free_chunks.lock().clear();
    STATE.reset_table();
    let epoch = crate::derpl_bridge::wh_generation();
    let _ = crate::derpl_bridge::wh_reset_process(epoch);
    let chunks = core::mem::take(&mut *CHUNKS.lock());
    for mapping in chunks {
        let _ = host.unmap_owned(mapping);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Allocate a 2 MiB-aligned 2 MiB backing buffer inside a 4 MiB Vec.
    fn alloc_aligned_chunk() -> (Vec<u64>, usize) {
        let mut backing = alloc::vec![0u64; (2 * CHUNK_BYTES) / 8];
        let raw = backing.as_mut_ptr() as usize;
        let base = (raw + CHUNK_BYTES - 1) & !(CHUNK_BYTES - 1);
        (backing, base)
    }

    #[test]
    fn class_for_size_exact_all_32_classes() {
        assert_eq!(class_for_size(0), Some(0));
        let mut prev = 0usize;
        for (c, &cap) in CLASS_SIZES.iter().enumerate() {
            assert!(cap > prev);
            assert_eq!(cap % 16, 0);
            // Check lower boundary, middle, and exact upper boundary for every class.
            assert_eq!(class_for_size(prev + 1), Some(c), "lower bound for class {c}");
            assert_eq!(class_for_size((prev + 1 + cap) / 2), Some(c), "mid for class {c}");
            assert_eq!(class_for_size(cap), Some(c), "upper bound for class {c}");
            prev = cap;
        }
        // Exhaustively verify every byte size from 1..=MAX_SLAB_PAYLOAD.
        let mut expected = 0usize;
        for sz in 1..=MAX_SLAB_PAYLOAD {
            while CLASS_SIZES[expected] < sz {
                expected += 1;
            }
            assert_eq!(class_for_size(sz), Some(expected), "mismatch at size={sz}");
        }
        assert_eq!(class_for_size(MAX_SLAB_PAYLOAD + 1), None);
        assert_eq!(class_for_size(usize::MAX), None);
    }

    #[test]
    fn alignment_guarantees_across_classes() {
        static TEST_STATE: SlabState = SlabState::new();
        let (_backing, base) = alloc_aligned_chunk();
        assert!(TEST_STATE.register_chunk(base as u64).is_some());

        let mut teb = TebCache::zeroed();
        teb.bump_cur = base as u64;
        teb.bump_end = (base + CHUNK_BYTES) as u64;

        let checks: &[(usize, usize)] = &[
            (16, 16),
            (32, 32),
            (64, 64),
            (128, 64),
            (256, 256),
            (4096, 4096),
            (16384, 16384),
            (32768, 32768),
            (65536, 65536),
            (131072, 65536),
            (262144, 65536),
            (524288, 65536),
        ];

        // Allocate multiple slots from each size to verify both slot 0 and freelist slots.
        for &(req, expected_align) in checks {
            let c = class_for_size(req).unwrap();
            let (p0, fresh0) = TEST_STATE.try_alloc_teb(&mut teb, 0, 42, c).unwrap();
            assert!(!fresh0);
            assert_eq!(
                (p0 as usize) & (expected_align - 1),
                0,
                "req={req} p0={p0:p} align={expected_align}"
            );
            assert_eq!(TEST_STATE.try_size(p0 as u64), Some(CLASS_SIZES[c]));

            let slots_per_sub = SUBPAGE_BYTES / CLASS_SIZES[c];
            if slots_per_sub > 1 {
                for _ in 1..slots_per_sub.min(5) {
                    let (pi, from_fl) = TEST_STATE.try_alloc_teb(&mut teb, 0, 42, c).unwrap();
                    assert!(from_fl);
                    assert_eq!(
                        (pi as usize) & (expected_align - 1),
                        0,
                        "req={req} pi={pi:p} align={expected_align}"
                    );
                    assert_eq!(TEST_STATE.try_size(pi as u64), Some(CLASS_SIZES[c]));
                }
            }
            // Verify every subpage in a multi-subpage slot (>= 32 KiB) is stamped.
            if c > CLASS_16K {
                let n_sub = need_bytes_for_class(c) >> SUBPAGE_SHIFT;
                for k in 0..n_sub {
                    let sub_addr = (p0 as u64) + (k as u64) * (SUBPAGE_BYTES as u64);
                    assert_eq!(TEST_STATE.try_size(sub_addr), Some(CLASS_SIZES[c]));
                }
            }
        }

        // Also force a 16 KiB-unaligned bump cursor before allocating 64 KiB and verify
        // padding subpages are recycled into CLASS_16K and 64 KiB is still 64 KiB-aligned.
        let mut teb2 = TebCache::zeroed();
        teb2.bump_cur = (base + 1024 * 1024 + SUBPAGE_BYTES) as u64; // +16 KiB offset
        teb2.bump_end = (base + CHUNK_BYTES) as u64;
        let c64k = class_for_size(65536).unwrap();
        let (p64, fresh) = TEST_STATE.try_alloc_teb(&mut teb2, 1, 77, c64k).unwrap();
        assert!(!fresh);
        assert_eq!((p64 as usize) & 65535, 0);
        assert_eq!(TEST_STATE.try_size(p64 as u64), Some(65536));
        assert_ne!(teb2.free_heads[CLASS_16K], 0);
        // Pop the 3 recycled 16 KiB padding subpages.
        for _ in 0..3 {
            let (pad, from_fl) = TEST_STATE.try_alloc_teb(&mut teb2, 1, 77, CLASS_16K).unwrap();
            assert!(from_fl);
            assert_eq!((pad as usize) & (SUBPAGE_BYTES - 1), 0);
            assert_eq!(TEST_STATE.try_size(pad as u64), Some(SUBPAGE_BYTES));
        }
        assert_eq!(teb2.free_heads[CLASS_16K], 0);
    }

    #[test]
    fn alloc_free_reuse_remote_realloc_flush_and_non_arena() {
        static TEST_STATE: SlabState = SlabState::new();
        let (_backing, base) = alloc_aligned_chunk();
        assert!(TEST_STATE.register_chunk(base as u64).is_some());

        // Seed free_chunks with the 2 MiB chunk and take a 256 KiB slice for teb1.
        TEST_STATE.free_chunks.lock().push((base, base + CHUNK_BYTES));
        let (s1_b, s1_e) = TEST_STATE
            .take_free_slice(SUBPAGE_BYTES, SUBPAGE_BYTES)
            .unwrap();
        assert_eq!(s1_e - s1_b, TEB_SLICE_BYTES);
        assert_eq!(TEST_STATE.free_chunks.lock().len(), 1);

        let mut teb1 = TebCache::zeroed();
        teb1.bump_cur = s1_b as u64;
        teb1.bump_end = s1_e as u64;
        let mut teb2 = TebCache::zeroed();

        // 40 bytes -> class 2 (48 B bucket).
        let c = class_for_size(40).unwrap();
        assert_eq!(CLASS_SIZES[c], 48);
        let (p1_ptr, fresh1) = TEST_STATE.try_alloc_teb(&mut teb1, 2, 1001, c).unwrap();
        let (p2_ptr, fresh2) = TEST_STATE.try_alloc_teb(&mut teb1, 2, 1001, c).unwrap();
        assert!(!fresh1);
        assert!(fresh2);
        let p1 = p1_ptr as u64;
        let p2 = p2_ptr as u64;
        assert_ne!(p1, p2);
        assert_eq!(p1 & 15, 0);
        assert_eq!(p2 & 15, 0);
        assert_eq!(TEST_STATE.try_size(p1), Some(48));
        assert_eq!(TEST_STATE.try_size(p2), Some(48));

        // try_realloc_in_place: succeeds when !zero and new_size <= cap; returns None if zero or > cap.
        assert_eq!(TEST_STATE.try_realloc_in_place(p1, 48, false), Some(p1));
        assert_eq!(TEST_STATE.try_realloc_in_place(p1, 16, false), Some(p1));
        assert_eq!(TEST_STATE.try_realloc_in_place(p1, 48, true), None);
        assert_eq!(TEST_STATE.try_realloc_in_place(p1, 49, false), None);

        // Same-thread free -> LIFO reuse from teb1.free_heads[c] with from_freelist=true.
        // SAFETY: `p1` is a live 48-byte slot in `backing`.
        unsafe { ptr::write_bytes(p1_ptr, 0xCC, 48) };
        assert!(TEST_STATE.free_slot(Some(&mut teb1), 1001, p1));
        let (reused, from_fl) = TEST_STATE.try_alloc_teb(&mut teb1, 2, 1001, c).unwrap();
        assert!(from_fl);
        assert_eq!(reused as u64, p1);
        // Zeroing a reused freelist slot clears caller bytes.
        // SAFETY: `reused` is exclusively owned with 48 writable bytes.
        unsafe {
            ptr::write_bytes(reused, 0, 40);
            let bytes = core::slice::from_raw_parts(reused as *const u8, 40);
            assert!(bytes.iter().all(|&b| b == 0));
        }

        // Cross-thread free from TID 1002 pushes to CPU 2 remote_free; teb1 drains it when local is empty.
        assert!(TEST_STATE.free_slot(Some(&mut teb2), 1002, p2));
        teb1.free_heads[c] = 0; // force remote_free drain
        let (drained, from_fl) = TEST_STATE.try_alloc_teb(&mut teb1, 2, 1001, c).unwrap();
        assert!(from_fl);
        assert_eq!(drained as u64, p2);

        // Flush teb1: returns remaining bump slice to free_chunks and freelists to CPU 2 remote_free.
        assert!(TEST_STATE.free_slot(Some(&mut teb1), 1001, p1));
        TEST_STATE.flush_teb(&mut teb1, 2);
        assert_eq!(teb1.bump_cur, 0);
        assert_eq!(teb1.bump_end, 0);
        assert_eq!(teb1.free_heads[c], 0);
        assert!(TEST_STATE.free_chunks.lock().len() >= 2);
        // teb2 on CPU 2 immediately reuses p1 drained from CPU 2 remote_free!
        let (reclaimed, from_fl) = TEST_STATE.try_alloc_teb(&mut teb2, 2, 1002, c).unwrap();
        assert!(from_fl);
        assert_eq!(reclaimed as u64, p1);

        // Non-arena, null, and misaligned pointers return false / None.
        assert!(!TEST_STATE.free_slot(Some(&mut teb2), 1002, 0));
        assert!(!TEST_STATE.free_slot(Some(&mut teb2), 1002, 0x1000_0008));
        assert!(!TEST_STATE.free_slot(Some(&mut teb2), 1002, 0x1000_0000));
        assert_eq!(TEST_STATE.try_size(0), None);
        assert_eq!(TEST_STATE.try_size(0x1000_0000), None);
        assert_eq!(TEST_STATE.try_realloc_in_place(0x1000_0000, 16, false), None);

        // Uncarved subpage inside a registered chunk returns false / None.
        let uncarved = (base + CHUNK_BYTES - SUBPAGE_BYTES) as u64;
        assert!(!TEST_STATE.free_slot(Some(&mut teb2), 1002, uncarved));
        assert_eq!(TEST_STATE.try_size(uncarved), None);

        // Reset clears chunk table.
        TEST_STATE.reset_table();
        assert_eq!(TEST_STATE.try_size(p1), None);
        assert!(!TEST_STATE.free_slot(None, 0, p1));
    }

    #[test]
    fn non_pow2_classes_and_free_slice_alignment_filtering() {
        static TEST_STATE: SlabState = SlabState::new();
        let (_backing, base) = alloc_aligned_chunk();
        assert!(TEST_STATE.register_chunk(base as u64).is_some());

        // Put a 512 KiB slice that is only 16 KiB-aligned (not 64 KiB-aligned):
        // after aligning up +48 KiB, only 464 KiB remains -> must be skipped for 512 KiB!
        TEST_STATE
            .free_chunks
            .lock()
            .push((base + SUBPAGE_BYTES, base + SUBPAGE_BYTES + 512 * 1024));
        let c512k = class_for_size(512 * 1024).unwrap();
        assert_eq!(
            TEST_STATE.take_free_slice(need_bytes_for_class(c512k), align_for_class(c512k)),
            None
        );

        // A 64 KiB-aligned 512 KiB slice satisfies the request cleanly.
        let large_base = base + 1024 * 1024;
        TEST_STATE
            .free_chunks
            .lock()
            .push((large_base, large_base + 512 * 1024));
        let (b, e) = TEST_STATE
            .take_free_slice(need_bytes_for_class(c512k), align_for_class(c512k))
            .unwrap();
        assert_eq!((b, e), (large_base, large_base + 512 * 1024));

        // Exercise non-power-of-two size classes.
        let mut teb = TebCache::zeroed();
        teb.bump_cur = base as u64;
        teb.bump_end = (base + 512 * 1024) as u64;
        for &req in &[48usize, 80, 96, 112, 160, 192, 224, 320, 384, 640, 768, 1280, 1536, 3072, 6144, 12288] {
            let c = class_for_size(req).unwrap();
            assert_eq!(CLASS_SIZES[c], req);
            let (p, _) = TEST_STATE.try_alloc_teb(&mut teb, 0, 55, c).unwrap();
            assert_eq!((p as usize) & 15, 0);
            assert_eq!(TEST_STATE.try_size(p as u64), Some(req));
            assert!(TEST_STATE.free_slot(Some(&mut teb), 55, p as u64));
        }

        // Misaligned pointer inside a 64 KiB slot is rejected on free.
        let c64k = class_for_size(65536).unwrap();
        let (p64, _) = TEST_STATE.try_alloc_teb(&mut teb, 0, 55, c64k).unwrap();
        assert!(!TEST_STATE.free_slot(Some(&mut teb), 55, (p64 as u64) + 16));
        assert!(TEST_STATE.free_slot(Some(&mut teb), 55, p64 as u64));
    }

    #[test]
    fn contains_range_accepts_registered_chunk_and_rejects_boundaries() {
        static TEST_STATE: SlabState = SlabState::new();
        let (_backing, base) = alloc_aligned_chunk();
        let base_u64 = base as u64;
        assert!(!TEST_STATE.contains_range(base_u64, 32));
        assert!(TEST_STATE.register_chunk(base_u64).is_some());
        assert!(TEST_STATE.contains_range(base_u64, 32));
        assert!(TEST_STATE.contains_range(base_u64 + (CHUNK_BYTES as u64) - 32, 32));
        assert!(!TEST_STATE.contains_range(base_u64 + (CHUNK_BYTES as u64) - 16, 32));
        assert!(!TEST_STATE.contains_range(base_u64, 0));
        assert!(!TEST_STATE.contains_range(0, 32));
    }
}
