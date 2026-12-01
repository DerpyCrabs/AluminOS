//! USB PCM streams share one hardware queue and one completion timeline.
use alloc::{boxed::Box, collections::VecDeque};
use aluminos_acpi::host::Host;
use aluminos_audio::{Error, mixer::{PeriodReceipt, PlaybackBus, playback_bus}};
use aluminos_scheduler::Thread;
use crate::{native_hda::{Admission, Clock}, usb_audio::Device};

const CHANNELS: usize = 8;
const FRAMES: usize = 480;
const DEPTH: usize = 3;
const OK: u32 = 0;
const BUSY: u32 = 1;
const DEVICE: u32 = 2;
const INVALID: u32 = 3;
static ADMISSION: spin::Once<Admission> = spin::Once::new();
type Streams = PlaybackBus<'static, CHANNELS, 2048, FRAMES>;
struct Output {
    streams: Streams,
    device: Option<Device>,
    running: bool,
    failed: bool,
    receipts: VecDeque<PeriodReceipt<CHANNELS>>,
    submitted: u64,
    completed: u64,
    completed_ns: Option<u64>,
    nonzero: u64,
}
static OUTPUT: spin::Once<crate::local_lock::LocalLock<Option<Box<Output>>>> = spin::Once::new();

pub(crate) fn install(admission: Admission) {
    assert!(ADMISSION.get().is_none());
    output_slot();
    ADMISSION.call_once(|| admission);
}

fn identity() -> Option<u64> {
    if crate::arch::runtime::current_cpu_index()? != crate::audio_session::worker_home()? || crate::native_operation::active() {
        return None;
    }
    (ADMISSION.get()?)().map(|id| id.get())
}

// USB control operations may suspend. Workers run on the same admitted CPU,
// take the service briefly, and never hold its publication lock across waits.
fn output_slot() -> &'static crate::local_lock::LocalLock<Option<Box<Output>>> {
    OUTPUT.call_once(|| {
        crate::local_lock::LocalLock::new(Some(Box::new(Output {
            streams: playback_bus(), device: None, running: false, failed: false,
            receipts: VecDeque::with_capacity(DEPTH), submitted: 0, completed: 0, completed_ns: None, nonzero: 0,
        })))
    })
}

fn with_output<R>(f: impl FnOnce(&mut Output) -> R) -> R {
    let state = output_slot();
    let mut output = loop {
        if let Some(output) = state.with(Option::take) { break output; }
        crate::smp_runtime::homes().current().expect("PCM worker home").yield_now();
    };
    let result = f(&mut output);
    state.with(|slot| *slot = Some(output));
    result
}

impl Output {
    fn open(&mut self, thread: u64) -> Option<u64> {
        if self.streams.idle() {
            if self.failed || self.device.as_ref().is_some_and(|d| d.prepare_wait().is_err()) {
                self.device = None;
            }
            if self.device.is_none() {
                let mut candidates = crate::usb_audio::list().into_iter()
                    .filter(|d| d.available && d.format.channels == 2 && d.format.sample_rate == 48000);
                let candidate = candidates.next()?;
                if candidates.next().is_some() { return None; }
                let mut device = crate::usb_audio::claim(crate::application_runtime::services()?.host, candidate.key).ok()?;
                device.set_queue_depth(DEPTH).ok()?;
                self.device = Some(device);
            }
            self.failed = false;
            self.submitted = 0;
            self.completed = 0;
            self.nonzero = 0;
        }
        if self.failed { return None; }
        self.streams.open(thread)
    }

