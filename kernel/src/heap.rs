//! Bootstrap heap with explicit publication of owned growth regions.
//! Mask local preemption before taking the shared metadata lock.
extern crate alloc;

use self::alloc::{boxed::Box, vec::Vec};
use crate::derpl_bridge::kernel_heap as kh;
use core::{
    alloc::{GlobalAlloc, Layout},
    mem, ptr,
};
use spin::{Mutex, mutex::SpinMutex};

pub const MAX_HEAP_BYTES: usize = kh::LIMIT;
pub const ARENA_BYTES: usize = kh::ARENA;

#[repr(C, align(4096))]
struct Arena([u8; ARENA_BYTES]);
#[repr(C, align(4096))]
struct SlabStorage([u8; kh::SLABS]);

struct SmallAllocations {
    storage: SpinMutex<SlabStorage>,
    current_cpu: fn() -> Option<usize>,
}

type Owner = (usize, Box<dyn Send>);

struct State {
    header: kh::KhState,
    fixed: [usize; kh::FIXED],
    extended: Vec<usize>,
    owners: Vec<Owner>,
}

impl State {
    const fn new() -> Self {
        Self {
            header: kh::KhState {
                phase: 0,
                low: 0,
                high: 0,
                arena: 0,
                slabs: 0,
                online: 0,
                capacity: 0,
                used: 0,
                cached: 0,
                words: 0,
                regions: 0,
                pending: 0,
            },
            fixed: [0; kh::FIXED],
            extended: Vec::new(),
            owners: Vec::new(),
        }
    }

    fn metadata(&mut self) -> (&mut kh::KhState, &mut [usize]) {
        let words = if self.extended.is_empty() {
            &mut self.fixed[..]
        } else {
            &mut self.extended[..]
        };
        (&mut self.header, words)
    }

    fn retire(&mut self) -> Option<Box<dyn Send>> {
        let (header, words) = self.metadata();
        let base = kh::kh_retire(header, words);
        if base == 0 {
            return None;
        }
        let index = self.owners.iter().position(|(addr, _)| *addr == base)?;
        Some(self.owners.swap_remove(index).1)
    }
}

/// The heap stays at its linked address for life. The two backing cells
/// expose only raw pointers. The state lock protects all reservations.
pub struct BootstrapHeap {
    arena: SpinMutex<Arena>,
    small: SmallAllocations,
    state: Mutex<State>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InitError {
    AlreadyTaken,
    ImageRange,
}

impl BootstrapHeap {
    pub const fn new() -> Self {
        Self {
            arena: SpinMutex::new(Arena([0; ARENA_BYTES])),
            small: SmallAllocations {
                storage: SpinMutex::new(SlabStorage([0; kh::SLABS])),
                current_cpu: || None,
            },
            state: Mutex::new(State::new()),
        }
    }

    pub const fn with_cpu_identity(current_cpu: fn() -> Option<usize>) -> Self {
        let mut heap = Self::new();
        heap.small.current_cpu = current_cpu;
        heap
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        #[cfg(not(test))]
        {
            crate::arch::runtime::with_local_interrupts_masked(|| f(&mut self.state.lock()))
        }
        #[cfg(test)]
        {
            f(&mut self.state.lock())
        }
    }

    pub fn enable_cpu_slabs(&self, cpus: usize) {
        assert!(self.with_state(|state| kh::kh_enable(&mut state.header, cpus)));
    }

    /// Numeric bounds for image coverage checks.
    pub fn arena_virtual_extent(&self) -> (u64, u64) {
        let start = self.arena.as_mut_ptr().expose_provenance() as u64;
        (start, start + ARENA_BYTES as u64)
    }

    /// One-shot initialization, including failed coverage checks.
    ///
    /// # Safety
    /// The bootstrap CPU must retain the authentic image owner and supply its
    /// validated bounds before publishing secondary CPU entry. The entire heap
    /// must remain exclusively mapped in coherent normal WB RW/NX RAM. Only
    /// live allocations may access the backing bytes. IRQ and fault handlers
    /// must stay allocation-free and CPU identity lookup must never reenter.
    pub unsafe fn init(&'static self, image_virtual: u64, image_end: u64) -> Result<(), InitError> {
        self.with_state(|state| {
            let image = kh::KhImage {
                start: ptr::from_ref(self).addr(),
                bytes: mem::size_of::<Self>(),
                arena: self.arena_virtual_extent().0 as usize,
                slabs: self.small.storage.as_mut_ptr().expose_provenance(),
                low: image_virtual as usize,
                high: image_end as usize,
            };
            let (header, words) = state.metadata();
            match kh::kh_init(header, words, image) {
                kh::OK => Ok(()),
                kh::TAKEN => Err(InitError::AlreadyTaken),
                _ => Err(InitError::ImageRange),
            }
        })
    }

