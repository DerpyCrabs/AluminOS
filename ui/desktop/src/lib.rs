#![no_std]
#![forbid(unsafe_code)]
//! System-owned window order, pointer capture and retained scene updates.
extern crate alloc;
pub mod browser;
pub mod shell;
pub mod switching;
pub mod tiling;
pub mod launch_rules;
pub mod groups;
pub mod proof;
pub mod presentation;
pub mod outputs;
mod popup;
pub use popup::PopupParent;
use alloc::vec::Vec;
use aluminos_input::{Axis, Button, Event, InputSink};
pub use aluminos_scene::Error;
use aluminos_scene::{
    Color, Content, CpuRenderer, Frame, Image, GpuImage, Node, NodeId, Point, Rect, Renderer, Scene,
};
pub const CURSOR_WIDTH:u32=16;
pub const CURSOR_HEIGHT:u32=24;
/// One immutable system pointer for software composition and hardware planes.
pub fn cursor_image()->Result<Image,Error> {
    let rows=["X","XX","XOX","XOOX","XOOOX","XOOOOX","XOOOOOX","XOOOOOOX",
        "XOOOOOOOX","XOOOOOOOOX","XOOOOOOOOOX","XOOOOOOOOOOX","XOOOOOOOOOOOX",
        "XOOOOOOOOOOOOX","XOOOOXXXXXXXXXX","XOOOXOOX","XOOX XOOX","XOX  XOOX",
        "XX    XOOX","X     XOOX","       XOOX","       XOOX","        XX",""];
    let mut frame=Frame::new(CURSOR_WIDTH,CURSOR_HEIGHT,CURSOR_WIDTH as usize*4)?;
    for (y,row) in rows.iter().enumerate() {for (x,cell) in row.bytes().enumerate() {
        let color=match cell {b'X'=>[0,0,0,255],b'O'=>[255;4],_=>continue};
        let at=y*frame.stride()+x*4;frame.bytes_mut()[at..at+4].copy_from_slice(&color);
    }}
    frame.freeze()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowId(NodeId);
#[derive(Clone)]
struct Window {
    workspace: u8,
    browser: browser::BrowserLayers,
    gpu_publication: u64,
    configure: u64,
    decoration_view: Option<u64>,
    decoration_configure:u64,
    requested_decoration: DecorationRequest,
    decoration_extent: Option<(u32,u32)>,
    decoration_regions: Vec<(u64,Rect)>,
    id: WindowId,
    bounds: Rect,
    fullscreen_restore: Option<Rect>,
    client_decorated: bool,
    content: NodeId,
    title: NodeId,
    title_content: Option<NodeId>,
    resize_handle: Option<NodeId>,
    subsurfaces: Vec<(u64, NodeId, Rect)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecorationRequest {
    Unmanaged,
    Retired,
    Current { view: u64, generation: u64, extent: (u32, u32) },
}

impl Window {
    fn retire_decoration(&mut self) {
        if self.requested_decoration != DecorationRequest::Unmanaged {
            self.requested_decoration = DecorationRequest::Retired;
        }
        self.decoration_extent = None;
        self.decoration_regions.clear();
    }
}
#[derive(Clone, Copy)]
enum Capture {
    Move { id: WindowId, offset: Point, original: Rect, tab: Option<WindowId> },
    Resize { id: WindowId, start: Point, original: Rect },
}
impl Capture {
    fn id(self) -> WindowId { match self { Self::Move{id,..} | Self::Resize{id,..} => id } }
}
/// Immutable surface lease; GPU chrome is cropped without CPU readback.
#[derive(Clone)]
pub enum Surface { Cpu(Image), Gpu(GpuImage) }
impl From<Image> for Surface { fn from(v:Image)->Self {Self::Cpu(v)} }
impl From<GpuImage> for Surface { fn from(v:GpuImage)->Self {Self::Gpu(v)} }
impl Surface {
    pub fn width(&self)->u32 {match self {Self::Cpu(v)=>v.width(),Self::Gpu(v)=>v.width()}}
    pub fn height(&self)->u32 {match self {Self::Cpu(v)=>v.height(),Self::Gpu(v)=>v.height()}}
    fn cpu(&self)->Option<&Image> {if let Self::Cpu(v)=self {Some(v)}else{None}}
    fn region(&self,x:u32,y:u32,w:u32,h:u32)->Result<Self,Error> {Ok(match self {Self::Cpu(v)=>Self::Cpu(v.region(x,y,w,h)?),Self::Gpu(v)=>Self::Gpu(v.region(x,y,w,h)?)})}
    fn content(self)->Content {match self {Self::Cpu(v)=>Content::Image(v),Self::Gpu(v)=>Content::GpuImage(v)}}
}
struct PreparedShellRegions {regions:Vec<Rect>,node:Node,backdrop:Node,backdrop_regions:Vec<Rect>}
#[derive(Clone,Copy,Default)]
struct GeometryProjection {bounds:Option<(WindowId,Rect)>,output:Option<(u32,u32)>,fullscreen:Option<(WindowId,bool)>}
struct PreparedWindowBounds {index:usize,bounds:Rect,root:Node,title:Node,body:Node,handle:Option<Node>}
/// Immutable UI input metadata paired with a recorded raster. Native window
/// placement and the retained scene have one owner and are never copied here.
#[derive(Clone)]
pub struct ShellFrame {
    pub controls: Vec<(u64,Rect)>,
    interactive: Vec<Rect>,
    width: u32,
    height: u32,
}
impl ShellFrame {
    pub fn output_size(&self)->(u32,u32) {(self.width,self.height)}
}
#[derive(Clone, Copy)]
struct WorkspaceSelection { active: u8, count: u8 }

fn window_contains(window: &Window, point: Point) -> bool {
    let radius = if (window.decoration_view.is_some() || window.client_decorated) && window.fullscreen_restore.is_none() { GROUP_RADIUS } else { 0 };
    aluminos_scene::rounded_contains(window.bounds, radius, point)
}

const GROUP_RADIUS: u8 = 11;

#[derive(Clone, Copy)]
pub enum DesktopCommand<'a> {
    Rename { output: usize, slot: u8, name: &'a str },
    Wallpaper { output: usize, slot: u8, image: &'a str },
    Switch { output: usize, slot: u8 },
    Opening { output: usize, slot: u8, value: tiling::Opening },
    ShowDesktop { output: usize },
    Select(WindowId),
    Minimize(WindowId),
    Merge { source: WindowId, target: WindowId },
    Detach(WindowId),
    Transfer { group: groups::GroupId, output: usize, slot: u8 },
    UiScale { percent: u32 },
}

#[derive(Clone)]
pub struct Desktop {
    scene: Scene,
    background: NodeId,
    shell_backdrop: NodeId,
    shell_overlay: NodeId,
    transient_overlay: NodeId,
    shell_image: Option<Surface>,
    shell_regions: Vec<Rect>,
    shell_backdrop_regions: Vec<Rect>,
    shell_regions_dirty: bool,
    shell_interactive: Vec<Rect>,
    windows: Vec<Window>,
    groups: groups::Groups,
    popups: Vec<popup::Popup>,
    cursor: NodeId,
    cursor_image: Image,
    cursor_plane: bool,
    deferred_cursor_damage:Option<Rect>,
    width: u32,
    height: u32,
    ui_scale_percent: u32,
    outputs:outputs::Layout,
    clipboard_anchor: Option<Point>,
    launcher_anchor: Option<Point>,
    active_spaces: Vec<WorkspaceSelection>,
    workspace_names: Vec<(usize, u8, alloc::string::String)>,
    wallpapers: Vec<(usize, u8, alloc::string::String)>,
    launch_rules: launch_rules::LaunchRules,
    openings: Vec<(usize, u8, tiling::Opening)>,
    axes: [Option<i32>; 2],
    focused: Option<WindowId>,
    capture: Option<Capture>,
    workspace_hover: Option<((usize, u8), u64)>,
    visited_workspace: bool,
    primary: bool,
    damage: Vec<Rect>,
    presented: Option<ShellFrame>,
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
    /// Keep a private scene and policy snapshot until all commands succeed.
    /// Image publications are immutable leases shared by both scene trees.
    pub fn apply_batch(&mut self, version: u32, revision: &mut u64, expected: u64,
                       commands: &[DesktopCommand<'_>]) -> Result<(), Error> {
        if version != 1 || *revision != expected || !(1..=128).contains(&commands.len()) {
            return Err(Error::InvalidNode);
        }
        let next = expected.checked_add(1).ok_or(Error::NoSpace)?;
        let mut candidate = self.clone();
        for &command in commands {
            match command {
                DesktopCommand::Rename { output, slot, name } => candidate.set_workspace_text(output, slot, name.trim(), false)?,
                DesktopCommand::Wallpaper { output, slot, image } => candidate.set_workspace_text(output, slot, image, true)?,
                DesktopCommand::Switch { output, slot } => candidate.switch_workspace(output, slot)?,
                DesktopCommand::Opening { output, slot, value } => {
                    let slot = if slot == 0 { candidate.active_workspace(output) } else { slot };
                    candidate.set_workspace_opening(output, slot, value)?;
                }
                DesktopCommand::ShowDesktop { output } => candidate.toggle_show_desktop(output)?,
                DesktopCommand::Select(window) => candidate.select_group_tab(window)?,
                DesktopCommand::Minimize(window) => candidate.minimize_group(window)?,
                DesktopCommand::Merge { source, target } => candidate.merge_groups(source, target)?,
                DesktopCommand::Detach(window) => candidate.detach_group_tab(window)?,
                DesktopCommand::Transfer { group, output, slot } => candidate.transfer_group(group, output, slot)?,
                DesktopCommand::UiScale { percent } => candidate.set_ui_scale_percent(percent)?,
            }
        }
        *self = candidate;
        *revision = next;
        Ok(())
    }

    pub fn ui_scale_percent(&self) -> u32 {
        self.ui_scale_percent
    }
    pub fn title_height(&self) -> u32 {
        (shell::TITLE_HEIGHT * self.ui_scale_percent + 50) / 100
    }
    pub fn panel_height(&self) -> u32 {
        (shell::PANEL_HEIGHT * self.ui_scale_percent + 50) / 100
    }
    pub fn work_area(&self, output: Rect) -> Result<Rect, Error> {
        shell::work_area_for(output, self.panel_height(), self.title_height())
    }
    pub fn set_ui_scale_percent(&mut self, percent: u32) -> Result<(), Error> {
        if !(100..=300).contains(&percent) {
            return Err(Error::InvalidNode);
        }
        if percent == self.ui_scale_percent {
            return Ok(());
        }
        let new_panel = (shell::PANEL_HEIGHT * percent + 50) / 100;
        let new_title = (shell::TITLE_HEIGHT * percent + 50) / 100;
        if self.windows.iter().any(|w| w.fullscreen_restore.is_none() && !w.client_decorated && w.bounds.height <= new_title) {
            return Err(Error::InvalidNode);
        }
        let old_scale = self.ui_scale_percent;
        self.ui_scale_percent = percent;
        let mut edits = Vec::new();
        if let Err(error) = (|| -> Result<(), Error> {
            edits.try_reserve_exact(self.windows.len()).map_err(|_| Error::NoSpace)?;
            for i in 0..self.windows.len() {
                let w = &self.windows[i];
                let bounds = if w.fullscreen_restore.is_some() || w.client_decorated {
                    w.bounds
                } else {
                    let output = self.outputs.outputs()[self.outputs.for_rect(w.bounds)];
                    shell::fit_on_output_for(w.bounds, output, new_panel, new_title).unwrap_or(w.bounds)
                };
                edits.push(self.prepare_window_bounds(i, bounds)?);
            }
            Ok(())
        })() {
            self.ui_scale_percent = old_scale;
            return Err(error);
        }
        let damage = match self.prepare_damage(core::iter::once(Rect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        })) {
            Ok(damage) => damage,
            Err(error) => {
                self.ui_scale_percent = old_scale;
                return Err(error);
            }
        };
        for edit in edits {
            let index = edit.index;
            self.commit_window_bounds(edit)?;
            self.windows[index].retire_decoration();
        }
        if let Some(damage) = damage {
            self.damage = damage;
        }
        self.sync_popups()?;
        Ok(())
    }

    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidFrame);
        }
        let outputs=outputs::Layout::new(&[Rect{x:0,y:0,width,height}])?;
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
        let shell_backdrop=scene.insert(None,Node::group())?;
        let shell_overlay=scene.insert(None,Node::group())?;
        let transient_overlay=scene.insert(None,Node::group())?;
        let cursor = scene.insert(None, Node::group())?;
        Ok(Self {
            scene,
            background,
            shell_backdrop,
            shell_overlay,
            transient_overlay,
            shell_image:None,
            shell_backdrop_regions:Vec::new(),
            shell_regions:Vec::new(),shell_regions_dirty:false,
            shell_interactive:Vec::new(),
            windows: Vec::new(),
            groups: Default::default(),
            popups: Vec::new(),
            cursor,
            cursor_image: cursor_image()?,
            cursor_plane: false,
            deferred_cursor_damage:None,
            width,
            height,
            ui_scale_percent: 100,
            outputs,
            clipboard_anchor: None,
            launcher_anchor: None,
            active_spaces: Vec::new(),
            workspace_names: Vec::new(),
            wallpapers: Vec::new(),
            launch_rules: Default::default(),
            openings: Vec::new(),
            axes: [None, None],
            focused: None,
            capture: None,
            workspace_hover: None,
            visited_workspace: false,
            primary: false,
            damage: alloc::vec![Rect{x:0,y:0,width,height}],
            presented: None,
        })
    }
    pub fn output_layout(&self)->&outputs::Layout {&self.outputs}
    /// Install actual output rectangles before capturing per-monitor frames.
    /// Layout changes reset absolute-axis synchronization and drag capture.
    pub fn configure_outputs(&mut self,rectangles:&[Rect])->Result<Vec<(WindowId,Rect)>,Error> {
        let layout=outputs::Layout::new(rectangles)?;
        if layout==self.outputs {return Ok(Vec::new());}
        let (width,height)=layout.extent();
        let mut damage=Vec::new();damage.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        damage.push(Rect{x:0,y:0,width,height});
        let changed=if (width,height)==(self.width,self.height) {self.reset_pointer()?;Vec::new()}
            else {self.resize_output(width,height)?};
        self.outputs=layout;self.damage=damage;self.sync_popups()?;Ok(changed)
    }
    /// Reflow retained windows after a display mode change. Surface identities
    /// survive; callers negotiate returned body extents with their producers.
    /// Capture is cancelled and the pointer waits for fresh absolute reports.
    pub fn resize_output(&mut self, width:u32, height:u32) -> Result<Vec<(WindowId,Rect)>,Error> {
        if width==0 || height<self.title_height() || width>i32::MAX as u32 || height>i32::MAX as u32 {return Err(Error::InvalidFrame);}
        if (width,height)==(self.width,self.height) {return Ok(Vec::new());}
        let outputs=outputs::Layout::new(&[Rect{x:0,y:0,width,height}])?;
        let projection=GeometryProjection{output:Some((width,height)),..Default::default()};
        let count=self.windows.iter().filter(|w|projected_bounds(w,projection)!=w.bounds).count();
        let mut changed=Vec::new();changed.try_reserve_exact(count).map_err(|_|Error::NoSpace)?;
        let mut edits=Vec::new();edits.try_reserve_exact(count).map_err(|_|Error::NoSpace)?;
        for (i,w) in self.windows.iter().enumerate() {
            let bounds=if self.presented.is_some() {w.bounds} else {projected_bounds(w,projection)};
            if bounds!=w.bounds {changed.push((w.id,bounds));edits.push(self.prepare_window_bounds(i,bounds)?);}
        }
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,self.active_shell_regions(),false,projection,None)?,None=>None,
        };
        let mut damage=Vec::new();damage.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        damage.push(Rect{x:0,y:0,width,height});
        for node in [self.background,self.cursor,self.shell_overlay] {self.scene.get(node)?;}
        self.scene.update(self.background,solid(Rect{x:0,y:0,width,height},Color::rgba(24,28,38,255)))?;
        for edit in edits {self.commit_window_bounds(edit)?;}
        self.width=width;self.height=height;self.outputs=outputs;self.commit_pointer_reset()?;self.deferred_cursor_damage=None;
        self.commit_shell_regions(prepared)?;self.damage=damage;self.sync_popups()?;Ok(changed)
    }
    /// End native drag/capture without changing retained windows or output.
    /// A resumed output requires fresh absolute reports for both axes.
    pub fn reset_pointer(&mut self)->Result<(),Error> {
        self.scene.get(self.cursor)?;
        let pending=match (self.deferred_cursor_damage,self.cursor_bounds()) {
            (Some(_),Some(_))=>Some(Rect{x:0,y:0,width:self.width,height:self.height}),
            (Some(r),_)|(_,Some(r))=>Some(r),_=>None,
        };
        match self.prepare_damage(pending.into_iter()) {
            Ok(damage)=>{if let Some(damage)=damage {self.damage=damage;}self.deferred_cursor_damage=None;},
            Err(Error::NoSpace)=>self.deferred_cursor_damage=pending,
            Err(error)=>return Err(error),
        }
        self.commit_pointer_reset()
    }
    fn commit_pointer_reset(&mut self)->Result<(),Error> {
        self.axes=[None,None];self.primary=false;self.release_capture();
        self.scene.update(self.cursor,Node::group())?;Ok(())
    }
    /// Enter/leave a real borderless output-sized mode. All fallible metadata
    /// preparation precedes publication of geometry, chrome, focus and damage.
    pub fn set_fullscreen(&mut self,id:WindowId,enabled:bool)->Result<Rect,Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let window=&self.windows[i];let old=window.bounds;
        if !self.window_visible(window) { return Err(Error::InvalidNode); }
        if enabled==window.fullscreen_restore.is_some() {return Ok(old);}
        let bounds=self.fullscreen_bounds(id,enabled).ok_or(Error::InvalidNode)?;
        let edit=self.prepare_window_mode(i,bounds,enabled,window.client_decorated)?;
        let projection=GeometryProjection{bounds:Some((id,bounds)),fullscreen:Some((id,enabled)),..Default::default()};
        let shell=match &self.shell_image {Some(image)=>self.prepare_shell_regions(image,self.active_shell_regions(),false,projection,Some(id))?,None=>None};
        let damage=self.prepare_group_damage([old,bounds].into_iter().chain(self.visible_popups().map(|(_,r)|r)))?;
        for node in [id.0,self.shell_overlay,self.cursor] {self.scene.get(node)?;}
        self.commit_window_bounds(edit)?;
        self.windows[i].fullscreen_restore=enabled.then_some(old);
        let rounded = !enabled && (self.windows[i].decoration_view.is_some() || self.windows[i].client_decorated);
        self.scene.set_shadow(id.0, rounded)?;
        self.scene.set_clip_radius(id.0, if rounded { GROUP_RADIUS } else { 0 })?;
        self.scene.raise(id.0)?;self.scene.raise(self.shell_overlay)?;self.scene.raise(self.cursor)?;
        self.windows[i..].rotate_left(1);self.focused=Some(id);
        self.commit_shell_regions(shell)?;
        if let Some(damage)=damage {self.damage=damage;}
        self.release_capture();
        self.sync_popups()?;Ok(bounds)
    }
    /// Prospective geometry for a producer configure; does not mutate the scene.
    pub fn fullscreen_bounds(&self,id:WindowId,enabled:bool)->Option<Rect> {
        let w=self.windows.iter().find(|w|w.id==id)?;
        if enabled==w.fullscreen_restore.is_some() {return Some(w.bounds);}
        if enabled {return Some(self.outputs.outputs()[self.outputs.for_rect(w.bounds)]);}
        let mut r=w.fullscreen_restore?;
        r.width=r.width.min(self.width);r.height=r.height.min(self.height);
        r.x=r.x.clamp(0,(self.width-r.width) as i32);r.y=r.y.clamp(0,(self.height-r.height) as i32);Some(r)
    }
    fn effective_shell_regions<'a>(&self,interactive:&'a [Rect],projection:GeometryProjection)->Result<alloc::borrow::Cow<'a,[Rect]>,Error> {
        if !self.windows.iter().any(|w|self.window_visible(w) && projected_fullscreen(w,projection)) {return Ok(alloc::borrow::Cow::Borrowed(interactive));}
        let mut regions=Vec::new();regions.try_reserve_exact(interactive.len()).map_err(|_|Error::NoSpace)?;
        regions.extend_from_slice(interactive);
        for window in &self.windows {if self.window_visible(window) && projected_fullscreen(window,projection) {regions=subtract_regions(regions,projected_bounds(window,projection))?;}}
        Ok(alloc::borrow::Cow::Owned(regions))
    }
    /// Client-side decorated windows draw their own titlebar/chrome with zero
    /// server-side top inset while keeping rounded corners and drop shadow.
    pub fn is_client_decorated(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.id == id && w.client_decorated)
    }
    pub fn set_client_decorated(&mut self, id: WindowId, enabled: bool) -> Result<(), Error> {
        let i = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        if self.windows[i].client_decorated == enabled {
            return Ok(());
        }
        let bounds = self.windows[i].bounds;
        let fullscreen = self.windows[i].fullscreen_restore.is_some();
        if !enabled && !fullscreen && bounds.height < self.title_height() {
            return Err(Error::InvalidNode);
        }
        let edit = self.prepare_window_mode(i, bounds, fullscreen, enabled)?;
        let damage = self.prepare_damage(core::iter::once(shadow_bounds(bounds)))?;
        self.commit_window_bounds(edit)?;
        self.windows[i].client_decorated = enabled;
        if enabled {
            self.windows[i].decoration_view = None;
            self.windows[i].retire_decoration();
        }
        let rounded = !fullscreen && (self.windows[i].decoration_view.is_some() || enabled);
        self.scene.set_shadow(id.0, rounded)?;
        self.scene.set_clip_radius(id.0, if rounded { GROUP_RADIUS } else { 0 })?;
        self.shell_regions_dirty = true;
        if let Some(damage) = damage {
            self.damage = damage;
        }
        Ok(())
    }
    /// Start an interactive compositor move for a client-decorated window when
    /// the primary button is currently pressed inside that window.
    pub fn begin_move(&mut self, id: WindowId) -> Result<bool, Error> {
        if !self.primary || self.capture.is_some() {
            return Ok(false);
        }
        let Some(p) = self.pointer() else { return Ok(false); };
        let Some(i) = self.windows.iter().position(|w| w.id == id) else { return Err(Error::InvalidNode); };
        let w = &self.windows[i];
        if !self.window_visible(w) || w.fullscreen_restore.is_some() || !window_contains(w, p) {
            return Ok(false);
        }
        if i + 1 != self.windows.len() || self.focused != Some(id) {
            self.focus_window(id)?;
        }
        let bounds = self.windows.last().expect("focused window").bounds;
        self.capture = Some(Capture::Move {
            id,
            original: bounds,
            tab: None,
            offset: Point { x: p.x - bounds.x, y: p.y - bounds.y },
        });
        Ok(true)
    }
    /// Apply native shell geometry while retaining the application's image.
    pub fn set_bounds(&mut self,id:WindowId,bounds:Rect)->Result<(),Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let min_height = if self.windows[i].client_decorated { 1 } else { self.title_height() };
        if bounds.x<0 || bounds.y<0 || bounds.width==0 || bounds.height<min_height
            || u64::from(bounds.x as u32)+u64::from(bounds.width)>u64::from(self.width)
            || u64::from(bounds.y as u32)+u64::from(bounds.height)>u64::from(self.height) {return Err(Error::InvalidNode);}
        if self.windows[i].fullscreen_restore.is_some() {return Err(Error::InvalidNode);}
        self.apply_window_geometry(i, bounds)
    }
    fn apply_window_geometry(&mut self, i: usize, bounds: Rect) -> Result<(), Error> {
        let id=self.windows[i].id;
        let old=self.windows[i].bounds;
        if old == bounds { return Ok(()); }
        let edit=self.prepare_window_bounds(i,bounds)?;
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,self.active_shell_regions(),false,GeometryProjection{bounds:Some((id,bounds)),..Default::default()},None)?,None=>None,
        };
        let damage=self.prepare_group_damage([old,bounds].into_iter())?;
        self.scene.get(self.shell_overlay)?;
        // All node identities are validated and all metadata is prepared. No
        // allocation or external callback can split this owned publication.
        self.commit_window_bounds(edit)?;self.commit_shell_regions(prepared)?;
        if let Some(damage)=damage {self.damage=damage;}
        self.sync_popups()
    }
    fn prepare_window_bounds(&self,i:usize,bounds:Rect)->Result<PreparedWindowBounds,Error> {
        let w = &self.windows[i];
        self.prepare_window_mode(i,bounds,w.fullscreen_restore.is_some(),w.client_decorated)
    }
    fn prepare_window_mode(&self,i:usize,bounds:Rect,fullscreen:bool,client_decorated:bool)->Result<PreparedWindowBounds,Error> {
        let w=&self.windows[i];let id=w.id;
        let frameless = fullscreen || client_decorated;
        let inset=if frameless{0}else{self.title_height()};
        let (title_id,body_id,handle_id)=(w.title,w.content,w.resize_handle);
        let mut root=self.scene.get(id.0)?.clone();root.position=Point{x:bounds.x,y:bounds.y};
        root.clip=Some(if self.window_visible(w) {Rect{x:0,y:0,width:bounds.width,height:bounds.height}} else {Rect{x:0,y:0,width:0,height:0}});
        if let Content::Solid{width,height,..}=&mut root.content {*width=bounds.width;*height=bounds.height;}
        let mut title=self.scene.get(title_id)?.clone();
        title.clip=frameless.then_some(Rect{x:0,y:0,width:0,height:0});
        if let Content::Solid{width,height,..}=&mut title.content {*width=bounds.width;*height=self.title_height();}
        let mut body=self.scene.get(body_id)?.clone();body.position.y=inset as i32;body.clip=Some(Rect{x:0,y:0,width:bounds.width,height:bounds.height-inset});
        let handle=if let Some(id)=handle_id {
            let inset=if w.decoration_view.is_some(){12}else{10};
            let mut node=self.scene.get(id)?.clone();node.clip=frameless.then_some(Rect{x:0,y:0,width:0,height:0});node.position=Point{x:bounds.width.saturating_sub(inset) as i32,y:bounds.height.saturating_sub(inset) as i32};Some(node)
        }else{None};
        Ok(PreparedWindowBounds{index:i,bounds,root,title,body,handle})
    }
    fn commit_window_bounds(&mut self,edit:PreparedWindowBounds)->Result<(),Error> {
        self.configure_browser_group(edit.index, &edit.body)?;
        let old_output=self.outputs.for_rect(self.windows[edit.index].bounds);
        let new_output=self.outputs.for_rect(edit.bounds);
        let destination_space=self.active_workspace(new_output);
        let w=&mut self.windows[edit.index];
        if old_output != new_output {w.workspace=destination_space;}
        let inset = edit.body.position.y;
        self.scene.update(w.id.0,edit.root)?;self.scene.update(w.title,edit.title)?;self.scene.update(w.content,edit.body)?;
        for &(_, node_id, rect) in &w.subsurfaces {
            let mut sub = self.scene.get(node_id)?.clone();
            sub.position = Point { x: rect.x, y: rect.y.saturating_add(inset) };
            self.scene.update(node_id, sub)?;
        }
        if let Some(node)=edit.handle {self.scene.update(w.resize_handle.expect("prepared handle"),node)?;}
        if (w.bounds.width, w.bounds.height) != (edit.bounds.width, edit.bounds.height) {
            let extent = (edit.bounds.width, edit.bounds.height);
            if matches!(w.requested_decoration, DecorationRequest::Current { extent: target, .. } if target == extent) {
                w.decoration_extent = None;
                w.decoration_regions.clear();
            } else {
                w.retire_decoration();
            }
        }
        w.bounds=edit.bounds;Ok(())
    }
    fn workspace_placement(&self, output: usize, workspace: u8, bounds: Rect)
        -> Result<(Rect, Option<u8>, Option<WindowId>), Error>
    {
        let opening = self.workspace_opening(output, workspace);
        let mut occupied = [None; 3];
        if opening == tiling::Opening::Thirds {
            for window in &self.windows {
                if window.workspace != workspace || self.outputs.for_rect(window.bounds) != output { continue; }
                if let Some(group) = self.window_group(window.id) {
                    if group.active() == window.id {
                        if let Some(slot) = group.third { occupied[usize::from(slot)] = Some(window.id); }
                    }
                }
            }
        }
        let third = (opening == tiling::Opening::Thirds)
            .then(|| occupied.iter().position(Option::is_none).unwrap_or(2) as u8);
        let bounds = if opening == tiling::Opening::Floating { bounds } else {
            let area = self.work_area(self.outputs.outputs()[output])?;
            opening.group_bounds(area, third, 8).filter(|r| r.height >= self.title_height()).ok_or(Error::InvalidNode)?
        };
        Ok((bounds, third, third.and_then(|slot| occupied[usize::from(slot)])))
    }

    pub fn add_window(&mut self, bounds: Rect, color: Color) -> Result<WindowId, Error> {
        let title_height = self.title_height();
        if bounds.x < 0
            || bounds.y < 0
            || bounds.x as u32 >= self.width
            || bounds.y as u32 >= self.height
            || bounds.width == 0
            || bounds.height < title_height
            || bounds.width > i32::MAX as u32
            || bounds.height > i32::MAX as u32
        {
            return Err(Error::InvalidNode);
        }
        let output = self.outputs.for_rect(bounds);
        let workspace = self.active_workspace(output);
        let (bounds, third, merge_target) = self.workspace_placement(output, workspace, bounds)?;
        let single = self.groups.prepare_single()?;
        self.windows.try_reserve(1).map_err(|_|Error::NoSpace)?;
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
                    height: title_height,
                },
                Color::rgba(60, 86, 140, 255),
            ),
        )?;
        let mut content = Node::group();
        content.position.y = title_height as i32;
        content.clip = Some(Rect { x: 0, y: 0, width: bounds.width, height: bounds.height - title_height });
        let content = self.scene.insert(Some(id.0), content)?;
        let workspace = self.active_workspace(self.outputs.for_rect(bounds));
        self.groups.insert_single(single, id);
        self.windows.push(Window { workspace, browser:Default::default(), gpu_publication:0, configure:0, decoration_view:None, decoration_configure:0, requested_decoration:DecorationRequest::Unmanaged, decoration_extent:None, decoration_regions:Vec::new(), id, bounds, fullscreen_restore:None, client_decorated: false, content, title, title_content: None, resize_handle: None, subsurfaces: Vec::new() });
        self.scene.raise(self.shell_overlay)?;
        self.scene.raise(self.cursor)?;
        self.invalidate(bounds);
        self.refresh_shell_regions(false)?;
        if let Some(slot) = third {
            if let Some(target) = merge_target {
                if let Err(error) = self.merge_groups(id, target) {
                    self.remove_window(id)?;
                    return Err(error);
                }
            } else {
                self.groups.set_third(id, Some(slot));
            }
        }
        Ok(id)
    }
    pub fn visible_body_regions(&self,id:WindowId)->Result<Vec<Rect>,Error> {
        self.visible_body_regions_for(id,self.active_shell_regions(),GeometryProjection::default(),None)
    }
    fn visible_body_regions_for(&self,id:WindowId,interactive:&[Rect],prospective:GeometryProjection,raised:Option<WindowId>)->Result<Vec<Rect>,Error> {
        self.visible_body_regions_in(id,interactive,prospective,self.ordered_windows(raised))
    }
    fn visible_body_regions_in<'a>(&'a self,id:WindowId,interactive:&[Rect],prospective:GeometryProjection,order:impl Iterator<Item=&'a Window>)->Result<Vec<Rect>,Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        if !self.window_visible(&self.windows[i]) {return Ok(Vec::new());}
        let b=projected_bounds(&self.windows[i],prospective);
        let mut body=Vec::new();body.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        body.push(body_rect(b,projected_fullscreen(&self.windows[i],prospective) || self.windows[i].client_decorated,self.title_height()));
        for upper in order.filter(|w|self.window_visible(w)).skip_while(|w|w.id!=id).skip(1) {body=subtract_regions(body,projected_bounds(upper,prospective))?;}
        for &overlay in self.effective_shell_regions(interactive,prospective)?.iter() {body=subtract_regions(body,overlay)?;}
        Ok(body)
    }
    pub fn body_proof(&self,id:WindowId,frame:&Frame)->Option<proof::BodyProof> {
        let (windows,scene)=(&self.windows,&self.scene);
        let w=windows.iter().find(|w|w.id==id)?;
        let Content::Image(image)=&scene.get(w.content).ok()?.content else{return None;};
        let body=body_rect(w.bounds,w.fullscreen_restore.is_some() || w.client_decorated,self.title_height());
        let regions=self.visible_body_regions(id).ok()?;
        proof::attest(image,frame,body,self.exclude_transient(regions)?)
    }
    pub fn overlay_proof(&self,frame:&Frame)->Option<proof::BodyProof> {
        let regions=self.effective_shell_regions(self.active_shell_regions(),GeometryProjection::default()).ok()?.into_owned();
        proof::attest(self.shell_image.as_ref()?.cpu()?,frame,Rect{x:0,y:0,width:self.width,height:self.height},self.exclude_transient(regions)?)
    }
    fn exclude_transient(&self,mut regions:Vec<Rect>)->Option<Vec<Rect>> {
        if let Content::Images(images)=&self.scene.get(self.transient_overlay).ok()?.content {
            for (p,image) in images {regions=subtract_regions(regions,Rect{x:p.x,y:p.y,width:image.width(),height:image.height()}).ok()?;}
        }
        Some(regions)
    }
    /// Retain UI pixels without modifying browser frames. LibWeb's outer
    /// canvas may be opaque: exclude visible body rectangles using zero-copy
    /// image regions, preserving upper titles that occlude lower bodies.
    pub fn set_shell_content(&mut self,image:Image)->Result<(),Error> {
        if image.width()<self.width || image.height()<self.height {return Err(Error::InvalidFrame);}
        let image=image.region(0,0,self.width,self.height)?;
        let damage=aluminos_scene::try_image_damage(self.shell_image.as_ref().and_then(Surface::cpu),&image)?;
        let prepared=self.prepare_shell_regions(&Surface::Cpu(image.clone()),self.active_shell_regions(),true,GeometryProjection::default(),None)?;
        let damage=self.prepare_damage(damage.iter().map(|r|Rect{x:r.x as i32,y:r.y as i32,width:r.width,height:r.height}))?;
        self.commit_shell_regions(prepared)?;
        self.shell_image=Some(image.into());
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    /// Capture after the frontend has applied its snapshot and measured input
    /// regions, before recording the corresponding display list.
    pub fn capture_shell_frame(&self)->Result<ShellFrame,Error> {
        let mut interactive=Vec::new();interactive.try_reserve_exact(self.shell_interactive.len()).map_err(|_|Error::NoSpace)?;
        interactive.extend_from_slice(&self.shell_interactive);
        Ok(ShellFrame {controls:Vec::new(),interactive,width:self.width,height:self.height})
    }
    pub fn publish_shell_frame(&mut self,frame:ShellFrame,image:Image)->Result<(),Error> {
        if (frame.width,frame.height)!=(self.width,self.height)
            || image.width()<frame.width || image.height()<frame.height {return Err(Error::InvalidFrame);}
        let image=image.region(0,0,self.width,self.height)?;
        let tiles=aluminos_scene::try_image_damage(self.shell_image.as_ref().and_then(Surface::cpu),&image)?;
        let prepared=self.prepare_shell_regions(&Surface::Cpu(image.clone()),&frame.interactive,true,GeometryProjection::default(),None)?;
        let regions_changed=self.active_shell_regions()!=frame.interactive;
        let damage=self.prepare_damage(tiles.iter().map(|r|Rect{x:r.x as i32,y:r.y as i32,width:r.width,height:r.height})
            .chain(self.active_shell_regions().iter().chain(&frame.interactive).copied().filter(|_|regions_changed)))?;
        self.commit_shell_regions(prepared)?;
        self.shell_image=Some(image.into());self.presented=Some(frame);
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    pub fn publish_gpu_shell_frame(&mut self,frame:ShellFrame,image:GpuImage)->Result<(),Error> {
        self.publish_gpu_shell_damage(frame, image, None)
    }
    pub fn publish_gpu_shell_damage(&mut self,frame:ShellFrame,image:GpuImage,damage_rects:Option<&[Rect]>)->Result<(),Error> {
        if frame.output_size()!=(self.width,self.height) || image.width()<self.width || image.height()<self.height {return Err(Error::InvalidFrame);}
        let image=Surface::Gpu(image.region(0,0,self.width,self.height)?);
        let prepared=self.prepare_shell_regions(&image,&frame.interactive,true,GeometryProjection::default(),None)?;
        let regions_changed = self.shell_image.is_none()
            || prepared.as_ref().is_some_and(|p| p.regions != self.shell_regions || p.backdrop_regions != self.shell_backdrop_regions);
        let visible_backdrop = self.subtract_opaque_windows(
            prepared.as_ref().map_or(self.shell_backdrop_regions.as_slice(), |p| p.backdrop_regions.as_slice()).to_vec(),
        )?;
        let active_regions = prepared.as_ref().map_or(self.shell_regions.as_slice(), |p| p.regions.as_slice());
        let damage = if !regions_changed && let Some(rects) = damage_rects {
            let mut clipped = Vec::new();
            for &r in rects {
                for &region in active_regions.iter().chain(&visible_backdrop) {
                    if let Some(hit) = intersect_rects(r, region) {
                        clipped.try_reserve(1).map_err(|_| Error::NoSpace)?;
                        clipped.push(hit);
                    }
                }
            }
            self.prepare_damage(clipped.into_iter())?
        } else {
            let old_backdrop = self.subtract_opaque_windows(self.shell_backdrop_regions.clone())?;
            self.prepare_damage(
                self.shell_regions
                    .iter()
                    .chain(&old_backdrop)
                    .chain(active_regions.iter())
                    .chain(&visible_backdrop)
                    .copied(),
            )?
        };
        self.commit_shell_regions(prepared)?;self.shell_image=Some(image);self.presented=Some(frame);
        if let Some(damage)=damage {self.damage=damage;} Ok(())
    }
    fn active_shell_regions(&self)->&[Rect] {
        self.presented.as_ref().map_or(self.shell_interactive.as_slice(),|frame|frame.interactive.as_slice())
    }
    /// Hit testing must use the same geometry as the displayed raster.
    pub fn window_at(&self, point: Point) -> Option<WindowId> {
        self.windows.iter().rev().find(|w| self.window_visible(w) && window_contains(w, point)).map(|w|w.id)
    }
    pub fn input_bounds(&self,id:WindowId)->Option<Rect> {
        self.windows.iter().find(|w|w.id==id && self.window_visible(w)).map(|w|w.bounds)
    }
    pub fn input_window_ids(&self)->impl DoubleEndedIterator<Item=WindowId>+'_ {
        self.windows.iter().filter(|w|self.window_visible(w)).map(|w|w.id)
    }
    pub fn input_configure(&self,id:WindowId)->Option<u64> {
        self.windows.as_slice()
            .iter().find(|w|w.id==id).map(|w|w.configure)
    }
    pub fn input_controls(&self)->&[(u64,Rect)] {
        self.presented.as_ref().map_or(&[],|frame|frame.controls.as_slice())
    }
    /// Interactive controls from the focused window's current-size chrome.
    pub fn focused_decoration_controls(&self)->impl Iterator<Item=(u64,Rect)>+'_ {
        self.windows.iter().find(|w|Some(w.id)==self.focused && w.fullscreen_restore.is_none() && !w.client_decorated
            && !self.scene.holds_frame(w.id.0) && w.decoration_extent==Some((w.bounds.width,w.bounds.height)))
            .into_iter().flat_map(|w|w.decoration_regions.iter().filter_map(move |&(action,r)| {
                if action < 102 {return None;}
                Some((action,Rect{x:w.bounds.x.checked_add(r.x)?,y:w.bounds.y.checked_add(r.y)?,..r}))
            }))
    }
    pub fn input_focused(&self)->Option<WindowId> {
        self.focused
    }
    pub fn decoration_hit(&self,p:Point)->Option<(WindowId,u64,u64,Point)> {
        if self.shell_interactive_hit(p) {return None;}
        let windows=self.windows.as_slice();
        let window=windows.iter().rev().find(|window|self.window_visible(window) && window_contains(window,p))?;
        let local=Point{x:p.x-window.bounds.x,y:p.y-window.bounds.y};
        if self.scene.holds_frame(window.id.0) || window.fullscreen_restore.is_some() || window.client_decorated || window.decoration_extent != Some((window.bounds.width,window.bounds.height)) {return None;}
        let (action,_)=window.decoration_regions.iter().rev().find(|(_,r)|contains(*r,local))?;
        Some((window.id,window.decoration_view?,*action,local))
    }
    pub fn decoration_configure(&self,view:u64)->Option<u64> {
        self.windows.as_slice().iter()
            .find(|w|w.decoration_view==Some(view) && w.fullscreen_restore.is_none() && !w.client_decorated).map(|w|w.decoration_configure)
    }
    pub fn decoration_origin(&self,view:u64)->Option<Point> {
        self.windows.as_slice().iter()
            .find(|w|w.decoration_view==Some(view) && !self.scene.holds_frame(w.id.0) && self.window_visible(w) && w.fullscreen_restore.is_none() && !w.client_decorated).map(|w|Point{x:w.bounds.x,y:w.bounds.y})
    }
    pub fn decoration_editor_view(&self,id:WindowId)->Option<u64> {
        let windows=self.windows.as_slice();
        let window=windows.iter().find(|w|w.id==id)?;
        if window.fullscreen_restore.is_some() || window.client_decorated {return None;}
        window.decoration_regions.iter().any(|(action,_)|*action==104).then_some(window.decoration_view).flatten()
    }
    fn prepare_shell_regions(&self,image:&Surface,interactive:&[Rect],force:bool,prospective:GeometryProjection,raised:Option<WindowId>)->Result<Option<PreparedShellRegions>,Error> {
        self.prepare_shell_regions_in(image,interactive,force,prospective,self.ordered_windows(raised))
    }
    fn prepare_shell_regions_in<'a>(&'a self,image:&Surface,interactive:&[Rect],force:bool,prospective:GeometryProjection,order:impl Iterator<Item=&'a Window>+Clone)->Result<Option<PreparedShellRegions>,Error> {
        let (width,height)=prospective.output.unwrap_or((self.width,self.height));
        let screen = Rect { x: 0, y: 0, width: width.min(image.width()), height: height.min(image.height()) };
        let mut backdrop = Vec::new();
        backdrop.try_reserve(1).map_err(|_| Error::NoSpace)?;
        backdrop.push(screen);
        for overlay in interactive {
            backdrop = subtract_regions(backdrop, *overlay)?;
        }
        // The complement of the backdrop is the clipped union of interactive
        // regions. Each translucent shell pixel contributes exactly once.
        let mut regions = Vec::new();
        regions.try_reserve(1).map_err(|_| Error::NoSpace)?;
        regions.push(screen);
        for piece in &backdrop {
            regions = subtract_regions(regions, *piece)?;
        }
        for window in order.filter(|w| self.window_visible(w) && projected_fullscreen(w, prospective)) {
            let cover = projected_bounds(window, prospective);
            regions = subtract_regions(regions, cover)?;
            if self.window_is_opaque(window) {
                backdrop = subtract_regions(backdrop, cover)?;
            }
        }
        if !force && regions == self.shell_regions && backdrop == self.shell_backdrop_regions {
            return Ok(None);
        }
        let node = Self::shell_region_node(image, &regions)?;
        let backdrop_node = Self::shell_region_node(image, &backdrop)?;
        Ok(Some(PreparedShellRegions {regions, node, backdrop: backdrop_node, backdrop_regions: backdrop}))
    }

    fn shell_region_node(image: &Surface, regions: &[Rect]) -> Result<Node, Error> {
        let mut node=Node::group();
        node.content=match image {
            Surface::Cpu(image)=>{
                let mut images=Vec::new();images.try_reserve_exact(regions.len()).map_err(|_|Error::NoSpace)?;
                for r in regions {images.push((Point{x:r.x,y:r.y},image.region(r.x as u32,r.y as u32,r.width,r.height)?));}
                Content::Images(images)
            },
            Surface::Gpu(image)=>{
                let mut images=Vec::new();images.try_reserve_exact(regions.len()).map_err(|_|Error::NoSpace)?;
                for r in regions {images.push((Point{x:r.x,y:r.y},image.region(r.x as u32,r.y as u32,r.width,r.height)?));}
                Content::GpuImages(images)
            },
        };
        Ok(node)
    }
    // No allocation or foreign callbacks after preparation. All cropped leases
    // and their geometry become visible together through the existing node.
    fn commit_shell_regions(&mut self,prepared:Option<PreparedShellRegions>)->Result<(),Error> {
        if let Some(prepared)=prepared {
            self.scene.update(self.shell_backdrop,prepared.backdrop)?;
            self.shell_backdrop_regions=prepared.backdrop_regions;
            self.scene.update(self.shell_overlay,prepared.node)?;
            self.shell_regions=prepared.regions;
        }
        self.shell_regions_dirty=false;
        Ok(())
    }
    fn refresh_shell_regions(&mut self,force:bool)->Result<(),Error> {
        let Some(image)=self.shell_image.as_ref() else{return Ok(());};
        // Geometry callers may already have changed their retained nodes. A
        // failed preparation must remain retryable on the next composition.
        self.shell_regions_dirty=true;
        let prepared=self.prepare_shell_regions(image,self.active_shell_regions(),force,GeometryProjection::default(),None)?;
        self.commit_shell_regions(prepared)
    }
    pub fn set_shell_interactive_regions(&mut self,regions:Vec<Rect>)->Result<(),Error> {
        if regions.iter().any(|r|r.x<0 || r.y<0 || r.width==0 || r.height==0
            || u64::from(r.x as u32)+u64::from(r.width)>u64::from(self.width)
            || u64::from(r.y as u32)+u64::from(r.height)>u64::from(self.height)) {return Err(Error::InvalidNode);}
        if regions==self.shell_interactive {return Ok(());}
        // DOM measurement prepares a future frame. Pixels and hit regions
        // become active together when its matching raster is published.
        if self.presented.is_some() {self.shell_interactive=regions;return Ok(());}
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,&regions,false,GeometryProjection::default(),None)?,None=>None,
        };
        let damage=self.prepare_damage(self.shell_interactive.iter().chain(&regions).copied())?;
        self.commit_shell_regions(prepared)?;
        self.shell_interactive=regions;
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    /// The regions belonging to the currently displayed shell publication.
    pub fn shell_interactive_regions(&self)->&[Rect] {self.active_shell_regions()}
    /// Retain one transient image above windows and below the software cursor.
    /// Position is local to viewport; visible regions are output coordinates.
    /// Overlapping clips are unioned so translucent pixels blend exactly once.
    /// All views share the original image allocation; moving text copies no pixels.
    pub fn set_transient_image(&mut self,content:Option<(&Image,Point,Rect,&[Rect])>)->Result<(),Error> {
        let mut images=Vec::new();
        if let Some((image,position,viewport,visible))=content {
            let x=i64::from(viewport.x)+i64::from(position.x);let y=i64::from(viewport.y)+i64::from(position.y);
            let mut covered:Vec<Rect>=Vec::new();
            for clip in visible {
                let left=x.max(i64::from(viewport.x)).max(i64::from(clip.x)).max(0);
                let top=y.max(i64::from(viewport.y)).max(i64::from(clip.y)).max(0);
                let right=(x+i64::from(image.width())).min(i64::from(viewport.x)+i64::from(viewport.width))
                    .min(i64::from(clip.x)+i64::from(clip.width)).min(i64::from(self.width));
                let bottom=(y+i64::from(image.height())).min(i64::from(viewport.y)+i64::from(viewport.height))
                    .min(i64::from(clip.y)+i64::from(clip.height)).min(i64::from(self.height));
                if left>=right || top>=bottom {continue;}
                let mut pieces=Vec::new();pieces.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
                pieces.push(Rect{x:left as i32,y:top as i32,width:(right-left) as u32,height:(bottom-top) as u32});
                for prior in &covered {pieces=subtract_regions(pieces,*prior)?;}
                images.try_reserve(pieces.len()).map_err(|_|Error::NoSpace)?;
                covered.try_reserve(pieces.len()).map_err(|_|Error::NoSpace)?;
                for r in pieces {
                    images.push((Point{x:r.x,y:r.y},image.region((i64::from(r.x)-x) as u32,(i64::from(r.y)-y) as u32,r.width,r.height)?));
                    covered.push(r);
                }
            }
        }
        let previous=match &self.scene.get(self.transient_overlay)?.content {Content::Images(images)=>images.as_slice(),_=>&[]};
        if previous.len()==images.len() && previous.iter().zip(&images).all(|((a,i),(b,j))|a==b && i.same_publication(j)) {return Ok(());}
        let damage=self.prepare_damage(previous.iter().chain(&images).map(|(p,i)|Rect{x:p.x,y:p.y,width:i.width(),height:i.height()}))?;
        let mut node=Node::group();node.content=Content::Images(images);
        self.scene.update(self.transient_overlay,node)?;
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    pub fn shell_interactive_hit(&self,p:Point)->bool {
        if self.windows.iter().any(|w|self.window_visible(w) && w.fullscreen_restore.is_some() && contains(w.bounds,p)) {return false;}
        let regions=self.presented.as_ref().map_or(self.shell_interactive.as_slice(),|frame|frame.interactive.as_slice());
        regions.iter().any(|r|p.x>=r.x && p.y>=r.y && i64::from(p.x)<i64::from(r.x)+i64::from(r.width) && i64::from(p.y)<i64::from(r.y)+i64::from(r.height))
    }
    /// Retire every region reader before the producer reacquires storage.
    pub fn clear_shell_content(&mut self)->Result<(),Error> {
        let damage=self.prepare_damage(core::iter::once(Rect{x:0,y:0,width:self.width,height:self.height}))?;
        self.scene.update(self.shell_overlay,Node::group())?;
        self.scene.update(self.shell_backdrop,Node::group())?;
        self.shell_backdrop_regions.clear();
        self.presented=None;
        self.shell_image=None;self.shell_regions.clear();self.shell_regions_dirty=false;
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    /// Transfer an immutable application surface into the retained body node.
    /// The system title, window clip, ordering and pointer policy remain owned here.
    pub fn set_content(&mut self, id: WindowId, image: Image) -> Result<(), Error> {
        self.set_configured_content(id,image,0)
    }
    pub fn request_decoration(&mut self, id: WindowId, view: u64, generation: u64, extent: (u32, u32)) -> Result<(), Error> {
        let window = self.windows.iter_mut().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        window.requested_decoration = DecorationRequest::Current { view, generation, extent };
        Ok(())
    }

    /// A decoration page paints in window-local coordinates. The compositor
    /// owns placement; no screen-coordinate raster or inferred crop is used.
    pub fn set_decoration(&mut self,id:WindowId,view:u64,configure:u64,image:impl Into<Surface>,regions:Vec<(u64,Rect)>)->Result<bool,Error> {
        let image=image.into();
        let index=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let window=&self.windows[index];
        if window.client_decorated { return Ok(false); }
        let b=window.bounds;
        if window.requested_decoration != DecorationRequest::Unmanaged
            && window.requested_decoration != (DecorationRequest::Current { view, generation: configure, extent: (b.width, b.height) }) {
            return Ok(false);
        }
        if window.decoration_view == Some(view) && (configure < window.decoration_configure
            || (configure == window.decoration_configure && window.decoration_extent.is_none())) {
            return Ok(false);
        }
        if (image.width(),image.height())!=(b.width,b.height) {return Ok(false);}
        let tab_count = self.window_group(id).ok_or(Error::InvalidNode)?.tabs().len() as u64;
        if regions.iter().any(|(action,r)|!(100..105 + tab_count).contains(action) || r.x<0 || r.y<0
            || r.width==0 || r.height==0 || r.x as u64+u64::from(r.width)>u64::from(b.width)
            || r.y as u64+u64::from(r.height)>u64::from(b.height)) {return Err(Error::InvalidFrame);}
        let title_height = self.title_height();
        let mut title=self.scene.get(window.title)?.clone();
        title.content=image.region(0,0,b.width,title_height)?.content();
        title.clip=window.fullscreen_restore.is_some().then_some(Rect{x:0,y:0,width:0,height:0});
        let handle=if let Some(handle)=window.resize_handle {
            let mut node=self.scene.get(handle)?.clone();
            node.clip=window.fullscreen_restore.is_some().then_some(Rect{x:0,y:0,width:0,height:0});
            node.position=Point{x:b.width as i32-12,y:b.height as i32-12};
            node.content=image.region(b.width-12,b.height-12,12,12)?.content();
            Some((handle,node))
        } else {None};
        let (title_id,editor)=(window.title,window.title_content);
        let fullscreen = window.fullscreen_restore.is_some();
        let adding_chrome = window.decoration_view.is_none() && !fullscreen;
        let has_handle = handle.is_some();
        let prepared_damage = if fullscreen {
            None
        } else if adding_chrome {
            self.prepare_window_damage(index, core::iter::once(shadow_bounds(b)))?
        } else {
            let title_rect = Rect { x: b.x, y: b.y, width: b.width, height: title_height.min(b.height) };
            let handle_rect = has_handle.then(|| Rect {
                x: b.x + b.width as i32 - 12,
                y: b.y + b.height as i32 - 12,
                width: 12,
                height: 12,
            });
            self.prepare_window_damage(
                index,
                core::iter::once(title_rect).chain(handle_rect),
            )?
        };
        self.scene.update(title_id,title)?;
        if let Some(editor)=editor {self.scene.update(editor,Node::group())?;}
        if let Some((id,node))=handle {self.scene.update(id,node)?;}
        if adding_chrome {
            self.scene.set_shadow(id.0, true)?;
            self.scene.set_clip_radius(id.0, GROUP_RADIUS)?;
            self.shell_regions_dirty = true;
        }
        self.windows[index].decoration_view=Some(view);self.windows[index].decoration_configure=configure;
        self.windows[index].decoration_extent=Some((b.width,b.height));
        self.windows[index].decoration_regions=regions;
        if let Some(damage)=prepared_damage {self.damage=damage;}
        self.present_group_if_ready(id)?;
        Ok(true)
    }
    pub fn waiting_for_group_frame(&self, id: WindowId) -> bool {
        self.scene.holds_frame(id.0)
    }

    fn present_group_if_ready(&mut self, id: WindowId) -> Result<(), Error> {
        if !self.scene.holds_frame(id.0) { return Ok(()); }
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let bounds = window.bounds;
        if window.decoration_extent != Some((bounds.width, bounds.height)) { return Ok(()); }
        let expected = (bounds.width, bounds.height - window_inset(window, self.title_height()));
        let matches = match &self.scene.get(window.content)?.content {
            Content::Image(image) => (image.width(), image.height()) == expected,
            Content::GpuImage(image) => (image.width(), image.height()) == expected,
            // A window may own a solid body before its first client paint.
            _ => true,
        };
        if matches {
            self.scene.release_frame(id.0)?;
            self.invalidate(shadow_bounds(bounds));
        }
        Ok(())
    }

    pub fn set_configured_content(&mut self,id:WindowId,image:Image,configure:u64)->Result<(),Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let window = &self.windows[index];
        let mut node = self.scene.get(window.content)?.clone();
        let inset=window_inset(window, self.title_height());
        let bounds=window.bounds;
        let previous=match &node.content {Content::Image(old)=>Some(old),_=>None};
        // Replaced geometry can expose old body pixels outside the new image.
        let same_extent=previous.is_some_and(|old|old.width()==image.width() && old.height()==image.height());
        // Hidden windows still adopt the latest immutable publication. Exposure
        // invalidates the uncovered area, so comparing hidden pixels is wasted.
        let body = Rect { y: bounds.y + inset as i32, height: bounds.height - inset, ..bounds };
        let damage = if !self.window_visible(window) || (same_extent && self.has_occluders_above(index)
            && self.visible_damage_for_window(index, core::iter::once(body))?.is_empty()) {
            None
        } else if !same_extent {
            self.prepare_window_damage(index, core::iter::once(body))?
        } else {
            let tiles=aluminos_scene::try_image_damage(previous,&image)?;
            self.prepare_window_damage(index, tiles.iter().filter_map(|r| {
                let width=r.width.min(bounds.width.saturating_sub(r.x));
                let height=r.height.min(bounds.height.saturating_sub(inset).saturating_sub(r.y));
                (width!=0 && height!=0).then(||Rect{x:bounds.x+r.x as i32,y:bounds.y+inset as i32+r.y as i32,width,height})
            }))?
        };
        // Prepare every fallible metadata allocation before replacing the
        // producer lease; NoSpace leaves both old pixels and damage intact.
        node.content = Content::Image(image);
        self.scene.update(window.content, node)?;
        self.windows[index].configure=configure;
        self.windows[index].gpu_publication = 0;
        if let Some(damage)=damage {self.damage=damage;}
        self.present_group_if_ready(id)
    }
    /// Damage describes the change from one particular immutable publication.
    /// A discarded or superseded predecessor requires repainting the full body.
    pub fn publish_gpu_damage(&mut self, id: WindowId, image: GpuImage, configure: u64,
        previous: u64, publication: u64, rect: Rect) -> Result<(), Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let contiguous = previous != 0 && self.windows[index].gpu_publication == previous;
        self.set_configured_gpu_content(id, image, configure,
            contiguous.then_some(core::slice::from_ref(&rect)))?;
        self.windows[index].gpu_publication = publication;
        Ok(())
    }
    /// Publish an immutable GPU body without mapping or comparing its pixels.
    /// Damage is in content coordinates; None means the whole body. A shape or
    /// storage change always invalidates the body, including newly exposed pixels.
    pub fn set_configured_gpu_content(&mut self,id:WindowId,image:GpuImage,configure:u64,damage:Option<&[Rect]>)->Result<(),Error> {
        let index=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let window=&self.windows[index];
        let mut node=self.scene.get(window.content)?.clone();
        let inset=window_inset(window, self.title_height());
        let bounds=window.bounds;
        let same_extent=matches!(&node.content,Content::GpuImage(old) if old.width()==image.width() && old.height()==image.height() && old.format()==image.format());
        let prepared = if !same_extent || damage.is_none() {
            self.prepare_window_damage(index, core::iter::once(Rect{y:bounds.y+inset as i32,height:bounds.height-inset,..bounds}))?
        } else {
            self.prepare_window_damage(index, damage.unwrap().iter().filter_map(|&r| {
                let r=clip_damage(image.width().min(bounds.width),image.height().min(bounds.height-inset),r)?;
                Some(Rect{x:bounds.x+r.x,y:bounds.y+inset as i32+r.y,..r})
            }))?
        };
        node.content=Content::GpuImage(image);
        self.scene.update(window.content,node)?;
        let window=&mut self.windows[index];
        window.configure=configure;
        window.gpu_publication=0;
        if let Some(damage)=prepared {self.damage=damage;}
        self.present_group_if_ready(id)
    }
    /// Publish an immutable GPU subsurface anchored inside a window's client
    /// area (for example, an embedded child HWND webview). Subsurfaces clip
    /// and move automatically with their parent window and stay above its body.
    pub fn set_subsurface_gpu_content(
        &mut self,
        id: WindowId,
        key: u64,
        rect: Rect,
        image: GpuImage,
        damage: Option<&[Rect]>,
    ) -> Result<(), Error> {
        if key == 0 || rect.width == 0 || rect.height == 0 {
            return Err(Error::InvalidFrame);
        }
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let window = &self.windows[index];
        let inset = window_inset(window, self.title_height());
        let bounds = window.bounds;
        let handle = window.resize_handle;
        let existing = window.subsurfaces.iter().position(|&(k, _, _)| k == key);
        let (old_node_id, old_rect, same_extent) = if let Some(pos) = existing {
            let (_, node_id, prev_rect) = window.subsurfaces[pos];
            let same = prev_rect == rect
                && matches!(
                    &self.scene.get(node_id)?.content,
                    Content::GpuImage(old)
                        if old.width() == image.width()
                            && old.height() == image.height()
                            && old.format() == image.format()
                );
            (Some((pos, node_id)), Some(prev_rect), same)
        } else {
            (None, None, false)
        };
        let to_screen = |r: Rect| Rect {
            x: bounds.x.saturating_add(r.x),
            y: bounds.y.saturating_add(inset as i32).saturating_add(r.y),
            width: r.width,
            height: r.height,
        };
        let body_clip = Rect {
            x: bounds.x,
            y: bounds.y.saturating_add(inset as i32),
            width: bounds.width,
            height: bounds.height.saturating_sub(inset),
        };
        let prepared = if !same_extent || damage.is_none() {
            let rects = old_rect
                .into_iter()
                .chain(core::iter::once(rect))
                .filter_map(|r| intersect_rects(to_screen(r), body_clip));
            self.prepare_window_damage(index, rects)?
        } else {
            let rects = damage.unwrap().iter().filter_map(|&r| {
                let c = clip_damage(image.width().min(rect.width), image.height().min(rect.height), r)?;
                intersect_rects(
                    Rect {
                        x: bounds.x.saturating_add(rect.x).saturating_add(c.x),
                        y: bounds.y.saturating_add(inset as i32).saturating_add(rect.y).saturating_add(c.y),
                        width: c.width,
                        height: c.height,
                    },
                    body_clip,
                )
            });
            self.prepare_window_damage(index, rects)?
        };
        let mut node = Node::group();
        node.position = Point {
            x: rect.x,
            y: rect.y.saturating_add(inset as i32),
        };
        node.clip = Some(Rect { x: 0, y: 0, width: rect.width, height: rect.height });
        node.content = Content::GpuImage(image);
        if let Some((pos, node_id)) = old_node_id {
            self.scene.update(node_id, node)?;
            self.windows[index].subsurfaces[pos].2 = rect;
        } else {
            self.windows[index].subsurfaces.try_reserve(1).map_err(|_| Error::NoSpace)?;
            let node_id = self.scene.insert(Some(id.0), node)?;
            self.windows[index].subsurfaces.push((key, node_id, rect));
            if let Some(handle) = handle {
                let _ = self.scene.raise(handle);
            }
        }
        if let Some(damage) = prepared {
            self.damage = damage;
        }
        Ok(())
    }
    /// Remove a previously published GPU subsurface from `id`, if present.
    pub fn remove_subsurface(&mut self, id: WindowId, key: u64) -> Result<(), Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let Some(pos) = self.windows[index].subsurfaces.iter().position(|&(k, _, _)| k == key) else {
            return Ok(());
        };
        let window = &self.windows[index];
        let inset = window_inset(window, self.title_height());
        let bounds = window.bounds;
        let (_, node_id, rect) = window.subsurfaces[pos];
        let body_clip = Rect {
            x: bounds.x,
            y: bounds.y.saturating_add(inset as i32),
            width: bounds.width,
            height: bounds.height.saturating_sub(inset),
        };
        let screen = Rect {
            x: bounds.x.saturating_add(rect.x),
            y: bounds.y.saturating_add(inset as i32).saturating_add(rect.y),
            width: rect.width,
            height: rect.height,
        };
        let prepared = self.prepare_window_damage(index, intersect_rects(screen, body_clip).into_iter())?;
        self.scene.remove(node_id)?;
        self.windows[index].subsurfaces.remove(pos);
        if let Some(damage) = prepared {
            self.damage = damage;
        }
        Ok(())
    }
    /// Drop a retiring subsurface's GPU lease without flashing or damaging the
    /// screen, optionally freezing its last rendered pixels until the replacement
    /// swapchain presents.
    pub fn replace_subsurface_quiet(
        &mut self,
        id: WindowId,
        key: u64,
        replacement: Option<Image>,
    ) -> Result<(), Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let Some(pos) = self.windows[index].subsurfaces.iter().position(|&(k, _, _)| k == key) else {
            return Ok(());
        };
        let node_id = self.windows[index].subsurfaces[pos].1;
        let mut node = self.scene.get(node_id)?.clone();
        node.content = match replacement {
            Some(image) => Content::Image(image),
            None => Content::Group,
        };
        self.scene.update(node_id, node)?;
        Ok(())
    }
    /// Drop a retiring window's GPU lease without flashing its solid fallback
    /// background or adding damage, optionally freezing its last rendered pixels
    /// until the replacement swapchain presents.
    pub fn replace_content_quiet(
        &mut self,
        id: WindowId,
        replacement: Option<Image>,
    ) -> Result<(), Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let content = self.windows[index].content;
        let mut node = self.scene.get(content)?.clone();
        node.content = match replacement {
            Some(image) => Content::Image(image),
            None => Content::Group,
        };
        self.scene.update(content, node)?;
        Ok(())
    }
    /// Select an independent display cursor plane without changing input routing.
    pub fn set_cursor_plane(&mut self, enabled: bool) -> Result<(), Error> {
        self.scene.get(self.cursor)?;
        let point=self.pointer().filter(|_|!enabled);
        let new=point.map(|p|Rect{x:p.x,y:p.y,width:CURSOR_WIDTH,height:CURSOR_HEIGHT});
        let damage=self.prepare_damage([self.deferred_cursor_damage,self.cursor_bounds(),new].into_iter().flatten())?;
        let mut node=Node::group();if let Some(p)=point {node.position=p;node.content=Content::Image(self.cursor_image.clone());}
        self.scene.update(self.cursor,node)?;self.cursor_plane=enabled;
        if let Some(damage)=damage {self.damage=damage;}self.deferred_cursor_damage=None;Ok(())
    }
    /// Release the scene reader before an exclusive system paint interval.
    pub fn clear_content(&mut self, id: WindowId) -> Result<(), Error> {
        let index = self.windows.iter().position(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let window = &self.windows[index];
        let mut node = self.scene.get(window.content)?.clone();
        node.content = Content::Group;
        let inset=window_inset(window, self.title_height());
        let bounds=window.bounds;let content=window.content;
        let rect=Rect{y:bounds.y+inset as i32,height:bounds.height-inset,..bounds};
        let visible = self.window_visible(window);
        let occluded_check = visible && self.has_occluders_above(index);
        let prepared = if occluded_check {
            self.prepare_window_damage(index, core::iter::once(rect))?
        } else {
            if visible { self.reserve_damage(rect)?; }
            None
        };
        self.scene.update(content, node)?;
        if let Some(damage) = prepared {
            self.damage = damage;
        } else if visible && !occluded_check {
            self.invalidate(rect);
        }
        Ok(())
    }
    /// A single unobscured body can occupy its original output allocation.
    /// Body-overlapping software overlays require ordinary composition until a
    /// separate cursor plane is available; they must not corrupt browser pixels.
    pub fn direct_body(&self, id: WindowId) -> Option<Rect> {
        if self.windows.len() != 1 || self.shell_image.is_some() || self.scene.holds_frame(id.0) { return None; }
        let w = self.windows.iter().find(|w| w.id == id)?;
        if !self.window_visible(w) || w.resize_handle.is_some() || w.bounds.x < 0 || w.bounds.y < 0 { return None; }
        let body = body_rect(w.bounds,w.fullscreen_restore.is_some() || w.client_decorated,self.title_height());
        if body.height == 0 || body.x as u64 + u64::from(body.width) > u64::from(self.width)
            || body.y as u64 + u64::from(body.height) > u64::from(self.height) { return None; }
        if let Some(p) = self.pointer().filter(|_| !self.cursor_plane) {
            if i64::from(p.x) < i64::from(body.x) + i64::from(body.width)
                && i64::from(p.x) + i64::from(CURSOR_WIDTH) > i64::from(body.x)
                && i64::from(p.y) < i64::from(body.y) + i64::from(body.height)
                && i64::from(p.y) + i64::from(CURSOR_HEIGHT) > i64::from(body.y) { return None; }
        }
        Some(body)
    }
    /// Paint only system pixels outside the admitted body. No browser image
    /// sampling occurs, and the caller must hold exclusive output storage.
    pub fn paint_outside_body(&self, frame: &mut Frame, body: Rect) -> Result<(), Error> {
        if frame.width() < self.width || frame.height() < self.height || body.x < 0 || body.y < 0
            || body.x as u64 + u64::from(body.width) > u64::from(self.width)
            || body.y as u64 + u64::from(body.height) > u64::from(self.height) { return Err(Error::InvalidFrame); }
        let right = body.x as u32 + body.width;
        let bottom = body.y as u32 + body.height;
        CpuRenderer.render_damage(&self.scene, frame, &[
            Rect { x: 0, y: 0, width: self.width, height: body.y as u32 },
            Rect { x: 0, y: body.y, width: body.x as u32, height: body.height },
            Rect { x: right as i32, y: body.y, width: self.width - right, height: body.height },
            Rect { x: 0, y: bottom as i32, width: self.width, height: self.height - bottom },
        ])
    }
    /// Contiguous storage needed to preserve the current reader before reuse.
    /// Includes row padding, matching the snapshot allocation exactly.
    pub fn content_snapshot_bytes(&self, id: WindowId) -> Result<usize, Error> {
        let window=self.windows.iter().find(|w|w.id==id).ok_or(Error::InvalidNode)?;
        match &self.scene.get(window.content)?.content {
            Content::GpuImage(_)=>Ok(0),
            Content::Image(image)=>image.stride().checked_mul(image.height() as usize).ok_or(Error::InvalidFrame),
            _=>Ok(0),
        }
    }
    /// Preserve the displayed pixels while retiring an application's backing
    /// allocation. This is an ownership transition, not a presentation: geometry,
    /// format and scene contents stay identical. CPU content gets independently
    /// owned bytes; immutable GPU publications already retain their allocation.
    pub fn snapshot_content(&mut self, id: WindowId) -> Result<(), Error> {
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let current=self.scene.get(window.content)?;
        // A published GPU image cannot be reused by its producer while this
        // scene holds a lease. No pixel copy or scene damage is needed.
        if matches!(current.content,Content::GpuImage(_)) {return Ok(());}
        let node=snapshot_node(current)?;
        self.scene.update(window.content,node)?;
        Ok(())
    }
    /// Native shell chrome within the existing title strip, below the pointer.
    /// The outer margins remain available for system window dragging.
    pub fn set_title_content(&mut self,id:WindowId,image:Image)->Result<(),Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let window=&self.windows[i];
        if image.width()>window.bounds.width.saturating_sub(96) || image.height()>24 {return Err(Error::InvalidNode);}
        let (title,existing,bounds)=(window.title,window.title_content,window.bounds);
        let rect=Rect{height:self.title_height(),..bounds};
        let visible = window.fullscreen_restore.is_none() && !window.client_decorated && self.window_visible(window);
        let occluded_check = visible && self.has_occluders_above(i);
        let prepared = if occluded_check {
            self.prepare_window_damage(i, core::iter::once(rect))?
        } else {
            if visible { self.reserve_damage(rect)?; }
            None
        };
        let mut node=Node::group();node.position=Point{x:48,y:6};node.content=Content::Image(image);
        if let Some(id)=existing {self.scene.update(id,node)?;}
        else {self.windows[i].title_content=Some(self.scene.insert(Some(title),node)?);}
        if let Some(damage) = prepared {
            self.damage = damage;
        } else if visible && !occluded_check {
            self.invalidate(rect);
        }
        Ok(())
    }
    pub fn remove_window(&mut self, id: WindowId) -> Result<(), Error> {
        let i = self
            .windows
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidNode)?;
        let group = self.groups.for_window(id).ok_or(Error::InvalidNode)?;
        if group.active() == id && group.tabs().len() > 1 {
            let at = group.tabs().iter().position(|&tab| tab == id).ok_or(Error::InvalidNode)?;
            let next = group.tabs().get(at + 1).copied().unwrap_or_else(||group.tabs()[at - 1]);
            if self.window_visible(&self.windows[i]) {
                self.select_group_tab(next)?;
            } else {
                // A background retirement must preserve the group's placement without raising it.
                let workspace = self.windows[i].workspace;
                let successor = self.windows.iter().position(|w| w.id == next).ok_or(Error::InvalidNode)?;
                let edit = self.prepare_window_bounds(successor, self.windows[i].bounds)?;
                self.commit_window_bounds(edit)?;
                self.windows[successor].workspace = workspace;
            }
        }
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        self.scene.remove(id.0)?;
        let removed=self.windows.remove(i);
        if let Some(active) = self.groups.remove(id) {
            let group = self.groups.for_window(active).ok_or(Error::InvalidNode)?;
            for window in self.windows.iter_mut().filter(|w| group.tabs().contains(&w.id)) {
                window.retire_decoration();
            }
        }
        self.sync_popups()?;
        self.invalidate(if removed.decoration_view.is_some() || removed.client_decorated { shadow_bounds(removed.bounds) } else { removed.bounds });
        if self.focused == Some(id) {
            let next = self.input_window_ids().next_back();
            self.focused = next;
        }
        if self.capture.is_some_and(|c| c.id() == id) {
            self.release_capture();
        }
        self.refresh_shell_regions(false)?;
        Ok(())
    }
    pub fn window_group(&self, window: WindowId) -> Option<&groups::WindowGroup> {
        self.groups.for_window(window)
    }

    pub fn request_launcher(&mut self) {
        let output = shell::active_output(self);
        self.launcher_anchor = Some(Point { x: output.x, y: output.y + output.height as i32 - 1 });
    }

    pub fn take_launcher_anchor(&mut self) -> Option<Point> { self.launcher_anchor.take() }

    pub fn request_clipboard_history(&mut self) {
        let output = shell::active_output(self);
        self.clipboard_anchor = Some(Point { x: output.x, y: output.y });
    }

    pub fn take_clipboard_anchor(&mut self) -> Option<Point> { self.clipboard_anchor.take() }

    pub fn active_workspace(&self, output: usize) -> u8 {
        self.active_spaces.get(output).map_or(1, |space| space.active)
    }

    pub fn workspace_name(&self, output: usize, slot: u8) -> Option<&str> {
        self.workspace_names.iter().find(|(o,s,_)| (*o,*s) == (output,slot)).map(|(_,_,name)|name.as_str())
    }

    pub fn workspace_wallpaper(&self, output: usize, slot: u8) -> Option<&str> {
        self.wallpapers.iter().find(|(o,s,_)| (*o,*s) == (output,slot)).map(|(_,_,image)|image.as_str())
    }

    fn set_workspace_text(&mut self, output: usize, slot: u8, name: &str, wallpaper: bool) -> Result<(), Error> {
        if output >= self.outputs.outputs().len() || slot == 0 || slot > self.workspace_count(output)
            || name.is_empty() || name.chars().any(char::is_control) { return Err(Error::InvalidNode); }
        let values = if wallpaper {
            let path_ok = !name.contains('/') || name.starts_with('/') || name.starts_with("~/");
            let extension = name.rsplit_once('.').map(|(_, ext)| ext);
            if !path_ok || !extension.is_some_and(|ext|
                ["webp", "jpg", "jpeg", "png", "avif"].iter().any(|e| ext.eq_ignore_ascii_case(e))) {
                return Err(Error::InvalidNode);
            }
            &mut self.wallpapers
        } else {
            &mut self.workspace_names
        };
        let mut owned = alloc::string::String::new();
        owned.try_reserve_exact(name.len()).map_err(|_|Error::NoSpace)?;
        owned.push_str(name);
        if let Some(entry) = values.iter_mut().find(|(o,s,_)| (*o,*s) == (output,slot)) {
            entry.2 = owned;
        } else {
            values.try_reserve(1).map_err(|_|Error::NoSpace)?;
            values.push((output,slot,owned));
        }
        Ok(())
    }

    pub fn workspace_opening(&self, output: usize, slot: u8) -> tiling::Opening {
        self.openings.iter().find(|&&(o, s, _)| o == output && s == slot)
            .map_or(tiling::Opening::Floating, |entry| entry.2)
    }

    pub fn set_workspace_opening(&mut self, output: usize, slot: u8, opening: tiling::Opening) -> Result<(), Error> {
        if output >= self.outputs.outputs().len() || slot == 0 || slot > self.workspace_count(output) {
            return Err(Error::InvalidNode);
        }
        if let Some(index) = self.openings.iter().position(|&(o, s, _)| o == output && s == slot) {
            if opening == tiling::Opening::Floating { self.openings.swap_remove(index); }
            else { self.openings[index].2 = opening; }
        } else if opening != tiling::Opening::Floating {
            self.openings.try_reserve(1).map_err(|_| Error::NoSpace)?;
            self.openings.push((output, slot, opening));
        }
        Ok(())
    }

    pub fn workspace_count(&self, output: usize) -> u8 {
        self.active_spaces.get(output).map_or(2, |space| space.count)
    }

    pub fn window_workspace(&self, id: WindowId) -> Option<u8> {
        let active = self.window_group(id)?.active();
        self.windows.iter().find(|w| w.id == active).map(|w| w.workspace)
    }

    fn window_visible(&self, window: &Window) -> bool {
        window.workspace == self.active_workspace(self.outputs.for_rect(window.bounds))
            && self.groups.for_window(window.id).is_some_and(|group| !group.hidden && group.active() == window.id)
    }

    pub fn has_damage(&self) -> bool {
        !self.damage.is_empty()
    }

    fn window_is_opaque(&self, window: &Window) -> bool {
        if self.scene.holds_frame(window.id.0) || self.scene.root_opacity(window.id.0) != Some(255) {
            return false;
        }
        if let Ok(root) = self.scene.get(window.id.0)
            && matches!(root.content, Content::Solid { color, .. } if color.a == 255)
        {
            return true;
        }
        window.fullscreen_restore.is_some()
            && self.scene.get(window.content).is_ok_and(|node| match &node.content {
                Content::GpuImage(img) => img.is_opaque(),
                Content::Image(img) => img.is_opaque(),
                Content::Solid { color, .. } => color.a == 255,
                _ => false,
            })
    }

    fn window_opaque_cover_rects(&self, window: &Window) -> [Option<Rect>; 2] {
        if !self.window_visible(window) || !self.window_is_opaque(window) {
            return [None, None];
        }
        let b = window.bounds;
        let r = u32::from(self.scene.clip_radius(window.id.0).unwrap_or(0));
        if r == 0 {
            return [Some(b), None];
        }
        let horiz = b.height.checked_sub(2 * r).filter(|&h| h > 0).map(|height| Rect {
            x: b.x,
            y: b.y + r as i32,
            width: b.width,
            height,
        });
        let vert = b.width.checked_sub(2 * r).filter(|&w| w > 0).map(|width| Rect {
            x: b.x + r as i32,
            y: b.y,
            width,
            height: b.height,
        });
        [horiz, vert]
    }

    fn subtract_opaque_windows(&self, mut parts: Vec<Rect>) -> Result<Vec<Rect>, Error> {
        for upper in &self.windows {
            for cover in self.window_opaque_cover_rects(upper).into_iter().flatten() {
                parts = subtract_regions(parts, cover)?;
                if parts.is_empty() {
                    return Ok(parts);
                }
            }
        }
        for p in &self.popups {
            if let Some(bounds) = p.blackout_rect() {
                parts = subtract_regions(parts, bounds)?;
                if parts.is_empty() {
                    return Ok(parts);
                }
            }
        }
        Ok(parts)
    }

    fn has_occluders_above(&self, index: usize) -> bool {
        self.windows[index + 1..]
            .iter()
            .any(|w| self.window_visible(w) && self.window_is_opaque(w))
            || self.popups.iter().any(|p| p.blackout_rect().is_some())
    }

    pub(crate) fn prepare_window_damage(
        &self,
        index: usize,
        rects: impl Iterator<Item = Rect>,
    ) -> Result<Option<Vec<Rect>>, Error> {
        if !self.window_visible(&self.windows[index]) {
            return Ok(None);
        }
        if !self.has_occluders_above(index) {
            return self.prepare_damage(rects);
        }
        let visible = self.visible_damage_for_window(index, rects)?;
        self.prepare_damage(visible.into_iter())
    }

    pub(crate) fn visible_damage_for_window(
        &self,
        index: usize,
        rects: impl Iterator<Item = Rect>,
    ) -> Result<Vec<Rect>, Error> {
        if !self.window_visible(&self.windows[index]) {
            return Ok(Vec::new());
        }
        let mut visible = Vec::new();
        for r in rects {
            if let Some(clipped) = clip_damage(self.width, self.height, r) {
                visible.try_reserve(1).map_err(|_| Error::NoSpace)?;
                visible.push(clipped);
            }
        }
        if visible.is_empty() {
            return Ok(visible);
        }
        for upper in &self.windows[index + 1..] {
            for cover in self.window_opaque_cover_rects(upper).into_iter().flatten() {
                visible = subtract_regions(visible, cover)?;
                if visible.is_empty() {
                    return Ok(visible);
                }
            }
        }
        for p in &self.popups {
            if let Some(bounds) = p.blackout_rect() {
                visible = subtract_regions(visible, bounds)?;
                if visible.is_empty() {
                    return Ok(visible);
                }
            }
        }
        Ok(visible)
    }

    pub fn window_is_occluded(&self, id: WindowId) -> bool {
        let Some(index) = self.windows.iter().position(|w| w.id == id) else {
            return true;
        };
        if !self.window_visible(&self.windows[index]) {
            return true;
        }
        self.visible_damage_for_window(index, core::iter::once(self.windows[index].bounds))
            .is_ok_and(|v| v.is_empty())
    }

    pub fn shell_is_occluded(&self) -> bool {
        if self.shell_image.is_none() {
            return false;
        }
        if !self.shell_regions.is_empty() {
            return false;
        }
        self.subtract_opaque_windows(self.shell_backdrop_regions.clone())
            .is_ok_and(|v| v.is_empty())
    }

    /// Keep producers and their backing stores alive across workspace switches.
    pub fn switch_workspace(&mut self, output: usize, target: u8) -> Result<(), Error> {
        if output >= self.outputs.outputs().len() || target == 0 { return Err(Error::InvalidNode); }
        let previous = self.active_workspace(output);
        if previous == target { return Ok(()); }
        if self.active_spaces.len() <= output {
            self.active_spaces.try_reserve(output + 1 - self.active_spaces.len()).map_err(|_| Error::NoSpace)?;
            self.active_spaces.resize(output + 1, WorkspaceSelection { active: 1, count: 2 });
        }
        let mut roots = Vec::new();
        roots.try_reserve(self.windows.len()).map_err(|_| Error::NoSpace)?;
        for w in self.windows.iter().filter(|w| self.outputs.for_rect(w.bounds) == output) {
            let mut node = self.scene.get(w.id.0)?.clone();
            let visible = w.workspace == target
                && self.groups.for_window(w.id).is_some_and(|group| !group.hidden && group.active() == w.id);
            let clip = Some(Rect { x: 0, y: 0, width: if visible { w.bounds.width } else { 0 },
                height: if visible { w.bounds.height } else { 0 } });
            if node.clip != clip {
                node.clip = clip;
                roots.push((w.id.0, node, w.bounds));
            }
        }
        let damage = self.prepare_group_damage(roots.iter().map(|(_, _, rect)| *rect))?;
        self.active_spaces[output].active = target;
        let overlay = match self.shell_image.as_ref() {
            Some(image) => self.prepare_shell_regions(image, self.active_shell_regions(), false, GeometryProjection::default(), None),
            None => Ok(None),
        };
        let overlay = match overlay {
            Ok(overlay) => overlay,
            Err(error) => {
                self.active_spaces[output].active = previous;
                return Err(error);
            }
        };
        for (root, node, _) in roots { self.scene.update(root, node)?; }
        self.commit_shell_regions(overlay)?;
        if let Some(damage) = damage { self.damage = damage; }
        self.release_capture();
        self.active_spaces[output].count = self.active_spaces[output].count.max(target);
        self.focused = self.windows.iter().rev()
            .find(|w| self.outputs.for_rect(w.bounds) == output && self.window_visible(w))
            .map(|w| w.id);
        self.dismiss_popups()
    }

    pub fn move_focused_to_workspace(&mut self, output: usize, target: u8) -> Result<(), Error> {
        let focused = self.focused.ok_or(Error::InvalidNode)?;
        let bounds = self.input_bounds(focused).ok_or(Error::InvalidNode)?;
        if self.outputs.for_rect(bounds) != output { return Err(Error::InvalidNode); }
        if self.active_workspace(output) == target { return Ok(()); }
        let group = self.window_group(focused).ok_or(Error::InvalidNode)?.id;
        let mut candidate = self.clone();
        candidate.switch_workspace(output, target)?;
        candidate.transfer_group(group, output, target)?;
        *self = candidate;
        Ok(())
    }

    /// Raise a retained window without recreating its subtree or surface.
    /// A programmatic focus transition cancels any old pointer gesture.
    pub fn focus_window(&mut self, id: WindowId) -> Result<(), Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        if !self.window_visible(&self.windows[i]) { return Err(Error::InvalidNode); }
        if i + 1 == self.windows.len()
            && self.focused == Some(id)
            && self.capture.is_none()
            && self.visible_popups().next().is_none()
            && !self.shell_regions_dirty
        {
            return Ok(());
        }
        let bounds=self.windows[i].bounds;
        for node in [id.0,self.shell_overlay,self.cursor] {self.scene.get(node)?;}
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,self.active_shell_regions(),false,GeometryProjection::default(),Some(id))?,None=>None,
        };
        let damage=self.prepare_group_damage(core::iter::once(bounds).chain(self.visible_popups().map(|(_,r)|r)))?;
        self.scene.raise(id.0)?;self.scene.raise(self.shell_overlay)?;self.scene.raise(self.cursor)?;
        self.windows[i..].rotate_left(1);self.focused=Some(id);
        self.commit_shell_regions(prepared)?;
        if let Some(damage)=damage {self.damage=damage;}
        self.release_capture();
        self.dismiss_popups()
    }
    fn ordered_windows(&self,raised:Option<WindowId>)->impl Iterator<Item=&Window> + Clone {
        self.windows.iter().filter(move |w|Some(w.id)!=raised)
            .chain(self.windows.iter().filter(move |w|Some(w.id)==raised))
    }
    /// Actual bottom-to-top composition order, including focus raises/reopens.
    pub fn ordered_window_ids(&self)->impl DoubleEndedIterator<Item=WindowId> + '_ {
        self.windows.iter().map(|w|w.id)
    }
    pub fn focused(&self) -> Option<WindowId> {
        self.focused
    }
    /// Restore a transient switcher's original relative stack using prepared
    /// indices, without another retained window list. New/unregistered windows keep their current slots;
    /// retired IDs are ignored. The caller then raises only committed focus.
    pub(crate) fn restore_switch_order(&mut self, order: impl DoubleEndedIterator<Item=WindowId> + Clone, target:Option<WindowId>) -> Result<bool,Error> {
        let current=self.windows.iter().filter(|w|order.clone().any(|id|id==w.id)).map(|w|w.id);
        let desired=order.clone().rev().filter(|id|self.windows.iter().any(|w|w.id==*id));
        if current.eq(desired) {
            if let Some(id)=target.filter(|id|self.focused!=Some(*id)||self.windows.last().map(|w|w.id)!=Some(*id)) {self.focus_window(id)?;return Ok(true);}
            return Ok(false);
        }
        let mut proposed=Vec::new();proposed.try_reserve_exact(self.windows.len()).map_err(|_|Error::NoSpace)?;
        proposed.extend(0..self.windows.len());
        let mut slot=0;
        for id in order.clone().rev() {
            let Some(index)=proposed.iter().position(|index|self.windows[*index].id==id) else {continue;};
            while slot<proposed.len() && !order.clone().any(|id|id==self.windows[proposed[slot]].id) {slot+=1;}
            if slot==proposed.len() {break;}
            proposed.swap(slot,index);slot+=1;
        }
        let focus_changes=target.is_some_and(|id|self.focused!=Some(id)||proposed.last().map(|index|self.windows[*index].id)!=Some(id));
        if let Some(id)=target.filter(|_|focus_changes) {
            let index=proposed.iter().position(|index|self.windows[*index].id==id).ok_or(Error::InvalidNode)?;proposed[index..].rotate_left(1);
        }
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions_in(image,self.active_shell_regions(),false,GeometryProjection::default(),
                proposed.iter().map(|index|&self.windows[*index]))?,None=>None,
        };
        let damage=self.prepare_damage(core::iter::once(Rect{x:0,y:0,width:self.width,height:self.height}))?;
        for id in proposed.iter().map(|index|self.windows[*index].id.0).chain([self.shell_overlay,self.cursor]) {self.scene.get(id)?;}
        for slot in 0..proposed.len() {
            let index=proposed[slot];self.windows.swap(slot,index);
            // Remaining proposed indices track their moved original slot.
            for next in &mut proposed[slot+1..] {if *next==slot {*next=index;}}
            self.scene.raise(self.windows[slot].id.0)?;
        }
        self.scene.raise(self.shell_overlay)?;self.scene.raise(self.cursor)?;
        self.commit_shell_regions(prepared)?;if let Some(damage)=damage {self.damage=damage;}
        if focus_changes {self.focused=target;self.release_capture();}Ok(true)
    }
    fn workspace_button_at(&self, pointer: Point) -> Option<(usize, u8)> {
        self.input_controls().iter().find_map(|&(target, rect)| {
            let key = target.checked_sub(0x10000)?;
            let output = usize::try_from(key >> 8).ok()?;
            let slot = (key & 255) as u8;
            (contains(rect, pointer) && output < self.outputs.outputs().len()
                && slot > 0 && slot <= self.workspace_count(output)).then_some((output, slot))
        })
    }

    pub fn workspace_hover_deadline(&self) -> Option<u64> {
        self.workspace_hover.map(|(_, at)| at)
    }

    pub fn update_workspace_hover(&mut self, now: u64) -> Result<bool, Error> {
        let target = match (self.capture, self.pointer()) {
            (Some(Capture::Move { id, original, .. }), Some(p)) if self.bounds(id) != Some(original)
                && self.shell_interactive_hit(p) => self.workspace_button_at(p)
                    .filter(|&(output, slot)| self.active_workspace(output) != slot),
            _ => None,
        };
        if self.workspace_hover.map(|(key, _)| key) != target {
            self.workspace_hover = target.map(|key| (key, now.saturating_add(1_800_000_000)));
        }
        let Some(((output, slot), at)) = self.workspace_hover else { return Ok(false); };
        if now < at { return Ok(false); }
        let capture = self.capture;
        self.switch_workspace(output, slot)?;
        self.capture = capture;
        self.visited_workspace = true;
        self.workspace_hover = None;
        Ok(true)
    }

    pub fn snap_drag_at_release(&mut self) -> Result<(), Error> {
        let Some(Capture::Move { id, original, tab, .. }) = self.capture else { return Ok(()) };
        if self.bounds(id) == Some(original) { return Ok(()) }
        let Some(pointer) = self.pointer() else { return Ok(()) };
        if self.visited_workspace {
            // Complete the hidden source's drop on a candidate so tab detachment,
            // workspace placement and a possible merge become visible together.
            let mut next = self.clone();
            let source = self.outputs.for_rect(original);
            let source_slot = self.window_workspace(id).ok_or(Error::InvalidNode)?;
            let visited = self.active_workspace(source);
            let destination = self.workspace_button_at(pointer).unwrap_or_else(|| {
                let output = self.outputs.nearest(pointer).0;
                (output, self.active_workspace(output))
            });
            next.switch_workspace(source, source_slot)?;
            let dropped = next.bounds(id).ok_or(Error::InvalidNode)?;
            next.set_bounds(id, original)?;
            if tab.is_some() && next.window_group(id).is_some_and(|group| group.tabs().len() > 1) {
                next.detach_group_tab(id)?;
            }
            next.switch_workspace(source, visited)?;
            let group = next.window_group(id).ok_or(Error::InvalidNode)?.id;
            next.transfer_group(group, destination.0, destination.1)?;
            if !self.shell_interactive_hit(pointer) {
                if next.workspace_opening(destination.0, destination.1) == tiling::Opening::Floating {
                    next.set_bounds(id, shell::fit_window(&next, dropped)?)?;
                }
                next.finish_group_drop(id, original, pointer)?;
            }
            *self = next;
            return Ok(());
        }
        if tab.is_some() && self.window_group(id).is_some_and(|group| group.tabs().len() > 1) {
            let dropped = self.bounds(id).ok_or(Error::InvalidNode)?;
            if original.x.abs_diff(dropped.x).max(original.y.abs_diff(dropped.y)) < 6 {
                self.set_bounds(id, original)?;
                return Ok(());
            }
            // Commit the split only on release so Escape can restore the untouched tab order.
            let mut candidate = self.clone();
            candidate.set_bounds(id, original)?;
            candidate.detach_group_tab(id)?;
            candidate.set_bounds(id, dropped)?;
            candidate.finish_group_drop(id, original, pointer)?;
            *self = candidate;
            return Ok(());
        }
        self.finish_group_drop(id, original, pointer)
    }

    fn finish_group_drop(&mut self, id: WindowId, original: Rect, pointer: Point) -> Result<(), Error> {
        if self.shell_interactive_hit(pointer) {
            if let Some((output, slot)) = self.workspace_button_at(pointer) {
                let group = self.window_group(id).ok_or(Error::InvalidNode)?.id;
                let mut candidate = self.clone();
                candidate.set_bounds(id, original)?;
                candidate.transfer_group(group, output, slot)?;
                *self = candidate;
            }
            return Ok(());
        }
        let target = self.windows.iter().rev().find(|w| w.id != id && self.window_visible(w)
            && w.fullscreen_restore.is_none() && !w.client_decorated && window_contains(w, pointer));
        let title_height = self.title_height();
        if let Some(target) = target.filter(|w| pointer.y - w.bounds.y < title_height as i32) {
            return self.merge_groups(id, target.id);
        }
        let output = self.outputs.outputs()[self.outputs.nearest(pointer).0];
        let area = self.work_area(output)?;
        if let Some(bounds) = tiling::Zone::at_edge(area, pointer).and_then(|zone| zone.bounds(area, 8))
            && bounds.width > 0 && bounds.height > title_height
        {
            self.set_bounds(id, bounds)?;
        }
        Ok(())
    }
    /// Restore the geometry recorded at the beginning of the pointer grab.
    pub fn cancel_gesture(&mut self) -> Result<bool, Error> {
        let Some(capture) = self.capture else { return Ok(false) };
        let original = match capture {
            Capture::Move { original, .. } | Capture::Resize { original, .. } => original,
        };
        let index = self.windows.iter().position(|w| w.id == capture.id()).ok_or(Error::InvalidNode)?;
        if self.windows[index].bounds != original {
            self.apply_window_geometry(index, original)?;
        }
        if let Capture::Move { id, tab: Some(previous), .. } = capture {
            if previous != id { self.select_group_tab(previous)?; }
        }
        self.release_capture();
        Ok(true)
    }
    /// System capture owner; consumers must not forward this gesture as app input.
    pub fn pointer_capture(&self) -> Option<WindowId> { self.capture.map(Capture::id) }
    pub fn pointer(&self) -> Option<Point> {
        // Preserve raw absolute axes: the next report may update only one.
        // Projection into actual monitor pixels must not overwrite the other.
        Some(self.outputs.nearest(Point {x:self.axes[0]?,y:self.axes[1]?}).1)
    }
    pub fn position(&self, id: WindowId) -> Option<Point> {
        self.windows.iter().find(|w| w.id == id).map(|w| Point {
            x: w.bounds.x,
            y: w.bounds.y,
        })
    }
    /// Current system-owned outer bounds, including the 32-pixel title.
    /// Applications may observe these to negotiate a new immutable surface.
    pub fn bounds(&self, id: WindowId) -> Option<Rect> {
        self.windows.iter().find(|w| w.id == id).map(|w| w.bounds)
    }
    /// Content coordinates exclude decorations in ordinary mode, and cover the
    /// selected physical output in fullscreen. Surface ownership is unchanged.
    pub fn content_bounds(&self,id:WindowId)->Option<Rect> {
        let title_height = self.title_height();
        self.windows.iter().find(|w|w.id==id).map(|w|body_rect(w.bounds,w.fullscreen_restore.is_some() || w.client_decorated,title_height))
    }
    pub fn is_fullscreen(&self,id:WindowId)->bool {
        self.windows.iter().any(|w|w.id==id && w.fullscreen_restore.is_some())
    }
    /// Actual displayed editor extent; the remaining title still supports drag.
    pub fn title_content_bounds(&self,id:WindowId)->Option<Rect> {
        let w=self.windows.iter().find(|w|w.id==id)?;
        if w.fullscreen_restore.is_some() || w.client_decorated {return None;}
        let node=self.scene.get(w.title_content?).ok()?;
        let Content::Image(image)=&node.content else{return None;};
        Some(Rect{x:w.bounds.x+node.position.x,y:w.bounds.y+node.position.y,
            width:image.width(),height:image.height()})
    }
    /// Opt in only when the caller can handle body-size changes. Existing windows
    /// remain fixed-size. This may allocate scene storage; the caller owns the
    /// same allocator mask used for add_window/set_content.
    pub fn set_resizable(&mut self, id: WindowId, enabled: bool) -> Result<(), Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let w=&self.windows[i];let bounds=w.bounds;
        if enabled && w.resize_handle.is_none() && (bounds.width<12 || bounds.height<48
            || u64::from(bounds.x as u32)+u64::from(bounds.width)>u64::from(self.width)
            || u64::from(bounds.y as u32)+u64::from(bounds.height)>u64::from(self.height)) {
            return Err(Error::InvalidNode);
        }
        self.reserve_damage(bounds)?;
        let w=&mut self.windows[i];
        if enabled && w.resize_handle.is_none() {
            let handle = self.scene.insert(Some(id.0), solid(
                Rect { x: w.bounds.width as i32 - 10, y: w.bounds.height as i32 - 10, width: 8, height: 8 },
                Color::rgba(60, 86, 140, 255),
            ))?;
            if w.fullscreen_restore.is_some() || w.client_decorated {
                let mut node=self.scene.get(handle)?.clone();node.clip=Some(Rect{x:0,y:0,width:0,height:0});self.scene.update(handle,node)?;
            }
            w.resize_handle = Some(handle);
        } else if !enabled {
            if let Some(handle) = w.resize_handle.take() { self.scene.remove(handle)?; }
            if matches!(self.capture, Some(Capture::Resize { id: captured, .. }) if captured == id) {
                self.release_capture();
            }
        }
        self.invalidate(bounds);
        Ok(())
    }
    fn prepare_group_damage(&self, regions: impl Iterator<Item=Rect>) -> Result<Option<Vec<Rect>>,Error> {
        if self.windows.iter().any(|w| w.decoration_view.is_some() || w.client_decorated) {
            self.prepare_damage(regions.map(shadow_bounds))
        } else {
            self.prepare_damage(regions)
        }
    }

    /// Invalidate clipped output coordinates without retaining application readers.
    fn prepare_damage(&self,regions:impl Iterator<Item=Rect>)->Result<Option<Vec<Rect>>,Error> {
        let mut regions=regions.peekable();
        if regions.peek().is_none() || self.damage.contains(&Rect{x:0,y:0,width:self.width,height:self.height}) {return Ok(None);}
        // Damage is already bounded to 128 rectangles. Copy only this bounded
        // metadata, never the potentially large old interactive-region list.
        let mut damage=Vec::new();damage.try_reserve_exact(self.damage.len()).map_err(|_|Error::NoSpace)?;
        damage.extend_from_slice(&self.damage);
        for r in regions {accumulate_damage::<true>(&mut damage,self.width,self.height,r)?;}
        // A native window move also moves its root-level transients. Reserve
        // their old/new damage before committing any window geometry.
        damage.try_reserve(self.popups.len().checked_mul(2).ok_or(Error::NoSpace)?).map_err(|_|Error::NoSpace)?;
        Ok(Some(damage))
    }
    // Reserve without changing logical damage. A single later invalidation
    // cannot allocate after this succeeds, even when it removes covered areas.
    fn reserve_damage(&mut self,rect:Rect)->Result<(),Error> {
        let Some(r)=clip_damage(self.width,self.height,rect) else{return Ok(());};
        let right=i64::from(r.x)+i64::from(r.width);let bottom=i64::from(r.y)+i64::from(r.height);
        if self.damage.iter().any(|old|old.x<=r.x && old.y<=r.y
            &&i64::from(old.x)+i64::from(old.width)>=right &&i64::from(old.y)+i64::from(old.height)>=bottom) {return Ok(());}
        self.damage.try_reserve(1).map_err(|_|Error::NoSpace)
    }
    pub fn invalidate(&mut self,r:Rect) {
        accumulate_damage::<false>(&mut self.damage,self.width,self.height,r).expect("infallible damage path");
    }
    pub fn invalidate_all(&mut self) {
        self.damage.clear();self.damage.push(Rect{x:0,y:0,width:self.width,height:self.height});
    }
    /// Render the union exactly once; the output must retain the previous pixels.
    pub fn render_pending(&mut self, frame: &mut Frame) -> Result<Vec<Rect>,Error> {
        if frame.width()!=self.width || frame.height()!=self.height {return Err(Error::InvalidFrame);}
        self.compose_pending(|scene, damage| CpuRenderer.render_damage(scene, frame, damage))
            .map(|(_, damage)| damage)
    }
    /// Capture immutable drawing inputs for execution outside the desktop
    /// owner's lock. The receiver must submit this packet or restore its damage
    /// on cancellation; capture itself does not acknowledge display completion.
    pub fn capture_composition(&mut self) -> Result<(aluminos_scene::composition::Composition, Vec<Rect>), Error> {
        let (width, height) = (self.width, self.height);
        self.compose_pending(|scene, _| scene.capture_composition(width, height))
    }
    /// The retained scene as prepared by compose_pending. Reading it for another
    /// output must not consume damage belonging to the next desktop update.
    pub fn capture_output(&self, viewport:Rect) -> Result<aluminos_scene::composition::Composition, Error> {
        let mut frame = self.scene.capture_viewport(viewport)?;
        if let Some(window) = self.windows.iter().find(|w| Some(w.id) == self.focused
            && w.browser.group.is_none() && w.fullscreen_restore.is_some() && w.bounds == viewport) {
            frame.select_direct_scanout(window.content);
        }
        Ok(frame)
    }
    pub fn prepared_scene(&self) -> &Scene {
        &self.scene
    }

    /// Prepare the retained scene for a backend without allocating or painting
    /// a CPU output frame. Damage is consumed only if the backend accepts it;
    /// on failure it remains pending for retry. The backend owns any resources
    /// retained beyond the callback and must make its own submission atomic.
    pub fn compose_pending<T, E: From<Error>>(&mut self,
        compose: impl FnOnce(&Scene, &[Rect]) -> Result<T, E>) -> Result<(T, Vec<Rect>), E> {
        self.sync_popups()?;
        if self.shell_regions_dirty {self.refresh_shell_regions(false)?;}
        if let Some(rect)=self.deferred_cursor_damage {
            if let Some(damage)=self.prepare_damage(core::iter::once(rect))? {self.damage=damage;}
            self.deferred_cursor_damage=None;
        }
        self.scene.raise(self.transient_overlay)?;self.scene.raise(self.cursor)?;
        let result = compose(&self.scene, &self.damage)?;
        Ok((result, core::mem::take(&mut self.damage)))
    }
    fn cursor_bounds(&self)->Option<Rect> {
        let node=self.scene.get(self.cursor).ok()?;
        let (width,height)=match &node.content {
            Content::Solid{width,height,..}=>(*width,*height),Content::Image(image)=>(image.width(),image.height()),_=>return None,
        };
        Some(Rect{x:node.position.x,y:node.position.y,width,height})
    }
    pub fn render(&self, frame: &mut Frame) {
        CpuRenderer.render(&self.scene, frame);
    }
    fn move_pointer(&mut self)->bool {
        match self.try_move_pointer() {Ok(())=>true,Err(Error::NoSpace)=>false,Err(error)=>panic!("owned pointer: {error:?}")}
    }
    fn try_move_pointer(&mut self)->Result<(),Error> {
        let Some(p)=self.pointer() else{return Ok(());};
        let mut old_bounds=None;let mut new_bounds=None;let mut edit=None;let mut prepared=None;
        if let Some(capture)=self.capture {
            let i=self.windows.iter().position(|w|w.id==capture.id()).ok_or(Error::InvalidNode)?;
            let w=&self.windows[i];let mut bounds=w.bounds;old_bounds=Some(bounds);
            match capture {
                Capture::Move{offset,..}=>{
                    bounds.x=(p.x-offset.x).clamp(0,self.width.saturating_sub(bounds.width) as i32);
                    let visible=if w.resize_handle.is_some() || w.client_decorated {bounds.height}else{self.title_height()};
                    bounds.y=(p.y-offset.y).clamp(0,self.height.saturating_sub(visible) as i32);
                },
                Capture::Resize{start,original,..}=>{
                    let max_width=self.width-bounds.x as u32;let max_height=self.height-bounds.y as u32;
                    bounds.width=(i64::from(original.width)+i64::from(p.x)-i64::from(start.x)).clamp(i64::from(64.min(max_width)),i64::from(max_width)) as u32;
                    bounds.height=(i64::from(original.height)+i64::from(p.y)-i64::from(start.y)).clamp(i64::from(64.min(max_height)),i64::from(max_height)) as u32;
                },
            }
            new_bounds=Some(bounds);edit=Some(self.prepare_window_bounds(i,bounds)?);
            if w.fullscreen_restore.is_some() && let Some(image) = self.shell_image.as_ref() {
                prepared = self.prepare_shell_regions(image, self.active_shell_regions(), false,
                    GeometryProjection { bounds: Some((w.id, bounds)), ..Default::default() }, None)?;
            }
            self.scene.get(self.shell_overlay)?;
        }
        self.scene.get(self.cursor)?;
        let cursor=if self.cursor_plane {None}else{Some(Rect{x:p.x,y:p.y,width:CURSOR_WIDTH,height:CURSOR_HEIGHT})};
        let old_cursor=if self.cursor_plane {None}else{self.cursor_bounds()};
        let bounds_changed = old_bounds != new_bounds;
        let cursor_changed = old_cursor != cursor;
        let shadowed = self.capture.and_then(|capture| self.windows.iter().find(|w| w.id == capture.id()))
            .is_some_and(|w| w.decoration_view.is_some() || w.client_decorated);
        let visual = |r| if shadowed { shadow_bounds(r) } else { r };
        let damage=self.prepare_damage([
            self.deferred_cursor_damage,
            if bounds_changed { old_bounds.map(visual) } else { None },
            if bounds_changed { new_bounds.map(visual) } else { None },
            if cursor_changed { old_cursor } else { None },
            if cursor_changed { cursor } else { None },
        ].into_iter().flatten())?;
        if bounds_changed && let Some(edit)=edit {self.commit_window_bounds(edit)?;self.commit_shell_regions(prepared)?;}
        if shadowed && bounds_changed && let Some(Capture::Move { id, .. }) = self.capture {
            self.scene.set_root_opacity(id.0, 224)?;
        }
        if !self.cursor_plane && cursor_changed {
            let mut node=Node::group();node.position=p;node.content=Content::Image(self.cursor_image.clone());self.scene.update(self.cursor,node)?;
        }
        if let Some(damage)=damage {self.damage=damage;}self.deferred_cursor_damage=None;self.sync_popups()
    }
    fn release_capture(&mut self) {
        self.workspace_hover = None;
        self.visited_workspace = false;
        if let Some(Capture::Move { id, .. }) = self.capture.take()
            && let Some(w) = self.windows.iter().find(|w| w.id == id && (w.decoration_view.is_some() || w.client_decorated)) {
            let damage = shadow_bounds(w.bounds);
            self.scene.set_root_opacity(id.0, 255).expect("owned window root");
            self.invalidate(damage);
        }
    }

    fn press(&mut self, pressed: bool) {
        if !pressed {
            self.primary = false;
            self.release_capture();
            return;
        }
        if self.primary {
            return;
        }
        self.primary = true;
        let Some(p) = self.pointer() else {
            return;
        };
        if self.popup_hit(p).is_some() {self.release_capture();return;}
        if self.shell_interactive_hit(p) {
            if let Some((_, button)) = self.input_controls().iter().find(|(target, rect)| *target == 1 && contains(*rect, p)) {
                self.launcher_anchor = Some(Point { x: button.x, y: button.y });
            }
            self.focused = None;
            self.release_capture();
            return;
        }
        let hit = self.window_at(p);
        if hit.is_some_and(|id| self.waiting_for_group_frame(id)) { return; }
        let Some(i)=hit.and_then(|id|self.windows.iter().position(|w|w.id==id)) else {self.focused=None;self.release_capture();return;};
        let id=self.windows[i].id;
        if i+1!=self.windows.len() || self.focused!=Some(id) {
            match self.focus_window(id) {Ok(())=>{},Err(Error::NoSpace)=>return,Err(error)=>panic!("owned focus: {error:?}")}
        }
        {
            let action = self.decoration_hit(p).map(|(_, _, action, _)| action);
            let member = action.and_then(|a| usize::try_from(a.checked_sub(105)?).ok())
                .and_then(|index| self.window_group(id)?.tabs().get(index).copied());
            if let Some(selected) = member.filter(|selected| *selected != id) {
                if self.select_group_tab(selected).is_err() { return; }
            }
            let w = self.windows.last().expect("hit window");
            let editor=action.is_some_and(|action| matches!(action, 102..=104))
                || self.title_content_bounds(w.id).is_some_and(|r|
                p.x>=r.x&&p.y>=r.y&&i64::from(p.x)<i64::from(r.x)+i64::from(r.width)
                &&i64::from(p.y)<i64::from(r.y)+i64::from(r.height));
            if i64::from(p.y) - i64::from(w.bounds.y) < i64::from(window_inset(w, self.title_height())) && !editor {
                self.capture = Some(Capture::Move {
                    id: w.id, original: w.bounds, tab: member.map(|_| id),
                    offset: Point { x: p.x - w.bounds.x, y: p.y - w.bounds.y },
                });
            } else if w.fullscreen_restore.is_none() && !w.client_decorated && w.resize_handle.is_some()
                && i64::from(p.x) - i64::from(w.bounds.x) >= i64::from(w.bounds.width) - 12
                && i64::from(p.y) - i64::from(w.bounds.y) >= i64::from(w.bounds.height) - 12 {
                self.capture = Some(Capture::Resize { id:w.id, start:p, original:w.bounds });
            }
        }
    }
}
impl InputSink for Desktop {
    fn batch(&mut self, events: &[Event]) {
        // Absolute coordinates are a report, not two independently visible motions.
        // Flush pending axes before a button transition, and once at report end.
        let mut moved = false;let mut accepted_axes=self.axes;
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
                Event::Relative { axis, delta } => {
                    for (i,extent) in [self.width,self.height].into_iter().enumerate() {
                        self.axes[i].get_or_insert((extent / 2) as i32);
                    }
                    let (i,extent)=match axis {Axis::X=>(0,self.width),Axis::Y=>(1,self.height)};
                    self.axes[i]=Some(self.axes[i].unwrap().saturating_add(delta).clamp(0,(extent-1) as i32));
                    moved=true;
                }
                Event::Button {
                    button: Button::Primary,
                    pressed,
                } => {
                    if moved {
                        if self.move_pointer(){accepted_axes=self.axes;}else{self.axes=accepted_axes;}
                        moved = false;
                    }
                    self.press(pressed);
                }
                Event::Resynchronize => {
                    self.reset_pointer().expect("owned cursor");accepted_axes=self.axes;moved=false;
                }
                _ => {}
            }
        }
        if moved && !self.move_pointer() {self.axes=accepted_axes;}
    }
}

