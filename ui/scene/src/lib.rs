#![no_std]
#![deny(unsafe_code)]
//! System-owned retained geometry; direct calls, no display or window policy.
extern crate alloc;

mod scene_ffi;
use scene_ffi as ffi;
pub use scene_ffi::{Area as DamageRect, Rect};

pub mod composition;
pub mod damage_rows;
pub mod gpu;
pub mod surface;
pub use damage_rows::{DamageRegion, DamageRows};
pub use gpu::{GpuImage, GpuImageDomain, GpuImageRetirement};
pub use surface::{SurfaceError, SurfaceId, SurfacePool};

use alloc::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    vec::Vec,
};

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidNode,
    IdExhausted,
    InvalidFrame,
    GpuImageRequiresBackend,
    InvalidPremultipliedPixel,
    NoSpace,
}

/// Opaque identity scoped to its originating Scene. Never reused in that scene.
/// Not a permission token: the future system facade must enforce app ownership
/// and keep IDs from different scenes separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(u64);

impl NodeId {
    pub const fn raw(self) -> u64 {
        self.0
    }

    pub const fn from_raw(raw: u64) -> Self {
        assert!(raw != 0);
        Self(raw)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Straight (unassociated), linear numeric RGBA8 channels. No color conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Content {
    Group,
    /// Exact-size pixels; position and clips apply without scaling.
    Image(Image),
    /// Immutable backend-owned image; no CPU pixel storage.
    GpuImage(GpuImage),
    /// Immutable leaf images in local draw order.
    Images(Vec<(Point, Image)>),
    GpuImages(Vec<(Point, GpuImage)>),
    Solid {
        width: u32,
        height: u32,
        color: Color,
    },
}

/// Position is relative to the parent. Clip is local to this node and clips
/// both its content and descendants. Content bounds do not clip children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub position: Point,
    pub clip: Option<Rect>,
    pub content: Content,
}

impl Node {
    pub const fn group() -> Self {
        Self {
            position: Point { x: 0, y: 0 },
            clip: None,
            content: Content::Group,
        }
    }
}

// Stable borrows for get(), roots() and children(). The registry owns the
// tree, including sibling links, style and held subtree identities.
#[derive(Clone)]
struct Entry {
    node: Node,
    children: Vec<NodeId>,
}

pub const SHADOW_SPREAD: u32 = 4;
pub const SHADOW_OFFSET_Y: u32 = 2;

pub fn rounded_contains(bounds: Rect, radius: u8, point: Point) -> bool {
    ffi::sg_rounded_contains(bounds, radius, point.x, point.y)
}

pub fn rounded_bands(width: u32, height: u32, radius: u8) -> impl Iterator<Item = Rect> {
    let mut row = 0;
    core::iter::from_fn(move || {
        let band = ffi::sg_band(width, height, radius, row);
        if band.height == 0 {
            return None;
        }
        row += band.height;
        Some(Rect {
            x: band.x as i32,
            y: band.y as i32,
            width: band.width,
            height: band.height,
        })
    })
}

fn batch<T>(kind: u32, items: &[(Point, T)], handle: impl Fn(&T) -> u64) -> Result<ffi::Lease> {
    let mut small = [ffi::Placement::default(); 32];
    let mut large = Vec::new();
    let placements = if items.len() <= small.len() {
        &mut small[..items.len()]
    } else {
        large.try_reserve_exact(items.len()).map_err(|_| Error::NoSpace)?;
        large.resize(items.len(), ffi::Placement::default());
        &mut large[..]
    };
    for (out, (p, image)) in placements.iter_mut().zip(items) {
        *out = ffi::Placement {
            image: handle(image),
            x: p.x,
            y: p.y,
        };
    }
    ffi::Lease::prepare(kind, placements)
}

impl Node {
    fn submit<T>(&self, send: impl FnOnce(ffi::Node) -> Result<T>) -> Result<T> {
        let mut n = ffi::Node {
            x: self.position.x,
            y: self.position.y,
            clipped: self.clip.is_some().into(),
            clip: self.clip.unwrap_or_default(),
            ..ffi::Node::default()
        };
        let prepared;
        match &self.content {
            Content::Group => (),
            Content::Solid { width, height, color } => {
                n.kind = 1;
                n.width = *width;
                n.height = *height;
                n.color = u32::from_le_bytes([color.r, color.g, color.b, color.a]);
            }
            Content::Image(im) => {
                n.kind = 2;
                n.image = im.handle();
            }
            Content::GpuImage(im) => {
                n.kind = 3;
                n.image = im.handle();
            }
            Content::Images(items) => {
                n.kind = 4;
                prepared = batch(n.kind, items, Image::handle)?;
                n.image = prepared.id();
            }
            Content::GpuImages(items) => {
                n.kind = 5;
                prepared = batch(n.kind, items, GpuImage::handle)?;
                n.image = prepared.id();
            }
        }
        send(n)
    }
}

pub struct Scene {
    handle: u64,
    nodes: BTreeMap<NodeId, Entry>,
    roots: Vec<NodeId>,
}

impl Drop for Scene {
    fn drop(&mut self) {
        ffi::sg_destroy(self.handle);
    }
}

impl Clone for Scene {
    fn clone(&self) -> Self {
        Self {
            nodes: self.nodes.clone(),
            roots: self.roots.clone(),
            handle: ffi::issued(ffi::sg_clone(self.handle)).expect("clone scene"),
        }
    }
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        Self {
            handle: ffi::issued(ffi::sg_create()).expect("create scene"),
            nodes: BTreeMap::new(),
            roots: Vec::new(),
        }
    }

