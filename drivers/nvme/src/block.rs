//! Exclusive namespace adapter for the common 512-byte sector contract.
//! Native 4 KiB devices serialize sub-block operations across the entire RMW,
//! including acquisition of its final write completion. No other owner can
//! access the controller through this adapter during that interval.
use alloc::vec::Vec;
use aluminos_block::{BlockDevice, Completion, Error, Geometry};
use crate::{controller::{Bus, Controller, Operation}, identify::Namespace};

enum Stage {
    Read { sector: u64, offset: usize, bytes: usize },
    Merge { sector: u64, base: u64, offset: usize, data: Vec<u8>, fua: bool },
    Write { sector: u64, sectors: u32 },
}
enum Owner<'a,B:Bus> { Owned(Controller<B>), Borrowed(&'a mut Controller<B>) }
impl<B:Bus> core::ops::Deref for Owner<'_,B> {
    type Target=Controller<B>;
    fn deref(&self)->&Self::Target {match self {Self::Owned(c)=>c,Self::Borrowed(c)=>c}}
}
impl<B:Bus> core::ops::DerefMut for Owner<'_,B> {
    fn deref_mut(&mut self)->&mut Self::Target {match self {Self::Owned(c)=>c,Self::Borrowed(c)=>c}}
}
pub struct Device<'a,B: Bus> {
    controller: Owner<'a,B>, namespace: Namespace, max_sectors: u32,
    stage: Option<Stage>, failed: bool,
}
fn map(error: crate::Error) -> Error {
    match error {
        crate::Error::Bounds => Error::Bounds,
        crate::Error::Busy => Error::Busy,
        crate::Error::ReadOnly => Error::ReadOnly,
        crate::Error::Timeout => Error::Timeout,
        crate::Error::Resources => Error::Resources,
        crate::Error::Unsupported => Error::Unsupported,
        crate::Error::Completion | crate::Error::Controller => Error::Device,
    }
}
impl<'a,B: Bus> Device<'a,B> {
    pub fn wait_deadline(&self) -> Result<Option<u64>, Error> {
        self.ready()?;
        self.controller.wait_deadline().map_err(map)
    }
    /// Takes exclusive ownership of an already configured, idle controller and
    /// identifies the namespace on that controller rather than accepting stale
    /// geometry from a different device.
    pub fn new(controller: Controller<B>, namespace: u32) -> Result<Self, Error> {
        Self::from_owner(Owner::Owned(controller),namespace)
    }
    /// Exclusive temporary namespace view. Dropping an unfinished view fences
    /// its requests before returning access to the controller; cancellation
    /// does not promise rollback. An idle successful view leaves queues intact.
    pub fn borrow(controller:&'a mut Controller<B>,namespace:u32)->Result<Self,Error> {
        Self::from_owner(Owner::Borrowed(controller),namespace)
    }
    /// Exclusive temporary view using an already-admitted `Namespace` descriptor
    /// from the same controller, avoiding a polled admin Identify per I/O.
    pub fn borrow_admitted(controller: &'a mut Controller<B>, namespace: Namespace) -> Result<Self, Error> {
        let controller = Owner::Borrowed(controller);
        if controller.pending_io() != 0 { return Err(Error::Busy); }
        let max = controller.max_transfer_bytes().map_err(map)? / 512;
        let factor = namespace.block_bytes() as usize / 512;
        let max_sectors = if factor == 1 { max } else { max / factor * factor - (factor - 1) };
        Ok(Self { controller, namespace, max_sectors: max_sectors as u32, stage: None, failed: false })
    }
    fn from_owner(mut controller:Owner<'a,B>,namespace:u32)->Result<Self,Error> {
        if controller.pending_io() != 0 { return Err(Error::Busy); }
        let max = controller.max_transfer_bytes().map_err(map)? / 512;
        let namespace = controller.namespace_info(namespace).map_err(map)?;
        let factor = namespace.block_bytes() as usize / 512;
        // Account for expansion at both ends of any unaligned request.
        let max_sectors = if factor == 1 { max } else { max / factor * factor - (factor - 1) };
        Ok(Self { controller, namespace, max_sectors: max_sectors as u32, stage: None, failed: false })
    }
    pub fn shutdown(&mut self) -> Result<(), Error> {
        self.failed = true;
        self.controller.shutdown().map_err(map)
    }
    /// The caller abandons all outstanding logical requests. Success proves
    /// DMA has stopped; it does not prove that submitted writes were undone.
    pub fn cancel_all(&mut self) -> Result<(), Error> {
        self.failed = true;
        self.controller.cancel_all().map_err(map)?;
        self.stage = None;
        Ok(())
    }
    /// Resume only after a successful stop and renewed namespace admission.
    /// Outstanding operations are never replayed, including partial-block RMW.
    pub fn restart(&mut self) -> Result<(), Error> {
        self.failed = true;
        self.controller.restart_io().map_err(map)?;
        let namespace = self.controller.namespace_info(self.namespace.id()).map_err(map)?;
        if namespace != self.namespace { return Err(Error::Unsupported); }
        let max = self.controller.max_transfer_bytes().map_err(map)? / 512;
        let factor = namespace.block_bytes() as usize / 512;
        self.max_sectors = (max / factor * factor - (factor - 1)) as u32;
        self.stage = None;
        self.failed = false;
        Ok(())
    }
    /// Stop an idle controller, install an MSI-X route, and restart its I/O
    /// queue pair with completion interrupts enabled. Rejects busy devices
    /// without disturbing in-flight operations.
    pub fn enable_interrupts(&mut self, route: B::Route) -> Result<(), Error>
    where
        B: crate::controller::InterruptBus,
    {
        self.ready()?;
        if self.stage.is_some() || self.controller.pending_io() != 0 {
            return Err(Error::Busy);
        }
        self.cancel_all()?;
        self.controller.enable_interrupts(route).map_err(map)?;
        self.restart()
    }
    pub fn apst_deepest_ps(&self) -> Option<u8> {
        self.controller.apst_deepest_ps()
    }
    pub fn io_queue_count(&self) -> usize {
        self.controller.io_queue_count()
    }
    pub fn io_queue_depth_on(&self, qid: usize) -> usize {
        self.controller.io_queue_depth_on(qid)
    }
    pub fn msix_table_entries(&self) -> u16 {
        self.controller.msix_table_entries()
    }
    pub fn interrupt_vector_count(&self) -> u16 {
        self.controller.interrupt_vector_count()
    }
    /// Submit a native-block-aligned read on a specific hardware queue `qid`.
    /// Rejects sub-block unaligned requests (caller should use `try_read` for RMW).
    pub fn try_read_on(&mut self, qid: usize, sector: u64, sectors: u32) -> Result<(), Error> {
        let (base, length, _) = self.range(sector, sectors)?;
        if base != sector || length != sectors {
            return Err(Error::Bounds);
        }
        self.controller.submit_read_on(qid, &self.namespace, sector, sectors).map_err(map)
    }
    /// Submit a zero-copy direct-PRP read on queue `qid` into caller-owned
    /// 4 KiB-aligned physical pages. Requires native-block alignment.
    pub fn try_read_prp(&mut self, qid: usize, sector: u64, sectors: u32, phys_pages: &[u64]) -> Result<(), Error> {
        let (base, length, _) = self.range(sector, sectors)?;
        if base != sector || length != sectors {
            return Err(Error::Bounds);
        }
        self.controller.submit_read_prp(qid, &self.namespace, sector, sectors, phys_pages).map_err(map)
    }
    /// Submit a native-block-aligned write on a specific hardware queue `qid`.
    pub fn try_write_on(&mut self, qid: usize, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.write_on_with_fua(qid, sector, data, false)
    }
    /// Submit a native-block-aligned FUA write on a specific hardware queue `qid`.
    pub fn try_write_fua_on(&mut self, qid: usize, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.write_on_with_fua(qid, sector, data, true)
    }
    fn write_on_with_fua(&mut self, qid: usize, sector: u64, data: &[u8], fua: bool) -> Result<(), Error> {
        self.ready()?;
        if self.namespace.read_only() { return Err(Error::ReadOnly); }
        if data.len() % 512 != 0 { return Err(Error::Bounds); }
        let sectors = u32::try_from(data.len() / 512).map_err(|_| Error::Bounds)?;
        let (base, length, _) = self.range(sector, sectors)?;
        if base != sector || length != sectors {
            return Err(Error::Bounds);
        }
        if fua {
            self.controller.submit_write_fua_on(qid, &self.namespace, sector, data).map_err(map)
        } else {
            self.controller.submit_write_on(qid, &self.namespace, sector, data).map_err(map)
        }
    }
    /// Submit a Flush barrier on a specific hardware queue `qid`.
    pub fn try_flush_on(&mut self, qid: usize) -> Result<(), Error> {
        self.ready()?;
        if self.stage.is_some() { return Err(Error::Busy); }
        self.controller.submit_flush_on(qid, &self.namespace).map_err(map)
    }
    /// Poll one specific hardware completion queue `qid`.
    pub fn poll_on(&mut self, qid: usize) -> Result<Option<Completion>, Error> {
        self.ready()?;
        let result = self.acquire_on(qid);
        if result.is_err() { self.failed = true; }
        result
    }
    fn acquire_on(&mut self, qid: usize) -> Result<Option<Completion>, Error> {
        let Some(completion) = self.controller.poll_io_on(qid).map_err(map)? else { return Ok(None); };
        self.finish_completion(completion)
    }
    fn finish_completion(&mut self, completion: crate::controller::IoCompletion) -> Result<Option<Completion>, Error> {
        if completion.status != 0 { return Err(Error::Device); }
        match self.stage.take() {
            Some(Stage::Read { sector, offset, bytes }) => {
                Ok(Some(Completion::Read { sector, data: aluminos_block::ReadBuffer::from(completion.data).view(offset..offset+bytes)? }))
            }
            Some(Stage::Merge { sector, base, offset, data, fua }) => {
                let mut merged = completion.data;
                let target = merged.get_mut(offset..offset+data.len()).ok_or(Error::Device)?;
                target.copy_from_slice(&data);
                if fua {
                    self.controller.submit_write_fua(&self.namespace, base, &merged).map_err(map)?;
                } else {
                    self.controller.submit_write(&self.namespace, base, &merged).map_err(map)?;
                }
                self.stage = Some(Stage::Write { sector, sectors: (data.len()/512) as u32 });
                Ok(None)
            }
            Some(Stage::Write { sector, sectors }) => Ok(Some(Completion::Write { sector, sectors })),
            None => Ok(Some(match completion.operation {
                Operation::Read => {
                    let data = match completion.direct {
                        Some(span) => span.into_read_buffer()?,
                        None => completion.data.into(),
                    };
                    Completion::Read { sector: completion.sector, data }
                }
                Operation::Write => Completion::Write { sector: completion.sector, sectors: (completion.bytes/512) as u32 },
                Operation::Flush => Completion::Flush,
            })),
        }
    }
    fn ready(&self) -> Result<(), Error> {
        if self.failed { Err(Error::Device) } else { Ok(()) }
    }
    fn range(&self, sector: u64, sectors: u32) -> Result<(u64,u32,usize), Error> {
        self.ready()?;
        if sectors == 0 || sectors > self.max_sectors
            || sector.checked_add(u64::from(sectors)).ok_or(Error::Bounds)? > self.namespace.sectors() {
            return Err(Error::Bounds);
        }
        if self.stage.is_some() { return Err(Error::Busy); }
        let factor = u64::from(self.namespace.block_bytes()/512);
        let base = sector / factor * factor;
        let offset = sector - base;
        let length = (offset + u64::from(sectors)).div_ceil(factor) * factor;
        if (base != sector || length != u64::from(sectors)) && self.controller.pending_io() != 0 {
            return Err(Error::Busy);
        }
        Ok((base,length as u32,offset as usize*512))
    }
    fn acquire(&mut self) -> Result<Option<Completion>, Error> {
        let Some(completion) = self.controller.poll_io().map_err(map)? else { return Ok(None); };
        self.finish_completion(completion)
    }
}
impl<B: Bus> Device<'_, B> {
    fn write_with_fua(&mut self, sector: u64, data: &[u8], fua: bool) -> Result<(), Error> {
        self.ready()?;
        if self.namespace.read_only() { return Err(Error::ReadOnly); }
        if data.len() % 512 != 0 { return Err(Error::Bounds); }
        let sectors = u32::try_from(data.len() / 512).map_err(|_| Error::Bounds)?;
        let (base, length, offset) = self.range(sector, sectors)?;
        if base == sector && length == sectors {
            if fua {
                self.controller.submit_write_fua(&self.namespace, sector, data).map_err(map)?;
            } else {
                self.controller.submit_write(&self.namespace, sector, data).map_err(map)?;
            }
        } else {
            let mut owned = Vec::new();
            owned.try_reserve_exact(data.len()).map_err(|_| Error::Resources)?;
            owned.extend_from_slice(data);
            self.controller.submit_read(&self.namespace, base, length).map_err(map)?;
            self.stage = Some(Stage::Merge { sector, base, offset, data: owned, fua });
        }
        Ok(())
    }
}
impl<B: Bus> BlockDevice for Device<'_,B> {
    fn prepare_wait(&mut self) -> Result<bool, Error> {
        self.ready()?;
        self.controller.prepare_wait().map_err(map)
    }
    fn set_io_class(&mut self, class: aluminos_block::IoClass) {
        self.controller.set_io_class(class);
    }
    fn begin_submit_batch(&mut self) {
        self.controller.begin_submit_batch();
    }
    fn commit_submissions(&mut self) -> Result<(), Error> {
        self.ready()?;
        if let Err(e) = self.controller.commit_submissions().map_err(map) {
            self.failed = true;
            return Err(e);
        }
        Ok(())
    }
    fn geometry(&self) -> Geometry { Geometry { sectors: self.namespace.sectors(), read_only: self.namespace.read_only() } }
    fn queue_depth(&self) -> usize { self.controller.io_queue_depth().max(1) }
    fn max_transfer_sectors(&self) -> u32 { self.max_sectors }
    fn supports_flush(&self) -> bool { true }
    fn supports_fua(&self) -> bool { true }
    fn supports_direct_read(&self) -> bool {
        !self.failed && self.controller.supports_direct_prp()
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        let (base,length,offset) = self.range(sector,sectors)?;
        self.controller.submit_read(&self.namespace,base,length).map_err(map)?;
        if base != sector || length != sectors {
            self.stage = Some(Stage::Read { sector, offset, bytes: sectors as usize*512 });
        }
        Ok(())
    }
    fn try_read_into(&mut self, sector: u64, dst: aluminos_block::DmaPageSpan) -> Result<(), Error> {
        if !self.supports_direct_read() {
            return Err(Error::Unsupported);
        }
        let sectors = dst.sectors();
        let (base, length, _) = self.range(sector, sectors)?;
        if base != sector || length != sectors {
            return Err(Error::Unsupported);
        }
        self.controller
            .submit_read_prp_span_auto(&self.namespace, sector, dst)
            .map_err(map)
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.write_with_fua(sector, data, false)
    }
    fn try_write_buffer(&mut self, sector: u64, data: aluminos_block::ReadBuffer) -> Result<(), Error> {
        if data.is_page_backed() && self.controller.supports_direct_prp() {
            self.ready()?;
            if self.namespace.read_only() { return Err(Error::ReadOnly); }
            if data.is_empty() || data.len() % 512 != 0 { return Err(Error::Bounds); }
            let sectors = u32::try_from(data.len() / 512).map_err(|_| Error::Bounds)?;
            let (base, length, _) = self.range(sector, sectors)?;
            if base == sector
                && length == sectors
                && data.len() % crate::controller::PAGE == 0
                && data.phys_addr().is_some_and(|p| p != 0 && p & (crate::controller::PAGE as u64 - 1) == 0)
            {
                match self.controller.submit_write_prp_buffer_auto(&self.namespace, sector, data.clone()) {
                    Ok(()) => return Ok(()),
                    Err(crate::Error::Unsupported) => {}
                    Err(e) => return Err(map(e)),
                }
            }
        }
        self.write_with_fua(sector, &data, false)
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        self.write_with_fua(sector, data, true)
    }
    fn try_flush(&mut self) -> Result<(), Error> {
        self.ready()?;
        if self.stage.is_some() { return Err(Error::Busy); }
        self.controller.submit_flush(&self.namespace).map_err(map)
    }
    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        self.ready()?;
        let result = self.acquire();
        // The common interface has no error receipt identifying an individual
        // request. Fail this adapter closed rather than lose an outstanding
        // caller's completion and continue with ambiguous request ownership.
        if result.is_err() { self.failed = true; }
        result
    }
}

impl<B:Bus> Drop for Device<'_,B> {
    fn drop(&mut self) {
        if matches!(self.controller,Owner::Borrowed(_))
            && (self.failed || self.stage.is_some() || self.controller.pending_io()!=0) {
            // Failure retains the original controller and its DMA owners in a
            // terminal state. The borrowed view never frees hardware memory.
            let _=self.controller.cancel_all();
        }
    }
}
