//! Win64 WASAPI (`mmdevapi.dll`) COM vtables and `winmm!waveOut*` audio bridge
//! over AluminOS's native kernel audio backends (`audio_session`, HDA, USB audio, Virtio-snd).
#![allow(non_snake_case)]

use crate::derpl_bridge::{self as wa, WaHeader, WaSnapshot, WaSpan};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use aluminos_scheduler::Thread;
use aluminos_win64::audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_ALREADY_INITIALIZED, AUDCLNT_E_BUFFER_OPERATION_PENDING,
    AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED, AUDCLNT_E_EVENTHANDLE_NOT_SET,
    AUDCLNT_E_INVALID_DEVICE_PERIOD, AUDCLNT_E_INVALID_SIZE, AUDCLNT_E_NOT_INITIALIZED,
    AUDCLNT_E_OUT_OF_ORDER, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_EXCLUSIVE,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ, CALLBACK_EVENT, CALLBACK_FUNCTION, CALLBACK_TYPEMASK,
    CLSID_MMDeviceEnumerator, DEFAULT_DEVICE_ID, DEFAULT_DEVICE_NAME, DEFAULT_DEVICE_PERIOD_HNS,
    DEVICE_STATE_ACTIVE, E_ACCESSDENIED, E_ALL, E_CAPTURE, E_INVALIDARG, E_NOINTERFACE, E_NOTFOUND,
    E_OUTOFMEMORY, E_POINTER, E_RENDER, IID_IAudioClient, IID_IAudioClient2, IID_IAudioClient3,
    IID_IAudioClock, IID_IAudioRenderClient, IID_IAudioSessionControl, IID_IAudioSessionControl2,
    IID_IAudioStreamVolume, IID_IMMDevice,
    IID_IMMDeviceCollection, IID_IMMDeviceEnumerator, IID_IMMEndpoint, IID_IPropertyStore,
    IID_ISimpleAudioVolume, IID_IUnknown, MAX_BUFFER_FRAMES, MIN_DEVICE_PERIOD_HNS,
    MMSYSERR_BADDEVICEID, MMSYSERR_INVALHANDLE, MMSYSERR_INVALPARAM, MMSYSERR_NOERROR,
    MMSYSERR_NOMEM, MMTIME, NATIVE_SAMPLE_RATE, PKEY_AUDIO_ENGINE_DEVICE_FORMAT, PKEY_DEVICE_DESC,
    PKEY_DEVICE_FRIENDLY_NAME, PKEY_DEVICE_INTERFACE_FRIENDLY_NAME, PROPERTYKEY, PROPVARIANT,
    PcmFormat, S_FALSE, S_OK, SampleEncoding, StreamingResampler, TIME_BYTES, TIME_MS,
    TIME_SAMPLES, VT_BLOB, VT_EMPTY, VT_LPWSTR, WAVE_FORMAT_EXTENSIBLE, WAVE_FORMAT_QUERY,
    WAVE_MAPPER, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEHDR, WAVEOUTCAPSA, WAVEOUTCAPSW,
    WAVERR_BADFORMAT, WAVERR_STILLPLAYING, WHDR_DONE, WHDR_INQUEUE, WHDR_PREPARED, WOM_CLOSE,
    WOM_DONE, WOM_OPEN, hns_to_frames,
};
use core::ffi::c_void;
use core::ptr;
use spin::Mutex;

