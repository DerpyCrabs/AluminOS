#![no_std]
#![forbid(unsafe_code)]
//! Safe boot-display geometry and pixel formatting; no hardware ownership.

extern crate alloc;
pub mod displayport;
pub mod edid;
pub mod edid_audio;
pub mod intel_vbt;

use aluminos_memory::{
    Mapping, MemoryKind, PAGE_SIZE, Permissions, PhysAddr, PhysRange, VirtAddr, VirtRange,
};
use aluminos_scene::{Frame, Image, PixelFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidGeometry,
    UnsupportedFormat,
    Overflow,
    OutsideFramebuffer,
    InvalidFrame,
    Device,
}

/// Untrusted scalar boot metadata. `base` is the reported HHDM virtual address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawFramebuffer {
    pub base: u64,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    pub bpp: u16,
    pub memory_model: u8,
    pub red_size: u8,
    pub red_shift: u8,
    pub green_size: u8,
    pub green_shift: u8,
    pub blue_size: u8,
    pub blue_shift: u8,
}

/// Checked geometry only. Constructed exclusively by numeric validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayInfo {
    width: u32,
    height: u32,
    pitch: usize,
    shifts: [u8; 3],
}

impl DisplayInfo {
    /// Checked packed logical geometry; grants no framebuffer or DMA authority.
    pub fn packed_rgba(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 { return Err(Error::InvalidGeometry); }
        let pitch = (width as usize).checked_mul(4).ok_or(Error::Overflow)?;
        pitch.checked_mul(height as usize).ok_or(Error::Overflow)?;
        Ok(Self { width, height, pitch, shifts: [0, 8, 16] })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }
    pub const fn height(&self) -> u32 {
        self.height
    }
    pub const fn pitch(&self) -> usize {
        self.pitch
    }
    /// Red, green, blue bit shifts in the destination word.
    pub const fn shifts(&self) -> [u8; 3] {
        self.shifts
    }
}

/// Numeric proof only: Copy deliberately does not confer ownership or writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatedBootDisplay {
    info: DisplayInfo,
    virtual_base: u64,
    physical_base: u64,
    byte_len: usize,
    mapping: Mapping,
}

impl ValidatedBootDisplay {
    /// The caller must obtain `containing_framebuffer` from a genuine Limine
    /// MEMMAP_FRAMEBUFFER entry, never from RAM or an arbitrary reservation.
    /// This safe function cannot authenticate that provenance. Before granting
    /// writes, the architecture owner must validate manifest overlaps, actual
    /// mappings and cache state, activate them, and issue an exclusive claim.
    pub fn new(
        raw: RawFramebuffer,
        hhdm: u64,
        containing_framebuffer: PhysRange,
    ) -> Result<Self, Error> {
        if raw.bpp != 32
            || raw.memory_model != 1
            || [raw.red_size, raw.green_size, raw.blue_size] != [8; 3]
        {
            return Err(Error::UnsupportedFormat);
        }
        let shifts = [raw.red_shift, raw.green_shift, raw.blue_shift];
        let mut used = 0u32;
        for shift in shifts {
            if shift > 24 {
                return Err(Error::UnsupportedFormat);
            }
            let mask = 0xffu32 << shift;
            if used & mask != 0 {
                return Err(Error::UnsupportedFormat);
            }
            used |= mask;
        }
        let width = u32::try_from(raw.width).map_err(|_| Error::Overflow)?;
        let height = u32::try_from(raw.height).map_err(|_| Error::Overflow)?;
        let row = raw.width.checked_mul(4).ok_or(Error::Overflow)?;
        if width == 0
            || height == 0
            || raw.pitch < row
            || raw.base % 4 != 0
            || raw.pitch % 4 != 0
            || hhdm % PAGE_SIZE != 0
        {
            return Err(Error::InvalidGeometry);
        }
        let physical_base = raw.base.checked_sub(hhdm).ok_or(Error::Overflow)?;
        let size = raw.pitch.checked_mul(raw.height).ok_or(Error::Overflow)?;
        let pitch = usize::try_from(raw.pitch).map_err(|_| Error::Overflow)?;
        let byte_len = usize::try_from(size).map_err(|_| Error::Overflow)?;
        // Check both exclusive ends before rounding; no wrapping addresses.
        let virtual_end = raw.base.checked_add(size).ok_or(Error::Overflow)?;
        let physical_end = physical_base.checked_add(size).ok_or(Error::Overflow)?;
        let round_up = |end: u64| -> Result<u64, Error> {
            let remainder = end % PAGE_SIZE;
            if remainder == 0 {
                Ok(end)
            } else {
                end.checked_add(PAGE_SIZE - remainder)
                    .ok_or(Error::Overflow)
            }
        };
        let virtual_start = raw.base - raw.base % PAGE_SIZE;
        let physical_start = physical_base - physical_base % PAGE_SIZE;
        let virtual_end = round_up(virtual_end)?;
        let physical_end = round_up(physical_end)?;
        if physical_start < containing_framebuffer.start().get()
            || physical_end > containing_framebuffer.end().get()
        {
            return Err(Error::OutsideFramebuffer);
        }
        let virtual_range =
            VirtRange::new(VirtAddr::new(virtual_start), virtual_end - virtual_start)
                .map_err(|_| Error::InvalidGeometry)?;
        let physical_range =
            PhysRange::new(PhysAddr::new(physical_start), physical_end - physical_start)
                .map_err(|_| Error::InvalidGeometry)?;
        let mapping = Mapping::new(
            virtual_range,
            physical_range,
            Permissions::ReadWrite,
            MemoryKind::BootFramebuffer,
        )
        .map_err(|_| Error::InvalidGeometry)?;
        Ok(Self {
            info: DisplayInfo {
                width,
                height,
                pitch,
                shifts,
            },
            virtual_base: raw.base,
            physical_base,
            byte_len,
            mapping,
        })
    }
    pub const fn info(&self) -> DisplayInfo {
        self.info
    }
    pub const fn virtual_base(&self) -> u64 {
        self.virtual_base
    }
    pub const fn physical_base(&self) -> u64 {
        self.physical_base
    }
    pub const fn byte_len(&self) -> usize {
        self.byte_len
    }
    /// Exact 4 KiB page envelope, RW/NX, with BootFramebuffer memory kind.
    pub const fn page_mapping(&self) -> Mapping {
        self.mapping
    }
}

