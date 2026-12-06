//! Sole native NVMe root block owner with multi-queue per-CPU MSI-X routing.
//! IRQ notifications prompt rechecking the CQs; they never transfer DMA
//! ownership or manufacture a completion.
#![forbid(unsafe_code)]
use alloc::{sync::Arc, vec::Vec};
use aluminos_block::{BlockDevice, Completion, Error, Geometry};
use core::sync::atomic::{AtomicU64, Ordering};
use crate::{
    acpi_host::BootstrapHost,
    completion_event::{Event, Registration},
    nvme_device::{IrqRoutes, NativeBus, NativeNvme},
};

// Diagnostic stage: 0=unused, 100+home=ok, 1=wake, 2=source, 3=route, 4=reg,
// 11=prepare_interrupts, 12=vector!=0, 13=activate_interrupts, 14=device_enable,
// 15=msix_extra_write, 16=msix_extra_unmask.
static NVME_IRQ_STAGE: AtomicU64 = AtomicU64::new(0);
pub(crate) fn record_bus_stage(stage: u64) {
    NVME_IRQ_STAGE.store(stage, Ordering::Release);
}
pub(crate) fn diag_stage() -> u64 {
    NVME_IRQ_STAGE.load(Ordering::Acquire)
}

pub(crate) struct Setup {
    event: Option<Arc<Event>>,
    target: Option<crate::arch::smp::ServiceDestination>,
    frames: Option<&'static crate::frame_owner::Frames>,
}

pub(crate) type Wake = Arc<crate::local_lock::LocalLock<Setup>>;

pub(crate) fn configure(
    wake: &Wake,
    event: Arc<Event>,
    target: crate::arch::smp::ServiceDestination,
    frames: &'static crate::frame_owner::Frames,
) {
    wake.with(|setup| {
        assert!(setup.event.is_none());
        setup.event = Some(event);
        setup.target = Some(target);
        setup.frames = Some(frames);
    });
}

pub(crate) struct NativeNvmeBlock {
    device: aluminos_nvme::block::Device<'static, NativeBus>,
    host: &'static BootstrapHost,
    source: Option<crate::arch::irq_boot::ServiceSource>,
    registrations: Vec<Registration>,
    wake: Wake,
    interrupts_armed: bool,
    failed: bool,
}

