#![no_std]
#![deny(unsafe_code)]
//! System-owned window order, pointer capture and retained scene updates.
extern crate alloc;
pub mod browser;
mod dwm_ffi;
pub mod groups;
pub mod launch_rules;
pub mod native_abi_ffi;
pub mod outputs;
mod popup;
pub mod presentation;
pub mod proof;
pub mod shell;
pub mod switching;
pub mod tiling;
pub mod wayland_ffi;
use alloc::vec::Vec;
use aluminos_input::{Axis, Button, Event, InputSink};
pub use aluminos_scene::Error;
use aluminos_scene::{
    Color, Content, CpuRenderer, Frame, GpuImage, Image, Node, NodeId, Point, Rect, Renderer, Scene,
};
use dwm_ffi as ffi;
use ffi::Place;
pub use popup::PopupParent;
pub const CURSOR_WIDTH: u32 = 16;
pub const CURSOR_HEIGHT: u32 = 24;
/// One immutable system pointer for software composition and hardware planes.
pub fn cursor_image() -> Result<Image, Error> {
    let mut frame = Frame::new(CURSOR_WIDTH, CURSOR_HEIGHT, CURSOR_WIDTH as usize * 4)?;
    for (i, pixel) in frame.bytes_mut().chunks_exact_mut(4).enumerate() {
        pixel.copy_from_slice(
            &ffi::dwm_cursor(i as u32 % CURSOR_WIDTH, i as u32 / CURSOR_WIDTH).to_le_bytes(),
        )
    }
    frame.freeze()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId(NodeId);

impl WindowId {
    pub const fn raw(self) -> u64 {
        self.0.raw()
    }

    pub const fn from_raw(raw: u64) -> Self {
        Self(NodeId::from_raw(raw))
    }
}
/// Immutable surface lease; GPU chrome is cropped without CPU readback.
#[derive(Clone)]
pub enum Surface {
    Cpu(Image),
    Gpu(GpuImage),
}
impl From<Image> for Surface {
    fn from(v: Image) -> Self {
        Self::Cpu(v)
    }
}
impl From<GpuImage> for Surface {
    fn from(v: GpuImage) -> Self {
        Self::Gpu(v)
    }
}
impl Surface {
    pub fn width(&self) -> u32 {
        match self {
            Self::Cpu(v) => v.width(),
            Self::Gpu(v) => v.width(),
        }
    }
    pub fn height(&self) -> u32 {
        match self {
            Self::Cpu(v) => v.height(),
            Self::Gpu(v) => v.height(),
        }
    }
    fn cpu(&self) -> Option<&Image> {
        if let Self::Cpu(v) = self {
            Some(v)
        } else {
            None
        }
    }
    fn region(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Self, Error> {
        Ok(match self {
            Self::Cpu(v) => Self::Cpu(v.region(x, y, w, h)?),
            Self::Gpu(v) => Self::Gpu(v.region(x, y, w, h)?),
        })
    }
    fn content(self) -> Content {
        match self {
            Self::Cpu(v) => Content::Image(v),
            Self::Gpu(v) => Content::GpuImage(v),
        }
    }
}
/// Immutable UI input metadata paired with a recorded raster. Native window
/// placement and the retained scene have one owner and are never copied here.
#[derive(Clone)]
pub struct ShellFrame {
    pub controls: Vec<(u64, Rect)>,
    interactive: Vec<Rect>,
    width: u32,
    height: u32,
}
impl ShellFrame {
    pub fn output_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
const GROUP_RADIUS: u8 = 11;

#[derive(Clone, Copy)]
pub enum DesktopCommand<'a> {
    Rename {
        output: usize,
        slot: u8,
        name: &'a str,
    },
    Wallpaper {
        output: usize,
        slot: u8,
        image: &'a str,
    },
    Switch {
        output: usize,
        slot: u8,
    },
    Opening {
        output: usize,
        slot: u8,
        value: tiling::Opening,
    },
    ShowDesktop {
        output: usize,
    },
    Select(WindowId),
    Minimize(WindowId),
    Merge {
        source: WindowId,
        target: WindowId,
    },
    Detach(WindowId),
    Transfer {
        group: groups::GroupId,
        output: usize,
        slot: u8,
    },
    UiScale {
        percent: u32,
    },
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
impl Surface {
    fn describe(&self, token: u64) -> ffi::Surface {
        match self {
            Self::Cpu(i) => ffi::Surface::cpu(token, i),
            Self::Gpu(i) => ffi::Surface::gpu(token, i),
        }
    }
}
fn valid(ok: bool) -> Result<(), Error> {
    if ok { Ok(()) } else { Err(Error::InvalidNode) }
}
fn nonzero(id: u64) -> Option<u64> {
    (id != 0).then_some(id)
}
fn window(id: u64) -> Option<WindowId> {
    nonzero(id).map(WindowId::from_raw)
}
fn screen(width: u32, height: u32) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width,
        height,
    }
}
fn origin(r: Rect) -> Point {
    Point { x: r.x, y: r.y }
}
fn controls(list: &[(u64, Rect)]) -> Result<Vec<ffi::Control>, Error> {
    let mut out = Vec::new();
    out.try_reserve_exact(list.len())
        .map_err(|_| Error::NoSpace)?;
    out.extend(list.iter().map(|&(action, r)| ffi::Control {
        action,
        bounds: r.into(),
    }));
    Ok(out)
}

#[derive(Clone)]
struct Window {
    id: WindowId,
    root: NodeId,
    content: NodeId,
    title: NodeId,
    editor: Option<NodeId>,
    handle: Option<NodeId>,
    panes: Option<NodeId>,
    children: Vec<(u64, NodeId)>,
    held: u64,
}

type Label = (Place, bool, alloc::string::String);
pub struct Desktop {
    handle: u64,
    scene: Scene,
    background: NodeId,
    shell_backdrop: NodeId,
    shell_overlay: NodeId,
    transient_overlay: NodeId,
    transient: Option<aluminos_scene::ImagePublication>,
    shell_image: Option<Surface>,
    measured: Vec<Rect>,
    presented: Option<ShellFrame>,
    windows: Vec<Window>,
    groups: Vec<groups::WindowGroup>,
    popups: Vec<(u64, NodeId)>,
    cursor: NodeId,
    cursor_image: Image,
    outputs: outputs::Layout,
    labels: Vec<Label>,
    rules: launch_rules::LaunchRules,
    token: u64,
    damage: Vec<Rect>,
    declined_press: bool,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        ffi::dwm_destroy(self.handle);
    }
}
impl Clone for Desktop {
    fn clone(&self) -> Self {
        let owner = ffi::Owner::copy(self.handle).expect("copy desktop");
        Self {
            scene: self.scene.clone(),
            background: self.background,
            shell_backdrop: self.shell_backdrop,
            shell_overlay: self.shell_overlay,
            transient_overlay: self.transient_overlay,
            transient: self.transient.clone(),
            shell_image: self.shell_image.clone(),
            measured: self.measured.clone(),
            presented: self.presented.clone(),
            windows: self.windows.clone(),
            groups: self.groups.clone(),
            popups: self.popups.clone(),
            cursor: self.cursor,
            cursor_image: self.cursor_image.clone(),
            outputs: self.outputs.clone(),
            labels: self.labels.clone(),
            rules: self.rules.clone(),
            token: self.token,
            damage: Vec::new(),
            declined_press: self.declined_press,
            handle: owner.into_handle(),
        }
    }
}
impl Desktop {
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidFrame);
        }
        let outputs = outputs::Layout::new(&[Rect {
            x: 0,
            y: 0,
            width,
            height,
        }])?;
        let mut scene = Scene::new();
        let background = scene.insert(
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
        let shell_backdrop = scene.insert(None, Node::group())?;
        let shell_overlay = scene.insert(None, Node::group())?;
        let transient_overlay = scene.insert(None, Node::group())?;
        let cursor = scene.insert(None, Node::group())?;
        Ok(Self {
            scene,
            background,
            shell_backdrop,
            shell_overlay,
            transient_overlay,
            transient: None,
            shell_image: None,
            measured: Vec::new(),
            presented: None,
            windows: Vec::new(),
            groups: Vec::new(),
            popups: Vec::new(),
            cursor,
            cursor_image: cursor_image()?,
            outputs,
            labels: Vec::new(),
            rules: Default::default(),
            token: 0,
            damage: Vec::new(),
            declined_press: false,
            handle: ffi::Owner::new(width, height, 1)?.into_handle(),
        })
    }
    fn shell_region_node(image: &Surface, regions: &[Rect]) -> Result<Node, Error> {
        let mut node = Node::group();
        node.content = match image {
            Surface::Cpu(image) => {
                let mut images = Vec::new();
                images
                    .try_reserve_exact(regions.len())
                    .map_err(|_| Error::NoSpace)?;
                for r in regions {
                    images.push((
                        Point { x: r.x, y: r.y },
                        image.region(r.x as u32, r.y as u32, r.width, r.height)?,
                    ));
                }
                Content::Images(images)
            }
            Surface::Gpu(image) => {
                let mut images = Vec::new();
                images
                    .try_reserve_exact(regions.len())
                    .map_err(|_| Error::NoSpace)?;
                for r in regions {
                    images.push((
                        Point { x: r.x, y: r.y },
                        image.region(r.x as u32, r.y as u32, r.width, r.height)?,
                    ));
                }
                Content::GpuImages(images)
            }
        };
        Ok(node)
    }
    fn token(&mut self) -> u64 {
        self.token = self.token.checked_add(1).expect("image identity exhausted");
        self.token
    }
    fn screen(&self) -> Rect {
        ffi::dwm_summary(self.handle).screen.into()
    }
    fn info(&self, id: WindowId) -> ffi::WindowInfo {
        ffi::dwm_window(self.handle, id.raw())
    }
    fn index(&self, id: WindowId) -> Result<usize, Error> {
        self.windows
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidNode)
    }
    fn stack(&self) -> impl DoubleEndedIterator<Item = ffi::WindowInfo> + '_ {
        (0..ffi::dwm_summary(self.handle).windows).map(|i| ffi::dwm_stack(self.handle, i))
    }
    fn body_image(&self, id: WindowId) -> Option<&Image> {
        let node = self.windows[self.index(id).ok()?].content;
        if let Content::Image(i) = &self.scene.get(node).ok()?.content {
            Some(i)
        } else {
            None
        }
    }

    // Stage edits which need new Rust-owned slices or cropped image leases.
    // The live handle stays stable for the registry and keyboard gesture.
    fn edit<T>(&mut self, change: impl FnOnce(u64) -> Result<T, Error>) -> Result<T, Error> {
        let next = ffi::Owner::copy(self.handle)?;
        let result = change(next.0)?;
        self.commit(next.0, None)?;
        Ok(result)
    }
    fn commit(&mut self, h: u64, fill: Option<Color>) -> Result<(), Error> {
        let s = ffi::dwm_summary(h);
        let mut groups = Vec::new();
        groups
            .try_reserve_exact(s.windows)
            .map_err(|_| Error::NoSpace)?;
        let mut added = None;
        for i in 0..s.windows {
            let w = ffi::dwm_stack(h, i);
            if w.tab == 0 {
                groups.push(groups::WindowGroup::read(h, w)?)
            }
            if self.index(WindowId::from_raw(w.id)).is_err() {
                self.windows.try_reserve(1).map_err(|_| Error::NoSpace)?;
                added = Some((w, fill.ok_or(Error::InvalidNode)?));
            }
        }
        let masks = Self::shell_nodes(h, self.shell_image.as_ref())?;
        let old = self.screen();
        self.commit_state(h)?;
        self.groups = groups;
        if let Some((w, color)) = added {
            self.insert_nodes(w, color)?
        }
        self.commit_shell(masks)?;
        if old != s.screen.into() {
            self.scene.update(
                self.background,
                solid(s.screen.into(), Color::rgba(24, 28, 38, 255)),
            )?;
        }
        self.sync_windows()?;
        self.sync_cursor()
    }
    fn commit_state(&self, h: u64) -> Result<(), Error> {
        if !ffi::dwm_copy(h, self.handle) {
            return Err(Error::NoSpace);
        }
        Ok(())
    }
    fn insert_nodes(&mut self, w: ffi::WindowInfo, color: Color) -> Result<(), Error> {
        let root = self.scene.insert(None, solid(w.bounds.into(), color))?;
        let title = self.scene.insert(
            Some(root),
            solid(
                screen(w.bounds.width, self.title_height()),
                Color::rgba(60, 86, 140, 255),
            ),
        )?;
        let content = self.scene.insert(Some(root), Node::group())?;
        self.windows.push(Window {
            id: WindowId::from_raw(w.id),
            root,
            title,
            content,
            editor: None,
            handle: None,
            panes: None,
            children: Vec::new(),
            held: 0,
        });
        Ok(())
    }
    fn sync_windows(&mut self) -> Result<(), Error> {
        // Capture previous tabs before changing their clips or releasing readers.
        for i in 0..self.windows.len() {
            let w = &self.windows[i];
            let held = self.info(w.id).held;
            if held == 0 || held == w.held {
                continue;
            }
            let source = self
                .windows
                .iter()
                .find(|other| other.held == held)
                .or_else(|| self.windows.iter().find(|other| other.id.raw() == held))
                .ok_or(Error::InvalidNode)?;
            self.scene.hold_frame(w.root, source.root)?;
            self.windows[i].held = held;
        }
        for i in (0..self.windows.len()).rev() {
            let info = self.info(self.windows[i].id);
            if info.id == 0 {
                self.scene.remove(self.windows.remove(i).root)?;
                continue;
            }
            self.sync_window(i, info)?;
        }
        self.sync_order()
    }
    fn sync_order(&mut self) -> Result<(), Error> {
        for i in 0..self.windows.len() {
            let id = WindowId::from_raw(ffi::dwm_stack(self.handle, i).id);
            let root = self.windows[self.index(id)?].root;
            self.scene.raise(root)?;
        }
        self.scene.raise(self.shell_overlay)?;
        self.sync_popups()
    }
    fn sync_window(&mut self, i: usize, info: ffi::WindowInfo) -> Result<(), Error> {
        let title_height = self.title_height();
        let w = &mut self.windows[i];
        let b: Rect = info.bounds.into();
        let frameless = info.fullscreen || info.client;
        let rounded = !info.fullscreen && (info.chrome || info.client);
        if w.held != 0 && info.held == 0 {
            self.scene.release_frame(w.root)?;
            w.held = 0
        }
        let mut root = self.scene.get(w.root)?.clone();
        root.position = origin(b);
        root.clip = Some(if info.shown {
            screen(b.width, b.height)
        } else {
            Rect::default()
        });
        if let Content::Solid { width, height, .. } = &mut root.content {
            *width = b.width;
            *height = b.height
        }
        self.scene.update(w.root, root)?;
        self.scene.set_shadow(w.root, rounded)?;
        self.scene
            .set_clip_radius(w.root, if rounded { GROUP_RADIUS } else { 0 })?;
        self.scene
            .set_root_opacity(w.root, if info.moving { 224 } else { 255 })?;
        let mut title = self.scene.get(w.title)?.clone();
        title.clip = frameless.then_some(Rect::default());
        if let Content::Solid { width, height, .. } = &mut title.content {
            *width = b.width;
            *height = title_height
        }
        self.scene.update(w.title, title)?;
        let mut body = self.scene.get(w.content)?.clone();
        let inset = info.body.y - b.y;
        body.position.y = inset;
        body.clip = Some(screen(info.body.width, info.body.height));
        if let Some(panes) = w.panes {
            self.scene.update(
                panes,
                Node {
                    position: body.position,
                    clip: body.clip,
                    content: Content::Group,
                },
            )?;
        }
        self.scene.update(w.content, body)?;
        for (index, &(_, node)) in w.children.iter().enumerate() {
            let layer = ffi::dwm_layer(self.handle, info.id, false, index);
            let mut item = self.scene.get(node)?.clone();
            item.position = Point {
                x: layer.bounds.x,
                y: layer.bounds.y.saturating_add(inset),
            };
            self.scene.update(node, item)?;
        }
        if info.resizable {
            let mut node = if let Some(handle) = w.handle {
                self.scene.get(handle)?.clone()
            } else {
                solid(screen(8, 8), Color::rgba(60, 86, 140, 255))
            };
            let offset = if info.chrome { 12 } else { 10 };
            node.position = Point {
                x: b.width.saturating_sub(offset) as i32,
                y: b.height.saturating_sub(offset) as i32,
            };
            node.clip = frameless.then_some(Rect::default());
            if let Some(handle) = w.handle {
                self.scene.update(handle, node)?
            } else {
                w.handle = Some(self.scene.insert(Some(w.root), node)?);
            }
        } else if let Some(handle) = w.handle.take() {
            self.scene.remove(handle)?;
        }
        Ok(())
    }
    fn sync_cursor(&mut self) -> Result<(), Error> {
        let s = ffi::dwm_summary(self.handle);
        let mut node = Node::group();
        if !s.plane
            && let Some(p) = s.pointer.valid()
        {
            node.position = p;
            node.content = Content::Image(self.cursor_image.clone());
        }
        self.scene.update(self.cursor, node)
    }
    pub fn add_window(&mut self, bounds: Rect, color: Color) -> Result<WindowId, Error> {
        let next = ffi::Owner::copy(self.handle)?;
        let id = window(ffi::dwm_add(next.0, bounds.into(), color.a)).ok_or(Error::InvalidNode)?;
        self.commit(next.0, Some(color))?;
        Ok(id)
    }
    pub fn remove_window(&mut self, id: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_remove(h, id.raw())))
    }
    pub fn set_bounds(&mut self, id: WindowId, bounds: Rect) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_set_bounds(h, id.raw(), bounds.into())))
    }
    pub fn set_resizable(&mut self, id: WindowId, enabled: bool) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_resizable(h, id.raw(), enabled)))
    }
    pub fn is_resizable(&self, id: WindowId) -> bool {
        self.info(id).resizable
    }
    pub fn set_client_decorated(&mut self, id: WindowId, enabled: bool) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_client(h, id.raw(), enabled)))
    }
    pub fn is_client_decorated(&self, id: WindowId) -> bool {
        self.info(id).client
    }
    pub fn fullscreen_bounds(&self, id: WindowId, enabled: bool) -> Option<Rect> {
        ffi::dwm_full_bounds(self.handle, id.raw(), enabled).valid()
    }
    pub fn is_fullscreen(&self, id: WindowId) -> bool {
        self.info(id).fullscreen
    }
    pub fn set_fullscreen(&mut self, id: WindowId, enabled: bool) -> Result<Rect, Error> {
        self.edit(|h| valid(ffi::dwm_fullscreen(h, id.raw(), enabled)))?;
        self.bounds(id).ok_or(Error::InvalidNode)
    }
    pub fn ordered_window_ids(&self) -> impl DoubleEndedIterator<Item = WindowId> + '_ {
        self.stack().map(|w| WindowId::from_raw(w.id))
    }
    pub fn focused(&self) -> Option<WindowId> {
        window(ffi::dwm_summary(self.handle).focused)
    }
    pub fn input_focused(&self) -> Option<WindowId> {
        self.focused()
    }
    pub fn focus_window(&mut self, id: WindowId) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_focus(h, id.raw())))
    }
    /// Reapply a top-to-bottom cycle, leaving unrelated stack entries in place.
    pub fn restore_switch_order(
        &mut self,
        order: impl DoubleEndedIterator<Item = WindowId> + Clone,
        target: Option<WindowId>,
    ) -> Result<bool, Error> {
        let mut list = Vec::new();
        list.try_reserve_exact(order.clone().count())
            .map_err(|_| Error::NoSpace)?;
        list.extend(order.map(|id| ffi::Candidate {
            app: 0,
            window: id.raw(),
        }));
        match ffi::restore(self.handle, &list, target.map_or(0, WindowId::raw)) {
            0 => Ok(false),
            1 => {
                self.sync_windows()?;
                Ok(true)
            }
            _ => Err(Error::NoSpace),
        }
    }
    pub fn position(&self, id: WindowId) -> Option<Point> {
        self.bounds(id).map(origin)
    }
    pub fn bounds(&self, id: WindowId) -> Option<Rect> {
        self.info(id).bounds.valid()
    }
    pub fn content_bounds(&self, id: WindowId) -> Option<Rect> {
        let w = self.info(id);
        (w.id != 0).then(|| w.body.into())
    }
    pub fn title_content_bounds(&self, id: WindowId) -> Option<Rect> {
        self.info(id).editor.valid()
    }
    pub fn visible_body_regions(&self, id: WindowId) -> Result<Vec<Rect>, Error> {
        self.index(id)?;
        ffi::regions(self.handle, id.raw(), 1)
    }
    pub fn window_is_occluded(&self, id: WindowId) -> bool {
        ffi::dwm_occluded(self.handle, id.raw())
    }
    pub fn shell_is_occluded(&self) -> bool {
        ffi::dwm_occluded(self.handle, 0)
    }
    pub fn ui_scale_percent(&self) -> u32 {
        ffi::dwm_summary(self.handle).scale
    }
    pub fn title_height(&self) -> u32 {
        ffi::dwm_summary(self.handle).title
    }
    pub fn panel_height(&self) -> u32 {
        self.title_height()
    }
    pub fn set_ui_scale_percent(&mut self, percent: u32) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_scale(h, percent)))
    }
    pub fn work_area(&self, output: Rect) -> Result<Rect, Error> {
        ffi::dwm_work_area(self.handle, output.into())
            .valid()
            .ok_or(Error::InvalidFrame)
    }
    pub fn output_layout(&self) -> &outputs::Layout {
        &self.outputs
    }
    fn configure(
        &mut self,
        layout: outputs::Layout,
        resize: bool,
    ) -> Result<Vec<(WindowId, Rect)>, Error> {
        let (width, height) = layout.extent();
        let next = ffi::Owner::copy(self.handle)?;
        let ok = if resize {
            ffi::dwm_resize(next.0, width, height)
        } else {
            ffi::outputs(next.0, layout.outputs(), false)
        };
        if !ok {
            return Err(Error::InvalidFrame);
        }
        let mut changed = Vec::new();
        if self.outputs == layout || (resize && self.outputs.extent() == layout.extent()) {
            return Ok(changed);
        }
        for w in self.stack() {
            let b = ffi::dwm_window(next.0, w.id).bounds;
            if w.bounds != b {
                changed.try_reserve(1).map_err(|_| Error::NoSpace)?;
                changed.push((WindowId::from_raw(w.id), b.into()));
            }
        }
        self.commit(next.0, None)?;
        self.outputs = layout;
        self.declined_press = false;
        Ok(changed)
    }
    pub fn configure_outputs(
        &mut self,
        rectangles: &[Rect],
    ) -> Result<Vec<(WindowId, Rect)>, Error> {
        self.configure(outputs::Layout::new(rectangles)?, false)
    }
    pub fn resize_output(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<Vec<(WindowId, Rect)>, Error> {
        self.configure(outputs::Layout::new(&[screen(width, height)])?, true)
    }
    pub fn active_workspace(&self, output: usize) -> u8 {
        ffi::dwm_space(self.handle, Place { output, slot: 0 }).active
    }
    pub fn workspace_count(&self, output: usize) -> u8 {
        ffi::dwm_space(self.handle, Place { output, slot: 0 }).count
    }
    pub fn window_workspace(&self, id: WindowId) -> Option<u8> {
        let w = self.info(id);
        (w.id != 0).then_some(w.space)
    }
    pub fn workspace_opening(&self, output: usize, slot: u8) -> tiling::Opening {
        match ffi::dwm_space(self.handle, Place { output, slot }).opening {
            1 => tiling::Opening::Full,
            2 => tiling::Opening::Thirds,
            _ => tiling::Opening::Floating,
        }
    }
    pub fn set_workspace_opening(
        &mut self,
        output: usize,
        slot: u8,
        opening: tiling::Opening,
    ) -> Result<(), Error> {
        valid(ffi::dwm_opening(
            self.handle,
            Place { output, slot },
            opening as u32,
        ))
    }
    pub fn switch_workspace(&mut self, output: usize, slot: u8) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_workspace(h, Place { output, slot })))
    }
    pub fn move_focused_to_workspace(&mut self, output: usize, slot: u8) -> Result<(), Error> {
        self.edit(|h| valid(ffi::dwm_move_focused(h, Place { output, slot })))
    }
    fn label(&self, output: usize, slot: u8, wall: bool) -> Option<&str> {
        self.labels
            .iter()
            .find(|(p, w, _)| *p == Place { output, slot } && *w == wall)
            .map(|l| l.2.as_str())
    }
    pub fn workspace_name(&self, output: usize, slot: u8) -> Option<&str> {
        self.label(output, slot, false)
    }
    pub fn workspace_wallpaper(&self, output: usize, slot: u8) -> Option<&str> {
        self.label(output, slot, true)
    }
    pub fn apply_batch(
        &mut self,
        version: u32,
        revision: &mut u64,
        expected: u64,
        commands: &[DesktopCommand<'_>],
    ) -> Result<(), Error> {
        if commands.len() > 128 {
            return Err(Error::InvalidNode);
        }
        let next = ffi::Owner::copy(self.handle)?;
        let rev = ffi::batch(next.0, version, *revision, expected, commands)?;
        if rev == 0 {
            return Err(if *revision == u64::MAX {
                Error::NoSpace
            } else {
                Error::InvalidNode
            });
        }
        let mut labels = Vec::new();
        for &c in commands {
            let (output, slot, wall) = match c {
                DesktopCommand::Rename { output, slot, .. } => (output, slot, false),
                DesktopCommand::Wallpaper { output, slot, .. } => (output, slot, true),
                _ => continue,
            };
            let p = Place { output, slot };
            let n = ffi::label(next.0, p, wall, &mut []);
            let mut bytes = Vec::new();
            bytes.try_reserve_exact(n).map_err(|_| Error::NoSpace)?;
            bytes.resize(n, 0);
            valid(ffi::label(next.0, p, wall, &mut bytes) == n)?;
            labels.try_reserve(1).map_err(|_| Error::NoSpace)?;
            labels.push((
                p,
                wall,
                alloc::string::String::from_utf8(bytes).map_err(|_| Error::InvalidNode)?,
            ));
        }
        self.labels
            .try_reserve(labels.len())
            .map_err(|_| Error::NoSpace)?;
        self.commit(next.0, None)?;
        for label in labels {
            self.labels.retain(|l| l.0 != label.0 || l.1 != label.1);
            self.labels.push(label);
        }
        *revision = rev;
        Ok(())
    }
    fn shell_nodes(h: u64, image: Option<&Surface>) -> Result<Option<(Node, Node)>, Error> {
        let Some(image) = image else { return Ok(None) };
        let front = Self::shell_region_node(image, &ffi::regions(h, 0, 5)?)?;
        let back = Self::shell_region_node(image, &ffi::regions(h, 0, 6)?)?;
        Ok(Some((front, back)))
    }
    fn commit_shell(&mut self, nodes: Option<(Node, Node)>) -> Result<(), Error> {
        if let Some((front, back)) = nodes {
            self.scene.update(self.shell_backdrop, back)?;
            self.scene.update(self.shell_overlay, front)?;
        }
        Ok(())
    }
    pub fn capture_shell_frame(&self) -> Result<ShellFrame, Error> {
        let (width, height) = self.outputs.extent();
        Ok(ShellFrame {
            width,
            height,
            controls: Vec::new(),
            interactive: ffi::regions(self.handle, 0, 3)?,
        })
    }
    pub fn set_shell_interactive_regions(&mut self, regions: Vec<Rect>) -> Result<(), Error> {
        if self.presented.is_some() || self.measured == regions {
            valid(ffi::measure(self.handle, &regions))?;
            self.measured = regions;
            return Ok(());
        }
        let next = ffi::Owner::copy(self.handle)?;
        valid(ffi::measure(next.0, &regions))?;
        let masks = Self::shell_nodes(next.0, self.shell_image.as_ref())?;
        self.commit_state(next.0)?;
        self.commit_shell(masks)?;
        self.measured = regions;
        Ok(())
    }
    pub fn shell_interactive_regions(&self) -> &[Rect] {
        self.presented
            .as_ref()
            .map_or(&self.measured, |f| &f.interactive)
    }
    pub fn shell_interactive_hit(&self, p: Point) -> bool {
        ffi::dwm_hit(self.handle, p.into()).shell
    }
    pub fn input_controls(&self) -> &[(u64, Rect)] {
        self.presented.as_ref().map_or(&[], |f| &f.controls)
    }
    pub fn clear_shell_content(&mut self) -> Result<(), Error> {
        valid(ffi::shell(
            self.handle,
            Rect::default(),
            Default::default(),
            &[],
            &[],
            None,
        ))?;
        self.scene.update(self.shell_overlay, Node::group())?;
        self.scene.update(self.shell_backdrop, Node::group())?;
        self.shell_image = None;
        self.presented = None;
        Ok(())
    }
    fn publish_shell(
        &mut self,
        frame: Option<ShellFrame>,
        image: Surface,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        let (width, height) = self.outputs.extent();
        if image.width() < width || image.height() < height {
            return Err(Error::InvalidFrame);
        }
        let image = image.region(0, 0, width, height)?;
        let mut extent = Rect::default();
        let mut areas = &[][..];
        let mut keys = Vec::new();
        if let Some(f) = &frame {
            extent = screen(f.width, f.height);
            areas = &f.interactive;
            keys = controls(&f.controls)?;
        }
        let cpu;
        let damage = if let Some(new) = image.cpu() {
            cpu = ffi::cpu_damage(self.shell_image.as_ref().and_then(Surface::cpu), new)?;
            cpu.as_deref()
        } else {
            damage
        };
        let next = ffi::Owner::copy(self.handle)?;
        if !ffi::shell(
            next.0,
            extent,
            image.describe(self.token()),
            areas,
            &keys,
            damage,
        ) {
            return Err(Error::InvalidFrame);
        }
        let masks = Self::shell_nodes(next.0, Some(&image))?;
        self.commit_state(next.0)?;
        self.commit_shell(masks)?;
        self.shell_image = Some(image);
        if frame.is_some() {
            self.presented = frame;
        }
        Ok(())
    }
    pub fn set_shell_content(&mut self, image: Image) -> Result<(), Error> {
        self.publish_shell(None, image.into(), None)
    }
    pub fn publish_shell_frame(&mut self, frame: ShellFrame, image: Image) -> Result<(), Error> {
        self.publish_shell(Some(frame), image.into(), None)
    }
    pub fn publish_gpu_shell_frame(
        &mut self,
        frame: ShellFrame,
        image: GpuImage,
    ) -> Result<(), Error> {
        self.publish_shell(Some(frame), image.into(), None)
    }
    pub fn publish_gpu_shell_damage(
        &mut self,
        frame: ShellFrame,
        image: GpuImage,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        self.publish_shell(Some(frame), image.into(), damage)
    }
    pub fn set_transient_image(
        &mut self,
        content: Option<(&Image, Point, Rect, &[Rect])>,
    ) -> Result<(), Error> {
        let next = ffi::Owner::copy(self.handle)?;
        let mut images = Vec::new();
        if let Some((image, p, view, clips)) = content {
            let layer = ffi::dwm_layer(self.handle, 0, false, 0);
            let mut token = self.token();
            if self
                .transient
                .as_ref()
                .is_some_and(|key| key.matches(image))
            {
                token = layer.image.token;
            }
            valid(ffi::transient(
                next.0,
                ffi::Surface::cpu(token, image),
                p.into(),
                view.into(),
                clips,
            ))?;
            let bounds = ffi::dwm_layer(next.0, 0, false, 0).bounds;
            let regions = ffi::regions(next.0, 0, 7)?;
            images
                .try_reserve_exact(regions.len())
                .map_err(|_| Error::NoSpace)?;
            for r in regions {
                images.push((
                    origin(r),
                    image.region(
                        r.x.abs_diff(bounds.x),
                        r.y.abs_diff(bounds.y),
                        r.width,
                        r.height,
                    )?,
                ));
            }
        } else {
            valid(ffi::transient(
                next.0,
                Default::default(),
                Default::default(),
                Default::default(),
                &[],
            ))?;
        }
        self.commit_state(next.0)?;
        self.scene.update(
            self.transient_overlay,
            Node {
                content: Content::Images(images),
                ..Node::group()
            },
        )?;
        self.transient = content.map(|(i, ..)| i.publication());
        Ok(())
    }
    pub fn window_at(&self, p: Point) -> Option<WindowId> {
        window(ffi::dwm_hit(self.handle, p.into()).window)
    }
    pub fn input_bounds(&self, id: WindowId) -> Option<Rect> {
        let w = self.info(id);
        w.visible.then(|| w.bounds.into())
    }
    pub fn input_window_ids(&self) -> impl DoubleEndedIterator<Item = WindowId> + '_ {
        self.stack()
            .filter(|w| w.visible)
            .map(|w| WindowId::from_raw(w.id))
    }
    pub fn input_configure(&self, id: WindowId) -> Option<u64> {
        let w = self.info(id);
        (w.id != 0).then_some(w.configure)
    }
    pub fn decoration_hit(&self, p: Point) -> Option<(WindowId, u64, u64, Point)> {
        let hit = ffi::dwm_hit(self.handle, p.into());
        Some((
            window(hit.window)?,
            hit.view,
            nonzero(hit.action)?,
            hit.local.into(),
        ))
    }
    pub fn decoration_configure(&self, view: u64) -> Option<u64> {
        self.stack()
            .find(|w| w.chrome && w.view == view && !w.fullscreen && !w.client)
            .map(|w| w.generation)
    }
    pub fn decoration_origin(&self, view: u64) -> Option<Point> {
        self.stack()
            .find(|w| {
                w.chrome && w.view == view && w.visible && w.held == 0 && !w.fullscreen && !w.client
            })
            .map(|w| origin(w.bounds.into()))
    }
    pub fn decoration_editor_view(&self, id: WindowId) -> Option<u64> {
        let w = self.info(id);
        (!w.fullscreen
            && !w.client
            && (0..w.controls).any(|i| ffi::dwm_control(self.handle, w.id, i).action == 104))
        .then_some(w.view)
    }
    pub fn focused_decoration_controls(&self) -> impl Iterator<Item = (u64, Rect)> + '_ {
        self.focused()
            .map(|id| self.info(id))
            .filter(|w| !w.fullscreen && !w.client && w.current && w.held == 0)
            .into_iter()
            .flat_map(move |w| {
                (0..w.controls).filter_map(move |i| {
                    let c = ffi::dwm_control(self.handle, w.id, i);
                    if c.action < 102 {
                        return None;
                    }
                    let r: Rect = c.bounds.into();
                    Some((
                        c.action,
                        Rect {
                            x: r.x.checked_add(w.bounds.x)?,
                            y: r.y.checked_add(w.bounds.y)?,
                            ..r
                        },
                    ))
                })
            })
    }
    pub fn waiting_for_group_frame(&self, id: WindowId) -> bool {
        self.info(id).held != 0
    }
    pub fn request_decoration(
        &mut self,
        id: WindowId,
        view: u64,
        generation: u64,
        extent: (u32, u32),
    ) -> Result<(), Error> {
        valid(ffi::dwm_request(
            self.handle,
            id.raw(),
            view,
            generation,
            screen(extent.0, extent.1).into(),
        ))
    }
    pub fn set_decoration(
        &mut self,
        id: WindowId,
        view: u64,
        configure: u64,
        image: impl Into<Surface>,
        regions: Vec<(u64, Rect)>,
    ) -> Result<bool, Error> {
        let index = self.index(id)?;
        let image = image.into();
        let info = self.info(id);
        let b = info.bounds;
        let list = controls(&regions)?;
        let meta = image.describe(self.token());
        if !ffi::decorate(self.handle, id.raw(), view, configure, meta, &list) {
            // Distinguish stale chrome from invalid controls with the same
            // native admission check, leaving the current strip untouched.
            if !list.is_empty()
                && ffi::decorate(
                    ffi::Owner::copy(self.handle)?.0,
                    id.raw(),
                    view,
                    configure,
                    meta,
                    &[],
                )
            {
                return Err(Error::InvalidFrame);
            }
            return Ok(false);
        }
        let w = &self.windows[index];
        let mut title = self.scene.get(w.title)?.clone();
        title.content = image.region(0, 0, b.width, self.title_height())?.content();
        self.scene.update(w.title, title)?;
        if let Some(editor) = w.editor {
            self.scene.update(editor, Node::group())?;
        }
        if let Some(handle) = w.handle {
            let mut n = self.scene.get(handle)?.clone();
            n.content = image.region(b.width - 12, b.height - 12, 12, 12)?.content();
            self.scene.update(handle, n)?;
        }
        self.sync_window(index, self.info(id))?;
        Ok(true)
    }
    pub fn set_title_content(&mut self, id: WindowId, image: Image) -> Result<(), Error> {
        let index = self.index(id)?;
        let meta = ffi::Surface::cpu(self.token(), &image);
        valid(ffi::dwm_title(self.handle, id.raw(), meta))?;
        let w = &mut self.windows[index];
        let node = Node {
            position: Point { x: 48, y: 6 },
            content: Content::Image(image),
            clip: None,
        };
        if let Some(editor) = w.editor {
            self.scene.update(editor, node)?
        } else {
            w.editor = Some(self.scene.insert(Some(w.title), node)?);
        }
        Ok(())
    }
    pub fn set_content(&mut self, id: WindowId, image: Image) -> Result<(), Error> {
        self.set_configured_content(id, image, 0)
    }
    pub fn set_configured_content(
        &mut self,
        id: WindowId,
        image: Image,
        configure: u64,
    ) -> Result<(), Error> {
        let damage = ffi::cpu_damage(self.body_image(id), &image)?;
        self.publish_body(id, Some(image.into()), configure, 0, 0, damage.as_deref())
    }
    pub fn publish_gpu_damage(
        &mut self,
        id: WindowId,
        image: GpuImage,
        configure: u64,
        previous: u64,
        publication: u64,
        rect: Rect,
    ) -> Result<(), Error> {
        self.publish_body(
            id,
            Some(image.into()),
            configure,
            previous,
            publication,
            (previous != 0).then_some(core::slice::from_ref(&rect)),
        )
    }
    pub fn set_configured_gpu_content(
        &mut self,
        id: WindowId,
        image: GpuImage,
        configure: u64,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        self.publish_body(id, Some(image.into()), configure, 0, 0, damage)
    }
    pub fn clear_content(&mut self, id: WindowId) -> Result<(), Error> {
        self.publish_body(id, None, 0, 0, 0, None)
    }
    fn publish_body(
        &mut self,
        id: WindowId,
        image: Option<Surface>,
        configure: u64,
        previous: u64,
        publication: u64,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        let index = self.index(id)?;
        let meta = image
            .as_ref()
            .map(|i| i.describe(self.token()))
            .unwrap_or_default();
        let content = self.windows[index].content;
        let mut node = self.scene.get(content)?.clone();
        node.content = image.map_or(Content::Group, Surface::content);
        self.publish_surface(id, meta, |h| {
            ffi::body(h, id.raw(), meta, configure, previous, publication, damage)
        })?;
        self.scene.update(content, node)?;
        self.release_if_ready(index)
    }
    // A fullscreen lease may uncover the shell backdrop even when the
    // window geometry stays fixed. Prepare those crops before adoption.
    fn publish_surface(
        &mut self,
        id: WindowId,
        meta: ffi::Surface,
        publish: impl FnOnce(u64) -> bool,
    ) -> Result<(), Error> {
        if self.shell_image.is_some() {
            let w = self.info(id);
            if w.fullscreen && (w.image.opaque != meta.opaque || w.held != 0) {
                let next = ffi::Owner::copy(self.handle)?;
                valid(publish(next.0))?;
                let masks = Self::shell_nodes(next.0, self.shell_image.as_ref())?;
                self.commit_state(next.0)?;
                return self.commit_shell(masks);
            }
        }
        valid(publish(self.handle))
    }
    fn release_if_ready(&mut self, index: usize) -> Result<(), Error> {
        let w = &mut self.windows[index];
        if w.held != 0 && ffi::dwm_window(self.handle, w.id.raw()).held == 0 {
            self.scene.release_frame(w.root)?;
            w.held = 0;
        }
        Ok(())
    }
    pub fn set_subsurface_gpu_content(
        &mut self,
        id: WindowId,
        key: u64,
        rect: Rect,
        image: GpuImage,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        let index = self.index(id)?;
        let meta = ffi::Surface::gpu(self.token(), &image);
        let info = self.info(id);
        let w = &mut self.windows[index];
        let existing = w.children.iter().find(|(k, _)| *k == key).copied();
        if existing.is_none() {
            w.children.try_reserve(1).map_err(|_| Error::NoSpace)?
        }
        if !ffi::child(
            self.handle,
            id.raw(),
            ffi::Layer {
                key,
                bounds: rect.into(),
                image: meta,
            },
            false,
            damage,
        ) {
            return Err(Error::InvalidFrame);
        }
        let node = Node {
            position: Point {
                x: rect.x,
                y: rect.y.saturating_add(info.body.y - info.bounds.y),
            },
            clip: Some(screen(rect.width, rect.height)),
            content: Content::GpuImage(image),
        };
        if let Some((_, child)) = existing {
            self.scene.update(child, node)?
        } else {
            w.children
                .push((key, self.scene.insert(Some(w.root), node)?));
            if let Some(handle) = w.handle {
                self.scene.raise(handle)?;
            }
        }
        Ok(())
    }
    pub fn remove_subsurface(&mut self, id: WindowId, key: u64) -> Result<(), Error> {
        let index = self.index(id)?;
        valid(ffi::child(
            self.handle,
            id.raw(),
            ffi::Layer {
                key,
                ..Default::default()
            },
            false,
            None,
        ))?;
        let w = &mut self.windows[index];
        if let Some(i) = w.children.iter().position(|(k, _)| *k == key) {
            self.scene.remove(w.children.remove(i).1)?;
        }
        Ok(())
    }
    fn quiet(
        &mut self,
        id: WindowId,
        key: u64,
        node: NodeId,
        image: Option<Image>,
    ) -> Result<(), Error> {
        let meta = image
            .as_ref()
            .map(|i| ffi::Surface::cpu(self.token(), i))
            .unwrap_or_default();
        let change = |h| {
            ffi::child(
                h,
                id.raw(),
                ffi::Layer {
                    key,
                    image: meta,
                    ..Default::default()
                },
                true,
                None,
            )
        };
        if key == 0 {
            self.publish_surface(id, meta, change)?
        } else {
            valid(change(self.handle))?
        }
        let mut n = self.scene.get(node)?.clone();
        n.content = image.map_or(Content::Group, Content::Image);
        self.scene.update(node, n)
    }
    pub fn replace_subsurface_quiet(
        &mut self,
        id: WindowId,
        key: u64,
        image: Option<Image>,
    ) -> Result<(), Error> {
        let w = &self.windows[self.index(id)?];
        let Some(&(_, node)) = w.children.iter().find(|(k, _)| *k == key) else {
            return Ok(());
        };
        self.quiet(id, key, node, image)
    }
    pub fn replace_content_quiet(
        &mut self,
        id: WindowId,
        image: Option<Image>,
    ) -> Result<(), Error> {
        let node = self.windows[self.index(id)?].content;
        self.quiet(id, 0, node, image)
    }
    pub fn content_snapshot_bytes(&self, id: WindowId) -> Result<usize, Error> {
        self.index(id)?;
        match ffi::snapshot(self.handle, id.raw(), 0, 0, &[], &mut []) {
            usize::MAX => Err(Error::InvalidFrame),
            n => Ok(n),
        }
    }
    pub fn snapshot_content(&mut self, id: WindowId) -> Result<(), Error> {
        let content = self.windows[self.index(id)?].content;
        let mut node = self.scene.get(content)?.clone();
        let Content::Image(old) = &node.content else {
            return Ok(());
        };
        let mut frame =
            Frame::new_with_format(old.width(), old.height(), old.stride(), old.format())?;
        let token = self.info(id).image.token;
        if ffi::snapshot(
            self.handle,
            id.raw(),
            token,
            self.token(),
            old.bytes(),
            frame.bytes_mut(),
        ) != frame.bytes().len()
        {
            return Err(Error::InvalidFrame);
        }
        node.content = Content::Image(frame.freeze()?);
        self.scene.update(content, node)
    }
    pub fn direct_body(&self, id: WindowId) -> Option<Rect> {
        ffi::dwm_direct(self.handle, id.raw()).valid()
    }
    pub fn paint_outside_body(&self, frame: &mut Frame, body: Rect) -> Result<(), Error> {
        let parts = ffi::outside(self.handle, screen(frame.width(), frame.height()), body)?;
        CpuRenderer.render_damage(&self.scene, frame, &parts)
    }
    pub fn request_launcher(&mut self) {
        ffi::dwm_anchor(self.handle, false, false);
    }
    pub fn take_launcher_anchor(&mut self) -> Option<Point> {
        ffi::dwm_anchor(self.handle, false, true).valid()
    }
    pub fn request_clipboard_history(&mut self) {
        ffi::dwm_anchor(self.handle, true, false);
    }
    pub fn take_clipboard_anchor(&mut self) -> Option<Point> {
        ffi::dwm_anchor(self.handle, true, true).valid()
    }
    pub fn workspace_hover_deadline(&self) -> Option<u64> {
        nonzero(ffi::dwm_summary(self.handle).deadline)
    }
    pub fn update_workspace_hover(&mut self, now: u64) -> Result<bool, Error> {
        if self.pointer_capture().is_none() {
            return Ok(false);
        }
        self.edit(|h| Ok(ffi::dwm_hover(h, now)))
    }
    pub fn snap_drag_at_release(&mut self) -> Result<(), Error> {
        if self.pointer_capture().is_none() {
            return Ok(());
        }
        self.edit(|h| valid(ffi::dwm_snap(h)))
    }
    pub fn cancel_gesture(&mut self) -> Result<bool, Error> {
        if self.pointer_capture().is_none() {
            return Ok(false);
        }
        self.edit(|h| Ok(ffi::dwm_cancel(h)))
    }
    pub fn begin_move(&mut self, id: WindowId) -> Result<bool, Error> {
        let s = ffi::dwm_summary(self.handle);
        if s.primary && s.capture == 0 && s.pointer.valid().is_some() {
            self.index(id)?;
        }
        let started = ffi::dwm_begin_move(self.handle, id.raw());
        if started {
            self.sync_windows()?
        }
        Ok(started)
    }
    pub fn pointer_capture(&self) -> Option<WindowId> {
        window(ffi::dwm_summary(self.handle).capture)
    }
    pub fn pointer(&self) -> Option<Point> {
        ffi::dwm_summary(self.handle).pointer.valid()
    }
    pub fn reset_pointer(&mut self) -> Result<(), Error> {
        self.declined_press = false;
        valid(ffi::input(self.handle, &[ffi::Input { kind: 5, value: 0 }]))?;
        self.sync_windows()?;
        self.sync_cursor()
    }
    pub fn set_cursor_plane(&mut self, enabled: bool) -> Result<(), Error> {
        if self.pointer().is_some() {
            self.reserve_damage(1)?;
        }
        valid(ffi::dwm_cursor_plane(self.handle, enabled))?;
        self.sync_cursor()
    }
    fn reserve_damage(&mut self, extra: usize) -> Result<(), Error> {
        let count = ffi::dwm_summary(self.handle).damage;
        self.damage.clear();
        self.damage
            .try_reserve((count + extra).min(128))
            .map_err(|_| Error::NoSpace)
    }
    pub fn has_damage(&self) -> bool {
        ffi::dwm_summary(self.handle).damage != 0
    }
    pub fn invalidate(&mut self, r: Rect) {
        ffi::dwm_invalidate(self.handle, r.into());
    }
    pub fn invalidate_all(&mut self) {
        self.invalidate(self.screen());
    }
    /// Consume damage only after the backend accepts the prepared scene.
    pub fn compose_pending<T, E: From<Error>>(
        &mut self,
        compose: impl FnOnce(&Scene, &[Rect]) -> Result<T, E>,
    ) -> Result<(T, Vec<Rect>), E> {
        ffi::regions_into(self.handle, 0, 0, &mut self.damage)?;
        let result = compose(&self.scene, &self.damage)?;
        valid(ffi::dwm_composed(self.handle))?;
        Ok((result, core::mem::take(&mut self.damage)))
    }
    pub fn render_pending(&mut self, frame: &mut Frame) -> Result<Vec<Rect>, Error> {
        if (frame.width(), frame.height()) != self.outputs.extent() {
            return Err(Error::InvalidFrame);
        }
        self.compose_pending(|scene, damage| CpuRenderer.render_damage(scene, frame, damage))
            .map(|(_, damage)| damage)
    }
    pub fn capture_composition(
        &mut self,
    ) -> Result<(aluminos_scene::composition::Composition, Vec<Rect>), Error> {
        let (width, height) = self.outputs.extent();
        self.compose_pending(|scene, _| scene.capture_composition(width, height))
    }
    /// Capture one monitor without consuming pending damage.
    pub fn capture_output(
        &self,
        area: Rect,
    ) -> Result<aluminos_scene::composition::Composition, Error> {
        let mut frame = self.scene.capture_viewport(area)?;
        if let Some(id) = window(ffi::dwm_scanout(self.handle, area.into())) {
            frame.select_direct_scanout(self.windows[self.index(id)?].content);
        }
        Ok(frame)
    }
    pub fn prepared_scene(&self) -> &Scene {
        &self.scene
    }
    pub fn render(&self, frame: &mut Frame) {
        CpuRenderer.render(&self.scene, frame)
    }
    fn input(&mut self, events: &[ffi::Input]) -> Result<(), Error> {
        if events.is_empty() {
            return Ok(());
        }
        if events.iter().any(|e| e.kind == 4 && e.value != 0) {
            self.edit(|h| valid(ffi::input(h, events)))?;
        } else {
            let captured = self.pointer_capture();
            if events.iter().any(|e| e.kind < 4) {
                self.reserve_damage(if captured.is_some() { 4 } else { 2 })?;
            }
            valid(ffi::input(self.handle, events))?;
            if let Some(id) = captured {
                self.sync_window(self.index(id)?, self.info(id))?;
                self.sync_popups()?;
            }
            self.sync_cursor()?;
        }
        Ok(())
    }
}
impl InputSink for Desktop {
    fn batch(&mut self, events: &[Event]) {
        let mut small = [ffi::Input::default(); 32];
        let mut large = Vec::new();
        let buffer = if events.len() <= small.len() {
            &mut small[..]
        } else {
            if large.try_reserve_exact(events.len()).is_err() {
                self.decline(events);
                return;
            }
            large.resize(events.len(), ffi::Input::default());
            &mut large[..]
        };
        let mut count = 0;
        for &event in events {
            let (kind, value) = match event {
                Event::Absolute { axis, position } => {
                    (u32::from(axis == Axis::Y), i32::from(position))
                }
                Event::Relative { axis, delta } => (2 + u32::from(axis == Axis::Y), delta),
                Event::Button {
                    button: Button::Primary,
                    pressed,
                } => {
                    if pressed && self.declined_press {
                        continue;
                    }
                    if !pressed {
                        self.declined_press = false
                    }
                    (4, i32::from(pressed))
                }
                Event::Resynchronize => {
                    self.declined_press = false;
                    (5, 0)
                }
                _ => continue,
            };
            buffer[count] = ffi::Input { kind, value };
            count += 1;
        }
        if self.input(&buffer[..count]).is_err() {
            self.decline(events)
        }
    }
}
impl Desktop {
    // A rejected press stays down physically. Balance releases and device
    // resets even if no new motion or focus can be admitted.
    fn decline(&mut self, events: &[Event]) {
        for &event in events {
            match event {
                Event::Button {
                    button: Button::Primary,
                    pressed,
                } => {
                    self.declined_press = pressed;
                    if !pressed {
                        let _ = self.input(&[ffi::Input { kind: 4, value: 0 }]);
                    }
                }
                Event::Resynchronize => {
                    let _ = self.reset_pointer();
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switch_order_survives_retired_ids_and_scene_cloning() {
        let mut d = Desktop::new(220, 180).unwrap();
        let mut add = || {
            d.add_window(screen(140, 90), Color::rgba(1, 2, 3, 255))
                .unwrap()
        };
        let (a, b, c) = (add(), add(), add());
        let keys = [c, b, a].map(WindowId::raw);
        let mut saved = d.clone();
        saved.remove_window(b).unwrap();
        saved.focus_window(a).unwrap();
        let order = keys.into_iter().map(WindowId::from_raw);
        assert!(saved.restore_switch_order(order.clone(), Some(c)).unwrap());
        assert_eq!(saved.focused(), Some(c));
        assert!(saved.ordered_window_ids().eq([a, c]));
        assert!(!saved.restore_switch_order(order, Some(c)).unwrap());
        assert!(d.ordered_window_ids().eq([a, b, c]));
    }
}
