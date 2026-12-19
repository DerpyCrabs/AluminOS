//! Native desktop window leases, input and Vulkan presentation.
use alloc::{boxed::Box,sync::Arc,vec::Vec};
use crate::desktop_window as desktop;
use core::{ffi::{c_void,c_char},sync::atomic::{AtomicPtr,Ordering}};
use aluminos_input::{InputSink,Event,Key,KeyState,Axis,Button};
use crate::mesa_gpu::Operations;
use crate::native_window::{Geometry,Output,Input,Provider,Proc};
use aluminos_desktop::native_abi_ffi::*;
#[derive(Clone,Copy)]
enum Presenter { Software, Desktop{ output:*mut c_void, intel:bool } }
pub(crate) struct DesktopScanout { dispatch:*mut c_void, client:usize, pub(crate) display:spin::Mutex<crate::intel_memory::BrowserScanout> }
impl DesktopScanout {
 pub(crate) fn for_desktop(client:usize,dispatch:*mut c_void,display:crate::intel_memory::BrowserScanout)->Box<Self>{
  Box::new(Self{dispatch,client,display:spin::Mutex::new(display)})
 }
 unsafe fn with_provider(&self,call:impl FnOnce(*mut c_void)->i32)->i32{
  unsafe { (&*(self.client as *const crate::intel_memory::owner::ClientContext)).with_provider(c"intel-scanout-map", call) }
 }
}

#[derive(Clone,Copy)]
struct Screen {
 index:u32,mode:Output,presenter:Presenter,immediate_present:bool,
}
impl Screen {
 fn aspect_fit(self, g:NsaRect)->bool {
  let b=self.mode.geometry;
  crate::intel_c10_bus::aspect_fit(g.width,g.height,b.width,b.height).is_some()
 }
}
enum Graphics {
 SoftwareDesktop,
 NvidiaDesktop{owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo},
 Desktop{owner:*mut c_void,snapshot:crate::intel_application::Snapshot,output:*mut c_void},
}
struct State {gpu:Option<Graphics>,provider:&'static Provider,key:u64,
 screen:Screen,
 position:[f32;2],position_seeded:bool}
static STATE:AtomicPtr<State>=AtomicPtr::new(core::ptr::null_mut());
static STATE_LOCK:spin::Mutex<()>=spin::Mutex::new(());
#[repr(C)] struct ApplicationGpu {owner:*mut c_void,ops:Operations,info:crate::nvidia_gsp_init::RenderInfo,release:unsafe extern "C" fn(*mut c_void)}
#[repr(C)] struct Extent {width:u32,height:u32}
type Wait = unsafe extern "C" fn(*mut c_void,u64,u64)->i32;
#[repr(C)] struct Consumer {context:*mut c_void,submit:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32,poll:unsafe extern "C" fn(*mut c_void,u64)->i32,disconnect:unsafe extern "C" fn(*mut c_void)->i32,
 create_image:Option<unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32>,
 destroy_image:Option<unsafe extern "C" fn(*mut c_void,u64,u64)>,prepare_destroy:Option<unsafe extern "C" fn(*mut c_void)->i32>,
 wait_retired:Option<Wait>,wait_presented:Option<Wait>,serialize_present_wait:bool,
 submit_region:Option<unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64,*const c_void,*const c_void)->i32>}