// A single proposed geometry change, not another retained window registry.
fn snapshot_node(node:&Node)->Result<Node,Error> {
    let mut node=node.clone();
    if let Content::Image(image)=&node.content {
        let mut snapshot=Frame::new_with_format(image.width(),image.height(),image.stride(),image.format())?;
        let row_bytes=image.width() as usize*4;
        for y in 0..image.height() as usize {
            let row=y*image.stride();
            snapshot.bytes_mut()[row..row+row_bytes].copy_from_slice(&image.bytes()[row..row+row_bytes]);
        }
        node.content=Content::Image(snapshot.freeze()?);
    }
    Ok(node)
}
fn window_inset(window:&Window,title_height:u32)->u32 {if window.fullscreen_restore.is_some() || window.client_decorated {0}else{title_height}}
fn body_rect(bounds:Rect,fullscreen:bool,title_height:u32)->Rect {
    let inset=if fullscreen{0}else{title_height};Rect{y:bounds.y+inset as i32,height:bounds.height-inset,..bounds}
}
fn projected_fullscreen(window:&Window,projection:GeometryProjection)->bool {
    projection.fullscreen.filter(|(id,_)|*id==window.id).map_or(window.fullscreen_restore.is_some(),|(_,enabled)|enabled)
}
fn projected_bounds(window:&Window,prospective:GeometryProjection)->Rect {
    if let Some((width,height))=prospective.output && window.fullscreen_restore.is_some() {
        return Rect { x: 0, y: 0, width, height };
    }
    let mut bounds=prospective.bounds.filter(|(id,_)|*id==window.id).map_or(window.bounds,|(_,bounds)|bounds);
    if let Some((width,height))=prospective.output {
        bounds.width=bounds.width.min(width);bounds.height=bounds.height.min(height);
        bounds.x=bounds.x.min((width-bounds.width) as i32);bounds.y=bounds.y.min((height-bounds.height) as i32);
    }
    bounds
}

