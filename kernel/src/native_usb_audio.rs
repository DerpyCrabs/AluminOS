//! Native PCM worker lease. The USB controller remains on its own service task;
//! no registry lock or interrupt mask spans a consumer wait.
use aluminos_audio::QueuedPlayback;
use aluminos_acpi::host::Host;
use crate::{native_hda::{Admission,Clock},usb_audio::Device};
const OK:u32=0;const BUSY:u32=1;const DEVICE:u32=2;const INVALID:u32=3;
static ADMISSION:spin::Once<Admission>=spin::Once::new();
struct State{lease:crate::audio_session::Session,device:Option<Device>,busy:bool,running:bool,pending:usize,submitted:u64,completed:u64,nonzero:u64}
static STATE:crate::local_lock::LocalLock<State>=crate::local_lock::LocalLock::new(State{lease:crate::audio_session::Session::new(),device:None,busy:false,running:false,pending:0,submitted:0,completed:0,nonzero:0});
pub(crate) fn install(admission:Admission){assert!(ADMISSION.get().is_none());ADMISSION.call_once(||admission);}
fn identity()->Option<u64>{
 if crate::arch::runtime::current_cpu_index()!=Some(0) || crate::native_operation::active(){return None;}
 (ADMISSION.get()?)().map(|id|id.get())
}
fn locked<T>(f:impl FnOnce(&mut State)->T)->T{STATE.with(f)}
fn available()->bool{crate::usb_audio::list().iter().any(|d|d.format.channels==2 && d.format.sample_rate==48000)}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_home()->i32{if ADMISSION.get().is_some() && available(){0}else{-1}}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_open()->u64{
 let Some(thread)=identity() else{return 0;};let Some(host)=crate::application_runtime::services().map(|s|s.host) else{return 0;};
 let Some(previous) = locked(|state| {
    if state.busy || !state.lease.idle() { return None }
    state.busy = true;
    Some(state.device.take())
 }) else { return 0 };
 let device = previous.filter(|device| device.prepare_wait().is_ok()).or_else(|| {
    let mut candidates = crate::usb_audio::list().into_iter()
        .filter(|d| d.available && d.format.channels == 2 && d.format.sample_rate == 48000);
    let candidate = candidates.next()?;
    if candidates.next().is_some() { return None }
    let mut device = crate::usb_audio::claim(host, candidate.key).ok()?;
    device.set_queue_depth(3).ok()?;
    Some(device)
 });
 locked(|state| {
    state.busy = false;
    state.device = device;
    if state.device.is_none() { return 0 }
    let Some(token) = state.lease.open(thread) else { return 0 };
    state.submitted = 0;
    state.completed = 0;
    state.nonzero = 0;
    state.pending = 0;
    token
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
 let invalid = || Clock { status: DEVICE, ..Default::default() };
 let Some(thread) = identity() else { return invalid() };
 let Some(services) = crate::application_runtime::services() else { return invalid() };
 let reservation = locked(|state| {
    if state.busy || !state.lease.owns(thread, token) { return None }
    let device = state.device.take()?;
    state.busy = true;
    Some((device, state.pending, state.running))
 });
 let Some((mut device, pending, running)) = reservation else { return invalid() };
 let mut status = if running { OK } else { BUSY };
 let mut periods = 0;
 let mut frames = 0;
 for _ in 0..pending {
    match device.poll_period() {
        Ok(Some(done)) => { periods += 1; frames += u64::from(done.frames); }
        Ok(None) => break,
        Err(_) => { status = DEVICE; break; }
    }
 }
 let observed_ns = services.host.now_ns();
 locked(|state| {
    state.pending -= periods;
    state.completed += frames;
    state.device = Some(device);
    state.busy = false;
    Clock { observed_ns, played_frames: state.completed, next_frame: state.submitted,
        period_frames: 480, buffer_frames: 1440, writable: u32::from(running && state.pending < 3), status }
 })
}
/// # Safety
/// The authenticated native PCM worker supplies exactly 960 stable i16 samples.
/// The channel copies them; no caller pointer survives the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_usb_audio_v1_submit(token:u64,samples:*const i16,count:usize)->u32{
 if samples.is_null() || samples as usize%2!=0 || count!=960{return INVALID;}
 let Some(thread)=identity() else{return DEVICE;};
 let admitted = locked(|s| !s.busy && s.lease.owns(thread,token) && s.running);
 if !admitted { return DEVICE; }
 // SAFETY: authenticated native worker lends a fixed period for this call.
 let period = unsafe { samples.cast::<[i16; 960]>().read() };
 let Some((samples, nonzero)) = crate::native_operation::prepare_pcm(period, true) else { return DEVICE };
 let reservation = locked(|state| {
    if state.busy || !state.lease.owns(thread, token) || !state.running { return Err(DEVICE) }
    if state.pending >= 3 { return Err(BUSY) }
    let device = state.device.take().ok_or(DEVICE)?;
    state.busy = true;
    Ok(device)
 });
 let mut device = match reservation { Ok(device) => device, Err(status) => return status };
 let result = device.try_write_period(&samples);
 locked(|state| {
    state.device = Some(device);
    state.busy = false;
    match result {
        Ok(()) => { state.pending += 1; state.submitted += 480; state.nonzero += nonzero; OK }
        Err(aluminos_audio::Error::Busy) => BUSY,
        Err(_) => DEVICE,
    }
 })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_end(token:u64)->u32{
 operate(token,|d|if d.end(1_000_000_000).is_ok(){OK}else{DEVICE},|s,_|{s.running=false;s.pending=0;})
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_close(token:u64)->u32{
 let Some(thread)=identity() else{return DEVICE;};let result=aluminos_usb_audio_v1_end(token);
 let evidence = locked(|s| {
    if s.busy || !s.lease.close(thread, token) { return None }
    s.busy = true;
    Some((s.submitted, s.completed, s.nonzero, s.device.take()))
 });
 let Some((submitted, completed, nonzero, device)) = evidence else { return DEVICE };
 let timing = device.as_ref().and_then(|d| d.timing().ok());
 let retained = if result == OK { device } else { drop(device); None };
 locked(|s| { s.device = retained; s.busy = false; });
 if let Some(t)=timing{if let (Some(first),Some(last))=(t.first_submit_ns,t.last_complete_ns){
  crate::application_runtime::record(format_args!("USB audio timing periods={} first_submit_ns={first} last_complete_ns={last} max_idle_ns={} underruns={} restarts={} first_restart_packets={} clock=transfer",t.periods,t.max_idle_ns,t.underruns,t.restarts,t.first_restart_packets));
 }}
 if submitted>0{crate::application_runtime::record(format_args!("USB audio closed submitted={submitted} completed={completed} nonzero={nonzero} result={result} clock=transfer"));}result
}
