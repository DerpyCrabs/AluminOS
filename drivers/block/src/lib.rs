#![no_std]
#![forbid(unsafe_code)]
//! Single-owner native sector I/O. No filesystem, descriptors or raw DMA API.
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
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completion {
    Read {
        sector: u64,
        data: [u8; SECTOR_BYTES],
    },
    Write {
        sector: u64,
    },
}
/// Exactly one outstanding request. Successful writes COPY the caller's bytes;
/// reads return owned CPU bytes only after DMA completion/status acquisition.
/// Busy/bounds/read-only errors do not mutate the pending request or device.
/// Completion alone makes no general power-loss durability guarantee.
pub trait BlockDevice {
    fn geometry(&self) -> Geometry;
    fn try_read_sector(&mut self, sector: u64) -> Result<(), Error>;
    fn try_write_sector(&mut self, sector: u64, data: &[u8; SECTOR_BYTES]) -> Result<(), Error>;
    fn poll(&mut self) -> Result<Option<Completion>, Error>;
}
