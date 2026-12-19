#[path="gpu_presentations.rs"]
mod gpu_presentations;
use alloc::{boxed::Box, collections::VecDeque, vec::Vec};
use aluminos_desktop::{Desktop, WindowId};
use aluminos_scene::Frame;
use aluminos_acpi::host::Host;

pub(crate) fn network_config(mut config: aluminos_network::Config) -> aluminos_network::Config {
    config.connect_timeout_ms = 0;
    config
}

/// Authenticated inputs, consumed once; this type itself does not authenticate.
pub struct Inputs {
    pub http: alloc::sync::Arc<crate::browser_http::Channel>,
    pub desktop: Desktop,
    pub output: Option<Frame>,
    pub display: Box<dyn aluminos_display::Display>,
    pub gpu:Option<crate::browser_gpu::Device>,
}
#[derive(Clone, Copy)]
struct Configure {generation:u64,applied:u64,bounds:aluminos_scene::Rect,pending:bool,reflow:bool,maximize:Option<bool>,fullscreen:Option<bool>}
struct StagedDocument {
    generation: u64,
    extent: (u32, u32),
    surface: aluminos_scene::Image,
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
    stopped: bool,
    pub desktop: Desktop,
    pub sdl_windows:crate::desktop_window::Windows,
    pub window_registry:aluminos_desktop::shell::Registry,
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
    header_requests: alloc::collections::BTreeMap<u64, u64>,
    staged_documents: alloc::collections::BTreeMap<u64, StagedDocument>,
    staged_headers: alloc::collections::BTreeMap<u64, StagedHeader>,
    pub decoration_views:alloc::collections::BTreeMap<u64,WindowId>,
    pub decoration_regions:alloc::collections::BTreeMap<u64,(u64,Vec<(u64,aluminos_scene::Rect)>)>,
    shell_last_proofs:alloc::collections::BTreeMap<u64,(u64,u64)>,
    shell_last_overlay_proof:Option<(u64,u64)>,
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
    pub fn new(i: Inputs) -> Result<Self,()> {
        let logical_output=i.display.info();
        let output_count=i.desktop.output_layout().outputs().len();
        let mut state=Self {
            http: i.http,
            stopped: false,
            desktop: i.desktop,
            window_registry:aluminos_desktop::shell::Registry::new(3),
            sdl_windows:Default::default(),
            shell_view:None,shell_revision:1,shell_viewport_revision:1,shell_presented_frame:0,shell_observed_frame:0,shell_observed_windows:Vec::new(),shell_observed_controls:Vec::new(),shell_observed_focus:0,shell_observed_output:(0,0),
            shell_observed_popups:Vec::new(),
            configures:alloc::collections::BTreeMap::new(),
            next_configure:0,
            header_requests: Default::default(),
            staged_documents: Default::default(),
            staged_headers: Default::default(),
            decoration_views:alloc::collections::BTreeMap::new(),
            decoration_regions:alloc::collections::BTreeMap::new(),
            shell_last_proofs:alloc::collections::BTreeMap::new(),
            shell_last_overlay_proof:None,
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
        };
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
    pub fn attach_shell(&mut self, view:u64) {
        assert!(self.shell_view.replace(view).is_none());
        self.shell_revision += 1;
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
            self.desktop.reset_pointer().map_err(|_|())?;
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
        self.output=Some(output);self.output_valid=false;self.output_damage.clear();
        // A newly presented output must attest its current retained pixels,
        // including recovery to an identical logical mode/hash.
        {self.shell_last_proofs.clear();self.shell_last_overlay_proof=None;}

        self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;
        self.shell_viewport_revision=self.shell_viewport_revision.checked_add(1).ok_or(())?;
        if self.display.cursor_plane() {self.display.move_cursor(None).map_err(|_|())?;}
        let title_height = self.desktop.title_height();
        crate::browser_guest::native_failure(format_args!("output-mode width={} height={}",info.width(),info.height()));
        self.render();
        let commands=viewports.into_iter().map(|(window,bounds)| {
                let generation={
                    let (_,view,_,_,_)=self.window_registry.live().find(|(_,_,w,_,_)|*w==window).expect("live output window");
                    self.next_configure=self.next_configure.checked_add(1).expect("configure identity");
                    self.configures.insert(view.0,Configure{generation:self.next_configure,applied:0,bounds,pending:true,reflow:true,maximize:None,fullscreen:None});
                    self.next_configure
                };
                crate::browser_input::Command::ViewResize{window,generation,width:bounds.width,height:bounds.height-title_height}
            }).collect();
        Ok(Some(commands))
    }
    pub fn advance_workspace_hover(&mut self, now: u64, seat: &mut crate::browser_input::Seat,
        pending: &mut VecDeque<crate::browser_input::Command>) -> Result<bool, ()> {
        if !self.desktop.update_workspace_hover(now).map_err(|_| ())? { return Ok(false); }
        self.shell_revision = self.shell_revision.checked_add(1).ok_or(())?;
        seat.focus_view(self.desktop.focused(), None, pending);
        Ok(true)
    }
    pub fn route_input(&mut self,seat:&mut crate::browser_input::Seat,events:&[aluminos_input::Event],pending:&mut VecDeque<crate::browser_input::Command>)->Result<bool,()> {

        let windows:Vec<_>=if self.shell_view.is_some() {
            self.window_registry.live().filter_map(|(app,view,window,_,closing)|
                (!closing).then(||self.desktop.bounds(window).map(|bounds|(app,view,window,bounds))).flatten()).collect()
        } else {Vec::new()};
        let popup_before=self.desktop.active_popup();
        let focus_before=self.desktop.focused();
        let switched=if self.shell_view.is_some() {
            seat.batch_registered(&mut self.desktop,&mut self.window_registry,None,events,pending)?
        } else {seat.batch(&mut self.desktop,None,events,pending)?;false};
        let mut moved = false;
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
                let body=self.desktop.content_bounds(window).ok_or(())?;
                let command=crate::browser_input::Command::ViewResize{window,generation,width:body.width,height:body.height};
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
        if self.display.cursor_plane() {
            self.display.move_cursor(self.desktop.pointer().map(|p| (p.x as u32,p.y as u32))).map_err(|_| ())?;
            if !moved && !focus_changed && !switched && !self.desktop.has_damage() {
                return Ok(false); // independent pointer plane; no changed visible pixels (PSR1 idle)
            }
        }
        Ok(moved || switched || focus_changed || crate::browser_input::shell_redraw(events))
    }
    pub fn render(&mut self) {
        if self.accelerated {self.gpu_dirty=true;return;}
        self.finish_output().expect("complete previous composition before rendering");
        if self.output_suspended {return;}
        if !self.output_valid {self.desktop.invalidate_all();}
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
    pub(crate) fn retire_http(&self) -> bool {
        self.http.drain();
        self.http.finished() && self.http.retired()
    }
    pub fn shutdown(&mut self) {
        self.stopped = true;
        self.http.shutdown();
    }

    pub fn output_info(&self)->aluminos_display::DisplayInfo {self.logical_output}
    pub fn output_suspended(&self)->bool {self.output_suspended}
    pub(crate) fn has_output_damage(&self)->bool {
        !self.output_suspended && !self.output_damage.is_empty()
    }
    pub fn window_for_view(&self,view:u64)->Option<WindowId> {
        self.window_registry.window(self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(view))?)
    }
    pub fn accepts_view(&self, view: u64) -> bool {
        if self.stopped {return false;}
        if self.desktop.popup_bounds(view).is_some() {return true;}
        if self.decoration_views.get(&view).is_some_and(|window|self.desktop.bounds(*window).is_some()) {return true;}
        self.window_for_view(view).is_some() || self.shell_view==Some(view)
    }
    fn snapshot_content(&mut self,window:WindowId,admit:&mut impl FnMut(usize)->Result<(),()>)->Result<(),()> {
        let bytes=self.desktop.content_snapshot_bytes(window).map_err(|_|())?;
        if bytes!=0 {admit(bytes)?;}
        self.desktop.snapshot_content(window).map_err(|_|())
    }
    pub fn present_output(&mut self,
        host: &crate::acpi_host::BootstrapHost) -> Result<(), ()> {
        if self.accelerated {self.gpu_dirty=true;return Ok(());}
        self.finish_output()?;
        if self.output_suspended {return Ok(());}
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
    pub(crate) fn queue_output(&mut self,
        host:&'static crate::acpi_host::BootstrapHost,signals:FrameSignals)->Result<(),()> {
        if self.accelerated {
            self.gpu_signals.publications.extend(signals.publications);
            self.gpu_signals.inputs.extend(signals.inputs);
            self.gpu_dirty=true;return Ok(());
        }
        if self.pending_output.is_some() {return Err(());}
        if self.output_suspended || self.output_damage.is_empty() {
            self.present_output(host)?;
            self.observe_shell_scanout(host.now_ns());
            signals.complete(host.now_ns(),false);return Ok(());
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
    pub(crate) fn window_publication(&mut self, window: aluminos_desktop::WindowId, chain: usize, receipt: u64) {
        self.window_publications.push((window, chain, receipt));
    }

    pub(crate) fn capture_gpu_frame(&mut self,host:&crate::acpi_host::BootstrapHost)->Result<Option<(usize,aluminos_scene::composition::Composition,Option<Frame>,u64,aluminos_scene::DamageRegion)>,()> {
        if self.output_suspended {return Ok(None);}
        // Keep initial damage and receipts until the shell supplies its first
        // layout and pixels. Owner probes exit without starting a shell.
        if self.shell_presented_frame == 0 {
            return Ok(None);
        }
        if self.gpu_dirty {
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
        if frame == 1 || controls != self.shell_observed_controls || popups != self.shell_observed_popups {
            if let Some((_,r))=controls.iter().find(|(target,_)| *target==1) {
                crate::application_runtime::log_line(format_args!("AluminOS: desktop-launcher x={} y={}",r.x+(r.width/2) as i32,r.y+(r.height/2) as i32));
            }
            crate::application_runtime::log_line(format_args!("AluminOS: desktop-presented frame={frame} width={} height={} popups={}",extent.0,extent.1,popups.len()));
        }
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
    /// Validate and retain a producer image, accumulating scene damage. The
    /// compositor may adopt several independent views before one render/scanout.
    fn apply_content_configure(&mut self,view:u64,capture:&crate::browser_owner::shell_frames::Capture)->Result<bool,()> {
        if capture.view!=view {return Err(());}
        self.apply_viewport_configure(view, capture.configure, capture.viewport)
    }

    fn apply_viewport_configure(&mut self, view: u64, generation: u64, viewport: (u32, u32)) -> Result<bool, ()> {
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
    fn publish_window_frame(&mut self, parent: u64) -> Result<bool, ()> {
        let window = self.window_for_view(parent).ok_or(())?;
        let configure = self.applied_configure(parent);
        let extent = {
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
            let image = self.staged_documents.get(&parent).ok_or(())?.surface.clone();
            self.desktop.set_configured_content(window, image, configure).map_err(|_| ())?;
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
        image: aluminos_scene::Image) -> Result<bool, ()> {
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

    pub fn adopt_image(&mut self, view: u64, image: aluminos_scene::Image,
        submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        if !self.accepts_view(view) { return Err(()); }
        let image=if let Some(capture)=&submission {
            if capture.view!=view {return Err(());}
            let (width,height)=capture.viewport;
            if width>image.width() || height>image.height() {return Ok(false);}
            image.region(0,0,width,height).map_err(|_|())?
        } else {image};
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
            crate::ux_trace::enter_frame(crate::ux_trace::revision());
            return Ok(true);
        }
        if self.shell_view.is_some() {
            let Some(capture)=submission else{return Ok(false);};
            if self.header_target(view).is_some() {
                return self.stage_document(view, &capture, image);
            }
            if !self.apply_content_configure(view,&capture)? {return Ok(false);}
        }
        let configure=self.applied_configure(view);
        self.desktop.set_configured_content(self.window_for_view(view).ok_or(())?,image,configure).map_err(|_| ())?;
        Ok(true)
    }
}
