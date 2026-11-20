//! SDL producer to desktop compositor. A queued frame owns one producer
//! reference until imported or rejected. Only the compositor edits its scene.
use alloc::collections::{BTreeMap,VecDeque};
use core::ffi::c_void;
use aluminos_scheduler::Thread;
use crate::mesa_gpu::PublishedGpuImage;
use crate::native_window::{Geometry,Output};
use crate::browser_owner::{BrowserOwner,shell_owner};
use aluminos_desktop::WindowId;
use aluminos_scene::{Color,Rect};

#[derive(Clone,Copy)]
enum Endpoint {
    Nvidia { owner:usize, info:crate::nvidia_gsp_init::RenderInfo, mode:Output },
    Intel {
    scanout:Option<usize>, owner:usize, snapshot:crate::intel_application::Snapshot,
    mode:Output, frames:&'static crate::frame_owner::Frames,
    }
}
// The compositor owns immutable HWCONFIG until all application workers join.
unsafe impl Send for Endpoint {}
static ENDPOINT:spin::Mutex<Option<Endpoint>>=spin::Mutex::new(None);
pub(crate) fn install(scanout:Option<usize>,owner:*mut c_void,snapshot:crate::intel_application::Snapshot,
    frames:&'static crate::frame_owner::Frames,timing:aluminos_display::edid::Timing) {
    let mode=Output{geometry:Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().unwrap()};
    crate::arch::runtime::with_local_interrupts_masked(||{
        assert!(ENDPOINT.lock().replace(Endpoint::Intel{scanout,owner:owner as usize,snapshot,frames,mode}).is_none());
    });
}
pub(crate) fn install_nvidia(owner:usize,info:crate::nvidia_gsp_init::RenderInfo,mode:Output){
    crate::arch::runtime::with_local_interrupts_masked(||{
        assert!(ENDPOINT.lock().replace(Endpoint::Nvidia{owner,info,mode}).is_none());
    });
}
pub(crate) fn uninstall(){crate::arch::runtime::with_local_interrupts_masked(||ENDPOINT.lock().take());}
fn endpoint()->Option<Endpoint>{crate::arch::runtime::with_local_interrupts_masked(||*ENDPOINT.lock())}
use core::sync::atomic::{AtomicU8,Ordering};
const DESKTOP:u8=0;
const REQUESTED:u8=1;
const EXCLUSIVE:u8=2;
const RESTORING:u8=3;
static SCANOUT:AtomicU8=AtomicU8::new(DESKTOP);
#[derive(Default)]
struct FullscreenSeat {
    reports: aluminos_usb::input_queue::Queue,
    keys: crate::shutdown_chord::Keys,
}
static INPUT:spin::Mutex<Option<FullscreenSeat>>=spin::Mutex::new(None);

pub(crate) fn route_input(batches:&mut alloc::vec::Vec<alloc::vec::Vec<aluminos_input::Event>>){
    if batches.is_empty() || SCANOUT.load(Ordering::Acquire)!=EXCLUSIVE{return;}
    let shutdown=crate::arch::runtime::with_local_interrupts_masked(||{
        let mut focus=INPUT.lock();
        if SCANOUT.load(Ordering::Acquire)!=EXCLUSIVE{return false;}
        let seat=focus.get_or_insert_with(Default::default);
        let mut shutdown=false;
        for batch in batches.drain(..){
            for event in &batch{shutdown|=seat.keys.observe(*event);}
            seat.reports.push(&batch);
        }
        shutdown
    });
    if shutdown{crate::browser_guest::request_shutdown();}
}

