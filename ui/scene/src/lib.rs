#![no_std]
#![forbid(unsafe_code)]
//! System-owned retained geometry; direct calls, no display or window policy.
extern crate alloc;

pub mod surface;
pub mod damage_rows;
pub mod composition;
pub mod gpu;
pub use gpu::{GpuImage, GpuImageDomain, GpuImageRetirement};
pub use surface::{SurfaceError, SurfaceId, SurfacePool};

use alloc::{collections::BTreeMap, sync::{Arc, Weak}, vec::Vec};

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
/// and keep IDs from different scenes separate. Scene is deliberately not Clone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NodeId(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Half-open local pixel bounds; zero extent is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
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
    /// Prepared immutable leaf images in local draw order. Owning the vector
    /// lets callers reserve fallibly, then publish with allocation-free update.
    Images(Vec<(Point,Image)>),
    GpuImages(Vec<(Point,GpuImage)>),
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

#[derive(Clone)]
struct Entry {
    node: Node,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
}

/// Owns every node. Insert appends to sibling order (later paints above earlier).
/// Update preserves identity, parent and order; removal deletes the full subtree.
/// No reparenting means cycles cannot be constructed. Allocations other than
/// Frame storage follow the allocator's normal allocation-failure policy.
#[derive(Clone, Default)]
pub struct Scene {
    nodes: BTreeMap<NodeId, Entry>,
    roots: Vec<NodeId>,
    next: u64,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_gpu_images(&self) -> bool {
        self.nodes.values().any(|entry| matches!(entry.node.content, Content::GpuImage(_) | Content::GpuImages(_)))
    }

    pub fn insert(&mut self, parent: Option<NodeId>, node: Node) -> Result<NodeId> {
        if let Some(parent) = parent {
            self.get(parent)?;
        }
        let next = self.next.checked_add(1).ok_or(Error::IdExhausted)?;
        let id = NodeId(self.next);
        self.nodes.insert(
            id,
            Entry {
                node,
                parent,
                children: Vec::new(),
            },
        );
        if let Some(parent) = parent {
            self.nodes
                .get_mut(&parent)
                .expect("validated parent")
                .children
                .push(id);
        } else {
            self.roots.push(id);
        }
        self.next = next;
        Ok(id)
    }

    pub fn get(&self, id: NodeId) -> Result<&Node> {
        self.nodes
            .get(&id)
            .map(|e| &e.node)
            .ok_or(Error::InvalidNode)
    }

    pub fn update(&mut self, id: NodeId, node: Node) -> Result<()> {
        self.nodes.get_mut(&id).ok_or(Error::InvalidNode)?.node = node;
        Ok(())
    }

