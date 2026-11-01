#![no_std]
#![forbid(unsafe_code)]
//! System-owned window order, pointer capture and retained scene updates.
extern crate alloc;
pub mod shell;
pub mod switching;
pub mod proof;
use alloc::vec::Vec;
use aluminos_input::{Axis, Button, Event, InputSink};
pub use aluminos_scene::Error;
use aluminos_scene::{
    Color, Content, CpuRenderer, Frame, Image, Node, NodeId, Point, Rect, Renderer, Scene,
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
    configure: u64,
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
struct PreparedShellRegions {regions:Vec<Rect>,node:Node}
#[derive(Clone,Copy,Default)]
struct GeometryProjection {bounds:Option<(WindowId,Rect)>,output:Option<(u32,u32)>}
struct PreparedWindowBounds {index:usize,bounds:Rect,root:Node,title:Node,body:Node,handle:Option<Node>}
/// Immutable layout captured when the UI submits its DOM geometry. Pixel leases
/// are shared; a delayed raster cannot adopt a newer layout or input region.
#[derive(Clone)]
pub struct ShellFrame {
    pub controls: Vec<(u64,Rect)>,
    scene: Scene,
    windows: Vec<Window>,
    regions: Vec<Rect>,
    interactive: Vec<Rect>,
    width: u32,
    height: u32,
    focused: Option<WindowId>,
}
impl ShellFrame {
    pub fn output_size(&self)->(u32,u32) {(self.width,self.height)}
}
pub struct Desktop {
    scene: Scene,
    background: NodeId,
    shell_overlay: NodeId,
    shell_image: Option<Image>,
    shell_regions: Vec<Rect>,
    shell_regions_dirty: bool,
    shell_interactive: Vec<Rect>,
    windows: Vec<Window>,
    cursor: NodeId,
    cursor_image: Image,
    cursor_plane: bool,
    deferred_cursor_damage:Option<Rect>,
    width: u32,
    height: u32,
    axes: [Option<i32>; 2],
    focused: Option<WindowId>,
    capture: Option<Capture>,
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
    pub fn new(width: u32, height: u32) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
            return Err(Error::InvalidFrame);
        }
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
        let shell_overlay=scene.insert(None,Node::group())?;
        let cursor = scene.insert(None, Node::group())?;
        Ok(Self {
            scene,
            background,
            shell_overlay,
            shell_image:None,
            shell_regions:Vec::new(),shell_regions_dirty:false,
            shell_interactive:Vec::new(),
            windows: Vec::new(),
            cursor,
            cursor_image: cursor_image()?,
            cursor_plane: false,
            deferred_cursor_damage:None,
            width,
            height,
            axes: [None, None],
            focused: None,
            capture: None,
            primary: false,
            damage: alloc::vec![Rect{x:0,y:0,width,height}],
            presented: None,
        })
    }
    /// Reflow retained windows after a display mode change. Surface identities
    /// survive; callers negotiate returned body extents with their producers.
    /// Capture is cancelled and the pointer waits for fresh absolute reports.
    pub fn resize_output(&mut self, width:u32, height:u32) -> Result<Vec<(WindowId,Rect)>,Error> {
        if width==0 || height<36 || width>i32::MAX as u32 || height>i32::MAX as u32 {return Err(Error::InvalidFrame);}
        if (width,height)==(self.width,self.height) {return Ok(Vec::new());}
        let projection=GeometryProjection{bounds:None,output:Some((width,height))};
        let count=self.windows.iter().filter(|w|projected_bounds(w,projection)!=w.bounds).count();
        let mut changed=Vec::new();changed.try_reserve_exact(count).map_err(|_|Error::NoSpace)?;
        let mut edits=Vec::new();edits.try_reserve_exact(count).map_err(|_|Error::NoSpace)?;
        for (i,w) in self.windows.iter().enumerate() {
            let bounds=if self.presented.is_some() {w.bounds} else {projected_bounds(w,projection)};
            if bounds!=w.bounds {changed.push((w.id,bounds));edits.push(self.prepare_window_bounds(i,bounds)?);}
        }
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,&self.shell_interactive,false,projection,None)?,None=>None,
        };
        let mut damage=Vec::new();damage.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        damage.push(Rect{x:0,y:0,width,height});
        for node in [self.background,self.cursor,self.shell_overlay] {self.scene.get(node)?;}
        self.scene.update(self.background,solid(Rect{x:0,y:0,width,height},Color::rgba(24,28,38,255)))?;
        for edit in edits {self.commit_window_bounds(edit)?;}
        self.width=width;self.height=height;self.commit_pointer_reset()?;self.deferred_cursor_damage=None;
        self.commit_shell_regions(prepared)?;self.damage=damage;Ok(changed)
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
        self.axes=[None,None];self.primary=false;self.capture=None;
        self.scene.update(self.cursor,Node::group())?;Ok(())
    }
    /// Apply native shell geometry while retaining the application's image.
    pub fn set_bounds(&mut self,id:WindowId,bounds:Rect)->Result<(),Error> {
        if bounds.x<0 || bounds.y<0 || bounds.width==0 || bounds.height<36
            || u64::from(bounds.x as u32)+u64::from(bounds.width)>u64::from(self.width)
            || u64::from(bounds.y as u32)+u64::from(bounds.height)>u64::from(self.height) {return Err(Error::InvalidNode);}
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let old=self.windows[i].bounds;
        let edit=self.prepare_window_bounds(i,bounds)?;
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,&self.shell_interactive,false,GeometryProjection{bounds:Some((id,bounds)),output:None},None)?,None=>None,
        };
        let damage=self.prepare_damage([old,bounds].into_iter())?;
        self.scene.get(self.shell_overlay)?;
        // All node identities are validated and all metadata is prepared. No
        // allocation or external callback can split this owned publication.
        self.commit_window_bounds(edit)?;self.commit_shell_regions(prepared)?;
        if let Some(damage)=damage {self.damage=damage;}Ok(())
    }
    fn prepare_window_bounds(&self,i:usize,bounds:Rect)->Result<PreparedWindowBounds,Error> {
        let w=&self.windows[i];let id=w.id;
        let (title_id,body_id,handle_id)=(w.title,w.content,w.resize_handle);
        let mut root=self.scene.get(id.0)?.clone();root.position=Point{x:bounds.x,y:bounds.y};
        root.clip=Some(Rect{x:0,y:0,width:bounds.width,height:bounds.height});
        if let Content::Solid{width,height,..}=&mut root.content {*width=bounds.width;*height=bounds.height;}
        let mut title=self.scene.get(title_id)?.clone();
        if let Content::Solid{width,..}=&mut title.content {*width=bounds.width;}
        let mut body=self.scene.get(body_id)?.clone();body.clip=Some(Rect{x:0,y:0,width:bounds.width,height:bounds.height-36});
        let handle=if let Some(id)=handle_id {
            let mut node=self.scene.get(id)?.clone();node.position=Point{x:bounds.width.saturating_sub(10) as i32,y:bounds.height.saturating_sub(10) as i32};Some(node)
        }else{None};
        Ok(PreparedWindowBounds{index:i,bounds,root,title,body,handle})
    }
    fn commit_window_bounds(&mut self,edit:PreparedWindowBounds)->Result<(),Error> {
        let w=&mut self.windows[edit.index];
        self.scene.update(w.id.0,edit.root)?;self.scene.update(w.title,edit.title)?;self.scene.update(w.content,edit.body)?;
        if let Some(node)=edit.handle {self.scene.update(w.resize_handle.expect("prepared handle"),node)?;}
        w.bounds=edit.bounds;Ok(())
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
                    height: 36,
                },
                Color::rgba(60, 86, 140, 255),
            ),
        )?;
        let mut content = Node::group();
        content.position.y = 36;
        content.clip = Some(Rect { x: 0, y: 0, width: bounds.width, height: bounds.height - 36 });
        let content = self.scene.insert(Some(id.0), content)?;
        self.windows.push(Window { configure:0, id, bounds, content, title, title_content: None, resize_handle: None });
        self.scene.raise(self.shell_overlay)?;
        self.scene.raise(self.cursor)?;
        self.invalidate(bounds);
        self.refresh_shell_regions(false)?;
        Ok(id)
    }
    pub fn visible_body_regions(&self,id:WindowId)->Result<Vec<Rect>,Error> {
        self.visible_body_regions_for(id,&self.shell_interactive,GeometryProjection::default(),None)
    }
    fn visible_body_regions_for(&self,id:WindowId,interactive:&[Rect],prospective:GeometryProjection,raised:Option<WindowId>)->Result<Vec<Rect>,Error> {
        self.visible_body_regions_in(id,interactive,prospective,self.ordered_windows(raised))
    }
    fn visible_body_regions_in<'a>(&'a self,id:WindowId,interactive:&[Rect],prospective:GeometryProjection,order:impl Iterator<Item=&'a Window>)->Result<Vec<Rect>,Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let b=projected_bounds(&self.windows[i],prospective);
        let mut body=Vec::new();body.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        body.push(Rect{y:b.y+36,height:b.height-36,..b});
        for upper in order.skip_while(|w|w.id!=id).skip(1) {body=subtract_regions(body,projected_bounds(upper,prospective))?;}
        for overlay in interactive {body=subtract_regions(body,*overlay)?;}
        Ok(body)
    }
    pub fn body_proof(&self,id:WindowId,frame:&Frame)->Option<proof::BodyProof> {
        let (windows,scene,interactive)=self.presented.as_ref().map_or(
            (&self.windows,&self.scene,&self.shell_interactive),|p|(&p.windows,&p.scene,&p.interactive));
        let w=windows.iter().find(|w|w.id==id)?;
        let Content::Image(image)=&scene.get(w.content).ok()?.content else{return None;};
        let body=Rect{y:w.bounds.y+36,height:w.bounds.height-36,..w.bounds};
        let mut regions=alloc::vec![body];
        for upper in windows.iter().skip_while(|w|w.id!=id).skip(1) {regions=subtract_regions(regions,upper.bounds).ok()?;}
        for overlay in interactive {regions=subtract_regions(regions,*overlay).ok()?;}
        proof::attest(image,frame,body,regions)
    }
    pub fn overlay_proof(&self,frame:&Frame)->Option<proof::BodyProof> {
        proof::attest(self.shell_image.as_ref()?,frame,Rect{x:0,y:0,width:self.width,height:self.height},self.presented.as_ref().map_or_else(||self.shell_interactive.clone(),|p|p.interactive.clone()))
    }
    /// Retain UI pixels without modifying browser frames. LibWeb's outer
    /// canvas may be opaque: exclude visible body rectangles using zero-copy
    /// image regions, preserving upper titles that occlude lower bodies.
    pub fn set_shell_content(&mut self,image:Image)->Result<(),Error> {
        if image.width()<self.width || image.height()<self.height {return Err(Error::InvalidFrame);}
        let image=image.region(0,0,self.width,self.height)?;
        let damage=aluminos_scene::try_image_damage(self.shell_image.as_ref(),&image)?;
        let prepared=self.prepare_shell_regions(&image,&self.shell_interactive,true,GeometryProjection::default(),None)?;
        let damage=self.prepare_damage(damage.iter().map(|r|Rect{x:r.x as i32,y:r.y as i32,width:r.width,height:r.height}))?;
        self.commit_shell_regions(prepared)?;
        self.shell_image=Some(image);
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    /// Capture after the frontend has applied its snapshot and measured input
    /// regions, before recording the corresponding display list.
    pub fn capture_shell_frame(&self)->Result<ShellFrame,Error> {
        let mut regions=alloc::vec![Rect{x:0,y:0,width:self.width,height:self.height}];
        for window in &self.windows {
            for visible in self.visible_body_regions(window.id)? {
                regions=subtract_regions(regions,visible)?;
            }
        }
        let mut scene=self.scene.clone();
        // A cached display list may live indefinitely. Capturing layout must
        // not pin a producer's old pixels and prevent its next write lease.
        for window in &self.windows {
            let mut node=scene.get(window.content)?.clone();node.content=Content::Group;
            scene.update(window.content,node)?;
        }
        scene.update(self.shell_overlay,Node::group())?;
        scene.update(self.cursor,Node::group())?;
        Ok(ShellFrame {controls:Vec::new(),scene,windows:self.windows.clone(),regions,
            interactive:self.shell_interactive.clone(),width:self.width,height:self.height,focused:self.focused})
    }
    /// Publish the raster and the layout that produced it as one transaction.
    /// Bodies with unchanged extents may advance independently while UI raster
    /// is in flight; a resized body cannot enter an older window geometry.
    pub fn publish_shell_frame(&mut self,mut frame:ShellFrame,image:Image)->Result<(),Error> {
        if (frame.width,frame.height)!=(self.width,self.height)
            || image.width()<frame.width || image.height()<frame.height {return Err(Error::InvalidFrame);}
        let mut images=Vec::new();images.try_reserve_exact(frame.regions.len()).map_err(|_|Error::NoSpace)?;
        for r in &frame.regions {
            images.push((Point{x:r.x,y:r.y},image.region(r.x as u32,r.y as u32,r.width,r.height)?));
        }
        let mut overlay=Node::group();overlay.content=Content::Images(images);
        frame.scene.update(self.shell_overlay,overlay)?;
        for window in &mut frame.windows {
            if let Some(current)=self.windows.iter().find(|w|w.id==window.id
                && w.bounds.width==window.bounds.width && w.bounds.height==window.bounds.height) {
                let mut node=frame.scene.get(window.content)?.clone();
                node.content=self.scene.get(current.content)?.content.clone();
                window.configure=current.configure;
                frame.scene.update(window.content,node)?;
            } else if let Some(previous)=self.presented.as_ref().and_then(|p|p.windows.iter()
                .find(|w|w.id==window.id && w.bounds.width==window.bounds.width && w.bounds.height==window.bounds.height)
                .map(|w|(p,w))) {
                let mut node=frame.scene.get(window.content)?.clone();
                node.content=previous.0.scene.get(previous.1.content)?.content.clone();
                window.configure=previous.1.configure;
                frame.scene.update(window.content,node)?;
            }
        }
        // Keep the model's image lease for subsequent source proofs and native
        // storage retirement; the visible scene above owns its own readers.
        self.set_shell_content(image)?;
        // Model damage may already have been consumed while the old frame was
        // retained. Reintroduce geometry damage at publication, but do not
        // repaint the entire output for an unchanged layout or title update.
        match self.presented.take() {
            Some(previous) if previous.windows.iter().map(|w|(w.id,w.bounds))
                .eq(frame.windows.iter().map(|w|(w.id,w.bounds))) => {},
            Some(previous) => {
                for window in previous.windows.iter().chain(frame.windows.iter()) {self.invalidate(window.bounds);}
            }
            None => self.invalidate_all(),
        }
        self.presented=Some(frame);
        Ok(())
    }
    /// Hit testing must use the same geometry as the displayed raster.
    pub fn input_bounds(&self,id:WindowId)->Option<Rect> {
        match &self.presented {
            Some(frame)=>frame.windows.iter().find(|w|w.id==id).map(|w|w.bounds),
            None=>self.bounds(id),
        }
    }
    pub fn input_window_ids(&self)->impl DoubleEndedIterator<Item=WindowId>+'_ {
        self.presented.as_ref().map_or(self.windows.as_slice(),|frame|frame.windows.as_slice()).iter().map(|w|w.id)
    }
    pub fn input_configure(&self,id:WindowId)->Option<u64> {
        self.presented.as_ref().map_or(self.windows.as_slice(),|p|p.windows.as_slice())
            .iter().find(|w|w.id==id).map(|w|w.configure)
    }
    pub fn input_controls(&self)->&[(u64,Rect)] {
        self.presented.as_ref().map_or(&[],|frame|frame.controls.as_slice())
    }
    pub fn input_focused(&self)->Option<WindowId> {
        self.presented.as_ref().map_or(self.focused,|frame|frame.focused)
    }
    fn prepare_shell_regions(&self,image:&Image,interactive:&[Rect],force:bool,prospective:GeometryProjection,raised:Option<WindowId>)->Result<Option<PreparedShellRegions>,Error> {
        self.prepare_shell_regions_in(image,interactive,force,prospective,self.ordered_windows(raised))
    }
    fn prepare_shell_regions_in<'a>(&'a self,image:&Image,interactive:&[Rect],force:bool,prospective:GeometryProjection,order:impl Iterator<Item=&'a Window>+Clone)->Result<Option<PreparedShellRegions>,Error> {
        let mut regions=Vec::new();regions.try_reserve_exact(1).map_err(|_|Error::NoSpace)?;
        let (width,height)=prospective.output.unwrap_or((self.width,self.height));
        regions.push(Rect{x:0,y:0,width:width.min(image.width()),height:height.min(image.height())});
        for w in order.clone() {
            for visible in self.visible_body_regions_in(w.id,interactive,prospective,order.clone())? {regions=subtract_regions(regions,visible)?;}
        }
        if !force && regions==self.shell_regions {return Ok(None);}
        let mut images=Vec::new();images.try_reserve_exact(regions.len()).map_err(|_|Error::NoSpace)?;
        for r in &regions {images.push((Point{x:r.x,y:r.y},image.region(r.x as u32,r.y as u32,r.width,r.height)?));}
        let mut node=Node::group();node.content=Content::Images(images);
        Ok(Some(PreparedShellRegions{regions,node}))
    }
    // No allocation or foreign callbacks after preparation. All cropped leases
    // and their geometry become visible together through the existing node.
    fn commit_shell_regions(&mut self,prepared:Option<PreparedShellRegions>)->Result<(),Error> {
        if let Some(prepared)=prepared {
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
        let prepared=self.prepare_shell_regions(image,&self.shell_interactive,force,GeometryProjection::default(),None)?;
        self.commit_shell_regions(prepared)
    }
    pub fn set_shell_interactive_regions(&mut self,regions:Vec<Rect>)->Result<(),Error> {
        if regions.iter().any(|r|r.x<0 || r.y<0 || r.width==0 || r.height==0
            || u64::from(r.x as u32)+u64::from(r.width)>u64::from(self.width)
            || u64::from(r.y as u32)+u64::from(r.height)>u64::from(self.height)) {return Err(Error::InvalidNode);}
        if regions==self.shell_interactive {return Ok(());}
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,&regions,false,GeometryProjection::default(),None)?,None=>None,
        };
        let damage=self.prepare_damage(self.shell_interactive.iter().chain(&regions).copied())?;
        self.commit_shell_regions(prepared)?;
        self.shell_interactive=regions;
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
    }
    pub fn shell_interactive_hit(&self,p:Point)->bool {
        let regions=self.presented.as_ref().map_or(self.shell_interactive.as_slice(),|frame|frame.interactive.as_slice());
        regions.iter().any(|r|p.x>=r.x && p.y>=r.y && i64::from(p.x)<i64::from(r.x)+i64::from(r.width) && i64::from(p.y)<i64::from(r.y)+i64::from(r.height))
    }
    /// Retire every region reader before the producer reacquires storage.
    pub fn clear_shell_content(&mut self)->Result<(),Error> {
        let damage=self.prepare_damage(core::iter::once(Rect{x:0,y:0,width:self.width,height:self.height}))?;
        self.scene.update(self.shell_overlay,Node::group())?;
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
    pub fn set_configured_content(&mut self,id:WindowId,image:Image,configure:u64)->Result<(),Error> {
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let mut node = self.scene.get(window.content)?.clone();
        let bounds=window.bounds;
        let previous=match &node.content {Content::Image(old)=>Some(old),_=>None};
        // Replaced geometry can expose old body pixels outside the new image.
        let same_extent=previous.is_some_and(|old|old.width()==image.width() && old.height()==image.height());
        let shown_bounds=self.presented.as_ref().and_then(|frame|frame.windows.iter().find(|w|w.id==id)).map(|w|w.bounds);
        let damage=if !same_extent || shown_bounds.is_some_and(|shown|shown!=bounds) {
            self.prepare_damage(core::iter::once(bounds).chain(shown_bounds)
                .map(|r|Rect{y:r.y+36,height:r.height-36,..r}))?
        } else {
            let tiles=aluminos_scene::try_image_damage(previous,&image)?;
            self.prepare_damage(tiles.iter().filter_map(|r| {
                let width=r.width.min(bounds.width.saturating_sub(r.x));
                let height=r.height.min(bounds.height.saturating_sub(36).saturating_sub(r.y));
                (width!=0 && height!=0).then(||Rect{x:bounds.x+r.x as i32,y:bounds.y+36+r.y as i32,width,height})
            }))?
        };
        // Prepare every fallible metadata allocation before replacing the
        // producer lease; NoSpace leaves both old pixels and damage intact.
        node.content = Content::Image(image);
        if let Some(frame)=&mut self.presented {
            if let Some(shown)=frame.windows.iter_mut().find(|w|w.id==id
                && w.bounds.width==bounds.width && w.bounds.height==bounds.height) {
                let mut visible=frame.scene.get(shown.content)?.clone();
                visible.content=node.content.clone();
                shown.configure=configure;
                frame.scene.update(shown.content,visible)?;
            }
        }
        self.scene.update(window.content, node)?;
        self.windows.iter_mut().find(|w|w.id==id).expect("content window").configure=configure;
        if let Some(damage)=damage {self.damage=damage;}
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
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let mut node = self.scene.get(window.content)?.clone();
        node.content = Content::Group;
        let bounds=window.bounds;let content=window.content;
        let rect=Rect{y:bounds.y+36,height:bounds.height-36,..bounds};
        self.reserve_damage(rect)?;
        if let Some(frame)=&mut self.presented {
            if let Some(shown)=frame.windows.iter().find(|w|w.id==id) {
                let mut visible=frame.scene.get(shown.content)?.clone();
                visible.content=Content::Group;frame.scene.update(shown.content,visible)?;
            }
        }
        self.scene.update(content, node)?;
        self.invalidate(rect);
        Ok(())
    }
    /// A single unobscured body can occupy its original output allocation.
    /// Body-overlapping software overlays require ordinary composition until a
    /// separate cursor plane is available; they must not corrupt browser pixels.
    pub fn direct_body(&self, id: WindowId) -> Option<Rect> {
        if self.windows.len() != 1 || self.shell_image.is_some() { return None; }
        let w = self.windows.iter().find(|w| w.id == id)?;
        if w.resize_handle.is_some() || w.bounds.x < 0 || w.bounds.y < 0 { return None; }
        let body = Rect { x: w.bounds.x, y: w.bounds.y.checked_add(36)?, width: w.bounds.width,
            height: w.bounds.height.checked_sub(36)? };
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
    /// Preserve the displayed pixels while retiring an application's backing
    /// allocation. This is an ownership transition, not a presentation: geometry,
    /// format and scene contents stay identical, with independently owned bytes.
    pub fn snapshot_content(&mut self, id: WindowId) -> Result<(), Error> {
        let window = self.windows.iter().find(|w| w.id == id).ok_or(Error::InvalidNode)?;
        let node=snapshot_node(self.scene.get(window.content)?)?;
        let visible=match self.presented.as_ref().and_then(|p|p.windows.iter().find(|w|w.id==id).map(|w|(p,w))) {
            Some((frame,shown))=>Some((shown.content,snapshot_node(frame.scene.get(shown.content)?)?)),None=>None,
        };
        self.scene.update(window.content,node)?;
        if let Some((id,node))=visible {self.presented.as_mut().unwrap().scene.update(id,node)?;}
        Ok(())
    }
    /// Native shell chrome within the existing title strip, below the pointer.
    /// The outer margins remain available for system window dragging.
    pub fn set_title_content(&mut self,id:WindowId,image:Image)->Result<(),Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let window=&self.windows[i];
        if image.width()>window.bounds.width.saturating_sub(96) || image.height()>24 {return Err(Error::InvalidNode);}
        let (title,existing,bounds)=(window.title,window.title_content,window.bounds);
        let rect=Rect{height:36,..bounds};self.reserve_damage(rect)?;
        let mut node=Node::group();node.position=Point{x:48,y:6};node.content=Content::Image(image);
        if let Some(id)=existing {self.scene.update(id,node)?;}
        else {self.windows[i].title_content=Some(self.scene.insert(Some(title),node)?);}
        self.invalidate(rect);
        Ok(())
    }
    pub fn remove_window(&mut self, id: WindowId) -> Result<(), Error> {
        let i = self
            .windows
            .iter()
            .position(|w| w.id == id)
            .ok_or(Error::InvalidNode)?;
        if self.presented.is_some() {self.snapshot_content(id)?;}
        self.scene.remove(id.0)?;
        let removed=self.windows.remove(i);
        self.invalidate(removed.bounds);
        if self.focused == Some(id) {
            self.focused = self.windows.last().map(|w|w.id);
        }
        if self.capture.is_some_and(|c| c.id() == id) {
            self.capture = None;
        }
        self.refresh_shell_regions(false)?;
        Ok(())
    }
    /// Raise a retained window without recreating its subtree or surface.
    /// A programmatic focus transition cancels any old pointer gesture.
    pub fn focus_window(&mut self, id: WindowId) -> Result<(), Error> {
        let i=self.windows.iter().position(|w|w.id==id).ok_or(Error::InvalidNode)?;
        let bounds=self.windows[i].bounds;
        for node in [id.0,self.shell_overlay,self.cursor] {self.scene.get(node)?;}
        let prepared=match self.shell_image.as_ref() {
            Some(image)=>self.prepare_shell_regions(image,&self.shell_interactive,false,GeometryProjection::default(),Some(id))?,None=>None,
        };
        let damage=self.prepare_damage(core::iter::once(bounds))?;
        self.scene.raise(id.0)?;self.scene.raise(self.shell_overlay)?;self.scene.raise(self.cursor)?;
        self.windows[i..].rotate_left(1);self.focused=Some(id);self.capture=None;
        self.commit_shell_regions(prepared)?;
        if let Some(damage)=damage {self.damage=damage;}
        Ok(())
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
            Some(image)=>self.prepare_shell_regions_in(image,&self.shell_interactive,false,GeometryProjection::default(),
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
        if focus_changes {self.focused=target;self.capture=None;}Ok(true)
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
    /// Actual displayed editor extent; the remaining title still supports drag.
    pub fn title_content_bounds(&self,id:WindowId)->Option<Rect> {
        let w=self.windows.iter().find(|w|w.id==id)?;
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
            w.resize_handle = Some(handle);
        } else if !enabled {
            if let Some(handle) = w.resize_handle.take() { self.scene.remove(handle)?; }
            if matches!(self.capture, Some(Capture::Resize { id: captured, .. }) if captured == id) {
                self.capture = None;
            }
        }
        self.invalidate(bounds);
        Ok(())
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
        if self.shell_regions_dirty {self.refresh_shell_regions(false)?;}
        if let Some(rect)=self.deferred_cursor_damage {
            if let Some(damage)=self.prepare_damage(core::iter::once(rect))? {self.damage=damage;}
            self.deferred_cursor_damage=None;
        }
        if let Some(presented)=&mut self.presented {
            presented.scene.update(self.cursor,self.scene.get(self.cursor)?.clone())?;
            CpuRenderer.render_damage(&presented.scene,frame,&self.damage)?;
        } else {
            CpuRenderer.render_damage(&self.scene,frame,&self.damage)?;
        }
        Ok(core::mem::take(&mut self.damage))
    }
    fn cursor_bounds(&self)->Option<Rect> {
        let node=self.scene.get(self.cursor).ok()?;
        let (width,height)=match &node.content {
            Content::Solid{width,height,..}=>(*width,*height),Content::Image(image)=>(image.width(),image.height()),_=>return None,
        };
        Some(Rect{x:node.position.x,y:node.position.y,width,height})
    }
    pub fn render(&self, frame: &mut Frame) {
        CpuRenderer.render(self.presented.as_ref().map_or(&self.scene,|p|&p.scene), frame);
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
                    let visible=if w.resize_handle.is_some(){bounds.height}else{36};
                    bounds.y=(p.y-offset.y).clamp(0,self.height.saturating_sub(visible) as i32);
                },
                Capture::Resize{start,width,height,..}=>{
                    let max_width=self.width-bounds.x as u32;let max_height=self.height-bounds.y as u32;
                    bounds.width=(i64::from(width)+i64::from(p.x)-i64::from(start.x)).clamp(i64::from(64.min(max_width)),i64::from(max_width)) as u32;
                    bounds.height=(i64::from(height)+i64::from(p.y)-i64::from(start.y)).clamp(i64::from(64.min(max_height)),i64::from(max_height)) as u32;
                },
            }
            new_bounds=Some(bounds);edit=Some(self.prepare_window_bounds(i,bounds)?);
            if let Some(image)=self.shell_image.as_ref(){prepared=self.prepare_shell_regions(image,&self.shell_interactive,false,GeometryProjection{bounds:Some((w.id,bounds)),output:None},None)?;}
            self.scene.get(self.shell_overlay)?;
        }
        self.scene.get(self.cursor)?;
        let cursor=if self.cursor_plane {None}else{Some(Rect{x:p.x,y:p.y,width:CURSOR_WIDTH,height:CURSOR_HEIGHT})};
        let old_cursor=if self.cursor_plane {None}else{self.cursor_bounds()};
        let damage=self.prepare_damage([self.deferred_cursor_damage,old_bounds,new_bounds,old_cursor,cursor].into_iter().flatten())?;
        if let Some(edit)=edit {self.commit_window_bounds(edit)?;self.commit_shell_regions(prepared)?;}
        if !self.cursor_plane {
            let mut node=Node::group();node.position=p;node.content=Content::Image(self.cursor_image.clone());self.scene.update(self.cursor,node)?;
        }
        if let Some(damage)=damage {self.damage=damage;}self.deferred_cursor_damage=None;Ok(())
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
        if self.shell_interactive_hit(p) {self.focused=None;self.capture=None;return;}
        let hit = self.input_window_ids().rev().find(|&id|self.input_bounds(id).is_some_and(|bounds| {
            i64::from(p.x) >= i64::from(bounds.x)
                && i64::from(p.y) >= i64::from(bounds.y)
                && i64::from(p.x) < i64::from(bounds.x) + i64::from(bounds.width)
                && i64::from(p.y) < i64::from(bounds.y) + i64::from(bounds.height)
        }));
        let Some(i)=hit.and_then(|id|self.windows.iter().position(|w|w.id==id)) else {self.focused=None;self.capture=None;return;};
        let id=self.windows[i].id;
        if i+1!=self.windows.len() || self.focused!=Some(id) {
            match self.focus_window(id) {Ok(())=>{},Err(Error::NoSpace)=>return,Err(error)=>panic!("owned focus: {error:?}")}
        }
        {
            let w = self.windows.last().expect("hit window");
            let editor=self.title_content_bounds(w.id).is_some_and(|r|
                p.x>=r.x&&p.y>=r.y&&i64::from(p.x)<i64::from(r.x)+i64::from(r.width)
                &&i64::from(p.y)<i64::from(r.y)+i64::from(r.height));
            if i64::from(p.y) - i64::from(w.bounds.y) < 36 && !editor {
                self.capture = Some(Capture::Move {
                    id: w.id,
                    offset: Point { x: p.x - w.bounds.x, y: p.y - w.bounds.y },
                });
            } else if w.resize_handle.is_some()
                && i64::from(p.x) - i64::from(w.bounds.x) >= i64::from(w.bounds.width) - 12
                && i64::from(p.y) - i64::from(w.bounds.y) >= i64::from(w.bounds.height) - 12 {
                self.capture = Some(Capture::Resize { id:w.id, start:p, width:w.bounds.width, height:w.bounds.height });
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
fn projected_bounds(window:&Window,prospective:GeometryProjection)->Rect {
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
