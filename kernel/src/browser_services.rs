//! Owner-side HTTP admission/delivery and retained desktop state. Only BrowserOwner enters it,
//! under its real Host mask; no foreign callback or scheduler yield occurs here.
use crate::{browser_owner::BrowserOwner, net_device::NativeNet};
#[cfg(feature="test-browser-mesa")]
#[path="gpu_presentations.rs"]
mod gpu_presentations;
use alloc::{boxed::Box, collections::VecDeque, string::String, vec::Vec};
pub use aluminos_browser_services::Callbacks;
use aluminos_browser_services::{Completion, IdMap};
use aluminos_desktop::{Desktop, WindowId};
use aluminos_http::client::{Error, Event, Limits, Manager, RequestId, Route};
use aluminos_http::worker::{Destination, Work};
#[cfg(feature="test-browser-smp")]
type NativeId = aluminos_http::worker::Key;
#[cfg(not(feature="test-browser-smp"))]
type NativeId = RequestId;
#[derive(Clone,Copy,PartialEq,Eq)]
enum ResourceId{
    Remote(NativeId),
    #[cfg(feature="test-browser-shell")] Local(aluminos_derp::local::Key),
}
use aluminos_network::Network;
use aluminos_scene::Frame;
use aluminos_acpi::host::Host;
use aluminos_tls::{Runtime as EntropyRuntime, TimeSource};

/// The app ABI has cancellation but requests no OS application deadline.
/// Explicit service/probe callers can construct their own finite Limits.
pub(crate) const fn limits() -> Limits { Limits::unbounded() }
pub(crate) fn network_config(mut config: aluminos_network::Config) -> aluminos_network::Config {
    config.connect_timeout_ms = 0;
    config
}

