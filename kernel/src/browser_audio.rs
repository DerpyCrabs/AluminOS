//! Direct native audio adapter confined to the browser's CPU0 home.
//! The compiled platform callback worker owns the device. No engine-owner DMA
//! wait, remote device access, daemon or native protocol is introduced.
use alloc::boxed::Box;
use core::{cell::{Cell,RefCell},sync::atomic::{AtomicPtr,Ordering}};
use aluminos_acpi::host::Host;
use aluminos_audio::{Playback,QueuedPlayback};
use aluminos_scheduler::ThreadId;
use crate::{acpi_host::BootstrapHost,virtio_device::{Backend,Mask}};
const OK:u32=0;const BUSY:u32=1;const DEVICE:u32=2;const INVALID:u32=3;
type Driver=aluminos_virtio::sound::Driver<Backend>;
struct NativeAudio {
    host:&'static BootstrapHost,
    driver:RefCell<Driver>,
    token:Cell<u64>,next:Cell<u64>,owner:Cell<Option<ThreadId>>,
    state:Cell<Run>,pending:Cell<bool>,submitted:Cell<u64>,completed:Cell<u64>,nonzero:Cell<u64>,
}
#[derive(Clone,Copy,PartialEq,Eq)] enum Run {Idle,Playing,Stopping,Failed}
// SAFETY: every entry authenticates CPU0,
// current foreground task and a minted live token before access; all Cell and
// RefCell access is inside the existing interrupt mask and never yields. Only
// the bound non-engine callback worker can borrow the DMA driver. Nothing is
// removed/freed after publication. Other SMP homes cannot access this device.
unsafe impl Sync for NativeAudio {}
static AUDIO:AtomicPtr<NativeAudio>=AtomicPtr::new(core::ptr::null_mut());
pub(crate) fn install(host:&'static BootstrapHost,driver:Driver) {
    let audio=Box::leak(Box::new(NativeAudio{host,driver:RefCell::new(driver),token:Cell::new(0),next:Cell::new(1),
        owner:Cell::new(None),state:Cell::new(Run::Idle),pending:Cell::new(false),submitted:Cell::new(0),completed:Cell::new(0),nonzero:Cell::new(0)}));
    assert!(AUDIO.compare_exchange(core::ptr::null_mut(),audio,Ordering::Release,Ordering::Relaxed).is_ok());
}
fn audio()->Option<&'static NativeAudio>{
    crate::browser_guest::audio_thread_identity()?;
    // SAFETY: installed once from Box::leak before foreign startup, retained
    // forever, and the CPU0 foreground context was authenticated above.
    unsafe {AUDIO.load(Ordering::Acquire).as_ref()}
}
fn owned<R>(token:u64,f:impl FnOnce(&NativeAudio)->R)->Option<R>{
    let audio=audio()?;let _mask=Mask::new(audio.host);
    let (thread,engine)=crate::browser_guest::audio_thread_identity()?;
    if engine || token==0 || audio.token.get()!=token || audio.owner.get()!=Some(thread){return None;}
    Some(f(audio))
}
/// Executed on the real engine task before foreign constructors. It proves
/// that reserving a stream does not authorize engine-owner DMA operations.
pub(crate) fn probe_engine_guard(){
    if audio().is_none() { return; }
    let first=aluminos_audio_v1_open();assert!(first!=0);
    assert_eq!(aluminos_audio_v1_bind(first),DEVICE);
    assert_eq!(aluminos_audio_v1_begin(first),DEVICE);
    assert_eq!(aluminos_audio_v1_clock(first).now_ns,0);
    assert_eq!(aluminos_audio_v1_close(first),OK);
    let next=aluminos_audio_v1_open();assert!(next>first);
    assert_eq!(aluminos_audio_v1_bind(first),DEVICE);
    assert_eq!(aluminos_audio_v1_close(next),OK);
    crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER owner-guard engine=denied stale=denied tokens=nonreused"));
}

