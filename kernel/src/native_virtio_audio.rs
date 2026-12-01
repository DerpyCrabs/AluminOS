//! Virtio-snd owns one pending DMA period. Each source retains an independent
//! playback clock, and completed DMA releases contributions to that period.
use alloc::boxed::Box;
use core::{cell::RefCell, sync::atomic::{AtomicPtr, Ordering}};
use aluminos_acpi::host::Host;
use aluminos_audio::{Playback, QueuedPlayback, mixer::{playback_bus, PeriodReceipt, PlaybackBus}};
use crate::{acpi_host::BootstrapHost, native_hda::Clock, virtio_device::Backend};

const OK:u32=0; const BUSY:u32=1; const DEVICE:u32=2; const INVALID:u32=3;
const FRAMES: usize = 480;
const CHANNELS: usize = 8;
pub(crate) type Device = (Driver, alloc::sync::Arc<crate::acpi_host::RuntimeDevice>);
pub(crate) type Driver = aluminos_virtio::sound::Driver<Backend>;
struct Output {
    driver: Driver,
    streams: PlaybackBus<'static, CHANNELS, 2048, FRAMES>,
    pending: Option<PeriodReceipt<CHANNELS>>,
    submitted: u64,
    completed: u64,
    nonzero: u64,
    running: bool,
    failed: bool,
}
struct NativeAudio { host: &'static BootstrapHost, output: RefCell<Output> }
static AUDIO: AtomicPtr<NativeAudio> = AtomicPtr::new(core::ptr::null_mut());
pub(crate) fn install(host: &'static BootstrapHost, (driver, runtime): Device) {
    runtime.transfer(crate::audio_session::worker_home().expect("audio worker home")).expect("audio MMIO handoff");
    let audio = Box::leak(Box::new(NativeAudio { host, output: RefCell::new(Output {
        driver, streams: playback_bus(), pending: None, submitted: 0, completed: 0,
        nonzero: 0, running: false, failed: false,
    }) }));
    assert!(AUDIO.compare_exchange(core::ptr::null_mut(), audio, Ordering::Release, Ordering::Relaxed).is_ok());
}

fn access<R>(f: impl FnOnce(&mut Output, u64, &BootstrapHost) -> R) -> Option<R> {
    if crate::arch::runtime::current_cpu_index()? != crate::audio_session::worker_home()? { return None; }
    let thread = crate::browser_guest::audio_worker()?;
    // SAFETY: bootstrap publishes a permanent owner. Only workers on the
    // advertised home may borrow its state, with local preemption masked.
    let audio = unsafe { AUDIO.load(Ordering::Acquire).as_ref() }?;
    crate::arch::runtime::with_local_interrupts_masked(|| {
        Some(f(&mut audio.output.borrow_mut(), thread.get(), audio.host))
    })
}
impl Output {
    fn service(&mut self) -> Result<(), aluminos_audio::Error> {
        if self.failed { return Err(aluminos_audio::Error::Device); }
        if !self.running { return Ok(()); }
        if self.pending.is_some() {
            let Some(done) = self.driver.poll_period()? else { return Ok(()) };
            if usize::from(done.frames) != FRAMES { return Err(aluminos_audio::Error::Device); }
            self.completed += u64::from(done.frames);
            self.streams.complete(self.pending.take().unwrap());
        }
        match self.streams.pump(crate::audio_session::OUTPUT_VOLUME.percent(), &mut self.driver) {
            Ok(Some(receipt)) => {
                self.submitted += FRAMES as u64;
                self.nonzero += receipt.nonzero_samples() as u64;
                self.pending = Some(receipt);
            }
            Ok(None) | Err(aluminos_audio::Error::Busy) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn stop_if_idle(&mut self, thread: u64) -> u32 {
        if self.streams.playing() || !self.running { return if self.failed { DEVICE } else { OK }; }
        if self.pending.is_some() {
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER discard worker={thread} pending=1 frames={}", self.submitted));
        }
        match self.driver.discard(100_000_000) {
            Ok(done) => {
                if let Some(done) = done { self.completed += u64::from(done.frames); }
                self.pending = None;
                self.running = false;
                crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER end frames={} completed={} nonzero={}", self.submitted, self.completed, self.nonzero));
            }
            Err(_) => self.failed = true,
        }
        if self.failed { DEVICE } else { OK }
    }
}

pub(crate) fn probe_engine_guard() {
    if AUDIO.load(Ordering::Acquire).is_null() { return; }
    assert_eq!(aluminos_virtio_audio_v1_open(), 0);
    crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER owner-guard engine=denied"));
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_home() -> i32 {
    if AUDIO.load(Ordering::Acquire).is_null() { -1 } else { crate::audio_session::worker_home().map_or(-1, |cpu| cpu as i32) }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_open() -> u64 {
    access(|out, thread, _| {
        if out.failed { return 0; }
        if out.streams.idle() {
            out.submitted = 0;
            out.completed = 0;
            out.nonzero = 0;
        }
        out.streams.open(thread).unwrap_or(0)
    }).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_set_level(token: u64, gain: u8, muted: bool) -> u32 {
    if gain > 100 { return INVALID; }
    access(|out, thread, _| out.streams.set_level(thread, token, gain, muted).map_or(DEVICE, |_| OK)).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_begin(token: u64) -> u32 {
    access(|out, thread, _| {
        if out.failed || out.streams.clock(thread, token).is_err() { return DEVICE; }
        if !out.running {
            if out.driver.begin().is_err() { out.failed = true; return DEVICE; }
            out.running = true;
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER begin worker={thread} rate=48000 channels=2"));
        }
        out.streams.begin(thread, token).map_or(DEVICE, |_| OK)
    }).unwrap_or(DEVICE)
}
/// # Safety
/// Caller lends one aligned stereo period through return. The ring copies the frames.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_virtio_audio_v1_submit(token: u64, samples: *const i16, count: usize) -> u32 {
    if samples.is_null() || !samples.is_aligned() || count != FRAMES * 2 { return INVALID; }
    access(|out, thread, _| {
        if out.failed || !out.streams.clock(thread, token).is_ok_and(|clock| clock.0) { return DEVICE; }
        // SAFETY: fixed-size native callback period authenticated above.
        let period = unsafe { &*samples.cast::<[[i16; 2]; FRAMES]>() };
        match out.streams.write(thread, token, period) {
            Ok(()) => OK, Err(aluminos_audio::Error::Busy) => BUSY, Err(_) => DEVICE,
        }
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_clock(token: u64) -> Clock {
    access(|out, thread, host| {
        out.streams.clock(thread, token).ok()?;
        if out.service().is_err() { out.failed = true; return None; }
        let (playing, played_frames, next_frame, writable) = out.streams.clock(thread, token).ok()?;
        Some(Clock { observed_ns:host.now_ns(), played_frames, next_frame, period_frames:FRAMES as u32,
            buffer_frames:5 * FRAMES as u32, writable:u32::from(writable), status:if playing { OK } else { BUSY } })
    }).flatten().unwrap_or(Clock { status:DEVICE, ..Default::default() })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_end(token:u64) -> u32 {
    access(|out, thread, _| {
        if out.streams.end(thread, token).is_err() { return DEVICE; }
        out.stop_if_idle(thread)
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_close(token:u64) -> u32 {
    access(|out, thread, _| {
        let Ok((_, _, frames, _)) = out.streams.clock(thread,token) else { return DEVICE };
        if out.streams.close(thread, token).is_err() { return DEVICE; }
        let result = out.stop_if_idle(thread);
        assert!(out.streams.clock(thread, token).is_err() && out.streams.next_token() > token);
        if frames > 0 {
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER close worker={thread} frames={} completed={}", out.submitted, out.completed));
        }
        crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER retired stale=denied tokens=nonreused"));
        result
    }).unwrap_or(DEVICE)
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