    /// Raise an entire subtree above its siblings without changing identity.
    pub fn raise(&mut self, id: NodeId) -> Result<()> {
        let parent = self.nodes.get(&id).ok_or(Error::InvalidNode)?.parent;
        let siblings = match parent {
            Some(parent) => &mut self.nodes.get_mut(&parent).expect("live parent").children,
            None => &mut self.roots,
        };
        let index = siblings
            .iter()
            .position(|&n| n == id)
            .expect("live sibling");
        siblings[index..].rotate_left(1);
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

    pub fn remove(&mut self, id: NodeId) -> Result<()> {
        let parent = self.nodes.get(&id).ok_or(Error::InvalidNode)?.parent;
        let siblings = match parent {
            Some(parent) => &mut self.nodes.get_mut(&parent).expect("live parent").children,
            None => &mut self.roots,
        };
        siblings.retain(|child| *child != id);
        let mut pending = alloc::vec![id];
        while let Some(id) = pending.pop() {
            let entry = self.nodes.remove(&id).expect("live subtree");
            pending.extend(entry.children);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8Premultiplied,
    Bgra8Premultiplied,
}

/// Reusable owned CPU storage. Stride is bytes per row, including padding.
/// Explicit RGBA/BGRA byte order is independent of host endianness. Construction checks all
/// size arithmetic and reports storage reservation failure. Zero sizes are legal.
#[derive(Debug)]
pub struct Frame {
    width: u32,
    height: u32,
    stride: usize,
    bytes: Vec<u8>,
    format: PixelFormat,
    validated_pixels: bool,
    known_opaque: bool,
}
impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width && self.height == other.height && self.stride == other.stride
            && self.format == other.format && self.bytes == other.bytes
    }
}
impl Eq for Frame {}

impl Frame {
    pub fn new(width: u32, height: u32, stride: usize) -> Result<Self> {
        Self::new_with_format(width, height, stride, PixelFormat::Rgba8Premultiplied)
    }
    pub fn new_with_format(
        width: u32,
        height: u32,
        stride: usize,
        format: PixelFormat,
    ) -> Result<Self> {
        let row = usize::try_from(width)
            .ok()
            .and_then(|w| w.checked_mul(4))
            .ok_or(Error::InvalidFrame)?;
        let len = usize::try_from(height)
            .ok()
            .and_then(|h| stride.checked_mul(h))
            .ok_or(Error::InvalidFrame)?;
        if stride < row || len > isize::MAX as usize {
            return Err(Error::InvalidFrame);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::NoSpace)?;
        bytes.resize(len, 0);
        Ok(Self {
            width,
            height,
            stride,
            bytes,
            format,
            validated_pixels: true, // newly zeroed pixels are premultiplied
            known_opaque: false,
        })
    }
    /// Copy visible pixel rows into packed owned storage, without first clearing
    /// that storage or copying producer padding. Pixel validation happens on freeze.
    pub fn copy_rows(width: u32, height: u32, stride: usize, format: PixelFormat, source: &[u8]) -> Result<Self> {
        let row = (width as usize).checked_mul(4).ok_or(Error::InvalidFrame)?;
        let source_len = stride.checked_mul(height as usize).ok_or(Error::InvalidFrame)?;
        let len = row.checked_mul(height as usize).ok_or(Error::InvalidFrame)?;
        if width == 0 || height == 0 || stride < row || source_len > source.len() || len > isize::MAX as usize {
            return Err(Error::InvalidFrame);
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::NoSpace)?;
        if stride == row {
            bytes.extend_from_slice(&source[..len]);
        } else {
            for source in source[..source_len].chunks_exact(stride) {
                bytes.extend_from_slice(&source[..row]);
            }
        }
        Ok(Self { width, height, stride: row, bytes, format, validated_pixels: false, known_opaque: false })
    }
    /// Consume this frame into immutable retained storage without copying pixels.
    /// Every visible RGB channel must be <= alpha (including zero RGB at zero
    /// alpha). Invalid pixels are rejected, never normalized. Padding is opaque
    /// and is not validated or rendered. Allocation of the Arc header follows
    /// the allocator's normal allocation-failure policy.
    pub fn freeze(self) -> Result<Image> {
        let opaque = self.known_opaque || self.validate_opacity()?;
        Ok(self.freeze_validated(opaque))
    }
    // Only after validation or exclusive renderer proof, without intervening
    // pixel mutation. Callers cannot assert opacity for unvalidated storage.
    fn freeze_validated(mut self, opaque: bool) -> Image {
        self.validated_pixels = true;
        self.known_opaque = opaque;
        Image { frame: Arc::new(self), opaque, region: None }
    }
    /// Validate visible pixels unless their exclusive construction already
    /// proves the invariant. Mutable byte access always revokes this fact.
    /// Immutable sharing cannot change it and grants no writer capability.
    pub fn validate_pixels(&self) -> Result<()> {
        if self.validated_pixels { Ok(()) } else { self.validate_opacity().map(|_| ()) }
    }
    // Derive this fact only from visible, validated pixels. Padding is ignored.
    fn validate_opacity(&self) -> Result<bool> {
        let row_bytes = self.width as usize * 4;
        let mut opaque = true;
        if row_bytes != 0 {
            for row in self.bytes.chunks_exact(self.stride) {
                for p in row[..row_bytes].chunks_exact(4) {
                    if p[3] != 255 {
                        opaque = false;
                        if p[0] > p[3] || p[1] > p[3] || p[2] > p[3] {
                            return Err(Error::InvalidPremultipliedPixel);
                        }
                    }
                }
            }
        }
        Ok(opaque)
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
        &self.bytes
    }
    /// Backends must preserve premultiplied channel invariants in visible pixels.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        self.validated_pixels = false;
        self.known_opaque = false;
        &mut self.bytes
    }
}

