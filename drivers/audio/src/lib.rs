#![no_std]
#![forbid(unsafe_code)]
//! Direct native PCM output, independent of device protocols and personalities.
pub mod mixer;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample_rate: u32,
    pub channels: u8,
    pub period_frames: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPeriod,
    Busy,
    Device,
}
/// Exclusive output ownership. PCM is interleaved signed 16-bit samples.
/// Successful period submission releases the caller's borrow. Device completion
/// may precede physical playback by the backend's latency; it is not an audible
/// synchronization or presentation-clock guarantee. No fd or service protocol.
pub trait Playback {
    fn format(&self) -> Format;
    fn begin(&mut self) -> Result<(), Error>;
    fn write_period(&mut self, samples: &[i16]) -> Result<(), Error>;
    fn end(&mut self) -> Result<(), Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion { pub frames: u16, pub latency_frames: u32 }
/// Nonblocking DMA submission for an audio service task. Busy leaves the
/// outstanding period untouched. None means no completion is ready yet.
pub trait QueuedPlayback {
    fn try_write_period(&mut self, samples: &[i16]) -> Result<(), Error>;
    fn poll_period(&mut self) -> Result<Option<Completion>, Error>;
}