#[repr(C)]
#[derive(Default)]
pub struct Clock {pub now_ns:u64,pub submitted_frames:u64,pub completed_frames:u64,pub queued_frames:u32,pub reserved:u32}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_open()->u64 {
    let Some(audio)=audio() else{return 0;};let _mask=Mask::new(audio.host);
    if audio.token.get()!=0 || audio.state.get()==Run::Failed{return 0;}
    let token=audio.next.get();let Some(next)=token.checked_add(1) else{return 0;};
    audio.next.set(next);audio.token.set(token);audio.owner.set(None);
    audio.submitted.set(0);audio.completed.set(0);audio.nonzero.set(0);token
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_bind(token:u64)->u32{
    let Some(audio)=audio() else{return DEVICE;};let _mask=Mask::new(audio.host);
    let Some((thread,engine))=crate::browser_guest::audio_thread_identity() else{return DEVICE;};
    if engine || token==0 || audio.token.get()!=token || audio.owner.get().is_some(){return DEVICE;}
    audio.owner.set(Some(thread));OK
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_begin(token:u64)->u32{
    owned(token,|a|{
        if a.state.get()==Run::Playing{return OK;}
        if a.state.get()!=Run::Idle{return DEVICE;}
        if a.driver.borrow_mut().begin().is_err(){a.state.set(Run::Failed);return DEVICE;}
        a.state.set(Run::Playing);
        crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER begin worker={} rate=48000 channels=2",a.owner.get().unwrap().get()));OK
    }).unwrap_or(DEVICE)
}
/// # Safety
/// The admitted compiled native PlaybackStream adapter passes its own stable,
/// aligned960-sample StagedPeriod array for the entire call. The slice is copied before
/// return and never retained. This ABI is not a public raw DMA capability.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_audio_v1_submit(token:u64,samples:*const i16,count:usize)->u32{
    if samples.is_null() || samples as usize%2!=0 || count!=960{return INVALID;}
    match owned(token, |a| (a.state.get(), a.pending.get())) {
        Some((Run::Playing, false)) => (),
        Some((Run::Playing, true)) => return BUSY,
        _ => return DEVICE,
    }
    // SAFETY: exact authenticated platform ABI above. Copy before scheduling.
    let period = unsafe { samples.cast::<[i16; 960]>().read() };
    let Some((samples, nonzero)) = crate::native_operation::prepare_pcm(period, false) else { return DEVICE };
    owned(token,|a|{
        if a.state.get()!=Run::Playing{return DEVICE;}
        if a.pending.get(){return BUSY;}
        match a.driver.borrow_mut().try_write_period(&samples){
            Ok(())=>{a.pending.set(true);a.submitted.set(a.submitted.get()+480);a.nonzero.set(a.nonzero.get()+nonzero);OK},
            Err(aluminos_audio::Error::Busy)=>BUSY,
            Err(_)=>{a.state.set(Run::Failed);DEVICE}
        }
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_poll(token:u64)->u32{
    owned(token,|a|{
        if a.state.get()==Run::Failed{return DEVICE;}
        if !a.pending.get(){return OK;}
        match a.driver.borrow_mut().poll_period(){
            Ok(Some(done))=>{a.pending.set(false);a.completed.set(a.completed.get()+u64::from(done.frames));OK},
            Ok(None)=>BUSY,
            Err(_)=>{a.state.set(Run::Failed);DEVICE}
        }
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_end(token:u64,discard:u32)->u32{
    owned(token,|a|{
        if a.state.get()==Run::Idle{return OK;}
        if a.state.get()==Run::Failed{return DEVICE;}
        if a.pending.get() && discard==0{return BUSY;}
        let mut driver=a.driver.borrow_mut();
        if discard!=0 && a.state.get()==Run::Playing {
            crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER discard worker={} pending={} frames={}",a.owner.get().unwrap().get(),u8::from(a.pending.get()),a.submitted.get()));
            match driver.discard(100_000_000) {
                Ok(done)=>{
                    if let Some(done)=done {a.completed.set(a.completed.get()+u64::from(done.frames));}
                    a.pending.set(false);a.state.set(Run::Idle);
                    crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER end frames={} completed={} nonzero={}",a.submitted.get(),a.completed.get(),a.nonzero.get()));return OK;
                },
                Err(_)=>{a.state.set(Run::Failed);return DEVICE;}
            }
        }
        if a.state.get()==Run::Playing{
            if driver.stop(100_000_000).is_err(){a.state.set(Run::Failed);return DEVICE;}
            a.state.set(Run::Stopping);
        }
        if a.pending.get(){return BUSY;}
        if driver.release(100_000_000).is_err(){a.state.set(Run::Failed);return DEVICE;}
        a.state.set(Run::Idle);
        crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER end frames={} completed={} nonzero={}",a.submitted.get(),a.completed.get(),a.nonzero.get()));OK
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_close(token:u64)->u32{
    let Some(a)=audio() else{return DEVICE;};let _mask=Mask::new(a.host);
    let Some((thread,_))=crate::browser_guest::audio_thread_identity() else{return DEVICE;};
    if token==0 || a.token.get()!=token || a.owner.get().is_some_and(|owner|owner!=thread){return DEVICE;}
    if a.pending.get() || a.state.get()!=Run::Idle{return BUSY;}
    if let Some(worker)=a.owner.get(){crate::browser_guest::native_failure(format_args!("AUDIO-CONSUMER close worker={} frames={} completed={}",worker.get(),a.submitted.get(),a.completed.get()));}
    a.owner.set(None);a.token.set(0);OK
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_v1_clock(token:u64)->Clock{
    owned(token,|a|Clock{now_ns:a.host.now_ns(),submitted_frames:a.submitted.get(),completed_frames:a.completed.get(),queued_frames:if a.pending.get(){480}else{0},reserved:0}).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_home() -> i32 {
    if AUDIO.load(Ordering::Acquire).is_null() { -1 } else { 0 }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_open() -> u64 {
    let token=aluminos_audio_v1_open();
    if token == 0 { return 0; }
    if aluminos_audio_v1_bind(token) != OK { aluminos_audio_v1_close(token); return 0; }
    token
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_clock(token:u64) -> crate::native_hda::Clock {
    let result=aluminos_audio_v1_poll(token);
    owned(token, |audio| {
        let playing=audio.state.get()==Run::Playing;
        crate::native_hda::Clock {
            observed_ns:audio.host.now_ns(), played_frames:audio.completed.get(), next_frame:audio.submitted.get(),
            period_frames:480, buffer_frames:480, writable:u32::from(playing && !audio.pending.get()),
            status:if result==DEVICE {DEVICE} else if playing {OK} else {BUSY},
        }
    }).unwrap_or(crate::native_hda::Clock {status:DEVICE,..Default::default()})
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_end(token:u64) -> u32 { aluminos_audio_v1_end(token,1) }
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_close(token:u64) -> u32 {
    let result=aluminos_virtio_audio_v1_end(token);
    if result!=OK {return result;}
    aluminos_audio_v1_close(token)
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_audio_controls_requested()->u32 {
    u32::from(crate::browser_diagnostics::BrowserProfile::AudioControls.selected())
}

/// Diagnostic-only public PlaybackStream control, dispatched by the engine task
/// after releasing every State/native-service borrow and interrupt mask.
pub(crate) fn diagnostic_control(action:u32)->Result<(),u32> {
    if !crate::browser_guest::audio_thread_identity().is_some_and(|(_,engine)|engine) {return Err(2);}
    unsafe extern "C" {fn aluminos_audio_diagnostic_control(action:u32)->u32;}
    // SAFETY: authenticated engine task; diagnostic object has an owned RefPtr
    // and accepts only scalar operations. It enqueues the public async control;
    // no device wait, foreign closure, service borrow or mask spans this call.
    let status=unsafe {aluminos_audio_diagnostic_control(action)};
    if status==0 {Ok(())} else {Err(status)}
}