/// Immutable owned premultiplied pixels, created only by `Frame::freeze`.
/// Clones share storage. Exclusive ownership can be recovered with try_into_frame.
/// Storage is released after the last Image (including retained nodes) is dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    frame: Arc<Frame>,
    // Immutable storage makes this validation-time fact stable across clones.
    opaque: bool,
    region: Option<ImageRegion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ImageRegion { offset: usize, width: u32, height: u32, length: usize }

/// A publication identity for a GPU texture cache. Keeps only allocation
/// metadata alive, not pixel storage or an exclusive writer's read lease.
/// A new publication after thawing never matches, even at the same address.
#[derive(Clone, Debug)]
pub struct ImagePublication {
    frame: Weak<Frame>,
    opaque: bool,
    region: Option<ImageRegion>,
}

impl ImagePublication {
    pub fn matches(&self, image: &Image) -> bool {
        self.frame.ptr_eq(&Arc::downgrade(&image.frame)) && self.region == image.region
    }
    /// Recover the old pixels only if another reader still owns them. This
    /// permits exact damage comparison without keeping a producer buffer busy.
    pub fn image(&self) -> Option<Image> {
        self.frame.upgrade().map(|frame| Image { frame, opaque: self.opaque, region: self.region })
    }
}

impl Image {
    pub fn publication(&self) -> ImagePublication {
        ImagePublication { frame: Arc::downgrade(&self.frame), opaque: self.opaque, region: self.region }
    }
    /// Same immutable publication and view, without reading pixel storage.
    /// Retaining either Image keeps the identity alive; thawing requires all
    /// readers to retire, so a later mutable publication cannot match it.
    pub fn same_publication(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.frame, &other.frame) && self.region == other.region
    }
    pub fn is_opaque(&self) -> bool { self.opaque }
    /// Recover the same pixel allocation only when no other Image retains it.
    pub fn try_into_frame(self) -> core::result::Result<Frame, Self> {
        if self.region.is_some() { return Err(self); }
        Arc::try_unwrap(self.frame).map_err(|frame| Self { frame, opaque: self.opaque, region: None })
    }
    pub fn width(&self) -> u32 {
        self.region.map_or(self.frame.width(), |r| r.width)
    }
    pub fn height(&self) -> u32 {
        self.region.map_or(self.frame.height(), |r| r.height)
    }
    pub fn stride(&self) -> usize {
        self.frame.stride()
    }
    pub fn format(&self) -> PixelFormat {
        self.frame.format()
    }
    /// Contiguous storage span through the final visible pixel. Regions retain
    /// parent row stride, but need not contain padding after their last row.
    pub fn bytes(&self) -> &[u8] {
        match self.region {
            Some(r) => &self.frame.bytes()[r.offset..r.offset + r.length],
            None => self.frame.bytes(),
        }
    }
    /// Immutable zero-copy view. The view retains the entire allocation and
    /// therefore excludes writes to its parent SurfacePool, including pixels
    /// outside the view. A partial view cannot be thawed into a writable Frame.
    pub fn region(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0
            || x.checked_add(width).is_none_or(|end| end > self.width())
            || y.checked_add(height).is_none_or(|end| end > self.height()) {
            return Err(Error::InvalidFrame);
        }
        if x == 0 && y == 0 && width == self.width() && height == self.height() {
            return Ok(self.clone());
        }
        let offset = (y as usize).checked_mul(self.stride())
            .and_then(|n| n.checked_add(x as usize * 4))
            .and_then(|n| n.checked_add(self.region.map_or(0, |r| r.offset)))
            .ok_or(Error::InvalidFrame)?;
        let length = ((height - 1) as usize).checked_mul(self.stride())
            .and_then(|n| n.checked_add(width as usize * 4)).ok_or(Error::InvalidFrame)?;
        if offset.checked_add(length).is_none_or(|end| end > self.frame.bytes().len()) {
            return Err(Error::InvalidFrame);
        }
        let opaque = self.opaque || (0..height as usize).all(|row| {
            let start = offset + row * self.stride();
            self.frame.bytes()[start..start + width as usize * 4].chunks_exact(4).all(|p| p[3] == 255)
        });
        Ok(Self { frame: self.frame.clone(), opaque,
            region: Some(ImageRegion { offset, width, height, length }) })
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Bounds {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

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
        assert!(!scene.gpu_intersects(Bounds::rect(0,0,frame.width,frame.height)), "GPU images require a GPU renderer");
        frame.validated_pixels = false;
        frame.known_opaque = false;
        frame.bytes.fill(0);
        frame.format = PixelFormat::Rgba8Premultiplied;
        let screen = Bounds::rect(0, 0, frame.width, frame.height);
        frame.known_opaque = self.paint_region(scene, frame, screen);
        frame.validated_pixels = true;
    }
}

