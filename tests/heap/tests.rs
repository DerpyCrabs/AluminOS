#[path = "../../kernel/src/heap.rs"]
mod heap;
use core::alloc::{GlobalAlloc, Layout};
use heap::{ARENA_BYTES, BootstrapHeap, InitError};

fn ready(heap: &'static BootstrapHeap) {
    let start = heap as *const BootstrapHeap as u64;
    let end = start + core::mem::size_of::<BootstrapHeap>() as u64;
    // Host-only stand-in for the kernel's retained-image mapping proof. Each
    // test owns a different static arena backed by ordinary process RAM.
    unsafe { heap.init(start, end).unwrap() };
}

#[test]
fn uninitialized_and_one_shot() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    let layout = Layout::from_size_align(1, 1).unwrap();
    unsafe {
        assert!(HEAP.alloc(layout).is_null());
        ready(&HEAP);
        let (start, end) = HEAP.arena_virtual_extent();
        assert_eq!(HEAP.init(start, end), Err(InitError::AlreadyTaken));
        let p = HEAP.alloc(layout);
        assert!(!p.is_null());
        HEAP.dealloc(p, layout);
    }
}

#[test]
fn invalid_coverage_consumes_initialization() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    let (start, end) = HEAP.arena_virtual_extent();
    unsafe {
        assert_eq!(HEAP.init(start + 1, end), Err(InitError::ImageRange));
        assert_eq!(HEAP.init(start, end), Err(InitError::AlreadyTaken));
        assert!(HEAP.alloc(Layout::new::<u64>()).is_null());
    }
}

#[test]
fn layouts_alignment_and_nonoverlap() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    let mut live: Vec<(*mut u8, Layout)> = Vec::new();
    unsafe {
        for align in [1, 2, 8, 16, 32, 256, 4096, 65536] {
            for size in [1, 15, 16, 17, 63, 4097] {
                let layout = Layout::from_size_align(size, align).unwrap();
                assert!(HEAP.can_allocate(layout));
                let p = HEAP.alloc(layout);
                assert!(!p.is_null());
                assert_eq!(p as usize % align, 0);
                for &(previous, old) in &live {
                    assert!(
                        p as usize + size <= previous as usize
                            || previous as usize + old.size() <= p as usize
                    );
                }
                p.write_bytes(0xA5, size);
                live.push((p, layout));
            }
        }
        for (p, layout) in live {
            assert!((0..layout.size()).all(|i| p.add(i).read() == 0xA5));
            HEAP.dealloc(p, layout);
        }
    }
}

#[test]
fn exhaustion_reuse_and_bidirectional_coalescing() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    let quarter = Layout::from_size_align(ARENA_BYTES / 4, 4096).unwrap();
    let half = Layout::from_size_align(ARENA_BYTES / 2, 4096).unwrap();
    let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
    unsafe {
        let blocks = [
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
        ];
        assert!(blocks.iter().all(|p| !p.is_null()));
        assert!(HEAP.alloc(Layout::new::<u8>()).is_null());
        HEAP.dealloc(blocks[1], quarter);
        HEAP.dealloc(blocks[2], quarter);
        let joined = HEAP.alloc(half);
        assert_eq!(joined, blocks[1]);
        HEAP.dealloc(blocks[3], quarter);
        HEAP.dealloc(blocks[0], quarter);
        HEAP.dealloc(joined, half);
        let all = HEAP.alloc(full);
        assert_eq!(all, blocks[0]);
        HEAP.dealloc(all, full);
        assert_eq!(HEAP.alloc(full), all);
    }
}

#[test]
fn oversized_requests_do_not_consume_space() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    unsafe {
        assert!(
            HEAP.alloc(Layout::from_size_align(ARENA_BYTES + 1, 1).unwrap())
                .is_null()
        );
        assert!(
            HEAP.alloc(Layout::from_size_align(isize::MAX as usize, 1).unwrap())
                .is_null()
        );
        let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
        let p = HEAP.alloc(full);
        assert!(!p.is_null());
        HEAP.dealloc(p, full);
    }
}

#[test]
fn zeroed_and_realloc_preserve_contents() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    unsafe {
        let small = Layout::from_size_align(37, 64).unwrap();
        let p = HEAP.alloc_zeroed(small);
        assert!(!p.is_null());
        assert!((0..37).all(|i| p.add(i).read() == 0));
        p.write_bytes(0x5A, 37);
        let larger = HEAP.realloc(p, small, 200);
        assert!(!larger.is_null());
        assert_eq!(larger as usize % 64, 0);
        assert!((0..37).all(|i| larger.add(i).read() == 0x5A));
        HEAP.dealloc(larger, Layout::from_size_align(200, 64).unwrap());
    }
}

