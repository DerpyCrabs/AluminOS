//! SDL producer to desktop compositor. A queued frame owns one producer
//! reference until imported or rejected. Only the compositor edits its scene.
use alloc::collections::{BTreeMap,VecDeque};
use core::ffi::c_void;
use crate::local_lock::LocalLock;
use aluminos_scheduler::Thread;
use crate::mesa_gpu::PublishedGpuImage;
use crate::native_window::{Geometry,Output};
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
pub(crate) fn uninstall(){ENDPOINT.with(Option::take);}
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
static RELATIVE_POINTER_WINDOW:AtomicU64=AtomicU64::new(0);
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

pub(crate) fn set_relative_pointer(id:u64,enabled:bool){
    if enabled {
        RELATIVE_POINTER_WINDOW.store(id,Ordering::Release);
    } else {
        let _ = RELATIVE_POINTER_WINDOW.compare_exchange(id,0,Ordering::AcqRel,Ordering::Acquire);
    }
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
    let rel_window = RELATIVE_POINTER_WINDOW.load(Ordering::Acquire);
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
            WINDOW_INPUT.with(|queue| {
                if let Some(last) = queue.back_mut()
                    && last.kind == 2 && last.flags == 1 && last.window == rel_window
                {
                    last.x += dx as f32;
                    last.y += dy as f32;
                } else if queue.len() < 256 {
                    queue.push_back(crate::native_window::Input {
                        window: rel_window,
                        kind: 2,
                        flags: 1,
                        x: dx as f32,
                        y: dy as f32,
                        ..Default::default()
                    });
                }
                INPUT_EPOCH.fetch_add(1, Ordering::Release);
            });
        }
    }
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
static SDL_REFCOUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_start(application: u32, source: u64)->bool {
    let Some(e)=endpoint() else{return false};
    if application == 0 || (matches!(e,Endpoint::Software(_)) && application != 5) { return false; }
    let tagged = (source << 8) | u64::from(application);
    let cur = SDL_APPLICATION.load(Ordering::Acquire);
    if cur != 0 {
        // Allow concurrent Win64 processes (app 5) to share the active desktop GPU session.
        if (cur & 0xFF) == u64::from(application) && application == 5 {
            SDL_REFCOUNT.fetch_add(1, Ordering::AcqRel);
            return true;
        }
        return false;
    }
    if SDL_APPLICATION.compare_exchange(0, tagged, Ordering::AcqRel, Ordering::Acquire).is_err() {
        let cur = SDL_APPLICATION.load(Ordering::Acquire);
        if (cur & 0xFF) == u64::from(application) && application == 5 {
            SDL_REFCOUNT.fetch_add(1, Ordering::AcqRel);
            return true;
        }
        return false;
    }
    SDL_REFCOUNT.store(1, Ordering::Release);
    CLOSED_WINDOWS.with(|set| set.clear());
    match e {
        Endpoint::Software(mode)=>crate::native_application::start_software_desktop(mode,shell_owner().application_frames()),
        Endpoint::Intel{scanout,owner,snapshot,mode,frames}=>crate::native_application::start_desktop(scanout,owner as *mut c_void,snapshot,mode,frames),
        Endpoint::Nvidia{owner,info,mode}=>{
            crate::native_application::start_nvidia_desktop(owner as *mut c_void,info,mode,shell_owner().application_frames())
        }
    }
    true
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_stop(){
    let prev = SDL_REFCOUNT.try_update(Ordering::AcqRel, Ordering::Acquire, |c| Some(c.saturating_sub(1))).unwrap_or(0);
    if prev > 1 {
        return;
    }
    crate::native_application::stop();
    release_scanout();
    CLOSED_WINDOWS.with(|set| set.clear());
    SDL_APPLICATION.store(0, Ordering::Release);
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
    if id == 0 || width == 0 || height == 0 || endpoint().is_none() { return; }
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
    if !visible { WINDOW_INPUT.with(|queue|queue.retain(|e|e.window!=id)); }
    push(Update::Visible(id,visible));
}
pub(crate) fn set_subsurface(id:u64,parent:u64,rect:Rect,visible:bool){
    push(Update::Subsurface { id, parent, rect, visible });
}
pub(crate) fn begin_move(id:u64){push(Update::BeginMove(id));}
pub(crate) fn set_title(id:u64,title:alloc::string::String){push(Update::Title(id,title));}
pub(crate) fn close(id:u64){
    CLOSED_WINDOWS.with(|set| { set.insert(id); });
    unmap(id);
}
pub(crate) fn unmap(id:u64){
    WINDOW_INPUT.with(|queue|queue.retain(|e|e.window!=id));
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
    if receipt == 0 { return -3; }
    PRESENTED.with(|timelines| { timelines.entry(chain).or_insert(Some(0)); });
    let image = unsafe {image.read()};
    let frame = PUBLISHED_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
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

// Tokens outlive queued work without borrowing a producer's C pointer. A late
// flip or retire can never acknowledge a new swapchain at a recycled address.
static PRESENTED: LocalLock<BTreeMap<usize, Option<u64>>> = LocalLock::new(BTreeMap::new());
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
static WINDOW_INPUT:LocalLock<VecDeque<crate::native_window::Input>>=LocalLock::new(VecDeque::new());
pub(crate) fn route_window_command(id:u64,command:crate::browser_input::Command)->crate::browser_input::Dispatch {
    use crate::{browser_input::{Command,Dispatch},native_window::Input};
    let mut event=Input{window:id,..Default::default()};
    match command {
        Command::ViewFocus{active,..}=>{
            if !active { set_relative_pointer(id, false); }
            event.kind=5;event.flags=u32::from(active);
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
    WINDOW_INPUT.with(|queue|{
        if event.kind==2 && let Some(last)=queue.back_mut() && last.kind==2 && last.window==id {
            *last=event;
        }else{
            if queue.len()>=256{return Dispatch::Busy;}
            queue.push_back(event);
        }
        INPUT_EPOCH.fetch_add(1,Ordering::Release);
        Dispatch::Completed
    })
}
pub(crate) fn next_window_input()->Option<crate::native_window::Input>{WINDOW_INPUT.with(VecDeque::pop_front)}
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
                let _ = s.desktop.begin_move(window);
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
            let closed = retired || CLOSED_WINDOWS.with(|set| set.contains(&id));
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
                        presented(chain, receipt);
                        image
                    } else {
                        reject(chain);
                        if !closed {
                            crate::application_runtime::record(format_args!("desktop window={id} import error={error}"));
                        }
                        image
                    };
                    unsafe{(image.release)(image.owner)};
                    return true;
                }
            };
            let mut adopted = false;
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
                    if let Err(err) = s.desktop.set_subsurface_gpu_content(parent_window, id, rect, frame, damage.as_deref()) {
                        crate::application_runtime::record(format_args!("desktop subsurface={id} parent={parent_id} failed: {err:?}"));
                        return;
                    }
                    s.sdl_windows.subsurface_chains.insert(id, chain);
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
                if let Err(err) = s.desktop.set_configured_gpu_content(entry.0,frame,0,damage.as_deref()) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_configured_gpu_content failed: {err:?}"));
                    return;
                }
                entry.1=chain;
                let window = entry.0;
                s.window_publication(window, chain, receipt);
                adopted = true;
                s.render();
            });
            if !adopted { reject(chain); }
        }
        Update::SoftwareFrame(id,application,requested,image)=>{
            if CLOSED_WINDOWS.with(|set| set.contains(&id)) { return true; }
            owner.state(|s|{
                if s.sdl_windows.hidden.contains(&id) || s.sdl_windows.subsurfaces.contains_key(&id) {
                    return;
                }
                // Never overwrite an active Vulkan/DXGI swapchain with a stray
                // GDI BeginPaint/EndPaint software surface.
                if s.sdl_windows.mapped.get(&id).is_some_and(|&(_, chain, _)| chain != 0) {
                    return;
                }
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
                let Some(entry) = s.sdl_windows.mapped.get_mut(&id) else { return; };
                if let Err(err) = s.desktop.set_configured_content(entry.0, image, 0) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_configured_content failed: {err:?}"));
                    return;
                }
                entry.1=0;
                if s.desktop.has_damage() { s.render(); }
            });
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
                RetireTarget::Window(w, _) => {
                    if let Some(entry) = s.sdl_windows.mapped.get_mut(&id)
                        && entry.0 == w
                        && entry.1 == chain
                    {
                        if let Err(err) = s.desktop.replace_content_quiet(w, snapshot) {
                            crate::application_runtime::record(format_args!("desktop window={id} replace_content_quiet failed: {err:?}"));
                            false
                        } else {
                            entry.1 = 0;
                            true
                        }
                    } else {
                        false
                    }
                }
            });
            if released && owner.has_gpu() {
                let _ = owner.with_gpu(|gpu| gpu.collect_gpu_images());
            }
        }
        Update::Close(id)=>owner.state(|s|{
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
    if let Some(window) = focus { owner.workspace_focus(window); }
    true
}
