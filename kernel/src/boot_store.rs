//! Permanent page-table backing and volatile descriptor access.
extern crate alloc;

use crate::{boot_memory::BootManifest, derpl_bridge::boot_tables as bt};
use alloc::vec::Vec;
use aluminos_memory::{
    Mapping, MemoryKind, Permissions, PhysAddr,
    tables::{ExtensionWrite, GrowableTableStore, TableError, TableExtent, TableId, TableStore},
};
use core::cell::UnsafeCell;
use spin::Mutex;

pub const TABLE_PAGES: usize = bt::TABLE_PAGES;
pub(crate) const EXTENSION_WRITES: usize = bt::EXTENSION_WRITES;
pub(crate) const OWNED_EXTENSION_WRITES: usize = crate::arch::paging::OWNED_JOURNAL_WRITES;
const _: () = assert!(OWNED_EXTENSION_WRITES == bt::OWNED_WRITES);
const _: () = assert!(crate::boot_memory::MAP_CAPACITY == bt::MAP_CAPACITY);

#[repr(C, align(4096))]
struct Pages<const P: usize>(UnsafeCell<[[u64; 512]; P]>);

struct Storage<const P: usize> {
    pages: Pages<P>,
    manifest: UnsafeCell<BootManifest>,
}

impl<const P: usize> Storage<P> {
    const fn new() -> Self {
        Self {
            pages: Pages(UnsafeCell::new([[0; 512]; P])),
            manifest: UnsafeCell::new(BootManifest::new()),
        }
    }
}

// SAFETY: take and retain_manifest each grant exclusive initialization once.
// Only volatile accesses through the owner touch the table pages.
unsafe impl<const P: usize> Sync for Storage<P> {}
static STORAGE: Storage<TABLE_PAGES> = Storage::new();
static TRANSITION: Storage<{ bt::TRANSITION_PAGES }> = Storage::new();

pub type Extent = bt::BtRecord;

// Growth and owned remaps require the committed directories of both arenas.
static DIRECTORIES: Mutex<[Vec<Extent>; 2]> = Mutex::new([Vec::new(), Vec::new()]);

// Host slices may have only word alignment. Keep the actual backing addresses.
#[cfg(test)]
static HOST_BASES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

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
    pub(crate) owned_extents: Vec<TableExtent>,
    pub(crate) owned_by_phys: Vec<TableExtent>,
    pub(crate) store: Vec<Extent>,
    pub(crate) publication: Vec<Extent>,
}
impl PreparedExtentBuffers {
    #[allow(dead_code)]
    pub(crate) fn allocate(capacity: usize) -> Result<Self, TableError> {
        let mut owned_extents = Vec::new();
        owned_extents
            .try_reserve_exact(capacity)
            .map_err(|_| TableError::Capacity)?;
        let mut owned_by_phys = Vec::new();
        owned_by_phys
            .try_reserve_exact(capacity)
            .map_err(|_| TableError::Capacity)?;
        let mut store = Vec::new();
        store
            .try_reserve_exact(capacity)
            .map_err(|_| TableError::Capacity)?;
        let mut publication = Vec::new();
        publication
            .try_reserve_exact(capacity)
            .map_err(|_| TableError::Capacity)?;
        Ok(Self {
            owned_extents,
            owned_by_phys,
            store,
            publication,
        })
    }
    #[allow(dead_code)]
    pub(crate) fn capacity(&self) -> usize {
        bt::buffer_capacity(
            self.owned_extents.capacity(),
            self.owned_by_phys.capacity(),
            self.store.capacity(),
            self.publication.capacity(),
        )
    }
}

#[allow(dead_code)]
pub(crate) fn empty_extents() -> Vec<Extent> {
    Vec::new()
}

#[cfg(not(test))]
impl PreparedTableChunk {
    pub(crate) fn from_pages(
        pages: crate::frame_owner::Pages<'static>,
    ) -> Result<Self, TableError> {
        let range = pages.range();
        let page_count = usize::try_from(range.page_count()).map_err(|_| TableError::Allocation)?;
        let physical_start = range.start().get();
        let pointer = core::ptr::with_exposed_provenance_mut::<u64>(pages.address());
        if !bt::valid_extent(extent(0, physical_start, pointer, page_count)) {
            return Err(TableError::Allocation);
        }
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
        let pointer = pages.as_mut_ptr().cast::<u64>();
        if !bt::valid_extent(extent(0, physical_start, pointer, page_count)) {
            return Err(TableError::Allocation);
        }
        if pointer.addr() % 4096 != 0 {
            HOST_BASES.lock().push(pointer.expose_provenance());
        }
        Ok(Self {
            physical_start,
            pointer,
            page_count,
        })
    }
}

