// Actual native runtime and extracted outer callsite/tick, with deterministic host seams.
use aluminos_browser_runtime::{Activation,BrowserTask,NativeServices,Runtime};
use std::{ffi::c_void,sync::atomic::{AtomicBool,AtomicU64,Ordering}};
static NOW:AtomicU64=AtomicU64::new(0);
static MASK:AtomicBool=AtomicBool::new(false);
static CALLBACK:AtomicBool=AtomicBool::new(false);
static POLLS:AtomicU64=AtomicU64::new(0);
static WAITS:AtomicU64=AtomicU64::new(0);
struct Host;struct Guard;
impl Drop for Guard {fn drop(&mut self){assert!(MASK.swap(false,Ordering::SeqCst));}}
unsafe impl NativeServices for Host {
 type Mask<'a>=Guard;
 fn mask(&self)->Guard{assert!(!MASK.swap(true,Ordering::SeqCst));Guard}
 fn is_current_context(&self)->bool{true}
 fn is_owner_thread(&self)->bool{true} // single test thread; no foreign producers
 fn now_ms(&self)->u64{NOW.load(Ordering::SeqCst)}
 fn poll(&self){assert!(!MASK.load(Ordering::SeqCst));POLLS.fetch_add(1,Ordering::SeqCst);}
 fn wait(&self,epoch:&AtomicU64,observed:u64,deadline:Option<u64>){
  assert!(!MASK.load(Ordering::SeqCst));assert_eq!(epoch.load(Ordering::Acquire),observed);
  let waits=WAITS.fetch_add(1,Ordering::SeqCst)+1;
  let next=self.now_ms()+125;NOW.store(deadline.map_or(next,|d|d.min(next)),Ordering::SeqCst);
  // A wake or successful host poll is not a runnable owner task.
  self.notify();
  if waits==3 {
   unsafe{assert_eq!(fixture_collections(),1);assert_eq!(fixture_ticks(),1);assert!(fixture_pending());assert_ne!(aluminos_shell_v1_retirement_due(),0);}
   println!("PENDING after first collection: now={}ms polls={} waits={} outer_ticks=1 collections=1",self.now_ms(),POLLS.load(Ordering::SeqCst),waits);
   std::process::exit(44); // controlled finite negative, never unwind through C ABI
  }
 }
 fn notify(&self){assert!(!MASK.load(Ordering::SeqCst));}
 fn fatal(&self)->!{std::process::abort()}
}
static HOST:Host=Host;
fn fatal()->!{std::process::abort()}
aluminos_browser_runtime::export_browser_runtime!(BROWSER,Host,8,fatal);
unsafe extern "C" {
 fn aluminos_browser_entry_v1_pump(count:u32)->u32;
 fn aluminos_shell_v1_collect_retired_at_boundary();
 fn aluminos_shell_v1_retirement_due()->u32;
 fn aluminos_shell_v1_tick(id:u64);
 fn fixture_close_producer();fn fixture_collections()->u32;fn fixture_ticks()->u32;fn fixture_pending()->bool;
}
#[unsafe(no_mangle)]extern "C" fn fixture_now_ms()->u64{HOST.now_ms()}
#[unsafe(no_mangle)]extern "C" fn fixture_outside_callback_and_mask(){assert!(!MASK.load(Ordering::SeqCst)&&!CALLBACK.load(Ordering::SeqCst));}
mod derp_native {pub fn poll(){super::fixture_outside_callback_and_mask();}}
mod shell_native {
 unsafe extern "C" {fn aluminos_shell_v1_collect_retired_at_boundary();fn aluminos_shell_v1_retirement_due()->u32;fn aluminos_shell_v1_tick(id:u64);}
 include!("tick.inc");
}
unsafe extern "C" fn close(_: *mut c_void){assert!(!MASK.load(Ordering::SeqCst));assert!(!CALLBACK.swap(true,Ordering::SeqCst));unsafe{fixture_close_producer();}}
unsafe extern "C" fn wake(_: *mut c_void){assert!(!MASK.load(Ordering::SeqCst));assert!(!CALLBACK.swap(true,Ordering::SeqCst));}
unsafe extern "C" fn destroy(_: *mut c_void){assert!(CALLBACK.swap(false,Ordering::SeqCst));assert!(!MASK.load(Ordering::SeqCst));}
fn task(run:unsafe extern "C" fn(*mut c_void))->BrowserTask{BrowserTask{capture:std::ptr::null_mut(),run:Some(run),destroy:Some(destroy)}}
fn outer(){let result=include!("outer.inc");assert_eq!(result,0);}
fn main(){
 let r=Box::leak(Box::new(Runtime::<Host,8>::new(&HOST)));BROWSER.install(r);
 unsafe{r.enqueue(task(close));}outer();
 unsafe{assert_eq!(fixture_collections(),1);assert_eq!(fixture_ticks(),1);assert!(fixture_pending());}
 match std::env::args().nth(1).as_deref(){
  Some("idle")=>{},
  Some("runnable")=>{NOW.store(250,Ordering::SeqCst);unsafe{r.enqueue(task(wake));}},
  Some("timer")=>{unsafe{r.enqueue_after(250,task(wake));}},
  _=>panic!("explicit case required"),
 }
 outer();unsafe{assert_eq!(fixture_collections(),2);assert_eq!(fixture_ticks(),2);assert!(!fixture_pending());}
 println!("PASS later boundary now={}ms waits={} callbacks/destructors finished before collection",HOST.now_ms(),WAITS.load(Ordering::SeqCst));
}
