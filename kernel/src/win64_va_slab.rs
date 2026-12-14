//! Win64 VirtualAlloc & large-heap 2 MiB huge-page VA slab adapter backed by
//! the formally verified freestanding DerpL `va_folio` core (333 Z3 VCs, 0 trust).
//!
//! All free-list bitmaps, per-page commitment tracking, heap/VirtualAlloc
//! ownership separation, serialized zeroing tickets, and monotonic process
//! generations live in DerpL (`derpl/va_folio`). Rust retains only the 2 MiB
//! `OwnedMapping` handles and the zeroing writes outside DerpL locks.

use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::derpl_bridge::{self, VfVa};

const PAGE_BYTES: u64 = 4096;
const CHUNK_BYTES: u64 = 2 * 1024 * 1024;
const CHUNK_PAGES: u64 = 512;

/// Minimum VirtualAlloc size routed through the slab (matches Windows 64 KiB granularity).
pub(crate) const MIN_VA_SLAB_BYTES: u64 = 64 * 1024;
/// Maximum size routed through the slab (512 KiB; 4 slots per 2 MiB chunk).
pub(crate) const MAX_VA_SLAB_BYTES: u64 = 512 * 1024;

const STATUS_OK: u32 = 0;
const STATUS_MISS: u32 = 1;
const STATUS_BUSY: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlabQuery {
    pub(crate) alloc_base: u64,
    pub(crate) region_base: u64,
    pub(crate) region_size: u64,
    pub(crate) committed: bool,
}

static EPOCH: AtomicU64 = AtomicU64::new(0);
static ACTIVE_CHUNKS: AtomicU64 = AtomicU64::new(0);
static CHUNKS: spin::Mutex<Vec<crate::arch::memory::owned::OwnedMapping>> =
    spin::Mutex::new(Vec::new());

/// Zeroes every 4 KiB page whose bit is set in `(zero_lo, zero_hi)` starting
/// at `region` within `bytes`, then completes the DerpL busy ticket.
fn finish_zero_plan(va: VfVa) -> bool {
    if va.ticket == 0 {
        return true;
    }
    let mut ok = va.region >= 0x10000
        && (va.region & (PAGE_BYTES - 1)) == 0
        && va.bytes > 0
        && (va.bytes & (PAGE_BYTES - 1)) == 0;
    if ok {
        let total_pages = (va.bytes / PAGE_BYTES) as u32;
        let mut idx = 0u32;
        while idx < total_pages && idx < 128 {
            let bit = if idx < 64 {
                (va.zero_lo >> idx) & 1
            } else {
                (va.zero_hi >> (idx - 64)) & 1
            };
            if bit != 0 {
                let Some(page_va) = va.region.checked_add(u64::from(idx) * PAGE_BYTES) else {
                    ok = false;
                    break;
                };
                // SAFETY: `va.ticket` holds the slot busy in `va_folio`, preventing
                // concurrent reuse or chunk teardown until `vf_finish` completes,
                // and `page_va..page_va + PAGE_BYTES` lies inside a live 2 MiB `OwnedMapping`.
                unsafe {
                    ptr::write_bytes(page_va as *mut u8, 0, PAGE_BYTES as usize);
                }
            }
            idx += 1;
        }
    }
    derpl_bridge::vf_finish(va.ticket, ok) && ok
}

