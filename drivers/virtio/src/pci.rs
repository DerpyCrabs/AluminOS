//! Virtio 1.2 §§3.1, 4.1. Modern-only PCI capability discovery and initialization.
use crate::{Error, Transport, Width};
use core::mem::ManuallyDrop;

use crate::queue::{Layout, SplitQueue};
use crate::vq_ffi::{self as vq, VqCommand, VqDone, VqIo, VqJob, VqReply, VqSelection};

const DISCOVER: u32 = 1;
const INITIALIZE: u32 = 2;
const SIZE: u32 = 3;
const CONFIGURE: u32 = 4;
const FINISH: u32 = 5;
const NOTIFY: u32 = 6;
const RESET: u32 = 7;
const FAIL: u32 = 8;
const ROUTE: u32 = 9;
const STATUS: u32 = 10;
const GENERATION: u32 = 11;
const ISR: u32 = 12;
const CONFIG: u32 = 13;
const CLEAR_DISPLAY: u32 = 14;
const HEALTH: u32 = 15;
const INPUT_CONFIG: u32 = 16;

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
    pub(crate) fn pci_id(self) -> u32 {
        match self {
            Self::Input => 0x1052,
            Self::Network => 0x1041,
            Self::Gpu => 0x1050,
            Self::Sound => 0x1059,
            Self::Block => 0x1042,
        }
    }
}
/// No direct access to the retained backend is exposed while hardware is live.
/// Every drop, including partial initialization, intentionally quarantines it.
pub struct Modern<T: Transport> {
    backend: Option<ManuallyDrop<T>>,
    id: u64,
    failed_at: Option<(u8, u64)>,
    kind: DeviceKind,
    negotiated_low: u32,
}
impl<T: crate::InterruptSetup> Modern<T> {
    pub(crate) fn prepare_interrupts(&mut self, route: &T::Route) -> Result<u16, Error> {
        self.bus().prepare_interrupts(route)
    }
    pub(crate) fn activate_interrupts(&mut self) -> Result<(), Error> {
        self.bus().activate_interrupts()
    }
}
impl<T: Transport> Modern<T> {
    pub(crate) fn observe_block_read(
        &self,
        phase: crate::block::ReadPhase,
        sector: u64,
        bytes: usize,
    ) {
        self.backend
            .as_ref()
            .unwrap()
            .observe_block_read(phase, sector, bytes);
    }
    pub fn discover(backend: T) -> Result<Self, Error> {
        Self::discover_device(backend, DeviceKind::Input)
    }
    /// Modern-only discovery with the exact profile's minimum device config.
    pub fn discover_device(backend: T, kind: DeviceKind) -> Result<Self, Error> {
        let backend = Some(ManuallyDrop::new(backend));
        let id = vq::vq_device_open(kind.pci_id());
        if id == 0 {
            return Err(Error::Busy);
        }
        let mut device = Self {
            backend,
            id,
            kind,
            negotiated_low: 0,
            failed_at: None,
        };
        device.command(DISCOVER, 0, 0)?;
        Ok(device)
    }

    fn bus(&mut self) -> &mut T {
        self.backend.as_mut().unwrap()
    }

    fn action(&mut self, io: VqIo, barrier: &mut impl FnMut()) -> Result<u64, Error> {
        let width = || match io.width {
            1 => Ok(Width::U8),
            2 => Ok(Width::U16),
            4 => Ok(Width::U32),
            _ => Err(Error::Bounds),
        };
        let bar = io.bar as u8;
        match io.action {
            1 => self.bus().config_read(io.offset as usize, width()?),
            2 => self.bus().bar_len(bar).ok_or(Error::Capability),
            3 => self.bus().bar_read(bar, io.offset, width()?),
            4 => self
                .bus()
                .bar_write(bar, io.offset, width()?, io.value)
                .map(|_| 0),
            5 => self.bus().enable_dma().map(|_| 0),
            6 => {
                barrier();
                Ok(0)
            }
            _ => Err(Error::Backend),
        }
    }

    fn drive(
        &mut self,
        op: u32,
        index: u32,
        arg: u64,
        mut barrier: impl FnMut(),
    ) -> Result<u64, Error> {
        let translated = op == INITIALIZE && self.bus().requires_access_platform();
        let mut io = vq::vq_command(
            self.id,
            VqCommand {
                op,
                index,
                arg,
                translated,
            },
        );
        while io.action != 0 {
            if op == FAIL && io.action == 3 {
                self.failed_at = Some((io.bar as u8, io.offset));
            }
            let value = self.action(io, &mut barrier);
            io = vq::vq_answer(self.id, io.seq, value.is_ok(), value.unwrap_or_default());
            value?;
        }
        vq::check(io.status)?;
        Ok(io.value)
    }