    fn entry(&self, id: NodeId) -> Result<ffi::Entry> {
        let e = ffi::sg_get(self.handle, id.0);
        if e.id == ffi::NONE || e.id != id.0 {
            return Err(Error::InvalidNode);
        }
        Ok(e)
    }

    pub fn set_clip_radius(&mut self, id: NodeId, radius: u8) -> Result<()> {
        ffi::status(ffi::sg_style(
            self.handle,
            id.0,
            radius,
            self.entry(id)?.shadow != 0,
        ))
    }

    pub fn clip_radius(&self, id: NodeId) -> Option<u8> {
        Some(self.entry(id).ok()?.radius)
    }

    pub fn set_root_opacity(&mut self, id: NodeId, opacity: u8) -> Result<()> {
        ffi::status(ffi::sg_set_root_opacity(self.handle, id.0, opacity))
    }

    pub fn root_opacity(&self, id: NodeId) -> Option<u8> {
        Some(self.entry(id).ok()?.opacity)
    }

    pub fn set_shadow(&mut self, id: NodeId, enabled: bool) -> Result<()> {
        ffi::status(ffi::sg_style(self.handle, id.0, self.entry(id)?.radius, enabled))
    }

    pub fn has_gpu_images(&self) -> bool {
        ffi::sg_has_gpu(self.handle)
    }

    pub fn insert(&mut self, parent: Option<NodeId>, node: Node) -> Result<NodeId> {
        if let Some(p) = parent {
            self.get(p)?;
        }
        let parent = parent.map_or(ffi::NONE, NodeId::raw);
        let id = NodeId(node.submit(|n| ffi::issued(ffi::sg_insert(self.handle, parent, n)))?);
        self.nodes.insert(
            id,
            Entry {
                node,
                children: Vec::new(),
            },
        );
        self.siblings(parent).push(id);
        Ok(id)
    }

    pub fn get(&self, id: NodeId) -> Result<&Node> {
        self.nodes.get(&id).map(|e| &e.node).ok_or(Error::InvalidNode)
    }

    pub fn update(&mut self, id: NodeId, node: Node) -> Result<()> {
        let entry = self.nodes.get_mut(&id).ok_or(Error::InvalidNode)?;
        node.submit(|n| ffi::status(ffi::sg_update(self.handle, id.0, n)))?;
        entry.node = node;
        Ok(())
    }

    pub fn holds_frame(&self, root: NodeId) -> bool {
        self.entry(root).is_ok_and(|e| e.held != ffi::NONE)
    }

    pub fn hold_frame(&mut self, root: NodeId, source: NodeId) -> Result<()> {
        let old = self.entry(root)?.held;
        let held = self.entry(source)?.held;
        let base = if held == ffi::NONE { source } else { NodeId(held) };
        ffi::status(ffi::sg_hold_frame(self.handle, root.0, source.0))?;
        // Pair the new links with their borrowed sources before retiring the
        // old views. The source may itself be the previous held subtree.
        let first = NodeId(self.entry(root)?.held);
        let mut pending = alloc::vec![(first, base)];
        while let Some((id, from)) = pending.pop() {
            let e = self.entry(id)?;
            let mut node = self.nodes[&from].node.clone();
            node.position = Point {
                x: e.node.x,
                y: e.node.y,
            };
            let mut children = Vec::new();
            let mut child = e.first;
            for &original in &self.nodes[&from].children {
                children.push(NodeId(child));
                pending.push((NodeId(child), original));
                child = ffi::sg_get(self.handle, child).next;
            }
            self.nodes.insert(id, Entry { node, children });
        }
        self.discard(old);
        self.refresh(root.0);
        Ok(())
    }

