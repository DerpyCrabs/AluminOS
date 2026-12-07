//! Permanently retained, one-shot table storage with dynamic extent growth.
//! Unsafe-keyword ceiling: 16 (one-shot static acquisition, volatile table reads/writes, retained manifest).
extern crate alloc;
use aluminos_memory::{
    PhysAddr,
    tables::{GrowableTableStore, TableError, TableExtent, TableId, TableStore},
};
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};

// Bootstrap static page-table arena (16 MiB). Covers multi-TiB boot RAM with
// 2 MiB HHDM blocks; runtime mappings grow dynamically from Frames above this.
pub const TABLE_PAGES: usize = 4096;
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

#[derive(Clone, Copy)]
pub struct Extent {
    id_start: usize,
    pages: usize,
    physical_start: u64,
    pointer: *mut u64,
}

/// Detached `Pages` backing lease for a `PreparedTableChunk`, kept outside
/// `TableStore::attach_extent` so an early error never drops `Pages` under a
/// mapping lock.
pub(crate) struct PreparedTableLease {
    #[cfg(not(test))]
    pages: Option<crate::frame_owner::Pages<'static>>,
}
impl PreparedTableLease {
    #[allow(dead_code, unused_mut)]
    pub(crate) fn commit_permanent(mut self) {
        #[cfg(not(test))]
        if let Some(pages) = self.pages.take() {
            // Permanent page-table retention: never return backing to Frames.
            core::mem::forget(pages);
        }
    }
}

/// Safe, non-forgeable table-extent lease backed by permanent Normal WB RAM.
/// Dropping an unattached chunk outside mapping locks returns its Pages to Frames.
pub struct PreparedTableChunk {
    #[cfg(not(test))]
    pages: Option<crate::frame_owner::Pages<'static>>,
    physical_start: u64,
    pointer: *mut u64,
    page_count: usize,
}

/// Matching publication-side extent token derived from `PreparedTableChunk`.
#[derive(Clone, Copy)]
pub(crate) struct PublicationExtent {
    physical_start: u64,
    pointer: *mut u64,
    page_count: usize,
}

/// Pre-allocated extent-tracking buffers prepared outside mapping locks.
pub(crate) struct PreparedExtentBuffers {
    pub(crate) owned_extents: alloc::vec::Vec<TableExtent>,
    pub(crate) owned_by_phys: alloc::vec::Vec<TableExtent>,
    pub(crate) store: alloc::vec::Vec<Extent>,
    pub(crate) publication: alloc::vec::Vec<Extent>,
}
impl PreparedExtentBuffers {
    #[allow(dead_code)]
    pub(crate) fn allocate(capacity: usize) -> Result<Self, TableError> {
        let mut owned_extents = alloc::vec::Vec::new();
        owned_extents.try_reserve_exact(capacity).map_err(|_| TableError::Capacity)?;
        let mut owned_by_phys = alloc::vec::Vec::new();
        owned_by_phys.try_reserve_exact(capacity).map_err(|_| TableError::Capacity)?;
        let mut store = alloc::vec::Vec::new();
        store.try_reserve_exact(capacity).map_err(|_| TableError::Capacity)?;
        let mut publication = alloc::vec::Vec::new();
        publication.try_reserve_exact(capacity).map_err(|_| TableError::Capacity)?;
        Ok(Self {
            owned_extents,
            owned_by_phys,
            store,
            publication,
        })
    }
    #[allow(dead_code)]
    pub(crate) fn capacity(&self) -> usize {
        self.owned_extents
            .capacity()
            .min(self.owned_by_phys.capacity())
            .min(self.store.capacity())
            .min(self.publication.capacity())
    }
}

#[allow(dead_code)]
pub(crate) fn empty_extents() -> alloc::vec::Vec<Extent> {
    alloc::vec::Vec::new()
}

#[cfg(not(test))]
impl PreparedTableChunk {
    pub(crate) fn from_pages(pages: crate::frame_owner::Pages<'static>) -> Result<Self, TableError> {
        let range = pages.range();
        let page_count = usize::try_from(range.page_count()).map_err(|_| TableError::Allocation)?;
        if page_count == 0 {
            return Err(TableError::Allocation);
        }
        let physical_start = range.start().get();
        let address = pages.address();
        if physical_start % 4096 != 0 || address == 0 || address % 4096 != 0 {
            return Err(TableError::Allocation);
        }
        let bytes = (page_count as u64)
            .checked_mul(4096)
            .ok_or(TableError::Allocation)?;
        physical_start.checked_add(bytes).ok_or(TableError::Allocation)?;
        let byte_len = page_count.checked_mul(4096).ok_or(TableError::Allocation)?;
        if byte_len > isize::MAX as usize || address.checked_add(byte_len).is_none() {
            return Err(TableError::Allocation);
        }
        let pointer = core::ptr::with_exposed_provenance_mut::<u64>(address);
        Ok(Self {
            pages: Some(pages),
            physical_start,
            pointer,
            page_count,
        })
    }
}