use crate::arch::win64::{win64_fn, win64_fn_ty};
use crate::win64_extended::{callback, copy, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;

// ---------------------------------------------------------------------------
// Kernel worker thread FFI (same contract as win64_runtime.rs)
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn aluminos_libc_thread_create(
        stack: usize,
        entry: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn pthread_detach(thread: *mut c_void) -> i32;
}

const AUDIO_WORKER_STACK_BYTES: usize = 512 * 1024;
const USB_VIRTIO_PERIOD_FRAMES: usize = 480;
const PUMP_SLEEP_NS: u64 = 4_000_000; // 4 ms

// ---------------------------------------------------------------------------
// Global process-scoped audio hub
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComKind {
    Enumerator,
    DeviceCollection { count: u32 },
    Device,
    Endpoint,
    PropertyStore,
    AudioClient { stream_id: u64 },
    AudioRenderClient { stream_id: u64 },
    AudioClock { stream_id: u64 },
    SimpleAudioVolume { stream_id: u64 },
    AudioStreamVolume { stream_id: u64 },
    AudioSessionControl { stream_id: u64 },
}

struct ComEntry {
    ref_count: u32,
    guest_ptr: u64,
    kind: ComKind,
}

const READY: u32 = 1;
const RUNNING: u32 = 2;
const STOPPED: u32 = 3;
const RENDER_SLOTS: usize = 32;
const WAVE_SLOTS: usize = 16;
const MAX_HEADER_BYTES: usize = 4 * 1024 * 1024;

fn buffer_geometry(rate: u32, duration: i64, periodicity: i64) -> Result<(u32, u32), u32> {
    let default = hns_to_frames(DEFAULT_DEVICE_PERIOD_HNS, rate).max(64);
    let period = if periodicity > 0 {
        hns_to_frames(periodicity, rate).max(hns_to_frames(MIN_DEVICE_PERIOD_HNS, rate).max(32))
    } else {
        default
    };
    if period > MAX_BUFFER_FRAMES / 2 {
        return Err(AUDCLNT_E_INVALID_DEVICE_PERIOD);
    }
    let frames = if duration > 0 {
        hns_to_frames(duration, rate)
    } else {
        default * 4
    };
    Ok((
        period,
        frames.clamp((period * 2).max(default), MAX_BUFFER_FRAMES),
    ))
}

fn pcm_bytes(len: usize) -> Option<Vec<u8>> {
    let mut pcm = Vec::new();
    pcm.try_reserve_exact(len).ok()?;
    pcm.resize(len, 0);
    Some(pcm)
}

// Hardware receipts are in the sink's frame domain. Only the contribution of
// this client is withheld from its clock until the device completes a period.
#[derive(Default)]
struct Playback {
    receipts: VecDeque<(u64, u32)>,
    fences: usize,
    signaling: usize,
    last_ns: u64,
    fraction_ns: u64,
    rate: Rate,
}

impl Playback {
    fn in_flight(&self) -> u64 {
        self.receipts.iter().map(|&(_, n)| u64::from(n)).sum()
    }

    fn retire(&mut self, played: u64) -> usize {
        let mut frames = 0;
        while let Some(&(end, n)) = self.receipts.front() {
            if end > played {
                break;
            }
            self.receipts.pop_front();
            frames += n as usize;
        }
        frames
    }

    fn elapsed(&mut self, now: u64, rate: u32) -> u32 {
        let delta = now.saturating_sub(self.last_ns);
        self.last_ns = now;
        let ticks = u128::from(delta) * u128::from(rate) + u128::from(self.fraction_ns);
        self.fraction_ns = (ticks % 1_000_000_000) as u64;
        (ticks / 1_000_000_000).min(u128::from(u32::MAX)) as u32
    }
}

// One rational phase across periods and ring wraps. Decode/downmix at the
// input rate, then interpolate exactly one sink period. Never round a source
// request independently for each segment. Only commit the phase on submit.
#[derive(Clone, Copy, Default)]
struct Rate {
    phase: usize,
    previous: Option<[i16; 2]>,
}

impl Rate {
    fn demand(self, frames: usize, rate: u32) -> u32 {
        ((self.phase + frames * rate as usize) / NATIVE_SAMPLE_RATE as usize) as u32
    }

    fn mix(mut self, rate: u32, src: &[[i16; 2]], dst: &mut [[i32; 2]]) -> Self {
        let native = NATIVE_SAMPLE_RATE as usize;
        let mut phase = self.phase;
        for out in dst {
            // Anchor decimation at the first offered sample, even for a
            // final partial group smaller than one native frame.
            let position = phase + native.min(rate as usize);
            phase += rate as usize;
            let index = position / native;
            let Some(left) = (if index == 0 {
                self.previous.or_else(|| src.first().copied())
            } else {
                src.get(index - 1).copied()
            }) else {
                continue;
            };
            let right = src.get(index).copied().unwrap_or(left);
            let weight = (position % native) as i32;
            for ch in 0..2 {
                let a = i32::from(left[ch]);
                let b = i32::from(right[ch]);
                out[ch] += (a * (native as i32 - weight) + b * weight) / native as i32;
            }
        }
        self.phase = phase % native;
        self.previous = if src.len() == phase / native {
            src.last().copied()
        } else {
            None
        };
        self
    }
}

fn decode(format: PcmFormat, bytes: &[u8], gain: [f32; 2], dst: &mut Vec<[i16; 2]>) {
    // The personality's equal-rate path performs just PCM decoding and downmix.
    let decode_only = PcmFormat {
        sample_rate: NATIVE_SAMPLE_RATE,
        ..format
    };
    StreamingResampler::new().convert_and_resample(decode_only, bytes, gain, dst);
}

struct WasapiStreamEntry {
    ref_count: u32,
    slot: usize,
    epoch: u64,
    owner_pid: u32,
    format: PcmFormat,
    stream_flags: u32,
    period: u32,
    event_handle: u64,
    next_event_ns: u64,
    master_volume: f32,
    channel_volumes: [f32; 8],
    muted: bool,
    guest_buf_ptr: u64,
    pcm: Vec<u8>,
    // Original opaque grant across the two COM calls. Only DerpL admits,
    // validates and consumes leases, including zero-length reservations.
    grant: Option<(u64, WaSpan)>,
    baseline: u64,
    playback: Playback,
}

impl WasapiStreamEntry {
    fn new(slot: usize, epoch: u64) -> Self {
        Self {
            ref_count: 0,
            slot,
            epoch,
            owner_pid: rt::pid(),
            format: PcmFormat::native_stereo_i16(),
            stream_flags: 0,
            period: 0,
            event_handle: 0,
            next_event_ns: 0,
            master_volume: 1.0,
            channel_volumes: [1.0; 8],
            muted: false,
            guest_buf_ptr: 0,
            pcm: Vec::new(),
            grant: None,
            baseline: 0,
            playback: Playback::default(),
        }
    }

    fn state(&self) -> Result<WaSnapshot, u32> {
        let s = wa::wa_state(self.slot, self.epoch);
        if s.status != S_OK {
            Err(s.status)
        } else if s.phase == 0 {
            Err(AUDCLNT_E_NOT_INITIALIZED)
        } else {
            Ok(s)
        }
    }

    fn running(&self) -> bool {
        self.state().is_ok_and(|s| s.phase == RUNNING)
    }

    fn close_derpl(&mut self) {
        if self.running() {
            wa::wa_stop(self.slot, self.epoch);
        }
        if let Some((_, span)) = self.grant.take() {
            wa::wa_release_buffer(self.slot, self.epoch, span.ticket, 0);
        }
        wa::wa_close(self.slot, self.epoch);
    }

    fn reset(&mut self) -> u32 {
        let s = match self.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        // COM permits Reset before the first Start. Make that stop explicit
        // without exposing a running stream to the pump or signaling an event.
        if s.phase == READY {
            if s.outstanding {
                return AUDCLNT_E_BUFFER_OPERATION_PENDING;
            }
            let rc = wa::wa_start(self.slot, self.epoch);
            if rc != S_OK {
                return rc;
            }
            let rc = wa::wa_stop(self.slot, self.epoch);
            if rc != S_OK {
                return rc;
            }
        }
        let rc = wa::wa_reset(self.slot, self.epoch);
        if rc == S_OK {
            self.baseline = s.frames_played;
            self.playback = Playback::default();
        }
        rc
    }

    fn reserve(&mut self, owner: u64, frames: u32) -> u32 {
        let span = wa::wa_get_buffer(self.slot, self.epoch, frames);
        if span.status == S_OK {
            self.grant = Some((owner, span));
        }
        span.status
    }

    fn publish(&mut self, owner: u64, written: u32, flags: u32) -> u32 {
        let Some((writer, span)) = self.grant else {
            return AUDCLNT_E_OUT_OF_ORDER;
        };
        if writer != owner {
            return AUDCLNT_E_OUT_OF_ORDER;
        }
        if written > span.first + span.second {
            return wa::wa_release_buffer(self.slot, self.epoch, span.ticket, written);
        }
        let bpf = self.format.bytes_per_frame();
        let first = written.min(span.first);
        let mut ptr = self.guest_buf_ptr;
        for (offset, frames) in [(span.offset, first), (0, written - first)] {
            if frames == 0 {
                continue;
            }
            let start = offset as usize * bpf;
            let len = frames as usize * bpf;
            let Some(dst) = self.pcm.get_mut(start..start + len) else {
                return AUDCLNT_E_INVALID_SIZE;
            };
            if flags & AUDCLNT_BUFFERFLAGS_SILENT != 0 || self.muted {
                dst.fill(if self.format.encoding == SampleEncoding::U8 {
                    128
                } else {
                    0
                });
            } else if !read_bytes(ptr, dst) {
                return E_POINTER;
            }
            ptr = ptr.wrapping_add(len as u64);
        }
        let rc = wa::wa_release_buffer(self.slot, self.epoch, span.ticket, written);
        if rc == S_OK {
            self.grant = None;
        }
        rc
    }

    fn decode_span(&self, span: WaSpan, dst: &mut Vec<[i16; 2]>) {
        let bpf = self.format.bytes_per_frame();
        let right = usize::from(self.format.channels > 1);
        let gain = [
            self.master_volume * self.channel_volumes[0],
            self.master_volume * self.channel_volumes[right],
        ];
        for (offset, frames) in [(span.offset, span.first), (0, span.second)] {
            let start = offset as usize * bpf;
            decode(
                self.format,
                &self.pcm[start..start + frames as usize * bpf],
                gain,
                dst,
            );
        }
    }

    fn set_master_volume(&mut self, level: f32) -> Result<(), u32> {
        if !(0.0..=1.0).contains(&level) {
            return Err(E_INVALIDARG);
        }
        self.master_volume = level;
        Ok(())
    }

    fn set_channel_volume(&mut self, channel: u32, level: f32) -> Result<(), u32> {
        if channel >= u32::from(self.format.channels) || !(0.0..=1.0).contains(&level) {
            return Err(E_INVALIDARG);
        }
        self.channel_volumes[channel as usize] = level;
        Ok(())
    }
}

struct WavePayload {
    ticket: u64,
    bytes: Vec<u8>,
    offset: usize,
}

struct WaveStream {
    slot: usize,
    epoch: u64,
    pid: u32,
    format: PcmFormat,
    callback: u64,
    instance: u64,
    callback_flags: u32,
    paused: bool,
    volume: u32,
    playback: Playback,
    payloads: VecDeque<WavePayload>,
    position: u64,
    callbacks: VecDeque<u64>,
    // Header and guest thread currently executing a callback (zero key for WOM_OPEN).
    delivery: Option<(u64, u64)>,
}

impl WaveStream {
    fn decode_prefix(&self, frames: usize, dst: &mut Vec<[i16; 2]>) {
        let gain = [
            f32::from(self.volume as u16) / 65535.0,
            f32::from((self.volume >> 16) as u16) / 65535.0,
        ];
        let bpf = self.format.bytes_per_frame();
        let mut skip = self.playback.in_flight() as usize * bpf;
        for payload in &self.payloads {
            let bytes = &payload.bytes[payload.offset..];
            if skip >= bytes.len() {
                skip -= bytes.len();
                continue;
            }
            let n = (bytes.len() - skip).min((frames - dst.len()) * bpf);
            decode(self.format, &bytes[skip..skip + n], gain, dst);
            skip = 0;
            if dst.len() == frames {
                break;
            }
        }
    }

    fn retire(&mut self, mut frames: usize) {
        let bpf = self.format.bytes_per_frame();
        while let Some(front) = self.payloads.front_mut() {
            let consumed = frames.min((front.bytes.len() - front.offset) / bpf);
            front.offset += consumed * bpf;
            frames -= consumed;
            self.position = self.position.saturating_add(consumed as u64);
            if front.offset < front.bytes.len() {
                break;
            }
            if wa::wa_wave_complete(self.slot, self.epoch, front.ticket) != MMSYSERR_NOERROR {
                break;
            }
            self.payloads.pop_front();
            self.take_done();
        }
    }

    fn take_done(&mut self) {
        loop {
            let done = wa::wa_wave_take_done(self.slot, self.epoch);
            if done.status != MMSYSERR_NOERROR || done.key == 0 {
                break;
            }
            if !set_header_flags(self.pid, done) {
                continue;
            }
            if self.callback != 0
                && matches!(
                    self.callback_flags & CALLBACK_TYPEMASK,
                    CALLBACK_FUNCTION | CALLBACK_EVENT
                )
            {
                self.callbacks.push_back(done.key);
            }
        }
    }

    fn get_position(&self, requested: u32) -> MMTIME {
        let (kind, value) = match requested {
            TIME_SAMPLES => (TIME_SAMPLES, self.position),
            TIME_MS => (
                TIME_MS,
                self.position.saturating_mul(1000) / u64::from(self.format.sample_rate),
            ),
            _ => (
                TIME_BYTES,
                self.position
                    .saturating_mul(u64::from(self.format.block_align)),
            ),
        };
        let mut time = MMTIME {
            wType: kind,
            ..MMTIME::default()
        };
        time.u[..4].copy_from_slice(&(value.min(u64::from(u32::MAX)) as u32).to_le_bytes());
        time
    }
}

struct AudioHub {
    next_com_id: u64,
    epoch: u64,
    com_objects: BTreeMap<u64, ComEntry>,
    wasapi_streams: BTreeMap<u64, WasapiStreamEntry>,
    waveout_streams: BTreeMap<u64, WaveStream>,
    worker_running: bool,
    starting: bool,
    resetting: bool,
    deliveries: usize,
}

impl AudioHub {
    const fn new() -> Self {
        Self {
            next_com_id: 1,
            epoch: 0,
            com_objects: BTreeMap::new(),
            wasapi_streams: BTreeMap::new(),
            waveout_streams: BTreeMap::new(),
            worker_running: false,
            starting: false,
            resetting: false,
            deliveries: 0,
        }
    }

    fn alloc_com_id(&mut self) -> u64 {
        let id = self.next_com_id;
        self.next_com_id = id.wrapping_add(1).max(1);
        id
    }

    fn open(&mut self, count: usize, open: fn(usize, u64) -> u32) -> Option<(usize, u64)> {
        if self.resetting {
            return None;
        }
        self.epoch = self.epoch.checked_add(1)?;
        let slot = (0..count).find(|&i| open(i, self.epoch) == 0)?;
        Some((slot, self.epoch))
    }

    fn has_active_streams(&self) -> bool {
        self.wasapi_streams
            .values()
            .any(|s| s.running() || !s.playback.receipts.is_empty())
            || self
                .waveout_streams
                .values()
                .any(|s| (!s.paused && !s.payloads.is_empty()) || !s.playback.receipts.is_empty())
    }
}

static HUB: Mutex<AudioHub> = Mutex::new(AudioHub::new());

// ---------------------------------------------------------------------------
// Hardware audio backend pump worker (runs on audio_session::worker_home())
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeBackendKind {
    Hda,
    Usb,
    Virtio,
}

struct ActiveNativeSink {
    kind: NativeBackendKind,
    token: u64,
    period_frames: usize,
}

impl ActiveNativeSink {
    fn try_open() -> Option<Self> {
        let candidates = [
            (
                NativeBackendKind::Hda,
                crate::native_hda::aluminos_hda_v1_home(),
                crate::hda_device::PERIOD_FRAMES as usize,
            ),
            (
                NativeBackendKind::Usb,
                crate::native_usb_audio::aluminos_usb_audio_v1_home(),
                USB_VIRTIO_PERIOD_FRAMES,
            ),
            (
                NativeBackendKind::Virtio,
                crate::native_virtio_audio::aluminos_virtio_audio_v1_home(),
                USB_VIRTIO_PERIOD_FRAMES,
            ),
        ];
        for (kind, home, period_frames) in candidates {
            if home < 0 {
                continue;
            }
            let token = match kind {
                NativeBackendKind::Hda => crate::native_hda::aluminos_hda_v1_open(),
                NativeBackendKind::Usb => crate::native_usb_audio::aluminos_usb_audio_v1_open(),
                NativeBackendKind::Virtio => {
                    crate::native_virtio_audio::aluminos_virtio_audio_v1_open()
                }
            };
            if token == 0 {
                continue;
            }
            let status = match kind {
                NativeBackendKind::Hda => crate::native_hda::aluminos_hda_v1_begin(token),
                NativeBackendKind::Usb => {
                    crate::native_usb_audio::aluminos_usb_audio_v1_begin(token)
                }
                NativeBackendKind::Virtio => {
                    crate::native_virtio_audio::aluminos_virtio_audio_v1_begin(token)
                }
            };
            if status != 0 {
                match kind {
                    NativeBackendKind::Hda => {
                        let _ = crate::native_hda::aluminos_hda_v1_close(token);
                    }
                    NativeBackendKind::Usb => {
                        let _ = crate::native_usb_audio::aluminos_usb_audio_v1_close(token);
                    }
                    NativeBackendKind::Virtio => {
                        let _ = crate::native_virtio_audio::aluminos_virtio_audio_v1_close(token);
                    }
                }
                continue;
            }
            return Some(Self {
                kind,
                token,
                period_frames,
            });
        }
        None
    }

    fn clock(&self) -> crate::native_hda::Clock {
        match self.kind {
            NativeBackendKind::Hda => crate::native_hda::aluminos_hda_v1_clock(self.token),
            NativeBackendKind::Usb => {
                crate::native_usb_audio::aluminos_usb_audio_v1_clock(self.token)
            }
            NativeBackendKind::Virtio => {
                crate::native_virtio_audio::aluminos_virtio_audio_v1_clock(self.token)
            }
        }
    }

    fn submit(&self, samples: &[i16]) -> u32 {
        debug_assert_eq!(samples.len(), self.period_frames * 2);
        // SAFETY: `samples` is an aligned slice of length `period_frames * 2` lent only for this call.
        unsafe {
            match self.kind {
                NativeBackendKind::Hda => crate::native_hda::aluminos_hda_v1_submit(
                    self.token,
                    samples.as_ptr(),
                    samples.len(),
                ),
                NativeBackendKind::Usb => crate::native_usb_audio::aluminos_usb_audio_v1_submit(
                    self.token,
                    samples.as_ptr(),
                    samples.len(),
                ),
                NativeBackendKind::Virtio => {
                    crate::native_virtio_audio::aluminos_virtio_audio_v1_submit(
                        self.token,
                        samples.as_ptr(),
                        samples.len(),
                    )
                }
            }
        }
    }

    fn close(self) {
        match self.kind {
            NativeBackendKind::Hda => {
                let _ = crate::native_hda::aluminos_hda_v1_end(self.token);
                let _ = crate::native_hda::aluminos_hda_v1_close(self.token);
            }
            NativeBackendKind::Usb => {
                let _ = crate::native_usb_audio::aluminos_usb_audio_v1_end(self.token);
                let _ = crate::native_usb_audio::aluminos_usb_audio_v1_close(self.token);
            }
            NativeBackendKind::Virtio => {
                let _ = crate::native_virtio_audio::aluminos_virtio_audio_v1_end(self.token);
                let _ = crate::native_virtio_audio::aluminos_virtio_audio_v1_close(self.token);
            }
        }
    }
}

fn set_header_flags(pid: u32, result: WaHeader) -> bool {
    if result.status != MMSYSERR_NOERROR
        || !rt::is_overlapped_writable(pid, result.key, size_of::<WAVEHDR>())
    {
        return false;
    }
    let field = result.key + core::mem::offset_of!(WAVEHDR, dwFlags) as u64;
    let Some(flags) = get::<u32>(field) else {
        return false;
    };
    let mask = WHDR_PREPARED | WHDR_INQUEUE | WHDR_DONE;
    put(field, (flags & !mask) | (result.flags & mask))
}

#[derive(Default)]
struct Mixer {
    accum: Vec<[i32; 2]>,
    pcm: Vec<i16>,
    decoded: Vec<[i16; 2]>,
    render: Vec<(u64, WaSpan, u32, Rate)>,
    wave: Vec<(u64, u32, Rate)>,
}

impl Mixer {
    // All three submit implementations synchronously copy one period into
    // PlaybackBus. Keep HUB from reservation through that nonblocking copy
    // and finish, so stop/reset cannot leave a stale mixed period behind.
    fn submit(
        &mut self,
        hub: &mut AudioHub,
        frames: usize,
        end: u64,
        submit: impl FnOnce(&[i16]) -> u32,
    ) -> u32 {
        self.accum.resize(frames, [0; 2]);
        self.accum.fill([0; 2]);
        for (&id, s) in &hub.wasapi_streams {
            if !s.running() || s.playback.fences != 0 {
                continue;
            }
            let rate = s.format.sample_rate;
            let demand = s.playback.rate.demand(frames, rate);
            let span = wa::wa_begin_read(s.slot, s.epoch, demand);
            if span.status != S_OK {
                continue;
            }
            self.decoded.clear();
            s.decode_span(span, &mut self.decoded);
            let next = s.playback.rate.mix(rate, &self.decoded, &mut self.accum);
            self.render.push((id, span, demand, next));
        }
        for (&id, s) in &hub.waveout_streams {
            if s.paused || s.payloads.is_empty() || s.playback.fences != 0 {
                continue;
            }
            let rate = s.format.sample_rate;
            let demand = s.playback.rate.demand(frames, rate);
            self.decoded.clear();
            s.decode_prefix(demand as usize, &mut self.decoded);
            if self.decoded.is_empty() {
                continue;
            }
            let next = s.playback.rate.mix(rate, &self.decoded, &mut self.accum);
            self.wave.push((id, self.decoded.len() as u32, next));
        }
        if self.render.is_empty() && self.wave.is_empty() {
            return 1;
        }
        self.pcm.clear();
        self.pcm.extend(
            self.accum
                .as_flattened()
                .iter()
                .map(|&x| x.clamp(i16::MIN as i32, i16::MAX as i32) as i16),
        );
        let status = submit(&self.pcm);
        for (id, span, demand, next) in self.render.drain(..) {
            let Some(s) = hub.wasapi_streams.get_mut(&id) else {
                continue;
            };
            let accepted = if status == 0 { demand } else { 0 };
            if wa::wa_finish_read(s.slot, s.epoch, span.ticket, accepted) == S_OK && status == 0 {
                s.playback.rate = next;
                if span.first + span.second != 0 {
                    s.playback
                        .receipts
                        .push_back((end, span.first + span.second));
                }
            }
        }
        for (id, count, next) in self.wave.drain(..) {
            if status == 0
                && let Some(s) = hub.waveout_streams.get_mut(&id)
            {
                s.playback.rate = next;
                s.playback.receipts.push_back((end, count));
            }
        }
        status
    }
}

impl AudioHub {
    fn complete_periods(&mut self, played: u64) {
        for s in self.wasapi_streams.values_mut() {
            s.playback.retire(played);
        }
        for s in self.waveout_streams.values_mut() {
            let frames = s.playback.retire(played);
            if !s.paused {
                s.retire(frames);
            }
        }
    }

    fn pace_without_hardware(&mut self, now: u64) {
        for s in self.wasapi_streams.values_mut() {
            if !s.running() || s.playback.fences != 0 {
                continue;
            }
            let demand = s.playback.elapsed(now, s.format.sample_rate);
            if demand == 0 {
                continue;
            }
            let span = wa::wa_begin_read(s.slot, s.epoch, demand);
            if span.status == S_OK {
                wa::wa_finish_read(s.slot, s.epoch, span.ticket, demand);
            }
        }
        for s in self.waveout_streams.values_mut() {
            if s.paused || s.payloads.is_empty() || s.playback.fences != 0 {
                continue;
            }
            let demand = s.playback.elapsed(now, s.format.sample_rate);
            s.retire(demand as usize);
        }
    }

    fn update_events(&mut self, now: u64, events: &mut Vec<(u64, u32, u64)>) {
        for (&id, s) in &mut self.wasapi_streams {
            if s.playback.fences != 0 || s.event_handle == 0 || now < s.next_event_ns {
                continue;
            }
            let Ok(snapshot) = s.state() else { continue };
            if snapshot.phase == RUNNING
                && snapshot.padding < snapshot.capacity.saturating_sub(s.period / 2)
            {
                s.playback.signaling += 1;
                events.push((id, s.owner_pid, s.event_handle));
                let period_ns =
                    u64::from(s.period) * 1_000_000_000 / u64::from(s.format.sample_rate);
                let lag = now.saturating_sub(s.next_event_ns);
                s.next_event_ns = now.saturating_add(period_ns - lag % period_ns);
            }
        }
    }
}

fn yield_audio() {
    if let Ok(home) = crate::browser_smp::homes().current() {
        home.yield_now();
    } else {
        core::hint::spin_loop();
    }
}

// Stop mixing this client, then drain only its accepted periods. No lock is
// held while waiting for the audio owner to service the hardware clock.
fn fence(
    mut hub: spin::MutexGuard<'static, AudioHub>,
    id: u64,
    wave: bool,
) -> spin::MutexGuard<'static, AudioHub> {
    let mut waiting = false;
    loop {
        let playback = if wave {
            hub.waveout_streams.get_mut(&id).map(|s| &mut s.playback)
        } else {
            hub.wasapi_streams.get_mut(&id).map(|s| &mut s.playback)
        };
        let Some(p) = playback else { return hub };
        if p.receipts.is_empty() && p.signaling == 0 {
            if waiting {
                p.fences = p.fences.saturating_sub(1);
            }
            return hub;
        }
        if !waiting {
            p.fences += 1;
            waiting = true;
        }
        drop(hub);
        yield_audio();
        hub = HUB.lock();
    }
}

