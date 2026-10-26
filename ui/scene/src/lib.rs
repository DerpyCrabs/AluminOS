#![no_std]
#![forbid(unsafe_code)]
//! System-owned retained geometry; direct calls, no display or window policy.
extern crate alloc;

use alloc::{collections::BTreeMap, vec::Vec};

pub type Result<T> = core::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidNode,
    IdExhausted,
    InvalidFrame,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Content {
    Group,
    Solid {
        width: u32,
        height: u32,
        color: Color,
    },
}

/// Position is relative to the parent. Clip is local to this node and clips
/// both its content and descendants. Content bounds do not clip children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

struct Entry {
    node: Node,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
}

/// Owns every node. Insert appends to sibling order (later paints above earlier).
/// Update preserves identity, parent and order; removal deletes the full subtree.
/// No reparenting means cycles cannot be constructed. Allocations other than
/// Frame storage follow the allocator's normal allocation-failure policy.
#[derive(Default)]
pub struct Scene {
    nodes: BTreeMap<NodeId, Entry>,
    roots: Vec<NodeId>,
    next: u64,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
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
}

/// Reusable owned CPU storage. Stride is bytes per row, including padding.
/// RGBA byte order is independent of host endianness. Construction checks all
/// size arithmetic and reports storage reservation failure. Zero sizes are legal.
pub struct Frame {
    width: u32,
    height: u32,
    stride: usize,
    bytes: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32, stride: usize) -> Result<Self> {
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
        })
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
        PixelFormat::Rgba8Premultiplied
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Backends must preserve premultiplied channel invariants in visible pixels.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

/// Backend substitution boundary. Render replaces the complete frame, clears
/// padding and unused pixels to zero, and preserves its allocation and geometry.
/// Presentation/device synchronization belongs to the future display backend.
pub trait Renderer {
    fn render(&mut self, scene: &Scene, frame: &mut Frame);
}

pub struct CpuRenderer;

#[derive(Clone, Copy)]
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
        frame.bytes.fill(0);
        let screen = Bounds::rect(0, 0, frame.width, frame.height);
        let mut pending = Vec::new();
        for id in scene.roots.iter().rev() {
            pending.push((*id, 0i64, 0i64, screen));
        }
        while let Some((id, parent_x, parent_y, inherited_clip)) = pending.pop() {
            let entry = &scene.nodes[&id];
            let node = entry.node;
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
            if let Content::Solid {
                width,
                height,
                color,
            } = node.content
            {
                let area = clip.intersect(Bounds::rect(x, y, width, height));
                let alpha = u32::from(color.a);
                let channels = [color.r, color.g, color.b, color.a];
                for py in area.top..area.bottom {
                    for px in area.left..area.right {
                        let offset = py as usize * frame.stride + px as usize * 4;
                        for (channel, source) in channels.iter().enumerate() {
                            let source = if channel == 3 {
                                alpha
                            } else {
                                (u32::from(*source) * alpha + 127) / 255
                            };
                            let destination = u32::from(frame.bytes[offset + channel]);
                            frame.bytes[offset + channel] =
                                (source + (destination * (255 - alpha) + 127) / 255) as u8;
                        }
                    }
                }
            }
            for child in entry.children.iter().rev() {
                pending.push((*child, x, y, clip));
            }
        }
    }
}
