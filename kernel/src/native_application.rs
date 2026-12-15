//! Standalone native Vulkan application: real display outputs, window leases,
//! input and audio. The device is borrowed only through its serialized service.
use alloc::{boxed::Box,sync::Arc,vec::Vec};
use crate::{desktop_window as desktop, derpl_bridge as bs};
use core::{ffi::{c_void,c_char},sync::atomic::{AtomicPtr,AtomicU64,AtomicBool,AtomicUsize,Ordering}};
use aluminos_input::{InputSource,InputSink,Event,Key,KeyState,Axis,Button};
use crate::{nvidia_probe::RetainedDisplay,mesa_gpu::Operations};
use crate::native_window::{Geometry,Output,Input,Provider,Proc};
#[derive(Default)]
struct ScreenClaim {window:u64,device:usize,users:usize,releasing:bool}
impl ScreenClaim {
 fn acquire(&mut self,window:u64,device:usize,exclusive:bool)->bool {
  if self.releasing || window==0 || device==0 || self.users==usize::MAX {return false;}
  if self.users>0 && (exclusive!=(self.window!=0) ||
      (exclusive && (self.window!=window || self.device!=device))) {return false;}
  if exclusive {self.window=window;self.device=device;}
  self.users+=1;
  true
 }
 fn begin_release(&mut self)->bool {
  assert!(self.users>0 && !self.releasing);
  if self.users>1 {self.users-=1;return false;}
  self.releasing=true;
  true
 }
 fn finish_release(&mut self) {
  assert!(self.users==1 && self.releasing);
  self.users=0;self.window=0;self.device=0;self.releasing=false;
 }
 fn release(&mut self)->bool{assert!(self.users>0 && !self.releasing);self.users-=1;if self.users==0{self.window=0;self.device=0;true}else{false}}
}
enum Presenter { Software, Nvidia, Intel(*mut c_void), Desktop{ output:*mut c_void, intel:bool } }
pub(crate) struct GameScanout { output:*mut c_void, dispatch:*mut c_void, client:Option<usize>, pub(crate) display:spin::Mutex<crate::intel_memory::BrowserScanout> }
impl GameScanout {
 pub(crate) fn for_desktop(client:usize,dispatch:*mut c_void,display:crate::intel_memory::BrowserScanout)->Box<Self>{
  Box::new(Self{output:core::ptr::null_mut(),dispatch,client:Some(client),display:spin::Mutex::new(display)})
 }
 unsafe fn with_provider(&self,call:impl FnOnce(*mut c_void)->i32)->i32{
  match self.client{
   Some(addr)=>unsafe{(&*(addr as *const crate::intel_memory::owner::ClientContext)).with_provider(c"intel-scanout-map", call)},
   None=>unsafe{crate::intel_memory::owner::on_home(self.dispatch,call)},
  }
 }
}

struct Screen {
 index:u32,mode:Output,claim:spin::Mutex<ScreenClaim>,
 presenter:Presenter,immediate_present:bool,
}
impl Screen {
 fn claimed(&self)->bool {crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().users!=0)}
 fn acquire(&self,window:u64,device:usize,exclusive:bool)->bool {crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().acquire(window,device,exclusive))}
 fn release(&self)->bool {crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().release())}
 fn release_with(&self, on_last: impl FnOnce()) {
  if crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().begin_release()) {
   on_last();
   crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().finish_release());
  }
 }
}
struct Window {id:u64,screen:spin::Mutex<Arc<Screen>>,geometry:spin::Mutex<crate::native_window::WindowBounds>,closed:AtomicBool,direct_fullscreen:AtomicBool}
impl Window {
 fn bounds(&self)->Geometry{crate::arch::runtime::with_local_interrupts_masked(||self.geometry.lock().current())}
 fn fullscreen(&self)->bool{crate::arch::runtime::with_local_interrupts_masked(||self.geometry.lock().output.is_some())}
 fn direct_fullscreen(&self)->bool{self.fullscreen() || self.direct_fullscreen.load(Ordering::Acquire)}
 fn output(&self)->Arc<Screen>{crate::arch::runtime::with_local_interrupts_masked(||self.screen.lock().clone())}
 fn set_output(&self,o:Arc<Screen>){crate::arch::runtime::with_local_interrupts_masked(||*self.screen.lock()=o);}
}
enum Graphics {
 SoftwareDesktop,
 NvidiaDesktop{owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo},
 Desktop{owner:*mut c_void,snapshot:crate::intel_application::Snapshot,output:*mut c_void},
 Nvidia{gpu:Box<RetainedDisplay>,owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo},
 Intel{gpu:crate::intel_application::GraphicsOwner,scanout:Box<GameScanout>},
}
impl Graphics {
    fn desktop(&self)->bool {
        matches!(self, Self::Desktop{..}|Self::NvidiaDesktop{..}|Self::SoftwareDesktop)
    }
}
struct State {gpu:Option<Graphics>,provider:&'static Provider,
 stopping:bool,producer:Option<u64>,leased:bool,screens:Vec<Arc<Screen>>,windows:Vec<Arc<Window>>,
 inputs:alloc::vec::Vec<crate::input_device::NativeInput>,usb_services:Vec<crate::usb_service::Running>,position:[f32;2],position_seeded:bool}
// Includes both the temporary C handoff and every retained VkSurface.
// The last release may arrive after the native window itself was closed.
static SURFACE_LEASES: AtomicUsize = AtomicUsize::new(0);
static STATE:AtomicPtr<State>=AtomicPtr::new(core::ptr::null_mut());
static STATE_LOCK:spin::Mutex<()>=spin::Mutex::new(());
// Immutable identity tracks the installer while STATE_LOCK serializes multithreaded UI/WSI callers.
static UI_OWNER:AtomicU64=AtomicU64::new(0);
#[repr(C)] struct ApplicationGpu {owner:*mut c_void,ops:Operations,info:crate::nvidia_gsp_init::RenderInfo,release:unsafe extern "C" fn(*mut c_void)}
#[repr(C)] struct Extent {width:u32,height:u32}
#[repr(C)] struct Consumer {context:*mut c_void,submit:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32,poll:unsafe extern "C" fn(*mut c_void,u64)->i32,disconnect:unsafe extern "C" fn(*mut c_void)->i32,
 create_image:Option<unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32>,
 destroy_image:Option<unsafe extern "C" fn(*mut c_void,u64,u64)>,prepare_destroy:Option<unsafe extern "C" fn(*mut c_void)->i32>,
 wait_retired:Option<unsafe extern "C" fn(*mut c_void,u64,u64)->i32>,
 submit_region:Option<unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64,*const c_void,*const c_void)->i32>}