unsafe extern "C" fn audio_pump_worker(_arg: *mut c_void) -> *mut c_void {
    let wait_tok = aluminos_scheduler::WaitToken::new().ok();
    let mut sink: Option<ActiveNativeSink> = None;
    let mut mixer = Mixer::default();
    let mut events = Vec::new();
    let mut idle_ticks = 0;
    let mut refill_ticks = 0;
    let mut faulted = false;
    let mut last_played = 0;
    let mut last_progress = rt::now_ns();
    let mut fallback_origin = None;
    loop {
        let mut hub = HUB.lock();
        let active = hub.has_active_streams();
        if active {
            idle_ticks = 0;
        } else {
            idle_ticks += 1;
        }
        if hub.resetting || idle_ticks >= 250 {
            drop(hub);
            if let Some(old) = sink.take() {
                old.close();
            }
            hub = HUB.lock();
            if hub.resetting || !hub.has_active_streams() {
                hub.worker_running = false;
                return ptr::null_mut();
            }
            // A start raced sink close. Retain ownership and reopen.
            idle_ticks = 0;
            last_played = 0;
        }
        drop(hub);
        if active && sink.is_none() && !faulted {
            sink = ActiveNativeSink::try_open();
            last_progress = rt::now_ns();
        }
        if let Some(hw) = sink.as_ref() {
            let clk = hw.clock();
            let now = rt::now_ns();
            let mut hub = HUB.lock();
            if hub.resetting {
                continue;
            }
            if clk.status == 0 {
                hub.complete_periods(clk.played_frames);
                if clk.played_frames != last_played || clk.played_frames == clk.next_frame {
                    last_progress = now;
                    last_played = clk.played_frames;
                }
            }
            faulted = clk.status == 2 || now.saturating_sub(last_progress) > 1_000_000_000;
            // Keep at most two periods ahead. No speculative consumption
            // while the backend is busy, even if the client is still running.
            if !faulted
                && active
                && clk.writable != 0
                && clk.next_frame.saturating_sub(clk.played_frames) < 2 * hw.period_frames as u64
            {
                // Give short WASAPI writes a chance to coalesce behind the
                // previous period without ever dequeuing speculative PCM.
                let short = clk.next_frame > clk.played_frames
                    && hw.period_frames > USB_VIRTIO_PERIOD_FRAMES
                    && hub.wasapi_streams.values().any(|s| {
                        s.state().is_ok_and(|state| {
                            state.phase == RUNNING
                                && state.padding < state.capacity
                                && state.padding
                                    < s.playback
                                        .rate
                                        .demand(hw.period_frames, s.format.sample_rate)
                        })
                    });
                if short && refill_ticks < 2 {
                    refill_ticks += 1;
                } else {
                    refill_ticks = 0;
                    let end = clk.next_frame.saturating_add(hw.period_frames as u64);
                    faulted =
                        mixer.submit(&mut hub, hw.period_frames, end, |pcm| hw.submit(pcm)) >= 2;
                }
            }
            if faulted {
                drop(hub);
                if let Some(old) = sink.take() {
                    old.close();
                }
                // Pace any already accepted tail on the fallback clock.
                fallback_origin = Some(rt::now_ns());
            }
        } else if active {
            let now = rt::now_ns();
            let mut hub = HUB.lock();
            if hub.resetting {
                continue;
            }
            if let Some(origin) = fallback_origin {
                let elapsed = now.saturating_sub(origin);
                hub.complete_periods(last_played.saturating_add(
                    elapsed.saturating_mul(u64::from(NATIVE_SAMPLE_RATE)) / 1_000_000_000,
                ));
                for s in hub.wasapi_streams.values_mut() {
                    s.playback.last_ns = now;
                }
                for s in hub.waveout_streams.values_mut() {
                    s.playback.last_ns = now;
                }
                if hub
                    .wasapi_streams
                    .values()
                    .all(|s| s.playback.receipts.is_empty())
                    && hub
                        .waveout_streams
                        .values()
                        .all(|s| s.playback.receipts.is_empty())
                {
                    fallback_origin = None;
                }
            } else {
                hub.pace_without_hardware(now);
            }
        }
        let mut hub = HUB.lock();
        if hub.resetting {
            continue;
        }
        hub.update_events(rt::now_ns(), &mut events);
        drop(hub);
        for (id, owner_pid, event) in events.drain(..) {
            let _ = rt::set_event_for_pid(owner_pid, event);
            if let Some(s) = HUB.lock().wasapi_streams.get_mut(&id) {
                s.playback.signaling -= 1;
            }
        }
        flush_pending_wave_callbacks(0);
        let deadline = rt::now_ns().saturating_add(PUMP_SLEEP_NS);
        if let (Some(tok), Ok(home)) = (&wait_tok, crate::browser_smp::homes().current()) {
            let _ = home.wait(tok, Some(deadline), &mut || true);
        } else {
            yield_audio();
        }
    }
}

// Return with HUB held so admission and idle retirement cannot pass each
// other. A failed spawn never publishes a running stream or a queued header.
fn pump_hub() -> Option<spin::MutexGuard<'static, AudioHub>> {
    loop {
        let mut hub = HUB.lock();
        if hub.resetting {
            return None;
        }
        if hub.starting {
            drop(hub);
            yield_audio();
            continue;
        }
        if hub.worker_running {
            return Some(hub);
        }
        hub.starting = true;
        hub.worker_running = true;
        break;
    }
    let audio_home = crate::audio_session::worker_home();
    let mut pt = ptr::null_mut();
    let status = crate::browser_guest::with_win64_creation_home(audio_home, || {
        // SAFETY: spawns a detached kernel audio pump worker pinned to `audio_session::worker_home()`.
        unsafe {
            let rc = aluminos_libc_thread_create(
                AUDIO_WORKER_STACK_BYTES,
                audio_pump_worker,
                ptr::null_mut(),
                &mut pt,
            );
            if rc == 0 && !pt.is_null() {
                let _ = pthread_detach(pt);
            }
            rc
        }
    });
    let mut hub = HUB.lock();
    hub.starting = false;
    if status != 0 {
        hub.worker_running = false;
    }
    (hub.worker_running && !hub.resetting).then_some(hub)
}

