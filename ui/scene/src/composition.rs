//! Borrowed, clipped draw primitives for retained hardware composition.
//! Traversal never rasterizes, copies or compares image pixels.
use crate::{Bounds, Color, Content, Error, Image, GpuImage, NodeId, PixelFormat, Result, Scene};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Source<'a> {
    /// Straight RGBA, as in Content::Solid. Blend after premultiplication.
    Solid(Color),
    /// Pixel coordinates within this immutable view, without scaling.
    Image { image: &'a Image, x: u32, y: u32 },
    /// Coordinates within the logical view; backend adds GpuImage::origin().
    GpuImage { image: &'a GpuImage, x: u32, y: u32 },
}

/// Logical leaf identity scoped to this Scene. Content replacement keeps the
/// slot, so a backend can update an existing texture by damage. Identity alone
/// does not prove unchanged pixels; compare the retained Image publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DrawId {
    pub node: NodeId,
    pub slot: usize,
}

/// Consecutive draws with this identity are composed onto transparent pixels,
/// then blended once over the destination with the specified opacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Isolation {
    pub root: NodeId,
    pub opacity: u8,
}

impl Isolation {
    /// Zero is reserved for ordinary draws in the native GPU command stream.
    pub fn native_id(self) -> u64 { self.root.0 + 1 }
}

#[derive(Clone, Copy, Debug)]
pub struct Draw<'a> {
    pub id: DrawId,
    pub isolation: Option<Isolation>,
    pub destination: DrawRect,
    pub source: Source<'a>,
}

/// Resource shape, including leaves currently outside the output. This does
/// not retain CPU pixels; a backend can keep an offscreen GPU texture cached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub storage: ImageStorage,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageStorage { Cpu, Gpu }
enum OwnedSource {
    Solid(Color),
    Image { image: Image, x: u32, y: u32 },
    GpuImage { image: GpuImage, x: u32, y: u32 },
}
struct OwnedDraw { id: DrawId, isolation: Option<Isolation>, destination: DrawRect, source: OwnedSource }

/// Immutable handoff from the scene owner to a compositor. Capturing it copies
/// geometry and retains only visible image publications, never pixel storage.
/// Submit outside the scene owner's lock, then drop it once uploads have copied
/// their inputs. GPU completion must retain the backend's own GPU resources.
/// Like DrawId, this packet is scoped to its originating scene/backend pair.
pub struct Composition {
    width: u32,
    height: u32,
    images: Vec<(DrawId, ImageInfo)>,
    draws: Vec<OwnedDraw>,
    direct_scanout: bool,
}
impl Composition {
    pub fn extent(&self) -> (u32, u32) { (self.width, self.height) }
    /// The desktop nominates the focused fullscreen window's content node.
    /// Only an uncropped, output-sized, opaque publication can replace this
    /// entire composition. A visible overlay adds another draw and revokes it.
    pub fn select_direct_scanout(&mut self, content: NodeId) {
        self.direct_scanout = match self.draws.as_slice() {
            [OwnedDraw { id, isolation: None, destination, source: OwnedSource::GpuImage { image, x:0, y:0 } }] =>
                id.node == content && image.is_opaque() && image.origin() == (0,0)
                && (image.width(), image.height()) == self.extent()
                && *destination == (DrawRect {x:0, y:0, width:self.width, height:self.height}),
            _ => false,
        };
    }
    pub fn direct_scanout_image(&self) -> Option<&GpuImage> {
        if self.direct_scanout && let OwnedSource::GpuImage {image,..} = &self.draws[0].source {
            Some(image)
        } else { None }
    }
    pub fn image_info(&self, id: DrawId) -> Option<ImageInfo> {
        self.images.binary_search_by_key(&id, |(id, _)| *id).ok().map(|i| self.images[i].1)
    }
    pub fn draws(&self) -> impl ExactSizeIterator<Item = Draw<'_>> {
        self.draws.iter().map(|draw| {
            let source = match &draw.source {
                OwnedSource::GpuImage { image, x, y } => Source::GpuImage { image, x: *x, y: *y },
                OwnedSource::Solid(color) => Source::Solid(*color),
                OwnedSource::Image { image, x, y } => Source::Image { image, x: *x, y: *y },
            };
            Draw { id: draw.id, isolation: draw.isolation, destination: draw.destination, source }
        })
    }
    pub fn visit_draws<'a>(&'a self, visit: impl FnMut(Draw<'a>)) {
        self.draws().for_each(visit);
    }
}

