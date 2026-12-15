//! SDL producer to desktop compositor. A queued frame owns one producer
//! reference until imported or rejected. Only the compositor edits its scene.
use alloc::collections::{BTreeMap,VecDeque};
use core::ffi::c_void;
use crate::local_lock::LocalLock;
use aluminos_scheduler::Thread;
use crate::mesa_gpu::PublishedGpuImage;
use crate::native_window::{Geometry,Input,Output};
use crate::derpl_bridge::{self as bs, BsSeat, BsSurface, BsDamage};
use crate::browser_owner::{BrowserOwner,shell_owner};
use aluminos_browser_interaction::NativeServices;
use aluminos_desktop::WindowId;
use aluminos_scene::{Color,Rect};

#[derive(Clone,Copy)]
enum Endpoint {
    Software(Output),
    Nvidia { owner:usize, info:crate::nvidia_gsp_init::RenderInfo, mode:Output },
    Intel {
    scanout:Option<usize>, owner:usize, snapshot:crate::intel_application::Snapshot,
    mode:Output, frames:&'static crate::frame_owner::Frames,
    }
}
// The compositor owns immutable HWCONFIG until all application workers join.
unsafe impl Send for Endpoint {}
static ENDPOINT:LocalLock<Option<Endpoint>>=LocalLock::new(None);
pub(crate) fn install(scanout:Option<usize>,owner:*mut c_void,snapshot:crate::intel_application::Snapshot,
    frames:&'static crate::frame_owner::Frames,timing:aluminos_display::edid::Timing) {
    let mode=Output{geometry:Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().unwrap()};
    ENDPOINT.with(|endpoint| {
        assert!(endpoint.replace(Endpoint::Intel{scanout,owner:owner as usize,snapshot,frames,mode}).is_none());
    });
}
pub(crate) fn install_software(bounds: Rect) {
    let Rect { x, y, width, height } = bounds;
    let mode = Output {geometry: Geometry {x,y,width,height}, refresh: 0};
    ENDPOINT.with(|slot| {
        assert!(slot.replace(Endpoint::Software(mode)).is_none());
    });
}
pub(crate) fn software_output()->bool {
    matches!(endpoint(),Some(Endpoint::Software(_)))
}
pub(crate) fn install_nvidia(owner:usize,info:crate::nvidia_gsp_init::RenderInfo,mode:Output){
    ENDPOINT.with(|endpoint| {
        assert!(endpoint.replace(Endpoint::Nvidia{owner,info,mode}).is_none());
    });
}
pub(crate) fn uninstall() {
    // Both hardware backends enter here immediately before device teardown.
    // A caller which bypasses the normal stop gate must not release live DMA.
    begin_shutdown();
    if !can_retire_gpu() {
        crate::application_runtime::fatal("desktop GPU retirement with live clients");
    }
    ENDPOINT.with(Option::take);
}
fn endpoint()->Option<Endpoint>{ENDPOINT.with(|endpoint| *endpoint)}
use core::sync::atomic::{AtomicU64,AtomicU8,Ordering};
const DESKTOP:u8=0;
const REQUESTED:u8=1;
const EXCLUSIVE:u8=2;
const RESTORING:u8=3;
static SCANOUT:AtomicU8=AtomicU8::new(DESKTOP);
static PUBLISHED_FRAMES:AtomicU64=AtomicU64::new(0);
static INPUT_EPOCH:AtomicU64=AtomicU64::new(0);
static DRAINED_EPOCH:AtomicU64=AtomicU64::new(0);

static SHARED_CLIPBOARD:spin::Mutex<Option<alloc::string::String>>=spin::Mutex::new(None);
static CLIPBOARD_PUSH_PENDING:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
static CLIPBOARD_LAST_GEN:AtomicU64=AtomicU64::new(0);
static DESKTOP_UI_SCALE_PERCENT:core::sync::atomic::AtomicU32=core::sync::atomic::AtomicU32::new(100);

pub(crate) fn set_ui_scale_percent(percent: u32) {
    DESKTOP_UI_SCALE_PERCENT.store(percent.clamp(100, 300), Ordering::Release);
}
pub(crate) fn ui_scale_percent() -> u32 {
    DESKTOP_UI_SCALE_PERCENT.load(Ordering::Acquire)
}
pub(crate) fn desktop_dpi() -> u32 {
    (96 * ui_scale_percent() + 50) / 100
}

pub(crate) fn clipboard_get()->Option<alloc::string::String>{
    SHARED_CLIPBOARD.lock().clone()
}

pub(crate) fn clipboard_set(text:Option<alloc::string::String>){
    {
        let mut shared = SHARED_CLIPBOARD.lock();
        *shared = text;
        CLIPBOARD_PUSH_PENDING.store(true, Ordering::Release);
    }
    if endpoint().is_some() {
        shell_owner().wake_foreground();
    }
}

// A native ID is the non-reusable DerpL lease itself. Keep only the ABI
// delivery state and foreign resources which the scalar session cannot own.
// Lock order is owner State (or provider State) -> SESSION, never the reverse.
#[derive(Default)]
struct Client {
    hidden: bool,
    parent: Option<u64>,
    relative_on_map: bool,
    buttons: u32,
    held: alloc::vec::Vec<Input>,
    input_ns: u64,
    pending: Option<(usize, u64)>,
    flight: Option<Submission>,
}
struct Session {
    clients: BTreeMap<u64, Client>,
    events: VecDeque<Input>,
    // Relative is a property of the current DerpL client grab. Shell focus
    // (editor, decoration or popup) temporarily excludes native keyboard input.
    relative: bool,
    shell_focus: bool,
    stopping: bool,
}
static SESSION: LocalLock<Session> = LocalLock::new(Session {
    clients: BTreeMap::new(), events: VecDeque::new(),
    relative: false, shell_focus: false, stopping: false,
});

impl Session {
    fn focus(&self) -> u64 {
        if self.shell_focus { 0 } else { bs::bs_input_state().focus }
    }

    fn pointer_target(&self, x: i32, y: i32) -> u64 {
        // Child surfaces participate in pacing, but Win32 dispatches their
        // input through the top-level HWND selected by the desktop.
        let id = bs::bs_pointer_target(x, y);
        self.clients.get(&id).and_then(|c| c.parent).unwrap_or(id)
    }

    fn hide(&self, id: u64) {
        for (&candidate, client) in &self.clients {
            if candidate == id || client.parent == Some(id) {
                let mut surface = bs::bs_surface_info(candidate).surface;
                surface.visible = false;
                bs::bs_surface_configure(candidate, surface);
            }
        }
    }

    fn relative_target(&self) -> u64 {
        if self.relative { bs::bs_input_state().capture } else { 0 }
    }

    fn enqueue(&mut self, event: Input) {
        self.events.push_back(event);
        INPUT_EPOCH.fetch_add(1, Ordering::Release);
    }

    fn lose_input(&mut self, id: u64) {
        // Do not lose a release already owed to the consumer, even when the
        // ordinary queue is full. Only synthesize for downs actually delivered.
        self.events.retain(|e| e.window != id || e.kind == 7 ||
            (e.flags == 0 && matches!(e.kind, 1 | 3)));
        let Some(client) = self.clients.get_mut(&id) else { return };
        client.relative_on_map = false;
        client.input_ns = 0;
        client.buttons = 0;
        for mut event in core::mem::take(&mut client.held) {
            event.flags = 0;
            if !self.events.iter().any(|e| e.window == id && e.kind == event.kind && e.code == event.code) {
                self.enqueue(event);
            }
        }
        self.enqueue(Input { window: id, kind: 5, ..Default::default() });
    }

    fn reconcile(&mut self, old: BsSeat, old_focus: u64) {
        let seat = bs::bs_input_state();
        let focus = self.focus();
        let lost = old.capture != 0 && old.capture != seat.capture && !old.moving;
        if lost || old_focus != focus {
            self.relative = false;
            if old_focus != 0 {
                bs::bs_release_capture(old_focus);
                self.lose_input(old_focus);
            }
            if focus != 0 {
                self.enqueue(Input { window: focus, kind: 5, flags: 1, ..Default::default() });
            }
        }
        if let Some(client) = self.clients.get_mut(&focus)
            && core::mem::take(&mut client.relative_on_map) {
            self.relative = bs::bs_capture(focus, false);
        }
    }

    fn transition(&mut self, change: impl FnOnce(&mut Self)) {
        let old = bs::bs_input_state();
        let focus = self.focus();
        change(self);
        self.reconcile(old, focus);
    }

    fn dequeue(&mut self) -> Option<Input> {
        while let Some(event) = self.events.pop_front() {
            let id = event.window;
            let info = bs::bs_surface_info(id);
            if info.owner == 0 { continue; }
            let release = event.flags == 0 && matches!(event.kind, 1 | 3 | 5);
            if !release && event.kind != 7 {
                let seat = bs::bs_input_state();
                let surface = info.surface;
                if self.stopping || !surface.visible || surface.minimized || surface.workspace != seat.workspace ||
                    (matches!(event.kind, 1 | 5) && id != self.focus()) ||
                    (event.kind == 2 && (event.flags == 1) != (id == self.relative_target())) {
                    continue;
                }
            }
            let client = self.clients.get_mut(&id)?;
            if matches!(event.kind, 1 | 3) {
                client.held.retain(|e| e.kind != event.kind || e.code != event.code);
                if !release { client.held.push(event); }
            }
            if matches!(event.kind, 1..=4) && client.input_ns == 0 && info.surface.visible {
                client.input_ns = event.time;
            }
            return Some(event);
        }
        None
    }
}

pub(crate) fn register(owner: u64, g: Geometry, refresh: u32) -> u64 {
    SESSION.with(|session| {
        if session.stopping { return 0; }
        // The virtual software output has no EDID refresh.
        let rate = if refresh == 0 { 60_000 } else { u64::from(refresh) };
        let surface = BsSurface {
            workspace: bs::bs_input_state().workspace, x: g.x, y: g.y,
            width: g.width, height: g.height, visible: false, minimized: false,
            fullscreen: false, csd: false,
        };
        let id = bs::bs_surface_create(owner, surface, 1_000_000_000_000 / rate);
        if id != 0 { session.clients.insert(id, Client::default()); }
        id
    })
}

