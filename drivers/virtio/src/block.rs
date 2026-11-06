//! Modern virtio1.2 block I/O, one copied512-byte sector in flight.
//! VERSION_1 permits readable header/data and writable data/status to share
//! descriptors; legacy framing is deliberately unsupported. Every drop/fault
//! retains transport and DMA through the existing quarantined queue owners.
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
};
use aluminos_block::{BlockDevice, Completion, Error as BlockError, Geometry, SECTOR_BYTES};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation { Read, Write, Flush }
#[derive(Clone, Copy)]
struct Pending {
    sector: u64,
    operation: Operation,
}
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    queue: SplitQueue<T::Memory, 2>,
    notify: u64,
    geometry: Geometry,
    generation: u8,
    pending: Option<Pending>,
    failed: bool,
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
            if transport.queue_size(0, 2)? != 2 {
                return Err(Error::Queue);
            }
            let layout = Layout::new(2, 528)?;
            let mut queue = SplitQueue::new(transport.allocate(layout)?, layout)?;
            queue.before_doorbell();
            let notify = transport.configure_queue(0, 2, queue.addresses())?;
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
                pending: None,
                failed: false,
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
    fn healthy(&mut self) -> Result<(), Error> {
        if self.failed
            || self.transport.status()? != 15
            || self.transport.generation()? != self.generation
        {
            return Err(Error::Status);
        }
        Ok(())
    }
    fn submit(&mut self, sector: u64, data: Option<&[u8; SECTOR_BYTES]>, operation: Operation) -> Result<(), BlockError> {
        if self.failed {
            return Err(BlockError::Device);
        }
        if self.pending.is_some() {
            return Err(BlockError::Busy);
        }
        if operation != Operation::Flush && sector >= self.geometry.sectors {
            return Err(BlockError::Bounds);
        }
        if data.is_some() && self.geometry.read_only {
            return Err(BlockError::ReadOnly);
        }
        if operation == Operation::Flush && !self.supports_flush() {
            return Err(BlockError::Unsupported);
        }
        let result = (|| {
            self.healthy()?;
            for (offset, value) in [
                (0, match operation { Operation::Read => 0, Operation::Write => 1, Operation::Flush => 4 }),
                (4, 0),
                (8, sector as u32 as u64),
                (12, sector >> 32),
            ] {
                self.queue.write_buffer(0, offset, Width::U32, value)?;
            }
            let (request_len, response_len) = if operation == Operation::Flush {
                self.queue.write_buffer(1, 0, Width::U32, u32::MAX as u64)?;
                (16, 1)
            } else if let Some(data) = data {
                for (index, chunk) in data.chunks_exact(4).enumerate() {
                    self.queue.write_buffer(
                        0,
                        16 + index * 4,
                        Width::U32,
                        u32::from_le_bytes(chunk.try_into().unwrap()) as u64,
                    )?;
                }
                self.queue.write_buffer(1, 0, Width::U32, u32::MAX as u64)?;
                (528, 1)
            } else {
                // Only the low byte of the last word is device-visible status.
                // Padding stays driver-owned; aligned scalar access adds no raw
                // byte DMA escape to the shared adapter.
                for offset in (0..516).step_by(4) {
                    self.queue
                        .write_buffer(1, offset, Width::U32, u32::MAX as u64)?;
                }
                (16, 513)
            };
            self.queue.submit_request(0, request_len, 1, response_len)?;
            self.queue.before_doorbell();
            self.transport.notify(0, self.notify)
        })();
        if result.is_err() {
            return Err(self.fault());
        }
        self.pending = Some(Pending {
            sector,
            operation,
        });
        Ok(())
    }
    /// Bounded bootstrap compatibility helper. Native asynchronous consumers use
    /// try_* +poll. A deadline expiry quarantines outstanding DMA permanently;
    /// it never treats timeout as cancellation or releases the queue.
    pub fn wait_completion(&mut self, attempts: usize) -> Result<Completion, BlockError> {
        if attempts == 0 || self.pending.is_none() {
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
    fn try_read_sector(&mut self, sector: u64) -> Result<(), BlockError> {
        self.submit(sector, None, Operation::Read)
    }
    fn try_write_sector(
        &mut self,
        sector: u64,
        data: &[u8; SECTOR_BYTES],
    ) -> Result<(), BlockError> {
        self.submit(sector, Some(data), Operation::Write)
    }
    fn supports_flush(&self) -> bool {
        self.transport.negotiated_low() & (1 << 9) != 0
    }
    fn try_flush(&mut self) -> Result<(), BlockError> {
        self.submit(0, None, Operation::Flush)
    }
    fn poll(&mut self) -> Result<Option<Completion>, BlockError> {
        if self.failed {
            return Err(BlockError::Device);
        }
        let Some(pending) = self.pending else {
            return Ok(None);
        };
        let result = (|| {
            self.healthy()?;
            let Some(done) = self.queue.pop_used()? else {
                return Ok(None);
            };
            let expected = if pending.operation == Operation::Read { 513 } else { 1 };
            if done.id != 0 || done.len != expected {
                return Err(Error::Queue);
            }
            let status_offset = if pending.operation == Operation::Read { 512 } else { 0 };
            if self.queue.read_buffer(1, status_offset, Width::U32)? & 255 != 0 {
                return Err(Error::Config);
            }
            let completion = if pending.operation == Operation::Flush {
                Completion::Flush
            } else if pending.operation == Operation::Write {
                Completion::Write {
                    sector: pending.sector,
                }
            } else {
                let mut data = [0; SECTOR_BYTES];
                for (index, chunk) in data.chunks_exact_mut(4).enumerate() {
                    chunk.copy_from_slice(
                        &(self.queue.read_buffer(1, index * 4, Width::U32)? as u32).to_le_bytes(),
                    );
                }
                Completion::Read {
                    sector: pending.sector,
                    data,
                }
            };
            Ok(Some(completion))
        })();
        match result {
            Ok(Some(done)) => {
                self.pending = None;
                Ok(Some(done))
            }
            Ok(None) => Ok(None),
            Err(_) => Err(self.fault()),
        }
    }
}