fn clip_damage(width:u32,height:u32,r:Rect)->Option<Rect> {
    let left=i64::from(r.x).max(0);let top=i64::from(r.y).max(0);
    let right=(i64::from(r.x)+i64::from(r.width)).min(i64::from(width));
    let bottom=(i64::from(r.y)+i64::from(r.height)).min(i64::from(height));
    if right<=left || bottom<=top {return None;}
    Some(Rect{x:left as i32,y:top as i32,width:(right-left) as u32,height:(bottom-top) as u32})
}

fn accumulate_damage<const FALLIBLE:bool>(damage:&mut Vec<Rect>,width:u32,height:u32,r:Rect)->Result<(),Error> {
    let Some(r)=clip_damage(width,height,r) else{return Ok(());};
    let right=i64::from(r.x)+i64::from(r.width);let bottom=i64::from(r.y)+i64::from(r.height);
    if damage.iter().any(|old|old.x<=r.x && old.y<=r.y
        &&i64::from(old.x)+i64::from(old.width)>=right &&i64::from(old.y)+i64::from(old.height)>=bottom) {return Ok(());}
    damage.retain(|old|!(r.x<=old.x && r.y<=old.y
        &&right>=i64::from(old.x)+i64::from(old.width) &&bottom>=i64::from(old.y)+i64::from(old.height)));
    if FALLIBLE {damage.try_reserve(1).map_err(|_|Error::NoSpace)?;}
    damage.push(r);
    if damage.len()>128 {damage.clear();damage.push(Rect{x:0,y:0,width,height});}
    Ok(())
}