pub(crate) fn unregister(id: u64) {
    SESSION.with(|session| {
        session.transition(|session| {
            session.hide(id);
            bs::bs_surface_destroy(id);
        });
        if let Some(client) = session.clients.remove(&id)
            && let Some(f) = client.flight && f.chain == 0 && f.committed {
            SOFTWARE_RECEIPTS.with(|receipts| receipts.remove(&f.receipt));
        }
        session.events.retain(|e| e.window != id);
    });
    take_close(id);
}

pub(crate) fn configure_direct(id: u64, g: Geometry, fullscreen: bool, visible: Option<bool>) {
    SESSION.with(|session| session.transition(|session| {
        let Some(client) = session.clients.get_mut(&id) else { return };
        if let Some(show) = visible {
            client.hidden = !show;
            if !show { client.relative_on_map = false; }
        }
        let mut surface = bs::bs_surface_info(id).surface;
        surface.x = g.x;
        surface.y = g.y;
        surface.width = g.width;
        surface.height = g.height;
        surface.fullscreen = fullscreen;
        surface.workspace = bs::bs_input_state().workspace;
        if let Some(show) = visible { surface.visible = show; }
        if bs::bs_surface_configure(id, surface) && visible == Some(true) {
            session.shell_focus = false;
            bs::bs_focus(id);
        }
    }));
}

pub(crate) fn direct_input() -> (u64, bool) {
    SESSION.with(|session| {
        let id = session.focus();
        (id, id != 0 && session.relative_target() == id)
    })
}

pub(crate) fn queue_direct(event: Input) {
    SESSION.with(|session| {
        if session.focus() != event.window { return; }
        if event.kind == 3 && let Some(client) = session.clients.get_mut(&event.window) {
            let bit = 1u32 << event.code;
            if event.flags != 0 {
                client.buttons |= bit;
                bs::bs_capture(event.window, false);
            } else {
                client.buttons &= !bit;
                if !session.relative && client.buttons == 0 { bs::bs_release_capture(event.window); }
            }
        }
        session.enqueue(event);
    });
}

pub(crate) fn set_relative_pointer(id: u64, enabled: bool) {
    SESSION.with(|session| {
        let focus = session.focus();
        let Some(client) = session.clients.get_mut(&id) else { return };
        // A game may enable relative mode before its first swapchain image.
        client.relative_on_map = enabled && !client.hidden && !bs::bs_surface_info(id).surface.visible;
        if focus != id { return; }
        let seat = bs::bs_input_state();
        if enabled {
            session.relative = !seat.moving && (seat.capture == id || bs::bs_capture(id, false));
        } else if session.relative {
            session.relative = false;
            if client.buttons == 0 { bs::bs_release_capture(id); }
        }
        session.events.retain(|e| e.window != id || e.kind != 2);
    });
}

// Visible windows on other outputs share the active seat domain. Inactive
// workspaces retain their scene pixels without becoming eligible for input.
pub(crate) fn sync_session(s: &crate::browser_services::State) {
    project_windows(&s.desktop, &s.sdl_windows);
}

fn project_windows(desktop: &aluminos_desktop::Desktop, windows: &Windows) {
    if windows.mapped.is_empty() && windows.subsurfaces.is_empty() { return; }
    let layout = desktop.output_layout();
    let output = layout.for_rect(aluminos_desktop::shell::active_output(desktop));
    let workspace = ((output as u64) << 8) | u64::from(desktop.active_workspace(output));
    let focused = desktop.focused().and_then(|w| windows.native_id(w));
    SESSION.with(|session| {
        if session.stopping || scanout_exclusive() { return; }
        session.transition(|session| {
            let old = bs::bs_input_state();
            if old.workspace != workspace { bs::bs_workspace_switch(workspace); }
            for (&id, &(w, _, _)) in &windows.mapped {
                let Some(client) = session.clients.get(&id) else { continue };
                let Some(bounds) = desktop.content_bounds(w) else { continue };
                let active = desktop.input_bounds(w).is_some();
                let slot = desktop.window_workspace(w).unwrap_or_default();
                let monitor = layout.for_rect(desktop.bounds(w).unwrap_or(bounds));
                let on_workspace = desktop.active_workspace(monitor) == slot;
                let surface = BsSurface {
                    workspace: if on_workspace { workspace } else { ((monitor as u64) << 8) | u64::from(slot) },
                    x: bounds.x, y: bounds.y, width: bounds.width.max(1), height: bounds.height.max(1),
                    visible: !client.hidden && !windows.hidden.contains(&id),
                    minimized: on_workspace && !active,
                    fullscreen: desktop.is_fullscreen(w), csd: desktop.is_client_decorated(w),
                };
                if old.moving && old.capture == id && desktop.pointer_capture() == Some(w) {
                    bs::bs_drag_move(id, bounds.x, bounds.y);
                }
                let previous = bs::bs_surface_info(id).surface;
                if (previous.width, previous.height) != (surface.width, surface.height)
                    && let Some(client) = session.clients.get_mut(&id) {
                    client.pending = None;
                }
                if previous != surface {
                    bs::bs_surface_configure(id, surface);
                }
            }
            let top = bs::bs_input_state();
            for (&id, &(parent, rect, shown)) in &windows.subsurfaces {
                let Some(client) = session.clients.get_mut(&id) else { continue };
                client.parent = Some(parent);
                let base = bs::bs_surface_info(parent).surface;
                let surface = BsSurface {
                    x: base.x.saturating_add(rect.x), y: base.y.saturating_add(rect.y),
                    width: rect.width.max(1), height: rect.height.max(1),
                    workspace: base.workspace, minimized: base.minimized, csd: true, fullscreen: false,
                    visible: shown && !client.hidden && base.visible && windows.mapped.contains_key(&parent)
                        && rect.width != 0 && rect.height != 0,
                };
                let previous = bs::bs_surface_info(id).surface;
                if previous != surface {
                    if (previous.width, previous.height) != (surface.width, surface.height) {
                        client.pending = None;
                    }
                    bs::bs_surface_configure(id, surface);
                }
            }
            if let Some(id) = focused {
                if old.focus != id { session.shell_focus = false; }
                if bs::bs_input_state().focus != id && bs::bs_focus(id) && top.capture == id {
                    // Configuring a newly mapped child can temporarily raise
                    // it above its parent within this one seat transaction.
                    bs::bs_capture(id, top.moving);
                }
            } else if SCANOUT.load(Ordering::Acquire) != EXCLUSIVE {
                session.shell_focus = true;
            }
            if old.moving && desktop.pointer_capture().and_then(|w| windows.native_id(w)) != Some(old.capture) {
                bs::bs_release_capture(old.capture);
            }
        });
    });
}

pub(crate) fn input_epoch()->u64{INPUT_EPOCH.load(Ordering::Acquire)}
pub(crate) fn has_pending_input()->bool{INPUT_EPOCH.load(Ordering::Acquire)!=DRAINED_EPOCH.load(Ordering::Acquire)}
pub(crate) fn mark_input_drained(epoch:u64){DRAINED_EPOCH.store(epoch,Ordering::Release);}
#[derive(Default)]
struct FullscreenSeat {
    reports: aluminos_usb::input_queue::Queue,
    keys: crate::shutdown_chord::Keys,
    alt_down: bool,
}
static INPUT:LocalLock<Option<FullscreenSeat>>=LocalLock::new(None);

pub(crate) fn route_input(batches:&mut alloc::vec::Vec<alloc::vec::Vec<aluminos_input::Event>>){
    if batches.is_empty() { return; }
    if SCANOUT.load(Ordering::Acquire) == EXCLUSIVE {
        let (shutdown, alt_tab) = INPUT.with(|focus| {
            if SCANOUT.load(Ordering::Acquire) != EXCLUSIVE { return (false, false); }
            let seat = focus.get_or_insert_with(Default::default);
            let mut shutdown = false;
            let mut alt_tab = false;
            for batch in batches.drain(..) {
                for event in &batch {
                    shutdown |= seat.keys.observe(*event);
                    if let aluminos_input::Event::Key { key, state } = *event {
                        match key {
                            aluminos_input::Key::LeftAlt | aluminos_input::Key::RightAlt => {
                                seat.alt_down = state != aluminos_input::KeyState::Released;
                            }
                            aluminos_input::Key::Tab
                                if seat.alt_down && state == aluminos_input::KeyState::Pressed =>
                            {
                                alt_tab = true;
                            }
                            _ => {}
                        }
                    }
                }
                seat.reports.push(&batch);
            }
            INPUT_EPOCH.fetch_add(1, Ordering::Release);
            (shutdown, alt_tab)
        });
        if alt_tab { release_scanout(); }
        if shutdown { crate::browser_guest::request_shutdown(); }
        return;
    }
    // Windowed FPS relative-mouse mode: intercept unclamped relative deltas
    // before the desktop cursor clamps at screen edges.
    let now = shell_owner().application_time();
    SESSION.with(|session| {
        let rel_window = session.relative_target();
        if rel_window != 0 {
            let mut dx = 0i32;
            let mut dy = 0i32;
            for batch in batches.iter_mut() {
                batch.retain(|ev| match *ev {
                    aluminos_input::Event::Relative { axis: aluminos_input::Axis::X, delta } => {
                        dx = dx.saturating_add(i32::from(delta));
                        false
                    }
                    aluminos_input::Event::Relative { axis: aluminos_input::Axis::Y, delta } => {
                        dy = dy.saturating_add(i32::from(delta));
                        false
                    }
                    _ => true,
                });
            }
            batches.retain(|b| !b.is_empty());
            if dx != 0 || dy != 0 {
                let queue = &mut session.events;
                if let Some(last) = queue.back_mut()
                    && last.kind == 2 && last.flags == 1 && last.window == rel_window
                {
                    last.x += dx as f32;
                    last.y += dy as f32;
                } else if queue.len() < 256 {
                    queue.push_back(crate::native_window::Input {
                        window: rel_window, time: now,
                        kind: 2,
                        flags: 1,
                        x: dx as f32,
                        y: dy as f32,
                        ..Default::default()
                    });
                }
                INPUT_EPOCH.fetch_add(1, Ordering::Release);
            }
        }
    });
}

