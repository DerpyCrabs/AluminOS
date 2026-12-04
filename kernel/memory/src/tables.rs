//! Bounded four-level, 512-slot, 4 KiB tables and verified plans. No activation API.
//!
//! These public safe traits describe numeric storage and semantics, not physical
//! ownership. Arbitrary implementations may lie, share interior mutable backing,
//! or change their answers. Even successful verification is NOT authority for
//! hardware activation. Architecture code must separately enforce trusted stable
//! physical identity, exclusive permanent ownership, control state and safe access
//! to hardware-updated entries. Neither wrapper lends its store or encoder out.
extern crate alloc;
use crate::{
    Manifest, MemoryKind, PAGE_SIZE, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
mod owned;
pub use owned::{OwnedPlan, OwnedTables, TableExtent};

pub const LEVELS: usize = 4;
pub const SLOTS: usize = 512;

/// Numeric store index, never an ownership capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    Capacity,
    Storage,
    Geometry,
    Descriptor,
    Allocation,
    ReusedTable,
    UnreachableTable,
    Mismatch,
    Manifest(crate::ManifestError),
}

/// All pages have 512 entries. Methods must return errors for invalid indices.
/// Physical addresses must be stable, unique, aligned identities of whole pages.
/// This is a safe semantic contract, not a trusted hardware access contract.
pub trait TableStore {
    fn capacity(&self) -> usize;
    fn physical_address(&self, table: TableId) -> Result<PhysAddr, TableError>;
    fn read(&self, table: TableId, slot: usize) -> Result<u64, TableError>;
    fn write(&mut self, table: TableId, slot: usize, raw: u64) -> Result<(), TableError>;
}
/// Safe extension trait for stores that can permanently attach additional
/// contiguous physical page-table extents after bootstrap admission.
pub trait GrowableTableStore: TableStore {
    type Extent;
    type Buffer;
    fn extent_count(&self) -> usize;
    fn extent_capacity(&self) -> usize;
    /// Replace the store's internal extent buffer with a pre-allocated buffer,
    /// returning the old buffer to be dropped outside any mapping lock.
    fn swap_extent_buffer(&mut self, buffer: Self::Buffer) -> Self::Buffer;
    /// Permanently attach a contiguous physical extent at `old_cap..old_cap + pages`.
    /// Returns `(physical_start, pages)`. Must perform zero heap allocations.
    fn attach_extent(&mut self, extent: Self::Extent) -> Result<(PhysAddr, usize), TableError>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub root: usize,
    pub indices: [usize; LEVELS],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeafAccess {
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
    pub user: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded<C> {
    Invalid,
    Table {
        address: PhysAddr,
        context: C,
    },
    Leaf {
        address: PhysAddr,
        access: LeafAccess,
        kind: MemoryKind,
    },
}

/// Backend geometry and strict descriptor interpretation. Levels are 0..=3,
/// root first. Levels 0..=2 may contain tables. Leaves are level 3 (4 KiB)
/// or explicitly supported level 2 (2 MiB); every other span is rejected.
/// Reject reserved bits, unsupported attributes and unsupported block leaves.
/// `Context` propagates ALL effective ancestor restrictions/attributes; returned
/// leaf access and kind must describe the effective mapping, not just leaf bits.
/// Geometry must round-trip locations and reject noncanonical/unsupported VAs.
/// Physical validation covers the entire aligned 4 KiB page, including PA width.
/// `invalid()` must decode to Invalid; encoding never silently truncates inputs.
/// Root count is exactly one or two and all answers must remain stable.
pub trait TableEncoder {
    type Context: Copy;
    fn root_count(&self) -> usize;
    fn root_context(&self, root: usize) -> Self::Context;
    /// Opt-in for checked canonical L3 recipes; no actual descriptor may be
    /// omitted, reused across inspections, or accepted by a hash/snapshot.
    fn canonical_leaf_runs(&self) -> bool {
        false
    }
    /// Return the exact first raw descriptor for a uniform linear Normal span;
    /// subsequent words MUST equal first + i*PAGE_SIZE. Prove complete span
    /// geometry/PA arithmetic and effective permissions under this fresh context.
    /// Unsupported kinds use the ordinary per-leaf decoder instead.
    fn canonical_leaf_run(
        &self,
        _virtual_range: VirtRange,
        _physical_range: PhysRange,
        _permissions: Permissions,
        _kind: MemoryKind,
        _context: Self::Context,
    ) -> Result<Option<u64>, TableError> {
        Ok(None)
    }

    /// Opt-in for immutable bootstrap construction only. Only 512-page blocks
    /// are supported; owned runtime policy is a separate opt-in below.
    fn bootstrap_block_pages(&self, _permissions: Permissions, _kind: MemoryKind) -> Option<u64> {
        None
    }
    /// Independent opt-in for exclusive owned runtime mappings. Only 512-page
    /// Normal blocks are supported; existing table descriptors are never promoted.
    fn owned_block_pages(&self, _permissions: Permissions, _kind: MemoryKind) -> Option<u64> {
        None
    }
    fn encode_block(
        &self,
        _level: usize,
        _address: PhysAddr,
        _permissions: Permissions,
        _kind: MemoryKind,
    ) -> Result<u64, TableError> {
        Err(TableError::Descriptor)
    }
    /// Descriptor leaf span at this level. Default backends remain 4 KiB-only.
    fn leaf_pages(&self, level: usize) -> Option<u64> {
        (level == 3).then_some(1)
    }
    /// Validate the complete linear span, not merely its first page. Backends
    /// may prove interval geometry directly; this default retains every prior
    /// per-page canonical-location roundtrip and physical-width check.
    fn validate_span(
        &self,
        virtual_range: VirtRange,
        physical_range: PhysRange,
    ) -> Result<(), TableError> {
        if virtual_range.page_count() != physical_range.page_count() {
            return Err(TableError::Geometry);
        }
        let roots = self.root_count();
        if !(1..=2).contains(&roots) {
            return Err(TableError::Geometry);
        }
        for page in 0..virtual_range.page_count() {
            let va = virtual_range.page(page).ok_or(TableError::Geometry)?;
            let loc = self.locate(va)?;
            if loc.root >= roots || loc.indices.iter().any(|i| *i >= SLOTS) {
                return Err(TableError::Geometry);
            }
            let offset = loc.indices.iter().fold(0u64, |v, i| (v << 9) | *i as u64) << 12;
            if self.virtual_address(loc.root, offset)? != va {
                return Err(TableError::Geometry);
            }
            self.validate_physical(physical_range.page(page).ok_or(TableError::Geometry)?)?;
        }
        Ok(())
    }
    fn locate(&self, address: VirtAddr) -> Result<Location, TableError>;
    /// `offset` is the 48-bit byte offset reconstructed from four indices.
    fn virtual_address(&self, root: usize, offset: u64) -> Result<VirtAddr, TableError>;
    fn validate_physical(&self, address: PhysAddr) -> Result<(), TableError>;
    fn invalid(&self) -> u64;
    fn encode_table(&self, level: usize, address: PhysAddr) -> Result<u64, TableError>;
    fn encode_leaf(
        &self,
        address: PhysAddr,
        permissions: Permissions,
        kind: MemoryKind,
    ) -> Result<u64, TableError>;
    fn decode(
        &self,
        level: usize,
        raw: u64,
        context: Self::Context,
    ) -> Result<Decoded<Self::Context>, TableError>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectionReport {
    /// Includes roots. Every allocated table must be reachable exactly once.
    pub table_pages: usize,
    pub leaf_pages: u64,
    /// Freshly decoded level-2 2 MiB descriptors, independent of builder policy.
    pub block_leaves: u64,
    /// Block counts classified by freshly verified effective permissions.
    pub block_read_only: u64,
    pub block_read_write: u64,
    pub block_read_execute: u64,
    /// Successfully checked multi-page L3 runs, with every raw word freshly read.
    pub canonical_leaf_runs: u64,
    pub root_pages: usize,
}

/// Consumed by verification; no mutable or borrowed storage escape hatch.
/// Dropping on failure discards the generic build, not external aliases that an
/// arbitrary safe store implementation may have created.
pub struct InactiveTables<S, E, const P: usize, const N: usize> {
    store: S,
    encoder: E,
    manifest: Manifest<N>,
    roots: [TableId; 2],
    root_count: usize,
    allocated: usize,
}
/// A semantic inspection result, NOT a hardware activation capability.
/// No store, encoder, or activation API is exposed. Exact change plans are
/// numeric protocols; only an external trusted owner may publish them live.
pub struct VerifiedTables<S, E, const P: usize, const N: usize> {
    tables: InactiveTables<S, E, P, N>,
    report: InspectionReport,
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> InactiveTables<S, E, P, N> {
    pub fn verify(self) -> Result<VerifiedTables<S, E, P, N>, TableError> {
        let report = inspect::<S, E, P, N>(
            &self.store,
            &self.encoder,
            &self.roots[..self.root_count],
            self.allocated,
            &self.manifest,
        )?;
        Ok(VerifiedTables {
            tables: self,
            report,
        })
    }
}
impl<S, E, const P: usize, const N: usize> VerifiedTables<S, E, P, N> {
    pub fn report(&self) -> InspectionReport {
        self.report
    }
    pub fn roots(&self) -> &[TableId] {
        &self.tables.roots[..self.tables.root_count]
    }
    /// Numeric translation within retained Normal RW intentions only. This is
    /// not DMA authority: the native owner must authenticate active tables and
    /// retain the allocation and mapping for the entire device access interval.
    pub fn normal_physical(&self, address: VirtAddr) -> Option<PhysAddr> {
        self.normal_physical_extent(address,1)
    }
    /// Prove the entire nonempty extent lies in one retained Normal RW
    /// intention, hence has one contiguous physical translation. This numeric
    /// result grants no DMA authority and does not retain allocation lifetime.
    pub fn normal_physical_extent(&self,address:VirtAddr,bytes:u64)->Option<PhysAddr> {
        if bytes==0 {return None;}
        let end=address.get().checked_add(bytes)?;
        let mapping = self.tables.manifest.find_virtual(address.get())?;
        let range = mapping.virtual_range();
        if mapping.kind() != crate::MemoryKind::Normal
            || mapping.permissions() != crate::Permissions::ReadWrite
            || address.get() < range.start().get() || end > range.end().get()
        { return None; }
        mapping.physical_range().start().get()
            .checked_add(address.get() - range.start().get()).map(PhysAddr::new)
    }
    /// Coverage in the immutable verified intentions; hardware activation and
    /// continued ownership remain the architecture owner's responsibility.
    pub fn covers(&self, requested: crate::Mapping) -> bool {
        self.tables.manifest.covers(requested)
    }
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> VerifiedTables<S, E, P, N> {
    /// Numeric address only; caller still establishes trusted physical identity.
    pub fn root_physical_address(&self, root: usize) -> Result<PhysAddr, TableError> {
        let id = *self.roots().get(root).ok_or(TableError::Geometry)?;
        physical(&self.tables.store, &self.tables.encoder, id)
    }
    /// Reinspect current entries using roots supplied by the trusted architecture
    /// readback. This numeric API cannot prove the caller actually read registers
    /// or completed required TLB invalidation. It never exposes mutable backing.
    pub fn inspect_roots(&self, actual: &[PhysAddr]) -> Result<InspectionReport, TableError> {
        self.check_root_addresses(actual)?;
        inspect_retained::<S, E, P, N>(
            &self.tables.store,
            &self.tables.encoder,
            self.roots(),
            self.tables.allocated,
            &self.tables.manifest,
        )
    }
    /// Compare numeric root identities only. Does not inspect descriptors or
    /// refresh the stored report. Trusted callers may pair this with a just
    /// completed publication inspection under uninterrupted exclusive ownership.
    pub fn check_root_addresses(&self, actual: &[PhysAddr]) -> Result<(), TableError> {
        if actual.len() != self.tables.root_count {
            return Err(TableError::Geometry);
        }
        for (index, address) in actual.iter().enumerate() {
            if *address != self.root_physical_address(index)? {
                return Err(TableError::Mismatch);
            }
        }
        Ok(())
    }

}
fn root_count<E: TableEncoder>(encoder: &E) -> Result<usize, TableError> {
    match encoder.root_count() {
        n @ 1..=2 => Ok(n),
        _ => Err(TableError::Geometry),
    }
}
fn location<E: TableEncoder>(
    encoder: &E,
    va: VirtAddr,
    roots: usize,
) -> Result<Location, TableError> {
    let loc = encoder.locate(va)?;
    if va.get() % PAGE_SIZE != 0 || loc.root >= roots || loc.indices.iter().any(|i| *i >= SLOTS) {
        return Err(TableError::Geometry);
    }
    let offset = loc.indices.iter().fold(0u64, |v, i| (v << 9) | *i as u64) << 12;
    if encoder.virtual_address(loc.root, offset)? != va {
        return Err(TableError::Geometry);
    }
    Ok(loc)
}
fn intentions<E: TableEncoder, const N: usize>(
    encoder: &E,
    manifest: &Manifest<N>,
    roots: usize,
    capacity: usize,
) -> Result<u64, TableError> {
    // Budget leaf descriptors before validating spans. Aligned Normal blocks
    // consume one descriptor apiece; account for both unaligned ends in pages.
    let mut remaining = (capacity as u64).checked_mul(SLOTS as u64).ok_or(TableError::Capacity)?;
    let mut count = 0u64;
    for m in manifest.iter() {
        let pages = m.virtual_range().page_count();
        count = count.checked_add(pages).ok_or(TableError::Capacity)?;
        let va = m.virtual_range().start().get() / PAGE_SIZE;
        let pa = m.physical_range().start().get() / PAGE_SIZE;
        let block = SLOTS as u64;
        let blocks = if m.kind() == MemoryKind::Normal
            && encoder.bootstrap_block_pages(m.permissions(), m.kind()) == Some(block)
            && va % block == pa % block
        {
            let prefix = (block - va % block) % block;
            pages.saturating_sub(prefix) / block
        } else {
            0
        };
        let descriptors = pages - blocks * (block - 1);
        remaining = remaining.checked_sub(descriptors).ok_or(TableError::Capacity)?;
    }
    for m in manifest.iter() {
        encoder.validate_span(m.virtual_range(), m.physical_range())?;
        // Recheck endpoints against this operation's captured root geometry.
        location(encoder, m.virtual_range().start(), roots)?;
        location(
            encoder,
            m.virtual_range()
                .page(m.virtual_range().page_count() - 1)
                .ok_or(TableError::Geometry)?,
            roots,
        )?;
    }
    Ok(count)
}
/// Greedy bootstrap granules never cross one already-validated intention.
fn bootstrap_leaf_pages<E: TableEncoder>(
    encoder: &E,
    mapping: crate::Mapping,
    page: u64,
) -> Result<u64, TableError> {
    let remaining = mapping
        .virtual_range()
        .page_count()
        .checked_sub(page)
        .ok_or(TableError::Geometry)?;
    match encoder.bootstrap_block_pages(mapping.permissions(), mapping.kind()) {
        None => Ok(1),
        Some(512) => {
            let va = mapping
                .virtual_range()
                .page(page)
                .ok_or(TableError::Geometry)?;
            let pa = mapping
                .physical_range()
                .page(page)
                .ok_or(TableError::Geometry)?;
            if mapping.kind() == MemoryKind::Normal
                && remaining >= 512
                && va.get() % (512 * PAGE_SIZE) == 0
                && pa.get() % (512 * PAGE_SIZE) == 0
            {
                if encoder.leaf_pages(2) != Some(512) {
                    return Err(TableError::Descriptor);
                }
                Ok(512)
            } else {
                Ok(1)
            }
        }
        Some(_) => Err(TableError::Geometry),
    }
}
fn physical<S: TableStore, E: TableEncoder>(
    store: &S,
    encoder: &E,
    id: TableId,
) -> Result<PhysAddr, TableError> {
    let pa = store.physical_address(id)?;
    if pa.get() % PAGE_SIZE != 0 || pa.get().checked_add(PAGE_SIZE - 1).is_none() {
        return Err(TableError::Allocation);
    }
    encoder.validate_physical(pa)?;
    Ok(pa)
}
// Exact topology and all required physical identities are checked before writes.
fn preflight<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    store: &S,
    encoder: &E,
    manifest: &Manifest<N>,
    roots: usize,
) -> Result<([Option<PhysAddr>; P], usize), TableError> {
    let mut keys = [None; P];
    let mut count = 0;
    let mut previous = [None; LEVELS];
    let mut add = |key: (usize, usize, usize)| -> Result<(), TableError> {
        // Adjacent leaves usually reuse the same ancestor prefixes. This cache
        // is numeric and local to this exact preflight, never backing authority.
        if previous[key.1] == Some(key) {
            return Ok(());
        }
        if let Err(index) = keys[..count].binary_search(&Some(key)) {
            if count >= P || count >= store.capacity() {
                return Err(TableError::Capacity);
            }
            // As with ExtensionOverlay, shift only for a genuinely new key.
            // Keep the exact set across mapping/root order changes.
            keys.copy_within(index..count, index + 1);
            keys[index] = Some(key);
            count += 1;
        }
        previous[key.1] = Some(key);
        Ok(())
    };
    for root in 0..roots {
        add((root, 0usize, 0usize))?;
    }
    for m in manifest.iter() {
        let mut page = 0;
        while page < m.virtual_range().page_count() {
            let pages = bootstrap_leaf_pages(encoder, *m, page)?;
            let leaf_level = if pages == 512 { 2 } else { 3 };
            let loc = location(
                encoder,
                m.virtual_range().page(page).ok_or(TableError::Geometry)?,
                roots,
            )?;
            let mut prefix = 0;
            for depth in 1..=leaf_level {
                prefix = prefix * SLOTS + loc.indices[depth - 1];
                add((loc.root, depth, prefix))?;
            }
            page += pages;
        }
    }
    let mut addresses = [None; P];
    for id in 0..count {
        let pa = physical(store, encoder, TableId(id))?;
        addresses[id] = Some(pa);
    }
    IdentityIndex::new(&addresses, count)?;
    Ok((addresses, count))
}
fn allocate<S: TableStore, E: TableEncoder, const P: usize>(
    store: &mut S,
    encoder: &E,
    allocated: &mut usize,
    addresses: &[Option<PhysAddr>; P],
) -> Result<TableId, TableError> {
    if *allocated >= P || addresses[*allocated].is_none() {
        return Err(TableError::Capacity);
    }
    let id = TableId(*allocated);
    for slot in 0..SLOTS {
        store.write(id, slot, encoder.invalid())?;
    }
    *allocated += 1;
    Ok(id)
}
enum TableBuf<T, const P: usize> {
    Fixed([T; P]),
    Memory(alloc::vec::Vec<T>),
}
impl<T, const P: usize> core::ops::Deref for TableBuf<T, P> {
    type Target = [T];
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Fixed(entries) => entries,
            Self::Memory(entries) => entries,
        }
    }
}
impl<T, const P: usize> core::ops::DerefMut for TableBuf<T, P> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Fixed(entries) => entries,
            Self::Memory(entries) => entries,
        }
    }
}
impl<T: Copy, const P: usize> TableBuf<T, P> {
    fn new(len: usize, fill: T, memory_backed: bool) -> Result<Self, TableError> {
        if memory_backed {
            let mut entries = alloc::vec::Vec::new();
            entries.try_reserve_exact(len).map_err(|_| TableError::Capacity)?;
            entries.resize(len, fill);
            Ok(Self::Memory(entries))
        } else {
            if len > P {
                return Err(TableError::Allocation);
            }
            Ok(Self::Fixed([fill; P]))
        }
    }
}
// Private, operation-local numeric index. It is rebuilt from the same freshly
// queried by-ID identities; it never certifies backing across operations.
struct IdentityIndex<const P: usize> {
    ids: TableBuf<usize, P>,
    count: usize,
}
impl<const P: usize> IdentityIndex<P> {
    fn new(addresses: &[Option<PhysAddr>; P], count: usize) -> Result<Self, TableError> {
        Self::new_with_mode(addresses, count, false)
    }
    fn new_with_mode(
        addresses: &[Option<PhysAddr>],
        count: usize,
        memory_backed: bool,
    ) -> Result<Self, TableError> {
        if count > addresses.len()
            || (!memory_backed && count > P)
            || addresses[..count].iter().any(Option::is_none)
        {
            return Err(TableError::Allocation);
        }
        let mut ids = TableBuf::new(count, 0, memory_backed)?;
        for (id, entry) in ids[..count].iter_mut().enumerate() {
            *entry = id;
        }
        ids[..count].sort_unstable_by_key(|id| addresses[*id].expect("checked identity").get());
        for pair in ids[..count].windows(2) {
            if addresses[pair[0]] == addresses[pair[1]] {
                return Err(TableError::Allocation);
            }
        }
        Ok(Self { ids, count })
    }
    fn resolve(
        &self,
        addresses: &[Option<PhysAddr>],
        allocated: usize,
        pa: PhysAddr,
    ) -> Result<TableId, TableError> {
        let position = self.ids[..self.count]
            .binary_search_by_key(&pa.get(), |id| addresses[*id].expect("checked identity").get())
            .map_err(|_| TableError::Allocation)?;
        let id = self.ids[position];
        if id >= allocated {
            return Err(TableError::Allocation);
        }
        Ok(TableId(id))
    }
}

