extern crate alloc;
extern crate self as aluminos_audio;
#[path="@ROOT@/drivers/audio/src/lib.rs"] mod audio_api;
pub use audio_api::*;
extern crate self as spin;
pub struct Mutex<T>(std::sync::Mutex<T>);
impl<T> Mutex<T>{
 pub const fn new(value:T)->Self{Self(std::sync::Mutex::new(value))}
 pub fn lock(&self)->std::sync::MutexGuard<'_,T>{self.0.lock().unwrap()}
}
extern crate self as aluminos_hda;
extern crate self as aluminos_scheduler;
use core::sync::atomic::{AtomicU64,Ordering};
#[derive(Clone,Copy)]pub struct ThreadId(u64);
impl ThreadId{pub fn get(self)->u64{self.0}}
pub mod controller {#[derive(Clone,Copy,Debug)]pub enum Fault{Failed}}
static CPU:AtomicU64=AtomicU64::new(0);
static THREAD:AtomicU64=AtomicU64::new(1);
static REPORTS:AtomicU64=AtomicU64::new(0);
mod smp_runtime { pub fn ready_mask() -> u64 { 3 } }
mod arch {pub mod runtime {
 pub fn current_cpu_index()->Option<usize>{Some(crate::CPU.load(crate::Ordering::Relaxed) as usize)}
 pub fn with_local_interrupts_masked<R>(f:impl FnOnce()->R)->R{f()}
}}
pub mod pcm { pub use crate::hda_device::Position; }
mod hda_device {
 use crate::controller::Fault;
 pub const PERIOD_FRAMES:u32=1024;pub const PERIODS:u8=4;pub const PERIOD_SAMPLES:usize=2048;
 pub struct Position{pub frames:u64,pub observed_ns:u64}
 pub struct Device{pub samples:u64,pub playing:bool}
 impl Device{
  pub fn stop(self)->Result<(),Fault>{assert!(!self.playing);if self.samples==u64::MAX {Err(Fault::Failed)}else{Ok(())}}
  pub fn default_output(&self)->Option<u32>{Some(1)}
  pub fn begin(&mut self,output:u32)->Result<(),Fault>{assert_eq!(output,1);self.playing=true;Ok(())}
  pub fn end(&mut self)->Result<(),Fault>{self.playing=false;Ok(())}
  pub fn position(&mut self)->Result<Position,Fault>{Ok(Position{frames:self.samples/2,observed_ns:100})}
  pub fn clock(&mut self)->Result<(Position,u64,bool),Fault>{Ok((Position{frames:self.samples/2,observed_ns:100},self.samples/2,true))}
  pub fn write(&mut self,samples:&[i16])->Result<bool,Fault>{assert!(self.playing);assert!(samples.iter().all(|s|*s==33) || samples.iter().all(|s|*s==0));self.samples+=samples.len() as u64;Ok(true)}
 }
}
mod derpl_bridge;
#[path="@ROOT@/kernel/src/audio_session.rs"]mod audio_session;
#[path="@ROOT@/kernel/src/native_hda.rs"]mod native_hda;
fn admission()->Option<ThreadId>{let id=THREAD.load(Ordering::Relaxed);(id!=1).then_some(ThreadId(id))}
fn report(args:core::fmt::Arguments<'_>){assert!(args.to_string().contains("submitted=1024"));REPORTS.fetch_add(1,Ordering::Relaxed);}
#[test]fn native_application_audio_without_browser_runtime(){
 use native_hda::*;
 derpl_bridge::audio_mixer::volume_reset();
 assert_eq!(aluminos_hda_v1_home(),-1);
 let retirement=install(hda_device::Device{samples:0,playing:false},admission,report).unwrap();
 assert_eq!(aluminos_hda_v1_home(),1);
 assert_eq!(aluminos_hda_v1_open(),0);
 THREAD.store(2,Ordering::Relaxed);
 assert_eq!(aluminos_hda_v1_open(),0);
 CPU.store(1,Ordering::Relaxed);let token=aluminos_hda_v1_open();assert_ne!(token,0);
 THREAD.store(3,Ordering::Relaxed);assert_ne!(aluminos_hda_v1_begin(token),0);assert_ne!(aluminos_hda_v1_close(token),0);
 THREAD.store(2,Ordering::Relaxed);assert_eq!(aluminos_hda_v1_begin(token),0);
 let samples=[22;2048];assert_eq!(unsafe{aluminos_hda_v1_submit(token,samples.as_ptr(),samples.len())},0);
 THREAD.store(3,Ordering::Relaxed);
 let second=aluminos_hda_v1_open();
 assert_eq!(aluminos_hda_v1_begin(second),0);
 let quiet=[11;2048];
 assert_eq!(unsafe{aluminos_hda_v1_submit(second,quiet.as_ptr(),quiet.len())},0);
 assert_eq!(aluminos_hda_v1_clock(second).played_frames,0);
 assert_eq!(aluminos_hda_v1_close(second),0);
 THREAD.store(2,Ordering::Relaxed);
 assert_eq!(aluminos_hda_v1_clock(token).played_frames,1024);
 assert_eq!(aluminos_hda_v1_close(token),0);assert_eq!(REPORTS.load(Ordering::Relaxed),1);
 assert_ne!(aluminos_hda_v1_begin(token),0);
 CPU.store(0,Ordering::Relaxed);
 let device=retirement.stop().unwrap();assert_eq!(device.samples,4096);assert!(!device.playing);
 assert_eq!(aluminos_hda_v1_home(),-1);
 assert_eq!(aluminos_hda_v1_open(),0);
 install_platform(hda_device::Device{samples:0,playing:false},admission,report).unwrap();
 CPU.store(1,Ordering::Relaxed);
 let token=aluminos_hda_v1_open();
 assert_ne!(token,0);
 assert!(stop_platform().is_err());
 CPU.store(0,Ordering::Relaxed);
 assert!(stop_platform().is_err());
 CPU.store(1,Ordering::Relaxed);
 assert_eq!(aluminos_hda_v1_close(token),0);
 CPU.store(0,Ordering::Relaxed);
 stop_platform().unwrap();
 stop_platform().unwrap();
 install_platform(hda_device::Device{samples:u64::MAX,playing:false},admission,report).unwrap();
 assert!(stop_platform().is_err());
 assert!(stop_platform().is_err());

}