fn map_and_register(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    epoch: u64,
    cpu: usize,
    aligned: u64,
    heap: bool,
) -> Option<u64> {
    let phys = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address();
    if (base & (CHUNK_BYTES - 1)) != 0 {
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let mut chunks = CHUNKS.lock();
    if chunks.try_reserve(1).is_err() || EPOCH.load(Ordering::Acquire) != epoch {
        drop(chunks);
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let va = if heap {
        derpl_bridge::vf_heap_alloc(epoch, cpu, aligned, base)
    } else {
        derpl_bridge::vf_register_chunk(epoch, cpu, aligned, base)
    };
    if va.status != STATUS_OK {
        drop(chunks);
        let _ = host.unmap_owned(mapping);
        return None;
    }
    chunks.push(mapping);
    ACTIVE_CHUNKS.fetch_add(1, Ordering::Release);
    drop(chunks);
    // Fresh 2 MiB frames from `Frames::allocate` are already zeroed; still complete
    // any ticket if ever emitted.
    if finish_zero_plan(va) {
        Some(va.base)
    } else {
        None
    }
}

/// Fast path for `VirtualAlloc(NULL, aligned <= 512 KiB, RW)`.
#[inline]
pub(crate) fn alloc_fast(cpu: usize, aligned: u64) -> Option<u64> {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 || derpl_bridge::vf_size_class(aligned) >= 8 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    let va = derpl_bridge::vf_alloc_fast(epoch, cpu, aligned);
    if va.status == STATUS_OK && finish_zero_plan(va) {
        Some(va.base)
    } else {
        None
    }
}

/// Slow path under kernel GS: search existing chunks or map a fresh 2 MiB `OwnedMapping`.
pub(crate) fn alloc_refill(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
) -> Option<u64> {
    if derpl_bridge::vf_size_class(aligned) >= 8 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    let va = derpl_bridge::vf_alloc_fast(epoch, cpu, aligned);
    if va.status == STATUS_OK {
        return finish_zero_plan(va).then_some(va.base);
    }
    let va = derpl_bridge::vf_alloc_refill(epoch, cpu, aligned);
    if va.status == STATUS_OK {
        return finish_zero_plan(va).then_some(va.base);
    }
    if va.status != STATUS_MISS {
        return None;
    }
    map_and_register(host, frames, epoch, cpu, aligned, false)
}

/// Heap-owned slab allocation (distinct from `VirtualAlloc` so `VirtualFree` cannot
/// release a `HeapBacking::Slab` block).
pub(crate) fn alloc_heap(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
) -> Option<u64> {
    if derpl_bridge::vf_size_class(aligned) >= 8 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    let va = derpl_bridge::vf_heap_alloc(epoch, cpu, aligned, 0);
    if va.status == STATUS_OK {
        return finish_zero_plan(va).then_some(va.base);
    }
    if va.status != STATUS_MISS {
        return None;
    }
    map_and_register(host, frames, epoch, cpu, aligned, true)
}

#[inline]
pub(crate) fn heap_release(addr: u64) -> bool {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 {
        return false;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    derpl_bridge::vf_heap_release(epoch, addr) == STATUS_OK
}

#[inline]
pub(crate) fn try_free_release(addr: u64, size: u64) -> Option<bool> {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    match derpl_bridge::vf_try_free_release(epoch, addr, size) {
        STATUS_OK => Some(true),
        STATUS_MISS => None,
        _ => Some(false),
    }
}

#[inline]
pub(crate) fn try_decommit(addr: u64, size: u64) -> Option<bool> {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    match derpl_bridge::vf_try_decommit(epoch, addr, size) {
        STATUS_OK => Some(true),
        STATUS_MISS => None,
        _ => Some(false),
    }
}

#[inline]
pub(crate) fn try_recommit(page_start: u64, aligned: u64) -> Option<bool> {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    let va = derpl_bridge::vf_try_recommit(epoch, page_start, aligned);
    match va.status {
        STATUS_OK => Some(finish_zero_plan(va)),
        STATUS_MISS => None,
        _ => Some(false),
    }
}

#[inline]
pub(crate) fn try_query(addr: u64) -> Option<SlabQuery> {
    if ACTIVE_CHUNKS.load(Ordering::Acquire) == 0 {
        return None;
    }
    let epoch = EPOCH.load(Ordering::Acquire);
    let va = derpl_bridge::vf_try_query(epoch, addr);
    if va.status != STATUS_OK {
        return None;
    }
    Some(SlabQuery {
        alloc_base: va.base,
        region_base: va.region,
        region_size: va.bytes,
        committed: va.committed != 0,
    })
}

/// Retire every 2 MiB VA slab chunk on Win64 process exit (zero leaks).
/// Waits briefly if a zeroing ticket is still completing before unmapping.
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    let detached = loop {
        let mut chunks = CHUNKS.lock();
        let epoch = EPOCH.load(Ordering::Acquire);
        match derpl_bridge::vf_reset_process(epoch) {
            STATUS_OK => {
                EPOCH.store(derpl_bridge::vf_generation(), Ordering::Release);
                ACTIVE_CHUNKS.store(0, Ordering::Release);
                break core::mem::take(&mut *chunks);
            }
            STATUS_BUSY => {
                drop(chunks);
                core::hint::spin_loop();
            }
            _ => {
                // Already advanced or no chunks registered for this epoch.
                EPOCH.store(derpl_bridge::vf_generation(), Ordering::Release);
                break Vec::new();
            }
        }
    };
    for mapping in detached {
        let _ = host.unmap_owned(mapping);
    }
}