impl CpuRenderer {
    /// Replace the clipped damage union, preserving pixel format, other pixels
    /// and row padding. Regions start from transparent black.
    pub fn render_damage(&mut self, scene: &Scene, frame: &mut Frame, damage: &[Rect]) -> Result<()> {
        self.check_cpu_damage(scene,frame,damage)?;
        self.paint_damage(scene, frame, damage, true);
        Ok(())
    }

    /// Source-over chrome into exclusively owned pixels, without a background
    /// clear or copy. Each pixel in the damage union is painted exactly once.
    /// The caller owns restoration of any chrome removed from the base image.
    pub fn composite_damage(&mut self, scene: &Scene, frame: &mut Frame, damage: &[Rect]) -> Result<()> {
        self.check_cpu_damage(scene,frame,damage)?;
        self.paint_damage(scene, frame, damage, false);
        Ok(())
    }

    fn check_cpu_damage(&self,scene:&Scene,frame:&Frame,damage:&[Rect])->Result<()> {
        if scene.has_gpu_images() {
            let screen=Bounds::rect(0,0,frame.width,frame.height);
            if damage.iter().any(|r|scene.gpu_intersects(screen.intersect(Bounds::rect(i64::from(r.x),i64::from(r.y),r.width,r.height)))) {
                return Err(Error::GpuImageRequiresBackend);
            }
        }
        Ok(())
    }

    fn paint_damage(&mut self, scene: &Scene, frame: &mut Frame, damage: &[Rect], clear: bool) {
        let validated = frame.validated_pixels;
        let mut opaque = frame.known_opaque;
        frame.known_opaque = false; // a partial/unwound repaint cannot retain the old proof
        let screen = Bounds::rect(0, 0, frame.width, frame.height);
        for area in damage_regions(screen, damage) {
            if clear {
                for y in area.top..area.bottom {
                    let row = y as usize * frame.stride;
                    frame.bytes[row + area.left as usize * 4..row + area.right as usize * 4].fill(0);
                }
            }
            let covered = self.paint_region(scene, frame, area);
            // Source-over preserves an opaque destination. A cleared region
            // needs fresh coverage; untouched pixels keep their prior proof.
            opaque &= !clear || covered;
        }
        // Untouched pixels have only their prior proof, unlike full render.
        frame.validated_pixels = validated;
        frame.known_opaque = opaque;
    }

