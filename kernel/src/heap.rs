//! Bootstrap heap with owned, explicitly published growth regions.
//! Metadata uses acquire/release exclusion with local preemption masked.
//! No IRQ/fault/reentrant allocation or scheduling while holding metadata.
//! Parallel consumers require the shared-root startup contract in ADR0116.
extern crate alloc;
use self::alloc::{boxed::Box, vec::Vec};
#[path = "heap_index.rs"]
mod heap_index;
use heap_index::{Node, Shape};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
};

pub const MAX_HEAP_BYTES: usize = 4 * 1024 * 1024 * 1024;
pub const ARENA_BYTES: usize = 8 * 1024 * 1024;
const PAGE: usize = 4096;
const UNIT: usize = 16;
const UNITS: usize = ARENA_BYTES / UNIT;
const WORD_BITS: usize = usize::BITS as usize;
const WORDS: usize = UNITS / WORD_BITS;
const BOOT_SHAPE: Shape = match Shape::new(UNITS) { Some(shape) => shape, None => panic!("bootstrap heap shape") };

#[repr(C, align(4096))]
struct Arena(UnsafeCell<[u8; ARENA_BYTES]>);
const SLAB_HOMES: usize = 64;
const SIZE_CLASSES: usize = 9; // 16, 32, ..., 4096 bytes
const SLAB_PAGES_PER_CLASS: usize = 4;
const CLASS_BYTES: usize = SLAB_PAGES_PER_CLASS * PAGE;
const SLAB_BYTES: usize = SLAB_HOMES * SIZE_CLASSES * CLASS_BYTES;
const SLAB_WORDS: usize = CLASS_BYTES / UNIT / 64;

#[repr(align(4096))]
struct SlabStorage(UnsafeCell<[u8; SLAB_BYTES]>);
#[repr(align(64))]
struct HomeSlabs {
    used: [[AtomicU64; SLAB_WORDS]; SIZE_CLASSES],
}

struct SmallAllocations {
    storage: SlabStorage,
    homes: [HomeSlabs; SLAB_HOMES],
    online: AtomicUsize,
    current_cpu: fn() -> Option<usize>,
}
impl SmallAllocations {
    const fn new(current_cpu: fn() -> Option<usize>) -> Self {
        Self {
            storage: SlabStorage(UnsafeCell::new([0; SLAB_BYTES])),
            homes: [const { HomeSlabs {
                used: [const { [const { AtomicU64::new(0) }; SLAB_WORDS] }; SIZE_CLASSES],
            } }; SLAB_HOMES],
            online: AtomicUsize::new(0),
            current_cpu,
        }
    }

    fn class(&self, layout: Layout) -> Option<(usize, usize)> {
        let n = layout.size().max(layout.align()).max(UNIT);
        if n > PAGE || self.online.load(Ordering::Acquire) == 0 { return None; }
        let cpu = (self.current_cpu)()?;
        if cpu >= self.online.load(Ordering::Relaxed) { return None; }
        Some((cpu, (n.next_power_of_two() / UNIT).ilog2() as usize))
    }

    fn slot(&self, layout: Layout, reserve: bool) -> Option<*mut u8> {
        let (cpu, class) = self.class(layout)?;
        let size = UNIT << class;
        let slots = CLASS_BYTES / size;
        for (index, word) in self.homes[cpu].used[class][..slots.div_ceil(64)].iter().enumerate() {
            let remaining = slots - index * 64;
            let valid = u64::MAX >> (64 - remaining.min(64));
            let mut used = word.load(Ordering::Relaxed);
            loop {
                let free = !used & valid;
                if free == 0 { break; }
                let bit = free.trailing_zeros() as usize;
                if reserve {
                    match word.compare_exchange_weak(used, used | (1 << bit), Ordering::Acquire, Ordering::Relaxed) {
                        Ok(_) => {}
                        Err(now) => { used = now; continue; }
                    }
                }
                let base = (cpu * SIZE_CLASSES + class) * CLASS_BYTES;
                return Some(self.storage.0.get().cast::<u8>().wrapping_add(base + (64 * index + bit) * size));
            }
        }
        None
    }