pub(crate) fn poll_input(sink:&mut dyn aluminos_input::InputSink){
    let reports = INPUT.with(|focus| focus.as_mut().map(|seat| core::mem::take(&mut seat.reports)));
    if let Some(mut reports) = reports {
        reports.drain(aluminos_usb::input_queue::MAX_BATCHES + 1, sink);
    }
}
pub(crate) fn scanout_requested()->bool{SCANOUT.load(Ordering::Acquire)!=DESKTOP}
pub(crate) fn scanout_exclusive()->bool{SCANOUT.load(Ordering::Acquire)==EXCLUSIVE}
pub(crate) fn release_scanout(){
    if SCANOUT.compare_exchange(EXCLUSIVE,RESTORING,Ordering::AcqRel,Ordering::Acquire).is_ok(){
        crate::arch::runtime::set_gpu_priority(false);
        INPUT.with(Option::take);
        SESSION.with(|session| session.transition(|session| {
            let focus = session.focus();
            if focus != 0 { session.hide(focus); }
            session.shell_focus = true;
        }));
        push(Update::Resume);
    } else {
        let _=SCANOUT.compare_exchange(REQUESTED,DESKTOP,Ordering::AcqRel,Ordering::Acquire);
    }
}
pub(crate) fn suspend_scanout(mut retired:impl FnMut()->Result<bool,i32>)->Result<bool,i32>{
    match SCANOUT.load(Ordering::Acquire){
        REQUESTED=>{
            if retired()? && SCANOUT.compare_exchange(REQUESTED,EXCLUSIVE,Ordering::AcqRel,Ordering::Acquire).is_ok(){
                crate::arch::runtime::set_gpu_priority(true);
            }
            Ok(true)
        }
        EXCLUSIVE|RESTORING=>Ok(true),
        _=>Ok(false),
    }
}
pub(crate) fn claim_or_hold_scanout()->bool{
    SCANOUT.load(Ordering::Acquire)==EXCLUSIVE || claim_scanout()
}
fn claim_scanout()->bool{
    let owner=shell_owner();
    let deadline=owner.application_time().saturating_add(2_000_000_000);
    loop {
        match SCANOUT.compare_exchange(DESKTOP,REQUESTED,Ordering::AcqRel,Ordering::Acquire) {
            Ok(_)|Err(REQUESTED)=>break,
            Err(EXCLUSIVE)=>return true,
            Err(RESTORING)=>{
                if owner.application_time()>=deadline {return false;}
                owner.notify_compositor();
                crate::smp_runtime::homes().current().unwrap().yield_now();
            }
            Err(_)=>return false,
        }
    }
    owner.notify_compositor();
    loop {
        let state = SCANOUT.load(Ordering::Acquire);
        if state == EXCLUSIVE { return true; }
        if state != REQUESTED { return false; }
        if owner.application_time() >= deadline {
            if SCANOUT.compare_exchange(REQUESTED, DESKTOP, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return false;
            }
        }
        crate::smp_runtime::homes().current().unwrap().yield_now();
    }
}
pub(crate) fn launch_camera()->bool {
    unsafe extern "C" {fn aluminos_camera_launch(source:u64)->bool;}
    matches!(endpoint(),Some(Endpoint::Intel{..}|Endpoint::Nvidia{..})) && unsafe{aluminos_camera_launch(crate::shell_native::aluminos_shell_launch_source_v1())}
}
pub(crate) fn launch_vkquake(arguments:&[u8])->bool {
    unsafe extern "C"{fn aluminos_vkquake_launch(data:*const u8,size:usize,source:u64)->bool;}
    matches!(endpoint(),Some(Endpoint::Intel{..}|Endpoint::Nvidia{..})) && unsafe{aluminos_vkquake_launch(arguments.as_ptr(),arguments.len(),crate::shell_native::aluminos_shell_launch_source_v1())}
}
static SDL_APPLICATION: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
// The ABI has paired starts/stops, including concurrent Win64 clients.
// Do not expose a half-installed provider or admit another during teardown.
static SDL_TICKETS: LocalLock<alloc::vec::Vec<u64>> = LocalLock::new(alloc::vec::Vec::new());

pub(crate) fn stopping() -> bool { SESSION.with(|s| s.stopping) }

pub(crate) fn begin_shutdown() {
    SESSION.with(|session| {
        if !session.stopping {
            session.stopping = true;
            session.transition(|_| bs::bs_shutdown_begin());
        }
    });
}

