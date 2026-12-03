//! Permanently retained, one-shot table storage. No frame allocator or reclamation.
//! Unsafe-keyword ceiling: 12 (9 additive, replacement contract/read/write).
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
// The bootstrap arena bounds actual page tables, including image aliases.
pub const TABLE_PAGES: usize = 8192;
#[repr(C, align(4096))]
struct Pages<const P: usize>(UnsafeCell<[[u64; 512]; P]>);
struct Storage<const P: usize> {
    acquired: AtomicBool,
    pages: Pages<P>,
    retained: Retained,
}
struct Retained {
    initialized: AtomicBool,
    manifest: UnsafeCell<crate::boot_memory::BootManifest>,
}
impl Retained {
    const fn new() -> Self {
        Self {
            initialized: AtomicBool::new(false),
            manifest: UnsafeCell::new(crate::boot_memory::BootManifest::new()),
        }
    }
}
// SAFETY: only the successful AcqRel acquisition constructs a Store. All table
// access is through that non-cloneable token, which the builder consumes before
// activation. A private Publication token may then write invalid entries only
// under the architecture's exclusive unsafe transition. No references into the
// UnsafeCell table contents are ever formed. Retained metadata is initialized
// once behind its own atomic gate, then only shared immutably.
unsafe impl<const P: usize> Sync for Storage<P> {}
static STORAGE: Storage<TABLE_PAGES> = Storage {
    acquired: AtomicBool::new(false),
    pages: Pages(UnsafeCell::new([[0; 512]; TABLE_PAGES])),
    retained: Retained::new(),
};

static TRANSITION: Storage<8> = Storage {
    acquired: AtomicBool::new(false),
    pages: Pages(UnsafeCell::new([[0; 512]; 8])),
    retained: Retained::new(),
};

#[derive(Debug, PartialEq, Eq)]
pub enum AcquireError {
    AlreadyTaken,
    ImageRange,
}
pub struct Store {
    retained: &'static Retained,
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
/// verified activation; afterward only the architecture's exclusive additive
/// transition may initialize unreachable slots and publish invalid descriptors.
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
        retained: &storage.retained,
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
        // SAFETY: unique mutable token is used by inactive build or by the
        // verified extension planner to initialize unreachable new arena pages.
        // The wrapper never exposes this Store for arbitrary live-table writes.
        unsafe {
            self.pointer.add(id.0 * 512 + slot).write_volatile(raw);
        }
        Ok(())
    }
}
// Dropping the token intentionally never clears acquisition or releases storage.

/// Maximum non-initialization writes per extension, including new ancestors.
/// Kept small because both the plan and recoverable owner are stack values.
pub(crate) const EXTENSION_WRITES: usize = 64;
/// Larger bounded plans for native owned views; legacy callers remain at 64.
pub(crate) const OWNED_EXTENSION_WRITES: usize = crate::arch::paging::OWNED_JOURNAL_WRITES;

/// Numeric admission only. Authentication of Pages / all-RAM exclusion remains
/// an explicit unsafe architecture caller obligation, not a manifest inference.
#[cfg(test)]
pub(crate) fn extension_allowed(
    retained: &crate::boot_memory::BootManifest,
    mapping: aluminos_memory::Mapping,
) -> Result<(), &'static str> {
    extension_allowed_bounded::<EXTENSION_WRITES>(retained, mapping)
}
pub(crate) fn extension_allowed_bounded<const W: usize>(
    retained: &crate::boot_memory::BootManifest,
    mapping: aluminos_memory::Mapping,
) -> Result<(), &'static str> {
    use aluminos_memory::{MemoryKind, Permissions};
    if W == 0 || W > OWNED_EXTENSION_WRITES
        || mapping.permissions() != Permissions::ReadWrite
        || mapping.virtual_range().page_count() > W as u64
    {
        return Err("extension requires bounded RW/NX pages");
    }
    let range = mapping.physical_range();
    match mapping.kind() {
        MemoryKind::Normal => {
            let mut cursor = range.start().get();
            while cursor < range.end().get() {
                let end = retained
                    .iter()
                    .filter(|m| {
                        m.kind() == MemoryKind::Normal
                            && m.permissions() == Permissions::ReadWrite
                            && m.physical_range().contains(PhysAddr::new(cursor))
                    })
                    .map(|m| m.physical_range().end().get())
                    .max()
                    .ok_or("new Normal backing lacks retained RW/NX coverage")?;
                cursor = end.min(range.end().get());
            }
        }
        MemoryKind::Device => {
            if retained
                .iter()
                .any(|m| m.kind() != MemoryKind::Device && m.physical_range().overlaps(range))
            {
                return Err("device overlaps retained RAM or framebuffer");
            }
        }
        MemoryKind::DeviceWriteCombining => {
            // Numeric alias check only. The unsafe architecture caller must prove
            // PCI MMIO ownership and exclude all RAM, including unmapped RAM.
            if retained.iter().any(|m| m.physical_range().overlaps(range)) {
                return Err("WC device overlaps retained resource");
            }
        }
        MemoryKind::DmaWriteCombining => return Err("DMA cache type established at boot only"),
        MemoryKind::BootFramebuffer => return Err("framebuffer extension unsupported"),
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn owned_remap_allowed_bounded<const W: usize>(retained: &crate::boot_memory::BootManifest, mapping: aluminos_memory::Mapping) -> Result<(), &'static str> {
    if mapping.kind() != aluminos_memory::MemoryKind::Normal { return Err("owned remap requires normal RAM"); }
    let backing = aluminos_memory::Mapping::new(mapping.virtual_range(), mapping.physical_range(),
        aluminos_memory::Permissions::ReadWrite, mapping.kind()).map_err(|_| "owned remap geometry")?;
    extension_allowed_bounded::<W>(retained, backing)
}

