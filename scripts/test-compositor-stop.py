#!/usr/bin/env python3
"""Exercise the actual owner stop/retirement methods with observable GPU ports."""
from pathlib import Path
import subprocess
import tempfile
root=Path(__file__).resolve().parents[1]
s=(root/'kernel/src/browser_owner.rs').read_text()
a=s.index('    pub(crate) fn request_compositor_stop(')
methods=s[a:s.index('    pub(crate) fn application_time(',a)]
a=s.index('pub extern "C" fn aluminos_compositor_v1_tick()')
tick=s[a:s.index('/// # Safety',a)]
fixture='#[path="'+str(root/'kernel/src/compositor_deadline.rs')+'"] mod compositor_deadline;\n'+r'''
use std::{cell::RefCell,sync::atomic::{AtomicU64,Ordering}};
thread_local!{static EVENTS:RefCell<Vec<&'static str>>=const{RefCell::new(Vec::new())};}
fn note(s:&'static str){EVENTS.with(|e|e.borrow_mut().push(s));}
fn events()->Vec<&'static str>{EVENTS.with(|e|std::mem::take(&mut *e.borrow_mut()))}
struct Gpu{pending:bool,extra_pending:bool,ready:bool,failed:bool,stopped:bool}
impl Gpu {
 fn poll(&mut self)->Result<Option<(usize,)>,()>{
  note("poll");if self.failed{return Err(());}
  if self.pending && self.ready {self.pending=false;Ok(Some((0,)))}else if self.extra_pending && self.ready {self.extra_pending=false;Ok(Some((1,)))}else{Ok(None)}
 }
 fn retirement_ready(&mut self)->Result<bool,()>{Ok(!self.pending && !self.extra_pending)}
 fn shutdown(&mut self)->Result<(usize,u64),()>{
  assert!(!self.pending && !self.stopped);self.stopped=true;note("shutdown");Ok((8,4096))
 }
}
struct State{pending:bool,extra_pending:bool}
impl State{
 fn complete_gpu_frame(&mut self,index:usize,_:u64)->Result<(),()>{let pending=if index==0{&mut self.pending}else{&mut self.extra_pending};assert!(*pending);*pending=false;note("ack");Ok(())}
 fn poll_pending_output(&mut self)->Result<bool,()>{Ok(true)}
}
struct Host;impl Host{fn now_ns(&self)->u64{100}}
struct Id;impl Id{fn get(self)->u64{9}}
struct Wake;impl Wake{fn current_id(&self)->Result<Id,()>{Ok(Id)}}
struct Wait;impl Wait{
 fn get(&self)->Option<&Self>{Some(self)}
 fn wait(&self,_:&AtomicU64,_:u64,deadline:Option<u64>)->Result<(),()>{assert_eq!(deadline,Some(4_000_100));note("wait");Ok(())}
}
struct Owner{compositor_stop:AtomicU64,compositor:AtomicU64,compositor_epoch:AtomicU64,compositor_deadline:AtomicU64,
 compositor_wait:Wait,wake:Wake,host:Host,gpu:RefCell<Gpu>,state:RefCell<State>}
impl Owner {
 fn assert_owner(&self){}
 fn check(&self){}
 fn die(&self)->!{panic!("quarantine")}
 fn notify_compositor(&self){note("wake");}
 fn with_gpu<R>(&self,f:impl FnOnce(&mut Gpu)->R)->R{f(&mut self.gpu.borrow_mut())}
 fn state<R>(&self,f:impl FnOnce(&mut State)->R)->R{f(&mut self.state.borrow_mut())}
 fn idle_deadline(&self,_:u64)->Option<u64>{compositor_deadline::next(self.host.now_ns(),0)}
 fn poll_input(&self)->bool{note("input");true}
'''+methods+r'''
}
fn owner(pending:bool)->Owner{Owner{compositor_stop:AtomicU64::new(0),compositor:AtomicU64::new(9),compositor_epoch:AtomicU64::new(0),compositor_deadline:AtomicU64::new(0),
 compositor_wait:Wait,wake:Wake,host:Host,gpu:RefCell::new(Gpu{pending,extra_pending:false,ready:false,failed:false,stopped:false}),state:RefCell::new(State{pending,extra_pending:false})}}
thread_local!{static OWNER:Owner=owner(true);}
struct Services;impl Services{fn get(&self)->&'static Owner{OWNER.with(|o|unsafe{&*(o as *const Owner)})}}
static SERVICES:Services=Services;
fn shell_owner()->&'static Owner{SERVICES.get()}
mod mesa_runtime{pub fn clear_stack(){super::note("compiler-release");}}
mod browser_guest{pub fn native_failure(_:std::fmt::Arguments){super::note("proof");}}
mod desktop_window{
 use std::sync::atomic::{AtomicBool,Ordering};
 pub static READY:AtomicBool=AtomicBool::new(true);
 pub fn begin_shutdown(){}
 pub fn tick(_:&super::Owner)->bool{false}
 pub fn can_retire_gpu()->bool{READY.load(Ordering::Acquire)}
}
'''+tick+r'''
fn main(){
 let o=SERVICES.get();assert_eq!(aluminos_compositor_v1_tick(),1);assert_eq!(events(),["input"]);
 o.request_compositor_stop();o.request_compositor_stop();assert_eq!(events(),["wake","wake"]);
 assert!(!o.compositor_stopped());assert_eq!(aluminos_compositor_v1_tick(),1);
 assert_eq!(events(),["poll","wait"]);assert!(o.state.borrow().pending);
 o.gpu.borrow_mut().ready=true;assert_eq!(aluminos_compositor_v1_tick(),2);
 assert_eq!(events(),["poll","ack","shutdown","proof","compiler-release"]);assert!(o.compositor_stopped());
 assert_eq!(aluminos_compositor_v1_tick(),2);assert!(events().is_empty());
 o.request_compositor_stop();events();assert!(o.compositor_stopped());
 let empty=owner(false);empty.request_compositor_stop();events();
 desktop_window::READY.store(false,Ordering::Release);
 assert!(!empty.retire_compositor());assert!(events().is_empty());assert!(!empty.compositor_stopped());
 desktop_window::READY.store(true,Ordering::Release);
 assert!(empty.retire_compositor());
 assert_eq!(events(),["poll","shutdown","proof","compiler-release"]);
 let dual=owner(true);dual.gpu.borrow_mut().extra_pending=true;dual.state.borrow_mut().extra_pending=true;
 dual.gpu.borrow_mut().ready=true;dual.request_compositor_stop();events();
 assert!(!dual.retire_compositor());assert!(!dual.gpu.borrow().stopped);
 assert_eq!(events(),["poll","ack"]);assert!(dual.state.borrow().extra_pending);
 assert!(dual.retire_compositor());assert_eq!(events(),["poll","ack","shutdown","proof","compiler-release"]);
 let failed=owner(true);failed.gpu.borrow_mut().failed=true;failed.request_compositor_stop();events();
 assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(||failed.retire_compositor())).is_err());
 assert_eq!(events(),["poll"]);assert!(!failed.compositor_stopped());assert!(failed.state.borrow().pending);
}
'''
outroot=root/'target/compositor-stop-tests';outroot.mkdir(parents=True,exist_ok=True)
out=Path(tempfile.mkdtemp(dir=outroot));src=out/'stop.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'stop')],check=True)
subprocess.run([str(out/'stop')],check=True)
print('Compositor stop: drain, acknowledgement, idempotence and quarantine passed')