pub(crate) fn can_retire_gpu() -> bool {
    bs::bs_can_retire_gpu() && crate::native_application::retired()
        && SESSION.with(|session| session.clients.is_empty()) && !has_pending_updates()
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_start(application: u32, source: u64)->bool {
    let Some(e)=endpoint() else{return false};
    if application == 0 || (matches!(e,Endpoint::Software(_)) && application != 5) { return false; }
    let tagged = (source << 8) | u64::from(application);
    let first = SDL_TICKETS.with(|tickets| {
        let first = tickets.is_empty();
        let cur = SDL_APPLICATION.load(Ordering::Acquire);
        if first {
            if cur != 0 || !crate::native_application::retired() { return None; }
        } else if application != 5 || cur & 0xff != 5 {
            return None;
        }
        let ticket = bs::bs_producer_start();
        if ticket == 0 { return None; }
        tickets.push(ticket);
        Some(first)
    });
    let Some(first) = first else { return false };
    if !first { return true; }
    match e {
        Endpoint::Software(mode)=>crate::native_application::start_software_desktop(mode,shell_owner().application_frames()),
        Endpoint::Intel{scanout,owner,snapshot,mode,frames}=>crate::native_application::start_desktop(scanout,owner as *mut c_void,snapshot,mode,frames),
        Endpoint::Nvidia{owner,info,mode}=>{
            crate::native_application::start_nvidia_desktop(owner as *mut c_void,info,mode,shell_owner().application_frames())
        }
    }
    SDL_APPLICATION.store(tagged, Ordering::Release);
    true
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_stop(){
    let Some((ticket, last)) = SDL_TICKETS.with(|tickets| {
        let ticket = tickets.pop()?;
        Some((ticket, tickets.is_empty()))
    }) else { return };
    if last {
        crate::native_application::stop();
        release_scanout();
        SDL_APPLICATION.store(0, Ordering::Release);
    }
    if bs::bs_producer_join(ticket) { shell_owner().notify_compositor(); }
}

enum Update {
    Fullscreen(u64,bool),
    ClientDecorated(u64,bool),
    Position(u64,i32,i32),
    Visible(u64,bool),
    Subsurface { id: u64, parent: u64, rect: Rect, visible: bool },
    BeginMove(u64),
    Title(u64,alloc::string::String),
    Resume,
    Frame(u64,usize,u64,bool,u64,PublishedGpuImage,Option<alloc::vec::Vec<Rect>>),
    SoftwareFrame(u64,u64,Rect,aluminos_scene::Image),
    Retire(u64,usize),
    Close(u64),
}
impl Update {
    fn window(&self) -> u64 {
        match self {
            Self::Frame(id,..) | Self::SoftwareFrame(id,..) | Self::Fullscreen(id,..)
                | Self::ClientDecorated(id,..) | Self::Position(id,..) | Self::Visible(id,..)
                | Self::Subsurface { id, .. } | Self::BeginMove(id)
                | Self::Title(id,..) | Self::Close(id) | Self::Retire(id,..) => *id,
            Self::Resume => 0,
        }
    }
}

// Fence polling and release run on the compositor, and the WSI holds each slot
// until its release and fence completion. No producer stack address is queued.
unsafe impl Send for Update {}
static UPDATES:LocalLock<VecDeque<Update>>=LocalLock::new(VecDeque::new());
static RESUME_PENDING:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
static CLOSED_WINDOWS:LocalLock<alloc::collections::BTreeSet<u64>>=LocalLock::new(alloc::collections::BTreeSet::new());

pub(crate) fn has_pending_updates()->bool{
    RESUME_PENDING.load(Ordering::Acquire)
        || UPDATES.with(|state| !state.is_empty())
}
pub(crate) fn publish_software_frame(id:u64,requested:Rect,bgra:alloc::vec::Vec<u8>){
    let (width, height) = (requested.width, requested.height);
    if id == 0 || width == 0 || height == 0 || endpoint().is_none() || stopping() || bs::bs_surface_info(id).owner == 0 { return; }
    let Ok(image) = aluminos_scene::Frame::from_bgrx(width, height, bgra) else { return; };
    let application = {
        let cur = SDL_APPLICATION.load(Ordering::Acquire);
        if cur == 0 { 5 } else { cur }
    };
    // Coalesce only adjacent software frames. A GPU publication or retirement
    // between two paints is an ordering boundary. Drop old pixels outside the lock.
    let old = UPDATES.with(|state| {
        let old = if matches!(state.back(), Some(Update::SoftwareFrame(w, ..)) if *w == id) {
            state.pop_back()
        } else { None };
        state.push_back(Update::SoftwareFrame(id, application, requested, image));
        old
    });
    drop(old);
    shell_owner().notify_input();
}
fn push(update:Update){
    if matches!(update, Update::Resume) {
        RESUME_PENDING.store(true, Ordering::Release);
    } else {
        UPDATES.with(|state| state.push_back(update));
    }
    shell_owner().notify_input();
}
pub(crate) fn fullscreen(id:u64,enabled:bool){push(Update::Fullscreen(id,enabled));}
pub(crate) fn client_decorated(id:u64,enabled:bool){push(Update::ClientDecorated(id,enabled));}
pub(crate) fn set_position(id:u64,x:i32,y:i32){push(Update::Position(id,x,y));}
pub(crate) fn set_visible(id:u64,visible:bool){
    let changed = SESSION.with(|session| {
        let Some(client) = session.clients.get_mut(&id) else { return false };
        if client.hidden == !visible { return false; }
        client.hidden = !visible;
        if !visible {
            client.relative_on_map = false;
            session.transition(|session| session.hide(id));
        }
        true
    });
    if changed { push(Update::Visible(id,visible)); }
}
pub(crate) fn set_subsurface(id:u64,parent:u64,rect:Rect,visible:bool){
    push(Update::Subsurface { id, parent, rect, visible });
}
pub(crate) fn begin_move(id:u64){push(Update::BeginMove(id));}
pub(crate) fn set_title(id:u64,title:alloc::string::String){push(Update::Title(id,title));}
pub(crate) fn close(id:u64){
    if !CLOSED_WINDOWS.with(|set| set.insert(id)) { return; }
    unregister(id);
    unmap(id);
}
pub(crate) fn unmap(id:u64){
    set_visible(id, false);
    push(Update::Close(id));
}
#[repr(C)]
struct PresentRect { x:i32, y:i32, width:u32, height:u32, layer:u32 }
fn merge_present_damage(
    previous: Option<alloc::vec::Vec<Rect>>,
    next: Option<alloc::vec::Vec<Rect>>,
) -> Option<alloc::vec::Vec<Rect>> {
    let (Some(mut a), Some(b)) = (previous, next) else {
        return None;
    };
    if a.len().saturating_add(b.len()) > 64 {
        return None;
    }
    a.extend(b);
    Some(a)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_desktop_frame_publish(id:u64,chain:usize,receipt:u64,mailbox:bool,image:*const PublishedGpuImage,rectangles:*const PresentRect,count:u32)->i32 {
    if image.is_null() || chain==0 || id==0{return -3;}
    // Zero rectangles denotes full damage in VK_KHR_incremental_present.
    let damage = if count == 0 || count > 64 || rectangles.is_null() {
        None
    } else {
        let regions = unsafe { core::slice::from_raw_parts(rectangles, count as usize) };
        if regions.iter().any(|r| r.layer != 0) { return -3; }
        Some(regions.iter().map(|r| Rect{x:r.x,y:r.y,width:r.width,height:r.height}).collect())
    };
    if receipt == 0 || stopping() || bs::bs_surface_info(id).owner == 0 { return -3; }
    PRESENTED.with(|timelines| { timelines.entry(chain).or_insert(Some(0)); });
    let image = unsafe {image.read()};
    let frame = PUBLISHED_FRAMES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if matches!(frame, 1 | 2 | 5 | 10 | 30) || frame % 60 == 0 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: desktop-window-present id={id} frame={frame} extent={}x{} mailbox={mailbox}",
            image.width, image.height
        ));
    }
    let displaced=UPDATES.with(|updates| {
        let mut previous=if mailbox && matches!(updates.back(),Some(Update::Frame(w,c,_,true,_,_,_)) if *w==id && *c==chain){
            updates.pop_back()
        }else{None};
        // Union skipped mailbox damage with the new publication's damage so
        // incremental updates stay tight instead of collapsing to full body.
        let damage = match &mut previous {
            Some(Update::Frame(_, _, _, _, _, _, prev_damage)) => merge_present_damage(prev_damage.take(), damage),
            _ => damage,
        };
        updates.push_back(Update::Frame(id,chain,receipt,mailbox,SDL_APPLICATION.load(Ordering::Acquire),image,damage));
        previous
    });
    if let Some(Update::Frame(_,_,_,_,_,old,_))=displaced {unsafe{(old.release)(old.owner)};}
    else {shell_owner().notify_compositor();}
    0
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_frame_retire(id:u64,chain:usize){
    PRESENTED.with(|timelines| timelines.remove(&chain));
    push(Update::Retire(id,chain));
}

#[derive(Clone, Copy)]
struct Submission {
    chain: usize,
    receipt: u64,
    frame: bs::BsFrame,
    committed: bool,
}

fn clip_damage(rect: Rect, surface: BsSurface) -> Option<BsDamage> {
    let edge = |start: i32, size: u32, limit: u32|
        (i64::from(start) + i64::from(size)).clamp(0, i64::from(limit)) as u32;
    let damage = BsDamage {
        left: rect.x.max(0) as u32, top: rect.y.max(0) as u32,
        right: edge(rect.x, rect.width, surface.width),
        bottom: edge(rect.y, rect.height, surface.height),
    };
    (damage.left < damage.right && damage.top < damage.bottom).then_some(damage)
}

// The queue retains the pixels. Only its per-window head can enter DerpL,
// so a later FIFO publication or chain cannot steal an earlier receipt.
// Err means retry, None is an unmapped or inactive retained scene update.
fn pace(id: u64, chain: usize, receipt: u64, regions: Option<&[Rect]>, now: u64)
    -> Result<Option<bs::BsFrame>, ()>
{
    SESSION.with(|session| {
        if session.stopping { return Ok(None); }
        let Some(client) = session.clients.get_mut(&id) else { return Ok(None) };
        if let Some(submission) = client.flight
            && !submission.committed && (submission.chain, submission.receipt) == (chain, receipt) {
            return Ok(Some(submission.frame));
        }
        let surface = bs::bs_surface_info(id).surface;
        if !surface.visible || surface.minimized || surface.workspace != bs::bs_input_state().workspace {
            return Ok(None);
        }
        if client.pending != Some((chain, receipt)) {
            let input = core::mem::take(&mut client.input_ns);
            let mut sequence = 0;
            if let Some(regions) = regions {
                for &rect in regions {
                    if let Some(damage) = clip_damage(rect, surface) {
                        sequence = bs::bs_frame_request(id, now, input, damage);
                    }
                }
            }
            if sequence == 0 {
                let full = BsDamage { left: 0, top: 0, right: surface.width, bottom: surface.height };
                sequence = bs::bs_frame_request(id, now, input, full);
            }
            if sequence == 0 { return Ok(None); }
            client.pending = Some((chain, receipt));
        }
        let frame = bs::bs_frame_take(id, now);
        if frame.sequence == 0 { return Err(()); }
        client.pending = None;
        client.flight = Some(Submission { chain, receipt, frame, committed: false });
        Ok(Some(frame))
    })
}

// WSI acknowledgements and timing have different lifetimes. In particular
// hidden no-op receipts must unblock the producer without recording latency.
fn finish_frame(id: u64, client: &mut Client, displayed: bool, ns: u64) {
    let Some(submission) = client.flight else { return };
    let result = bs::bs_present_complete(id, submission.frame.sequence, ns);
    if result.sequence == 0 { return; }
    client.flight = None;
    if submission.chain == 0 {
        SOFTWARE_RECEIPTS.with(|receipts| receipts.remove(&submission.receipt));
    }
    if displayed && result.sampled {
        crate::ux_trace::record(ns, 67, id, result.sequence, result.latency_ns);
    }
}

pub(crate) fn complete_publication(chain: usize, receipt: u64, displayed: bool, ns: u64) {
    presented(chain, receipt);
    SESSION.with(|session| {
        for (&id, client) in &mut session.clients {
            if client.flight.is_some_and(|f| f.chain == chain && f.receipt == receipt) {
                finish_frame(id, client, displayed, ns);
                break;
            }
        }
    });
}

fn commit_frame(id: u64, chain: usize, receipt: u64) -> Option<u64> {
    SESSION.with(|session| {
        let flight = session.clients.get_mut(&id)?.flight.as_mut()?;
        if (flight.chain, flight.receipt) != (chain, receipt) || flight.committed { return None; }
        flight.committed = true;
        if chain == 0 {
            flight.receipt = flight.frame.sequence;
            SOFTWARE_RECEIPTS.with(|receipts| receipts.insert(flight.receipt, false));
        }
        Some(flight.receipt)
    })
}

// The original two-argument WSI callback also acknowledges publications
// with no affected outputs. Drain these without attributing display latency.
// A timestamped completion consumes its flight immediately.
fn observe_receipts(now: u64) {
    SESSION.with(|session| {
        for (&id, client) in &mut session.clients {
            if let Some(f) = client.flight && f.committed {
                let ready = if f.chain == 0 {
                    SOFTWARE_RECEIPTS.with(|receipts| receipts.get(&f.receipt) == Some(&true))
                } else {
                    aluminos_desktop_present_status(f.chain, f.receipt) != 1
                };
                if ready { finish_frame(id, client, false, now); }
            }
            // A retirement can overtake a pending, not-yet-due paint.
            // Consume it at its original deadline, without a display sample.
            if let Some((chain, receipt)) = client.pending && chain != 0
                && aluminos_desktop_present_status(chain, receipt) != 1 {
                let frame = bs::bs_frame_take(id, now);
                if frame.sequence != 0 {
                    bs::bs_present_complete(id, frame.sequence, now);
                    client.pending = None;
                }
            }
        }
    });
}

// Tokens outlive queued work without borrowing a producer's C pointer. A late
// flip or retire can never acknowledge a new swapchain at a recycled address.
static PRESENTED: LocalLock<BTreeMap<usize, Option<u64>>> = LocalLock::new(BTreeMap::new());
static SOFTWARE_RECEIPTS: LocalLock<BTreeMap<u64, bool>> = LocalLock::new(BTreeMap::new());
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_chain_open() -> usize {
    static NEXT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1)).unwrap_or(0)
}

#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_present_status(chain: usize, receipt: u64) -> i32 {
    PRESENTED.with(|timelines| match timelines.get(&chain) {
        Some(Some(done)) => i32::from(*done < receipt), // VK_NOT_READY / VK_SUCCESS
        _ => -1_000_001_004, // VK_ERROR_OUT_OF_DATE_KHR
    })
}