/// Effective policy reported by the architecture's validated private backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachePolicy {
    WriteBack,
    NonCacheable,
    WriteCombining,
}

/// Safe presentation boundary. Implementors own writes and completion/flushes.
/// Geometry and reported policy alone never authorize a hardware access.
pub trait Display {
    /// Optional progress interrupt receipt and its destination CPU. It is a
    /// wake hint, never proof that scanout or buffer reuse has completed.
    fn wake_source(&self)->Option<(usize,aluminos_platform::IrqSource)> {None}
    /// Poll host output changes. On Some, rebuild the viewport and present full
    /// damage before incremental updates. Some may repeat the last dimensions
    /// after reconnection; it denotes a new output generation. Fixed outputs
    /// return None.
    fn poll_mode_change(&mut self) -> Result<Option<DisplayInfo>, Error> { Ok(None) }
    /// Optional independent cursor plane; absence uses the scene cursor.
    fn cursor_plane(&self) -> bool { false }
    /// Install one immutable 64x64 shape. Position updates never mutate scanout.
    fn install_cursor(&mut self, _image: Image, _hot_x: u32, _hot_y: u32) -> Result<(), Error> { Err(Error::UnsupportedFormat) }
    fn move_cursor(&mut self, _position: Option<(u32, u32)>) -> Result<(), Error> { Err(Error::UnsupportedFormat) }
    fn info(&self) -> DisplayInfo;
    fn cache_policy(&self) -> CachePolicy;
    /// Present all visible pixels in either supported format; row padding is ignored.
    fn present(&mut self, frame: &Frame) -> Result<(), Error>;
    /// Damage is relative to the last successfully presented image. Completion
    /// means all device reads/flushes for these rectangles have finished. Images
    /// may exceed output geometry; the top-left output viewport is scanned out.
    /// Damage is bounded by output geometry, never the unused backing extent.
    /// Row padding and cropped Images are accepted. Adapters report any pixel
    /// copies required by their device layout in Presentation::copied_bytes.
    fn present_image(&mut self, image: Image, damage: &[DamageRect]) -> Result<Presentation, Error>;
    /// Submit one owned image. Pending transfers retain all device-visible
    /// backing until completion or quarantine on error. Callers must not submit
    /// another frame or change output generation while a transfer is pending.
    /// Synchronous adapters complete here; this API does not promise that
    /// submission or firmware-control work is nonblocking on every adapter.
    fn begin_present(&mut self, image: Image, damage: &[DamageRect]) -> Result<PresentProgress, Error> {
        self.present_image(image, damage).map(PresentProgress::Complete)
    }
    /// Observe a previously submitted transfer. Complete is returned once;
    /// polling without a pending transfer is an error. Device errors do not
    /// authorize releasing backing that hardware may still access.
    fn poll_present(&mut self) -> Result<PresentProgress, Error> { Err(Error::Device) }

}
pub use Display as DisplayOutput;

