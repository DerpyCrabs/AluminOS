#![no_std]
#![forbid(unsafe_code)]
#![feature(allocator_ext)]
//! Single-owner native sector I/O. No filesystem, descriptors or raw DMA API.
extern crate alloc;
mod read_buffer;
pub use read_buffer::ReadBuffer;
pub const SECTOR_BYTES: usize = 512;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// Capacity in protocol sectors of exactly512 bytes, not a byte offset.
    pub sectors: u64,
    pub read_only: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Bounds,
    Busy,
    ReadOnly,
    Device,
    Timeout,
    Unsupported,
    Resources,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completion {
    /// All writes completed before submission are on stable storage.
    Flush,
    Read {
        sector: u64,
        data: ReadBuffer,
    },
    Write {
        sector: u64,
        sectors: u32,
    },
}
/// Bounded queue of nonoverlapping ranges; completions may arrive out of order.
/// A range remains busy until its completion is acquired. Successful writes COPY the caller's bytes;
/// reads return owned CPU bytes only after DMA completion/status acquisition.
/// Busy/bounds/read-only errors do not mutate the pending request or device.
/// Completion alone makes no general power-loss durability guarantee.
pub trait BlockDevice {
    /// Nonconsuming arm/recheck. False guarantees notification is armed and no
    /// completion or software work is runnable. Unsupported must never park.
    fn prepare_wait(&mut self) -> Result<bool, Error> { Err(Error::Unsupported) }

    fn geometry(&self) -> Geometry;
    fn queue_depth(&self) -> usize;
    /// Read-only admission capacity. Some caches can overlap independent reads
    /// while preserving a single ordered write/flush admission path. Callers
    /// must retire all reads before issuing writes or barriers.
    fn read_queue_depth(&self) -> usize { self.queue_depth() }
    fn max_transfer_sectors(&self) -> u32;
    /// Nonempty range, validated without overflow before device publication.
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error>;
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error>;
    /// Whether an explicit stable-storage barrier is available.
    fn supports_flush(&self) -> bool;
    /// Submit a barrier after acquiring earlier write completions. Unsupported
    /// devices must reject it; a write completion is never a substitute.
    fn try_flush(&mut self) -> Result<(), Error>;
    fn poll(&mut self) -> Result<Option<Completion>, Error>;
}

pub mod cache;
pub mod partition;
pub mod gpt;
