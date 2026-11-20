//! Native PCM worker lease. The USB controller remains on its own service task;
//! no registry lock or interrupt mask spans a consumer wait.
use aluminos_audio::QueuedPlayback;
use aluminos_acpi::host::Host;
use crate::{native_hda::{Admission,Clock},usb_audio::Device};
const OK:u32=0;const BUSY:u32=1;const DEVICE:u32=2;const INVALID:u32=3;
static ADMISSION:spin::Once<Admission>=spin::Once::new();
struct State{lease:crate::audio_session::Session,device:Option<Device>,busy:bool,running:bool,pending:usize,submitted:u64,completed:u64,nonzero:u64}
static STATE:spin::Mutex<State>=spin::Mutex::new(State{lease:crate::audio_session::Session::new(),device:None,busy:false,running:false,pending:0,submitted:0,completed:0,nonzero:0});
pub(crate) fn install(admission:Admission){assert!(ADMISSION.get().is_none());ADMISSION.call_once(||admission);}
fn identity()->Option<u64>{
 if crate::arch::runtime::current_cpu_index()!=Some(0) || crate::native_operation::active(){return None;}
 (ADMISSION.get()?)().map(|id|id.get())
}
fn locked<T>(f:impl FnOnce(&mut State)->T)->T{crate::arch::runtime::with_local_interrupts_masked(||f(&mut STATE.lock()))}
fn available()->bool{crate::usb_audio::list().iter().any(|d|d.format.channels==2 && d.format.sample_rate==48000)}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_home()->i32{if ADMISSION.get().is_some() && available(){0}else{-1}}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_open()->u64{
 let Some(thread)=identity() else{return 0;};let Some(host)=crate::application_runtime::services().map(|s|s.host) else{return 0;};
 locked(|s|{
  if s.busy || !s.lease.idle(){return 0;}
  if s.device.as_ref().is_some_and(|d|d.prepare_wait().is_err()){s.device=None;}
  if s.device.is_none(){
   let candidates:alloc::vec::Vec<_>=crate::usb_audio::list().into_iter().filter(|d|d.available && d.format.channels==2 && d.format.sample_rate==48000).collect();
   if candidates.len()!=1{return 0;}
   let Ok(mut device)=crate::usb_audio::claim(host,candidates[0].key) else{return 0;};
   if device.set_queue_depth(3).is_err(){return 0;}s.device=Some(device);
  }
  let Some(token)=s.lease.open(thread) else{return 0;};s.submitted=0;s.completed=0;s.nonzero=0;s.pending=0;token
 })
}
fn operate(token:u64,f:impl FnOnce(&mut Device)->u32,finish:impl FnOnce(&mut State,u32))->u32{
 let Some(thread)=identity() else{return DEVICE;};
 let device=locked(|s|{if s.busy || !s.lease.owns(thread,token){return None;}let device=s.device.take()?;s.busy=true;Some(device)});
 let Some(mut device)=device else{return DEVICE;};
 let result=f(&mut device);
 locked(|s|{s.device=Some(device);s.busy=false;finish(s,result)});result
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_begin(token:u64)->u32{
 operate(token,|d|if d.begin(1_000_000_000).is_ok(){OK}else{DEVICE},|s,result|{if result==OK{s.running=true;}})
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_clock(token:u64)->Clock{
 let Some(thread)=identity() else{return Clock{status:DEVICE,..Default::default()};};
 locked(|s|{
  if s.busy || !s.lease.owns(thread,token){return Clock{status:DEVICE,..Default::default()};}
  let Some(d)=s.device.as_mut() else{return Clock{status:DEVICE,..Default::default()};};
  let mut status=if s.running{OK}else{BUSY};
  for _ in 0..3{if s.pending==0{break;}match d.poll_period(){Ok(Some(done))=>{s.completed+=u64::from(done.frames);s.pending-=1;},Ok(None)=>break,Err(_)=>{status=DEVICE;break;}}}
  Clock{observed_ns:crate::application_runtime::services().unwrap().host.now_ns(),played_frames:s.completed,next_frame:s.submitted,period_frames:480,buffer_frames:1440,writable:u32::from(s.running && s.pending<3),status}
 })
}
/// # Safety
/// The authenticated native PCM worker supplies exactly 960 stable i16 samples.
/// The channel copies them; no caller pointer survives the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_usb_audio_v1_submit(token:u64,samples:*const i16,count:usize)->u32{
 if samples.is_null() || samples as usize%2!=0 || count!=960{return INVALID;}
 let Some(thread)=identity() else{return DEVICE;};
 locked(|s|{
  if s.busy || !s.lease.owns(thread,token) || !s.running{return DEVICE;}if s.pending>=3{return BUSY;}
  let Some(d)=s.device.as_mut() else{return DEVICE;};
  // SAFETY: fixed, trusted ABI and authenticated exclusive worker above.
  let samples=unsafe{core::slice::from_raw_parts(samples,count)};
        let mut scratch = [0i16; 960];
        let samples = crate::audio_session::OUTPUT_VOLUME.period(samples, &mut scratch);
  match d.try_write_period(samples){Ok(())=>{s.pending+=1;s.submitted+=480;s.nonzero+=samples.iter().filter(|&&v|v!=0).count() as u64;OK},Err(aluminos_audio::Error::Busy)=>BUSY,Err(_)=>DEVICE}
 })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_end(token:u64)->u32{
 operate(token,|d|if d.end(1_000_000_000).is_ok(){OK}else{DEVICE},|s,_|{s.running=false;s.pending=0;})
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_close(token:u64)->u32{
 let Some(thread)=identity() else{return DEVICE;};let result=aluminos_usb_audio_v1_end(token);
 let evidence=locked(|s|{if s.busy || !s.lease.close(thread,token){return None;}let timing=s.device.as_ref().and_then(|d|d.timing().ok());if result!=OK{s.device=None;}Some((s.submitted,s.completed,s.nonzero,timing))});
 let Some((submitted,completed,nonzero,timing))=evidence else{return DEVICE;};
 if let Some(t)=timing{if let (Some(first),Some(last))=(t.first_submit_ns,t.last_complete_ns){
  crate::application_runtime::record(format_args!("USB audio timing periods={} first_submit_ns={first} last_complete_ns={last} max_idle_ns={} underruns={} restarts={} first_restart_packets={} clock=transfer",t.periods,t.max_idle_ns,t.underruns,t.restarts,t.first_restart_packets));
 }}
 if submitted>0{crate::application_runtime::record(format_args!("USB audio closed submitted={submitted} completed={completed} nonzero={nonzero} result={result} clock=transfer"));}result
}