pub(crate) fn presented(chain: usize, receipt: u64) {
    if chain == 0 {
        SOFTWARE_RECEIPTS.with(|receipts| {
            if let Some(done) = receipts.get_mut(&receipt) { *done = true; }
        });
        return;
    }
    PRESENTED.with(|timelines| {
        if let Some(Some(done)) = timelines.get_mut(&chain) { *done = (*done).max(receipt); }
    });
}

fn reject(chain: usize) {
    PRESENTED.with(|timelines| {
        if let Some(status) = timelines.get_mut(&chain) { *status = None; }
    });
}

#[derive(Default)]
pub(crate) struct Windows {
    mapped: BTreeMap<u64,(WindowId,usize,u8)>,
    requested: BTreeMap<u64,Rect>,
    positions: BTreeMap<u64,(i32,i32)>,
    fullscreen: alloc::collections::BTreeSet<u64>,
    client_decorated: alloc::collections::BTreeSet<u64>,
    hidden: alloc::collections::BTreeSet<u64>,
    subsurfaces: BTreeMap<u64,(u64,Rect,bool)>,
    subsurface_chains: BTreeMap<u64,usize>,
    titles: BTreeMap<u64,alloc::string::String>,
}
impl Windows {
    fn accepts_software(&self, id: u64) -> bool {
        !self.hidden.contains(&id) && !self.subsurfaces.contains_key(&id)
            && !self.mapped.get(&id).is_some_and(|&(_, chain, _)| chain != 0)
    }

    fn retire_window(&mut self, desktop: &mut aluminos_desktop::Desktop, id: u64,
                     window: WindowId, chain: usize, snapshot: Option<aluminos_scene::Image>) -> bool {
        // Snapshot collection dropped the state lock. Only the matching
        // adoption may now release the GPU content and resume software paints.
        let Some(entry) = self.mapped.get_mut(&id) else { return false };
        if entry.0 != window || entry.1 != chain { return false; }
        if let Err(err) = desktop.replace_content_quiet(window, snapshot) {
            crate::application_runtime::record(format_args!("desktop window={id} replace_content_quiet failed: {err:?}"));
            return false;
        }
        entry.1 = 0;
        true
    }

    pub(crate) fn application(&self, window: WindowId) -> Option<u8> {
        self.mapped.values().find_map(|&(w, _, app)| (w == window).then_some(app))
    }
    pub(crate) fn native_id(&self, window:WindowId)->Option<u64>{
        self.mapped.iter().find_map(|(&id,&(w,_,_))|(w==window).then_some(id))
    }
    pub(crate) fn title(&self, window: WindowId) -> Option<&str> {
        let id = self.native_id(window)?;
        self.titles.get(&id).map(alloc::string::String::as_str).filter(|t| !t.is_empty())
    }
}
static CLOSE_REQUESTS:LocalLock<alloc::collections::BTreeSet<u64>>=LocalLock::new(alloc::collections::BTreeSet::new());
pub(crate) fn route_window_command(id:u64,command:crate::browser_input::Command)->crate::browser_input::Dispatch {
    use crate::browser_input::{Command,Dispatch};
    let owner = shell_owner();
    let focused = owner.state(|s| {
        sync_session(s);
        s.desktop.focused().and_then(|w| s.sdl_windows.native_id(w))
    });
    let mut event=Input{window:id,time:owner.application_time(),..Default::default()};
    match command {
        Command::ViewFocus{active,..}=>{
            SESSION.with(|session| session.transition(|session| {
                if active {
                    if focused == Some(id) && bs::bs_focus(id) {
                        session.shell_focus = false;
                    }
                } else if session.focus() == id {
                    session.shell_focus = true;
                }
            }));
            return Dispatch::Completed;
        }
        Command::ViewKey{key,state,..}=>{
            if state==aluminos_input::KeyState::Repeat{return Dispatch::Completed;}
            event.kind=1;event.code=crate::native_application::scancode(key);
            event.flags=u32::from(state==aluminos_input::KeyState::Pressed);
        }
        Command::ViewPointer{kind:kind @ (0|1),button,x,y,..}=>{
            event.x=x as f32;event.y=y as f32;
            event.kind=3;event.flags=u32::from(kind==0);
            event.code=match button {1=>1,2=>3,4=>2,8=>4,16=>5,_=>return Dispatch::Rejected(3)};
        }
        Command::ViewPointer{kind:2,x,y,..}=>{event.kind=2;event.x=x as f32;event.y=y as f32;}
        Command::ViewPointer{kind:4|6,dx,dy,..}=>{event.kind=4;event.x=dx as f32/120.;event.y=-(dy as f32)/120.;}
        Command::ViewResize{width,height,..}=>{event.kind=7;event.geometry.width=width;event.geometry.height=height;}
        _=>return Dispatch::Completed,
    }
    SESSION.with(|session| {
        let info = bs::bs_surface_info(id);
        if info.owner == 0 || session.stopping { return Dispatch::Completed; }
        if event.kind == 1 && session.focus() != id { return Dispatch::Completed; }
        if let Command::ViewPointer { x, y, .. } = command {
            let surface = info.surface;
            if session.pointer_target(surface.x.saturating_add(x), surface.y.saturating_add(y)) != id {
                return Dispatch::Completed;
            }
        }
        if event.kind == 2 {
            if session.relative_target() == id { return Dispatch::Completed; }
            if let Some(last) = session.events.back_mut()
                && last.kind == 2 && last.flags == 0 && last.window == id {
                *last = event;
                INPUT_EPOCH.fetch_add(1, Ordering::Release);
                return Dispatch::Completed;
            }
        }
        if session.events.len() >= 256 { return Dispatch::Busy; }
        if let Command::ViewPointer { kind, buttons, .. } = command {
            if let Some(client) = session.clients.get_mut(&id) { client.buttons = buttons; }
            let seat = bs::bs_input_state();
            if kind == 0 && seat.focus == id && seat.capture == 0 {
                if !bs::bs_capture(id, false) { return Dispatch::Completed; }
            } else if kind == 1 && buttons == 0 && !session.relative {
                bs::bs_release_capture(id);
            }
        }
        session.enqueue(event);
        Dispatch::Completed
    })
}
pub(crate) fn next_window_input()->Option<Input>{SESSION.with(Session::dequeue)}
pub(crate) fn request_close(id:u64) {
    CLOSE_REQUESTS.with(|state| state.insert(id));
    INPUT_EPOCH.fetch_add(1,Ordering::Release);
}
pub(crate) fn take_close(id:u64)->bool {
    CLOSE_REQUESTS.with(|state| state.remove(&id))
}
// Only the browser event loop owns Interaction. The dedicated GPU thread
// never borrows it, even when it is responsible for input and window updates.
pub(crate) fn sync_clipboard(owner: &BrowserOwner) {
    if CLIPBOARD_PUSH_PENDING.load(Ordering::Acquire) {
        let text = {
            let shared = SHARED_CLIPBOARD.lock();
            CLIPBOARD_PUSH_PENDING.store(false, Ordering::Release);
            shared.clone()
        };
        let generation = owner.with_interaction(|i| {
            let cb = i.clipboard();
            match text {
                Some(s) => cb.set(s),
                None => cb.clear(),
            }
            cb.generation()
        });
        CLIPBOARD_LAST_GEN.store(generation, Ordering::Release);
    } else {
        let generation = owner.with_interaction(|i| i.clipboard().generation());
        if generation != CLIPBOARD_LAST_GEN.load(Ordering::Acquire) {
            let text = owner.with_interaction(|i| i.clipboard().paste());
            let mut shared = SHARED_CLIPBOARD.lock();
            // A concurrent producer wins over this older snapshot.
            if !CLIPBOARD_PUSH_PENDING.load(Ordering::Acquire) {
                *shared = text;
                CLIPBOARD_LAST_GEN.store(generation, Ordering::Release);
            }
        }
    }
}

pub(crate) fn tick(owner:&BrowserOwner)->bool {
    if crate::browser_guest::shutdown_requested() { begin_shutdown(); }
    observe_receipts(owner.application_time());
    owner.state(|s| sync_session(s));
    // Handle Resume out-of-band before queued Update::Frame entries so a
    // mailbox frame waiting for window_output_ready can never deadlock
    // SCANOUT == RESTORING.
    if RESUME_PENDING.swap(false, Ordering::AcqRel) {
        if let Err(error) = owner.with_gpu(|gpu| gpu.restore_desktop_queue()) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: desktop restore_desktop_queue warning: {error}"
            ));
        }
        SCANOUT.store(DESKTOP, Ordering::Release);
        owner.state(|s| { s.desktop.invalidate_all(); s.render(); });
        return true;
    }
    // A blocked head only holds back its own window. Try each window at
    // most once per tick and stop after one successful update for input fairness.
    let mut blocked = alloc::vec::Vec::new();
    let budget = UPDATES.with(|state| state.len());
    for _ in 0..budget {
        let Some((index, update, retired)) = UPDATES.with(|state| {
            let index = state.iter().position(|u| !blocked.contains(&u.window()))?;
            let update = state.remove(index)?;
            let retired = matches!(&update, Update::Frame(w,c,..)
                if state.iter().skip(index).any(|u| matches!(u, Update::Retire(id, chain) if w==id && c==chain)));
            Some((index, update, retired))
        }) else { break; };
        let id = update.window();
        if apply_update(owner, index, update, retired) {
            // Software desktops service one publication on each owner poll.
            // Wakes may coalesce while a burst of windows is being published.
            if has_pending_updates() { owner.notify_input(); }
            return true;
        }
        blocked.push(id);
    }
    false
}