    pub fn release_frame(&mut self, root: NodeId) -> Result<()> {
        let old = self.entry(root)?.held;
        ffi::status(ffi::sg_hold_frame(self.handle, root.0, ffi::NONE))?;
        if old != ffi::NONE {
            self.discard(old);
            self.refresh(root.0);
        }
        Ok(())
    }

    fn siblings(&mut self, parent: u64) -> &mut Vec<NodeId> {
        if parent == ffi::NONE {
            &mut self.roots
        } else {
            &mut self.nodes.get_mut(&NodeId(parent)).expect("live parent").children
        }
    }

    fn refresh(&mut self, parent: u64) {
        let handle = self.handle;
        let e = ffi::sg_get(handle, parent);
        let mut next = if parent == ffi::NONE { e.id } else { e.first };
        let ids = self.siblings(parent);
        ids.clear();
        while next != ffi::NONE {
            ids.push(NodeId(next));
            next = ffi::sg_get(handle, next).next;
        }
    }

    pub fn raise(&mut self, id: NodeId) -> Result<()> {
        let parent = self.entry(id)?.parent;
        ffi::status(ffi::sg_raise(self.handle, id.0))?;
        self.refresh(parent);
        Ok(())
    }

    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    pub fn children(&self, id: NodeId) -> Result<&[NodeId]> {
        self.nodes
            .get(&id)
            .map(|e| e.children.as_slice())
            .ok_or(Error::InvalidNode)
    }

    fn discard(&mut self, id: u64) {
        if id == ffi::NONE {
            return;
        }
        let mut pending = self.nodes.remove(&NodeId(id)).expect("retired node").children;
        while let Some(child) = pending.pop() {
            pending.extend(self.nodes.remove(&child).expect("retired child").children);
        }
    }

    pub fn remove(&mut self, id: NodeId) -> Result<()> {
        let parent = self.entry(id)?.parent;
        ffi::status(ffi::sg_remove(self.handle, id.0))?;
        self.discard(id.0);
        self.refresh(parent);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8Premultiplied,
    Bgra8Premultiplied,
}

impl PixelFormat {
    fn decode(value: u32) -> Self {
        match value {
            0 => Self::Rgba8Premultiplied,
            1 => Self::Bgra8Premultiplied,
            _ => unreachable!(),
        }
    }
}

fn frame_error(error: SurfaceError) -> Error {
    match error {
        SurfaceError::Frame(e) => e,
        SurfaceError::IdExhausted => Error::IdExhausted,
        SurfaceError::Capacity => Error::NoSpace,
        _ => panic!("unexpected frame state {error:?}"),
    }
}

/// Exclusive CPU storage. Stride includes padding, in bytes.
#[derive(Debug)]
pub struct Frame {
    width: u32,
    height: u32,
    stride: usize,
    bytes: ffi::Surface,
    original: Option<Vec<u8>>,
    format: PixelFormat,
    validated_pixels: bool,
    known_opaque: bool,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.stride == other.stride
            && self.format == other.format
            && self.bytes() == other.bytes()
    }
}
impl Eq for Frame {}

impl Frame {
    pub fn new(width: u32, height: u32, stride: usize) -> Result<Self> {
        Self::new_with_format(width, height, stride, PixelFormat::Rgba8Premultiplied)
    }

    pub fn new_with_format(width: u32, height: u32, stride: usize, format: PixelFormat) -> Result<Self> {
        let g = ffi::Geometry::new(width, height, stride, format);
        let bytes = ffi::Surface::create(Arc::new(ffi::Pool::new(1)?), g, true).map_err(frame_error)?;
        Ok(Self::from_surface(g, bytes))
    }

    fn from_surface(g: ffi::Geometry, bytes: ffi::Surface) -> Self {
        Self {
            width: g.width,
            height: g.height,
            stride: g.stride,
            format: PixelFormat::decode(g.format),
            bytes,
            original: None,
            validated_pixels: true,
            known_opaque: false,
        }
    }