    fn command(&mut self, op: u32, index: u32, arg: u64) -> Result<u64, Error> {
        self.drive(op, index, arg, || {})
    }

    pub fn reset(&mut self, attempts: usize) -> Result<(), Error> {
        self.command(RESET, 0, attempts as u64)?;
        self.failed_at = None;
        self.negotiated_low = 0;
        Ok(())
    }
    pub fn status(&mut self) -> Result<u8, Error> {
        Ok(self.command(STATUS, 0, 0)? as u8)
    }
    pub(crate) fn failed(&self) -> bool {
        self.failed_at.is_some()
    }
    pub fn fail(&mut self) {
        let _ = self.command(FAIL, 0, 0);
    }
    pub fn initialize(&mut self, reset_attempts: usize) -> Result<(), Error> {
        self.negotiated_low = self.command(INITIALIZE, 0, reset_attempts as u64)? as u32;
        Ok(())
    }
    pub(crate) fn negotiated_low(&self) -> u32 {
        self.negotiated_low
    }
    pub fn allocate(&mut self, layout: Layout) -> Result<T::Memory, Error> {
        self.bus().allocate(layout)
    }
    pub fn queue_size(&mut self, index: u16, limit: u16) -> Result<u16, Error> {
        Ok(self.command(SIZE, index.into(), limit.into())? as u16)
    }
    pub(crate) fn queue<const N: usize>(
        &mut self,
        index: u16,
    ) -> Result<SplitQueue<T::Memory, N>, Error> {
        let size = self.queue_size(index, u16::try_from(N).map_err(|_| Error::Queue)?)?;
        let profile = self.kind.pci_id();
        let layout = Layout::profile(profile, index, size)?;
        let mut q = SplitQueue::new(self.allocate(layout)?, layout)?;
        for head in 0..size {
            let request = vq::vq_initial(profile, index.into(), head.into());
            if request.op == 0 {
                break;
            }
            q.post(request)?;
        }
        self.drive(CONFIGURE, index.into(), q.handle(), || q.before_doorbell())?;
        Ok(q)
    }
    pub fn finish(&mut self) -> Result<(), Error> {
        self.command(FINISH, 0, 0).map(|_| ())
    }
    pub(crate) fn route_interrupts(&mut self, vector: u16) -> Result<(), Error> {
        self.command(ROUTE, 0, vector.into()).map(|_| ())
    }
    /// The binding owns the checked MMIO offset. Callers must order DMA first.
    pub fn notify(&mut self, queue: u16, offset: u64) -> Result<(), Error> {
        self.command(NOTIFY, queue.into(), offset).map(|_| ())
    }
    pub(crate) fn kick<const N: usize>(
        &mut self,
        index: u32,
        q: &mut SplitQueue<T::Memory, N>,
    ) -> Result<(), Error> {
        self.drive(NOTIFY, index, 0, || q.before_doorbell())
            .map(|_| ())
    }
    pub(crate) fn health(&mut self, generation: u8) -> Result<(), Error> {
        self.command(HEALTH, 0, generation.into()).map(|_| ())
    }
    pub(crate) fn job(&mut self, job: VqJob) -> VqSelection {
        vq::vq_job(self.id, job)
    }
    pub(crate) fn pop<const N: usize>(
        &mut self,
        index: u32,
        q: &mut SplitQueue<T::Memory, N>,
    ) -> Result<Option<(crate::queue::Completion, VqReply)>, Error> {
        let Some((completion, ticket)) = q.pop()? else {
            self.reply(VqReply {
                index,
                ..Default::default()
            })?;
            return Ok(None);
        };
        Ok(Some((
            completion,
            VqReply {
                index,
                ticket,
                ..Default::default()
            },
        )))
    }
    pub(crate) fn reap<const N: usize>(
        &mut self,
        q: &mut SplitQueue<T::Memory, N>,
        budget: usize,
    ) -> Result<usize, Error> {
        let mut count = 0;
        for _ in 0..budget.min(usize::from(q.layout().size)) {
            let Some((_, reply)) = self.pop(1, q)? else {
                break;
            };
            self.reply(reply)?;
            count += 1;
        }
        Ok(count)
    }
    pub(crate) fn reply(&mut self, reply: VqReply) -> Result<VqDone, Error> {
        let done = vq::vq_reply(self.id, reply);
        vq::check(done.status)?;
        Ok(done)
    }
    pub(crate) fn deferred(&self) -> bool {
        vq::vq_deferred(self.id)
    }
    pub fn read_isr(&mut self) -> Result<u8, Error> {
        Ok(self.command(ISR, 0, 0)? as u8)
    }
    pub fn generation(&mut self) -> Result<u8, Error> {
        Ok(self.command(GENERATION, 0, 0)? as u8)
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
        let size = self.command(INPUT_CONFIG, select.into(), subselect.into())? as usize;
        out.fill(0);
        for (i, byte) in out[..size].iter_mut().enumerate() {
            *byte = vq::vq_input_byte(self.id, i) as u8;
        }
        Ok(size)
    }
    pub fn device_read(&mut self, offset: u64, width: Width) -> Result<u64, Error> {
        self.command(CONFIG, width.bytes() as u32, offset)
    }
    pub(crate) fn clear_gpu_display_event(&mut self) -> Result<(), Error> {
        self.command(CLEAR_DISPLAY, 0, 0).map(|_| ())
    }
    /// # Safety
    /// A successful reset on THIS instance must remain in effect. Do not restore
    /// bus mastering/queues until all its memory has been reclaimed or retained.
    pub unsafe fn into_backend_quiesced(mut self) -> T {
        ManuallyDrop::into_inner(self.backend.take().unwrap())
    }
}