// One dispatcher per handle. A reentrant call can enqueue more work but
// cannot overtake the current callback or close its handle.
fn flush_pending_wave_callbacks(teb: u64) {
    loop {
        let mut hub = HUB.lock();
        if hub.resetting {
            return;
        }
        let Some((&hwo, stream)) = hub.waveout_streams.iter_mut().find(|(_, s)| {
            s.delivery.is_none()
                && !s.callbacks.is_empty()
                && (teb != 0 || s.callback_flags & CALLBACK_TYPEMASK == CALLBACK_EVENT)
        }) else {
            return;
        };
        let Some(key) = stream.callbacks.pop_front() else {
            return;
        };
        stream.delivery = Some((key, teb));
        let (owner_pid, flags, cb, instance) =
            (stream.pid, stream.callback_flags, stream.callback, stream.instance);
        hub.deliveries += 1;
        drop(hub);
        deliver_wave_callback(owner_pid, teb, flags, cb, hwo, WOM_DONE, instance, key);
        let mut hub = HUB.lock();
        hub.deliveries -= 1;
        if let Some(stream) = hub.waveout_streams.get_mut(&hwo) {
            stream.delivery = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Guest memory & COM object helpers (zero unsafe; reuse win64_extended::put/get)
// ---------------------------------------------------------------------------

fn co_task_alloc_utf16(text: &str) -> u64 {
    let units: Vec<u16> = text.encode_utf16().chain(core::iter::once(0)).collect();
    let ptr = rt::alloc(units.len() * 2, false);
    if ptr != 0 {
        copy(ptr, &units);
    }
    ptr
}

// The asynchronous output validator covers the process heap and stacks.
// PCM and formats may also reside in read-only image or mapped-file pages.
fn readable(pid: u32, addr: u64, len: usize) -> bool {
    if rt::is_overlapped_writable(pid, addr, len) {
        return true;
    }
    let Some(end) = addr.checked_add(len as u64) else {
        return false;
    };
    if addr < 0x10000 {
        return false;
    }
    let mut at = addr;
    while at < end {
        let mut info = [0u64; 6];
        if rt::virtual_query(at, info.as_mut_ptr() as u64, size_of::<[u64; 6]>()) != 48 {
            return false;
        }
        let protection = info[4] >> 32;
        if info[4] as u32 != 0x1000 || protection & 0x101 != 0 || protection & 0xee == 0 {
            return false;
        }
        let next = info[0].saturating_add(info[3]);
        if next <= at {
            return false;
        }
        at = next;
    }
    true
}

fn read_pcm_format(p_format: u64) -> Result<PcmFormat, u32> {
    kernel(|_| {
        let pid = rt::pid();
        if !readable(pid, p_format, size_of::<WAVEFORMATEX>()) {
            return Err(E_POINTER);
        }
        let Some(wfx) = get::<WAVEFORMATEX>(p_format) else {
            return Err(E_POINTER);
        };
        let tag = { wfx.wFormatTag };
        let ext = if tag == WAVE_FORMAT_EXTENSIBLE {
            if !readable(pid, p_format, size_of::<WAVEFORMATEXTENSIBLE>()) {
                return Err(E_POINTER);
            }
            get::<WAVEFORMATEXTENSIBLE>(p_format)
        } else {
            None
        };
        PcmFormat::from_waveformatex(&wfx, ext.as_ref())
    })
}

fn create_com_object(vtable_addr: u64, kind: ComKind) -> Option<u64> {
    let obj_ptr = rt::alloc(16, true);
    if obj_ptr == 0 {
        return None;
    }
    let obj_id = {
        let mut hub = HUB.lock();
        let id = hub.alloc_com_id();
        if let ComKind::AudioClient { stream_id }
        | ComKind::AudioRenderClient { stream_id }
        | ComKind::AudioClock { stream_id }
        | ComKind::SimpleAudioVolume { stream_id }
        | ComKind::AudioStreamVolume { stream_id }
        | ComKind::AudioSessionControl { stream_id } = kind
        {
            let Some(stream) = hub.wasapi_streams.get_mut(&stream_id) else {
                drop(hub);
                rt::free(obj_ptr);
                return None;
            };
            stream.ref_count = stream.ref_count.saturating_add(1);
        }
        hub.com_objects.insert(
            id,
            ComEntry {
                ref_count: 1,
                guest_ptr: obj_ptr,
                kind,
            },
        );
        id
    };
    put(obj_ptr, vtable_addr);
    put(obj_ptr.wrapping_add(8), obj_id);
    Some(obj_ptr)
}

fn com_id_from_this(this: u64) -> Option<u64> {
    if this < 0x10000 || this.checked_add(16).is_none() {
        return None;
    }
    get::<u64>(this + 8)
}

fn com_stream_id(this: u64) -> Option<u64> {
    let id = com_id_from_this(this)?;
    let hub = HUB.lock();
    match hub.com_objects.get(&id)?.kind {
        ComKind::AudioClient { stream_id }
        | ComKind::AudioRenderClient { stream_id }
        | ComKind::AudioClock { stream_id }
        | ComKind::SimpleAudioVolume { stream_id }
        | ComKind::AudioStreamVolume { stream_id }
        | ComKind::AudioSessionControl { stream_id } => Some(stream_id),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// COM Vtable Implementations
// ---------------------------------------------------------------------------

win64_fn! {
fn com_query_interface(this: u64, riid: u64, ppv: u64) -> u32 {
    if ppv == 0 {
        return E_POINTER;
    }
    put(ppv, 0u64);
    let Some(iid) = get::<[u8; 16]>(riid) else {
        return E_POINTER;
    };
    let Some(obj_id) = com_id_from_this(this) else {
        return E_POINTER;
    };

    kernel(|_| {
        let mut need_endpoint = false;
        let matched = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.com_objects.get_mut(&obj_id) else {
                return E_NOINTERFACE;
            };
            let ok = iid == IID_IUnknown
                || match entry.kind {
                    ComKind::Enumerator => iid == IID_IMMDeviceEnumerator,
                    ComKind::DeviceCollection { .. } => iid == IID_IMMDeviceCollection,
                    ComKind::Device => {
                        if iid == IID_IMMEndpoint {
                            need_endpoint = true;
                            false
                        } else {
                            iid == IID_IMMDevice
                        }
                    }
                    ComKind::Endpoint => iid == IID_IMMEndpoint,
                    ComKind::PropertyStore => iid == IID_IPropertyStore,
                    ComKind::AudioClient { .. } => {
                        iid == IID_IAudioClient
                            || iid == IID_IAudioClient2
                            || iid == IID_IAudioClient3
                    }
                    ComKind::AudioRenderClient { .. } => iid == IID_IAudioRenderClient,
                    ComKind::AudioClock { .. } => iid == IID_IAudioClock,
                    ComKind::SimpleAudioVolume { .. } => iid == IID_ISimpleAudioVolume,
                    ComKind::AudioStreamVolume { .. } => iid == IID_IAudioStreamVolume,
                    ComKind::AudioSessionControl { .. } => {
                        iid == IID_IAudioSessionControl || iid == IID_IAudioSessionControl2
                    }
                };
            if ok {
                entry.ref_count = entry.ref_count.saturating_add(1);
            }
            ok
        };

        if matched {
            put(ppv, this);
            return S_OK;
        }
        if need_endpoint {
            let vtbl = core::ptr::addr_of!(ENDPOINT_VTABLE) as u64;
            if let Some(ep) = create_com_object(vtbl, ComKind::Endpoint) {
                put(ppv, ep);
                return S_OK;
            }
            return E_OUTOFMEMORY;
        }
        E_NOINTERFACE
    })
}

fn com_add_ref(this: u64) -> u32 {
    let Some(obj_id) = com_id_from_this(this) else {
        return 0;
    };
    kernel(|_| {
        let mut hub = HUB.lock();
        let Some(entry) = hub.com_objects.get_mut(&obj_id) else {
            return 0;
        };
        entry.ref_count = entry.ref_count.saturating_add(1);
        entry.ref_count
    })
}

fn com_release(this: u64) -> u32 {
    let Some(obj_id) = com_id_from_this(this) else {
        return 0;
    };
    kernel(|_| {
        let (remaining, free_obj, free_buf) = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.com_objects.get_mut(&obj_id) else {
                return 0;
            };
            entry.ref_count = entry.ref_count.saturating_sub(1);
            if entry.ref_count > 0 {
                return entry.ref_count;
            }
            let Some(removed) = hub.com_objects.remove(&obj_id) else {
                return 0;
            };
            let mut buf_to_free = 0u64;
            if let ComKind::AudioClient { stream_id }
            | ComKind::AudioRenderClient { stream_id }
            | ComKind::AudioClock { stream_id }
            | ComKind::SimpleAudioVolume { stream_id }
            | ComKind::AudioStreamVolume { stream_id }
            | ComKind::AudioSessionControl { stream_id } = removed.kind
            {
                let remove_stream = if let Some(stream) = hub.wasapi_streams.get_mut(&stream_id) {
                    stream.ref_count = stream.ref_count.saturating_sub(1);
                    stream.ref_count == 0
                } else {
                    false
                };
                if remove_stream {
                    hub = fence(hub, stream_id, false);
                    if hub
                        .wasapi_streams
                        .get(&stream_id)
                        .is_some_and(|s| s.ref_count == 0)
                        && let Some(mut stream) = hub.wasapi_streams.remove(&stream_id)
                    {
                        stream.close_derpl();
                        buf_to_free = stream.guest_buf_ptr;
                    }
                }
            }
            (0u32, removed.guest_ptr, buf_to_free)
        };
        if free_buf != 0 {
            rt::free(free_buf);
        }
        if free_obj != 0 {
            rt::free(free_obj);
        }
        remaining
    })
}

// --- IMMDeviceEnumerator ---

fn enum_audio_endpoints(_this: u64, data_flow: u32, state_mask: u32, pp_devices: u64) -> u32 {
    if pp_devices == 0 {
        return E_POINTER;
    }
    put(pp_devices, 0u64);
    if data_flow > E_ALL {
        return E_INVALIDARG;
    }
    let count = if (data_flow == E_RENDER || data_flow == E_ALL)
        && (state_mask & DEVICE_STATE_ACTIVE) != 0
    {
        1
    } else {
        0
    };
    kernel(|_| {
        let vtbl = core::ptr::addr_of!(DEVICE_COLLECTION_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::DeviceCollection { count }) {
            Some(ptr) => {
                put(pp_devices, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

fn get_default_audio_endpoint(_this: u64, data_flow: u32, role: u32, pp_endpoint: u64) -> u32 {
    if pp_endpoint == 0 {
        return E_POINTER;
    }
    put(pp_endpoint, 0u64);
    if data_flow > E_CAPTURE || role > 2 {
        return E_INVALIDARG;
    }
    if data_flow == E_CAPTURE {
        return E_NOTFOUND;
    }
    kernel(|_| {
        let vtbl = core::ptr::addr_of!(DEVICE_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::Device) {
            Some(ptr) => {
                put(pp_endpoint, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

fn get_device(_this: u64, pwstr_id: u64, pp_device: u64) -> u32 {
    if pp_device == 0 || pwstr_id == 0 {
        return E_POINTER;
    }
    put(pp_device, 0u64);
    kernel(|_| {
        let Some(id_str) = wide(pwstr_id) else {
            return E_INVALIDARG;
        };
        if !id_str.eq_ignore_ascii_case(DEFAULT_DEVICE_ID) {
            return E_NOTFOUND;
        }
        let vtbl = core::ptr::addr_of!(DEVICE_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::Device) {
            Some(ptr) => {
                put(pp_device, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

fn register_endpoint_notification_callback(_this: u64, p_client: u64) -> u32 {
    if p_client == 0 { E_POINTER } else { S_OK }
}

fn unregister_endpoint_notification_callback(_this: u64, p_client: u64) -> u32 {
    if p_client == 0 { E_POINTER } else { S_OK }
}

// --- IMMDeviceCollection ---

fn collection_get_count(this: u64, pc_devices: u64) -> u32 {
    if pc_devices == 0 {
        return E_POINTER;
    }
    let Some(obj_id) = com_id_from_this(this) else {
        return E_POINTER;
    };
    kernel(|_| {
        let count = match HUB.lock().com_objects.get(&obj_id).map(|e| e.kind) {
            Some(ComKind::DeviceCollection { count }) => count,
            _ => 0,
        };
        put(pc_devices, count);
        S_OK
    })
}

fn collection_item(this: u64, index: u32, pp_device: u64) -> u32 {
    if pp_device == 0 {
        return E_POINTER;
    }
    put(pp_device, 0u64);
    let Some(obj_id) = com_id_from_this(this) else {
        return E_POINTER;
    };
    kernel(|_| {
        let count = match HUB.lock().com_objects.get(&obj_id).map(|e| e.kind) {
            Some(ComKind::DeviceCollection { count }) => count,
            _ => 0,
        };
        if index >= count {
            return E_INVALIDARG;
        }
        let vtbl = core::ptr::addr_of!(DEVICE_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::Device) {
            Some(ptr) => {
                put(pp_device, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

// --- IMMDevice & IMMEndpoint ---

fn device_activate(
    _this: u64,
    riid: u64,
    _dw_cls_ctx: u32,
    _p_activation_params: u64,
    pp_interface: u64,
) -> u32 {
    if pp_interface == 0 {
        return E_POINTER;
    }
    put(pp_interface, 0u64);
    let Some(iid) = get::<[u8; 16]>(riid) else {
        return E_POINTER;
    };
    if iid != IID_IAudioClient && iid != IID_IAudioClient2 && iid != IID_IAudioClient3 {
        return E_NOINTERFACE;
    }
    kernel(|_| {
        let stream_id = {
            let mut hub = HUB.lock();
            let Some((slot, epoch)) = hub.open(RENDER_SLOTS, wa::wa_open) else {
                return E_OUTOFMEMORY;
            };
            hub.wasapi_streams
                .insert(epoch, WasapiStreamEntry::new(slot, epoch));
            epoch
        };
        let vtbl = core::ptr::addr_of!(AUDIO_CLIENT_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::AudioClient { stream_id }) {
            Some(ptr) => {
                put(pp_interface, ptr);
                S_OK
            }
            None => {
                if let Some(mut s) = HUB.lock().wasapi_streams.remove(&stream_id) {
                    s.close_derpl();
                }
                E_OUTOFMEMORY
            }
        }
    })
}

fn device_open_property_store(_this: u64, _stgm_access: u32, pp_properties: u64) -> u32 {
    if pp_properties == 0 {
        return E_POINTER;
    }
    put(pp_properties, 0u64);
    kernel(|_| {
        let vtbl = core::ptr::addr_of!(PROPERTY_STORE_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::PropertyStore) {
            Some(ptr) => {
                put(pp_properties, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

fn device_get_id(_this: u64, ppstr_id: u64) -> u32 {
    if ppstr_id == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let s = co_task_alloc_utf16(DEFAULT_DEVICE_ID);
        if s == 0 {
            put(ppstr_id, 0u64);
            return E_OUTOFMEMORY;
        }
        put(ppstr_id, s);
        S_OK
    })
}

fn device_get_state(_this: u64, pdw_state: u64) -> u32 {
    if pdw_state == 0 {
        return E_POINTER;
    }
    put(pdw_state, DEVICE_STATE_ACTIVE);
    S_OK
}

fn endpoint_get_data_flow(_this: u64, p_data_flow: u64) -> u32 {
    if p_data_flow == 0 {
        return E_POINTER;
    }
    put(p_data_flow, E_RENDER);
    S_OK
}

// --- IPropertyStore ---

fn propstore_get_count(_this: u64, c_props: u64) -> u32 {
    if c_props == 0 {
        return E_POINTER;
    }
    put(c_props, 4u32);
    S_OK
}

fn propstore_get_at(_this: u64, i_prop: u32, p_key: u64) -> u32 {
    if p_key == 0 {
        return E_POINTER;
    }
    let key = match i_prop {
        0 => PKEY_DEVICE_FRIENDLY_NAME,
        1 => PKEY_DEVICE_DESC,
        2 => PKEY_DEVICE_INTERFACE_FRIENDLY_NAME,
        3 => PKEY_AUDIO_ENGINE_DEVICE_FORMAT,
        _ => return E_INVALIDARG,
    };
    put(p_key, key);
    S_OK
}

fn propstore_get_value(_this: u64, key_ptr: u64, pv_ptr: u64) -> u32 {
    if key_ptr == 0 || pv_ptr == 0 {
        return E_POINTER;
    }
    let Some(key) = get::<PROPERTYKEY>(key_ptr) else {
        return E_POINTER;
    };
    kernel(|_| {
        if key == PKEY_DEVICE_FRIENDLY_NAME
            || key == PKEY_DEVICE_DESC
            || key == PKEY_DEVICE_INTERFACE_FRIENDLY_NAME
        {
            let wstr = co_task_alloc_utf16(DEFAULT_DEVICE_NAME);
            if wstr == 0 {
                return E_OUTOFMEMORY;
            }
            put(
                pv_ptr,
                PROPVARIANT {
                    vt: VT_LPWSTR,
                    val1: wstr,
                    ..Default::default()
                },
            );
            return S_OK;
        }
        if key == PKEY_AUDIO_ENGINE_DEVICE_FORMAT {
            let mix = WAVEFORMATEXTENSIBLE::mix_format_f32_48k_stereo();
            let size = core::mem::size_of::<WAVEFORMATEXTENSIBLE>();
            let blob = rt::alloc(size, false);
            if blob == 0 {
                return E_OUTOFMEMORY;
            }
            put(blob, mix);
            put(
                pv_ptr,
                PROPVARIANT {
                    vt: VT_BLOB,
                    val1: size as u64,
                    val2: blob,
                    ..Default::default()
                },
            );
            return S_OK;
        }
        put(
            pv_ptr,
            PROPVARIANT {
                vt: VT_EMPTY,
                ..Default::default()
            },
        );
        S_OK
    })
}

fn propstore_set_value(_this: u64, _key: u64, _pv: u64) -> u32 {
    E_ACCESSDENIED
}

fn propstore_commit(_this: u64) -> u32 {
    S_OK
}

// --- IAudioClient / IAudioClient2 / IAudioClient3 ---

fn audio_client_initialize(
    this: u64,
    share_mode: u32,
    stream_flags: u32,
    hns_buffer_duration: i64,
    hns_periodicity: i64,
    p_format: u64,
    _audio_session_guid: u64,
) -> u32 {
    let format = match read_pcm_format(p_format) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        {
            let hub = HUB.lock();
            let Some(s) = hub.wasapi_streams.get(&stream_id) else {
                return E_POINTER;
            };
            match s.state() {
                Ok(_) => return AUDCLNT_E_ALREADY_INITIALIZED,
                Err(AUDCLNT_E_NOT_INITIALIZED) => {}
                Err(hr) => return hr,
            }
        }
        if !matches!(
            share_mode,
            AUDCLNT_SHAREMODE_SHARED | AUDCLNT_SHAREMODE_EXCLUSIVE
        ) {
            return E_INVALIDARG;
        }
        let (period, buf_frames) =
            match buffer_geometry(format.sample_rate, hns_buffer_duration, hns_periodicity) {
                Ok(geometry) => geometry,
                Err(hr) => return hr,
            };
        let bytes = buf_frames as usize * format.bytes_per_frame();
        let Some(pcm) = pcm_bytes(bytes) else {
            return E_OUTOFMEMORY;
        };
        let guest_buf = rt::alloc(bytes.max(64), true);
        if guest_buf == 0 {
            return E_OUTOFMEMORY;
        }
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            drop(hub);
            rt::free(guest_buf);
            return E_POINTER;
        };
        let rc = wa::wa_initialize(entry.slot, entry.epoch, buf_frames);
        if rc != S_OK {
            drop(hub);
            rt::free(guest_buf);
            return rc;
        }
        entry.owner_pid = rt::pid();
        entry.guest_buf_ptr = guest_buf;
        entry.pcm = pcm;
        entry.format = format;
        entry.stream_flags = stream_flags;
        entry.period = period;
        drop(hub);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-wasapi-init rate={} ch={} align={} buf_frames={} flags={:#x}",
            format.sample_rate, format.channels, format.block_align, buf_frames, stream_flags
        ));
        S_OK
    })
}

fn audio_client_get_buffer_size(this: u64, p_num_buffer_frames: u64) -> u32 {
    if p_num_buffer_frames == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        let state = match entry.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        put(p_num_buffer_frames, state.capacity);
        S_OK
    })
}

fn audio_client_get_stream_latency(this: u64, phns_latency: u64) -> u32 {
    if phns_latency == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        if let Err(hr) = entry.state() {
            return hr;
        }
        put(phns_latency, DEFAULT_DEVICE_PERIOD_HNS);
        S_OK
    })
}

fn audio_client_get_current_padding(this: u64, p_num_padding_frames: u64) -> u32 {
    if p_num_padding_frames == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        let state = match entry.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        put(p_num_padding_frames, state.padding);
        S_OK
    })
}

fn audio_client_is_format_supported(
    _this: u64,
    share_mode: u32,
    p_format: u64,
    pp_closest_match: u64,
) -> u32 {
    if pp_closest_match != 0 {
        put(pp_closest_match, 0u64);
    }
    if p_format == 0 {
        return E_POINTER;
    }
    if share_mode != AUDCLNT_SHAREMODE_SHARED && pp_closest_match != 0 {
        return E_INVALIDARG;
    }
    match read_pcm_format(p_format) {
        Ok(_) => S_OK,
        Err(_) => {
            if share_mode == AUDCLNT_SHAREMODE_SHARED && pp_closest_match != 0 {
                kernel(|_| {
                    let mix = WAVEFORMATEXTENSIBLE::mix_format_f32_48k_stereo();
                    let ptr = rt::alloc(core::mem::size_of::<WAVEFORMATEXTENSIBLE>(), false);
                    if ptr == 0 {
                        return E_OUTOFMEMORY;
                    }
                    put(ptr, mix);
                    put(pp_closest_match, ptr);
                    S_FALSE
                })
            } else {
                AUDCLNT_E_UNSUPPORTED_FORMAT
            }
        }
    }
}

fn audio_client_get_mix_format(_this: u64, pp_device_format: u64) -> u32 {
    if pp_device_format == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let mix = WAVEFORMATEXTENSIBLE::mix_format_f32_48k_stereo();
        let ptr = rt::alloc(core::mem::size_of::<WAVEFORMATEXTENSIBLE>(), false);
        if ptr == 0 {
            put(pp_device_format, 0u64);
            return E_OUTOFMEMORY;
        }
        put(ptr, mix);
        put(pp_device_format, ptr);
        S_OK
    })
}

fn audio_client_get_device_period(
    _this: u64,
    phns_default_period: u64,
    phns_min_period: u64,
) -> u32 {
    if phns_default_period == 0 && phns_min_period == 0 {
        return E_POINTER;
    }
    if phns_default_period != 0 {
        put(phns_default_period, DEFAULT_DEVICE_PERIOD_HNS);
    }
    if phns_min_period != 0 {
        put(phns_min_period, MIN_DEVICE_PERIOD_HNS);
    }
    S_OK
}

fn audio_client_start(this: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        {
            let hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
                return E_POINTER;
            };
            if let Err(hr) = entry.state() {
                return hr;
            }
            if entry.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK != 0
                && entry.event_handle == 0
            {
                return AUDCLNT_E_EVENTHANDLE_NOT_SET;
            }
        }
        let Some(mut hub) = pump_hub() else {
            return E_OUTOFMEMORY;
        };
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        let state = match entry.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        if state.phase != RUNNING {
            let hr = wa::wa_start(entry.slot, entry.epoch);
            if hr != S_OK {
                return hr;
            }
            let now = rt::now_ns();
            entry.playback.last_ns = now;
            entry.next_event_ns = now.saturating_add(
                u64::from(entry.period) * 1_000_000_000 / u64::from(entry.format.sample_rate),
            );
        }
        let owner_pid = entry.owner_pid;
        let event = entry.event_handle;
        if event != 0 {
            entry.playback.signaling += 1;
            hub.deliveries += 1;
            drop(hub);
            let _ = rt::set_event_for_pid(owner_pid, event);
            let mut hub = HUB.lock();
            hub.deliveries -= 1;
            if let Some(s) = hub.wasapi_streams.get_mut(&stream_id) {
                s.playback.signaling -= 1;
            }
        }
        S_OK
    })
}

fn audio_client_stop(this: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = fence(HUB.lock(), stream_id, false);
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        let state = match entry.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        if matches!(state.phase, READY | STOPPED) {
            return S_OK;
        }
        wa::wa_stop(entry.slot, entry.epoch)
    })
}

fn audio_client_reset(this: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        entry.reset()
    })
}

fn audio_client_set_event_handle(this: u64, event_handle: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        if let Err(hr) = entry.state() {
            return hr;
        }
        if entry.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK == 0 {
            return AUDCLNT_E_EVENTHANDLE_NOT_EXPECTED;
        }
        if event_handle == 0 {
            return E_INVALIDARG;
        }
        entry.owner_pid = rt::pid();
        entry.event_handle = event_handle;
        S_OK
    })
}

fn audio_client_get_service(this: u64, riid: u64, ppv: u64) -> u32 {
    if ppv == 0 {
        return E_POINTER;
    }
    put(ppv, 0u64);
    let Some(iid) = get::<[u8; 16]>(riid) else {
        return E_POINTER;
    };
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let initialized = HUB
            .lock()
            .wasapi_streams
            .get(&stream_id)
            .is_some_and(|e| e.state().is_ok());
        if !initialized {
            return AUDCLNT_E_NOT_INITIALIZED;
        }
        let (vtbl, kind) = if iid == IID_IAudioRenderClient {
            (
                core::ptr::addr_of!(AUDIO_RENDER_CLIENT_VTABLE) as u64,
                ComKind::AudioRenderClient { stream_id },
            )
        } else if iid == IID_IAudioClock {
            (
                core::ptr::addr_of!(AUDIO_CLOCK_VTABLE) as u64,
                ComKind::AudioClock { stream_id },
            )
        } else if iid == IID_ISimpleAudioVolume {
            (
                core::ptr::addr_of!(SIMPLE_AUDIO_VOLUME_VTABLE) as u64,
                ComKind::SimpleAudioVolume { stream_id },
            )
        } else if iid == IID_IAudioStreamVolume {
            (
                core::ptr::addr_of!(AUDIO_STREAM_VOLUME_VTABLE) as u64,
                ComKind::AudioStreamVolume { stream_id },
            )
        } else if iid == IID_IAudioSessionControl || iid == IID_IAudioSessionControl2 {
            (
                core::ptr::addr_of!(AUDIO_SESSION_CONTROL_VTABLE) as u64,
                ComKind::AudioSessionControl { stream_id },
            )
        } else {
            crate::application_runtime::log_line(format_args!(
                "AluminOS: win64-wasapi-getservice-miss iid={iid:02x?}"
            ));
            return E_NOINTERFACE;
        };

        match create_com_object(vtbl, kind) {
            Some(ptr) => {
                put(ppv, ptr);
                S_OK
            }
            None => E_OUTOFMEMORY,
        }
    })
}

// IAudioClient2 extensions
fn audio_client2_is_offload_capable(_this: u64, _category: u32, pb_capable: u64) -> u32 {
    if pb_capable == 0 {
        return E_POINTER;
    }
    put(pb_capable, 0i32);
    S_OK
}

fn audio_client2_set_client_properties(_this: u64, p_properties: u64) -> u32 {
    if p_properties == 0 { E_POINTER } else { S_OK }
}

fn audio_client2_get_buffer_size_limits(
    _this: u64,
    p_format: u64,
    _b_event_driven: i32,
    phns_min: u64,
    phns_max: u64,
) -> u32 {
    if p_format == 0 || phns_min == 0 || phns_max == 0 {
        return E_POINTER;
    }
    put(phns_min, MIN_DEVICE_PERIOD_HNS);
    put(phns_max, 20_000_000i64); // 2 seconds
    S_OK
}

// IAudioClient3 extensions
fn audio_client3_get_shared_mode_engine_period(
    _this: u64,
    p_format: u64,
    p_default: u64,
    p_fundamental: u64,
    p_min: u64,
    p_max: u64,
) -> u32 {
    let format = match read_pcm_format(p_format) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let default_frames = (format.sample_rate / 100).max(64);
    let min_frames = (format.sample_rate * 3 / 1000).max(32);
    let max_frames = default_frames.saturating_mul(2);
    if p_default != 0 {
        put(p_default, default_frames);
    }
    if p_fundamental != 0 {
        put(p_fundamental, min_frames);
    }
    if p_min != 0 {
        put(p_min, min_frames);
    }
    if p_max != 0 {
        put(p_max, max_frames);
    }
    S_OK
}

fn audio_client3_get_current_shared_mode_engine_period(
    this: u64,
    pp_format: u64,
    p_current_period: u64,
) -> u32 {
    if pp_format == 0 || p_current_period == 0 {
        return E_POINTER;
    }
    let hr = audio_client_get_mix_format(this, pp_format);
    if hr != S_OK {
        return hr;
    }
    put(p_current_period, 480u32);
    S_OK
}

fn audio_client3_initialize_shared_audio_stream(
    this: u64,
    stream_flags: u32,
    period_in_frames: u32,
    p_format: u64,
    audio_session_guid: u64,
) -> u32 {
    let format = match read_pcm_format(p_format) {
        Ok(f) => f,
        Err(hr) => return hr,
    };
    let hns_period = if period_in_frames > 0 {
        (u64::from(period_in_frames) * 10_000_000).div_ceil(u64::from(format.sample_rate)) as i64
    } else {
        DEFAULT_DEVICE_PERIOD_HNS
    };
    audio_client_initialize(
        this,
        AUDCLNT_SHAREMODE_SHARED,
        stream_flags,
        hns_period.saturating_mul(2),
        hns_period,
        p_format,
        audio_session_guid,
    )
}

// --- IAudioRenderClient ---

fn render_client_get_buffer(this: u64, num_frames_requested: u32, pp_data: u64) -> u32 {
    if pp_data == 0 {
        return E_POINTER;
    }
    kernel(|teb| {
        if !rt::is_overlapped_writable(rt::pid(), pp_data, size_of::<u64>()) {
            return E_POINTER;
        }
        put(pp_data, 0u64);
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        let hr = entry.reserve(teb, num_frames_requested);
        if hr == S_OK {
            put(pp_data, entry.guest_buf_ptr);
        }
        hr
    })
}

fn render_client_release_buffer(this: u64, num_frames_written: u32, dw_flags: u32) -> u32 {
    kernel(|teb| {
        let Some(id) = com_id_from_this(this) else {
            return E_POINTER;
        };
        // Resolve, copy and publish under the same pin. A competing release
        // cannot snapshot one grant, then commit against its successor.
        let mut hub = HUB.lock();
        let Some(ComKind::AudioRenderClient { stream_id }) =
            hub.com_objects.get(&id).map(|e| e.kind)
        else {
            return E_POINTER;
        };
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        entry.publish(teb, num_frames_written, dw_flags)
    })
}

// --- IAudioClock ---

fn audio_clock_get_frequency(this: u64, pu64_frequency: u64) -> u32 {
    if pu64_frequency == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        put(pu64_frequency, u64::from(entry.format.sample_rate));
        S_OK
    })
}

fn audio_clock_get_position(this: u64, pu64_position: u64, pu64_qpc_position: u64) -> u32 {
    if pu64_position == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        if !rt::is_overlapped_writable(rt::pid(), pu64_position, size_of::<u64>())
            || (pu64_qpc_position != 0
                && !rt::is_overlapped_writable(rt::pid(), pu64_qpc_position, size_of::<u64>()))
        {
            return E_POINTER;
        }
        let state = match entry.state() {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        let pos = state
            .frames_played
            .saturating_sub(entry.baseline)
            .saturating_sub(entry.playback.in_flight());
        let qpc = rt::now_ns() / 100;
        put(pu64_position, pos);
        if pu64_qpc_position != 0 {
            put(pu64_qpc_position, qpc);
        }
        S_OK
    })
}

fn audio_clock_get_characteristics(_this: u64, pdw_characteristics: u64) -> u32 {
    if pdw_characteristics == 0 {
        return E_POINTER;
    }
    put(pdw_characteristics, AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ);
    S_OK
}

// --- ISimpleAudioVolume ---

fn simple_volume_set_master(this: u64, f_level: f32, _event_context: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        match entry.set_master_volume(f_level) {
            Ok(()) => S_OK,
            Err(hr) => hr,
        }
    })
}

fn simple_volume_get_master(this: u64, pf_level: u64) -> u32 {
    if pf_level == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        put(pf_level, entry.master_volume);
        S_OK
    })
}

fn simple_volume_set_mute(this: u64, b_mute: i32, _event_context: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        entry.muted = b_mute != 0;
        S_OK
    })
}

