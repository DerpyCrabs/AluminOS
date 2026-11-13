//! Owned GR context storage, independent of probe/display lifetime.
//! Dropping without verified quiescence quarantines published DMA buffers.
#![deny(unsafe_op_in_unsafe_fn)]
use super::{Error,RetainedBuffer};
use aluminos_acpi::host::HostError;
use crate::{nvidia_gr as gr,nvidia_gpu_vm as vm};

pub(super) struct Memory {
    pub lease:crate::nvidia_gpu_va::Lease,
    pub buffer:RetainedBuffer,
    pub cpu:usize,
}
pub(super) struct Context {
    buffers:alloc::vec::Vec<RetainedBuffer>,
    tables:alloc::vec::Vec<RetainedBuffer>,
    table_addresses:alloc::collections::BTreeMap<u64,usize>,
    domain:&'static crate::dma::Domain<'static,'static>,
    frames:&'static crate::frame_owner::Frames,
    reserved:alloc::vec::Vec<vm::Reservation>,
    entries:alloc::vec::Vec<[u8;32]>,
    addresses:crate::nvidia_gpu_va::Space,
}
impl Context {
    pub(super) fn memory_budget(&self)->(u64,u64) { self.frames.memory_budget() }
    /// The caller reserves [base,limit) for this context. Existing mappings
    /// must not occupy the arena, including alignment gaps and unused tail.
    pub(super) fn prepare(domain:&'static crate::dma::Domain<'static,'static>,
        frames:&'static crate::frame_owner::Frames,info:&[u8],engine:usize,
        mappings:&[vm::Mapping],reserved:&[vm::Reservation],base:u64,limit:u64)->Result<Self,Error> {
        Self::prepare_with_scratch(domain,frames,info,engine,mappings,reserved,base,limit,&[])
    }
    pub(super) fn prepare_with_scratch(domain:&'static crate::dma::Domain<'static,'static>,
        frames:&'static crate::frame_owner::Frames,info:&[u8],engine:usize,
        mappings:&[vm::Mapping],reserved:&[vm::Reservation],base:u64,limit:u64,
        scratch:&[(u16,u64,u64)])->Result<Self,Error> {
        let layout=gr::context_layout(info,engine,base,limit).map_err(|_|HostError::Invalid)?;
        if !scratch.is_empty() {gr::validate_scratch(&layout,scratch).map_err(|_|HostError::Invalid)?;}
        vm::table_bytes_reserved(mappings,reserved).map_err(|_|HostError::Invalid)?;
        if mappings.iter().any(|m|m.va<limit && m.va+m.bytes>base) {
            return Err(HostError::Invalid.into());
        }
        let addresses=crate::nvidia_gpu_va::Space::new(vm::VA_BASE..vm::VA_LIMIT,
            mappings.iter().map(|m|m.va..m.va+m.bytes)
                .chain(reserved.iter().map(|r|r.va..r.va+r.bytes)).chain(core::iter::once(base..limit)))
            .map_err(|_|HostError::Invalid)?;
        let mut buffers=alloc::vec::Vec::new();let mut entries=alloc::vec::Vec::new();
        let mut mappings=mappings.to_vec();
        for region in layout.into_iter().flatten() {
            let r=region.requirement;
            if let gr::ContextPlacement::Vram(physical)=gr::context_placement(region.id,scratch) {
                entries.push(gr::scratch_vram_entry(region.id,physical,region.va,r).map_err(|_|HostError::Invalid)?);
                mappings.push(vm::Mapping {va:region.va,physical,bytes:r.allocation,aperture:vm::Aperture::Vram});
                continue;
            }
            let pages=frames.allocate(r.allocation/4096,r.alignment/4096).map_err(|_|HostError::NoMemory)?;
            let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1)
                .map_err(|_|HostError::Denied)?;
            cpu.as_bytes_mut().fill(0);let physical=cpu.address().get();
            entries.push(gr::promote_entry(region.id,physical,region.va,r,region.initialize)
                .map_err(|_|HostError::Invalid)?);
            mappings.push(vm::Mapping {va:region.va,physical,bytes:r.allocation,aperture:vm::Aperture::CoherentRam});
            buffers.push(cpu.publish());
        }
        mappings.sort_by_key(|m|m.va);
        let bytes=vm::table_bytes_reserved(&mappings,reserved).map_err(|_|HostError::Invalid)?;
        let pages=frames.allocate((bytes/4096) as u64,1).map_err(|_|HostError::NoMemory)?;
        let mut cpu=domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1)
            .map_err(|_|HostError::Denied)?;
        let root=cpu.address().get();
        vm::build_reserved(cpu.as_bytes_mut(),root,&mappings,reserved).map_err(|_|HostError::Invalid)?;
        let mut reserved=reserved.to_vec();reserved.push(vm::Reservation {va:base,bytes:limit-base});
        let table_addresses=alloc::collections::BTreeMap::from([(root,0)]);
        Ok(Self {buffers,tables:alloc::vec![cpu.publish()],table_addresses,entries,domain,frames,reserved,addresses})
    }
    pub(super) fn storage(&self)->(usize,u64) {
        (self.tables.len()+self.buffers.len(),self.tables.iter().chain(self.buffers.iter()).map(|b|b.len() as u64).sum())
    }
    pub(super) fn allocate_memory(&mut self,bytes:u64,alignment:u64)->Result<Memory,Error> {
        if bytes==0 || bytes&4095!=0 || alignment<4096 || !alignment.is_power_of_two() {
            return Err(HostError::Invalid.into());
        }
        let pages=self.frames.allocate(bytes/4096,alignment/4096).map_err(|_|HostError::NoMemory)?;
        let mut cpu=self.domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|HostError::Denied)?;
        cpu.as_bytes_mut().fill(0);
        let pointer=cpu.as_bytes_mut().as_mut_ptr() as usize;
        let lease=self.allocate_va(bytes,alignment,vm::VA_BASE..vm::VA_LIMIT,None)?;
        Ok(Memory {lease,buffer:cpu.publish(),cpu:pointer})
    }
    pub(super) fn allocate_va(&mut self,bytes:u64,alignment:u64,bounds:core::ops::Range<u64>,fixed:Option<u64>)->Result<crate::nvidia_gpu_va::Lease,Error> {
        self.addresses.allocate(bytes,alignment,bounds,fixed).map_err(|_|HostError::NoMemory.into())
    }
    pub(super) fn renew_va(&mut self,lease:&crate::nvidia_gpu_va::Lease)->Result<crate::nvidia_gpu_va::Lease,Error> {
        self.addresses.renew(lease).map_err(|_|HostError::Invalid.into())
    }
    /// Caller drains this VM, retains backing, and keeps it stopped on any
    /// failure or until the following TLB invalidation has completed.
    pub(super) unsafe fn set_ram_binding(&mut self,lease:&crate::nvidia_gpu_va::Lease,
        offset:u64,buffer:&RetainedBuffer,memory_offset:u64,bytes:u64,kind:u8,bind:bool)->Result<(),Error> {
        if memory_offset&4095!=0 || memory_offset.checked_add(bytes).is_none_or(|end|end>buffer.len() as u64) {
            return Err(HostError::Invalid.into());
        }
        let physical=buffer.address().get().checked_add(memory_offset).ok_or(HostError::Invalid)?;
        let page=vm::Page {physical,aperture:vm::Aperture::CoherentRam,kind,raw_compressed:false};
        // SAFETY: retained RAM extent checked above; caller holds the idle VM.
        unsafe {self.set_physical_binding(lease,offset,bytes,page,bind)}
    }
    /// Caller owns every physical page (RAM or RM VRAM), drains this VM and
    /// retains that ownership through unmap and the following invalidation.
    pub(super) unsafe fn set_physical_binding(&mut self,lease:&crate::nvidia_gpu_va::Lease,
        offset:u64,bytes:u64,page:vm::Page,bind:bool)->Result<(),Error> {
        // SAFETY: caller supplies the same owned extent and idle-VM contract.
        unsafe {self.set_physical_binding_sized(lease,offset,bytes,page,bind,vm::LeafSize::Small4K)}
    }
    pub(super) unsafe fn set_physical_binding_sized(&mut self,lease:&crate::nvidia_gpu_va::Lease,
        offset:u64,bytes:u64,page:vm::Page,bind:bool,size:vm::LeafSize)->Result<(),Error> {
        let range=self.addresses.subrange(lease,offset,bytes).map_err(|_|HostError::Denied)?;
        if (range.start|bytes)&(size.bytes()-1)!=0 {return Err(HostError::Invalid.into());}
        let physical=page.physical;
        page.entry_for(size).map_err(|_|HostError::Invalid)?;
        vm::Page {physical:physical.checked_add(bytes-size.bytes()).ok_or(HostError::Invalid)?,..page}.entry_for(size).map_err(|_|HostError::Invalid)?;
        if self.reserved.iter().any(|r|range.start<r.va+r.bytes && r.va<range.end) {return Err(HostError::Denied.into());}
        let root=self.root();let mut idle=IdleTables(self);
        let mut batch=vm::LeafBatch::with_size(&mut idle,root,size).map_err(|_|HostError::Invalid)?;
        for va in (range.start..range.end).step_by(size.bytes() as usize) {
            let page=vm::Page {physical:physical+va-range.start,..page};
            batch.replace(va,if bind {None}else{Some(page)},if bind {Some(page)}else{None}).map_err(|_|HostError::Denied)?;
        }
        Ok(())
    }
    /// Caller has completed invalidation after every unmap. Verify no valid
    /// leaf remains before permitting address reuse, including partial binds.
    pub(super) unsafe fn release_va(&mut self,lease:&crate::nvidia_gpu_va::Lease)->Result<(),Error> {
        // SAFETY: preserve default small-page lifetime contract.
        unsafe {self.release_va_sized(lease,vm::LeafSize::Small4K)}
    }
    pub(super) unsafe fn release_va_sized(&mut self,lease:&crate::nvidia_gpu_va::Lease,size:vm::LeafSize)->Result<(),Error> {
        let range=self.addresses.subrange(lease,0,lease.bytes()).map_err(|_|HostError::Denied)?;
        let root=self.root();let mut idle=IdleTables(self);
        let mut batch=vm::LeafBatch::with_size(&mut idle,root,size).map_err(|_|HostError::Invalid)?;
        for va in (range.start..range.end).step_by(size.bytes() as usize) {
            if !batch.is_unmapped(va).map_err(|_|HostError::Invalid)? {return Err(HostError::Denied.into());}
        }
        self.addresses.release(lease).map_err(|_|HostError::Denied.into())
    }
    pub(super) fn root(&self)->u64 {self.tables[0].address().get()}
    /// Caller has drained every channel using this VM and retains both old and
    /// new backing. No submissions may resume before successful TLB invalidation.
    pub(super) unsafe fn update_page(&mut self,va:u64,old:Option<u64>,new:Option<u64>)->Result<(),Error> {
        // SAFETY: the caller supplies the same idle/backing guarantee.
        unsafe {self.update_leaf(va,old.map(vm::Page::coherent),new.map(vm::Page::coherent))}
    }
    /// Same idle-VM and retained-backing contract as update_page, for image or
    /// VRAM leaves. Kind/aperture changes require the same TLB invalidation.
    pub(super) unsafe fn update_leaf(&mut self,va:u64,old:Option<vm::Page>,new:Option<vm::Page>)->Result<(),Error> {
        if self.reserved.iter().any(|r|va>=r.va && va<r.va+r.bytes) {return Err(HostError::Denied.into());}
        // Validate physical extents before publishing even an empty directory.
        vm::leaf_transition(old.map_or(Ok(0),vm::Page::entry).map_err(|_|HostError::Invalid)?,old,new).map_err(|_|HostError::Invalid)?;
        let root=self.root();
        let mut idle=IdleTables(self);
        let address=vm::grow_leaf(&mut idle,root,va,old.is_none() && new.is_some()).map_err(|_|HostError::Invalid)?;
        use vm::Tables;
        let value=vm::leaf_transition(idle.read(address).map_err(|_|HostError::Invalid)?,old,new).map_err(|_|HostError::Denied)?;
        idle.write(address,value).map_err(|_|HostError::Denied)?;
        Ok(())
    }
    pub(super) fn promotion(&self,client:u32,channel:u32)->Result<[u8;560],Error> {
        if client==0 || channel==0 {return Err(HostError::Invalid.into());}
        let mut out=[0u8;560];
        out[..4].copy_from_slice(&1u32.to_le_bytes());
        out[4..8].copy_from_slice(&client.to_le_bytes());
        out[12..16].copy_from_slice(&client.to_le_bytes());
        out[16..20].copy_from_slice(&channel.to_le_bytes());
        out[40..44].copy_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (i,entry) in self.entries.iter().enumerate() {out[48+i*32..80+i*32].copy_from_slice(entry);}
        Ok(out)
    }
    /// Caller proves every firmware/channel reference was revoked (including
    /// stale translations). Merely observing a semaphore is insufficient.
    pub(super) unsafe fn reclaim_quiesced(self) {
        // SAFETY: caller supplies the common quiescence proof for this owner.
        unsafe {
            for table in self.tables {drop(table.reclaim_quiesced());}
            for buffer in self.buffers {drop(buffer.reclaim_quiesced());}
        }
    }
}

