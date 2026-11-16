//! Shared SDL window ABI. A live device owner registers its implementation;
//! an absent provider reports unavailable, independently of CPU architecture.
use core::{ffi::{c_char,c_void},sync::atomic::{AtomicPtr,Ordering}};
#[repr(C)] #[derive(Clone,Copy,Default)]
pub struct Geometry {pub x:i32,pub y:i32,pub width:u32,pub height:u32}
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
dispatch!(aluminos_window_v1_vulkan_proc,vulkan_proc,(instance:*mut c_void,name:*const c_char),Proc,None);
dispatch!(aluminos_window_v1_vulkan_surface,vulkan_surface,(id:u64,instance:*mut c_void,allocator:*const c_void,out:*mut u64),i32,-3);
dispatch!(aluminos_window_v1_vulkan_support,vulkan_support,(instance:*mut c_void,physical:*mut c_void,family:u32),u32,0);

#[cfg(test)]
mod tests {
 use super::*;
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
 static DEVICE:Provider=Provider{output,create,geometry,fullscreen,visible:flag,title,relative:flag,destroy,poll,
  vulkan_proc:proc,vulkan_surface:surface,vulkan_support:support};
 #[test]
 fn registration_controls_availability_and_preserves_device_results(){
  let mut out=Output{geometry:Geometry::default(),refresh:7};let mut handle=99;
  unsafe{
   assert_eq!(aluminos_window_v1_output(2,&mut out),0);assert_eq!(out.refresh,7);
   assert!(aluminos_window_v1_vulkan_proc(core::ptr::null_mut(),core::ptr::null()).is_none());
   assert_eq!(aluminos_window_v1_vulkan_surface(42,core::ptr::null_mut(),core::ptr::null(),&mut handle),-3);
   assert_eq!(handle,99);
   assert!(install(&DEVICE));assert!(!install(&DEVICE));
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