fn simple_volume_get_mute(this: u64, pb_mute: u64) -> u32 {
    if pb_mute == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        put(pb_mute, i32::from(entry.muted));
        S_OK
    })
}

// --- IAudioStreamVolume ---

fn stream_volume_get_channel_count(this: u64, pdw_count: u64) -> u32 {
    if pdw_count == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        put(pdw_count, u32::from(entry.format.channels));
        S_OK
    })
}

fn stream_volume_set_channel_volume(this: u64, dw_index: u32, f_level: f32) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        match entry.set_channel_volume(dw_index, f_level) {
            Ok(()) => S_OK,
            Err(hr) => hr,
        }
    })
}

fn stream_volume_get_channel_volume(this: u64, dw_index: u32, pf_level: u64) -> u32 {
    if pf_level == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        if dw_index >= u32::from(entry.format.channels) {
            return E_INVALIDARG;
        }
        put(pf_level, entry.channel_volumes[dw_index as usize]);
        S_OK
    })
}

fn stream_volume_set_all_volumes(this: u64, dw_count: u32, pf_volumes: u64) -> u32 {
    if pf_volumes == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        if dw_count != u32::from(entry.format.channels) {
            return E_INVALIDARG;
        }
        for i in 0..dw_count {
            let Some(v) = get::<f32>(pf_volumes.wrapping_add(u64::from(i) * 4)) else {
                return E_POINTER;
            };
            if let Err(hr) = entry.set_channel_volume(i, v) {
                return hr;
            }
        }
        S_OK
    })
}

