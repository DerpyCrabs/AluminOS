//! Shared SDL window ABI. A live device owner registers its implementation;
//! an absent provider reports unavailable, independently of CPU architecture.
use core::{ffi::{c_char,c_void},sync::atomic::{AtomicPtr,Ordering}};
#[repr(C)] #[derive(Clone,Copy,Default)]
pub struct Geometry {pub x:i32,pub y:i32,pub width:u32,pub height:u32}
impl Geometry {
    pub(crate) fn initial_output(self, outputs: impl Iterator<Item=Geometry>) -> Option<usize> {
        let overlap = |a:i32, width:u32, b:i32, other:u32| {
            let (a,b)=(i64::from(a),i64::from(b));
            ((a+i64::from(width)).min(b+i64::from(other))-a.max(b)).max(0) as u64
        };
        let mut best=None;
        for (index,screen) in outputs.enumerate() {
            let area=overlap(self.x,self.width,screen.x,screen.width)
                * overlap(self.y,self.height,screen.y,screen.height);
            if best.is_none_or(|(_,previous)|area>previous) { best=Some((index,area)); }
        }
        best.map(|(index,_)|index)
    }
}
pub(crate) struct WindowBounds {
    pub(crate) windowed: Geometry,
    pub(crate) output: Option<Geometry>,
}
impl WindowBounds {
    pub(crate) fn current(&self) -> Geometry {
        self.output.unwrap_or(self.windowed)
    }
}
#[repr(C)] #[derive(Clone,Copy)]
pub struct Output {pub geometry:Geometry,pub refresh:u32}
#[repr(C)] #[derive(Clone,Copy,Default)]
pub struct Input {pub window:u64,pub time:u64,pub kind:u32,pub code:u32,pub flags:u32,pub x:f32,pub y:f32,pub geometry:Geometry}
pub type Proc=Option<unsafe extern "C" fn()>;
pub struct Provider {
 pub output:unsafe extern "C" fn(u32,*mut Output)->i32,
 pub create:unsafe extern "C" fn(*const c_char,*mut Geometry)->u64,
 pub geometry:unsafe extern "C" fn(u64,*mut Geometry)->i32,
 pub fullscreen:unsafe extern "C" fn(u64,u32,i32,*mut Geometry)->i32,
 pub visible:unsafe extern "C" fn(u64,i32)->i32,
 pub title:unsafe extern "C" fn(u64,*const c_char)->i32,
 pub relative:unsafe extern "C" fn(u64,i32)->i32,
 pub destroy:unsafe extern "C" fn(u64),
 pub poll:unsafe extern "C" fn(*mut Input)->i32,
 pub surface_owner:unsafe extern "C" fn(u64,*mut c_void)->i32,
 pub nvidia_acquire:unsafe extern "C" fn(*mut c_void)->i32,
 pub intel_instance:unsafe extern "C" fn(*const c_void,*const c_void,*mut *mut c_void)->i32,
 pub vulkan_proc:unsafe extern "C" fn(*mut c_void,*const c_char)->Proc,
 pub vulkan_surface:unsafe extern "C" fn(u64,*mut c_void,*const c_void,*mut u64)->i32,
 pub vulkan_support:unsafe extern "C" fn(*mut c_void,*mut c_void,u32)->u32,
}
static PROVIDER:AtomicPtr<Provider>=AtomicPtr::new(core::ptr::null_mut());
/// Register only after the owner is ready. Callbacks authenticate their caller.
pub fn install(provider:&'static Provider)->bool {
 PROVIDER.compare_exchange(core::ptr::null_mut(),core::ptr::from_ref(provider).cast_mut(),Ordering::Release,Ordering::Relaxed).is_ok()
}
/// Producers must have joined before removing their provider and retiring devices.
pub fn uninstall(provider:&'static Provider)->bool {
 PROVIDER.compare_exchange(core::ptr::from_ref(provider).cast_mut(),core::ptr::null_mut(),Ordering::AcqRel,Ordering::Acquire).is_ok()
}
pub(crate) fn available() -> bool { !PROVIDER.load(Ordering::Acquire).is_null() }
fn provider()->Option<&'static Provider>{
 // SAFETY: only immutable static providers can be installed; removal never frees them.
 unsafe{PROVIDER.load(Ordering::Acquire).as_ref()}
}
macro_rules! dispatch {
 ($name:ident,$member:ident,($($arg:ident:$ty:ty),*),$ret:ty,$absent:expr)=>{
  #[unsafe(no_mangle)] pub unsafe extern "C" fn $name($($arg:$ty),*)->$ret {
   match provider(){Some(p)=>unsafe{(p.$member)($($arg),*)},None=>$absent}
  }
 };
}
dispatch!(aluminos_window_v1_output,output,(index:u32,out:*mut Output),i32,0);
dispatch!(aluminos_window_v1_create,create,(title:*const c_char,g:*mut Geometry),u64,0);
dispatch!(aluminos_window_v1_geometry,geometry,(id:u64,g:*mut Geometry),i32,0);
dispatch!(aluminos_window_v1_fullscreen,fullscreen,(id:u64,output:u32,enabled:i32,g:*mut Geometry),i32,0);
dispatch!(aluminos_window_v1_visible,visible,(id:u64,visible:i32),i32,0);
dispatch!(aluminos_window_v1_title,title,(id:u64,title:*const c_char),i32,0);
dispatch!(aluminos_window_v1_relative,relative,(id:u64,enabled:i32),i32,0);
dispatch!(aluminos_window_v1_destroy,destroy,(id:u64),(),());
dispatch!(aluminos_window_v1_poll,poll,(out:*mut Input),i32,-1);
dispatch!(aluminos_window_v1_surface_owner,surface_owner,(id:u64,out:*mut c_void),i32,-1000000000);
dispatch!(aluminos_window_v1_gpu_acquire,nvidia_acquire,(out:*mut c_void),i32,-3);
dispatch!(aluminos_anv_application_create,intel_instance,(info:*const c_void,allocator:*const c_void,out:*mut *mut c_void),i32,-3);
dispatch!(aluminos_window_v1_vulkan_proc,vulkan_proc,(instance:*mut c_void,name:*const c_char),Proc,None);
dispatch!(aluminos_window_v1_vulkan_surface,vulkan_surface,(id:u64,instance:*mut c_void,allocator:*const c_void,out:*mut u64),i32,-3);
dispatch!(aluminos_window_v1_vulkan_support,vulkan_support,(instance:*mut c_void,physical:*mut c_void,family:u32),u32,0);

