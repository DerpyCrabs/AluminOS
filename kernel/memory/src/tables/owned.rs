//! Incremental runtime for an explicitly trusted, exclusively retained arena.
use super::*;
use crate::Mapping;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableExtent {
    id_start: usize,
    pages: usize,
    phys_start: u64,
}
impl TableExtent {
    fn phys_end(self) -> u64 {
        self.phys_start + (self.pages as u64) * PAGE_SIZE
    }
}

pub struct OwnedTables<S, E, const P: usize, const N: usize> {
    verified: VerifiedTables<S, E, P, N>,
    bootstrap: TableExtent,
    extents: alloc::vec::Vec<TableExtent>,
    by_phys: alloc::vec::Vec<TableExtent>,
    capacity: usize,
    healthy: bool,
}
pub struct OwnedPlan<'a, S, E, const P: usize, const N: usize, const W: usize> {
    owner: &'a mut OwnedTables<S, E, P, N>,
    writes: [ExtensionWrite; W],
    count: usize,
    needed: usize,
    // Actual leaf spans survive removal, when invalid descriptors lose geometry.
    spans: [u16; W],
    span_count: usize,
    old_blocks: [u64; 3],
    new_blocks: [u64; 3],
    original: Option<Mapping>,
    replacement: Option<Mapping>,
}
impl<S: TableStore, E: TableEncoder, const P: usize, const N: usize> OwnedTables<S,E,P,N> {
    /// Establish the invariant once, including identities of unused arena pages.
    /// This specialization rejects arenas whose by-ID pages are not contiguous.
    ///
    /// # Safety
    /// Store and encoder must be genuine, faithful and fixed for this owner's
    /// entire lifetime. The complete arena must be exclusive, permanently
    /// retained, and inaccessible through any other software reference. Hardware
    /// descriptor mutation (including AF/dirty updates) must be disabled. Only
    /// this API's exact publication callback may mutate reachable descriptors.
    /// Dropping this owner must never free hardware-reachable backing. No store
    /// or encoder references may escape. Safe generic verification alone does
    /// not establish any of these obligations.
    #[allow(unsafe_code)]
    pub unsafe fn admit(mut verified: VerifiedTables<S,E,P,N>) -> Result<Self,TableError> {
        let t = &verified.tables;
        let report = inspect_retained::<S,E,P,N>(&t.store,&t.encoder,&t.roots[..t.root_count],t.allocated,&t.manifest)?;
        let capacity = P.min(t.store.capacity());
        if capacity == 0 { return Err(TableError::Capacity); }
        let base=physical(&t.store,&t.encoder,TableId(0))?;
        let total_bytes=(capacity as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?;
        base.get().checked_add(total_bytes).ok_or(TableError::Allocation)?;
        for id in 0..capacity {
            let expected=base.get().checked_add((id as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?).ok_or(TableError::Allocation)?;
            if physical(&t.store,&t.encoder,TableId(id))?.get()!=expected { return Err(TableError::Allocation); }
        }
        verified.report = report;
        let bootstrap = TableExtent { id_start: 0, pages: capacity, phys_start: base.get() };
        Ok(Self {
            verified,
            bootstrap,
            extents: alloc::vec::Vec::new(),
            by_phys: alloc::vec::Vec::new(),
            capacity,
            healthy: true,
        })
    }
    /// Promote only numeric intentions after the caller initializes its heap.
    /// Store, roots, descriptor identities and journals are unchanged.
    pub fn enable_memory_backed_metadata(&mut self)->Result<(),TableError> {
        self.ready()?;
        self.verified.tables.manifest.enable_memory_backed().map_err(TableError::Manifest)
    }
    pub fn reserve_intentions(&mut self, additional: usize) -> Result<(), TableError> {
        self.ready()?;
        self.verified.tables.manifest.reserve_intentions(additional).map_err(TableError::Manifest)
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub fn extent_count(&self) -> usize {
        self.extents.len()
    }
    pub fn extent_capacity(&self) -> usize {
        self.extents.capacity().min(self.by_phys.capacity())
    }
    /// Replace internal dynamic-extent metadata buffers without allocating.
    /// Returns the old buffers so callers can drop them outside mapping locks.
    pub fn swap_extent_buffers(
        &mut self,
        mut extents: alloc::vec::Vec<TableExtent>,
        mut by_phys: alloc::vec::Vec<TableExtent>,
    ) -> (alloc::vec::Vec<TableExtent>, alloc::vec::Vec<TableExtent>) {
        if extents.capacity() < self.extents.len() || by_phys.capacity() < self.by_phys.len() {
            return (extents, by_phys);
        }
        extents.clear();
        by_phys.clear();
        extents.extend_from_slice(&self.extents);
        by_phys.extend_from_slice(&self.by_phys);
        let old_extents = core::mem::replace(&mut self.extents, extents);
        let old_by_phys = core::mem::replace(&mut self.by_phys, by_phys);
        (old_extents, old_by_phys)
    }
    fn address(&self,id:TableId) -> Result<PhysAddr,TableError> {
        if id.0 < self.bootstrap.pages {
            return self.bootstrap.phys_start
                .checked_add((id.0 as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?)
                .map(PhysAddr::new)
                .ok_or(TableError::Allocation);
        }
        if id.0>=self.capacity { return Err(TableError::Allocation); }
        let pos = self.extents.partition_point(|e| e.id_start <= id.0);
        let extent = pos.checked_sub(1).and_then(|i| self.extents.get(i)).ok_or(TableError::Allocation)?;
        let local = id.0.checked_sub(extent.id_start).ok_or(TableError::Allocation)?;
        if local >= extent.pages { return Err(TableError::Allocation); }
        extent.phys_start
            .checked_add((local as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?)
            .map(PhysAddr::new)
            .ok_or(TableError::Allocation)
    }
    fn resolve(&self,pa:PhysAddr,allocated:usize) -> Result<TableId,TableError> {
        let addr = pa.get();
        if addr % PAGE_SIZE != 0 { return Err(TableError::Allocation); }
        if addr >= self.bootstrap.phys_start && addr < self.bootstrap.phys_end() {
            let id = usize::try_from((addr - self.bootstrap.phys_start) / PAGE_SIZE).map_err(|_| TableError::Allocation)?;
            if id >= allocated || id >= self.capacity { return Err(TableError::Allocation); }
            return Ok(TableId(id));
        }
        let pos = self.by_phys.partition_point(|e| e.phys_start <= addr);
        let extent = pos.checked_sub(1).and_then(|i| self.by_phys.get(i)).ok_or(TableError::Allocation)?;
        if addr >= extent.phys_end() { return Err(TableError::Allocation); }
        let local = usize::try_from((addr - extent.phys_start) / PAGE_SIZE).map_err(|_| TableError::Allocation)?;
        let id = extent.id_start.checked_add(local).ok_or(TableError::Allocation)?;
        if id >= allocated || id >= self.capacity { return Err(TableError::Allocation); }
        Ok(TableId(id))
    }
    fn ready(&self) -> Result<(),TableError> { if self.healthy { Ok(()) } else { Err(TableError::Mismatch) } }
    pub fn is_healthy(&self) -> bool { self.healthy }
    /// Canonical run count is the statistic from the last full audit. Other
    /// counters are maintained exactly by successful incremental publications.
    pub fn report(&self) -> InspectionReport { self.verified.report }
    pub fn roots(&self) -> &[TableId] { self.verified.roots() }
    pub fn root_physical_address(&self, root:usize) -> Result<PhysAddr,TableError> {
        self.ready()?;
        let id = self.roots().get(root).ok_or(TableError::Geometry)?;
        self.address(*id)
    }
    pub fn check_root_addresses(&self, actual:&[PhysAddr]) -> Result<(),TableError> {
        self.ready()?;
        if actual.len()!=self.roots().len() { return Err(TableError::Geometry); }
        for (root, pa) in actual.iter().enumerate() { if self.root_physical_address(root)? != *pa { return Err(TableError::Mismatch); } }
        Ok(())
    }
    /// Explicit defensive diagnostic, including fresh actual descriptor reads.
    pub fn inspect_roots(&self, actual:&[PhysAddr]) -> Result<InspectionReport,TableError> {
        self.ready()?;
        self.verified.inspect_roots(actual)
    }
    pub fn normal_physical_extent(&self,address:VirtAddr,bytes:u64)->Option<PhysAddr> {
        if !self.healthy {return None;}
        self.verified.normal_physical_extent(address,bytes)
    }
    pub fn normal_physical(&self, address: VirtAddr) -> Option<PhysAddr> {
        if !self.healthy { return None; }
        self.verified.normal_physical(address)
    }
    pub fn covers(&self, mapping:Mapping) -> bool { self.healthy && self.verified.covers(mapping) }
    pub fn intentions_vacant(&self, range:VirtRange) -> Result<bool,TableError> { self.ready()?; self.verified.intentions_vacant(range) }
    /// Diagnostic full inspection; never used by incremental preparation/publication.
    pub fn audit(&mut self) -> Result<InspectionReport,TableError> {
        self.ready()?;
        let t=&self.verified.tables;
        match inspect_retained::<S,E,P,N>(&t.store,&t.encoder,&t.roots[..t.root_count],t.allocated,&t.manifest) {
            Ok(report)=> { self.verified.report=report; Ok(report) },
            Err(error)=> { self.healthy=false; Err(error) }
        }
    }
    pub fn prepare_extension<const W:usize>(&mut self, requested:Mapping) -> Result<OwnedPlan<'_,S,E,P,N,W>,TableError> {
        self.prepare::<W>(None,Some(requested),requested,false,None)
    }
    /// Metadata-only subdivision; the retained hardware mapping is unchanged.
    /// Coverage must match physical identity and attributes exactly. A later
    /// change still validates the leaf journal and may reject a huge-page cut.
    pub fn isolate_owned_intention(&mut self, mapping: Mapping) -> Result<(), TableError> {
        self.ready()?;
        self.verified.tables.manifest.isolate_owned(mapping).map_err(TableError::Manifest)
    }
    pub fn prepare_change<const W:usize>(&mut self, original:Mapping, permissions:Option<Permissions>) -> Result<OwnedPlan<'_,S,E,P,N,W>,TableError> {
        if original.permissions().executable() || permissions.is_some_and(|p|p.executable()) || original.kind()!=MemoryKind::Normal || !self.verified.tables.manifest.contains_exact(original) { return Err(TableError::Mismatch); }
        let replacement=permissions.map(|p|Mapping::new(original.virtual_range(),original.physical_range(),p,original.kind())).transpose().map_err(TableError::Manifest)?;
        self.prepare::<W>(Some(original),replacement,original,false,None)
    }
    /// Change an exact normal mapping, including executable views. Executable
    /// replacements use the ordinary manifest policy to check physical aliases.
    pub fn prepare_executable_change<const W: usize>(&mut self, original: Mapping, permissions: Option<Permissions>)
        -> Result<OwnedPlan<'_, S, E, P, N, W>, TableError> {
        self.prepare_owned_change(original, permissions, None)
    }
    pub fn prepare_owned_change<const W: usize>(&mut self, original: Mapping, permissions: Option<Permissions>, hhdm: Option<u64>)
        -> Result<OwnedPlan<'_, S, E, P, N, W>, TableError> {
        if original.kind() != MemoryKind::Normal || !self.verified.tables.manifest.contains_exact(original) {
            return Err(TableError::Mismatch);
        }
        let replacement = permissions.map(|p| Mapping::new(original.virtual_range(), original.physical_range(), p, original.kind()))
            .transpose().map_err(TableError::Manifest)?;
        self.prepare::<W>(Some(original), replacement, original, true, hhdm)
    }
    pub fn prepare_owned_remap<const W: usize>(&mut self, mapping: Mapping, hhdm: u64) -> Result<OwnedPlan<'_, S, E, P, N, W>, TableError> {
        if mapping.kind() != MemoryKind::Normal { return Err(TableError::Mismatch); }
        self.prepare(None, Some(mapping), mapping, true, Some(hhdm))
    }
    /// Return whether `va` is currently mapped by a level-2 (2 MiB) block leaf.
    /// A 2 MiB reservation committed over a previously used 4 KiB page-table
    /// slot lawfully falls back to 512 x 4 KiB leaves (`Decoded::Table`); callers
    /// must check this before invoking `prepare_owned_demote_block`.
    pub fn is_block_leaf(&self, va: VirtAddr) -> Result<bool, TableError> {
        self.ready()?;
        let t = &self.verified.tables;
        let loc = location(&t.encoder, va, t.root_count)?;
        let mut table = t.roots[loc.root];
        let mut context = t.encoder.root_context(loc.root);
        for level in 0..2 {
            let raw = t.store.read(table, loc.indices[level])?;
            match t.encoder.decode(level, raw, context)? {
                Decoded::Table { address, context: next } => {
                    table = self.resolve(address, t.allocated)?;
                    context = next;
                }
                _ => return Ok(false),
            }
        }
        let pd_raw = t.store.read(table, loc.indices[2])?;
        Ok(matches!(t.encoder.decode(2, pd_raw, context)?, Decoded::Leaf { .. }))
    }