const _:()=assert!(core::mem::size_of::<Consumer>()==9*core::mem::size_of::<usize>());
#[repr(C)] struct SurfaceOwner {owner:*mut c_void,retain:unsafe extern "C" fn(*mut c_void)->i32,release:unsafe extern "C" fn(*mut c_void),snapshot:unsafe extern "C" fn(*mut c_void,*mut Extent)->i32,connect:unsafe extern "C" fn(*mut c_void,*mut c_void,*const c_void,*mut Consumer)->i32,immediate_present:u32,mailbox_present:u32}
unsafe extern "C" {
 fn aluminos_nvk_owner_create(owner:*mut c_void,ops:*const Operations)->*mut c_void;
 fn aluminos_nvk_owner_callbacks()->*const Operations;
 fn aluminos_nvk_owner_destroy(owner:*mut c_void);
 fn aluminos_nvk_wsi_presenter(device:*mut c_void,output:u32,info:*const c_void,out:*mut Consumer)->i32;
}
unsafe extern "C" {
 fn aluminos_nvk_application_proc(instance:*mut c_void,name:*const c_char)->Proc;
 fn aluminos_nvk_application_surface(id:u64,instance:*mut c_void,allocator:*const c_void,out:*mut u64)->i32;
 fn aluminos_nvk_application_support(instance:*mut c_void,physical:*mut c_void,family:u32)->u32;
}
const WINDOW_PROVIDER:Provider=Provider{
 surface_owner,nvidia_acquire,intel_instance,
 output:window_output,create:window_create,geometry:window_geometry,fullscreen:window_fullscreen,
 visible:window_visible,title:window_title,relative:window_relative,destroy:window_destroy,poll:window_poll,
 vulkan_proc:aluminos_nvk_application_proc,vulkan_surface:aluminos_nvk_application_surface,vulkan_support:aluminos_nvk_application_support,
};
fn current()->aluminos_scheduler::ThreadId {crate::smp_runtime::homes().current().expect("native application home").current_id()}
fn try_state<R>(f:impl FnOnce(&mut State)->R)->Option<R> {
 let _guard=STATE_LOCK.lock();
 let p=STATE.load(Ordering::Acquire);if p.is_null(){return None;}
 // SAFETY: STATE_LOCK serializes all mutable access to State until stop() swaps STATE to null under STATE_LOCK.
 Some(f(unsafe{&mut *p}))
}
fn with_state<R:Default>(f:impl FnOnce(&mut State)->R)->R {
 try_state(f).unwrap_or_default()
}
fn window(s:&State,id:u64)->Option<Arc<Window>> {if s.stopping {return None;} s.windows.iter().find(|w|w.id==id && !w.closed.load(Ordering::Acquire)).cloned()}
pub(crate) fn start(mut gpu:Box<RetainedDisplay>,inputs:alloc::vec::Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames) {
 let ticket = bs::bs_producer_start();
 if ticket == 0 { return; }
 crate::mesa_gpu::initialize(&mut gpu).expect("application GPU initialization");
 crate::native_usb_audio::install(||Some(current()));
 gpu.install_audio(||Some(current()),|args|crate::application_runtime::output(alloc::format!("AluminOS: HDA {args}\n").as_bytes())).expect("application audio");
 let mut screens=Vec::new();let mut x=0i32;
 for i in 0..gpu.render_output_count(){let surface=gpu.render_output_surface(i).unwrap();let (_,_,timing)=gpu.render_output_mode(i).unwrap();
  screens.push(Arc::new(Screen{index:i as u32,presenter:Presenter::Nvidia,immediate_present:true,mode:Output{geometry:Geometry{x,y:0,width:surface.width,height:surface.height},refresh:timing.refresh_millihz().unwrap()},claim:spin::Mutex::new(ScreenClaim::default())}));x=x.checked_add(surface.width as i32).unwrap();}
 let info=gpu.render_info().expect("application GPU identity");
 let owner=unsafe{aluminos_nvk_owner_create((&mut *gpu as *mut RetainedDisplay).cast(),&Operations::native())};assert!(!owner.is_null());
 install(Some(ticket),Graphics::Nvidia{gpu,owner,info},&WINDOW_PROVIDER,screens,inputs,frames);
}
unsafe extern "C" {
 fn aluminos_anv_application_proc(instance:*mut c_void,name:*const c_char)->Proc;
 fn aluminos_anv_application_surface(id:u64,instance:*mut c_void,allocator:*const c_void,out:*mut u64)->i32;
 fn aluminos_anv_output_create(scanout:*const c_void)->*mut c_void;
 fn aluminos_anv_output_destroy(output:*mut c_void);
 fn aluminos_anv_wsi_presenter(display:*const c_void,device:*mut c_void,index:u32,info:*const c_void,out:*mut Consumer)->i32;
}
static INTEL_PROVIDER:Provider=Provider{vulkan_proc:aluminos_anv_application_proc,vulkan_surface:aluminos_anv_application_surface,..WINDOW_PROVIDER};
pub(crate) fn start_intel(gpu:Box<crate::intel_memory::Retained>,inputs:Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames) {
 let ticket = bs::bs_producer_start();
 if ticket == 0 { return; }
 let mut gpu=gpu;
 let ((timing,_),scanout)=crate::intel_application::GraphicsOwner::start_outputs(&mut gpu,false)
     .unwrap_or_else(||crate::application_runtime::fatal("Intel display startup failed"));
 let gpu=crate::intel_application::GraphicsOwner::new(gpu,frames,true);
 let mode=Output{geometry:Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().unwrap()};
 let mut scanout=Box::new(GameScanout{output:core::ptr::null_mut(),dispatch:gpu.dispatch(),client:None,display:spin::Mutex::new(scanout)});
 scanout.output=unsafe{aluminos_anv_output_create(core::ptr::from_ref(&*scanout).cast())};
 assert!(!scanout.output.is_null(),"Intel output worker");
 let screen=Arc::new(Screen{index:0,mode,claim:spin::Mutex::new(ScreenClaim::default()),presenter:Presenter::Intel(scanout.output),immediate_present:true});
 crate::native_usb_audio::install(||Some(current()));
 install(Some(ticket),Graphics::Intel{gpu,scanout},&INTEL_PROVIDER,alloc::vec![screen],inputs,frames);
}
extern "C" fn no_proc(_: *mut c_void, _: *const c_char) -> Proc { None }
extern "C" fn no_surface(_: u64, _: *mut c_void, _: *const c_void, _: *mut u64) -> i32 { -9 }
extern "C" fn no_support(_: *mut c_void, _: *mut c_void, _: u32) -> u32 { 0 }
extern "C" fn no_owner(_:u64,_:*mut c_void)->i32 { -9 }
static SOFTWARE_PROVIDER: Provider = Provider {
    surface_owner: no_owner,
    vulkan_proc: no_proc,
    vulkan_surface: no_surface,
    vulkan_support: no_support,
    ..WINDOW_PROVIDER
};
pub(crate) fn start_software_desktop(mode: Output, frames: &'static crate::frame_owner::Frames) {
    let screen = Screen {
        index: 0, mode, claim: spin::Mutex::new(ScreenClaim::default()),
        presenter: Presenter::Software, immediate_present: false,
    };
    install(None,Graphics::SoftwareDesktop, &SOFTWARE_PROVIDER, alloc::vec![Arc::new(screen)], Vec::new(), frames);
}
pub(crate) fn start_desktop(scanout:Option<usize>,owner:*mut c_void,snapshot:crate::intel_application::Snapshot,mode:Output,frames:&'static crate::frame_owner::Frames) {
 let output=scanout.map_or(core::ptr::null_mut(), |context| unsafe { aluminos_anv_output_create(context as *const c_void) });
 let screen=Arc::new(Screen{index:0,mode,claim:spin::Mutex::new(ScreenClaim::default()),presenter:Presenter::Desktop{output,intel:true},immediate_present:true});
 install(None,Graphics::Desktop{owner,snapshot,output},&INTEL_PROVIDER,alloc::vec![screen],Vec::new(),frames);
}
pub(crate) fn start_nvidia_desktop(owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo,mode:Output,frames:&'static crate::frame_owner::Frames){
 let screen=Arc::new(Screen{index:0,mode,claim:spin::Mutex::new(ScreenClaim::default()),presenter:Presenter::Desktop{output:core::ptr::null_mut(),intel:false},immediate_present:true});
 install(None,Graphics::NvidiaDesktop{owner,info},&WINDOW_PROVIDER,alloc::vec![screen],Vec::new(),frames);
}
fn install(producer:Option<u64>,gpu:Graphics,provider:&'static Provider,screens:Vec<Arc<Screen>>,inputs:Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames) {
 assert!(UI_OWNER.compare_exchange(0,current().get(),Ordering::AcqRel,Ordering::Relaxed).is_ok(),"native application already installed");
 let (inputs,usb_services)=crate::arch::runtime::with_local_interrupts_masked(||{
  let mut proxies=Vec::new();let mut running=Vec::new();
  for device in inputs {if let crate::input_device::NativeInput::Usb(device)=device {
   // SDL polls CPU-owned input reports each frame; the USB owner itself waits
   // independently on IRQ/request events, including when the app is idle.
   let (proxy,service)=crate::usb_service::start(device,frames,None).expect("application USB service");
   proxies.push(crate::input_device::NativeInput::UsbService(proxy));running.push(service);
  }else{proxies.push(device);}}
  (proxies,running)
 });
 let s=Box::new(State{gpu:Some(gpu),provider,producer,stopping:false,leased:false,screens,windows:Vec::new(),inputs,usb_services,position:[0.0;2],position_seeded:false});
 assert!(STATE.compare_exchange(core::ptr::null_mut(),Box::into_raw(s),Ordering::Release,Ordering::Relaxed).is_ok());
 assert!(crate::native_window::install(provider));
 if core::ptr::eq(provider,&SOFTWARE_PROVIDER) {
    crate::application_runtime::output(b"AluminOS: native-application devices=ready graphics=software input=ready\n");
 } else {
    crate::application_runtime::output(b"AluminOS: native-application devices=ready graphics=vulkan input=ready\n");
 }
}
pub(crate) fn retired() -> bool {
    UI_OWNER.load(Ordering::Acquire) == 0
}