impl PreparedTableChunk {
    #[allow(dead_code)]
    pub(crate) fn physical_range(&self) -> (u64, u64) {
        (
            self.physical_start,
            self.physical_start + (self.page_count as u64) * 4096,
        )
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
}

#[allow(dead_code)]
pub(crate) const TABLE_LOW_WATERMARK: usize = bt::LOW_WATERMARK;

#[allow(dead_code)]
pub(crate) fn is_recoverable_table_growth_msg(msg: &str) -> bool {
    bt::recoverable(msg)
}

#[allow(dead_code)]
pub(crate) fn worst_case_tables(page_count: u64) -> usize {
    bt::worst_case_tables(page_count)
}

#[allow(dead_code)]
pub(crate) fn worst_case_tables_for_mapping(page_count: u64, huge_aligned: bool) -> usize {
    bt::worst_case_tables_for_mapping(page_count, huge_aligned)
}

#[cfg(not(test))]
pub(crate) fn allocate_table_chunk(
    frames: &'static crate::frame_owner::Frames,
) -> Result<PreparedTableChunk, TableError> {
    for attempt in 0.. {
        let pages = bt::chunk_pages(attempt);
        if pages == 0 {
            break;
        }
        if let Ok(lease) = frames.allocate(pages as u64, 1) {
            return PreparedTableChunk::from_pages(lease);
        }
    }
    Err(TableError::Capacity)
}

fn check(status: u32) -> Result<(), TableError> {
    match status {
        bt::OK => Ok(()),
        bt::CAPACITY => Err(TableError::Capacity),
        bt::ALLOCATION => Err(TableError::Allocation),
        bt::MISMATCH => Err(TableError::Mismatch),
        bt::DESCRIPTOR => Err(TableError::Descriptor),
        bt::GEOMETRY => Err(TableError::Geometry),
        _ => Err(TableError::Storage),
    }
}

fn extent(id_start: usize, physical_start: u64, pointer: *mut u64, pages: usize) -> bt::BtExtent {
    let virtual_start = pointer.expose_provenance() as u64;
    #[cfg(test)]
    let virtual_start = virtual_start & !4095;
    bt::BtExtent {
        id_start,
        pages,
        physical_start,
        virtual_start,
    }
}

fn swap_buffer(current: &mut Vec<Extent>, mut buffer: Vec<Extent>) -> Vec<Extent> {
    if buffer.capacity() < current.len() {
        return buffer;
    }
    buffer.resize(current.len(), Extent::default());
    if !bt::swap_buffer(current, &mut buffer) {
        return buffer;
    }
    core::mem::replace(current, buffer)
}

#[derive(Debug, PartialEq, Eq)]
pub enum AcquireError {
    AlreadyTaken,
    ImageRange,
}

#[derive(Clone, Copy)]
struct Arena {
    transition: bool,
    #[cfg(test)]
    physical_delta: u64,
}

pub struct Store {
    arena: Arena,
    manifest: &'static UnsafeCell<BootManifest>,
}

pub fn arena_virtual_extent() -> (u64, u64) {
    let start = STORAGE.pages.0.get() as u64;
    (start, start + (TABLE_PAGES as u64) * 4096)
}

/// Acquire the arena once, consuming acquisition even on failure.
///
/// # Safety
/// The authenticated image mapping must be live, permanent, linearly backed
/// normal WB RAM. Only the bootstrap CPU may access the arena until activation.
/// Afterward only exclusive architecture transactions may write descriptors.
/// No Rust references may alias pages subject to hardware A/D updates.
pub unsafe fn take(
    image_physical: u64,
    image_virtual: u64,
    image_end: u64,
) -> Result<Store, AcquireError> {
    acquire(&STORAGE, false, image_physical, image_virtual, image_end)
}

pub fn transition_virtual_extent() -> (u64, u64) {
    let start = TRANSITION.pages.0.get() as u64;
    (start, start + bt::TRANSITION_PAGES as u64 * 4096)
}

/// Acquire the disjoint permanent transition arena.
/// # Safety
/// Same image and ownership requirements as `take`. Transition tables must
/// never be edited while reachable by hardware.
#[allow(dead_code)]
pub unsafe fn take_transition(
    image_physical: u64,
    image_virtual: u64,
    image_end: u64,
) -> Result<Store, AcquireError> {
    acquire(&TRANSITION, true, image_physical, image_virtual, image_end)
}

fn acquire<const P: usize>(
    storage: &'static Storage<P>,
    transition: bool,
    physical: u64,
    virtual_start: u64,
    virtual_end: u64,
) -> Result<Store, AcquireError> {
    let start = storage.pages.0.get().expose_provenance() as u64;
    let image = bt::BtImage {
        physical,
        virtual_start,
        virtual_end,
    };
    #[cfg(test)]
    let (image, physical_delta) = {
        let main = arena_virtual_extent();
        let temp = transition_virtual_extent();
        let bounds = if transition { temp } else { main };
        let span = bt::BtSpan {
            start,
            end: virtual_end,
        };
        // Host encoders can assign overlapping physical ranges to distinct arenas.
        if (transition || physical == start)
            && (virtual_start, virtual_end) == bounds
            && bt::physical_range(image, span).end != 0
        {
            let base = main.0.min(temp.0);
            let host = bt::BtImage {
                physical: base,
                virtual_start: base,
                virtual_end: main.1.max(temp.1),
            };
            (host, physical.wrapping_sub(start))
        } else {
            (image, 0)
        }
    };
    match bt::take(transition, image, start) {
        bt::OK => Ok(Store {
            arena: Arena {
                transition,
                #[cfg(test)]
                physical_delta,
            },
            manifest: &storage.manifest,
        }),
        bt::TAKEN => Err(AcquireError::AlreadyTaken),
        _ => Err(AcquireError::ImageRange),
    }
}

impl Arena {
    fn lookup(
        self,
        records: &[Extent],
        id: TableId,
        slot: usize,
    ) -> Result<bt::BtLookup, TableError> {
        let target = bt::lookup(self.transition, records, id.0, slot);
        check(target.status)?;
        Ok(target)
    }

