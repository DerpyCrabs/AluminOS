//! Standalone native Vulkan application: real display outputs, window leases,
//! input and audio. The device is borrowed only through its serialized service.
use alloc::{boxed::Box,sync::Arc,vec::Vec,collections::VecDeque};
use core::{ffi::{c_void,c_char},sync::atomic::{AtomicPtr,AtomicBool,AtomicUsize,Ordering}};
use aluminos_input::{InputSource,InputSink,Event,Key,KeyState,Axis,Button};
use crate::{nvidia_probe::RetainedDisplay,mesa_gpu::Operations};
use crate::native_window::{Geometry,Output,Input,Provider,Proc};
#[derive(Default)]
struct ScreenClaim {window:u64,device:usize,users:usize}
impl ScreenClaim {
 fn acquire(&mut self,window:u64,device:usize)->bool {
  if window==0 || device==0 || self.users==usize::MAX || (self.users!=0 && (self.window!=window || self.device!=device)){return false;}
  self.window=window;self.device=device;self.users+=1;true
 }
 fn release(&mut self){assert!(self.users>0);self.users-=1;if self.users==0{self.window=0;self.device=0;}}
}
enum Presenter { Nvidia, Intel(*mut c_void) }
struct GameScanout { output:*mut c_void, dispatch:*mut c_void, display:spin::Mutex<crate::intel_memory::BrowserScanout> }
struct Screen {
 index:u32,mode:Output,claim:spin::Mutex<ScreenClaim>,
 presenter:Presenter,immediate_present:bool,
}
impl Screen {
 fn claimed(&self)->bool {crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().users!=0)}
 fn acquire(&self,window:u64,device:usize)->bool {crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().acquire(window,device))}
 fn release(&self){crate::arch::runtime::with_local_interrupts_masked(||self.claim.lock().release());}
}
struct Window {id:u64,screen:spin::Mutex<Arc<Screen>>,geometry:spin::Mutex<Geometry>,closed:AtomicBool,relative:AtomicBool}
impl Window {
 fn bounds(&self)->Geometry{crate::arch::runtime::with_local_interrupts_masked(||*self.geometry.lock())}
 fn set_bounds(&self,g:Geometry){crate::arch::runtime::with_local_interrupts_masked(||*self.geometry.lock()=g);}
 fn output(&self)->Arc<Screen>{crate::arch::runtime::with_local_interrupts_masked(||self.screen.lock().clone())}
 fn set_output(&self,o:Arc<Screen>){crate::arch::runtime::with_local_interrupts_masked(||*self.screen.lock()=o);}
}
enum Graphics {
 Nvidia{gpu:Box<RetainedDisplay>,owner:*mut c_void,info:crate::nvidia_gsp_init::RenderInfo},
 Intel{gpu:crate::intel_application::GraphicsOwner,scanout:Box<GameScanout>},
}
struct State {gpu:Option<Graphics>,provider:&'static Provider,
 leases:AtomicUsize,screens:Vec<Arc<Screen>>,windows:Vec<Arc<Window>>,next:u64,
 inputs:alloc::vec::Vec<crate::input_device::NativeInput>,usb_services:Vec<crate::usb_service::Running>,events:VecDeque<Input>,position:[f32;2],visible:Option<u64>}
static STATE:AtomicPtr<State>=AtomicPtr::new(core::ptr::null_mut());
// Immutable identity is separate from the exclusively borrowed UI state.
static UI_OWNER:spin::Once<aluminos_scheduler::ThreadId>=spin::Once::new();
#[repr(C)] struct ApplicationGpu {owner:*mut c_void,ops:Operations,info:crate::nvidia_gsp_init::RenderInfo,release:unsafe extern "C" fn(*mut c_void)}
#[repr(C)] struct Extent {width:u32,height:u32}
#[repr(C)] struct Consumer {context:*mut c_void,submit:unsafe extern "C" fn(*mut c_void,*mut c_void,u64,*mut u64)->i32,poll:unsafe extern "C" fn(*mut c_void,u64)->i32,disconnect:unsafe extern "C" fn(*mut c_void)->i32,
 create_image:Option<unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32>,
 destroy_image:Option<unsafe extern "C" fn(*mut c_void,u64,u64)>,prepare_destroy:Option<unsafe extern "C" fn(*mut c_void)->i32>,
 wait_retired:Option<unsafe extern "C" fn(*mut c_void,u64,u64)->i32>}
