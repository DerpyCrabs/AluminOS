extern crate alloc;
extern crate self as spin;
extern crate self as aluminos_audio;
extern crate self as aluminos_scheduler;
pub trait Thread { fn yield_now(&self); }

extern crate self as aluminos_acpi;
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
pub struct Mutex<T>(std::sync::Mutex<T>);impl<T> Mutex<T>{pub const fn new(v:T)->Self{Self(std::sync::Mutex::new(v))}pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}pub fn try_lock(&self)->Option<std::sync::MutexGuard<'_,T>>{self.0.try_lock().ok()}}
pub struct Once<T>(std::sync::OnceLock<T>);impl<T> Once<T>{pub const fn new()->Self{Self(std::sync::OnceLock::new())}pub fn get(&self)->Option<&T>{self.0.get()}pub fn call_once(&self,f:impl FnOnce()->T)->&T{self.0.get_or_init(f)}}
#[path="@ROOT@/drivers/audio/src/lib.rs"]mod audio_api;pub use audio_api::*;
pub mod host{pub trait Host{fn now_ns(&self)->u64;}}
static CPU:AtomicU64=AtomicU64::new(0);static THREAD:AtomicU64=AtomicU64::new(1);static MASK:AtomicU64=AtomicU64::new(0);static ACTIVE:AtomicBool=AtomicBool::new(false);
static LAST_SAMPLE:AtomicU64=AtomicU64::new(0);
static GENERATION:AtomicU64=AtomicU64::new(1);static CLAIMED:AtomicU64=AtomicU64::new(0);static RECEIPT:AtomicBool=AtomicBool::new(false);static FAIL_STOP:AtomicBool=AtomicBool::new(false);static REPORTS:AtomicU64=AtomicU64::new(0);
mod smp_runtime {
    pub fn ready_mask() -> u64 { 3 }
    pub struct Homes;
    pub fn homes() -> Homes { Homes }
    impl Homes { pub fn current(&self) -> Result<Self, ()> { Ok(Homes) } }
    impl crate::Thread for Homes { fn yield_now(&self) { panic!("unexpected concurrent operation") } }
}
mod arch{pub mod runtime{
 pub fn current_cpu_index()->Option<usize>{Some(crate::CPU.load(crate::Ordering::Relaxed) as usize)}
 pub fn with_local_interrupts_masked<T>(f:impl FnOnce()->T)->T{crate::MASK.fetch_add(1,crate::Ordering::Relaxed);let v=f();crate::MASK.fetch_sub(1,crate::Ordering::Relaxed);v}
}}
#[path="@ROOT@/kernel/src/local_lock.rs"] mod local_lock;
mod native_operation{pub fn active()->bool{crate::ACTIVE.load(crate::Ordering::Relaxed)}}
mod application_runtime{
 pub struct Host;impl crate::host::Host for Host{fn now_ns(&self)->u64{100}}
 pub struct Services{pub host:&'static Host}static SERVICES:Services=Services{host:&Host};
 pub fn services()->Option<&'static Services>{Some(&SERVICES)}
 pub fn record(args:core::fmt::Arguments<'_>){assert!(args.to_string().contains("clock=transfer"));crate::REPORTS.fetch_add(1,crate::Ordering::Relaxed);}
}
mod native_hda{
 pub struct ThreadId(pub u64);impl ThreadId{pub fn get(self)->u64{self.0}}
 pub type Admission=fn()->Option<ThreadId>;
 #[repr(C)]#[derive(Default)]pub struct Clock{pub observed_ns:u64,pub played_frames:u64,pub next_frame:u64,pub period_frames:u32,pub buffer_frames:u32,pub writable:u32,pub status:u32}
}
mod usb_audio{
 use crate::*;
 pub struct Descriptor{pub key:u64,pub format:Format,pub available:bool}
 pub struct Device{generation:u64,pending:usize}
 pub struct Timing{pub periods:u64,pub first_submit_ns:Option<u64>,pub last_complete_ns:Option<u64>,pub max_idle_ns:u64,pub underruns:u64,pub restarts:u64,pub first_restart_packets:u64,pub first_empty_packets:Option<u64>}
 pub fn list()->Vec<Descriptor>{let generation=GENERATION.load(Ordering::Relaxed);vec![Descriptor{key:generation,format:Format{channels:2,sample_rate:48000,period_frames:480},available:CLAIMED.load(Ordering::Relaxed)!=generation}]}
 pub fn claim(_: &'static application_runtime::Host,key:u64)->Result<Device,Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"claim under session lock");assert_ne!(CLAIMED.swap(key,Ordering::Relaxed),key);Ok(Device{generation:key,pending:0})}
 impl Device{
  pub fn set_queue_depth(&mut self,depth:usize)->Result<(),Error>{assert_eq!(depth,3);Ok(())}
  pub fn poll_timed_period(&mut self)->Result<Option<(Completion,u64)>,Error>{
   Ok(self.poll_period()?.map(|receipt|(receipt,75)))
  }
  pub fn timing(&self)->Result<Timing,Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"timing under session lock");Ok(Timing{periods:0,first_submit_ns:None,last_complete_ns:None,max_idle_ns:0,underruns:0,restarts:0,first_restart_packets:0,first_empty_packets:None})}
  pub fn prepare_wait(&self)->Result<bool,Error>{if self.generation!=GENERATION.load(Ordering::Relaxed){Err(Error::Device)}else{Ok(self.pending<3)}}
  pub fn begin(&mut self,_:u64)->Result<(),Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"begin waited under mask");self.prepare_wait().map(|_|())}
  pub fn end(&mut self,_:u64)->Result<(),Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"end waited under mask");self.pending=0;if FAIL_STOP.load(Ordering::Relaxed){Err(Error::Device)}else{Ok(())}}
 }
 impl QueuedPlayback for Device{
  fn try_write_period(&mut self,samples:&[i16])->Result<(),Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"submit under session lock");self.prepare_wait()?;if self.pending>=3{return Err(Error::Busy);}assert!(samples.iter().all(|&s|s==samples[0]));LAST_SAMPLE.store(samples[0] as u64,Ordering::Relaxed);self.pending+=1;Ok(())}
  fn poll_period(&mut self)->Result<Option<Completion>,Error>{assert_eq!(MASK.load(Ordering::Relaxed),0,"poll under session lock");self.prepare_wait()?;if self.pending>0 && RECEIPT.swap(false,Ordering::Relaxed){self.pending-=1;Ok(Some(Completion{frames:480,latency_frames:0}))}else{Ok(None)}}
 }
}
mod derpl_bridge;
#[path="@ROOT@/kernel/src/audio_session.rs"]mod audio_session;
#[path="@ROOT@/kernel/src/native_usb_audio.rs"]mod native_usb_audio;
fn admission()->Option<native_hda::ThreadId>{let id=THREAD.load(Ordering::Relaxed);(id!=1).then_some(native_hda::ThreadId(id))}
#[test]fn worker_authority_wait_boundaries_and_completion_clock(){
 use native_usb_audio::*;
 derpl_bridge::audio_mixer::volume_reset();
 assert_eq!(aluminos_usb_audio_v1_home(),-1);install(admission);assert_eq!(aluminos_usb_audio_v1_home(),1);assert_eq!(aluminos_usb_audio_v1_open(),0);
 THREAD.store(2,Ordering::Relaxed);assert_eq!(aluminos_usb_audio_v1_open(),0);CPU.store(1,Ordering::Relaxed);
 ACTIVE.store(true,Ordering::Relaxed);assert_eq!(aluminos_usb_audio_v1_open(),0);ACTIVE.store(false,Ordering::Relaxed);
 let token=aluminos_usb_audio_v1_open();assert_ne!(token,0);
 THREAD.store(3,Ordering::Relaxed);assert_eq!(aluminos_usb_audio_v1_begin(token),2);assert_eq!(aluminos_usb_audio_v1_close(token),2);THREAD.store(2,Ordering::Relaxed);
 let clock=aluminos_usb_audio_v1_clock(token);assert_eq!(clock.status,1);assert_eq!(clock.period_frames,480);assert_eq!(clock.buffer_frames,3360);
 assert_eq!(aluminos_usb_audio_v1_begin(token),0);let samples=[12;960];
 assert_eq!(unsafe{aluminos_usb_audio_v1_submit(token,samples.as_ptr(),959)},3);
 let submit = || unsafe { aluminos_usb_audio_v1_submit(token,samples.as_ptr(),960) };
 assert_eq!(submit(),0);
 THREAD.store(3,Ordering::Relaxed);
 let other=aluminos_usb_audio_v1_open();assert_ne!(other,0);
 assert_eq!(aluminos_usb_audio_v1_begin(other),0);
 let second=[25i16;960];
 assert_eq!(unsafe{aluminos_usb_audio_v1_submit(other,second.as_ptr(),960)},0);
 let clock=aluminos_usb_audio_v1_clock(other);
 assert_eq!((clock.played_frames,clock.next_frame),(0,480));
 assert_eq!(LAST_SAMPLE.load(Ordering::Relaxed),37);
 assert_eq!(aluminos_usb_audio_v1_close(other),0);
 assert_eq!(REPORTS.load(Ordering::Relaxed),0);
 THREAD.store(2,Ordering::Relaxed);
 assert_eq!(submit(),0);
 RECEIPT.store(true,Ordering::Relaxed);
 let clock=aluminos_usb_audio_v1_clock(token);assert_eq!((clock.played_frames,clock.next_frame,clock.writable),(480,960,1));
 assert_eq!(clock.observed_ns,75);assert_eq!(aluminos_usb_audio_v1_clock(token).observed_ns,75);
 assert_eq!(aluminos_usb_audio_v1_close(token),0);assert_eq!(REPORTS.load(Ordering::Relaxed),1);assert_eq!(aluminos_usb_audio_v1_begin(token),2);
 let next=aluminos_usb_audio_v1_open();assert!(next>token);assert_eq!(aluminos_usb_audio_v1_begin(next),0);FAIL_STOP.store(true,Ordering::Relaxed);assert_eq!(aluminos_usb_audio_v1_close(next),2);FAIL_STOP.store(false,Ordering::Relaxed);
 assert_eq!(aluminos_usb_audio_v1_open(),0);GENERATION.store(2,Ordering::Relaxed);let fresh=aluminos_usb_audio_v1_open();assert!(fresh>next);assert_eq!(aluminos_usb_audio_v1_close(fresh),0);assert_eq!(MASK.load(Ordering::Relaxed),0);
}