pub(crate) fn stop() {
    if try_state(|s| {
        // Closing a desktop application leaves the boot session open for
        // relaunch. Only standalone application exit is terminal here.
        if s.producer.is_some() { desktop::begin_shutdown(); }
        s.stopping = true;
    }).is_none() { return; }
    finish_stop();
}

fn can_detach(stopping: bool, leased: bool, surfaces: usize, screens: &[Arc<Screen>]) -> bool {
    stopping && !leased && surfaces == 0 && !screens.iter().any(|screen| screen.claimed())
}

fn finish_stop() {
    // Admission and claim acquisition use this same lock. Keep the provider,
    // owner and release callbacks valid until the last real disconnect.
    let Some(retired) = try_state(|s| {
        if !can_detach(s.stopping, s.leased, SURFACE_LEASES.load(Ordering::Acquire), &s.screens) {
            return None;
        }
        Some(STATE.swap(core::ptr::null_mut(), Ordering::AcqRel))
    }).flatten() else { return };
    // SAFETY: the single successful swap transfers the installed Box here.
    let mut s = unsafe { Box::from_raw(retired) };
    let desktop = s.gpu.as_ref().is_some_and(Graphics::desktop);
    for w in s.windows.drain(..) {
        w.closed.store(true, Ordering::Release);
        if desktop { desktop::close(w.id); } else { desktop::unregister(w.id); }
    }
    assert!(crate::native_window::uninstall(s.provider));
    while let Some(service) = crate::arch::runtime::with_local_interrupts_masked(|| s.usb_services.pop()) {
        if service.stop().is_err() {
            crate::application_runtime::output(b"AluminOS: native-application USB join failed\n");
            core::mem::forget(s);
            return;
        }
    }
    if let Some(ticket) = s.producer
        && (!bs::bs_producer_join(ticket) || !bs::bs_can_retire_gpu()) {
        crate::application_runtime::output(b"AluminOS: native-application GPU retirement blocked\n");
        core::mem::forget(s);
        return;
    }
 match s.gpu.take().unwrap(){
  Graphics::Desktop{owner,output,..}=>{
   if !output.is_null(){unsafe{aluminos_anv_output_destroy(output)};}
   unsafe extern "C" { fn aluminos_anv_owner_reclaim(owner:*mut c_void)->i32; }
   let reclaim = unsafe { aluminos_anv_owner_reclaim(owner) };
   if reclaim != 0 {
    crate::application_runtime::log_line(format_args!("AluminOS: native-application anv-owner-reclaim rc={reclaim}"));
    return;
   }
  }
  Graphics::SoftwareDesktop | Graphics::NvidiaDesktop{..}=>{}
  Graphics::Nvidia{gpu,owner,..}=>{unsafe{aluminos_nvk_owner_destroy(owner)};gpu.shutdown().expect("application GPU shutdown");}
  Graphics::Intel{gpu,scanout}=>{unsafe{aluminos_anv_output_destroy(scanout.output)};gpu.finish(scanout.display.into_inner().stop()).expect("Intel application shutdown");}
 }
 drop(s);
 UI_OWNER.store(0,Ordering::Release);
 crate::application_runtime::output(b"AluminOS: native-application shutdown=verified\n");
 if desktop { crate::browser_owner::shell_owner().notify_compositor(); }
}
unsafe extern "C" fn release_gpu(released: *mut c_void) {
    let finishing = try_state(|s| {
        let Some(Graphics::Nvidia { owner, .. } | Graphics::NvidiaDesktop { owner, .. }) = &s.gpu
            else { return false };
        if *owner != released || !core::mem::take(&mut s.leased) { return false; }
        s.stopping
    });
    if finishing == Some(true) { finish_stop(); }
}
unsafe extern "C" fn nvidia_acquire(out:*mut c_void)->i32 {
 let out=out.cast::<ApplicationGpu>();
 try_state(|s|{
  let Some(Graphics::Nvidia{owner,info,..}|Graphics::NvidiaDesktop{owner,info})=s.gpu.as_ref() else{return -3;};
  if s.stopping || s.leased || desktop::stopping() {return -3;}
  s.leased = true;
  unsafe{out.write(ApplicationGpu{owner:*owner,ops:*aluminos_nvk_owner_callbacks(),info:*info,release:release_gpu});}
  0
 }).unwrap_or(-3)
}
unsafe extern "C" fn intel_instance(info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32 {
 unsafe{out.write(core::ptr::null_mut());}
 try_state(|s| match s.gpu.as_ref() {
  _ if s.stopping || desktop::stopping() => -3,
  Some(Graphics::Intel{gpu,..})=>unsafe{gpu.create_instance(info,allocator,out)},
  Some(Graphics::Desktop{owner,snapshot,..})=>{
   unsafe extern "C" {fn aluminos_anv_create_instance(owner:*mut c_void,snapshot:*const crate::intel_application::Snapshot,worker:bool,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32;}
   unsafe{aluminos_anv_create_instance(*owner,snapshot,true,info,allocator,out)}
  }
  _=>-3,
 }).unwrap_or(-3)
}
static DIRECT_FRAME: AtomicU64 = AtomicU64::new(0);
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_scanout_image(context:*const GameScanout,address:u64,mode:u32,pitch:u32)->i32 {
 let scanout=unsafe{&*context};
 let result=unsafe{scanout.with_provider(|p|{
     let provider=&mut *p.cast::<crate::intel_memory::owner::Provider<'_>>();
     let res = match mode {
         0 => provider.scanout_mapping_tiled(address, false, 0),
         1 => provider.scanout_mapping_tiled(address, true, pitch),
         2 => provider.scanout_queue(address),
         3 => provider.scanout_unqueue(address),
         _ => Err(3),
     };
     match res {
         Ok(())=>0,Err(e)=>e,
     }
 })};
 if mode == 3 && result == 0 {
     let frame = DIRECT_FRAME.fetch_add(1, Ordering::Relaxed) + 1;
     let now = crate::arch::fast_now_ns().unwrap_or(0);
     crate::ux_trace::record(now, 46, 1, frame, now);
 }
 match result {0=>0,2=>-2,_=>-4}
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_flip_image(context:*const GameScanout,address:u64,pitch:u32,width:u32,height:u32,rgbx:bool,immediate:bool)->i32 {
 let scanout=unsafe{&*context};
 let mut start=None;
 let mut base=0;
 // The presenter retains the GGTT mapping until this call confirms SURFLIVE.
 // Releasing the device home between observations lets RCS accept new work.
 for _ in 0..100_000 {
     let mut wait=None;
     let status=unsafe{crate::intel_memory::owner::on_home_named(scanout.dispatch,c"intel-scanout-flip",|p|{
         let mut display=scanout.display.lock();
         if address==0 {
             return if display.restore_after_application().is_ok(){0}else{4};
         }
         if start.is_none(){
             let mapping = match scanout.client {
                 Some(client) => (&*(client as *const crate::intel_memory::owner::ClientContext)).scanout_on_home(address).map(|(b, _, _)| b),
                 None => (&*p.cast::<crate::intel_memory::owner::Provider<'_>>()).scanout_address(address),
             };
             let Some(mapped)=mapping else{return 4;};
             base=mapped;
         }
         {
             let provider=&mut *p.cast::<crate::intel_memory::owner::Provider>();
             if start.is_none() {
                 provider.flush_l2_for_display();
             }
             match provider.flip_event(display.connector().1 as usize) {
                 Ok(event)=>wait=event,
                 Err(error)=>{
                     crate::application_runtime::log_line(format_args!("AluminOS: Intel display interrupt failed: {error:?}"));
                     return 4;
                 }
             }
         }
         if DIRECT_CURSOR.load(Ordering::Acquire) & (1u64 << 63) == 0 && width != 0 && height != 0 {
             update_direct_cursor((width / 2) as i32, (height / 2) as i32, true);
         }
         let step = match display.tile4_flip_step(base,pitch,width,height,rgbx,immediate,&mut start) {
             Err(crate::intel_c10_bus::Error::Active) if start.is_none() => {
                 let provider = &mut *p.cast::<crate::intel_memory::owner::Provider>();
                 if provider.flush_for_flip().is_ok() {
                     display.tile4_flip_step(base,pitch,width,height,rgbx,immediate,&mut start)
                 } else {
                     Err(crate::intel_c10_bus::Error::Active)
                 }
             }
             other => other,
         };
         match step {
             Ok(true)=>{
                 if crate::intel_backlight::has_pending() {
                     let provider = &*p.cast::<crate::intel_memory::owner::Provider>();
                     provider.service_backlight();
                 }
                 if crate::intel_application::crc_requested() {
                     let now = crate::arch::fast_now_ns().unwrap_or(0);
                     match display.poll_pipe_crc(now) {
                         Ok(true) => crate::intel_application::clear_crc_request(),
                         Ok(false) => {}
                         Err(e) => {
                             crate::application_runtime::log_line(format_args!("AluminOS: Intel direct CRC failed {e:?}"));
                             crate::intel_application::clear_crc_request();
                         }
                     }
                 }
                 if crate::browser_gpu::screenshot_pending() {
                     let cpu_range = match scanout.client {
                         Some(client) => (&*(client as *const crate::intel_memory::owner::ClientContext))
                             .scanout_on_home(address)
                             .map(|(_, ptr, len)| (ptr, len)),
                         None => (&*p.cast::<crate::intel_memory::owner::Provider<'_>>())
                             .scanout_cpu_range(address),
                     };
                     if let Some((ptr, len)) = cpu_range && ptr != 0 && len > 0 {
                         let tiled = core::slice::from_raw_parts(ptr as *const u8, len);
                         crate::browser_gpu::capture_tile4(width, height, pitch, rgbx, tiled);
                     }
                 }
                 0
             }
             Ok(false)=>1,
             Err(error)=>{
                 crate::application_runtime::log_line(format_args!("AluminOS: Intel direct flip failed: {error:?}"));
                 4
             }
         }
     })};
     if status!=1{
         if status == 0 && address != 0 {
             let frame = DIRECT_FRAME.fetch_add(1, Ordering::Relaxed) + 1;
             let now = crate::arch::fast_now_ns().unwrap_or(0);
             crate::ux_trace::record(now, 46, 0, frame, now);
         }
         return if status==0{0}else{-4};
     }
     if let (Some((event,epoch)),Some(began))=(wait,start){
         let now = crate::arch::fast_now_ns().unwrap_or(began);
         let step_ns = if immediate { 2_000_000 } else { 9_000_000 };
         let deadline = now.saturating_add(step_ns).min(began.saturating_add(75_000_000));
         event.wait(epoch, deadline);
     }
 }
 -4
}
unsafe extern "C" fn window_output(index:u32,out:*mut Output)->i32 {
 with_state(|s|{let Some(screen)=s.screens.get(index as usize)else{return 0;};unsafe{out.write(screen.mode)};1})
}
unsafe fn copy_c_title(ptr:*const c_char)->Option<alloc::string::String> {
 if ptr.is_null() { return None; }
 let bytes = unsafe { core::ffi::CStr::from_ptr(ptr) }.to_bytes();
 let end = bytes.len().min(256);
 let text = alloc::string::String::from_utf8_lossy(&bytes[..end]);
 let trimmed = text.trim();
 (!trimmed.is_empty()).then(|| alloc::string::String::from(trimmed))
}
unsafe extern "C" fn window_create(title: *const c_char,g:*mut Geometry)->u64 {
 let geometry=unsafe{*g};if geometry.width==0 || geometry.height==0{return 0;}
 let title = unsafe { copy_c_title(title) };
 let (id, is_desktop) = with_state(|s|{
  let Some(index)=geometry.initial_output(s.screens.iter().map(|screen|screen.mode.geometry)) else{return (0, false);};
  let screen=s.screens[index].clone();
  if s.stopping { return (0, false); }
  let id = desktop::register(UI_OWNER.load(Ordering::Acquire), geometry, screen.mode.refresh);
  if id == 0 { return (0, false); }
  s.windows.push(Arc::new(Window{id,screen:spin::Mutex::new(screen),geometry:spin::Mutex::new(crate::native_window::WindowBounds{windowed:geometry,output:None}),closed:AtomicBool::new(false),direct_fullscreen:AtomicBool::new(false)}));
  (id, s.gpu.as_ref().is_some_and(Graphics::desktop))
 });
 if id != 0 && is_desktop && let Some(text) = title {
  crate::desktop_window::set_title(id, text);
 }
 id
}
pub(crate) fn set_scaled_fullscreen(id:u64,enabled:bool) {
 let is_desktop=with_state(|s|{
  if let Some(w)=window(s,id){w.direct_fullscreen.store(enabled,Ordering::Release);}
  s.gpu.as_ref().is_some_and(Graphics::desktop)
 });
 if is_desktop {crate::desktop_window::fullscreen(id,enabled);}
}
pub(crate) fn set_client_decorated(id:u64,enabled:bool) {
 let is_desktop=with_state(|s| s.gpu.as_ref().is_some_and(Graphics::desktop));
 if is_desktop {crate::desktop_window::client_decorated(id,enabled);}
}
pub(crate) fn begin_window_move(id:u64) {
 let is_desktop=with_state(|s| s.gpu.as_ref().is_some_and(Graphics::desktop));
 if is_desktop {crate::desktop_window::begin_move(id);}
}
unsafe extern "C" fn window_geometry(id:u64,g:*mut Geometry)->i32 {
 let geometry=unsafe{*g};
 if geometry.width==0 || geometry.height==0{return 0;}
 with_state(|s| {
    let Some(w) = window(s,id) else {return 0};
    let current = crate::arch::runtime::with_local_interrupts_masked(|| {
        let mut bounds=w.geometry.lock();
        bounds.windowed=geometry;
        bounds.current()
    });
    if !s.gpu.as_ref().is_some_and(Graphics::desktop) {
        desktop::configure_direct(id, current, w.fullscreen(), None);
    }
    unsafe{g.write(current)};
    1
 })
}
unsafe extern "C" fn window_fullscreen(id:u64,output:u32,enabled:i32,g:*mut Geometry)->i32 {
 let enabled=enabled!=0;
 let Some((w,is_desktop))=with_state(|s|{
  let w=window(s,id)?;let screen=s.screens.get(output as usize).cloned()?;
  if enabled {
      if !matches!(w.output().presenter,Presenter::Desktop{..}) && w.output().claimed(){return None;}
      w.set_output(screen.clone());
  }
  if !enabled { w.direct_fullscreen.store(false,Ordering::Release); }
  crate::arch::runtime::with_local_interrupts_masked(||w.geometry.lock().output=enabled.then_some(screen.mode.geometry));
  Some((w,s.gpu.as_ref().is_some_and(Graphics::desktop)))
 }) else{return 0;};
 if is_desktop {desktop::fullscreen(id,enabled);} else {desktop::configure_direct(id, w.bounds(), enabled, None);}
 unsafe{g.write(w.bounds())};1
}
extern "C" fn window_visible(id:u64,visible:i32)->i32 {
 with_state(|s|{
  let Some(w) = window(s,id) else { return 0 };
  if s.gpu.as_ref().is_some_and(Graphics::desktop) && !desktop::scanout_exclusive() {
      desktop::set_visible(id, visible != 0);
  } else {
      desktop::configure_direct(id, w.bounds(), w.fullscreen(), Some(visible != 0));
  }
  1
 })
}
unsafe extern "C" fn window_title(id:u64,title:*const c_char)->i32 {
 let (found, is_desktop) = with_state(|s| (window(s,id).is_some(), s.gpu.as_ref().is_some_and(Graphics::desktop)));
 if !found { return 0; }
 if is_desktop {
  let text = unsafe { copy_c_title(title) }.unwrap_or_default();
  crate::desktop_window::set_title(id, text);
 }
 1
}
extern "C" fn window_relative(id:u64,enabled:i32)->i32 {
 if with_state(|s|window(s,id)).is_none() {return 0;}
 let on = enabled != 0;
 crate::desktop_window::set_relative_pointer(id, on);
 1
}
extern "C" fn window_destroy(id:u64){
 let is_desktop=with_state(|s|{
  let is_desktop=s.gpu.as_ref().is_some_and(Graphics::desktop);
  if let Some(index) = s.windows.iter().position(|w| w.id == id) {
      s.windows.remove(index).closed.store(true,Ordering::Release);
  }
  is_desktop
 });
 if is_desktop {desktop::close(id);} else {desktop::unregister(id);}
}
unsafe extern "C" fn retain(p:*mut c_void)->i32 {
 if SURFACE_LEASES.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1)).is_err() {return -3;}
 unsafe{Arc::increment_strong_count(p.cast::<Window>())};0
}
unsafe extern "C" fn release(p:*mut c_void){
 unsafe{Arc::decrement_strong_count(p.cast::<Window>())};
 if SURFACE_LEASES.fetch_sub(1,Ordering::AcqRel) == 1 { finish_stop(); }
}
unsafe extern "C" fn snapshot(p:*mut c_void,e:*mut Extent)->i32 {let w=unsafe{&*p.cast::<Window>()};if w.closed.load(Ordering::Acquire){return -1000000000;}let g=w.bounds();unsafe{e.write(Extent{width:g.width,height:g.height})};0}
struct Connection{inner:Consumer,screen:Arc<Screen>,direct_desktop:bool}
unsafe extern "C" fn submit(p:*mut c_void,q:*mut c_void,i:u64,r:*mut u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.submit)(c.inner.context,q,i,r)}}
unsafe extern "C" fn poll(p:*mut c_void,r:u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.poll)(c.inner.context,r)}}
unsafe extern "C" fn disconnect(p:*mut c_void)->i32 {
 let c=unsafe{&*p.cast::<Connection>()};let result=unsafe{(c.inner.disconnect)(c.inner.context)};
 if result!=0{return result;} // Quarantine the connection and screen with its GPU backing.
 let c=unsafe{Box::from_raw(p.cast::<Connection>())};
 let direct_desktop = c.direct_desktop;
 c.screen.release_with(|| {
  if direct_desktop {crate::desktop_window::release_scanout();}
 });
 finish_stop();
 0
}
unsafe extern "C" fn create_image(p:*mut c_void,i:*const c_void,image:*mut u64,memory:*mut u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.create_image.unwrap())(c.inner.context,i,image,memory)}}
unsafe extern "C" fn destroy_image(p:*mut c_void,image:u64,memory:u64){unsafe{let c=&*p.cast::<Connection>();(c.inner.destroy_image.unwrap())(c.inner.context,image,memory)}}
unsafe extern "C" fn prepare_destroy(p:*mut c_void)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.prepare_destroy.unwrap())(c.inner.context)}}
unsafe extern "C" fn wait_retired(p:*mut c_void,receipt:u64,timeout:u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.wait_retired.unwrap())(c.inner.context,receipt,timeout)}}
unsafe extern "C" fn submit_region(p:*mut c_void,q:*mut c_void,i:u64,r:*mut u64,region:*const c_void,sub:*const c_void)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.submit_region.unwrap())(c.inner.context,q,i,r,region,sub)}}
unsafe extern "C" fn connect(p:*mut c_void,d:*mut c_void,info:*const c_void,out:*mut Consumer)->i32 {
 let w=unsafe{&*p.cast::<Window>()};if w.closed.load(Ordering::Acquire){return -1000000000;}
 let screen=w.output();let g=w.bounds();if !matches!(screen.presenter,Presenter::Desktop{..}) && (g.width!=screen.mode.geometry.width || g.height!=screen.mode.geometry.height){return -3;}
 let direct_desktop=w.direct_fullscreen()
  && matches!(screen.presenter,Presenter::Desktop{output,..} if !output.is_null())
  && crate::intel_c10_bus::aspect_fit(g.width,g.height,screen.mode.geometry.width,screen.mode.geometry.height).is_some();
 let exclusive=direct_desktop || !matches!(screen.presenter,Presenter::Desktop{..});
 if !with_state(|s| !desktop::stopping() && window(s,w.id).is_some_and(|live|
     core::ptr::eq(&*live, w) && screen.acquire(w.id,d as usize,exclusive))) {return -1000000001;}
 let index=screen.index;
 let mut claimed_scanout=false;
 let mut inner=core::mem::MaybeUninit::uninit();let result=unsafe{match screen.presenter {
  Presenter::Desktop{output,..} if direct_desktop=>{
   if !crate::desktop_window::claim_or_hold_scanout(){-3}else{
    claimed_scanout=true;
    aluminos_anv_wsi_presenter(output.cast(),d,index,info,inner.as_mut_ptr())
   }
  }
  Presenter::Desktop{intel,..}=>{
   unsafe extern "C" {fn aluminos_desktop_window_presenter(intel:bool,window:u64,device:*mut c_void,info:*const c_void,out:*mut Consumer)->i32;}
   aluminos_desktop_window_presenter(intel,w.id,d,info,inner.as_mut_ptr())
  }
  Presenter::Software=>-9,
  Presenter::Nvidia=>aluminos_nvk_wsi_presenter(d,index,info,inner.as_mut_ptr()),
  Presenter::Intel(context)=>aluminos_anv_wsi_presenter(context.cast(),d,index,info,inner.as_mut_ptr()),
 }};
 if result!=0{
  let was_last=screen.release();
  if claimed_scanout && was_last {crate::desktop_window::release_scanout();}
  finish_stop();
  return result;
 }
 if direct_desktop {
  desktop::configure_direct(w.id, g, true, Some(true));
  crate::application_runtime::log_line(format_args!(
   "AluminOS: direct-scanout connect id={} extent={}x{} native={}x{}",
   w.id, g.width, g.height, screen.mode.geometry.width, screen.mode.geometry.height
  ));
 }
 let inner=unsafe{inner.assume_init()};
 let create_image=inner.create_image.map(|_|create_image as unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32);
 let destroy_image=inner.destroy_image.map(|_|destroy_image as unsafe extern "C" fn(*mut c_void,u64,u64));
 let prepare_destroy=inner.prepare_destroy.map(|_|prepare_destroy as unsafe extern "C" fn(*mut c_void)->i32);
 let wait_retired=inner.wait_retired.map(|_|wait_retired as unsafe extern "C" fn(*mut c_void,u64,u64)->i32);
 let submit_region=inner.submit_region.map(|_|submit_region as unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64,*const c_void,*const c_void)->i32);
 let c=Box::new(Connection{inner,screen,direct_desktop});unsafe{out.write(Consumer{context:Box::into_raw(c).cast(),submit,poll,disconnect,create_image,destroy_image,prepare_destroy,wait_retired,submit_region})};0
}
unsafe extern "C" fn surface_owner(id:u64,out:*mut c_void)->i32 {
 let out=out.cast::<SurfaceOwner>();
 let Some(w)=with_state(|s|{
     let w = window(s,id)?;
     if desktop::stopping() { return None; }
     SURFACE_LEASES.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1)).ok()?;
     Some(w)
 }) else{return -1000000000;};
 // Transfer one strong reference to the C bridge. It releases this temporary
 // lease after the surface acquires its own reference, including error paths.
 let g=w.bounds();
 let screen=w.output();
 let direct_fullscreen=w.direct_fullscreen()
  && matches!(screen.presenter,Presenter::Desktop{output,..} if !output.is_null())
  && crate::intel_c10_bus::aspect_fit(g.width,g.height,screen.mode.geometry.width,screen.mode.geometry.height).is_some();
 let immediate_present=u32::from(screen.immediate_present || direct_fullscreen);
 let mailbox_present=u32::from(!direct_fullscreen && matches!(screen.presenter,Presenter::Desktop{..}));
 unsafe{out.write(SurfaceOwner{owner:Arc::into_raw(w).cast_mut().cast(),retain,release,snapshot,connect,immediate_present,mailbox_present})};0
}
static DIRECT_CURSOR: AtomicU64 = AtomicU64::new(0);