    fn lookup_store(self, id: TableId, slot: usize) -> Result<bt::BtLookup, TableError> {
        self.lookup(&DIRECTORIES.lock()[self.transition as usize], id, slot)
    }
}

fn slot_ptr(target: bt::BtLookup) -> *mut u64 {
    #[cfg(test)]
    if target.extent_idx != 0 {
        let address = target.slot_address as usize;
        let base = (address & !4095) - target.virtual_offset;
        if let Some(&actual) = HOST_BASES.lock().iter().find(|&&p| p & !4095 == base) {
            return core::ptr::with_exposed_provenance_mut(actual + (address - base));
        }
    }
    core::ptr::with_exposed_provenance_mut(target.slot_address as usize)
}

impl TableStore for Store {
    fn capacity(&self) -> usize {
        bt::stats(self.arena.transition).pages
    }

    fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
        let target = self.arena.lookup_store(id, 0)?;
        #[cfg(test)]
        if target.extent_idx == 0 {
            return Ok(PhysAddr::new(
                target.physical_addr.wrapping_add(self.arena.physical_delta),
            ));
        }
        Ok(PhysAddr::new(target.physical_addr))
    }

    fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
        let ptr = slot_ptr(self.arena.lookup_store(id, slot)?);
        // SAFETY: lookup bounds the aligned word in permanent table backing.
        Ok(unsafe { ptr.read_volatile() })
    }

    fn write(&mut self, id: TableId, slot: usize, raw: u64) -> Result<(), TableError> {
        let ptr = slot_ptr(self.arena.lookup_store(id, slot)?);
        // Builders initialize the slots of each new table in order.
        if slot == 0 && id.0 == bt::stats(self.arena.transition).allocated {
            let allocation = bt::allocate_table_id(self.arena.transition);
            check(allocation.status)?;
            if allocation.value != id.0 {
                return Err(TableError::Allocation);
            }
        }
        // SAFETY: the unique builder initializes only inactive or unreachable pages.
        unsafe { ptr.write_volatile(raw) };
        Ok(())
    }
}

impl GrowableTableStore for Store {
    type Extent = PreparedTableChunk;
    type Buffer = Vec<Extent>;

    fn extent_count(&self) -> usize {
        bt::stats(self.arena.transition).extents
    }

    fn extent_capacity(&self) -> usize {
        DIRECTORIES.lock()[self.arena.transition as usize].capacity()
    }

    fn swap_extent_buffer(&mut self, buffer: Self::Buffer) -> Self::Buffer {
        swap_buffer(
            &mut DIRECTORIES.lock()[self.arena.transition as usize],
            buffer,
        )
    }