fn stream_volume_get_all_volumes(this: u64, dw_count: u32, pf_volumes: u64) -> u32 {
    if pf_volumes == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
            return E_POINTER;
        };
        if dw_count != u32::from(entry.format.channels) {
            return E_INVALIDARG;
        }
        for i in 0..dw_count {
            put(
                pf_volumes.wrapping_add(u64::from(i) * 4),
                entry.channel_volumes[i as usize],
            );
        }
        S_OK
    })
}

// --- IAudioSessionControl / IAudioSessionControl2 ---

fn session_ctrl_get_state(_this: u64, p_ret_val: u64) -> u32 {
    if p_ret_val == 0 {
        return E_POINTER;
    }
    put(p_ret_val, 1u32); // AudioSessionStateActive
    S_OK
}

fn session_ctrl_get_empty_wstr(_this: u64, p_ret_val: u64) -> u32 {
    if p_ret_val == 0 {
        return E_POINTER;
    }
    let ptr = kernel(|_| rt::alloc(2, true));
    if ptr == 0 {
        return E_OUTOFMEMORY;
    }
    put(p_ret_val, ptr);
    S_OK
}

fn session_ctrl_set_noop2(_this: u64, _a: u64, _b: u64) -> u32 {
    S_OK
}

fn session_ctrl_get_grouping_param(_this: u64, p_ret_val: u64) -> u32 {
    if p_ret_val == 0 {
        return E_POINTER;
    }
    put(p_ret_val, [0u8; 16]);
    S_OK
}

fn session_ctrl_reg_unreg(_this: u64, _notifications: u64) -> u32 {
    S_OK
}

fn session_ctrl_get_process_id(_this: u64, p_ret_val: u64) -> u32 {
    if p_ret_val == 0 {
        return E_POINTER;
    }
    put(p_ret_val, rt::pid());
    S_OK
}

fn session_ctrl_is_system_sounds(_this: u64) -> u32 {
    S_FALSE
}

fn session_ctrl_set_ducking(_this: u64, _opt_out: i32) -> u32 {
    S_OK
}
}

// ---------------------------------------------------------------------------
// Static COM Vtable Layouts (verified against Windows SDK mmdeviceapi/audioclient/propsys)
// ---------------------------------------------------------------------------

#[repr(C)]
struct MMDeviceEnumeratorVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    enum_audio_endpoints: win64_fn_ty!((u64, u32, u32, u64) -> u32),
    get_default_audio_endpoint: win64_fn_ty!((u64, u32, u32, u64) -> u32),
    get_device: win64_fn_ty!((u64, u64, u64) -> u32),
    register_endpoint_notification_callback: win64_fn_ty!((u64, u64) -> u32),
    unregister_endpoint_notification_callback: win64_fn_ty!((u64, u64) -> u32),
}

static ENUMERATOR_VTABLE: MMDeviceEnumeratorVtable = MMDeviceEnumeratorVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    enum_audio_endpoints,
    get_default_audio_endpoint,
    get_device,
    register_endpoint_notification_callback,
    unregister_endpoint_notification_callback,
};

#[repr(C)]
struct MMDeviceCollectionVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_count: win64_fn_ty!((u64, u64) -> u32),
    item: win64_fn_ty!((u64, u32, u64) -> u32),
}

static DEVICE_COLLECTION_VTABLE: MMDeviceCollectionVtable = MMDeviceCollectionVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_count: collection_get_count,
    item: collection_item,
};

#[repr(C)]
struct MMDeviceVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    activate: win64_fn_ty!((u64, u64, u32, u64, u64) -> u32),
    open_property_store: win64_fn_ty!((u64, u32, u64) -> u32),
    get_id: win64_fn_ty!((u64, u64) -> u32),
    get_state: win64_fn_ty!((u64, u64) -> u32),
}

static DEVICE_VTABLE: MMDeviceVtable = MMDeviceVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    activate: device_activate,
    open_property_store: device_open_property_store,
    get_id: device_get_id,
    get_state: device_get_state,
};

#[repr(C)]
struct MMEndpointVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_data_flow: win64_fn_ty!((u64, u64) -> u32),
}

static ENDPOINT_VTABLE: MMEndpointVtable = MMEndpointVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_data_flow: endpoint_get_data_flow,
};

#[repr(C)]
struct PropertyStoreVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_count: win64_fn_ty!((u64, u64) -> u32),
    get_at: win64_fn_ty!((u64, u32, u64) -> u32),
    get_value: win64_fn_ty!((u64, u64, u64) -> u32),
    set_value: win64_fn_ty!((u64, u64, u64) -> u32),
    commit: win64_fn_ty!((u64) -> u32),
}

static PROPERTY_STORE_VTABLE: PropertyStoreVtable = PropertyStoreVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_count: propstore_get_count,
    get_at: propstore_get_at,
    get_value: propstore_get_value,
    set_value: propstore_set_value,
    commit: propstore_commit,
};

#[repr(C)]
struct AudioClientVtable {
    // IUnknown (0..=2)
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    // IAudioClient (3..=14)
    initialize: win64_fn_ty!((u64, u32, u32, i64, i64, u64, u64) -> u32),
    get_buffer_size: win64_fn_ty!((u64, u64) -> u32),
    get_stream_latency: win64_fn_ty!((u64, u64) -> u32),
    get_current_padding: win64_fn_ty!((u64, u64) -> u32),
    is_format_supported: win64_fn_ty!((u64, u32, u64, u64) -> u32),
    get_mix_format: win64_fn_ty!((u64, u64) -> u32),
    get_device_period: win64_fn_ty!((u64, u64, u64) -> u32),
    start: win64_fn_ty!((u64) -> u32),
    stop: win64_fn_ty!((u64) -> u32),
    reset: win64_fn_ty!((u64) -> u32),
    set_event_handle: win64_fn_ty!((u64, u64) -> u32),
    get_service: win64_fn_ty!((u64, u64, u64) -> u32),
    // IAudioClient2 (15..=17)
    is_offload_capable: win64_fn_ty!((u64, u32, u64) -> u32),
    set_client_properties: win64_fn_ty!((u64, u64) -> u32),
    get_buffer_size_limits: win64_fn_ty!((u64, u64, i32, u64, u64) -> u32),
    // IAudioClient3 (18..=20)
    get_shared_mode_engine_period: win64_fn_ty!((u64, u64, u64, u64, u64, u64) -> u32),
    get_current_shared_mode_engine_period: win64_fn_ty!((u64, u64, u64) -> u32),
    initialize_shared_audio_stream: win64_fn_ty!((u64, u32, u32, u64, u64) -> u32),
}

static AUDIO_CLIENT_VTABLE: AudioClientVtable = AudioClientVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    initialize: audio_client_initialize,
    get_buffer_size: audio_client_get_buffer_size,
    get_stream_latency: audio_client_get_stream_latency,
    get_current_padding: audio_client_get_current_padding,
    is_format_supported: audio_client_is_format_supported,
    get_mix_format: audio_client_get_mix_format,
    get_device_period: audio_client_get_device_period,
    start: audio_client_start,
    stop: audio_client_stop,
    reset: audio_client_reset,
    set_event_handle: audio_client_set_event_handle,
    get_service: audio_client_get_service,
    is_offload_capable: audio_client2_is_offload_capable,
    set_client_properties: audio_client2_set_client_properties,
    get_buffer_size_limits: audio_client2_get_buffer_size_limits,
    get_shared_mode_engine_period: audio_client3_get_shared_mode_engine_period,
    get_current_shared_mode_engine_period: audio_client3_get_current_shared_mode_engine_period,
    initialize_shared_audio_stream: audio_client3_initialize_shared_audio_stream,
};

#[repr(C)]
struct AudioRenderClientVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_buffer: win64_fn_ty!((u64, u32, u64) -> u32),
    release_buffer: win64_fn_ty!((u64, u32, u32) -> u32),
}

static AUDIO_RENDER_CLIENT_VTABLE: AudioRenderClientVtable = AudioRenderClientVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_buffer: render_client_get_buffer,
    release_buffer: render_client_release_buffer,
};

#[repr(C)]
struct AudioClockVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_frequency: win64_fn_ty!((u64, u64) -> u32),
    get_position: win64_fn_ty!((u64, u64, u64) -> u32),
    get_characteristics: win64_fn_ty!((u64, u64) -> u32),
}

static AUDIO_CLOCK_VTABLE: AudioClockVtable = AudioClockVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_frequency: audio_clock_get_frequency,
    get_position: audio_clock_get_position,
    get_characteristics: audio_clock_get_characteristics,
};

#[repr(C)]
struct SimpleAudioVolumeVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    set_master_volume: win64_fn_ty!((u64, f32, u64) -> u32),
    get_master_volume: win64_fn_ty!((u64, u64) -> u32),
    set_mute: win64_fn_ty!((u64, i32, u64) -> u32),
    get_mute: win64_fn_ty!((u64, u64) -> u32),
}

static SIMPLE_AUDIO_VOLUME_VTABLE: SimpleAudioVolumeVtable = SimpleAudioVolumeVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    set_master_volume: simple_volume_set_master,
    get_master_volume: simple_volume_get_master,
    set_mute: simple_volume_set_mute,
    get_mute: simple_volume_get_mute,
};

#[repr(C)]
struct AudioStreamVolumeVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_channel_count: win64_fn_ty!((u64, u64) -> u32),
    set_channel_volume: win64_fn_ty!((u64, u32, f32) -> u32),
    get_channel_volume: win64_fn_ty!((u64, u32, u64) -> u32),
    set_all_volumes: win64_fn_ty!((u64, u32, u64) -> u32),
    get_all_volumes: win64_fn_ty!((u64, u32, u64) -> u32),
}

static AUDIO_STREAM_VOLUME_VTABLE: AudioStreamVolumeVtable = AudioStreamVolumeVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_channel_count: stream_volume_get_channel_count,
    set_channel_volume: stream_volume_set_channel_volume,
    get_channel_volume: stream_volume_get_channel_volume,
    set_all_volumes: stream_volume_set_all_volumes,
    get_all_volumes: stream_volume_get_all_volumes,
};

#[repr(C)]
struct AudioSessionControlVtable {
    qi: win64_fn_ty!((u64, u64, u64) -> u32),
    add_ref: win64_fn_ty!((u64) -> u32),
    release: win64_fn_ty!((u64) -> u32),
    get_state: win64_fn_ty!((u64, u64) -> u32),
    get_display_name: win64_fn_ty!((u64, u64) -> u32),
    set_display_name: win64_fn_ty!((u64, u64, u64) -> u32),
    get_icon_path: win64_fn_ty!((u64, u64) -> u32),
    set_icon_path: win64_fn_ty!((u64, u64, u64) -> u32),
    get_grouping_param: win64_fn_ty!((u64, u64) -> u32),
    set_grouping_param: win64_fn_ty!((u64, u64, u64) -> u32),
    register_notification: win64_fn_ty!((u64, u64) -> u32),
    unregister_notification: win64_fn_ty!((u64, u64) -> u32),
    get_session_id: win64_fn_ty!((u64, u64) -> u32),
    get_session_instance_id: win64_fn_ty!((u64, u64) -> u32),
    get_process_id: win64_fn_ty!((u64, u64) -> u32),
    is_system_sounds: win64_fn_ty!((u64) -> u32),
    set_ducking: win64_fn_ty!((u64, i32) -> u32),
}