impl<T: Transport> Drop for Modern<T> {
    fn drop(&mut self) {
        if vq::check(vq::vq_device_close(self.id)) == Err(Error::Busy) && self.backend.is_some() {
            // A successful reset retires the bound rings. Keep the DMA owners
            // quarantined even then, and leave FAILED visible after a fault.
            let failed = self.failed_at;
            if self.reset(64).is_ok() {
                vq::vq_device_close(self.id);
                if let Some((bar, offset)) = failed {
                    let _ = self.bus().bar_write(bar, offset, Width::U8, 128);
                }
            } else if failed.is_some() {
                self.fail();
            }
        }
    }
}

impl<T: crate::gpu::SurfaceTransport> Modern<T> {
    pub(crate) fn record_command(&mut self, scanout_flush: bool) {
        self.bus().record_command(scanout_flush);
    }
    pub(crate) fn flush_stamp(&self) -> Option<u64> {
        self.backend.as_ref().unwrap().flush_stamp()
    }
    pub(crate) fn record_flush(&mut self, stamp: u64, resource: u32, rect: crate::gpu::Rect) {
        self.bus().record_flush(stamp, resource, rect);
    }
    pub(crate) fn map_image(&mut self, image: aluminos_scene::Image) -> Result<T::Backing, Error> {
        if self.kind != DeviceKind::Gpu {
            return Err(Error::Status);
        }
        self.health(0)?;
        self.bus().map_image(image)
    }
}

#[test]
fn teardown_recycles_every_binding_and_keeps_dma_quarantined() {
    use crate::model::model;

    for _ in 0..2 {
        let mut live = Vec::new();
        for _ in 0..64 {
            let (backend, state) = model();
            let mut device = Modern::discover(backend).unwrap();
            device.initialize(4).unwrap();
            let queue = device.queue::<8>(0).unwrap();
            device.finish().unwrap();
            live.push((device, queue, state));
        }
        for (live_index, (mut device, queue, state)) in live.into_iter().enumerate() {
            let id = queue.handle();
            if live_index % 2 == 0 {
                device.fail();
            }
            drop(device);
            assert_ne!(vq::vq_state(id).status, 0);
            drop(queue);
            let state = state.borrow();
            assert!(!state.queues[0].enabled);
            assert!(!state.regions[0].1.borrow().dropped);
            assert!(!state.backend_dropped);
        }
    }
    let layout = Layout::new(4, 8).unwrap();
    let (mut backend, _) = model();
    for _ in 0..65 {
        let queue = SplitQueue::<_, 4>::new(backend.allocate(layout).unwrap(), layout).unwrap();
        let id = queue.handle();
        drop(queue);
        assert_ne!(vq::vq_state(id).status, 0);
    }
}
