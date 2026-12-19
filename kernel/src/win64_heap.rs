//! Process heap mapping owners and slot callbacks. Guest pointers never
//! supply the allocator's links or directory entries.
extern crate alloc;

use crate::derpl_bridge as wh;
use alloc::vec::Vec;
use aluminos_win64::derpl_ffi::vm_memory::{Reply, SlotUpdate, safe::*, wvm_create};
use spin::Mutex;

pub(crate) const NUM_CLASSES: usize = 32;
pub(crate) const CLASS_SIZES: [usize; NUM_CLASSES] = [
    16, 32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 512, 640, 768, 1024, 1280,
    1536, 2048, 3072, 4096, 6144, 8192, 12288, 16384, 32768, 65536, 131072, 262144, 524288,
];
#[cfg(test)]
const CLASS_16K: usize = 26;
pub(crate) const MAX_SLAB_PAYLOAD: usize = CLASS_SIZES[NUM_CLASSES - 1]; // 512 KiB

const CHUNK_SHIFT: u32 = 21;
const CHUNK_BYTES: usize = 1 << CHUNK_SHIFT; // 2 MiB
#[cfg(not(test))]
const CHUNK_PAGES: u64 = (CHUNK_BYTES / 4096) as u64; // 512
#[cfg(test)]
const SUBPAGE_BYTES: usize = 16384;
const MAX_ACTIVE_CHUNKS: usize = 1024;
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

#[cfg(test)]
fn align_for_class(class: usize) -> usize {
    if class <= CLASS_16K {
        SUBPAGE_BYTES
    } else {
        let sz = aluminos_win64::derpl_ffi::vm_memory::wvm_heap_width(class as u32) as usize;
        if sz < 65536 { sz } else { 65536 }
    }
}

extern "C" fn allocate(page: u64, addr: u64) -> SlotUpdate {
    let r = wh::wh_slot_alloc(page, addr);
    SlotUpdate {
        ok: r.ok,
        empty: r.subpage_empty,
        count: r.live_count,
    }
}
extern "C" fn release_slot(page: u64, addr: u64) -> SlotUpdate {
    let r = wh::wh_slot_free(page, addr);
    SlotUpdate {
        ok: r.ok,
        empty: r.subpage_empty,
        count: r.live_count,
    }
}
const OPS: SafeSlabOps = SafeSlabOps {
    generation: Some(wh::wh_generation),
    register: Some(wh::wh_chunk_register),
    retire: Some(wh::wh_chunk_retire),
    claim: Some(wh::wh_subpage_claim),
    release: Some(wh::wh_subpage_release),
    allocate: Some(allocate),
    recycle: Some(wh::wh_slot_recycle),
    free: Some(release_slot),
};

