// Actual native runtime and extracted outer callsite/tick, with deterministic host seams.
use aluminos_browser_runtime::{BrowserTask,NativeServices,Runtime};
use std::{ffi::c_void,sync::{OnceLock,atomic::{AtomicBool,AtomicU64,Ordering}}};
static NOW:AtomicU64=AtomicU64::new(0);
static MASK:AtomicBool=AtomicBool::new(false);
static CALLBACK:AtomicBool=AtomicBool::new(false);
static DESTRUCTOR:AtomicBool=AtomicBool::new(false);
static POLLS:AtomicU64=AtomicU64::new(0);
static WAITS:AtomicU64=AtomicU64::new(0);
static ARMS:AtomicU64=AtomicU64::new(0);
static RUNS:AtomicU64=AtomicU64::new(0);
static DESTROYS:AtomicU64=AtomicU64::new(0);
static MODE:OnceLock<String>=OnceLock::new();
fn mode()->&'static str{MODE.get().unwrap()}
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
  self.notify(); // A host poll/wake without runnable work is not an outer tick.
  if waits==3 && mode()=="idle-old" {
   unsafe{assert_eq!(fixture_collections(),1);assert_eq!(fixture_ticks(),1);assert!(fixture_pending());assert_ne!(aluminos_shell_v1_retirement_due(),0);}
   println!("PENDING first collection only: now={}ms polls={} waits={} ticks=1 collections=1",self.now_ms(),POLLS.load(Ordering::SeqCst),waits);
   std::process::exit(44);
  }
  if waits==3 && mode()=="dedup" {
   unsafe{assert_eq!(fixture_collections(),2);assert_eq!(fixture_ticks(),3);assert!(fixture_pending());}
   println!("PENDING displaced deadline: now={}ms arms={} callbacks={} destructors={}",self.now_ms(),ARMS.load(Ordering::SeqCst),RUNS.load(Ordering::SeqCst),DESTROYS.load(Ordering::SeqCst));
   std::process::exit(45);
  }
  assert!(waits<=8,"unexpected unbounded idle");
 }
 fn notify(&self){assert!(!MASK.load(Ordering::SeqCst));}
 fn fatal(&self)->!{std::process::abort()}
}
static HOST:Host=Host;
fn fatal()->!{std::process::abort()}
aluminos_browser_runtime::export_browser_runtime!(BROWSER,Host,8,fatal);
unsafe extern "C" {
 fn aluminos_browser_entry_v1_pump(count:u32)->u32;
 fn aluminos_shell_v1_collect_retired_at_boundary();fn aluminos_shell_v1_retirement_due()->u32;
 fn fixture_check_diagnostic_limit();
 fn fixture_close_producer();fn fixture_collections()->u32;fn fixture_ticks()->u32;fn fixture_pending()->bool;
 fn fixture_configure(needed:u32,empty:bool,barriers:u32);fn fixture_wake_pending()->bool;
}
#[unsafe(no_mangle)]extern "C" fn fixture_now_ms()->u64{HOST.now_ms()}
#[unsafe(no_mangle)]extern "C" fn fixture_outside_callback_and_mask(){assert!(!MASK.load(Ordering::SeqCst)&&!CALLBACK.load(Ordering::SeqCst)&&!DESTRUCTOR.load(Ordering::SeqCst));}
mod derp_native {pub fn poll(){super::fixture_outside_callback_and_mask();}}
mod shell_native {
 unsafe extern "C" {fn aluminos_shell_v1_collect_retired_at_boundary();fn aluminos_shell_v1_retirement_due()->u32;fn aluminos_shell_v1_tick(id:u64);}
 include!("tick.inc");
}
struct WakeCapture{inner:BrowserTask}
unsafe extern "C" fn wake_run(p:*mut c_void){
 assert!(!CALLBACK.swap(true,Ordering::SeqCst));assert!(!MASK.load(Ordering::SeqCst));
 let c=unsafe{&*p.cast::<WakeCapture>()};
 if mode()=="collect-in-callback"{unsafe{aluminos_shell_v1_collect_retired_at_boundary();}}
 unsafe{(c.inner.run.unwrap())(c.inner.capture)};RUNS.fetch_add(1,Ordering::SeqCst);
 CALLBACK.store(false,Ordering::SeqCst);
}
unsafe extern "C" fn wake_destroy(p:*mut c_void){
 assert!(!DESTRUCTOR.swap(true,Ordering::SeqCst));assert!(!MASK.load(Ordering::SeqCst));
 let c=unsafe{Box::from_raw(p.cast::<WakeCapture>())};
 if mode()=="collect-in-destructor"{unsafe{aluminos_shell_v1_collect_retired_at_boundary();}}
 unsafe{(c.inner.destroy.unwrap())(c.inner.capture)};DESTROYS.fetch_add(1,Ordering::SeqCst);
 DESTRUCTOR.store(false,Ordering::SeqCst);
}
#[unsafe(no_mangle)]extern "C" fn fixture_enqueue_after(ms:u64,inner:BrowserTask)->u64{
 fixture_outside_callback_and_mask();assert_eq!(ms,250);ARMS.fetch_add(1,Ordering::SeqCst);
 let capture=Box::into_raw(Box::new(WakeCapture{inner})).cast();
 unsafe{BROWSER.get().enqueue_after(ms,BrowserTask{capture,run:Some(wake_run),destroy:Some(wake_destroy)})}
}
unsafe extern "C" fn close(_: *mut c_void){assert!(!MASK.load(Ordering::SeqCst));assert!(!CALLBACK.swap(true,Ordering::SeqCst));unsafe{fixture_close_producer();}}
unsafe extern "C" fn wake(_: *mut c_void){assert!(!MASK.load(Ordering::SeqCst));assert!(!CALLBACK.swap(true,Ordering::SeqCst));if mode()=="dedup"{NOW.store(300,Ordering::SeqCst);}}
unsafe extern "C" fn destroy(_: *mut c_void){assert!(CALLBACK.swap(false,Ordering::SeqCst));assert!(!MASK.load(Ordering::SeqCst));}
fn task(run:unsafe extern "C" fn(*mut c_void))->BrowserTask{BrowserTask{capture:std::ptr::null_mut(),run:Some(run),destroy:Some(destroy)}}
fn outer(){let result=include!("outer.inc");assert_eq!(result,0);}
fn main(){
 MODE.set(std::env::args().nth(1).expect("explicit case")).unwrap();
 let r=Box::leak(Box::new(Runtime::<Host,8>::new(&HOST)));BROWSER.install(r);
 unsafe{fixture_configure(if matches!(mode(),"rearm"|"dedup"){3}else{2},mode()=="empty",u32::from(mode()=="all-barriers"));r.enqueue(task(close));}outer();
 if mode()=="empty"{unsafe{assert_eq!(fixture_collections(),0);}assert_eq!(ARMS.load(Ordering::SeqCst),0);return;}
 unsafe{assert_eq!(fixture_collections(),1);assert_eq!(fixture_ticks(),1);assert!(fixture_pending());}
 if mode()=="all-barriers"{assert_eq!(ARMS.load(Ordering::SeqCst),0);return;}
 if mode()=="shutdown"{
  assert_eq!(ARMS.load(Ordering::SeqCst),1);r.request_quit();r.dispatch_one();
  assert!(r.quit_requested()&&r.retired_after_quit());assert_eq!(RUNS.load(Ordering::SeqCst),0);assert_eq!(DESTROYS.load(Ordering::SeqCst),1);
  r.request_quit();assert_eq!(unsafe{aluminos_browser_entry_v1_pump(1)},2);assert!(r.quit_requested());
  assert_eq!(ARMS.load(Ordering::SeqCst),1);println!("PASS shutdown discard: private token unexposed; irreversible quit prevents continued entry pumping");return;
 }
 match mode(){
  "idle-old"|"progress"|"rearm"|"collect-in-callback"|"collect-in-destructor"=>{},
  "runnable-old"=>{NOW.store(250,Ordering::SeqCst);unsafe{r.enqueue(task(wake));}},
  "timer-old"=>{unsafe{r.enqueue_after(250,task(wake));}},
  "dedup"|"dedup-early"=>{unsafe{r.enqueue(task(wake));}outer();assert_eq!(ARMS.load(Ordering::SeqCst),1);},
  _=>panic!("unknown case"),
 }
 outer();
 if mode()=="rearm"||mode()=="dedup"{outer();}
 unsafe{assert_eq!(fixture_collections(),if matches!(mode(),"rearm"|"dedup"){3}else{2});assert!(!fixture_pending());assert!(!fixture_wake_pending());}
 if !mode().ends_with("-old"){
  let count=if matches!(mode(),"rearm"|"dedup"){2}else{1};assert_eq!(ARMS.load(Ordering::SeqCst),count);assert_eq!(RUNS.load(Ordering::SeqCst),count);assert_eq!(DESTROYS.load(Ordering::SeqCst),count);
 }
 if mode()=="progress"{unsafe{fixture_check_diagnostic_limit();}}
 println!("PASS {} now={}ms arms={} callbacks={} destructors={}",mode(),HOST.now_ms(),ARMS.load(Ordering::SeqCst),RUNS.load(Ordering::SeqCst),DESTROYS.load(Ordering::SeqCst));
}
