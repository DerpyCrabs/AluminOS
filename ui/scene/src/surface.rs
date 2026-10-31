//! Native surface ownership; no foreign pointers or presentation policy.
use crate::{Error, Frame, Image, PixelFormat};
use alloc::collections::BTreeMap;

/// Scoped to its pool, never reused. The caller enforces ownership across pools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SurfaceId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceError {
    InvalidSurface,
    InvalidPhase,
    RetainedReaders,
    Capacity,
    IdExhausted,
    Frame(Error),
}
type Result<T> = core::result::Result<T, SurfaceError>;
enum Phase {
    Published(Image),
    Writing(Frame),
}

/// New surfaces publish a zero image. Readers must release their Images before
/// a write can begin. Failed transitions preserve the prior phase and allocation.
/// Releasing a slot never invalidates independently retained Images.
pub struct SurfacePool {
    entries: BTreeMap<SurfaceId, Phase>,
    capacity: Option<usize>,
    next: u64,
}
impl SurfacePool {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            capacity: Some(capacity),
            next: 0,
        }
    }
    /// Normal native surfaces are limited by real frame/metadata allocation.
    /// Explicit bounded pools remain available for deterministic policy probes.
    pub fn memory_backed()->Self {Self {entries:BTreeMap::new(),capacity:None,next:0}}
    pub fn create(
        &mut self,
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<SurfaceId> {
        if self.capacity.is_some_and(|capacity|self.entries.len()>=capacity) {
            return Err(SurfaceError::Capacity);
        }
        let next = self.next.checked_add(1).ok_or(SurfaceError::IdExhausted)?;
        let image = Frame::new_with_format(width, height, stride, format)
            .and_then(Frame::freeze)
            .map_err(SurfaceError::Frame)?;
        let id = SurfaceId(self.next);
        self.entries.insert(id, Phase::Published(image));
        self.next = next;
        Ok(id)
    }
    pub fn begin_write(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        match self.entries.get(&id) {
            None => return Err(SurfaceError::InvalidSurface),
            Some(Phase::Writing(_)) => return Err(SurfaceError::InvalidPhase),
            Some(Phase::Published(_)) => {}
        }
        let Phase::Published(image) = self.entries.remove(&id).expect("validated surface") else {
            unreachable!()
        };
        match image.try_into_frame() {
            Ok(frame) => {
                self.entries.insert(id, Phase::Writing(frame));
            }
            Err(image) => {
                self.entries.insert(id, Phase::Published(image));
                return Err(SurfaceError::RetainedReaders);
            }
        }
        match self.entries.get_mut(&id).expect("restored surface") {
            Phase::Writing(frame) => Ok(frame),
            _ => unreachable!(),
        }
    }
    /// Access an already active write, including correction after failed finish.
    pub fn writing_frame(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        match self.entries.get_mut(&id) {
            None => Err(SurfaceError::InvalidSurface),
            Some(Phase::Published(_)) => Err(SurfaceError::InvalidPhase),
            Some(Phase::Writing(frame)) => Ok(frame),
        }
    }
    /// Invalid premultiplication leaves the frame writable for correction.
    pub fn finish_write(&mut self, id: SurfaceId) -> Result<()> {
        let opaque = match self.entries.get(&id) {
            None => return Err(SurfaceError::InvalidSurface),
            Some(Phase::Published(_)) => return Err(SurfaceError::InvalidPhase),
            Some(Phase::Writing(frame)) => frame.validate_opacity().map_err(SurfaceError::Frame)?,
        };
        let Phase::Writing(frame) = self.entries.remove(&id).expect("validated surface") else {
            unreachable!()
        };
        // Exclusive pool borrow; removal moves the validated frame without any
        // pixel mutation. Reuse its opacity proof instead of scanning twice.
        let image = frame.freeze_validated(opaque);
        self.entries.insert(id, Phase::Published(image));
        Ok(())
    }
    pub fn image(&self, id: SurfaceId) -> Result<Image> {
        match self.entries.get(&id) {
            None => Err(SurfaceError::InvalidSurface),
            Some(Phase::Writing(_)) => Err(SurfaceError::InvalidPhase),
            Some(Phase::Published(image)) => Ok(image.clone()),
        }
    }
    pub fn release(&mut self, id: SurfaceId) -> Result<()> {
        self.entries
            .remove(&id)
            .map(|_| ())
            .ok_or(SurfaceError::InvalidSurface)
    }
}
