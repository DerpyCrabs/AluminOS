//! Borrowed, clipped draw primitives for retained hardware composition.
//! Traversal never rasterizes, copies or compares image pixels.
use crate::{Bounds, Color, Content, Image, NodeId, Scene};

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
}

/// Logical leaf identity scoped to this Scene. Content replacement keeps the
/// slot, so a backend can update an existing texture by damage. Identity alone
/// does not prove unchanged pixels; compare the retained Image publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DrawId {
    pub node: NodeId,
    pub slot: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Draw<'a> {
    pub id: DrawId,
    pub destination: DrawRect,
    pub source: Source<'a>,
}

impl Scene {
    /// Emit visible primitives in source-over order. Parent clips and output
    /// bounds are already applied. The backend clears the output before drawing.
    /// Image references remain borrowed; clone a publication to retain it past
    /// this call (e.g. until an upload fence completes).
    pub fn visit_draws<'a>(&'a self, width: u32, height: u32,
        mut visit: impl FnMut(Draw<'a>)) {
        self.visit_content(Bounds::rect(0, 0, width, height), |node, content, clip, x, y| {
            let mut emit = |slot, width, height, x, y, source: Source<'a>| {
                let area = clip.intersect(Bounds::rect(x, y, width, height));
                if area.left >= area.right || area.top >= area.bottom { return; }
                let source = match source {
                    Source::Image { image, .. } => Source::Image {
                        image, x: (area.left - x) as u32, y: (area.top - y) as u32,
                    },
                    source => source,
                };
                visit(Draw { id: DrawId { node, slot }, destination: DrawRect {
                    x: area.left as u32, y: area.top as u32,
                    width: (area.right - area.left) as u32,
                    height: (area.bottom - area.top) as u32,
                }, source });
            };
            match content {
                Content::Group => {},
                Content::Solid { width, height, color } => {
                    if color.a != 0 { emit(0, *width, *height, x, y, Source::Solid(*color)); }
                },
                Content::Image(image) => emit(0, image.width(), image.height(), x, y,
                    Source::Image { image, x: 0, y: 0 }),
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