/// Authenticated inputs, consumed once; this type itself does not authenticate.
pub struct Inputs {
    #[cfg(not(feature="test-browser-smp"))] pub network: Network,
    #[cfg(not(feature="test-browser-smp"))] pub device: NativeNet,
    #[cfg(feature="test-browser-smp")] pub http: alloc::sync::Arc<crate::browser_http::Channel>,
    pub route: Route,
    pub roots: Vec<Vec<u8>>,
    pub time: &'static dyn TimeSource,
    pub entropy: &'static EntropyRuntime,
    pub limits: Limits,
    pub desktop: Desktop,
    pub window: WindowId,
    pub view_id: u64,
    pub output: Option<Frame>,
    pub display: Box<dyn aluminos_display::Display>,
    #[cfg(feature="test-browser-mesa")] pub gpu:Option<crate::browser_gpu::Device>,
    pub callbacks: Callbacks,
}
pub(crate) enum ChromeHandoff { Close, Navigate(String), Forward(crate::browser_input::Command) }
#[cfg(feature="test-browser-shell")]
struct Configure {generation:u64,applied:u64,bounds:aluminos_scene::Rect,pending:bool,reflow:bool,fullscreen:Option<bool>}
#[cfg(not(feature="test-browser-smp"))]
struct StreamFlow { cpp: u64, native: RequestId, flow: aluminos_browser_services::flow::DeliveryFlow }
pub(crate) struct State {
    #[cfg(not(feature="test-browser-smp"))] manager: Manager,
    #[cfg(not(feature="test-browser-smp"))] device: NativeNet,
    #[cfg(feature="test-browser-smp")] http: alloc::sync::Arc<crate::browser_http::Channel>,
    route: Route,
    public_roots: Vec<Vec<u8>>,
    roots: Vec<Vec<u8>>,
    time: &'static dyn TimeSource,
    entropy: &'static EntropyRuntime,
    limits: Limits,
    mapping: IdMap<ResourceId>,
    #[cfg(not(feature="test-browser-smp"))] streams: Vec<StreamFlow>,
    #[cfg(feature="test-browser-shell")]
    local:Option<aluminos_derp_desktop::web_route::Route<aluminos_filesystem::resource::ResourceVolume>>,
    stopped: bool,
    pub desktop: Desktop,
    #[cfg(feature="test-browser-skia")] pub sdl_windows:crate::desktop_window::Windows,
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
    #[cfg(feature="test-browser-shell")]
    shell_observed_popups:Vec<(u64,aluminos_scene::Rect)>,
    shell_observed_controls:Vec<(u64,aluminos_scene::Rect)>,
    shell_observed_focus:u64,
    shell_observed_output:(u32,u32),
    #[cfg(feature="test-browser-shell")]
    configures:alloc::collections::BTreeMap<u64,Configure>,
    #[cfg(feature="test-browser-shell")]
    next_configure:u64,
    #[cfg(feature="test-browser-shell")] pub shell_browser_closes:Vec<(u64,aluminos_desktop::shell::CloseToken)>,
    #[cfg(feature="test-browser-shell")]
    pub decoration_views:alloc::collections::BTreeMap<u64,WindowId>,
    #[cfg(feature="test-browser-shell")]
    pub decoration_regions:alloc::collections::BTreeMap<u64,(u64,Vec<(u64,aluminos_scene::Rect)>)>,
    #[cfg(feature="test-browser-shell")] shell_last_proofs:alloc::collections::BTreeMap<u64,(u64,u64)>,
    #[cfg(feature="test-browser-shell")] shell_last_overlay_proof:Option<(u64,u64)>,
    native_content: bool,
    scanout: Option<aluminos_scene::Image>,
    scanout_source: Option<(usize, aluminos_scene::Rect)>,
    chrome_only: bool,
    chrome_epoch: u64,
    output: Option<Frame>,
    pending_output: Option<PendingOutput>,
    #[cfg(feature="test-browser-mesa")] gpu_dirty:bool,
    #[cfg(feature="test-browser-mesa")] gpu_frame:Vec<u64>,
    #[cfg(feature="test-browser-mesa")] gpu_verification_requested:bool,
    #[cfg(feature="test-browser-mesa")] gpu_pending:Vec<Option<(OutputLayout,u64)>>,
    #[cfg(feature="test-browser-mesa")] gpu_needed:Vec<aluminos_scene::damage_rows::DamageRows>,
    #[cfg(feature="test-browser-mesa")] gpu_next:usize,
    #[cfg(feature="test-browser-mesa")] gpu_revision:u64,
    #[cfg(feature="test-browser-mesa")] gpu_observed_revision:u64,
    #[cfg(feature="test-browser-mesa")] gpu_receipts:gpu_presentations::Queue<FrameSignals>,
    #[cfg(feature="test-browser-mesa")] gpu_signals:FrameSignals,
    output_valid: bool,
    accelerated:bool,
    logical_output:aluminos_display::DisplayInfo,
    output_suspended:bool,
    output_damage: Vec<aluminos_display::DamageRect>,
    pub display: Box<dyn aluminos_display::Display>,
    preedit: Option<Overlay>,
    pub chrome: crate::browser_chrome::Chrome,
    pub chrome_dirty: bool,
    pub handoff: Option<ChromeHandoff>,
    font: Option<aluminos_font::Font>,
}
#[path="frame_signals.rs"]
mod frame_signals;
pub(crate) use frame_signals::{FrameSignals,presented_input};
#[cfg(feature="test-browser-shell")]
struct OutputLayout {
    windows:Vec<(u64,aluminos_scene::Rect)>,popups:Vec<(u64,aluminos_scene::Rect)>,
    controls:Vec<(u64,aluminos_scene::Rect)>,focused:u64,extent:(u32,u32),
}
struct PendingOutput {
    image:aluminos_scene::Image,rectangles:usize,signals:FrameSignals,host:&'static crate::acpi_host::BootstrapHost,
    #[cfg(feature="test-browser-shell")] layout:OutputLayout,
}
struct Overlay {
    view:u64,viewport:aluminos_scene::Rect,
    x:i32,y:i32,size:u16,text:String,session:aluminos_browser_interaction::Session,
    width:u32,frame:aluminos_scene::Image,
}
impl State {
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn retire_configures(&mut self) {
        self.configures.retain(|view,_|self.desktop.popup_bounds(*view).is_some() || self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(*view)).is_some() || self.decoration_views.get(view).is_some_and(|w|self.desktop.bounds(*w).is_some()));
        self.decoration_views.retain(|_,window|self.desktop.bounds(*window).is_some());
        self.decoration_regions.retain(|view,_|self.decoration_views.contains_key(view));
    }
    #[cfg(feature="test-browser-shell")]
    pub fn request_shell_bounds(&mut self,id:u64,bounds:aluminos_scene::Rect,mut admit:impl FnMut(usize)->Result<(),()>)->Option<(WindowId,u64)> {
        let app=aluminos_desktop::shell::AppWindowId(id);
        let (_,view,window,_,_)=self.window_registry.live().find(|(a,_,_,_,closing)|*a==app && !closing)?;
        let old=self.desktop.bounds(window)?;
        if self.desktop.is_fullscreen(window) || self.configures.get(&view.0).is_some_and(|c|c.pending && c.fullscreen.is_some()) {return None;}
        if aluminos_desktop::shell::fit_window(&self.desktop,bounds).ok()?!=bounds {return None;}
        let pending=self.configures.get(&view.0).is_some_and(|c|c.pending);
        if (old.width,old.height)!=(bounds.width,bounds.height) || pending {
            if !pending {self.snapshot_content(window,&mut admit).ok()?;}
            let configure=self.configures.entry(view.0).or_insert(Configure{generation:0,applied:0,bounds:old,pending:false,reflow:false,fullscreen:None});
            self.next_configure=self.next_configure.checked_add(1)?;
            configure.generation=self.next_configure;
            configure.bounds=bounds;configure.pending=true;configure.reflow=false;configure.fullscreen=None;
            Some((window,configure.generation))
        } else {
            self.window_registry.set_bounds(&mut self.desktop,app,bounds).ok()?;
            self.shell_revision=self.shell_revision.checked_add(1)?;
            Some((window,0))
        }
    }
    #[cfg(feature="test-browser-shell")]
    pub fn configured_fullscreen(&self,view:u64)->bool {
        self.configures.get(&view).and_then(|c|c.fullscreen)
            .unwrap_or_else(||self.window_for_view(view).is_some_and(|w|self.desktop.is_fullscreen(w)))
    }
    #[cfg(feature="test-browser-shell")]
    pub fn request_fullscreen(&mut self,view:u64,enabled:bool,mut admit:impl FnMut(usize)->Result<(),()>)->Option<(WindowId,u64,u32,u32)> {
        let (_,_,window,_,_)=self.window_registry.live().find(|(_,v,_,_,closing)|v.0==view && !closing)?;
        let bounds=self.desktop.fullscreen_bounds(window,enabled)?;
        let pending=self.configures.get(&view).is_some_and(|c|c.pending);
        if !pending && self.desktop.is_fullscreen(window)==enabled {return Some((window,0,bounds.width,bounds.height-if enabled{0}else{36}));}
        let generation=self.next_configure.checked_add(1)?;
        if !pending {self.snapshot_content(window,&mut admit).ok()?;}
        let applied=self.applied_configure(view);
        self.configures.insert(view,Configure{generation,applied,bounds,pending:true,reflow:false,fullscreen:Some(enabled)});
        self.next_configure=generation;
        Some((window,generation,bounds.width,bounds.height-if enabled{0}else{36}))
    }
    #[cfg(feature="test-browser-shell")]
    pub fn configure_applied(&mut self,view:u64,generation:u64) {
        if let Some(configure)=self.configures.get_mut(&view) {configure.applied=generation;}
    }
    #[cfg(feature="test-browser-shell")]
    pub fn decoration_configured(&mut self,view:u64,width:u32,height:u32)->Result<bool,()> {
        if !self.decoration_views.contains_key(&view) {return Err(());}
        if self.configures.get(&view).is_some_and(|c|(c.bounds.width,c.bounds.height)==(width,height)) {return Ok(false);}
        self.next_configure=self.next_configure.checked_add(1).ok_or(())?;
        let generation=self.next_configure;
        self.configures.insert(view,Configure{generation,applied:generation,bounds:aluminos_scene::Rect{x:0,y:0,width,height},pending:false,reflow:false,fullscreen:None});
        Ok(true)
    }
    #[cfg(feature="test-browser-shell")]
    pub fn applied_configure(&self,view:u64)->u64 {if let Some(g)=self.desktop.popup_configure(view) {return g;}self.configures.get(&view).map_or(0,|c|c.applied)}
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn http_channel(&self)->alloc::sync::Arc<crate::browser_http::Channel>{self.http.clone()}
    #[cfg(feature="test-smp-http-stress")]
    pub(crate) fn probe_http_retirement(&self) -> (usize, usize, bool, bool) {
        self.http.probe_retirement()
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn initial_viewport(&self)->Result<(u32,u32),()> {
        let bounds=self.desktop.bounds(self.window).ok_or(())?;
        Ok((bounds.width,bounds.height.checked_sub(36).filter(|height|*height!=0).ok_or(())?))
    }
    pub fn new(i: Inputs) -> Result<Self,()> {
        let logical_output=i.display.info();
        #[cfg(feature="test-browser-mesa")] let output_count=i.desktop.output_layout().outputs().len();
        let mut state=Self {
            #[cfg(not(feature="test-browser-smp"))] manager: Manager::new(i.network),
            #[cfg(not(feature="test-browser-smp"))] device: i.device,
            #[cfg(feature="test-browser-smp")] http: i.http,
            route: i.route,
            public_roots: aluminos_tls::public_roots().map_err(|_|())?,
            roots: i.roots,
            time: i.time,
            entropy: i.entropy,
            limits: i.limits,
            mapping: IdMap::default(),
            #[cfg(not(feature="test-browser-smp"))] streams: Vec::new(),
            #[cfg(feature="test-browser-shell")] local:None,
            stopped: false,
            desktop: i.desktop,
            window_registry:aluminos_desktop::shell::Registry::new(3),
            window: i.window,
            view_id: i.view_id,
            #[cfg(feature="test-browser-skia")] sdl_windows:Default::default(),
            shell_view:None,shell_revision:1,shell_viewport_revision:1,shell_presented_frame:0,shell_observed_frame:0,shell_observed_windows:Vec::new(),shell_observed_controls:Vec::new(),shell_observed_focus:0,shell_observed_output:(0,0),
            #[cfg(feature="test-browser-shell")] shell_observed_popups:Vec::new(),
            #[cfg(feature="test-browser-shell")]
            configures:alloc::collections::BTreeMap::new(),
            #[cfg(feature="test-browser-shell")]
            next_configure:0,
            #[cfg(feature="test-browser-shell")] shell_browser_closes:Vec::new(),
            #[cfg(feature="test-browser-shell")] decoration_views:alloc::collections::BTreeMap::new(),
            #[cfg(feature="test-browser-shell")] decoration_regions:alloc::collections::BTreeMap::new(),
            #[cfg(feature="test-browser-shell")] shell_last_proofs:alloc::collections::BTreeMap::new(),
            #[cfg(feature="test-browser-shell")] shell_last_overlay_proof:None,
            native_content: false,
            scanout: None,
            scanout_source: None,
            chrome_only: false,
            chrome_epoch: 1,
            accelerated:i.output.is_none(),output:i.output,
            pending_output:None,
            #[cfg(feature="test-browser-mesa")] gpu_dirty:true,
            #[cfg(feature="test-browser-mesa")] gpu_frame:alloc::vec![0;output_count],
            #[cfg(feature="test-browser-mesa")] gpu_verification_requested:false,
            #[cfg(feature="test-browser-mesa")] gpu_pending:(0..output_count).map(|_|None).collect(),
            #[cfg(feature="test-browser-mesa")] gpu_needed:alloc::vec![aluminos_scene::damage_rows::DamageRows::Full;output_count],
            #[cfg(feature="test-browser-mesa")] gpu_next:0,
            #[cfg(feature="test-browser-mesa")] gpu_revision:0,
            #[cfg(feature="test-browser-mesa")] gpu_observed_revision:0,
            #[cfg(feature="test-browser-mesa")] gpu_receipts:gpu_presentations::Queue::new(output_count),
            #[cfg(feature="test-browser-mesa")] gpu_signals:FrameSignals {publications:Vec::new(),inputs:Vec::new()},
            output_valid: false,logical_output,output_suspended:false,
            output_damage: Vec::new(),
            display: i.display,
            preedit:None, font:Some(aluminos_font::Font::embedded().map_err(|_|())?),
            chrome:crate::browser_chrome::Chrome::new(crate::browser_guest::initial_url()),chrome_dirty:false,handoff:None,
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
        state.refresh_chrome()?;Ok(state)
    }
    #[cfg(feature="test-browser-shell")]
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
        Ok(crate::browser_input::Command::Resize{width:b.width,height:b.height-36})
    }
    pub fn refresh_chrome(&mut self)->Result<(),()> {
        if self.shell_view.is_some() {self.chrome_dirty=false;return Ok(());}
        let width=self.desktop.bounds(self.window).ok_or(())?.width.saturating_sub(96).max(1);
        let frame=self.chrome.frame(self.font.as_ref().ok_or(())?,width)?;
        self.desktop.set_title_content(self.window,frame.freeze().map_err(|_|())?).map_err(|_|())?;
        self.chrome_epoch=self.chrome_epoch.checked_add(1).ok_or(())?;
        self.chrome_dirty=false;Ok(())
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
        #[cfg(feature="test-browser-shell")]
        {self.shell_last_proofs.clear();self.shell_last_overlay_proof=None;}

        self.preedit=None;self.refresh_chrome()?;
        self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;
        self.shell_viewport_revision=self.shell_viewport_revision.checked_add(1).ok_or(())?;
        if self.display.cursor_plane() {self.display.move_cursor(None).map_err(|_|())?;}
        let bounds=self.desktop.bounds(self.window).ok_or(())?;
        crate::browser_guest::native_failure(format_args!("output-mode width={} height={} viewport={}x{}",info.width(),info.height(),bounds.width,bounds.height-36));
        self.render();
        let commands=if self.shell_view.is_some() {
            viewports.into_iter().map(|(window,bounds)| {
                #[cfg(feature="test-browser-shell")]
                let generation={
                    let (_,view,_,_,_)=self.window_registry.live().find(|(_,_,w,_,_)|*w==window).expect("live output window");
                    self.next_configure=self.next_configure.checked_add(1).expect("configure identity");
                    self.configures.insert(view.0,Configure{generation:self.next_configure,applied:0,bounds,pending:true,reflow:true,fullscreen:None});
                    self.next_configure
                };
                #[cfg(not(feature="test-browser-shell"))]
                let generation=0;
                crate::browser_input::Command::ViewResize{window,generation,width:bounds.width,height:bounds.height-36}
            }).collect()
        } else {alloc::vec![crate::browser_input::Command::Resize{width:bounds.width,height:bounds.height-36}]};
        Ok(Some(commands))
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
        #[cfg(feature="test-browser-shell")]
        for (app,view,window,old) in windows {
            let Some(bounds)=self.desktop.bounds(window) else{continue;};
            if old==bounds {continue;}
            moved=true;
            self.window_registry.set_bounds(&mut self.desktop,app,bounds).map_err(|_|())?;
            if (old.width,old.height)!=(bounds.width,bounds.height) {
                self.next_configure=self.next_configure.checked_add(1).ok_or(())?;
                let generation=self.next_configure;
                let applied=self.applied_configure(view.0);
                self.configures.insert(view.0,Configure{generation,applied,bounds,pending:true,reflow:false,fullscreen:None});
                let command=crate::browser_input::Command::ViewResize{window,generation,width:bounds.width,height:bounds.height-36};
                if pending.len()>1 && matches!(pending.back(),Some(crate::browser_input::Command::ViewResize{window:w,..}) if *w==window) {
                    *pending.back_mut().unwrap()=command;
                } else {pending.push_back(command);}
            }
        }
        #[cfg(not(feature="test-browser-shell"))]
        let _=windows;
        let focus_changed=focus_before!=self.desktop.focused();
        let switched=switched || popup_before!=self.desktop.active_popup();
        if moved || focus_changed || switched {self.shell_revision=self.shell_revision.checked_add(1).ok_or(())?;}
        if moved || focus_changed || switched {self.invalidate_preedit();self.preedit=None;self.refresh_chrome()?;}
        if self.display.cursor_plane() {
            self.display.move_cursor(self.desktop.pointer().map(|p| (p.x as u32,p.y as u32))).map_err(|_| ())?;
            if !moved && !focus_changed && !switched && self.desktop.direct_body(self.window).is_some() {
                return Ok(false); // independent pointer plane; no changed shell pixels
            }
        }
        Ok(switched || focus_changed || crate::browser_input::shell_redraw(events))
    }
    pub fn clear_preedit(&mut self)->bool {
        self.invalidate_preedit();
        let changed=self.preedit.take().is_some();if changed {self.render();}changed
    }
    fn preedit_viewport(&self,view:u64)->Option<(aluminos_scene::Rect,Option<WindowId>)> {
        #[cfg(feature="test-browser-shell")]
        if let Some(bounds)=self.desktop.popup_bounds(view) {return Some((bounds,None));}
        #[cfg(feature="test-browser-shell")]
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
        #[cfg(feature="test-browser-mesa")]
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
        #[cfg(feature="test-browser-shell")]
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
        unsafe { self.start_inner(owner, request, now, false) }
    }
    pub unsafe fn start_streamed(&mut self, owner: &BrowserOwner, request: &aluminos_browser_services::Request, now: u64) -> u32 {
        #[cfg(feature="test-browser-smp")]
        { unsafe { self.start_inner(owner, request, now, true) } }
        #[cfg(not(feature="test-browser-smp"))]
        {
            if self.streams.try_reserve(1).is_err() { return 8; }
            let result = unsafe { self.start_inner(owner, request, now, true) };
            if result != 0 { return result; }
            let Some(ResourceId::Remote(native)) = self.mapping.native(request.id) else { owner.die(); };
            // v2 carries no network-isolation key. It must not share TLS tickets
            // with another site's requests through the legacy manager cache.
            assert!(self.manager.disable_session_resumption(native));
            assert!(self.manager.set_response_paused(native, true));
            self.streams.push(StreamFlow { cpp: request.id, native, flow: aluminos_browser_services::flow::DeliveryFlow::initially_paused() });
            0
        }
    }
    pub fn pause_response(&mut self, cpp: u64, paused: bool) -> u32 {
        #[cfg(feature="test-browser-smp")]
        {
            let Some(ResourceId::Remote(native)) = self.mapping.native(cpp) else { return 6; };
            if self.http.pause_response(native, paused) { 0 } else { 6 }
        }
        #[cfg(not(feature="test-browser-smp"))]
        {
            let Some(stream) = self.streams.iter_mut().find(|s| s.cpp == cpp) else { return 6; };
            stream.flow.set_paused(paused);
            self.manager.set_response_paused(stream.native, stream.flow.blocks_reads());
            0
        }
    }
    fn stream_body_retired(&mut self, cpp: u64) {
        #[cfg(feature="test-browser-smp")]
        { let _ = cpp; unreachable!("streamed response is unsupported on this backend"); }
        #[cfg(not(feature="test-browser-smp"))]
        {
            let index = self.streams.iter().position(|s| s.cpp == cpp).expect("owned HTTP body flow");
            let stream = &mut self.streams[index];
            stream.flow.release_body().expect("owned HTTP body retirement");
            if stream.flow.retired() { self.streams.remove(index); }
            else { self.manager.set_response_paused(stream.native, stream.flow.blocks_reads()); }
        }
    }
    unsafe fn start_inner(
        &mut self,
        owner: &BrowserOwner,
        r: &aluminos_browser_services::Request,
        now: u64,
        streamed: bool,
    ) -> u32 {
        let _ = streamed;
        if self.stopped{return 7;}
        if let Err(error)=self.mapping.admit(r.id){return error as u32;}
        let (origin, request) = match unsafe { aluminos_browser_services::copy_request_with_origin(r) } {
            Ok(r) => r,
            Err(e) => return e as u32,
        };
        #[cfg(feature="test-browser-shell")]
        if origin.server_name==aluminos_derp_desktop::web_route::HOST&&origin.port==443 {
            if streamed { return 7; } // Local routes need their own pull/credit adapter.
            if let Some(generation)=crate::derp_native::local_generation(){
                if let Some(local)=self.local.as_mut().filter(|local|local.generation()==Some(generation)){
                    return match crate::derp_native::try_with_local_windows(generation,|windows|local.start_with_windows(generation,&request,windows)){
                        Ok(Ok(key))=>{
                            self.mapping.insert(r.id,ResourceId::Local(key)).unwrap_or_else(|_|owner.die());
                            #[cfg(not(feature="test-browser-smp"))]
                            if crate::browser_diagnostics::verbose_diagnostics(){
                                crate::browser_guest::native_failure(format_args!("derp-local admission cpp={} generation={} method={} path={} key={key:?}",r.id,generation.0,core::str::from_utf8(&request.method).unwrap_or("<non-utf8>"),core::str::from_utf8(&request.path).unwrap_or("<non-utf8>")));
                            }
                            0
                        },
                        Ok(Err(_))|Err(_)=>8,
                    };
                }else{return 7;}
            }
        }
        #[cfg(all(feature="test-browser-shell",not(feature="test-browser-smp")))]
        let trace_admission=request.path.starts_with(b"/api/files?") || request.path==b"/api/events/stream";
        #[cfg(all(feature="test-browser-shell",not(feature="test-browser-smp")))]
        if trace_admission {
            crate::browser_guest::native_failure(format_args!("https-admission cpp={} path={} accepted-before={}",r.id,core::str::from_utf8(&request.path).unwrap_or("<non-utf8>"),self.manager.active()));
        }
        let (destination, fixture) = crate::browser_route::destination(origin, &self.route);
        let roots = if fixture { &self.roots } else { &self.public_roots };
        let result = self.begin(destination, request, roots.clone(), now, streamed);
        match result {
            Ok(native) => {
                #[cfg(all(feature="test-browser-shell",not(feature="test-browser-smp")))]
                if trace_admission {
                    crate::browser_guest::native_failure(format_args!("https-admission cpp={} native={} accepted-after={}",r.id,native.get(),self.manager.active()));
                }
                self.mapping
                    .insert(r.id, ResourceId::Remote(native))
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
        roots: Vec<Vec<u8>>, now: u64, streamed: bool) -> Result<NativeId, Error> {
        #[cfg(feature="test-browser-smp")]
        { let _ = now; let work = Work { destination, request, roots, limits: self.limits };
          if streamed { self.http.submit_streamed(work) } else { self.http.submit(work) } }
        #[cfg(not(feature="test-browser-smp"))]
        { let _ = streamed; crate::browser_http_admission::start(&mut self.manager,destination,request,roots,self.time,self.entropy,self.limits,now) }
    }
    #[cfg(feature="test-browser-smp")]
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
            let (cpp, total) = self.mapping.account_response(ResourceId::Remote(completion.key), bytes, terminal).unwrap_or_else(|| owner.die());
            tasks.push(crate::browser_http::capture(owner, self.http.clone(), cpp, total, delivery));
        }
        tasks
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn retire_http(&mut self, owner: &'static BrowserOwner) -> bool {
        // Caller proved executor quit and no active/queued captures. Never call
        // foreign dependencies here; they may already have been dismantled.
        while let Some(delivery) = self.http.take() {
            let completion = delivery.completion();
            let terminal = matches!(completion.output, aluminos_http::worker::Output::Terminal(_));
            self.mapping.cpp(ResourceId::Remote(completion.key), terminal).unwrap_or_else(|| owner.die());
            self.http.acknowledge(delivery);
        }
        #[cfg(feature="test-browser-shell")]
        if !self.retire_local(owner){return false;}
        self.http.finished() && self.http.retired() && self.mapping.is_empty()
    }
    #[cfg(not(feature="test-browser-smp"))]
    fn transfer(
        &mut self,
        owner: &'static BrowserOwner,
        events: Vec<Event>,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        let mut tasks = Vec::new();
        for event in events {
            let native = match &event {
                Event::Retrying {id,error} => {
                    let cpp=self.mapping.cpp(ResourceId::Remote(*id),false).unwrap_or_else(||owner.die());
                    crate::browser_guest::native_failure(format_args!("https request={cpp} retry=1 previous={error:?} original-budget=retained"));
                    continue;
                }
                Event::TlsFailure {id,error} => {
                    let cpp=self.mapping.cpp(ResourceId::Remote(*id),false).unwrap_or_else(||owner.die());
                    crate::browser_guest::native_failure(format_args!("https request={cpp} terminal-tls={error:?} authenticated-http-framing=complete"));
                    continue;
                }
                Event::Headers { id, .. } | Event::Body { id, .. } | Event::Finish { id, .. } => {
                    *id
                }
            };
            let bytes = match &event { Event::Body { bytes, .. } => bytes.len(), _ => 0 };
            let (cpp, total) = self.mapping.account_response(ResourceId::Remote(native), bytes, matches!(event, Event::Finish { .. }))
                .unwrap_or_else(|| owner.die());
            if let Event::Finish {result:Err(ref e),..} = event {
                crate::browser_guest::native_failure(format_args!("https request={cpp} error={e:?}"));
            }
            let completion = match event {
                Event::TlsFailure {..} | Event::Retrying {..} => continue,
                Event::Headers {
                    status, headers, ..
                } => Completion::headers(cpp, u32::from(status), headers),
                Event::Body { bytes, .. } => Completion::Body { cpp, bytes },
                Event::Finish { result, .. } => Completion::Finish {
                    cpp,
                    error: result.as_ref().err().map_or(0, error),
                },
            };
            let mut body_flow = None;
            if let Some(index) = self.streams.iter().position(|s| s.cpp == cpp) {
                let stream = &mut self.streams[index];
                if matches!(&completion, Completion::Body { .. }) {
                    stream.flow.retain_body().expect("live HTTP body flow");
                    self.manager.set_response_paused(stream.native, true);
                    body_flow = Some(cpp);
                } else if matches!(&completion, Completion::Finish { .. }) {
                    stream.flow.finish();
                    if stream.flow.retired() { self.streams.remove(index); }
                }
            }
            let capture = Box::new(Delivery { owner, completion, body_flow, total });
            tasks.push(aluminos_browser_runtime::BrowserTask {
                capture: Box::into_raw(capture).cast(),
                run: Some(Delivery::run),
                destroy: Some(Delivery::destroy),
            });
        }
        tasks
    }
    pub fn poll(
        &mut self,
        owner: &'static BrowserOwner,
        now: u64,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        #[cfg(feature="test-browser-shell")] self.poll_local(owner);
        #[cfg(not(feature="test-browser-smp"))]
        { let events = self.manager.poll(&mut self.device, now); self.transfer(owner, events) }
        #[cfg(feature="test-browser-smp")]
        { let _ = (owner, now); Vec::new() }
    }
    pub fn cancel(
        &mut self,
        owner: &'static BrowserOwner,
        cpp: u64,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        let Some(native) = self.mapping.native(cpp) else {
            return Vec::new();
        };
        #[cfg(feature="test-browser-shell")]
        if let ResourceId::Local(key)=native{
            if let Some(local)=self.local.as_mut(){local.cancel(key);}self.poll_local(owner);return Vec::new();
        }
        let ResourceId::Remote(native)=native else{unreachable!()};
        #[cfg(not(feature="test-browser-smp"))]
        { let event = self.manager.cancel(native).unwrap_or_else(|| owner.die()); self.transfer(owner, alloc::vec![event]) }
        #[cfg(feature="test-browser-smp")]
        { let _ = owner; self.http.cancel(native); Vec::new() }
    }
    pub fn shutdown(
        &mut self,
        owner: &'static BrowserOwner,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        self.stopped = true;
        #[cfg(feature="test-browser-shell")]
        {
            if let Some(local)=self.local.as_mut(){if let Some(generation)=local.generation(){local.stop(generation);}}
            self.poll_local(owner);
        }
        #[cfg(not(feature="test-browser-smp"))]
        { let events = self.manager.shutdown(); self.transfer(owner, events) }
        #[cfg(feature="test-browser-smp")]
        { let _ = owner; self.http.shutdown(); Vec::new() }
    }
    pub fn surface_layout(&self, view:u64, width: u32, height: u32) -> Option<crate::native_surfaces::Layout> {
        if self.shell_view.is_some() {return None;}
        let bounds = self.desktop.bounds(self.window_for_view(view)?)?;
        if bounds.x < 0 || bounds.y < 0 || width < bounds.width || height < bounds.height.checked_sub(36)? { return None; }
        let x = bounds.x as u32;
        let y = (bounds.y as u32).checked_add(36)?;
        let info = self.output_info();
        if x.checked_add(bounds.width)? > info.width() || (bounds.y as u32).checked_add(bounds.height)? > info.height() { return None; }
        Some(crate::native_surfaces::Layout { width: info.width().max(x.checked_add(width)?),
            height: info.height().max(y.checked_add(height)?.checked_add(u32::from(x != 0))?), x, y })
    }
    pub fn browser_window(&self)->WindowId {self.window}
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn install_local(&mut self,route:aluminos_derp_desktop::web_route::Route<aluminos_filesystem::resource::ResourceVolume>)->Result<(),aluminos_derp_desktop::web_route::Route<aluminos_filesystem::resource::ResourceVolume>>{
        if self.stopped||self.local.is_some(){return Err(route);}self.local=Some(route);Ok(())
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_available(&self)->bool{!self.stopped&&self.local.is_some()}
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_activate(&mut self,generation:aluminos_derp::connection::ConnectionGeneration)->Result<(),aluminos_derp_desktop::web_route::Error>{
        self.local.as_mut().ok_or(aluminos_derp_desktop::web_route::Error::Unavailable)?.activate(generation)
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_launch_revision(&mut self,generation:aluminos_derp::connection::ConnectionGeneration,target:&aluminos_derp::Target)->Result<u64,aluminos_derp::Error>{
        use aluminos_derp::{Error,native_backend::BackendError};
        let local=self.local.as_mut().filter(|local|!self.stopped&&local.generation()==Some(generation)).ok_or(Error::State)?;
        let library=local.library();let resolved=library.resolve(&target.path,target.reader).map_err(|error|match error{BackendError::Capacity=>Error::Capacity,_=>Error::State})?;
        if &resolved!=target{return Err(Error::State);}Ok(library.revision())
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_launch_current(&self,generation:aluminos_derp::connection::ConnectionGeneration,revision:u64)->bool{
        !self.stopped&&self.local.as_ref().is_some_and(|local|local.generation()==Some(generation)&&local.library_revision()==revision)
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_stop(&mut self,generation:aluminos_derp::connection::ConnectionGeneration){if let Some(local)=self.local.as_mut(){local.stop(generation);}}
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_retired(&self,generation:aluminos_derp::connection::ConnectionGeneration)->bool{self.local.as_ref().is_none_or(|local|local.retired(generation))}
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_decision(&self,delivery:&aluminos_derp::local::Delivery)->aluminos_derp::local::Decision{
        self.local.as_ref().map_or(aluminos_derp::local::Decision::Skip,|local|local.decision(delivery))
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn local_complete(&mut self,delivery:aluminos_derp::local::Delivery){
        self.local.as_mut().expect("retained local route").complete(delivery).unwrap_or_else(|_|panic!("local delivery identity"));
    }
    #[cfg(feature="test-browser-shell")]
    fn poll_local(&mut self,owner:&'static BrowserOwner){
        loop{
            let delivery=match self.local.as_mut().and_then(|local|{
                let result=match local.generation(){
                    Some(generation)=>match crate::derp_native::try_with_local_windows(generation,|windows|local.take_with_windows(windows)){Ok(result)=>result,Err(_)=>local.take_without_mutations()},
                    None=>local.take_without_mutations(),
                };result.ok().flatten()
            }){Some(delivery)=>delivery,None=>break};
            let key=ResourceId::Local(delivery.key());let terminal=matches!(delivery.output(),aluminos_derp::local::Output::Finish);
            let cpp=self.mapping.cpp(key,false).unwrap_or_else(||owner.die());
            let task=match crate::derp_local::task(owner,cpp,delivery){Ok(task)=>task,Err(delivery)=>{self.local.as_mut().unwrap().return_delivery(delivery).unwrap_or_else(|_|owner.die());break;}};
            // SAFETY: authentic owner-local capture, immutable native payload;
            // try_enqueue never runs callbacks/destructors inline. Rejection
            // retains the exact event for another existing owner poll.
            match unsafe{owner.try_enqueue(task)}{
                Ok(())=>{if terminal{self.mapping.cpp(key,true).unwrap_or_else(||owner.die());}},
                Err(task)=>{let delivery=unsafe{crate::derp_local::reclaim(task)};self.local.as_mut().unwrap().return_delivery(delivery).unwrap_or_else(|_|owner.die());break;}
            }
        }
    }
    #[cfg(all(feature="test-browser-shell",feature="test-browser-smp"))]
    fn retire_local(&mut self,owner:&'static BrowserOwner)->bool{
        // Existing caller proved executor quit and all captures destroyed.
        while let Some(delivery)=self.local.as_mut().and_then(|local|local.take_without_mutations().ok().flatten()){
            let key=ResourceId::Local(delivery.key());let terminal=matches!(delivery.output(),aluminos_derp::local::Output::Finish);
            self.mapping.cpp(key,terminal).unwrap_or_else(||owner.die());
            self.local.as_mut().unwrap().complete(delivery).unwrap_or_else(|_|owner.die());
        }
        self.local.as_ref().is_none_or(|local|local.active()==0)
    }
    pub fn output_info(&self)->aluminos_display::DisplayInfo {self.logical_output}
    pub fn output_suspended(&self)->bool {self.output_suspended}
    pub fn window_for_view(&self,view:u64)->Option<WindowId> {
        self.window_registry.window(self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(view))?)
    }
    pub fn is_shell_view(&self,view:u64)->bool{view!=0 && !self.stopped && self.shell_view==Some(view)}
    pub fn accepts_view(&self, view: u64) -> bool {
        if self.stopped {return false;}
        #[cfg(feature="test-browser-shell")]
        if self.desktop.popup_bounds(view).is_some() {return true;}
        #[cfg(feature="test-browser-shell")]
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
        #[cfg(feature="test-browser-shell")]
        if self.decoration_views.contains_key(&view) || self.desktop.popup_bounds(view).is_some() {return Ok(());}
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
        let result = self.display.present_image(whole.clone(), &damage).map_err(|_| ())?;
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
        #[cfg(feature="test-browser-mesa")]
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
            #[cfg(feature="test-browser-shell")]
            {
                self.observe_shell_scanout(host.now_ns());
            }
            Ok(())
        }
    }
    /// A single bounded device observation; no State borrow survives the tick.
    pub(crate) fn poll_pending_output(&mut self)->Result<bool,()> {
        #[cfg(feature="test-browser-mesa")]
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
        #[cfg(feature="test-browser-shell")]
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
        #[cfg(feature="test-browser-mesa")]
        if self.accelerated {
            self.gpu_signals.publications.extend(signals.publications);
            self.gpu_signals.inputs.extend(signals.inputs);
            self.gpu_dirty=true;return Ok(());
        }
        if self.pending_output.is_some() {return Err(());}
        if self.chrome_only || self.output_suspended || self.output_damage.is_empty() {
            self.present_output(registry,host)?;
            #[cfg(feature="test-browser-shell")]
            self.observe_shell_scanout(host.now_ns());
            signals.complete(host.now_ns(),self.chrome_only && !self.output_suspended);return Ok(());
        }
        let image=self.output.take().ok_or(())?.freeze().map_err(|_|())?;
        #[cfg(feature="test-browser-shell")]
        let layout=self.output_layout();
        let progress=self.display.begin_present(image.clone(),&self.output_damage).map_err(|_|())?;
        let rectangles=self.output_damage.len();
        self.output_damage.clear();
        self.pending_output=Some(PendingOutput {image,rectangles,signals,host,#[cfg(feature="test-browser-shell")] layout});
        if let aluminos_display::PresentProgress::Complete(result)=progress {self.complete_output(result)?;}
        Ok(())
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn gpu_publication(&mut self,view:u64,revision:u64) {
        self.gpu_signals.publications.push((view,revision));self.gpu_dirty=true;
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn capture_gpu_frame(&mut self,host:&crate::acpi_host::BootstrapHost)->Result<Option<(usize,aluminos_scene::composition::Composition,Option<Frame>,u64,aluminos_scene::damage_rows::DamageRows)>,()> {
        if self.output_suspended {return Ok(None);}
        if self.gpu_dirty {
            self.refresh_preedit_scene()?;
            let (_,damage)=self.desktop.compose_pending::<_,aluminos_scene::Error>(|_,_|Ok(())).map_err(|_|())?;
            let mut outputs=Vec::new();
            for index in 0..self.gpu_needed.len() {
                use aluminos_scene::damage_rows::DamageRows;
                let viewport = self.desktop.output_layout().outputs()[index];
                let mut rows = DamageRows::Clean;
                for &rect in &damage { rows.include(DamageRows::clipped(viewport, rect)); }
                if rows != DamageRows::Clean {
                    self.gpu_needed[index].include(rows);
                    outputs.push((index,self.gpu_frame[index].checked_add(1).ok_or(())?));
                }
            }
            self.gpu_revision=self.gpu_revision.checked_add(1).ok_or(())?;
            let signals=core::mem::replace(&mut self.gpu_signals,FrameSignals {publications:Vec::new(),inputs:Vec::new()});
            if !signals.publications.is_empty() || !signals.inputs.is_empty() {self.gpu_receipts.push(outputs,signals)?;}
            self.gpu_dirty=false;
            self.complete_gpu_receipts(host.now_ns());
        }
        let count=self.gpu_pending.len();
        let Some(index)=(0..count).map(|n|(self.gpu_next+n)%count).find(|&i|self.gpu_needed[i]!=aluminos_scene::damage_rows::DamageRows::Clean && self.gpu_pending[i].is_none()) else{return Ok(None);};
        let viewport=self.desktop.output_layout().outputs()[index];
        let verify=index==0 && self.shell_presented_frame!=0 && !self.gpu_verification_requested && !cfg!(feature="test-browser-skia");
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
        let frame = scene.capture_viewport(viewport).map_err(|_| ())?;
        self.gpu_verification_requested|=expected.is_some();
        self.gpu_pending[index]=Some((self.output_layout(),self.gpu_revision));let rows=core::mem::replace(&mut self.gpu_needed[index],aluminos_scene::damage_rows::DamageRows::Clean);self.gpu_next=(index+1)%count;
        Ok(Some((index,frame,expected,self.gpu_frame[index],rows)))
    }
    #[cfg(feature="test-browser-mesa")]
    pub(crate) fn complete_gpu_frame(&mut self,index:usize,ns:u64)->Result<(),()> {
        let (layout,revision)=self.gpu_pending.get_mut(index).ok_or(())?.take().ok_or(())?;
        if revision>=self.gpu_observed_revision {
            crate::ux_trace::record(ns,58,index as u64,self.gpu_frame[index],revision);
            self.observe_output_layout(ns,layout);self.gpu_observed_revision=revision;
        }
        self.gpu_receipts.complete(index,self.gpu_frame[index])?;
        self.complete_gpu_receipts(ns);Ok(())
    }
    #[cfg(feature="test-browser-mesa")]
    fn complete_gpu_receipts(&mut self,ns:u64) {
        while let Some(receipt)=self.gpu_receipts.take_ready() {receipt.value.complete_outputs(ns,&receipt.outputs);}
    }
    #[cfg(feature="test-browser-shell")]
    fn output_layout(&self)->OutputLayout {
        let live=|window|self.window_registry.live().find(|(_,_,w,_,_)|*w==window).map(|(_,v,_,_,_)|v.0);
        OutputLayout {
            windows:self.desktop.input_window_ids().filter_map(|w|Some((live(w)?,self.desktop.input_bounds(w)?))).collect(),
            popups:self.desktop.visible_popups().collect(),controls:self.desktop.input_controls().iter().copied().chain(self.desktop.focused_decoration_controls()).collect(),
            focused:self.desktop.input_focused().and_then(live).unwrap_or(0),
            extent:(self.output_info().width(),self.output_info().height()),
        }
    }
    #[cfg(feature="test-browser-shell")]
    pub(crate) fn observe_shell_scanout(&mut self,ns:u64) {
        self.observe_output_layout(ns,self.output_layout());
    }
    #[cfg(feature="test-browser-shell")]
    fn observe_output_layout(&mut self,ns:u64,layout:OutputLayout) {
        let OutputLayout {windows,popups,controls,focused,extent}=layout;
        if self.shell_observed_frame!=0 && windows==self.shell_observed_windows
            && popups==self.shell_observed_popups && controls==self.shell_observed_controls
            && focused==self.shell_observed_focus && extent==self.shell_observed_output {return;}
        let frame=self.shell_observed_frame.checked_add(1).expect("scanout layout sequence");
        crate::ux_trace::record(ns,18,2,frame,((popups.len() as u64)<<48)|((controls.len() as u64)<<32)|windows.len() as u64);
        crate::ux_trace::record(ns,24,2,(u64::from(extent.0)<<32)|u64::from(extent.1),frame);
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
        #[cfg(feature="test-browser-shell")] submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        let published=self.adopt_image(view,image,#[cfg(feature="test-browser-shell")] submission)?;
        if published {self.render();}
        Ok(published)
    }
    /// Validate and retain a producer image, accumulating scene damage. The
    /// compositor may adopt several independent views before one render/scanout.
    #[cfg(feature="test-browser-shell")]
    fn apply_content_configure(&mut self,view:u64,capture:&crate::browser_owner::shell_frames::Capture)->Result<bool,()> {
        if capture.view!=view {return Err(());}
        if self.shell_view.is_some() {
            if let Some(configure)=self.configures.get_mut(&view) {
                if capture.configure!=configure.generation {return Ok(false);}
                let fullscreen=configure.fullscreen.unwrap_or(false);
                if capture.viewport!=(configure.bounds.width,configure.bounds.height-if fullscreen{0}else{36}) {return Ok(false);}
                if configure.pending {
                    let app=self.window_registry.app_for_view(aluminos_desktop::shell::ViewId(view)).ok_or(())?;
                    if let Some(enabled)=configure.fullscreen {
                        let window=self.window_registry.window(app).ok_or(())?;
                        if self.desktop.fullscreen_bounds(window,enabled)!=Some(configure.bounds) {return Ok(false);}
                        self.desktop.set_fullscreen(window,enabled).map_err(|_|())?;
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
    #[cfg(feature="test-browser-skia")]
    pub(crate) fn gpu_content_enabled(&self,view:u64)->bool {
        self.accepts_view(view) && (self.window_for_view(view).is_some() || self.shell_view==Some(view) || self.decoration_views.contains_key(&view) || self.desktop.popup_bounds(view).is_some())
    }
    #[cfg(feature="test-browser-skia")]
    pub(crate) fn adopt_gpu_image(&mut self,image:aluminos_scene::GpuImage,
        capture:&crate::browser_owner::shell_frames::Capture,revision:u64)->Result<bool,()> {
        let view=capture.view;
        if !self.gpu_content_enabled(view) {return Ok(false);}
        // Current Ladybird may retain oversized backing stores across resize.
        // Crop metadata only; the GPU publication/retirement lease stays shared.
        let image=match image.region(0,0,capture.viewport.0,capture.viewport.1) {
            Ok(image)=>image,Err(_)=>return Ok(false),
        };
        if self.desktop.popup_bounds(view).is_some() {return self.desktop.publish_popup(view,capture.configure,image).map_err(|_|());}
        if let Some(&window)=self.decoration_views.get(&view) {
            if capture.configure!=self.applied_configure(view) {return Ok(false);}
            return self.desktop.set_decoration(window,view,capture.configure,image,capture.regions.clone()).map_err(|_|());
        }
        if self.shell_view==Some(view) {
            let Some((id,frame))=&capture.layout else{return Ok(false);};
            if *id<self.shell_presented_frame {return Ok(false);}
            self.desktop.publish_gpu_shell_frame((**frame).clone(),image).map_err(|_|())?;
            self.shell_presented_frame=*id;
            self.gpu_publication(view,revision);return Ok(true);
        }
        if !self.apply_content_configure(view,capture)? {return Ok(false);}
        let configure=self.applied_configure(view);
        self.desktop.set_configured_gpu_content(self.window_for_view(view).ok_or(())?,image,configure,None).map_err(|_|())?;
        self.scanout=None;self.native_content=true;
        self.gpu_publication(view,revision);
        Ok(true)
    }
    pub fn adopt_image(&mut self, view: u64, image: aluminos_scene::Image,
        #[cfg(feature="test-browser-shell")] submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
        if !self.accepts_view(view) { return Err(()); }
        #[cfg(feature="test-browser-shell")]
        let image=if let Some(capture)=&submission {
            if capture.view!=view {return Err(());}
            let (width,height)=capture.viewport;
            if width>image.width() || height>image.height() {return Ok(false);}
            image.region(0,0,width,height).map_err(|_|())?
        } else {image};
        #[cfg(feature="test-browser-shell")]
        if self.desktop.popup_bounds(view).is_some() {
            let Some(capture)=submission else{return Ok(false);};
            let published=self.desktop.publish_popup(view,capture.configure,image).map_err(|_|())?;
            return Ok(published);
        }
        #[cfg(feature="test-browser-shell")]
        if let Some(&window)=self.decoration_views.get(&view) {
            let Some(capture)=submission else{return Ok(false);};
            if capture.configure!=self.applied_configure(view) {return Ok(false);}
            let published=self.desktop.set_decoration(window,view,capture.configure,image,capture.regions.clone()).map_err(|error|{crate::browser_guest::native_failure(format_args!("decoration-publication view={view} configure={} viewport={:?} error={error:?}",capture.configure,capture.viewport));})?;
            return Ok(published);
        }
        #[cfg(feature="test-browser-shell")]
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
        #[cfg(feature="test-browser-shell")]
        if self.shell_view.is_some() {
            let Some(capture)=submission else{return Ok(false);};
            if !self.apply_content_configure(view,&capture)? {return Ok(false);}
        }
        #[cfg(feature="test-browser-shell")]
        let configure=self.applied_configure(view);
        #[cfg(not(feature="test-browser-shell"))]
        let configure=0;
        self.desktop.set_configured_content(self.window_for_view(view).ok_or(())?,image,configure).map_err(|_| ())?;
        self.scanout = None;
        self.native_content = true;
        Ok(true)
    }
    pub unsafe fn present(&mut self, f: &aluminos_browser_services::Frame,
        #[cfg(feature="test-browser-shell")] submission:Option<alloc::sync::Arc<crate::browser_owner::shell_frames::Capture>>) -> Result<bool, ()> {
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
            return self.present_image(f.view_id,image,#[cfg(feature="test-browser-shell")] submission);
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
struct Delivery {
    owner: &'static BrowserOwner,
    completion: Completion,
    body_flow: Option<u64>,
    total: u64,
}
impl Delivery {
    unsafe extern "C" fn run(p: *mut core::ffi::c_void) {
        let d = unsafe { &*p.cast::<Self>() };
        d.owner.assert_owner();
        // Payloads own every byte. No state/Host/IRQ borrow spans foreign code.
        crate::browser_guest::response_diagnostic(&d.completion, d.total);
        unsafe { d.completion.deliver(d.owner.callbacks()) };
    }
    unsafe extern "C" fn destroy(p: *mut core::ffi::c_void) {
        let owner = unsafe { (*p.cast::<Self>()).owner };
        owner.assert_owner();
        let body_flow = unsafe { (*p.cast::<Self>()).body_flow };
        {
            let _mask = owner.irq_mask();
            unsafe { drop(Box::from_raw(p.cast::<Self>())); }
        }
        if let Some(cpp) = body_flow { owner.state(|state| state.stream_body_retired(cpp)); }
    }
}
