//! Native CPU0 audio-worker authority, admitted by the owning application. Retirement returns the genuine device to the
//! display owner only after the worker has released its stream token.
use alloc::boxed::Box;
use core::{cell::{Cell,RefCell},sync::atomic::{AtomicPtr,Ordering}};
use aluminos_hda::controller::Fault;
use aluminos_scheduler::ThreadId;
const OK:u32=0;const BUSY:u32=1;const DEVICE:u32=2;const INVALID:u32=3;
pub(crate) type Admission=fn()->Option<ThreadId>;
pub(crate) type Report=for<'a> fn(core::fmt::Arguments<'a>);
struct Audio {
    admission:Admission,report:Report,
    device:RefCell<Option<crate::hda_device::Device>>,
    session:RefCell<crate::audio_session::Session>,playing:Cell<bool>,
    submitted:Cell<u64>,nonzero:Cell<u64>,played:Cell<u64>,failed:Cell<bool>,
}
// SAFETY: all runtime access authenticates CPU0 and masks local interrupts;
// borrows never yield. Installation happens once during single-owner bootstrap.
// The Box is permanent; only successful explicit retirement extracts its device.
unsafe impl Sync for Audio {}
static AUDIO:AtomicPtr<Audio>=AtomicPtr::new(core::ptr::null_mut());
pub(crate) struct Retirement {audio:&'static Audio}
pub(crate) fn install(device:crate::hda_device::Device,admission:Admission,report:Report)->Result<Retirement,Fault>{
    let audio=Box::leak(Box::new(Audio{admission,report,device:RefCell::new(Some(device)),session:RefCell::new(crate::audio_session::Session::new()),playing:Cell::new(false),submitted:Cell::new(0),nonzero:Cell::new(0),played:Cell::new(0),failed:Cell::new(false)}));
    AUDIO.compare_exchange(core::ptr::null_mut(),audio,Ordering::Release,Ordering::Relaxed).map_err(|_|Fault::Failed)?;
    Ok(Retirement{audio})
}
impl Retirement {
    pub(crate) fn stop(self)->Result<crate::hda_device::Device,Fault>{
        if crate::arch::runtime::current_cpu_index()!=Some(0){return Err(Fault::Failed);}
        crate::arch::runtime::with_local_interrupts_masked(||{
            if !self.audio.session.borrow().idle() || self.audio.playing.get(){return Err(Fault::Failed);}
            let device=self.audio.device.borrow_mut().take().ok_or(Fault::Failed)?;
            AUDIO.store(core::ptr::null_mut(),Ordering::Release);Ok(device)
        })
    }
}
fn with_audio<R>(f:impl FnOnce(&Audio,ThreadId)->R)->Option<R>{
    if crate::arch::runtime::current_cpu_index()!=Some(0){return None;}
    // Installation retains the service permanently. Authenticate through the
    // application's task registry before entering the non-yielding device gate.
    // SAFETY: installation publishes a leaked Box; retirement never frees it.
    let audio=unsafe {AUDIO.load(Ordering::Acquire).as_ref()}?;
    let thread=(audio.admission)()?;
    crate::arch::runtime::with_local_interrupts_masked(||{
        // Retirement may detach the permanent service, but cannot free it.
        // Recheck admission inside the same CPU0 gate as device access.
        if AUDIO.load(Ordering::Acquire)!=audio as *const Audio as *mut Audio{return None;}
        Some(f(audio,thread))
    })
}
fn owned<R>(token:u64,f:impl FnOnce(&Audio)->R)->Option<R>{
    with_audio(|a,thread|if a.session.borrow().owns(thread.get(),token){Some(f(a))}else{None}).flatten()
}
#[repr(C)]
#[derive(Default)]
pub struct Clock {pub observed_ns:u64,pub played_frames:u64,pub next_frame:u64,pub period_frames:u32,pub buffer_frames:u32,pub writable:u32,pub status:u32}
/// Placement discovery only: no device access or stream authority is granted.
/// The service is currently owned by CPU0; open authenticates the actual task.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_home()->i32 {
    if AUDIO.load(Ordering::Acquire).is_null(){-1}else{0}
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_open()->u64 {
    with_audio(|a,thread|{
        if !a.session.borrow().idle() || a.device.borrow().as_ref().and_then(|d|d.default_output()).is_none(){return 0;}
        a.submitted.set(0);a.nonzero.set(0);a.played.set(0);a.failed.set(false);
        a.session.borrow_mut().open(thread.get()).unwrap_or(0)
    }).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_begin(token:u64)->u32 {
    owned(token,|a|{
        if a.playing.get(){return OK;}
        let mut device=a.device.borrow_mut();let Some(device)=device.as_mut() else{return DEVICE;};
        let Some(output)=device.default_output() else{return DEVICE;};
        match device.begin(output){Ok(())=>{a.playing.set(true);OK},Err(_)=>DEVICE}
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_clock(token:u64)->Clock {
    owned(token,|a|{
        if !a.playing.get(){return Clock{period_frames:crate::hda_device::PERIOD_FRAMES,buffer_frames:crate::hda_device::PERIOD_FRAMES*u32::from(crate::hda_device::PERIODS),status:BUSY,..Default::default()};}
        match a.device.borrow_mut().as_mut().ok_or(Fault::Failed).and_then(|d|d.clock()) {
            Ok((position,next,writable))=>{a.played.set(position.frames);Clock{observed_ns:position.observed_ns,played_frames:position.frames,next_frame:next,period_frames:crate::hda_device::PERIOD_FRAMES,buffer_frames:crate::hda_device::PERIOD_FRAMES*u32::from(crate::hda_device::PERIODS),writable:u32::from(writable),status:OK}},
            Err(_)=>{a.failed.set(true);Clock{status:DEVICE,..Default::default()}},
        }
    }).unwrap_or(Clock{status:DEVICE,..Default::default()})
}
/// # Safety
/// Trusted compiled audio adapter supplies 2048 stable aligned i16 samples.
/// The buffer is copied synchronously and is never retained or used as DMA memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_hda_v1_submit(token:u64,samples:*const i16,count:usize)->u32 {
    if samples.is_null() || samples as usize%2!=0 || count!=crate::hda_device::PERIOD_SAMPLES{return INVALID;}
    owned(token,|a|{
        if !a.playing.get(){return DEVICE;}
        // SAFETY: admitted native ABI above, with authenticated worker ownership.
        let samples=unsafe {core::slice::from_raw_parts(samples,count)};
        let mut scratch = [0i16; crate::hda_device::PERIOD_SAMPLES];
        let samples = crate::audio_session::OUTPUT_VOLUME.period(samples, &mut scratch);
        match a.device.borrow_mut().as_mut().ok_or(Fault::Failed).and_then(|d|d.write(samples)) {
            Ok(true)=>{a.submitted.set(a.submitted.get()+count as u64/2);a.nonzero.set(a.nonzero.get()+samples.iter().filter(|sample|**sample!=0).count() as u64);OK},Ok(false)=>BUSY,Err(_)=>{a.failed.set(true);DEVICE},
        }
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_end(token:u64)->u32 {
    owned(token,|a|{
        if a.playing.get(){
            if let Some(device)=a.device.borrow_mut().as_mut(){match device.position(){Ok(position)=>a.played.set(position.frames),Err(_)=>a.failed.set(true)}}
        }
        let result=a.device.borrow_mut().as_mut().ok_or(Fault::Failed).and_then(|d|d.end());
        if result.is_err(){return DEVICE;}a.playing.set(false);OK
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_close(token:u64)->u32 {
    if aluminos_hda_v1_end(token)!=OK{return DEVICE;}
    let evidence=with_audio(|a,thread|if a.session.borrow_mut().close(thread.get(),token){Some((a.submitted.get(),a.nonzero.get(),a.played.get(),!a.failed.get(),a.report))}else{None}).flatten();
    let Some((submitted,nonzero,played,healthy,report))=evidence else{return DEVICE;};
    if submitted>0 {report(format_args!("closed submitted={submitted} nonzero={nonzero} played={played} rate=48000 stopped=true healthy={healthy}"));}
    OK
}
