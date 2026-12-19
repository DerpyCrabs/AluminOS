//! Virtio-snd owns one pending DMA period. Each source retains an independent
//! playback clock, and completed DMA releases contributions to that period.
use alloc::boxed::Box;
use core::{cell::RefCell, sync::atomic::{AtomicPtr, Ordering}};
use aluminos_acpi::host::Host;
use aluminos_audio::{Error, Playback, QueuedPlayback};
use crate::derpl_bridge::audio_mixer::{self, BUSY, DEVICE, INVALID, OK};
use crate::{acpi_host::BootstrapHost, native_hda::Clock, virtio_device::Backend};

const BUS: usize = 2;
const FRAMES: usize = 480;
const CHANNELS: usize = 8;
pub(crate) type Device = (Driver, alloc::sync::Arc<crate::acpi_host::RuntimeDevice>);
pub(crate) type Driver = aluminos_virtio::sound::Driver<Backend>;
struct Output {
    driver: Driver,
    pending: Option<u64>,
    submitted: u64,
    completed: u64,
    nonzero: u64,
    running: bool,
    failed: bool,
}
struct NativeAudio { host: &'static BootstrapHost, output: RefCell<Output> }
static AUDIO: AtomicPtr<NativeAudio> = AtomicPtr::new(core::ptr::null_mut());
pub(crate) fn install(host: &'static BootstrapHost, (driver, runtime): Device) {
    assert_eq!(audio_mixer::configure(BUS, CHANNELS, 2048, FRAMES), OK);
    runtime.transfer(crate::audio_session::worker_home().expect("audio worker home")).expect("audio MMIO handoff");
    let audio = Box::leak(Box::new(NativeAudio { host, output: RefCell::new(Output {
        driver, pending: None, submitted: 0, completed: 0,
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
    fn service(&mut self) -> Result<(), Error> {
        if self.failed { return Err(Error::Device); }
        if !self.running { return Ok(()); }
        if let Some(receipt) = self.pending {
            let Some(done) = self.driver.poll_period()? else { return Ok(()) };
            if usize::from(done.frames) != FRAMES { return Err(Error::Device); }
            if audio_mixer::complete_period(BUS, receipt) != OK { return Err(Error::Device); }
            self.pending = None;
            self.completed += u64::from(done.frames);
        }
        match crate::audio_session::pump::<FRAMES, _>(BUS, Error::Busy, Error::Device, |pcm| {
            self.driver.try_write_period(pcm)
        }) {
            Ok(Some(stage)) => {
                self.submitted += FRAMES as u64;
                self.nonzero += stage.nonzero_samples as u64;
                self.pending = Some(stage.receipt);
            }
            Ok(None) | Err(Error::Busy) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn stop_if_idle(&mut self, thread: u64) -> u32 {
        if audio_mixer::playing(BUS) || !self.running { return if self.failed { DEVICE } else { OK }; }
        if self.pending.is_some() {
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER discard worker={thread} pending=1 frames={}", self.submitted));
        }
        match self.driver.discard(100_000_000) {
            Ok(done) => {
                if let Some(done) = done { self.completed += u64::from(done.frames); }
                if let Some(receipt) = self.pending.take() {
                    if audio_mixer::discard_period(BUS, receipt) != OK { self.failed = true; }
                }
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
        if audio_mixer::bus_stats(BUS).idle {
            out.submitted = 0;
            out.completed = 0;
            out.nonzero = 0;
        }
        audio_mixer::open_channel(BUS, thread)
    }).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_set_level(token: u64, gain: u8, muted: bool) -> u32 {
    if gain > 100 { return INVALID; }
    access(|_, thread, _| audio_mixer::set_channel_level(BUS, thread, token, gain, muted)).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_begin(token: u64) -> u32 {
    access(|out, thread, _| {
        if out.failed || audio_mixer::clock(BUS, thread, token).status != OK { return DEVICE; }
        if !out.running {
            if out.driver.begin().is_err() { out.failed = true; return DEVICE; }
            out.running = true;
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER begin worker={thread} rate=48000 channels=2"));
        }
        audio_mixer::begin(BUS, thread, token)
    }).unwrap_or(DEVICE)
}
/// # Safety
/// Caller lends one aligned stereo period through return. The ring copies the frames.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_virtio_audio_v1_submit(token: u64, samples: *const i16, count: usize) -> u32 {
    if samples.is_null() || !samples.is_aligned() || count != FRAMES * 2 { return INVALID; }
    access(|out, thread, _| {
        if out.failed || !audio_mixer::clock(BUS, thread, token).playing { return DEVICE; }
        // SAFETY: fixed-size native callback period authenticated above.
        let period = unsafe { &*samples.cast::<[[i16; 2]; FRAMES]>() };
        audio_mixer::write_period(BUS, thread, token, period)
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_clock(token: u64) -> Clock {
    access(|out, thread, host| {
        if audio_mixer::clock(BUS, thread, token).status != OK { return None; }
        if out.service().is_err() { out.failed = true; return None; }
        let clock = audio_mixer::clock(BUS, thread, token);
        if clock.status != OK { return None; }
        Some(Clock {
            observed_ns: host.now_ns(), played_frames: clock.completed, next_frame: clock.submitted,
            period_frames: FRAMES as u32, buffer_frames: 5 * FRAMES as u32,
            writable: u32::from(clock.writable), status: if clock.playing { OK } else { BUSY },
        })
    }).flatten().unwrap_or(Clock { status:DEVICE, ..Default::default() })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_end(token:u64) -> u32 {
    access(|out, thread, _| {
        if audio_mixer::end(BUS, thread, token) != OK { return DEVICE; }
        out.stop_if_idle(thread)
    }).unwrap_or(DEVICE)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_virtio_audio_v1_close(token:u64) -> u32 {
    access(|out, thread, _| {
        let clock = audio_mixer::clock(BUS, thread, token);
        if clock.status != OK { return DEVICE; }
        if audio_mixer::close_channel(BUS, thread, token) != OK { return DEVICE; }
        let result = out.stop_if_idle(thread);
        assert!(audio_mixer::clock(BUS, thread, token).status != OK && audio_mixer::bus_stats(BUS).next_token > token);
        if clock.submitted > 0 {
            crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER close worker={thread} frames={} completed={}", out.submitted, out.completed));
        }
        crate::browser_guest::latency_record(format_args!("AUDIO-CONSUMER retired stale=denied tokens=nonreused"));
        result
    }).unwrap_or(DEVICE)
}
