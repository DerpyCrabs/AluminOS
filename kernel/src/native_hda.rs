//! Native PCM audio-worker authority, admitted by the owning application. Retirement returns the genuine device to the
//! display owner only after the worker has released its stream token.
use alloc::{boxed::Box, collections::VecDeque};
use aluminos_audio::mixer::{playback_bus, PlaybackBus, PeriodReceipt};
const FRAMES: usize = crate::hda_device::PERIOD_FRAMES as usize;
const CHANNELS: usize = 8;
type Streams = PlaybackBus<'static, CHANNELS, 4096, FRAMES>;
impl aluminos_audio::QueuedPlayback for crate::hda_device::Device {
    fn try_write_period(&mut self, pcm: &[i16]) -> Result<(), aluminos_audio::Error> {
        match self.write(pcm) {
            Ok(true) => Ok(()), Ok(false) => Err(aluminos_audio::Error::Busy),
            Err(_) => Err(aluminos_audio::Error::Device),
        }
    }
    fn poll_period(&mut self) -> Result<Option<aluminos_audio::Completion>, aluminos_audio::Error> {
        // HDA completion uses absolute hardware frame positions.
        Ok(None)
    }
}
use core::{cell::{Cell,RefCell},sync::atomic::{AtomicPtr,Ordering}};
use aluminos_hda::controller::Fault;
use aluminos_scheduler::ThreadId;
const OK:u32=0;const BUSY:u32=1;const DEVICE:u32=2;const INVALID:u32=3;
pub(crate) type Admission=fn()->Option<ThreadId>;
pub(crate) type Report=for<'a> fn(core::fmt::Arguments<'a>);
struct Audio {
    gate: spin::Mutex<()>,
    admission:Admission,report:Report,
    device:RefCell<Option<crate::hda_device::Device>>,
    streams:RefCell<Streams>,pending:RefCell<VecDeque<(u64,PeriodReceipt<CHANNELS>)>>,playing:Cell<bool>,
    submitted:Cell<u64>,nonzero:Cell<u64>,played:Cell<u64>,failed:Cell<bool>,
}
// SAFETY: workers and retirement mask local interrupts and hold the device gate;
// borrows never yield. Installation happens once during single-owner bootstrap.
// The Box is permanent; only successful explicit retirement extracts its device.
unsafe impl Sync for Audio {}
static AUDIO:AtomicPtr<Audio>=AtomicPtr::new(core::ptr::null_mut());
pub(crate) struct Retirement {audio:&'static Audio}
pub(crate) fn install(device:crate::hda_device::Device,admission:Admission,report:Report)->Result<Retirement,Fault>{
    let audio=Box::leak(Box::new(Audio{gate:spin::Mutex::new(()),admission,report,device:RefCell::new(Some(device)),streams:RefCell::new(playback_bus()),pending:RefCell::new(VecDeque::with_capacity(crate::hda_device::PERIODS as usize)),playing:Cell::new(false),submitted:Cell::new(0),nonzero:Cell::new(0),played:Cell::new(0),failed:Cell::new(false)}));
    AUDIO.compare_exchange(core::ptr::null_mut(),audio,Ordering::Release,Ordering::Relaxed).map_err(|_|Fault::Failed)?;
    Ok(Retirement{audio})
}
enum PlatformOutput {
    Empty,
    Installed(Retirement),
    StopFailed(Fault),
}
static PLATFORM_OUTPUT: spin::Mutex<PlatformOutput> = spin::Mutex::new(PlatformOutput::Empty);

pub(crate) fn install_platform(device:crate::hda_device::Device,admission:Admission,report:Report)->Result<(),Fault>{
    let mut slot = PLATFORM_OUTPUT.lock();
    if !matches!(*slot, PlatformOutput::Empty) { return Err(Fault::Failed); }
    *slot = PlatformOutput::Installed(install(device,admission,report)?);
    Ok(())
}
pub(crate) fn stop_platform()->Result<(),Fault>{
    let mut slot = PLATFORM_OUTPUT.lock();
    match &*slot {
        PlatformOutput::Empty => Ok(()),
        PlatformOutput::StopFailed(error) => Err(*error),
        PlatformOutput::Installed(retirement) => {
            // Keep the handle if a stream is still open or this is the wrong CPU.
            let device = retirement.stop()?;
            match device.stop() {
                Ok(_) => { *slot = PlatformOutput::Empty; Ok(()) }
                Err(error) => { *slot = PlatformOutput::StopFailed(error); Err(error) }
            }
        }
    }
}
impl Retirement {
    pub(crate) fn stop(&self)->Result<crate::hda_device::Device,Fault>{
        if crate::arch::runtime::current_cpu_index()!=Some(0){return Err(Fault::Failed);}
        crate::arch::runtime::with_local_interrupts_masked(||{
            let _guard = self.audio.gate.lock();
            if !self.audio.streams.borrow().idle() || self.audio.playing.get(){return Err(Fault::Failed);}
            let device=self.audio.device.borrow_mut().take().ok_or(Fault::Failed)?;
            AUDIO.store(core::ptr::null_mut(),Ordering::Release);Ok(device)
        })
    }
}
fn with_audio<R>(f:impl FnOnce(&Audio,ThreadId)->R)->Option<R>{
    if crate::arch::runtime::current_cpu_index()? != crate::audio_session::worker_home()? {return None;}
    // Installation retains the service permanently. Authenticate through the
    // application's task registry before entering the non-yielding device gate.
    // SAFETY: installation publishes a leaked Box; retirement never frees it.
    let audio=unsafe {AUDIO.load(Ordering::Acquire).as_ref()}?;
    let thread=(audio.admission)()?;
    crate::arch::runtime::with_local_interrupts_masked(||{
        let _guard = audio.gate.lock();
        // Retirement may detach the permanent service, but cannot free it.
        // Recheck admission inside the same gate as device access.
        if AUDIO.load(Ordering::Acquire)!=audio as *const Audio as *mut Audio{return None;}
        Some(f(audio,thread))
    })
}
#[repr(C)]
#[derive(Default)]
pub struct Clock {pub observed_ns:u64,pub played_frames:u64,pub next_frame:u64,pub period_frames:u32,pub buffer_frames:u32,pub writable:u32,pub status:u32}
pub(crate) fn installed() -> bool {
    !AUDIO.load(Ordering::Acquire).is_null()
}
/// Placement discovery only: no device access or stream authority is granted.
/// Open authenticates the actual task on the advertised home.
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_home()->i32 {
    if installed() { crate::audio_session::worker_home().map_or(-1, |cpu| cpu as i32) } else { -1 }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_open()->u64 {
    with_audio(|a,thread|{
        if a.failed.get() || a.device.borrow().as_ref().and_then(|d|d.default_output()).is_none(){return 0;}
        let mut streams = a.streams.borrow_mut();
        if streams.idle() { a.submitted.set(0); a.nonzero.set(0); a.played.set(0); }
        streams.open(thread.get()).unwrap_or(0)
    }).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_set_level(token: u64, gain: u8, muted: bool) -> u32 {
    if gain > 100 { return INVALID; }
    with_audio(|a, thread| a.streams.borrow_mut().set_level(thread.get(), token, gain, muted).map_or(DEVICE, |_| OK)).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_begin(token:u64)->u32 {
    with_audio(|a,t|{
        let mut streams = a.streams.borrow_mut();
        if a.failed.get() || streams.clock(t.get(),token).is_err(){return DEVICE;}
        if !a.playing.get(){
            let mut device = a.device.borrow_mut();
            let Some(d) = device.as_mut() else { return DEVICE };
            let Some(output) = d.default_output() else { return DEVICE };
            if let Err(error) = d.begin(output) {
                a.failed.set(true);
                (a.report)(format_args!("stream start failed output={output} error={error:?}"));
                return DEVICE;
            }
            a.playing.set(true);
        }
        streams.begin(t.get(),token).map_or(DEVICE, |_| OK)
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_clock(token:u64)->Clock {
    with_audio(|a,t|{
        let mut streams = a.streams.borrow_mut();
        streams.clock(t.get(),token).ok()?;
        let mut observed_ns = 0;
        if a.failed.get(){return None;}
        if a.playing.get(){
            let mut device = a.device.borrow_mut();
            let d = device.as_mut()?;
            let mut pending = a.pending.borrow_mut();
            let recover_stream = |d: &mut crate::hda_device::Device,
                                  streams: &mut Streams,
                                  pending: &mut VecDeque<(u64, PeriodReceipt<CHANNELS>)>,
                                  reason: core::fmt::Arguments<'_>|
             -> Result<(aluminos_hda::pcm::Position, u64, bool), ()> {
                while let Some((_, receipt)) = pending.pop_front() {
                    streams.complete(receipt);
                }
                let _ = d.end();
                let Some(output) = d.default_output() else {
                    a.failed.set(true);
                    (a.report)(format_args!("stream recovery failed (no output): {reason}"));
                    return Err(());
                };
                if let Err(err) = d.begin(output) {
                    a.failed.set(true);
                    (a.report)(format_args!("stream recovery begin failed output={output} err={err:?} ({reason})"));
                    return Err(());
                }
                d.clock().map_err(|err| {
                    a.failed.set(true);
                    (a.report)(format_args!("stream recovery clock failed err={err:?} ({reason})"));
                })
            };
            let (position,next,writable) = match d.clock() {
                Ok(v) => v,
                Err(error) => recover_stream(d, &mut streams, &mut pending, format_args!("clock error={error:?}")).ok()?,
            };
            observed_ns = position.observed_ns;
            a.played.set(position.frames);
            while pending.front().is_some_and(|(end,_)| *end <= position.frames){
                streams.complete(pending.pop_front().unwrap().1);
            }
            if writable {
                match streams.pump(crate::audio_session::OUTPUT_VOLUME.percent(), d) {
                    Ok(Some(receipt)) => {
                        a.nonzero.set(a.nonzero.get()+receipt.nonzero_samples() as u64);
                        a.submitted.set(a.submitted.get()+FRAMES as u64);
                        pending.push_back((next+FRAMES as u64,receipt));
                    }
                    Ok(None) => {
                        // Cyclic DMA replays old slots unless each consumed period is replaced.
                        if let Err(error) = d.write(&[0; FRAMES*2]) {
                            let _ = recover_stream(d, &mut streams, &mut pending, format_args!("silence write error={error:?}")).ok()?;
                        }
                    }
                    Err(aluminos_audio::Error::Busy) => {}
                    Err(error) => {
                        let _ = recover_stream(d, &mut streams, &mut pending, format_args!("pump error={error:?}")).ok()?;
                    }
                }
            }
        }
        let (playing,played_frames,next_frame,writable)=streams.clock(t.get(),token).ok()?;
        Some(Clock{ observed_ns, played_frames, next_frame, period_frames:FRAMES as u32,
            buffer_frames:4096+FRAMES as u32*u32::from(crate::hda_device::PERIODS),
            writable:u32::from(writable), status:if playing {OK} else {BUSY} })
    }).flatten().unwrap_or(Clock{status:DEVICE,..Default::default()})
}
/// # Safety
/// Caller lends an aligned native stereo period until the ring copy returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_hda_v1_submit(token:u64,samples:*const i16,count:usize)->u32 {
    if samples.is_null() || !samples.is_aligned() || count!=2*FRAMES{return INVALID;}
    with_audio(|a,t|{
        let mut streams=a.streams.borrow_mut();
        if a.failed.get() || !streams.clock(t.get(),token).is_ok_and(|c|c.0){return DEVICE;}
        // SAFETY: authenticated native worker lends the fixed period for this call.
        let pcm=unsafe { &*samples.cast::<[[i16;2]; FRAMES]>() };
        match streams.write(t.get(),token,pcm){
            Ok(())=>OK, Err(aluminos_audio::Error::Busy)=>BUSY, Err(_)=>DEVICE,
        }
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_end(token:u64)->u32 {
    with_audio(|a,t|{
        let mut streams=a.streams.borrow_mut();
        if streams.end(t.get(),token).is_err(){return DEVICE;}
        if !streams.playing() && a.playing.get(){
            let mut device=a.device.borrow_mut();
            let Some(d)=device.as_mut() else{return DEVICE;};
            if let Ok(position)=d.position(){a.played.set(position.frames);}
            if d.end().is_err(){a.failed.set(true);return DEVICE;}
            a.pending.borrow_mut().clear();
            a.playing.set(false);
        }
        OK
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_hda_v1_close(token:u64)->u32 {
    if aluminos_hda_v1_end(token)!=OK{return DEVICE;}
    let evidence=with_audio(|a,t|{
        let mut streams=a.streams.borrow_mut();
        streams.close(t.get(),token).ok()?;
        Some((streams.idle(),a.submitted.get(),a.nonzero.get(),a.played.get(),!a.failed.get(),a.report))
    }).flatten();
    let Some((idle,submitted,nonzero,played,healthy,report))=evidence else{return DEVICE;};
    if idle && submitted>0 {report(format_args!("closed submitted={submitted} nonzero={nonzero} played={played} rate=48000 stopped=true healthy={healthy}"));}
    OK
}
