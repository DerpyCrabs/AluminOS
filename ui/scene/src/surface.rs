//! Native surface ownership; no foreign pointers or presentation policy.
use crate::scene_ffi as ffi;
use crate::{Error, Frame, Image, PixelFormat};
use alloc::{sync::Arc, vec::Vec};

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

struct Slot {
    id: SurfaceId,
    frame: Frame,
    // An adopted writer already owns its surface. Reserve only the new pool's
    // identity and capacity until release, without validating unfinished pixels.
    _reservation: Option<ffi::Surface>,
}

pub struct SurfacePool {
    pool: Arc<ffi::Pool>,
    entries: Vec<Slot>,
}

impl SurfacePool {
    pub fn new(capacity: usize) -> Self {
        Self {
            pool: Arc::new(ffi::Pool::new(capacity).expect("create surface pool")),
            entries: Vec::new(),
        }
    }

    pub fn memory_backed() -> Self {
        Self::new(usize::MAX)
    }

    pub fn create(
        &mut self,
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<SurfaceId> {
        let g = ffi::Geometry::new(width, height, stride, format);
        let surface = ffi::Surface::create(self.pool.clone(), g, false)?;
        let id = SurfaceId(surface.id());
        self.insert(Slot {
            id,
            frame: Frame::from_surface(g, surface),
            _reservation: None,
        })
    }

    pub fn adopt_writer(&mut self, frame: Frame) -> Result<SurfaceId> {
        let reservation = ffi::Surface::create(self.pool.clone(), ffi::Geometry::default(), true)?;
        self.insert(Slot {
            id: SurfaceId(reservation.id()),
            frame,
            _reservation: Some(reservation),
        })
    }

    fn insert(&mut self, slot: Slot) -> Result<SurfaceId> {
        self.entries.try_reserve(1).map_err(|_| SurfaceError::Capacity)?;
        let id = slot.id;
        self.entries.push(slot);
        Ok(id)
    }

    fn index(&self, id: SurfaceId) -> Result<usize> {
        self.entries
            .binary_search_by_key(&id, |slot| slot.id)
            .map_err(|_| SurfaceError::InvalidSurface)
    }

    pub fn begin_write(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        let index = self.index(id)?;
        let frame = &mut self.entries[index].frame;
        frame.bytes.map(true)?;
        frame.validated_pixels = false;
        frame.known_opaque = false;
        Ok(frame)
    }

    pub fn writing_frame(&mut self, id: SurfaceId) -> Result<&mut Frame> {
        let index = self.index(id)?;
        let frame = &mut self.entries[index].frame;
        if !frame.bytes.writing() {
            return Err(SurfaceError::InvalidPhase);
        }
        Ok(frame)
    }

    pub fn finish_write(&mut self, id: SurfaceId) -> Result<()> {
        self.writing_frame(id)?.finish()
    }

    pub fn image(&self, id: SurfaceId) -> Result<Image> {
        let frame = &self.entries[self.index(id)?].frame;
        Ok(Image::new(frame.bytes.read()?, None))
    }

    pub fn release(&mut self, id: SurfaceId) -> Result<()> {
        let index = self.index(id)?;
        self.entries.remove(index);
        Ok(())
    }
}