const _:()=assert!(core::mem::size_of::<Consumer>()==8*core::mem::size_of::<usize>());
#[repr(C)] struct SurfaceOwner {owner:*mut c_void,retain:unsafe extern "C" fn(*mut c_void)->i32,release:unsafe extern "C" fn(*mut c_void),snapshot:unsafe extern "C" fn(*mut c_void,*mut Extent)->i32,connect:unsafe extern "C" fn(*mut c_void,*mut c_void,*const c_void,*mut Consumer)->i32,immediate_present:u32}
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
 output:window_output,create:window_create,geometry:window_geometry,fullscreen:window_fullscreen,
 visible:window_visible,title:window_title,relative:window_relative,destroy:window_destroy,poll:window_poll,
 vulkan_proc:aluminos_nvk_application_proc,vulkan_surface:aluminos_nvk_application_surface,vulkan_support:aluminos_nvk_application_support,
};
fn current()->aluminos_scheduler::ThreadId {crate::smp_runtime::homes().current().expect("native application home").current_id()}
fn state()->&'static mut State {
 let p=STATE.load(Ordering::Acquire);assert!(!p.is_null(),"native application not installed");
 // SAFETY: window mutations run on the sole authenticated UI task; callbacks
 // retain only independent Arc/atomic window metadata, never this mutable view.
 assert_eq!(current(),*UI_OWNER.get().expect("native UI owner installed"),"native UI owner");
 unsafe{&mut *p}
}
fn window(s:&State,id:u64)->Option<Arc<Window>> {s.windows.iter().find(|w|w.id==id && !w.closed.load(Ordering::Acquire)).cloned()}
pub(crate) fn start(mut gpu:Box<RetainedDisplay>,inputs:alloc::vec::Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames) {
 crate::mesa_gpu::initialize(&mut gpu).expect("application GPU initialization");
 crate::native_usb_audio::install(||Some(current()));
 gpu.install_audio(||Some(current()),|args|crate::application_runtime::output(alloc::format!("AluminOS: HDA {args}\n").as_bytes())).expect("application audio");
 let mut screens=Vec::new();let mut x=0i32;
 for i in 0..gpu.render_output_count(){let surface=gpu.render_output_surface(i).unwrap();let (_,_,timing)=gpu.render_output_mode(i).unwrap();
  screens.push(Arc::new(Screen{index:i as u32,presenter:Presenter::Nvidia,immediate_present:true,mode:Output{geometry:Geometry{x,y:0,width:surface.width,height:surface.height},refresh:timing.refresh_millihz().unwrap()},claim:spin::Mutex::new(ScreenClaim::default())}));x=x.checked_add(surface.width as i32).unwrap();}
 let info=gpu.render_info().expect("application GPU identity");
 let owner=unsafe{aluminos_nvk_owner_create((&mut *gpu as *mut RetainedDisplay).cast(),&Operations::native())};assert!(!owner.is_null());
 install(Graphics::Nvidia{gpu,owner,info},&WINDOW_PROVIDER,screens,inputs,frames);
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
 let display=crate::intel_application::discover_display(&gpu).expect("Intel application HDMI mode");
 let timing=display.0;
 let (gpu,scanout)=crate::intel_application::GraphicsOwner::new(gpu,frames,display,true);
 let mode=Output{geometry:Geometry{x:0,y:0,width:timing.width,height:timing.height},refresh:timing.refresh_millihz().unwrap()};
 let mut scanout=Box::new(GameScanout{output:core::ptr::null_mut(),dispatch:gpu.dispatch(),display:spin::Mutex::new(scanout)});
 scanout.output=unsafe{aluminos_anv_output_create(core::ptr::from_ref(&*scanout).cast())};
 assert!(!scanout.output.is_null(),"Intel output worker");
 let screen=Arc::new(Screen{index:0,mode,claim:spin::Mutex::new(ScreenClaim::default()),presenter:Presenter::Intel(scanout.output),immediate_present:true});
 crate::native_usb_audio::install(||Some(current()));
 install(Graphics::Intel{gpu,scanout},&INTEL_PROVIDER,alloc::vec![screen],inputs,frames);
}
fn install(gpu:Graphics,provider:&'static Provider,screens:Vec<Arc<Screen>>,inputs:Vec<crate::input_device::NativeInput>,frames:&'static crate::frame_owner::Frames) {
 assert!(UI_OWNER.get().is_none(),"native application already installed");
 UI_OWNER.call_once(current);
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
 let s=Box::new(State{gpu:Some(gpu),provider,leases:AtomicUsize::new(0),screens,windows:Vec::new(),next:1,inputs,usb_services,events:VecDeque::new(),position:[0.0;2],visible:None});
 assert!(STATE.compare_exchange(core::ptr::null_mut(),Box::into_raw(s),Ordering::Release,Ordering::Relaxed).is_ok());
 assert!(crate::native_window::install(provider));
 crate::application_runtime::output(b"AluminOS: native-application devices=ready graphics=vulkan input=ready\n");
}
pub(crate) fn stop(){
 if STATE.load(Ordering::Acquire).is_null(){return;}
 let s=state();if s.gpu.is_none(){return;}
 assert_eq!(s.leases.load(Ordering::Acquire),0,"application Vulkan instances still alive");
 assert!(s.screens.iter().all(|o|!o.claimed()),"application swapchains still alive");
 assert!(crate::native_window::uninstall(s.provider));
 loop {
  let service=crate::arch::runtime::with_local_interrupts_masked(||s.usb_services.pop());
  let Some(service)=service else{break;};service.stop().expect("application USB join");
 }
 match s.gpu.take().unwrap(){
  Graphics::Nvidia{gpu,owner,..}=>{unsafe{aluminos_nvk_owner_destroy(owner)};gpu.shutdown().expect("application GPU shutdown");}
  Graphics::Intel{gpu,scanout}=>{unsafe{aluminos_anv_output_destroy(scanout.output)};gpu.finish(scanout.display.into_inner().stop()).expect("Intel application shutdown");}
 }
 crate::application_runtime::output(b"AluminOS: native-application shutdown=verified\n");
}
unsafe extern "C" fn release_gpu(_: *mut c_void){let s=state();assert_eq!(s.leases.fetch_sub(1,Ordering::AcqRel),1);}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_window_v1_gpu_acquire(out:*mut ApplicationGpu)->i32 {
 let s=state();let Some(Graphics::Nvidia{owner,info,..})=s.gpu.as_ref() else{return -3;};if s.leases.compare_exchange(0,1,Ordering::AcqRel,Ordering::Acquire).is_err(){return -3;}
 unsafe{out.write(ApplicationGpu{owner:*owner,ops:*aluminos_nvk_owner_callbacks(),info:*info,release:release_gpu});}0
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_application_create(info:*const c_void,allocator:*const c_void,out:*mut *mut c_void)->i32 {
 unsafe{out.write(core::ptr::null_mut());}
 let Some(Graphics::Intel{gpu,..})=state().gpu.as_ref() else{return -3;};
 unsafe{gpu.create_instance(info,allocator,out)}
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_scanout_image(context:*const GameScanout,address:u64,install:bool)->i32 {
 let scanout=unsafe{&*context};
 let result=unsafe{crate::intel_memory::owner::on_home(scanout.dispatch,|p|{
     let provider=&mut *p.cast::<crate::intel_memory::owner::Provider<'_>>();
     match provider.scanout_mapping(address,install) {
         Ok(())=>0,Err(e)=>e,
     }
 })};
 match result {0=>0,2=>-2,_=>-4}
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_anv_flip_image(context:*const GameScanout,address:u64,pitch:u32,immediate:bool)->i32 {
 let scanout=unsafe{&*context};
 let mut start=None;
 let mut base=0;
 // The presenter retains the GGTT mapping until this call confirms SURFLIVE.
 // Releasing the device home between observations lets RCS accept new work.
 for _ in 0..100_000 {
     let status=unsafe{crate::intel_memory::owner::on_home(scanout.dispatch,|p|{
         let provider=&*p.cast::<crate::intel_memory::owner::Provider<'_>>();
         let mut display=scanout.display.lock();
         if address==0 {
             let slot=display.back_slot();
             return if display.flip(slot,false).is_ok(){0}else{4};
         }
         if start.is_none(){
             let Some(mapped)=provider.scanout_address(address) else{return 4;};
             base=mapped;
         }
         match display.tile4_flip_step(base,pitch,immediate,&mut start){
             Ok(true)=>0,Ok(false)=>1,Err(_)=>4,
         }
     })};
     if status!=1{return if status==0{0}else{-4};}
 }
 -4
}
unsafe extern "C" fn window_output(index:u32,out:*mut Output)->i32 {let s=state();let Some(screen)=s.screens.get(index as usize)else{return 0;};unsafe{out.write(screen.mode)};1}
unsafe extern "C" fn window_create(_: *const c_char,g:*mut Geometry)->u64 {
 let s=state();let geometry=unsafe{*g};if geometry.width==0 || geometry.height==0{return 0;}
 let Some(screen)=s.screens.first().cloned()else{return 0;};let id=s.next;s.next=s.next.checked_add(1).expect("window identity exhausted");
 s.windows.push(Arc::new(Window{id,screen:spin::Mutex::new(screen),geometry:spin::Mutex::new(geometry),closed:AtomicBool::new(false),relative:AtomicBool::new(false)}));id
}
unsafe extern "C" fn window_geometry(id:u64,g:*mut Geometry)->i32 {let Some(w)=window(state(),id)else{return 0;};let geometry=unsafe{*g};if geometry.width==0 || geometry.height==0{return 0;}w.set_bounds(geometry);1}
unsafe extern "C" fn window_fullscreen(id:u64,output:u32,enabled:i32,g:*mut Geometry)->i32 {
 let s=state();let Some(w)=window(s,id)else{return 0;};let Some(screen)=s.screens.get(output as usize).cloned()else{return 0;};
 if enabled==0{unsafe{g.write(w.bounds())};return 1;}
 if w.output().claimed(){return 0;}
 let geometry=screen.mode.geometry;w.set_output(screen);w.set_bounds(geometry);unsafe{g.write(geometry)};1
}
extern "C" fn window_visible(id:u64,visible:i32)->i32 {
 let s=state();if window(s,id).is_none(){return 0;}s.visible=if visible!=0{Some(id)}else{None};
 s.events.push_back(Input{window:id,kind:5,flags:u32::from(visible!=0),..Default::default()});1
}
extern "C" fn window_title(id:u64,_:*const c_char)->i32 {i32::from(window(state(),id).is_some())}
extern "C" fn window_relative(id:u64,enabled:i32)->i32 {let Some(w)=window(state(),id)else{return 0;};w.relative.store(enabled!=0,Ordering::Release);1}
extern "C" fn window_destroy(id:u64){let s=state();if let Some(w)=window(s,id){w.closed.store(true,Ordering::Release);}s.windows.retain(|w|w.id!=id);if s.visible==Some(id){s.visible=None;}}
unsafe extern "C" fn retain(p:*mut c_void)->i32 {unsafe{Arc::increment_strong_count(p.cast::<Window>())};0}
unsafe extern "C" fn release(p:*mut c_void){unsafe{Arc::decrement_strong_count(p.cast::<Window>())};}
unsafe extern "C" fn snapshot(p:*mut c_void,e:*mut Extent)->i32 {let w=unsafe{&*p.cast::<Window>()};if w.closed.load(Ordering::Acquire){return -1000000000;}let g=w.bounds();unsafe{e.write(Extent{width:g.width,height:g.height})};0}
struct Connection{inner:Consumer,screen:Arc<Screen>}
unsafe extern "C" fn submit(p:*mut c_void,q:*mut c_void,i:u64,r:*mut u64)->i32 {let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.submit)(c.inner.context,q,i,r)}}
unsafe extern "C" fn poll(p:*mut c_void,r:u64)->i32 {let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.poll)(c.inner.context,r)}}
unsafe extern "C" fn disconnect(p:*mut c_void)->i32 {
 let c=unsafe{&*p.cast::<Connection>()};let result=unsafe{(c.inner.disconnect)(c.inner.context)};
 if result!=0{return result;} // Quarantine the connection and screen with its GPU backing.
 let c=unsafe{Box::from_raw(p.cast::<Connection>())};c.screen.release();0
}
unsafe extern "C" fn create_image(p:*mut c_void,i:*const c_void,image:*mut u64,memory:*mut u64)->i32 {let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.create_image.unwrap())(c.inner.context,i,image,memory)}}
unsafe extern "C" fn destroy_image(p:*mut c_void,image:u64,memory:u64){let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.destroy_image.unwrap())(c.inner.context,image,memory)}}
unsafe extern "C" fn prepare_destroy(p:*mut c_void)->i32 {let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.prepare_destroy.unwrap())(c.inner.context)}}
unsafe extern "C" fn wait_retired(p:*mut c_void,receipt:u64,timeout:u64)->i32 {let c=unsafe{&*p.cast::<Connection>()};unsafe{(c.inner.wait_retired.unwrap())(c.inner.context,receipt,timeout)}}
unsafe extern "C" fn connect(p:*mut c_void,d:*mut c_void,info:*const c_void,out:*mut Consumer)->i32 {
 let w=unsafe{&*p.cast::<Window>()};if w.closed.load(Ordering::Acquire){return -1000000000;}
 let screen=w.output();let g=w.bounds();if g.width!=screen.mode.geometry.width || g.height!=screen.mode.geometry.height{return -3;}
 if !screen.acquire(w.id,d as usize){return -1000000001;}
 let index=screen.index;
 let mut inner=core::mem::MaybeUninit::uninit();let result=unsafe{match screen.presenter {
  Presenter::Nvidia=>aluminos_nvk_wsi_presenter(d,index,info,inner.as_mut_ptr()),
  Presenter::Intel(context)=>aluminos_anv_wsi_presenter(context.cast(),d,index,info,inner.as_mut_ptr()),
 }};
 if result!=0{screen.release();return result;}
 let inner=unsafe{inner.assume_init()};
 let create_image=inner.create_image.map(|_|create_image as unsafe extern "C" fn(*mut c_void,*const c_void,*mut u64,*mut u64)->i32);
 let destroy_image=inner.destroy_image.map(|_|destroy_image as unsafe extern "C" fn(*mut c_void,u64,u64));
 let prepare_destroy=inner.prepare_destroy.map(|_|prepare_destroy as unsafe extern "C" fn(*mut c_void)->i32);
 let wait_retired=inner.wait_retired.map(|_|wait_retired as unsafe extern "C" fn(*mut c_void,u64,u64)->i32);
 let c=Box::new(Connection{inner,screen});unsafe{out.write(Consumer{context:Box::into_raw(c).cast(),submit,poll,disconnect,create_image,destroy_image,prepare_destroy,wait_retired})};0
}
#[unsafe(no_mangle)] unsafe extern "C" fn aluminos_window_v1_surface_owner(id:u64,out:*mut SurfaceOwner)->i32 {
 let Some(w)=window(state(),id)else{return -1000000000;};
 // Transfer one strong reference to the C bridge. It releases this temporary
 // lease after the surface acquires its own reference, including error paths.
 let immediate_present=u32::from(w.output().immediate_present);
 unsafe{out.write(SurfaceOwner{owner:Arc::into_raw(w).cast_mut().cast(),retain,release,snapshot,connect,immediate_present})};0
}
fn scancode(key:Key)->u32 {match key {
 Key::Us(c)=>match c.to_ascii_lowercase(){'a'..='z'=>4+c.to_ascii_lowercase() as u32-'a' as u32,'1'..='9'=>30+c as u32-'1' as u32,'0'=>39,' '=>44,'-'=>45,'='=>46,'['=>47,']'=>48,'\\'=>49,';'=>51,'\''=>52,'`'=>53,','=>54,'.'=>55,'/'=>56,_=>0},
 Key::Enter=>40,Key::Escape=>41,Key::Backspace=>42,Key::Tab=>43,Key::CapsLock=>57,Key::Function(n) if (1..=12).contains(&n)=>57+n as u32,
 Key::ScrollLock=>71,Key::Insert=>73,Key::Home=>74,Key::PageUp=>75,Key::Delete=>76,Key::End=>77,Key::PageDown=>78,Key::Right=>79,Key::Left=>80,Key::Down=>81,Key::Up=>82,Key::NumLock=>83,
 Key::LeftControl=>224,Key::LeftShift=>225,Key::LeftAlt=>226,Key::LeftMeta=>227,Key::RightControl=>228,Key::RightShift=>229,Key::RightAlt=>230,Key::RightMeta=>231,_=>0}}