struct Chunk {
    #[cfg(not(test))]
    mapping: crate::arch::memory::owned::OwnedMapping,
    base: u64,
    retired: bool,
}
struct Arena {
    epoch: u64,
    chunks: Vec<Chunk>,
    spare: Option<Chunk>,
}
static STATE: Mutex<Arena> = Mutex::new(Arena {
    epoch: 0,
    chunks: Vec::new(),
    spare: None,
});
fn locked<T>(f: impl FnOnce(&mut Arena) -> T) -> T {
    crate::win64_page_cache::with_vm(|| f(&mut STATE.lock()))
}
impl Arena {
    fn start(&mut self) -> Option<()> {
        if self.epoch != 0 {
            return Some(());
        }
        let r = wvm_create(u32::MAX - 1, u64::MAX);
        if r.error != 0 {
            return None;
        }
        if wvm_bind_slabs(r.value, OPS).error != 0 {
            wvm_retire(r.value);
            return None;
        }
        self.epoch = r.value;
        Some(())
    }
    fn covers(&self, addr: u64, n: u64) -> bool {
        n <= CHUNK_BYTES as u64
            && self
                .chunks
                .iter()
                .any(|c| !c.retired && addr >= c.base && addr - c.base <= CHUNK_BYTES as u64 - n)
    }
    fn effect(&mut self, op: u32, a: u64, b: u64, c: u64) -> u64 {
        match op {
            1 if a == 0 && b == CHUNK_BYTES as u64 && c == b => {
                let Some(chunk) = self.spare.take() else {
                    return 0;
                };
                let base = chunk.base;
                self.chunks.push(chunk);
                base
            }
            2 => {
                if let Some(chunk) = self.chunks.iter_mut().find(|m| m.base == a) {
                    chunk.retired = true;
                    return 1;
                }
                0
            }
            3 => u64::from(self.covers(a, b)),
            6 if self.covers(a, b) => {
                // SAFETY: the live owner covers the slot, held exclusively until allocation returns.
                unsafe { core::ptr::write_bytes(a as *mut u8, 0, b as usize) }
                1
            }
            7 if self.covers(a, c) && self.covers(b, c) => {
                // SAFETY: both live slots are pinned by the engine during this synchronous copy.
                unsafe { core::ptr::copy(b as *const u8, a as *mut u8, c as usize) }
                1
            }
            19 => u64::from(!crate::win64_multiprocess::pipe_range_pinned(a, b as usize)),
            _ => 0,
        }
    }
    fn run(
        &mut self,
        f: impl FnOnce(u64, &mut dyn FnMut(u32, u64, u64, u64, u64, u64) -> u64) -> Reply,
    ) -> Option<u64> {
        if self.epoch == 0 {
            return None;
        }
        let r = f(self.epoch, &mut |op, a, b, c, _, _| {
            self.effect(op, a, b, c)
        });
        (r.error == 0).then_some(r.value)
    }
    fn alloc(&mut self, teb: u64, size: usize, zero: bool) -> Option<u64> {
        class_for_size(size)?;
        self.run(|e, mut h| {
            wvm_heap_alloc(
                e,
                &mut h,
                size.max(1) as u64,
                if zero { 8 } else { 0 },
                0,
                teb,
            )
        })
    }
    fn realloc(&mut self, teb: u64, old: u64, n: usize, zero: bool, in_place: bool) -> Option<u64> {
        if old == 0 || n > MAX_SLAB_PAYLOAD {
            return None;
        }
        let flags = u32::from(zero) * 8 | u32::from(in_place) * 16;
        self.run(|e, mut h| wvm_heap_realloc(e, &mut h, old, n.max(1) as u64, flags, 0, teb))
    }
    fn flush(&mut self, teb: u64) {
        self.run(|e, mut h| wvm_flush_teb(e, &mut h, teb));
    }
    fn reset(&mut self) -> Option<Vec<Chunk>> {
        let generation = wh::wh_generation();
        if self.epoch != 0 {
            self.run(|e, mut h| wvm_retire_with(e, &mut h))?;
            self.epoch = 0;
        }
        if !wh::wh_reset_process(generation) {
            return None;
        }
        self.spare = None;
        Some(core::mem::take(&mut self.chunks))
    }
    fn refill(
        &mut self,
        epoch: u64,
        chunk: Chunk,
        teb: u64,
        size: usize,
        zero: bool,
    ) -> (Option<u64>, Option<Chunk>) {
        if wh::wh_generation() != epoch
            || self.chunks.len() >= MAX_ACTIVE_CHUNKS
            || self.chunks.try_reserve(1).is_err()
            || self.start().is_none()
        {
            return (None, Some(chunk));
        }
        let base = chunk.base;
        self.spare = Some(chunk);
        let result = self.alloc(teb, size, zero);
        let unused = self.spare.take().or_else(|| {
            let last = self.chunks.last()?;
            (last.base == base && last.retired)
                .then(|| self.chunks.pop())
                .flatten()
        });
        (result, unused)
    }
}
pub(crate) fn alloc_teb_fast(teb_va: u64, size: usize, zero: bool) -> Option<u64> {
    if teb_va == 0 {
        return None;
    }
    locked(|a| a.alloc(teb_va, size, zero))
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
    locked(|a| a.realloc(teb_va, old_ptr, new_size, zero, false))
}
#[cfg(not(test))]
pub(crate) fn alloc_with_teb(
    host: &crate::acpi_host::BootstrapHost,
    frames: &'static crate::frame_owner::Frames,
    teb_va: u64,
    size: usize,
    zero: bool,
) -> Option<u64> {
    class_for_size(size)?;
    let epoch = wh::wh_generation();
    if let Some(addr) = locked(|a| a.alloc(teb_va, size, zero)) {
        return Some(addr);
    }
    let phys = frames.allocate(CHUNK_PAGES, CHUNK_PAGES).ok()?;
    let mapping = host
        .map_owned(phys, crate::arch::memory::owned::Layout::Plain)
        .ok()?;
    let base = mapping.address();
    if mapping.bytes() != CHUNK_BYTES as u64 || base % CHUNK_BYTES as u64 != 0 {
        let _ = host.unmap_owned(mapping);
        return None;
    }
    let (result, unused) = locked(|a| {
        a.refill(
            epoch,
            Chunk {
                mapping,
                base,
                retired: false,
            },
            teb_va,
            size,
            zero,
        )
    });
    if let Some(chunk) = unused {
        let _ = host.unmap_owned(chunk.mapping);
    }
    result
}
pub(crate) fn free_teb_fast(_teb_va: u64, ptr_val: u64) -> bool {
    ptr_val != 0
        && locked(|a| {
            a.run(|e, mut h| wvm_heap_free(e, &mut h, ptr_val, 0))
                .is_some()
        })
}
#[cfg(not(test))]
pub(crate) fn flush_teb(teb_va: u64) {
    if teb_va == 0 {
        return;
    }
    locked(|a| a.flush(teb_va));
    if let Some((host, _)) = crate::win64_runtime::isolated_host() {
        while let Some(chunk) = locked(|a| {
            a.chunks
                .iter()
                .position(|m| m.retired)
                .map(|i| a.chunks.swap_remove(i))
        }) {
            let _ = host.unmap_owned(chunk.mapping);
        }
    }
}
pub(crate) fn size(ptr_val: u64) -> Option<usize> {
    locked(|a| {
        a.run(|e, mut h| wvm_heap_size(e, &mut h, ptr_val, 0))
            .map(|n| n as usize)
    })
}
pub(crate) fn contains_range(addr: u64, len: usize) -> bool {
    len != 0
        && locked(|a| {
            a.run(|e, mut h| wvm_heap_size(e, &mut h, addr, len as u64))
                .is_some()
        })
}
pub(crate) fn try_realloc_in_place(ptr_val: u64, new_size: usize, zero: bool) -> Option<u64> {
    locked(|a| a.realloc(0, ptr_val, new_size, zero, true))
}
#[cfg(not(test))]
#[allow(dead_code)]
pub(crate) fn validate(heap: u64, mem: u64) -> bool {
    if heap != crate::win64_runtime::cp2077::process_heap() {
        return false;
    }
    if mem != 0 {
        return size(mem).is_some() && wh::wh_validate_ptr(mem).valid;
    }
    locked(|a| {
        a.chunks
            .iter()
            .all(|c| c.retired || wh::wh_chunk_lookup(c.base) != 0)
    })
}
#[cfg(not(test))]
pub(crate) fn reset_process(host: &crate::acpi_host::BootstrapHost) {
    if let Some(chunks) = locked(Arena::reset) {
        for c in chunks {
            let _ = host.unmap_owned(c.mapping);
        }
        // The small-object arena may have been the last live VM space.
        crate::win64_page_cache::shutdown();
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
            retired: false,
        }
    }
    fn fixture(test: impl FnOnce(u64, &mut [u8])) {
        let _guard = SERIAL.lock().unwrap();
        let mut backing = alloc::vec![0u8;2*CHUNK_BYTES];
        let raw = backing.as_mut_ptr() as usize;
        let base = raw.next_multiple_of(CHUNK_BYTES);
        locked(|a| {
            a.start().unwrap();
            a.spare = Some(chunk(base as u64));
        });
        test(base as u64, &mut backing[base - raw..][..CHUNK_BYTES]);
        locked(Arena::reset).unwrap();
    }
    fn alloc(n: usize) -> u64 {
        alloc_teb_fast(1, n, false).unwrap()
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
            locked(|a| a.flush(1));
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
            assert_eq!(wh::wh_chunk_register(epoch, base), 0);
            locked(|a| a.flush(1));
            assert_ne!(wh::wh_chunk_lookup(base), 0);
            assert!(free_teb_fast(1, addr));
            assert!(!wh::wh_validate_ptr(addr).valid);
            assert_eq!(alloc(65536), addr);
            assert!(free_teb_fast(1, addr));
            locked(|a| a.flush(1));
            assert_eq!(wh::wh_chunk_lookup(base), 0);
            let mut old = locked(Arena::reset).unwrap();
            assert!(old.pop().unwrap().retired);
            assert_eq!(size(addr), None);
            assert!(!wh::wh_reset_process(epoch));
            assert!(
                locked(|a| a.refill(epoch, chunk(base), 1, 32, false))
                    .0
                    .is_none()
            );
            assert_eq!(
                locked(|a| a.refill(epoch + 1, chunk(base), 1, 32, false)).0,
                Some(addr)
            );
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
            assert!(wh::wh_validate_ptr(base).valid);
            assert!(!wh::wh_validate_ptr(base + 340 * 48).valid);
            assert_eq!(size(base + 340 * 48), None);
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
            for i in 1..=MAX_ACTIVE_CHUNKS {
                assert_ne!(wh::wh_chunk_register(epoch, (i * CHUNK_BYTES) as u64), 0);
            }
            assert_eq!(alloc_teb_fast(1, 0, false), None);
            assert_eq!(wh::wh_chunk_lookup(base), 0);
            assert!(locked(|a| a.chunks.iter().all(|c| c.retired)));
            locked(Arena::reset).unwrap();
            assert_eq!(
                locked(|a| a.refill(epoch + 1, chunk(base), 1, 0, false)).0,
                Some(base)
            );
            assert_eq!(size(base), Some(1));
        });
    }
}