    fn release(&self, pointer: *mut u8) -> bool {
        let offset = (pointer as usize).wrapping_sub(self.storage.0.get() as usize);
        if offset >= SLAB_BYTES { return false; }
        let region = offset / CLASS_BYTES;
        let class = region % SIZE_CLASSES;
        let slot = (offset % CLASS_BYTES) / (UNIT << class);
        self.homes[region / SIZE_CLASSES].used[class][slot / 64].fetch_and(!(1 << (slot % 64)), Ordering::Release);
        true
    }

    fn used_bytes(&self) -> usize {
        self.homes[..self.online.load(Ordering::Acquire)].iter().map(|home| {
            home.used.iter().enumerate().map(|(class, words)| {
                let slots: usize = words.iter().map(|w| w.load(Ordering::Relaxed).count_ones() as usize).sum();
                slots * (UNIT << class)
            }).sum::<usize>()
        }).sum()
    }
}

const MEDIUM_CLASSES: usize = 4; // 8 KiB, 16 KiB, 32 KiB, 64 KiB
const MEDIUM_MIN_BYTES: usize = 2 * PAGE;
const MEDIUM_MAX_BYTES: usize = 16 * PAGE;
const MEDIUM_SLOTS: usize = 8; // 8 * 8B = 64B (one cache line per size class)
const MEDIUM_REFILL_BATCH: usize = 4;
const MEDIUM_SPILL_BATCH: usize = MEDIUM_SLOTS / 2;

#[inline]
const fn medium_class_bytes(class: usize) -> usize {
    MEDIUM_MIN_BYTES << class
}

#[inline]
fn medium_canonical_layout(class: usize) -> Layout {
    match Layout::from_size_align(medium_class_bytes(class), PAGE) {
        Ok(layout) => layout,
        Err(_) => unreachable!(),
    }
}

#[repr(align(64))]
struct MediumHome {
    slots: [[AtomicPtr<u8>; MEDIUM_SLOTS]; MEDIUM_CLASSES],
}

/// Lock-free per-CPU magazine cache for 8 KiB, 16 KiB, 32 KiB, and 64 KiB
/// page-aligned blocks backed by the global arena/regions.
struct MediumCache {
    homes: [MediumHome; SLAB_HOMES],
    online: AtomicUsize,
    current_cpu: fn() -> Option<usize>,
}

impl MediumCache {
    const fn new(current_cpu: fn() -> Option<usize>) -> Self {
        Self {
            homes: [const {
                MediumHome {
                    slots: [const {
                        [const { AtomicPtr::new(core::ptr::null_mut()) }; MEDIUM_SLOTS]
                    }; MEDIUM_CLASSES],
                }
            }; SLAB_HOMES],
            online: AtomicUsize::new(0),
            current_cpu,
        }
    }

    #[inline]
    fn class_for(&self, layout: Layout) -> Option<(usize, usize)> {
        let size = layout.size();
        if size < MEDIUM_MIN_BYTES
            || size > MEDIUM_MAX_BYTES
            || !size.is_power_of_two()
            || layout.align() > PAGE
        {
            return None;
        }
        let online = self.online.load(Ordering::Acquire);
        if online == 0 {
            return None;
        }
        let cpu = (self.current_cpu)()?;
        if cpu >= online {
            return None;
        }
        Some((cpu, (size / MEDIUM_MIN_BYTES).ilog2() as usize))
    }

    #[inline]
    fn pop(&self, cpu: usize, class: usize) -> Option<*mut u8> {
        // Scan in reverse so the most recently freed (cache-hot) block is reused LIFO.
        for slot in self.homes[cpu].slots[class].iter().rev() {
            if slot.load(Ordering::Relaxed).is_null() {
                continue;
            }
            let ptr = slot.swap(core::ptr::null_mut(), Ordering::Acquire);
            if !ptr.is_null() {
                return Some(ptr);
            }
        }
        None
    }

