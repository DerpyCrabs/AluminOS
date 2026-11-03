//! Owned GR context storage, independent of probe/display lifetime.
//! Dropping without verified quiescence quarantines published DMA buffers.
#![deny(unsafe_op_in_unsafe_fn)]
use super::{Error,RetainedBuffer};
use aluminos_acpi::host::HostError;
use crate::{nvidia_gr as gr,nvidia_gpu_vm as vm};

pub(super) struct Context {
    buffers:alloc::vec::Vec<RetainedBuffer>,
    tables:RetainedBuffer,
    entries:alloc::vec::Vec<[u8;32]>,
}
impl Context {
    /// The caller reserves [base,limit) for this context. Existing mappings
    /// must not occupy the arena, including alignment gaps and unused tail.
    pub(super) fn prepare(domain:&'static crate::dma::Domain<'static,'static>,
        frames:&'static crate::frame_owner::Frames,info:&[u8],engine:usize,
        mappings:&[vm::Mapping],reserved:&[vm::Reservation],base:u64,limit:u64)->Result<Self,Error> {
        let layout=gr::context_layout(info,engine,base,limit).map_err(|_|HostError::Invalid)?;
        vm::table_bytes_reserved(mappings,reserved).map_err(|_|HostError::Invalid)?;
        if mappings.iter().any(|m|m.va<limit && m.va+m.bytes>base) {
            return Err(HostError::Invalid.into());
        }
        let mut buffers=alloc::vec::Vec::new();let mut entries=alloc::vec::Vec::new();
        let mut mappings=mappings.to_vec();
        for region in layout.into_iter().flatten() {
            let r=region.requirement;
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
        Ok(Self {buffers,tables:cpu.publish(),entries})
    }
    pub(super) fn root(&self)->u64 {self.tables.address().get()}
    /// Caller has drained every channel using this VM and retains both old and
    /// new backing. No submissions may resume before successful TLB invalidation.
    pub(super) unsafe fn replace_page(&mut self,va:u64,old:u64,new:u64)->Result<(),Error> {
        let expected=vm::page_entry(old,vm::Aperture::CoherentRam).map_err(|_|HostError::Invalid)?;
        let value=vm::page_entry(new,vm::Aperture::CoherentRam).map_err(|_|HostError::Invalid)?;
        let read=|offset:usize|->Result<u64,vm::Error> {
            let mut value=0;
            for i in 0..4 {
                // SAFETY: CPU owns the immutable directory and idle leaf entries.
                value|=u64::from(unsafe {self.tables.read_u16(offset+i*2)}.map_err(|_|vm::Error::Bounds)?)<<(i*16);
            }
            Ok(value)
        };
        let offset=vm::leaf_offset(self.root(),self.tables.len(),va,read).map_err(|_|HostError::Invalid)?;
        if read(offset).map_err(|_|HostError::Invalid)?!=expected {return Err(HostError::Denied.into());}
        for i in 0..4 {
            // SAFETY: caller excludes GPU access until the new entry is visible.
            unsafe {self.tables.write_u16(offset+i*2,(value>>(i*16)) as u16)}.map_err(|_|HostError::Denied)?;
        }
        self.tables.before_doorbell();Ok(())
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
            drop(self.tables.reclaim_quiesced());
            for buffer in self.buffers {drop(buffer.reclaim_quiesced());}
        }
    }
}
