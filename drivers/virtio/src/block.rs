//! Modern virtio1.2 block I/O, bounded nonoverlapping multi-sector requests in flight.
//! VERSION_1 permits readable header/data and writable data/status to share
//! descriptors; legacy framing is deliberately unsupported. Every drop/fault
//! retains transport and DMA through the existing quarantined queue owners.
extern crate alloc;
use alloc::vec::Vec;
// Bounded payload per queue slot; large filesystem reads need not become
// a serial chain of 64 KiB device round trips. Size-class slots (4x1 MiB +
// up to 28x64 KiB) lift queue depth to 32 while keeping DMA ~11.5 MiB.
const MAX_SECTORS: u32 = 2048;
const MAX_QUEUE: u16 = 64;
const MAX_SLOTS: usize = (MAX_QUEUE / 2) as usize;
pub fn maximum_queue_bytes() -> Result<usize, Error> {
    Ok(Layout::profile(DeviceKind::Block.pci_id(), 0, MAX_QUEUE)?.bytes)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ReadPhase {
    Allocate = 1,
    Allocated = 2,
    Submitted = 3,
    Completed = 4,
    Copied = 5,
}
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
    vq_ffi::{VqJob, VqReply, check},
};
use aluminos_block::{BlockDevice, Completion, Error as BlockError, Geometry, SECTOR_BYTES};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Read = 0,
    Write = 1,
    Flush = 4,
}
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    queue: SplitQueue<T::Memory, 64>,
    geometry: Geometry,
    generation: u8,
    readback: [Vec<u8>; MAX_SLOTS],
    io_class: aluminos_block::IoClass,
    interrupts: bool,
}
impl<T: crate::InterruptSetup> Driver<T> {
    /// Bootstrap-only: publish the queue and configuration vector while the
    /// authenticated PCI function remains masked, then activate its route.
    pub fn enable_interrupts(&mut self, route: &T::Route) -> Result<(), BlockError> {
        let result = (|| {
            if self.transport.failed() || self.interrupts {
                return Err(Error::Status);
            }
            self.healthy()?;
            let vector = self.transport.prepare_interrupts(route)?;
            self.transport.route_interrupts(vector)?;
            self.transport.activate_interrupts()?;
            self.interrupts = true;
            Ok(())
        })();
        result.map_err(|_| self.fault())
    }
}
impl<T: Transport> Driver<T> {
    pub fn initialize(backend: T, reset_attempts: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover_device(backend, DeviceKind::Block)?;
        let result = (|| {
            transport.initialize(reset_attempts)?;
            let generation = transport.generation()?;
            let low = transport.device_read(0, Width::U32)?;
            let high = transport.device_read(4, Width::U32)?;
            let sectors = low | (high << 32);
            if sectors == 0 || generation != transport.generation()? {
                return Err(Error::Config);
            }
            let queue = transport.queue(0)?;
            transport.finish()?;
            Ok((
                queue,
                Geometry {
                    sectors,
                    read_only: transport.negotiated_low() & (1 << 5) != 0,
                },
                generation,
            ))
        })();
        match result {
            Ok((queue, geometry, generation)) => Ok(Self {
                transport,
                queue,
                geometry,
                generation,
                readback: core::array::from_fn(|_| Vec::new()),
                io_class: aluminos_block::IoClass::Demand,
                interrupts: false,
            }),
            Err(error) => {
                transport.fail();
                Err(error)
            }
        }
    }
    fn fault(&mut self) -> BlockError {
        self.transport.fail();
        BlockError::Device
    }
    /// Arm completion notifications and recheck the used ring without taking
    /// ownership of a completion. The caller must also recheck its routed IRQ
    /// epoch before parking and retain a device-health deadline.
    /// No route means no permission to park (reported as Unsupported).
    pub fn prepare_wait(&mut self) -> Result<bool, BlockError> {
        if !self.interrupts {
            return Err(BlockError::Unsupported);
        }
        let result = (|| {
            self.healthy()?;
            self.queue.arm_notifications()
        })();
        result.map_err(|_| self.fault())
    }
    fn healthy(&mut self) -> Result<(), Error> {
        self.transport.health(self.generation)
    }
    fn submit(
        &mut self,
        sector: u64,
        data: Option<&[u8]>,
        operation: Operation,
        bytes: usize,
    ) -> Result<(), BlockError> {
        if self.transport.failed() {
            return Err(BlockError::Device);
        }
        let bytes32 = u32::try_from(bytes).map_err(|_| BlockError::Bounds)?;
        // Allocation must remain retryable. A successful job reserves its
        // publication, so reserve CPU storage before asking for a descriptor.
        let mut readback = Vec::new();
        if operation == Operation::Read && bytes <= MAX_SECTORS as usize * SECTOR_BYTES {
            self.transport
                .observe_block_read(ReadPhase::Allocate, sector, bytes);
            readback
                .try_reserve_exact(bytes)
                .map_err(|_| BlockError::Resources)?;
            self.transport
                .observe_block_read(ReadPhase::Allocated, sector, bytes);
        }
        let selection = self.transport.job(VqJob {
            code: operation as u32,
            bytes: bytes32,
            sector,
            capacity: self.geometry.sectors,
            background: self.io_class != aluminos_block::IoClass::Demand,
            ..Default::default()
        });
        if selection.status == 12 {
            return Err(BlockError::ReadOnly);
        }
        if let Err(e) = check(selection.status) {
            return Err(match e {
                Error::Busy => BlockError::Busy,
                Error::Bounds => BlockError::Bounds,
                Error::Unsupported => BlockError::Unsupported,
                _ => self.fault(),
            });
        }
        let request = selection.request;
        let head = request.head as u16;
        let tail = request.tail as u16;
        let result = (|| {
            self.healthy()?;
            for (offset, value) in [
                (0, operation as u64),
                (4, 0),
                (8, sector as u32 as u64),
                (12, sector >> 32),
            ] {
                self.queue.write_buffer(head, offset, Width::U32, value)?;
            }
            if let Some(data) = data {
                self.queue.write_payload(head, 16, data)?;
            }
            self.queue.write_buffer(
                tail,
                selection.status_offset as usize,
                Width::U32,
                u32::MAX.into(),
            )?;
            self.queue.post(request)?;
            self.transport.kick(0, &mut self.queue)
        })();
        if result.is_err() {
            return Err(self.fault());
        }
        if operation == Operation::Read {
            self.transport
                .observe_block_read(ReadPhase::Submitted, sector, bytes);
        }
        self.readback[head as usize / 2] = readback;
        Ok(())
    }
    /// Bounded bootstrap compatibility helper. Native asynchronous consumers use
    /// try_* +poll. A deadline expiry quarantines outstanding DMA permanently;
    /// it never treats timeout as cancellation or releases the queue.
    pub fn wait_completion(&mut self, attempts: usize) -> Result<Completion, BlockError> {
        if attempts == 0 || self.queue.outstanding() == 0 {
            return Err(BlockError::Bounds);
        }
        for _ in 0..attempts {
            if let Some(done) = self.poll()? {
                return Ok(done);
            }
            core::hint::spin_loop();
        }
        self.fault();
        Err(BlockError::Timeout)
    }
}
impl<T: Transport> BlockDevice for Driver<T> {
    fn geometry(&self) -> Geometry {
        self.geometry
    }
    fn queue_depth(&self) -> usize {
        self.queue.layout().size as usize / 2
    }
    fn max_transfer_sectors(&self) -> u32 {
        MAX_SECTORS
    }
    fn set_io_class(&mut self, class: aluminos_block::IoClass) {
        self.io_class = class;
    }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), BlockError> {
        self.submit(
            sector,
            None,
            Operation::Read,
            (sectors as usize)
                .checked_mul(SECTOR_BYTES)
                .ok_or(BlockError::Bounds)?,
        )
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), BlockError> {
        self.submit(sector, Some(data), Operation::Write, data.len())
    }
    fn supports_flush(&self) -> bool {
        self.transport.negotiated_low() & (1 << 9) != 0
    }
    fn try_flush(&mut self) -> Result<(), BlockError> {
        self.submit(0, None, Operation::Flush, 0)
    }
    fn poll(&mut self) -> Result<Option<Completion>, BlockError> {
        if self.transport.failed() {
            return Err(BlockError::Device);
        }
        let result = (|| {
            let Some((used, ticket)) = self.queue.pop()? else {
                if self.transport.reply(VqReply::default())?.health {
                    self.healthy()?;
                }
                return Ok(None);
            };
            self.healthy()?;
            let tail = used.id + 1;
            // Only a complete, aligned status word can be sampled. DerpL
            // checks the exact used length before accepting the low byte.
            let status = match used.len.checked_sub(1) {
                Some(at) if at % 4 == 0 => {
                    self.queue.read_buffer(tail, at as usize, Width::U32)? as u32
                }
                _ => u32::MAX,
            };
            let done = self.transport.reply(VqReply {
                ticket,
                status,
                ..Default::default()
            })?;
            let sector = done.sector;
            let bytes = done.bytes as usize;
            let completion = match done.code {
                4 => Completion::Flush,
                1 => Completion::Write {
                    sector,
                    sectors: done.bytes / SECTOR_BYTES as u32,
                },
                0 => {
                    self.transport
                        .observe_block_read(ReadPhase::Completed, sector, bytes);
                    let mut data = core::mem::take(&mut self.readback[usize::from(used.id / 2)]);
                    data.resize(bytes, 0);
                    self.queue.read_payload(tail, 0, &mut data)?;
                    self.transport
                        .observe_block_read(ReadPhase::Copied, sector, bytes);
                    Completion::Read {
                        sector,
                        data: data.into(),
                    }
                }
                _ => return Err(Error::Queue),
            };
            Ok(Some(completion))
        })();
        match result {
            Ok(done) => Ok(done),
            Err(_) => Err(self.fault()),
        }
    }
}
