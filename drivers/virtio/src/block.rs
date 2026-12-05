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
const SMALL_MAX_BYTES: usize = 64 * 1024;
const MAX_QUEUE: u16 = 64;
const MAX_SLOTS: usize = (MAX_QUEUE / 2) as usize;
const LARGE_SLOTS: usize = 4;
const DEMAND_RESERVED_LARGE: usize = 1;
fn queue_layout(size: u16) -> Result<Layout, Error> {
    let slots = size / 2;
    let large_slots = slots.min(LARGE_SLOTS as u16);
    Layout::with_size_classes(
        size,
        large_slots * 2,
        MAX_SECTORS as usize * SECTOR_BYTES + 16,
        SMALL_MAX_BYTES + 16,
    )
}
pub fn maximum_queue_bytes() -> Result<usize, Error> { Ok(queue_layout(MAX_QUEUE)?.bytes) }
const HEALTH_POLL_INTERVAL: u32 = 64;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
#[repr(u8)]
pub enum ReadPhase { Allocate=1, Allocated=2, Submitted=3, Completed=4, Copied=5 }
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
};
use aluminos_block::{BlockDevice, Completion, Error as BlockError, Geometry, SECTOR_BYTES};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation { Read, Write, Flush }
struct Pending {
    sector: u64,
    operation: Operation,
    bytes: usize,
    readback: Vec<u8>,
}
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    queue: SplitQueue<T::Memory, 64>,
    notify: u64,
    geometry: Geometry,
    generation: u8,
    pending: [Option<Pending>; MAX_SLOTS],
    io_class: aluminos_block::IoClass,
    failed: bool,
    empty_polls: u32,
    interrupts: bool,
}
impl<T: crate::InterruptSetup> Driver<T> {
    /// Bootstrap-only: publish the queue and configuration vector while the
    /// authenticated PCI function remains masked, then activate its route.
    pub fn enable_interrupts(&mut self, route: &T::Route) -> Result<(), BlockError> {
        let result = (|| {
            if self.failed || self.interrupts { return Err(Error::Status); }
            self.healthy()?;
            let vector = self.transport.prepare_interrupts(route)?;
            self.transport.route_block_interrupts(vector)?;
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
            let size = transport.queue_size(0, MAX_QUEUE)?;
            if size < 2 || !size.is_power_of_two() {
                return Err(Error::Queue);
            }
            let layout = queue_layout(size)?;
            let mut queue = SplitQueue::new(transport.allocate(layout)?, layout)?;
            queue.before_doorbell();
            let notify = transport.configure_queue(0, size, queue.addresses())?;
            transport.finish()?;
            Ok((
                queue,
                notify,
                Geometry {
                    sectors,
                    read_only: transport.negotiated_low() & (1 << 5) != 0,
                },
                generation,
            ))
        })();
        match result {
            Ok((queue, notify, geometry, generation)) => Ok(Self {
                transport,
                queue,
                notify,
                geometry,
                generation,
                pending: core::array::from_fn(|_| None),
                io_class: aluminos_block::IoClass::Demand,
                failed: false,
                empty_polls: 0,
                interrupts: false,
            }),
            Err(error) => {
                transport.fail();
                Err(error)
            }
        }
    }
    fn fault(&mut self) -> BlockError {
        self.failed = true;
        self.transport.fail();
        BlockError::Device
    }
    /// Arm completion notifications and recheck the used ring without taking
    /// ownership of a completion. The caller must also recheck its routed IRQ
    /// epoch before parking and retain a device-health deadline.
    /// No route means no permission to park (reported as Unsupported).
    pub fn prepare_wait(&mut self) -> Result<bool, BlockError> {
        if !self.interrupts { return Err(BlockError::Unsupported); }
        let result = (|| {
            self.healthy()?;
            self.queue.arm_notifications()
        })();
        result.map_err(|_| self.fault())
    }
    fn healthy(&mut self) -> Result<(), Error> {
        if self.failed
            || self.transport.status()? != 15
            || self.transport.generation()? != self.generation
        {
            return Err(Error::Status);
        }
        Ok(())
    }
    fn submit(&mut self, sector: u64, data: Option<&[u8]>, operation: Operation, bytes: usize) -> Result<(), BlockError> {
        if self.failed {
            return Err(BlockError::Device);
        }
        if operation != Operation::Flush && (bytes == 0 || bytes % SECTOR_BYTES != 0
            || bytes > MAX_SECTORS as usize * SECTOR_BYTES
            || sector.checked_add((bytes / SECTOR_BYTES) as u64).is_none_or(|end| end > self.geometry.sectors)) {
            return Err(BlockError::Bounds);
        }
        if data.is_some() && self.geometry.read_only {
            return Err(BlockError::ReadOnly);
        }
        if operation == Operation::Flush && !self.supports_flush() {
            return Err(BlockError::Unsupported);
        }
        if self.pending.iter().flatten().any(|p| {
            // VIRTIO_BLK_T_FLUSH covers completed writes prior to flush: reads
            // may proceed concurrently with a pending flush while writes and
            // additional flushes remain serialized around it.
            (operation == Operation::Flush && p.operation != Operation::Read)
                || (p.operation == Operation::Flush && operation != Operation::Read)
                || (operation != Operation::Flush && p.operation != Operation::Flush
                    && sector < p.sector + (p.bytes / SECTOR_BYTES) as u64
                    && p.sector < sector + (bytes / SECTOR_BYTES) as u64)
        }) { return Err(BlockError::Busy); }
        let slot = self.select_slot(bytes).ok_or(BlockError::Busy)?;
        let head = (slot * 2) as u16;
        let tail = head + 1;
        let mut readback = Vec::new();
        if operation == Operation::Read {
            self.transport.observe_block_read(ReadPhase::Allocate,sector,bytes);
            readback.try_reserve_exact(bytes).map_err(|_| BlockError::Resources)?;
            readback.resize(bytes, 0);
            self.transport.observe_block_read(ReadPhase::Allocated,sector,bytes);
        }
        let result = (|| {
            self.healthy()?;
            for (offset, value) in [
                (0, match operation { Operation::Read => 0, Operation::Write => 1, Operation::Flush => 4 }),
                (4, 0),
                (8, sector as u32 as u64),
                (12, sector >> 32),
            ] {
                self.queue.write_buffer(head, offset, Width::U32, value)?;
            }
            let (request_len, response_len) = if operation == Operation::Flush {
                self.queue.write_buffer(tail, 0, Width::U32, u32::MAX as u64)?;
                (16, 1)
            } else if let Some(data) = data {
                self.queue.write_payload(head,16,data)?;
                self.queue.write_buffer(tail, 0, Width::U32, u32::MAX as u64)?;
                ((16 + bytes) as u32, 1)
            } else {
                // Only the low byte of the last word is device-visible status.
                // Padding stays driver-owned; aligned scalar access adds no raw
                // byte DMA escape to the shared adapter.
                // The device overwrites the data. Only status needs a sentinel;
                // exact used length is checked before any payload is exposed.
                self.queue.write_buffer(tail,bytes,Width::U32,u32::MAX as u64)?;
                (16, (bytes + 1) as u32)
            };
            self.queue.submit_request(head, request_len, tail, response_len)?;
            self.queue.before_doorbell();
            self.transport.notify(0, self.notify)
        })();
        if result.is_err() {
            return Err(self.fault());
        }
        if operation == Operation::Read { self.transport.observe_block_read(ReadPhase::Submitted,sector,bytes); }
        self.pending[slot] = Some(Pending {
            sector,
            operation,
            bytes,
            readback,
        });
        Ok(())
    }
    fn select_slot(&self, bytes: usize) -> Option<usize> {
        let depth = self.queue_depth();
        let large_slots = depth.min(LARGE_SLOTS);
        if bytes <= SMALL_MAX_BYTES {
            if let Some(rel) = self.pending[large_slots..depth].iter().position(Option::is_none) {
                return Some(large_slots + rel);
            }
        }
        let free_large = self.pending[..large_slots].iter().filter(|p| p.is_none()).count();
        if self.io_class != aluminos_block::IoClass::Demand
            && large_slots > DEMAND_RESERVED_LARGE
            && free_large <= DEMAND_RESERVED_LARGE
        {
            return None;
        }
        self.pending[..large_slots].iter().position(Option::is_none)
    }
    /// Bounded bootstrap compatibility helper. Native asynchronous consumers use
    /// try_* +poll. A deadline expiry quarantines outstanding DMA permanently;
    /// it never treats timeout as cancellation or releases the queue.
    pub fn wait_completion(&mut self, attempts: usize) -> Result<Completion, BlockError> {
        if attempts == 0 || self.pending.iter().all(Option::is_none) {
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
    fn queue_depth(&self) -> usize { self.queue.layout().size as usize / 2 }
    fn max_transfer_sectors(&self) -> u32 { MAX_SECTORS }
    fn set_io_class(&mut self, class: aluminos_block::IoClass) { self.io_class = class; }
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), BlockError> {
        self.submit(sector, None, Operation::Read, (sectors as usize).checked_mul(SECTOR_BYTES).ok_or(BlockError::Bounds)?)
    }
    fn try_write(
        &mut self,
        sector: u64,
        data: &[u8],
    ) -> Result<(), BlockError> {
        self.submit(sector, Some(data), Operation::Write, data.len())
    }
    fn supports_flush(&self) -> bool {
        self.transport.negotiated_low() & (1 << 9) != 0
    }
    fn try_flush(&mut self) -> Result<(), BlockError> {
        self.submit(0, None, Operation::Flush, 0)
    }
    fn poll(&mut self) -> Result<Option<Completion>, BlockError> {
        if self.failed {
            return Err(BlockError::Device);
        }
        let result = (|| {
            let Some(done) = self.queue.pop_used()? else {
                // The used ring is coherent memory. Avoid PCI MMIO on every
                // empty observation (VM exits), but still detect reset/loss
                // within a bounded number of polls without a completion.
                self.empty_polls += 1;
                if self.empty_polls == HEALTH_POLL_INTERVAL {
                    self.empty_polls = 0;
                    self.healthy()?;
                }
                return Ok(None);
            };
            // No completed payload is accepted from a changed/reset device.
            self.healthy()?;
            self.empty_polls = 0;
            if done.id % 2 != 0 { return Err(Error::Queue); }
            let slot = usize::from(done.id / 2);
            let mut pending = self.pending.get_mut(slot).and_then(Option::take).ok_or(Error::Queue)?;
            let tail = done.id + 1;
            let expected = if pending.operation == Operation::Read { (pending.bytes + 1) as u32 } else { 1 };
            if done.len != expected {
                return Err(Error::Queue);
            }
            let status_offset = if pending.operation == Operation::Read { pending.bytes } else { 0 };
            if self.queue.read_buffer(tail, status_offset, Width::U32)? & 255 != 0 {
                return Err(Error::Config);
            }
            let completion = if pending.operation == Operation::Flush {
                Completion::Flush
            } else if pending.operation == Operation::Write {
                Completion::Write {
                    sector: pending.sector,
                    sectors: (pending.bytes / SECTOR_BYTES) as u32,
                }
            } else {
                self.transport.observe_block_read(ReadPhase::Completed,pending.sector,pending.bytes);
                let data = &mut pending.readback;
                self.queue.read_payload(tail,0,data)?;
                self.transport.observe_block_read(ReadPhase::Copied,pending.sector,pending.bytes);
                Completion::Read {
                    sector: pending.sector,
                    data: core::mem::take(data).into(),
                }
            };
            Ok(Some(completion))
        })();
        match result {
            Ok(done) => Ok(done),
            Err(_) => Err(self.fault()),
        }
    }
}