    fn paint_region(&mut self, scene: &Scene, frame: &mut Frame, screen: Bounds) -> bool {
        let mut opaque = false;
        scene.visit_content(screen, |_, content, clip, x, y| {
            if let Content::Solid {
                width,
                height,
                color,
            } = content
            {
                let area = clip.intersect(Bounds::rect(x, y, *width, *height));
                if area.left < area.right && area.top < area.bottom && color.a != 0 {
                    // One opaque solid covering this whole clipped region is
                    // sufficient; all subsequent source-over preserves opacity.
                    opaque |= color.a == 255 && area == screen;
                    let alpha = u32::from(color.a);
                    let mut source = [
                        ((u32::from(color.r) * alpha + 127) / 255) as u8,
                        ((u32::from(color.g) * alpha + 127) / 255) as u8,
                        ((u32::from(color.b) * alpha + 127) / 255) as u8,
                        color.a,
                    ];
                    if frame.format == PixelFormat::Bgra8Premultiplied { source.swap(0, 2); }
                    let start = area.left as usize * 4;
                    let end = area.right as usize * 4;
                    for py in area.top..area.bottom {
                        let row = py as usize * frame.stride;
                        let span = &mut frame.bytes[row + start..row + end];
                        if color.a == 255 {
                            for pixel in span.chunks_exact_mut(4) {
                                pixel.copy_from_slice(&source);
                            }
                        } else {
                            for pixel in span.chunks_exact_mut(4) {
                                blend_pixel(pixel, source);
                            }
                        }
                    }
                }
            }
            if let Content::Image(image) = content {paint_image_content(image,frame,clip,x,y);}
            if let Content::Images(images) = content {
                for (position,image) in images {
                    paint_image_content(image,frame,clip,x.saturating_add(i64::from(position.x)),y.saturating_add(i64::from(position.y)));
                }
            }
        });
        opaque
    }
}

impl Scene {
    fn gpu_intersects(&self,screen:Bounds)->bool {
        if !self.has_gpu_images() {return false;}
        let mut found=false;
        self.visit_content(screen,|_,content,clip,x,y| {
            if let Content::GpuImages(images)=content {
                for (p,image) in images {
                    let area=clip.intersect(Bounds::rect(x+i64::from(p.x),y+i64::from(p.y),image.width(),image.height()));
                    found |= area.left<area.right && area.top<area.bottom;
                }
            }
            if let Content::GpuImage(image)=content {
                let area=clip.intersect(Bounds::rect(x,y,image.width(),image.height()));
                found |= area.left<area.right && area.top<area.bottom;
            }
        });
        found
    }

    fn visit_content<'a>(&'a self, screen: Bounds,
        mut visit: impl FnMut(NodeId, &'a Content, Bounds, i64, i64)) {
        let mut pending = Vec::new();
        for id in self.roots.iter().rev() {
            pending.push((*id, 0i64, 0i64, screen));
        }
        while let Some((id, parent_x, parent_y, inherited_clip)) = pending.pop() {
            let entry = &self.nodes[&id];
            let node = &entry.node;
            let x = parent_x.saturating_add(i64::from(node.position.x));
            let y = parent_y.saturating_add(i64::from(node.position.y));
            let clip = match node.clip {
                Some(r) => inherited_clip.intersect(Bounds::rect(
                    x.saturating_add(i64::from(r.x)),
                    y.saturating_add(i64::from(r.y)),
                    r.width,
                    r.height,
                )),
                None => inherited_clip,
            };
            if clip.left >= clip.right || clip.top >= clip.bottom {
                continue;
            }
            visit(id, &node.content, clip, x, y);
            for child in entry.children.iter().rev() {
                pending.push((*child, x, y, clip));
            }
        }
    }
}

fn paint_image_content(image:&Image,frame:&mut Frame,clip:Bounds,x:i64,y:i64) {
    let area=clip.intersect(Bounds::rect(x,y,image.width(),image.height()));
    if area.left<area.right && area.top<area.bottom {
        if image.format()==frame.format {paint_image::<false>(image,frame,area,x,y)}
        else {paint_image::<true>(image,frame,area,x,y)}
    }
}