# Drive the actual libc entry from the first yield, after restoring the home.
a=s.index('    pub(crate) fn start_compositor(')
startup=s[a:s.index('    pub(crate) fn has_gpu(',a)]
a=s.index('extern "C" fn run_compositor(')
entry=s[a:s.index('\n}',a)+2]
fixture=r'''
use std::{ffi::c_void,ptr,sync::atomic::{AtomicBool,AtomicPtr,AtomicUsize,Ordering}};
static HOME:AtomicUsize=AtomicUsize::new(3);
static OWNER:Owner=Owner{compositor_thread:AtomicPtr::new(ptr::null_mut()),compositor_ready:AtomicBool::new(false)};
fn shell_owner()->&'static Owner{&OWNER}
mod aluminos_libc_thread_runtime {
 pub trait NativeServices{fn current_home(&self)->Result<usize,()>;}
}
mod application_runtime {
 pub struct Threads;
 pub static THREADS:Threads=Threads;
 impl super::aluminos_libc_thread_runtime::NativeServices for Threads{
  fn current_home(&self)->Result<usize,()>{Ok(0)}
 }
 impl Threads {
  pub fn get(&self)->&Self{self}
  pub fn exchange_creation_home(&self,h:Option<usize>)->Result<Option<usize>,()>{
   Ok(Some(super::HOME.swap(h.unwrap(),super::Ordering::SeqCst)))
  }
 }
}
type P=*mut c_void;
type Entry=unsafe extern "C" fn(P)->P;
static ENTRY:std::sync::OnceLock<Entry>=std::sync::OnceLock::new();
unsafe fn aluminos_libc_thread_create(size:usize,entry:Entry,arg:P,out:&mut P)->i32{
 assert_eq!(HOME.load(Ordering::SeqCst),0);
 assert_eq!(size,8<<20); assert!(arg.is_null());
 ENTRY.set(entry).unwrap(); *out=ptr::dangling_mut(); 0
}
struct Scheduler;
impl Scheduler {
 fn yield_now(&self){
  assert_eq!(HOME.load(Ordering::SeqCst),3);
  assert!(unsafe{ENTRY.get().unwrap()(ptr::null_mut())}.is_null());
 }
}
mod browser_guest{pub fn current_scheduler()->super::Scheduler{super::Scheduler}}
mod browser_smp{
 pub fn homes()->super::Scheduler{super::Scheduler}
 impl super::Scheduler{pub fn current(&self)->Option<&Self>{Some(self)}}
}
fn aluminos_compositor_v1_enter(){assert!(!OWNER.compositor_ready.load(Ordering::Acquire))}
fn aluminos_compositor_v1_tick()->u32{assert!(OWNER.compositor_ready.load(Ordering::Acquire));2}
static STOP:AtomicBool=AtomicBool::new(false);
static JOIN:AtomicBool=AtomicBool::new(false);
unsafe fn pthread_join(handle:P,out:*mut P)->i32{
 assert_eq!(handle,ptr::dangling_mut());assert!(out.is_null());
 assert!(STOP.load(Ordering::Acquire));assert!(!JOIN.swap(true,Ordering::AcqRel));0
}
'''+entry+r'''
struct Owner{compositor_thread:AtomicPtr<c_void>,compositor_ready:AtomicBool}
impl Owner{
 fn assert_owner(&self){}
 fn has_gpu(&self)->bool{true}
 fn state(&self,f:impl FnOnce(&Self)->bool)->bool{f(self)}
 fn poll_pending_output(&self)->Result<bool,()>{Ok(true)}
 fn request_compositor_stop(&self){STOP.store(true,Ordering::Release)}
 fn compositor_stopped(&self)->bool{JOIN.load(Ordering::Acquire)}
'''+startup+r'''
}
fn main(){
 OWNER.start_compositor();
 assert!(OWNER.compositor_ready.load(Ordering::Acquire));
 OWNER.join_compositor();
 assert!(JOIN.load(Ordering::Acquire));
 assert!(OWNER.compositor_thread.load(Ordering::Acquire).is_null());
}
'''
src=out/'start.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'start')],check=True)
subprocess.run([str(out/'start')],check=True)
print('Compositor start: CPU selection, readiness and join passed')
# Exercise consuming ownership transfer separately: C must lose its borrowed
# device before native firmware shutdown or the Box allocation is destroyed.
s=(root/'kernel/src/mesa_scene.rs').read_text()
a=s.index('    pub(crate) fn into_device(');into=s[a:s.index('    /// Diagnostic only:',a)]
a=s.index('impl Drop for OwnedRenderer');drop=s[a:]
s=(root/'kernel/src/desktop_gpu.rs').read_text();a=s.index('    pub(crate) fn shutdown(');shutdown=s[a:s.index('    fn observe(',a)]
a=s.index('    fn shutdown(self)'); renderer_shutdown=s[a:s.index('\n}',a)]
fixture=r'''
extern crate alloc;
use std::cell::RefCell;
thread_local!{static EVENTS:RefCell<Vec<&'static str>>=const{RefCell::new(Vec::new())};}
fn note(s:&'static str){EVENTS.with(|e|e.borrow_mut().push(s));}
fn events()->Vec<&'static str>{EVENTS.with(|e|std::mem::take(&mut *e.borrow_mut()))}
struct Session;impl Drop for Session{fn drop(&mut self){note("session");}}
struct RetainedDisplay;impl Drop for RetainedDisplay{fn drop(&mut self){note("device");}}
struct Evidence{reclaimed_buffers:usize,reclaimed_bytes:u64}

impl RetainedDisplay{
 fn shutdown(self)->Result<Evidence,()>{note("shutdown");Ok(Evidence{reclaimed_buffers:3,reclaimed_bytes:4096})}
}
mod browser_guest {pub fn native_failure(_:std::fmt::Arguments<'_>) {}}
mod desktop_window {pub fn uninstall(){super::note("uninstall");}}
struct OwnedRenderer{renderer:Option<Session>,gpu:Option<Box<RetainedDisplay>>}
impl OwnedRenderer{
 fn capture_scanout(&mut self)->Result<(u32,u32,Vec<u8>),i32>{note("capture");Ok((1,1,vec![1,2,3,4]))}

'''+into+'}\n'+drop+r'''
struct Intel;
impl Intel{fn shutdown(self)->Result<(usize,u64),i32>{note("intel-shutdown");Ok((2,256))}}
enum Renderer{Nvidia(OwnedRenderer),Intel(Intel,())}
impl Renderer{
 fn capture_scanout(&mut self)->Result<(u32,u32,Vec<u8>),i32>{match self{Self::Nvidia(r)=>r.capture_scanout(),Self::Intel(..)=>Ok((1,1,vec![0;4]))}}
'''+renderer_shutdown+r'''
}
struct Backend{pending:Vec<bool>,renderer:Option<Renderer>,device:Option<Box<RetainedDisplay>>,expected:Vec<Option<()>>,snapshot:Option<()>,final_snapshot:Option<Vec<u8>>,serials:[u64;2]}
impl Backend{
'''+shutdown+r'''
}
fn backend(pending:bool)->Backend{Backend{pending:vec![pending,false],renderer:Some(Renderer::Nvidia(OwnedRenderer{renderer:Some(Session),gpu:Some(Box::new(RetainedDisplay))})),device:None,expected:vec![None,None],snapshot:Some(()),final_snapshot:None,serials:[1,0]}}
fn main(){
 let mut b=backend(true);assert_eq!(b.shutdown(),Err(-13));assert!(events().is_empty());
 b.pending=vec![false,true];assert_eq!(b.shutdown(),Err(-13));assert!(events().is_empty());
 b.pending.fill(false);assert_eq!(b.shutdown(),Ok((3,4096)));assert_eq!(events(),["capture","uninstall","session","shutdown","device"]);assert!(b.snapshot.is_some());assert_eq!(b.final_snapshot.as_deref(),Some(&[1,2,3,4][..]));
 assert_eq!(b.shutdown(),Err(-13));drop(b);assert!(events().is_empty());
 let mut b=Backend{pending:vec![false,false],renderer:None,device:Some(Box::new(RetainedDisplay)),expected:vec![None,None],snapshot:None,final_snapshot:None,serials:[0,0]};
 assert_eq!(b.shutdown(),Err(-13));assert!(events().is_empty());assert!(b.device.is_some());drop(b);assert_eq!(events(),["device"]);
 let mut b=backend(false);drop(b.renderer.take());assert_eq!(events(),["session","device"]);
 b.renderer=Some(Renderer::Intel(Intel,()));assert_eq!(b.shutdown(),Ok((2,256)));assert_eq!(events(),["intel-shutdown"]);
}
'''
src=out/'ownership.rs';src.write_text(fixture)
subprocess.run(['rustc','--edition=2024',str(src),'-o',str(out/'ownership')],check=True)
subprocess.run([str(out/'ownership')],check=True)
print('Compositor ownership: session-before-device, pending rejection and exactly-once release passed')