    /// Keep the caller's packed allocation accessible at its original address.
    /// The registry accepts borrowed input only and owns its raster copy.
    pub fn from_bgrx(width: u32, height: u32, mut bytes: Vec<u8>) -> Result<Image> {
        let g = ffi::Geometry::new(width, height, width as usize * 4, PixelFormat::Bgra8Premultiplied);
        let lease = ffi::Lease::bgrx(g, &bytes)?;
        bytes.copy_from_slice(lease.bytes());
        Ok(Image::new(lease, Some(bytes)))
    }

    /// Copy visible rows without producer padding. Defer validation until freeze.
    pub fn copy_rows(
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
        source: &[u8],
    ) -> Result<Self> {
        let row = width as usize * 4;
        let size = stride.checked_mul(height as usize).ok_or(Error::InvalidFrame)?;
        if width == 0 || height == 0 || stride < row || size > source.len() {
            return Err(Error::InvalidFrame);
        }
        let mut frame = Self::new_with_format(width, height, row, format)?;
        for (src, dst) in source[..size]
            .chunks_exact(stride)
            .zip(frame.bytes_mut().chunks_exact_mut(row))
        {
            dst.copy_from_slice(&src[..row]);
        }
        Ok(frame)
    }

    fn finish(&mut self) -> core::result::Result<(), SurfaceError> {
        if let Some(original) = &self.original {
            self.bytes.copy_from_slice(original);
        }
        self.bytes.finish()
    }

    pub fn freeze(mut self) -> Result<Image> {
        self.finish().map_err(frame_error)?;
        Ok(Image::new(self.bytes.read().map_err(frame_error)?, self.original))
    }

    pub fn validate_pixels(&self) -> Result<()> {
        if self.validated_pixels {
            return Ok(());
        }
        ffi::validate(
            ffi::Geometry::new(self.width, self.height, self.stride, self.format),
            self.bytes(),
        )
    }

    #[cfg(test)]
    fn validate_opacity(&self) -> Result<bool> {
        ffi::validate(
            ffi::Geometry::new(self.width, self.height, self.stride, self.format),
            self.bytes(),
        )?;
        Ok(self.width == 0
            || self.bytes().chunks_exact(self.stride).all(|row| {
                row[..self.width as usize * 4]
                    .chunks_exact(4)
                    .all(|p| p[3] == 255)
            }))
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn stride(&self) -> usize {
        self.stride
    }
    pub fn format(&self) -> PixelFormat {
        self.format
    }
    pub fn bytes(&self) -> &[u8] {
        self.original.as_deref().unwrap_or(&self.bytes)
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.validated_pixels = false;
        self.known_opaque = false;
        self.original.as_deref_mut().unwrap_or(&mut self.bytes)
    }
}

#[derive(Debug)]
struct Published {
    lease: ffi::Lease,
    original: Option<Vec<u8>>,
}

impl Published {
    fn bytes(&self) -> &[u8] {
        self.original.as_deref().unwrap_or_else(|| self.lease.bytes())
    }
}

/// Clones share a publication. A cropped lease retains its parent allocation.
#[derive(Clone, Debug)]
pub struct Image {
    frame: Arc<Published>,
    opaque: bool,
    region: Option<ffi::Lease>,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        let a = self.view().item();
        let b = other.view().item();
        a.region == b.region
            && a.format == b.format
            && a.stride == b.stride
            && self.opaque == other.opaque
            && (a.publication == b.publication || self.frame.bytes() == other.frame.bytes())
    }
}
impl Eq for Image {}

/// A cache key that cannot pin producer storage.
#[derive(Clone, Debug)]
pub struct ImagePublication {
    frame: Weak<Published>,
    key: u64,
    area: DamageRect,
}

impl ImagePublication {
    pub fn matches(&self, image: &Image) -> bool {
        let im = image.view().item();
        self.key == im.publication && self.area == im.region
    }

    pub fn image(&self) -> Option<Image> {
        if let Some(frame) = self.frame.upgrade() {
            let im = frame.lease.item();
            let image = Image {
                frame,
                opaque: im.opaque != 0,
                region: None,
            };
            if self.area == im.region {
                return Some(image);
            }
            return image
                .region(
                    self.area.x - im.region.x,
                    self.area.y - im.region.y,
                    self.area.width,
                    self.area.height,
                )
                .ok();
        }
        Some(Image::new(ffi::Lease::recover(self.key, self.area)?, None))
    }
}

impl Image {
    fn new(lease: ffi::Lease, original: Option<Vec<u8>>) -> Self {
        let opaque = lease.item().opaque != 0;
        Self {
            frame: Arc::new(Published { lease, original }),
            opaque,
            region: None,
        }
    }

