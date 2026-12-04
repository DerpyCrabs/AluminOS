//! Per-CPU lock-free slab allocator for Win64 HeapAlloc/malloc backed by 2 MiB
//! huge-page OwnedMappings. Eliminates global heap lock contention across SMP
//! Win64 workers while retiring 100% of backing on Win64 process exit.

extern crate alloc;

use alloc::vec::Vec;
use core::cell::Cell;
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

const NUM_CPUS: usize = 64;
pub(crate) const NUM_CLASSES: usize = 14; // 32 B .. 256 KiB slot sizes
const MIN_SLOT_BYTES: usize = 32;
const HEADER_BYTES: usize = 16;
pub(crate) const MAX_SLAB_PAYLOAD: usize = (MIN_SLOT_BYTES << (NUM_CLASSES - 1)) - HEADER_BYTES;
const WIN64_SLAB_MAGIC: u32 = 0x5736_534C; // "W6SL"
const CHUNK_PAGES_HUGE: u64 = 512; // 2 MiB
const CHUNK_PAGES_FALLBACK: u64 = 64; // 256 KiB

#[repr(C, align(16))]
struct SlabHeader {
    magic: u32,
    class_idx: u16,
    owner_cpu: u16,
    orig_size: u64,
}

#[inline]
pub(crate) const fn slot_bytes(class_idx: usize) -> usize {
    MIN_SLOT_BYTES << class_idx
}

#[inline]
pub(crate) const fn payload_capacity(class_idx: usize) -> usize {
    slot_bytes(class_idx) - HEADER_BYTES
}

#[inline]
pub(crate) fn class_for_payload(size: usize) -> Option<usize> {
    let total = size.max(1).checked_add(HEADER_BYTES)?;
    if total > slot_bytes(NUM_CLASSES - 1) {
        return None;
    }
    let rounded = total.max(MIN_SLOT_BYTES).next_power_of_two();
    Some((rounded / MIN_SLOT_BYTES).ilog2() as usize)
}

#[repr(align(64))]
struct CpuSlab {
    local_free: [Cell<*mut u8>; NUM_CLASSES],
    bump_cur: Cell<usize>,
    bump_end: Cell<usize>,
    remote_free: [AtomicPtr<u8>; NUM_CLASSES],
}

// SAFETY: `local_free`, `bump_cur`, and `bump_end` are only accessed by the
// owning CPU with local interrupts masked; `remote_free` uses lock-free atomics.
unsafe impl Sync for CpuSlab {}

impl CpuSlab {
    const fn new() -> Self {
        Self {
            local_free: [const { Cell::new(ptr::null_mut()) }; NUM_CLASSES],
            bump_cur: Cell::new(0),
            bump_end: Cell::new(0),
            remote_free: [const { AtomicPtr::new(ptr::null_mut()) }; NUM_CLASSES],
        }
    }

    fn reset(&self) {
        for cell in &self.local_free {
            cell.set(ptr::null_mut());
        }
        self.bump_cur.set(0);
        self.bump_end.set(0);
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
    const fn new(v: T) -> Self { Self(std::sync::Mutex::new(v)) }
    fn lock(&self) -> std::sync::MutexGuard<'_, T> { self.0.lock().unwrap() }
}

struct SlabState {
    cpus: [CpuSlab; NUM_CPUS],
    free_chunks: ChunkLock<Vec<(usize, usize)>>,
}

impl SlabState {
    const fn new() -> Self {
        Self {
            cpus: [const { CpuSlab::new() }; NUM_CPUS],
            free_chunks: ChunkLock::new(Vec::new()),
        }
    }

    #[inline]
    unsafe fn next_link(slot: *mut u8) -> *mut *mut u8 {
        // SAFETY: every slot is >= 32 bytes (16-byte header + >= 16-byte payload),
        // 16-byte aligned, so `slot + 16` is 8-byte aligned and writable while free.
        unsafe { slot.add(HEADER_BYTES).cast::<*mut u8>() }
    }

