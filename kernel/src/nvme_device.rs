//! NVMe uses the shared PCI owner and coherent DMA domain. These platform
//! DMA pages are reclaimed only after the core proves controller quiescence.
use core::mem::ManuallyDrop;
use aluminos_acpi::host::Host;
use aluminos_nvme::{Error, Result, controller::{Bus, Controller, DMA_BYTES}};
use aluminos_virtio::{Transport, Width};
use crate::{acpi_host::BootstrapHost, dma::DeviceBuffer, virtio_device::{Backend, Mask}};

pub(crate) struct NativeBus {
    host: &'static BootstrapHost,
    backend: Backend,
    memory: ManuallyDrop<DeviceBuffer<'static,'static,'static,'static>>,
    bar_bytes: u64,
    route: Option<crate::arch::irq_boot::ServiceRoute>,
}
impl Drop for NativeBus {
    fn drop(&mut self) {
        let _mask=Mask::new(self.host);
        let bytes=self.memory.len();
        // SAFETY: this private bus is constructed only as the owned argument
        // to Controller::initialize. Controller drops it only after accepted
        // CC.EN=0 and observed CSTS.RDY=0 (or an earlier successful fence).
        // On failed reset it forgets the entire bus instead, retaining pages,
        // BAR mappings and IRQ authority. No raw DMA address escapes the core.
        drop(unsafe {ManuallyDrop::take(&mut self.memory).reclaim_quiesced()});
        crate::application_runtime::diagnostic(format_args!("NVMe DMA released bytes={bytes}"));
    }
}
impl aluminos_nvme::controller::InterruptBus for NativeBus {
    type Route=crate::arch::irq_boot::ServiceRoute;
    fn enable_interrupts(&mut self, route: Self::Route) -> Result<()> {
        use aluminos_virtio::InterruptSetup;
        if self.route.is_some() {return Err(Error::Busy);}
        // Retain authority before the first fallible table/config mutation.
        self.route=Some(route);
        let vector=self.backend.prepare_interrupts(self.route.as_ref().unwrap()).map_err(|_|{
            crate::nvme_block::record_bus_stage(11);
            Error::Controller
        })?;
        if vector!=0 {
            crate::nvme_block::record_bus_stage(12);
            return Err(Error::Unsupported);
        }
        self.backend.activate_interrupts().map_err(|_|{
            crate::nvme_block::record_bus_stage(13);
            Error::Controller
        })
    }
}
use core::sync::atomic::{AtomicI8, AtomicU64, Ordering};
static READ_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);
static APST_DEEPEST_PS: AtomicI8 = AtomicI8::new(-1);

pub(crate) fn apst_deepest_ps() -> Option<u8> {
    let v = APST_DEEPEST_PS.load(Ordering::Acquire);
    (v >= 0).then_some(v as u8)
}

pub(crate) fn record_apst_deepest_ps(ps: Option<u8>) {
    APST_DEEPEST_PS.store(ps.map_or(-1, |ps| ps as i8), Ordering::Release);
}

pub(crate) fn io_bytes() -> aluminos_native_services::IoBytes {
    aluminos_native_services::IoBytes {
        read: READ_BYTES.load(Ordering::Relaxed),
        written: WRITTEN_BYTES.load(Ordering::Relaxed),
    }
}

pub(crate) fn describe_io(out: &mut impl core::fmt::Write) -> core::fmt::Result {
    let bytes = io_bytes();
    writeln!(out, "nvme completed-read-bytes={} completed-written-bytes={}",
        bytes.read, bytes.written)
}