static AUDIO_SESSION_CONTROL_VTABLE: AudioSessionControlVtable = AudioSessionControlVtable {
    qi: com_query_interface,
    add_ref: com_add_ref,
    release: com_release,
    get_state: session_ctrl_get_state,
    get_display_name: session_ctrl_get_empty_wstr,
    set_display_name: session_ctrl_set_noop2,
    get_icon_path: session_ctrl_get_empty_wstr,
    set_icon_path: session_ctrl_set_noop2,
    get_grouping_param: session_ctrl_get_grouping_param,
    set_grouping_param: session_ctrl_set_noop2,
    register_notification: session_ctrl_reg_unreg,
    unregister_notification: session_ctrl_reg_unreg,
    get_session_id: session_ctrl_get_empty_wstr,
    get_session_instance_id: session_ctrl_get_empty_wstr,
    get_process_id: session_ctrl_get_process_id,
    is_system_sounds: session_ctrl_is_system_sounds,
    set_ducking: session_ctrl_set_ducking,
};

// ---------------------------------------------------------------------------
// Public COM entrypoints for CoCreateInstance
// ---------------------------------------------------------------------------

pub(crate) fn co_create_mmdevice_enumerator(iid: Option<[u8; 16]>) -> Result<u64, u32> {
    if let Some(requested) = iid {
        if requested != IID_IMMDeviceEnumerator && requested != IID_IUnknown {
            return Err(E_NOINTERFACE);
        }
    }
    kernel(|_| {
        let vtbl = core::ptr::addr_of!(ENUMERATOR_VTABLE) as u64;
        create_com_object(vtbl, ComKind::Enumerator).ok_or(E_OUTOFMEMORY)
    })
}

/// Dispatch helper for `ole32!CoCreateInstance`: returns `Some(Ok(obj))` or `Some(Err(hr))`
/// when `clsid` is `CLSID_MMDeviceEnumerator`, and `None` for unrelated CLSIDs.
pub(crate) fn try_co_create_instance(
    clsid: [u8; 16],
    iid: Option<[u8; 16]>,
) -> Option<Result<u64, u32>> {
    if clsid == CLSID_MMDeviceEnumerator {
        Some(co_create_mmdevice_enumerator(iid))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// winmm!waveOut* Win64 ABI exports
// ---------------------------------------------------------------------------

fn is_valid_wave_device_id(device_id: u64) -> bool {
    device_id == 0 || device_id == u64::from(WAVE_MAPPER) || device_id == u64::MAX
}

fn deliver_wave_callback(
    owner_pid: u32,
    teb: u64,
    callback_flags: u32,
    cb: u64,
    hwo: u64,
    msg: u32,
    instance: u64,
    param1: u64,
) {
    if cb == 0 {
        return;
    }
    match callback_flags & CALLBACK_TYPEMASK {
        CALLBACK_EVENT => {
            let _ = rt::set_event_for_pid(owner_pid, cb);
        }
        CALLBACK_FUNCTION => {
            if teb != 0 {
                callback(cb, [hwo, u64::from(msg), instance, param1], teb);
            }
        }
        _ => {}
    }
}

fn wave_header(stream: &WaveStream, key: u64, size: u32, teb: u64) -> Result<WAVEHDR, u32> {
    if (size as usize) < size_of::<WAVEHDR>()
        || !rt::is_overlapped_writable(stream.pid, key, size_of::<WAVEHDR>())
    {
        return Err(MMSYSERR_INVALPARAM);
    }
    if stream.callbacks.contains(&key)
        || stream
            .delivery
            .is_some_and(|(header, owner)| header == key && (owner == 0 || owner != teb))
    {
        return Err(WAVERR_STILLPLAYING);
    }
    get::<WAVEHDR>(key).ok_or(MMSYSERR_INVALPARAM)
}

fn update_wave_header(hwo: u64, key: u64, size: u32, prepare: bool) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        let hub = HUB.lock();
        let Some(stream) = hub.waveout_streams.get(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        let hdr = match wave_header(stream, key, size, teb) {
            Ok(hdr) => hdr,
            Err(rc) => return rc,
        };
        let result = if prepare {
            if hdr.lpData == 0 {
                return MMSYSERR_INVALPARAM;
            }
            wa::wa_wave_prepare(stream.slot, stream.epoch, key, hdr.dwBufferLength)
        } else {
            wa::wa_wave_unprepare(stream.slot, stream.epoch, key)
        };
        if result.status != MMSYSERR_NOERROR {
            return result.status;
        }
        if !set_header_flags(stream.pid, result) {
            return MMSYSERR_INVALPARAM;
        }
        MMSYSERR_NOERROR
    })
}

