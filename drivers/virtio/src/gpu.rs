//! Virtio 1.2 §5.7: modern 2D GPU control queue. See SPEC.md for scope.
use crate::{
    Error, Transport, Width,
    pci::{DeviceKind, Modern},
    queue::{Layout, SplitQueue},
};

const HEADER_WORDS: usize = 6;
const DISPLAY_WORDS: usize = HEADER_WORDS + 16 * 6;
// Room for attach_backing scatter entries; no raster pixels enter this queue.
const COMMAND_BYTES: usize = 32768;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scanout {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub enabled: bool,
}

/// Single outstanding fenced command. The transport and queue allocations are
/// quarantined on drop, including initialization failure, just like input/net.
pub struct Driver<T: Transport> {
    transport: Modern<T>,
    control: SplitQueue<T::Memory, 2>,
    cursor: SplitQueue<T::Memory, 2>,
    cursor_notify: u64,
    notify: u64,
    fence: u64,
    scanouts: u32,
    failed: bool,
}
impl<T: Transport> Driver<T> {
    pub fn initialize(backend: T, reset_attempts: usize) -> Result<Self, Error> {
        let mut transport = Modern::discover_device(backend, DeviceKind::Gpu)?;
        let initialized = (|| {
            transport.initialize(reset_attempts)?;
            let mut scanouts = None;
            for _ in 0..8 {
                let generation = transport.generation()?;
                let count = transport.device_read(8, Width::U32)? as u32;
                if generation == transport.generation()? {
                    scanouts = Some(count);
                    break;
                }
            }
            let scanouts = scanouts
                .filter(|n| (1..=16).contains(n))
                .ok_or(Error::Config)?;
            let size = transport.queue_size(0, 2)?;
            if size != 2 {
                return Err(Error::Queue);
            }
            let layout = Layout::new(size, COMMAND_BYTES)?;
            let mut control = SplitQueue::new(transport.allocate(layout)?, layout)?;
            control.before_doorbell();
            let notify = transport.configure_queue(0, size, control.addresses())?;
            let size = transport.queue_size(1, 2)?;
            if size != 2 {
                return Err(Error::Queue);
            }
            let layout = Layout::new(size, 64)?;
            let mut cursor = SplitQueue::new(transport.allocate(layout)?, layout)?;
            cursor.before_doorbell();
            let cursor_notify = transport.configure_queue(1, size, cursor.addresses())?;
            transport.finish()?;
            Ok((control, cursor, notify, cursor_notify, scanouts))
        })();
        match initialized {
            Ok((control, cursor, notify, cursor_notify, scanouts)) => Ok(Self {
                transport,
                control,
                cursor,
                cursor_notify,
                notify,
                fence: 0,
                scanouts,
                failed: false,
            }),
            Err(error) => {
                transport.fail();
                Err(error)
            }
        }
    }