    /// Try to allocate from this CPU's local/remote freelists or current bump chunk.
    /// Must be called on `cpu` with local preemption masked.
    fn try_alloc_local(&self, cpu: usize, class: usize, orig_size: usize) -> Option<*mut u8> {
        let slab = &self.cpus[cpu];
        let mut slot = slab.local_free[class].get();
        if slot.is_null() {
            let drained = slab.remote_free[class].swap(ptr::null_mut(), Ordering::AcqRel);
            if !drained.is_null() {
                slot = drained;
                // SAFETY: `drained` is a valid singly-linked list of freed slots of `class`.
                let next = unsafe { *Self::next_link(slot) };
                slab.local_free[class].set(next);
            }
        } else {
            // SAFETY: `slot` came from `local_free[class]` and is exclusively owned here.
            let next = unsafe { *Self::next_link(slot) };
            slab.local_free[class].set(next);
        }

        if slot.is_null() {
            let sz = slot_bytes(class);
            let cur = slab.bump_cur.get();
            let end = slab.bump_end.get();
            let avail = end.saturating_sub(cur);
            if avail < sz {
                // Recycle any remaining power-of-two tail slices so nothing is wasted.
                self.recycle_tail(slab, cur, end);
                slab.bump_cur.set(0);
                slab.bump_end.set(0);
                return None;
            }
            let batch_bytes = 65536usize.max(sz);
            let count = (batch_bytes / sz).min(avail / sz).clamp(1, 64);
            let slice_end = cur + count * sz;
            slab.bump_cur.set(slice_end);
            slot = cur as *mut u8;
            if count > 1 {
                let mut head = slab.local_free[class].get();
                for i in (1..count).rev() {
                    let node = (cur + i * sz) as *mut u8;
                    // SAFETY: `node` lies within the exclusively owned bump chunk slice.
                    unsafe {
                        node.cast::<SlabHeader>().write(SlabHeader {
                            magic: 0,
                            class_idx: class as u16,
                            owner_cpu: cpu as u16,
                            orig_size: 0,
                        });
                        *Self::next_link(node) = head;
                    }
                    head = node;
                }
                slab.local_free[class].set(head);
            }
        }

        // SAFETY: `slot` is exclusively owned, >= 32 bytes, 16-byte aligned.
        unsafe {
            slot.cast::<SlabHeader>().write(SlabHeader {
                magic: WIN64_SLAB_MAGIC,
                class_idx: class as u16,
                owner_cpu: cpu as u16,
                orig_size: orig_size as u64,
            });
            Some(slot.add(HEADER_BYTES))
        }
    }

    fn recycle_tail(&self, slab: &CpuSlab, mut cur: usize, end: usize) {
        for c in (0..NUM_CLASSES).rev() {
            let sz = slot_bytes(c);
            while end.saturating_sub(cur) >= sz {
                let node = cur as *mut u8;
                cur += sz;
                let head = slab.local_free[c].get();
                // SAFETY: `node` is exclusively owned inside this CPU's bump chunk.
                unsafe {
                    node.cast::<SlabHeader>().write(SlabHeader {
                        magic: 0,
                        class_idx: c as u16,
                        owner_cpu: 0,
                        orig_size: 0,
                    });
                    *Self::next_link(node) = head;
                }
                slab.local_free[c].set(node);
            }
        }
    }

    fn install_chunk_on_cpu(&self, cpu: usize, base: usize, end: usize) {
        let slab = &self.cpus[cpu];
        if slab.bump_cur.get() == slab.bump_end.get() {
            slab.bump_cur.set(base);
            slab.bump_end.set(end);
        } else {
            self.free_chunks.lock().push((base, end));
        }
    }

    fn free_ptr(&self, ptr_val: u64, cur_cpu: Option<usize>, mask: impl FnOnce(&dyn Fn())) -> bool {
        // Every slab slot is 32-byte aligned, so payload = slot + 16 always has (ptr & 31) == 16.
        // Page-aligned pointers (HEAP_LARGE / VirtualAlloc) never pass this check.
        if ptr_val < HEADER_BYTES as u64 || (ptr_val & 31) != HEADER_BYTES as u64 {
            return false;
        }
        let slot = (ptr_val - HEADER_BYTES as u64) as *mut u8;
        // SAFETY: caller passes a Win32 heap pointer; 16-byte aligned headers are
        // readable before every Win64 heap allocation (both FastHeapHeader and SlabHeader).
        let (class, owner) = unsafe {
            let hdr_ptr = slot.cast::<SlabHeader>();
            let hdr = hdr_ptr.read();
            if hdr.magic != WIN64_SLAB_MAGIC {
                return false;
            }
            let class = hdr.class_idx as usize;
            let owner = hdr.owner_cpu as usize;
            if class >= NUM_CLASSES || owner >= NUM_CPUS {
                return false;
            }
            (*hdr_ptr).magic = 0;
            (class, owner)
        };

        if cur_cpu == Some(owner) {
            mask(&|| {
                let slab = &self.cpus[owner];
                let head = slab.local_free[class].get();
                // SAFETY: `slot` is exclusively owned by this free operation.
                unsafe { *Self::next_link(slot) = head };
                slab.local_free[class].set(slot);
            });
        } else {
            let stack = &self.cpus[owner].remote_free[class];
            let mut head = stack.load(Ordering::Acquire);
            loop {
                // SAFETY: `slot` is exclusively owned until CAS succeeds; consumers only
                // drain the entire list with `swap(null)`, so ABA cannot occur.
                unsafe { *Self::next_link(slot) = head };
                match stack.compare_exchange_weak(head, slot, Ordering::Release, Ordering::Relaxed) {
                    Ok(_) => break,
                    Err(observed) => head = observed,
                }
            }
        }
        true
    }

