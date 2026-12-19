#![no_std]
#![deny(unsafe_code)]
#![feature(allocator_ext)]
//! Single-owner native sector I/O. No filesystem, descriptors or raw DMA API.
extern crate alloc;
mod read_buffer;
pub use read_buffer::{DMA_PAGE_BYTES, DmaPageSpan, DmaTarget, ReadBuffer, SharedPages};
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
/// Priority class carried from filesystem/cache producers down to the block
/// scheduler and transport tag allocator. Lower discriminant = higher priority.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum IoClass {
    #[default]
    Demand = 0,
    Sync = 1,
    Async = 2,
    Speculative = 3,
}

/// Exclusive ownership of one block endpoint. Submission is nonblocking and
/// Bounded queue of nonoverlapping ranges; completions may arrive out of order.
/// A range remains busy until its completion is acquired. Successful writes COPY the caller's bytes;
/// reads return owned CPU bytes only after DMA completion/status acquisition.
/// Busy/bounds/read-only errors do not mutate the pending request or device.
/// Completion alone makes no general power-loss durability guarantee.
pub trait BlockDevice {
    /// Nonconsuming arm/recheck. False guarantees notification is armed and no
    /// completion or software work is runnable. Unsupported must never park.
    fn prepare_wait(&mut self) -> Result<bool, Error> { Err(Error::Unsupported) }
    /// Activate hardware completion interrupts on an idle device before
    /// entering the async owner loop. Default no-op for polled/lazy transports.
    fn activate_interrupts(&mut self) -> Result<(), Error> { Ok(()) }
    /// Priority class applied to subsequent `try_*` calls from this submitter.
    fn set_io_class(&mut self, _class: IoClass) {}
    /// Defer hardware submission doorbell writes until `commit_submissions()`.
    /// Default no-op for transports without doorbell batching.
    fn begin_submit_batch(&mut self) {}
    /// Ring any deferred hardware submission doorbells accumulated since
    /// `begin_submit_batch()`. Always safe to call even when empty.
    fn commit_submissions(&mut self) -> Result<(), Error> { Ok(()) }

    fn geometry(&self) -> Geometry;
    fn queue_depth(&self) -> usize;
    /// Read-only admission capacity. Some caches can overlap independent reads
    /// while preserving a single ordered write/flush admission path. Callers
    /// must retire all reads before issuing writes or barriers.
    fn read_queue_depth(&self) -> usize { self.queue_depth() }
    fn max_transfer_sectors(&self) -> u32;
    /// Nonempty range, validated without overflow before device publication.
    fn try_read(&mut self, sector: u64, sectors: u32) -> Result<(), Error>;
    /// Whether the transport supports direct DMA reads into caller-supplied
    /// 4 KiB page-aligned physical spans via `try_read_into`.
    fn supports_direct_read(&self) -> bool { false }
    /// Submit an asynchronous read directly into caller-supplied physical
    /// page-aligned backing (`dst`), bypassing transport bounce buffers.
    /// On completion, `poll()` yields `Completion::Read { sector, data }`
    /// backed by the exact same pages (zero copy).
    /// Unsupported transports reject with `Error::Unsupported`.
    fn try_read_into(&mut self, sector: u64, dst: DmaPageSpan) -> Result<(), Error> {
        let _ = (sector, dst);
        Err(Error::Unsupported)
    }
    fn try_write(&mut self, sector: u64, data: &[u8]) -> Result<(), Error>;
    /// Submit a non-FUA write backed by an immutable shared buffer (`ReadBuffer`),
    /// avoiding intermediate buffer copies across cache and scheduler layers.
    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> {
        self.try_write(sector, &data)
    }
    /// Whether the transport supports Force Unit Access writes that reach
    /// non-volatile media before completion without an extra trailing FLUSH.
    fn supports_fua(&self) -> bool { false }
    /// Submit a Force Unit Access write. Unsupported devices reject with Unsupported.
    fn try_write_fua(&mut self, sector: u64, data: &[u8]) -> Result<(), Error> {
        let _ = (sector, data);
        Err(Error::Unsupported)
    }
    /// Whether an explicit stable-storage barrier is available.
    fn supports_flush(&self) -> bool;
    /// Submit a barrier after acquiring earlier write completions. Unsupported
    /// devices must reject it; a write completion is never a substitute.
    fn try_flush(&mut self) -> Result<(), Error>;
    fn poll(&mut self) -> Result<Option<Completion>, Error>;
}

macro_rules! forward_block_device {
    ($wrapper:ty) => {
        impl<D: BlockDevice + ?Sized> BlockDevice for $wrapper {
    fn geometry(&self) -> Geometry { (**self).geometry() }
    fn queue_depth(&self) -> usize { (**self).queue_depth() }
    fn read_queue_depth(&self) -> usize { (**self).read_queue_depth() }
    fn max_transfer_sectors(&self) -> u32 { (**self).max_transfer_sectors() }
    fn supports_flush(&self) -> bool { (**self).supports_flush() }
    fn supports_fua(&self) -> bool { (**self).supports_fua() }
    fn supports_direct_read(&self) -> bool { (**self).supports_direct_read() }
    fn try_read(&mut self, sector:u64,sectors:u32) -> Result<(), Error> { (**self).try_read(sector, sectors) }
    fn try_read_into(&mut self, sector: u64, dst: DmaPageSpan) -> Result<(), Error> { (**self).try_read_into(sector, dst) }
    fn try_write(&mut self, sector:u64,data:&[u8]) -> Result<(), Error> { (**self).try_write(sector, data) }
    fn try_write_buffer(&mut self, sector: u64, data: ReadBuffer) -> Result<(), Error> { (**self).try_write_buffer(sector, data) }
    fn try_write_fua(&mut self, sector:u64,data:&[u8]) -> Result<(), Error> { (**self).try_write_fua(sector, data) }
    fn try_flush(&mut self) -> Result<(), Error> { (**self).try_flush() }
    fn poll(&mut self) -> Result<Option<Completion>, Error> { (**self).poll() }
    fn prepare_wait(&mut self) -> Result<bool, Error> { (**self).prepare_wait() }
    fn activate_interrupts(&mut self) -> Result<(), Error> { (**self).activate_interrupts() }
    fn set_io_class(&mut self, class: IoClass) { (**self).set_io_class(class) }
    fn begin_submit_batch(&mut self) { (**self).begin_submit_batch() }
    fn commit_submissions(&mut self) -> Result<(), Error> { (**self).commit_submissions() }
        }
    };
}
forward_block_device!(alloc::boxed::Box<D>);
forward_block_device!(&mut D);

pub mod cache;
mod cache_ffi;
pub mod partition;
pub mod gpt;
pub mod sched;
mod sched_ffi;