    #[inline]
    fn push(&self, cpu: usize, class: usize, ptr: *mut u8) -> bool {
        for slot in &self.homes[cpu].slots[class] {
            if !slot.load(Ordering::Relaxed).is_null() {
                continue;
            }
            if slot
                .compare_exchange(
                    core::ptr::null_mut(),
                    ptr,
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .is_ok()
            {
                return true;
            }
        }
        false
    }

    fn spill_batch(&self, cpu: usize, class: usize, out: &mut [*mut u8; MEDIUM_SPILL_BATCH]) -> usize {
        let mut count = 0usize;
        for slot in &self.homes[cpu].slots[class] {
            if count >= out.len() {
                break;
            }
            if slot.load(Ordering::Relaxed).is_null() {
                continue;
            }
            let ptr = slot.swap(core::ptr::null_mut(), Ordering::Acquire);
            if !ptr.is_null() {
                out[count] = ptr;
                count += 1;
            }
        }
        count
    }

    fn has_any_slot(&self, layout: Layout) -> bool {
        let Some((_, class)) = self.class_for(layout) else {
            return false;
        };
        let online = self.online.load(Ordering::Acquire);
        for home in &self.homes[..online] {
            if home.slots[class].iter().any(|s| !s.load(Ordering::Relaxed).is_null()) {
                return true;
            }
        }
        false
    }

    fn cached_bytes(&self) -> usize {
        let online = self.online.load(Ordering::Acquire);
        let mut total = 0usize;
        for home in &self.homes[..online] {
            for (class, slots) in home.slots.iter().enumerate() {
                let count = slots
                    .iter()
                    .filter(|s| !s.load(Ordering::Relaxed).is_null())
                    .count();
                total += count * medium_class_bytes(class);
            }
        }
        total
    }

    fn drain_all(&self, mut free: impl FnMut(*mut u8, usize)) -> usize {
        let online = self.online.load(Ordering::Acquire);
        let mut drained = 0usize;
        for home in &self.homes[..online] {
            for (class, slots) in home.slots.iter().enumerate() {
                let bytes = medium_class_bytes(class);
                for slot in slots {
                    if slot.load(Ordering::Relaxed).is_null() {
                        continue;
                    }
                    let ptr = slot.swap(core::ptr::null_mut(), Ordering::Acquire);
                    if !ptr.is_null() {
                        free(ptr, bytes);
                        drained += 1;
                    }
                }
            }
        }
        drained
    }
}

struct State {
    attempted: bool,
    ready: bool,
    used: [usize; WORDS],
    index: [Node; WORDS - 1],
    regions: Option<Vec<Region>>,
    capacity: usize,
}
impl State {
    fn regions(&self)->impl Iterator<Item=&Region> {
        core::iter::successors(self.regions.as_ref().map(|r|&r[0]),|region|region.next.as_ref().map(|r|&r[0]))
    }
}

/// Declare as a static with `#[global_allocator]`; initialize after takeover.
/// The arena never escapes as a Rust reference and is never reclaimed on drop.
pub struct BootstrapHeap {
    small: SmallAllocations,
    medium: MediumCache,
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
            small: SmallAllocations::new(|| None),
            medium: MediumCache::new(|| None),
            arena: Arena(UnsafeCell::new([0; ARENA_BYTES])),
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                attempted: false,
                ready: false,
                used: [0; WORDS],
                index: BOOT_SHAPE.all_free(),
                regions: None,
                capacity: ARENA_BYTES,
            }),
        }
    }

    pub const fn with_cpu_identity(current_cpu: fn() -> Option<usize>) -> Self {
        let mut heap = Self::new();
        heap.small.current_cpu = current_cpu;
        heap.medium.current_cpu = current_cpu;
        heap
    }

    pub fn enable_cpu_slabs(&self, cpus: usize) {
        assert!((1..=SLAB_HOMES).contains(&cpus));
        self.with_state(|state| {
            assert!(state.ready && self.small.online.load(Ordering::Relaxed) == 0);
            state.capacity += cpus * SIZE_CLASSES * CLASS_BYTES;
            self.medium.online.store(cpus, Ordering::Release);
            self.small.online.store(cpus, Ordering::Release);
        });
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
    /// Initialize on the bootstrap CPU before publishing any secondary entry.
    /// Other CPUs may allocate only after acquiring that startup publication and
    /// admitting the same coherent Normal WB mappings. All IRQ/fault handlers
    /// remain allocation-free; no callback, context switch or reentry may occur
    /// under the heap lock. Local masking alone is not cross-CPU exclusion.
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

    /// Live rounded client bytes plus permanent growth bookkeeping allocated
    /// through this heap. Compare recovery baselines after growth preparation.
    pub fn used_bytes(&self) -> usize {
        self.with_state(|state| {
            let global = occupied_bytes(&state.used)
                + state
                    .regions()
                    .map(|r| r.allocated_units * UNIT)
                    .sum::<usize>();
            self.small.used_bytes() + global.saturating_sub(self.medium.cached_bytes())
        })
    }

    /// Total published storage; zero before successful bootstrap initialization.
    pub fn capacity_bytes(&self) -> usize {
        self.with_state(|state| if state.ready { state.capacity } else { 0 })
    }

    /// Read-only contiguous-fit query; it never reserves or changes a bitmap.
    /// The owner must prevent intervening allocations before using this result.
    pub fn can_allocate(&self, layout: Layout) -> bool {
        if self.small.slot(layout, false).is_some() { return true; }
        if self.medium.has_any_slot(layout) { return true; }
        let base=self.arena.0.get() as usize;
        self.with_state(|state| state.ready && (
            BOOT_SHAPE.find(&state.index,&state.used,base,layout).is_some()
            || state.regions().any(|region| match region.shape {
                Some(shape)=>shape.find(&region.index,&region.used,region.base as usize,layout).is_some(),
                None=>find(&region.used,region.bytes/UNIT,region.base as usize,layout).is_some(),
            })
        ))
    }

    pub(crate) fn has_growth_slot(&self) -> bool {
        self.with_state(|state| state.ready)
    }

    /// Publish prepared metadata atomically without allocating under the lock.
    /// On rejection metadata is released only AFTER the lock has been released.
    ///
    /// # Safety
    /// The region must retain its exclusive backing owner, or the caller must
    /// guarantee that the backing is permanent. The pointer must originate from that owner, whose normal
    /// WB RW/NX bytes remain mapped, initialized and free of external aliases.
    /// On rejection no backing is accessed, and the owner may be released.
    /// Local interrupts must be masked, with no ISR/fault allocation, allocator
    /// reentry or yield. Concurrent allocation and publication on other CPUs
    /// are serialized by the heap lock; metadata preparation occurs outside it.
    /// Native service ABI entry
    /// is permitted with no Host/allocator lock held; growth invokes no foreign
    /// code and must not reenter the service or relinquish producer ownership.
    pub(crate) unsafe fn publish(&'static self, region: Region) -> Result<(), GrowError> {
        if !self.has_growth_slot() {return Err(GrowError::NotReady);}
        // Allocate descriptor ownership before taking the allocator lock. Its
        // publication below neither allocates nor moves any existing region.
        let mut descriptor=Vec::new();
        descriptor.try_reserve_exact(1).map_err(|_|GrowError::Metadata)?;
        descriptor.push(region);
        let mut pending = Some(descriptor);
        self.with_state(|state| {
            if !state.ready {
                return Err(GrowError::NotReady);
            }
            let region = &pending.as_ref().ok_or(GrowError::InvalidRange)?[0];
            let start = region.base as usize;
            let end = start + region.bytes; // checked by prepare
            // Reject the entire static, including metadata, not only its arena.
            let image_start = self as *const Self as usize;
            let image_end = image_start
                .checked_add(core::mem::size_of::<Self>())
                .ok_or(GrowError::InvalidRange)?;
            if overlaps(start, end, image_start, image_end)
                || state
                    .regions()
                    .any(|r| overlaps(start, end, r.base as usize, r.base as usize + r.bytes))
            {
                return Err(GrowError::Overlap);
            }
            let capacity = grown_capacity(state.capacity, region.bytes)?;
            let mut region=pending.take().ok_or(GrowError::InvalidRange)?;
            region[0].next=state.regions.take();
            state.regions=Some(region);
            state.capacity = capacity;
            Ok(())
        })
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        // The allocator owns exclusion, including implicit Vec/Arc destruction.
        // Mask before acquiring and restore only after releasing the lock.
        #[cfg(not(test))]
        { crate::arch::runtime::with_local_interrupts_masked(|| self.with_locked_state(f)) }
        #[cfg(test)]
        { self.with_locked_state(f) }
    }

    fn with_locked_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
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

    fn alloc_in_state(state: &mut State, base: *mut u8, layout: Layout) -> Option<*mut u8> {
        if let Some(offset) =
            reserve_indexed(&mut state.used, &mut state.index, BOOT_SHAPE, base as usize, layout)
        {
            return Some(base.wrapping_add(offset));
        }
        let mut current = state.regions.as_mut().map(|r| &mut r[0]);
        while let Some(region) = current {
            let offset = match region.shape {
                Some(shape) => reserve_indexed(
                    &mut region.used,
                    &mut region.index,
                    shape,
                    region.base as usize,
                    layout,
                ),
                None => reserve(&mut region.used, region.bytes / UNIT, region.base as usize, layout),
            };
            if let Some(offset) = offset {
                region.allocated_units += layout.size().max(1).div_ceil(UNIT);
                return Some(region.base.wrapping_add(offset));
            }
            current = region.next.as_mut().map(|r| &mut r[0]);
        }
        None
    }

    fn dealloc_in_state(
        state: &mut State,
        start: usize,
        end: usize,
        address: usize,
        count: usize,
    ) -> Option<Vec<Region>> {
        if address >= start && address < end {
            let first = (address - start) / UNIT;
            mark(&mut state.used, first, count, false);
            BOOT_SHAPE.refresh(
                &mut state.index,
                &state.used,
                first / WORD_BITS,
                (first + count).div_ceil(WORD_BITS),
            );
            return None;
        }
        let mut link = &mut state.regions;
        while link.is_some() {
            let region = &mut link.as_mut()?[0];
            let base = region.base as usize;
            if address >= base && address - base < region.bytes {
                let first = (address - base) / UNIT;
                mark(&mut region.used, first, count, false);
                if let Some(shape) = region.shape {
                    shape.refresh(
                        &mut region.index,
                        &region.used,
                        first / WORD_BITS,
                        (first + count).div_ceil(WORD_BITS),
                    );
                }
                region.allocated_units -= count;
                if region.reclaimable && region.allocated_units == 0 {
                    state.capacity -= region.bytes;
                    let mut retired = link.take()?;
                    *link = retired[0].next.take();
                    return Some(retired);
                }
                return None;
            }
            link = &mut link.as_mut()?[0].next;
        }
        None
    }

    fn push_retired(head: &mut Option<Vec<Region>>, mut retired: Option<Vec<Region>>) {
        if let Some(ref mut node) = retired {
            node[0].next = head.take();
            *head = retired;
        }
    }

    fn drop_retired(mut head: Option<Vec<Region>>) {
        while let Some(mut node) = head {
            head = node[0].next.take();
            drop(node);
        }
    }

    fn drain_medium_in_state(
        &self,
        state: &mut State,
        start: usize,
        end: usize,
        retired: &mut Option<Vec<Region>>,
    ) -> usize {
        self.medium.drain_all(|ptr, bytes| {
            Self::push_retired(
                retired,
                Self::dealloc_in_state(state, start, end, ptr as usize, bytes / UNIT),
            );
        })
    }

    fn dealloc_global(&self, pointer: *mut u8, count: usize) {
        let (start, end) = self.arena_virtual_extent();
        let retired = self.with_state(|state| {
            Self::dealloc_in_state(state, start as usize, end as usize, pointer as usize, count)
        });
        // Descriptor buffers can themselves reside in another heap region.
        Self::drop_retired(retired);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum GrowError {
    NotReady,
    InvalidRange,
    Overlap,
    Capacity,
    Metadata,
}

/// Shared by the preflight and publication under the allocator lock.
pub(crate) fn grown_capacity(current: usize, bytes: usize) -> Result<usize, GrowError> {
    current.checked_add(bytes).filter(|total| *total <= MAX_HEAP_BYTES).ok_or(GrowError::Capacity)
}

/// Checked page rounding for explicit demand; grants no backing authority.
pub(crate) fn growth_bytes(bytes: usize) -> Result<usize,GrowError> {
    bytes.checked_add(PAGE-1).map(|bytes|bytes/PAGE*PAGE)
        .filter(|bytes|*bytes!=0 && *bytes<=isize::MAX as usize)
        .ok_or(GrowError::InvalidRange)
}

/// Prepared numeric metadata; construction alone grants no memory authority.
/// Fields stay private so a published bitmap cannot be resized or replaced.
pub(crate) struct Region {
    base: *mut u8,
    bytes: usize,
    used: Vec<usize>,
    shape: Option<Shape>,
    index: Vec<Node>,
    next: Option<Vec<Region>>,
    owner: Option<Box<dyn Send>>,
    reclaimable: bool,
    allocated_units: usize,
}
impl Region {
    pub(crate) fn prepare(base: *mut u8, bytes: usize) -> Result<Self, GrowError> {
        if base.is_null()
            || base as usize % PAGE != 0
            || bytes == 0
            || bytes % PAGE != 0
            || bytes > isize::MAX as usize
            || (base as usize).checked_add(bytes).is_none()
        {
            return Err(GrowError::InvalidRange);
        }
        let words = (bytes / UNIT).div_ceil(WORD_BITS);
        let mut used = Vec::new();
        used.try_reserve_exact(words)
            .map_err(|_| GrowError::Metadata)?;
        used.resize(words, 0);
        // Prepare index storage before publication, outside the allocator lock.
        // Very large regions retain the original bitmap path rather than gain a
        // new capacity restriction from the compact u32 summary representation.
        let shape = Shape::new(bytes / UNIT);
        let mut index = Vec::new();
        if let Some(shape) = shape {
            index.try_reserve_exact(shape.node_count()).map_err(|_| GrowError::Metadata)?;
            index.resize(shape.node_count(), Node::EMPTY);
            shape.rebuild(&mut index, &used);
        }
        Ok(Self { base, bytes, used, shape, index, next:None, owner: None, reclaimable: false, allocated_units: 0 })
    }

    pub(crate) fn retain(&mut self, owner: Box<dyn Send>, reclaimable: bool) {
        self.owner = Some(owner);
        self.reclaimable = reclaimable;
    }

    #[cfg(test)]
    pub(crate) fn base(&self) -> *mut u8 {
        self.base
    }
}

fn overlaps(a: usize, end_a: usize, b: usize, end_b: usize) -> bool {
    a < end_b && b < end_a
}
fn occupied_bytes(used: &[usize]) -> usize {
    used.iter()
        .map(|word| word.count_ones() as usize)
        .sum::<usize>()
        * UNIT
}
fn units(layout: Layout) -> Option<usize> {
    Some(layout.size().max(1).checked_add(UNIT - 1)? / UNIT)
}
/// Find the first matching bit in [start, end), skipping whole bitmap words.
fn next_bit(used: &[usize], mut start: usize, end: usize, occupied: bool) -> Option<usize> {
    while start < end {
        let word = used[start / WORD_BITS];
        let matches = if occupied { word } else { !word };
        let matches = matches & (usize::MAX << (start % WORD_BITS));
        if matches != 0 {
            let index = start / WORD_BITS * WORD_BITS + matches.trailing_zeros() as usize;
            return (index < end).then_some(index);
        }
        start += WORD_BITS - start % WORD_BITS;
    }
    None
}
fn mark(used: &mut [usize], mut start: usize, count: usize, occupied: bool) {
    let end = start + count;
    while start < end {
        let shift = start % WORD_BITS;
        let take = (WORD_BITS - shift).min(end - start);
        let mask = (usize::MAX >> (WORD_BITS - take)) << shift;
        if occupied {
            used[start / WORD_BITS] |= mask;
        } else {
            used[start / WORD_BITS] &= !mask;
        }
        start += take;
    }
}
fn find(used: &[usize], capacity: usize, base: usize, layout: Layout) -> Option<usize> {
    let count = units(layout)?;
    let last = capacity.checked_sub(count)?;
    let align = layout.align().max(UNIT);
    let mut candidate = 0usize;
    while candidate <= last {
        // Occupied units cannot start a fit. Skip them without changing the
        // first-fit order, then apply the original absolute-address alignment.
        candidate = next_bit(used, candidate, last + 1, false)?;
        let address = base.checked_add(candidate.checked_mul(UNIT)?)?;
        let aligned = address.checked_add(align - 1)? & !(align - 1);
        candidate = aligned.checked_sub(base)? / UNIT;
        if candidate > last {
            return None;
        }
        let end = next_bit(used, candidate, candidate + count, true)
            .unwrap_or(candidate + count);
        if end == candidate + count {
            return Some(candidate * UNIT);
        }
        candidate = end + 1;
    }
    None
}

fn reserve(used: &mut [usize], capacity: usize, base: usize, layout: Layout) -> Option<usize> {
    let offset=find(used,capacity,base,layout)?;
    mark(used,offset/UNIT,units(layout)?,true);
    Some(offset)
}

/// Summaries select a candidate; the authoritative bitmap still admits the run.
/// Index mutation is inseparable from bitmap mutation under the existing lock.
fn reserve_indexed(used: &mut [usize], index: &mut [Node], shape: Shape, base: usize, layout: Layout) -> Option<usize> {
    let count = units(layout)?;
    let offset = shape.find(index, used, base, layout)?;
    let first = offset / UNIT;
    let end = first.checked_add(count)?;
    if end > used.len().checked_mul(WORD_BITS)? || next_bit(used, first, end, true).is_some() {
        return None;
    }
    mark(used, first, count, true);
    shape.refresh(index, used, first / WORD_BITS, end.div_ceil(WORD_BITS));
    Some(offset)
}

// SAFETY: reservation tracks disjoint aligned runs, with checked capacity and
// address arithmetic. Matching dealloc returns exactly its rounded run; bitmap
// clearing implicitly coalesces adjacent free runs in either order. No unwinding
// operations or allocations occur on this path. Default zeroed/realloc are valid.
unsafe impl GlobalAlloc for BootstrapHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if let Some(slot) = self.small.slot(layout, true) { return slot; }
        let base = self.arena.0.get().cast::<u8>();
        let (start, end) = self.arena_virtual_extent();
        if let Some((cpu, class)) = self.medium.class_for(layout) {
            if let Some(slot) = self.medium.pop(cpu, class) {
                return slot;
            }
            let canonical = medium_canonical_layout(class);
            let (first, extras, extra_count, retired) = self.with_state(|state| {
                let mut retired = None;
                let mut extras = [core::ptr::null_mut(); MEDIUM_REFILL_BATCH - 1];
                let mut extra_count = 0usize;
                if !state.ready {
                    return (core::ptr::null_mut(), extras, 0, None);
                }
                if let Some(ptr) = Self::alloc_in_state(state, base, canonical) {
                    while extra_count < extras.len() {
                        let Some(extra) = Self::alloc_in_state(state, base, canonical) else {
                            break;
                        };
                        extras[extra_count] = extra;
                        extra_count += 1;
                    }
                    return (ptr, extras, extra_count, None);
                }
                if self.drain_medium_in_state(state, start as usize, end as usize, &mut retired) > 0 {
                    if let Some(ptr) = Self::alloc_in_state(state, base, canonical) {
                        return (ptr, extras, 0, retired);
                    }
                }
                let fallback = if layout.align() < PAGE {
                    Self::alloc_in_state(state, base, layout).unwrap_or(core::ptr::null_mut())
                } else {
                    core::ptr::null_mut()
                };
                (fallback, extras, 0, retired)
            });
            Self::drop_retired(retired);
            let count = medium_class_bytes(class) / UNIT;
            for &extra in &extras[..extra_count] {
                if !self.medium.push(cpu, class, extra) {
                    self.dealloc_global(extra, count);
                }
            }
            return first;
        }
        let (ptr, retired) = self.with_state(|state| {
            if !state.ready {
                return (core::ptr::null_mut(), None);
            }
            if let Some(ptr) = Self::alloc_in_state(state, base, layout) {
                return (ptr, None);
            }
            let mut retired = None;
            if self.drain_medium_in_state(state, start as usize, end as usize, &mut retired) > 0 {
                if let Some(ptr) = Self::alloc_in_state(state, base, layout) {
                    return (ptr, retired);
                }
            }
            (core::ptr::null_mut(), retired)
        });
        Self::drop_retired(retired);
        ptr
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if self.small.release(pointer) { return; }
        if (pointer as usize) % PAGE == 0 {
            if let Some((cpu, class)) = self.medium.class_for(layout) {
                if self.medium.push(cpu, class, pointer) {
                    return;
                }
                let mut spilled = [core::ptr::null_mut(); MEDIUM_SPILL_BATCH];
                let spilled_count = self.medium.spill_batch(cpu, class, &mut spilled);
                let (start, end) = self.arena_virtual_extent();
                let count = medium_class_bytes(class) / UNIT;
                let retired = self.with_state(|state| {
                    let mut retired = None;
                    Self::push_retired(
                        &mut retired,
                        Self::dealloc_in_state(
                            state,
                            start as usize,
                            end as usize,
                            pointer as usize,
                            count,
                        ),
                    );
                    for &extra in &spilled[..spilled_count] {
                        Self::push_retired(
                            &mut retired,
                            Self::dealloc_in_state(
                                state,
                                start as usize,
                                end as usize,
                                extra as usize,
                                count,
                            ),
                        );
                    }
                    retired
                });
                Self::drop_retired(retired);
                return;
            }
        }
        // GlobalAlloc requires a live allocation from this instance with its
        // original layout. No references to client bytes are formed here.
        if let Some(count) = units(layout) {
            self.dealloc_global(pointer, count);
        }
    }
}