    fn try_size(&self, ptr_val: u64) -> Option<usize> {
        if ptr_val < HEADER_BYTES as u64 || (ptr_val & 31) != HEADER_BYTES as u64 {
            return None;
        }
        let slot = (ptr_val - HEADER_BYTES as u64) as *const SlabHeader;
        // SAFETY: caller passes a live Win32 heap pointer.
        let hdr = unsafe { slot.read() };
        if hdr.magic == WIN64_SLAB_MAGIC && (hdr.class_idx as usize) < NUM_CLASSES {
            Some(hdr.orig_size as usize)
        } else {
            None
        }
    }

    fn try_realloc_in_place(&self, ptr_val: u64, new_size: usize, zero: bool) -> Option<u64> {
        if ptr_val < HEADER_BYTES as u64 || (ptr_val & 31) != HEADER_BYTES as u64 {
            return None;
        }
        let hdr_ptr = (ptr_val - HEADER_BYTES as u64) as *mut SlabHeader;
        // SAFETY: caller passes a live Win32 heap pointer.
        unsafe {
            let hdr = hdr_ptr.read();
            if hdr.magic != WIN64_SLAB_MAGIC {
                return None;
            }
            let class = hdr.class_idx as usize;
            if class >= NUM_CLASSES || new_size > payload_capacity(class) {
                return None;
            }
            let old_size = hdr.orig_size as usize;
            (*hdr_ptr).orig_size = new_size as u64;
            if zero && new_size > old_size {
                ptr::write_bytes((ptr_val as *mut u8).add(old_size), 0, new_size - old_size);
            }
            Some(ptr_val)
        }
    }
}

static STATE: SlabState = SlabState::new();

#[cfg(not(test))]
static CHUNKS: spin::Mutex<Vec<crate::arch::memory::owned::OwnedMapping>> =
    spin::Mutex::new(Vec::new());

#[cfg(not(test))]
fn refill_chunk(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
) -> Option<(usize, usize)> {
    if let Some(chunk) = STATE.free_chunks.lock().pop() {
        return Some(chunk);
    }
    let pages = frames
        .allocate(CHUNK_PAGES_HUGE, CHUNK_PAGES_HUGE)
        .or_else(|_| frames.allocate(CHUNK_PAGES_FALLBACK, 1))
        .ok()?;
    let mapping = host
        .map_owned(pages, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address() as usize;
    let end = base + mapping.bytes() as usize;
    CHUNKS.lock().push(mapping);
    Some((base, end))
}

/// Lock-free, GS-independent fast allocation path using the caller's pinned
/// CPU index (cached in the Win64 TEB). Returns `None` only when the CPU's
/// local/remote freelists and bump chunk are exhausted and a 2 MiB refill is
/// required under kernel GS.
#[cfg(not(test))]
#[inline]
pub(crate) fn alloc_fast(cpu: usize, size: usize, zero: bool) -> Option<u64> {
    let class = class_for_payload(size)?;
    if cpu >= NUM_CPUS {
        return None;
    }
    let alloc_size = size.max(1);
    let got = crate::arch::runtime::with_local_interrupts_masked(|| {
        STATE.try_alloc_local(cpu, class, alloc_size)
    })?;
    if zero {
        // SAFETY: `got` is exclusively owned with at least `alloc_size` writable bytes.
        unsafe { ptr::write_bytes(got, 0, alloc_size) };
    }
    Some(got as u64)
}

#[cfg(not(test))]
pub(crate) fn alloc(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    size: usize,
    zero: bool,
) -> Option<u64> {
    let cpu = crate::arch::runtime::current_cpu_index()?;
    if cpu >= NUM_CPUS {
        return None;
    }
    for _ in 0..2 {
        if let Some(addr) = alloc_fast(cpu, size, zero) {
            return Some(addr);
        }
        let (base, end) = refill_chunk(host, frames)?;
        crate::arch::runtime::with_local_interrupts_masked(|| {
            STATE.install_chunk_on_cpu(cpu, base, end);
        });
    }
    None
}

/// Lock-free, GS-independent free path using the caller's pinned CPU index.
#[cfg(not(test))]
#[inline]
pub(crate) fn free_on_cpu(cur: Option<usize>, ptr_val: u64) -> bool {
    STATE.free_ptr(ptr_val, cur, |f| {
        crate::arch::runtime::with_local_interrupts_masked(f);
    })
}

#[cfg(not(test))]
pub(crate) fn free(ptr_val: u64) -> bool {
    free_on_cpu(crate::arch::runtime::current_cpu_index(), ptr_val)
}

#[cfg(not(test))]
pub(crate) fn size(ptr_val: u64) -> Option<usize> {
    STATE.try_size(ptr_val)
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
    let chunks = core::mem::take(&mut *CHUNKS.lock());
    for mapping in chunks {
        let _ = host.unmap_owned(mapping);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_classes_cover_range_and_divide_2mib() {
        assert_eq!(class_for_payload(0), Some(0));
        assert_eq!(class_for_payload(16), Some(0));
        assert_eq!(class_for_payload(17), Some(1));
        assert_eq!(class_for_payload(48), Some(1));
        assert_eq!(class_for_payload(MAX_SLAB_PAYLOAD), Some(NUM_CLASSES - 1));
        assert_eq!(class_for_payload(MAX_SLAB_PAYLOAD + 1), None);
        for c in 0..NUM_CLASSES {
            assert_eq!((2 * 1024 * 1024) % slot_bytes(c), 0);
        }
    }

    #[test]
    fn local_alloc_free_cross_cpu_drain_and_inplace_realloc() {
        let state = SlabState::new();
        let mut backing = alloc::vec![0u128; (256 * 1024 + 4096) / 16];
        let raw_base = backing.as_mut_ptr() as usize;
        let base = (raw_base + 4095) & !4095;
        let end = base + 256 * 1024;
        state.install_chunk_on_cpu(1, base, end);

        let c = class_for_payload(40).unwrap();
        let p1 = state.try_alloc_local(1, c, 40).unwrap() as u64;
        let p2 = state.try_alloc_local(1, c, 40).unwrap() as u64;
        assert_eq!(p1 & 31, 16);
        assert_eq!(p2 & 31, 16);
        assert_ne!(p1, p2);
        assert_eq!(state.try_size(p1), Some(40));

        // In-place grow within 64-byte slot (48-byte payload cap) zeroes the delta.
        unsafe { ptr::write_bytes(p1 as *mut u8, 0xAA, 48) };
        assert_eq!(state.try_realloc_in_place(p1, 48, true), Some(p1));
        assert_eq!(state.try_size(p1), Some(48));
        let slice = unsafe { core::slice::from_raw_parts(p1 as *const u8, 48) };
        assert!(slice[..40].iter().all(|&b| b == 0xAA));
        assert!(slice[40..48].iter().all(|&b| b == 0));
        // Growing past payload capacity returns None.
        assert_eq!(state.try_realloc_in_place(p1, 49, false), None);

        // Local free returns immediately to local_free and is reused.
        assert!(state.free_ptr(p1, Some(1), |f| f()));
        assert!(!state.free_ptr(p1, Some(1), |f| f())); // double-free safely rejected
        assert_eq!(state.try_alloc_local(1, c, 32).unwrap() as u64, p1);

        // Cross-CPU free pushes to remote_free and is drained on owner CPU.
        assert!(state.free_ptr(p2, Some(2), |f| f()));
        // Drain local_free first, then remote_free hands p2 back.
        let mut seen_p2 = false;
        for _ in 0..128 {
            if let Some(p) = state.try_alloc_local(1, c, 40) {
                if p as u64 == p2 {
                    seen_p2 = true;
                    break;
                }
            }
        }
        assert!(seen_p2);
    }
}