pub(crate) fn poll_input(sink:&mut dyn aluminos_input::InputSink){
    crate::arch::runtime::with_local_interrupts_masked(||{
        if let Some(seat)=INPUT.lock().as_mut(){seat.reports.drain(aluminos_usb::input_queue::MAX_BATCHES,sink);}
    });
}
pub(crate) fn scanout_requested()->bool{SCANOUT.load(Ordering::Acquire)!=DESKTOP}
pub(crate) fn suspend_scanout(mut retired:impl FnMut()->Result<bool,i32>)->Result<bool,i32>{
    match SCANOUT.load(Ordering::Acquire){
        REQUESTED=>{
            if retired()?{let _=SCANOUT.compare_exchange(REQUESTED,EXCLUSIVE,Ordering::AcqRel,Ordering::Acquire);}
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
    if SCANOUT.compare_exchange(DESKTOP,REQUESTED,Ordering::AcqRel,Ordering::Acquire).is_err(){return false;}
    let owner=shell_owner();
    owner.notify_compositor();
    let deadline=owner.application_time().saturating_add(2_000_000_000);
    while SCANOUT.load(Ordering::Acquire)!=EXCLUSIVE{
        if owner.application_time()>=deadline{
            if SCANOUT.compare_exchange(REQUESTED,DESKTOP,Ordering::AcqRel,Ordering::Acquire).is_ok(){return false;}
        }
        crate::smp_runtime::homes().current().unwrap().yield_now();
    }
    true
}
pub(crate) fn launch_camera()->bool {
    unsafe extern "C" {fn aluminos_camera_launch()->bool;}
    endpoint().is_some() && unsafe{aluminos_camera_launch()}
}
pub(crate) fn launch_vkquake(arguments:&[u8])->bool {
    unsafe extern "C"{fn aluminos_vkquake_launch(data:*const u8,size:usize)->bool;}
    endpoint().is_some() && unsafe{aluminos_vkquake_launch(arguments.as_ptr(),arguments.len())}
}
static SDL_ACTIVE:core::sync::atomic::AtomicBool=core::sync::atomic::AtomicBool::new(false);
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_start()->bool {
    let Some(e)=endpoint() else{return false};
    if SDL_ACTIVE.swap(true,Ordering::AcqRel){return false;}
    match e {
        Endpoint::Intel{scanout,owner,snapshot,mode,frames}=>crate::native_application::start_desktop(scanout,owner as *mut c_void,snapshot,mode,frames),
        Endpoint::Nvidia{owner,info,mode}=>{
            if !claim_scanout(){SDL_ACTIVE.store(false,Ordering::Release);return false;}
            crate::native_application::start_nvidia_desktop(owner as *mut c_void,info,mode,shell_owner().application_frames())
        }
    }
    true
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_desktop_sdl_stop(){
    crate::native_application::stop();
    if SCANOUT.compare_exchange(EXCLUSIVE,RESTORING,Ordering::AcqRel,Ordering::Acquire).is_ok(){
        crate::arch::runtime::with_local_interrupts_masked(||INPUT.lock().take());
        push(Update::Resume);
    }
    SDL_ACTIVE.store(false,Ordering::Release);
}

enum Update {
    Fullscreen(u64,bool), Resume, Frame(u64,usize,PublishedGpuImage),Retire(u64,usize),Close(u64),
}
// Fence polling and release run on the compositor, and the WSI holds each slot
// until its release and fence completion. No producer stack address is queued.
unsafe impl Send for Update {}
static UPDATES:spin::Mutex<VecDeque<Update>>=spin::Mutex::new(VecDeque::new());
fn push(update:Update){
    crate::arch::runtime::with_local_interrupts_masked(||UPDATES.lock().push_back(update));
    shell_owner().notify_compositor();
}
pub(crate) fn fullscreen(id:u64,enabled:bool){push(Update::Fullscreen(id,enabled));}
pub(crate) fn close(id:u64){push(Update::Close(id));}
#[unsafe(no_mangle)]
unsafe extern "C" fn aluminos_desktop_frame_publish(id:u64,chain:usize,mailbox:bool,image:*const PublishedGpuImage)->i32 {
    if image.is_null() || chain==0 || id==0{return -3;}
    let frame=Update::Frame(id,chain,unsafe{image.read()});
    let displaced=crate::arch::runtime::with_local_interrupts_masked(||{
        let mut updates=UPDATES.lock();
        let previous=if mailbox && matches!(updates.back(),Some(Update::Frame(w,c,_)) if *w==id && *c==chain){
            updates.pop_back()
        }else{None};
        updates.push_back(frame);
        previous
    });
    if let Some(Update::Frame(_,_,old))=displaced {unsafe{(old.release)(old.owner)};}
    shell_owner().notify_compositor();
    0
}
#[unsafe(no_mangle)]
extern "C" fn aluminos_desktop_frame_retire(id:u64,chain:usize){push(Update::Retire(id,chain));}

#[derive(Default)]
pub(crate) struct Windows {
    mapped: BTreeMap<u64,(WindowId,usize)>,
    fullscreen: alloc::collections::BTreeSet<u64>,
}
impl Windows {
    pub(crate) fn native_id(&self, window:WindowId)->Option<u64>{
        self.mapped.iter().find_map(|(&id,&(w,_))|(w==window).then_some(id))
    }
}
static CLOSE_REQUESTS:spin::Mutex<alloc::collections::BTreeSet<u64>>=spin::Mutex::new(alloc::collections::BTreeSet::new());
pub(crate) fn request_close(id:u64) {
    crate::arch::runtime::with_local_interrupts_masked(||CLOSE_REQUESTS.lock().insert(id));
}
pub(crate) fn take_close(id:u64)->bool {
    crate::arch::runtime::with_local_interrupts_masked(||CLOSE_REQUESTS.lock().remove(&id))
}
pub(crate) fn tick(owner:&BrowserOwner)->bool {
    let Some(update)=crate::arch::runtime::with_local_interrupts_masked(||UPDATES.lock().pop_front()) else{return false};
    match update {
        Update::Fullscreen(id,enabled)=>owner.state(|s|{
            let windows=&mut s.sdl_windows;
            if enabled {windows.fullscreen.insert(id);} else {windows.fullscreen.remove(&id);}
            if let Some(&(window,_))=windows.mapped.get(&id) {
                s.desktop.set_fullscreen(window,enabled).expect("SDL fullscreen transition");
                s.render();
            }
        }),
        Update::Resume=>{
            owner.with_gpu(|gpu|gpu.restore_desktop_queue()).expect("restore desktop graphics queue");
            SCANOUT.store(DESKTOP,Ordering::Release);
            owner.state(|s|{s.desktop.invalidate_all();s.render()});
        }
        Update::Frame(id,chain,image)=>{
            let width=image.width;
            let height=image.height;
            let imported=owner.import_window_image(&image);
            if let Err(1)=imported {
                crate::arch::runtime::with_local_interrupts_masked(||UPDATES.lock().push_front(Update::Frame(id,chain,image)));
                return false;
            }
            let frame=match imported {
                Ok(frame)=>frame,
                Err(error)=>{
                    unsafe{(image.release)(image.owner)};
                    crate::application_runtime::record(format_args!("desktop window={id} import error={error}"));
                    return true;
                }
            };
            owner.state(|s|{
                let fullscreen=s.sdl_windows.fullscreen.contains(&id);
                let windows=&mut s.sdl_windows.mapped;
                let entry=windows.entry(id).or_insert_with(||{
                    let bounds=Rect{x:0,y:0,width,height:height.saturating_add(36)};
                    let bounds=aluminos_desktop::shell::fit_on_output(bounds,aluminos_desktop::shell::active_output(&s.desktop)).expect("SDL window placement");
                    let app=s.window_registry.create(&mut s.desktop,aluminos_desktop::shell::WindowRole::Application,bounds,Color::rgba(0,0,0,255)).expect("SDL window registration");
                    let w=s.window_registry.window(app).expect("registered SDL window");
                    s.shell_revision+=1;
                    if fullscreen {s.desktop.set_fullscreen(w,true).expect("SDL fullscreen");}
                    s.desktop.focus_window(w).expect("SDL focus");
                    crate::application_runtime::record(format_args!("desktop SDL window={id} frame={width}x{height}"));
                    (w,chain)
                });
                entry.1=chain;
                s.desktop.set_configured_gpu_content(entry.0,frame,0,None).expect("SDL image");
                s.render();
            });
        }
        Update::Retire(id,chain)=>owner.state(|s|{
            if let Some((w,current))=s.sdl_windows.mapped.get(&id) && *current==chain {
                s.desktop.clear_content(*w).expect("SDL content retirement");s.render();
            }
        }),
        Update::Close(id)=>owner.state(|s|{
            s.sdl_windows.fullscreen.remove(&id);
            if let Some((w,_))=s.sdl_windows.mapped.remove(&id){let app=s.window_registry.live().find(|(_,_,window,_,_)|*window==w).expect("registered SDL window").0;
                let close=s.window_registry.begin_close(app).expect("SDL close");
                s.window_registry.finish_close(&mut s.desktop,close,true).expect("SDL window retirement");
                take_close(id);
                s.shell_revision+=1;
                s.render();}
        }),
    }
    true
}
