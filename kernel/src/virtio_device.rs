//! Shared native virtio PCI/DMA transport. ADR0046: retain genuine owners forever.
//! Protocol drivers reuse this single unsafe adapter; no raw DMA authority escapes.
use aluminos_virtio::{Error, Width};

fn queue_bounds(offset: usize, width: Width, length: usize) -> Result<(), Error> {
    if width == Width::U8
        || offset % width.bytes() != 0
        || offset
            .checked_add(width.bytes())
            .is_none_or(|end| end > length)
    {
        return Err(Error::Bounds);
    }
    Ok(())
}
fn scalar_fits(width: Width, value: u64) -> Result<(), Error> {
    if value
        > match width {
            Width::U8 => u8::MAX as u64,
            Width::U16 => u16::MAX as u64,
            Width::U32 => u32::MAX as u64,
        }
    {
        return Err(Error::Bounds);
    }
    Ok(())
}
// U32 fields are protocol-owned before access; neither half is an atomic U32
// synchronization variable. Validate the whole scalar before touching either half.
pub(crate) fn queue_read(
    offset: usize,
    width: Width,
    length: usize,
    mut read: impl FnMut(usize) -> Result<u16, Error>,
) -> Result<u64, Error> {
    queue_bounds(offset, width, length)?;
    let low = u64::from(read(offset)?);
    if width == Width::U32 {
        Ok(low | (u64::from(read(offset + 2)?) << 16))
    } else {
        Ok(low)
    }
}
pub(crate) fn queue_write(
    offset: usize,
    width: Width,
    length: usize,
    value: u64,
    mut write: impl FnMut(usize, u16) -> Result<(), Error>,
) -> Result<(), Error> {
    queue_bounds(offset, width, length)?;
    scalar_fits(width, value)?;
    write(offset, value as u16)?;
    if width == Width::U32 {
        write(offset + 2, (value >> 16) as u16)?;
    }
    Ok(())
}

// Reject live MSI/MSI-X before any memory decode or queue initialization.
// Numeric capability walking is bounded; it grants no configuration authority.
pub(crate) fn interrupts_disabled(
    mut read: impl FnMut(usize, Width) -> Result<u64, Error>,
) -> Result<(), Error> {
    if read(6, Width::U16)? & 0x10 == 0 {
        return Ok(());
    }
    let mut next = usize::try_from(read(0x34, Width::U8)?).map_err(|_| Error::Bounds)?;
    let mut seen = [false; 256];
    while next != 0 {
        if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
            return Err(Error::Capability);
        }
        seen[next] = true;
        let kind = read(next, Width::U8)?;
        if kind == 5 && read(next + 2, Width::U16)? & 1 != 0
            || kind == 0x11 && {
                let control = read(next + 2, Width::U16)?;
                (control & 0x8000) != 0 && (control & 0x4000) == 0
            }
        {
            return Err(Error::Status);
        }
        next = usize::try_from(read(next + 1, Width::U8)?).map_err(|_| Error::Bounds)?;
    }
    Ok(())
}

#[cfg(not(test))]
pub(crate) use native::{Backend, Mask, prepare};
#[cfg(not(test))]
mod native {
    extern crate alloc;
    use self::alloc::{boxed::Box, sync::Arc};
    use super::*;
    use crate::{
        acpi_host::{BootstrapHost, RuntimeDevice},
        boot_launch::Verified,
        dma::{DeviceBuffer, Direction, Domain},
        frame_owner::Frames,
        pci_device::{Bar, Device},
    };
    use aluminos_acpi::{
        host::{Host, InterruptState, MemoryWidth, Width as ConfigWidth},
        pci::Interpreter,
    };
    use aluminos_virtio::{QueueMemory, Transport, queue::Layout};
    use core::mem::ManuallyDrop;