fn region(bytes: usize) -> heap::Region {
    let layout = Layout::from_size_align(bytes, 4096).unwrap();
    // Host RAM is permanently retained, never a fabricated physical owner.
    let pointer = unsafe { std::alloc::alloc_zeroed(layout) };
    assert!(!pointer.is_null());
    heap::Region::prepare(pointer, bytes).unwrap()
}

#[test]
fn demand_region_returns_owned_pages_only_after_last_free() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    #[repr(align(4096))]
    struct Pages([u8; 8192]);
    impl Drop for Pages {
        fn drop(&mut self) { DROPS.fetch_add(1, Ordering::SeqCst); }
    }

    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    let mut pages = Box::new(Pages([0; 8192]));
    let mut region = heap::Region::prepare(pages.0.as_mut_ptr(), pages.0.len()).unwrap();
    region.retain(pages, true);
    let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
    let page = Layout::from_size_align(4096, 4096).unwrap();
    unsafe {
        let bootstrap = HEAP.alloc(full);
        assert!(!bootstrap.is_null());
        HEAP.publish(region).unwrap();
        let a = HEAP.alloc(page);
        let b = HEAP.alloc(page);
        assert!(!a.is_null() && !b.is_null() && a != b);
        HEAP.dealloc(a, page);
        assert_eq!(DROPS.load(Ordering::SeqCst), 0);
        HEAP.dealloc(b, page);
        assert_eq!(DROPS.load(Ordering::SeqCst), 1);
        assert_eq!(HEAP.capacity_bytes(), ARENA_BYTES);
        assert!(HEAP.alloc(page).is_null());
        HEAP.dealloc(bootstrap, full);
    }
}

#[test]
fn growth_font_sized_allocations_and_recovery() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
    let font = Layout::from_size_align(19_011_464, 4096).unwrap();
    unsafe {
        let bootstrap = HEAP.alloc(full);
        assert!(!bootstrap.is_null());
        assert!(HEAP.alloc(font).is_null());
        HEAP.publish(region(32 * 1024 * 1024)).unwrap();
        HEAP.publish(region(32 * 1024 * 1024)).unwrap();
        assert_eq!(HEAP.capacity_bytes(), ARENA_BYTES + 64 * 1024 * 1024);
        let a = HEAP.alloc(font);
        let b = HEAP.alloc(font);
        assert!(!a.is_null() && !b.is_null());
        assert_ne!(a, b);
        assert_eq!(a as usize % 4096, 0);
        a.write_bytes(0x69, font.size());
        b.write_bytes(0x96, font.size());
        assert_eq!(a.add(font.size() - 1).read(), 0x69);
        assert_eq!(b.add(font.size() - 1).read(), 0x96);
        HEAP.dealloc(a, font);
        HEAP.dealloc(b, font);
        HEAP.dealloc(bootstrap, full);
        assert_eq!(HEAP.used_bytes(), 0);
        // Exercise the same retained regions while peers allocate and publish.
        let before=HEAP.capacity_bytes();
        let barrier=std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for worker in 0..4u8 {
                let barrier=&barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let layout=Layout::from_size_align(4096,4096).unwrap();
                    for _ in 0..16 {
                        let live=HEAP.alloc(layout);assert!(!live.is_null());
                        live.write_bytes(worker,layout.size());
                        HEAP.publish(region(65536)).unwrap();
                        assert!((0..layout.size()).all(|i|live.add(i).read()==worker));
                        HEAP.dealloc(live,layout);
                    }
                });
            }
        });
        assert_eq!(HEAP.capacity_bytes(),before+4*16*65536);
        assert_eq!(HEAP.used_bytes(),0);
    }
}

#[test]
fn dynamic_coalescence_alignment_and_exhaustion() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    unsafe {
        let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
        let bootstrap = HEAP.alloc(full);
        HEAP.publish(region(65536)).unwrap();
        let quarter = Layout::from_size_align(16384, 4096).unwrap();
        let half = Layout::from_size_align(32768, 4096).unwrap();
        let blocks = [
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
            HEAP.alloc(quarter),
        ];
        assert!(blocks.iter().all(|p| !p.is_null()));
        assert!(HEAP.alloc(Layout::new::<u8>()).is_null());
        HEAP.dealloc(blocks[2], quarter);
        HEAP.dealloc(blocks[1], quarter);
        let joined = HEAP.alloc(half);
        assert_eq!(joined, blocks[1]);
        HEAP.dealloc(blocks[0], quarter);
        HEAP.dealloc(blocks[3], quarter);
        HEAP.dealloc(joined, half);
        let aligned = Layout::from_size_align(17, 32768).unwrap();
        let p = HEAP.alloc_zeroed(aligned);
        assert!(!p.is_null());
        assert_eq!(p as usize % 32768, 0);
        assert!((0..17).all(|i| p.add(i).read() == 0));
        p.write_bytes(0x55, 17);
        let q = HEAP.realloc(p, aligned, 100);
        assert!(!q.is_null());
        assert!((0..17).all(|i| q.add(i).read() == 0x55));
        HEAP.dealloc(q, Layout::from_size_align(100, 32768).unwrap());
        HEAP.dealloc(bootstrap, full);
        assert_eq!(HEAP.used_bytes(), 0);
    }
}