/// Disjoint horizontal bands of the clipped union. Metadata only; no pixel
/// storage or frame-size scratch allocation. This prevents double blending
/// when independent chrome/content damage rectangles overlap.
fn damage_regions(screen: Bounds, damage: &[Rect]) -> Vec<Bounds> {
    let areas: Vec<_> = damage.iter().map(|r| screen.intersect(
        Bounds::rect(i64::from(r.x), i64::from(r.y), r.width, r.height)))
        .filter(|r| r.left < r.right && r.top < r.bottom).collect();
    let mut edges = Vec::new();
    for r in &areas { edges.extend_from_slice(&[r.top, r.bottom]); }
    edges.sort_unstable();
    edges.dedup();
    let mut regions = Vec::new();
    for band in edges.windows(2) {
        let mut spans: Vec<_> = areas.iter().filter(|r| r.top <= band[0] && r.bottom >= band[1])
            .map(|r| (r.left, r.right)).collect();
        spans.sort_unstable();
        let mut merged: Option<(i64, i64)> = None;
        for (left, right) in spans {
            match merged {
                Some((start, end)) if left <= end => merged = Some((start, end.max(right))),
                previous => {
                    if let Some((start, end)) = previous {
                        regions.push(Bounds { left: start, right: end, top: band[0], bottom: band[1] });
                    }
                    merged = Some((left, right));
                }
            }
        }
        if let Some((left, right)) = merged {
            regions.push(Bounds { left, right, top: band[0], bottom: band[1] });
        }
    }
    regions
}

fn blend_pixel(destination: &mut [u8], source: [u8; 4]) {
    let inverse = 255 - u32::from(source[3]);
    for (destination, source) in destination.iter_mut().zip(source) {
        *destination = (u32::from(source) + (u32::from(*destination) * inverse + 127) / 255) as u8;
    }
}

