use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;
mod heap;
static HEAP: heap::BootstrapHeap = heap::BootstrapHeap::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static REGION: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static HASH: AtomicUsize = AtomicUsize::new(0);
struct Allocator;
#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
// SAFETY: host-only routing retains both disjoint arenas for process lifetime.
// Before activation System owns setup; address-range routing frees each pointer
// through its original allocator even after activation ends. No logging allocates.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !ACTIVE.load(Ordering::Relaxed) { return unsafe { System.alloc(layout) }; }
        let p = unsafe { HEAP.alloc(layout) };
        let (base, end) = HEAP.arena_virtual_extent();
        let offset = if (base as usize..end as usize).contains(&(p as usize)) {
            p as usize - base as usize
        } else if p.is_null() { usize::MAX } else {
            p as usize - REGION.load(Ordering::Relaxed) + heap::ARENA_BYTES
        };
        let hash = HASH.load(Ordering::Relaxed);
        HASH.store(hash.wrapping_mul(16777619) ^ offset ^ layout.size().rotate_left(17) ^ layout.align(), Ordering::Relaxed);
        CALLS.fetch_add(1, Ordering::Relaxed);
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let (base, end) = HEAP.arena_virtual_extent();
        let region = REGION.load(Ordering::Relaxed);
        if (base as usize..end as usize).contains(&(p as usize)) ||
            (region != 0 && (region..region + 32 * 1024 * 1024).contains(&(p as usize))) {
            unsafe { HEAP.dealloc(p, layout) };
        } else { unsafe { System.dealloc(p, layout) }; }
    }
}
fn main() {
    let bytes = std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    // Host RAM substitutes only for the mapped, retained backing premise.
    unsafe {
        let base = &HEAP as *const _ as u64;
        HEAP.init(base, base + std::mem::size_of_val(&HEAP) as u64).unwrap();
        let p = System.alloc_zeroed(Layout::from_size_align(32 * 1024 * 1024, 4096).unwrap());
        assert!(!p.is_null());
        REGION.store(p as usize, Ordering::Relaxed);
        HEAP.publish(heap::Region::prepare(p, 32 * 1024 * 1024).unwrap()).unwrap();
    }
    ACTIVE.store(true, Ordering::Relaxed);
    let start = Instant::now();
    let font = fontdue::Font::from_bytes(bytes.as_slice(), fontdue::FontSettings::default()).unwrap();
    let elapsed = start.elapsed();
    ACTIVE.store(false, Ordering::Relaxed);
    let work = heap::work();
    println!("parse_ms={} allocations={} search_reads={} candidates={} layout_hash={} live={} glyphs={}", elapsed.as_millis(), CALLS.load(Ordering::Relaxed), work.0, work.1, HASH.load(Ordering::Relaxed), HEAP.used_bytes(), font.glyph_count());
    drop(font);
    println!("after_drop={}", HEAP.used_bytes());
}

// This host-only allocator benchmark has no hardware interrupts or scheduler.
mod arch { pub mod runtime {
    pub fn with_local_interrupts_masked<R>(operation: impl FnOnce() -> R) -> R { operation() }
}}