    pub(crate) struct Mask {
        host: &'static BootstrapHost,
        state: Option<InterruptState>,
    }
    impl Mask {
        pub(crate) fn new(host: &'static BootstrapHost) -> Self {
            Self {
                host,
                state: Some(host.disable_interrupts()),
            }
        }
    }
    impl Drop for Mask {
        fn drop(&mut self) {
            if let Some(state) = self.state.take() {
                self.host.restore_interrupts(state);
            }
        }
    }
    pub(crate) struct Backend {
        host: &'static BootstrapHost,
        device: &'static Device<'static>,
        domain: &'static Domain<'static, 'static>,
        frames: &'static Frames,
        translated_buffer: Option<DeviceBuffer<'static,'static,'static,'static>>,
        bars: [Option<ManuallyDrop<Bar<'static>>>; 6],
        runtime: Option<Arc<RuntimeDevice>>,
        pub(crate) block_fault: Option<crate::block_fault::Kind>,

            image_map_profile: Option<(u64,u64,usize)>,
        msix: Option<crate::pci_device::MsixLayout>,
    }
    impl Backend {
        pub(crate) fn device(&self) -> &'static Device<'static> {
            self.device
        }
        pub(crate) fn service_source(&self) -> Result<crate::arch::irq_boot::ServiceSource, Error> {
            crate::arch::irq_boot::service_source(self.domain).map_err(|_|Error::Backend)
        }
        pub(crate) fn enable_service_msi(&self, route: &crate::arch::irq_boot::ServiceRoute) -> Result<(), Error> {
            self.device.enable_service_msi(route.message).map_err(|_| Error::Backend)
        }
        /// Enable PCIe MSI-X with Function Mask (`0x4000`) and all table vectors
        /// masked for devices whose firmware requires MSI-X mode during early
        /// boot (e.g. Intel BZ Wi-Fi). Live delivery begins only after
        /// `program_msix_vector0` programs vector 0 and clears Function Mask.
        pub(crate) fn enable_masked_msix(&mut self) -> Result<u16, Error> {
            if self.runtime().is_some() || self.msix.is_some()
                || crate::arch::runtime::current_cpu_index() != Some(0) {
                return Err(Error::Backend);
            }
            let _mask = Mask::new(self.host);
            let layout = self.device.prepare_msix().map_err(|_| Error::Backend)?;
            for index in 0..layout.entries {
                let offset = layout.table_offset + u64::from(index) * 16 + 12;
                self.bar_write(layout.table_bar, offset, Width::U32, 1)?;
                if self.bar_read(layout.table_bar, offset, Width::U32)? != 1 {
                    return Err(Error::Config);
                }
            }
            let entries = layout.entries;
            self.msix = Some(layout);
            Ok(entries)
        }
        /// Program and unmask MSI-X table entry 0 and clear Function Mask on a
        /// device previously prepared with `enable_masked_msix`.
        pub(crate) fn program_msix_vector0(
            &mut self,
            route: &crate::arch::irq_boot::ServiceRoute,
        ) -> Result<(), Error> {
            if self.runtime().is_some() || crate::arch::runtime::current_cpu_index() != Some(0) {
                return Err(Error::Backend);
            }
            let layout = self.msix.take().ok_or(Error::Config)?;
            if layout.entries == 0 {
                return Err(Error::Config);
            }
            let _mask = Mask::new(self.host);
            let bar = layout.table_bar;
            let base = layout.table_offset;
            self.bar_write(bar, base + 12, Width::U32, 1)?;
            if self.bar_read(bar, base + 12, Width::U32)? != 1 {
                return Err(Error::Config);
            }
            for (offset, value) in [
                (0u64, route.message.address as u32),
                (4, (route.message.address >> 32) as u32),
                (8, route.message.data),
            ] {
                self.bar_write(bar, base + offset, Width::U32, u64::from(value))?;
                if self.bar_read(bar, base + offset, Width::U32)? != u64::from(value) {
                    return Err(Error::Config);
                }
            }
            self.bar_write(bar, base + 12, Width::U32, 0)?;
            if self.bar_read(bar, base + 12, Width::U32)? != 0 {
                return Err(Error::Config);
            }
            self.device.activate_msix(&layout).map_err(|_| Error::Backend)
        }
        /// Shared PCI/DMA allocation for protocol drivers with non-virtio rings.
        /// Publication retains the pages permanently, including on driver failure.
        pub(crate) fn allocate_dma(&mut self, bytes:usize) -> Result<DeviceBuffer<'static,'static,'static,'static>,Error> {
            if self.runtime().is_some() || bytes==0 {return Err(Error::Backend);}
            let _mask=Mask::new(self.host);
            if let Some(buffer) = self.translated_buffer.take() {
                return if bytes <= buffer.len() { Ok(buffer) } else { Err(Error::Bounds) };
            }
            let pages=bytes.checked_add(4095).ok_or(Error::Bounds)?/4096;
            let pages=self.frames.allocate(pages as u64,1).map_err(|_|Error::Backend)?;
            let mut buffer=self.domain.map_owned(pages,Direction::Bidirectional,u64::MAX).map_err(|_|Error::Backend)?;
            buffer.as_bytes_mut().fill(0);
            Ok(buffer.publish())
        }
        // Only NativeNet requests this after exclusive transport preparation.
        pub(crate) fn runtime_candidate(&mut self) -> Result<Arc<RuntimeDevice>, Error> {
            if self.runtime.is_some() { return Err(Error::Backend); }
            let lease = self.device.runtime_candidate().map_err(|_| Error::Backend)?;
            self.runtime = Some(lease.clone());
            Ok(lease)
        }
        fn runtime(&self) -> Option<&RuntimeDevice> {
            self.runtime.as_deref().filter(|r| !r.boot())
        }
    }
    fn memory_width(width: Width) -> MemoryWidth {
        match width { Width::U8 => MemoryWidth::U8, Width::U16 => MemoryWidth::U16,
            Width::U32 => MemoryWidth::U32 }
    }
    pub(crate) struct Memory {
        buffer:ManuallyDrop<DeviceBuffer<'static,'static,'static,'static>>,
        observer: Option<crate::block_fault::Observer>,
    }