fn apply_update(owner: &BrowserOwner, index: usize, update: Update, retired: bool) -> bool {
    let mut focus = None;
    match update {
        Update::Fullscreen(id,enabled)=>owner.state(|s|{
            let windows=&mut s.sdl_windows;
            if enabled {windows.fullscreen.insert(id);} else {windows.fullscreen.remove(&id);}
            if let Some(&(window,_,_))=windows.mapped.get(&id) {
                if let Err(err) = s.desktop.set_fullscreen(window,enabled) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_fullscreen({enabled}) failed: {err:?}"));
                } else if s.desktop.has_damage() {
                    s.render();
                }
            }
        }),
        Update::ClientDecorated(id,enabled)=>owner.state(|s|{
            let changed = if enabled {
                s.sdl_windows.client_decorated.insert(id)
            } else {
                s.sdl_windows.client_decorated.remove(&id)
            };
            if changed && let Some(&(window,_,_))=s.sdl_windows.mapped.get(&id) {
                let was_csd = s.desktop.is_client_decorated(window);
                if let Err(err) = s.desktop.set_client_decorated(window, enabled) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_client_decorated({enabled}) failed: {err:?}"));
                } else {
                    if was_csd != enabled && !s.desktop.is_fullscreen(window)
                        && let Some(current) = s.desktop.bounds(window)
                    {
                        let title = s.desktop.title_height();
                        let target = if enabled {
                            Rect {
                                y: current.y.saturating_add(title as i32),
                                height: current.height.saturating_sub(title).max(1),
                                ..current
                            }
                        } else {
                            Rect {
                                y: current.y.saturating_sub(title as i32),
                                height: current.height.saturating_add(title),
                                ..current
                            }
                        };
                        if let Ok(bounds) = aluminos_desktop::shell::fit_on_output_for(
                            target,
                            aluminos_desktop::shell::active_output(&s.desktop),
                            s.desktop.panel_height(),
                            if enabled { 0 } else { title },
                        ) {
                            let app = s.window_registry.live().find(|(_,_,w,_,_)| *w == window).map(|(app,_,_,_,_)| app);
                            if let Some(app) = app {
                                let _ = s.window_registry.set_bounds(&mut s.desktop, app, bounds);
                            }
                        }
                    }
                    if enabled {
                        s.decoration_views.retain(|_, w| *w != window);
                    }
                    s.shell_revision += 1;
                    if s.desktop.has_damage() {
                        s.render();
                    }
                }
            }
        }),
        Update::Position(id, x, y) => owner.state(|s| {
            s.sdl_windows.positions.insert(id, (x, y));
        }),
        Update::Visible(id, visible) => owner.state(|s| {
            if visible {
                s.sdl_windows.hidden.remove(&id);
                return;
            }
            s.sdl_windows.hidden.insert(id);
            set_relative_pointer(id, false);
            if let Some((w, _, _)) = s.sdl_windows.mapped.remove(&id) {
                let app = s.window_registry.live().find(|(_, _, window, _, _)| *window == w).map(|(app, _, _, _, _)| app);
                if let Some(app) = app {
                    if let Ok(close) = s.window_registry.begin_close(app) {
                        let _ = s.window_registry.finish_close(&mut s.desktop, close, true);
                    }
                }
                focus = Some(s.desktop.focused());
                s.shell_revision += 1;
                s.render();
            }
        }),
        Update::Subsurface { id, parent, rect, visible } => owner.state(|s| {
            let previous = s.sdl_windows.subsurfaces.insert(id, (parent, rect, visible));
            if let Some((old_parent, _, _)) = previous && old_parent != parent {
                if let Some(&(pw, _, _)) = s.sdl_windows.mapped.get(&old_parent) {
                    let _ = s.desktop.remove_subsurface(pw, id);
                    if s.desktop.has_damage() { s.render(); }
                }
            }
            if (!visible || rect.width == 0 || rect.height == 0)
                && let Some(&(pw, _, _)) = s.sdl_windows.mapped.get(&parent)
            {
                let _ = s.desktop.remove_subsurface(pw, id);
                if s.desktop.has_damage() { s.render(); }
            }
        }),
        Update::BeginMove(id)=>owner.state(|s|{
            if let Some(&(window,_,_))=s.sdl_windows.mapped.get(&id) {
                if s.desktop.begin_move(window) == Ok(true) {
                    SESSION.with(|session| {
                        session.relative = false;
                        bs::bs_release_capture(id);
                        if bs::bs_focus(id) { bs::bs_capture(id, true); }
                    });
                }
            }
        }),
        Update::Title(id,title)=>owner.state(|s|{
            let changed = if title.is_empty() {
                s.sdl_windows.titles.remove(&id).is_some()
            } else if s.sdl_windows.titles.get(&id).map(alloc::string::String::as_str) != Some(title.as_str()) {
                s.sdl_windows.titles.insert(id, title);
                true
            } else {
                false
            };
            if changed && s.sdl_windows.mapped.contains_key(&id) {
                s.shell_revision += 1;
            }
        }),
        Update::Resume=>{
            if let Err(error) = owner.with_gpu(|gpu| gpu.restore_desktop_queue()) {
                crate::application_runtime::log_line(format_args!(
                    "AluminOS: desktop restore_desktop_queue warning: {error}"
                ));
            }
            SCANOUT.store(DESKTOP,Ordering::Release);
            owner.state(|s|{s.desktop.invalidate_all();s.render()});
        }
        Update::Frame(id,chain,receipt,mailbox,application,image,damage)=>{
            let width=image.width;
            let height=image.height;
            let closed = retired || stopping() || bs::bs_surface_info(id).owner == 0;
            let (subsurface, hidden, parent_mapped) = owner.state(|s| {
                let sub = s.sdl_windows.subsurfaces.get(&id).copied();
                let parent_mapped = sub.and_then(|(p, _, _)| s.sdl_windows.mapped.get(&p).map(|e| e.0));
                (sub, s.sdl_windows.hidden.contains(&id), parent_mapped)
            });
            let drop_acknowledged = !closed && match subsurface {
                Some((_, rect, visible)) => !visible || rect.width == 0 || rect.height == 0 || parent_mapped.is_none(),
                None => hidden,
            };
            let blocked = mailbox && !closed && !drop_acknowledged && !owner.state(|s| {
                let window = parent_mapped.or_else(|| s.sdl_windows.mapped.get(&id).map(|entry| entry.0));
                s.window_output_ready(window)
            });
            let admission = if closed || drop_acknowledged || blocked { Ok(None) }
                else { pace(id, chain, receipt, damage.as_deref(), owner.application_time()) };
            let blocked = blocked || admission.is_err();
            let taken = admission.ok().flatten();
            // An imported publication may still be waiting for its fence.
            // Keep an already taken sequence paired with those exact pixels.
            let mailbox = mailbox && taken.is_none();
            let frame=match if closed { Err(0) } else if drop_acknowledged { Err(2) } else if blocked { Err(1) } else { owner.import_window_image(&image) } {
                Ok(frame)=>frame.with_opaque_alpha(),
                Err(error)=>{
                    let image=if error==1 {
                        let displaced=UPDATES.with(|state|{
                            if mailbox && let Some(Update::Frame(w,c,_,true,_,_,new_damage))=state.get_mut(index)
                                && *w==id && *c==chain {
                                *new_damage=merge_present_damage(damage, new_damage.take());
                                Some(image)
                            } else {
                                state.insert(index, Update::Frame(id,chain,receipt,mailbox,application,image,damage));
                                None
                            }
                        });
                        let Some(image)=displaced else{return false;};
                        image
                    } else if error == 2 {
                        image
                    } else {
                        reject(chain);
                        if !closed {
                            crate::application_runtime::record(format_args!("desktop window={id} import error={error}"));
                        }
                        image
                    };
                    if error != 1 {
                        complete_publication(chain, receipt, false, owner.application_time());
                    }
                    unsafe{(image.release)(image.owner)};
                    return true;
                }
            };
            let mut adopted = false;
            let merged = taken.map(|f| Rect {
                x: f.damage.left as i32, y: f.damage.top as i32,
                width: f.damage.right - f.damage.left, height: f.damage.bottom - f.damage.top,
            });
            let damage = if damage.is_some() && merged.is_some() { Some(merged.as_slice()) }
                else { damage.as_deref() };
            owner.state(|s|{
                if let Some((parent_id, rect, visible)) = s.sdl_windows.subsurfaces.get(&id).copied() {
                    if !visible || rect.width == 0 || rect.height == 0 {
                        presented(chain, receipt);
                        adopted = true;
                        return;
                    }
                    let Some(&(parent_window, _, _)) = s.sdl_windows.mapped.get(&parent_id) else {
                        presented(chain, receipt);
                        adopted = true;
                        return;
                    };
                    if let Err(err) = s.desktop.set_subsurface_gpu_content(parent_window, id, rect, frame, damage) {
                        crate::application_runtime::record(format_args!("desktop subsurface={id} parent={parent_id} failed: {err:?}"));
                        return;
                    }
                    s.sdl_windows.subsurface_chains.insert(id, chain);
                    commit_frame(id, chain, receipt);
                    s.window_publication(parent_window, chain, receipt);
                    adopted = true;
                    s.render();
                    return;
                }
                if s.sdl_windows.hidden.contains(&id) {
                    presented(chain, receipt);
                    adopted = true;
                    return;
                }
                let fullscreen=s.sdl_windows.fullscreen.contains(&id);
                let csd=s.sdl_windows.client_decorated.contains(&id);
                let title = if csd { 0 } else { s.desktop.title_height() };
                if !s.sdl_windows.mapped.contains_key(&id) {
                    let (px, py) = s.sdl_windows.positions.get(&id).copied().unwrap_or((0, 0));
                    let bounds=Rect{x:px,y:py,width,height:height.saturating_add(title)};
                    let Ok(bounds)=aluminos_desktop::shell::fit_on_output_for(
                        bounds,
                        aluminos_desktop::shell::active_output(&s.desktop),
                        s.desktop.panel_height(),
                        title,
                    ) else {
                        crate::application_runtime::record(format_args!("desktop window={id} fit_on_output failed for {width}x{height}"));
                        return;
                    };
                    let initial_bounds = if csd && bounds.height < s.desktop.title_height() {
                        Rect { height: s.desktop.title_height(), ..bounds }
                    } else {
                        bounds
                    };
                    let Ok(app)=s.window_registry.create(&mut s.desktop,aluminos_desktop::shell::WindowRole::Application,initial_bounds,Color::rgba(0,0,0,255)) else {
                        crate::application_runtime::record(format_args!("desktop window={id} registry create failed"));
                        return;
                    };
                    let Some(w)=s.window_registry.window(app) else {
                        crate::application_runtime::record(format_args!("desktop window={id} missing registered window"));
                        return;
                    };
                    if csd {
                        let _ = s.desktop.set_client_decorated(w, true);
                        if initial_bounds != bounds {
                            let _ = s.window_registry.set_bounds(&mut s.desktop, app, bounds);
                        }
                    }
                    let source = crate::shell_native::launch_workspace(application >> 8);
                    let app_name = match application as u8 {
                        3 => "vkquake.desktop",
                        5 => "win64.desktop",
                        _ => "camera.desktop",
                    };
                    if let Some(rule) = s.desktop.launch_rule(source, app_name, None, None).cloned() {
                        if s.desktop.route_launched_window(w, &rule).is_ok() {
                            if let Err(err) = s.window_registry.observe_bounds(&s.desktop, app) {
                                crate::application_runtime::record(format_args!("desktop window={id} observe_bounds failed: {err:?}"));
                            }
                        }
                    }
                    s.shell_revision+=1;
                    if fullscreen {
                        if let Err(err) = s.desktop.set_fullscreen(w,true) {
                            crate::application_runtime::record(format_args!("desktop window={id} initial fullscreen failed: {err:?}"));
                        }
                    }
                    if let Err(err) = s.desktop.focus_window(w) {
                        crate::application_runtime::record(format_args!("desktop window={id} initial focus failed: {err:?}"));
                    }
                    crate::application_runtime::record(format_args!("desktop SDL window={id} frame={width}x{height}"));
                    focus = Some(s.desktop.focused());
                    s.sdl_windows.mapped.insert(id, (w,chain,application as u8));
                } else if !fullscreen {
                    let w = s.sdl_windows.mapped[&id].0;
                    if let Some(current) = s.desktop.bounds(w)
                        && (current.width != width || current.height != height.saturating_add(title))
                    {
                        let target = Rect { x: current.x, y: current.y, width, height: height.saturating_add(title) };
                        if let Ok(bounds) = aluminos_desktop::shell::fit_on_output_for(
                            target,
                            aluminos_desktop::shell::active_output(&s.desktop),
                            s.desktop.panel_height(),
                            title,
                        ) {
                            let app = s.window_registry.live().find(|(_,_,window,_,_)| *window == w).map(|(app,_,_,_,_)| app);
                            if let Some(app) = app && s.window_registry.set_bounds(&mut s.desktop, app, bounds).is_ok() {
                                s.shell_revision += 1;
                            }
                        }
                    }
                }
                let Some(entry) = s.sdl_windows.mapped.get_mut(&id) else { return; };
                if let Err(err) = s.desktop.set_configured_gpu_content(entry.0,frame,0,damage) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_configured_gpu_content failed: {err:?}"));
                    return;
                }
                entry.1=chain;
                let window = entry.0;
                if taken.is_none() {
                    sync_session(s);
                    let _ = pace(id, chain, receipt, damage, owner.application_time());
                }
                commit_frame(id, chain, receipt);
                s.window_publication(window, chain, receipt);
                adopted = true;
                s.render();
            });
            if !adopted {
                reject(chain);
                complete_publication(chain, receipt, false, owner.application_time());
            }
        }
        Update::SoftwareFrame(id,application,requested,image)=>{
            if stopping() || bs::bs_surface_info(id).owner == 0 { return true; }
            let mut publication = None;
            let mut blocked = false;
            let mut image = Some(image);
            owner.state(|s|{
                if !s.sdl_windows.accepts_software(id) { return; }
                let fullscreen=s.sdl_windows.fullscreen.contains(&id);
                let csd=s.sdl_windows.client_decorated.contains(&id);
                let title = if csd { 0 } else { s.desktop.title_height() };
                let outer = Rect { y:requested.y.saturating_sub(title as i32),
                    height:requested.height.saturating_add(title), ..requested };
                let Ok(bounds)=aluminos_desktop::shell::fit_on_output_for(
                    outer,
                    aluminos_desktop::shell::active_output(&s.desktop),
                    s.desktop.panel_height(),
                    title,
                ) else { return; };
                if !s.sdl_windows.mapped.contains_key(&id) {
                    let initial_bounds = if csd && bounds.height < s.desktop.title_height() {
                        Rect { height: s.desktop.title_height(), ..bounds }
                    } else {
                        bounds
                    };
                    let Ok(app)=s.window_registry.create(&mut s.desktop,aluminos_desktop::shell::WindowRole::Application,initial_bounds,Color::rgba(0,0,0,255)) else {
                        return;
                    };
                    let Some(w)=s.window_registry.window(app) else { return; };
                    if csd {
                        let _ = s.desktop.set_client_decorated(w, true);
                        if initial_bounds != bounds {
                            let _ = s.window_registry.set_bounds(&mut s.desktop, app, bounds);
                        }
                    }
                    let source = crate::shell_native::launch_workspace(application >> 8);
                    let app_name = match application as u8 {
                        3 => "vkquake.desktop",
                        5 => "win64.desktop",
                        _ => "camera.desktop",
                    };
                    if let Some(rule) = s.desktop.launch_rule(source, app_name, None, None).cloned() {
                        if s.desktop.route_launched_window(w, &rule).is_ok() {
                            let _ = s.window_registry.observe_bounds(&s.desktop, app);
                        }
                    }
                    s.shell_revision+=1;
                    if fullscreen { let _ = s.desktop.set_fullscreen(w,true); }
                    let _ = s.desktop.focus_window(w);
                    focus = Some(s.desktop.focused());
                    s.sdl_windows.mapped.insert(id, (w,0,application as u8));
                    s.sdl_windows.requested.insert(id, requested);
                } else if !fullscreen && s.sdl_windows.requested.get(&id) != Some(&requested) {
                    // Repeated paints must not undo a user drag. Only an
                    // application geometry change requests new placement.
                    let w = s.sdl_windows.mapped[&id].0;
                    let app = s.window_registry.live().find(|(_,_,window,_,_)|*window==w).map(|(app,_,_,_,_)| app);
                    if let Some(app) = app && s.window_registry.set_bounds(&mut s.desktop, app, bounds).is_ok() {
                        s.sdl_windows.requested.insert(id, requested);
                        s.shell_revision+=1;
                    }
                }
                sync_session(s);
                let Some(&(window, _, _)) = s.sdl_windows.mapped.get(&id) else { return; };
                if pace(id, 0, 0, None, owner.application_time()).is_err() {
                    blocked = true;
                    return;
                }
                let Some(pixels) = image.take() else { return };
                if let Err(err) = s.desktop.set_configured_content(window, pixels, 0) {
                    if let Some(receipt) = commit_frame(id, 0, 0) {
                        publication = Some((receipt, false));
                    }
                    crate::application_runtime::record(format_args!("desktop window={id} set_configured_content failed: {err:?}"));
                    return;
                }
                let visible = s.desktop.has_damage() && !s.desktop.window_is_occluded(window)
                    && !s.output_suspended();
                if let Some(receipt) = commit_frame(id, 0, 0) {
                    if visible && owner.has_gpu() { s.window_publication(window, 0, receipt); }
                    else { publication = Some((receipt, visible)); }
                }
                if s.desktop.has_damage() && (owner.has_gpu() || !visible) { s.render(); }
            });
            if blocked && let Some(image) = image {
                UPDATES.with(|q| {
                    if !matches!(q.get(index), Some(Update::SoftwareFrame(w,..)) if *w == id) {
                        q.insert(index, Update::SoftwareFrame(id, application, requested, image));
                    }
                });
                return false;
            }
            if let Some((receipt, visible)) = publication {
                // CPU desktops run on the browser owner. Its synchronous
                // presentation path returns only after the display accepts it.
                if visible { owner.composition_changed(); }
                complete_publication(0, receipt, visible, owner.application_time());
            }
        }
        Update::Retire(id,chain)=>{
            // Query target window/subsurface screen rect without holding the
            // state lock across GPU snapshot / lease collection.
            enum RetireTarget {
                None,
                Subsurface(WindowId, Rect),
                Window(WindowId, Rect),
            }
            let target = owner.state(|s| {
                if s.sdl_windows.subsurface_chains.get(&id) == Some(&chain) {
                    if let Some(&(parent_id, rect, _)) = s.sdl_windows.subsurfaces.get(&id)
                        && let Some(&(pw, _, _)) = s.sdl_windows.mapped.get(&parent_id)
                        && let Some(bounds) = s.desktop.bounds(pw)
                    {
                        let frameless = s.desktop.is_fullscreen(pw) || s.desktop.is_client_decorated(pw);
                        let inset = if frameless { 0 } else { s.desktop.title_height() };
                        let screen = Rect {
                            x: bounds.x.saturating_add(rect.x),
                            y: bounds.y.saturating_add(inset as i32).saturating_add(rect.y),
                            width: rect.width,
                            height: rect.height,
                        };
                        return RetireTarget::Subsurface(pw, screen);
                    }
                    s.sdl_windows.subsurface_chains.remove(&id);
                    return RetireTarget::None;
                }
                if let Some(&(w, current, _)) = s.sdl_windows.mapped.get(&id) && current == chain
                    && let Some(bounds) = s.desktop.bounds(w)
                {
                    let frameless = s.desktop.is_fullscreen(w) || s.desktop.is_client_decorated(w);
                    let inset = if frameless { 0 } else { s.desktop.title_height() };
                    let body = Rect {
                        x: bounds.x,
                        y: bounds.y.saturating_add(inset as i32),
                        width: bounds.width,
                        height: bounds.height.saturating_sub(inset),
                    };
                    return RetireTarget::Window(w, body);
                }
                RetireTarget::None
            });
            let snapshot = match target {
                RetireTarget::None => None,
                RetireTarget::Subsurface(_, rect) | RetireTarget::Window(_, rect) => {
                    owner.has_gpu().then(|| owner.with_gpu(|gpu| gpu.snapshot_rect(rect))).flatten()
                }
            };
            let released = owner.state(|s| match target {
                RetireTarget::None => false,
                RetireTarget::Subsurface(pw, _) => {
                    if s.sdl_windows.subsurface_chains.get(&id) == Some(&chain) {
                        s.sdl_windows.subsurface_chains.remove(&id);
                        let _ = s.desktop.replace_subsurface_quiet(pw, id, snapshot);
                        true
                    } else {
                        false
                    }
                }
                RetireTarget::Window(w, _) =>
                    s.sdl_windows.retire_window(&mut s.desktop, id, w, chain, snapshot),
            });
            if released && owner.has_gpu() {
                let _ = owner.with_gpu(|gpu| gpu.collect_gpu_images());
            }
        }
        Update::Close(id)=>owner.state(|s|{
            CLOSED_WINDOWS.with(|set| set.remove(&id));
            set_relative_pointer(id, false);
            s.sdl_windows.fullscreen.remove(&id);
            s.sdl_windows.client_decorated.remove(&id);
            s.sdl_windows.hidden.remove(&id);
            s.sdl_windows.requested.remove(&id);
            s.sdl_windows.positions.remove(&id);
            s.sdl_windows.titles.remove(&id);
            if let Some(chain) = s.sdl_windows.subsurface_chains.remove(&id) {
                reject(chain);
            }
            if let Some((parent_id, _, _)) = s.sdl_windows.subsurfaces.remove(&id)
                && let Some(&(pw, _, _)) = s.sdl_windows.mapped.get(&parent_id)
            {
                if s.desktop.remove_subsurface(pw, id).is_ok() && s.desktop.has_damage() {
                    s.render();
                }
            }
            if let Some((w,chain,_))=s.sdl_windows.mapped.remove(&id){
                if chain != 0 { reject(chain); }
                let app = s.window_registry.live().find(|(_,_,window,_,_)|*window==w).map(|(app,_,_,_,_)| app);
                if let Some(app) = app {
                    match s.window_registry.begin_close(app) {
                        Ok(close) => {
                            if let Err(err) = s.window_registry.finish_close(&mut s.desktop,close,true) {
                                crate::application_runtime::record(format_args!("desktop window={id} finish_close failed: {err:?}"));
                            }
                        }
                        Err(err) => {
                            crate::application_runtime::record(format_args!("desktop window={id} begin_close failed: {err:?}"));
                        }
                    }
                }
                take_close(id);
                focus = Some(s.desktop.focused());
                s.shell_revision+=1;
                s.render();
            }
        }),
    }
    owner.state(|s| sync_session(s));
    if let Some(window) = focus { owner.workspace_focus(window); }
    true
}