// Constructed only while update_page's caller holds the idle-VM guarantee.
struct IdleTables<'a>(&'a mut Context);
impl IdleTables<'_> {
    fn locate(&self,address:u64)->Result<(usize,usize),vm::Error> {
        if address&7!=0 {return Err(vm::Error::Address);}
        // Table storage is retained until VM teardown. Index its disjoint
        // physical extents instead of scanning every allocation per PTE read.
        let (&base,&i)=self.0.table_addresses.range(..=address).next_back().ok_or(vm::Error::Bounds)?;
        let offset=address-base;
        if offset>self.0.tables[i].len() as u64-8 {return Err(vm::Error::Bounds);}
        Ok((i,offset as usize))
    }
}
impl vm::Tables for IdleTables<'_> {
    fn read(&self,address:u64)->Result<u64,vm::Error> {
        let (i,offset)=self.locate(address)?;
        // SAFETY: aligned table storage is CPU-owned while the VM is idle.
        unsafe {self.0.tables[i].read_u64(offset)}.map_err(|_|vm::Error::Bounds)
    }
    fn write(&mut self,address:u64,value:u64)->Result<(),vm::Error> {
        let (i,offset)=self.locate(address)?;
        // SAFETY: aligned table field; no queue is admitted until the final
        // TLB invalidate. Publish ordering remains explicit below.
        unsafe {self.0.tables[i].write_u64(offset,value)}.map_err(|_|vm::Error::Bounds)?;
        self.0.tables[i].before_doorbell();Ok(())
    }
    fn allocate(&mut self)->Result<u64,vm::Error> {
        let pages=self.0.frames.allocate(1,1).map_err(|_|vm::Error::Bounds)?;
        let mut cpu=self.0.domain.map_owned(pages,crate::dma::Direction::Bidirectional,(1<<40)-1).map_err(|_|vm::Error::Bounds)?;
        cpu.as_bytes_mut().fill(0);let address=cpu.address().get();
        let index=self.0.tables.len();
        self.0.tables.push(cpu.publish());
        self.0.table_addresses.insert(address,index);
        Ok(address)
    }
}