    fn attach_extent(&mut self, mut chunk: Self::Extent) -> Result<(PhysAddr, usize), TableError> {
        let transition = self.arena.transition;
        let mut dirs = DIRECTORIES.lock();
        let [main, temporary] = &mut *dirs;
        let (records, peer) = if transition {
            (temporary, main)
        } else {
            (main, temporary)
        };
        let e = extent(
            self.capacity(),
            chunk.physical_start,
            chunk.pointer,
            chunk.page_count,
        );
        let len = records.len();
        if len < records.capacity() {
            records.push(Extent::default());
        }
        let reply = bt::attach_extent(transition, records, peer, e);
        if let Err(error) = check(reply.status) {
            records.truncate(len);
            return Err(error);
        }
        chunk.detach_lease().commit_permanent();
        Ok((PhysAddr::new(e.physical_start), e.pages))
    }
}

fn mapping(m: Mapping) -> bt::BtMapping {
    bt::BtMapping {
        virtual_start: m.virtual_range().start().get(),
        physical_start: m.physical_range().start().get(),
        pages: m.virtual_range().page_count(),
        permissions: match m.permissions() {
            Permissions::ReadOnly => bt::RO,
            Permissions::ReadWrite => bt::RW,
            Permissions::ReadExecute => bt::RX,
        },
        kind: match m.kind() {
            MemoryKind::Normal => bt::NORMAL,
            MemoryKind::Device => bt::DEVICE,
            MemoryKind::DeviceWriteCombining => bt::DEVICE_WC,
            MemoryKind::DmaWriteCombining => bt::DMA_WC,
            MemoryKind::BootFramebuffer => bt::BOOT_FB,
        },
    }
}

// Bootstrap runs before heap admission. Keep the conversion buffer off the stack.
fn with_manifest(source: &BootManifest, f: impl FnOnce(&[bt::BtManifestRegion]) -> u32) -> u32 {
    const EMPTY: bt::BtManifestRegion = bt::BtManifestRegion {
        mapping: bt::BtMapping {
            virtual_start: 0,
            physical_start: 0,
            pages: 0,
            permissions: bt::RO,
            kind: bt::NORMAL,
        },
        excluded: false,
    };
    static BUFFER: Mutex<[bt::BtManifestRegion; bt::MAP_CAPACITY]> =
        Mutex::new([EMPTY; bt::MAP_CAPACITY]);
    let mut buffer = BUFFER.lock();
    let Some(entries) = buffer.get_mut(..source.len()) else {
        return bt::CAPACITY;
    };
    for (entry, &m) in entries.iter_mut().zip(source.iter()) {
        entry.mapping = mapping(m);
    }
    f(entries)
}

fn retained_arena(retained: &BootManifest) -> Option<bool> {
    if core::ptr::eq(retained, STORAGE.manifest.get()) {
        Some(false)
    } else if core::ptr::eq(retained, TRANSITION.manifest.get()) {
        Some(true)
    } else {
        None
    }
}

fn admission(status: u32) -> Result<(), &'static str> {
    match status {
        bt::OK => Ok(()),
        bt::BOUND => Err("extension requires bounded RW/NX pages"),
        bt::COVERAGE => Err("new Normal backing lacks retained RW/NX coverage"),
        bt::DEVICE_ALIAS => Err("device overlaps retained RAM or framebuffer"),
        bt::WC_ALIAS => Err("WC device overlaps retained resource"),
        bt::DMA_BOOT_ONLY => Err("DMA cache type established at boot only"),
        bt::FRAMEBUFFER => Err("framebuffer extension unsupported"),
        bt::KIND => Err("owned remap requires normal RAM"),
        bt::GEOMETRY => Err("owned remap geometry"),
        bt::EXCLUDED => Err("owned remap overlaps retained resource"),
        _ => Err("invalid retained mapping manifest"),
    }
}

#[cfg(test)]
pub(crate) fn extension_allowed(
    retained: &BootManifest,
    request: Mapping,
) -> Result<(), &'static str> {
    admission(with_manifest(retained, |entries| {
        bt::extension_allowed(entries, &[], mapping(request))
    }))
}

pub(crate) fn extension_allowed_bounded<const W: usize>(
    retained: &BootManifest,
    request: Mapping,
) -> Result<(), &'static str> {
    let m = mapping(request);
    admission(match retained_arena(retained) {
        Some(transition) => bt::retained_extension(transition, &[], m, W),
        None => with_manifest(retained, |entries| {
            bt::extension_allowed_bounded(entries, &[], m, W)
        }),
    })
}