impl NativeNvmeBlock {
    pub(crate) fn new(nvme: NativeNvme, namespace: u32) -> Result<(Self, Wake), &'static str> {
        let (controller, host, source) = nvme.into_parts();
        let device = aluminos_nvme::block::Device::new(controller, namespace)
            .map_err(|_| "NVMe root device")?;
        let wake = Arc::new(crate::local_lock::LocalLock::new(Setup {
            event: None,
            target: None,
            frames: None,
        }));
        Ok((
            Self {
                device,
                host,
                source,
                registrations: Vec::new(),
                wake: wake.clone(),
                interrupts_armed: false,
                failed: false,
            },
            wake,
        ))
    }

    pub(crate) fn io_queue_count(&self) -> usize {
        self.device.io_queue_count()
    }

    #[allow(dead_code)]
    pub(crate) fn irq_vector_count(&self) -> usize {
        self.registrations.len()
    }

    #[allow(dead_code)]
    pub(crate) fn try_read_on(&mut self, qid: usize, sector: u64, sectors: u32) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_read_on(qid, sector, sectors)
    }

    #[allow(dead_code)]
    pub(crate) fn try_read_prp(
        &mut self,
        qid: usize,
        sector: u64,
        sectors: u32,
        phys_pages: &[u64],
    ) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_read_prp(qid, sector, sectors, phys_pages)
    }

    #[allow(dead_code)]
    pub(crate) fn poll_on(&mut self, qid: usize) -> Result<Option<Completion>, Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.poll_on(qid)
    }

    fn arm_interrupts(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        if self.interrupts_armed {
            return Ok(());
        }
        let _mask = crate::virtio_device::Mask::new(self.host);
        let (event, target, frames) = self.wake.with(|setup| {
            let event = setup.event.clone().ok_or(Error::Unsupported)?;
            let frames = setup.frames.ok_or(Error::Device)?;
            let target = setup.target.take().ok_or(Error::Device)?;
            Ok::<_, Error>((event, target, frames))
        }).inspect_err(|_| NVME_IRQ_STAGE.store(1, Ordering::Release))?;
        let source = self.source.take().ok_or(Error::Device)
            .inspect_err(|_| NVME_IRQ_STAGE.store(2, Ordering::Release))?;
        let _primary_home = target.home();
        let primary_route = crate::arch::irq_boot::prepare_service_irq(self.host, source, target, frames)
            .map_err(|_| { NVME_IRQ_STAGE.store(3, Ordering::Release); Error::Device })?;
        let primary_irq = primary_route.notification;

        let mut routes = Vec::new();
        routes.try_reserve_exact(1).map_err(|_| Error::Resources)?;
        routes.push(primary_route);

        let mut registrations = Vec::new();
        registrations.try_reserve_exact(1).map_err(|_| Error::Resources)?;
        // Register primary completion event BEFORE enabling MSI-X so no completion edge can be missed.
        // While `ext4_owner` on `primary_home` is the sole NVMe CQ poller, all
        // negotiated hardware SQ/CQ pairs share vector 0 targeted directly at
        // `primary_home`, avoiding foreign-CPU preemption and cross-CPU IPIs.
        registrations.push(
            Registration::with_event(primary_irq.home(), primary_irq.source(), event.clone())
                .ok_or_else(|| { NVME_IRQ_STAGE.store(4, Ordering::Release); Error::Resources })?,
        );

        let vector_count = routes.len();
        self.registrations = registrations;
        if let Err(err) = self.device.enable_interrupts(IrqRoutes::from_vec(routes)) {
            if NVME_IRQ_STAGE.load(Ordering::Acquire) == 0 {
                NVME_IRQ_STAGE.store(14, Ordering::Release);
            }
            self.registrations.clear();
            return Err(err);
        }
        crate::nvme_device::record_apst_deepest_ps(self.device.apst_deepest_ps());
        crate::nvme_device::record_queue_telemetry(self.device.io_queue_count(), vector_count);
        self.interrupts_armed = true;
        NVME_IRQ_STAGE.store(100 + primary_irq.home() as u64, Ordering::Release);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: NVME-IRQ ROUTE-READY home={} intid={} vectors={} queues={} source=enabled",
            primary_irq.home(),
            primary_irq.id(),
            vector_count,
            self.device.io_queue_count(),
        ));
        Ok(())
    }
}

impl BlockDevice for NativeNvmeBlock {
    fn geometry(&self) -> Geometry {
        self.device.geometry()
    }
    fn queue_depth(&self) -> usize {
        self.device.queue_depth()
    }
    fn read_queue_depth(&self) -> usize {
        self.device.read_queue_depth()
    }
    fn max_transfer_sectors(&self) -> u32 {
        self.device.max_transfer_sectors()
    }
    fn supports_flush(&self) -> bool {
        self.device.supports_flush()
    }
    fn supports_fua(&self) -> bool {
        self.device.supports_fua()
    }
    fn supports_direct_read(&self) -> bool {
        !self.failed && self.device.supports_direct_read()
    }
    fn set_io_class(&mut self, class: aluminos_block::IoClass) {
        self.device.set_io_class(class);
    }
    fn begin_submit_batch(&mut self) {
        self.device.begin_submit_batch();
    }
    fn commit_submissions(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        if let Err(e) = self.device.commit_submissions() {
            self.failed = true;
            return Err(e);
        }
        Ok(())
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_read(sector, sectors)
    }
    fn try_read_into(&mut self, sector: u64, dst: aluminos_block::DmaPageSpan) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_read_into(sector, dst)
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_write(sector, data)
    }
    fn try_write_buffer(&mut self, sector: u64, data: aluminos_block::ReadBuffer) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_write_buffer(sector, data)
    }
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_write_fua(sector, data)
    }
    fn try_flush(&mut self) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.try_flush()
    }
    fn poll(&mut self) -> Result<Option<Completion>, Error> {
        if self.failed {
            return Err(Error::Device);
        }
        self.device.poll()
    }
    fn activate_interrupts(&mut self) -> Result<(), Error> {
        let result = self.arm_interrupts();
        if let Err(err) = result {
            if err != Error::Unsupported {
                self.failed = true;
            }
        }
        result
    }
    fn prepare_wait(&mut self) -> Result<bool, Error> {
        if self.failed {
            return Err(Error::Device);
        }
        let result = self.device.prepare_wait();
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}