/// Pure arithmetic guard shared with host tests. This is not access authority.
pub(crate) fn publication_offset(
    physical_start: u64,
    pages: usize,
    allocated: usize,
    write: &aluminos_memory::tables::ExtensionWrite,
    observed: u64,
) -> Result<usize, TableError> {
    if allocated > pages
        || write.table.0 >= allocated
        || write.slot >= 512
        || physical_start & 4095 != 0
        || physical_start.checked_add(
            (write.table.0 as u64)
                .checked_mul(4096)
                .ok_or(TableError::Allocation)?,
        ) != Some(write.table_address.get())
    {
        return Err(TableError::Allocation);
    }
    // Both supported encoders strictly represent invalid descriptors as zero.
    if write.expected != 0 || observed != write.expected || write.value & 1 == 0 {
        return Err(TableError::Mismatch);
    }
    write
        .table
        .0
        .checked_mul(512)
        .and_then(|n| n.checked_add(write.slot))
        .ok_or(TableError::Allocation)
}

/// Private permanent-arena publication authority. No cloning or safe writes.
/// The only constructor is on the acquired Store before it is consumed by build.
pub(crate) struct Publication {
    physical_start: u64,
    pointer: *mut u64,
    pages: usize,
}
impl Store {
    /// Store immutable admission evidence in permanent static metadata, avoiding
    /// another 20 KiB value in Active and its bootstrap caller's stack frames.
    /// Exactly one initialization, even if filling fails; no reference escapes
    /// before completion and no later writer can acquire this metadata.
    pub(crate) fn retain_manifest(
        &mut self,
        source: &crate::boot_memory::BootManifest,
    ) -> Result<&'static crate::boot_memory::BootManifest, TableError> {
        if self.retained.initialized.swap(true, Ordering::AcqRel) {
            return Err(TableError::Storage);
        }
        // SAFETY: one-shot atomic gate on permanent static metadata; no references
        // have yet escaped and all future calls reject before accessing contents.
        let retained = unsafe { &mut *self.retained.manifest.get() };
        for mapping in source.iter() {
            retained.insert(*mapping).map_err(TableError::Manifest)?;
        }
        Ok(retained)
    }
    pub(crate) fn publication(&self) -> Publication {
        Publication {
            physical_start: self.physical_start,
            pointer: self.pointer,
            pages: self.pages,
        }
    }
}
impl Publication {
    /// # Safety
    /// This token and writes must belong to the same retained verified owner.
    /// Exclusive table-owner transaction, local interrupts masked, no Rust aliases into
    /// table storage. Caller orders completed new-page initialization before this
    /// call and performs architecture maintenance afterward even on error.
    /// All entries must be previously invalid and the plan must have passed
    /// production encoder inspection; this boundary checks identity, not encoding.
    #[cfg(test)]
    pub(crate) unsafe fn publish(
        &mut self,
        writes: &[aluminos_memory::tables::ExtensionWrite],
        allocated: usize,
    ) -> Result<(), TableError> {
        // SAFETY: forwards the identical owner contract with the legacy bound.
        unsafe { self.publish_bounded::<EXTENSION_WRITES>(writes, allocated) }
    }
    /// Same safety contract as `publish`; the caller also accounts for the larger
    /// planner stack. No validation or publication ordering is bypassed.
    pub(crate) unsafe fn publish_bounded<const W: usize>(
        &mut self,
        writes: &[aluminos_memory::tables::ExtensionWrite],
        allocated: usize,
    ) -> Result<(), TableError> {
        if W == 0 || W > OWNED_EXTENSION_WRITES || writes.len() > W {
            return Err(TableError::Capacity);
        }
        // Validate the ENTIRE list before the first publication write.
        // OwnedPlan emits writes strictly sorted by (table, slot); check O(1)
        // strict monotonicity on the common sorted path, falling back to a full
        // duplicate scan only for unsorted inputs.
        let mut sorted = true;
        for (index, w) in writes.iter().enumerate() {
            let offset = publication_offset(self.physical_start, self.pages, allocated, w, 0)?;
            if index > 0 {
                let prev = &writes[index - 1];
                let prev_key = (prev.table.0, prev.slot);
                let cur_key = (w.table.0, w.slot);
                if cur_key == prev_key {
                    return Err(TableError::Descriptor);
                }
                if sorted && cur_key < prev_key {
                    sorted = false;
                }
                if !sorted
                    && writes[..index]
                        .iter()
                        .any(|prior| prior.table == w.table && prior.slot == w.slot)
                {
                    return Err(TableError::Descriptor);
                }
            }
            // SAFETY: arithmetic guard bounds an aligned u64 in this owned arena.
            let observed = unsafe { self.pointer.add(offset).read_volatile() };
            publication_offset(self.physical_start, self.pages, allocated, w, observed)?;
        }
        for w in writes {
            let offset = publication_offset(self.physical_start, self.pages, allocated, w, 0)?;
            // SAFETY: all destinations were checked invalid, identity matched and
            // the caller excludes other writers. Never touches a valid descriptor.
            unsafe {
                self.pointer.add(offset).write_volatile(w.value);
            }
        }
        Ok(())
    }
}