fn paint_image<const SWAP_CHANNELS: bool>(image: &Image, frame: &mut Frame, area: Bounds, x: i64, y: i64) {
    let bytes = (area.right - area.left) as usize * 4;
    for py in area.top..area.bottom {
        let src = (py - y) as usize * image.stride() + (area.left - x) as usize * 4;
        let dst = py as usize * frame.stride + area.left as usize * 4;
        let source = &image.bytes()[src..src + bytes];
        let destination = &mut frame.bytes[dst..dst + bytes];
        if image.opaque {
            if SWAP_CHANNELS {
                for (source, destination) in source.chunks_exact(4).zip(destination.chunks_exact_mut(4)) {
                    destination.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
                }
            } else {
                destination.copy_from_slice(source);
            }
            continue;
        }
        for (source, destination) in source.chunks_exact(4).zip(destination.chunks_exact_mut(4)) {
            let pixel = if SWAP_CHANNELS {
                [source[2], source[1], source[0], source[3]]
            } else {
                [source[0], source[1], source[2], source[3]]
            };
            match pixel[3] {
                0 => {}
                255 => destination.copy_from_slice(&pixel),
                _ => blend_pixel(destination, pixel),
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/composition_oracle.inc"]
mod composition_oracle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_rows_preserve_format_strip_padding_and_validate_pixels() {
        for format in [PixelFormat::Rgba8Premultiplied, PixelFormat::Bgra8Premultiplied] {
            let mut source = [3,2,1,4, 255,255,255,0, 7,6,5,8, 255,255,255,0];
            let image = Frame::copy_rows(1,2,8,format,&source).unwrap().freeze().unwrap();
            assert_eq!(image.format(),format);
            assert_eq!(image.stride(),4);
            assert_eq!(image.bytes(),&[3,2,1,4,7,6,5,8]);
            source[0]=255;
            assert_eq!(image.bytes()[0],3);
            assert_eq!(Frame::copy_rows(1,2,8,format,&source).unwrap().freeze(),Err(Error::InvalidPremultipliedPixel));
            assert!(Frame::copy_rows(2,2,7,format,&source).is_err());
            assert!(Frame::copy_rows(1,3,8,format,&source).is_err());
            assert!(Frame::copy_rows(1,2,usize::MAX,format,&source).is_err());
            assert!(Frame::copy_rows(0,2,8,format,&source).is_err());
            let packed = Frame::copy_rows(1,2,4,format,image.bytes()).unwrap().freeze().unwrap();
            assert_eq!(packed.bytes(),image.bytes());
        }
    }

    #[test]
    fn opacity_proof_tracks_coverage_damage_and_exclusive_mutation() {
        let mut scene=Scene::new();
        let background=scene.insert(None,Node {position:Point{x:-1,y:0},
            content:Content::Solid{width:9,height:4,color:Color::rgba(20,30,40,255)},..Node::group()}).unwrap();
        scene.insert(None,Node {position:Point{x:1,y:1},
            content:Content::Solid{width:2,height:2,color:Color::rgba(90,20,10,128)},..Node::group()}).unwrap();
        for format in [PixelFormat::Rgba8Premultiplied,PixelFormat::Bgra8Premultiplied] {
            let mut frame=Frame::new_with_format(8,4,40,format).unwrap();
            if format==PixelFormat::Rgba8Premultiplied {CpuRenderer.render(&scene,&mut frame);}
            else {
                CpuRenderer.render_damage(&scene,&mut frame,&[Rect{x:0,y:0,width:8,height:4}]).unwrap();
                frame=frame.freeze().unwrap().try_into_frame().unwrap();
            }
            assert_eq!(frame.format(),format);
            assert!(frame.known_opaque);assert_eq!(frame.validate_opacity(),Ok(true));
            let pixels=frame.bytes().to_vec();
            let image=frame.freeze().unwrap();assert!(image.is_opaque());assert_eq!(image.bytes(),pixels);
            let mut frame=image.try_into_frame().unwrap();
            let damage=Rect{x:2,y:1,width:2,height:2};
            CpuRenderer.render_damage(&scene,&mut frame,&[damage]).unwrap();
            assert!(frame.known_opaque);assert_eq!(frame.validate_opacity(),Ok(true));
            CpuRenderer.composite_damage(&Scene::new(),&mut frame,&[damage]).unwrap();
            assert!(frame.known_opaque);
            CpuRenderer.render_damage(&Scene::new(),&mut frame,&[damage]).unwrap();
            assert!(!frame.known_opaque);assert_eq!(frame.validate_opacity(),Ok(false));
            assert!(!frame.freeze().unwrap().is_opaque());
        }
        let mut frame=Frame::new(8,4,40).unwrap();
        let mut clipped=scene.get(background).unwrap().clone();clipped.clip=Some(Rect{x:1,y:0,width:7,height:4});
        scene.update(background,clipped).unwrap();CpuRenderer.render(&scene,&mut frame);
        assert!(!frame.known_opaque);assert!(!frame.freeze().unwrap().is_opaque());
        let mut frame=Frame::new(1,1,4).unwrap();frame.bytes_mut().copy_from_slice(&[7,8,9,255]);
        let mut frame=frame.freeze().unwrap().try_into_frame().unwrap();assert!(frame.known_opaque);
        frame.bytes_mut()[3]=0;assert!(!frame.known_opaque);
        assert_eq!(frame.freeze(),Err(Error::InvalidPremultipliedPixel));
    }

    #[test]
    fn interrupted_repaint_never_leaves_a_stale_opacity_proof() {
        extern crate std;
        let mut invalid=Scene::new();invalid.roots.push(NodeId(u64::MAX));
        for full in [false,true] {
            let mut frame=Frame::new(2,2,8).unwrap();frame.bytes_mut().fill(255);
            let mut frame=frame.freeze().unwrap().try_into_frame().unwrap();assert!(frame.known_opaque);
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if full {CpuRenderer.render(&invalid,&mut frame);}
                else {CpuRenderer.render_damage(&invalid,&mut frame,&[Rect{x:0,y:0,width:1,height:1}]).unwrap();}
            }));
            assert!(result.is_err());assert!(!frame.known_opaque);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRect { pub x: u32, pub y: u32, pub width: u32, pub height: u32 }
impl DamageRect {
    pub fn valid(self, width: u32, height: u32) -> bool {
        self.width != 0 && self.height != 0
            && self.x.checked_add(self.width).is_some_and(|v| v <= width)
            && self.y.checked_add(self.height).is_some_and(|v| v <= height)
    }
    pub fn words(self) -> [u32; 4] { [self.x, self.y, self.width, self.height] }
}
/// Exact byte comparison of retained pixels, producing conservative dirty
/// tiles. No hashes, pixel copies or retained references; padding is ignored.
pub fn image_damage(previous: Option<&Image>, next: &Image) -> Vec<DamageRect> {
    image_damage_impl::<false>(previous,next).expect("infallible damage path")
}
/// Same tile damage and merge policy, with recoverable metadata exhaustion.
pub fn try_image_damage(previous:Option<&Image>,next:&Image)->Result<Vec<DamageRect>> {
    image_damage_impl::<true>(previous,next)
}
fn push_damage<const FALLIBLE:bool>(damage:&mut Vec<DamageRect>,rect:DamageRect)->Result<()> {
    if FALLIBLE {damage.try_reserve(1).map_err(|_|Error::NoSpace)?;}
    damage.push(rect);Ok(())
}
fn image_damage_impl<const FALLIBLE:bool>(previous:Option<&Image>,next:&Image)->Result<Vec<DamageRect>> {
    let full = DamageRect { x: 0, y: 0, width: next.width(), height: next.height() };
    if full.width == 0 || full.height == 0 { return Ok(Vec::new()); }
    let Some(previous) = previous.filter(|p| p.width() == next.width()
        && p.height() == next.height() && p.format() == next.format()) else {
        if FALLIBLE {
            let mut damage=Vec::new();damage.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;damage.push(full);return Ok(damage);
        }
        return Ok(alloc::vec![full]);
    };
    // Immutable readers of the same allocation and origin cannot differ.
    // Compare view geometry above and origin here: different crops of one
    // retained frame may contain different pixels and still need comparison.
    if Arc::ptr_eq(&previous.frame, &next.frame)
        && previous.bytes().as_ptr() == next.bytes().as_ptr() {
        return Ok(Vec::new());
    }
    let mut damage = Vec::new();
    for y in (0..full.height).step_by(32) {
        let height = 32.min(full.height - y);
        let mut run = None;
        for x in (0..full.width).step_by(32) {
            let width = 32.min(full.width - x);
            let changed = (y..y+height).any(|row| {
                let a = row as usize * previous.stride() + x as usize * 4;
                let b = row as usize * next.stride() + x as usize * 4;
                previous.bytes()[a..a + width as usize * 4] != next.bytes()[b..b + width as usize * 4]
            });
            if changed { run.get_or_insert(x); }
            if !changed || x + width == full.width {
                if let Some(start) = run.take() {
                    let end = if changed { x + width } else { x };
                    push_damage::<FALLIBLE>(&mut damage,DamageRect { x: start, y, width: end - start, height })?;
                }
            }
        }
    }
    // Merge exactly adjacent runs vertically; never bridge an undamaged tile.
    damage.sort_unstable_by_key(|r| (r.x,r.width,r.y));
    damage.dedup_by(|next, previous| {
        if next.x==previous.x && next.width==previous.width && previous.y+previous.height==next.y {
            previous.height+=next.height;
            true
        } else {false}
    });
    damage.sort_unstable_by_key(|r| (r.y,r.x));
    Ok(damage)
}
