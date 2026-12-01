//! Native CPU surface ownership. Foreign identities are lookup keys, never
//! dereferenced. The composition root authenticates context and write intervals.
#![forbid(unsafe_code)]
use alloc::vec::Vec;
use crate::local_lock::LocalLock;
use aluminos_scene::{Image, PixelFormat, SurfaceId, SurfacePool, SurfaceError};
#[derive(Debug)]
pub enum Error { Invalid, Surface(SurfaceError) }

/// Output-sized backing with the browser raster origin inside it.
#[derive(Clone, Copy)]
pub struct Layout { pub width: u32, pub height: u32, pub x: u32, pub y: u32 }


#[repr(C)]
#[derive(Clone, Copy)]
pub struct WriteView {
    pub handle: u64,
    pub pixels: *mut u8,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
}
impl WriteView {
    pub(crate) const UNAVAILABLE: Self = Self {
        handle: 0, pixels: core::ptr::null_mut(), width: 0, height: 0, stride: 0,
    };
}
pub(crate) struct Prepared {
    frame: aluminos_scene::Frame,
    layout: Layout,
    width: u32,
    height: u32,
    offset: usize,
}
impl Prepared {
    pub(crate) fn new(width: u32, height: u32, layout: Layout) -> Result<Self, Error> {
        let stride = (layout.width as usize).checked_mul(4).ok_or(Error::Invalid)?;
        let bytes = stride.checked_mul(layout.height as usize).ok_or(Error::Invalid)?;
        let offset = (layout.y as usize).checked_mul(stride)
            .and_then(|n| n.checked_add(layout.x as usize * 4)).ok_or(Error::Invalid)?;
        // Gfx's wrapper may describe stride*height bytes, including final row
        // padding. That entire span must remain within this allocation.
        let span = stride.checked_mul(height as usize).ok_or(Error::Invalid)?;
        if width == 0 || height == 0
            || bytes > aluminos_browser_services::PIXEL_ADDRESS_LIMIT
            || layout.x.checked_add(width).is_none_or(|n| n > layout.width)
            || layout.y.checked_add(height).is_none_or(|n| n > layout.height)
            || offset.checked_add(span).is_none_or(|n| n > bytes) { return Err(Error::Invalid); }
        let frame = aluminos_scene::Frame::new_with_format(layout.width, layout.height, stride, PixelFormat::Bgra8Premultiplied)
            .map_err(|error| Error::Surface(SurfaceError::Frame(error)))?;
        Ok(Self { frame, layout, width, height, offset })
    }
}
struct Entry<W> {
    handle: u64,
    surface: SurfaceId,
    view: u64,
    producer: usize,
    address: usize,
    writer: Option<W>,
    layout: Layout,
    width: u32,
    height: u32,
    chrome_stamp: Option<u64>,
}
struct State<W> {
    pool: SurfacePool,
    entries: Vec<Entry<W>>,
    next: u64,
}
impl<W: Copy + Eq> State<W> {
    pub fn new() -> Self {
        Self { pool: SurfacePool::memory_backed(), entries: Vec::new(), next: 1 }
    }
    fn index(&self, handle: u64) -> Result<usize, Error> {
        self.entries.binary_search_by_key(&handle, |entry| entry.handle).map_err(|_| Error::Invalid)
    }
    fn install(&mut self, view: u64, prepared: Prepared, writer: W) -> Result<WriteView, Error> {
        let Prepared { mut frame, layout, width, height, offset } = prepared;
        let stride = frame.stride();
        let next = self.next.checked_add(1).ok_or(Error::Invalid)?;
        self.entries.try_reserve(1).map_err(|_| Error::Surface(SurfaceError::Capacity))?;
        let pixels = frame.bytes_mut()[offset..].as_mut_ptr();
        let surface = self.pool.adopt_writer(frame).map_err(Error::Surface)?;
        let handle = self.next;
        self.next = next;
        self.entries.push(Entry { handle, surface, view, producer: 0, address: pixels as usize,
            writer: Some(writer), layout, width, height, chrome_stamp: None });
        Ok(WriteView { handle, pixels, width, height, stride })
    }
    pub fn bind(&mut self, handle: u64, producer: usize, writer: W) -> Result<(), Error> {
        if producer == 0 || self.entries.iter().any(|e| e.producer == producer) { return Err(Error::Invalid); }
        let index = self.index(handle)?;
        let entry = &mut self.entries[index];
        if entry.producer != 0 || entry.writer != Some(writer) { return Err(Error::Invalid); }
        entry.producer = producer;
        Ok(())
    }
    pub fn begin(&mut self, producer: usize, writer: W) -> Result<WriteView, Error> {
        let entry = self.entries.iter_mut().find(|e| e.producer != 0 && e.producer == producer).ok_or(Error::Invalid)?;
        if entry.writer.is_some() { return Err(Error::Invalid); }
        let frame = self.pool.begin_write(entry.surface).map_err(Error::Surface)?;
        let stride = frame.stride();
        let offset = entry.layout.y as usize * stride + entry.layout.x as usize * 4;
        let view = WriteView { handle: entry.handle, width: entry.width, height: entry.height, stride,
            pixels: frame.bytes_mut()[offset..].as_mut_ptr() };
        if view.pixels as usize != entry.address { return Err(Error::Invalid); }
        // A full-stride foreign writer can overwrite padding beside the body.
        if entry.layout.x != 0 || entry.width != entry.layout.width { entry.chrome_stamp = None; }
        entry.writer = Some(writer);
        Ok(view)
    }
    pub fn finish(&mut self, handle: u64, writer: W) -> Result<(), Error> {
        let index = self.index(handle)?;
        let entry = &mut self.entries[index];
        if entry.writer != Some(writer) { return Err(Error::Invalid); }
        self.pool.finish_write(entry.surface).map_err(Error::Surface)?;
        entry.writer = None;
        Ok(())
    }
    pub fn image(&self, view: u64, address: usize) -> Result<Image, Error> {
        let entry = self.entries.iter().find(|e| e.view == view && e.address == address).ok_or(Error::Invalid)?;
        if entry.writer.is_some() { return Err(Error::Invalid); }
        self.pool.image(entry.surface).map_err(Error::Surface)?
            .region(entry.layout.x, entry.layout.y, entry.width, entry.height).map_err(|_| Error::Invalid)
    }
    pub fn scanout_image(&self, view: u64, address: usize) -> Result<Image, Error> {
        let entry = self.entries.iter().find(|e| e.view == view && e.address == address).ok_or(Error::Invalid)?;
        if entry.writer.is_some() { return Err(Error::Invalid); }
        self.pool.image(entry.surface).map_err(Error::Surface)
    }
    fn chrome_current(&self, view: u64, address: usize, stamp: u64) -> Result<bool, Error> {
        let entry=self.entries.iter().find(|e|e.view==view && e.address==address).ok_or(Error::Invalid)?;
        if entry.writer.is_some() { return Err(Error::Invalid); }
        Ok(entry.chrome_stamp==Some(stamp))
    }
    fn edit(&mut self, view: u64, address: usize, stamp: u64, paint: impl FnOnce(&mut aluminos_scene::Frame) -> Result<(), aluminos_scene::Error>) -> Result<(), Error> {
        let entry = self.entries.iter_mut().find(|e| e.view == view && e.address == address).ok_or(Error::Invalid)?;
        if entry.writer.is_some() { return Err(Error::Invalid); }
        let frame = self.pool.begin_write(entry.surface).map_err(Error::Surface)?;
        entry.chrome_stamp = None;
        let result = paint(frame);
        self.pool.finish_write(entry.surface).map_err(Error::Surface)?;
        result.map_err(|e| Error::Surface(SurfaceError::Frame(e)))?;
        entry.chrome_stamp=Some(stamp);
        Ok(())
    }
    pub fn release(&mut self, handle: u64) -> Result<(), Error> {
        let index = self.index(handle)?;
        let entry = &self.entries[index];
        if entry.writer.is_some() { return Err(Error::Invalid); }
        self.pool.release(entry.surface).map_err(Error::Surface)?;
        self.entries.remove(index);
        Ok(())
    }
}