    /// Bounded polling is a bootstrap policy. Exhaustion poisons the driver;
    /// callers cannot mistake a returned descriptor for an unfenced completion.
    fn command(
        &mut self,
        kind: u32,
        payload: &[u32],
        expected: u32,
        response: &mut [u32],
        poll_budget: usize,
    ) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Status);
        }
        if response.len() < HEADER_WORDS
            || response.len() > COMMAND_BYTES / 4
            || payload.len() > COMMAND_BYTES / 4 - HEADER_WORDS
            || poll_budget == 0
        {
            return Err(Error::Bounds);
        }
        let result = (|| {
            if self.transport.status()? != 15 {
                return Err(Error::Status);
            }
            self.fence = self.fence.checked_add(1).ok_or(Error::Bounds)?;
            let header = [kind, 1, self.fence as u32, (self.fence >> 32) as u32, 0, 0];
            for (i, word) in header.iter().chain(payload).enumerate() {
                self.control
                    .write_buffer(0, i * 4, Width::U32, u64::from(*word))?;
            }
            // Poison stale response data before every request.
            for i in 0..response.len() {
                self.control.write_buffer(1, i * 4, Width::U32, 0)?;
            }
            self.control.submit_request(
                0,
                ((HEADER_WORDS + payload.len()) * 4) as u32,
                1,
                (response.len() * 4) as u32,
            )?;
            self.control.before_doorbell();
            self.transport.notify(0, self.notify)?;
            let mut complete = None;
            for _ in 0..poll_budget {
                if let Some(done) = self.control.pop_used()? {
                    complete = Some(done);
                    break;
                }
                core::hint::spin_loop();
            }
            let complete = complete.ok_or(Error::Busy)?;
            if complete.id != 0 || complete.len != (response.len() * 4) as u32 {
                return Err(Error::Queue);
            }
            for (i, word) in response.iter_mut().enumerate() {
                *word = self.control.read_buffer(1, i * 4, Width::U32)? as u32;
            }
            if response[0] != expected
                || response[1] & 1 == 0
                || response[2] != self.fence as u32
                || response[3] != (self.fence >> 32) as u32
            {
                return Err(Error::Config);
            }
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
            self.transport.fail();
        }
        result
    }

    /// Unfenced cursor update. Used-ring return releases descriptor storage,
    /// not a rendering fence. Cursor resources remain alive independently.
    fn cursor_command(&mut self, kind: u32, payload: &[u32; 8], budget: usize) -> Result<(), Error> {
        if self.failed { return Err(Error::Status); }
        if budget == 0 { return Err(Error::Bounds); }
        let result = (|| {
            if self.transport.status()? != 15 { return Err(Error::Status); }
            for (i, word) in [kind, 0, 0, 0, 0, 0].iter().chain(payload).enumerate() {
                self.cursor.write_buffer(0, i * 4, Width::U32, u64::from(*word))?;
            }
            for i in 0..HEADER_WORDS { self.cursor.write_buffer(1, i * 4, Width::U32, 0)?; }
            self.cursor.submit_request(0, 56, 1, 24)?;
            self.cursor.before_doorbell();
            self.transport.notify(1, self.cursor_notify)?;
            for _ in 0..budget {
                if let Some(done) = self.cursor.pop_used()? {
                    if done.id != 0 { return Err(Error::Queue); }
                    // An unfenced command may return no response payload. This
                    // never releases a resource or any application DMA lease.
                    if done.len == 0 { return Ok(()); }
                    if done.len != 24 || self.cursor.read_buffer(1, 0, Width::U32)? != 0x1100 {
                        return Err(Error::Config);
                    }
                    return Ok(());
                }
                core::hint::spin_loop();
            }
            Err(Error::Busy)
        })();
        if result.is_err() { self.failed = true; self.transport.fail(); }
        result
    }

    /// Clear before querying: an event arriving during GET_DISPLAY_INFO remains
    /// pending for the next poll. Never clear unknown device event bits.
    pub fn poll_display_change(&mut self, budget: usize) -> Result<Option<[Scanout; 16]>, Error> {
        if self.failed { return Err(Error::Status); }
        let result = (|| {
            if self.transport.status()? != 15 { return Err(Error::Status); }
            if self.transport.device_read(0, Width::U32)? & 1 == 0 { return Ok(None); }
            self.transport.clear_gpu_display_event()?;
            self.display_info(budget).map(Some)
        })();
        if result.is_err() { self.failed = true; self.transport.fail(); }
        result
    }

    pub fn display_info(&mut self, poll_budget: usize) -> Result<[Scanout; 16], Error> {
        let mut response = [0; DISPLAY_WORDS];
        self.command(0x100, &[], 0x1101, &mut response, poll_budget)?;
        let mut modes = [Scanout::default(); 16];
        for (mode, words) in modes
            .iter_mut()
            .zip(response[HEADER_WORDS..].chunks_exact(6))
        {
            *mode = Scanout {
                x: words[0],
                y: words[1],
                width: words[2],
                height: words[3],
                enabled: words[4] != 0,
            };
        }
        if modes[self.scanouts as usize..].iter().any(|m| m.enabled)
            || modes.iter().any(|m| {
                m.enabled
                    && (m.width == 0
                        || m.height == 0
                        || m.x.checked_add(m.width).is_none()
                        || m.y.checked_add(m.height).is_none())
            })
        {
            self.failed = true;
            self.transport.fail();
            return Err(Error::Config);
        }
        Ok(modes)
    }
}

extern crate alloc;
use alloc::{collections::BTreeMap, vec::Vec};
use aluminos_memory::DmaAddr;
use aluminos_scene::{Image, PixelFormat};
use core::mem::ManuallyDrop;