#[cfg(test)]
mod session_tests {
    use super::*;

    // Shutdown is terminal. Exercise the complete boot lifetime in one test.
    #[test]
    fn native_session_lifetime() {
        let publisher = bs::bs_producer_start();
        assert_ne!(publisher, 0);
        let g = Geometry { x: 10, y: 80, width: 200, height: 100 };
        let a = register(1, g, 60_000);
        let b = register(2, g, 0);
        assert!(a != 0 && b > a);
        configure_direct(a, g, false, Some(true));
        configure_direct(b, g, false, Some(true));
        assert_eq!(direct_input(), (b, false));
        configure_direct(b, g, false, Some(false));
        assert_eq!(direct_input(), (a, false));
        // Exclusive direct-scanout windows live outside desktop's windowed list:
        // compositor sync must not steal focus back to the shell while exclusive.
        SCANOUT.store(EXCLUSIVE, Ordering::Release);
        let empty_desktop = aluminos_desktop::Desktop::new(1024, 768).unwrap();
        project_windows(&empty_desktop, &Windows::default());
        assert_eq!(direct_input(), (a, false));
        SCANOUT.store(DESKTOP, Ordering::Release);
        unregister(b);
        while let Some(e) = next_window_input() { assert_eq!(e.window, a); }

        let mut desktop = aluminos_desktop::Desktop::new(1024, 768).unwrap();
        let bounds = Rect { x: g.x, y: g.y, width: g.width, height: g.height };
        let w = desktop.add_window(bounds, Color::rgba(0, 0, 0, 255)).unwrap();
        let mut windows = Windows::default();
        windows.mapped.insert(a, (w, 0, 5));
        desktop.focus_window(w).unwrap();
        project_windows(&desktop, &windows);
        set_relative_pointer(a, true);
        assert_eq!(direct_input(), (a, true));
        queue_direct(Input { window: a, kind: 3, flags: 1, code: 1, ..Default::default() });
        let down = next_window_input().unwrap();
        assert_eq!((down.kind, down.flags), (3, 1));
        for _ in 0..256 {
            queue_direct(Input { window: a, kind: 2, flags: 1, ..Default::default() });
        }
        let initial = desktop.active_workspace(0);
        desktop.switch_workspace(0, initial + 1).unwrap();
        project_windows(&desktop, &windows);
        assert_eq!(bs::bs_input_state().capture, 0);
        let up = next_window_input().unwrap();
        assert_eq!((up.kind, up.flags, up.code), (3, 0, 1));
        assert_eq!(next_window_input().unwrap().kind, 5);
        assert!(next_window_input().is_none());
        desktop.switch_workspace(0, initial).unwrap();
        desktop.focus_window(w).unwrap();
        project_windows(&desktop, &windows);
        assert_eq!(direct_input(), (a, false));
        set_relative_pointer(a, true);
        desktop.minimize_group(w).unwrap();
        project_windows(&desktop, &windows);
        assert_eq!(direct_input(), (0, false));
        desktop.select_group_tab(w).unwrap();
        project_windows(&desktop, &windows);
        assert_eq!(direct_input(), (a, false));

        set_relative_pointer(a, true);
        desktop.move_focused_to_workspace(0, initial + 1).unwrap();
        project_windows(&desktop, &windows);
        assert_eq!(bs::bs_input_state().capture, 0);
        desktop.focus_window(w).unwrap();
        project_windows(&desktop, &windows);
        let child = register(2, g, 60_000);
        let rect = Rect { x: 2, y: 1, width: 66, height: 22 };
        set_relative_pointer(a, true);
        windows.subsurfaces.insert(child, (a, rect, true));
        project_windows(&desktop, &windows);
        assert_eq!(direct_input(), (a, true));
        let base = bs::bs_surface_info(a).surface;
        set_relative_pointer(a, false);
        assert_eq!(SESSION.with(|s| s.pointer_target(base.x + 5, base.y + 3)), a);
        assert!(pace(child, 7, 1, None, 50).unwrap().is_some());
        assert_eq!(commit_frame(child, 7, 1), Some(1));
        complete_publication(7, 1, true, 55);
        unregister(child);
        windows.subsurfaces.clear();

        while next_window_input().is_some() {}
        queue_direct(Input { window: a, kind: 1, code: 4, flags: 1, time: 87, ..Default::default() });
        assert_eq!(next_window_input().unwrap().time, 87);
        let damage = [Rect { x: -2, y: 3, width: 12, height: 4 },
            Rect { x: 50, y: 1, width: 5, height: 4 }];
        let frame = pace(a, 9, 1, Some(&damage), 100).unwrap().unwrap();
        assert_eq!(frame.input_ns, 87);
        assert_eq!(frame.damage, BsDamage { left: 0, top: 1, right: 55, bottom: 7 });
        assert_eq!(pace(a, 9, 1, None, 101).unwrap(), Some(frame));
        assert_eq!(commit_frame(a, 9, 1), Some(1));
        assert!(pace(a, 0, 0, None, 102).is_err());
        complete_publication(8, 1, true, 104);
        assert!(pace(a, 0, 0, None, 105).is_err());
        complete_publication(9, 1, true, 106);
        windows.mapped.insert(a, (w, 9, 5));
        assert!(!windows.retire_window(&mut desktop, a, w, 8, None));
        assert!(!windows.accepts_software(a));
        assert!(windows.retire_window(&mut desktop, a, w, 9, None));
        assert!(windows.accepts_software(a));
        let due = bs::bs_next_deadline(107, 0, u64::MAX);
        assert!(due > 107 && pace(a, 0, 0, None, due - 1).is_err());
        let next = pace(a, 0, 0, None, due).unwrap().unwrap();
        assert!(next.sequence > frame.sequence);
        assert_eq!(commit_frame(a, 0, 0), Some(next.sequence));
        complete_publication(0, next.sequence, false, due);
        set_relative_pointer(a, true);
        unregister(a);
        assert_eq!(bs::bs_input_state().capture, 0);
        assert!(next_window_input().is_none());

        let ids: alloc::vec::Vec<_> = (0..128).map(|_| register(1, g, 0)).collect();
        assert!(ids.iter().all(|&id| id > a));
        assert_eq!(register(1, g, 0), 0);
        let tickets: alloc::vec::Vec<_> = (1..128).map(|_| bs::bs_producer_start()).collect();
        assert!(tickets.iter().all(|&ticket| ticket > publisher));
        assert_eq!(bs::bs_producer_start(), 0);
        for ticket in tickets { assert!(bs::bs_producer_join(ticket)); }
        begin_shutdown();
        assert_eq!(register(1, g, 60_000), 0);
        assert!(!can_retire_gpu());
        assert!(bs::bs_producer_join(publisher));
        assert!(!can_retire_gpu());
        for id in ids { unregister(id); }
        assert!(can_retire_gpu());
    }
}