impl Bus for NativeBus {
    fn completed_transfer(&mut self, operation: aluminos_nvme::controller::Operation, bytes: usize) {
        use aluminos_nvme::controller::Operation;
        let counter = match operation {
            Operation::Read => &READ_BYTES,
            Operation::Write => &WRITTEN_BYTES,
            Operation::Flush => return,
        };
        counter.fetch_add(bytes as u64, Ordering::Relaxed);
    }
    fn dma_base(&self) -> u64 { self.memory.address().get() }
    fn dma_bytes(&self) -> usize { self.memory.len() }
    fn bar_bytes(&self) -> u64 { self.bar_bytes }
    fn read_reg(&mut self, offset: usize) -> Result<u32> {
        self.backend.bar_read(0,offset as u64,Width::U32).map(|v|v as u32).map_err(|_|Error::Controller)
    }
    fn write_reg(&mut self, offset: usize, value: u32) -> Result<()> {
        self.backend.bar_write(0,offset as u64,Width::U32,u64::from(value)).map_err(|_|Error::Controller)
    }
    fn read_word(&mut self, offset: usize) -> Result<u32> {
        // SAFETY: the NVMe core observes a checked, aligned CQ phase word and
        // acquires/validates the full receipt before accessing payload bytes.
        unsafe { self.memory.read_u32(offset) }.map_err(|_|Error::Bounds)
    }
    fn read_bytes(&mut self, offset: usize, output: &mut [u8]) -> Result<()> {
        // SAFETY: the core has acquired the completion before reading its CQE,
        // Identify result or exclusively owned read payload. Lengths are whole
        // dwords and the allocation checks the entire range.
        unsafe { self.memory.read_owned_payload(offset,output) }.map_err(|_|Error::Bounds)
    }
    fn write_bytes(&mut self, offset: usize, input: &[u8]) -> Result<()> {
        // SAFETY: setup follows a proven reset; subsequent writes address only
        // CPU-owned SQ entries or payload slots until the doorbell publication.
        unsafe { self.memory.write_owned_payload(offset,input) }.map_err(|_|Error::Bounds)
    }
    fn acquire(&mut self) { crate::arch::dma::acquire(); }
    fn publish(&mut self) { self.memory.before_doorbell(); }
    fn now_ns(&self) -> u64 { self.host.now_ns() }
}

/// The caller first obtains an exclusive `claim_nvme` PCI capability, which
/// stops firmware DMA before BAR sizing. No raw physical address is accepted.
pub(crate) struct NativeNvme {
    pub(crate) controller: Controller<NativeBus>,
    pub(crate) namespaces: alloc::vec::Vec<aluminos_nvme::identify::Namespace>,
    host: &'static BootstrapHost,
    source: Option<crate::arch::irq_boot::ServiceSource>,
}
impl NativeNvme {
    pub(crate) fn into_parts(
        self,
    ) -> (
        Controller<NativeBus>,
        &'static BootstrapHost,
        Option<crate::arch::irq_boot::ServiceSource>,
    ) {
        (self.controller, self.host, self.source)
    }
    pub(crate) fn prepare_irq(&mut self) -> Result<crate::arch::smp::ServiceIrq> {
        let _mask=Mask::new(self.host);
        let source=self.source.take().ok_or(Error::Controller)?;
        let route=crate::arch::irq_boot::add_service_irq(self.host,source).map_err(|_|Error::Controller)?;
        let irq=route.notification;
        if self.controller.pending_io()!=0 {return Err(Error::Busy);}
        self.controller.cancel_all()?;
        self.controller.enable_interrupts(route)?;
        self.controller.restart_io()?;
        APST_DEEPEST_PS.store(self.controller.apst_deepest_ps().map_or(-1, |ps| ps as i8), Ordering::Release);
        for ns in &self.namespaces {
            if self.controller.namespace_info(ns.id())?!=*ns {return Err(Error::Controller);}
        }
        Ok(irq)
    }
}
pub(crate) fn initialize(host: &'static BootstrapHost, mut backend: Backend, console: &mut impl core::fmt::Write) -> Result<NativeNvme> {
    let _mask=Mask::new(host);
    let source=Some(backend.service_source().map_err(|_|Error::Controller)?);
    let bar_bytes=backend.bar_len(0).ok_or(Error::Unsupported)?;
    let memory=ManuallyDrop::new(backend.allocate_dma(DMA_BYTES).map_err(|_|Error::Resources)?);
    backend.enable_dma().map_err(|_|Error::Controller)?;
    let mut controller=Controller::initialize(NativeBus{host,backend,memory,bar_bytes,route:None})?;
    writeln!(console, "AluminOS: NVMe admin queue ready").ok();
    let info=controller.configure_io()?;
    APST_DEEPEST_PS.store(controller.apst_deepest_ps().map_or(-1, |ps| ps as i8), Ordering::Release);
    if let Some(ps) = controller.apst_deepest_ps() {
        writeln!(console, "AluminOS: NVMe I/O queue ready apst=enabled deepest-ps={ps} states={}", info.power_state_count).ok();
    } else {
        writeln!(console, "AluminOS: NVMe I/O queue ready apst=off states={}", info.power_state_count).ok();
    }
    let mut namespaces=alloc::vec::Vec::new();
    let mut cursor=0;
    loop {
        let page=controller.active_namespaces(cursor)?;
        if namespaces.len().saturating_add(page.ids().len()) as u64>u64::from(info.namespace_count) {
            return Err(Error::Completion);
        }
        namespaces.try_reserve(page.ids().len()).map_err(|_|Error::Resources)?;
        for &id in page.ids() {namespaces.push(controller.namespace_info(id)?);}
        match page.next_after() {Some(next)=>cursor=next,None=>break}
    }
    Ok(NativeNvme{controller,namespaces,host,source})
}