#[derive(Clone, Copy, Debug)]
pub struct MemoryEntry {
    pub address: DmaAddr,
    pub length: u32,
}

/// Methods are usable only through a SurfaceTransport's certified associated
/// type. An arbitrary implementation alone confers no device authority.
pub trait Backing {
    fn image(&self) -> &Image;
    fn entries(&self) -> &[MemoryEntry];
    fn publish(&mut self);
}

/// Maps existing immutable image storage for this exact device requester.
///
/// # Safety
/// `map_image` must retain the supplied Image's ORIGINAL allocation, not a copy.
/// Entries must cover its bytes in order, excluding surrounding allocation bytes,
/// and must be minted by this transport's admitted DMA domain. Prove RAM/cache
/// attributes, address translation, mask and complete mapped extents. Entries,
/// image metadata and allocation must remain stable until the backing is dropped.
/// `publish` performs real cache publication and DMA ordering for these pages.
/// No mutation or foreign writer may coexist with the retained Image. A mapping
/// error must not expose the allocation to DMA. Drop may unmap/release only this
/// backing; the caller drops it only before attachment or after fenced detach. Leaking the
/// backing must retain all its mappings and allocation owners indefinitely.
pub unsafe trait SurfaceTransport: Transport {
    type Backing: Backing;
    fn map_image(&mut self, image: Image) -> Result<Self::Backing, Error>;
    /// Optional boot-clock diagnostics. Capture before encoding the flush request;
    /// report after its fence so serial logging does not precede host observation.
    fn record_command(&mut self, _scanout_flush: bool) {}
    fn flush_stamp(&self) -> Option<u64> { None }
    fn record_flush(&mut self, _stamp: u64, _resource: u32, _rect: Rect) {}

}

pub use aluminos_display::DamageRect as Rect;
/// Merge consecutive adjacent strips only when their union adds no pixels.
/// Input validation precedes this iterator, so all edge sums are bounded.
fn damage_strips(mut damage: &[Rect]) -> impl Iterator<Item = Rect> + '_ {
    core::iter::from_fn(move || {
        let (&first, rest) = damage.split_first()?;
        let mut rect = first;
        damage = rest;
        while let Some(next) = damage.first() {
            if rect.y == next.y && rect.height == next.height && rect.x + rect.width == next.x {
                rect.width += next.width;
            } else if rect.x == next.x && rect.width == next.width && rect.y + rect.height == next.y {
                rect.height += next.height;
            } else { break; }
            damage = &damage[1..];
        }
        Some(rect)
    })
}

