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
