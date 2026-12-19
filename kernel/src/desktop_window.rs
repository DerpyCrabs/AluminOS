//! Native window to desktop compositor. A queued frame owns one producer
//! reference until imported or rejected. Only the compositor edits its scene.
use alloc::collections::{BTreeMap,VecDeque};
use core::ffi::c_void;
use crate::local_lock::LocalLock;
use aluminos_scheduler::Thread;
use crate::mesa_gpu::PublishedGpuImage;
use crate::native_window::{Geometry,Input,Output};
use crate::derpl_bridge as bs;
use aluminos_desktop::native_abi_ffi::*;
use crate::browser_owner::{BrowserOwner,shell_owner};
use aluminos_desktop::WindowId;
use aluminos_scene::{Color,Rect};

#[derive(Clone,Copy)]
enum Endpoint {
    Software(Output),
    Nvidia { owner:usize, info:crate::nvidia_gsp_init::RenderInfo, mode:Output },
    Intel {
    scanout:Option<usize>, owner:usize, snapshot:crate::intel_application::Snapshot,
    mode:Output,
    }
}
// The compositor owns immutable HWCONFIG until all application workers join.
unsafe impl Send for Endpoint {}
static ENDPOINT:LocalLock<Option<Endpoint>>=LocalLock::new(None);
pub(crate) fn install(scanout:Option<usize>,owner:*mut c_void,snapshot:crate::intel_application::Snapshot,
    timing:aluminos_display::edid::Timing) {
    let mode=Output{geometry:Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().unwrap()};
    ENDPOINT.with(|endpoint| {
        assert!(endpoint.replace(Endpoint::Intel{scanout,owner:owner as usize,snapshot,mode}).is_none());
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
use core::sync::atomic::{AtomicU64, Ordering};


static SHARED_CLIPBOARD:spin::Mutex<Option<alloc::string::String>>=spin::Mutex::new(None);
static CLIPBOARD_PUSH_PENDING:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
static CLIPBOARD_LAST_GEN:AtomicU64=AtomicU64::new(0);
pub(crate) fn set_ui_scale_percent(percent: u32) {
    loop {
        let shell = nsa_shell();
        if nsa_settings(shell.revision, shell.theme, percent)
            || shell.revision == u64::MAX || shell.layout == u64::MAX { break; }
    }
}
pub(crate) fn ui_scale_percent() -> u32 { nsa_shell().scale }
pub(crate) fn desktop_dpi() -> u32 { nsa_dpi() }

pub(crate) fn clipboard_get()->Option<alloc::string::String>{
    SHARED_CLIPBOARD.lock().clone()
}

static CLIPBOARD_REVISION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn clipboard_revision() -> u64 {
    CLIPBOARD_REVISION.load(Ordering::Acquire)
}

pub(crate) fn clipboard_set(text:Option<alloc::string::String>){
    update_clipboard(None,text);
}

pub(crate) fn clipboard_set_if_current(revision:u64,text:Option<alloc::string::String>)->u64 {
    update_clipboard(Some(revision),text)
}

fn update_clipboard(expected:Option<u64>,text:Option<alloc::string::String>)->u64 {
    let revision = {
        let mut shared = SHARED_CLIPBOARD.lock();
        if let Some(old)=expected && clipboard_revision()!=old {return old;}
        *shared = text;
        CLIPBOARD_PUSH_PENDING.store(true, Ordering::Release);
        CLIPBOARD_REVISION.fetch_add(1,Ordering::AcqRel).wrapping_add(1)
    };
    if endpoint().is_some() {
        shell_owner().wake_foreground();
    }
    revision
}

// Keep the kernel bridge ABI checked while the compositor uses native receipts.
const _: fn(u64, bs::BsFrame) -> bool = bs::dw_submit;
const _: fn(u64, usize, u64) -> Option<bs::BsFrame> = bs::dw_retry;

fn key() -> u64 { nsa_runtime().provider }
fn rect(r: Rect) -> NsaRect { NsaRect { x:r.x,y:r.y,width:r.width,height:r.height } }
fn scene(r: NsaRect) -> Rect { Rect { x:r.x,y:r.y,width:r.width,height:r.height } }

pub(crate) fn register(owner: u64, g: Geometry, _refresh: u32) -> u64 {
    if stopping() { return 0; }
    nsa_window_create(key(),owner,g.into())
}

pub(crate) fn unregister(id: u64) {
    let rt=nsa_runtime();
    if nsa_destroy(rt.provider,rt.owner,id) {
        nsa_retire_window(rt.provider,id,nsa_window(rt.provider,id).surface);
    }
}

pub(crate) fn configure_direct(id: u64, g: Geometry, fullscreen: bool, visible: Option<bool>) {
    let key=key();
    let w=nsa_window(key,id);
    if !fullscreen && !w.fullscreen { nsa_geometry(key,id,g.into()); }
    if let Some(show)=visible { nsa_visible(key,id,show,true); }
}

pub(crate) fn direct_input() -> (u64, bool) {
    let seat=nsa_shell();
    (seat.focus,seat.relative)
}

// Relative motion is summed by the seat. Other coordinates carry SDL float
// bits, including subpixel wheel deltas and scaled absolute positions.
fn enqueue(e:Input)->bool {
    let delta=e.kind==2 && e.flags==1;
    let encode=|v:f32| if delta {v as i32} else {v.to_bits() as i32};
    nsa_input(key(),NsaInput{window:e.window,time:e.time,kind:e.kind,code:e.code,flags:e.flags,
        x:encode(e.x),y:encode(e.y),width:e.geometry.width,height:e.geometry.height})
}
pub(crate) fn queue_direct(event: Input) {
    if nsa_shell().focus == event.window { enqueue(event); }
}
pub(crate) fn set_relative_pointer(id: u64, enabled: bool) {
    nsa_relative(key(),id,enabled);
}
pub(crate) fn sync_session(s: &crate::browser_services::State) {
    project_windows(&s.desktop, &s.sdl_windows);
}

fn project_windows(desktop: &aluminos_desktop::Desktop, windows: &Windows) {
    if windows.mapped.is_empty() && windows.subsurfaces.is_empty() { return; }
    let rt=nsa_runtime();
    if rt.stopping || rt.scanout!=0 { return; }
    let key=rt.provider;
    let layout=desktop.output_layout();
    let output=layout.for_rect(aluminos_desktop::shell::active_output(desktop));
    let workspace=((output as u64)<<8)|u64::from(desktop.active_workspace(output));
    let old=nsa_shell();
    if old.workspace!=workspace { nsa_workspace(key,workspace); }
    for (&id,&(w,_,_)) in &windows.mapped {
        let Some(bounds)=desktop.content_bounds(w) else { continue; };
        let slot=desktop.window_workspace(w).unwrap_or_default();
        let monitor=layout.for_rect(desktop.bounds(w).unwrap_or(bounds));
        let active=desktop.active_workspace(monitor)==slot;
        let space=if active {workspace} else {((monitor as u64)<<8)|u64::from(slot)};
        let minimized=active && desktop.input_bounds(w).is_none();
        let native=nsa_window(key,id);
        if native.workspace!=space || native.minimized!=minimized { nsa_project(key,id,space,minimized); }
        if !native.fullscreen && native.bounds!=rect(bounds) && native.configure==0 {
            nsa_geometry(key,id,rect(bounds));
        }
    }
    for (&id,&(parent,r,shown)) in &windows.subsurfaces {
        nsa_subsurface(key,id,parent,rect(r),shown && !windows.hidden.contains(&id));
    }
    let focus=desktop.focused().and_then(|w| windows.native_id(w)).unwrap_or(0);
    if old.moving && desktop.pointer_capture().and_then(|w| windows.native_id(w))!=Some(old.capture) {
        nsa_end_move(key,old.capture);
    }
    if nsa_shell().focus!=focus { nsa_focus(key,focus); }
}

pub(crate) fn input_epoch()->u64 { nsa_shell().epoch.wrapping_add(bs::dw_epoch()) }
pub(crate) fn has_pending_input()->bool {
    let s=nsa_shell();
    s.epoch!=s.drained || bs::dw_pending_input()
}
pub(crate) fn mark_input_drained(epoch:u64) {
    let raw=bs::dw_epoch();
    let seat=nsa_shell().epoch;
    if seat.wrapping_add(raw)==epoch { nsa_drained(seat); bs::dw_drained(raw); }
}
#[derive(Default)]
struct FullscreenSeat {
    reports: aluminos_usb::input_queue::Queue,
    keys: crate::shutdown_chord::Keys,
    alt_down: bool,
}
static INPUT:LocalLock<Option<FullscreenSeat>>=LocalLock::new(None);

pub(crate) fn route_input(batches:&mut alloc::vec::Vec<alloc::vec::Vec<aluminos_input::Event>>){
    if batches.is_empty() { return; }
    if scanout_exclusive() {
        let (shutdown, alt_tab) = INPUT.with(|focus| {
            if !scanout_exclusive() { return (false, false); }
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
            bs::dw_input();
            (shutdown, alt_tab)
        });
        if alt_tab { release_scanout(); }
        if shutdown { crate::browser_guest::request_shutdown(); }
        return;
    }
    // Windowed FPS relative-mouse mode: intercept unclamped relative deltas
    // before the desktop cursor clamps at screen edges.
    let now = shell_owner().application_time();
    let seat=nsa_shell();
    if seat.relative {
            let rel_window=seat.capture;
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
                queue_direct(Input {window:rel_window,time:now,kind:2,flags:1,
                    x:dx as f32,y:dy as f32,..Default::default()});
            }
    }
}

pub(crate) fn poll_input(sink:&mut dyn aluminos_input::InputSink){
    let reports = INPUT.with(|focus| focus.as_mut().map(|seat| core::mem::take(&mut seat.reports)));
    if let Some(mut reports) = reports {
        reports.drain(aluminos_usb::input_queue::MAX_BATCHES + 1, sink);
    }
}
pub(crate) fn scanout_requested()->bool { nsa_runtime().scanout != 0 }
pub(crate) fn scanout_exclusive()->bool { nsa_runtime().scanout == 2 }
pub(crate) fn release_scanout(){
    if nsa_scanout_release(nsa_runtime().generation) {
        crate::arch::runtime::set_gpu_priority(false);
        INPUT.with(Option::take);
        shell_owner().notify_input();
    }
}
pub(crate) fn suspend_scanout(mut retired:impl FnMut()->Result<bool,i32>)->Result<bool,i32>{
    let claim=nsa_runtime();
    if claim.scanout==1 && retired()? && nsa_scanout_resolve(claim.generation,true) {
        crate::arch::runtime::set_gpu_priority(true);
        if !scanout_exclusive() { crate::arch::runtime::set_gpu_priority(false); }
    }
    Ok(claim.scanout!=0)
}
pub(crate) fn claim_or_hold_scanout()->bool{
    let owner=shell_owner();
    let deadline=owner.application_time().saturating_add(2_000_000_000);
    while nsa_runtime().scanout==3 {
        if owner.application_time()>=deadline {return false;}
        owner.notify_compositor();
        crate::smp_runtime::homes().current().unwrap().yield_now();
    }
    let generation=nsa_scanout_request(key(),owner.application_time());
    if generation==0 {return false;}
    owner.notify_compositor();
    loop {
        let claim=nsa_runtime();
        if claim.generation!=generation {return false;}
        if claim.scanout!=1 {return claim.scanout==2;}
        if nsa_scanout_timeout(generation,owner.application_time()) {return false;}
        crate::smp_runtime::homes().current().unwrap().yield_now();
    }
}
#[path = "../../apps/camera/frame.rs"]
mod camera_frame;

#[unsafe(no_mangle)]
extern "C" fn aluminos_camera_present(token: u64, id: u64, bounds: Geometry) -> i32 {
    if stopping() { return -1; }
    if bounds.width == 0 || bounds.height == 0 { return 0; }
    let Some((width, height, frame)) = crate::usb_device::camera_frame(token) else { return -1; };
    if frame.is_empty() { return 0; }
    let Geometry { x, y, width: w, height: h } = bounds;
    let Some(pixels) = camera_frame::render(&frame, width, height, w, h) else { return -1; };
    publish_software_frame(id, Rect { x, y, width: w, height: h }, pixels, false);
    1
}

pub(crate) fn launch_camera()->bool {
    unsafe extern "C" {fn aluminos_camera_launch(source:u64)->bool;}
    matches!(endpoint(),Some(Endpoint::Intel{..}|Endpoint::Nvidia{..})) && unsafe{aluminos_camera_launch(crate::shell_native::aluminos_shell_launch_source_v1())}
}
pub(crate) fn stopping() -> bool { bs::dw_stopping() }

pub(crate) fn begin_shutdown() {
    if !stopping() {
        bs::dw_shutdown();
        bs::bs_shutdown_begin();
        release_scanout();
    }
}

pub(crate) fn can_retire_gpu() -> bool {
    stopping() && bs::bs_can_retire_gpu() && crate::native_application::retired() && !has_pending_updates()
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_start(application: u32, source: u64)->bool {
    let Some(e)=endpoint() else{return false};
    match crate::application_runtime::launch(application,source,matches!(e,Endpoint::Software(_))) {
        1 => {}
        2 => return true,
        _ => return false,
    }
    match e {
        Endpoint::Software(mode)=>crate::native_application::start_software_desktop(mode),
        Endpoint::Intel{scanout,owner,snapshot,mode}=>crate::native_application::start_desktop(scanout,owner as *mut c_void,snapshot,mode),
        Endpoint::Nvidia{owner,info,mode}=>{
            crate::native_application::start_nvidia_desktop(owner as *mut c_void,info,mode)
        }
    }
    true
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_stop(){
    // A second Win64 caller must not observe another ticket's last-stop result.
    static STOP: LocalLock<()> = LocalLock::new(());
    let (ticket,last)=STOP.with(|_| (nsa_stop_ticket(key()),nsa_runtime().stopping));
    if ticket==0 {return;}
    if last {
        crate::native_application::stop();
        release_scanout();
    }
    crate::application_runtime::join(ticket);
}

enum Update {
    Fullscreen(u64,bool),
    ClientDecorated(u64,bool),
    Position(u64,i32,i32),
    Visible(u64,bool),
    Subsurface { id: u64, parent: u64, rect: Rect, visible: bool },
    BeginMove(u64),
    Frame(u64,u64,PublishedGpuImage),
    SoftwareFrame(u64,u64,alloc::vec::Vec<u8>,bool),
    Retire(u64,usize),
    Close(u64),
    Drain(u64),
}
impl Update {
    fn window(&self) -> u64 {
        match self {
            Self::Frame(id,..) | Self::SoftwareFrame(id,..) | Self::Fullscreen(id,..)
                | Self::ClientDecorated(id,..) | Self::Position(id,..) | Self::Visible(id,..)
                | Self::Subsurface { id, .. } | Self::BeginMove(id)
                | Self::Close(id) | Self::Drain(id) | Self::Retire(id,..) => *id,
        }
    }
}

// Fence polling and release run on the compositor, and the WSI holds each slot
// until its release and fence completion. No producer stack address is queued.
unsafe impl Send for Update {}
static UPDATES:LocalLock<VecDeque<Update>>=LocalLock::new(VecDeque::new());

pub(crate) fn has_pending_updates()->bool{
    nsa_runtime().scanout==3 || EDITS.with(|e| !e.is_empty()) || UPDATES.with(|state| !state.is_empty())
}

fn publish(id:u64,chain:u64,receipt:u64,mailbox:bool,producer:u64,image:NsaRect,regions:&[u64])->u64 {
    let key=key();
    let w=nsa_window(key,id);
    let slot=nsa_slot_create(key,id,w.surface,chain,producer,0);
    if slot==0 {return 0;}
    let token=nsa_publish(key,id,w.surface,chain,receipt,slot,receipt,mailbox,w.configure,image,regions);
    if token==0 {nsa_slot_destroy(key,id,slot);}
    else {crate::win64_runtime::cp2077::first_publish(id,image.width,image.height);}
    token
}
pub(crate) fn publish_gpu_frame(id:u64,requested:Rect,image:PublishedGpuImage) {
    let mut pending=Some(image);
    if endpoint().is_some() && !stopping() {
        UPDATES.with(|q| {
            let token=publish(id,0,0,false,pending.as_ref().unwrap().owner as u64,rect(requested),&[]);
            if token!=0 {q.push_back(Update::Frame(id,token,pending.take().unwrap()));}
        });
    }
    if let Some(image)=pending {crate::linux_vulkan::discard(image);}
    else {shell_owner().notify_compositor();}
}
pub(crate) fn publish_software_frame(id:u64,requested:Rect,bgra:alloc::vec::Vec<u8>,resizable:bool){
    if endpoint().is_none() || stopping() {return;}
    let producer=bgra.as_ptr() as u64;
    UPDATES.with(|q| {
        let token=publish(id,0,0,false,producer,rect(requested),&[]);
        if token==0 {return;}
        if let Some(Update::SoftwareFrame(previous,old,..))=q.back() && *previous==id {
            let displaced=nsa_frame(*old);
            if displaced.phase==3 {
                release_frame(displaced);
                q.pop_back();
            }
        }
        q.push_back(Update::SoftwareFrame(id,token,bgra,resizable));
    });
    shell_owner().notify_input();
}
fn push(update:Update){
    UPDATES.with(|state| state.push_back(update));
    shell_owner().notify_input();
}
pub(crate) fn fullscreen(id:u64,enabled:bool){push(Update::Fullscreen(id,enabled));}
pub(crate) fn client_decorated(id:u64,enabled:bool){push(Update::ClientDecorated(id,enabled));}
pub(crate) fn set_position(id:u64,x:i32,y:i32){push(Update::Position(id,x,y));}
pub(crate) fn set_visible(id:u64,visible:bool){
    if nsa_visible(key(),id,visible,false) {push(Update::Visible(id,visible));}
}
pub(crate) fn set_subsurface(id:u64,parent:u64,rect:Rect,visible:bool){
    if nsa_subsurface(key(),id,parent,self::rect(rect),visible) {
        push(Update::Subsurface { id, parent, rect, visible });
    }
}
pub(crate) fn begin_move(id:u64){push(Update::BeginMove(id));}
pub(crate) fn set_title(id:u64,title:alloc::string::String){queue_title(id,title.as_bytes());}
pub(crate) fn queue_title(id:u64,bytes:&[u8]){
    if EDITS.with(|edits| {
        let token=nsa_edit(key(),id,false,bytes);
        if token==0 {return false;}
        edits.insert(token,id);
        true
    }) {shell_owner().notify_input();}
}
pub(crate) fn close(id:u64){
    let rt=nsa_runtime();
    if nsa_destroy(rt.provider,rt.owner,id) {
        EDITS.with(|edits| edits.retain(|_,window| *window!=id));
        unmap(id);
    }
}
pub(crate) fn unmap(id:u64){
    set_visible(id, false);
    push(Update::Close(id));
}
#[repr(C)]
struct PresentRect { x:i32, y:i32, width:u32, height:u32, layer:u32 }
// The Mesa constructor calls chain_open synchronously without an argument.
// Bind the minted handle to the calling thread only for that callback.
static OPENING:LocalLock<BTreeMap<u64,u64>>=LocalLock::new(BTreeMap::new());
pub(crate) fn open_presenter(key:u64,id:u64,surface:u64,create:impl FnOnce()->i32)->i32 {
    let thread=crate::smp_runtime::homes().current().unwrap().current_id().get();
    let chain=nsa_chain_open(key,id,surface);
    if chain==0 {return -3;}
    OPENING.with(|m|assert!(m.insert(thread,chain).is_none()));
    let result=create();
    if OPENING.with(|m|m.remove(&thread)).is_some() || result!=0 {
        nsa_chain_retire(key,id,chain);
        nsa_chain_finish(key,id,chain,true);
    }
    result
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_chain_open() -> usize {
    let thread=crate::smp_runtime::homes().current().unwrap().current_id().get();
    OPENING.with(|m|m.remove(&thread).unwrap_or(0) as usize)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_desktop_frame_publish(id:u64,chain:usize,receipt:u64,mailbox:bool,image:*const PublishedGpuImage,rectangles:*const PresentRect,count:u32)->i32 {
    if image.is_null() || chain==0 || receipt==0 || stopping() {return -3;}
    let mut words=alloc::vec::Vec::new();
    if (1..=64).contains(&count) && !rectangles.is_null() {
        if words.try_reserve_exact(count as usize * 5).is_err() {return -1;}
        for r in unsafe {core::slice::from_raw_parts(rectangles,count as usize)} {
            words.extend([r.x as u64,r.y as u64,r.width as u64,r.height as u64,r.layer as u64]);
        }
    }
    let image=unsafe {image.read()};
    let extent=NsaRect{width:image.width,height:image.height,..Default::default()};
    let token=UPDATES.with(|q|{
        let token=publish(id,chain as u64,receipt,mailbox,image.owner as u64,extent,&words);
        if token!=0 {q.push_back(Update::Frame(id,token,image));}
        token
    });
    if token==0 {return -3;}
    // Diagnostic numbering spans swapchains. Wait receipts are chain-local.
    static PUBLISHED: AtomicU64 = AtomicU64::new(0);
    let next=|v:u64| v.checked_add(1).unwrap_or(1);
    let frame=next(PUBLISHED.try_update(Ordering::Relaxed,Ordering::Relaxed,|v|Some(next(v))).unwrap());
    if matches!(frame, 1 | 2 | 5 | 10 | 30) || frame % 60 == 0 {
        crate::application_runtime::log_line(format_args!(
            "AluminOS: desktop-window-present id={id} frame={frame} extent={}x{} mailbox={mailbox}",
            extent.width, extent.height
        ));
    }
    shell_owner().notify_compositor();
    0
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_frame_retire(id:u64,chain:usize){
    if nsa_chain_retire(key(),id,chain as u64) {push(Update::Retire(id,chain));}
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_present_status(chain: usize, receipt: u64) -> i32 {
    nsa_status(chain as u64,receipt)
}

fn release_frame(f:NsaFrame) {
    let key=key();
    assert!(nsa_retire_frame(key,f.token,true,!f.fence_done));
    assert_ne!(nsa_slot_destroy(key,f.id,f.slot),0);
}

// take scans all windows. A reservation for a different payload remains
// paired with its token until that window's earlier scene commands run.
fn reserve(token:u64,now:u64)->Option<NsaFrame> {
    let key=key();
    let mut f=nsa_frame(token);
    while f.token!=0 && f.phase==0 {
        let next=nsa_take(key,now,&[]);
        if next.token==0 {return None;}
        if next.token==token {return Some(next);}
        f=nsa_frame(token);
    }
    (f.token!=0).then_some(f)
}

// Only the compositor associates its scene receipts with native windows.
static FLIGHTS:LocalLock<BTreeMap<u64,(usize,u64)>>=LocalLock::new(BTreeMap::new());
fn cancel_publication(id:u64,chain:Option<usize>) {
    if let Some((c,r))=FLIGHTS.with(|m|m.get(&id).copied()) && chain.is_none_or(|v|v==c) {
        presented(c,r);
    }
}
fn commit_frame(f:NsaFrame,result:i32)->bool {
    let key=key();
    if !nsa_commit(key,f.token,result) {
        if result==0 && nsa_commit(key,f.token,-1) {release_frame(f);}
        return false;
    }
    if nsa_frame(f.token).phase==3 {release_frame(f);return false;}
    if result==0 {FLIGHTS.with(|m|m.insert(f.id,(f.chain as usize,f.receipt)));}
    result==0
}

pub(crate) fn complete_publication(chain: usize, receipt: u64, displayed: bool, ns: u64) {
    let key=key();
    if !nsa_complete(key,chain as u64,receipt,displayed,ns) {return;}
    let mut after=0;
    loop {
        let f=nsa_pending_release(key,after);
        if f.token==0 {return;}
        if f.chain==chain as u64 && f.receipt==receipt {
            FLIGHTS.with(|m|m.remove(&f.id));
            if displayed { crate::win64_runtime::cp2077::first_present(f.id, f.image.width, f.image.height); }
            if displayed && f.input_ns!=0 {
                crate::ux_trace::record(ns,67,f.id,f.sequence,ns-f.input_ns);
            }
            release_frame(f);
            return;
        }
        after=f.token;
    }
}
pub(crate) fn presented(chain: usize, receipt: u64) {
    complete_publication(chain,receipt,false,shell_owner().application_time());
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
pub(crate) fn route_window_command(id:u64,command:crate::browser_input::Command)->crate::browser_input::Dispatch {
    use crate::browser_input::{Command,Dispatch};
    let owner = shell_owner();
    let focused = owner.state(|s| {
        sync_session(s);
        s.desktop.focused().and_then(|w| s.sdl_windows.native_id(w))
    });
    if let Command::ViewFocus{active,..}=command {
        if active && focused==Some(id) {nsa_focus(key(),id);}
        else if !active && nsa_shell().focus==id {nsa_focus(key(),0);}
    }
    let time=owner.application_time();
    if crate::linux_runtime::wayland::handles_window(id) {
        return crate::linux_runtime::wayland::route_command(id,command,(time/1_000_000) as u32);
    }
    let mut event=Input{window:id,time,..Default::default()};
    match command {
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
    let key=key();
    let w=nsa_window(key,id);
    if w.id==0 || w.closed || stopping() {return Dispatch::Completed;}
    if event.kind==1 && nsa_shell().focus!=id {return Dispatch::Completed;}
    if let Command::ViewPointer{x,y,..}=command {
        if nsa_pointer_target(w.bounds.x.saturating_add(x),w.bounds.y.saturating_add(y))!=id
            || event.kind==2 && nsa_shell().relative {return Dispatch::Completed;}
    }
    if event.kind==7 {
        let request=if w.fullscreen {w.bounds} else {
            NsaRect{width:event.geometry.width,height:event.geometry.height,..w.bounds}
        };
        if nsa_configure(key,id,request)==0 {return Dispatch::Rejected(3);}
    }
    if enqueue(event) {Dispatch::Completed} else {Dispatch::Busy}
}
pub(crate) fn next_window_input()->Option<Input>{
    let key=key();
    let e=nsa_poll(key);
    if e.kind==0 {return None;}
    let mut geometry=Geometry::default();
    if e.kind==7 {
        let w=nsa_window(key,e.window);
        if (w.request.width,w.request.height)==(e.width,e.height) {nsa_ack_configure(key,e.window,w.configure);}
        geometry=Geometry{x:e.x,y:e.y,width:e.width,height:e.height};
    }
    let delta=e.kind==2 && e.flags==1;
    let decode=|v:i32| if delta {v as f32} else {f32::from_bits(v as u32)};
    let (x,y)=if e.kind==7 {(0.,0.)} else {(decode(e.x),decode(e.y))};
    Some(Input{window:e.window,time:e.time,kind:e.kind,code:e.code,flags:e.flags,x,y,geometry})
}
pub(crate) fn request_close(id:u64) {
    if crate::linux_runtime::wayland::request_close(id) {
        shell_owner().notify_input();
        return;
    }
    nsa_input(key(),NsaInput{window:id,kind:6,..Default::default()});
}
// Single-window callers can still ask for a particular close. The SDL
// multi-window poll receives the same prioritized event directly.
pub(crate) fn take_close(id:u64)->bool {
    if let Some(close)=crate::linux_runtime::wayland::take_close(id) {return close;}
    let key=key();
    let mut i=0;
    loop {
        let w=nsa_window_at(key,i);
        if w.id==0 {return false;}
        if w.close_requested && !w.closed {return w.id==id && nsa_poll(key).kind==6;}
        i+=1;
    }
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
                CLIPBOARD_REVISION.fetch_add(1, Ordering::Release);
                CLIPBOARD_LAST_GEN.store(generation, Ordering::Release);
            }
        }
    }
}

static EDITS:LocalLock<BTreeMap<u64,u64>>=LocalLock::new(BTreeMap::new());
fn apply_titles(owner:&BrowserOwner) {
    let key=key();
    while let Some(id)=EDITS.with(|edits| {
        if edits.is_empty() {return None;}
        edits.remove(&nsa_apply_edit(key))
    }) {
        let mut bytes=alloc::vec![0;nsa_read_edit(key,id,false,false,&mut [])];
        let n=nsa_read_edit(key,id,false,false,&mut bytes);
        bytes.truncate(n);
        let Ok(title)=alloc::string::String::from_utf8(bytes) else {continue;};
        owner.state(|s| {
            let titles=&mut s.sdl_windows.titles;
            if titles.get(&id).map_or("",|t|t.as_str())==title {return;}
            if title.is_empty() {titles.remove(&id);} else {titles.insert(id,title);}
            if s.sdl_windows.mapped.contains_key(&id) {s.shell_revision+=1;}
        });
    }
}

pub(crate) fn tick(owner:&BrowserOwner)->bool {
    if owner.has_gpu() {crate::linux_vulkan::observe_desktop();}
    if crate::browser_guest::shutdown_requested() { begin_shutdown(); }
    crate::linux_runtime::wayland::pump_from_desktop((owner.application_time()/1_000_000) as u32);
    apply_titles(owner);
    if stopping() || nsa_runtime().stopping {
        let pending=FLIGHTS.with(|m|m.values().copied().collect::<alloc::vec::Vec<_>>());
        for (chain,receipt) in pending {presented(chain,receipt);}
    }
    owner.state(|s| sync_session(s));
    // Handle Resume out-of-band before queued Update::Frame entries so a
    // mailbox frame waiting for window_output_ready can never deadlock
    // SCANOUT == RESTORING.
    let rt=nsa_runtime();
    if rt.scanout==3 {
        if let Err(error) = owner.with_gpu(|gpu| gpu.restore_desktop_queue()) {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: desktop restore_desktop_queue warning: {error}"
            ));
        }
        nsa_restored(rt.generation);
        crate::native_application::finish_stop();
        owner.state(|s| { s.desktop.invalidate_all(); s.render(); });
        return true;
    }
    // A blocked head only holds back its own window. Try each window at
    // most once per tick and stop after one successful update for input fairness.
    let mut blocked = alloc::vec::Vec::new();
    let budget = UPDATES.with(|state| state.len());
    for _ in 0..budget {
        let Some((index, update)) = UPDATES.with(|state| {
            let index = state.iter().position(|u| !blocked.contains(&u.window()))?;
            let update = state.remove(index)?;
            Some((index, update))
        }) else { break; };
        let id = update.window();
        if apply_update(owner, index, update) {
            // Software desktops service one publication on each owner poll.
            // Wakes may coalesce while a burst of windows is being published.
            if has_pending_updates() { owner.notify_input(); }
            return true;
        }
        blocked.push(id);
    }
    false
}

fn apply_update(owner: &BrowserOwner, index: usize, update: Update) -> bool {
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
                    nsa_begin_move(key(),id);
                }
            }
        }),
        Update::Frame(id,token,image)=>{
            let queued=nsa_frame(token);
            let chain=queued.chain as usize;
            let receipt=queued.receipt;
            let application=nsa_window(key(),id).application;
            let width=queued.image.width;
            let height=queued.image.height;
            let retry=|image| {
                UPDATES.with(|q|q.insert(index,Update::Frame(id,token,image)));
                false
            };
            // The producer retains this allocation until release. Never call
            // the fence or import callbacks under a queue or desktop lock.
            let ready=unsafe{(image.poll_ready)(image.owner)};
            if ready==1 {return retry(image);}
            let blocked=queued.mailbox && queued.phase==0 && !owner.state(|s|{
                let parent=s.sdl_windows.subsurfaces.get(&id).map_or(id,|v|v.0);
                s.window_output_ready(s.sdl_windows.mapped.get(&parent).map(|v|v.0))
            });
            if blocked && !stopping() && !nsa_runtime().stopping {return retry(image);}
            if queued.phase!=3 {nsa_signal(key(),queued.chain,receipt);}
            let Some(taken)=reserve(token,owner.application_time()) else {return retry(image);};
            let imported=if taken.phase==3 || stopping() {Err(2)}
                else if ready!=0 {Err(ready)} else {owner.import_window_image(&image)};
            let frame=match imported {
                Ok(frame)=>frame.with_opaque_alpha(),
                Err(error)=>{
                    if taken.phase==3 {release_frame(taken);}
                    else {
                        commit_frame(taken,error);
                        if error==1 && nsa_frame(token).token!=0 {return retry(image);}
                        if error!=2 {
                            crate::application_runtime::record(format_args!("desktop window={id} import error={error}"));
                        }
                    }
                    unsafe{(image.release)(image.owner)};
                    return true;
                }
            };
            let mut adopted=false;
            let merged=scene(taken.damage);
            let damage=(taken.regions!=0).then_some(core::slice::from_ref(&merged));
            owner.state(|s|{
                if let Some((parent_id, rect, visible)) = s.sdl_windows.subsurfaces.get(&id).copied() {
                    if !visible || rect.width == 0 || rect.height == 0 {
                        commit_frame(taken,2);
                        adopted = true;
                        return;
                    }
                    let Some(&(parent_window, _, _)) = s.sdl_windows.mapped.get(&parent_id) else {
                        commit_frame(taken,2);
                        adopted = true;
                        return;
                    };
                    if let Err(err) = s.desktop.set_subsurface_gpu_content(parent_window, id, rect, frame, damage) {
                        crate::application_runtime::record(format_args!("desktop subsurface={id} parent={parent_id} failed: {err:?}"));
                        return;
                    }
                    s.sdl_windows.subsurface_chains.insert(id, chain);
                    if commit_frame(taken,0) {s.window_publication(parent_window,chain,receipt);}
                    adopted = true;
                    s.render();
                    return;
                }
                if s.sdl_windows.hidden.contains(&id) {
                    commit_frame(taken,2);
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
                if commit_frame(taken,0) {s.window_publication(window,chain,receipt);}
                adopted = true;
                s.render();
            });
            if !adopted {commit_frame(taken,-1);}
        }
        Update::SoftwareFrame(id,token,bgra,resizable)=>{
            let Some(taken)=reserve(token,owner.application_time()) else {
                UPDATES.with(|q|q.insert(index,Update::SoftwareFrame(id,token,bgra,resizable)));
                return false;
            };
            if taken.phase==3 {release_frame(taken);return true;}
            if stopping() {commit_frame(taken,2);return true;}
            let application=nsa_window(key(),id).application;
            let requested=scene(taken.image);
            // Acquire the scene lease on the compositor after frame selection.
            let Ok(image)=aluminos_scene::Frame::from_bgrx(requested.width,requested.height,bgra) else {
                commit_frame(taken,-1);
                return true;
            };
            let mut publication=None;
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
                if s.desktop.is_resizable(window) != resizable {
                    let _ = s.desktop.set_resizable(window, resizable);
                }
                if let Err(err) = s.desktop.set_configured_content(window, image, 0) {
                    crate::application_runtime::record(format_args!("desktop window={id} set_configured_content failed: {err:?}"));
                    return;
                }
                let visible = s.desktop.has_damage() && !s.desktop.window_is_occluded(window)
                    && !s.output_suspended();
                if commit_frame(taken,0) {
                    let receipt=taken.receipt;
                    if visible && owner.has_gpu() { s.window_publication(window, 0, receipt); }
                    else { publication = Some((receipt, visible)); }
                }
                if s.desktop.has_damage() && (owner.has_gpu() || !visible) { s.render(); }
            });
            if nsa_frame(token).phase==1 {commit_frame(taken,2);}
            if let Some((receipt, visible)) = publication {
                // CPU desktops run on the browser owner. Its synchronous
                // presentation path returns only after the display accepts it.
                if visible { owner.composition_changed(); }
                complete_publication(0, receipt, visible, owner.application_time());
            }
        }
        Update::Retire(id,chain)=>{
            cancel_publication(id,Some(chain));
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
            if !nsa_chain_finish(key(),id,chain as u64,true) {
                UPDATES.with(|q|q.insert(index,Update::Retire(id,chain)));
                return false;
            }
        }
        Update::Drain(id)=>{
            let key=key();
            let w=nsa_window(key,id);
            if w.closed && !nsa_retire_window(key,id,w.surface) {
                UPDATES.with(|q|q.push_back(Update::Drain(id)));
                return false;
            }
            crate::native_application::finish_stop();
        }
        Update::Close(id)=>owner.state(|s|{
            cancel_publication(id,None);
            if nsa_window(key(),id).closed {UPDATES.with(|q|q.push_back(Update::Drain(id)));}
            set_relative_pointer(id, false);
            s.sdl_windows.fullscreen.remove(&id);
            s.sdl_windows.client_decorated.remove(&id);
            s.sdl_windows.hidden.remove(&id);
            s.sdl_windows.requested.remove(&id);
            s.sdl_windows.positions.remove(&id);
            s.sdl_windows.titles.remove(&id);
            s.sdl_windows.subsurface_chains.remove(&id);
            if let Some((parent_id, _, _)) = s.sdl_windows.subsurfaces.remove(&id)
                && let Some(&(pw, _, _)) = s.sdl_windows.mapped.get(&parent_id)
            {
                if s.desktop.remove_subsurface(pw, id).is_ok() && s.desktop.has_damage() {
                    s.render();
                }
            }
            if let Some((w,_,_))=s.sdl_windows.mapped.remove(&id){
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

    #[test]
    fn native_session_lifetime() {
        let bounds = NsaRect { width: 800, height: 600, ..Default::default() };
        assert!(nsa_display(0, NsaOutput { bounds, workspace: 1, count: 2, ..Default::default() }));
        let key = nsa_install(42, 2, true);
        assert_eq!(nsa_window_create(key, 7, bounds), 0);
        let id = nsa_window_create(key, 42, bounds);
        let surface = nsa_window(key, id).surface;
        assert!(nsa_visible(key, id, true, true));
        assert_eq!(next_window_input().unwrap().kind, 5);
        assert!(enqueue(Input { window: id, kind: 1, code: 4, flags: 1, ..Default::default() }));
        assert_eq!(next_window_input().unwrap().flags, 1);
        assert!(nsa_workspace(key, 2));
        let up = next_window_input().unwrap();
        assert_eq!((up.kind, up.code, up.flags), (1, 4, 0));
        assert!(nsa_workspace(key, 1));
        request_close(id);
        assert!(take_close(id) && !take_close(id));

        let chain = nsa_chain_open(key, id, surface);
        let token = publish(id, chain, 1, false, 5, bounds, &[795, 590, 12, 14, 0]);
        assert_ne!(token, 0);
        assert!(reserve(token, 10).is_none());
        assert!(nsa_signal(key, chain, 1));
        let frame = reserve(token, 11).unwrap();
        assert_eq!((frame.damage.width, frame.damage.height), (5, 10));
        assert!(!commit_frame(frame, 1));
        let retry = reserve(token, 12).unwrap();
        assert_eq!(frame.sequence, retry.sequence);
        assert!(commit_frame(retry, 0));
        complete_publication(chain as usize, 1, true, 13);
        assert_eq!(nsa_status(chain, 1), 0);
        assert!(nsa_chain_retire(key, id, chain) && nsa_chain_finish(key, id, chain, true));
        assert!(nsa_destroy(key, 42, id) && nsa_retire_window(key, id, surface));
        assert!(nsa_stop(key, false) && nsa_uninstall(key, true, true) && nsa_teardown());
    }
}
