#![no_std]
#![forbid(unsafe_code)]
//! NVMe wire and ownership primitives. Platform DMA/MMIO lives behind a bus
//! contract; a wire completion alone is not permission to free DMA memory.
extern crate alloc;
pub mod wire;
pub mod queue;
pub mod controller;
pub mod identify;
pub mod block;
pub mod diagnostic;
pub mod channel;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Bounds, Unsupported, Busy, Completion, Controller, Timeout, ReadOnly, Resources }
pub type Result<T> = core::result::Result<T, Error>;
