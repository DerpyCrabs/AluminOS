//! Native surface ownership; no foreign pointers or presentation policy.
use crate::{Error, Frame, Image, PixelFormat};
use alloc::vec::Vec;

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
enum Phase { Published(Image), Writing(Frame) }
struct Slot { id: SurfaceId, phase: Option<Phase> }

/// New surfaces publish a zero image. Readers must release their Images before
/// a write can begin. Failed transitions preserve the prior phase and allocation.
/// Releasing a slot never invalidates independently retained Images.
pub struct SurfacePool {
    entries: Vec<Slot>,
    capacity: Option<usize>,
    next: u64,
}
impl SurfacePool {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Vec::new(),
            capacity: Some(capacity),
            next: 0,
        }
    }
    /// Normal native surfaces are limited by real frame/metadata allocation.
    /// Explicit bounded pools remain available for deterministic policy probes.
    pub fn memory_backed()->Self {Self {entries:Vec::new(),capacity:None,next:0}}
    pub fn create(
        &mut self,
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<SurfaceId> {
        self.insert(|| Frame::new_with_format(width, height, stride, format)
            .and_then(Frame::freeze).map(Phase::Published).map_err(SurfaceError::Frame))
    }
    /// Admit an exclusively owned producer frame without publishing a temporary reader.
    pub fn adopt_writer(&mut self, frame: Frame) -> Result<SurfaceId> {
        self.insert(|| Ok(Phase::Writing(frame)))
    }

    fn insert(&mut self, prepare: impl FnOnce() -> Result<Phase>) -> Result<SurfaceId> {
        if self.capacity.is_some_and(|capacity| self.entries.len() >= capacity) {
            return Err(SurfaceError::Capacity);
        }
        let next = self.next.checked_add(1).ok_or(SurfaceError::IdExhausted)?;
        self.entries.try_reserve(1).map_err(|_| SurfaceError::Capacity)?;
        let id = SurfaceId(self.next);
        self.entries.push(Slot { id, phase: Some(prepare()?) });
        self.next = next;
        Ok(id)
    }

    fn index(&self, id: SurfaceId) -> Result<usize> {
        self.entries.binary_search_by_key(&id, |slot| slot.id)
            .map_err(|_| SurfaceError::InvalidSurface)
    }

    pub fn begin_write(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        let index = self.index(id)?;
        let phase = &mut self.entries[index].phase;
        if !matches!(phase, Some(Phase::Published(_))) { return Err(SurfaceError::InvalidPhase); }
        if let Some(Phase::Published(image)) = phase.take() {
            match image.try_into_frame() {
                Ok(frame) => *phase = Some(Phase::Writing(frame)),
                Err(image) => {
                    *phase = Some(Phase::Published(image));
                    return Err(SurfaceError::RetainedReaders);
                }
            }
        }
        match phase {
            Some(Phase::Writing(frame)) => Ok(frame),
            _ => Err(SurfaceError::InvalidPhase),
        }
    }

    pub fn writing_frame(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        let index = self.index(id)?;
        match &mut self.entries[index].phase {
            Some(Phase::Writing(frame)) => Ok(frame),
            _ => Err(SurfaceError::InvalidPhase),
        }
    }

    pub fn finish_write(&mut self, id: SurfaceId) -> Result<()> {
        let index = self.index(id)?;
        let phase = &mut self.entries[index].phase;
        let Some(Phase::Writing(frame)) = phase.as_ref() else { return Err(SurfaceError::InvalidPhase) };
        let opaque = frame.validate_opacity().map_err(SurfaceError::Frame)?;
        if let Some(Phase::Writing(frame)) = phase.take() {
            *phase = Some(Phase::Published(frame.freeze_validated(opaque)));
        }
        Ok(())
    }

    pub fn image(&self, id: SurfaceId) -> Result<Image> {
        match &self.entries[self.index(id)?].phase {
            Some(Phase::Published(image)) => Ok(image.clone()),
            _ => Err(SurfaceError::InvalidPhase),
        }
    }

    pub fn release(&mut self, id: SurfaceId) -> Result<()> {
        let index = self.index(id)?;
        self.entries.remove(index);
        Ok(())
    }
}