#[cfg(test)]
impl PreparedTableChunk {
    #[allow(dead_code)]
    pub(crate) fn from_leaked_pages(
        pages: &'static mut [[u64; 512]],
        physical_start: u64,
    ) -> Result<Self, TableError> {
        let page_count = pages.len();
        if page_count == 0 || physical_start % 4096 != 0 {
            return Err(TableError::Allocation);
        }
        let bytes = (page_count as u64)
            .checked_mul(4096)
            .ok_or(TableError::Allocation)?;
        physical_start.checked_add(bytes).ok_or(TableError::Allocation)?;
        Ok(Self {
            physical_start,
            pointer: pages.as_mut_ptr().cast::<u64>(),
            page_count,
        })
    }
}

impl PreparedTableChunk {
    #[allow(dead_code)]
    pub(crate) fn physical_range(&self) -> (u64, u64) {
        (self.physical_start, self.physical_start + (self.page_count as u64) * 4096)
    }
    #[allow(dead_code)]
    pub(crate) fn page_count(&self) -> usize {
        self.page_count
    }
    #[allow(dead_code)]
    pub(crate) fn publication_extent(&self) -> PublicationExtent {
        PublicationExtent {
            physical_start: self.physical_start,
            pointer: self.pointer,
            page_count: self.page_count,
        }
    }
    #[allow(dead_code)]
    pub(crate) fn detach_lease(&mut self) -> PreparedTableLease {
        #[cfg(not(test))]
        {
            PreparedTableLease {
                pages: self.pages.take(),
            }
        }
        #[cfg(test)]
        {
            PreparedTableLease {}
        }
    }
    #[allow(dead_code, unused_mut)]
    pub(crate) fn reattach_lease(&mut self, mut lease: PreparedTableLease) {
        #[cfg(not(test))]
        {
            self.pages = lease.pages.take();
        }
        #[cfg(test)]
        {
            let _ = &mut lease;
        }
    }
    #[allow(dead_code, unused_mut)]
    pub(crate) fn from_publication_and_lease(
        extent: PublicationExtent,
        mut lease: PreparedTableLease,
    ) -> Self {
        #[cfg(test)]
        let _ = &mut lease;
        Self {
            #[cfg(not(test))]
            pages: lease.pages.take(),
            physical_start: extent.physical_start,
            pointer: extent.pointer,
            page_count: extent.page_count,
        }
    }
    #[allow(unused_mut)]
    fn into_permanent(mut self) -> (u64, *mut u64, usize) {
        #[cfg(not(test))]
        if let Some(pages) = self.pages.take() {
            // Permanent page-table retention: never return backing to Frames.
            core::mem::forget(pages);
        }
        (self.physical_start, self.pointer, self.page_count)
    }
}

#[allow(dead_code)]
pub(crate) const TABLE_LOW_WATERMARK: usize = 64;

/// Table-growth errors raised before mutating live page tables or consuming
/// caller-owned backing; callers may return OOM without poisoning HostAdmission.
#[allow(dead_code)]
pub(crate) fn is_recoverable_table_growth_msg(msg: &str) -> bool {
    matches!(
        msg,
        "table chunk frame allocation"
            | "table extent buffer allocation"
            | "table capacity growth exhausted"
            | "table capacity retries exhausted"
    )
}

/// Conservative upper bound on new page-table pages required to map a
/// contiguous virtual span of `page_count` 4 KiB pages across 4 levels.
#[allow(dead_code)]
pub(crate) fn worst_case_tables(page_count: u64) -> usize {
    worst_case_tables_for_mapping(page_count, false)
}

/// Conservative upper bound on new page-table pages for a contiguous mapping
/// of `page_count` 4 KiB pages. When `huge_aligned` is true (and `page_count`
/// is a non-zero multiple of 512 pages / 2 MiB), leaves are placed at L2 so
/// no L3 tables are allocated.
#[allow(dead_code)]
pub(crate) fn worst_case_tables_for_mapping(page_count: u64, huge_aligned: bool) -> usize {
    if huge_aligned && page_count >= 512 && page_count % 512 == 0 {
        let blocks = page_count / 512;
        let l2 = blocks.div_ceil(512).saturating_add(1);
        let l1 = l2.div_ceil(512).saturating_add(1);
        return usize::try_from(l2.saturating_add(l1).saturating_add(1)).unwrap_or(usize::MAX);
    }
    let l3 = page_count.div_ceil(512).saturating_add(1);
    let l2 = l3.div_ceil(512).saturating_add(1);
    let l1 = l2.div_ceil(512).saturating_add(1);
    usize::try_from(l3.saturating_add(l2).saturating_add(l1)).unwrap_or(usize::MAX)
}

