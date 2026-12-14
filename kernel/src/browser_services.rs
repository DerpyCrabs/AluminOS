//! Owner-side HTTP admission/delivery and retained desktop state. Only BrowserOwner enters it,
//! under its real Host mask; no foreign callback or scheduler yield occurs here.
use crate::browser_owner::BrowserOwner;
#[path="gpu_presentations.rs"]
mod gpu_presentations;
use alloc::{boxed::Box, collections::VecDeque, string::String, vec::Vec};
pub use aluminos_browser_services::Callbacks;
use aluminos_browser_services::IdMap;
use aluminos_desktop::{Desktop, WindowId};
use aluminos_http::client::{Error, Limits, Route};
use aluminos_http::worker::{Destination, Work};
type NativeId = aluminos_http::worker::Key;
use aluminos_scene::Frame;
use aluminos_acpi::host::Host;

/// The app ABI has cancellation but requests no OS application deadline.
/// Explicit service/probe callers can construct their own finite Limits.
pub(crate) const fn limits() -> Limits { Limits::unbounded() }
pub(crate) fn network_config(mut config: aluminos_network::Config) -> aluminos_network::Config {
    config.connect_timeout_ms = 0;
    config
}

/// Authenticated inputs, consumed once; this type itself does not authenticate.
pub struct Inputs {
    pub http: alloc::sync::Arc<crate::browser_http::Channel>,
    pub route: Route,
    pub roots: Vec<Vec<u8>>,
    pub limits: Limits,
    pub desktop: Desktop,
    pub window: WindowId,
    pub view_id: u64,
    pub output: Option<Frame>,
    pub display: Box<dyn aluminos_display::Display>,
    pub gpu:Option<crate::browser_gpu::Device>,
    pub callbacks: Callbacks,
}
#[derive(Clone, Copy)]
struct Configure {generation:u64,applied:u64,bounds:aluminos_scene::Rect,pending:bool,reflow:bool,maximize:Option<bool>,fullscreen:Option<bool>}
#[derive(Clone)]
enum DocumentSurface {
    Cpu(aluminos_scene::Image),
    Gpu(aluminos_scene::GpuImage, u64, crate::browser_gpu::PaintDamage),
}

struct StagedDocument {
    generation: u64,
    extent: (u32, u32),
    surface: DocumentSurface,
}

#[derive(Clone)]
struct StagedHeader {
    resize: u64,
    generation: u64,
    image: aluminos_desktop::Surface,
    controls: Vec<(u64, aluminos_scene::Rect)>,
}