#[allow(dead_code)]
pub(crate) fn owned_remap_allowed_bounded<const W: usize>(
    retained: &BootManifest,
    request: Mapping,
) -> Result<(), &'static str> {
    let transition = retained_arena(retained).ok_or("invalid retained mapping manifest")?;
    let dirs = DIRECTORIES.lock();
    admission(bt::owned_remap_allowed_bounded(
        transition,
        &dirs[transition as usize],
        &dirs[!transition as usize],
        &[],
        mapping(request),
        W,
    ))
}

fn descriptor(write: &ExtensionWrite, observed: u64) -> bt::BtWrite {
    bt::BtWrite {
        table: write.table.0,
        table_address: write.table_address.get(),
        slot: write.slot,
        expected: write.expected,
        value: write.value,
        observed,
    }
}

#[allow(dead_code)]
pub(crate) fn publication_offset(
    physical_start: u64,
    pages: usize,
    allocated: usize,
    write: &ExtensionWrite,
    observed: u64,
) -> Result<usize, TableError> {
    let result = bt::publication_offset(
        physical_start,
        pages,
        allocated,
        descriptor(write, observed),
    );
    check(result.status)?;
    Ok(result.value)
}

pub(crate) struct Publication {
    arena: Arena,
    dynamic: Vec<Extent>,
}

impl Store {
    pub(crate) fn retain_manifest(
        &mut self,
        source: &BootManifest,
    ) -> Result<&'static BootManifest, TableError> {
        check(with_manifest(source, |entries| {
            bt::retain_manifest(self.arena.transition, entries)
        }))?;
        // SAFETY: successful retention grants the only write to this static manifest.
        let retained = unsafe { &mut *self.manifest.get() };
        for &m in source.iter() {
            retained.insert(m).map_err(TableError::Manifest)?;
        }
        Ok(retained)
    }

    pub(crate) fn publication(&self) -> Publication {
        assert!(
            bt::handoff(self.arena.transition),
            "table owner already handed off"
        );
        Publication {
            arena: self.arena,
            dynamic: Vec::new(),
        }
    }
}

impl Publication {
    #[allow(dead_code)]
    pub(crate) fn extent_capacity(&self) -> usize {
        self.dynamic.capacity()
    }

    #[allow(dead_code)]
    pub(crate) fn swap_extent_buffer(&mut self, buffer: Vec<Extent>) -> Vec<Extent> {
        swap_buffer(&mut self.dynamic, buffer)
    }

    #[allow(dead_code)]
    pub(crate) fn attach_extent(&mut self, token: PublicationExtent) -> Result<(), TableError> {
        if self.dynamic.len() == self.dynamic.capacity() {
            return Err(TableError::Capacity);
        }
        let record = *DIRECTORIES.lock()[self.arena.transition as usize]
            .get(self.dynamic.len())
            .ok_or(TableError::Storage)?;
        if record.extent
            != extent(
                record.extent.id_start,
                token.physical_start,
                token.pointer,
                token.page_count,
            )
        {
            return Err(TableError::Allocation);
        }
        self.dynamic.push(record);
        Ok(())
    }

    /// # Safety
    /// Same owner and exclusive access as `publish_bounded`.
    #[cfg(test)]
    pub(crate) unsafe fn publish(
        &mut self,
        writes: &[ExtensionWrite],
        allocated: usize,
    ) -> Result<(), TableError> {
        // SAFETY: identical owner contract and fixed journal bound.
        unsafe { self.publish_bounded::<EXTENSION_WRITES>(writes, allocated) }
    }

    /// # Safety
    /// The caller holds the exclusive table transaction with interrupts masked.
    /// All writes belong to this owner's inspected additive plan. New pages are
    /// initialized and ordered before publication. Maintenance follows on error too.
    pub(crate) unsafe fn publish_bounded<const W: usize>(
        &mut self,
        writes: &[ExtensionWrite],
        allocated: usize,
    ) -> Result<(), TableError> {
        // SAFETY: caller provides exclusive publication of invalid entries.
        unsafe { self.commit::<W>(writes, allocated, None) }
    }