win64_fn! {
pub(crate) fn waveOutGetNumDevs() -> u32 {
    1
}

pub(crate) fn waveOutGetDevCapsW(device_id: u64, caps: u64, cb_caps: u32) -> u32 {
    if !is_valid_wave_device_id(device_id) {
        return MMSYSERR_BADDEVICEID;
    }
    if caps == 0 || (cb_caps as usize) < core::mem::size_of::<WAVEOUTCAPSW>() {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|_| {
        put(caps, WAVEOUTCAPSW::default_aluminos());
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutGetDevCapsA(device_id: u64, caps: u64, cb_caps: u32) -> u32 {
    if !is_valid_wave_device_id(device_id) {
        return MMSYSERR_BADDEVICEID;
    }
    if caps == 0 || (cb_caps as usize) < core::mem::size_of::<WAVEOUTCAPSA>() {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|_| {
        put(caps, WAVEOUTCAPSA::default_aluminos());
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutOpen(
    phwo: u64,
    device_id: u32,
    pwfx: u64,
    dw_callback: u64,
    dw_instance: u64,
    fdw_open: u32,
) -> u32 {
    if !is_valid_wave_device_id(u64::from(device_id)) {
        return MMSYSERR_BADDEVICEID;
    }
    let format = match read_pcm_format(pwfx) {
        Ok(f) => f,
        Err(_) => return WAVERR_BADFORMAT,
    };
    if (fdw_open & WAVE_FORMAT_QUERY) != 0 {
        return MMSYSERR_NOERROR;
    }
    if phwo == 0 {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|teb| {
        let pid = rt::pid();
        if !rt::is_overlapped_writable(pid, phwo, size_of::<u64>()) {
            return MMSYSERR_INVALPARAM;
        }
        let mut hub = HUB.lock();
        let Some((slot, epoch)) = hub.open(WAVE_SLOTS, wa::wa_wave_open) else {
            return MMSYSERR_NOMEM;
        };
        let Some(hwo) = epoch.checked_add(0x4800_0000) else {
            wa::wa_wave_close(slot, epoch);
            return MMSYSERR_NOMEM;
        };
        hub.waveout_streams.insert(
            hwo,
            WaveStream {
                slot,
                epoch,
                pid,
                format,
                callback: dw_callback,
                instance: dw_instance,
                callback_flags: fdw_open,
                paused: false,
                volume: u32::MAX,
                playback: Playback::default(),
                payloads: VecDeque::new(),
                position: 0,
                callbacks: VecDeque::new(),
                delivery: Some((0, teb)),
            },
        );
        hub.deliveries += 1;
        put(phwo, hwo);
        drop(hub);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-waveout-open hwo={hwo:#x} rate={} ch={} align={}",
            format.sample_rate, format.channels, format.block_align
        ));
        deliver_wave_callback(pid, teb, fdw_open, dw_callback, hwo, WOM_OPEN, dw_instance, 0);
        let mut hub = HUB.lock();
        hub.deliveries -= 1;
        if let Some(s) = hub.waveout_streams.get_mut(&hwo) {
            s.delivery = None;
        }
        drop(hub);
        flush_pending_wave_callbacks(teb);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutPrepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    update_wave_header(hwo, pwh, cbwh, true)
}

pub(crate) fn waveOutUnprepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    update_wave_header(hwo, pwh, cbwh, false)
}

pub(crate) fn waveOutWrite(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        if !HUB.lock().waveout_streams.contains_key(&hwo) {
            return MMSYSERR_INVALHANDLE;
        }
        let Some(mut hub) = pump_hub() else {
            return MMSYSERR_NOMEM;
        };
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        let hdr = match wave_header(stream, pwh, cbwh, teb) {
            Ok(hdr) => hdr,
            Err(rc) => return rc,
        };
        let state = wa::wa_wave_query(stream.slot, stream.epoch, pwh);
        if state.status != MMSYSERR_NOERROR {
            return state.status;
        }
        if state.flags & WHDR_INQUEUE != 0 {
            return WAVERR_STILLPLAYING;
        }
        let len = hdr.dwBufferLength as usize;
        if hdr.lpData == 0
            || len > MAX_HEADER_BYTES
            || !len.is_multiple_of(stream.format.bytes_per_frame())
            || (len != 0 && !readable(stream.pid, hdr.lpData, len))
        {
            return MMSYSERR_INVALPARAM;
        }
        let Some(mut bytes) = pcm_bytes(len) else {
            return MMSYSERR_NOMEM;
        };
        if !read_bytes(hdr.lpData, &mut bytes) {
            return MMSYSERR_INVALPARAM;
        }
        if stream.payloads.try_reserve(1).is_err()
            || stream
                .callbacks
                .try_reserve(stream.payloads.len() + 1)
                .is_err()
        {
            return MMSYSERR_NOMEM;
        }
        let queued = wa::wa_wave_write(stream.slot, stream.epoch, pwh, hdr.dwBufferLength);
        if queued.status != MMSYSERR_NOERROR {
            return queued.status;
        }
        if stream.payloads.is_empty() {
            stream.playback.last_ns = rt::now_ns();
            stream.playback.fraction_ns = 0;
            stream.playback.rate = Rate::default();
        }
        stream.payloads.push_back(WavePayload {
            ticket: queued.ticket,
            bytes,
            offset: 0,
        });
        set_header_flags(stream.pid, queued);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutReset(hwo: u64) -> u32 {
    kernel(|teb| {
        let mut hub = fence(HUB.lock(), hwo, true);
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        let rc = wa::wa_wave_reset(stream.slot, stream.epoch);
        if rc != MMSYSERR_NOERROR {
            return rc;
        }
        stream.payloads.clear();
        stream.position = 0;
        stream.playback = Playback::default();
        stream.paused = false;
        stream.take_done();
        drop(hub);
        flush_pending_wave_callbacks(teb);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutClose(hwo: u64) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        let mut hub = HUB.lock();
        let Some(s) = hub.waveout_streams.get(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        if s.delivery.is_some() || !s.callbacks.is_empty() {
            return WAVERR_STILLPLAYING;
        }
        let rc = wa::wa_wave_close(s.slot, s.epoch);
        if rc != MMSYSERR_NOERROR {
            return rc;
        }
        let Some(removed) = hub.waveout_streams.remove(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        hub.deliveries += 1;
        drop(hub);
        deliver_wave_callback(
            removed.pid,
            teb,
            removed.callback_flags,
            removed.callback,
            hwo,
            WOM_CLOSE,
            removed.instance,
            0,
        );
        HUB.lock().deliveries -= 1;
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutPause(hwo: u64) -> u32 {
    kernel(|teb| {
        let mut hub = fence(HUB.lock(), hwo, true);
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        stream.paused = true;
        drop(hub);
        flush_pending_wave_callbacks(teb);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutRestart(hwo: u64) -> u32 {
    kernel(|_| {
        if !HUB.lock().waveout_streams.contains_key(&hwo) {
            return MMSYSERR_INVALHANDLE;
        }
        let Some(mut hub) = pump_hub() else {
            return MMSYSERR_NOMEM;
        };
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        if stream.paused {
            stream.paused = false;
            stream.playback.last_ns = rt::now_ns();
        }
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutGetPosition(hwo: u64, pmmt: u64, cbmmt: u32) -> u32 {
    if pmmt == 0 || (cbmmt as usize) < core::mem::size_of::<MMTIME>() {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        if !rt::is_overlapped_writable(rt::pid(), pmmt, size_of::<MMTIME>()) {
            return MMSYSERR_INVALPARAM;
        }
        let Some(req) = get::<MMTIME>(pmmt) else {
            return MMSYSERR_INVALPARAM;
        };
        let pos = {
            let hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            stream.get_position(req.wType)
        };
        put(pmmt, pos);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutGetVolume(hwo: u64, pdw_volume: u64) -> u32 {
    if pdw_volume == 0 {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|_| {
        if is_valid_wave_device_id(hwo) {
            let pct = u32::from(crate::audio_session::OUTPUT_VOLUME.percent());
            let ch = (pct * 0xFFFF / 100).min(0xFFFF);
            put(pdw_volume, ch | (ch << 16));
            return MMSYSERR_NOERROR;
        }
        let hub = HUB.lock();
        let Some(stream) = hub.waveout_streams.get(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        put(pdw_volume, stream.volume);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutSetVolume(hwo: u64, dw_volume: u32) -> u32 {
    kernel(|_| {
        if is_valid_wave_device_id(hwo) {
            let l = dw_volume & 0xFFFF;
            let r = (dw_volume >> 16) & 0xFFFF;
            let avg = (l + r) / 2;
            let pct = ((avg * 100 + 0x7FFF) / 0xFFFF).min(100) as u8;
            let _ = crate::audio_session::OUTPUT_VOLUME.set_level(pct);
            return MMSYSERR_NOERROR;
        }
        let mut hub = HUB.lock();
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        stream.volume = dw_volume;
        MMSYSERR_NOERROR
    })
}
}

// ---------------------------------------------------------------------------
// Process teardown & symbol resolution helper
// ---------------------------------------------------------------------------

pub(crate) fn reset_process() {
    let mut hub = HUB.lock();
    hub.resetting = true;
    while hub.worker_running || hub.starting || hub.deliveries != 0 {
        drop(hub);
        yield_audio();
        hub = HUB.lock();
    }
    hub.com_objects.clear();
    for stream in hub.wasapi_streams.values_mut() {
        stream.close_derpl();
    }
    hub.wasapi_streams.clear();
    for s in hub.waveout_streams.values() {
        // No more guest writes or callbacks during process retirement.
        if wa::wa_wave_reset(s.slot, s.epoch) == MMSYSERR_NOERROR {
            loop {
                let done = wa::wa_wave_take_done(s.slot, s.epoch);
                if done.status != MMSYSERR_NOERROR || done.key == 0 {
                    break;
                }
            }
        }
        wa::wa_wave_close(s.slot, s.epoch);
    }
    hub.waveout_streams.clear();
    // Guest heap teardown follows this hook. Epochs and IDs survive it.
    hub.resetting = false;
}

#[allow(dead_code)]
pub(crate) fn reset_process_state() {
    reset_process();
}

/// Convenience symbol lookup for `winmm.dll` `waveOut*` exports.
pub(crate) fn resolve_audio_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_audio_exports!(
        native_address,
        aluminos_win64::extended_abi::canonical_system_dll(dll),
        name
    )
}

#[allow(dead_code)]
pub(crate) const NATIVE_BRIDGE_SAMPLE_RATE: u32 = NATIVE_SAMPLE_RATE;

#[cfg(test)]
mod tests {
    use super::*;
    use aluminos_win64::audio::{AUDCLNT_E_BUFFER_TOO_LARGE, WAVE_FORMAT_PCM, WAVERR_UNPREPARED};

    #[test]
    fn periods_fit_twice_and_fractional_rates_conserve_frames() {
        assert_eq!(buffer_geometry(48_000, 0, 10_000_000), Ok((48_000, 96_000)));
        assert_eq!(
            buffer_geometry(48_000, 0, 10_000_209),
            Err(AUDCLNT_E_INVALID_DEVICE_PERIOD)
        );
        let mut tail = [[0; 2]; 2];
        Rate::default().mix(192_000, &[[42, -42]], &mut tail);
        assert_eq!(tail, [[42, -42], [0, 0]]);
        for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
            let mut converter = Rate::default();
            let mut total = 0u64;
            for _ in 0..100 {
                total += u64::from(converter.demand(1024, rate));
                converter = converter.mix(rate, &[], &mut [[0; 2]; 1024]);
            }
            assert_eq!(total, 102_400 * u64::from(rate) / 48_000);
        }
    }

    static AUDIO_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn com_retry_fallback_clock_and_last_release() {
        let _serial = AUDIO_TEST.lock();
        let fmt = WAVEFORMATEXTENSIBLE::mix_format_f32_48k_stereo();
        let format = &fmt as *const _ as u64;
        let mut client = 0u64;
        let mut render = 0u64;
        let mut clock = 0u64;
        let mut position = 0u64;
        let mut buf = 0u64;
        assert_eq!(
            device_activate(
                0,
                IID_IAudioClient.as_ptr() as u64,
                0,
                0,
                &mut client as *mut _ as u64
            ),
            S_OK
        );
        assert_eq!(
            audio_client_initialize(client, 0, 0, 0, 11_000_000, format, 0),
            AUDCLNT_E_INVALID_DEVICE_PERIOD
        );
        assert_eq!(audio_client_initialize(client, 0, 0, 0, 0, format, 0), S_OK);
        assert_eq!(
            audio_client_get_service(
                client,
                IID_IAudioRenderClient.as_ptr() as u64,
                &mut render as *mut _ as u64
            ),
            S_OK
        );
        assert_eq!(
            audio_client_get_service(
                client,
                IID_IAudioClock.as_ptr() as u64,
                &mut clock as *mut _ as u64
            ),
            S_OK
        );
        let id = com_stream_id(client).unwrap();
        assert_eq!(
            render_client_get_buffer(render, 480, &mut buf as *mut _ as u64),
            S_OK
        );
        assert_ne!(buf, 0);
        assert_eq!(
            render_client_release_buffer(render, 480, AUDCLNT_BUFFERFLAGS_SILENT),
            S_OK
        );
        HUB.lock().worker_running = true;
        assert_eq!(audio_client_start(client), S_OK);
        assert_eq!(audio_client_start(client), S_OK);
        let start = HUB.lock().wasapi_streams[&id].playback.last_ns;
        HUB.lock().pace_without_hardware(start + 5_000_000);
        assert_eq!(
            audio_clock_get_position(clock, &mut position as *mut _ as u64, 0),
            S_OK
        );
        assert_eq!(position, 240);
        assert_eq!(audio_client_stop(client), S_OK);
        assert_eq!(audio_client_stop(client), S_OK);
        assert_eq!(audio_client_reset(client), S_OK);
        assert_eq!(
            audio_clock_get_position(clock, &mut position as *mut _ as u64, 0),
            S_OK
        );
        assert_eq!(position, 0);
        assert_eq!(
            render_client_get_buffer(render, 1, &mut buf as *mut _ as u64),
            S_OK
        );
        assert_eq!(com_release(client), 0);
        assert_eq!(com_release(clock), 0);
        assert_eq!(com_release(render), 0);
        let mut hub = HUB.lock();
        assert!(!hub.wasapi_streams.contains_key(&id));
        hub.worker_running = false;
    }

    #[test]
    fn split_grant_rejected_submit_and_clock_retirement() {
        let _serial = AUDIO_TEST.lock();
        let mut hub = HUB.lock();
        let (slot, epoch) = hub.open(RENDER_SLOTS, wa::wa_open).unwrap();
        let mut s = WasapiStreamEntry::new(slot, epoch);
        let mut data = [[1i16, -1], [2, -2], [3, -3], [4, -4]];
        s.guest_buf_ptr = data.as_mut_ptr() as u64;
        s.pcm = pcm_bytes(16).unwrap();
        assert_eq!(wa::wa_initialize(slot, epoch, 4), S_OK);
        assert_eq!(s.reset(), S_OK);
        assert_eq!(s.reserve(1, 0), S_OK);
        assert_eq!(s.reserve(1, 1), AUDCLNT_E_OUT_OF_ORDER);
        assert_eq!(s.reset(), AUDCLNT_E_BUFFER_OPERATION_PENDING);
        assert_eq!(s.publish(1, 0, 0), S_OK);
        assert_eq!(s.reserve(1, 3), S_OK);
        assert_eq!(s.publish(2, 3, 0), AUDCLNT_E_OUT_OF_ORDER);
        assert_eq!(s.publish(1, 4, 0), AUDCLNT_E_INVALID_SIZE);
        assert_eq!(s.publish(1, 3, 0), S_OK);
        assert_eq!(s.publish(1, 1, 0), AUDCLNT_E_OUT_OF_ORDER);
        assert_eq!(wa::wa_start(slot, epoch), S_OK);
        hub.wasapi_streams.insert(epoch, s);
        let mut mixer = Mixer::default();
        for rejected in [1, 2] {
            assert_eq!(mixer.submit(&mut hub, 2, 2, |_| rejected), rejected);
            let state = wa::wa_state(slot, epoch);
            assert_eq!(
                (state.padding, state.frames_played, state.reading),
                (3, 0, false)
            );
        }
        assert_eq!(mixer.submit(&mut hub, 2, 2, |_| 0), 0);
        let s = hub.wasapi_streams.get_mut(&epoch).unwrap();
        assert_eq!(s.state().unwrap().frames_played - s.playback.in_flight(), 0);
        assert_eq!(s.reserve(1, 3), S_OK);
        assert_eq!(s.publish(1, 3, 0), S_OK);
        assert_eq!(s.reserve(1, 1), AUDCLNT_E_BUFFER_TOO_LARGE);
        hub.complete_periods(2);
        assert_eq!(
            mixer.submit(&mut hub, 5, 7, |pcm| {
                assert_eq!(pcm, &[3, -3, 1, -1, 2, -2, 3, -3, 0, 0]);
                0
            }),
            0
        );
        hub.complete_periods(7);
        let s = hub.wasapi_streams.get_mut(&epoch).unwrap();
        let state = s.state().unwrap();
        assert_eq!(
            (state.padding, state.frames_played, state.underruns),
            (0, 6, 1)
        );
        assert_eq!(wa::wa_stop(slot, epoch), S_OK);
        assert_eq!(s.reset(), S_OK);
        assert_eq!(s.baseline, 6);
        assert_eq!(s.reserve(1, 1), S_OK);
        s.close_derpl();
        hub.wasapi_streams.remove(&epoch);
        assert_eq!(wa::wa_open(slot, epoch + 1), S_OK);
        assert_eq!(wa::wa_initialize(slot, epoch + 1, 24_000), S_OK);
        let mut slow = WasapiStreamEntry::new(slot, epoch + 1);
        slow.format.sample_rate = 8_000;
        slow.pcm = pcm_bytes(96_000).unwrap();
        assert_eq!(slow.reserve(1, 24_000), S_OK);
        assert_eq!(slow.publish(1, 24_000, AUDCLNT_BUFFERFLAGS_SILENT), S_OK);
        assert_eq!(slow.state().unwrap().padding, 24_000);
        slow.close_derpl();
        hub.epoch = epoch + 1;
        let mut slots = Vec::new();
        for _ in 0..RENDER_SLOTS {
            slots.push(hub.open(RENDER_SLOTS, wa::wa_open).unwrap());
        }
        assert!(hub.open(RENDER_SLOTS, wa::wa_open).is_none());
        for (i, epoch) in slots {
            assert_eq!(wa::wa_close(i, epoch), S_OK);
        }
    }

    #[test]
    fn wave_header_lifetime_and_ordered_reset() {
        let _serial = AUDIO_TEST.lock();
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 192_000,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut handle = 0u64;
        let mut samples = alloc::vec![1i16; 48_002 * 2];
        let mut headers = [WAVEHDR {
            lpData: samples.as_mut_ptr() as u64,
            dwBufferLength: 4,
            dwFlags: WHDR_PREPARED | 0x40,
            ..WAVEHDR::default()
        }; 2];
        let [a, b] = headers.each_mut().map(|h| h as *mut WAVEHDR as u64);
        let size = size_of::<WAVEHDR>() as u32;
        // Drive the pump manually so playback, completion and reset can be
        // interleaved without timing assumptions.
        HUB.lock().worker_running = true;
        assert_eq!(
            waveOutOpen(
                &mut handle as *mut _ as u64,
                0,
                &format as *const _ as u64,
                0,
                0,
                0
            ),
            0
        );
        assert_eq!(waveOutWrite(handle, a, size), WAVERR_UNPREPARED);
        headers[0].dwBufferLength = MAX_HEADER_BYTES as u32 + 4;
        assert_eq!(waveOutPrepareHeader(handle, a, size), 0);
        assert_eq!(waveOutWrite(handle, a, size), MMSYSERR_INVALPARAM);
        headers[0].dwBufferLength = 3;
        assert_eq!(waveOutWrite(handle, a, size), MMSYSERR_INVALPARAM);
        headers[0].dwBufferLength = 4;
        assert_eq!(waveOutPrepareHeader(handle, a, size), 0);
        headers[0].dwBufferLength = 8;
        assert_eq!(waveOutWrite(handle, a, size), MMSYSERR_INVALPARAM);
        headers[0].dwBufferLength = 4;
        headers[1].dwBufferLength = 48_002 * 4;
        assert_eq!(waveOutPrepareHeader(handle, b, size), 0);
        assert_eq!(waveOutWrite(handle, a, size), 0);
        assert_eq!(waveOutWrite(handle, a, size), WAVERR_STILLPLAYING);
        assert_eq!(waveOutPrepareHeader(handle, a, size), WAVERR_STILLPLAYING);
        assert_eq!(waveOutWrite(handle, b, size), 0);
        assert_eq!(waveOutClose(handle), WAVERR_STILLPLAYING);
        assert_eq!(headers[0].dwFlags, 0x40 | WHDR_PREPARED | WHDR_INQUEUE);
        let mut hub = HUB.lock();
        let mut mixer = Mixer::default();
        assert_eq!(mixer.submit(&mut hub, 480, 480, |_| 1), 1);
        assert_eq!(mixer.submit(&mut hub, 480, 480, |_| 0), 0);
        hub.complete_periods(479);
        assert_eq!(hub.waveout_streams[&handle].position, 0);
        let s = hub.waveout_streams.get_mut(&handle).unwrap();
        s.callback = 1;
        s.callback_flags = CALLBACK_FUNCTION;
        s.delivery = Some((0, 1));
        hub.complete_periods(480);
        assert_eq!(hub.waveout_streams[&handle].position, 480);
        assert_eq!(
            hub.waveout_streams[&handle].payloads[0].bytes.len(),
            48_002 * 4
        );
        drop(hub);
        assert_eq!(waveOutReset(handle), 0);
        assert_eq!(waveOutReset(handle), 0);
        assert_eq!(waveOutClose(handle), WAVERR_STILLPLAYING);
        let mut hub = HUB.lock();
        let s = hub.waveout_streams.get_mut(&handle).unwrap();
        assert_eq!(s.position, 0);
        assert_eq!(s.callbacks, [a, b]);
        assert_eq!(
            headers.map(|h| h.dwFlags),
            [0x40 | WHDR_PREPARED | WHDR_DONE; 2]
        );
        s.callbacks.clear();
        s.callback = 0;
        s.delivery = None;
        hub.worker_running = false;
        drop(hub);
        assert_eq!(waveOutUnprepareHeader(handle, a, size), 0);
        assert_eq!(waveOutClose(handle), 0);
        let old = handle;
        assert_eq!(
            waveOutOpen(
                &mut handle as *mut _ as u64,
                0,
                &format as *const _ as u64,
                0,
                0,
                0
            ),
            0
        );
        assert_ne!(old, handle);
        assert_eq!(waveOutClose(old), MMSYSERR_INVALHANDLE);
        assert_eq!(waveOutClose(handle), 0);
    }
}