pub(crate) struct State {
    http: alloc::sync::Arc<crate::browser_http::Channel>,
    route: Route,
    public_roots: Vec<Vec<u8>>,
    roots: Vec<Vec<u8>>,
    limits: Limits,
    mapping: IdMap<NativeId>,
    stopped: bool,
    pub desktop: Desktop,
    pub sdl_windows:crate::desktop_window::Windows,
    pub window_registry:aluminos_desktop::shell::Registry,
    window: WindowId,
    view_id: u64,
    pub shell_view:Option<u64>,
    pub shell_revision:u64,
    // Root shell regions are local to its output viewport, not window positions.
    pub shell_viewport_revision:u64,
    shell_presented_frame:u64,
    shell_observed_frame:u64,
    shell_observed_windows:Vec<(u64,aluminos_scene::Rect)>,
    shell_observed_popups:Vec<(u64,aluminos_scene::Rect)>,
    shell_observed_controls:Vec<(u64,aluminos_scene::Rect)>,
    shell_observed_focus:u64,
    shell_observed_output:(u32,u32),
    configures:alloc::collections::BTreeMap<u64,Configure>,
    next_configure:u64,
    pub shell_browser_closes:Vec<(u64,aluminos_desktop::shell::CloseToken)>,
    pub browser_frames:alloc::collections::BTreeMap<u64,crate::derpbird_frames::Frames>,
    header_requests: alloc::collections::BTreeMap<u64, u64>,
    staged_documents: alloc::collections::BTreeMap<u64, StagedDocument>,
    staged_headers: alloc::collections::BTreeMap<u64, StagedHeader>,
    pub decoration_views:alloc::collections::BTreeMap<u64,WindowId>,
    pub decoration_regions:alloc::collections::BTreeMap<u64,(u64,Vec<(u64,aluminos_scene::Rect)>)>,
    shell_last_proofs:alloc::collections::BTreeMap<u64,(u64,u64)>,
    shell_last_overlay_proof:Option<(u64,u64)>,
    native_content: bool,
    scanout: Option<aluminos_scene::Image>,
    scanout_source: Option<(usize, aluminos_scene::Rect)>,
    chrome_only: bool,
    chrome_epoch: u64,
    output: Option<Frame>,
    pending_output: Option<PendingOutput>,
    gpu_dirty:bool,
    gpu_frame:Vec<u64>,
    gpu_verification_requested:bool,
    gpu_pending:Vec<Option<(OutputLayout,u64)>>,
    gpu_needed:Vec<aluminos_scene::DamageRegion>,
    gpu_next:usize,
    gpu_revision:u64,
    gpu_observed_revision:u64,
    gpu_receipts:gpu_presentations::Queue<FrameSignals>,
    window_publications: Vec<(aluminos_desktop::WindowId, usize, u64)>,
    window_receipts: gpu_presentations::Queue<(usize, u64)>,
    gpu_signals:FrameSignals,
    output_valid: bool,
    accelerated:bool,
    logical_output:aluminos_display::DisplayInfo,
    output_suspended:bool,
    output_damage: Vec<aluminos_display::DamageRect>,
    pub display: Box<dyn aluminos_display::Display>,
    preedit: Option<Overlay>,
    font: Option<aluminos_font::Font>,
}
#[path="frame_signals.rs"]
mod frame_signals;
pub(crate) use frame_signals::{FrameSignals,presented_input};
struct OutputLayout {
    windows:Vec<(u64,aluminos_scene::Rect)>,popups:Vec<(u64,aluminos_scene::Rect)>,
    controls:Vec<(u64,aluminos_scene::Rect)>,focused:u64,extent:(u32,u32),
}
struct PendingOutput {
    image:aluminos_scene::Image,rectangles:usize,signals:FrameSignals,host:&'static crate::acpi_host::BootstrapHost,
    layout:OutputLayout,
}
struct Overlay {
    view:u64,viewport:aluminos_scene::Rect,
    x:i32,y:i32,size:u16,text:String,session:aluminos_browser_interaction::Session,
    width:u32,frame:aluminos_scene::Image,
}
impl State {
    pub(crate) fn retire_configures(&mut self) {
        self.configures.retain(|view,_|self.desktop.popup_bounds(*view).is_some() || self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(*view)).is_some() || self.decoration_views.get(view).is_some_and(|w|self.desktop.bounds(*w).is_some()));
        self.decoration_views.retain(|_,window|self.desktop.bounds(*window).is_some());
        self.header_requests.retain(|view, _| self.decoration_views.contains_key(view));
        self.staged_documents.retain(|view, document| self.configures.get(view).is_some_and(|c| c.pending && c.generation == document.generation));
        self.staged_headers.retain(|view, _| self.decoration_views.contains_key(view));
        self.decoration_regions.retain(|view,_|self.decoration_views.contains_key(view));
    }
    pub fn request_shell_bounds(&mut self,id:u64,bounds:aluminos_scene::Rect,mut admit:impl FnMut(usize)->Result<(),()>)->Option<(WindowId,u64)> {
        let app=aluminos_desktop::shell::AppWindowId(id);
        let (_,view,window,_,_)=self.window_registry.live().find(|(a,_,_,_,closing)|*a==app && !closing)?;
        let old=self.desktop.bounds(window)?;
        if self.desktop.is_fullscreen(window) || self.configures.get(&view.0).is_some_and(|c|c.pending && c.fullscreen.is_some()) {return None;}
        if aluminos_desktop::shell::fit_window(&self.desktop,bounds).ok()?!=bounds {return None;}
        let pending=self.configures.get(&view.0).is_some_and(|c|c.pending);
        if (old.width,old.height)!=(bounds.width,bounds.height) || pending {
            if !pending {self.snapshot_content(window,&mut admit).ok()?;}
            let configure=self.configures.entry(view.0).or_insert(Configure{generation:0,applied:0,bounds:old,pending:false,reflow:false,maximize:None,fullscreen:None});
            self.next_configure=self.next_configure.checked_add(1)?;
            configure.generation=self.next_configure;
            configure.bounds=bounds;configure.pending=true;configure.reflow=false;configure.maximize=None;configure.fullscreen=None;
            Some((window,configure.generation))
        } else {
            self.window_registry.set_bounds(&mut self.desktop,app,bounds).ok()?;
            self.shell_revision=self.shell_revision.checked_add(1)?;
            Some((window,0))
        }
    }
    pub fn request_maximize(&mut self, id: u64, maximize: bool, admit: impl FnMut(usize) -> Result<(), ()>)
        -> Option<(WindowId, u64, u32, u32)>
    {
        let (_, view, window, _, _) = self.window_registry.live().find(|(app, _, _, _, closing)| app.0 == id && !closing)?;
        let bounds = self.desktop.maximize_bounds(window, maximize).ok()?;
        let (width, height) = crate::browser_input::view_content_size_with_title(bounds.width, bounds.height, self.desktop.title_height())?;
        if self.sdl_windows.native_id(window).is_some() {
            self.desktop.set_maximized(window, maximize).ok()?;
            self.shell_revision = self.shell_revision.checked_add(1)?;
            return Some((window, 0, width, height));
        }
        let (_, generation) = self.request_shell_bounds(id, bounds, admit)?;
        if generation == 0 { self.desktop.set_maximized(window, maximize).ok()?; }
        else { self.configures.get_mut(&view.0)?.maximize = Some(maximize); }
        Some((window, generation, width, height))
    }
    pub fn configured_fullscreen(&self,view:u64)->bool {
        self.configures.get(&view).and_then(|c|c.fullscreen)
            .unwrap_or_else(||self.window_for_view(view).is_some_and(|w|self.desktop.is_fullscreen(w)))
    }
    pub fn request_fullscreen(&mut self,view:u64,enabled:bool,mut admit:impl FnMut(usize)->Result<(),()>)->Option<(WindowId,u64,u32,u32)> {
        let (_,_,window,_,_)=self.window_registry.live().find(|(_,v,_,_,closing)|v.0==view && !closing)?;
        let bounds=self.desktop.fullscreen_bounds(window,enabled)?;
        let title_height=self.desktop.title_height();
        let pending=self.configures.get(&view).is_some_and(|c|c.pending);
        if !pending && self.desktop.is_fullscreen(window)==enabled {return Some((window,0,bounds.width,bounds.height-if enabled{0}else{title_height}));}
        let generation=self.next_configure.checked_add(1)?;
        if !pending {self.snapshot_content(window,&mut admit).ok()?;}
        let applied=self.applied_configure(view);
        self.configures.insert(view,Configure{generation,applied,bounds,pending:true,reflow:false,maximize:None,fullscreen:Some(enabled)});
        self.next_configure=generation;
        Some((window,generation,bounds.width,bounds.height-if enabled{0}else{title_height}))
    }
    pub fn configure_applied(&mut self,view:u64,generation:u64) {
        if let Some(configure)=self.configures.get_mut(&view) {configure.applied=generation;}
    }
    pub(crate) fn reflow_ui_scale(&mut self) -> Option<Vec<(WindowId, u64, u32, u32)>> {
        let title_height = self.desktop.title_height();
        let live: Vec<_> = self.window_registry.live()
            .filter(|(_, _, _, _, closing)| !closing)
            .map(|(app, view, window, _, _)| (app, view, window))
            .collect();
        let mut resizes = Vec::new();
        for (app, view, window) in live {
            let _ = self.window_registry.observe_bounds(&self.desktop, app);
            if self.sdl_windows.native_id(window).is_some() { continue; }
            let Some(bounds) = self.desktop.bounds(window) else { continue; };
            if self.desktop.is_fullscreen(window) { continue; }
            let Some(height) = bounds.height.checked_sub(title_height).filter(|&h| h > 0) else { continue; };
            self.next_configure = self.next_configure.checked_add(1)?;
            let generation = self.next_configure;
            self.configures.insert(view.0, Configure {
                generation,
                applied: generation,
                bounds,
                pending: false,
                reflow: false,
                maximize: None,
                fullscreen: None,
            });
            resizes.push((window, generation, bounds.width, height));
        }
        Some(resizes)
    }
    pub fn header_target(&self, parent: u64) -> Option<(u64, aluminos_scene::Rect)> {
        let request = self.configures.get(&parent)?;
        (request.pending && request.fullscreen != Some(true))
            .then_some((request.generation, request.bounds))
    }

    pub fn decoration_configured(&mut self,view:u64,width:u32,height:u32,request:u64)->Result<bool,()> {
        let window = *self.decoration_views.get(&view).ok_or(())?;
        // The group can change tabs without changing its extent. A capture from
        // the previous strip must no longer qualify for publication.
        self.next_configure=self.next_configure.checked_add(1).ok_or(())?;
        self.header_requests.insert(view, request);
        self.staged_headers.remove(&view);
        self.decoration_regions.remove(&view);
        let generation=self.next_configure;
        self.desktop.request_decoration(window, view, generation, (width, height)).map_err(|_| ())?;
        self.configures.insert(view,Configure{generation,applied:generation,bounds:aluminos_scene::Rect{x:0,y:0,width,height},pending:false,reflow:false,maximize:None,fullscreen:None});
        Ok(true)
    }
    pub fn applied_configure(&self,view:u64)->u64 {if let Some(g)=self.desktop.popup_configure(view) {return g;}self.configures.get(&view).map_or(0,|c|c.applied)}
    pub(crate) fn http_channel(&self)->alloc::sync::Arc<crate::browser_http::Channel>{self.http.clone()}
    pub(crate) fn probe_http_retirement(&self) -> (usize, usize, bool, bool) {
        self.http.probe_retirement()
    }
    pub(crate) fn initial_viewport(&self)->Result<(u32,u32),()> {
        let bounds=self.desktop.bounds(self.window).ok_or(())?;
        Ok((bounds.width,bounds.height.checked_sub(self.desktop.title_height()).filter(|height|*height!=0).ok_or(())?))
    }
    pub fn new(i: Inputs) -> Result<Self,()> {
        let logical_output=i.display.info();
        let output_count=i.desktop.output_layout().outputs().len();
        let mut state=Self {
            http: i.http,
            route: i.route,
            public_roots: aluminos_tls::public_roots().map_err(|_|())?,
            roots: i.roots,
            limits: i.limits,
            mapping: IdMap::default(),
            stopped: false,
            desktop: i.desktop,
            window_registry:aluminos_desktop::shell::Registry::new(3),
            window: i.window,
            view_id: i.view_id,
            sdl_windows:Default::default(),
            shell_view:None,shell_revision:1,shell_viewport_revision:1,shell_presented_frame:0,shell_observed_frame:0,shell_observed_windows:Vec::new(),shell_observed_controls:Vec::new(),shell_observed_focus:0,shell_observed_output:(0,0),
            shell_observed_popups:Vec::new(),
            configures:alloc::collections::BTreeMap::new(),
            next_configure:0,
            shell_browser_closes:Vec::new(),
            browser_frames:Default::default(),
            header_requests: Default::default(),
            staged_documents: Default::default(),
            staged_headers: Default::default(),
            decoration_views:alloc::collections::BTreeMap::new(),
            decoration_regions:alloc::collections::BTreeMap::new(),
            shell_last_proofs:alloc::collections::BTreeMap::new(),
            shell_last_overlay_proof:None,
            native_content: false,
            scanout: None,
            scanout_source: None,
            chrome_only: false,
            chrome_epoch: 1,
            accelerated:i.output.is_none(),output:i.output,
            pending_output:None,
            gpu_dirty:true,
            gpu_frame:alloc::vec![0;output_count],
            gpu_verification_requested:false,
            gpu_pending:(0..output_count).map(|_|None).collect(),
            gpu_needed:alloc::vec![aluminos_scene::DamageRegion::Full;output_count],
            gpu_next:0,
            gpu_revision:0,
            gpu_observed_revision:0,
            gpu_receipts:gpu_presentations::Queue::new(output_count),
            window_publications: Vec::new(),
            window_receipts: gpu_presentations::Queue::new(output_count),
            gpu_signals:FrameSignals {publications:Vec::new(),inputs:Vec::new()},
            output_valid: false,logical_output,output_suspended:false,
            output_damage: Vec::new(),
            display: i.display,
            preedit:None, font:Some(aluminos_font::Font::embedded().map_err(|_|())?),
        };
        state.window_registry.adopt(&state.desktop,aluminos_desktop::shell::WindowRole::Browser,state.window,
            aluminos_desktop::shell::ViewId(state.view_id),aluminos_scene::Color::rgba(244,246,251,255)).map_err(|_|())?;
        let info=state.display.info();
        if state.output.as_ref().is_some_and(|f| (f.width(),f.height())!=(info.width(),info.height())) {
            state.desktop.resize_output(info.width(),info.height()).map_err(|_|())?;
            state.output=Some(Frame::new_with_format(info.width(),info.height(),info.width() as usize*4,aluminos_scene::PixelFormat::Bgra8Premultiplied).map_err(|_|())?);
        }
        if state.display.cursor_plane() {
            let mut cursor = Frame::new(64,64,256).map_err(|_| ())?;
            let arrow=aluminos_desktop::cursor_image().map_err(|_|())?;
            for y in 0..arrow.height() as usize {
                let from=y*arrow.stride();let to=y*cursor.stride();let bytes=arrow.width() as usize*4;
                cursor.bytes_mut()[to..to+bytes].copy_from_slice(&arrow.bytes()[from..from+bytes]);
            }
            state.display.install_cursor(cursor.freeze().map_err(|_| ())?,0,0).map_err(|_| ())?;
            state.desktop.set_cursor_plane(true).map_err(|_| ())?;
        }
        Ok(state)
    }
    pub fn attach_shell<W:Copy+Eq>(&mut self,view:u64,registry:&crate::native_surfaces::Registry<W>)->Result<crate::browser_input::Command,()> {
        if view==self.view_id || self.shell_view.is_some() {return Err(());}
        if let Some((address,_))=self.scanout_source {
            let image=registry.image(self.view_id,address).map_err(|_|())?;
            self.desktop.set_content(self.window,image).map_err(|_|())?;
        }
        self.scanout=None;self.scanout_source=None;self.shell_view=Some(view);
        let output=aluminos_desktop::shell::active_output(&self.desktop);
        let b=aluminos_desktop::shell::fit_on_output(
            aluminos_scene::Rect{x:output.x.saturating_add(32),y:output.y.saturating_add(72),width:output.width.saturating_sub(64),height:output.height.saturating_sub(128)},output).map_err(|_|())?;
        self.desktop.set_bounds(self.window,b).map_err(|_|())?;self.desktop.focus_window(self.window).map_err(|_|())?;
        self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;
        Ok(crate::browser_input::Command::Resize{width:b.width,height:b.height-self.desktop.title_height()})
    }
    /// Consume hardware output changes on the engine owner before input routing.
    /// Foreign viewport negotiation is queued by the caller after this borrow.
    pub fn poll_output(&mut self,ensure_heap:impl FnOnce(usize)->Result<(),()>)->Result<Option<Vec<crate::browser_input::Command>>,()> {
        if self.pending_output.is_some() {return Ok(None);}
        let Some(info)=self.display.poll_mode_change().map_err(|_|())? else {return Ok(None);};
        if self.shell_view.is_some() && aluminos_desktop::shell::validate_output(info.width(),info.height()).is_err() {
            crate::browser_guest::native_failure(format_args!("output-suspended physical={}x{} logical={}x{}",info.width(),info.height(),self.logical_output.width(),self.logical_output.height()));
            if self.output_suspended {return Ok(None);}
            self.output_suspended=true;
            self.preedit=None;self.desktop.reset_pointer().map_err(|_|())?;
            if self.display.cursor_plane() {self.display.move_cursor(None).map_err(|_|())?;}
            return Ok(Some(Vec::new()));
        }
        let resumed=self.output_suspended;
        let stride=(info.width() as usize).checked_mul(4).ok_or(())?;
        let bytes=stride.checked_mul(info.height() as usize).filter(|bytes|*bytes<=isize::MAX as usize).ok_or(())?;
        ensure_heap(bytes)?;
        let output=Frame::new_with_format(info.width(),info.height(),stride,aluminos_scene::PixelFormat::Bgra8Premultiplied).map_err(|_|())?;
        let viewports=if self.shell_view.is_some() {
            self.window_registry.reflow_output(&mut self.desktop,info.width(),info.height()).map_err(|_|())?
        } else {
            self.desktop.resize_output(info.width(),info.height()).map_err(|_|())?;Vec::new()
        };
        self.logical_output=info;self.output_suspended=false;
        // A return to the same logical dimensions still ends suspension and
        // must discard old capture and publish a completely repainted viewport.
        self.desktop.reset_pointer().map_err(|_|())?;
        if resumed {crate::browser_guest::native_failure(format_args!("output-resumed width={} height={}",info.width(),info.height()));}
        self.scanout=None;self.scanout_source=None;self.chrome_only=false;
        self.output=Some(output);self.output_valid=false;self.output_damage.clear();
        // A newly presented output must attest its current retained pixels,
        // including recovery to an identical logical mode/hash.
        {self.shell_last_proofs.clear();self.shell_last_overlay_proof=None;}

        self.preedit=None;
        self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;
        self.shell_viewport_revision=self.shell_viewport_revision.checked_add(1).ok_or(())?;
        if self.display.cursor_plane() {self.display.move_cursor(None).map_err(|_|())?;}
        let title_height = self.desktop.title_height();
        let bounds = self.desktop.bounds(self.window);
        if let Some(bounds) = bounds {
            crate::browser_guest::native_failure(format_args!("output-mode width={} height={} viewport={}x{}",info.width(),info.height(),bounds.width,bounds.height-title_height));
        } else {
            crate::browser_guest::native_failure(format_args!("output-mode width={} height={} viewport=none",info.width(),info.height()));
        }
        self.render();
        let commands=if self.shell_view.is_some() {
            viewports.into_iter().map(|(window,bounds)| {
                let generation={
                    let (_,view,_,_,_)=self.window_registry.live().find(|(_,_,w,_,_)|*w==window).expect("live output window");
                    self.next_configure=self.next_configure.checked_add(1).expect("configure identity");
                    self.configures.insert(view.0,Configure{generation:self.next_configure,applied:0,bounds,pending:true,reflow:true,maximize:None,fullscreen:None});
                    self.next_configure
                };
                crate::browser_input::Command::ViewResize{window,generation,width:bounds.width,height:bounds.height-title_height}
            }).collect()
        } else {
            let bounds = bounds.ok_or(())?;
            alloc::vec![crate::browser_input::Command::Resize{width:bounds.width,height:bounds.height-title_height}]
        };
        Ok(Some(commands))
    }
    pub fn advance_workspace_hover(&mut self, now: u64, seat: &mut crate::browser_input::Seat,
        pending: &mut VecDeque<crate::browser_input::Command>) -> Result<bool, ()> {
        if !self.desktop.update_workspace_hover(now).map_err(|_| ())? { return Ok(false); }
        self.shell_revision = self.shell_revision.checked_add(1).ok_or(())?;
        seat.focus_view(self.desktop.focused(), self.window, pending);
        Ok(true)
    }
    pub fn route_input(&mut self,seat:&mut crate::browser_input::Seat,events:&[aluminos_input::Event],pending:&mut VecDeque<crate::browser_input::Command>)->Result<bool,()> {
        let before=self.desktop.bounds(self.window);
        let windows:Vec<_>=if self.shell_view.is_some() {
            self.window_registry.live().filter_map(|(app,view,window,_,closing)|
                (!closing).then(||self.desktop.bounds(window).map(|bounds|(app,view,window,bounds))).flatten()).collect()
        } else {Vec::new()};
        let popup_before=self.desktop.active_popup();
        let focus_before=self.desktop.focused();
        let switched=if self.shell_view.is_some() {
            seat.batch_registered(&mut self.desktop,&mut self.window_registry,self.window,events,pending)?
        } else {seat.batch(&mut self.desktop,self.window,events,pending)?;false};
        let mut moved = before!=self.desktop.bounds(self.window);
        let mut layout_changed = false;
        for (app,view,window,old) in windows {
            let Some(bounds)=self.desktop.bounds(window) else{continue;};
            if old==bounds {continue;}
            moved=true;
            let outputs = self.desktop.output_layout();
            layout_changed |= (old.width, old.height) != (bounds.width, bounds.height)
                || outputs.for_rect(old) != outputs.for_rect(bounds);
            self.window_registry.observe_bounds(&self.desktop, app).map_err(|_| ())?;
            if (old.width,old.height)!=(bounds.width,bounds.height) {
                self.next_configure=self.next_configure.checked_add(1).ok_or(())?;
                let generation=self.next_configure;
                let applied=self.applied_configure(view.0);
                self.configures.insert(view.0,Configure{generation,applied,bounds,pending:true,reflow:false,maximize:None,fullscreen:None});
                let command=crate::browser_input::Command::ViewResize{window,generation,width:bounds.width,height:bounds.height-self.desktop.title_height()};
                if pending.len()>1 && matches!(pending.back(),Some(crate::browser_input::Command::ViewResize{window:w,..}) if *w==window) {
                    *pending.back_mut().unwrap()=command;
                } else {pending.push_back(command);}
            } else if let Some(request) = self.configures.get_mut(&view.0).filter(|c|
                c.pending && !c.reflow && c.fullscreen.is_none() && c.maximize.is_none()
                    && c.bounds == old) {
                // A native move can reach the compositor before the client acknowledges
                // its previous resize. Commit the new frame at the latest position.
                request.bounds = bounds;
            }
        }
        let focus_changed=focus_before!=self.desktop.focused();
        let switched=switched || popup_before!=self.desktop.active_popup();
        if layout_changed || focus_changed || switched {self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;}
        if moved || focus_changed || switched {self.invalidate_preedit();self.preedit=None;}
        if self.display.cursor_plane() {
            self.display.move_cursor(self.desktop.pointer().map(|p| (p.x as u32,p.y as u32))).map_err(|_| ())?;
            if !moved && !focus_changed && !switched && !self.desktop.has_damage() {
                return Ok(false); // independent pointer plane; no changed visible pixels (PSR1 idle)
            }
        }
        Ok(moved || switched || focus_changed || crate::browser_input::shell_redraw(events))
    }
    pub fn clear_preedit(&mut self)->bool {
        self.invalidate_preedit();
        let changed=self.preedit.take().is_some();if changed {self.render();}changed
    }
    fn preedit_viewport(&self,view:u64)->Option<(aluminos_scene::Rect,Option<WindowId>)> {
        if let Some(bounds)=self.desktop.popup_bounds(view) {return Some((bounds,None));}
        if let Some(&window)=self.decoration_views.get(&view) {return Some((self.desktop.input_bounds(window)?,Some(window)));}
        if self.shell_view==Some(view) {
            let info=self.output_info();return Some((aluminos_scene::Rect{x:0,y:0,width:info.width(),height:info.height()},None));
        }
        let window=if self.shell_view.is_some() {
            self.window_registry.live().find(|(_,id,_,_,closing)|id.0==view && !closing).map(|(_,_,w,_,_)|w)?
        } else {if view!=self.view_id {return None;}self.window};
        Some((self.desktop.content_bounds(window)?,Some(window)))
    }
    pub fn update_preedit(&mut self,s:&crate::browser_input::Snapshot,bytes:&[u8])->Result<bool,()> {
        if s.focused==0 || s.composing==0 || s.caret_valid==0 || bytes.is_empty() {return Ok(self.clear_preedit());}
        if s.width<0 {return Err(());}
        let (bounds,_)=self.preedit_viewport(s.view_id).ok_or(())?;
        let text=core::str::from_utf8(bytes).map_err(|_|())?;
        let size=crate::browser_input::preedit_font_size(s.height).ok_or(())?;
        if self.preedit.as_ref().is_some_and(|o|o.view==s.view_id&&o.viewport==bounds&&o.x==s.x&&o.y==s.y&&o.size==size&&o.text==text&&o.session==s.session) {return Ok(false);}
        if self.font.is_none(){self.font=Some(aluminos_font::Font::embedded().map_err(|_|())?);}
        let mut line=self.font.as_ref().ok_or(())?.draw_line(text,size,aluminos_scene::Color::rgba(20,24,32,255),bounds.width).map_err(|_|())?;
        let width=line.metrics.caret_x(text.len()).ok_or(())?.max(1) as u32;
        if let Some(rect)=line.metrics.underline_rect(0..text.len()) {
            for x in 0..rect.width.min(line.frame.width()) {let offset=rect.y as usize*line.frame.stride()+x as usize*4;line.frame.bytes_mut()[offset..offset+4].copy_from_slice(&[40,80,180,255]);}
        }
        // Preserve the existing opaque white preedit backing, but publish it
        // once as a retained image instead of patching the CPU output each frame.
        for pixel in line.frame.bytes_mut().chunks_exact_mut(4) {
            let inverse=255-pixel[3];
            for c in 0..3 {pixel[c]=pixel[c].saturating_add(inverse);}pixel[3]=255;
        }
        let frame=line.frame.freeze().map_err(|_|())?;
        self.invalidate_preedit();
        self.preedit=Some(Overlay {view:s.view_id,viewport:bounds,x:s.x,y:s.y,size,text:String::from(text),session:s.session,width,frame});
        self.render();Ok(true)
    }
    fn invalidate_preedit(&mut self) {
        let Some(o)=&self.preedit else{return;};
        let w=o.viewport;
        let left=i64::from(o.x).max(0);let top=i64::from(o.y).max(0);
        let right=(i64::from(o.x)+i64::from(o.width.min(o.frame.width()))).min(i64::from(w.width));
        let bottom=(i64::from(o.y)+i64::from(o.frame.height())).min(i64::from(w.height));
        if right>left && bottom>top {
            self.desktop.invalidate(aluminos_scene::Rect{x:(i64::from(w.x)+left) as i32,
                y:(i64::from(w.y)+top) as i32,width:(right-left) as u32,height:(bottom-top) as u32});
        }
    }
    fn refresh_preedit_scene(&mut self)->Result<(),()> {
        let Some(overlay)=&self.preedit else {return self.desktop.set_transient_image(None).map_err(|_|());};
        let Some((viewport,owner))=self.preedit_viewport(overlay.view) else {return self.desktop.set_transient_image(None).map_err(|_|());};
        let regions=if let Some(owner)=owner {self.desktop.visible_body_regions(owner).map_err(|_|())?}
            else if self.shell_view==Some(overlay.view) {self.desktop.shell_interactive_regions().to_vec()}
            else {alloc::vec![viewport]};
        let image=overlay.frame.region(0,0,overlay.width.min(overlay.frame.width()),overlay.frame.height()).map_err(|_|())?;
        self.desktop.set_transient_image(Some((&image,aluminos_scene::Point{x:overlay.x,y:overlay.y},viewport,&regions))).map_err(|_|())
    }
    pub fn render(&mut self) {
        self.refresh_preedit_scene().expect("retained preedit geometry");
        if self.accelerated {self.gpu_dirty=true;return;}
        self.finish_output().expect("complete previous composition before rendering");
        if self.output_suspended {return;}
        self.chrome_epoch=self.chrome_epoch.checked_add(1).expect("chrome generation exhausted");
        if self.scanout.is_some() && self.preedit.is_none()
            && self.scanout_source.is_some_and(|(_, body)| self.desktop.direct_body(self.window) == Some(body)) {
            self.chrome_only = true;
            return;
        }
        self.chrome_only = false;
        self.scanout = None;
        if !self.output_valid {self.desktop.invalidate_all();}
        self.invalidate_preedit();
        let output=self.output.as_mut().expect("owned composition output");
        let damage=self.desktop.render_pending(output).expect("owned output geometry");
        self.output_damage.extend(damage.into_iter().map(|r|aluminos_display::DamageRect{
            x:r.x as u32,y:r.y as u32,width:r.width,height:r.height}));
        self.output_valid=true;
        if crate::browser_diagnostics::verbose_diagnostics() {
            for (_,view,window,_,_) in self.window_registry.ordered_live(&self.desktop) {
                if let Some(proof)=self.desktop.body_proof(window,output) {
                    if self.shell_last_proofs.get(&view.0)!=Some(&(proof.source,proof.output)) {
                        let regions:Vec<_>=proof.regions.iter().map(|r|(r.x,r.y,r.width,r.height)).collect();
                        if crate::browser_guest::native_observation(format_args!("shell-body view={} source={:016x} output={:016x} samples={} nonuniform={} regions={regions:?}",view.0,proof.source,proof.output,proof.samples,proof.nonuniform)) {
                            self.shell_last_proofs.insert(view.0,(proof.source,proof.output));
                        }
                    }
                }
            }
            if let Some(proof)=self.desktop.overlay_proof(output) {
                if self.shell_last_overlay_proof!=Some((proof.source,proof.output)) {
                    let regions:Vec<_>=proof.regions.iter().map(|r|(r.x,r.y,r.width,r.height)).collect();
                    if crate::browser_guest::native_observation(format_args!("shell-overlay view=2 source={:016x} output={:016x} samples={} nonuniform={} regions={regions:?}",proof.source,proof.output,proof.samples,proof.nonuniform)) {
                        self.shell_last_overlay_proof=Some((proof.source,proof.output));
                    }
                }
            }
        }
    }
    pub unsafe fn start(&mut self, owner: &BrowserOwner, request: &aluminos_browser_services::Request, now: u64) -> u32 {
        unsafe { self.start_inner(owner, request, now, false, None, false) }
    }
    pub unsafe fn start_streamed(&mut self, owner: &BrowserOwner, request: &aluminos_browser_services::Request, now: u64, proxy: Option<(alloc::string::String, u16)>, policy: bool) -> u32 {
        unsafe { self.start_inner(owner, request, now, true, proxy, policy) }
    }
    pub fn start_ws(&mut self, origin: aluminos_browser_services::ParsedOrigin,
        request: aluminos_http::worker::WsRequest, proxy: Option<(String, u16)>) -> u64 {
        if self.stopped { return 0; }
        let dns_server = crate::browser_http::active_dns_server();
        let (destination, fixture) = match proxy {
            Some((proxy_host, proxy_port)) => (Destination::HttpProxy {
                server_name: origin.server_name, authority: origin.authority, port: origin.port,
                proxy_host, proxy_port, dns_server,
            }, false),
            None if request.secure => crate::browser_route::destination(origin, &self.route),
            None => (Destination::Resolve { server_name: origin.server_name, authority: origin.authority,
                port: origin.port, dns_server }, false),
        };
        let roots = if !request.secure { Vec::new() } else if fixture { self.roots.clone() } else { self.public_roots.clone() };
        self.http.start_ws(aluminos_http::worker::WsWork { destination, request, roots }).unwrap_or(0)
    }
    pub fn control_ws(&mut self, id: u64, control: aluminos_browser_services::WebSocketControl) -> u32 {
        use aluminos_browser_services::WebSocketControl;
        use crate::browser_http::WsAction;
        let action = match control {
            WebSocketControl::Decide(allowed) => WsAction::Decide(allowed),
            WebSocketControl::Command(command) => WsAction::Command(command),
            WebSocketControl::Cancel => WsAction::Cancel,
        };
        if self.http.ws_action(id, action) { 0 } else { 6 }
    }
    pub fn allow_destination(&mut self, cpp: u64) -> u32 {
        match self.mapping.native(cpp) {
            Some(key) if self.http.allow_destination(key) => 0,
            _ => 6,
        }
    }
    pub fn pause_response(&mut self, cpp: u64, paused: bool) -> u32 {
        let accepted = match self.mapping.native(cpp) {
            Some(key) => self.http.pause_response(key, paused),
            None => false,
        };
        if accepted { 0 } else { 6 }
    }
    unsafe fn start_inner(
        &mut self,
        owner: &BrowserOwner,
        r: &aluminos_browser_services::Request,
        now: u64,
        streamed: bool,
        proxy: Option<(alloc::string::String, u16)>,
        policy: bool,
    ) -> u32 {
        if self.stopped{return 7;}
        if let Err(error)=self.mapping.admit(r.id){return error as u32;}
        let (origin, request) = match unsafe { aluminos_browser_services::copy_request_with_origin(r) } {
            Ok(r) => r,
            Err(e) => return e as u32,
        };
        let secure = origin.secure;
        let (destination, fixture) = match proxy {
            Some((proxy_host, proxy_port)) => (Destination::HttpProxy {
                server_name: origin.server_name, authority: origin.authority, port: origin.port,
                proxy_host, proxy_port, dns_server: crate::browser_http::active_dns_server(),
            }, false),
            None => crate::browser_route::destination(origin, &self.route),
        };
        let roots = if !secure { Vec::new() } else if fixture { self.roots.clone() } else { self.public_roots.clone() };
        let result = self.begin(destination, request, roots, now, streamed, policy);
        match result {
            Ok(native) => {
                self.mapping
                    .insert(r.id, native)
                    .unwrap_or_else(|_| owner.die());
                0
            }
            Err(e) => {
                crate::browser_guest::native_failure(format_args!("https start error={e:?}"));
                error(&e)
            },
        }
    }
    fn begin(&mut self, destination: Destination, request: aluminos_http::client::Request,
        roots: Vec<Vec<u8>>, now: u64, streamed: bool, policy: bool) -> Result<NativeId, Error> {
        { let _ = now; let work = Work { destination, request, roots, limits: self.limits };
          if streamed { self.http.submit_streamed(work, policy) } else { self.http.submit(work) } }
    }
    pub(crate) fn native_completions(&mut self, owner: &'static BrowserOwner) -> Vec<aluminos_executor::Task> {
        let mut tasks = Vec::new();
        for _ in 0..crate::browser_http::RESERVATION {
            let Some(delivery) = self.http.take() else { break; };
            let completion = delivery.completion();
            let terminal = matches!(completion.output, aluminos_http::worker::Output::Terminal(_));
            let bytes = match &completion.output {
                aluminos_http::worker::Output::Data(aluminos_http::worker::Data::Body(bytes)) => bytes.len(),
                _ => 0,
            };
            let (cpp, total) = self.mapping.account_response(completion.key, bytes, terminal).unwrap_or_else(|| owner.die());
            tasks.push(crate::browser_http::capture(owner, self.http.clone(), cpp, total, delivery));
        }
        while let Some((id, event)) = self.http.take_ws() {
            tasks.push(crate::browser_http::capture_ws(owner, self.http.clone(), id, event));
        }
        tasks
    }
    pub(crate) fn retire_http(&mut self, owner: &'static BrowserOwner) -> bool {
        // Caller proved executor quit and no active/queued captures. Never call
        // foreign dependencies here; they may already have been dismantled.
        while let Some(delivery) = self.http.take() {
            let completion = delivery.completion();
            let terminal = matches!(completion.output, aluminos_http::worker::Output::Terminal(_));
            self.mapping.cpp(completion.key, terminal).unwrap_or_else(|| owner.die());
            self.http.acknowledge(delivery);
        }
        while let Some((_id, event)) = self.http.take_ws() {
            drop(event);
            self.http.ack_ws();
        }
        self.http.finished() && self.http.retired() && self.mapping.is_empty()
    }
    pub fn cancel(&mut self, cpp: u64) {
        if let Some(key) = self.mapping.native(cpp) { self.http.cancel(key); }
    }

    pub fn shutdown(&mut self) {
        self.stopped = true;
        self.http.shutdown();
    }

    pub fn surface_layout(&self, view:u64, width: u32, height: u32) -> Option<crate::native_surfaces::Layout> {
        if self.shell_view.is_some() {return None;}
        let bounds = self.desktop.bounds(self.window_for_view(view)?)?;
        let title_height = self.desktop.title_height();
        if bounds.x < 0 || bounds.y < 0 || width < bounds.width || height < bounds.height.checked_sub(title_height)? { return None; }
        let x = bounds.x as u32;
        let y = (bounds.y as u32).checked_add(title_height)?;
        let info = self.output_info();
        if x.checked_add(bounds.width)? > info.width() || (bounds.y as u32).checked_add(bounds.height)? > info.height() { return None; }
        Some(crate::native_surfaces::Layout { width: info.width().max(x.checked_add(width)?),
            height: info.height().max(y.checked_add(height)?.checked_add(u32::from(x != 0))?), x, y })
    }
    pub fn browser_window(&self)->WindowId {self.window}
    pub fn output_info(&self)->aluminos_display::DisplayInfo {self.logical_output}
    pub fn output_suspended(&self)->bool {self.output_suspended}
    pub fn window_for_view(&self,view:u64)->Option<WindowId> {
        self.window_registry.window(self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(view))?)
    }
    pub fn browser_frame_parent(&self,view:u64)->Option<u64> {
        if self.browser_frames.contains_key(&view) {return Some(view);}
        if self.window_for_view(view).is_some() {return None;}
        self.browser_frames.iter().find(|(_,frames)|frames.retiring.contains_key(&view) || frames.views.values().any(|id|*id==view)).map(|(id,_)|*id)
    }
    pub fn accepts_view(&self, view: u64) -> bool {
        if self.stopped {return false;}
        if self.browser_frame_parent(view).is_some() {return true;}
        if self.desktop.popup_bounds(view).is_some() {return true;}
        if self.decoration_views.get(&view).is_some_and(|window|self.desktop.bounds(*window).is_some()) {return true;}
        self.window_for_view(view).is_some() || self.shell_view==Some(view)
    }
    fn snapshot_content(&mut self,window:WindowId,admit:&mut impl FnMut(usize)->Result<(),()>)->Result<(),()> {
        let bytes=self.desktop.content_snapshot_bytes(window).map_err(|_|())?;
        if bytes!=0 {admit(bytes)?;}
        self.desktop.snapshot_content(window).map_err(|_|())
    }
    pub fn replace_backing_stores(&mut self, view: u64, mut admit: impl FnMut(usize)->Result<(),()>) -> Result<(), ()> {
        if !self.accepts_view(view) { return Err(()); }
        if self.browser_frame_parent(view).is_some() || self.decoration_views.contains_key(&view) || self.desktop.popup_bounds(view).is_some() {return Ok(());}
        if self.shell_view==Some(view) {return Ok(());}
        if view!=self.view_id || self.native_content {
            let window=self.window_for_view(view).ok_or(())?;
            self.snapshot_content(window,&mut admit)?;
        }
        if view==self.view_id {
            self.scanout = None;
            self.scanout_source = None;
            self.chrome_only = false;
            self.native_content = false;
        }
        Ok(())
    }
    pub fn present_surface<W: Copy + Eq>(&mut self, view: u64, address: usize,
        registry: &crate::native_surfaces::Registry<W>, host: &crate::acpi_host::BootstrapHost, chrome_only: bool)
        -> Result<Option<(u64, u64, usize)>, ()> {
        if self.accelerated {return Ok(None);}
        if !self.accepts_view(view) { return Err(()); }
        if self.shell_view.is_some() || view!=self.view_id {return Ok(None);}
        self.finish_output()?;
        let Some(body) = self.desktop.direct_body(self.window).filter(|_| self.preedit.is_none()) else { return Ok(None); };
        let original = registry.image(view, address).map_err(|_| ())?;
        if original.width() < body.width || original.height() < body.height { return Ok(None); }
        let image = original.region(0,0,body.width,body.height).map_err(|_| ())?;
        drop(original);
        let whole = registry.scanout_image(view, address).map_err(|_| ())?;
        let info = self.output_info();
        let offset = body.y as usize * whole.stride() + body.x as usize * 4;
        if !image.is_opaque() || image.width() != body.width || image.height() != body.height
            || whole.width() < info.width() || whole.height() < info.height()
            || whole.bytes().get(offset..).map(|p| p.as_ptr()) != Some(image.bytes().as_ptr()) {
            return Ok(None);
        }
        let repaint = !registry.chrome_current(view,address,self.chrome_epoch).map_err(|_| ())?;
        let mut previous = self.scanout.take();
        if previous.as_ref().is_some_and(|p| p.width()!=whole.width() || p.height()!=whole.height() || p.format()!=whole.format()) {
            previous = None; // replacement resource requires its complete output viewport
        }
        if repaint && previous.as_ref().is_some_and(|p| p.bytes().as_ptr() == whole.bytes().as_ptr()) {
            previous = None; // same immutable publication: retire every reader before chrome writes
        }
        drop(image);
        drop(whole);
        self.desktop.clear_content(self.window).map_err(|_| ())?;
        if repaint {
            registry.edit(view, address, self.chrome_epoch, |frame| self.desktop.paint_outside_body(frame, body)).map_err(|_| ())?;
        }
        let whole = registry.scanout_image(view, address).map_err(|_| ())?;
        let damage = if chrome_only {
            let right=body.x as u32+body.width;
            let bottom=body.y as u32+body.height;
            [
                aluminos_display::DamageRect{x:0,y:0,width:info.width(),height:body.y as u32},
                aluminos_display::DamageRect{x:0,y:body.y as u32,width:body.x as u32,height:body.height},
                aluminos_display::DamageRect{x:right,y:body.y as u32,width:info.width()-right,height:body.height},
                aluminos_display::DamageRect{x:0,y:bottom,width:info.width(),height:info.height()-bottom},
            ].into_iter().filter(|r|r.width!=0 && r.height!=0).collect()
        } else {
            let before=previous.as_ref().map(|p|p.region(0,0,info.width(),info.height())).transpose().map_err(|_| ())?;
            let visible=whole.region(0,0,info.width(),info.height()).map_err(|_| ())?;
            aluminos_display::image_damage(before.as_ref(), &visible)
        };
        let composed = host.now_ns();
        let copies_before = aluminos_display::debug_copy_bytes();
        let result = if damage.is_empty() {
            aluminos_display::Presentation { copied_bytes: 0 }
        } else {
            self.display.present_image(whole.clone(), &damage).map_err(|_| ())?
        };
        let copied = aluminos_display::debug_copy_bytes().wrapping_sub(copies_before);
        if copied != result.copied_bytes { return Err(()); }
        self.desktop.set_content(self.window, registry.image(view, address).map_err(|_| ())?
            .region(0,0,body.width,body.height).map_err(|_| ())?).map_err(|_| ())?;
        self.output_valid = false;
        self.output_damage.clear();
        self.scanout = Some(whole);
        self.scanout_source = Some((address, body));
        self.chrome_only = false;
        self.native_content = true;
        Ok(Some((composed, copied, damage.len())))
    }
    pub fn present_output<W: Copy + Eq>(&mut self, registry: &crate::native_surfaces::Registry<W>,
        host: &crate::acpi_host::BootstrapHost) -> Result<(), ()> {
        if self.accelerated {self.gpu_dirty=true;return Ok(());}
        self.finish_output()?;
        if self.output_suspended {return Ok(());}
        if self.chrome_only {
            let (address,_)=self.scanout_source.ok_or(())?;
            let (_,copied,rectangles)=self.present_surface(self.view_id,address,registry,host,true)?.ok_or(())?;
            if crate::browser_diagnostics::verbose_diagnostics() {
                crate::browser_guest::native_failure(format_args!("surface-chrome direct=true browser-compose-bytes=0 copy-counter-delta={copied} damage-rectangles={rectangles}"));
            }
            Ok(())
        } else {
            if self.output_damage.is_empty() {return Ok(());}
            let image=self.output.take().ok_or(())?.freeze().map_err(|_| ())?;
            let result=self.display.present_image(image.clone(),&self.output_damage).map_err(|_| ())?;
            if crate::browser_diagnostics::verbose_diagnostics() {
                crate::browser_guest::native_failure(format_args!("surface-composition damage-rectangles={} scanout-copy-bytes={}",self.output_damage.len(),result.copied_bytes));
            }
            self.output=Some(image.try_into_frame().map_err(|_| ())?);
            self.output_damage.clear();
            {
                self.observe_shell_scanout(host.now_ns());
            }
            Ok(())
        }
    }
    pub(crate) fn capture_software_output(&self) {
        if let Some(frame) = &self.output {
            crate::browser_gpu::capture_software(frame);
        }
    }

    /// A single bounded device observation; no State borrow survives the tick.
    pub(crate) fn poll_pending_output(&mut self)->Result<bool,()> {
        if self.accelerated {
            // GPU submissions own immutable scene snapshots. New input and
            // producer state must not wait for all outputs to become idle at
            // once: mixed refresh rates can starve that global condition.
            // capture_gpu_frame still admits only an idle per-output slot.
            return Ok(true);
        }
        if self.pending_output.is_none() {return Ok(true);}
        match self.display.poll_present().map_err(|_|())? {
            aluminos_display::PresentProgress::Pending=>Ok(false),
            aluminos_display::PresentProgress::Complete(result)=>{self.complete_output(result)?;Ok(true)},
        }
    }
    fn complete_output(&mut self,result:aluminos_display::Presentation)->Result<(),()> {
        let pending=self.pending_output.take().ok_or(())?;
        self.output=Some(pending.image.try_into_frame().map_err(|_|())?);
        if crate::browser_diagnostics::verbose_diagnostics() {
            crate::browser_guest::native_failure(format_args!("surface-composition damage-rectangles={} scanout-copy-bytes={}",pending.rectangles,result.copied_bytes));
        }
        let ns=pending.host.now_ns();
        self.observe_output_layout(ns,pending.layout);
        pending.signals.complete(ns,true);
        Ok(())
    }
    // Legacy mutations can still render immediately. They must finish the
    // frozen image first; the compositor's ordinary tick uses bounded polling.
    fn finish_output(&mut self)->Result<(),()> {
        if self.accelerated {return Ok(());}
        while !self.poll_pending_output()? {core::hint::spin_loop();}
        Ok(())
    }
    pub(crate) fn queue_output<W:Copy+Eq>(&mut self,registry:&crate::native_surfaces::Registry<W>,
        host:&'static crate::acpi_host::BootstrapHost,signals:FrameSignals)->Result<(),()> {
        if self.accelerated {
            self.gpu_signals.publications.extend(signals.publications);
            self.gpu_signals.inputs.extend(signals.inputs);
            self.gpu_dirty=true;return Ok(());
        }
        if self.pending_output.is_some() {return Err(());}
        if self.chrome_only || self.output_suspended || self.output_damage.is_empty() {
            self.present_output(registry,host)?;
            self.observe_shell_scanout(host.now_ns());
            signals.complete(host.now_ns(),self.chrome_only && !self.output_suspended);return Ok(());
        }
        let image=self.output.take().ok_or(())?.freeze().map_err(|_|())?;
        let layout=self.output_layout();
        let progress=self.display.begin_present(image.clone(),&self.output_damage).map_err(|_|())?;
        let rectangles=self.output_damage.len();
        self.output_damage.clear();
        self.pending_output=Some(PendingOutput {image,rectangles,signals,host,layout});
        if let aluminos_display::PresentProgress::Complete(result)=progress {self.complete_output(result)?;}
        Ok(())
    }
    pub(crate) fn gpu_publication(&mut self,view:u64,revision:u64) {
        self.gpu_signals.publications.push((view,revision));self.gpu_dirty=true;
    }
    pub(crate) fn window_publication(&mut self, window: aluminos_desktop::WindowId, chain: usize, receipt: u64) {
        self.window_publications.push((window, chain, receipt));
    }

    pub(crate) fn capture_gpu_frame(&mut self,host:&crate::acpi_host::BootstrapHost)->Result<Option<(usize,aluminos_scene::composition::Composition,Option<Frame>,u64,aluminos_scene::DamageRegion)>,()> {
        if self.output_suspended {return Ok(None);}
        // Keep initial damage and receipts until the WebUI supplies its first
        // layout and pixels. Owner probes exit without starting a shell.
        if self.shell_presented_frame == 0 && !crate::browser_diagnostics::BrowserProfile::owner_probe() {
            return Ok(None);
        }
        if self.gpu_dirty {
            self.refresh_preedit_scene()?;
            let (_,damage)=self.desktop.compose_pending::<_,aluminos_scene::Error>(|_,_|Ok(())).map_err(|_|())?;
            let mut outputs=Vec::new();
            for index in 0..self.gpu_needed.len() {
                use aluminos_scene::DamageRegion;
                let viewport = self.desktop.output_layout().outputs()[index];
                let mut region = DamageRegion::Clean;
                for &rect in &damage { region.include(DamageRegion::clipped(viewport, rect)); }
                if !region.is_clean() {
                    self.gpu_needed[index].include(region);
                    outputs.push((index,self.gpu_frame[index].checked_add(1).ok_or(())?));
                }
            }
            // Bind to the next submission of each affected output, never the
            // flip already in flight. A fully hidden publication is a no-op.
            for (window, chain, receipt) in self.window_publications.drain(..) {
                let bounds = self.desktop.bounds(window);
                let covered = self.desktop.window_is_occluded(window);
                let affected = outputs.iter().copied().filter(|&(i, _)| {
                    !covered && bounds.is_some_and(|r| !aluminos_scene::DamageRegion::clipped(
                        self.desktop.output_layout().outputs()[i], r).is_clean())
                }).collect();
                self.window_receipts.push(affected, (chain, receipt))?;
            }
            self.gpu_revision=self.gpu_revision.checked_add(1).ok_or(())?;
            let signals=core::mem::replace(&mut self.gpu_signals,FrameSignals {publications:Vec::new(),inputs:Vec::new()});
            if !signals.publications.is_empty() || !signals.inputs.is_empty() {self.gpu_receipts.push(outputs,signals)?;}
            self.gpu_dirty=false;
            self.complete_gpu_receipts(host.now_ns());
        }
        let count=self.gpu_pending.len();
        let Some(index)=(0..count).map(|n|(self.gpu_next+n)%count).find(|&i|!self.gpu_needed[i].is_clean() && self.gpu_pending[i].is_none()) else{return Ok(None);};
        let viewport=self.desktop.output_layout().outputs()[index];
        let verify=index==0 && self.shell_presented_frame!=0 && !self.gpu_verification_requested && crate::browser_diagnostics::scanout_verification_requested();
        self.gpu_frame[index]=self.gpu_frame[index].checked_add(1).ok_or(())?;
        // State is already masked: publish the start before doing any work,
        // never retroactively insert an old timestamp into the shared trace.
        crate::ux_trace::record(host.now_ns(),43,index as u64,self.gpu_frame[index],u64::from(verify));
        let mut expected=if verify {
            Some(Frame::new_with_format(viewport.width,viewport.height,viewport.width as usize*4,aluminos_scene::PixelFormat::Bgra8Premultiplied).map_err(|_|())?)
        } else {None};
        let scene = self.desktop.prepared_scene();
        if let Some(expected) = &mut expected {
            aluminos_scene::CpuRenderer.render_damage(scene, expected, &[aluminos_scene::Rect {
                x: 0, y: 0, width: viewport.width, height: viewport.height,
            }]).map_err(|_| ())?;
        }
        let frame = self.desktop.capture_output(viewport).map_err(|_| ())?;
        self.gpu_verification_requested|=expected.is_some();
        self.gpu_pending[index]=Some((self.output_layout(),self.gpu_revision));let region=core::mem::replace(&mut self.gpu_needed[index],aluminos_scene::DamageRegion::Clean);self.gpu_next=(index+1)%count;
        Ok(Some((index,frame,expected,self.gpu_frame[index],region)))
    }
    pub(crate) fn window_output_ready(&self,window:Option<aluminos_desktop::WindowId>)->bool {
        use aluminos_scene::DamageRegion;
        if let Some(id) = window && self.desktop.window_is_occluded(id) {
            return true;
        }
        let bounds=window.and_then(|id|self.desktop.bounds(id))
            .unwrap_or_else(||aluminos_desktop::shell::active_output(&self.desktop));
        let mut visible=false;
        for (index,&viewport) in self.desktop.output_layout().outputs().iter().enumerate() {
            if !DamageRegion::clipped(viewport,bounds).is_clean() {
                visible=true;
                if self.gpu_pending[index].is_none() {return true;}
            }
        }
        !visible
    }
    pub(crate) fn complete_gpu_frame(&mut self,index:usize,ns:u64)->Result<(),()> {
        let (layout,revision)=self.gpu_pending.get_mut(index).ok_or(())?.take().ok_or(())?;
        if revision>=self.gpu_observed_revision {
            crate::ux_trace::record(ns,58,index as u64,self.gpu_frame[index],revision);
            self.observe_output_layout(ns,layout);self.gpu_observed_revision=revision;
        }
        self.window_receipts.complete(index,self.gpu_frame[index])?;
        self.gpu_receipts.complete(index,self.gpu_frame[index])?;
        self.complete_gpu_receipts(ns);Ok(())
    }
    fn complete_gpu_receipts(&mut self,ns:u64) {
        while let Some(receipt) = self.window_receipts.take_independent() {
            let (chain, serial) = receipt.value;
            crate::desktop_window::complete_publication(chain, serial, !receipt.outputs.is_empty(), ns);
        }
        while let Some(receipt)=self.gpu_receipts.take_ready() {receipt.value.complete_outputs(ns,&receipt.outputs);}
    }
    fn output_layout(&self)->OutputLayout {
        let live=|window|self.window_registry.live().find(|(_,_,w,_,_)|*w==window).map(|(_,v,_,_,_)|v.0);
        let mut controls: Vec<(u64, aluminos_scene::Rect)> = Vec::new();
        for (target, rect) in self.desktop.input_controls().iter().copied().chain(self.desktop.focused_decoration_controls()) {
            if let Some(existing) = controls.iter_mut().find(|(id, _)| *id == target) {
                existing.1 = rect;
            } else {
                controls.push((target, rect));
            }
        }
        OutputLayout {
            windows:self.desktop.input_window_ids().filter_map(|w|Some((live(w)?,self.desktop.input_bounds(w)?))).collect(),
            popups:self.desktop.visible_popups().collect(),controls,
            focused:self.desktop.input_focused().and_then(live).unwrap_or(0),
            extent:(self.output_info().width(),self.output_info().height()),
        }
    }
    pub(crate) fn observe_shell_scanout(&mut self,ns:u64) {
        self.observe_output_layout(ns,self.output_layout());
    }
    fn observe_output_layout(&mut self,ns:u64,layout:OutputLayout) {
        let OutputLayout {windows,popups,controls,focused,extent}=layout;
        if self.shell_observed_frame!=0 && windows==self.shell_observed_windows
            && popups==self.shell_observed_popups && controls==self.shell_observed_controls
            && focused==self.shell_observed_focus && extent==self.shell_observed_output {return;}
        let frame=self.shell_observed_frame.checked_add(1).expect("scanout layout sequence");
        crate::ux_trace::record(ns,18,2,frame,((popups.len() as u64)<<48)|((controls.len() as u64)<<32)|windows.len() as u64);
        crate::ux_trace::record(ns,24,2,(u64::from(extent.0)<<32)|u64::from(extent.1),frame);
        if crate::browser_diagnostics::BrowserProfile::ShellInput.selected() {
            if windows.is_empty() { crate::application_runtime::record(format_args!("shell-empty frame={frame}")); }
            for (view, bounds) in &windows {
                crate::application_runtime::record(format_args!(
                    "shell-visible frame={frame} view={view} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
            for (view, bounds) in &popups {
                crate::application_runtime::record(format_args!(
                    "shell-popup frame={frame} view={view} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
            for (target, bounds) in controls.iter().filter(|(action, _)| matches!(*action, 2 | 3)) {
                crate::application_runtime::record(format_args!(
                    "shell-applet frame={frame} target={target} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
            for (_, bounds) in controls.iter().filter(|(action, _)| *action == 103) {
                crate::application_runtime::record(format_args!(
                    "shell-close-control frame={frame} view={focused} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
            for (action, bounds) in controls.iter().filter(|(action, _)| (105..0x10000).contains(action)) {
                crate::application_runtime::record(format_args!(
                    "shell-tab frame={frame} action={action} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
            if let Some((view, bounds)) = windows.iter().find(|(view, _)| *view == focused) {
                crate::application_runtime::record(format_args!(
                    "shell-presented frame={frame} view={view} x={} y={} width={} height={}",
                    bounds.x, bounds.y, bounds.width, bounds.height));
            }
        }
        for &(view,b) in &windows {
            crate::ux_trace::record(ns,19,view,(u64::from(b.x as u32)<<32)|u64::from(b.y as u32),
                (u64::from(b.width)<<32)|u64::from(b.height));
        }
        for &(view,b) in &popups {
            crate::ux_trace::record(ns,23,view,(u64::from(b.x as u32)<<32)|u64::from(b.y as u32),
                (u64::from(b.width)<<32)|u64::from(b.height));
        }
        for &(target,b) in &controls {
            crate::ux_trace::record(ns,21,target,(u64::from(b.x as u32)<<32)|u64::from(b.y as u32),
                (u64::from(b.width)<<32)|u64::from(b.height));
        }
        crate::ux_trace::record(ns,20,2,frame,focused);
        self.shell_observed_frame=frame;self.shell_observed_windows=windows;
        self.shell_observed_popups=popups;self.shell_observed_controls=controls;
        self.shell_observed_focus=focused;self.shell_observed_output=extent;
    }
    pub fn present_image(&mut self, view: u64, image: aluminos_scene::Image,
        submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        let published=self.adopt_image(view,image,submission)?;
        if published {self.render();}
        Ok(published)
    }
    /// Validate and retain a producer image, accumulating scene damage. The
    /// compositor may adopt several independent views before one render/scanout.
    fn apply_content_configure(&mut self,view:u64,capture:&crate::browser_owner::shell_frames::Capture)->Result<bool,()> {
        if capture.view!=view {return Err(());}
        self.apply_viewport_configure(view, capture.configure, capture.viewport)
    }

    fn apply_viewport_configure(&mut self, view: u64, generation: u64, viewport: (u32, u32)) -> Result<bool, ()> {
        if !self.configures.contains_key(&view) && self.browser_frames.values().any(|frames|frames.detached.contains_key(&view)) {
            let body=self.desktop.content_bounds(self.window_for_view(view).ok_or(())?).ok_or(())?;
            if generation!=0 || viewport!=(body.width,body.height) {return Ok(false);}
        }
        if self.shell_view.is_some() {
            if let Some(configure)=self.configures.get_mut(&view) {
                if generation!=configure.generation {return Ok(false);}
                let fullscreen=configure.fullscreen.unwrap_or(false);
                if viewport!=(configure.bounds.width,configure.bounds.height-if fullscreen{0}else{self.desktop.title_height()}) {return Ok(false);}
                if configure.pending {
                    let app=self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(view)).ok_or(())?;
                    if let Some(enabled)=configure.fullscreen {
                        let window=self.window_registry.window(app).ok_or(())?;
                        if self.desktop.fullscreen_bounds(window,enabled)!=Some(configure.bounds) {return Ok(false);}
                        self.desktop.set_fullscreen(window,enabled).map_err(|_|())?;
                    } else if let Some(maximize) = configure.maximize {
                        let window = self.window_registry.window(app).ok_or(())?;
                        if self.desktop.maximize_bounds(window, maximize).ok() != Some(configure.bounds) { return Ok(false); }
                        self.desktop.set_maximized(window, maximize).map_err(|_| ())?;
                    } else if configure.reflow {
                        self.window_registry.complete_reflow(&mut self.desktop,app,configure.bounds).map_err(|_|())?;
                    } else {
                        self.window_registry.set_bounds(&mut self.desktop,app,configure.bounds).map_err(|_|())?;
                    }
                    configure.pending=false;
                    self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;
                }
            }
        }
        Ok(true)
    }
    fn receive_browser_surface(&mut self, parent: u64, view: u64, generation: u64,
        image: aluminos_desktop::Surface, damage: Option<crate::browser_gpu::PaintDamage>) -> Result<bool, ()> {
        let frames = self.browser_frames.get_mut(&parent).ok_or(())?;
        let damage = damage.map(|d| (d.previous, d.publication, d.rect));
        if !frames.stage(parent == view, view, generation, image, damage) { return Ok(false); }
        self.publish_window_frame(parent)
    }

    fn publish_window_frame(&mut self, parent: u64) -> Result<bool, ()> {
        let window = self.window_for_view(parent).ok_or(())?;
        let configure = self.applied_configure(parent);
        let extent = if let Some(frames) = self.browser_frames.get(&parent) {
            if !frames.ready() { return Ok(false); }
            frames.layout.extent
        } else {
            let Some(document) = self.staged_documents.get(&parent) else { return Ok(false); };
            if document.generation != configure { return Ok(false); }
            document.extent
        };
        let header_view = self.decoration_views.iter().find(|(_, w)| **w == window).map(|(&v, _)| v);
        let header = if let (Some((request, _)), Some(view)) = (self.header_target(parent), header_view) {
            let Some(header) = self.staged_headers.get(&view) else { return Ok(false); };
            if header.resize != request { return Ok(false); }
            Some((view, header.clone()))
        } else { None };
        if let Some(request) = self.configures.get(&parent).filter(|c| c.pending) {
            let inset = if request.fullscreen == Some(true) { 0 } else { self.desktop.title_height() };
            if configure != request.generation || extent != (request.bounds.width, request.bounds.height - inset) {
                return Ok(false);
            }
        }
        let rollback = self.configures.get(&parent).copied().filter(|request| request.pending)
            .map(|request| (self.desktop.clone(), self.window_registry.clone(), request, self.shell_revision));
        let result = (|| {
            if !self.apply_viewport_configure(parent, configure, extent)? { return Ok(false); }
            if let Some((view, header)) = header {
                if !self.desktop.set_decoration(window, view, header.generation, header.image, header.controls).map_err(|_| ())? { return Ok(false); }
            }
            if let Some(frames) = self.browser_frames.get_mut(&parent) {
                return frames.publish(&mut self.desktop, configure);
            }
            match self.staged_documents.get(&parent).ok_or(())?.surface.clone() {
                DocumentSurface::Cpu(image) => self.desktop.set_configured_content(window, image, configure).map_err(|_| ())?,
                DocumentSurface::Gpu(image, revision, damage) => {
                    self.desktop.publish_gpu_damage(window, image, configure, damage.previous, damage.publication, damage.rect).map_err(|_| ())?;
                    self.gpu_publication(parent, revision);
                }
            }
            self.native_content = true;
            self.scanout = None;
            Ok(true)
        })();
        if result != Ok(true) {
            if let Some((desktop, registry, request, revision)) = rollback {
                self.desktop = desktop;
                self.window_registry = registry;
                self.configures.insert(parent, request);
                self.shell_revision = revision;
            }
        }
        if result == Ok(true) {
            self.staged_documents.remove(&parent);
            if let Some(view) = header_view { self.staged_headers.remove(&view); }
        }
        result
    }

    fn stage_document(&mut self, view: u64, capture: &crate::browser_owner::shell_frames::Capture,
        image: DocumentSurface) -> Result<bool, ()> {
        let Some((request, bounds)) = self.header_target(view) else { return Ok(false); };
        if capture.configure != request || capture.viewport != (bounds.width, bounds.height - self.desktop.title_height()) {
            return Ok(false);
        }
        self.staged_documents.insert(view, StagedDocument { generation: request, extent: capture.viewport, surface: image });
        self.publish_window_frame(view)
    }

    fn receive_header(&mut self, window: WindowId, view: u64, generation: u64, image: aluminos_desktop::Surface,
        controls: Vec<(u64, aluminos_scene::Rect)>) -> Result<bool, ()> {
        if generation != self.applied_configure(view) { return Ok(false); }
        let parent = self.window_registry.live().find(|(_, _, w, _, closing)| *w == window && !closing).map(|(_, view, _, _, _)| view.0);
        if let Some((parent, (request, bounds))) = parent.and_then(|p| Some((p, self.header_target(p)?))) {
            if self.header_requests.get(&view) != Some(&request) || (image.width(), image.height()) != (bounds.width, bounds.height) { return Ok(false); }
            self.staged_headers.insert(view, StagedHeader { resize: request, generation, image, controls });
            return self.publish_window_frame(parent);
        }
        self.desktop.set_decoration(window, view, generation, image, controls).map_err(|_| ())
    }

    pub(crate) fn gpu_content_enabled(&self,view:u64)->bool {
        self.accepts_view(view) && (self.browser_frame_parent(view).is_some() || self.window_for_view(view).is_some() || self.shell_view==Some(view) || self.decoration_views.contains_key(&view) || self.desktop.popup_bounds(view).is_some())
    }
    pub(crate) fn gpu_view_visible(&self, view: u64) -> bool {
        if crate::desktop_window::scanout_exclusive() {
            return false;
        }
        if !self.gpu_content_enabled(view) {
            return false;
        }
        if self.shell_view == Some(view) {
            return self.shell_presented_frame == 0 || !self.desktop.shell_is_occluded();
        }
        if self.desktop.popup_bounds(view).is_some() {
            return true;
        }
        if let Some(&window) = self.decoration_views.get(&view) {
            return self.desktop.waiting_for_group_frame(window) || !self.desktop.window_is_occluded(window);
        }
        if let Some(parent) = self.browser_frame_parent(view) {
            return self.window_for_view(parent).is_none_or(|window| {
                self.desktop.waiting_for_group_frame(window) || !self.desktop.window_is_occluded(window)
            });
        }
        if let Some(window) = self.window_for_view(view) {
            return self.header_target(view).is_some()
                || self.desktop.waiting_for_group_frame(window)
                || !self.desktop.window_is_occluded(window);
        }
        true
    }
    pub(crate) fn has_visible_gpu_view(&self) -> bool {
        if crate::desktop_window::scanout_exclusive() {
            return false;
        }
        if self.shell_presented_frame == 0 || !self.desktop.shell_is_occluded() {
            return true;
        }
        if self.desktop.popup_views().next().is_some() {
            return true;
        }
        if self.decoration_views.keys().any(|&view| self.gpu_view_visible(view)) {
            return true;
        }
        self.window_registry.live().any(|(_, view, window, _, _)| {
            self.sdl_windows.native_id(window).is_none() && self.gpu_view_visible(view.0)
        })
    }
    pub(crate) fn adopt_gpu_image(&mut self,image:aluminos_scene::GpuImage,
        capture:&crate::browser_owner::shell_frames::Capture,revision:u64,damage:crate::browser_gpu::PaintDamage)->Result<bool,()> {
        let view=capture.view;
        if !self.gpu_content_enabled(view) {return Ok(false);}
        // Current Ladybird may retain oversized backing stores across resize.
        // Crop metadata only; the GPU publication/retirement lease stays shared.
        let image=match image.region(0,0,capture.viewport.0,capture.viewport.1) {
            Ok(image)=>image,Err(_)=>return Ok(false),
        };
        if let Some(parent)=self.browser_frame_parent(view) {
            let published=self.receive_browser_surface(parent, view, capture.configure, image.into(), Some(damage))?;
            if published {
                self.scanout=None;self.native_content=true;
                self.gpu_publication(view,revision);
            }
            return Ok(published);
        }
        if self.desktop.popup_bounds(view).is_some() {
            let partial = (damage.previous != 0).then_some(core::slice::from_ref(&damage.rect));
            let published=self.desktop.publish_popup_damage(view,capture.configure,image,partial).map_err(|_|())?;
            if published {self.gpu_publication(view,revision);}
            return Ok(published);
        }
        if let Some(&window)=self.decoration_views.get(&view) {
            let published=self.receive_header(window, view, capture.configure, image.into(), capture.regions.clone())?;
            if published {self.gpu_publication(view,revision);}
            return Ok(published);
        }
        if self.shell_view==Some(view) {
            let Some((id,frame))=&capture.layout else{return Ok(false);};
            if *id<self.shell_presented_frame {return Ok(false);}
            let partial = (damage.previous != 0).then_some(core::slice::from_ref(&damage.rect));
            self.desktop.publish_gpu_shell_damage((**frame).clone(),image,partial).map_err(|_|())?;
            self.shell_presented_frame=*id;
            self.gpu_publication(view,revision);return Ok(true);
        }
        if self.header_target(view).is_some() {
            return self.stage_document(view, capture, DocumentSurface::Gpu(image, revision, damage));
        }
        if !self.apply_content_configure(view,capture)? {return Ok(false);}
        let configure=self.applied_configure(view);
        self.desktop.publish_gpu_damage(self.window_for_view(view).ok_or(())?,image,configure,damage.previous,damage.publication,damage.rect).map_err(|_|())?;
        self.scanout=None;self.native_content=true;
        self.gpu_publication(view,revision);
        Ok(true)
    }
    pub fn adopt_image(&mut self, view: u64, image: aluminos_scene::Image,
        submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        if !self.accepts_view(view) { return Err(()); }
        let image=if let Some(capture)=&submission {
            if capture.view!=view {return Err(());}
            let (width,height)=capture.viewport;
            if width>image.width() || height>image.height() {return Ok(false);}
            image.region(0,0,width,height).map_err(|_|())?
        } else {image};
        if let Some(parent)=self.browser_frame_parent(view) {
            let Some(capture)=submission else{return Ok(false);};
            return self.receive_browser_surface(parent, view, capture.configure, image.into(), None);
        }
        if self.desktop.popup_bounds(view).is_some() {
            let Some(capture)=submission else{return Ok(false);};
            let published=self.desktop.publish_popup(view,capture.configure,image).map_err(|_|())?;
            return Ok(published);
        }
        if let Some(&window)=self.decoration_views.get(&view) {
            let Some(capture)=submission else{return Ok(false);};
            return self.receive_header(window, view, capture.configure, image.into(), capture.regions.clone());
        }
        if self.shell_view==Some(view) {
            let info=self.output_info();
            if image.width()<info.width() || image.height()<info.height() {return Ok(false);}
            let Some(capture)=submission else{return Ok(false);};
            if capture.view!=view {return Err(());}
            let Some((id,frame))=&capture.layout else{return Ok(false);};
            if *id<self.shell_presented_frame || frame.output_size()!=(info.width(),info.height()) {return Ok(false);}
            self.desktop.publish_shell_frame((**frame).clone(),image).map_err(|_|())?;
            self.shell_presented_frame=*id;
            return Ok(true);
        }
        if self.shell_view.is_some() {
            let Some(capture)=submission else{return Ok(false);};
            if self.header_target(view).is_some() {
                return self.stage_document(view, &capture, DocumentSurface::Cpu(image));
            }
            if !self.apply_content_configure(view,&capture)? {return Ok(false);}
        }
        let configure=self.applied_configure(view);
        self.desktop.set_configured_content(self.window_for_view(view).ok_or(())?,image,configure).map_err(|_| ())?;
        self.scanout = None;
        self.native_content = true;
        Ok(true)
    }
    pub unsafe fn present(&mut self, f: &aluminos_browser_services::Frame,
        submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        // Validate the live producer identity before inspecting foreign pixels.
        // The x86 closure publishes owned snapshots for shell and browser views;
        // copy_image validates shape/stride/format while that Frame is still live.
        if !self.accepts_view(f.view_id) {
            return Err(());
        }
        let image = unsafe { aluminos_browser_services::copy_image(f) }.map_err(|error| {
            crate::browser_guest::native_failure(format_args!("frame-rejected view={} size={}x{} stride={} error={error:?} heap-used={} heap-capacity={}",f.view_id,f.width,f.height,f.stride,crate::HEAP.used_bytes(),crate::HEAP.capacity_bytes()));
        })?;
        if f.view_id != self.view_id || self.shell_view.is_some() {
            return self.present_image(f.view_id,image,submission);
        }
        self.desktop
            .set_content(self.window, image)
            .map_err(|_| ())?;
        self.native_content = false;
        self.scanout = None;
        self.render();
        Ok(true)
    }
}
pub(crate) fn error(e: &Error) -> u32 {
    match e {
        Error::Cancelled => 6,
        Error::Timeout => 3,
        Error::Network(aluminos_network::Error::DnsFailed | aluminos_network::Error::DnsTimeout) => 1,
        Error::Network(_) => 2,
        Error::Tls(aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))) => 5,
        Error::Tls(_) => 4,
        Error::Http(aluminos_http::Error::Incomplete) => 9,
        Error::InvalidRoute | Error::Http(aluminos_http::Error::Unsupported) => 7,
        _ => 8,
    }
}
