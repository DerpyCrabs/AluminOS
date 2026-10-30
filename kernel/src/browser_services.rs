//! Owner-side HTTP admission/delivery and retained desktop state. Only BrowserOwner enters it,
//! under its real Host mask; no foreign callback or scheduler yield occurs here.
use crate::{browser_owner::BrowserOwner, net_device::NativeNet};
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
use aluminos_network::Network;
use aluminos_scene::Frame;
use aluminos_acpi::host::Host;
use aluminos_tls::{Runtime as EntropyRuntime, TimeSource};

/// Authenticated inputs, consumed once; this type itself does not authenticate.
pub struct Inputs {
    #[cfg(not(feature="test-browser-smp"))] pub network: Network,
    #[cfg(not(feature="test-browser-smp"))] pub device: NativeNet,
    #[cfg(feature="test-browser-smp")] pub http: alloc::sync::Arc<crate::browser_http::Channel>,
    pub route: Route,
    /// Boot-authorized Google HTTPS policy; fixture mapping remains separate.
    pub google: bool,
    pub roots: Vec<Vec<u8>>,
    pub time: &'static dyn TimeSource,
    pub entropy: &'static EntropyRuntime,
    pub limits: Limits,
    pub desktop: Desktop,
    pub window: WindowId,
    pub view_id: u64,
    pub output: Frame,
    pub display: Box<dyn aluminos_display::Display>,
    pub callbacks: Callbacks,
}
pub(crate) enum ChromeHandoff { Close, Navigate(String), Forward(crate::browser_input::Command) }
pub(crate) struct State {
    #[cfg(not(feature="test-browser-smp"))] manager: Manager,
    #[cfg(not(feature="test-browser-smp"))] device: NativeNet,
    #[cfg(feature="test-browser-smp")] http: alloc::sync::Arc<crate::browser_http::Channel>,
    route: Route,
    google: bool,
    roots: Vec<Vec<u8>>,
    time: &'static dyn TimeSource,
    entropy: &'static EntropyRuntime,
    limits: Limits,
    mapping: IdMap<NativeId>,
    stopped: bool,
    pub desktop: Desktop,
    window: WindowId,
    view_id: u64,
    native_content: bool,
    scanout: Option<aluminos_scene::Image>,
    scanout_source: Option<(usize, aluminos_scene::Rect)>,
    chrome_only: bool,
    chrome_epoch: u64,
    output: Option<Frame>,
    output_valid: bool,
    output_damage: Vec<aluminos_display::DamageRect>,
    pub display: Box<dyn aluminos_display::Display>,
    preedit: Option<Overlay>,
    pub chrome: crate::browser_chrome::Chrome,
    pub chrome_dirty: bool,
    pub handoff: Option<ChromeHandoff>,
    font: Option<aluminos_font::Font>,
}
struct Overlay {
    x:i32,y:i32,size:u16,text:String,session:aluminos_browser_interaction::Session,
    width:u32,frame:Frame,
}
impl State {
    #[cfg(feature="test-smp-http-stress")]
    pub(crate) fn probe_http_retirement(&self) -> (usize, usize, bool, bool) {
        self.http.probe_retirement()
    }
    pub fn new(i: Inputs) -> Result<Self,()> {
        let mut state=Self {
            #[cfg(not(feature="test-browser-smp"))] manager: Manager::new(i.network),
            #[cfg(not(feature="test-browser-smp"))] device: i.device,
            #[cfg(feature="test-browser-smp")] http: i.http,
            route: i.route,
            google: i.google,
            roots: i.roots,
            time: i.time,
            entropy: i.entropy,
            limits: i.limits,
            mapping: IdMap::default(),
            stopped: false,
            desktop: i.desktop,
            window: i.window,
            view_id: i.view_id,
            native_content: false,
            scanout: None,
            scanout_source: None,
            chrome_only: false,
            chrome_epoch: 1,
            output: Some(i.output),
            output_valid: false,
            output_damage: Vec::new(),
            display: i.display,
            preedit:None, font:Some(aluminos_font::Font::embedded().map_err(|_|())?),
            chrome:crate::browser_chrome::Chrome::new(crate::browser_guest::INITIAL_URL),chrome_dirty:false,handoff:None,
        };
        if state.display.cursor_plane() {
            let mut cursor = Frame::new(64,64,256).map_err(|_| ())?;
            for y in 0..11 { for x in 0..7 {
                let at = y * 256 + x * 4;
                cursor.bytes_mut()[at..at+4].copy_from_slice(&[255;4]);
            }}
            state.display.install_cursor(cursor.freeze().map_err(|_| ())?,0,0).map_err(|_| ())?;
            state.desktop.set_cursor_plane(true).map_err(|_| ())?;
        }
        state.refresh_chrome()?;Ok(state)
    }
    pub fn refresh_chrome(&mut self)->Result<(),()> {
        let width=self.desktop.bounds(self.window).ok_or(())?.width.saturating_sub(96).max(1);
        let frame=self.chrome.frame(self.font.as_ref().ok_or(())?,width)?;
        self.desktop.set_title_content(self.window,frame.freeze().map_err(|_|())?).map_err(|_|())?;
        self.chrome_epoch=self.chrome_epoch.checked_add(1).ok_or(())?;
        self.chrome_dirty=false;Ok(())
    }
    pub fn route_input(&mut self,seat:&mut crate::browser_input::Seat,events:&[aluminos_input::Event],pending:&mut VecDeque<crate::browser_input::Command>)->Result<bool,()> {
        let before=self.desktop.bounds(self.window);
        seat.batch(&mut self.desktop,self.window,events,pending)?;
        let moved = before!=self.desktop.bounds(self.window);
        if moved {self.preedit=None;self.refresh_chrome()?;}
        if self.display.cursor_plane() {
            self.display.move_cursor(self.desktop.pointer().map(|p| (p.x as u32,p.y as u32))).map_err(|_| ())?;
            if !moved && self.desktop.direct_body(self.window).is_some() {
                return Ok(false); // independent pointer plane; no changed shell pixels
            }
        }
        Ok(crate::browser_input::shell_redraw(events))
    }
    pub fn clear_preedit(&mut self)->bool {
        self.invalidate_preedit();
        let changed=self.preedit.take().is_some();if changed {self.render();}changed
    }
    pub fn update_preedit(&mut self,s:&crate::browser_input::Snapshot,bytes:&[u8])->Result<bool,()> {
        if s.focused==0 || s.composing==0 || s.caret_valid==0 || bytes.is_empty() {return Ok(self.clear_preedit());}
        if s.view_id!=self.view_id || s.height<=0 || s.width<0 {return Err(());}
        let bounds=self.desktop.bounds(self.window).ok_or(())?;
        let text=core::str::from_utf8(bytes).map_err(|_|())?;
        let size=s.height.clamp(8,48) as u16;
        if self.preedit.as_ref().is_some_and(|o|o.x==s.x&&o.y==s.y&&o.size==size&&o.text==text&&o.session==s.session) {return Ok(false);}
        if self.font.is_none(){self.font=Some(aluminos_font::Font::embedded().map_err(|_|())?);}
        let mut line=self.font.as_ref().ok_or(())?.draw_line(text,size,aluminos_scene::Color::rgba(20,24,32,255),bounds.width).map_err(|_|())?;
        let width=line.metrics.caret_x(text.len()).ok_or(())?.max(1) as u32;
        if let Some(rect)=line.metrics.underline_rect(0..text.len()) {
            for x in 0..rect.width.min(line.frame.width()) {let offset=rect.y as usize*line.frame.stride()+x as usize*4;line.frame.bytes_mut()[offset..offset+4].copy_from_slice(&[40,80,180,255]);}
        }
        self.invalidate_preedit();
        self.preedit=Some(Overlay {x:s.x,y:s.y,size,text:String::from(text),session:s.session,width,frame:line.frame});
        self.render();Ok(true)
    }
    fn invalidate_preedit(&mut self) {
        let Some(o)=&self.preedit else{return;};
        let Some(w)=self.desktop.bounds(self.window) else{return;};
        let left=i64::from(o.x).max(0);let top=i64::from(o.y).max(0);
        let right=(i64::from(o.x)+i64::from(o.width.min(o.frame.width()))).min(i64::from(w.width));
        let bottom=(i64::from(o.y)+i64::from(o.frame.height())).min(i64::from(w.height.saturating_sub(36)));
        if right>left && bottom>top {
            self.desktop.invalidate(aluminos_scene::Rect{x:(i64::from(w.x)+left) as i32,
                y:(i64::from(w.y)+36+top) as i32,width:(right-left) as u32,height:(bottom-top) as u32});
        }
    }
    pub fn render(&mut self) {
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
        let Some(overlay)=&self.preedit else{return;};
        let Some(window)=self.desktop.bounds(self.window) else{return;};
        // The transient system preedit is clipped to the actual browser body;
        // no document pixels or text are modified in the retained browser image.
        for y in 0..overlay.frame.height() {for x in 0..overlay.width.min(overlay.frame.width()) {
            let vx=i64::from(overlay.x)+i64::from(x);let vy=i64::from(overlay.y)+i64::from(y);
            if vx<0 || vy<0 || vx>=i64::from(window.width) || vy>=i64::from(window.height.saturating_sub(36)){continue;}
            let dx=i64::from(window.x)+vx;let dy=i64::from(window.y)+36+vy;
            if dx<0||dy<0||dx>=i64::from(output.width())||dy>=i64::from(output.height()){continue;}
            let from=y as usize*overlay.frame.stride()+x as usize*4;
            let to=dy as usize*output.stride()+dx as usize*4;
            let src=&overlay.frame.bytes()[from..from+4];
            let dst=&mut output.bytes_mut()[to..to+4];
            for c in 0..3 {dst[c]=(u32::from(src[c])+255-u32::from(src[3])) as u8;}dst[3]=255;
        }}
    }
    pub unsafe fn start(
        &mut self,
        owner: &BrowserOwner,
        r: &aluminos_browser_services::Request,
        now: u64,
    ) -> u32 {
        if self.stopped || self.mapping.admit(r.id).is_err() {
            return 7;
        }
        let (origin, request) = match unsafe { aluminos_browser_services::copy_request_with_origin(r) } {
            Ok(r) => r,
            Err(e) => return e as u32,
        };
        // Only the exact fixture authority can use the authenticated port map.
        // Public DNS answers supply an address, never TLS identity or authority.
        let result = if origin.server_name == "aluminos.test" && origin.authority == b"aluminos.test" {
            let route=Route {
                server_name: self.route.server_name.clone(),
                authority: self.route.authority.clone(), endpoint: self.route.endpoint,
            };
            self.begin(Destination::Resolved(route), request, self.roots.clone(), now)
        } else if self.google && origin.port == 443 && google_origin(&origin.server_name) {
            crate::browser_guest::native_failure(format_args!("https request={} host={} path={}",
                r.id, origin.server_name, core::str::from_utf8(&request.path).unwrap_or("<invalid>")));
            self.begin(Destination::Resolve { server_name: origin.server_name, authority: origin.authority,
                port: origin.port, dns_server: [10,0,2,3] }, request,
                alloc::vec![include_bytes!("../../resources/tls/gts-root-r4.der").to_vec()], now)
        } else {
            crate::browser_guest::native_failure(format_args!("https denied host={} port={}",origin.server_name,origin.port));
            return 7;
        };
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
        roots: Vec<Vec<u8>>, now: u64) -> Result<NativeId, Error> {
        #[cfg(feature="test-browser-smp")]
        { let _ = now; self.http.submit(Work { destination, request, roots, limits: self.limits }) }
        #[cfg(not(feature="test-browser-smp"))]
        { match destination {
            Destination::Resolved(route) if self.google => self.manager.start_queued(route, request, roots, self.time, self.entropy, self.limits, now),
            Destination::Resolved(route) => self.manager.start(route, request, roots, self.time, self.entropy, self.limits, now),
            Destination::Resolve { server_name, authority, port, dns_server } => self.manager.start_queued_resolving(
                server_name, authority, port, dns_server, request, roots, self.time, self.entropy, self.limits, now),
        } }
    }
    #[cfg(feature="test-browser-smp")]
    pub(crate) fn native_completions(&mut self, owner: &'static BrowserOwner) -> Vec<aluminos_executor::Task> {
        let mut tasks = Vec::new();
        for _ in 0..crate::browser_http::RESERVATION {
            let Some(delivery) = self.http.take() else { break; };
            let completion = delivery.completion();
            let terminal = matches!(completion.output, aluminos_http::worker::Output::Terminal(_));
            let cpp = self.mapping.cpp(completion.key, terminal).unwrap_or_else(|| owner.die());
            tasks.push(crate::browser_http::capture(owner, self.http.clone(), cpp, delivery));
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
            self.mapping.cpp(completion.key, terminal).unwrap_or_else(|| owner.die());
            self.http.acknowledge(delivery);
        }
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
                    let cpp=self.mapping.cpp(*id,false).unwrap_or_else(||owner.die());
                    crate::browser_guest::native_failure(format_args!("https request={cpp} retry=1 previous={error:?} original-budget=retained"));
                    continue;
                }
                Event::TlsFailure {id,error} => {
                    let cpp=self.mapping.cpp(*id,false).unwrap_or_else(||owner.die());
                    crate::browser_guest::native_failure(format_args!("https request={cpp} terminal-tls={error:?} authenticated-http-framing=complete"));
                    continue;
                }
                Event::Headers { id, .. } | Event::Body { id, .. } | Event::Finish { id, .. } => {
                    *id
                }
            };
            let cpp = self
                .mapping
                .cpp(native, matches!(event, Event::Finish { .. }))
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
            let capture = Box::new(Delivery { owner, completion });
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
        #[cfg(not(feature="test-browser-smp"))]
        { let events = self.manager.shutdown(); self.transfer(owner, events) }
        #[cfg(feature="test-browser-smp")]
        { let _ = owner; self.http.shutdown(); Vec::new() }
    }
    pub fn surface_layout(&self, width: u32, height: u32) -> Option<crate::native_surfaces::Layout> {
        let bounds = self.desktop.bounds(self.window)?;
        if bounds.x < 0 || bounds.y < 0 || width < bounds.width || height < bounds.height.checked_sub(36)? { return None; }
        let x = bounds.x as u32;
        let y = (bounds.y as u32).checked_add(36)?;
        let info = self.display.info();
        if x.checked_add(bounds.width)? > info.width() || (bounds.y as u32).checked_add(bounds.height)? > info.height() { return None; }
        Some(crate::native_surfaces::Layout { width: info.width().max(x.checked_add(width)?),
            height: info.height().max(y.checked_add(height)?.checked_add(u32::from(x != 0))?), x, y })
    }
    pub fn accepts_view(&self, view: u64) -> bool { !self.stopped && view == self.view_id }
    pub fn replace_backing_stores(&mut self, view: u64) -> Result<(), ()> {
        if !self.accepts_view(view) { return Err(()); }
        self.scanout = None;
        self.scanout_source = None;
        self.chrome_only = false;
        if self.native_content {
            self.desktop.snapshot_content(self.window).map_err(|_| ())?;
            self.native_content = false;
        }
        Ok(())
    }
    pub fn present_surface<W: Copy + Eq>(&mut self, view: u64, address: usize,
        registry: &crate::native_surfaces::Registry<W>, host: &crate::acpi_host::BootstrapHost, chrome_only: bool)
        -> Result<Option<(u64, u64, usize)>, ()> {
        if !self.accepts_view(view) { return Err(()); }
        let Some(body) = self.desktop.direct_body(self.window).filter(|_| self.preedit.is_none()) else { return Ok(None); };
        let original = registry.image(view, address).map_err(|_| ())?;
        if original.width() < body.width || original.height() < body.height { return Ok(None); }
        let image = original.region(0,0,body.width,body.height).map_err(|_| ())?;
        drop(original);
        let whole = registry.scanout_image(view, address).map_err(|_| ())?;
        let info = self.display.info();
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
        if self.chrome_only {
            let (address,_)=self.scanout_source.ok_or(())?;
            let (_,copied,rectangles)=self.present_surface(self.view_id,address,registry,host,true)?.ok_or(())?;
            crate::browser_guest::native_failure(format_args!("surface-chrome direct=true browser-compose-bytes=0 copy-counter-delta={copied} damage-rectangles={rectangles}"));
            Ok(())
        } else {
            if self.output_damage.is_empty() {return Ok(());}
            let image=self.output.take().ok_or(())?.freeze().map_err(|_| ())?;
            let result=self.display.present_image(image.clone(),&self.output_damage).map_err(|_| ())?;
            crate::browser_guest::native_failure(format_args!("surface-composition damage-rectangles={} scanout-copy-bytes={}",self.output_damage.len(),result.copied_bytes));
            self.output=Some(image.try_into_frame().map_err(|_| ())?);
            self.output_damage.clear();
            Ok(())
        }
    }
    pub fn present_image(&mut self, view: u64, image: aluminos_scene::Image) -> Result<(), ()> {
        if !self.accepts_view(view) { return Err(()); }
        self.desktop.set_content(self.window, image).map_err(|_| ())?;
        self.scanout = None;
        self.native_content = true;
        self.render();
        Ok(())
    }
    pub unsafe fn present(&mut self, f: &aluminos_browser_services::Frame) -> Result<(), ()> {
        if self.stopped || f.view_id != self.view_id {
            return Err(());
        }
        let image = unsafe { aluminos_browser_services::copy_image(f) }.map_err(|_| ())?;
        self.desktop
            .set_content(self.window, image)
            .map_err(|_| ())?;
        self.native_content = false;
        self.scanout = None;
        self.render();
        Ok(())
    }
}
pub(crate) fn error(e: &Error) -> u32 {
    match e {
        Error::Cancelled => 6,
        Error::Timeout => 3,
        Error::Network(_) => 2,
        Error::Tls(aluminos_tls::Error::Tls(rustls::Error::InvalidCertificate(_))) => 5,
        Error::Tls(_) => 4,
        Error::InvalidRoute | Error::Http(aluminos_http::Error::Unsupported) => 7,
        _ => 8,
    }
}
struct Delivery {
    owner: &'static BrowserOwner,
    completion: Completion,
}
impl Delivery {
    unsafe extern "C" fn run(p: *mut core::ffi::c_void) {
        let d = unsafe { &*p.cast::<Self>() };
        d.owner.assert_owner();
        // Payloads own every byte. No state/Host/IRQ borrow spans foreign code.
        crate::browser_guest::response_diagnostic(&d.completion);
        unsafe { d.completion.deliver(d.owner.callbacks()) };
    }
    unsafe extern "C" fn destroy(p: *mut core::ffi::c_void) {
        let owner = unsafe { (*p.cast::<Self>()).owner };
        owner.assert_owner();
        let _mask = owner.irq_mask();
        unsafe {
            drop(Box::from_raw(p.cast::<Self>()));
        }
    }
}

/// This experimental browser boot authorizes Google and its static assets only.
/// DNS must match a whole label suffix; TLS still authenticates the exact host.
fn google_origin(host: &str) -> bool {
    ["google.com", "gstatic.com"].iter().any(|domain|
        host == *domain || host.strip_suffix(domain).is_some_and(|prefix| prefix.ends_with('.')))
}