    /// The sole boot thread must own the passed Device. All borrowed backing
    /// authorities are permanently retained; IRQ masking is performed here.
    /// Errors retain Device/Domain and every published allocation. This function
    /// prepares transport only; each caller must complete its core negotiation.
    pub(crate) fn prepare(
        host: &'static BootstrapHost,
        device: Device<'static>,
        frames: &'static Frames,
        interpreter: &'static Interpreter<'static>,
        launch: &Verified,
    ) -> Result<Backend, Error> {
        if !device.belongs_to(host) {
            return Err(Error::Backend);
        }
        let _mask = Mask::new(host);
        let device: &'static Device<'static> = Box::leak(Box::new(device));
        let direct = || -> Result<&'static Domain<'static,'static>, Error> {
            let platform = launch.platform(interpreter).map_err(|_| Error::Backend)?;
            let domain = Domain::admit(device, platform).map_err(|_| Error::Backend)?;
            Ok(Box::leak(Box::new(domain)))
        };
        let (domain, translated_buffer) = if interpreter.dma_tables().map_err(|_|Error::Backend)?.dmar.is_some()
            {
            let (domain, buffer) = Domain::admit_dmar(host, device, frames, interpreter).map_err(|_|Error::Backend)?;
            (domain, Some(buffer))
        } else { (direct()?, None) };
        // Missing BARs remain absent. A required BAR that failed native admission
        // causes core capability discovery to fail; no numeric mapping is made.
        let bars =
            core::array::from_fn(|index| device.bar(index as u8).ok().map(ManuallyDrop::new));
        let mut backend = Backend {
            host,
            device,
            domain,
            frames,
            bars,
            translated_buffer,
            runtime: None,
            block_fault: None,

            image_map_profile:None,
            msix: None,
        };
        interrupts_disabled(|o, w| backend.config_read(o, w))?;
        device.enable_memory().map_err(|_| Error::Backend)?;
        Ok(backend)
    }

    // SAFETY: Domain maps the original retained heap Image under authenticated
    // active tables and this Backend's exact requester. ImageBacking retains
    // the Image and permanent domain, and publishes via the architecture's
    // coherent DMA barrier. There is no alternate pixel writer or DMA alias.
    unsafe impl aluminos_virtio::gpu::SurfaceTransport for Backend {
        fn record_command(&mut self, scanout_flush: bool) {
            crate::browser_idle::gpu_submit();
            if scanout_flush {
                crate::browser_idle::page_flip();
            }
        }
        fn flush_stamp(&self) -> Option<u64> {
            if crate::browser_diagnostics::BrowserProfile::InputLatency.selected() { Some(self.host.now_ns()) } else { None }
        }
        fn record_flush(&mut self, stamp: u64, resource: u32, rect: aluminos_virtio::gpu::Rect) {
            // Report mapping only after the flush fences, so this diagnostic
            // does not add serial output before the measured host endpoint.

            if let Some((begin,end,entries))=self.image_map_profile.take() {
                crate::browser_guest::latency_record(format_args!("input-latency stage=dma-image-map begin-ns={begin} end-ns={end} entries={entries} resource={resource}"));
            }

            crate::browser_guest::latency_record(format_args!("input-latency stage=flush-issued ns={stamp} resource={resource} rect={},{},{},{}",rect.x,rect.y,rect.width,rect.height));
        }
        type Backing = crate::dma::ImageBacking<'static, 'static, 'static>;
        fn map_image(&mut self, image: aluminos_scene::Image) -> Result<Self::Backing, Error> {
            let _mask = Mask::new(self.host);

            let begin=self.flush_stamp();
            let result=self.domain.map_image(self.host, image).map_err(|_| Error::Backend);

            if let Some(begin)=begin { self.image_map_profile=result.as_ref().ok().map(|backing|
                (begin,self.host.now_ns(),aluminos_virtio::gpu::Backing::entries(backing).len())); }
            result
        }
    }

