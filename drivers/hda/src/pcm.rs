//! PCM stream geometry and link-position accounting (HDA 1.0a §§3.3, 3.6).
//! DMA completion is a prefetch notification, never a playback timestamp.
use crate::controller::{Fault, Transport};
use crate::hda_ffi as ffi;

/// Initial transport format; the mixer converts sources to signed LE stereo PCM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format;
impl Format {
    pub const RATE: u32 = 48_000;
    pub const FRAME_BYTES: u32 = 4;
    pub const WIRE: u16 = 0x11;
}

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub bdl: u64,
    pub samples: u64,
    pub period_bytes: u32,
    pub periods: u16,
}
impl From<Layout> for ffi::HdaLayout {
    fn from(l: Layout) -> Self {
        Self {
            bdl: l.bdl,
            samples: l.samples,
            period_bytes: l.period_bytes,
            periods: l.periods,
        }
    }
}

impl ffi::HdaDescriptor {
    pub(crate) fn bytes(self) -> [u8; 16] {
        let mut bytes = [0; 16];
        bytes[..8].copy_from_slice(&self.address.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.length.to_le_bytes());
        bytes[12..].copy_from_slice(&self.ioc.to_le_bytes());
        bytes
    }
}

impl Layout {
    pub fn bytes(self) -> Result<u32, Fault> {
        let size = ffi::hda_bytes(self.into());
        Fault::check(size.status)?;
        Ok(size.value)
    }
    pub fn validate(self, address64: bool) -> Result<(), Fault> {
        Fault::check(ffi::hda_validate(self.into(), address64).status)
    }
    pub fn descriptor(self, index: u16) -> Result<[u8; 16], Fault> {
        let mut desc = ffi::HdaDescriptor::default();
        Fault::check(ffi::hda_descriptor(self.into(), index, &mut desc))?;
        Ok(desc.bytes())
    }
}

/// The adapter retains both allocations until Controller::stop succeeds. No
/// descriptor or sample storage may be replaced while the stream is configured.
/// Samples must be initialized before start; descriptor writes are only made
/// with RUN clear. publish() covers these allocations as well as command DMA.
pub trait PlaybackTransport: Transport {
    fn playback_layout(&self) -> Layout;
    fn write_descriptor(&mut self, index: u16, bytes: [u8; 16]) -> Result<(), Fault>;
    /// Copy exactly one retired period. Controller checks the prefetch margin
    /// before and after, publishing only a complete copy that met its deadline.
    fn write_period(&mut self, _index: u16, _samples: &[i16]) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub frames: u64,
    pub observed_ns: u64,
}

/// Extends LPIB only while observation intervals exclude an entire ring lap.
/// A lost interval poisons the clock: elapsed wall time cannot invent samples.
pub struct LinkClock(ffi::HdaClock);
impl LinkClock {
    pub fn after_reset(bytes: u32, fifo: u32, now: u64) -> Result<Self, Fault> {
        Self::with_granularity(bytes, fifo, now, 0)
    }
    pub fn with_granularity(
        bytes: u32,
        fifo: u32,
        now: u64,
        granularity: u32,
    ) -> Result<Self, Fault> {
        let mut clock = ffi::HdaClock::default();
        Fault::check(ffi::hda_clock_reset(
            &mut clock,
            bytes,
            fifo,
            now,
            granularity,
        ))?;
        Ok(Self(clock))
    }
    pub fn observe(&mut self, position: u32, now: u64) -> Result<Position, Fault> {
        let p = ffi::hda_observe(&mut self.0, position, now);
        match p.status {
            11 => return Err(Fault::Timeout(0x84)),
            13 => {
                return Err(Fault::PositionJump {
                    bytes: p.delta,
                    elapsed_ns: p.elapsed,
                    fifo: p.fifo,
                });
            }
            _ => Fault::check(p.status)?,
        }
        Ok(Position {
            frames: p.frames,
            observed_ns: p.observed_ns,
        })
    }
}

/// Producer frontier for an immutable cyclic BDL. Initially the entire ring is
/// initialized (possibly silence). Recycling is allowed only after a complete
/// period has left the link, with a separate guard for the DMA prefetch FIFO.
pub struct Refill(ffi::HdaRefill);
impl Refill {
    pub fn new(period_bytes: u32, periods: u16, fifo_bytes: u32) -> Result<Self, Fault> {
        let mut refill = ffi::HdaRefill::default();
        Fault::check(ffi::hda_refill(
            &mut refill,
            period_bytes,
            periods,
            fifo_bytes,
        ))?;
        Ok(Self(refill))
    }
    pub fn next_frame(&self) -> u64 {
        self.0.next
    }
    pub fn check(&self, played: u64) -> Result<(), Fault> {
        Fault::check(ffi::hda_check(self.0, played))
    }
    pub fn available(&self, played: u64) -> Result<Option<u16>, Fault> {
        let slot = ffi::hda_available(self.0, played);
        Fault::check(slot.status)?;
        Ok(u16::try_from(slot.value).ok())
    }
    pub fn publish(&mut self, played: u64) -> Result<(), Fault> {
        Fault::check(ffi::hda_publish(&mut self.0, played))
    }
}

#[test]
fn format_matches_the_engine() {
    assert_eq!(Format::WIRE, ffi::hda_format());
}