#[test]
fn growth_rejects_invalid_bounds_overlap_and_capacity() {
    use heap::GrowError;
    for (base, bytes) in [
        (0, 4096),
        (1, 4096),
        (4096, 0),
        (4096, 4095),
        (usize::MAX - 4095, 4096),
        (4096, (isize::MAX as usize) + 1),
    ] {
        assert!(matches!(
            heap::Region::prepare(core::ptr::without_provenance_mut(base), bytes),
            Err(GrowError::InvalidRange)
        ));
    }
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    unsafe {
        assert_eq!(HEAP.publish(region(4096)), Err(GrowError::NotReady));
        ready(&HEAP);
        let (base, _) = HEAP.arena_virtual_extent();
        assert_eq!(
            HEAP.publish(
                heap::Region::prepare(core::ptr::without_provenance_mut(base as usize), 4096)
                    .unwrap()
            ),
            Err(GrowError::Overlap)
        );
        // The rejected duplicate is never dereferenced or published.
        let owned = region(4096);
        let base = owned.base();
        HEAP.publish(owned).unwrap();
        assert_eq!(
            HEAP.publish(heap::Region::prepare(base, 4096).unwrap()),
            Err(GrowError::Overlap)
        );
        for _ in 1..257 {
            HEAP.publish(region(4096)).unwrap();
        }
        assert_eq!(
            HEAP.capacity_bytes(),
            ARENA_BYTES + 257 * 4096
        );
    }
}

#[test]
fn dynamic_unwind_and_failed_realloc_preserve_baseline() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    ready(&HEAP);
    struct Allocation(*mut u8, Layout);
    impl Drop for Allocation {
        fn drop(&mut self) {
            unsafe { HEAP.dealloc(self.0, self.1) };
        }
    }
    unsafe {
        let full = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
        let bootstrap = Allocation(HEAP.alloc(full), full);
        assert!(!bootstrap.0.is_null());
        HEAP.publish(region(4096)).unwrap();
        let baseline = HEAP.used_bytes();
        let caught = std::panic::catch_unwind(|| {
            let layout = Layout::from_size_align(128, 64).unwrap();
            let allocation = Allocation(HEAP.alloc(layout), layout);
            assert!(!allocation.0.is_null());
            allocation.0.write_bytes(0xA7, 128);
            assert!(HEAP.realloc(allocation.0, layout, 8192).is_null());
            assert!((0..128).all(|i| allocation.0.add(i).read() == 0xA7));
            panic!("component failure");
        });
        assert!(caught.is_err());
        assert_eq!(HEAP.used_bytes(), baseline);
        let fresh = Layout::from_size_align(4096, 4096).unwrap();
        let fresh = Allocation(HEAP.alloc(fresh), fresh);
        assert!(!fresh.0.is_null());
        drop(fresh);
        assert_eq!(HEAP.used_bytes(), baseline);
        drop(bootstrap);
        assert_eq!(HEAP.used_bytes(), 0);
    }
}

#[test]
fn contiguous_fit_query_is_read_only_and_explicit_growth_repairs_fragmentation() {
    static HEAP: BootstrapHeap = BootstrapHeap::new();
    let quarter=Layout::from_size_align(ARENA_BYTES/4,4096).unwrap();
    let half=Layout::from_size_align(ARENA_BYTES/2,4096).unwrap();
    assert!(!HEAP.can_allocate(half));
    ready(&HEAP);
    unsafe {
        let blocks=[HEAP.alloc(quarter),HEAP.alloc(quarter),HEAP.alloc(quarter),HEAP.alloc(quarter)];
        assert!(blocks.iter().all(|pointer|!pointer.is_null()));
        HEAP.dealloc(blocks[0],quarter);HEAP.dealloc(blocks[2],quarter);
        let used=HEAP.used_bytes();let capacity=HEAP.capacity_bytes();
        assert_eq!(capacity-used,half.size());
        for _ in 0..3 {
            assert!(!HEAP.can_allocate(half));
            assert!(HEAP.can_allocate(quarter));
            assert_eq!((HEAP.used_bytes(),HEAP.capacity_bytes()),(used,capacity));
        }
        assert!(HEAP.alloc(half).is_null());
        // The existing fixture publishes genuine retained, page-aligned host
        // RAM. It never fabricates Frames or weakens the adapter's authority.
        HEAP.publish(region(half.size())).unwrap();
        assert!(HEAP.can_allocate(half));
        let grown=HEAP.alloc(half);assert!(!grown.is_null());
        assert!(!HEAP.can_allocate(half));
        HEAP.dealloc(grown,half);HEAP.dealloc(blocks[1],quarter);HEAP.dealloc(blocks[3],quarter);
        assert_eq!(HEAP.used_bytes(),0);
    }
}