/// Allocate a contiguous page-table chunk from `Frames` outside mapping locks,
/// falling back to smaller chunks under physical fragmentation.
#[cfg(not(test))]
pub(crate) fn allocate_table_chunk(
    frames: &'static crate::frame_owner::Frames,
) -> Result<PreparedTableChunk, TableError> {
    for pages in [256u64, 64, 16, 4, 1] {
        if let Ok(lease) = frames.allocate(pages, 1) {
            return PreparedTableChunk::from_pages(lease);
        }
    }
    Err(TableError::Capacity)
}

fn resolve_extent<'a>(
    bootstrap: &'a Extent,
    dynamic: &'a [Extent],
    total_pages: usize,
    id: TableId,
) -> Result<(&'a Extent, usize), TableError> {
    if id.0 < bootstrap.pages {
        return Ok((bootstrap, id.0));
    }
    if id.0 >= total_pages {
        return Err(TableError::Storage);
    }
    let pos = dynamic.partition_point(|e| e.id_start <= id.0);
    let extent = pos
        .checked_sub(1)
        .and_then(|i| dynamic.get(i))
        .ok_or(TableError::Storage)?;
    let local = id.0.checked_sub(extent.id_start).ok_or(TableError::Storage)?;
    if local >= extent.pages {
        return Err(TableError::Storage);
    }
    Ok((extent, local))
}

fn resolve_slot(
    bootstrap: &Extent,
    dynamic: &[Extent],
    total_pages: usize,
    id: TableId,
    slot: usize,
) -> Result<*mut u64, TableError> {
    if slot >= 512 {
        return Err(TableError::Storage);
    }
    let (extent, local) = resolve_extent(bootstrap, dynamic, total_pages, id)?;
    let word_offset = local
        .checked_mul(512)
        .and_then(|n| n.checked_add(slot))
        .ok_or(TableError::Storage)?;
    Ok(extent.pointer.wrapping_add(word_offset))
}

#[derive(Debug, PartialEq, Eq)]
pub enum AcquireError {
    AlreadyTaken,
    ImageRange,
}
pub struct Store {
    retained: &'static Retained,
    bootstrap: Extent,
    dynamic: alloc::vec::Vec<Extent>,
    total_pages: usize,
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
        bootstrap: Extent {
            id_start: 0,
            pages: P,
            physical_start,
            pointer,
        },
        dynamic: alloc::vec::Vec::new(),
        total_pages: P,
    })
}

impl TableStore for Store {
    fn capacity(&self) -> usize {
        self.total_pages
    }
    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        let (extent, local) = resolve_extent(&self.bootstrap, &self.dynamic, self.total_pages, id)?;
        extent
            .physical_start
            .checked_add((local as u64).checked_mul(4096).ok_or(TableError::Storage)?)
            .map(PhysAddr::new)
            .ok_or(TableError::Storage)
    }
    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        let ptr = resolve_slot(&self.bootstrap, &self.dynamic, self.total_pages, id, slot)?;
        // SAFETY: checked index in permanent aligned backing, no Rust reference
        // aliases; volatile permits observing the hardware's A/D updates.
        Ok(unsafe { ptr.read_volatile() })
    }
    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        let ptr = resolve_slot(&self.bootstrap, &self.dynamic, self.total_pages, id, slot)?;
        // SAFETY: unique mutable token is used by inactive build or by the
        // verified extension planner to initialize unreachable new arena pages.
        // The wrapper never exposes this Store for arbitrary live-table writes.
        unsafe {
            ptr.write_volatile(raw);
        }
        Ok(())
    }
}

