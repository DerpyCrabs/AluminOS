//! Virtio 1.2 §§3.1, 4.1. Modern-only PCI capability discovery and initialization.
use crate::{Error, Transport, Width};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    bar: u8,
    offset: u64,
    length: u64,
}
impl Region {
    fn check(self, offset: u64, width: Width) -> Result<u64, Error> {
        let absolute = self.offset.checked_add(offset).ok_or(Error::Bounds)?;
        if absolute % width.bytes() as u64 != 0
            || offset
                .checked_add(width.bytes() as u64)
                .is_none_or(|e| e > self.length)
        {
            return Err(Error::Bounds);
        }
        Ok(absolute)
    }
    fn read<T: Transport>(self, t: &mut T, o: u64, w: Width) -> Result<u64, Error> {
        t.bar_read(self.bar, self.check(o, w)?, w)
    }
    fn write<T: Transport>(self, t: &mut T, o: u64, w: Width, v: u64) -> Result<(), Error> {
        t.bar_write(self.bar, self.check(o, w)?, w, v)
    }
}
/// Closed device profiles keep feature and configuration requirements together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Input,
    Network,
    Gpu,
    Sound,
    Block,
}
impl DeviceKind {
    fn pci_id(self) -> u64 {
        match self {
            Self::Input => 0x1052,
            Self::Network => 0x1041,
            Self::Gpu => 0x1050,
            Self::Sound => 0x1059,
            Self::Block => 0x1042,
        }
    }
    fn config_len(self) -> u64 {
        match self {
            Self::Input => 136,
            Self::Network => 6,
            Self::Gpu => 16,
            Self::Sound => 12,
            Self::Block => 8,
        }
    }
    fn features_low(self) -> u64 {
        match self {
            Self::Input | Self::Gpu | Self::Sound | Self::Block => 0,
            Self::Network => 1 << 5,
        }
    }
}
/// No direct access to the retained backend is exposed while hardware is live.
/// Every drop, including partial initialization, intentionally quarantines it.
pub struct Modern<T: Transport> {
    backend: ManuallyDrop<T>,
    common: Region,
    notify: Region,
    isr: Region,
    device: Region,
    multiplier: u32,
    ready: bool,
    kind: DeviceKind,
    negotiated_low: u32,
}
impl<T: crate::InterruptSetup> Modern<T> {
    pub(crate) fn prepare_interrupts(&mut self, route: &T::Route) -> Result<u16, Error> {
        self.backend.prepare_interrupts(route)
    }
    pub(crate) fn activate_interrupts(&mut self) -> Result<(), Error> {
        self.backend.activate_interrupts()
    }
}
impl<T: Transport> Modern<T> {
    pub(crate) fn observe_block_read(&self, phase:crate::block::ReadPhase, sector:u64, bytes:usize) {
        self.backend.observe_block_read(phase,sector,bytes);
    }
    pub fn discover(backend: T) -> Result<Self, Error> {
        Self::discover_device(backend, DeviceKind::Input)
    }
    /// Modern-only discovery with the exact profile's minimum device config.
    pub fn discover_device(backend: T, kind: DeviceKind) -> Result<Self, Error> {
        let config_len = kind.config_len();
        let mut backend = ManuallyDrop::new(backend);
        if backend.config_read(0, Width::U16)? != 0x1af4
            || backend.config_read(2, Width::U16)? != kind.pci_id()
        {
            return Err(Error::Unsupported);
        }
        if backend.config_read(6, Width::U16)? & 0x10 == 0 {
            return Err(Error::Capability);
        }
        let mut next = backend.config_read(0x34, Width::U8)? as usize;
        let mut seen = [false; 256];
        let mut regions = [None; 4];
        let mut multiplier = 0;
        while next != 0 {
            if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
                return Err(Error::Capability);
            }
            seen[next] = true;
            let id = backend.config_read(next, Width::U8)?;
            let link = backend.config_read(next + 1, Width::U8)? as usize;
            if id == 9 {
                let length = backend.config_read(next + 2, Width::U8)? as usize;
                let kind = backend.config_read(next + 3, Width::U8)? as usize;
                if (1..=4).contains(&kind) {
                    if length < 16 || next + length > 256 || (kind == 2 && length < 20) {
                        return Err(Error::Capability);
                    }
                    let bar = backend.config_read(next + 4, Width::U8)? as u8;
                    let offset = backend.config_read(next + 8, Width::U32)?;
                    let length = backend.config_read(next + 12, Width::U32)?;
                    let limit = backend.bar_len(bar).ok_or(Error::Capability)?;
                    let min = [56, 2, 1, config_len][kind - 1];
                    let align = [4, 2, 1, 4][kind - 1];
                    if bar >= 6
                        || length < min
                        || offset % align != 0
                        || offset.checked_add(length).is_none_or(|e| e > limit)
                    {
                        return Err(Error::Capability);
                    }
                    let region = Region {
                        bar,
                        offset,
                        length,
                    };
                    // Use the first supported instance, as allowed by the PCI spec.
                    if regions[kind - 1].is_none() {
                        regions[kind - 1] = Some(region);
                        if kind == 2 {
                            multiplier = backend.config_read(next + 16, Width::U32)? as u32;
                            if multiplier != 0
                                && (multiplier % 2 != 0 || !multiplier.is_power_of_two())
                            {
                                return Err(Error::Capability);
                            }
                        }
                    }
                }
            }
            next = link;
        }
        let [Some(common), Some(notify), Some(isr), Some(device)] = regions else {
            return Err(Error::Capability);
        };
        for i in 0..4 {
            for j in i + 1..4 {
                let a = regions[i].unwrap();
                let b = regions[j].unwrap();
                if a.bar == b.bar
                    && a.offset < b.offset + b.length
                    && b.offset < a.offset + a.length
                {
                    return Err(Error::Capability);
                }
            }
        }
        Ok(Self {
            backend,
            common,
            notify,
            isr,
            device,
            multiplier,
            ready: false,
            kind,
            negotiated_low: 0,
        })
    }
    pub fn reset(&mut self, attempts: usize) -> Result<(), Error> {
        self.ready = false;
        self.common.write(&mut *self.backend, 20, Width::U8, 0)?;
        for _ in 0..attempts {
            if self.status()? == 0 {
                return Ok(());
            }
            core::hint::spin_loop();
        }
        Err(Error::ResetTimeout)
    }
    pub fn status(&mut self) -> Result<u8, Error> {
        Ok(self.common.read(&mut *self.backend, 20, Width::U8)? as u8)
    }
    fn set_status(&mut self, status: u8) -> Result<(), Error> {
        self.common
            .write(&mut *self.backend, 20, Width::U8, u64::from(status))
    }
    pub fn fail(&mut self) {
        self.ready = false;
        if let Ok(s) = self.status() {
            let _ = self.set_status(s | 128);
        }
    }
    /// Negotiate VERSION_1, required network MAC and offered block read-only
    /// capability. Require ACCESS_PLATFORM for translated queue addresses.
    /// A device requiring additional features must reject FEATURES_OK.
    pub fn initialize(&mut self, reset_attempts: usize) -> Result<(), Error> {
        self.reset(reset_attempts)?;
        self.set_status(1)?;
        self.set_status(3)?;
        self.common.write(&mut *self.backend, 0, Width::U32, 1)?;
        let high = 1 | (u64::from(self.backend.requires_access_platform()) << 1);
        if self.common.read(&mut *self.backend, 4, Width::U32)? & high != high {
            return Err(Error::Features);
        }
        let mut low = self.kind.features_low();
        if low != 0 || self.kind == DeviceKind::Block {
            self.common.write(&mut *self.backend, 0, Width::U32, 0)?;
            let offered=self.common.read(&mut *self.backend, 4, Width::U32)?;
            if self.kind == DeviceKind::Block { low |= offered & ((1 << 5) | (1 << 9)); }
            if self.kind == DeviceKind::Network { low |= offered & ((1 << 0) | (1 << 1)); }
            if offered & low != low {
                return Err(Error::Features);
            }
        }
        self.common.write(&mut *self.backend, 8, Width::U32, 0)?;
        self.common.write(&mut *self.backend, 12, Width::U32, low)?;
        self.common.write(&mut *self.backend, 8, Width::U32, 1)?;
        self.common.write(&mut *self.backend, 12, Width::U32, high)?;
        self.set_status(11)?;
        let s = self.status()?;
        if s != 11 {
            return Err(Error::Features);
        }
        self.negotiated_low = low as u32;
        // No MSI-X vector is installed; backend must leave MSI/MSI-X disabled.
        self.common
            .write(&mut *self.backend, 16, Width::U16, 0xffff)?;
        self.backend.enable_dma()?;
        Ok(())
    }
    pub(crate) fn negotiated_low(&self)->u32 { self.negotiated_low }
    pub fn allocate(&mut self, layout: crate::queue::Layout) -> Result<T::Memory, Error> {
        self.backend.allocate(layout)
    }
    pub fn queue_size(&mut self, index: u16, limit: u16) -> Result<u16, Error> {
        if self.ready || self.common.read(&mut *self.backend, 18, Width::U16)? <= u64::from(index) {
            return Err(Error::Queue);
        }
        self.common
            .write(&mut *self.backend, 22, Width::U16, u64::from(index))?;
        if self.common.read(&mut *self.backend, 28, Width::U16)? != 0 {
            return Err(Error::Queue);
        }
        let max = self.common.read(&mut *self.backend, 24, Width::U16)? as u16;
        let mut n = max.min(limit).min(32768);
        if n == 0 {
            return Err(Error::Queue);
        }
        // Driver may select a smaller power-of-two queue size.
        n = 1 << (15 - n.leading_zeros());
        Ok(n)
    }
    pub(crate) fn configure_queue(
        &mut self,
        index: u16,
        size: u16,
        addresses: (u64, u64, u64),
    ) -> Result<u64, Error> {
        if size == 0
            || !size.is_power_of_two()
            || self.queue_size(index, size)? != size
            || addresses.0 % 16 != 0
            || addresses.1 % 2 != 0
            || addresses.2 % 4 != 0
        {
            return Err(Error::Queue);
        }
        self.common
            .write(&mut *self.backend, 24, Width::U16, u64::from(size))?;
        self.common
            .write(&mut *self.backend, 26, Width::U16, 0xffff)?;
        for (offset, addr) in [(32, addresses.0), (40, addresses.1), (48, addresses.2)] {
            self.common
                .write(&mut *self.backend, offset, Width::U32, addr as u32 as u64)?;
            self.common
                .write(&mut *self.backend, offset + 4, Width::U32, addr >> 32)?;
        }
        let offset = self
            .common
            .read(&mut *self.backend, 30, Width::U16)?
            .checked_mul(u64::from(self.multiplier))
            .ok_or(Error::Bounds)?;
        self.notify.check(offset, Width::U16)?;
        self.common.write(&mut *self.backend, 28, Width::U16, 1)?;
        if self.common.read(&mut *self.backend, 28, Width::U16)? != 1 {
            return Err(Error::Queue);
        }
        Ok(offset)
    }
    pub fn finish(&mut self) -> Result<(), Error> {
        if self.status()? != 11 {
            return Err(Error::Status);
        }
        self.set_status(15)?;
        if self.status()? != 15 {
            return Err(Error::Status);
        }
        self.ready = true;
        Ok(())
    }
    /// Bind an input or network queue pair while PCI MSI-X is enabled and function
    /// masked. The bootstrap transport authenticates configuration access; this
    /// does not expose the backend or enable PCI interrupts. The caller retains
    /// the function mask until its table entry and interrupt consumer are ready.
    /// Virtio 1.2 §4.1.5.1.2 requires readback for every event assignment.
    pub(crate) fn route_pair_interrupts(&mut self, vector: u16) -> Result<(), Error> {
        if !matches!(self.kind,DeviceKind::Network|DeviceKind::Input) { return Err(Error::Status); }
        self.route_queue_interrupts(vector, 2)
    }
    pub(crate) fn route_block_interrupts(&mut self, vector: u16) -> Result<(), Error> {
        if self.kind != DeviceKind::Block { return Err(Error::Status); }
        self.route_queue_interrupts(vector, 1)
    }
    fn route_queue_interrupts(&mut self, vector: u16, queues: u16) -> Result<(), Error> {
        if !self.ready || self.status()? != 15 {
            return Err(Error::Status);
        }
        if self.backend.config_read(6, Width::U16)? & 0x10 == 0 {
            return Err(Error::Capability);
        }
        let mut next = self.backend.config_read(0x34, Width::U8)? as usize;
        let mut seen = [false; 256];
        let mut control = None;
        while next != 0 {
            if !(0x40..=0xfc).contains(&next) || next % 4 != 0 || seen[next] {
                return Err(Error::Capability);
            }
            seen[next] = true;
            let kind = self.backend.config_read(next, Width::U8)?;
            if kind == 0x11 {
                if next > 0xf4 || control.is_some() { return Err(Error::Capability); }
                control = Some(self.backend.config_read(next + 2, Width::U16)?);
            } else if kind == 5 && self.backend.config_read(next + 2, Width::U16)? & 1 != 0 {
                return Err(Error::Status);
            }
            next = self.backend.config_read(next + 1, Width::U8)? as usize;
        }
        let control = control.ok_or(Error::Capability)?;
        if control & 0xc000 != 0xc000 || u64::from(vector) > control & 0x7ff {
            return Err(Error::Capability);
        }
        // No partially replaced route: preflight all queues and config before
        // assigning any event. A failure thereafter must quarantine the driver.
        if self.common.read(&mut *self.backend, 16, Width::U16)? != 0xffff {
            return Err(Error::Status);
        }
        for queue in 0..queues {
            self.common.write(&mut *self.backend, 22, Width::U16, u64::from(queue))?;
            if self.common.read(&mut *self.backend, 28, Width::U16)? != 1
                || self.common.read(&mut *self.backend, 26, Width::U16)? != 0xffff {
                return Err(Error::Queue);
            }
        }
        for queue in 0..queues {
            self.common.write(&mut *self.backend, 22, Width::U16, u64::from(queue))?;
            self.common.write(&mut *self.backend, 26, Width::U16, u64::from(vector))?;
            if self.common.read(&mut *self.backend, 26, Width::U16)? != u64::from(vector) {
                return Err(Error::Queue);
            }
        }
        // A shared vector may report either queues or a configuration change.
        // Each class driver's generation check handles the latter as failure.
        self.common.write(&mut *self.backend, 16, Width::U16, u64::from(vector))?;
        if self.common.read(&mut *self.backend, 16, Width::U16)? != u64::from(vector) {
            return Err(Error::Config);
        }
        Ok(())
    }
    pub fn notify(&mut self, queue: u16, offset: u64) -> Result<(), Error> {
        if !self.ready {
            return Err(Error::Status);
        }
        self.notify
            .write(&mut *self.backend, offset, Width::U16, u64::from(queue))
    }
    /// Polling can acknowledge INTx status; this never registers an IRQ handler.
    pub fn read_isr(&mut self) -> Result<u8, Error> {
        Ok(self.isr.read(&mut *self.backend, 0, Width::U8)? as u8)
    }
    pub fn generation(&mut self) -> Result<u8, Error> {
        Ok(self.common.read(&mut *self.backend, 21, Width::U8)? as u8)
    }
    pub fn input_config(
        &mut self,
        select: u8,
        subselect: u8,
        out: &mut [u8; 128],
    ) -> Result<usize, Error> {
        if self.kind != DeviceKind::Input {
            return Err(Error::Unsupported);
        }
        for _ in 0..8 {
            let before = self.generation()?;
            self.device
                .write(&mut *self.backend, 0, Width::U8, u64::from(select))?;
            self.device
                .write(&mut *self.backend, 1, Width::U8, u64::from(subselect))?;
            let size = self.device.read(&mut *self.backend, 2, Width::U8)? as usize;
            if size > 128 {
                return Err(Error::Config);
            }
            out.fill(0);
            for (i, b) in out[..size].iter_mut().enumerate() {
                *b = self
                    .device
                    .read(&mut *self.backend, 8 + i as u64, Width::U8)? as u8;
            }
            if before == self.generation()? {
                return Ok(size);
            }
        }
        Err(Error::Config)
    }
    /// Bounded device-config scalar read; no raw BAR or backend escape.
    pub fn device_read(&mut self, offset: u64, width: Width) -> Result<u64, Error> {
        self.device.read(&mut *self.backend, offset, width)
    }
    /// GPU event acknowledgement (virtio 1.2 section 5.7.4).
    pub(crate) fn clear_gpu_display_event(&mut self) -> Result<(), Error> {
        if self.kind != DeviceKind::Gpu { return Err(Error::Unsupported); }
        self.device.write(&mut *self.backend, 4, Width::U32, 1)
    }
    /// # Safety
    /// A successful reset on THIS instance must remain in effect. Do not restore
    /// bus mastering/queues until all its memory has been reclaimed or retained.
    pub unsafe fn into_backend_quiesced(self) -> T {
        ManuallyDrop::into_inner(self.backend)
    }
}

impl<T: crate::gpu::SurfaceTransport> Modern<T> {
    pub(crate) fn record_command(&mut self, scanout_flush: bool) { self.backend.record_command(scanout_flush); }
    pub(crate) fn flush_stamp(&self) -> Option<u64> { self.backend.flush_stamp() }
    pub(crate) fn record_flush(&mut self, stamp: u64, resource: u32, rect: crate::gpu::Rect) {
        self.backend.record_flush(stamp, resource, rect);
    }
    pub(crate) fn map_image(&mut self, image: aluminos_scene::Image) -> Result<T::Backing, Error> {
        if self.kind != DeviceKind::Gpu || !self.ready || self.status()? != 15 {
            return Err(Error::Status);
        }
        self.backend.map_image(image)
    }
}