    impl aluminos_virtio::InterruptSetup for Backend {
        type Route = crate::arch::irq_boot::ServiceRoute;
        fn prepare_interrupts(&mut self, route: &Self::Route) -> Result<u16, Error> {
            if self.runtime().is_some() || self.msix.is_some()
                || crate::arch::runtime::current_cpu_index() != Some(0) {
                return Err(Error::Backend);
            }
            let layout = self.device.prepare_msix().map_err(|_| Error::Backend)?;
            let bar = layout.table_bar;
            let base = layout.table_offset;
            // Every entry is masked, including unused stale entries. Existing
            // bounded BAR access supplies volatile operations and ISA barriers.
            for index in 0..layout.entries {
                let offset = base + u64::from(index) * 16 + 12;
                self.bar_write(bar, offset, Width::U32, 1)?;
                if self.bar_read(bar, offset, Width::U32)? != 1 { return Err(Error::Config); }
            }
            for (offset, value) in [(0, route.message.address as u32),
                (4, (route.message.address >> 32) as u32), (8, route.message.data)] {
                self.bar_write(bar, base + offset, Width::U32, u64::from(value))?;
                if self.bar_read(bar, base + offset, Width::U32)? != u64::from(value) { return Err(Error::Config); }
            }
            self.msix = Some(layout);
            Ok(0)
        }
        fn activate_interrupts(&mut self) -> Result<(), Error> {
            if self.runtime().is_some() || crate::arch::runtime::current_cpu_index() != Some(0) {
                return Err(Error::Backend);
            }
            let layout = self.msix.take().ok_or(Error::Status)?;
            self.bar_write(layout.table_bar, layout.table_offset + 12, Width::U32, 0)?;
            if self.bar_read(layout.table_bar, layout.table_offset + 12, Width::U32)? != 0 { return Err(Error::Config); }
            self.device.activate_msix(&layout).map_err(|_| Error::Backend)
        }
    }
    // SAFETY: actual owners are leaked permanently before this private adapter
    // is built. Bars are exclusive native handles, Domain authenticates Device,
    // and core exclusively controls configuration/queues. All allocation is IRQ
    // masked on the sole boot thread. No raw address confers authority here.
    unsafe impl Transport for Backend {
        fn requires_access_platform(&self) -> bool {
            matches!(self.domain.evidence().topology, aluminos_acpi::dma::Topology::IntelTranslationDisabled | aluminos_acpi::dma::Topology::IntelSecondLevel)
        }
        fn observe_block_read(&self, phase:aluminos_virtio::block::ReadPhase, sector:u64, bytes:usize) {
            // Fixed ring, no allocation/serial output. Small metadata reads
            // cannot flood out the payload observations between snapshots.
            if bytes>=64*1024 { crate::ux_trace::record(self.host.now_ns(),87,phase as u64,sector,bytes as u64); }
        }
        type Memory = Memory;
        fn config_read(&mut self, offset: usize, width: Width) -> Result<u64, Error> {
            if self.runtime().is_some() { return Err(Error::Backend); }
            let width = match width {
                Width::U8 => ConfigWidth::U8,
                Width::U16 => ConfigWidth::U16,
                Width::U32 => ConfigWidth::U32,
            };
            self.device
                .config_read(offset, width)
                .map(u64::from)
                .map_err(|_| Error::Backend)
        }
        fn bar_len(&self, bar: u8) -> Option<u64> {
            self.bars.get(usize::from(bar))?.as_ref().map(|b| b.len())
        }
        fn bar_read(&mut self, bar: u8, offset: u64, width: Width) -> Result<u64, Error> {
            if let Some(runtime) = self.runtime() {
                return runtime.access(bar, offset, memory_width(width), None).map_err(|_| Error::Backend);
            }
            let bar = self
                .bars
                .get_mut(usize::from(bar))
                .and_then(Option::as_mut)
                .ok_or(Error::Bounds)?;
            let offset = usize::try_from(offset).map_err(|_| Error::Bounds)?;
            match width {
                Width::U8 => bar.read8(offset).map(u64::from),
                Width::U16 => bar.read16(offset).map(u64::from),
                Width::U32 => bar.read32(offset).map(u64::from),
            }
            .map_err(|_| Error::Backend)
        }
        fn bar_write(
            &mut self,
            bar: u8,
            offset: u64,
            width: Width,
            value: u64,
        ) -> Result<(), Error> {
            scalar_fits(width, value)?;
            if let Some(runtime) = self.runtime() {
                return runtime.access(bar, offset, memory_width(width), Some(value))
                    .map(|_| ()).map_err(|_| Error::Backend);
            }
            let bar = self
                .bars
                .get_mut(usize::from(bar))
                .and_then(Option::as_mut)
                .ok_or(Error::Bounds)?;
            let offset = usize::try_from(offset).map_err(|_| Error::Bounds)?;
            match width {
                Width::U8 => bar.write8(offset, value as u8),
                Width::U16 => bar.write16(offset, value as u16),
                Width::U32 => bar.write32(offset, value as u32),
            }
            .map_err(|_| Error::Backend)
        }
        fn allocate(&mut self, layout: Layout) -> Result<Memory, Error> {
            if self.runtime().is_some() { return Err(Error::Backend); }
            if Layout::with_size_classes(
                layout.size,
                layout.large_count,
                layout.stride,
                layout.small_stride,
            )? != layout
            {
                return Err(Error::Bounds);
            }
            let buffer = Memory {buffer:ManuallyDrop::new(self.allocate_dma(layout.bytes)?),
                observer: self.block_fault.map(|kind| crate::block_fault::Observer::new(layout, kind)),
            };
            if buffer.address() % 16 != 0
                || buffer.len() < layout.bytes
                || buffer.address().checked_add(layout.bytes as u64).is_none()
            {
                return Err(Error::Bounds);
            }
            Ok(buffer)
        }
        fn enable_dma(&mut self) -> Result<(), Error> {
            if self.runtime().is_some() { return Err(Error::Backend); }
            self.domain.enable_bus_master().map_err(|_| Error::Backend)
        }
    }
    // SAFETY: exclusively owned native published DeviceBuffer retains actual
    // Pages forever. Only bounded volatile accesses occur, under core protocol
    // ownership; U32 used fields are read only after observed used.idx + acquire.
    // No reclaim, raw pointers, byte references or fabricated DMA addresses.
    unsafe impl QueueMemory for Memory {
        fn len(&self) -> usize {
            self.buffer.len()
        }
        fn address(&self) -> u64 {
            self.buffer.address().get()
        }
        fn read(&mut self, offset: usize, width: Width) -> Result<u64, Error> {
            let actual=queue_read(offset, width, self.len(), |o| {
                // SAFETY: core owns/observes this field per split-ring protocol;
                // whole scalar bounds/alignment were checked before either half.
                unsafe { self.buffer.read_u16(o) }.map_err(|_| Error::Backend)
            })?;
            if let Some(observer) = &mut self.observer {
                crate::arch::dma::acquire();
                return Ok(observer.after_acquire(offset, width, actual));
            }
            Ok(actual)
        }
        fn write(&mut self, offset: usize, width: Width, value: u64) -> Result<(), Error> {
            queue_write(offset, width, self.len(), value, |o, v| {
                // SAFETY: core exclusively owns this field until its publication
                // sequence; whole scalar bounds/alignment checked before writing.
                unsafe { self.buffer.write_u16(o, v) }.map_err(|_| Error::Backend)
            })
        }
        fn read_payload(&mut self,offset:usize,output:&mut [u8])->Result<(),Error>{
            // SAFETY: SplitQueue admits only completed/non-live payload ranges;
            // no storage reference escapes, and output is separately owned.
            unsafe{self.buffer.read_owned_payload(offset,output)}.map_err(|_|Error::Backend)
        }
        fn write_payload(&mut self,offset:usize,input:&[u8])->Result<(),Error>{
            // SAFETY: SplitQueue rejects live ranges before this bounded copy.
            unsafe{self.buffer.write_owned_payload(offset,input)}.map_err(|_|Error::Backend)
        }
        fn fill_payload(&mut self,offset:usize,length:usize,value:u32)->Result<(),Error>{
            // SAFETY: same exclusive unpublished payload contract.
            unsafe{self.buffer.fill_owned_payload(offset,length,value)}.map_err(|_|Error::Backend)
        }
        fn publish(&mut self) {
            crate::arch::dma::publish();
        }
        fn acquire(&mut self) {
            crate::arch::dma::acquire();
        }
        fn before_doorbell(&mut self) {
            self.buffer.before_doorbell();
        }
        fn notification_barrier(&mut self) {
            // Existing full hardware barrier: ARM DSB SY / x86 MFENCE.
            // Neither a new MMIO access nor an escape of device authority.
            self.buffer.before_doorbell();
        }
    }
}
