//! Incremental runtime for an explicitly trusted, exclusively retained arena.
use super::*;
use crate::Mapping;

pub struct OwnedTables<S, E, const P: usize, const N: usize> {
    verified: VerifiedTables<S, E, P, N>,
    base: PhysAddr,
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
        for id in 0..capacity {
            let expected=base.get().checked_add((id as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?).ok_or(TableError::Allocation)?;
            if physical(&t.store,&t.encoder,TableId(id))?.get()!=expected { return Err(TableError::Allocation); }
        }
        verified.report = report;
        Ok(Self { verified, base, capacity, healthy:true })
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
    fn address(&self,id:TableId) -> Result<PhysAddr,TableError> {
        if id.0>=self.capacity { return Err(TableError::Allocation); }
        self.base.get().checked_add((id.0 as u64).checked_mul(PAGE_SIZE).ok_or(TableError::Allocation)?).map(PhysAddr::new).ok_or(TableError::Allocation)
    }
    fn resolve(&self,pa:PhysAddr,allocated:usize) -> Result<TableId,TableError> {
        let offset=pa.get().checked_sub(self.base.get()).ok_or(TableError::Allocation)?;
        if offset%PAGE_SIZE!=0 { return Err(TableError::Allocation); }
        let id=usize::try_from(offset/PAGE_SIZE).map_err(|_|TableError::Allocation)?;
        if id>=allocated || id>=self.capacity { return Err(TableError::Allocation); }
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
            let span=plan.path(request,page,true,0)?;
            if plan.span_count==W { return Err(TableError::Capacity); }
            plan.spans[plan.span_count]=span as u16; plan.span_count+=1;
            page=page.checked_add(span).ok_or(TableError::Geometry)?;
        }
        Ok(plan)
    }
}
impl<S:TableStore,E:TableEncoder,const P:usize,const N:usize,const W:usize> OwnedPlan<'_,S,E,P,N,W> {
    fn read(&self, table:TableId,slot:usize) -> Result<u64,TableError> {
        if let Ok(index)=self.writes[..self.count].binary_search_by_key(&(table.0,slot),|w|(w.table.0,w.slot)) { return Ok(self.writes[index].value); }
        if table.0>=self.owner.verified.tables.allocated { Ok(self.owner.verified.tables.encoder.invalid()) } else { self.owner.verified.tables.store.read(table,slot) }
    }
    fn write(&mut self,table:TableId,slot:usize,value:u64) -> Result<(),TableError> {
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
        let expected=self.read(table,slot)?;
        if index < self.count {
            self.writes.copy_within(index..self.count,index+1);
        }
        self.writes[index]=ExtensionWrite { table,table_address:self.owner.address(table)?,slot,expected,value };
        self.count+=1; Ok(())
    }
    fn check_leaf(decoded:Decoded<E::Context>,pa:PhysAddr,mapping:Mapping) -> Result<(),TableError> {
        match decoded {
            Decoded::Leaf { address,access,kind } if address==pa && kind==mapping.kind() && access==(LeafAccess { readable:true,writable:mapping.permissions().writable(),executable:mapping.permissions().executable(),user:false }) => Ok(()),
            _=>Err(TableError::Descriptor)
        }
    }
    fn path(&mut self,request:Mapping,page:u64,prepare:bool,expected_span:u64) -> Result<u64,TableError> {
        let t=&self.owner.verified.tables;
        let loc=location(&t.encoder,request.virtual_range().page(page).ok_or(TableError::Geometry)?,t.root_count)?;
        let mut table=t.roots[loc.root];
        let mut context=t.encoder.root_context(loc.root);
        for level in 0..LEVELS {
            let slot=loc.indices[level];
            let raw=if prepare { self.read(table,slot)? } else { self.owner.verified.tables.store.read(table,slot)? };
            let decoded=self.owner.verified.tables.encoder.decode(level,raw,context)?;
            let remaining=request.virtual_range().page_count().checked_sub(page).ok_or(TableError::Geometry)?;
            let pa=request.physical_range().page(page).ok_or(TableError::Geometry)?;
            let va=request.virtual_range().page(page).ok_or(TableError::Geometry)?;
            let block_geometry=remaining>=512 && va.get()%(512*PAGE_SIZE)==0 && pa.get()%(512*PAGE_SIZE)==0 && loc.indices[3]==0;
            let block=if level==2 {
                if !prepare { expected_span==512 }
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
            if level==3 || block {
                let span=if block {512} else {1};
                if !prepare && span!=expected_span { return Err(TableError::Descriptor); }
                if block {
                    let bytes=512*PAGE_SIZE;
                    let vr=VirtRange::new(va,bytes).map_err(|_|TableError::Geometry)?;
                    let pr=PhysRange::new(pa,bytes).map_err(|_|TableError::Geometry)?;
                    self.owner.verified.tables.encoder.validate_span(vr,pr)?;
                    let end=location(&self.owner.verified.tables.encoder,vr.page(511).ok_or(TableError::Geometry)?,self.owner.verified.tables.root_count)?;
                    if end.root!=loc.root || end.indices[..3]!=loc.indices[..3] { return Err(TableError::Geometry); }
                }
                let pa=request.physical_range().page(page).ok_or(TableError::Geometry)?;
                if prepare {
                    if let Some(old)=self.original { Self::check_leaf(decoded,pa,old)?; } else if !matches!(decoded,Decoded::Invalid) { return Err(TableError::Descriptor); }
                    let value=match self.replacement { Some(m)=>if block { self.owner.verified.tables.encoder.encode_block(level,pa,m.permissions(),m.kind())? } else { self.owner.verified.tables.encoder.encode_leaf(pa,m.permissions(),m.kind())? },None=>self.owner.verified.tables.encoder.invalid() };
                    let next=self.owner.verified.tables.encoder.decode(level,value,context)?;
                    if let Some(m)=self.replacement { Self::check_leaf(next,pa,m)?; } else if !matches!(next,Decoded::Invalid) { return Err(TableError::Descriptor); }
                    self.write(table,slot,value)?;
                    if block {
                        if let Some(m)=self.original { self.old_blocks[Self::block_class(m)]+=1; }
                        if let Some(m)=self.replacement { self.new_blocks[Self::block_class(m)]+=1; }
                    }
                } else if let Some(m)=self.replacement { Self::check_leaf(decoded,pa,m)?; } else if !matches!(decoded,Decoded::Invalid) { return Err(TableError::Descriptor); }
                return Ok(span);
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
        for id in old..self.needed { for slot in 0..SLOTS { self.owner.verified.tables.store.write(TableId(id),slot,self.owner.verified.tables.encoder.invalid())?; } }
        for w in &self.writes[publication..self.count] { self.owner.verified.tables.store.write(w.table,w.slot,w.value)?; }
        // Read every new-page slot before making any parent pointer reachable.
        for id in old..self.needed { for slot in 0..SLOTS { let expected=self.read(TableId(id),slot)?; if self.owner.verified.tables.store.read(TableId(id),slot)?!=expected { return Err(TableError::Mismatch); } } }
        callback(&self.writes[..publication])?;
        for w in &self.writes[..self.count] { if self.owner.verified.tables.store.read(w.table,w.slot)?!=w.value { return Err(TableError::Mismatch); } }
        for id in old..self.needed { for slot in 0..SLOTS { if self.owner.verified.tables.store.read(TableId(id),slot)?!=self.read(TableId(id),slot)? { return Err(TableError::Mismatch); } } }
        let request=self.original.or(self.replacement).ok_or(TableError::Mismatch)?;
        let mut page=0;
        for i in 0..self.span_count { let span=u64::from(self.spans[i]); self.path(request,page,false,span)?; page=page.checked_add(span).ok_or(TableError::Geometry)?; }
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
