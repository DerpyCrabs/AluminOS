//! Owner-local lifecycle policy. Identity is not an authorization boundary.
//! Callers run asynchronous application cleanup outside any Desktop borrow and
//! return its result with the exact token. Browser destruction remains caller-owned.
use alloc::vec::Vec;
use aluminos_scene::{Color, Rect};
use crate::{Desktop, Error, WindowId};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppWindowId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRole { Browser, Application, Shell }
pub const PANEL_HEIGHT:u32=32;
pub const TITLE_HEIGHT:u32=32;
/// Native frame layout, independent of frontend DOM refresh. The overlay itself
/// occupies the full output; ordinary/app frames keep their complete title and
/// a positive content viewport below its panel.
pub fn fit_window(desktop:&Desktop,bounds:Rect)->Result<Rect,Error> {
    fit_to_output_for(bounds,desktop.width,desktop.height,desktop.panel_height(),desktop.title_height())
}
/// New windows follow the focused window's monitor, then the pointer, then
/// the primary output. Existing windows may still span monitor boundaries.
pub fn active_output(desktop:&Desktop)->Rect {
    let layout=desktop.output_layout();
    let index=desktop.focused().and_then(|id|desktop.bounds(id)).map(|r|layout.for_rect(r))
        .or_else(||desktop.pointer().map(|p|layout.nearest(p).0)).unwrap_or(0);
    layout.outputs()[index]
}
pub fn fit_on_output(bounds:Rect,output:Rect)->Result<Rect,Error> {
    fit_on_output_for(bounds, output, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn fit_on_output_for(bounds:Rect,output:Rect,panel_height:u32,title_height:u32)->Result<Rect,Error> {
    let local=Rect{x:bounds.x.saturating_sub(output.x),y:bounds.y.saturating_sub(output.y),..bounds};
    let fitted=fit_to_output_for(local,output.width,output.height,panel_height,title_height)?;
    Ok(Rect{x:fitted.x.checked_add(output.x).ok_or(Error::InvalidFrame)?,y:fitted.y.checked_add(output.y).ok_or(Error::InvalidFrame)?,..fitted})
}
/// Shell geometry requires its panel, complete title and positive body.
/// Hardware may advertise smaller modes; its consumer must suspend those.
pub fn validate_output(width:u32,height:u32)->Result<(),Error> {
    validate_output_for(width, height, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn validate_output_for(width:u32,height:u32,panel_height:u32,title_height:u32)->Result<(),Error> {
    let min_height = panel_height.saturating_add(title_height).saturating_add(1);
    if width==0 || height<min_height || width>i32::MAX as u32 || height>i32::MAX as u32 {
        return Err(Error::InvalidFrame);
    }
    Ok(())
}
pub fn work_area(output: Rect) -> Result<Rect, Error> {
    work_area_for(output, PANEL_HEIGHT, TITLE_HEIGHT)
}
pub fn work_area_for(output: Rect, panel_height: u32, title_height: u32) -> Result<Rect, Error> {
    validate_output_for(output.width, output.height, panel_height, title_height)?;
    Ok(Rect { height: output.height - panel_height, ..output })
}
fn fit_to_output(bounds:Rect,width:u32,height:u32)->Result<Rect,Error> {
    fit_to_output_for(bounds, width, height, PANEL_HEIGHT, TITLE_HEIGHT)
}
fn fit_to_output_for(bounds:Rect,width:u32,height:u32,panel_height:u32,title_height:u32)->Result<Rect,Error> {
    let area = work_area_for(Rect { x: 0, y: 0, width, height }, panel_height, title_height)?;
    if bounds.width==0 || bounds.height<=title_height {return Err(Error::InvalidNode);}
    let w=bounds.width.min(width);let h=bounds.height.min(area.height);
    Ok(Rect{x:bounds.x.max(0).min((width-w) as i32),
        y:bounds.y.clamp(0, (area.height-h) as i32),width:w,height:h})
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseToken { app: AppWindowId, generation: u64 }
#[derive(Clone)]
struct Entry {
    app: AppWindowId, role: WindowRole, bounds: Rect, color: Color,
    live: Option<(WindowId, ViewId)>, closing: Option<CloseToken>,
    reflowed: Option<Rect>,
    reflow_pending: bool,
}
#[derive(Clone)]
pub struct Registry { entries: Vec<Entry>, next_app: u64, next_view: u64, next_close: u64, adopting: bool }
impl Registry {
    /// Surface clients share the same monotonically allocated view namespace
    /// as application pages. Retired identities are never reused.
    pub fn allocate_surface_view(&mut self)->Result<ViewId,Error> {
        Ok(ViewId(Self::allocate(&mut self.next_view)?))
    }
    /// Reserve IDs below first_view for pre-existing views (e.g. legacy browser).
    pub fn new(first_view: u64) -> Self {
        Self { entries: Vec::new(), next_app: 1, next_view: first_view, next_close: 1, adopting: true }
    }
    fn allocate(counter: &mut u64) -> Result<u64, Error> {
        let value=*counter;
        if value==0 { return Err(Error::InvalidNode); }
        *counter=counter.checked_add(1).ok_or(Error::InvalidNode)?;
        Ok(value)
    }
    /// Adopt a boot-created native window into the same lifecycle registry.
    /// Bootstrap adoption ends before managed creation or close begins, so a
    /// retired engine identity can never enter through this compatibility path.
    pub fn adopt(&mut self,desktop:&Desktop,role:WindowRole,window:WindowId,view:ViewId,color:Color)->Result<AppWindowId,Error> {
        if !self.adopting || view.0==0 || self.entries.iter().any(|e|e.live.is_some_and(|(w,v)|w==window || v==view)) {return Err(Error::InvalidNode);}
        let bounds=desktop.bounds(window).ok_or(Error::InvalidNode)?;
        let next=view.0.checked_add(1).ok_or(Error::InvalidNode)?;
        self.entries.try_reserve(1).map_err(|_|Error::NoSpace)?;
        let app=AppWindowId(Self::allocate(&mut self.next_app)?);
        self.next_view=self.next_view.max(next);
        self.entries.push(Entry{app,role,bounds,color,live:Some((window,view)),closing:None,reflowed:None,reflow_pending:false});Ok(app)
    }
    pub fn create(&mut self, desktop: &mut Desktop, role: WindowRole, bounds: Rect, color: Color) -> Result<AppWindowId, Error> {
        self.entries.try_reserve(1).map_err(|_|Error::NoSpace)?;
        let app=AppWindowId(Self::allocate(&mut self.next_app)?);
        let view=ViewId(Self::allocate(&mut self.next_view)?);
        let window=desktop.add_window(bounds,color)?;
        desktop.focus_window(window)?;
        self.entries.push(Entry { app, role, bounds, color, live:Some((window,view)), closing:None,reflowed:None,reflow_pending:false });
        self.adopting=false;
        Ok(app)
    }
    /// Give an already running surface its own frame. Its original owner
    /// retains producer lifetime across subsequent dock/undock transitions.
    pub fn frame_surface(&mut self, desktop: &mut Desktop, view: ViewId, bounds: Rect) -> Result<AppWindowId, Error> {
        if view.0 == 0 || view.0 >= self.next_view || self.app_for_view(view).is_some() {
            return Err(Error::InvalidNode);
        }
        self.entries.try_reserve(1).map_err(|_|Error::NoSpace)?;
        let app = AppWindowId(Self::allocate(&mut self.next_app)?);
        let color = Color::rgba(32,32,32,255);
        let window = desktop.add_window(bounds,color)?;
        if let Err(error) = desktop.set_resizable(window,true).and_then(|_|desktop.focus_window(window)) {
            desktop.remove_window(window)?;
            return Err(error);
        }
        self.entries.push(Entry { app, role: WindowRole::Browser, bounds, color, live:Some((window,view)),
            closing:None, reflowed:None, reflow_pending:false });
        Ok(app)
    }
    pub fn unframe_surface(&mut self, desktop: &mut Desktop, app: AppWindowId, view: ViewId) -> Result<(),Error> {
        let index = self.entries.iter().position(|e|e.app==app && e.closing.is_none()
            && e.live.is_some_and(|(_,v)|v==view)).ok_or(Error::InvalidNode)?;
        desktop.remove_window(self.entries[index].live.ok_or(Error::InvalidNode)?.0)?;
        self.entries.remove(index);
        Ok(())
    }
    pub fn window(&self, id: AppWindowId) -> Option<WindowId> {
        self.entries.iter().find(|e|e.app==id)?.live.map(|p|p.0)
    }
    pub fn view(&self, id: AppWindowId) -> Option<ViewId> {
        self.entries.iter().find(|e|e.app==id)?.live.map(|p|p.1)
    }
    pub fn app_for_view(&self,view:ViewId)->Option<AppWindowId> {
        self.entries.iter().find(|e|e.live.is_some_and(|(_,v)|v==view)).map(|e|e.app)
    }
    pub fn live(&self)->impl Iterator<Item=(AppWindowId,ViewId,WindowId,WindowRole,bool)> + '_ {
        self.entries.iter().filter_map(|e|e.live.map(|(w,v)|(e.app,v,w,e.role,e.closing.is_some())))
    }
    /// Native snapshot order is the compositor's current bottom-to-top stack.
    pub fn ordered_live<'a>(&'a self,desktop:&'a Desktop)->impl DoubleEndedIterator<Item=(AppWindowId,ViewId,WindowId,WindowRole,bool)> + 'a {
        desktop.ordered_window_ids().filter_map(|window|self.live().find(|(_,_,w,_,_)|*w==window))
    }
    /// Reflow native geometry, then negotiate every live producer's current
    /// viewport. Include unchanged extents: a previous negotiation may still be
    /// Busy when a second mode supersedes it. Closing producers keep their
    /// retained image until their separate stop/drain handshake completes.
    pub fn reflow_output(&mut self,desktop:&mut Desktop,width:u32,height:u32)->Result<Vec<(WindowId,Rect)>,Error> {
        validate_output(width,height)?;
        // Validate every placement before changing native output geometry.
        let placements=self.entries.iter().enumerate().filter_map(|(index,entry)|
            entry.live.filter(|_|entry.role!=WindowRole::Shell).map(|(window,_)|(index,entry,window)))
            .map(|(index,entry,window)|{
                let current=desktop.bounds(window).ok_or(Error::InvalidNode)?;
                let fullscreen=desktop.is_fullscreen(window);
                // A display contraction is temporary. A subsequent explicit
                // move/resize replaces the preferred geometry instead.
                let preferred=if fullscreen || entry.reflow_pending || entry.reflowed==Some(current) {entry.bounds} else {current};
                let target=if fullscreen {Rect{x:0,y:0,width,height}} else {fit_to_output(preferred,width,height)?};
                Ok((index,window,preferred,target,fullscreen))
            })
            .collect::<Result<Vec<_>,Error>>()?;
        let deferred=desktop.presented.is_some();
        desktop.resize_output(width,height)?;
        for (index,window,preferred,bounds,fullscreen) in placements {
            if !deferred && !fullscreen && desktop.bounds(window)!=Some(bounds) {desktop.set_bounds(window,bounds)?;}
            self.entries[index].bounds=preferred;self.entries[index].reflowed=Some(bounds);
            self.entries[index].reflow_pending=deferred;
        }
        self.ordered_live(desktop).filter_map(|(_,_,window,_,closing)|{
            if closing {None} else {Some(self.entries.iter().find(|entry|entry.live.is_some_and(|(w,_)|w==window))
                .and_then(|entry|entry.reflowed.or_else(||desktop.bounds(window))).map(|b|(window,b)).ok_or(Error::InvalidNode))}
        }).collect()
    }
    /// Complete a negotiated output reflow without replacing the user's size
    /// preference. The caller has already authenticated the configure serial.
    pub fn complete_reflow(&mut self,desktop:&mut Desktop,id:AppWindowId,bounds:Rect)->Result<(),Error> {
        let entry=self.entries.iter_mut().find(|e|e.app==id && e.closing.is_none()).ok_or(Error::InvalidNode)?;
        if entry.reflowed!=Some(bounds) {return Err(Error::InvalidNode);}
        let window=entry.live.ok_or(Error::InvalidNode)?.0;
        if !(desktop.is_fullscreen(window) && desktop.bounds(window)==Some(bounds)) {
            desktop.set_bounds(window,bounds)?;
        }
        entry.reflow_pending=false;Ok(())
    }
    /// An explicit user geometry request supersedes any pre-contraction size,
    /// even when it happens to equal the current clamped bounds.
    pub fn set_bounds(&mut self,desktop:&mut Desktop,id:AppWindowId,bounds:Rect)->Result<(),Error> {
        let entry=self.entries.iter_mut().find(|e|e.app==id && e.closing.is_none()).ok_or(Error::InvalidNode)?;
        let window=entry.live.ok_or(Error::InvalidNode)?.0;
        if fit_window(desktop,bounds)?!=bounds {return Err(Error::InvalidNode);}
        desktop.set_bounds(window,bounds)?;entry.bounds=bounds;entry.reflowed=None;entry.reflow_pending=false;Ok(())
    }
    /// Record a placement already committed by a compositor gesture.
    pub fn observe_bounds(&mut self, desktop: &Desktop, id: AppWindowId) -> Result<(), Error> {
        let entry = self.entries.iter_mut().find(|e| e.app == id && e.closing.is_none()).ok_or(Error::InvalidNode)?;
        let (window, _) = entry.live.ok_or(Error::InvalidNode)?;
        entry.bounds = desktop.bounds(window).ok_or(Error::InvalidNode)?;
        entry.reflowed = None;
        entry.reflow_pending = false;
        Ok(())
    }
    pub fn role(&self, id: AppWindowId) -> Option<WindowRole> {
        Some(self.entries.iter().find(|e|e.app==id)?.role)
    }
    /// Rank visible group centers in desktop coordinates, including the title strip.
    pub fn directional_window(&self, desktop: &Desktop, axis: aluminos_input::Axis, forward: bool) -> Option<AppWindowId> {
        let center = |rect: Rect| (2 * i64::from(rect.x) + i64::from(rect.width),
                                   2 * i64::from(rect.y) + i64::from(rect.height));
        let origin = desktop.focused().and_then(|id| desktop.input_bounds(id))
            .or_else(|| work_area(active_output(desktop)).ok())?;
        let (x, y) = center(origin);
        let layout = desktop.output_layout();
        self.ordered_live(desktop).rev().filter_map(|(app, _, window, role, closing)| {
            if closing || role == WindowRole::Shell || Some(window) == desktop.focused() { return None; }
            let bounds = desktop.input_bounds(window)?;
            let (cx, cy) = center(bounds);
            let (along, across) = match axis {
                aluminos_input::Axis::X => (cx - x, cy - y),
                aluminos_input::Axis::Y => (cy - y, cx - x),
            };
            let ahead = if forward { along } else { -along };
            let rank = (ahead + 2 * across.abs(), layout.outputs()[layout.for_rect(bounds)].x);
            (ahead > 0).then_some((rank, app))
        }).min_by_key(|(rank, _)| *rank).map(|(_, app)| app)
    }

    pub fn focus(&mut self, desktop: &mut Desktop, id: AppWindowId) -> Result<(), Error> {
        desktop.focus_window(self.window(id).ok_or(Error::InvalidNode)?)
    }
    pub fn begin_close(&mut self, id: AppWindowId) -> Result<CloseToken, Error> {
        let entry=self.entries.iter_mut().find(|e|e.app==id && e.live.is_some()).ok_or(Error::InvalidNode)?;
        if entry.closing.is_some() {return Err(Error::InvalidNode);}
        let token=CloseToken {app:id,generation:Self::allocate(&mut self.next_close)?};
        entry.closing=Some(token);self.adopting=false;Ok(token)
    }
    /// true removes the retained window; false cancels close after failed flush.
    /// The caller must stop the corresponding engine view before final removal.
    pub fn finish_close(&mut self, desktop: &mut Desktop, token: CloseToken, ready: bool) -> Result<bool, Error> {
        let entry=self.entries.iter_mut().find(|e|e.app==token.app && e.closing==Some(token)).ok_or(Error::InvalidNode)?;
        if ready {
            let window=entry.live.ok_or(Error::InvalidNode)?.0;
            let bounds=desktop.bounds(window).ok_or(Error::InvalidNode)?;
            desktop.remove_window(window)?;
            if entry.reflowed!=Some(bounds) {entry.bounds=bounds;}
            entry.live=None;entry.reflowed=None;
        }
        entry.closing=None;Ok(ready)
    }
    /// Reopening preserves app identity and geometry, but never engine identity.
    pub fn reopen(&mut self, desktop: &mut Desktop, id: AppWindowId) -> Result<ViewId, Error> {
        let entry=self.entries.iter_mut().find(|e|e.app==id && e.live.is_none()).ok_or(Error::InvalidNode)?;
        let bounds=if entry.role==WindowRole::Shell {entry.bounds} else {fit_window(desktop,entry.bounds)?};
        let view=ViewId(Self::allocate(&mut self.next_view)?);
        let window=desktop.add_window(bounds,entry.color)?;
        desktop.focus_window(window)?;
        entry.reflowed=Some(bounds);entry.live=Some((window,view));Ok(view)
    }
}