# The NVIDIA desktop needs demand growth for a larger multi-monitor shell too.
s=(root/'kernel/src/browser_owner.rs').read_text();a=s.index('    pub(crate) fn ensure_heap(')
ensure=s[a:s.index('    /// Runtime must have',a)]
heap=(root/'kernel/src/heap_growth.rs').read_text()
a=heap.index('pub(crate) fn ensure_bytes(')
admit=heap[a:heap.index('\n}',a)+2]
fixture=r'''
use std::sync::atomic::{AtomicUsize,AtomicBool,Ordering};
static AVAILABLE:AtomicUsize=AtomicUsize::new(0);
static GROWTH:AtomicUsize=AtomicUsize::new(0);
static FAIL:AtomicBool=AtomicBool::new(false);
struct Heap;static HEAP:Heap=Heap;
impl Heap {
 fn can_allocate(&self,l:core::alloc::Layout)->bool {AVAILABLE.load(Ordering::Relaxed)>=l.size()}
 fn used_bytes(&self)->usize {0}
 fn capacity_bytes(&self)->usize {AVAILABLE.load(Ordering::Relaxed)}
}
struct Frames;impl Frames {fn availability(&self)->(usize,usize,usize){(0,100,100)}}
mod arch {pub mod runtime {pub fn with_local_interrupts_masked<T>(f:impl FnOnce()->T)->T{f()}}}
mod heap_growth {
use super::Frames;
pub enum GrowError {InvalidRange}
pub enum Error {Heap(GrowError)}
'''+admit+r'''
pub unsafe fn grow(_: &super::Heap,_:&super::Frames,bytes:usize,masked:bool)->Result<(),Error> {
 assert!(masked);
 super::GROWTH.fetch_add(1,super::Ordering::Relaxed);
 if super::FAIL.load(super::Ordering::Relaxed){return Err(Error::Heap(GrowError::InvalidRange));}
 super::AVAILABLE.store(bytes,super::Ordering::Relaxed);Ok(())
}}
mod browser_guest {pub fn native_failure(_:std::fmt::Arguments){}}
struct Owner {frames:&'static Frames}
impl Owner {fn check(&self){} fn irq_mask(&self){}
'''+ensure+r'''
}
fn main(){
 let o=Owner{frames:&Frames};
 o.ensure_heap(28_672_000).unwrap();assert_eq!(GROWTH.load(Ordering::Relaxed),1);
 o.ensure_heap(28_672_000).unwrap();assert_eq!(GROWTH.load(Ordering::Relaxed),1);
 FAIL.store(true,Ordering::Relaxed);assert!(o.ensure_heap(40_000_000).is_err());
 assert_eq!(GROWTH.load(Ordering::Relaxed),2);
 assert!(o.ensure_heap(usize::MAX).is_err());assert_eq!(GROWTH.load(Ordering::Relaxed),2);
}
'''
src=out/'heap.rs';src.write_text(fixture)
for feature in ["desktop"]:
    binary=out/feature
    subprocess.run(['rustc','--edition=2024',str(src),'-o',str(binary)],check=True)
    subprocess.run([str(binary)],check=True)
print('Desktop raster demand growth: admission verified')