    fn view(&self) -> &ffi::Lease {
        self.region.as_ref().unwrap_or(&self.frame.lease)
    }
    fn handle(&self) -> u64 {
        self.view().id()
    }

    pub fn publication(&self) -> ImagePublication {
        let im = self.view().item();
        ImagePublication {
            frame: Arc::downgrade(&self.frame),
            key: im.publication,
            area: im.region,
        }
    }
    pub fn same_publication(&self, other: &Self) -> bool {
        self.publication().matches(other)
    }
    pub fn is_opaque(&self) -> bool {
        self.opaque
    }

    pub fn try_into_frame(self) -> core::result::Result<Frame, Self> {
        if self.region.is_some() || Arc::strong_count(&self.frame) != 1 {
            return Err(self);
        }
        let Ok(pool) = ffi::Pool::new(1) else {
            return Err(self);
        };
        let mut owned = Arc::try_unwrap(self.frame).map_err(|frame| Self {
            frame,
            opaque: self.opaque,
            region: None,
        })?;
        let im = owned.lease.item();
        let Ok(bytes) = ffi::Surface::adopt(Arc::new(pool), &mut owned.lease) else {
            return Err(Self::new(owned.lease, owned.original));
        };
        Ok(Frame {
            width: im.region.width,
            height: im.region.height,
            stride: im.stride,
            format: PixelFormat::decode(im.format),
            bytes,
            original: owned.original,
            validated_pixels: true,
            known_opaque: self.opaque,
        })
    }

    pub fn width(&self) -> u32 {
        self.view().item().region.width
    }
    pub fn height(&self) -> u32 {
        self.view().item().region.height
    }
    pub fn stride(&self) -> usize {
        self.view().item().stride
    }
    pub fn format(&self) -> PixelFormat {
        PixelFormat::decode(self.view().item().format)
    }

    pub fn bytes(&self) -> &[u8] {
        if self.frame.original.is_some() && self.region.is_some() {
            let im = self.view().item();
            let offset = im.region.y as usize * im.stride + im.region.x as usize * 4;
            return &self.frame.bytes()[offset..offset + im.length];
        }
        match &self.region {
            Some(view) => view.bytes(),
            None => self.frame.bytes(),
        }
    }

    pub fn region(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        let area = DamageRect::new(x, y, width, height);
        let view = self.view().region(area, false)?;
        let im = view.item();
        if im.region == self.view().item().region {
            return Ok(self.clone());
        }
        Ok(Self {
            frame: self.frame.clone(),
            opaque: im.opaque != 0,
            region: Some(view),
        })
    }
}

/// Backend substitution boundary. Render replaces the complete frame, clears
/// padding and unused pixels to zero, and preserves its allocation and geometry.
/// CpuRenderer writes RGBA premultiplied output and sets its format accordingly.
/// Presentation/device synchronization belongs to the future display backend.
pub trait Renderer {
    fn render(&mut self, scene: &Scene, frame: &mut Frame);
}