const _:()=assert!(core::mem::size_of::<Consumer>()==11*core::mem::size_of::<usize>());
#[repr(C)] struct SurfaceOwner {owner:*mut c_void,retain:unsafe extern "C" fn(*mut c_void)->i32,release:unsafe extern "C" fn(*mut c_void),snapshot:unsafe extern "C" fn(*mut c_void,*mut Extent)->i32,connect:unsafe extern "C" fn(*mut c_void,*mut c_void,*const c_void,*mut Consumer)->i32,immediate_present:u32,mailbox_present:u32}
unsafe extern "C" {
 fn aluminos_nvk_owner_callbacks()->*const Operations;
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
// A desktop presenter imports images for the entire output layout. Only
// the physical output it was opened against can claim direct scanout.
fn screen_for(s:&State,index:usize)->Option<Screen> {
 let mode=nsa_output(index);
 if mode.bounds.width==0 {return None;}
 let mut screen=s.screen;
 screen.mode=Output{geometry:mode.bounds.into(),refresh:mode.refresh};
 Some(screen)
}
fn window(s:&State,id:u64)->Option<NsaWindow> {
 let w=nsa_window(s.key,id);
 (w.id!=0 && !w.closed && !nsa_runtime().stopping).then_some(w)
}
unsafe extern "C" {
 fn aluminos_anv_application_proc(instance:*mut c_void,name:*const c_char)->Proc;
 fn aluminos_anv_application_surface(id:u64,instance:*mut c_void,allocator:*const c_void,out:*mut u64)->i32;
 fn aluminos_anv_output_create(scanout:*const c_void)->*mut c_void;
 fn aluminos_anv_output_destroy(output:*mut c_void);
 fn aluminos_anv_wsi_presenter(display:*const c_void,device:*mut c_void,index:u32,info:*const c_void,out:*mut Consumer)->i32;
}
static INTEL_PROVIDER:Provider=Provider{vulkan_proc:aluminos_anv_application_proc,vulkan_surface:aluminos_anv_application_surface,..WINDOW_PROVIDER};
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
pub(crate) type VulkanProc = unsafe extern "C" fn(*mut c_void, *const c_char) -> Proc;

pub(crate) fn active_vulkan_proc() -> Option<(VulkanProc, u32)> {
    try_state(|s| {
        let backend = match s.gpu.as_ref()? {
            Graphics::NvidiaDesktop { .. } => 2,
            Graphics::Desktop { .. } => 3,
            Graphics::SoftwareDesktop => return None,
        };
        Some((s.provider.vulkan_proc, backend))
    }).flatten()
}

pub(crate) fn start_software_desktop(mode: Output) {
    let screen = Screen {
        index: 0, mode,
        presenter: Presenter::Software, immediate_present: false,
    };
    install(Graphics::SoftwareDesktop, &SOFTWARE_PROVIDER, screen);
}
pub(crate) fn start_desktop(scanout:Option<usize>,owner:*mut c_void,snapshot:crate::intel_application::Snapshot,mode:Output) {
 let output=scanout.map_or(core::ptr::null_mut(), |context| unsafe { aluminos_anv_output_create(context as *const c_void) });
 let screen=Screen{index:0,mode,presenter:Presenter::Desktop{output,intel:true},immediate_present:true};
 install(Graphics::Desktop{owner,snapshot,output},&INTEL_PROVIDER,screen);
}
pub(crate) fn start_nvidia_desktop(owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo,mode:Output){
 let screen=Screen{index:0,mode,presenter:Presenter::Desktop{output:core::ptr::null_mut(),intel:false},immediate_present:true};
 install(Graphics::NvidiaDesktop{owner,info},&WINDOW_PROVIDER,screen);
}
fn install(gpu:Graphics,provider:&'static Provider,screen:Screen) {
 let backend=match gpu {
  Graphics::SoftwareDesktop=>1,
  Graphics::NvidiaDesktop{..}=>2,
  Graphics::Desktop{..}=>3,
 };
 {
  let index=0;
  let old=nsa_output(index);
  let published=old.bounds.width!=0;
  let mode=NsaOutput{bounds:if published {old.bounds} else {screen.mode.geometry.into()},
   refresh:if published && old.refresh!=0 {old.refresh} else {screen.mode.refresh},
   workspace:old.workspace.max(1),count:old.count.max(1),immediate:screen.immediate_present,
   direct:matches!(screen.presenter,Presenter::Desktop{output,..} if !output.is_null()),..old};
  assert!(old==mode || nsa_display(index,mode),"native display registration");
 }
 let key=nsa_install(current().get(),backend,true);
 assert_ne!(key,0,"native application already installed");
 let s=Box::new(State{gpu:Some(gpu),provider,key,screen,position:[0.0;2],position_seeded:false});
 assert!(STATE.compare_exchange(core::ptr::null_mut(),Box::into_raw(s),Ordering::Release,Ordering::Relaxed).is_ok());
 assert!(crate::native_window::install(provider));
 if core::ptr::eq(provider,&SOFTWARE_PROVIDER) {
    crate::application_runtime::output(b"AluminOS: native-application devices=ready graphics=software input=ready\n");
 } else {
    crate::application_runtime::output(b"AluminOS: native-application devices=ready graphics=vulkan input=ready\n");
 }
}
pub(crate) fn retired() -> bool {
    nsa_runtime().provider == 0
}

pub(crate) fn stop() {
    let Some(key)=try_state(|s| {
        nsa_stop(s.key,false);
        s.key
    }) else {return;};
    let mut ids=alloc::vec![0;nsa_pending_ids(key,&mut [])];
    let count=nsa_pending_ids(key,&mut ids);
    for &id in &ids[..count] {
        desktop::close(id);
    }
    finish_stop();
}

// Device calls run after the last callback, scanout restore and compositor unmap.
pub(crate) fn finish_stop() {
    let Some(retired) = try_state(|s| {
        if !nsa_can_detach(s.key) { return None; }
        Some(STATE.swap(core::ptr::null_mut(), Ordering::AcqRel))
    }).flatten() else { return };
    // SAFETY: the single successful swap transfers the installed Box here.
    let mut s = unsafe { Box::from_raw(retired) };
    assert!(crate::native_window::uninstall(s.provider));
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
 }
 let key=s.key;
 drop(s);
 assert!(nsa_uninstall(key,true,true));
 crate::application_runtime::output(b"AluminOS: native-application shutdown=verified\n");
 crate::browser_owner::shell_owner().notify_compositor();
}
unsafe extern "C" fn release_gpu(released: *mut c_void) {
    let finishing = try_state(|s| {
        let Some(Graphics::NvidiaDesktop { owner, .. }) = &s.gpu
            else { return false };
        *owner == released && nsa_gpu_release(s.key,nsa_runtime().gpu) && nsa_runtime().stopping
    });
    if finishing == Some(true) { finish_stop(); }
}
unsafe extern "C" fn nvidia_acquire(out:*mut c_void)->i32 {
 if out.is_null(){return -3;}
 let out=out.cast::<ApplicationGpu>();
 try_state(|s|{
  let Some(Graphics::NvidiaDesktop{owner,info})=s.gpu.as_ref() else{return -3;};
  if desktop::stopping() || nsa_gpu_acquire(s.key)==0 {return -3;}
  unsafe{out.write(ApplicationGpu{owner:*owner,ops:*aluminos_nvk_owner_callbacks(),info:*info,release:release_gpu});}
  0
 }).unwrap_or(-3)
}
unsafe extern "C" fn intel_instance(info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32 {
 if out.is_null(){return -3;}
 unsafe{out.write(core::ptr::null_mut());}
 try_state(|s| match s.gpu.as_ref() {
  _ if nsa_runtime().stopping || desktop::stopping() => -3,
  Some(Graphics::Desktop{owner,snapshot,..})=>{
   unsafe extern "C" {fn aluminos_anv_create_instance(owner:*mut c_void,snapshot:*const crate::intel_application::Snapshot,worker:bool,info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32;}
   unsafe{aluminos_anv_create_instance(*owner,snapshot,true,info,allocator,out)}
  }
  _=>-3,
 }).unwrap_or(-3)
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_scanout_image(context:*const DesktopScanout,address:u64,mode:u32,pitch:u32)->i32 {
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
     let frame = nsa_flip(nsa_runtime().provider,true);
     let now = crate::arch::fast_now_ns().unwrap_or(0);
     crate::ux_trace::record(now, 46, 1, frame, now);
 }
 match result {0=>0,2=>-2,_=>-4}
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_flip_image(context:*const DesktopScanout,address:u64,pitch:u32,width:u32,height:u32,rgbx:bool,immediate:bool)->i32 {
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
             let client = &*(scanout.client as *const crate::intel_memory::owner::ClientContext);
             let Some((mapped, _, _)) = client.scanout_on_home(address) else { return 4; };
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
         if nsa_runtime().cursor & (1u64 << 63) == 0 && width != 0 && height != 0 {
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
                     let client = &*(scanout.client as *const crate::intel_memory::owner::ClientContext);
                     if let Some((_, ptr, len)) = client.scanout_on_home(address) && ptr != 0 && len > 0 {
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
             let frame = nsa_flip(nsa_runtime().provider,true);
             let now = crate::arch::fast_now_ns().unwrap_or(0);
             crate::ux_trace::record(now, 46, 0, frame, now);
         }
         return if status==0{0}else{-4};
     }
     if let (Some((event,epoch)),Some(began))=(wait,start){
         let now = crate::arch::fast_now_ns().unwrap_or(began);
         event.wait(epoch, nsa_flip_deadline(began,now,immediate));
     }
 }
 -4
}
unsafe extern "C" fn window_output(index:u32,out:*mut Output)->i32 {
 if out.is_null(){return 0;}
 let mode=nsa_output(index as usize);
 if mode.bounds.width==0 {return 0;}
 unsafe{out.write(Output{geometry:mode.bounds.into(),refresh:mode.refresh})};1
}
unsafe extern "C" fn window_create(title: *const c_char,g:*mut Geometry)->u64 {
 if g.is_null(){return 0;}
 let geometry=unsafe{*g};
 let id=with_state(|s| {
  let i=nsa_initial_output(geometry.into());
  let Some(screen)=screen_for(s,i) else{return 0;};
  desktop::register(nsa_runtime().owner,geometry,screen.mode.refresh)
 });
 if id!=0 && !title.is_null() { unsafe {window_title(id,title)}; }
 id
}
pub(crate) fn set_scaled_fullscreen(id:u64,enabled:bool) {
 if with_state(|s| window(s,id).is_some_and(|w|nsa_style(s.key,id,enabled,w.decorated))) {
  desktop::fullscreen(id,enabled);
 }
}
pub(crate) fn set_client_decorated(id:u64,enabled:bool) {
 if with_state(|s| window(s,id).is_some_and(|w|nsa_style(s.key,id,w.scaled,enabled))) {
  desktop::client_decorated(id,enabled);
 }
}
pub(crate) fn begin_window_move(id:u64) {
 if nsa_runtime().desktop {desktop::begin_move(id);}
}
unsafe extern "C" fn window_geometry(id:u64,g:*mut Geometry)->i32 {
 if g.is_null(){return 0;}
 let geometry=unsafe{*g};
 with_state(|s| {
    if !nsa_geometry(s.key,id,geometry.into()) {return 0;}
    let w=nsa_window(s.key,id);
    let bounds=crate::native_window::WindowBounds{windowed:w.windowed.into(),output:w.fullscreen.then(||w.bounds.into())};
    unsafe{g.write(bounds.current())};
    1
 })
}
unsafe extern "C" fn window_fullscreen(id:u64,output:u32,enabled:i32,g:*mut Geometry)->i32 {
 if g.is_null(){return 0;}
 let enabled=enabled!=0;
 with_state(|s| {
  if !nsa_fullscreen(s.key,id,output as usize,enabled){return 0;}
  desktop::fullscreen(id,enabled);
  unsafe{g.write(nsa_window(s.key,id).bounds.into())};1
 })
}
extern "C" fn window_visible(id:u64,visible:i32)->i32 {
 with_state(|s|{
  let Some(w)=window(s,id) else{return 0;};
  if !desktop::scanout_exclusive() {desktop::set_visible(id,visible!=0);}
  else {desktop::configure_direct(id,w.bounds.into(),w.fullscreen,Some(visible!=0));}
  1
 })
}
unsafe extern "C" fn window_title(id:u64,title:*const c_char)->i32 {
 if with_state(|s|window(s,id)).is_none(){return 0;}
 if nsa_runtime().desktop {
  if title.is_null() {desktop::set_title(id,alloc::string::String::new());}
  else {desktop::queue_title(id,unsafe{core::ffi::CStr::from_ptr(title)}.to_bytes());}
 }
 1
}
extern "C" fn window_relative(id:u64,enabled:i32)->i32 {
 if with_state(|s|window(s,id)).is_none() {return 0;}
 desktop::set_relative_pointer(id,enabled!=0);
 1
}
extern "C" fn window_destroy(id:u64){
 if nsa_runtime().desktop {desktop::close(id);}else{desktop::unregister(id);}
}

// C retains the same opaque address repeatedly. Each reference owns one token.
struct Surface {
 key:u64,id:u64,surface:u64,tokens:spin::Mutex<Vec<u64>>,
}
unsafe extern "C" fn retain(p:*mut c_void)->i32 {
 let w=unsafe{&*p.cast::<Surface>()};
 let token=nsa_retain(w.key,w.id,w.surface);
 if token==0 {return -3;}
 unsafe{Arc::increment_strong_count(p.cast::<Surface>())};
 w.tokens.lock().push(token);
 0
}
unsafe extern "C" fn release(p:*mut c_void){
 let w=unsafe{Arc::from_raw(p.cast::<Surface>())};
 let token=w.tokens.lock().pop().expect("surface reference");
 assert!(nsa_release(w.key,token));
 finish_release(w.key,w.id);
}
fn finish_release(key:u64,id:u64){
 let w=nsa_window(key,id);
 if w.closed {
  if nsa_runtime().desktop {crate::browser_owner::shell_owner().notify_compositor();}
  else {nsa_retire_window(key,id,w.surface);}
 }
 finish_stop();
}
unsafe extern "C" fn snapshot(p:*mut c_void,e:*mut Extent)->i32 {
 let w=unsafe{&*p.cast::<Surface>()};
 let status=nsa_surface_probe(w.key,w.id,w.surface);
 if status!=0 {return status;}
 let g=nsa_window(w.key,w.id).bounds;
 unsafe{e.write(Extent{width:g.width,height:g.height})};0
}
struct Connection{inner:Consumer,key:u64,id:u64,token:u64,direct_desktop:bool}
unsafe extern "C" fn submit(p:*mut c_void,q:*mut c_void,i:u64,r:*mut u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.submit)(c.inner.context,q,i,r)}}
unsafe extern "C" fn poll(p:*mut c_void,r:u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.poll)(c.inner.context,r)}}
unsafe extern "C" fn disconnect(p:*mut c_void)->i32 {
 let c=unsafe{&*p.cast::<Connection>()};let result=unsafe{(c.inner.disconnect)(c.inner.context)};
 if result!=0{return result;}
 let c=unsafe{Box::from_raw(p.cast::<Connection>())};
 disconnect_claim(c.key,c.id,c.token,c.direct_desktop);
 0
}
fn disconnect_claim(key:u64,id:u64,token:u64,direct:bool) {
 if nsa_disconnect(key,token,true)==2 {
  if direct {desktop::release_scanout();}
  assert!(nsa_disconnected(key,token));
 }
 finish_release(key,id);
}
unsafe extern "C" fn create_image(p:*mut c_void,i:*const c_void,image:*mut u64,memory:*mut u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.create_image.unwrap())(c.inner.context,i,image,memory)}}
unsafe extern "C" fn destroy_image(p:*mut c_void,image:u64,memory:u64){unsafe{let c=&*p.cast::<Connection>();(c.inner.destroy_image.unwrap())(c.inner.context,image,memory)}}
unsafe extern "C" fn prepare_destroy(p:*mut c_void)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.prepare_destroy.unwrap())(c.inner.context)}}
unsafe extern "C" fn wait_retired(p:*mut c_void,receipt:u64,timeout:u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.wait_retired.unwrap())(c.inner.context,receipt,timeout)}}
unsafe extern "C" fn wait_presented(p:*mut c_void,receipt:u64,timeout:u64)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.wait_presented.unwrap())(c.inner.context,receipt,timeout)}}
unsafe extern "C" fn submit_region(p:*mut c_void,q:*mut c_void,i:u64,r:*mut u64,region:*const c_void,sub:*const c_void)->i32 {unsafe{let c=&*p.cast::<Connection>();(c.inner.submit_region.unwrap())(c.inner.context,q,i,r,region,sub)}}
unsafe extern "C" fn connect(p:*mut c_void,d:*mut c_void,info:*const c_void,out:*mut Consumer)->i32 {
 if out.is_null() || info.is_null() || d.is_null(){return -3;}
 let w=unsafe{&*p.cast::<Surface>()};
 let Some((screen,g,direct_desktop,token))=with_state(|s|{
  let live=window(s,w.id)?;
  let screen=screen_for(s,live.screen)?;
  let fit=screen.aspect_fit(live.bounds);
  let direct=nsa_present_modes(w.key,w.id,fit)==1;
  let token=nsa_connect(w.key,w.id,w.surface,d as u64,fit);
  Some((screen,live.bounds,direct,token))
 }) else{return -1000000000;};
 if token==0{return -1000000001;}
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
   desktop::open_presenter(w.key,w.id,w.surface,||aluminos_desktop_window_presenter(intel,w.id,d,info,inner.as_mut_ptr()))
  }
  Presenter::Software=>-9,
 }};
 if result!=0{
  disconnect_claim(w.key,w.id,token,claimed_scanout);
  return result;
 }
 if direct_desktop {
  desktop::configure_direct(w.id, g.into(), true, Some(true));
  crate::application_runtime::log_line(format_args!(
   "AluminOS: direct-scanout connect id={} extent={}x{} native={}x{}",
   w.id, g.width, g.height, screen.mode.geometry.width, screen.mode.geometry.height
  ));
 }
 let inner=unsafe{inner.assume_init()};
 let create_image=inner.create_image.map(|_|create_image as unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32);
 let destroy_image=inner.destroy_image.map(|_|destroy_image as unsafe extern "C" fn(*mut c_void,u64,u64));
 let prepare_destroy=inner.prepare_destroy.map(|_|prepare_destroy as unsafe extern "C" fn(*mut c_void)->i32);
 let wait_retired=inner.wait_retired.map(|_|wait_retired as Wait);
 let wait_presented=inner.wait_presented.map(|_|wait_presented as Wait);
 let serialize_present_wait=inner.serialize_present_wait;
 let submit_region=inner.submit_region.map(|_|submit_region as unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64,*const c_void,*const c_void)->i32);
 let c=Box::new(Connection{inner,key:w.key,id:w.id,token,direct_desktop});unsafe{out.write(Consumer{context:Box::into_raw(c).cast(),submit,poll,disconnect,create_image,destroy_image,prepare_destroy,wait_retired,wait_presented,serialize_present_wait,submit_region})};0
}
unsafe extern "C" fn surface_owner(id:u64,out:*mut c_void)->i32 {
 if out.is_null(){return -1000000000;}
 let out=out.cast::<SurfaceOwner>();
 let Some((w,modes))=with_state(|s|{
  let live=window(s,id)?;
  let fit=screen_for(s,live.screen)?.aspect_fit(live.bounds);
  let modes=nsa_present_modes(s.key,id,fit);
  let token=nsa_retain(s.key,id,live.surface);
  if token==0 {return None;}
  let w=Arc::new(Surface{key:s.key,id,surface:live.surface,tokens:spin::Mutex::new(alloc::vec![token])});
  Some((w,modes))
 }) else{return -1000000000;};
 unsafe{out.write(SurfaceOwner{owner:Arc::into_raw(w).cast_mut().cast(),retain,release,snapshot,connect,
  immediate_present:modes&1,mailbox_present:(modes>>1)&1})};0
}
pub(crate) fn update_direct_cursor(x: i32, y: i32, visible: bool) {
    nsa_cursor(nsa_runtime().provider,x,y,visible);
}