impl GrowableTableStore for Store {
    type Extent = PreparedTableChunk;
    type Buffer = alloc::vec::Vec<Extent>;
    fn extent_count(&self) -> usize {
        self.dynamic.len()
    }
    fn extent_capacity(&self) -> usize {
        self.dynamic.capacity()
    }
    fn swap_extent_buffer(&mut self, mut buffer: Self::Buffer) -> Self::Buffer {
        if buffer.capacity() < self.dynamic.len() {
            return buffer;
        }
        buffer.clear();
        buffer.extend_from_slice(&self.dynamic);
        core::mem::replace(&mut self.dynamic, buffer)
    }
    fn attach_extent(&mut self, chunk: Self::Extent) -> Result<(PhysAddr, usize), TableError> {
        if self.dynamic.len() >= self.dynamic.capacity() {
            return Err(TableError::Capacity);
        }
        let new_total = self
            .total_pages
            .checked_add(chunk.page_count)
            .ok_or(TableError::Allocation)?;
        let (physical_start, pointer, pages) = chunk.into_permanent();
        self.dynamic.push(Extent {
            id_start: self.total_pages,
            pages,
            physical_start,
            pointer,
        });
        self.total_pages = new_total;
        Ok((PhysAddr::new(physical_start), pages))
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
    let pages = mapping.virtual_range().page_count();
    let is_single_2m_block = mapping.kind() == MemoryKind::Normal
        && pages == 512
        && mapping.virtual_range().start().get() % (512 * aluminos_memory::PAGE_SIZE) == 0
        && mapping.physical_range().start().get() % (512 * aluminos_memory::PAGE_SIZE) == 0;
    if W == 0 || W > OWNED_EXTENSION_WRITES
        || mapping.permissions() != Permissions::ReadWrite
        || (pages > W as u64 && !(is_single_2m_block && W >= 4))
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
    bootstrap: Extent,
    dynamic: alloc::vec::Vec<Extent>,
    total_pages: usize,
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
            bootstrap: self.bootstrap,
            dynamic: alloc::vec::Vec::new(),
            total_pages: self.bootstrap.pages,
        }
    }
}
impl Publication {
    #[allow(dead_code)]
    pub(crate) fn extent_capacity(&self) -> usize {
        self.dynamic.capacity()
    }
    #[allow(dead_code)]
    pub(crate) fn swap_extent_buffer(
        &mut self,
        mut buffer: alloc::vec::Vec<Extent>,
    ) -> alloc::vec::Vec<Extent> {
        if buffer.capacity() < self.dynamic.len() {
            return buffer;
        }
        buffer.clear();
        buffer.extend_from_slice(&self.dynamic);
        core::mem::replace(&mut self.dynamic, buffer)
    }
    #[allow(dead_code)]
    pub(crate) fn attach_extent(&mut self, extent: PublicationExtent) -> Result<(), TableError> {
        if self.dynamic.len() >= self.dynamic.capacity() {
            return Err(TableError::Capacity);
        }
        let new_total = self
            .total_pages
            .checked_add(extent.page_count)
            .ok_or(TableError::Allocation)?;
        self.dynamic.push(Extent {
            id_start: self.total_pages,
            pages: extent.page_count,
            physical_start: extent.physical_start,
            pointer: extent.pointer,
        });
        self.total_pages = new_total;
        Ok(())
    }
    fn publication_ptr(
        &self,
        allocated: usize,
        write: &aluminos_memory::tables::ExtensionWrite,
        observed: u64,
    ) -> Result<*mut u64, TableError> {
        if allocated > self.total_pages || write.table.0 >= allocated {
            return Err(TableError::Allocation);
        }
        let (extent, local) =
            resolve_extent(&self.bootstrap, &self.dynamic, self.total_pages, write.table)
                .map_err(|_| TableError::Allocation)?;
        let local_write = aluminos_memory::tables::ExtensionWrite {
            table: TableId(local),
            ..*write
        };
        let offset = publication_offset(
            extent.physical_start,
            extent.pages,
            extent.pages,
            &local_write,
            observed,
        )?;
        Ok(extent.pointer.wrapping_add(offset))
    }
    fn replacement_ptr(
        &self,
        allocated: usize,
        write: &aluminos_memory::tables::ExtensionWrite,
    ) -> Result<*mut u64, TableError> {
        if allocated > self.total_pages || write.table.0 >= allocated {
            return Err(TableError::Allocation);
        }
        let (extent, local) =
            resolve_extent(&self.bootstrap, &self.dynamic, self.total_pages, write.table)
                .map_err(|_| TableError::Allocation)?;
        let local_write = aluminos_memory::tables::ExtensionWrite {
            table: TableId(local),
            ..*write
        };
        let offset = replacement_offset(
            extent.physical_start,
            extent.pages,
            extent.pages,
            &local_write,
        )?;
        Ok(extent.pointer.wrapping_add(offset))
    }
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
            let ptr = self.publication_ptr(allocated, w, 0)?;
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
            let observed = unsafe { ptr.read_volatile() };
            self.publication_ptr(allocated, w, observed)?;
        }
        for w in writes {
            let ptr = self.publication_ptr(allocated, w, 0)?;
            // SAFETY: all destinations were checked invalid, identity matched and
            // the caller excludes other writers. Never touches a valid descriptor.
            unsafe {
                ptr.write_volatile(w.value);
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
            let ptr = self.replacement_ptr(allocated, w)?;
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
            let observed = unsafe { ptr.read_volatile() };
            if (observed ^ w.expected) & !hardware_bits != 0 {
                return Err(TableError::Mismatch);
            }
        }
        for w in writes {
            let ptr = self.replacement_ptr(allocated, w)?;
            // SAFETY: entire plan checked before publication. Caller excludes
            // access to these owned virtual leaves on every CPU during change.
            unsafe {
                let ad = ptr.read_volatile() & hardware_bits;
                ptr.write_volatile(if w.value == 0 {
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
