//! NVMe uses the shared PCI owner and coherent DMA domain. These platform
//! DMA pages are reclaimed only after the core proves controller quiescence.
use alloc::vec::Vec;
use core::mem::ManuallyDrop;
use aluminos_acpi::host::Host;
use aluminos_nvme::{Error, Result, controller::{Bus, Controller, DMA_BYTES, MAX_IO_QUEUES}};
use aluminos_virtio::{Transport, Width};
use crate::{acpi_host::BootstrapHost, dma::DeviceBuffer, virtio_device::{Backend, Mask}};

/// Owned MSI-X route set transferred into `NativeBus` before activating MSI-X.
/// Retained for the lifetime of the bus (and leaked on failed reset).
pub(crate) struct IrqRoutes(Vec<crate::arch::irq_boot::ServiceRoute>);

impl IrqRoutes {
    pub(crate) fn single(route: crate::arch::irq_boot::ServiceRoute) -> Self {
        let mut routes = Vec::new();
        routes.push(route);
        Self(routes)
    }

    pub(crate) fn from_vec(routes: Vec<crate::arch::irq_boot::ServiceRoute>) -> Self {
        Self(routes)
    }
}

#[derive(Clone, Copy, Debug)]
struct MsixTableInfo {
    table_bar: u8,
    table_offset: u64,
    entries: u16,
}

/// Read-only inspection of the PCI MSI-X capability (0x11) via bounded
/// `Transport::config_read` / `bar_len`. Confers no new authority.
fn read_msix_table_info(backend: &mut Backend) -> Option<MsixTableInfo> {
    let status = backend.config_read(6, Width::U16).ok()?;
    if status & 0x10 == 0 {
        return None;
    }
    let mut next = usize::try_from(backend.config_read(0x34, Width::U8).ok()?).ok()?;
    let mut seen = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return None;
        }
        seen[next] = true;
        let kind = backend.config_read(next, Width::U8).ok()?;
        if kind == 0x11 {
            if next > 0xf4 {
                return None;
            }
            let control = backend.config_read(next + 2, Width::U16).ok()?;
            let entries = ((control & 0x7ff) + 1) as u16;
            let table = backend.config_read(next + 4, Width::U32).ok()? as u32;
            let table_bar = (table & 7) as u8;
            let table_offset = u64::from(table & !7);
            let bar_len = backend.bar_len(table_bar)?;
            let table_end = table_offset.checked_add(u64::from(entries) * 16)?;
            if table_end > bar_len {
                return None;
            }
            return Some(MsixTableInfo { table_bar, table_offset, entries });
        }
        next = usize::try_from(backend.config_read(next + 1, Width::U8).ok()?).ok()?;
    }
    None
}

pub(crate) struct NativeBus {
    host: &'static BootstrapHost,
    backend: Backend,
    memory: ManuallyDrop<DeviceBuffer<'static,'static,'static,'static>>,
    bar_bytes: u64,
    msix_table: Option<MsixTableInfo>,
    routes: Vec<crate::arch::irq_boot::ServiceRoute>,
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
    type Route = IrqRoutes;
    fn enable_interrupts(&mut self, routes: Self::Route) -> Result<()> {
        use aluminos_virtio::InterruptSetup;
        if !self.routes.is_empty() { return Err(Error::Busy); }
        if routes.0.is_empty() { return Err(Error::Bounds); }
        // Retain authority for every vector before the first fallible table/config mutation.
        self.routes = routes.0;
        let vector = self.backend.prepare_interrupts(&self.routes[0]).map_err(|_| {
            crate::nvme_block::record_bus_stage(11);
            Error::Controller
        })?;
        if vector != 0 {
            crate::nvme_block::record_bus_stage(12);
            return Err(Error::Unsupported);
        }
        if self.routes.len() > 1 {
            let Some(info) = self.msix_table else {
                crate::nvme_block::record_bus_stage(15);
                return Err(Error::Unsupported);
            };
            if self.routes.len() > usize::from(info.entries) {
                crate::nvme_block::record_bus_stage(15);
                return Err(Error::Bounds);
            }
            // Program and unmask MSI-X vectors 1..N while Function Mask is still asserted.
            for (index, route) in self.routes.iter().enumerate().skip(1) {
                let entry = info.table_offset + (index as u64) * 16;
                for (offset, value) in [
                    (0u64, route.message.address as u32),
                    (4u64, (route.message.address >> 32) as u32),
                    (8u64, route.message.data),
                ] {
                    self.backend.bar_write(info.table_bar, entry + offset, Width::U32, u64::from(value))
                        .map_err(|_| { crate::nvme_block::record_bus_stage(15); Error::Controller })?;
                    if self.backend.bar_read(info.table_bar, entry + offset, Width::U32)
                        .map_err(|_| { crate::nvme_block::record_bus_stage(15); Error::Controller })?
                        != u64::from(value)
                    {
                        crate::nvme_block::record_bus_stage(15);
                        return Err(Error::Controller);
                    }
                }
                self.backend.bar_write(info.table_bar, entry + 12, Width::U32, 0)
                    .map_err(|_| { crate::nvme_block::record_bus_stage(16); Error::Controller })?;
                if self.backend.bar_read(info.table_bar, entry + 12, Width::U32)
                    .map_err(|_| { crate::nvme_block::record_bus_stage(16); Error::Controller })?
                    != 0
                {
                    crate::nvme_block::record_bus_stage(16);
                    return Err(Error::Controller);
                }
            }
        }
        self.backend.activate_interrupts().map_err(|_| {
            crate::nvme_block::record_bus_stage(13);
            Error::Controller
        })
    }
}
use core::sync::atomic::{AtomicI8, AtomicU64, AtomicUsize, Ordering};
static READ_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);
static APST_DEEPEST_PS: AtomicI8 = AtomicI8::new(-1);
static IO_QUEUE_COUNT: AtomicUsize = AtomicUsize::new(0);
static IRQ_VECTOR_COUNT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn apst_deepest_ps() -> Option<u8> {
    let v = APST_DEEPEST_PS.load(Ordering::Acquire);
    (v >= 0).then_some(v as u8)
}

