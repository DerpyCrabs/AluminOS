extern crate alloc;
extern crate self as aluminos_hda;
extern crate self as aluminos_scheduler;
use core::sync::atomic::{AtomicU64,Ordering};
#[derive(Clone,Copy)]pub struct ThreadId(u64);
impl ThreadId{pub fn get(self)->u64{self.0}}
pub mod controller {#[derive(Debug)]pub enum Fault{Failed}}
static CPU:AtomicU64=AtomicU64::new(0);
static THREAD:AtomicU64=AtomicU64::new(1);
static REPORTS:AtomicU64=AtomicU64::new(0);
mod arch {pub mod runtime {
 pub fn current_cpu_index()->Option<usize>{Some(crate::CPU.load(crate::Ordering::Relaxed) as usize)}
 pub fn with_local_interrupts_masked<R>(f:impl FnOnce()->R)->R{f()}
}}
mod native_operation {pub fn prepare_pcm<const N:usize>(samples:[i16;N],volume:bool)->Option<([i16;N],u64)>{Some(crate::audio_session::prepare_pcm(samples,volume))}}
mod hda_device {
 use crate::controller::Fault;
 pub const PERIOD_FRAMES:u32=1024;pub const PERIODS:u8=4;pub const PERIOD_SAMPLES:usize=2048;
 pub struct Position{pub frames:u64,pub observed_ns:u64}
 pub struct Device{pub samples:u64,pub playing:bool}
 impl Device{
  pub fn default_output(&self)->Option<u32>{Some(1)}
  pub fn begin(&mut self,output:u32)->Result<(),Fault>{assert_eq!(output,1);self.playing=true;Ok(())}
  pub fn end(&mut self)->Result<(),Fault>{self.playing=false;Ok(())}
  pub fn position(&mut self)->Result<Position,Fault>{Ok(Position{frames:self.samples/2,observed_ns:100})}
  pub fn clock(&mut self)->Result<(Position,u64,bool),Fault>{Ok((Position{frames:self.samples/2,observed_ns:100},self.samples/2,true))}
  pub fn write(&mut self,samples:&[i16])->Result<bool,Fault>{assert!(self.playing);assert!(samples.iter().all(|s|*s==22));self.samples+=samples.len() as u64;Ok(true)}
 }
}
#[path="@ROOT@/kernel/src/audio_session.rs"]mod audio_session;
#[path="@ROOT@/kernel/src/native_hda.rs"]mod native_hda;
fn admission()->Option<ThreadId>{let id=THREAD.load(Ordering::Relaxed);(id!=1).then_some(ThreadId(id))}
fn report(args:core::fmt::Arguments<'_>){assert!(args.to_string().contains("submitted=1024"));REPORTS.fetch_add(1,Ordering::Relaxed);}
#[test]fn native_application_audio_without_browser_runtime(){
 use native_hda::*;
 assert_eq!(aluminos_hda_v1_home(),-1);
 let retirement=install(hda_device::Device{samples:0,playing:false},admission,report).unwrap();
 assert_eq!(aluminos_hda_v1_home(),0);
 assert_eq!(aluminos_hda_v1_open(),0);
 THREAD.store(2,Ordering::Relaxed);CPU.store(1,Ordering::Relaxed);
 assert_eq!(aluminos_hda_v1_open(),0);
 CPU.store(0,Ordering::Relaxed);let token=aluminos_hda_v1_open();assert_ne!(token,0);
 THREAD.store(3,Ordering::Relaxed);assert_ne!(aluminos_hda_v1_begin(token),0);assert_ne!(aluminos_hda_v1_close(token),0);
 THREAD.store(2,Ordering::Relaxed);assert_eq!(aluminos_hda_v1_begin(token),0);
 let samples=[22;2048];assert_eq!(unsafe{aluminos_hda_v1_submit(token,samples.as_ptr(),samples.len())},0);
 assert_eq!(aluminos_hda_v1_clock(token).played_frames,1024);
 assert_eq!(aluminos_hda_v1_close(token),0);assert_eq!(REPORTS.load(Ordering::Relaxed),1);
 assert_ne!(aluminos_hda_v1_begin(token),0);
 let device=retirement.stop().unwrap();assert_eq!(device.samples,2048);assert!(!device.playing);
 assert_eq!(aluminos_hda_v1_home(),-1);
 assert_eq!(aluminos_hda_v1_open(),0);
}