/// Exact bounded preflight, without modifying storage or conferring ownership.
/// The store must already have sufficient capacity; the returned count can be
/// used to test a deliberately smaller inactive arena. Build revalidates it.
pub fn required_pages<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    store: &S,
    encoder: &E,
    manifest: &Manifest<N>,
) -> Result<usize, TableError> {
    let roots = root_count(encoder)?;
    intentions::<E, N>(encoder, manifest, roots, P)?;
    preflight::<S, E, P, N>(store, encoder, manifest, roots).map(|(_, needed)| needed)
}

/// Consumes store, encoder and validated manifest. Any failure drops all build
/// state; no partial table handle is returned. P bounds metadata and traversal.
pub fn build<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    mut store: S,
    encoder: E,
    manifest: Manifest<N>,
) -> Result<InactiveTables<S, E, P, N>, TableError> {
    let root_count = root_count(&encoder)?;
    intentions::<E, N>(&encoder, &manifest, root_count, P)?;
    let mut allocated = 0;
    let (addresses, needed) = preflight::<S, E, P, N>(&store, &encoder, &manifest, root_count)?;
    let identities = IdentityIndex::new(&addresses, needed)?;
    let mut roots = [TableId(0); 2];
    for root in &mut roots[..root_count] {
        *root = allocate(&mut store, &encoder, &mut allocated, &addresses)?;
    }
    for m in manifest.iter() {
        let mut page = 0;
        while page < m.virtual_range().page_count() {
            let pages = bootstrap_leaf_pages(&encoder, *m, page)?;
            let leaf_level = if pages == 512 { 2 } else { 3 };
            let loc = location(
                &encoder,
                m.virtual_range().page(page).ok_or(TableError::Geometry)?,
                root_count,
            )?;
            let mut table = roots[loc.root];
            let mut context = encoder.root_context(loc.root);
            for level in 0..=leaf_level {
                let slot = loc.indices[level];
                let decoded = encoder.decode(level, store.read(table, slot)?, context)?;
                if level == leaf_level {
                    if !matches!(decoded, Decoded::Invalid) {
                        return Err(TableError::Descriptor);
                    }
                    let pa = m.physical_range().page(page).ok_or(TableError::Geometry)?;
                    store.write(
                        table,
                        slot,
                        if pages == 512 {
                            encoder.encode_block(level, pa, m.permissions(), m.kind())?
                        } else {
                            encoder.encode_leaf(pa, m.permissions(), m.kind())?
                        },
                    )?;
                } else {
                    let (child, next) = match decoded {
                        Decoded::Invalid => {
                            let child = allocate(&mut store, &encoder, &mut allocated, &addresses)?;
                            let pa = addresses[child.0].ok_or(TableError::Allocation)?;
                            let raw = encoder.encode_table(level, pa)?;
                            store.write(table, slot, raw)?;
                            match encoder.decode(level, raw, context)? {
                                Decoded::Table { address, context } if address == pa => {
                                    (child, context)
                                }
                                _ => return Err(TableError::Descriptor),
                            }
                        }
                        Decoded::Table { address, context } => {
                            (identities.resolve(&addresses, allocated, address)?, context)
                        }
                        _ => return Err(TableError::Descriptor),
                    };
                    table = child;
                    context = next;
                }
            }
            page += pages;
        }
    }
    if allocated != needed {
        return Err(TableError::Allocation);
    }
    Ok(InactiveTables {
        store,
        encoder,
        manifest,
        roots,
        root_count,
        allocated,
    })
}

