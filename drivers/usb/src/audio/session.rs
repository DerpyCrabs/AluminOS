//! PCM producer and controller owner exchange owned samples only. A 10 ms
//! period is split into ten 1 ms DMA packets, and completes only after all ten
//! receipts. No lock spans MMIO, cancellation or notification callbacks.
use alloc::{sync::Arc,vec::Vec,collections::VecDeque};
use aluminos_audio::{Format,Completion,Playback,QueuedPlayback,Error as PcmError};
use crate::{Error,Result,controller::{Bus,Controller,AudioDevice,AudioToken}};
pub trait Notify:Send+Sync{fn request(&self);fn completion(&self);}
#[derive(Clone,Copy,PartialEq,Eq)]enum Run{Idle,Starting,Running,Stopping,Closed}
/// Controller-owner observations, not speaker presentation timestamps.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct Timing{pub periods:u64,pub first_submit_ns:Option<u64>,pub last_complete_ns:Option<u64>,pub max_idle_ns:u64,pub underruns:u64,pub restarts:u64,pub first_restart_packets:u64,pub first_empty_packets:Option<u64>}
pub const MAX_PERIODS:usize=3;
struct State{run:Run,queued:VecDeque<Vec<u8>>,pending:usize,depth:usize,complete:VecDeque<(Completion,u64)>,timing:Timing}
struct Shared{state:spin::Mutex<State>,notify:Arc<dyn Notify>}
impl Shared{
 fn close(&self){let changed={let mut s=self.state.lock();let changed=s.run!=Run::Closed;s.run=Run::Closed;s.queued.clear();s.pending=0;s.complete.clear();changed};if changed{self.notify.request();self.notify.completion();}}
}
pub struct Client{shared:Arc<Shared>,format:Format}
struct Job{bytes:Vec<u8>,submitted:usize,completed:usize,tokens:VecDeque<AudioToken>,deadline:u64}
pub struct Session{device:AudioDevice,shared:Arc<Shared>,running:bool,closed:bool,jobs:VecDeque<Job>,underrun_base:u64}
impl Session{
 pub fn new(device:AudioDevice,notify:Arc<dyn Notify>)->Result<(Self,Client)>{
  if device.profile.sample_rate!=48000 || !matches!(device.profile.channels,2|6|8) || !(device.profile.packet_bytes()..=1023).contains(&device.profile.endpoint.packet){return Err(Error::Descriptor);}
  let shared=Arc::new(Shared{state:spin::Mutex::new(State{run:Run::Idle,queued:VecDeque::new(),pending:0,depth:1,complete:VecDeque::new(),timing:Timing::default()}),notify});
  let format=Format{sample_rate:device.profile.sample_rate,channels:device.profile.channels,period_frames:480};
  Ok((Self{device,shared:shared.clone(),running:false,closed:false,jobs:VecDeque::new(),underrun_base:0},Client{shared,format}))
 }
 pub fn ready(&self)->bool{
  if self.closed{return false;}let s=self.shared.state.lock();
  matches!(s.run,Run::Starting|Run::Stopping|Run::Closed) || !s.queued.is_empty() || self.jobs.iter().any(|j|j.submitted<j.bytes.len())
 }
 pub fn deadline(&self)->Option<u64>{self.jobs.front().map(|j|j.deadline)}
 pub fn closed(&self)->bool{self.closed}
 pub fn advance<B:Bus>(&mut self,c:&mut Controller<B>)->Result<usize>{
  if self.closed{return Ok(0);}
  let result=self.advance_inner(c);
  if result.is_err(){self.shared.close();self.close(c)?;}
  result
 }
 fn advance_inner<B:Bus>(&mut self,c:&mut Controller<B>)->Result<usize>{
  let run=self.shared.state.lock().run;
  if run==Run::Closed{self.close(c)?;return Ok(0);}
  if run==Run::Starting{
   c.start_audio(self.device.id)?;self.running=true;
   self.underrun_base=c.audio_underruns(self.device.id)?;
   {let mut s=self.shared.state.lock();if s.run==Run::Starting{s.run=Run::Running;s.timing=Timing::default();}}
   self.shared.notify.completion();return Ok(1);
  }
  if run==Run::Stopping{
   self.stop(c)?;
   {let mut s=self.shared.state.lock();if s.run==Run::Stopping{s.run=Run::Idle;s.pending=0;s.complete.clear();s.queued.clear();}}
   self.shared.notify.completion();return Ok(1);
  }
  if run!=Run::Running{return Ok(0);}
  let mut work=0;
  // Retire in submission order. Completion ownership remains with the client
  // until it consumes the receipt, so unpolled receipts cannot grow the queue.
  for _ in 0..MAX_PERIODS{
   let Some(job)=self.jobs.front_mut() else{break;};
   if c.bus_mut().now_ns()>=job.deadline{return Err(Error::Timeout);}
   for _ in 0..10{
    let Some(token)=job.tokens.front().copied() else{break;};
    match c.poll_audio(token)?{None=>break,Some(bytes)=>{job.tokens.pop_front();job.completed+=usize::from(bytes);work+=1;}}
   }
   if job.completed!=job.bytes.len(){break;}
   self.jobs.pop_front();
   let now=c.bus_mut().now_ns();let underruns=c.audio_underruns(self.device.id)?.saturating_sub(self.underrun_base);let restarts=c.audio_restarts(self.device.id)?;
   {let mut s=self.shared.state.lock();if s.run==Run::Running{
    s.complete.push_back((Completion{frames:480,latency_frames:0},now));s.timing.periods+=1;s.timing.last_complete_ns=Some(now);s.timing.underruns=underruns;s.timing.restarts=restarts;s.timing.first_restart_packets=c.audio_first_restart_packets(self.device.id)?;
   }}
   self.shared.notify.completion();work+=1;
  }
  for _ in 0..MAX_PERIODS{
   if self.jobs.len()==MAX_PERIODS{break;}
   let Some(bytes)=self.shared.state.lock().queued.pop_front() else{break;};
   let now=c.bus_mut().now_ns();
   {let mut s=self.shared.state.lock();s.timing.first_submit_ns.get_or_insert(now);
    if self.jobs.is_empty(){if let Some(last)=s.timing.last_complete_ns{s.timing.max_idle_ns=s.timing.max_idle_ns.max(now.saturating_sub(last));}}
   }
   self.jobs.push_back(Job{bytes,submitted:0,completed:0,tokens:VecDeque::new(),deadline:now.saturating_add(100_000_000)});
  }
  let packet=usize::from(self.device.profile.packet_bytes());
  let mut packets=[&[][..];MAX_PERIODS*10];
  let mut count=0;
  for pcm in self.jobs.iter().flat_map(|job|job.bytes[job.submitted..].chunks_exact(packet)){
   packets[count]=pcm;
   count+=1;
  }
  if count!=0{
   let mut tokens=match c.submit_audio_batch(self.device.id,&packets[..count]){
    Ok(tokens)=>tokens,Err(Error::Busy)=>return Ok(work),Err(e)=>return Err(e),
   };
   for job in &mut self.jobs {
    while job.submitted<job.bytes.len(){
     let Some(token)=tokens.next() else{return Ok(work);};
     job.tokens.push_back(token);job.submitted+=packet;work+=1;
    }
   }
  }
  Ok(work)
 }
 fn stop<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
  if let Ok(n)=c.audio_underruns(self.device.id){self.shared.state.lock().timing.underruns=n.saturating_sub(self.underrun_base);}
  if let Ok(n)=c.audio_restarts(self.device.id){self.shared.state.lock().timing.restarts=n;}
  if let Ok(n)=c.audio_first_empty_packets(self.device.id){self.shared.state.lock().timing.first_empty_packets=n;}
  if let Ok(n)=c.audio_first_restart_packets(self.device.id){self.shared.state.lock().timing.first_restart_packets=n;}
  if self.running{match c.stop_audio(self.device.id){Ok(())|Err(Error::Disconnected)=>{},Err(e)=>return Err(e)}self.running=false;}
  for job in &mut self.jobs{while let Some(token)=job.tokens.front().copied(){
   match c.poll_audio(token){Ok(Some(_))|Err(Error::Cancelled|Error::Disconnected|Error::Bounds)=>{job.tokens.pop_front();},Ok(None)=>return Err(Error::Busy),Err(e)=>return Err(e)}
  }}
  self.jobs.clear();Ok(())
 }
 pub fn close<B:Bus>(&mut self,c:&mut Controller<B>)->Result<()>{
  self.shared.close();self.stop(c)?;self.closed=true;Ok(())
 }
}
impl Drop for Session{fn drop(&mut self){self.shared.close();}}
impl Drop for Client{fn drop(&mut self){self.shared.close();}}
impl Client{
 /// Return the receipt and its controller-owner observation as a single sample.
 pub fn poll_timed_period(&mut self)->core::result::Result<Option<(Completion,u64)>,PcmError>{
  let mut s=self.shared.state.lock();if s.run==Run::Closed{return Err(PcmError::Device);}
  let result=s.complete.pop_front();if result.is_some(){s.pending-=1;}Ok(result)
 }
 pub fn set_queue_depth(&mut self,depth:usize)->core::result::Result<(),PcmError>{
  if !(1..=MAX_PERIODS).contains(&depth){return Err(PcmError::InvalidPeriod);}
  let mut s=self.shared.state.lock();if s.run!=Run::Idle || s.pending!=0{return Err(PcmError::Busy);}s.depth=depth;Ok(())
 }
 pub fn timing(&self)->Timing{self.shared.state.lock().timing}
 pub fn prepare_wait(&self)->core::result::Result<bool,PcmError>{let s=self.shared.state.lock();if s.run==Run::Closed{return Err(PcmError::Device);}Ok(s.run==Run::Idle || (s.run==Run::Running && s.pending<s.depth) || !s.complete.is_empty())}
}
impl Playback for Client{
 fn format(&self)->Format{self.format}
 fn begin(&mut self)->core::result::Result<(),PcmError>{
  let request={let mut s=self.shared.state.lock();match s.run{Run::Running=>return Ok(()),Run::Closed=>return Err(PcmError::Device),Run::Idle=>{s.run=Run::Starting;true},_=>false}};
  if request{self.shared.notify.request();}Err(PcmError::Busy)
 }
 fn write_period(&mut self,samples:&[i16])->core::result::Result<(),PcmError>{self.try_write_period(samples)}
 fn end(&mut self)->core::result::Result<(),PcmError>{
  let request={let mut s=self.shared.state.lock();match s.run{Run::Idle=>return Ok(()),Run::Closed=>return Err(PcmError::Device),Run::Stopping=>false,_=>{s.run=Run::Stopping;true}}};
  if request{self.shared.notify.request();}Err(PcmError::Busy)
 }
}
impl QueuedPlayback for Client{
 fn try_write_period(&mut self,samples:&[i16])->core::result::Result<(),PcmError>{
  if samples.len()!=usize::from(self.format.channels)*480{return Err(PcmError::InvalidPeriod);}
  {let mut s=self.shared.state.lock();if s.run==Run::Closed{return Err(PcmError::Device);}if s.run!=Run::Running || s.pending>=s.depth{return Err(PcmError::Busy);}
   let mut bytes=Vec::with_capacity(samples.len()*2);for sample in samples{bytes.extend_from_slice(&sample.to_le_bytes());}s.queued.push_back(bytes);s.pending+=1;
  }self.shared.notify.request();Ok(())
 }
 fn poll_period(&mut self)->core::result::Result<Option<Completion>,PcmError>{
  Ok(self.poll_timed_period()?.map(|(receipt,_)|receipt))
 }
}