    /// # Safety
    /// Same owner and exclusive access as `replace_bounded`.
    #[cfg(test)]
    pub(crate) unsafe fn replace(
        &mut self,
        writes: &[ExtensionWrite],
        allocated: usize,
        hardware_bits: u64,
    ) -> Result<(), TableError> {
        // SAFETY: identical owner contract and fixed journal bound.
        unsafe { self.replace_bounded::<EXTENSION_WRITES>(writes, allocated, hardware_bits) }
    }

    /// # Safety
    /// The caller holds the exclusive table transaction with interrupts masked
    /// and excludes access on all CPUs. The plan and hardware bits are authenticated.
    /// Invalidate even on error and verify the root before releasing any backing.
    pub(crate) unsafe fn replace_bounded<const W: usize>(
        &mut self,
        writes: &[ExtensionWrite],
        allocated: usize,
        hardware_bits: u64,
    ) -> Result<(), TableError> {
        // SAFETY: caller provides exclusive change authority for these leaves.
        unsafe { self.commit::<W>(writes, allocated, Some(hardware_bits)) }
    }

    /// # Safety
    /// Requires the exclusive additive or change transaction selected by `hardware`.
    unsafe fn commit<const W: usize>(
        &mut self,
        writes: &[ExtensionWrite],
        allocated: usize,
        hardware: Option<u64>,
    ) -> Result<(), TableError> {
        const EMPTY: bt::BtWrite = bt::BtWrite {
            table: 0,
            table_address: 0,
            slot: 0,
            expected: 0,
            value: 0,
            observed: 0,
        };
        struct Journal {
            writes: [bt::BtWrite; bt::OWNED_WRITES],
            addresses: [usize; bt::OWNED_WRITES],
        }
        static JOURNAL: Mutex<Journal> = Mutex::new(Journal {
            writes: [EMPTY; bt::OWNED_WRITES],
            addresses: [0; bt::OWNED_WRITES],
        });
        let mut buffer = JOURNAL.lock();
        let Journal {
            writes: entries,
            addresses,
        } = &mut *buffer;
        let journal = entries
            .get_mut(..W)
            .and_then(|bounded| bounded.get_mut(..writes.len()))
            .ok_or(TableError::Capacity)?;
        let addresses = &mut addresses[..journal.len()];
        let transition = self.arena.transition;
        // SAFETY: lookup bounds every volatile access. The complete journal is
        // checked before any write, and the caller excludes competing writers.
        unsafe {
            for ((entry, addr), w) in journal.iter_mut().zip(&mut *addresses).zip(writes) {
                let target = self
                    .arena
                    .lookup(&self.dynamic, w.table, w.slot)
                    .map_err(|_| TableError::Allocation)?;
                let ptr = slot_ptr(target);
                *addr = ptr.expose_provenance();
                *entry = descriptor(w, 0);
                #[cfg(test)]
                if target.extent_idx == 0 {
                    entry.table_address =
                        entry.table_address.wrapping_sub(self.arena.physical_delta);
                }
                if entry.table < allocated && entry.table_address == target.physical_addr {
                    entry.observed = ptr.read_volatile();
                }
            }
            check(match hardware {
                Some(mask) => {
                    bt::change_bounded(transition, &self.dynamic, allocated, journal, W, mask)
                }
                None => bt::publish_bounded(transition, &self.dynamic, allocated, journal, W),
            })?;
            for (w, &address) in journal.iter().zip(addresses.iter()) {
                let ptr = core::ptr::with_exposed_provenance_mut::<u64>(address);
                let value = match hardware {
                    Some(mask) => bt::change_value(w.value, ptr.read_volatile(), mask),
                    None => w.value,
                };
                ptr.write_volatile(value);
            }
        }
        Ok(())
    }
}

#[test]
fn bounded_extension_allows_aligned_block_only_with_ancestor_budget() {
    use aluminos_memory::{PhysRange, VirtAddr, VirtRange};
    let block = Mapping::new(
        VirtRange::new(VirtAddr::new(0x400000), 0x200000).unwrap(),
        PhysRange::new(PhysAddr::new(0x200000), 0x200000).unwrap(),
        Permissions::ReadWrite,
        MemoryKind::Normal,
    )
    .unwrap();
    let mut retained = BootManifest::new();
    retained.insert(block).unwrap();
    assert_eq!(
        extension_allowed_bounded::<3>(&retained, block),
        Err("extension requires bounded RW/NX pages")
    );
    assert_eq!(extension_allowed_bounded::<4>(&retained, block), Ok(()));
    assert!(extension_allowed_bounded::<{ OWNED_EXTENSION_WRITES + 1 }>(&retained, block).is_err());
}
