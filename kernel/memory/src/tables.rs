//! Bounded four-level, 512-slot, 4 KiB tables and verified plans. No activation API.
//!
//! These public safe traits describe numeric storage and semantics, not physical
//! ownership. Arbitrary implementations may lie, share interior mutable backing,
//! or change their answers. Even successful verification is NOT authority for
//! hardware activation. Architecture code must separately enforce trusted stable
//! physical identity, exclusive permanent ownership, control state and safe access
//! to hardware-updated entries. Neither wrapper lends its store or encoder out.
use crate::{Manifest, MemoryKind, PAGE_SIZE, Permissions, PhysAddr, VirtAddr};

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
/// root first. Only levels 0..=2 may contain tables; only level 3 may contain
/// leaves. Reject reserved bits, unsupported attributes and huge/block leaves.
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
        if actual.len() != self.tables.root_count {
            return Err(TableError::Geometry);
        }
        for (index, address) in actual.iter().enumerate() {
            if *address != self.root_physical_address(index)? {
                return Err(TableError::Mismatch);
            }
        }
        inspect_retained::<S, E, P, N>(
            &self.tables.store,
            &self.tables.encoder,
            self.roots(),
            self.tables.allocated,
            &self.tables.manifest,
        )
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
fn intentions<E: TableEncoder, const P: usize, const N: usize>(
    encoder: &E,
    manifest: &Manifest<N>,
    roots: usize,
) -> Result<u64, TableError> {
    // Refuse enormous ranges before any page-by-page work, even with a lying
    // backend. A tree with P pages cannot contain more than P*512 leaves.
    let limit = u64::try_from(P)
        .ok()
        .and_then(|n| n.checked_mul(SLOTS as u64))
        .ok_or(TableError::Capacity)?;
    let mut count = 0u64;
    for m in manifest.iter() {
        count = count
            .checked_add(m.virtual_range().page_count())
            .ok_or(TableError::Capacity)?;
    }
    if count > limit {
        return Err(TableError::Capacity);
    }
    for m in manifest.iter() {
        for page in 0..m.virtual_range().page_count() {
            location(
                encoder,
                m.virtual_range().page(page).ok_or(TableError::Geometry)?,
                roots,
            )?;
            encoder
                .validate_physical(m.physical_range().page(page).ok_or(TableError::Geometry)?)?;
        }
    }
    Ok(count)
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
    let mut add = |key| -> Result<(), TableError> {
        if keys[..count].contains(&Some(key)) {
            return Ok(());
        }
        if count >= P || count >= store.capacity() {
            return Err(TableError::Capacity);
        }
        keys[count] = Some(key);
        count += 1;
        Ok(())
    };
    for root in 0..roots {
        add((root, 0usize, 0usize))?;
    }
    for m in manifest.iter() {
        for page in 0..m.virtual_range().page_count() {
            let loc = location(
                encoder,
                m.virtual_range().page(page).ok_or(TableError::Geometry)?,
                roots,
            )?;
            let mut prefix = 0;
            for depth in 1..LEVELS {
                prefix = prefix * SLOTS + loc.indices[depth - 1];
                add((loc.root, depth, prefix))?;
            }
        }
    }
    let mut addresses = [None; P];
    for id in 0..count {
        let pa = physical(store, encoder, TableId(id))?;
        if addresses[..id].contains(&Some(pa)) {
            return Err(TableError::Allocation);
        }
        addresses[id] = Some(pa);
    }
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
fn resolve<const P: usize>(
    addresses: &[Option<PhysAddr>; P],
    allocated: usize,
    pa: PhysAddr,
) -> Result<TableId, TableError> {
    addresses[..allocated]
        .iter()
        .position(|a| *a == Some(pa))
        .map(TableId)
        .ok_or(TableError::Allocation)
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
    intentions::<E, P, N>(encoder, manifest, roots)?;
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
    intentions::<E, P, N>(&encoder, &manifest, root_count)?;
    let mut allocated = 0;
    let (addresses, needed) = preflight::<S, E, P, N>(&store, &encoder, &manifest, root_count)?;
    let mut roots = [TableId(0); 2];
    for root in &mut roots[..root_count] {
        *root = allocate(&mut store, &encoder, &mut allocated, &addresses)?;
    }
    for m in manifest.iter() {
        for page in 0..m.virtual_range().page_count() {
            let loc = location(
                &encoder,
                m.virtual_range().page(page).ok_or(TableError::Geometry)?,
                root_count,
            )?;
            let mut table = roots[loc.root];
            let mut context = encoder.root_context(loc.root);
            for level in 0..LEVELS {
                let slot = loc.indices[level];
                let decoded = encoder.decode(level, store.read(table, slot)?, context)?;
                if level == LEVELS - 1 {
                    if !matches!(decoded, Decoded::Invalid) {
                        return Err(TableError::Descriptor);
                    }
                    let pa = m.physical_range().page(page).ok_or(TableError::Geometry)?;
                    store.write(
                        table,
                        slot,
                        encoder.encode_leaf(pa, m.permissions(), m.kind())?,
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
                            (resolve(&addresses, allocated, address)?, context)
                        }
                        _ => return Err(TableError::Descriptor),
                    };
                    table = child;
                    context = next;
                }
            }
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
    if allocated > P || allocated > store.capacity() || allocated < roots.len() {
        return Err(TableError::Allocation);
    }
    let expected = intentions::<E, P, N>(encoder, manifest, root_count)?;
    let mut addresses = [None; P];
    for id in 0..allocated {
        let pa = physical(store, encoder, TableId(id))?;
        if addresses[..id].contains(&Some(pa)) {
            return Err(TableError::Allocation);
        }
        addresses[id] = Some(pa);
    }
    let mut walker = Walker {
        store,
        encoder,
        lookup: ManifestLookup::new(manifest),
        addresses,
        allocated,
        seen: [false; P],
        retain_empty,
        report: InspectionReport {
            table_pages: 0,
            leaf_pages: 0,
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
// This avoids rescanning the manifest for every page in a large RAM interval;
// every leaf still receives all descriptor, address and permission checks.
struct ManifestLookup<'a, const N: usize> {
    manifest: &'a Manifest<N>,
    previous: Option<&'a crate::Mapping>,
    #[cfg(test)]
    scans: usize,
}
impl<'a, const N: usize> ManifestLookup<'a, N> {
    fn new(manifest: &'a Manifest<N>) -> Self {
        Self { manifest, previous: None, #[cfg(test)] scans: 0 }
    }
    fn get(&mut self, address: VirtAddr) -> Option<&'a crate::Mapping> {
        if let Some(mapping) = self.previous {
            if mapping.virtual_range().contains(address) { return Some(mapping); }
        }
        #[cfg(test)] { self.scans += 1; }
        self.previous = self.manifest.iter().find(|m| m.virtual_range().contains(address));
        self.previous
    }
}
struct Walker<'a, S, E: TableEncoder, const P: usize, const N: usize> {
    store: &'a S,
    encoder: &'a E,
    lookup: ManifestLookup<'a, N>,
    addresses: [Option<PhysAddr>; P],
    allocated: usize,
    seen: [bool; P],
    retain_empty: bool,
    report: InspectionReport,
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> Walker<'_, S, E, P, N> {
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
        for slot in 0..SLOTS {
            let offset = prefix | ((slot as u64) << (12 + 9 * (3 - level)));
            match self
                .encoder
                .decode(level, self.store.read(id, slot)?, context)?
            {
                Decoded::Invalid => (),
                Decoded::Table { address, context } => {
                    if level == 3 {
                        return Err(TableError::Descriptor);
                    }
                    let child = resolve(&self.addresses, self.allocated, address)?;
                    self.walk(child, level + 1, root, offset, context)?;
                }
                Decoded::Leaf {
                    address,
                    access,
                    kind,
                } => {
                    if level != 3 {
                        return Err(TableError::Descriptor);
                    }
                    self.encoder.validate_physical(address)?;
                    if address.get() % PAGE_SIZE != 0 {
                        return Err(TableError::Descriptor);
                    }
                    let va = self.encoder.virtual_address(root, offset)?;
                    let loc = location(self.encoder, va, self.report.root_pages)?;
                    let actual_offset =
                        loc.indices.iter().fold(0u64, |v, i| (v << 9) | *i as u64) << 12;
                    if loc.root != root || actual_offset != offset {
                        return Err(TableError::Geometry);
                    }
                    let m = self.lookup.get(va).ok_or(TableError::Mismatch)?;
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
                    self.report.leaf_pages += 1;
                }
            }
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
        let mut manifest = Manifest::new();
        for m in t.manifest.iter() {
            copy_intention(&mut manifest, *m)?;
        }
        manifest.insert(requested).map_err(TableError::Manifest)?;
        intentions::<E, P, N>(&t.encoder, &manifest, t.root_count)?;
        let mut addresses = [None; P];
        let capacity = P.min(t.store.capacity());
        for id in 0..capacity {
            let pa = physical(&t.store, &t.encoder, TableId(id))?;
            if addresses[..id].contains(&Some(pa)) {
                return Err(TableError::Allocation);
            }
            addresses[id] = Some(pa);
        }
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
                            (resolve(&addresses, allocated, address)?, context)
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
            *touched.get_mut(write.table.0).ok_or(TableError::Allocation)? = true;
        }
        let overlay = ExtensionOverlay {
            store: &t.store,
            addresses: &self.addresses,
            old_count: t.allocated,
            invalid: t.encoder.invalid(),
            writes: self.writes,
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
            if let Some(w) = self.writes[..self.count]
                .iter()
                .find(|w| w.table == table && w.slot == slot)
            {
                return Ok(w.value);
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
        if self.writes[..self.count]
            .iter()
            .any(|w| w.table == table && w.slot == slot)
        {
            return Err(TableError::Descriptor);
        }
        let expected = self.read(table, slot)?;
        self.writes[self.count] = ExtensionWrite {
            table,
            table_address: self.physical_address(table)?,
            slot,
            expected,
            value,
        };
        self.touched[table.0] = true;
        self.count += 1;
        Ok(())
    }
}

// Preserve the alias policy of already verified intentions when rebuilding the
// bounded list. Executable intentions still use the strict insertion path.
fn copy_intention<const N: usize>(
    manifest: &mut Manifest<N>,
    m: crate::Mapping,
) -> Result<(), TableError> {
    if m.permissions().executable() {
        manifest.insert(m)
    } else {
        manifest.insert_owned_alias(m)
    }
    .map_err(TableError::Manifest)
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
        location(&t.encoder, range.start(), t.root_count)?;
        location(
            &t.encoder,
            range
                .page(range.page_count() - 1)
                .ok_or(TableError::Geometry)?,
            t.root_count,
        )?;
        Ok(!t.manifest.iter().any(|m| m.virtual_range().overlaps(range)))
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
        let mut manifest = Manifest::new();
        for m in t.manifest.iter().filter(|m| **m != original) {
            copy_intention(&mut manifest, *m)?;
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
                        table = resolve(&addresses, t.allocated, address)?;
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
    fn lookup_cache_preserves_holes_boundaries_and_unordered_ranges() {
        let mapping = |va, pa, bytes| Mapping::new(
            VirtRange::new(VirtAddr::new(va), bytes).unwrap(),
            PhysRange::new(PhysAddr::new(pa), bytes).unwrap(),
            Permissions::ReadWrite, MemoryKind::Normal).unwrap();
        let mut manifest = Manifest::<3>::new();
        manifest.insert(mapping(0x100000, 0x200000, 0x4000)).unwrap();
        manifest.insert(mapping(0x1000, 0x10000, 0x80000)).unwrap();
        manifest.insert(mapping(0x104000, 0x300000, 0x1000)).unwrap();
        let mut lookup = ManifestLookup::new(&manifest);
        for va in (0x1000..0x81000).step_by(4096) {
            assert_eq!(lookup.get(VirtAddr::new(va)), manifest.iter().find(|m|m.virtual_range().contains(VirtAddr::new(va))));
        }
        assert_eq!(lookup.scans, 1, "one manifest scan for the complete contiguous range");
        for va in [0x81000,0xfffff,0x100000,0x103fff,0x104000,0x104fff,0x105000,0x1000] {
            assert_eq!(lookup.get(VirtAddr::new(va)), manifest.iter().find(|m|m.virtual_range().contains(VirtAddr::new(va))));
        }
        // A new inspection owns a new cache; no mapping survives mutation/commit.
        let empty = Manifest::<0>::new();
        assert_eq!(ManifestLookup::new(&empty).get(VirtAddr::new(0x1000)), None);
    }
}
