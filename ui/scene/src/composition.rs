//! Borrowed, clipped draw primitives for retained hardware composition.
//! Traversal never rasterizes, copies or compares image pixels.
use crate::{Color, Content, Error, GpuImage, Image, NodeId, PixelFormat, Result, Scene, scene_ffi as ffi};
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
    pub fn native_id(self) -> u64 {
        self.root.0 + 1
    }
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
pub enum ImageStorage {
    Cpu,
    Gpu,
}
enum OwnedSource {
    Solid(Color),
    Image { image: Image, x: u32, y: u32 },
    GpuImage { image: GpuImage, x: u32, y: u32 },
}
struct OwnedDraw {
    id: DrawId,
    isolation: Option<Isolation>,
    destination: DrawRect,
    source: OwnedSource,
}

/// The packet pins visible publications and indexes offscreen image metadata.
/// Owned sources keep the public borrowed draw API independent of the scene.
pub struct Composition {
    width: u32,
    height: u32,
    packet: ffi::Packet,
    draws: Vec<OwnedDraw>,
    direct_scanout: bool,
}

impl Composition {
    pub fn extent(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn select_direct_scanout(&mut self, content: NodeId) {
        self.direct_scanout = self.packet.scanout(content.raw());
    }

    pub fn direct_scanout_image(&self) -> Option<&GpuImage> {
        if self.direct_scanout
            && let OwnedSource::GpuImage { image, .. } = &self.draws[0].source
        {
            Some(image)
        } else {
            None
        }
    }
    pub fn image_info(&self, id: DrawId) -> Option<ImageInfo> {
        let info = self.packet.info(id.node.raw(), id.slot);
        let storage = match info.kind {
            2 => ImageStorage::Cpu,
            3 => ImageStorage::Gpu,
            _ => return None,
        };
        Some(ImageInfo {
            width: info.width,
            height: info.height,
            format: PixelFormat::decode(info.format),
            storage,
        })
    }

    pub fn draws(&self) -> impl ExactSizeIterator<Item = Draw<'_>> {
        self.draws.iter().map(|draw| {
            let source = match &draw.source {
                OwnedSource::GpuImage { image, x, y } => Source::GpuImage { image, x: *x, y: *y },
                OwnedSource::Solid(color) => Source::Solid(*color),
                OwnedSource::Image { image, x, y } => Source::Image { image, x: *x, y: *y },
            };
            Draw {
                id: draw.id,
                isolation: draw.isolation,
                destination: draw.destination,
                source,
            }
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
        self.capture_viewport(crate::Rect {
            x: 0,
            y: 0,
            width,
            height,
        })
    }
    /// Capture one monitor in desktop coordinates. Draw destinations become
    /// local to this viewport; immutable image storage and leaf identities stay
    /// shared across outputs. No combined-desktop pixel buffer is allocated.
    pub fn capture_viewport(&self, viewport: crate::Rect) -> Result<Composition> {
        let crate::Rect { width, height, .. } = viewport;
        let packet = ffi::Packet::capture(self.handle, viewport, true)?;
        let mut draws = Vec::new();
        let plan = packet.draws();
        draws.try_reserve_exact(plan.len()).map_err(|_| Error::NoSpace)?;
        for item in plan {
            let draw = self.draw(item);
            let source = match draw.source {
                Source::GpuImage { image, x, y } => OwnedSource::GpuImage {
                    image: image.clone(),
                    x,
                    y,
                },
                Source::Solid(color) => OwnedSource::Solid(color),
                Source::Image { image, x, y } => OwnedSource::Image {
                    image: image.clone(),
                    x,
                    y,
                },
            };
            draws.push(OwnedDraw {
                id: draw.id,
                isolation: draw.isolation,
                destination: draw.destination,
                source,
            });
        }
        Ok(Composition {
            width,
            height,
            packet,
            draws,
            direct_scanout: false,
        })
    }

    /// Emit visible primitives in source-over order. Parent clips and output
    /// bounds are already applied. The backend clears the output before drawing.
    /// Image references remain borrowed; clone an Image or capture a Composition
    /// to retain pixel storage beyond this call. ImagePublication is weak metadata.
    pub fn visit_draws<'a>(&'a self, width: u32, height: u32, visit: impl FnMut(Draw<'a>)) {
        self.visit_viewport(
            crate::Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            visit,
        );
    }
    pub fn visit_viewport<'a>(&'a self, viewport: crate::Rect, mut visit: impl FnMut(Draw<'a>)) {
        let packet = ffi::Packet::capture(self.handle, viewport, false).expect("scene traversal");
        for item in packet.draws() {
            visit(self.draw(item));
        }
    }

    fn draw(&self, item: &ffi::Draw) -> Draw<'_> {
        let id = DrawId {
            node: NodeId(item.node),
            slot: item.slot,
        };
        let isolation = item.isolation.checked_sub(1).map(|root| Isolation {
            root: NodeId(root),
            opacity: item.opacity,
        });
        let crate::DamageRect { x, y, width, height } = item.destination;
        let destination = DrawRect { x, y, width, height };
        let (x, y) = (item.sx, item.sy);
        let source = if item.kind == 1 {
            let [r, g, b, a] = item.color.to_le_bytes();
            Source::Solid(Color::rgba(r, g, b, a))
        } else {
            match &self.nodes[&id.node].node.content {
                Content::Image(image) => Source::Image { image, x, y },
                Content::GpuImage(image) => Source::GpuImage { image, x, y },
                Content::Images(items) => Source::Image {
                    image: &items[id.slot].1,
                    x,
                    y,
                },
                Content::GpuImages(items) => Source::GpuImage {
                    image: &items[id.slot].1,
                    x,
                    y,
                },
                _ => unreachable!("missing scene image"),
            }
        };
        Draw {
            id,
            isolation,
            destination,
            source,
        }
    }
}