    fn service(&mut self) -> Result<(), Error> {
        if self.failed { return Err(Error::Device); }
        if !self.running { return Ok(()); }
        let device = self.device.as_mut().ok_or(Error::Device)?;
        while !self.receipts.is_empty() {
            let Some((done, observed_ns)) = device.poll_timed_period()? else { break };
            if usize::from(done.frames) != FRAMES { return Err(Error::Device); }
            self.streams.complete(self.receipts.pop_front().unwrap());
            self.completed += FRAMES as u64;
            self.completed_ns = Some(observed_ns);
        }
        while self.receipts.len() < DEPTH {
            match self.streams.pump(crate::audio_session::OUTPUT_VOLUME.percent(), device) {
                Ok(Some(receipt)) => {
                    self.submitted += FRAMES as u64;
                    self.nonzero += receipt.nonzero_samples() as u64;
                    self.receipts.push_back(receipt);
                }
                Ok(None) | Err(Error::Busy) => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> u32 {
        if self.running && self.device.as_mut().is_none_or(|d| d.end(1_000_000_000).is_err()) {
            self.failed = true;
        }
        self.running = false;
        self.receipts.clear();
        let result = if self.failed { DEVICE } else { OK };
        if let Some(t) = self.device.as_ref().and_then(|d| d.timing().ok()) {
            if let (Some(first), Some(last)) = (t.first_submit_ns, t.last_complete_ns) {
                crate::application_runtime::record(format_args!("USB audio timing periods={} first_submit_ns={first} last_complete_ns={last} max_idle_ns={} underruns={} restarts={} first_restart_packets={} first_empty_packets={:?} clock=transfer",t.periods,t.max_idle_ns,t.underruns,t.restarts,t.first_restart_packets,t.first_empty_packets));
            }
        }
        if self.submitted > 0 {
            crate::application_runtime::record(format_args!("USB audio closed submitted={} completed={} nonzero={} result={result} clock=transfer",self.submitted,self.completed,self.nonzero));
        }
        if self.failed { self.device = None; }
        result
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_home() -> i32 {
    if ADMISSION.get().is_some() && crate::usb_audio::list().iter().any(|d| d.format.channels == 2 && d.format.sample_rate == 48000) {
        crate::audio_session::worker_home().map_or(-1, |cpu| cpu as i32)
    } else { -1 }
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_open() -> u64 {
    identity().and_then(|thread| with_output(|out| out.open(thread))).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_set_level(token: u64, gain: u8, muted: bool) -> u32 {
    if gain > 100 { return INVALID; }
    let Some(thread) = identity() else { return DEVICE };
    with_output(|out| out.streams.set_level(thread, token, gain, muted).map_or(DEVICE, |_| OK))
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_begin(token: u64) -> u32 {
    let Some(thread) = identity() else { return DEVICE };
    with_output(|out| {
        if out.failed || out.streams.clock(thread, token).is_err() { return DEVICE; }
        if !out.running {
            if out.device.as_mut().is_none_or(|d| d.begin(1_000_000_000).is_err()) {
                out.failed = true;
                return DEVICE;
            }
            out.completed_ns = None;
            out.running = true;
        }
        out.streams.begin(thread, token).map_or(DEVICE, |_| OK)
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_clock(token: u64) -> Clock {
    let invalid = || Clock { status: DEVICE, ..Default::default() };
    let Some(thread) = identity() else { return invalid() };
    let Some(services) = crate::application_runtime::services() else { return invalid() };
    with_output(|out| {
        if out.streams.clock(thread,token).is_err() { return invalid(); }
        if out.service().is_err() { out.failed = true; return invalid(); }
        let Ok((playing, played_frames, next_frame, writable)) = out.streams.clock(thread, token) else { return invalid() };
        // Only a transfer completion moves played_frames. Polling later must
        // not move the timestamp of that same position while sound is queued.
        let observed_ns = if played_frames > 0 && !out.receipts.is_empty() {
            out.completed_ns.unwrap_or_else(|| services.host.now_ns())
        } else { services.host.now_ns() };
        Clock { observed_ns, played_frames, next_frame, period_frames: FRAMES as u32,
            buffer_frames: ((DEPTH + 4) * FRAMES) as u32, writable: u32::from(writable), status: if playing { OK } else { BUSY } }
    })
}
/// # Safety
/// The authenticated source lends one aligned stereo period through return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn aluminos_usb_audio_v1_submit(token: u64, samples: *const i16, count: usize) -> u32 {
    if samples.is_null() || !samples.is_aligned() || count != FRAMES * 2 { return INVALID; }
    let Some(thread) = identity() else { return DEVICE };
    with_output(|out| {
        if out.failed || !out.streams.clock(thread, token).is_ok_and(|clock| clock.0) { return DEVICE; }
        // SAFETY: the source supplies a fixed period and write copies every accepted frame.
        let period = unsafe { &*samples.cast::<[[i16; 2]; FRAMES]>() };
        match out.streams.write(thread, token, period) {
            Ok(()) => OK, Err(Error::Busy) => BUSY, Err(_) => DEVICE,
        }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_end(token: u64) -> u32 {
    let Some(thread) = identity() else { return DEVICE };
    with_output(|out| {
        if out.streams.end(thread, token).is_err() { return DEVICE; }
        if out.running && !out.streams.playing() { out.stop() } else { OK }
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn aluminos_usb_audio_v1_close(token: u64) -> u32 {
    let Some(thread) = identity() else { return DEVICE };
    with_output(|out| {
        if out.streams.close(thread, token).is_err() { return DEVICE; }
        if !out.streams.playing() && out.running { out.stop() }
        else if out.failed { DEVICE } else { OK }
    })
}