struct Batch(Vec<Event>);impl InputSink for Batch{fn batch(&mut self,e:&[Event]){self.0.extend_from_slice(e);}}
unsafe extern "C" fn window_poll(out:*mut Input)->i32 {
 let s=state();if s.events.is_empty(){let mut batch=Batch(Vec::new());for d in &mut s.inputs{if let Err(error)=d.poll(128,&mut batch){panic!("native input poll: {error:?}");}}
 if let Some(w)=s.visible.and_then(|id|window(s,id)){let g=w.bounds();for event in batch.0 {let mut e=Input{window:w.id,..Default::default()};match event {
 Event::Key{key,state}=>{if state==KeyState::Repeat{continue;}e.kind=1;e.code=scancode(key);e.flags=u32::from(state==KeyState::Pressed);},
 Event::Button{button,pressed}=>{e.kind=3;e.code=match button{Button::Primary=>1,Button::Middle=>2,Button::Secondary=>3,Button::Back=>4,Button::Forward=>5,Button::Contact=>continue};e.flags=u32::from(pressed);},
 Event::Absolute{axis,position}=>{
 if w.relative.load(Ordering::Acquire){continue;}
 let i=if axis==Axis::X{0}else{1};s.position[i]=f32::from(position)*(if i==0{g.width}else{g.height}).saturating_sub(1) as f32/65535.0;
 e.kind=2;e.x=s.position[0];e.y=s.position[1];},
 Event::Relative{axis,delta}=>{
 let i=if axis==Axis::X{0}else{1};e.kind=2;
 if w.relative.load(Ordering::Acquire){e.flags=1;if i==0{e.x=delta as f32}else{e.y=delta as f32}}
 else{s.position[i]=(s.position[i]+delta as f32).clamp(0.0,(if i==0{g.width}else{g.height}).saturating_sub(1) as f32);e.x=s.position[0];e.y=s.position[1];}},
 Event::Scroll{axis,steps}=>{e.kind=4;if axis==Axis::X{e.x=steps as f32}else{e.y=-(steps as f32)}},
 Event::Pen{..}=>continue, // This window ABI exposes pointer/button compatibility only.
 Event::Resynchronize=>{e.kind=5;e.flags=0;s.events.push_back(e);e.flags=1;},}
 s.events.push_back(e);}}}
 if let Some(e)=s.events.pop_front(){unsafe{out.write(e)};1}else{0}
}