pub(crate) fn update_direct_cursor(x: i32, y: i32, visible: bool) {
    let packed = (1u64 << 63)
        | (u64::from(visible) << 62)
        | ((u64::from((y as i16) as u16)) << 16)
        | u64::from((x as i16) as u16);
    DIRECT_CURSOR.store(packed, Ordering::Release);
}

pub(crate) fn direct_cursor_state() -> (i32, i32, bool) {
    let v = DIRECT_CURSOR.load(Ordering::Acquire);
    if v & (1u64 << 63) == 0 {
        return (0, 0, false);
    }
    let visible = (v & (1u64 << 62)) != 0;
    let x = i32::from((v & 0xffff) as u16 as i16);
    let y = i32::from(((v >> 16) & 0xffff) as u16 as i16);
    (x, y, visible)
}

pub(crate) fn scancode(key:Key)->u32 {match key {
 Key::Us(c)=>match c.to_ascii_lowercase(){'a'..='z'=>4+c.to_ascii_lowercase() as u32-'a' as u32,'1'..='9'=>30+c as u32-'1' as u32,'0'=>39,' '=>44,'-'=>45,'='=>46,'['=>47,']'=>48,'\\'=>49,';'=>51,'\''=>52,'`'=>53,','=>54,'.'=>55,'/'=>56,_=>0},
 Key::Enter=>40,Key::Escape=>41,Key::Backspace=>42,Key::Tab=>43,Key::CapsLock=>57,Key::Function(n) if (1..=12).contains(&n)=>57+n as u32,
 Key::ScrollLock=>71,Key::Insert=>73,Key::Home=>74,Key::PageUp=>75,Key::Delete=>76,Key::End=>77,Key::PageDown=>78,Key::Right=>79,Key::Left=>80,Key::Down=>81,Key::Up=>82,Key::NumLock=>83,
 Key::LeftControl=>224,Key::LeftShift=>225,Key::LeftAlt=>226,Key::LeftMeta=>227,Key::RightControl=>228,Key::RightShift=>229,Key::RightAlt=>230,Key::RightMeta=>231,_=>0}}
