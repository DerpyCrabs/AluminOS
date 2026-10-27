//! Concrete HTTP owner and retained desktop state. Only BrowserOwner enters it,
//! under its real Host mask; no foreign callback or scheduler yield occurs here.
use crate::{browser_owner::BrowserOwner, net_device::NativeNet};
use alloc::{boxed::Box, collections::VecDeque, string::String, vec::Vec};
pub use aluminos_browser_services::Callbacks;
use aluminos_browser_services::{Completion, IdMap};
use aluminos_desktop::{Desktop, WindowId};
use aluminos_http::client::{Error, Event, Limits, Manager, RequestId, Route};
use aluminos_network::Network;
use aluminos_scene::Frame;
use aluminos_tls::{Runtime as EntropyRuntime, TimeSource};

/// Authenticated inputs, consumed once; this type itself does not authenticate.
pub struct Inputs {
    pub network: Network,
    pub device: NativeNet,
    pub route: Route,
    pub roots: Vec<Vec<u8>>,
    pub time: &'static dyn TimeSource,
    pub entropy: &'static EntropyRuntime,
    pub limits: Limits,
    pub desktop: Desktop,
    pub window: WindowId,
    pub view_id: u64,
    pub output: Frame,
    pub callbacks: Callbacks,
}
pub(crate) enum ChromeHandoff { Close, Navigate(String), Forward(crate::browser_input::Command) }
pub(crate) struct State {
    manager: Manager,
    device: NativeNet,
    route: Route,
    roots: Vec<Vec<u8>>,
    time: &'static dyn TimeSource,
    entropy: &'static EntropyRuntime,
    limits: Limits,
    mapping: IdMap<RequestId>,
    stopped: bool,
    pub desktop: Desktop,
    window: WindowId,
    view_id: u64,
    pub output: Frame,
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
    pub fn new(i: Inputs) -> Result<Self,()> {
        let mut state=Self {
            manager: Manager::new(i.network),
            device: i.device,
            route: i.route,
            roots: i.roots,
            time: i.time,
            entropy: i.entropy,
            limits: i.limits,
            mapping: IdMap::default(),
            stopped: false,
            desktop: i.desktop,
            window: i.window,
            view_id: i.view_id,
            output: i.output,
            preedit:None, font:Some(aluminos_font::Font::embedded().map_err(|_|())?),
            chrome:crate::browser_chrome::Chrome::new("https://aluminos.test/browser"),chrome_dirty:false,handoff:None,
        };
        state.refresh_chrome()?;Ok(state)
    }
    pub fn refresh_chrome(&mut self)->Result<(),()> {
        let width=self.desktop.bounds(self.window).ok_or(())?.width.saturating_sub(96).max(1);
        let frame=self.chrome.frame(self.font.as_ref().ok_or(())?,width)?;
        self.desktop.set_title_content(self.window,frame.freeze().map_err(|_|())?).map_err(|_|())?;
        self.chrome_dirty=false;Ok(())
    }
    pub fn route_input(&mut self,seat:&mut crate::browser_input::Seat,events:&[aluminos_input::Event],pending:&mut VecDeque<crate::browser_input::Command>)->Result<(),()> {
        let before=self.desktop.bounds(self.window);
        seat.batch(&mut self.desktop,self.window,events,pending)?;
        if before!=self.desktop.bounds(self.window) {self.preedit=None;self.refresh_chrome()?;}
        Ok(())
    }
    pub fn clear_preedit(&mut self)->bool {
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
        self.preedit=Some(Overlay {x:s.x,y:s.y,size,text:String::from(text),session:s.session,width,frame:line.frame});
        self.render();Ok(true)
    }
    pub fn render(&mut self) {
        self.desktop.render(&mut self.output);
        let Some(overlay)=&self.preedit else{return;};
        let Some(window)=self.desktop.bounds(self.window) else{return;};
        // The transient system preedit is clipped to the actual browser body;
        // no document pixels or text are modified in the retained browser image.
        for y in 0..overlay.frame.height() {for x in 0..overlay.width.min(overlay.frame.width()) {
            let vx=i64::from(overlay.x)+i64::from(x);let vy=i64::from(overlay.y)+i64::from(y);
            if vx<0 || vy<0 || vx>=i64::from(window.width) || vy>=i64::from(window.height.saturating_sub(36)){continue;}
            let dx=i64::from(window.x)+vx;let dy=i64::from(window.y)+36+vy;
            if dx<0||dy<0||dx>=i64::from(self.output.width())||dy>=i64::from(self.output.height()){continue;}
            let from=y as usize*overlay.frame.stride()+x as usize*4;
            let to=dy as usize*self.output.stride()+dx as usize*4;
            let src=&overlay.frame.bytes()[from..from+4];
            let dst=&mut self.output.bytes_mut()[to..to+4];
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
        let request = match unsafe { aluminos_browser_services::copy_request(r) } {
            Ok(r) => r,
            Err(e) => return e as u32,
        };
        let route = Route {
            server_name: self.route.server_name.clone(),
            authority: self.route.authority.clone(),
            endpoint: self.route.endpoint,
        };
        match self.manager.start(
            route,
            request,
            self.roots.clone(),
            self.time,
            self.entropy,
            self.limits,
            now,
        ) {
            Ok(native) => {
                self.mapping
                    .insert(r.id, native)
                    .unwrap_or_else(|_| owner.die());
                0
            }
            Err(e) => error(&e),
        }
    }
    fn transfer(
        &mut self,
        owner: &'static BrowserOwner,
        events: Vec<Event>,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        let mut tasks = Vec::new();
        for event in events {
            let native = match &event {
                Event::Headers { id, .. } | Event::Body { id, .. } | Event::Finish { id, .. } => {
                    *id
                }
            };
            let cpp = self
                .mapping
                .cpp(native, matches!(event, Event::Finish { .. }))
                .unwrap_or_else(|| owner.die());
            let completion = match event {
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
        let events = self.manager.poll(&mut self.device, now);
        self.transfer(owner, events)
    }
    pub fn cancel(
        &mut self,
        owner: &'static BrowserOwner,
        cpp: u64,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        let Some(native) = self.mapping.native(cpp) else {
            return Vec::new();
        };
        let event = self.manager.cancel(native).unwrap_or_else(|| owner.die());
        self.transfer(owner, alloc::vec![event])
    }
    pub fn shutdown(
        &mut self,
        owner: &'static BrowserOwner,
    ) -> Vec<aluminos_browser_runtime::BrowserTask> {
        self.stopped = true;
        let events = self.manager.shutdown();
        self.transfer(owner, events)
    }
    pub unsafe fn present(&mut self, f: &aluminos_browser_services::Frame) -> Result<(), ()> {
        if self.stopped || f.view_id != self.view_id {
            return Err(());
        }
        let image = unsafe { aluminos_browser_services::copy_image(f) }.map_err(|_| ())?;
        self.desktop
            .set_content(self.window, image)
            .map_err(|_| ())?;
        self.render();
        Ok(())
    }
}
fn error(e: &Error) -> u32 {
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
