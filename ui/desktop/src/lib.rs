#![no_std]
#![forbid(unsafe_code)]
//! System-owned window order, pointer capture and retained scene updates.
extern crate alloc;
use alloc::vec::Vec;
use aluminos_input::{Axis, Button, Event, InputSink};
pub use aluminos_scene::Error;
use aluminos_scene::{
    Color, Content, CpuRenderer, Frame, Image, Node, NodeId, Point, Rect, Renderer, Scene,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId(NodeId);
struct Window {
    id: WindowId,
    bounds: Rect,
    content: NodeId,
    title: NodeId,
    title_content: Option<NodeId>,
    resize_handle: Option<NodeId>,
}
#[derive(Clone, Copy)]
enum Capture {
    Move { id: WindowId, offset: Point },
    Resize { id: WindowId, start: Point, width: u32, height: u32 },
}
impl Capture {
    fn id(self) -> WindowId { match self { Self::Move{id,..} | Self::Resize{id,..} => id } }
}
pub struct Desktop {
    scene: Scene,
    windows: Vec<Window>,
    cursor: NodeId,
    width: u32,
    height: u32,
    axes: [Option<i32>; 2],
    focused: Option<WindowId>,
    capture: Option<Capture>,
    primary: bool,
}
fn solid(r: Rect, color: Color) -> Node {
    Node {
        position: Point { x: r.x, y: r.y },
        clip: None,
        content: Content::Solid {
            width: r.width,
            height: r.height,
            color,
        },
    }
}
impl Desktop {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidFrame);
        }
        let mut scene = Scene::new();
        scene.insert(
            None,
            solid(
                Rect {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                Color::rgba(24, 28, 38, 255),
            ),
        )?;
        let cursor = scene.insert(None, Node::group())?;
        Ok(Self {
            scene,
            windows: Vec::new(),
            cursor,
            width,
            height,
            axes: [None, None],
            focused: None,
            capture: None,
            primary: false,
        })
    }
    pub fn add_window(&mut self, bounds: Rect, color: Color) -> Result<WindowId, Error> {
        if bounds.x < 0
            || bounds.y < 0
            || bounds.x as u32 >= self.width
            || bounds.y as u32 >= self.height
            || bounds.width == 0
            || bounds.height < 36
            || bounds.width > i32::MAX as u32
            || bounds.height > i32::MAX as u32
        {
            return Err(Error::InvalidNode);
        }
        let mut node = solid(bounds, color);
        node.clip = Some(Rect {
            x: 0,
            y: 0,
            width: bounds.width,
            height: bounds.height,
        });
        let id = WindowId(self.scene.insert(None, node)?);
        let title = self.scene.insert(
            Some(id.0),
            solid(
                Rect {
                    x: 0,
                    y: 0,
                    width: bounds.width,
                    height: 36,
                },
                Color::rgba(60, 86, 140, 255),
            ),
        )?;
        let mut content = Node::group();
        content.position.y = 36;
        content.clip = Some(Rect { x: 0, y: 0, width: bounds.width, height: bounds.height - 36 });
        let content = self.scene.insert(Some(id.0), content)?;
        self.windows.push(Window { id, bounds, content, title, title_content: None, resize_handle: None });
        self.scene.raise(self.cursor)?;
        Ok(id)
    }
    /// Transfer an immutable application surface into the retained body node.
    /// The system title, window clip, ordering and pointer policy remain owned here.
    pub fn set_content(&mut self, id: WindowId, image: Image) -> Result<(), Error> {
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let mut node = self.scene.get(window.content)?.clone();
        node.content = Content::Image(image);
        self.scene.update(window.content, node)
    }
    /// Preserve the displayed pixels while retiring an application's backing
    /// allocation. This is an ownership transition, not a presentation: geometry,
    /// format and scene contents stay identical, with independently owned bytes.
    pub fn snapshot_content(&mut self, id: WindowId) -> Result<(), Error> {
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let mut node = self.scene.get(window.content)?.clone();
        let Content::Image(image) = &node.content else { return Ok(()); };
        let mut snapshot = Frame::new_with_format(image.width(), image.height(), image.stride(), image.format())?;
        snapshot.bytes_mut().copy_from_slice(image.bytes());
        node.content = Content::Image(snapshot.freeze()?);
        self.scene.update(window.content, node)
    }
    /// Native shell chrome within the existing title strip, below the pointer.
    /// The outer margins remain available for system window dragging.
    pub fn set_title_content(&mut self,id:WindowId,image:Image)->Result<(),Error> {
        let window=self.windows.iter_mut().find(|w|w.id==id).ok_or(Error::InvalidNode)?;
        if image.width()>window.bounds.width.saturating_sub(96) || image.height()>24 {return Err(Error::InvalidNode);}
        let mut node=Node::group();node.position=Point{x:48,y:6};node.content=Content::Image(image);
        if let Some(id)=window.title_content {self.scene.update(id,node)?;}
        else {window.title_content=Some(self.scene.insert(Some(window.title),node)?);}
        Ok(())
    }
    pub fn remove_window(&mut self, id: WindowId) -> Result<(), Error> {
        let i = self
            .windows
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidNode)?;
        self.scene.remove(id.0)?;
        self.windows.remove(i);
        if self.focused == Some(id) {
            self.focused = None;
        }
        if self.capture.is_some_and(|c| c.id() == id) {
            self.capture = None;
        }
        Ok(())
    }
    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }
    /// System capture owner; consumers must not forward this gesture as app input.
    pub fn pointer_capture(&self) -> Option<WindowId> { self.capture.map(Capture::id) }
    pub fn pointer(&self) -> Option<Point> {
        Some(Point {
            x: self.axes[0]?,
            y: self.axes[1]?,
        })
    }
    pub fn position(&self, id: WindowId) -> Option<Point> {
        self.windows.iter().find(|w| w.id == id).map(|w| Point {
            x: w.bounds.x,
            y: w.bounds.y,
        })
    }
    /// Current system-owned outer bounds, including the 36-pixel title.
    /// Applications may observe these to negotiate a new immutable surface.
    pub fn bounds(&self, id: WindowId) -> Option<Rect> {
        self.windows.iter().find(|w| w.id == id).map(|w| w.bounds)
    }
    /// Opt in only when the caller can handle body-size changes. Existing windows
    /// remain fixed-size. This may allocate scene storage; the caller owns the
    /// same allocator mask used for add_window/set_content.
    pub fn set_resizable(&mut self, id: WindowId, enabled: bool) -> Result<(), Error> {
        let w = self.windows.iter_mut().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        if enabled && w.resize_handle.is_none() {
            if w.bounds.width < 12 || w.bounds.height < 48
                || u64::from(w.bounds.x as u32) + u64::from(w.bounds.width) > u64::from(self.width)
                || u64::from(w.bounds.y as u32) + u64::from(w.bounds.height) > u64::from(self.height) {
                return Err(Error::InvalidNode);
            }
            let handle = self.scene.insert(Some(id.0), solid(
                Rect { x: w.bounds.width as i32 - 10, y: w.bounds.height as i32 - 10, width: 8, height: 8 },
                Color::rgba(60, 86, 140, 255),
            ))?;
            w.resize_handle = Some(handle);
        } else if !enabled {
            if let Some(handle) = w.resize_handle.take() { self.scene.remove(handle)?; }
            if matches!(self.capture, Some(Capture::Resize { id: captured, .. }) if captured == id) {
                self.capture = None;
            }
        }
        Ok(())
    }
    pub fn render(&self, frame: &mut Frame) {
        CpuRenderer.render(&self.scene, frame);
    }
    fn move_pointer(&mut self) {
        let Some(p) = self.pointer() else {
            return;
        };
        if let Some(capture) = self.capture {
            let id = capture.id();
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                match capture {
                    Capture::Move { offset, .. } => {
                        w.bounds.x = (p.x - offset.x).clamp(0, self.width.saturating_sub(w.bounds.width) as i32);
                        let visible_height = if w.resize_handle.is_some() { w.bounds.height } else { 36 };
                        w.bounds.y = (p.y - offset.y).clamp(0, self.height.saturating_sub(visible_height) as i32);
                        let mut node = self.scene.get(id.0).expect("owned window").clone();
                        node.position = Point { x: w.bounds.x, y: w.bounds.y };
                        self.scene.update(id.0, node).expect("owned window");
                    }
                    Capture::Resize { start, width, height, .. } => {
                        // Wider intermediates also handle a large initial offscreen
                        // extent. Bounds remain inside the output after a resize.
                        let max_width = self.width - w.bounds.x as u32;
                        let max_height = self.height - w.bounds.y as u32;
                        w.bounds.width = (i64::from(width) + i64::from(p.x) - i64::from(start.x))
                            .clamp(i64::from(64.min(max_width)), i64::from(max_width)) as u32;
                        w.bounds.height = (i64::from(height) + i64::from(p.y) - i64::from(start.y))
                            .clamp(i64::from(64.min(max_height)), i64::from(max_height)) as u32;
                        let mut root = self.scene.get(id.0).expect("owned window").clone();
                        if let Content::Solid { width, height, .. } = &mut root.content {
                            *width = w.bounds.width; *height = w.bounds.height;
                        }
                        root.clip = Some(Rect { x:0, y:0, width:w.bounds.width, height:w.bounds.height });
                        self.scene.update(id.0, root).expect("owned window");
                        let mut title = self.scene.get(w.title).expect("owned title").clone();
                        if let Content::Solid { width, .. } = &mut title.content { *width = w.bounds.width; }
                        self.scene.update(w.title, title).expect("owned title");
                        let mut body = self.scene.get(w.content).expect("owned body").clone();
                        body.clip = Some(Rect { x:0, y:0, width:w.bounds.width, height:w.bounds.height.saturating_sub(36) });
                        self.scene.update(w.content, body).expect("owned body");
                        if let Some(handle) = w.resize_handle {
                            let mut node = self.scene.get(handle).expect("owned resize handle").clone();
                            node.position = Point { x:w.bounds.width as i32 - 10, y:w.bounds.height as i32 - 10 };
                            self.scene.update(handle, node).expect("owned resize handle");
                        }
                    }
                }
            }
        }
        self.scene
            .update(
                self.cursor,
                solid(
                    Rect {
                        x: p.x,
                        y: p.y,
                        width: 7,
                        height: 11,
                    },
                    Color::rgba(255, 255, 255, 255),
                ),
            )
            .expect("owned cursor");
    }
    fn press(&mut self, pressed: bool) {
        if !pressed {
            self.primary = false;
            self.capture = None;
            return;
        }
        if self.primary {
            return;
        }
        self.primary = true;
        let Some(p) = self.pointer() else {
            return;
        };
        let hit = self.windows.iter().rposition(|w| {
            i64::from(p.x) >= i64::from(w.bounds.x)
                && i64::from(p.y) >= i64::from(w.bounds.y)
                && i64::from(p.x) < i64::from(w.bounds.x) + i64::from(w.bounds.width)
                && i64::from(p.y) < i64::from(w.bounds.y) + i64::from(w.bounds.height)
        });
        self.focused = hit.map(|i| self.windows[i].id);
        if let Some(i) = hit {
            self.windows[i..].rotate_left(1);
            let w = self.windows.last().expect("hit window");
            if i64::from(p.y) - i64::from(w.bounds.y) < 36 {
                self.capture = Some(Capture::Move {
                    id: w.id,
                    offset: Point { x: p.x - w.bounds.x, y: p.y - w.bounds.y },
                });
            } else if w.resize_handle.is_some()
                && i64::from(p.x) - i64::from(w.bounds.x) >= i64::from(w.bounds.width) - 12
                && i64::from(p.y) - i64::from(w.bounds.y) >= i64::from(w.bounds.height) - 12 {
                self.capture = Some(Capture::Resize { id:w.id, start:p, width:w.bounds.width, height:w.bounds.height });
            }
            self.scene.raise(w.id.0).expect("owned window");
            self.scene.raise(self.cursor).expect("owned cursor");
        }
    }
}
impl InputSink for Desktop {
    fn batch(&mut self, events: &[Event]) {
        // Absolute coordinates are a report, not two independently visible motions.
        // Flush pending axes before a button transition, and once at report end.
        let mut moved = false;
        for e in events {
            match *e {
                Event::Absolute { axis, position } => {
                    let (i, extent) = match axis {
                        Axis::X => (0, self.width),
                        Axis::Y => (1, self.height),
                    };
                    self.axes[i] = Some(
                        ((u64::from(position) * u64::from(extent - 1) + 32767) / 65535) as i32,
                    );
                    moved = true;
                }
                Event::Button {
                    button: Button::Primary,
                    pressed,
                } => {
                    if moved {
                        self.move_pointer();
                        moved = false;
                    }
                    self.press(pressed);
                }
                Event::Resynchronize => {
                    self.axes = [None, None];
                    self.capture = None;
                    self.primary = false;
                    moved = false;
                    self.scene
                        .update(self.cursor, Node::group())
                        .expect("owned cursor");
                }
                _ => {}
            }
        }
        if moved {
            self.move_pointer();
        }
    }
}