/// Scoped to its ScanoutDevice, like SurfaceId is scoped to a SurfacePool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceId(u32);
struct Resource<B> {
    backing: Option<ManuallyDrop<B>>,
    geometry: (u32, u32, PixelFormat),
    initialized: Option<Rect>,
}
/// Owns scanout resources and their immutable DMA leases. On any incomplete
/// device operation backing is deliberately retained, including on driver drop.
pub struct ScanoutDevice<T: SurfaceTransport> {
    driver: Driver<T>,
    resources: BTreeMap<u32, Resource<T::Backing>>,
    next: u32,
    scanout: u32,
    current: Option<ResourceId>,
}
impl<T: SurfaceTransport> ScanoutDevice<T> {
    pub fn new(driver: Driver<T>, scanout: u32) -> Result<Self, Error> {
        if scanout >= driver.scanouts {
            return Err(Error::Bounds);
        }
        Ok(Self {
            driver,
            resources: BTreeMap::new(),
            next: 1,
            scanout,
            current: None,
        })
    }
    fn nodata(&mut self, kind: u32, payload: &[u32], budget: usize) -> Result<(), Error> {
        self.driver
            .command(kind, payload, 0x1100, &mut [0; HEADER_WORDS], budget)?;
        self.driver.transport.record_command(kind == 0x104);
        Ok(())
    }
    pub fn attach(&mut self, image: Image, budget: usize) -> Result<ResourceId, Error> {
        if self.driver.failed {
            return Err(Error::Status);
        }
        let width = image.width();
        let height = image.height();
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::Bounds)?;
        if width == 0
            || height == 0
            || image.stride() as u64 != u64::from(width) * 4
            || bytes != image.bytes().len() as u64
            || budget == 0
        {
            return Err(Error::Bounds);
        }
        let format = match image.format() {
            PixelFormat::Rgba8Premultiplied => 67,
            PixelFormat::Bgra8Premultiplied => 1,
        };
        let id = self.next;
        self.next = self.next.checked_add(1).ok_or(Error::Bounds)?;
        let (backing, payload) = self.mapped_payload(id, image)?;
        // Retain before the first command. Any subsequent failure, including
        // partial attach, must not release device-addressable storage.
        self.resources.insert(
            id,
            Resource {
                backing: Some(ManuallyDrop::new(backing)),
                geometry: (width, height, if format == 67 { PixelFormat::Rgba8Premultiplied } else { PixelFormat::Bgra8Premultiplied }),
                initialized: None,
            },
        );
        self.nodata(0x101, &[id, format, width, height], budget)?;
        self.nodata(0x106, &payload, budget)?;
        Ok(ResourceId(id))
    }
    fn mapped_payload(&mut self, id: u32, image: Image) -> Result<(T::Backing, Vec<u32>), Error> {
        let bytes = image.bytes().len() as u64;
        let backing = self.driver.transport.map_image(image)?;
        let entries = backing.entries();
        if entries.is_empty()
            || entries.iter().any(|e| {
                e.length == 0 || e.address.get().checked_add(u64::from(e.length)).is_none()
            })
            || entries
                .iter()
                .try_fold(0u64, |sum, e| sum.checked_add(u64::from(e.length)))
                != Some(bytes)
        {
            return Err(Error::Bounds);
        }
        let max_entries = (COMMAND_BYTES - 32) / 16;
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(2 + entries.len().min(max_entries) * 4)
            .map_err(|_| Error::Backend)?;
        payload.extend_from_slice(&[id, 0]);
        for entry in entries {
            // The mapper has certified every original range. Coalesce only
            // consecutive bus ranges, preserving order and exact byte coverage.
            // This changes command encoding, never mappings or Image ownership.
            if payload.len() >= 6 {
                let at=payload.len()-4;
                let address=u64::from(payload[at]) | (u64::from(payload[at+1]) << 32);
                if address.checked_add(u64::from(payload[at+2]))==Some(entry.address.get()) {
                    if let Some(length)=payload[at+2].checked_add(entry.length) {
                        payload[at+2]=length;
                        continue;
                    }
                }
            }
            // The wire limit counts encoded ranges, after adjacent certified
            // pages have been merged. Never grow beyond the command buffer.
            if payload[1] as usize == max_entries { return Err(Error::Bounds); }
            payload.extend_from_slice(&[
                entry.address.get() as u32,
                (entry.address.get() >> 32) as u32,
                entry.length,
                0,
            ]);
            payload[1]+=1;
        }
        Ok((backing, payload))
    }
    /// Preserve the host pixels while releasing guest backing after a fence.
    pub fn detach_image(&mut self, id: ResourceId, budget: usize) -> Result<(), Error> {
        if self.driver.failed { return Err(Error::Status); }
        if self.resources.get(&id.0).ok_or(Error::Bounds)?.backing.is_none() { return Ok(()); }
        self.nodata(0x107, &[id.0, 0], budget)?;
        let backing = self.resources.get_mut(&id.0).ok_or(Error::Bounds)?.backing.take().ok_or(Error::Bounds)?;
        drop(ManuallyDrop::into_inner(backing));
        Ok(())
    }
    pub fn rebind_image(&mut self, id: ResourceId, image: Image, budget: usize) -> Result<(), Error> {
        if self.driver.failed { return Err(Error::Status); }
        let resource = self.resources.get(&id.0).ok_or(Error::Bounds)?;
        if resource.backing.is_some() || resource.geometry != (image.width(), image.height(), image.format())
            || image.stride() as u64 != u64::from(image.width()) * 4 || budget == 0 {
            return Err(Error::Bounds);
        }
        let (backing, payload) = self.mapped_payload(id.0, image)?;
        self.resources.get_mut(&id.0).ok_or(Error::Bounds)?.backing = Some(ManuallyDrop::new(backing));
        self.nodata(0x106, &payload, budget)
    }
    pub fn present(&mut self, id: ResourceId, damage: &[Rect], budget: usize) -> Result<(), Error> {
        let resource=self.resources.get(&id.0).ok_or(Error::Bounds)?;
        let full=Rect{x:0,y:0,width:resource.geometry.0,height:resource.geometry.1};
        self.present_view(id,damage,full,budget)
    }
    fn present_view(&mut self, id: ResourceId, damage: &[Rect], full: Rect, budget: usize) -> Result<(), Error> {
        if self.driver.failed {
            return Err(Error::Status);
        }
        let resource = self.resources.get(&id.0).ok_or(Error::Bounds)?;
        let image = resource.backing.as_ref().ok_or(Error::Bounds)?.image();
        let (width, height, stride) = (image.width(), image.height(), image.stride() as u64);
        let changed_view = resource.initialized != Some(full);
        if budget == 0 || full.x != 0 || full.y != 0 || !full.valid(width,height)
            || damage.iter().any(|r| !r.valid(full.width, full.height))
            || (changed_view && !damage.contains(&full))
            || (self.current != Some(id) && damage.is_empty())
        {
            return Err(Error::Bounds);
        }
        if damage.is_empty() {
            return Ok(());
        }
        self.resources
            .get_mut(&id.0)
            .ok_or(Error::Bounds)?
            .backing.as_mut().ok_or(Error::Bounds)?
            .publish();
        for rect in damage_strips(damage) {
            let offset = u64::from(rect.y) * stride + u64::from(rect.x) * 4;
            let [x, y, w, h] = rect.words();
            self.nodata(
                0x105,
                &[x, y, w, h, offset as u32, (offset >> 32) as u32, id.0, 0],
                budget,
            )?;
        }
        if self.current != Some(id) || changed_view {
            self.nodata(0x103, &[0, 0, full.width, full.height, self.scanout, id.0], budget)?;
            self.current = Some(id);
        }
        let mut stamps = Vec::with_capacity(if self.driver.transport.flush_stamp().is_some() { damage.len() } else { 0 });
        for rect in damage_strips(damage) {
            let [x, y, w, h] = rect.words();
            let stamp = self.driver.transport.flush_stamp();
            self.nodata(0x104, &[x, y, w, h, id.0, 0], budget)?;
            if let Some(stamp) = stamp { stamps.push((stamp, rect)); }
        }
        for (stamp, rect) in stamps { self.driver.transport.record_flush(stamp, id.0, rect); }
        self.resources
            .get_mut(&id.0)
            .ok_or(Error::Bounds)?
            .initialized = Some(full);
        Ok(())
    }
    fn upload_cursor(&mut self, image: Image, budget: usize) -> Result<ResourceId, Error> {
        if image.width() != 64 || image.height() != 64 || image.stride() != 256 || budget == 0 {
            return Err(Error::Bounds);
        }
        let id = self.attach(image, budget)?;
        self.resources.get_mut(&id.0).ok_or(Error::Bounds)?.backing.as_mut().ok_or(Error::Bounds)?.publish();
        self.nodata(0x105, &[0, 0, 64, 64, 0, 0, id.0, 0], budget)?;
        self.detach_image(id, budget)?;
        Ok(id)
    }
    fn cursor(&mut self, resource: ResourceId, position: Option<(u32, u32)>, hot_x: u32, hot_y: u32, update: bool, budget: usize) -> Result<(), Error> {
        if !self.resources.contains_key(&resource.0) || hot_x >= 64 || hot_y >= 64 { return Err(Error::Bounds); }
        let (x, y) = position.unwrap_or((0, 0));
        self.driver.cursor_command(if update || position.is_none() { 0x300 } else { 0x301 },
            &[self.scanout, x, y, 0, if position.is_some() { resource.0 } else { 0 }, hot_x, hot_y, 0], budget)
    }
    pub fn retire(&mut self, id: ResourceId, budget: usize) -> Result<(), Error> {
        if !self.resources.contains_key(&id.0) {
            return Err(Error::Bounds);
        }
        if self.current == Some(id) {
            self.nodata(0x103, &[0, 0, 0, 0, self.scanout, 0], budget)?;
            self.current = None;
        }
        if self.resources.get(&id.0).ok_or(Error::Bounds)?.backing.is_some() {
            self.nodata(0x107, &[id.0, 0], budget)?;
        }
        self.nodata(0x102, &[id.0, 0], budget)?;
        let resource = self.resources.remove(&id.0).ok_or(Error::Bounds)?;
        if let Some(backing) = resource.backing { drop(ManuallyDrop::into_inner(backing)); }
        Ok(())
    }
}