struct Batch(Vec<Event>);impl InputSink for Batch{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
unsafe extern "C" fn window_poll(out:*mut Input)->i32 {
 with_state(|s|{
 for w in &s.windows {
     if crate::desktop_window::take_close(w.id) {
         unsafe{out.write(Input{window:w.id,kind:6,..Default::default()})};
         return 1;
     }
 }
 while let Some(mut event)=crate::desktop_window::next_window_input(){
     let Some(w)=window(s,event.window) else{continue;};
     if event.kind==7 {
         crate::arch::runtime::with_local_interrupts_masked(||{
             let mut bounds=w.geometry.lock();
             bounds.windowed.width=event.geometry.width;
             bounds.windowed.height=event.geometry.height;
             event.geometry=bounds.current();
         });
     }
     unsafe{out.write(event)};return 1;
 }
 let mut batch=Batch(Vec::new());
 if s.gpu.as_ref().is_some_and(Graphics::desktop){crate::desktop_window::poll_input(&mut batch);}
 for d in &mut s.inputs{if let Err(error)=d.poll(128,&mut batch){panic!("native input poll: {error:?}");}}
 if batch.0.is_empty() { return 0; }
 let (focus, relative) = desktop::direct_input();
 if let Some(w)=window(s,focus){let g=w.bounds();if !s.position_seeded && g.width != 0 && g.height != 0 {s.position=[(g.width / 2) as f32, (g.height / 2) as f32]; s.position_seeded = true; update_direct_cursor(s.position[0] as i32, s.position[1] as i32, !relative);}let cursor_scale = (crate::desktop_window::desktop_dpi() as f32 / 96.0).max(1.0);for event in batch.0 {let mut e=Input{window:w.id,..Default::default()};match event {
 Event::Key{key,state}=>{if state==KeyState::Repeat{continue;}e.kind=1;e.code=scancode(key);e.flags=u32::from(state==KeyState::Pressed);},
 Event::Button{button,pressed}=>{e.kind=3;e.code=match button{Button::Primary=>1,Button::Middle=>2,Button::Secondary=>3,Button::Back=>4,Button::Forward=>5,Button::Contact=>continue};e.flags=u32::from(pressed);e.x=s.position[0];e.y=s.position[1];},
 Event::Absolute{axis,position}=>{
 if relative{continue;}
 let i=if axis==Axis::X{0}else{1};s.position[i]=f32::from(position)*(if i==0{g.width}else{g.height}).saturating_sub(1) as f32/65535.0;s.position_seeded=true;
 update_direct_cursor(s.position[0] as i32, s.position[1] as i32, true);
 e.kind=2;e.x=s.position[0];e.y=s.position[1];},
 Event::Relative{axis,delta}=>{
 let i=if axis==Axis::X{0}else{1};e.kind=2;
 if relative{update_direct_cursor(s.position[0] as i32, s.position[1] as i32, false);e.flags=1;if i==0{e.x=delta as f32}else{e.y=delta as f32}}
 else{s.position[i]=(s.position[i]+delta as f32 * cursor_scale).clamp(0.0,(if i==0{g.width}else{g.height}).saturating_sub(1) as f32);s.position_seeded=true;update_direct_cursor(s.position[0] as i32, s.position[1] as i32, true);e.x=s.position[0];e.y=s.position[1];}},
 Event::Scroll{axis,steps} | Event::ScrollPrecise{axis,units:steps}=>{
     let ticks=if matches!(event,Event::ScrollPrecise{..}){steps as f32/120.0}else{steps as f32};
     e.kind=4;if axis==Axis::X{e.x=ticks}else{e.y=-ticks}
 },
 Event::Pen{..}=>continue, // This window ABI exposes pointer/button compatibility only.
 Event::Resynchronize=>{e.kind=5;e.flags=0;desktop::queue_direct(e);e.flags=1;},}
 desktop::queue_direct(e);}}
 if let Some(e)=desktop::next_window_input(){unsafe{out.write(e)};1}else{0}
 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teardown_waits_for_leases_and_last_disconnect() {
        let screen = Arc::new(Screen {
            index: 0, mode: Output { geometry: Geometry::default(), refresh: 0 },
            presenter: Presenter::Software, immediate_present: false,
            claim: spin::Mutex::new(ScreenClaim::default()),
        });
        let screens = [screen.clone()];
        assert!(!can_detach(false, false, 0, &screens));
        assert!(!can_detach(true, true, 0, &screens));
        assert!(!can_detach(true, false, 1, &screens));
        assert!(screen.acquire(1, 2, false));
        assert!(screen.acquire(3, 4, false));
        screen.release_with(|| panic!("second swapchain still connected"));
        assert!(!can_detach(true, false, 0, &screens));
        screen.release_with(|| {
            assert!(!screen.acquire(5, 6, false));
            assert!(!can_detach(true, false, 0, &screens));
        });
        assert!(can_detach(true, false, 0, &screens));
    }
}
