//! Keep the physical owners until the VM retires its last slab.
use crate::arch::memory::owned::OwnedMapping;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::vm_memory::{MemoryInfo, safe::*, wvm_create, wvm_virtual_query};
use spin::Mutex;
const PAGE_BYTES: u64 = 4096;
const CHUNK_BYTES: u64 = 2 * 1024 * 1024;
const CHUNK_PAGES: u64 = 512;

/// Minimum VirtualAlloc size routed through the slab (matches Windows 64 KiB granularity).
pub(crate) const MIN_VA_SLAB_BYTES: u64 = 64 * 1024;
/// Maximum size routed through the slab (512 KiB; 4 slots per 2 MiB chunk).
pub(crate) const MAX_VA_SLAB_BYTES: u64 = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlabQuery {
    pub(crate) alloc_base: u64,
    pub(crate) region_base: u64,
    pub(crate) region_size: u64,
    pub(crate) committed: bool,
}

#[derive(Default)]
struct Slabs {
    epoch: u64,
    generation: u64,
    chunks: Vec<OwnedMapping>,
}
static SLABS: Mutex<Slabs> = Mutex::new(Slabs {
    epoch: 0,
    generation: 0,
    chunks: Vec::new(),
});

fn with_slabs<T>(f: impl FnOnce(&mut Slabs) -> T) -> T {
    crate::win64_page_cache::with_vm(|| f(&mut SLABS.lock()))
}

impl Slabs {
    fn effect(&self, op: u32, a: u64, b: u64) -> u64 {
        match op {
            6 => {
                if !self.chunks.iter().any(|m| {
                    a >= m.address() && b <= CHUNK_BYTES && a - m.address() <= CHUNK_BYTES - b
                }) {
                    return 0;
                }
                // SAFETY: the live mapping covers this slot. VM admission excludes
                // reuse and teardown until this synchronous zero completes.
                unsafe { core::ptr::write_bytes(a as *mut u8, 0, b as usize) };
                1
            }
            19 => u64::from(!crate::win64_multiprocess::pipe_range_pinned(a, b as usize)),
            _ => 0,
        }
    }

    fn allocate(
        &mut self,
        cpu: usize,
        n: u64,
        heap: bool,
        spare: &mut Option<OwnedMapping>,
    ) -> Option<u64> {
        if n == 0
            || n > MAX_VA_SLAB_BYTES
            || n % PAGE_BYTES != 0
            || (!heap && n < MIN_VA_SLAB_BYTES)
        {
            return None;
        }
        if self.epoch == 0 {
            spare.as_ref()?;
            let r = wvm_create(u32::MAX, u64::MAX);
            if r.error != 0 {
                return None;
            }
            self.epoch = r.value;
        }
        let mut claimed = false;
        if spare.is_some() {
            self.chunks.try_reserve(1).ok()?
        }
        let mut host = |op, a, b, c, _, _| match op {
            1 if !claimed && a == 0 && b == CHUNK_BYTES && c == CHUNK_BYTES => {
                let Some(m) = spare.as_ref() else { return 0 };
                claimed = true;
                m.address()
            }
            3 if claimed && b == CHUNK_BYTES => 1,
            2 => {
                claimed = false;
                1
            }
            _ => self.effect(op, a, b),
        };
        let r = if heap {
            wvm_heap_alloc(self.epoch, &mut host, n, 8, cpu as u32, 0)
        } else {
            wvm_virtual_alloc(self.epoch, &mut host, 0, n, 0x3000, 4, cpu as u32)
        };
        if claimed {
            self.chunks.push(spare.take()?)
        }
        (r.error == 0).then_some(r.value)
    }

    fn query(&self, addr: u64) -> Option<SlabQuery> {
        if self.epoch == 0 {
            return None;
        }
        let mut m = MemoryInfo::default();
        let r = wvm_virtual_query(self.epoch, addr, 48, &mut m);
        (r.error == 0 && m.allocation != 0).then_some(SlabQuery {
            alloc_base: m.allocation,
            region_base: m.base,
            region_size: m.size,
            committed: m.state == 0x1000,
        })
    }
}
#[allow(dead_code)]
pub(crate) fn alloc_fast(cpu: usize, aligned: u64) -> Option<u64> {
    with_slabs(|s| s.allocate(cpu, aligned, false, &mut None))
}
fn refill(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
    heap: bool,
) -> Option<u64> {
    let (hit, generation) =
        with_slabs(|s| (s.allocate(cpu, aligned, heap, &mut None), s.generation));
    if hit.is_some() {
        return hit;
    }
    let phys = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let mut spare = Some(mapping);
    let result = with_slabs(|s| {
        let m = spare.as_ref()?;
        if m.address() % CHUNK_BYTES != 0 || m.bytes() != CHUNK_BYTES || s.generation != generation
        {
            return None;
        }
        s.allocate(cpu, aligned, heap, &mut spare)
    });
    if let Some(m) = spare {
        let _ = host.unmap_owned(m);
    }
    result
}
#[allow(dead_code)]
pub(crate) fn alloc_refill(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
) -> Option<u64> {
    refill(host, frames, cpu, aligned, false)
}
#[allow(dead_code)]
pub(crate) fn alloc_heap(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    cpu: usize,
    aligned: u64,
) -> Option<u64> {
    refill(host, frames, cpu, aligned, true)
}
#[allow(dead_code)]
pub(crate) fn heap_release(addr: u64) -> bool {
    with_slabs(|s| {
        s.epoch != 0
            && addr != 0
            && wvm_heap_free(
                s.epoch,
                &mut |op, a, b, _, _, _| s.effect(op, a, b),
                addr,
                0,
            )
            .error
                == 0
    })
}
fn free(addr: u64, size: u64, flags: u32) -> Option<bool> {
    with_slabs(|s| {
        s.query(addr)?;
        Some(
            wvm_virtual_free(
                s.epoch,
                &mut |op, a, b, _, _, _| s.effect(op, a, b),
                addr,
                size,
                flags,
            )
            .error
                == 0,
        )
    })
}
#[allow(dead_code)]
pub(crate) fn try_free_release(addr: u64, size: u64) -> Option<bool> {
    free(addr, size, 0x8000)
}
#[allow(dead_code)]
pub(crate) fn try_decommit(addr: u64, size: u64) -> Option<bool> {
    free(addr, size, 0x4000)
}
#[allow(dead_code)]
pub(crate) fn try_recommit(page_start: u64, aligned: u64) -> Option<bool> {
    with_slabs(|s| {
        s.query(page_start)?;
        Some(
            wvm_virtual_alloc(
                s.epoch,
                &mut |op, a, b, _, _, _| s.effect(op, a, b),
                page_start,
                aligned,
                0x1000,
                4,
                0,
            )
            .error
                == 0,
        )
    })
}
pub(crate) fn try_query(addr: u64) -> Option<SlabQuery> {
    with_slabs(|s| s.query(addr))
}
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    let old = with_slabs(|s| {
        if s.epoch != 0 && wvm_retire(s.epoch).error != 0 {
            return None;
        }
        let old = core::mem::take(s);
        s.generation = old.generation.wrapping_add(1);
        Some(old)
    });
    if let Some(old) = old {
        for m in old.chunks {
            let _ = host.unmap_owned(m);
        }
    }
}