    pub fn used_bytes(&self) -> usize {
        self.with_state(|state| kh::kh_stats(state.header).used)
    }

    pub fn capacity_bytes(&self) -> usize {
        self.with_state(|state| kh::kh_stats(state.header).capacity)
    }

    pub(crate) fn has_growth_slot(&self) -> bool {
        self.with_state(|state| kh::kh_stats(state.header).ready)
    }

    fn layout(&self, header: &kh::KhState, layout: Layout) -> kh::KhLayout {
        let cpu = if header.online == 0 {
            kh::NONE
        } else {
            (self.small.current_cpu)().unwrap_or(kh::NONE)
        };
        kh::KhLayout {
            bytes: layout.size(),
            alignment: layout.align(),
            cpu,
        }
    }

    /// A snapshot only. Other CPUs can consume the space after this returns.
    pub fn can_allocate(&self, layout: Layout) -> bool {
        self.with_state(|state| {
            let (header, words) = state.metadata();
            kh::kh_can_allocate(*header, words, self.layout(header, layout))
        })
    }

    /// Publish the new extent and its owner in a single critical section.
    ///
    /// # Safety
    /// The caller must supply exclusive, initialized WB RW/NX backing, either
    /// permanent or retained by the given owner. The owner's destructor must
    /// release its lease without allocating or unwinding. Kernel owner boxes
    /// must come from this heap. Call outside allocator entry with IRQs masked.
    pub(crate) unsafe fn publish(&'static self, mut region: Region) -> Result<(), GrowError> {
        if !self.has_growth_slot() {
            return Err(GrowError::NotReady);
        }
        let mut words = Vec::new();
        let mut owners = Vec::new();
        loop {
            // A concurrent publication may have enlarged either buffer while
            // this CPU was preparing storage. Copy only the committed prefix.
            let needed = self.with_state(|state| {
                let stats = kh::kh_stats(state.header);
                let base = region.base.expose_provenance();
                let plan = kh::kh_prepare(base, region.bytes, stats.capacity);
                check_growth(plan.status)?;
                let required = stats
                    .words
                    .checked_add(plan.words)
                    .ok_or(GrowError::Metadata)?;
                let grow_words = required > state.extended.len();
                let grow_owners =
                    region.owner.is_some() && state.owners.len() == state.owners.capacity();
                let word_count = if grow_words {
                    required.max(state.extended.len() * 2)
                } else {
                    0
                };
                let owner_count = if grow_owners {
                    (state.owners.len() * 2).max(4)
                } else {
                    0
                };
                if words.len() < word_count || owners.capacity() < owner_count {
                    return Ok(Some((word_count, owner_count)));
                }

                let (header, current) = state.metadata();
                let target = if grow_words {
                    words[..stats.words].copy_from_slice(&current[..stats.words]);
                    &mut words[..]
                } else {
                    current
                };
                check_growth(kh::kh_grow(
                    header,
                    target,
                    base,
                    region.bytes,
                    region.reclaimable,
                ))?;
                if grow_words {
                    mem::swap(&mut state.extended, &mut words);
                }
                if grow_owners {
                    owners.append(&mut state.owners);
                    mem::swap(&mut state.owners, &mut owners);
                }
                if let Some(owner) = region.owner.take() {
                    state.owners.push((base, owner));
                }
                Ok(None)
            })?;
            let Some((word_count, owner_count)) = needed else {
                return Ok(());
            };
            if word_count > words.len() {
                words
                    .try_reserve_exact(word_count - words.len())
                    .map_err(|_| GrowError::Metadata)?;
                words.resize(word_count, 0);
            }
            if owner_count > owners.capacity() {
                owners
                    .try_reserve_exact(owner_count)
                    .map_err(|_| GrowError::Metadata)?;
            }
        }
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

fn check_growth(status: u32) -> Result<(), GrowError> {
    match status {
        kh::OK => Ok(()),
        kh::NOT_READY => Err(GrowError::NotReady),
        kh::INVALID => Err(GrowError::InvalidRange),
        kh::OVERLAP => Err(GrowError::Overlap),
        kh::CAPACITY => Err(GrowError::Capacity),
        _ => Err(GrowError::Metadata),
    }
}

/// Preflight the aggregate limit before acquiring physical pages.
pub(crate) fn grown_capacity(current: usize, bytes: usize) -> Result<usize, GrowError> {
    current
        .checked_add(bytes)
        .filter(|total| *total <= MAX_HEAP_BYTES)
        .ok_or(GrowError::Capacity)
}

pub(crate) fn growth_bytes(bytes: usize) -> Result<usize, GrowError> {
    match kh::kh_growth_bytes(bytes) {
        0 => Err(GrowError::InvalidRange),
        rounded => Ok(rounded),
    }
}

/// Numeric preparation grants no authority over the backing bytes.
pub(crate) struct Region {
    base: *mut u8,
    bytes: usize,
    owner: Option<Box<dyn Send>>,
    reclaimable: bool,
}

impl Region {
    pub(crate) fn prepare(base: *mut u8, bytes: usize) -> Result<Self, GrowError> {
        let plan = kh::kh_prepare(base.addr(), bytes, 0);
        check_growth(plan.status)?;
        Ok(Self {
            base,
            bytes,
            owner: None,
            reclaimable: false,
        })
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

enum Request {
    Allocate,
    Release(*mut u8),
    Resize(*mut u8, usize),
}

impl BootstrapHeap {
    fn release(&self, pointer: *mut u8, layout: Layout) -> bool {
        self.with_state(|state| {
            let (header, words) = state.metadata();
            let layout = self.layout(header, layout);
            kh::kh_dealloc(header, words, pointer.addr(), layout);
            header.pending != 0
        })
    }

    fn perform(&self, request: Request, layout: Layout) -> *mut u8 {
        let (address, count, mut pending) = self.with_state(|state| {
            let (header, words) = state.metadata();
            let layout = self.layout(header, layout);
            let (address, count) = match request {
                Request::Allocate => (kh::kh_alloc(header, words, layout), 0),
                Request::Release(pointer) => {
                    kh::kh_dealloc(header, words, pointer.addr(), layout);
                    (0, 0)
                }
                Request::Resize(pointer, bytes) => {
                    let plan = kh::kh_realloc(header, words, pointer.addr(), layout, bytes);
                    (plan.address, plan.copy_bytes)
                }
            };
            (address, count, header.pending != 0)
        });
        let destination = ptr::with_exposed_provenance_mut(address);

        // SAFETY: The caller owns the source. A successful move keeps both
        // disjoint runs live until the bounded copy ends. Retirement detaches
        // the sole owner before destruction. Return its box storage directly
        // to the heap so destroying a lease cannot recurse through GlobalAlloc.
        unsafe {
            if let Request::Resize(source, _) = request
                && address != 0
            {
                ptr::copy_nonoverlapping(source, destination, count);
                pending = self.release(source, layout);
            }
            while pending {
                let Some(owner) = self.with_state(State::retire) else {
                    break;
                };
                // Host tests allocate their owners from the process allocator.
                #[cfg(test)]
                drop(owner);
                #[cfg(not(test))]
                {
                    let layout = Layout::for_value(&*owner);
                    let raw = Box::into_raw(owner);
                    ptr::drop_in_place(raw);
                    if layout.size() != 0 {
                        pending = self.release(raw.cast(), layout);
                    }
                }
            }
        }
        destination
    }
}

// SAFETY: The lock serializes all reservations and returns. Each published
// address comes from exposed, retained backing and is live until release.
unsafe impl GlobalAlloc for BootstrapHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.perform(Request::Allocate, layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        self.perform(Request::Release(pointer), layout);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, bytes: usize) -> *mut u8 {
        self.perform(Request::Resize(pointer, bytes), layout)
    }
}

#[test]
fn retirement_matches_owners_after_metadata_compaction() {
    // Exercise only numeric reservations. No client pointer is dereferenced.
    let mut state = State::new();
    let end = kh::PAGE + ARENA_BYTES + kh::SLABS;
    let image = kh::KhImage {
        start: kh::PAGE,
        bytes: end - kh::PAGE,
        arena: kh::PAGE,
        slabs: kh::PAGE + ARENA_BYTES,
        low: kh::PAGE,
        high: end,
    };
    let page = kh::KhLayout {
        bytes: kh::PAGE,
        alignment: kh::PAGE,
        cpu: kh::NONE,
    };
    let first = end;
    let second = end + kh::PAGE;
    state
        .extended
        .resize(kh::FIXED + 2 * kh::kh_prepare(first, kh::PAGE, 0).words, 0);
    let (header, words) = state.metadata();
    assert_eq!(kh::kh_init(header, words, image), kh::OK);
    let whole = kh::KhLayout {
        bytes: ARENA_BYTES,
        ..page
    };
    assert_eq!(kh::kh_alloc(header, words, whole), image.arena);
    for base in [first, second] {
        assert_eq!(kh::kh_grow(header, words, base, kh::PAGE, true), kh::OK);
        assert_eq!(kh::kh_alloc(header, words, page), base);
    }
    assert!(kh::kh_dealloc(header, words, first, page));
    state.owners.push((first, Box::new(first)));
    state.owners.push((second, Box::new(second)));
    assert!(state.retire().is_some());
    assert_eq!(state.owners.len(), 1);
    assert_eq!(state.owners[0].0, second);
    let (header, words) = state.metadata();
    assert!(kh::kh_dealloc(header, words, second, page));
    assert!(state.retire().is_some());
    assert!(state.owners.is_empty());
    assert_eq!(kh::kh_stats(state.header).words, kh::FIXED);
}