#[cfg(test)]
mod tests {
 use super::*;
 #[test]
 fn window_placement_uses_largest_intersection_and_stable_ties() {
     let rect=|x|Geometry{x,y:0,width:100,height:80};
     let screens=[rect(-100),rect(0),rect(100),rect(200)];
     for (x,index) in [(-80,0),(50,1),(80,2),(195,3),(400,0)] {
         assert_eq!(rect(x).initial_output(screens.into_iter()),Some(index));
     }
     assert_eq!(rect(0).initial_output(core::iter::empty()),None);
 }
 unsafe extern "C" fn output(index:u32,out:*mut Output)->i32 {
  if index!=2{return 0;}
  unsafe{out.write(Output{geometry:Geometry{x:10,y:20,width:800,height:600},refresh:60000})};1
 }
 unsafe extern "C" fn create(_: *const c_char,_:*mut Geometry)->u64{42}
 unsafe extern "C" fn geometry(_:u64,_:*mut Geometry)->i32{1}
 unsafe extern "C" fn fullscreen(_:u64,_:u32,_:i32,_:*mut Geometry)->i32{1}
 unsafe extern "C" fn flag(_:u64,_:i32)->i32{1}
 unsafe extern "C" fn title(_:u64,_:*const c_char)->i32{1}
 unsafe extern "C" fn destroy(_:u64){}
 unsafe extern "C" fn poll(_: *mut Input)->i32{0}
 unsafe extern "C" fn function(){}
 unsafe extern "C" fn proc(_: *mut c_void,_:*const c_char)->Proc{Some(function)}
 unsafe extern "C" fn surface(_:u64,_:*mut c_void,_:*const c_void,out:*mut u64)->i32{unsafe{out.write(73)};0}
 unsafe extern "C" fn support(_: *mut c_void,_:*mut c_void,_:u32)->u32{1}
 unsafe extern "C" fn owner(id:u64,_:*mut c_void)->i32 {if id==42{0}else{-1}}
 unsafe extern "C" fn acquire(_:*mut c_void)->i32 {0}
 unsafe extern "C" fn instance(_:*const c_void,_:*const c_void,_:*mut *mut c_void)->i32 {0}
 static DEVICE:Provider=Provider{output,create,geometry,fullscreen,visible:flag,title,relative:flag,destroy,poll,
  surface_owner:owner,nvidia_acquire:acquire,intel_instance:instance,vulkan_proc:proc,vulkan_surface:surface,vulkan_support:support};
 #[test]
 fn leaving_fullscreen_restores_window_position_and_size() {
     let windowed = Geometry { x: 73, y: 95, width: 800, height: 600 };
     let mut bounds = WindowBounds { windowed, output: None };
     for width in [1920, 2560] {
         bounds.output = Some(Geometry { x: 0, y: 0, width, height: 1440 });
         assert_eq!(bounds.current().width, width);
     }
     bounds.output = None;
     let restored = bounds.current();
     assert_eq!((restored.x, restored.y, restored.width, restored.height), (73, 95, 800, 600));
 }
 #[test]
 fn registration_controls_availability_and_preserves_device_results(){
  let mut out=Output{geometry:Geometry::default(),refresh:7};let mut handle=99;
  unsafe{
   assert_eq!(aluminos_window_v1_output(2,&mut out),0);assert_eq!(out.refresh,7);
   assert!(aluminos_window_v1_vulkan_proc(core::ptr::null_mut(),core::ptr::null()).is_none());
   assert_eq!(aluminos_window_v1_vulkan_surface(42,core::ptr::null_mut(),core::ptr::null(),&mut handle),-3);
   assert_eq!(handle,99);
   assert_eq!(aluminos_window_v1_surface_owner(42,core::ptr::null_mut()),-1000000000);
   assert_eq!(aluminos_window_v1_gpu_acquire(core::ptr::null_mut()),-3);
   assert_eq!(aluminos_anv_application_create(core::ptr::null(),core::ptr::null(),core::ptr::null_mut()),-3);
   assert!(install(&DEVICE));assert!(!install(&DEVICE));
   assert_eq!(aluminos_window_v1_surface_owner(42,core::ptr::null_mut()),0);
   assert_eq!(aluminos_window_v1_gpu_acquire(core::ptr::null_mut()),0);
   assert_eq!(aluminos_anv_application_create(core::ptr::null(),core::ptr::null(),core::ptr::null_mut()),0);
   assert_eq!(aluminos_window_v1_output(2,&mut out),1);assert_eq!(out.refresh,60000);assert_eq!(out.geometry.width,800);
   assert_eq!(aluminos_window_v1_create(core::ptr::null(),&mut out.geometry),42);
   assert!(aluminos_window_v1_vulkan_proc(core::ptr::null_mut(),core::ptr::null()).is_some());
   assert_eq!(aluminos_window_v1_vulkan_surface(42,core::ptr::null_mut(),core::ptr::null(),&mut handle),0);assert_eq!(handle,73);
   assert!(uninstall(&DEVICE));assert!(!uninstall(&DEVICE));
   assert_eq!(aluminos_window_v1_output(2,&mut out),0);
   assert_eq!(aluminos_window_v1_poll(core::ptr::null_mut()),-1);
   assert!(aluminos_window_v1_vulkan_proc(core::ptr::null_mut(),core::ptr::null()).is_none());
  }
 }
}