fn push_region(parts:&mut Vec<Rect>,region:Rect)->Result<(),Error> {
    parts.try_reserve(1).map_err(|_|Error::NoSpace)?;parts.push(region);Ok(())
}
fn shadow_bounds(bounds: Rect) -> Rect {
    use aluminos_scene::{SHADOW_OFFSET_Y, SHADOW_SPREAD};
    Rect {
        x: bounds.x.saturating_sub(SHADOW_SPREAD as i32),
        y: bounds.y.saturating_sub((SHADOW_SPREAD - SHADOW_OFFSET_Y) as i32),
        width: bounds.width.saturating_add(2 * SHADOW_SPREAD),
        height: bounds.height.saturating_add(2 * SHADOW_SPREAD),
    }
}

fn intersect_rects(a: Rect, b: Rect) -> Option<Rect> {
    let left = i64::from(a.x).max(i64::from(b.x));
    let top = i64::from(a.y).max(i64::from(b.y));
    let right = (i64::from(a.x) + i64::from(a.width)).min(i64::from(b.x) + i64::from(b.width));
    let bottom = (i64::from(a.y) + i64::from(a.height)).min(i64::from(b.y) + i64::from(b.height));
    (left < right && top < bottom).then_some(Rect {
        x: left as i32,
        y: top as i32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}

fn subtract_regions(parts:Vec<Rect>,hole:Rect)->Result<Vec<Rect>,Error> {
    let mut out=Vec::new();
    for p in parts {
        let left=p.x.max(hole.x);let top=p.y.max(hole.y);
        let right=(i64::from(p.x)+i64::from(p.width)).min(i64::from(hole.x)+i64::from(hole.width));
        let bottom=(i64::from(p.y)+i64::from(p.height)).min(i64::from(hole.y)+i64::from(hole.height));
        if i64::from(left)>=right || i64::from(top)>=bottom {push_region(&mut out,p)?;continue;}
        let pbottom=i64::from(p.y)+i64::from(p.height);let pright=i64::from(p.x)+i64::from(p.width);
        if top>p.y {push_region(&mut out,Rect{height:(top-p.y) as u32,..p})?;}
        if bottom<pbottom {push_region(&mut out,Rect{y:bottom as i32,height:(pbottom-bottom) as u32,..p})?;}
        if left>p.x {push_region(&mut out,Rect{x:p.x,y:top,width:(left-p.x) as u32,height:(bottom-i64::from(top)) as u32})?;}
        if right<pright {push_region(&mut out,Rect{x:right as i32,y:top,width:(pright-right) as u32,height:(bottom-i64::from(top)) as u32})?;}
    }
    Ok(out)
}

fn contains(rect:Rect,point:Point)->bool {
    i64::from(point.x)>=i64::from(rect.x) && i64::from(point.y)>=i64::from(rect.y)
        && i64::from(point.x)<i64::from(rect.x)+i64::from(rect.width)
        && i64::from(point.y)<i64::from(rect.y)+i64::from(rect.height)
}
