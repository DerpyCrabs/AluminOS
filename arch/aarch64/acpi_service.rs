// Included in the native kernel owner to retain private capability fields.
impl BootstrapHost {
    pub(crate) fn read_board_rtc(&self, physical: u64) -> Option<u64> {
        use crate::pci_device::Configuration;
        self.with(|s| {
            let span = Span::new(physical, 4096).ok()?;
            if s.claimed(span) || s.irq_depth != 0 { return None; }
            let lease = s.map(&self.active, physical, 4096).ok()?;
            let result = s.leases.get(lease).ok().and_then(|mapped| {
                let mut registers = NativeConfig(mapped.pointer, None);
                crate::arch::wall_clock::pl031_seconds(|offset| registers.read(offset, false).ok())
            });
            s.leases.remove(lease).ok()?;
            result
        })
    }

    pub(crate) fn idle_timer_count(&self)->u64 {
        self.with(|s|s.runtime.timer_count())
    }
    pub(crate) fn take_service_redistributor(&self,
        started: crate::arch::smp::StartedRedistributor)
        -> Result<crate::arch::irq_boot::ServiceRedistributor> {
        self.with(|s|s.runtime.take_service_redistributor(started).map_err(runtime_error))
    }
    pub(crate) fn map_its(&'static self, source: crate::dma::native::ItsSource) -> Result<ItsMapping> {
        if crate::arch::runtime::current_cpu_index()!=Some(0)
            || crate::arch::runtime::host_mask_depth()==0 {
            return Err(HostError::Denied);
        }
        source.check(self).map_err(|_|HostError::Denied)?;
        self.with(|s| {
            let physical=Span::new(source.address(),131072)?;
            if s.its_claim.is_some() || s.irq_depth!=0 || s.work_depth!=0
                || s.maps.iter().flatten().any(|m|m.physical.overlaps(physical))
                || s.config.mmio.iter().chain(s.ecam.iter().flatten()).any(|r|r.overlaps(physical))
                || s.claimed(physical) {
                return Err(HostError::Denied);
            }
            // Reuse the existing RAM/exclusion, VA and actual page-table
            // publication checks. The window comes only from owned proof.
            let result=s.map_with_window(&self.active,physical.start,131072,Some(physical));
            // Close all generic access, including the retained lease, before
            // returning a dedicated owner. A failed attempt is never retried.
            s.its_claim=Some(physical);
            let lease=match result { Ok(lease)=>lease, Err(error)=>{
                s.poisoned=true; return Err(error);
            }};
            let address=s.leases.get(lease)?.pointer;
            Ok(ItsMapping { source, address, _host:self, _lease:lease })
        })
    }
    pub(crate) fn add_service_requester(&self,source:crate::dma::native::ItsSource)
        -> Result<crate::arch::irq_boot::ServiceRoute> {
        if crate::arch::runtime::current_cpu_index()!=Some(0)
            || crate::arch::runtime::host_mask_depth()==0 {return Err(HostError::Denied);}
        source.check(self).map_err(|_|HostError::Denied)?;
        self.with(|s| {
            if s.irq_depth!=0 || s.work_depth!=0
                || s.its_claim.is_none_or(|span|span.start!=source.address()) {return Err(HostError::Denied);}
            // This sealed receipt is created and consumed inside one masked
            // bootstrap transaction; it cannot escape for later reuse.
            let result=s.runtime.add_service_requester(ItsRequester{source});
            if result.is_err() {s.poisoned=true;}
            result.map_err(runtime_error)
        })
    }
    pub(crate) fn initialize_service_its(&self, mapping: ItsMapping,
        target: crate::arch::irq_boot::ServiceRedistributor, frames: &'static crate::frame_owner::Frames)
        -> core::result::Result<crate::arch::irq_boot::ServiceRoute, crate::arch::runtime::Error> {
        self.with(|s| {
            let result=s.runtime.initialize_service_its(mapping,target,frames);
            if result.is_err() { s.poisoned=true; }
            result
        })
    }
}

/// One-shot proof checked immediately before the controller transaction.
/// No public constructor, clone, queue access or MMIO authority escapes.
pub(crate) struct ItsRequester { source:crate::dma::native::ItsSource }
impl ItsRequester {
    pub(crate) fn address(&self)->u64 {self.source.address()}
    pub(crate) fn device_id(&self)->u32 {self.source.device_id()}
}
/// Exclusive dedicated ITS mapping, backed by the permanently retained Host
/// lease/page tables and the real requester/board proof. No generic Host MMIO
/// operation can access this claim. Architecture consumes it into MmioRegion.
pub(crate) struct ItsMapping {
    source: crate::dma::native::ItsSource,
    address: usize,
    _host: &'static BootstrapHost,
    _lease: NonZeroUsize,
}
impl ItsMapping {
    pub(crate) fn address(&self) -> usize { self.address }
    pub(crate) fn physical(&self) -> u64 { self.source.address() }
    pub(crate) fn device_id(&self) -> u32 { self.source.device_id() }
}