/// Device-independent Display implementation. The host resource persists across
/// paints; guest backing is attached only through each fenced transfer/flush.
/// This permits SurfacePool reuse without losing undamaged host pixels.
pub struct RetainedDisplay<T: SurfaceTransport> {
    device: ScanoutDevice<T>,
    info: aluminos_display::DisplayInfo,
    resource: Option<(ResourceId, PixelFormat, u32, u32)>,
    cursor: Option<(ResourceId, u32, u32)>,
    cursor_position: Option<(u32, u32)>,
    budget: usize,
    repaint: bool,
    connected: bool,
    initial_mode: bool,
}
impl<T: SurfaceTransport> RetainedDisplay<T> {
    pub fn new(device: ScanoutDevice<T>, width: u32, height: u32, budget: usize)
        -> Result<Self, aluminos_display::Error> {
        if budget == 0 { return Err(aluminos_display::Error::InvalidGeometry); }
        Ok(Self { device, info: aluminos_display::DisplayInfo::packed_rgba(width, height)?,
            resource: None, cursor: None, cursor_position: None, budget, repaint: true, connected: true, initial_mode: true })
    }
}
impl<T: SurfaceTransport> aluminos_display::Display for RetainedDisplay<T> {
    fn poll_mode_change(&mut self) -> Result<Option<aluminos_display::DisplayInfo>, aluminos_display::Error> {
        use aluminos_display::Error as E;
        let modes = match self.device.driver.poll_display_change(self.budget).map_err(|_| E::Device)? {
            Some(modes) => modes,
            None if self.initial_mode => self.device.driver.display_info(self.budget).map_err(|_| E::Device)?,
            None => return Ok(None),
        };
        // Initial host preferences need not raise a configuration event. Feed
        // that one discovery through the same typed consumer/repaint path as
        // later events, rather than changing boot-time allocation geometry.
        self.initial_mode = false;
        let mode = modes[self.device.scanout as usize];
        // Preserve the last usable viewport while disconnected.
        if !mode.enabled {
            self.connected = false;
            return Ok(None);
        }
        let info = aluminos_display::DisplayInfo::packed_rgba(mode.width, mode.height)?;
        if info == self.info && self.connected { return Ok(None); }
        if self.cursor_position.is_some() { self.move_cursor(None)?; }
        // A reconnected output may have lost its scanout even at the same
        // dimensions. Keep the resource/retirement ledger, but require a full
        // transfer and SET_SCANOUT before accepting damage-only publication.
        if !self.connected {
            if let Some((id, _, _, _)) = self.resource {
                self.device.resources.get_mut(&id.0).ok_or(E::Device)?.initialized = None;
            }
        }
        self.connected = true;
        self.info = info;
        self.repaint = true;
        Ok(Some(info))
    }
    fn cursor_plane(&self) -> bool { true }
    fn install_cursor(&mut self, image: Image, hot_x: u32, hot_y: u32) -> Result<(), aluminos_display::Error> {
        if self.cursor.is_some() || hot_x >= 64 || hot_y >= 64 { return Err(aluminos_display::Error::InvalidFrame); }
        let id = self.device.upload_cursor(image, self.budget).map_err(|_| aluminos_display::Error::Device)?;
        self.cursor = Some((id, hot_x, hot_y));
        Ok(())
    }
    fn move_cursor(&mut self, position: Option<(u32, u32)>) -> Result<(), aluminos_display::Error> {
        if position.is_some_and(|(x,y)| x >= self.info.width() || y >= self.info.height()) {
            return Err(aluminos_display::Error::InvalidFrame);
        }
        let (id, hot_x, hot_y) = self.cursor.ok_or(aluminos_display::Error::InvalidFrame)?;
        if self.cursor_position == position { return Ok(()); }
        self.device.cursor(id, position, hot_x, hot_y, self.cursor_position.is_none(), self.budget)
            .map_err(|_| aluminos_display::Error::Device)?;
        self.cursor_position = position;
        Ok(())
    }
    fn info(&self) -> aluminos_display::DisplayInfo { self.info }
    fn cache_policy(&self) -> aluminos_display::CachePolicy { aluminos_display::CachePolicy::WriteBack }
    fn present(&mut self, frame: &aluminos_scene::Frame) -> Result<(), aluminos_display::Error> {
        use aluminos_display::Error as E;
        if frame.width() != self.info.width() || frame.height() != self.info.height() {
            return Err(E::InvalidFrame);
        }
        frame.validate_pixels().map_err(|_| E::InvalidFrame)?;
        let row=(frame.width() as usize).checked_mul(4).ok_or(E::InvalidFrame)?;
        let mut owned = aluminos_scene::Frame::new_with_format(frame.width(), frame.height(),
            row, frame.format()).map_err(|_| E::InvalidFrame)?;
        for y in 0..frame.height() as usize {
            owned.bytes_mut()[y*row..(y+1)*row]
                .copy_from_slice(&frame.bytes()[y*frame.stride()..y*frame.stride()+row]);
        }
        aluminos_display::record_copy(row as u64*u64::from(frame.height()));
        let image = owned.freeze().map_err(|_| E::InvalidFrame)?;
        self.present_image(image, &[Rect { x: 0, y: 0, width: frame.width(), height: frame.height() }])?;
        Ok(())
    }
    fn present_image(&mut self, image: Image, damage: &[Rect])
        -> Result<aluminos_display::Presentation, aluminos_display::Error> {
        use aluminos_display::Error as E;
        let full = Rect { x: 0, y: 0, width: self.info.width(), height: self.info.height() };
        let replace = self.resource.is_none_or(|(_, format,w,h)| (format,w,h) != (image.format(),image.width(),image.height()));
        if image.width() < full.width || image.height() < full.height
            || damage.iter().any(|r| !r.valid(full.width, full.height))
            || ((replace || self.repaint) && !damage.contains(&full)) { return Err(E::InvalidFrame); }
        if damage.is_empty() { return Ok(aluminos_display::Presentation::default()); }
        if image.stride() as u64 != u64::from(image.width())*4 {
            // virtio 2D has an implicit packed resource stride. Arbitrary Image
            // row padding uses an explicit counted adapter; the packed browser
            // SurfacePool path above remains its original zero-copy allocation.
            let row=(image.width() as usize).checked_mul(4).ok_or(E::InvalidFrame)?;
            let mut packed=aluminos_scene::Frame::new_with_format(image.width(),image.height(),row,image.format())
                .map_err(|_|E::InvalidFrame)?;
            let mut copied=0u64;
            for rect in damage {
                let bytes=rect.width as usize*4;
                for y in rect.y..rect.y+rect.height {
                    let source=y as usize*image.stride()+rect.x as usize*4;
                    let target=y as usize*row+rect.x as usize*4;
                    packed.bytes_mut()[target..target+bytes].copy_from_slice(&image.bytes()[source..source+bytes]);
                    copied+=bytes as u64;
                }
            }
            aluminos_display::record_copy(copied);
            let mut result=self.present_image(packed.freeze().map_err(|_|E::InvalidFrame)?,damage)?;
            result.copied_bytes=result.copied_bytes.saturating_add(copied);
            return Ok(result);
        }
        if replace {
            if let Some((old, _, _, _)) = self.resource.take() {
                self.device.retire(old, self.budget).map_err(|_| E::Device)?;
            }
            let (format,width,height) = (image.format(),image.width(),image.height());
            let id = self.device.attach(image, self.budget).map_err(|_| E::Device)?;
            self.resource = Some((id, format,width,height));
        } else {
            self.device.rebind_image(self.resource.ok_or(E::Device)?.0, image, self.budget)
                .map_err(|_| E::Device)?;
        }
        let id = self.resource.ok_or(E::Device)?.0;
        self.device.present_view(id, damage, full, self.budget).map_err(|_| E::Device)?;
        self.device.detach_image(id, self.budget).map_err(|_| E::Device)?;
        self.repaint = false;
        Ok(aluminos_display::Presentation { copied_bytes: 0 })
    }
}