/// Independent whole-tree inspection. `allocated` names the exact contiguous
/// prefix of store pages, including roots. No builder bookkeeping is trusted.
/// Checks every slot of each reachable page; rejects cycles, shared children,
/// unreachable allocations, illegal levels, extra leaves and missing mappings.
/// Reads children only after resolving their PA against allocated identities.
/// Work is bounded by P*512 slots, P^2 identity/reachability lookup, and bounded
/// manifest comparisons; recursion depth is exactly at most four.
pub fn inspect<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    store: &S,
    encoder: &E,
    roots: &[TableId],
    allocated: usize,
    manifest: &Manifest<N>,
) -> Result<InspectionReport, TableError> {
    inspect_tree::<S, E, P, N>(store, encoder, roots, allocated, manifest, false)
}
fn inspect_retained<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    store: &S,
    encoder: &E,
    roots: &[TableId],
    allocated: usize,
    manifest: &Manifest<N>,
) -> Result<InspectionReport, TableError> {
    inspect_tree::<S, E, P, N>(store, encoder, roots, allocated, manifest, true)
}
fn inspect_tree<S: TableStore, E: TableEncoder, const P: usize, const N: usize>(
    store: &S,
    encoder: &E,
    roots: &[TableId],
    allocated: usize,
    manifest: &Manifest<N>,
    retain_empty: bool,
) -> Result<InspectionReport, TableError> {
    let root_count = root_count(encoder)?;
    if roots.len() != root_count {
        return Err(TableError::Geometry);
    }
    let memory_backed = manifest.is_memory_backed();
    let capacity = if memory_backed {
        store.capacity()
    } else {
        P.min(store.capacity())
    };
    if allocated > capacity || allocated < roots.len() {
        return Err(TableError::Allocation);
    }
    let expected = intentions::<E, N>(encoder, manifest, root_count, capacity)?;
    let mut addresses = TableBuf::<Option<PhysAddr>, P>::new(allocated, None, memory_backed)?;
    for id in 0..allocated {
        let pa = physical(store, encoder, TableId(id))?;
        addresses[id] = Some(pa);
    }
    let identities = IdentityIndex::<P>::new_with_mode(&addresses, allocated, memory_backed)?;
    let seen = TableBuf::<bool, P>::new(allocated, false, memory_backed)?;
    let mut walker = Walker {
        store,
        encoder,
        lookup: ManifestLookup::new(manifest)?,
        addresses,
        identities,
        allocated,
        seen,
        retain_empty,
        report: InspectionReport {
            table_pages: 0,
            leaf_pages: 0,
            block_leaves: 0,
            block_read_only: 0,
            block_read_write: 0,
            block_read_execute: 0,
            canonical_leaf_runs: 0,
            root_pages: root_count,
        },
    };
    for (root, id) in roots.iter().enumerate() {
        walker.walk(*id, 0, root, 0, encoder.root_context(root))?;
    }
    if walker.report.table_pages != allocated {
        return Err(TableError::UnreachableTable);
    }
    if walker.report.leaf_pages != expected {
        return Err(TableError::Mismatch);
    }
    Ok(walker.report)
}
// Each immutable inspection has its own cache. Manifest insertion forbids VA
// overlap, so a containing cached entry is exactly the unique lookup result.
// Numeric intention lookup only. Rebuilt for each inspection from the borrowed,
// validated immutable manifest; it says nothing about current hardware entries.
enum LookupEntries<'a,const N:usize> { Fixed([Option<&'a crate::Mapping>;N]), Memory(alloc::vec::Vec<Option<&'a crate::Mapping>>) }
impl<'a,const N:usize> core::ops::Deref for LookupEntries<'a,N> {
    type Target=[Option<&'a crate::Mapping>];
    fn deref(&self)->&Self::Target {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
impl<'a,const N:usize> core::ops::DerefMut for LookupEntries<'a,N> {
    fn deref_mut(&mut self)->&mut Self::Target {match self {Self::Fixed(entries)=>entries,Self::Memory(entries)=>entries}}
}
struct ManifestLookup<'a, const N: usize> {
    sorted: LookupEntries<'a,N>,
    count: usize,
    previous: Option<&'a crate::Mapping>,
    #[cfg(test)]
    scans: usize,
}
impl<'a, const N: usize> ManifestLookup<'a, N> {
    fn new(manifest: &'a Manifest<N>) -> Result<Self,TableError> {
        let count = manifest.len();
        let mut sorted = if manifest.is_memory_backed() {
            let mut entries=alloc::vec::Vec::new();
            entries.try_reserve_exact(count).map_err(|_|TableError::Capacity)?;
            entries.resize(count,None);LookupEntries::Memory(entries)
        } else {LookupEntries::Fixed([None;N])};
        for (entry, mapping) in sorted.iter_mut().zip(manifest.iter()) {
            *entry = Some(mapping);
        }
        sorted[..count].sort_unstable_by_key(|mapping| {
            mapping.expect("validated intention").virtual_range().start().get()
        });
        Ok(Self {
            sorted,
            count,
            previous: None,
            #[cfg(test)]
            scans: 0,
        })
    }
    fn get(&mut self, address: VirtAddr) -> Option<&'a crate::Mapping> {
        if let Some(mapping) = self.previous {
            if mapping.virtual_range().contains(address) {
                return Some(mapping);
            }
        }
        #[cfg(test)]
        { self.scans += 1; }
        let end = self.sorted[..self.count].partition_point(|mapping| {
            mapping.expect("validated intention").virtual_range().start().get() <= address.get()
        });
        self.previous = end.checked_sub(1)
            .and_then(|index| self.sorted[index])
            .filter(|mapping| mapping.virtual_range().contains(address));
        self.previous
    }
}
struct Walker<'a, S, E: TableEncoder, const P: usize, const N: usize> {
    store: &'a S,
    encoder: &'a E,
    lookup: ManifestLookup<'a, N>,
    addresses: TableBuf<Option<PhysAddr>, P>,
    identities: IdentityIndex<P>,
    allocated: usize,
    seen: TableBuf<bool, P>,
    retain_empty: bool,
    report: InspectionReport,
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> Walker<'_, S, E, P, N> {
    fn canonical_run(
        &mut self,
        id: TableId,
        slot: usize,
        root: usize,
        offset: u64,
        context: E::Context,
        first_actual: u64,
    ) -> Result<Option<u64>, TableError> {
        let va = self.encoder.virtual_address(root, offset)?;
        let mapping = self.lookup.get(va).ok_or(TableError::Mismatch)?;
        if mapping.kind() != MemoryKind::Normal {
            return Ok(None);
        }
        let pages = ((mapping.virtual_range().end().get() - va.get()) / PAGE_SIZE)
            .min((SLOTS - slot) as u64);
        if pages < 2 {
            return Ok(None);
        }
        if self.encoder.leaf_pages(3) != Some(1) {
            return Err(TableError::Descriptor);
        }
        let origin = location(self.encoder, va, self.report.root_pages)?;
        let actual_offset = origin
            .indices
            .iter()
            .fold(0u64, |v, i| (v << 9) | *i as u64)
            << 12;
        if origin.root != root || actual_offset != offset || origin.indices[3] != slot {
            return Err(TableError::Geometry);
        }
        let page = (va.get() - mapping.virtual_range().start().get()) / PAGE_SIZE;
        let pa = mapping
            .physical_range()
            .page(page)
            .ok_or(TableError::Geometry)?;
        let virtual_range =
            VirtRange::new(va, pages * PAGE_SIZE).map_err(|_| TableError::Geometry)?;
        let physical_range =
            PhysRange::new(pa, pages * PAGE_SIZE).map_err(|_| TableError::Geometry)?;
        let last = virtual_range.page(pages - 1).ok_or(TableError::Geometry)?;
        let end = location(self.encoder, last, self.report.root_pages)?;
        if end.root != root || end.indices[..3] != origin.indices[..3] {
            return Err(TableError::Geometry);
        }
        let Some(first_expected) = self.encoder.canonical_leaf_run(
            virtual_range,
            physical_range,
            mapping.permissions(),
            mapping.kind(),
            context,
        )?
        else {
            return Ok(None);
        };
        // The first word was read by walk in this same inspection. Never reread
        // it, and never infer the remaining words from that one observation.
        if first_actual != first_expected {
            return Err(TableError::Mismatch);
        }
        for index in 1..pages {
            let expected = first_expected
                .checked_add(index * PAGE_SIZE)
                .ok_or(TableError::Geometry)?;
            let actual = self.store.read(id, slot + index as usize)?;
            if actual != expected {
                return Err(TableError::Mismatch);
            }
        }
        self.report.leaf_pages = self
            .report
            .leaf_pages
            .checked_add(pages)
            .ok_or(TableError::Capacity)?;
        self.report.canonical_leaf_runs += 1;
        Ok(Some(pages))
    }
    fn walk(
        &mut self,
        id: TableId,
        level: usize,
        root: usize,
        prefix: u64,
        context: E::Context,
    ) -> Result<(), TableError> {
        if id.0 >= self.allocated {
            return Err(TableError::Allocation);
        }
        if self.seen[id.0] {
            return Err(TableError::ReusedTable);
        }
        self.seen[id.0] = true;
        self.report.table_pages += 1;
        let leaves_before = self.report.leaf_pages;
        let mut slot = 0;
        while slot < SLOTS {
            let offset = prefix | ((slot as u64) << (12 + 9 * (3 - level)));
            let raw = self.store.read(id, slot)?;
            if level == 3 && self.encoder.canonical_leaf_runs() && raw != self.encoder.invalid() {
                if let Some(pages) = self.canonical_run(id, slot, root, offset, context, raw)? {
                    slot += pages as usize;
                    continue;
                }
            }
            match self.encoder.decode(level, raw, context)? {
                Decoded::Invalid => (),
                Decoded::Table { address, context } => {
                    if level == 3 {
                        return Err(TableError::Descriptor);
                    }
                    let child = self.identities.resolve(&self.addresses, self.allocated, address)?;
                    self.walk(child, level + 1, root, offset, context)?;
                }
                Decoded::Leaf {
                    address,
                    access,
                    kind,
                } => {
                    let pages = match (level, self.encoder.leaf_pages(level)) {
                        (3, Some(1)) => 1,
                        (2, Some(512)) => 512,
                        _ => return Err(TableError::Descriptor),
                    };
                    let bytes = pages * PAGE_SIZE;
                    if pages == 1 {
                        self.encoder.validate_physical(address)?;
                    }
                    if address.get() % bytes != 0 || offset % bytes != 0 {
                        return Err(TableError::Descriptor);
                    }
                    let va = self.encoder.virtual_address(root, offset)?;
                    let loc = location(self.encoder, va, self.report.root_pages)?;
                    let actual_offset =
                        loc.indices.iter().fold(0u64, |v, i| (v << 9) | *i as u64) << 12;
                    if loc.root != root || actual_offset != offset {
                        return Err(TableError::Geometry);
                    }
                    if pages == 512 {
                        let virtual_range =
                            VirtRange::new(va, bytes).map_err(|_| TableError::Geometry)?;
                        let physical_range =
                            PhysRange::new(address, bytes).map_err(|_| TableError::Geometry)?;
                        self.encoder.validate_span(virtual_range, physical_range)?;
                        let last = virtual_range.page(pages - 1).ok_or(TableError::Geometry)?;
                        let end_loc = location(self.encoder, last, self.report.root_pages)?;
                        if end_loc.root != root
                            || end_loc.indices[..=level] != loc.indices[..=level]
                        {
                            return Err(TableError::Geometry);
                        }
                    }
                    let m = self.lookup.get(va).ok_or(TableError::Mismatch)?;
                    if pages == 512
                        && (va.get().checked_add(bytes).ok_or(TableError::Geometry)?
                            > m.virtual_range().end().get()
                            || kind != MemoryKind::Normal)
                    {
                        return Err(TableError::Mismatch);
                    }
                    let page = (va.get() - m.virtual_range().start().get()) / PAGE_SIZE;
                    if m.physical_range().page(page) != Some(address)
                        || m.kind() != kind
                        || !access.readable
                        || access.user
                        || access.writable != m.permissions().writable()
                        || access.executable != m.permissions().executable()
                    {
                        return Err(TableError::Mismatch);
                    }
                    self.report.leaf_pages = self
                        .report
                        .leaf_pages
                        .checked_add(pages)
                        .ok_or(TableError::Capacity)?;
                    if pages == 512 {
                        self.report.block_leaves += 1;
                        if access.executable {
                            self.report.block_read_execute += 1;
                        } else if access.writable {
                            self.report.block_read_write += 1;
                        } else {
                            self.report.block_read_only += 1;
                        }
                    }
                }
            }
            slot += 1;
        }
        if !self.retain_empty && level != 0 && self.report.leaf_pages == leaves_before {
            return Err(TableError::Mismatch);
        }
        Ok(())
    }
}

/// A numeric descriptor write, not permission to access physical memory.
/// Additive writes name invalid entries; exact change writes name inspected
/// leaves. Neither form confers permission to publish into live page tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtensionWrite {
    pub table: TableId,
    pub table_address: PhysAddr,
    pub slot: usize,
    pub expected: u64,
    pub value: u64,
}
const EMPTY_WRITE: ExtensionWrite = ExtensionWrite {
    table: TableId(0),
    table_address: PhysAddr::new(0),
    slot: 0,
    expected: 0,
    value: 0,
};