pub use aluminos_scene::{DamageRect, image_damage};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presentation { pub copied_bytes: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentProgress { Pending, Complete(Presentation) }
static COPY_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub fn debug_copy_bytes() -> u64 { COPY_BYTES.load(core::sync::atomic::Ordering::Relaxed) }
pub fn record_copy(bytes: u64) { COPY_BYTES.fetch_add(bytes, core::sync::atomic::Ordering::Relaxed); }

/// Safe bounded hardware writer. Implementations must reject invalid offsets
/// even when called directly, and own their mapping for the entire borrow.
pub trait Framebuffer {
    fn info(&self) -> DisplayInfo;
    fn cache_policy(&self) -> CachePolicy;
    fn write_word(&mut self, offset: usize, word: u32) -> Result<(), Error>;
    fn complete(&mut self) -> Result<(), Error>;
}
impl<T: Framebuffer> Display for T {
    fn info(&self) -> DisplayInfo { Framebuffer::info(self) }
    fn cache_policy(&self) -> CachePolicy { Framebuffer::cache_policy(self) }
    fn present(&mut self, frame: &Frame) -> Result<(), Error> {
        let mut error = None;
        present_words(Framebuffer::info(self), frame, |offset, word| {
            if error.is_none() { error = self.write_word(offset, word).err(); }
        })?;
        if let Some(error) = error { return Err(error); }
        self.complete()
    }
    fn present_image(&mut self, image: Image, damage: &[DamageRect]) -> Result<Presentation, Error> {
        let mut error = None;
        let result = present_image_words(Framebuffer::info(self), &image, damage, |offset, word| {
            if error.is_none() { error = self.write_word(offset, word).err(); }
        })?;
        if let Some(error) = error { return Err(error); }
        self.complete()?;
        Ok(result)
    }
}

/// Format visible pixels into aligned words without accessing hardware.
/// `write` receives a BYTE offset from the framebuffer base and an RGB word.
/// Destination padding and unused channel bits remain untouched and zero,
/// respectively. Premultiplied RGB is composited over black by preserving RGB.
/// All frame validation precedes callbacks, including premultiplication checks.
/// The caller supplies write authority and performs publication after success.
pub fn present_words(
    info: DisplayInfo,
    frame: &Frame,
    mut write: impl FnMut(usize, u32),
) -> Result<(), Error> {
    if frame.width() != info.width
        || frame.height() != info.height
    {
        return Err(Error::InvalidFrame);
    }
    let row = usize::try_from(info.width)
        .ok()
        .and_then(|w| w.checked_mul(4))
        .ok_or(Error::InvalidFrame)?;
    let height = usize::try_from(info.height).map_err(|_| Error::InvalidFrame)?;
    let len = frame
        .stride()
        .checked_mul(height)
        .ok_or(Error::InvalidFrame)?;
    if frame.stride() < row || frame.bytes().len() != len {
        return Err(Error::InvalidFrame);
    }
    frame.validate_pixels().map_err(|_| Error::InvalidFrame)?;
    for (y, source) in frame.bytes().chunks_exact(frame.stride()).enumerate() {
        for (x, pixel) in source[..row].chunks_exact(4).enumerate() {
            let (r,b)=match frame.format() {
                PixelFormat::Rgba8Premultiplied=>(pixel[0],pixel[2]),
                PixelFormat::Bgra8Premultiplied=>(pixel[2],pixel[0]),
            };
            let word = (u32::from(r) << info.shifts[0])
                | (u32::from(pixel[1]) << info.shifts[1])
                | (u32::from(b) << info.shifts[2]);
            // DisplayInfo validation proved pitch * height fits usize.
            write(y * info.pitch + x * 4, word);
        }
    }
    record_copy(u64::from(info.width) * u64::from(info.height) * 4);
    Ok(())
}

/// Copy only damage from an already validated immutable Image. All rectangles
/// and geometry are checked before the first callback; source padding is ignored.
pub fn present_image_words(info: DisplayInfo, image: &Image, damage: &[DamageRect],
    mut write: impl FnMut(usize, u32),
) -> Result<Presentation, Error> {
    if image.width() < info.width || image.height() < info.height
        || damage.iter().any(|r| !r.valid(info.width, info.height))
    { return Err(Error::InvalidFrame); }
    let mut copied_bytes = 0u64;
    for rect in damage {
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                let at = y as usize * image.stride() + x as usize * 4;
                let pixel = &image.bytes()[at..at + 4];
                let (r, b) = match image.format() {
                    PixelFormat::Rgba8Premultiplied => (pixel[0], pixel[2]),
                    PixelFormat::Bgra8Premultiplied => (pixel[2], pixel[0]),
                };
                let word = (u32::from(r) << info.shifts[0])
                    | (u32::from(pixel[1]) << info.shifts[1]) | (u32::from(b) << info.shifts[2]);
                write(y as usize * info.pitch + x as usize * 4, word);
                copied_bytes = copied_bytes.saturating_add(4);
            }
        }
    }
    record_copy(copied_bytes);
    Ok(Presentation { copied_bytes })
}