pub(crate) fn direct_cursor_state() -> (i32, i32, bool) {
    let v = nsa_runtime().cursor;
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
 if out.is_null(){return -1;}
 with_state(|s|{
 if let Some(event)=desktop::next_window_input(){unsafe{out.write(event)};return 1;}
 let mut batch=Batch(Vec::new());
 desktop::poll_input(&mut batch);
 if batch.0.is_empty() { return 0; }
 let (focus, relative) = desktop::direct_input();
 if let Some(w)=window(s,focus){let g=w.bounds;if !s.position_seeded && g.width != 0 && g.height != 0 {s.position=[(g.width / 2) as f32, (g.height / 2) as f32]; s.position_seeded = true; update_direct_cursor(s.position[0] as i32, s.position[1] as i32, !relative);}let cursor_scale = (crate::desktop_window::desktop_dpi() as f32 / 96.0).max(1.0);for event in batch.0 {let mut e=Input{window:w.id,..Default::default()};match event {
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
        let bounds = NsaRect { width: 800, height: 600, ..Default::default() };
        assert!(nsa_display(0, NsaOutput { bounds, workspace: 1, count: 1, ..Default::default() }));
        let key = nsa_install(42, 2, true);
        let id = nsa_window_create(key, 42, bounds);
        let surface = nsa_window(key, id).surface;
        let first = nsa_connect(key, id, surface, 1, true);
        let last = nsa_connect(key, id, surface, 2, true);
        let lease = nsa_gpu_acquire(key);
        assert!(nsa_stop(key, false) && nsa_destroy(key, 42, id));
        assert_eq!(nsa_disconnect(key, first, true), 1);
        assert_eq!(nsa_disconnect(key, last, false), 0);
        assert_eq!(nsa_disconnect(key, last, true), 2);
        assert!(!nsa_retire_window(key, id, surface));
        assert!(nsa_disconnected(key, last));
        assert!(nsa_retire_window(key, id, surface));
        assert!(!nsa_can_detach(key));
        assert!(nsa_gpu_release(key, lease));
        assert!(nsa_uninstall(key, true, true) && nsa_teardown());
    }
}