/// Consumes the old wrapper and holds a completely inspected prospective tree.
/// Used by both additive and exact change preparation. W bounds descriptor
/// writes (excluding initialization of new pages to invalid).
/// Dropping this plan before publish performs no writes. No mutable store escapes.
pub struct PreparedExtension<S, E, const P: usize, const N: usize, const W: usize> {
    old: VerifiedTables<S, E, P, N>,
    manifest: Manifest<N>,
    addresses: [Option<PhysAddr>; P],
    writes: [ExtensionWrite; W],
    count: usize,
    publication_count: usize,
    needed: usize,
}
struct ExtensionPlan<const P: usize, const N: usize, const W: usize> {
    manifest: Manifest<N>,
    addresses: [Option<PhysAddr>; P],
    writes: [ExtensionWrite; W],
    count: usize,
    publication_count: usize,
    needed: usize,
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> VerifiedTables<S, E, P, N> {
    /// Read-only preflight of one additive mapping. Rejects even identical VA
    /// overlap. Revalidates the entire old tree, manifest aliases, exact topology,
    /// identities, effective ancestor permissions and the complete proposed tree.
    /// Failure consumes this numeric wrapper, but performs no storage writes.
    /// Runtime owners should use `try_prepare_extension` to retain ownership on
    /// rejected requests. This convenience entry preserves the original API.
    pub fn prepare_extension<const W: usize>(
        self,
        requested: crate::Mapping,
    ) -> Result<PreparedExtension<S, E, P, N, W>, TableError> {
        self.try_prepare_extension(requested)
            .map_err(|(error, _)| error)
    }

    /// Recoverable read-only preflight. On ANY error, returns the original owner
    /// unchanged together with the error; no storage writes have occurred.
    /// Returning the owner preserves its lifetime, not proof that externally
    /// corrupted storage remains valid. A malformed old tree still requires the
    /// trusted caller to fail closed. Successful plans preserve all old mappings.
    pub fn try_prepare_extension<const W: usize>(
        self,
        requested: crate::Mapping,
    ) -> Result<PreparedExtension<S, E, P, N, W>, (TableError, Self)> {
        match self.plan_extension::<W>(requested) {
            Ok(plan) => Ok(PreparedExtension {
                old: self,
                manifest: plan.manifest,
                addresses: plan.addresses,
                writes: plan.writes,
                count: plan.count,
                publication_count: plan.publication_count,
                needed: plan.needed,
            }),
            Err(error) => Err((error, self)),
        }
    }

    fn plan_extension<const W: usize>(
        &self,
        requested: crate::Mapping,
    ) -> Result<ExtensionPlan<P, N, W>, TableError> {
        let t = &self.tables;
        inspect_retained::<S, E, P, N>(
            &t.store,
            &t.encoder,
            self.roots(),
            t.allocated,
            &t.manifest,
        )?;
        // Existing immutable intentions already satisfy insertion invariants.
        // Copy them exactly instead of rechecking every prior/prior pair. The
        // new request still receives the full ordinary insertion/alias checks.
        let mut manifest = t.manifest.clone();
        manifest.insert(requested).map_err(TableError::Manifest)?;
        intentions::<E, N>(&t.encoder, &manifest, t.root_count, P)?;
        let mut addresses = [None; P];
        let capacity = P.min(t.store.capacity());
        for id in 0..capacity {
            let pa = physical(&t.store, &t.encoder, TableId(id))?;
            addresses[id] = Some(pa);
        }
        let identities = IdentityIndex::new(&addresses, capacity)?;
        let mut overlay = ExtensionOverlay {
            store: &t.store,
            addresses: &addresses,
            old_count: t.allocated,
            invalid: t.encoder.invalid(),
            writes: [EMPTY_WRITE; W],
            count: 0,
            touched: [false; P],
        };
        let mut allocated = t.allocated;
        for page in 0..requested.virtual_range().page_count() {
            let loc = location(
                &t.encoder,
                requested
                    .virtual_range()
                    .page(page)
                    .ok_or(TableError::Geometry)?,
                t.root_count,
            )?;
            let mut table = t.roots[loc.root];
            let mut context = t.encoder.root_context(loc.root);
            for level in 0..LEVELS {
                let slot = loc.indices[level];
                let raw = overlay.read(table, slot)?;
                let decoded = t.encoder.decode(level, raw, context)?;
                if level == LEVELS - 1 {
                    if !matches!(decoded, Decoded::Invalid) {
                        return Err(TableError::Descriptor);
                    }
                    let pa = requested
                        .physical_range()
                        .page(page)
                        .ok_or(TableError::Geometry)?;
                    overlay.write(
                        table,
                        slot,
                        t.encoder
                            .encode_leaf(pa, requested.permissions(), requested.kind())?,
                    )?;
                } else {
                    let (child, next) = match decoded {
                        Decoded::Invalid => {
                            if allocated >= capacity {
                                return Err(TableError::Capacity);
                            }
                            let child = TableId(allocated);
                            allocated += 1;
                            let pa = addresses[child.0].ok_or(TableError::Allocation)?;
                            let value = t.encoder.encode_table(level, pa)?;
                            overlay.write(table, slot, value)?;
                            match t.encoder.decode(level, value, context)? {
                                Decoded::Table { address, context } if address == pa => {
                                    (child, context)
                                }
                                _ => return Err(TableError::Descriptor),
                            }
                        }
                        Decoded::Table { address, context } => {
                            (identities.resolve(&addresses, allocated, address)?, context)
                        }
                        _ => return Err(TableError::Descriptor),
                    };
                    table = child;
                    context = next;
                }
            }
        }
        let needed = allocated;
        inspect_retained::<_, E, P, N>(&overlay, &t.encoder, self.roots(), needed, &manifest)?;
        let count = overlay.count;
        let mut writes = overlay.writes;
        writes[..count].sort_unstable_by_key(|w| w.table.0 >= t.allocated);
        let publication_count = writes[..count]
            .iter()
            .filter(|w| w.table.0 < t.allocated)
            .count();
        Ok(ExtensionPlan {
            manifest,
            addresses,
            writes,
            count,
            publication_count,
            needed,
        })
    }
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize, const W: usize>
    PreparedExtension<S, E, P, N, W>
{
    /// Exact additional arena slots, a contiguous suffix of the owned allocation.
    pub fn new_pages(&self) -> impl Iterator<Item = (TableId, PhysAddr)> + '_ {
        (self.old.tables.allocated..self.needed)
            .map(|id| (TableId(id), self.addresses[id].expect("preflight identity")))
    }
    pub fn publication_writes(&self) -> &[ExtensionWrite] {
        &self.writes[..self.publication_count]
    }
    /// Writes applied to new, unreachable pages after their invalid initialization.
    pub fn initialization_writes(&self) -> &[ExtensionWrite] {
        &self.writes[self.publication_count..self.count]
    }
    /// Initialize unreachable pages, then let a caller publish only the listed
    /// entries (invalid for additive plans; exact leaves for change plans). The callback must perform the writes; there is no generic
    /// live-store mutation API. Commit intentions only after callback success AND
    /// independent whole-tree readback. A no-op callback cannot certify success.
    ///
    /// This is a SAFE NUMERIC protocol, NOT a hardware publication capability.
    /// A trusted architecture caller must establish stable/exclusive ownership of
    /// the entire arena (including unused slots), serialize all access, preserve
    /// all unaffected mappings and permanent RAM coverage, check destinations,
    /// and provide architecture-specific atomic writes, barriers, cache/TLB
    /// maintenance and hardware-updated-bit handling. New pages must remain
    /// unreachable until fully initialized and visible. The callback must finish
    /// publication before returning success. No trait here proves these facts.
    /// For RAM aliases the caller must consume/retain the relevant owned Pages
    /// and prevent existing slice access before lending access through a new
    /// alias. For MMIO it must reject overlaps with ALL RAM, including RAM not
    /// present in this manifest. Numeric alias checks confer neither authority.
    /// FrameOwner immutable coverage must remain unchanged. Native change callers
    /// must authenticate an exact dynamic owned view, never arbitrary mappings.
    ///
    /// Errors after staging/publication are NOT rollback: writes may remain and
    /// the wrapper is consumed. A live caller must retain permanent ownership and
    /// fail closed or recover under its own transition protocol, never free RAM.
    pub fn publish(
        mut self,
        publish: impl FnOnce(&[ExtensionWrite]) -> Result<(), TableError>,
    ) -> Result<VerifiedTables<S, E, P, N>, TableError> {
        let t = &mut self.old.tables;
        // Repeat semantic preflight before the first write, catching changed
        // backing/identities. Safe lying or racing implementations remain numeric.
        inspect_retained::<S, E, P, N>(
            &t.store,
            &t.encoder,
            &t.roots[..t.root_count],
            t.allocated,
            &t.manifest,
        )?;
        for id in 0..self.needed {
            if Some(physical(&t.store, &t.encoder, TableId(id))?) != self.addresses[id] {
                return Err(TableError::Allocation);
            }
        }
        for w in &self.writes[..self.publication_count] {
            if t.store.read(w.table, w.slot)? != w.expected {
                return Err(TableError::Mismatch);
            }
        }
        let mut touched = [false; P];
        for write in &self.writes[..self.count] {
            *touched
                .get_mut(write.table.0)
                .ok_or(TableError::Allocation)? = true;
        }
        // Publication order groups reachable and unreachable pages; the
        // prospective read index instead orders exact (table, slot) keys.
        let mut indexed_writes = self.writes;
        indexed_writes[..self.count].sort_unstable_by_key(|w| (w.table.0, w.slot));
        let overlay = ExtensionOverlay {
            store: &t.store,
            addresses: &self.addresses,
            old_count: t.allocated,
            invalid: t.encoder.invalid(),
            writes: indexed_writes,
            count: self.count,
            touched,
        };
        inspect_retained::<_, E, P, N>(
            &overlay,
            &t.encoder,
            &t.roots[..t.root_count],
            self.needed,
            &self.manifest,
        )?;
        for id in t.allocated..self.needed {
            for slot in 0..SLOTS {
                t.store.write(TableId(id), slot, t.encoder.invalid())?;
            }
        }
        for w in &self.writes[self.publication_count..self.count] {
            t.store.write(w.table, w.slot, w.value)?;
        }
        publish(&self.writes[..self.publication_count])?;
        let report = inspect_retained::<S, E, P, N>(
            &t.store,
            &t.encoder,
            &t.roots[..t.root_count],
            self.needed,
            &self.manifest,
        )?;
        t.manifest = self.manifest;
        t.allocated = self.needed;
        self.old.report = report;
        Ok(self.old)
    }
}
// Read-only prospective store. Its write method records a finite plan, never
// forwards writes to the actual store. New pages read as invalid plus the plan.
struct ExtensionOverlay<'a, S, const P: usize, const W: usize> {
    store: &'a S,
    addresses: &'a [Option<PhysAddr>; P],
    old_count: usize,
    invalid: u64,
    // Sorted by (table ID, slot), independent of eventual publication order.
    // This is a private transaction index, never cached hardware validity.
    writes: [ExtensionWrite; W],
    count: usize,
    // Exact table membership of this private write plan, not a validity cache.
    touched: [bool; P],
}
impl<S: TableStore, const P: usize, const W: usize> TableStore for ExtensionOverlay<'_, S, P, W> {
    fn capacity(&self) -> usize {
        self.store.capacity().min(P)
    }
    fn physical_address(&self, table: TableId) -> Result<PhysAddr, TableError> {
        self.addresses
            .get(table.0)
            .copied()
            .flatten()
            .ok_or(TableError::Allocation)
    }
    fn read(&self, table: TableId, slot: usize) -> Result<u64, TableError> {
        self.physical_address(table)?;
        if slot >= SLOTS {
            return Err(TableError::Storage);
        }
        if self.touched[table.0] {
            if let Ok(index) = self.writes[..self.count]
                .binary_search_by_key(&(table.0, slot), |w| (w.table.0, w.slot))
            {
                return Ok(self.writes[index].value);
            }
        }
        if table.0 < self.old_count {
            self.store.read(table, slot)
        } else {
            Ok(self.invalid)
        }
    }
    fn write(&mut self, table: TableId, slot: usize, value: u64) -> Result<(), TableError> {
        if self.count == W {
            return Err(TableError::Capacity);
        }
        let index = match self.writes[..self.count]
            .binary_search_by_key(&(table.0, slot), |w| (w.table.0, w.slot))
        {
            Ok(_) => return Err(TableError::Descriptor),
            Err(index) => index,
        };
        let expected = self.read(table, slot)?;
        let table_address = self.physical_address(table)?;
        // Sequential leaves append. Non-monotonic table IDs remain correct:
        // shift only the suffix, preserving the exact duplicate-write check.
        self.writes.copy_within(index..self.count, index + 1);
        self.writes[index] = ExtensionWrite {
            table,
            table_address,
            slot,
            expected,
            value,
        };
        self.touched[table.0] = true;
        self.count += 1;
        Ok(())
    }
}

impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> VerifiedTables<S, E, P, N> {
    /// Numeric vacancy evidence only; does not reserve virtual memory.
    pub fn vacant(&self, range: crate::VirtRange) -> Result<bool, TableError> {
        let t = &self.tables;
        inspect_retained::<S, E, P, N>(
            &t.store,
            &t.encoder,
            self.roots(),
            t.allocated,
            &t.manifest,
        )?;
        self.intentions_vacant(range)
    }
    /// Immutable intention query only, not evidence about current descriptors.
    /// Hardware callers must independently retain the exclusive validated tree.
    pub fn intentions_vacant(&self, range: crate::VirtRange) -> Result<bool, TableError> {
        let t = &self.tables;
        location(&t.encoder, range.start(), t.root_count)?;
        location(
            &t.encoder,
            range
                .page(range.page_count() - 1)
                .ok_or(TableError::Geometry)?,
            t.root_count,
        )?;
        Ok(!t.manifest.overlaps_virtual(range))
    }
    /// Exact whole-intention replacement/removal; never splits a mapping or
    /// changes its physical identity. `None` removes all leaves. NX permissions
    /// only. This remains a numeric plan, never native mutation authority.
    /// Empty ancestors stay reachable and permanently allocated for reuse.
    pub fn try_prepare_change<const W: usize>(
        self,
        original: crate::Mapping,
        permissions: Option<Permissions>,
    ) -> Result<PreparedExtension<S, E, P, N, W>, (TableError, Self)> {
        match self.plan_change::<W>(original, permissions) {
            Ok(plan) => Ok(PreparedExtension {
                old: self,
                manifest: plan.manifest,
                addresses: plan.addresses,
                writes: plan.writes,
                count: plan.count,
                publication_count: plan.publication_count,
                needed: plan.needed,
            }),
            Err(error) => Err((error, self)),
        }
    }
    fn plan_change<const W: usize>(
        &self,
        original: crate::Mapping,
        permissions: Option<Permissions>,
    ) -> Result<ExtensionPlan<P, N, W>, TableError> {
        let t = &self.tables;
        inspect_retained::<S, E, P, N>(
            &t.store,
            &t.encoder,
            self.roots(),
            t.allocated,
            &t.manifest,
        )?;
        if original.permissions().executable()
            || permissions.is_some_and(|p| p.executable())
            || original.kind() != MemoryKind::Normal
            || !t.manifest.iter().any(|m| *m == original)
        {
            return Err(TableError::Mismatch);
        }
        // Removing one exact intention cannot introduce an alias violation.
        // The original owner remains untouched if later validation fails.
        let mut manifest = t.manifest.clone();
        if !manifest.remove_exact(original) {
            return Err(TableError::Mismatch);
        }
        if let Some(p) = permissions {
            manifest
                .insert_owned_alias(
                    crate::Mapping::new(
                        original.virtual_range(),
                        original.physical_range(),
                        p,
                        original.kind(),
                    )
                    .map_err(TableError::Manifest)?,
                )
                .map_err(TableError::Manifest)?;
        }
        let mut addresses = [None; P];
        for id in 0..t.allocated {
            addresses[id] = Some(physical(&t.store, &t.encoder, TableId(id))?);
        }
        let identities = IdentityIndex::new(&addresses, t.allocated)?;
        let mut overlay = ExtensionOverlay {
            store: &t.store,
            addresses: &addresses,
            old_count: t.allocated,
            invalid: t.encoder.invalid(),
            writes: [EMPTY_WRITE; W],
            count: 0,
            touched: [false; P],
        };
        for page in 0..original.virtual_range().page_count() {
            let loc = location(
                &t.encoder,
                original
                    .virtual_range()
                    .page(page)
                    .ok_or(TableError::Geometry)?,
                t.root_count,
            )?;
            let mut table = t.roots[loc.root];
            let mut context = t.encoder.root_context(loc.root);
            for level in 0..LEVELS {
                let slot = loc.indices[level];
                let raw = overlay.read(table, slot)?;
                match t.encoder.decode(level, raw, context)? {
                    Decoded::Table {
                        address,
                        context: next,
                    } if level < 3 => {
                        table = identities.resolve(&addresses, t.allocated, address)?;
                        context = next;
                    }
                    Decoded::Leaf { .. } if level == 3 => {
                        let value = match permissions {
                            Some(p) => t.encoder.encode_leaf(
                                original
                                    .physical_range()
                                    .page(page)
                                    .ok_or(TableError::Geometry)?,
                                p,
                                original.kind(),
                            )?,
                            None => t.encoder.invalid(),
                        };
                        overlay.write(table, slot, value)?;
                    }
                    _ => return Err(TableError::Descriptor),
                }
            }
        }
        inspect_retained::<_, E, P, N>(&overlay, &t.encoder, self.roots(), t.allocated, &manifest)?;
        Ok(ExtensionPlan {
            manifest,
            addresses,
            writes: overlay.writes,
            count: overlay.count,
            publication_count: overlay.count,
            needed: t.allocated,
        })
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;
    use crate::{Mapping, PhysRange, VirtRange};
    #[test]
    fn sorted_borrowed_lookup_matches_linear_for_scrambled_ranges_and_boundaries() {
        let mapping = |va, pa, bytes| Mapping::new(
            VirtRange::new(VirtAddr::new(va), bytes).unwrap(),
            PhysRange::new(PhysAddr::new(pa), bytes).unwrap(),
            Permissions::ReadWrite, MemoryKind::Normal,
        ).unwrap();
        let mut manifest = Manifest::<64>::new();
        // Multiplication by 17 permutes all 64 indices; no insertion-order aid.
        for n in 0..64 {
            let index = (n * 17) % 64;
            let start = 0xffff_8000_0000_0000u64 + index * 0x3000;
            manifest.insert(mapping(start, 0x100000 + index * 0x3000, 0x2000)).unwrap();
        }
        let mut lookup = ManifestLookup::new(&manifest).unwrap();
        for n in (0..64).rev() {
            let start = 0xffff_8000_0000_0000u64 + n * 0x3000;
            for va in [start - 1, start, start + 1, start + 0x1fff, start + 0x2000, start + 0x2fff] {
                let address = VirtAddr::new(va);
                assert_eq!(lookup.get(address), manifest.iter().find(|mapping| mapping.virtual_range().contains(address)));
            }
        }
        assert_eq!(lookup.get(VirtAddr::new(0)), None);
        assert_eq!(lookup.get(VirtAddr::new(u64::MAX)), None);
        assert_eq!(manifest.iter().next().unwrap().virtual_range().start().get(), 0xffff_8000_0000_0000);
    }
    #[test]
    fn lookup_cache_preserves_holes_boundaries_and_unordered_ranges() {
        let mapping = |va, pa, bytes| {
            Mapping::new(
                VirtRange::new(VirtAddr::new(va), bytes).unwrap(),
                PhysRange::new(PhysAddr::new(pa), bytes).unwrap(),
                Permissions::ReadWrite,
                MemoryKind::Normal,
            )
            .unwrap()
        };
        let mut manifest = Manifest::<3>::new();
        manifest
            .insert(mapping(0x100000, 0x200000, 0x4000))
            .unwrap();
        manifest.insert(mapping(0x1000, 0x10000, 0x80000)).unwrap();
        manifest
            .insert(mapping(0x104000, 0x300000, 0x1000))
            .unwrap();
        let mut lookup = ManifestLookup::new(&manifest).unwrap();
        for va in (0x1000..0x81000).step_by(4096) {
            assert_eq!(
                lookup.get(VirtAddr::new(va)),
                manifest
                    .iter()
                    .find(|m| m.virtual_range().contains(VirtAddr::new(va)))
            );
        }
        assert_eq!(
            lookup.scans, 1,
            "one manifest scan for the complete contiguous range"
        );
        for va in [
            0x81000, 0xfffff, 0x100000, 0x103fff, 0x104000, 0x104fff, 0x105000, 0x1000,
        ] {
            assert_eq!(
                lookup.get(VirtAddr::new(va)),
                manifest
                    .iter()
                    .find(|m| m.virtual_range().contains(VirtAddr::new(va)))
            );
        }
        // A new inspection owns a new cache; no mapping survives mutation/commit.
        let empty = Manifest::<0>::new();
        assert_eq!(ManifestLookup::new(&empty).unwrap().get(VirtAddr::new(0x1000)), None);
    }
}

#[cfg(test)]
mod identity_index_tests {
    use super::*;
    #[test]
    fn sorted_index_preserves_ids_and_allocated_bound() {
        let addresses = [Some(PhysAddr::new(0x9000)), Some(PhysAddr::new(0x1000)), Some(PhysAddr::new(0x5000)), None];
        let index = IdentityIndex::new(&addresses, 3).unwrap();
        assert_eq!(index.resolve(&addresses, 3, PhysAddr::new(0x1000)), Ok(TableId(1)));
        assert_eq!(index.resolve(&addresses, 2, PhysAddr::new(0x5000)), Err(TableError::Allocation));
        assert_eq!(index.resolve(&addresses, 3, PhysAddr::new(0x3000)), Err(TableError::Allocation));
        assert_eq!(index.resolve(&addresses, 3, PhysAddr::new(0x9000)), Ok(TableId(0)));
    }
    #[test]
    fn rejects_missing_duplicate_and_out_of_bounds_identities() {
        let addresses = [Some(PhysAddr::new(0x9000)), Some(PhysAddr::new(0x1000)), Some(PhysAddr::new(0x9000)), None];
        assert!(matches!(IdentityIndex::new(&addresses, 3), Err(TableError::Allocation)));
        assert!(matches!(IdentityIndex::new(&addresses, 4), Err(TableError::Allocation)));
        assert!(matches!(IdentityIndex::new(&addresses, 5), Err(TableError::Allocation)));
        assert!(IdentityIndex::new(&addresses, 2).is_ok());
        assert!(IdentityIndex::new(&addresses, 0).is_ok());
    }
}

#[cfg(test)]
mod overlay_index_tests {
    use super::*;
    struct Store;
    impl TableStore for Store {
        fn capacity(&self) -> usize { 4 }
        fn physical_address(&self, id: TableId) -> Result<PhysAddr, TableError> {
            if id.0 < 4 { Ok(PhysAddr::new((id.0 as u64 + 1) * PAGE_SIZE)) }
            else { Err(TableError::Allocation) }
        }
        fn read(&self, id: TableId, slot: usize) -> Result<u64, TableError> {
            Ok((id.0 * SLOTS + slot) as u64 + 100)
        }
        fn write(&mut self, _: TableId, _: usize, _: u64) -> Result<(), TableError> {
            panic!("prospective writes must not reach backing")
        }
    }
    #[test]
    fn scrambled_overlay_matches_reference_and_preserves_backing_and_capacity() {
        let addresses = core::array::from_fn(|id| Some(PhysAddr::new((id as u64 + 1) * PAGE_SIZE)));
        let mut overlay = ExtensionOverlay::<_, 4, 1024> {
            store: &Store, addresses: &addresses, old_count: 2, invalid: 0,
            writes: [EMPTY_WRITE; 1024], count: 0, touched: [false; 4],
        };
        // Alternates old/new tables and inserts slots in a full permutation,
        // exercising shifts rather than only sequential append.
        for n in 0..1024 {
            let key = (n * 317) % 1024;
            let table = TableId(if key < 512 { 1 } else { 3 });
            let slot = key % 512;
            overlay.write(table, slot, key as u64 + 10000).unwrap();
            assert_eq!(overlay.read(table, slot), Ok(key as u64 + 10000));
            if n != 1023 {
                assert_eq!(overlay.write(table, slot, 9), Err(TableError::Descriptor));
            }
        }
        for slot in 0..512 {
            assert_eq!(overlay.read(TableId(0), slot), Store.read(TableId(0), slot));
            assert_eq!(overlay.read(TableId(1), slot), Ok(slot as u64 + 10000));
            assert_eq!(overlay.read(TableId(2), slot), Ok(0));
            assert_eq!(overlay.read(TableId(3), slot), Ok(slot as u64 + 10512));
        }
        assert_eq!(overlay.write(TableId(0), 0, 9), Err(TableError::Capacity));
        assert_eq!(overlay.read(TableId(4), 0), Err(TableError::Allocation));
        assert_eq!(overlay.read(TableId(0), 512), Err(TableError::Storage));
    }
}
