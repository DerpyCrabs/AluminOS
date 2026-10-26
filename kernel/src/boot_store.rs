//! Permanently retained, one-shot table storage. No frame allocator or reclamation.
use aluminos_memory::{
    PhysAddr,
    tables::{TableError, TableId, TableStore},
};
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};

// Finite bootstrap configuration: default 512 MiB RAM plus image aliases.
// Exact builder preflight rejects configurations that exceed this arena.
pub const TABLE_PAGES: usize = 512;
#[repr(C, align(4096))]
struct Pages<const P: usize>(UnsafeCell<[[u64; 512]; P]>);
struct Storage<const P: usize> {
    acquired: AtomicBool,
    pages: Pages<P>,
}
// SAFETY: only the successful AcqRel acquisition constructs a Store. All table
// access is through that non-cloneable token, which the builder consumes before
// activation. No references into the UnsafeCell contents are ever formed.
unsafe impl<const P: usize> Sync for Storage<P> {}
static STORAGE: Storage<TABLE_PAGES> = Storage {
    acquired: AtomicBool::new(false),
    pages: Pages(UnsafeCell::new([[0; 512]; TABLE_PAGES])),
};

static TRANSITION: Storage<8> = Storage {
    acquired: AtomicBool::new(false),
    pages: Pages(UnsafeCell::new([[0; 512]; 8])),
};

#[derive(Debug, PartialEq, Eq)]
pub enum AcquireError {
    AlreadyTaken,
    ImageRange,
}
pub struct Store {
    physical_start: u64,
    pointer: *mut u64,
    pages: usize,
}

/// Numeric extent for image coverage validation. No reference or mutable pointer.
pub fn arena_virtual_extent() -> (u64, u64) {
    let start = STORAGE.pages.0.get() as u64;
    (start, start + (TABLE_PAGES as u64) * 4096)
}

/// Acquire the arena once; failed validation also consumes acquisition.
///
/// # Safety
/// The image's [image_virtual,image_end) mapping must be live, normal WB RAM,
/// permanently retained and linearly backed starting at image_physical. These
/// arguments must come from validated boot/image evidence, not an arbitrary
/// physical-base assertion. Only this bootstrap CPU may access the arena until
/// verified activation; after activation, no Rust writer may modify the tables.
/// No alias may expose the arena as Rust references. Hardware may update its
/// architecture-defined accessed/dirty bits; reads below are volatile and aligned.
pub unsafe fn take(
    image_physical: u64,
    image_virtual: u64,
    image_end: u64,
) -> Result<Store, AcquireError> {
    acquire(&STORAGE, image_physical, image_virtual, image_end)
}

pub fn transition_virtual_extent() -> (u64, u64) {
    let start = TRANSITION.pages.0.get() as u64;
    (start, start + 8 * 4096)
}
/// Acquire the disjoint permanent transition arena.
/// # Safety
/// Same image identity, lifetime and inactive-access requirements as `take`.
/// Transition tables must never be edited while reachable by hardware.
#[allow(dead_code)] // Not every backend needs a temporary address-space owner.
pub unsafe fn take_transition(
    image_physical: u64,
    image_virtual: u64,
    image_end: u64,
) -> Result<Store, AcquireError> {
    acquire(&TRANSITION, image_physical, image_virtual, image_end)
}
fn acquire<const P: usize>(
    storage: &'static Storage<P>,
    image_physical: u64,
    image_virtual: u64,
    image_end: u64,
) -> Result<Store, AcquireError> {
    if storage.acquired.swap(true, Ordering::AcqRel) {
        return Err(AcquireError::AlreadyTaken);
    }
    let pointer = storage.pages.0.get().cast::<u64>();
    let start = pointer as u64;
    let end = start
        .checked_add((P as u64) * 4096)
        .ok_or(AcquireError::ImageRange)?;
    if image_virtual % 4096 != 0
        || image_physical % 4096 != 0
        || image_end <= image_virtual
        || start < image_virtual
        || end > image_end
    {
        return Err(AcquireError::ImageRange);
    }
    let physical_start = start
        .checked_sub(image_virtual)
        .and_then(|offset| image_physical.checked_add(offset))
        .ok_or(AcquireError::ImageRange)?;
    physical_start
        .checked_add(end - start)
        .ok_or(AcquireError::ImageRange)?;
    Ok(Store {
        physical_start,
        pointer,
        pages: P,
    })
}

impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.pages
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        if id.0 >= self.pages {
            return Err(TableError::Storage);
        }
        Ok(PhysAddr::new(self.physical_start + (id.0 as u64) * 4096))
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        if id.0 >= self.pages || slot >= 512 {
            return Err(TableError::Storage);
        }
        // SAFETY: checked index in permanent aligned backing, no Rust reference
        // aliases; volatile permits observing the hardware's A/D updates.
        Ok(unsafe { self.pointer.add(id.0 * 512 + slot).read_volatile() })
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        if id.0 >= self.pages || slot >= 512 {
            return Err(TableError::Storage);
        }
        // SAFETY: token's unique mutable access exists only while inactive.
        // The consuming verified wrapper exposes no mutable Store afterward.
        unsafe {
            self.pointer.add(id.0 * 512 + slot).write_volatile(raw);
        }
        Ok(())
    }
}
// Dropping the token intentionally never clears acquisition or releases storage.