impl Scene {
    /// Capture a bounded-output frame without borrowing this scene afterwards.
    /// Allocation failure leaves the scene and all producer publications intact.
    pub fn capture_composition(&self, width: u32, height: u32) -> Result<Composition> {
        self.capture_viewport(crate::Rect {x:0,y:0,width,height})
    }
    /// Capture one monitor in desktop coordinates. Draw destinations become
    /// local to this viewport; immutable image storage and leaf identities stay
    /// shared across outputs. No combined-desktop pixel buffer is allocated.
    pub fn capture_viewport(&self, viewport: crate::Rect) -> Result<Composition> {
        let crate::Rect {width,height,..}=viewport;
        if width == 0 || height == 0 { return Err(Error::InvalidFrame); }
        let mut frame = Composition { width, height, images: Vec::new(), draws: Vec::new(), direct_scanout: false };
        // BTreeMap node order plus increasing slots keeps this table sorted.
        for (&node, entry) in &self.nodes {
            let mut image = |slot, image: &Image| -> Result<()> {
                frame.images.try_reserve(1).map_err(|_| Error::NoSpace)?;
                frame.images.push((DrawId { node, slot }, ImageInfo {
                    width: image.width(), height: image.height(), format: image.format(), storage: ImageStorage::Cpu,
                }));
                Ok(())
            };
            match &entry.node.content {
                Content::GpuImage(value) => {
                    frame.images.try_reserve(1).map_err(|_| Error::NoSpace)?;
                    frame.images.push((DrawId { node, slot:0 }, ImageInfo {
                        width:value.width(),height:value.height(),format:value.format(),storage:ImageStorage::Gpu,
                    }));
                },
                Content::GpuImages(values) => for (slot,(_,value)) in values.iter().enumerate() {
                    frame.images.try_reserve(1).map_err(|_| Error::NoSpace)?;
                    frame.images.push((DrawId {node,slot},ImageInfo {width:value.width(),height:value.height(),format:value.format(),storage:ImageStorage::Gpu}));
                },
                Content::Image(value) => image(0, value)?,
                Content::Images(values) => for (slot, (_, value)) in values.iter().enumerate() { image(slot, value)?; },
                _ => {},
            }
        }
        let mut failed = false;
        self.visit_viewport(viewport, |draw| {
            if failed { return; }
            // Destinations are already clipped to this viewport. Remove a
            // covered suffix in linear total time: each draw can be popped once.
            let opaque = match draw.source {
                Source::Solid(color) => color.a == 255,
                Source::Image { image, .. } => image.is_opaque(),
                Source::GpuImage { image, .. } => image.is_opaque(),
            };
            if opaque {
                let cover = draw.destination;
                while frame.draws.last().is_some_and(|last| {
                    let r = last.destination;
                    (draw.isolation.is_none() || last.isolation == draw.isolation)
                        && cover.x <= r.x && cover.y <= r.y
                        && r.x + r.width <= cover.x + cover.width
                        && r.y + r.height <= cover.y + cover.height
                }) {
                    frame.draws.pop();
                }
            }
            if frame.draws.try_reserve(1).is_err() { failed = true; return; }
            let source = match draw.source {
                Source::GpuImage { image, x, y } => OwnedSource::GpuImage { image:image.clone(), x, y },
                Source::Solid(color) => OwnedSource::Solid(color),
                Source::Image { image, x, y } => OwnedSource::Image { image: image.clone(), x, y },
            };
            frame.draws.push(OwnedDraw { id: draw.id, isolation: draw.isolation, destination: draw.destination, source });
        });
        if failed { Err(Error::NoSpace) } else { Ok(frame) }
    }

    /// Emit visible primitives in source-over order. Parent clips and output
    /// bounds are already applied. The backend clears the output before drawing.
    /// Image references remain borrowed; clone an Image or capture a Composition
    /// to retain pixel storage beyond this call. ImagePublication is weak metadata.
    pub fn visit_draws<'a>(&'a self, width: u32, height: u32,
        visit: impl FnMut(Draw<'a>)) {
        self.visit_viewport(crate::Rect {x:0,y:0,width,height},visit);
    }
    pub fn visit_viewport<'a>(&'a self, viewport: crate::Rect,
        mut visit: impl FnMut(Draw<'a>)) {
        let origin_x=i64::from(viewport.x);let origin_y=i64::from(viewport.y);
        let screen = Bounds::rect(origin_x, origin_y, viewport.width, viewport.height);
        for &root in &self.roots {
            let opacity = self.nodes[&root].opacity;
            let isolation = (opacity < 255).then_some(Isolation { root, opacity });
            self.visit_roots(core::slice::from_ref(&root), (0, 0), screen, |node, content, clip, x, y| {
            let mut emit = |slot, width, height, x, y, source: Source<'a>| {
                let area = clip.intersect(Bounds::rect(x, y, width, height));
                if area.left >= area.right || area.top >= area.bottom { return; }
                let source = match source {
                    Source::Image { image, .. } => Source::Image {
                        image, x: (area.left - x) as u32, y: (area.top - y) as u32,
                    },
                    Source::GpuImage { image, .. } => Source::GpuImage {
                        image, x: (area.left - x) as u32, y: (area.top - y) as u32,
                    },
                    source => source,
                };
                visit(Draw { id: DrawId { node, slot }, isolation, destination: DrawRect {
                    x: (area.left-origin_x) as u32, y: (area.top-origin_y) as u32,
                    width: (area.right - area.left) as u32,
                    height: (area.bottom - area.top) as u32,
                }, source });
            };
            match content {
                Content::Group => {},
                Content::Solid { width, height, color } => {
                    if color.a != 0 { emit(0, *width, *height, x, y, Source::Solid(*color)); }
                },
                Content::GpuImage(image) => emit(0,image.width(),image.height(),x,y,
                    Source::GpuImage { image,x:0,y:0 }),
                Content::Image(image) => emit(0, image.width(), image.height(), x, y,
                    Source::Image { image, x: 0, y: 0 }),
                Content::GpuImages(images) => for (slot,(position,image)) in images.iter().enumerate() {
                    emit(slot,image.width(),image.height(),x.saturating_add(i64::from(position.x)),y.saturating_add(i64::from(position.y)),Source::GpuImage {image,x:0,y:0});
                },
                Content::Images(images) => for (slot, (position, image)) in images.iter().enumerate() {
                    emit(slot, image.width(), image.height(),
                        x.saturating_add(i64::from(position.x)),
                        y.saturating_add(i64::from(position.y)),
                        Source::Image { image, x: 0, y: 0 });
                },
            }
            });
        }
    }
}
