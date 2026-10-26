//! Permanently image-backed bootstrap heap. No IRQ/reentrant allocation or SMP
//! consumers until their execution/ownership contracts have been reviewed.
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};

pub const ARENA_BYTES: usize = 8 * 1024 * 1024;
const UNIT: usize = 16;
const UNITS: usize = ARENA_BYTES / UNIT;
const WORD_BITS: usize = usize::BITS as usize;
const WORDS: usize = UNITS / WORD_BITS;

#[repr(C, align(4096))]
struct Arena(UnsafeCell<[u8; ARENA_BYTES]>);
struct State {
    attempted: bool,
    ready: bool,
    used: [usize; WORDS],
}

/// Declare as a static with `#[global_allocator]`; initialize after takeover.
/// The arena never escapes as a Rust reference and is never reclaimed on drop.
pub struct BootstrapHeap {
    arena: Arena,
    locked: AtomicBool,
    state: UnsafeCell<State>,
}
// SAFETY: metadata is accessed only under the Acquire/Release lock. The arena
// is accessed only via disjoint GlobalAlloc allocations after unsafe init.
unsafe impl Sync for BootstrapHeap {}

#[derive(Debug, PartialEq, Eq)]
pub enum InitError {
    AlreadyTaken,
    ImageRange,
}

impl BootstrapHeap {
    pub const fn new() -> Self {
        Self {
            arena: Arena(UnsafeCell::new([0; ARENA_BYTES])),
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                attempted: false,
                ready: false,
                used: [0; WORDS],
            }),
        }
    }

    /// Numeric bounds for coverage checks, never an ownership capability.
    pub fn arena_virtual_extent(&self) -> (u64, u64) {
        let start = self.arena.0.get() as u64;
        (start, start + ARENA_BYTES as u64)
    }

    /// One-shot initialization, including on failed coverage validation.
    ///
    /// # Safety
    /// Call only after successful owned-page takeover, retaining its authentic
    /// Active owner. Bounds must describe the validated, permanently retained
    /// linked image from that takeover, not fabricated numeric authority. This
    /// entire static (arena AND metadata) must remain at its original virtual
    /// address in exclusive, normal WB RAM mapped RW/NX for the kernel lifetime.
    /// No physical/virtual alias may read or write arena bytes except through
    /// allocations returned here. No allocator-memory references may be exposed.
    /// Bootstrap interrupts stay masked; handlers, faults and other CPUs must
    /// not allocate/reenter. The lock does not establish IRQ or SMP support.
    /// Caller owns OOM policy; alloc returns null before init or on exhaustion.
    pub unsafe fn init(&'static self, image_virtual: u64, image_end: u64) -> Result<(), InitError> {
        self.with_state(|state| {
            if state.attempted {
                return Err(InitError::AlreadyTaken);
            }
            state.attempted = true;
            let start = self as *const Self as u64;
            let end = start
                .checked_add(core::mem::size_of::<Self>() as u64)
                .ok_or(InitError::ImageRange)?;
            if image_virtual > start || image_end < end || image_virtual >= image_end {
                return Err(InitError::ImageRange);
            }
            state.ready = true;
            Ok(())
        })
    }

    /// Live rounded allocation bytes, including allocator padding.
    pub fn used_bytes(&self) -> usize {
        self.with_state(|state| {
            state
                .used
                .iter()
                .map(|word| word.count_ones() as usize)
                .sum::<usize>()
                * UNIT
        })
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        struct Unlock<'a>(&'a AtomicBool);
        impl Drop for Unlock<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _unlock = Unlock(&self.locked);
        // SAFETY: lock grants exclusive metadata access, disjoint from arena.
        f(unsafe { &mut *self.state.get() })
    }
}

fn units(layout: Layout) -> Option<usize> {
    let size = layout.size().max(1).checked_add(UNIT - 1)? / UNIT;
    (size <= UNITS).then_some(size)
}

impl State {
    fn occupied(&self, index: usize) -> bool {
        self.used[index / WORD_BITS] & (1usize << (index % WORD_BITS)) != 0
    }
    fn mark(&mut self, start: usize, count: usize, occupied: bool) {
        for index in start..start + count {
            let bit = 1usize << (index % WORD_BITS);
            if occupied {
                self.used[index / WORD_BITS] |= bit;
            } else {
                self.used[index / WORD_BITS] &= !bit;
            }
        }
    }
    fn reserve(&mut self, base: usize, layout: Layout) -> Option<usize> {
        if !self.ready {
            return None;
        }
        let count = units(layout)?;
        let align = layout.align().max(UNIT);
        let mut candidate = 0usize;
        while candidate <= UNITS - count {
            let address = base.checked_add(candidate * UNIT)?;
            let aligned = address.checked_add(align - 1)? & !(align - 1);
            candidate = aligned.checked_sub(base)? / UNIT;
            if candidate > UNITS - count {
                return None;
            }
            let mut end = candidate;
            while end < candidate + count && !self.occupied(end) {
                end += 1;
            }
            if end == candidate + count {
                self.mark(candidate, count, true);
                return Some(candidate * UNIT);
            }
            // Skip the occupied unit: no allocation spanning it can succeed.
            candidate = end + 1;
        }
        None
    }
}

// SAFETY: reservation tracks disjoint aligned runs, with checked capacity and
// address arithmetic. Matching dealloc returns exactly its rounded run; bitmap
// clearing implicitly coalesces adjacent free runs in either order. No unwinding
// operations or allocations occur on this path. Default zeroed/realloc are valid.
unsafe impl GlobalAlloc for BootstrapHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let base = self.arena.0.get().cast::<u8>();
        self.with_state(|state| state.reserve(base as usize, layout))
            .map_or(core::ptr::null_mut(), |offset| base.wrapping_add(offset))
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // GlobalAlloc requires a live allocation from this instance with its
        // original layout. No references to client bytes are formed here.
        let base = self.arena.0.get() as usize;
        let start = (pointer as usize - base) / UNIT;
        if let Some(count) = units(layout) {
            self.with_state(|state| state.mark(start, count, false));
        }
    }
}