impl Publication {
    /// Replace inspected descriptors, preserving caller-specified hardware bits.
    /// # Safety
    /// Same permanent owner, exclusive table transaction, local interrupts masked
    /// and stable controls on every admitted CPU. `writes` must
    /// come from its exact change planner. No access to affected memory during
    /// this call; caller must invalidate even on error and verify actual root
    /// before releasing any backing. The architecture authenticates descriptor
    /// format and hardware-updated bits; this storage boundary proves neither.
    #[cfg(test)]
    pub(crate) unsafe fn replace(
        &mut self,
        writes: &[aluminos_memory::tables::ExtensionWrite],
        allocated: usize,
        hardware_bits: u64,
    ) -> Result<(), TableError> {
        // SAFETY: forwards the identical owner contract with the legacy bound.
        unsafe { self.replace_bounded::<EXTENSION_WRITES>(writes, allocated, hardware_bits) }
    }
    /// Same safety contract as `replace`; the caller also accounts for the larger
    /// planner stack. No validation or publication ordering is bypassed.
    pub(crate) unsafe fn replace_bounded<const W: usize>(
        &mut self,
        writes: &[aluminos_memory::tables::ExtensionWrite],
        allocated: usize,
        hardware_bits: u64,
    ) -> Result<(), TableError> {
        if W == 0 || W > OWNED_EXTENSION_WRITES || writes.len() > W {
            return Err(TableError::Capacity);
        }
        let mut sorted = true;
        for (i, w) in writes.iter().enumerate() {
            let offset = replacement_offset(self.physical_start, self.pages, allocated, w)?;
            if i > 0 {
                let prev = &writes[i - 1];
                let prev_key = (prev.table.0, prev.slot);
                let cur_key = (w.table.0, w.slot);
                if cur_key == prev_key {
                    return Err(TableError::Descriptor);
                }
                if sorted && cur_key < prev_key {
                    sorted = false;
                }
                if !sorted
                    && writes[..i]
                        .iter()
                        .any(|p| p.table == w.table && p.slot == w.slot)
                {
                    return Err(TableError::Descriptor);
                }
            }
            // SAFETY: arithmetic and identity checked in the exclusively owned arena.
            let observed = unsafe { self.pointer.add(offset).read_volatile() };
            if (observed ^ w.expected) & !hardware_bits != 0 {
                return Err(TableError::Mismatch);
            }
        }
        for w in writes {
            let offset = replacement_offset(self.physical_start, self.pages, allocated, w)?;
            // SAFETY: entire plan checked before publication. Caller excludes
            // access to these owned virtual leaves on every CPU during change.
            unsafe {
                let ad = self.pointer.add(offset).read_volatile() & hardware_bits;
                self.pointer.add(offset).write_volatile(if w.value == 0 {
                    0
                } else {
                    w.value | ad
                });
            }
        }
        Ok(())
    }
}
fn replacement_offset(
    physical_start: u64,
    pages: usize,
    allocated: usize,
    w: &aluminos_memory::tables::ExtensionWrite,
) -> Result<usize, TableError> {
    // Reuse same-arena index validation independently of additive value policy.
    let numeric = aluminos_memory::tables::ExtensionWrite {
        expected: 0,
        value: 1,
        ..*w
    };
    let offset = publication_offset(physical_start, pages, allocated, &numeric, 0)?;
    if w.expected == 0 {
        return Err(TableError::Descriptor);
    }
    Ok(offset)
}