    /// Return whether the level-2 (2 MiB) PD slot for `va` is currently vacant
    /// (either an ancestor PML4/PDPT slot is invalid or the PD slot itself is invalid),
    /// meaning a 2 MiB block commit is guaranteed to require at most 4 table writes.
    pub fn pd_slot_invalid(&self, va: VirtAddr) -> Result<bool, TableError> {
        self.ready()?;
        let t = &self.verified.tables;
        let loc = location(&t.encoder, va, t.root_count)?;
        let mut table = t.roots[loc.root];
        let mut context = t.encoder.root_context(loc.root);
        for level in 0..2 {
            let raw = t.store.read(table, loc.indices[level])?;
            match t.encoder.decode(level, raw, context)? {
                Decoded::Table { address, context: next } => {
                    table = self.resolve(address, t.allocated)?;
                    context = next;
                }
                Decoded::Invalid => return Ok(true),
                Decoded::Leaf { .. } => return Ok(false),
            }
        }
        let pd_raw = t.store.read(table, loc.indices[2])?;
        Ok(matches!(t.encoder.decode(2, pd_raw, context)?, Decoded::Invalid))
    }

    /// Atomically demote an exact 2 MiB (512-page) normal block leaf into a new
    /// level-3 page table containing 512 identical 4 KiB leaves. Preserves VA->PA
    /// translations and permissions across every page so concurrent readers never
    /// observe a non-present window.
    pub fn prepare_owned_demote_block<const W: usize>(
        &mut self,
        mapping: Mapping,
    ) -> Result<OwnedPlan<'_, S, E, P, N, W>, TableError> {
        self.ready()?;
        if W < 513 {
            return Err(TableError::Capacity);
        }
        if mapping.kind() != MemoryKind::Normal
            || mapping.virtual_range().page_count() != 512
            || mapping.virtual_range().start().get() % (512 * PAGE_SIZE) != 0
            || mapping.physical_range().start().get() % (512 * PAGE_SIZE) != 0
            || !self.verified.tables.manifest.contains_exact(mapping)
        {
            return Err(TableError::Mismatch);
        }
        self.verified
            .tables
            .manifest
            .reserve_update(Some(mapping), Some(mapping))
            .map_err(TableError::Manifest)?;
        let t = &self.verified.tables;
        if t.encoder.leaf_pages(2) != Some(512) {
            return Err(TableError::Descriptor);
        }
        t.encoder
            .validate_span(mapping.virtual_range(), mapping.physical_range())?;
        let va0 = mapping.virtual_range().start();
        let pa0 = mapping.physical_range().start();
        let loc = location(&t.encoder, va0, t.root_count)?;
        if loc.indices[3] != 0 {
            return Err(TableError::Geometry);
        }
        let end_loc = location(
            &t.encoder,
            mapping.virtual_range().page(511).ok_or(TableError::Geometry)?,
            t.root_count,
        )?;
        if end_loc.root != loc.root || end_loc.indices[..3] != loc.indices[..3] {
            return Err(TableError::Geometry);
        }
        let mut table = t.roots[loc.root];
        let mut context = t.encoder.root_context(loc.root);
        for level in 0..2 {
            let raw = t.store.read(table, loc.indices[level])?;
            match t.encoder.decode(level, raw, context)? {
                Decoded::Table { address, context: next } => {
                    table = self.resolve(address, t.allocated)?;
                    context = next;
                }
                _ => return Err(TableError::Descriptor),
            }
        }
        let pd_table = table;
        let pd_slot = loc.indices[2];
        let pd_raw = t.store.read(pd_table, pd_slot)?;
        let pd_decoded = t.encoder.decode(2, pd_raw, context)?;
        OwnedPlan::<S, E, P, N, W>::check_leaf(pd_decoded, pa0, mapping)?;
        if t.allocated >= self.capacity {
            return Err(TableError::Capacity);
        }
        let child = TableId(t.allocated);
        let child_pa = self.address(child)?;
        let pd_value = t.encoder.encode_table(2, child_pa)?;
        let child_context = match t.encoder.decode(2, pd_value, context)? {
            Decoded::Table { address, context } if address == child_pa => context,
            _ => return Err(TableError::Descriptor),
        };
        let needed = t.allocated + 1;
        let mut old_blocks = [0u64; 3];
        old_blocks[OwnedPlan::<S, E, P, N, W>::block_class(mapping)] = 1;
        let mut plan = OwnedPlan {
            owner: self,
            writes: [EMPTY_WRITE; W],
            count: 0,
            needed,
            spans: [0; W],
            span_count: 0,
            old_blocks,
            new_blocks: [0; 3],
            original: Some(mapping),
            replacement: Some(mapping),
        };
        plan.write(pd_table, pd_slot, pd_value)?;
        for page in 0..512u64 {
            let pa = mapping.physical_range().page(page).ok_or(TableError::Geometry)?;
            let value = plan
                .owner
                .verified
                .tables
                .encoder
                .encode_leaf(pa, mapping.permissions(), mapping.kind())?;
            let next = plan
                .owner
                .verified
                .tables
                .encoder
                .decode(3, value, child_context)?;
            OwnedPlan::<S, E, P, N, W>::check_leaf(next, pa, mapping)?;
            plan.write(child, page as usize, value)?;
        }
        plan.spans[0] = 512;
        plan.span_count = 1;
        Ok(plan)
    }
    fn prepare<const W:usize>(&mut self, original:Option<Mapping>, replacement:Option<Mapping>, request:Mapping, executable_owner:bool, hhdm:Option<u64>) -> Result<OwnedPlan<'_,S,E,P,N,W>,TableError> {
        self.ready()?;
        self.verified.tables.manifest.reserve_update(original,replacement).map_err(TableError::Manifest)?;
        let t=&self.verified.tables;
        if executable_owner {
            t.manifest.validate_owned_executable_update(original, replacement, hhdm)
        } else {
            t.manifest.validate_update(original, replacement, original.is_some())
        }.map_err(TableError::Manifest)?;
        let pages=request.virtual_range().page_count();
        // Count represented pages independently of the bounded descriptor journal.
        let _resulting=self.report().leaf_pages.checked_sub(original.map_or(0,|m|m.virtual_range().page_count())).and_then(|n|n.checked_add(replacement.map_or(0,|m|m.virtual_range().page_count()))).ok_or(TableError::Capacity)?;
        t.encoder.validate_span(request.virtual_range(),request.physical_range())?;
        let needed=t.allocated;
        let mut plan=OwnedPlan { owner:self,writes:[EMPTY_WRITE;W],count:0,needed,spans:[0;W],span_count:0,old_blocks:[0;3],new_blocks:[0;3],original,replacement };
        let mut page=0;
        while page<pages {
            let (span, is_block)=plan.path(request,page,true,0,false)?;
            if plan.span_count==W { return Err(TableError::Capacity); }
            plan.spans[plan.span_count]=(span as u16) | if is_block { SPAN_BLOCK_BIT } else { 0 };
            plan.span_count+=1;
            page=page.checked_add(span).ok_or(TableError::Geometry)?;
        }
        Ok(plan)
    }
}
impl<S: GrowableTableStore, E: TableEncoder, const P: usize, const N: usize> OwnedTables<S, E, P, N> {
    pub fn store_extent_capacity(&self) -> usize {
        self.verified.tables.store.extent_capacity()
    }
    /// Replace the inner store's extent buffer without exposing `&mut S`.
    pub fn swap_store_extent_buffer(&mut self, buffer: S::Buffer) -> Result<S::Buffer, TableError> {
        self.ready()?;
        Ok(self.verified.tables.store.swap_extent_buffer(buffer))
    }
    /// Permanently attach a contiguous physical extent to the backing store
    /// without performing any heap allocation. Callers must pre-reserve extent
    /// buffers via `swap_extent_buffers` and `swap_store_extent_buffer`.
    pub fn attach_extent(&mut self, extent: S::Extent) -> Result<usize, TableError> {
        self.ready()?;
        if !self.verified.tables.manifest.is_memory_backed() {
            return Err(TableError::Capacity);
        }
        if self.extents.len() >= self.extents.capacity()
            || self.by_phys.len() >= self.by_phys.capacity()
        {
            return Err(TableError::Capacity);
        }
        let old_cap = self.capacity;
        let t = &mut self.verified.tables;
        if t.store.capacity() != old_cap {
            return Err(TableError::Allocation);
        }
        let (phys_start, pages) = match t.store.attach_extent(extent) {
            Ok(result) => result,
            Err(error) => {
                if t.store.capacity() != old_cap {
                    self.healthy = false;
                }
                return Err(error);
            }
        };
        let validate = (|| -> Result<TableExtent, TableError> {
            if pages == 0 {
                return Err(TableError::Allocation);
            }
            let new_cap = old_cap.checked_add(pages).ok_or(TableError::Allocation)?;
            if t.store.capacity() != new_cap {
                return Err(TableError::Allocation);
            }
            let bytes = (pages as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?;
            let phys_end = phys_start.get().checked_add(bytes).ok_or(TableError::Allocation)?;
            if phys_start.get() % PAGE_SIZE != 0 {
                return Err(TableError::Allocation);
            }
            for local in 0..pages {
                let expected = phys_start.get() + (local as u64) * PAGE_SIZE;
                let pa = physical(&t.store, &t.encoder, TableId(old_cap + local))?;
                if pa.get() != expected {
                    return Err(TableError::Allocation);
                }
            }
            let overlaps = |a_start: u64, a_end: u64, b_start: u64, b_end: u64| {
                a_start < b_end && b_start < a_end
            };
            if overlaps(
                phys_start.get(),
                phys_end,
                self.bootstrap.phys_start,
                self.bootstrap.phys_end(),
            ) {
                return Err(TableError::Allocation);
            }
            let insert_pos = self.by_phys.partition_point(|e| e.phys_start < phys_start.get());
            if insert_pos > 0 {
                let prev = self.by_phys[insert_pos - 1];
                if overlaps(phys_start.get(), phys_end, prev.phys_start, prev.phys_end()) {
                    return Err(TableError::Allocation);
                }
            }
            if let Some(&next) = self.by_phys.get(insert_pos) {
                if overlaps(phys_start.get(), phys_end, next.phys_start, next.phys_end()) {
                    return Err(TableError::Allocation);
                }
            }
            Ok(TableExtent {
                id_start: old_cap,
                pages,
                phys_start: phys_start.get(),
            })
        })();
        let record = match validate {
            Ok(record) => record,
            Err(error) => {
                self.healthy = false;
                return Err(error);
            }
        };
        let insert_pos = self.by_phys.partition_point(|e| e.phys_start < record.phys_start);
        self.extents.push(record);
        self.by_phys.insert(insert_pos, record);
        self.capacity = old_cap + record.pages;
        Ok(self.capacity)
    }
}
const SPAN_BLOCK_BIT: u16 = 0x8000;

impl<S:TableStore,E:TableEncoder,const P:usize,const N:usize,const W:usize> OwnedPlan<'_,S,E,P,N,W> {
    fn read(&self, table:TableId,slot:usize) -> Result<u64,TableError> {
        if let Ok(index)=self.writes[..self.count].binary_search_by_key(&(table.0,slot),|w|(w.table.0,w.slot)) { return Ok(self.writes[index].value); }
        if table.0>=self.owner.verified.tables.allocated { Ok(self.owner.verified.tables.encoder.invalid()) } else { self.owner.verified.tables.store.read(table,slot) }
    }
    fn write_with_expected(&mut self, table:TableId, table_address:PhysAddr, slot:usize, expected:u64, value:u64) -> Result<(),TableError> {
        if self.count==W { return Err(TableError::Capacity); }
        let key = (table.0, slot);
        let index = if self.count == 0
            || key > (self.writes[self.count - 1].table.0, self.writes[self.count - 1].slot)
        {
            self.count
        } else {
            match self.writes[..self.count].binary_search_by_key(&key, |w| (w.table.0, w.slot)) {
                Ok(_) => return Err(TableError::Descriptor),
                Err(index) => index,
            }
        };
        if index < self.count {
            self.writes.copy_within(index..self.count,index+1);
        }
        self.writes[index]=ExtensionWrite { table,table_address,slot,expected,value };
        self.count+=1; Ok(())
    }
    fn write(&mut self,table:TableId,slot:usize,value:u64) -> Result<(),TableError> {
        let expected = self.read(table,slot)?;
        let table_address = self.owner.address(table)?;
        self.write_with_expected(table, table_address, slot, expected, value)
    }
    fn check_leaf(decoded:Decoded<E::Context>,pa:PhysAddr,mapping:Mapping) -> Result<(),TableError> {
        match decoded {
            Decoded::Leaf { address,access,kind } if address==pa && kind==mapping.kind() && access==(LeafAccess { readable:true,writable:mapping.permissions().writable(),executable:mapping.permissions().executable(),user:false }) => Ok(()),
            _=>Err(TableError::Descriptor)
        }
    }
    fn path(&mut self,request:Mapping,page:u64,prepare:bool,expected_span:u64,expect_block:bool) -> Result<(u64,bool),TableError> {
        let t=&self.owner.verified.tables;
        let loc=location(&t.encoder,request.virtual_range().page(page).ok_or(TableError::Geometry)?,t.root_count)?;
        let mut table=t.roots[loc.root];
        let mut context=t.encoder.root_context(loc.root);
        let remaining=request.virtual_range().page_count().checked_sub(page).ok_or(TableError::Geometry)?;
        for level in 0..LEVELS {
            let slot=loc.indices[level];
            if level==3 {
                if !prepare && expect_block {
                    return Err(TableError::Descriptor);
                }
                let run = if prepare {
                    remaining.min((SLOTS - slot) as u64)
                } else {
                    if expected_span == 0 || slot + expected_span as usize > SLOTS || expected_span > remaining {
                        return Err(TableError::Descriptor);
                    }
                    expected_span
                };
                let table_address = self.owner.address(table)?;
                let table_is_new = table.0 >= self.owner.verified.tables.allocated;
                let invalid = self.owner.verified.tables.encoder.invalid();
                for k in 0..run {
                    let cur_slot = slot + k as usize;
                    let cur_page = page + k;
                    let raw = if prepare && table_is_new {
                        invalid
                    } else {
                        self.owner.verified.tables.store.read(table, cur_slot)?
                    };
                    let decoded = self.owner.verified.tables.encoder.decode(3, raw, context)?;
                    let pa = request.physical_range().page(cur_page).ok_or(TableError::Geometry)?;
                    if prepare {
                        if let Some(old) = self.original {
                            Self::check_leaf(decoded, pa, old)?;
                        } else if !matches!(decoded, Decoded::Invalid) {
                            return Err(TableError::Descriptor);
                        }
                        let value = match self.replacement {
                            Some(m) => self.owner.verified.tables.encoder.encode_leaf(pa, m.permissions(), m.kind())?,
                            None => invalid,
                        };
                        let next = self.owner.verified.tables.encoder.decode(3, value, context)?;
                        if let Some(m) = self.replacement {
                            Self::check_leaf(next, pa, m)?;
                        } else if !matches!(next, Decoded::Invalid) {
                            return Err(TableError::Descriptor);
                        }
                        self.write_with_expected(table, table_address, cur_slot, raw, value)?;
                    } else if let Some(m) = self.replacement {
                        Self::check_leaf(decoded, pa, m)?;
                    } else if !matches!(decoded, Decoded::Invalid) {
                        return Err(TableError::Descriptor);
                    }
                }
                return Ok((run, false));
            }
            let raw=if prepare { self.read(table,slot)? } else { self.owner.verified.tables.store.read(table,slot)? };
            let decoded=self.owner.verified.tables.encoder.decode(level,raw,context)?;
            let pa=request.physical_range().page(page).ok_or(TableError::Geometry)?;
            let va=request.virtual_range().page(page).ok_or(TableError::Geometry)?;
            let block_geometry=remaining>=512 && va.get()%(512*PAGE_SIZE)==0 && pa.get()%(512*PAGE_SIZE)==0 && loc.indices[3]==0;
            let block=if level==2 {
                if !prepare { expect_block && expected_span==512 }
                else if self.original.is_some() { matches!(decoded,Decoded::Leaf{..}) }
                else if matches!(decoded,Decoded::Invalid) {
                    match self.owner.verified.tables.encoder.owned_block_pages(request.permissions(),request.kind()) {
                        None=>false,
                        Some(512)=>block_geometry && request.kind()==MemoryKind::Normal,
                        Some(_)=>return Err(TableError::Geometry),
                    }
                } else { false }
            } else { false };
            if block && (!block_geometry || request.kind()!=MemoryKind::Normal || self.owner.verified.tables.encoder.leaf_pages(2)!=Some(512)) { return Err(TableError::Descriptor); }
            if block {
                let bytes=512*PAGE_SIZE;
                let vr=VirtRange::new(va,bytes).map_err(|_|TableError::Geometry)?;
                let pr=PhysRange::new(pa,bytes).map_err(|_|TableError::Geometry)?;
                self.owner.verified.tables.encoder.validate_span(vr,pr)?;
                let end=location(&self.owner.verified.tables.encoder,vr.page(511).ok_or(TableError::Geometry)?,self.owner.verified.tables.root_count)?;
                if end.root!=loc.root || end.indices[..3]!=loc.indices[..3] { return Err(TableError::Geometry); }
                if prepare {
                    if let Some(old)=self.original { Self::check_leaf(decoded,pa,old)?; } else if !matches!(decoded,Decoded::Invalid) { return Err(TableError::Descriptor); }
                    let value=match self.replacement { Some(m)=>self.owner.verified.tables.encoder.encode_block(level,pa,m.permissions(),m.kind())?,None=>self.owner.verified.tables.encoder.invalid() };
                    let next=self.owner.verified.tables.encoder.decode(level,value,context)?;
                    if let Some(m)=self.replacement { Self::check_leaf(next,pa,m)?; } else if !matches!(next,Decoded::Invalid) { return Err(TableError::Descriptor); }
                    self.write(table,slot,value)?;
                    if let Some(m)=self.original { self.old_blocks[Self::block_class(m)]+=1; }
                    if let Some(m)=self.replacement { self.new_blocks[Self::block_class(m)]+=1; }
                } else if let Some(m)=self.replacement { Self::check_leaf(decoded,pa,m)?; } else if !matches!(decoded,Decoded::Invalid) { return Err(TableError::Descriptor); }
                return Ok((512, true));
            } else {
                match decoded {
                    Decoded::Table {address,context:next} => { table=self.owner.resolve(address,self.needed)?; context=next; },
                    Decoded::Invalid if prepare && self.original.is_none()=> {
                        if self.needed==self.owner.capacity { return Err(TableError::Capacity); }
                        let child=TableId(self.needed); self.needed+=1;
                        let pa=self.owner.address(child)?;
                        let value=self.owner.verified.tables.encoder.encode_table(level,pa)?;
                        let next=match self.owner.verified.tables.encoder.decode(level,value,context)? { Decoded::Table{address,context} if address==pa=>context,_=>return Err(TableError::Descriptor) };
                        self.write(table,slot,value)?; table=child; context=next;
                    },
                    _=>return Err(TableError::Descriptor)
                }
            }
        }
        Err(TableError::Descriptor)
    }
    fn block_class(m:Mapping) -> usize { if m.permissions().executable() {2} else if m.permissions().writable() {1} else {0} }
    pub fn publication_writes(&self) -> impl Iterator<Item=&ExtensionWrite> { self.writes[..self.count].iter().filter(|w|w.table.0<self.owner.verified.tables.allocated) }
    /// # Safety
    /// Callback must publish exactly the supplied reachable-entry writes, using
    /// architecture-required atomic stores, barriers and TLBI. It must complete
    /// before returning success, perform no other mutation, and preserve the
    /// admission exclusivity contract. No rollback or backing reclamation is
    /// permitted after an error. A failed attempted store permanently poisons
    /// the owner, including failures reported by the callback.
    #[allow(unsafe_code)]
    pub unsafe fn publish(mut self, callback:impl FnOnce(&[ExtensionWrite])->Result<(),TableError>) -> Result<InspectionReport,TableError> {
        let old=self.owner.verified.tables.allocated;
        let publication=self.writes[..self.count].iter().take_while(|w|w.table.0<old).count();
        for w in &self.writes[..publication] { if self.owner.verified.tables.store.read(w.table,w.slot)?!=w.expected { return Err(TableError::Mismatch); } }
        // Set poison before the first attempted write; only complete readback
        // and intention commit below can restore health.
        self.owner.healthy=false;
        let invalid = self.owner.verified.tables.encoder.invalid();
        for id in old..self.needed { for slot in 0..SLOTS { self.owner.verified.tables.store.write(TableId(id),slot,invalid)?; } }
        for w in &self.writes[publication..self.count] { self.owner.verified.tables.store.write(w.table,w.slot,w.value)?; }
        // Read every new-page slot before making any parent pointer reachable using
        // a single linear cursor over sorted writes[publication..count] (zero binary searches).
        if old < self.needed {
            let new_writes = &self.writes[publication..self.count];
            let mut wi = 0usize;
            for id in old..self.needed {
                let tid = TableId(id);
                for slot in 0..SLOTS {
                    let expected = if wi < new_writes.len() && new_writes[wi].table == tid && new_writes[wi].slot == slot {
                        let v = new_writes[wi].value;
                        wi += 1;
                        v
                    } else {
                        invalid
                    };
                    if self.owner.verified.tables.store.read(tid, slot)? != expected {
                        return Err(TableError::Mismatch);
                    }
                }
            }
            if wi != new_writes.len() {
                return Err(TableError::Mismatch);
            }
        }
        callback(&self.writes[..publication])?;
        for w in &self.writes[..self.count] { if self.owner.verified.tables.store.read(w.table,w.slot)?!=w.value { return Err(TableError::Mismatch); } }
        if old < self.needed {
            let new_writes = &self.writes[publication..self.count];
            let mut wi = 0usize;
            for id in old..self.needed {
                let tid = TableId(id);
                for slot in 0..SLOTS {
                    let expected = if wi < new_writes.len() && new_writes[wi].table == tid && new_writes[wi].slot == slot {
                        let v = new_writes[wi].value;
                        wi += 1;
                        v
                    } else {
                        invalid
                    };
                    if self.owner.verified.tables.store.read(tid, slot)? != expected {
                        return Err(TableError::Mismatch);
                    }
                }
            }
            if wi != new_writes.len() {
                return Err(TableError::Mismatch);
            }
        }
        let request=self.original.or(self.replacement).ok_or(TableError::Mismatch)?;
        let mut page=0;
        for i in 0..self.span_count {
            let raw_span = self.spans[i];
            let is_block = (raw_span & SPAN_BLOCK_BIT) != 0;
            let span = u64::from(raw_span & !SPAN_BLOCK_BIT);
            self.path(request,page,false,span,is_block)?;
            page=page.checked_add(span).ok_or(TableError::Geometry)?;
        }
        let t=&mut self.owner.verified.tables;
        if let Some(original)=self.original { if !t.manifest.remove_exact(original) { return Err(TableError::Mismatch); } }
        if let Some(replacement)=self.replacement { t.manifest.append_prevalidated(replacement); }
        t.allocated=self.needed;
        self.owner.verified.report.table_pages=self.needed;
        self.owner.verified.report.leaf_pages=self.owner.verified.report.leaf_pages-self.original.map_or(0,|m|m.virtual_range().page_count())+self.replacement.map_or(0,|m|m.virtual_range().page_count());
        let report=&mut self.owner.verified.report;
        report.block_read_only=report.block_read_only-self.old_blocks[0]+self.new_blocks[0];
        report.block_read_write=report.block_read_write-self.old_blocks[1]+self.new_blocks[1];
        report.block_read_execute=report.block_read_execute-self.old_blocks[2]+self.new_blocks[2];
        report.block_leaves=report.block_read_only+report.block_read_write+report.block_read_execute;
        self.owner.healthy=true;
        Ok(self.owner.report())
    }
}