pub struct CpuRenderer;

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Bounds {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

#[cfg(test)]
impl Bounds {
    fn rect(x: i64, y: i64, width: u32, height: u32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(i64::from(width)),
            bottom: y.saturating_add(i64::from(height)),
        }
    }
    fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

impl Renderer for CpuRenderer {
    fn render(&mut self, scene: &Scene, frame: &mut Frame) {
        self.paint(scene, frame, 0, &[]).expect("CPU composition");
    }
}

impl CpuRenderer {
    pub fn render_damage(&mut self, scene: &Scene, frame: &mut Frame, damage: &[Rect]) -> Result<()> {
        self.paint(scene, frame, 1, damage)
    }

    pub fn composite_damage(&mut self, scene: &Scene, frame: &mut Frame, damage: &[Rect]) -> Result<()> {
        self.paint(scene, frame, 2, damage)
    }

    fn paint(&mut self, scene: &Scene, frame: &mut Frame, mode: u32, damage: &[Rect]) -> Result<()> {
        Self::repaint(frame, mode, damage, |surface| {
            surface.render(scene.handle, mode, damage)
        })
    }

    fn repaint(
        frame: &mut Frame,
        mode: u32,
        damage: &[Rect],
        render: impl FnOnce(&mut ffi::Surface) -> Result<u32>,
    ) -> Result<()> {
        let validated = core::mem::take(&mut frame.validated_pixels);
        let opaque = core::mem::take(&mut frame.known_opaque);
        if let Some(original) = &frame.original {
            frame.bytes.copy_from_slice(original);
        }
        let result = render(&mut frame.bytes);
        if let Some(original) = &mut frame.original {
            original.copy_from_slice(&frame.bytes);
        }
        let proof = result?;
        if mode == 0 {
            frame.format = PixelFormat::Rgba8Premultiplied;
        }
        frame.validated_pixels = proof & 1 != 0 || (mode != 0 && validated);
        // Mapping a writer clears the registry's prior proof. An opaque base
        // survives source-over. Only cleared pixels need checking after repair.
        frame.known_opaque = proof & 2 != 0
            || (opaque
                && match mode {
                    1 => damage.iter().all(|&change| frame.opaque_damage(change)),
                    2 => true,
                    _ => false,
                });
        Ok(())
    }
}

impl Frame {
    fn opaque_damage(&self, change: Rect) -> bool {
        let view = Rect {
            width: self.width,
            height: self.height,
            ..Rect::default()
        };
        let Some(area) = DamageRegion::clipped(view, change).bounding_rect(self.width, self.height) else {
            return true;
        };
        (area.y..area.bottom()).all(|y| {
            let at = y as usize * self.stride + area.x as usize * 4;
            self.bytes()[at..at + area.width as usize * 4]
                .chunks_exact(4)
                .all(|p| p[3] == 255)
        })
    }
}

#[cfg(test)]
#[path = "../tests/composition_oracle.inc"]
mod composition_oracle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_views_follow_native_ids_and_retire_with_the_last_packet() {
        let (image, retirement) = GpuImageDomain::default()
            .publish(8, 8, PixelFormat::Rgba8Premultiplied)
            .unwrap();
        let mut scene = Scene::new();
        let root = scene.insert(None, Node::group()).unwrap();
        let source = scene.insert(None, Node::group()).unwrap();
        assert_eq!(NodeId::from_raw(source.raw()), source);
        scene
            .insert(
                Some(source),
                Node {
                    content: Content::GpuImage(image),
                    ..Node::group()
                },
            )
            .unwrap();
        scene.hold_frame(root, source).unwrap();
        let old = scene.children(root).unwrap()[0];
        scene.hold_frame(root, root).unwrap();
        assert_eq!(scene.get(old), Err(Error::InvalidNode));
        let copy = scene.children(root).unwrap()[0];
        let child = scene.children(copy).unwrap()[0];
        scene.remove(source).unwrap();
        let mut snapshot = scene.clone();
        scene.release_frame(root).unwrap();
        assert!(scene.children(root).unwrap().is_empty());
        assert_eq!(scene.get(child), Err(Error::InvalidNode));
        let packet = snapshot.capture_composition(8, 8).unwrap();
        assert_eq!(packet.draws().next().unwrap().id.node, child);
        snapshot.remove(copy).unwrap();
        assert!(!snapshot.holds_frame(root));
        assert!(!retirement.retired());
        drop(packet);
        assert!(retirement.retired());
    }

    #[test]
    fn adopted_unfinished_pixels_keep_their_address_and_outlive_the_pool() {
        let mut frame = Frame::new(1, 1, 4).unwrap();
        frame.bytes_mut()[0] = 9;
        let address = frame.bytes().as_ptr();
        let mut pool = SurfacePool::new(1);
        let id = pool.adopt_writer(frame).unwrap();
        assert_eq!(
            pool.create(1, 1, 4, PixelFormat::Rgba8Premultiplied),
            Err(SurfaceError::Capacity)
        );
        assert_eq!(
            pool.finish_write(id),
            Err(SurfaceError::Frame(Error::InvalidPremultipliedPixel))
        );
        pool.writing_frame(id).unwrap().bytes_mut()[3] = 255;
        pool.finish_write(id).unwrap();
        let reader = pool.image(id).unwrap();
        let key = reader.publication();
        drop(reader);
        let recovered = key.image().unwrap();
        assert_eq!(pool.begin_write(id).unwrap_err(), SurfaceError::RetainedReaders);
        drop(pool);
        assert_eq!(recovered.bytes(), &[9, 0, 0, 255]);
        assert_eq!(recovered.try_into_frame().unwrap().bytes().as_ptr(), address);
        assert!(key.image().is_none());
    }

    #[test]
    fn copied_rows_preserve_format_strip_padding_and_validate_pixels() {
        for format in [PixelFormat::Rgba8Premultiplied, PixelFormat::Bgra8Premultiplied] {
            let mut source = [3, 2, 1, 4, 255, 255, 255, 0, 7, 6, 5, 8, 255, 255, 255, 0];
            let image = Frame::copy_rows(1, 2, 8, format, &source)
                .unwrap()
                .freeze()
                .unwrap();
            assert_eq!(image.format(), format);
            assert_eq!(image.stride(), 4);
            assert_eq!(image.bytes(), &[3, 2, 1, 4, 7, 6, 5, 8]);
            source[0] = 255;
            assert_eq!(image.bytes()[0], 3);
            assert_eq!(
                Frame::copy_rows(1, 2, 8, format, &source).unwrap().freeze(),
                Err(Error::InvalidPremultipliedPixel)
            );
            assert!(Frame::copy_rows(2, 2, 7, format, &source).is_err());
            assert!(Frame::copy_rows(1, 3, 8, format, &source).is_err());
            assert!(Frame::copy_rows(1, 2, usize::MAX, format, &source).is_err());
            assert!(Frame::copy_rows(0, 2, 8, format, &source).is_err());
            let packed = Frame::copy_rows(1, 2, 4, format, image.bytes())
                .unwrap()
                .freeze()
                .unwrap();
            assert_eq!(packed.bytes(), image.bytes());
        }
    }

    #[test]
    fn opacity_proof_tracks_coverage_damage_and_exclusive_mutation() {
        let mut scene = Scene::new();
        let background = scene
            .insert(
                None,
                Node {
                    position: Point { x: -1, y: 0 },
                    content: Content::Solid {
                        width: 9,
                        height: 4,
                        color: Color::rgba(20, 30, 40, 255),
                    },
                    ..Node::group()
                },
            )
            .unwrap();
        scene
            .insert(
                None,
                Node {
                    position: Point { x: 1, y: 1 },
                    content: Content::Solid {
                        width: 2,
                        height: 2,
                        color: Color::rgba(90, 20, 10, 128),
                    },
                    ..Node::group()
                },
            )
            .unwrap();
        for format in [PixelFormat::Rgba8Premultiplied, PixelFormat::Bgra8Premultiplied] {
            let mut frame = Frame::new_with_format(8, 4, 40, format).unwrap();
            if format == PixelFormat::Rgba8Premultiplied {
                CpuRenderer.render(&scene, &mut frame);
            } else {
                CpuRenderer
                    .render_damage(
                        &scene,
                        &mut frame,
                        &[Rect {
                            x: 0,
                            y: 0,
                            width: 8,
                            height: 4,
                        }],
                    )
                    .unwrap();
                frame = frame.freeze().unwrap().try_into_frame().unwrap();
            }
            assert_eq!(frame.format(), format);
            assert!(frame.known_opaque);
            assert_eq!(frame.validate_opacity(), Ok(true));
            let pixels = frame.bytes().to_vec();
            let image = frame.freeze().unwrap();
            assert!(image.is_opaque());
            assert_eq!(image.bytes(), pixels);
            let mut frame = image.try_into_frame().unwrap();
            let damage = Rect {
                x: 2,
                y: 1,
                width: 2,
                height: 2,
            };
            CpuRenderer.render_damage(&scene, &mut frame, &[damage]).unwrap();
            assert!(frame.known_opaque);
            assert_eq!(frame.validate_opacity(), Ok(true));
            CpuRenderer
                .composite_damage(&Scene::new(), &mut frame, &[damage])
                .unwrap();
            assert!(frame.known_opaque);
            CpuRenderer
                .render_damage(&Scene::new(), &mut frame, &[damage])
                .unwrap();
            assert!(!frame.known_opaque);
            assert_eq!(frame.validate_opacity(), Ok(false));
            assert!(!frame.freeze().unwrap().is_opaque());
        }
        let mut frame = Frame::new(8, 4, 40).unwrap();
        let mut clipped = scene.get(background).unwrap().clone();
        clipped.clip = Some(Rect {
            x: 1,
            y: 0,
            width: 7,
            height: 4,
        });
        scene.update(background, clipped).unwrap();
        CpuRenderer.render(&scene, &mut frame);
        assert!(!frame.known_opaque);
        assert!(!frame.freeze().unwrap().is_opaque());
        let mut frame = Frame::new(1, 1, 4).unwrap();
        frame.bytes_mut().copy_from_slice(&[7, 8, 9, 255]);
        let mut frame = frame.freeze().unwrap().try_into_frame().unwrap();
        assert!(frame.known_opaque);
        frame.bytes_mut()[3] = 0;
        assert!(!frame.known_opaque);
        assert_eq!(frame.freeze(), Err(Error::InvalidPremultipliedPixel));
    }

    #[test]
    fn interrupted_repaint_never_leaves_a_stale_opacity_proof() {
        extern crate std;
        let scene = Scene::new();
        for mode in [0, 1] {
            let mut frame = Frame::new(2, 2, 8).unwrap();
            frame.bytes_mut().fill(255);
            let mut frame = frame.freeze().unwrap().try_into_frame().unwrap();
            assert!(frame.known_opaque);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let damage = [Rect {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                }];
                CpuRenderer::repaint(&mut frame, mode, &damage, |surface| {
                    surface.render(scene.handle, mode, &damage).unwrap();
                    panic!("interrupted before returning the new proof");
                })
                .unwrap();
            }));
            assert!(result.is_err());
            assert!(!frame.known_opaque);
            assert!(!frame.freeze().unwrap().is_opaque());
        }
    }

    #[test]
    fn pixel_validation_proof_is_revoked_by_mutation_and_restored_by_composition() {
        let mut frame = Frame::new(2, 1, 12).unwrap();
        let untouched = Frame::new(2, 1, 12).unwrap();
        assert!(frame.validated_pixels);
        frame.bytes_mut();
        assert!(!frame.validated_pixels);
        assert_eq!(frame, untouched); // cached knowledge is not pixel identity
        frame.bytes_mut()[0] = 1; // RGB > alpha
        assert_eq!(frame.validate_pixels(), Err(Error::InvalidPremultipliedPixel));
        CpuRenderer.render(&Scene::new(), &mut frame);
        assert!(frame.validated_pixels);
        assert!(frame.validate_opacity().is_ok()); // independent full scan
        assert!(frame.validate_pixels().is_ok());
        let mut recovered = frame.freeze().unwrap().try_into_frame().unwrap();
        assert!(recovered.validated_pixels);
        recovered.bytes_mut()[4] = 1;
        assert!(recovered.validate_pixels().is_err());
        assert!(recovered.freeze().is_err());
    }

    #[test]
    fn replacing_and_removing_nodes_release_retained_pixels() {
        let image = Frame::new(1, 1, 4).unwrap().freeze().unwrap();
        let allocation = image.bytes().as_ptr();
        let old = Arc::downgrade(&image.frame);
        let mut scene = Scene::new();
        let parent = scene.insert(None, Node::group()).unwrap();
        let node = Node {
            content: Content::Image(image),
            ..Node::group()
        };
        let clone = node.clone();
        let first = scene.insert(Some(parent), node).unwrap();
        scene.insert(Some(parent), clone).unwrap();
        assert_eq!(old.strong_count(), 2);
        assert_eq!(old.upgrade().unwrap().bytes().as_ptr(), allocation);
        let replacement = Frame::new(1, 1, 4).unwrap().freeze().unwrap();
        let new = Arc::downgrade(&replacement.frame);
        scene
            .update(
                first,
                Node {
                    content: Content::Image(replacement),
                    ..Node::group()
                },
            )
            .unwrap();
        assert_eq!(old.strong_count(), 1);
        scene.remove(parent).unwrap();
        assert!(old.upgrade().is_none());
        assert!(new.upgrade().is_none());

        let image = Frame::new(1, 1, 4).unwrap().freeze().unwrap();
        let replaced = Arc::downgrade(&image.frame);
        let id = scene
            .insert(
                None,
                Node {
                    content: Content::Image(image),
                    ..Node::group()
                },
            )
            .unwrap();
        scene.update(id, Node::group()).unwrap();
        assert!(replaced.upgrade().is_none());
    }
}

impl DamageRect {
    pub fn valid(self, width: u32, height: u32) -> bool {
        self.width != 0
            && self.height != 0
            && self.x.checked_add(self.width).is_some_and(|v| v <= width)
            && self.y.checked_add(self.height).is_some_and(|v| v <= height)
    }
    pub fn words(self) -> [u32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}
/// Exact byte comparison of retained pixels, producing conservative dirty
/// tiles. No hashes, pixel copies or retained references; padding is ignored.
pub fn image_damage(previous: Option<&Image>, next: &Image) -> Vec<DamageRect> {
    try_image_damage(previous, next).expect("image damage")
}

pub fn try_image_damage(previous: Option<&Image>, next: &Image) -> Result<Vec<DamageRect>> {
    ffi::image_damage(previous.map_or(0, Image::handle), next.handle())
}