/// Metadata exclusion and image publication. The caller authenticates W as its
/// current execution identity; foreign writes stay exclusive until finish.
/// No foreign code runs under this lock. Pixel pointers never grant a reader
/// while an entry is Writing; Arc readers prevent subsequent writer admission.
pub struct Registry<W: Copy + Eq> { state: LocalLock<State<W>> }
impl<W: Copy + Eq> Registry<W> {
    pub fn new() -> Self { Self { state: LocalLock::new(State::new()) } }
    #[cfg(test)]
    pub fn create(&self, view: u64, width: u32, height: u32, writer: W) -> Result<WriteView, Error> {
        self.create_in(view, width, height, Layout { width, height, x: 0, y: 0 }, writer)
    }
    #[cfg(test)]
    pub fn create_in(&self, view: u64, width: u32, height: u32, layout: Layout, writer: W) -> Result<WriteView, Error> {
        self.install(view, Prepared::new(width, height, layout)?, writer)
    }
    pub(crate) fn install(&self, view: u64, prepared: Prepared, writer: W) -> Result<WriteView, Error> {
        self.state.with(|state| state.install(view, prepared, writer))
    }
    pub fn scanout_image(&self, view: u64, address: usize) -> Result<Image, Error> {
        self.state.with(|state| state.scanout_image(view, address))
    }
    pub fn bind(&self, handle: u64, producer: usize, writer: W) -> Result<(), Error> {
        self.state.with(|state| state.bind(handle, producer, writer))
    }
    pub fn begin(&self, producer: usize, writer: W) -> Result<WriteView, Error> {
        self.state.with(|state| state.begin(producer, writer))
    }
    pub fn finish(&self, handle: u64, writer: W) -> Result<(), Error> {
        self.state.with(|state| state.finish(handle, writer))
    }
    pub fn image(&self, view: u64, address: usize) -> Result<Image, Error> {
        self.state.with(|state| state.image(view, address))
    }
    /// Owner-only system paint; no foreign callback or escaped byte reference.
    /// Published body and DMA readers must all be retired before admission.
    pub fn chrome_current(&self, view: u64, address: usize, stamp: u64) -> Result<bool, Error> {
        self.state.with(|state| state.chrome_current(view,address,stamp))
    }
    pub fn edit(&self, view: u64, address: usize, stamp: u64, paint: impl FnOnce(&mut aluminos_scene::Frame) -> Result<(), aluminos_scene::Error>) -> Result<(), Error> {
        self.state.with(|state| state.edit(view, address, stamp, paint))
    }
    pub fn release(&self, handle: u64) -> Result<(), Error> { self.state.with(|state| state.release(handle)) }
}