pub(crate) fn record_apst_deepest_ps(ps: Option<u8>) {
    APST_DEEPEST_PS.store(ps.map_or(-1, |ps| ps as i8), Ordering::Release);
}

pub(crate) fn record_queue_telemetry(io_queues: usize, irq_vectors: usize) {
    IO_QUEUE_COUNT.store(io_queues, Ordering::Release);
    IRQ_VECTOR_COUNT.store(irq_vectors, Ordering::Release);
}

#[allow(dead_code)]
pub(crate) fn io_queue_count() -> usize {
    IO_QUEUE_COUNT.load(Ordering::Acquire)
}

#[allow(dead_code)]
pub(crate) fn irq_vector_count() -> usize {
    IRQ_VECTOR_COUNT.load(Ordering::Acquire)
}

pub(crate) fn io_bytes() -> aluminos_native_services::IoBytes {
    aluminos_native_services::IoBytes {
        read: READ_BYTES.load(Ordering::Relaxed),
        written: WRITTEN_BYTES.load(Ordering::Relaxed),
    }
}

pub(crate) fn describe_io(out: &mut impl core::fmt::Write) -> core::fmt::Result {
    let bytes = io_bytes();
    writeln!(
        out,
        "nvme completed-read-bytes={} completed-written-bytes={} io-queues={} irq-vectors={}",
        bytes.read,
        bytes.written,
        IO_QUEUE_COUNT.load(Ordering::Acquire),
        IRQ_VECTOR_COUNT.load(Ordering::Acquire),
    )
}

/// Allocate `extra_count` additional per-CPU MSI-X routes via the architecture
/// IRQ service and register each with `event`. Returns `None` if multi-vector
/// routing is unsupported or any registration fails so the caller cleanly falls
/// back to vector 0 alone.
#[allow(dead_code)]
pub(crate) fn prepare_extra_irqs(
    host: &'static BootstrapHost,
    primary_home: usize,
    extra_count: usize,
    event: &alloc::sync::Arc<crate::completion_event::Event>,
) -> Option<(Vec<crate::arch::irq_boot::ServiceRoute>, Vec<crate::completion_event::Registration>)> {
    let routes = crate::arch::irq_boot::prepare_extra_service_irqs(host, primary_home, extra_count)?;
    let mut regs = Vec::new();
    regs.try_reserve_exact(routes.len()).ok()?;
    for route in &routes {
        let irq = route.notification;
        let reg = crate::completion_event::Registration::with_event(
            irq.home(),
            irq.source(),
            event.clone(),
        )?;
        regs.push(reg);
    }
    Some((routes, regs))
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
    fn desired_io_queues(&self) -> usize {
        let cpus = crate::arch::runtime::cpu_count().max(1);
        let msix_cap = self.msix_table.map_or(1, |info| usize::from(info.entries)).max(1);
        cpus.min(msix_cap).clamp(1, MAX_IO_QUEUES)
    }
    fn interrupt_vectors(&self) -> u16 {
        self.routes.len().min(usize::from(u16::MAX)) as u16
    }
    fn msix_table_entries(&self) -> u16 {
        self.msix_table.map_or(0, |info| info.entries)
    }
    fn supports_direct_prp(&self) -> bool {
        self.memory.supports_direct_dma()
    }
    fn translate_direct_page(&self, phys_addr: u64) -> Result<u64> {
        self.memory
            .translate_direct_dma(phys_addr, aluminos_nvme::controller::PAGE as u64)
            .map_err(|_| Error::Bounds)
    }
    fn translate_direct_contiguous(&self, phys_addr: u64, bytes: usize) -> Result<u64> {
        self.memory
            .translate_direct_dma(phys_addr, bytes as u64)
            .map_err(|_| Error::Bounds)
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
    pub(crate) namespaces: Vec<aluminos_nvme::identify::Namespace>,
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
        self.controller.enable_interrupts(IrqRoutes::single(route))?;
        self.controller.restart_io()?;
        APST_DEEPEST_PS.store(self.controller.apst_deepest_ps().map_or(-1, |ps| ps as i8), Ordering::Release);
        record_queue_telemetry(self.controller.io_queue_count(), 1);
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
    let msix_table=read_msix_table_info(&mut backend);
    let memory=ManuallyDrop::new(backend.allocate_dma(DMA_BYTES).map_err(|_|Error::Resources)?);
    backend.enable_dma().map_err(|_|Error::Controller)?;
    let mut controller=Controller::initialize(NativeBus{host,backend,memory,bar_bytes,msix_table,routes:Vec::new()})?;
    writeln!(console, "AluminOS: NVMe admin queue ready").ok();
    let info=controller.configure_io()?;
    let queues = controller.io_queue_count();
    APST_DEEPEST_PS.store(controller.apst_deepest_ps().map_or(-1, |ps| ps as i8), Ordering::Release);
    record_queue_telemetry(queues, 0);
    if let Some(ps) = controller.apst_deepest_ps() {
        writeln!(console, "AluminOS: NVMe I/O queue ready apst=enabled deepest-ps={ps} states={} queues={queues}", info.power_state_count).ok();
    } else {
        writeln!(console, "AluminOS: NVMe I/O queue ready apst=off states={} queues={queues}", info.power_state_count).ok();
    }
    let mut namespaces=Vec::new();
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