#[test]
fn explicit_growth_rounds_demand_and_rejects_unrepresentable_extents() {
    assert_eq!(heap::growth_bytes(1),Ok(4096));
    assert_eq!(heap::growth_bytes(4096),Ok(4096));
    assert_eq!(heap::growth_bytes(4097),Ok(8192));
    let largest=(isize::MAX as usize)&!4095;
    assert_eq!(heap::growth_bytes(largest),Ok(largest));
    for bytes in [0,largest+1,isize::MAX as usize,usize::MAX] {
        assert_eq!(heap::growth_bytes(bytes),Err(heap::GrowError::InvalidRange));
    }
}

#[test]
fn aggregate_heap_limit_bounds_concurrent_growth_publication() {
    let limit = heap::MAX_HEAP_BYTES;
    assert_eq!(heap::grown_capacity(limit - 4096, 4096), Ok(limit));
    assert_eq!(heap::grown_capacity(limit, 4096), Err(heap::GrowError::Capacity));
    assert_eq!(heap::grown_capacity(usize::MAX, 4096), Err(heap::GrowError::Capacity));
}

#[test]
fn cpu_slab_is_aligned_reusable_across_homes_and_falls_back_when_full() {
    use std::cell::Cell;
    thread_local! { static CPU: Cell<usize> = const { Cell::new(0) }; }
    static HEAP: BootstrapHeap = BootstrapHeap::with_cpu_identity(|| Some(CPU.get()));
    ready(&HEAP);
    HEAP.enable_cpu_slabs(2);
    assert_eq!(HEAP.capacity_bytes(), ARENA_BYTES + 2 * 9 * 4 * 4096);
    let whole = Layout::from_size_align(ARENA_BYTES, 4096).unwrap();
    let page = Layout::from_size_align(3000, 4096).unwrap();
    unsafe {
        let (start, end) = HEAP.arena_virtual_extent();
        let mut cpu0_slots = [core::ptr::null_mut(); 4];
        for slot in &mut cpu0_slots {
            *slot = HEAP.alloc(page);
            assert!(!slot.is_null() && !(start..end).contains(&(*slot as u64)));
        }
        let a = cpu0_slots[0];
        let fallback = HEAP.alloc(page);
        assert!((start..end).contains(&(fallback as u64)));
        HEAP.dealloc(fallback, page);
        let main = HEAP.alloc(whole);
        assert!(!main.is_null());
        CPU.set(1);
        let mut cpu1_slots = [core::ptr::null_mut(); 4];
        for slot in &mut cpu1_slots {
            *slot = HEAP.alloc(page);
            assert!(!slot.is_null() && *slot != a && (*slot as usize % 4096) == 0);
        }
        let b = cpu1_slots[0];
        assert_eq!((a as usize % 4096, b as usize % 4096), (0, 0));
        HEAP.dealloc(a, page);
        assert!(!HEAP.can_allocate(page));
        CPU.set(0);
        assert!(HEAP.can_allocate(page));
        assert_eq!(HEAP.alloc(page), a);
        for slot in cpu0_slots { HEAP.dealloc(slot, page); }
        for slot in cpu1_slots { HEAP.dealloc(slot, page); }
        HEAP.dealloc(main, whole);
        assert_eq!(HEAP.used_bytes(), 0);
    }
}

#[test]
fn cpu_slabs_support_64_homes_and_exact_capacity_accounting() {
    static HEAP: BootstrapHeap = BootstrapHeap::with_cpu_identity(|| Some(63));
    ready(&HEAP);
    HEAP.enable_cpu_slabs(64);
    assert_eq!(HEAP.capacity_bytes(), ARENA_BYTES + 64 * 9 * 4 * 4096);
    assert!(HEAP.can_allocate(Layout::from_size_align(64, 16).unwrap()));
}
