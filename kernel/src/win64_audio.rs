//! Win64 WASAPI (`mmdevapi.dll`) COM vtables and `winmm!waveOut*` audio bridge
//! over AluminOS's native kernel audio backends (`audio_session`, HDA, USB audio, Virtio-snd).
#![allow(non_snake_case)]

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use aluminos_scheduler::Thread;
use aluminos_win64::audio::{
    AUDCLNT_E_NOT_INITIALIZED, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDIOCLOCK_CHARACTERISTIC_FIXED_FREQ, CALLBACK_EVENT,
    CALLBACK_FUNCTION, CALLBACK_TYPEMASK, CLSID_MMDeviceEnumerator, DEFAULT_DEVICE_ID,
    DEFAULT_DEVICE_NAME, DEFAULT_DEVICE_PERIOD_HNS, DEVICE_STATE_ACTIVE, E_ACCESSDENIED, E_ALL,
    E_CAPTURE, E_INVALIDARG, E_NOINTERFACE, E_NOTFOUND, E_OUTOFMEMORY, E_POINTER, E_RENDER,
    IID_IAudioClient, IID_IAudioClient2, IID_IAudioClient3, IID_IAudioClock,
    IID_IAudioRenderClient, IID_IAudioStreamVolume, IID_IMMDevice, IID_IMMDeviceCollection,
    IID_IMMDeviceEnumerator, IID_IMMEndpoint, IID_IPropertyStore, IID_ISimpleAudioVolume,
    IID_IUnknown, MIN_DEVICE_PERIOD_HNS, MMSYSERR_BADDEVICEID, MMSYSERR_INVALHANDLE,
    MMSYSERR_INVALPARAM, MMSYSERR_NOERROR, MMTIME, NATIVE_SAMPLE_RATE,
    PKEY_AUDIO_ENGINE_DEVICE_FORMAT, PKEY_DEVICE_DESC, PKEY_DEVICE_FRIENDLY_NAME,
    PKEY_DEVICE_INTERFACE_FRIENDLY_NAME, PROPERTYKEY, PROPVARIANT, PcmFormat, S_FALSE, S_OK,
    VT_BLOB, VT_EMPTY, VT_LPWSTR, WAVE_FORMAT_EXTENSIBLE, WAVE_FORMAT_QUERY, WAVE_MAPPER,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEHDR, WAVEOUTCAPSA, WAVEOUTCAPSW, WAVERR_BADFORMAT,
    WAVERR_STILLPLAYING, WHDR_DONE, WHDR_INQUEUE, WOM_CLOSE, WOM_DONE, WOM_OPEN,
    WasapiStreamState, WaveOutStreamState,
};
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
}

struct ComEntry {
    ref_count: u32,
    guest_ptr: u64,
    kind: ComKind,
}

static WA_EPOCH: AtomicU64 = AtomicU64::new(1);

struct WasapiStreamEntry {
    ref_count: u32,
    wa_slot: Option<(usize, u64)>,
    state: WasapiStreamState,
}

impl WasapiStreamEntry {
    fn close_derpl(&mut self) {
        if let Some((slot, epoch)) = self.wa_slot.take() {
            let _ = crate::derpl_bridge::wa_stop(slot, epoch);
            let _ = crate::derpl_bridge::wa_close(slot, epoch);
        }
    }
}

#[derive(Clone, Copy)]
struct PendingWaveCallback {
    proc_addr: u64,
    hwo: u64,
    instance: u64,
    hdr_ptr: u64,
    msg: u32,
}

struct AudioHub {
    next_com_id: u64,
    next_stream_id: u64,
    next_wave_handle: u64,
    com_objects: BTreeMap<u64, ComEntry>,
    wasapi_streams: BTreeMap<u64, WasapiStreamEntry>,
    waveout_streams: BTreeMap<u64, WaveOutStreamState>,
    pending_wave_callbacks: Vec<PendingWaveCallback>,
}

impl AudioHub {
    const fn new() -> Self {
        Self {
            next_com_id: 1,
            next_stream_id: 1,
            next_wave_handle: 0x4800_0001,
            com_objects: BTreeMap::new(),
            wasapi_streams: BTreeMap::new(),
            waveout_streams: BTreeMap::new(),
            pending_wave_callbacks: Vec::new(),
        }
    }

    fn alloc_com_id(&mut self) -> u64 {
        let id = self.next_com_id;
        self.next_com_id = id.wrapping_add(1).max(1);
        id
    }

    fn alloc_stream_id(&mut self) -> u64 {
        let id = self.next_stream_id;
        self.next_stream_id = id.wrapping_add(1).max(1);
        id
    }

    fn alloc_wave_handle(&mut self) -> u64 {
        let h = self.next_wave_handle;
        self.next_wave_handle = h.wrapping_add(1);
        if self.next_wave_handle < 0x4800_0001 {
            self.next_wave_handle = 0x4800_0001;
        }
        h
    }

    fn has_active_streams(&self) -> bool {
        self.wasapi_streams.values().any(|s| s.state.started)
            || self
                .waveout_streams
                .values()
                .any(|s| !s.paused && (s.ring.buffered_frames() > 0 || !s.queued_headers.is_empty()))
    }
}

static HUB: Mutex<AudioHub> = Mutex::new(AudioHub::new());
static WORKER_RUNNING: AtomicBool = AtomicBool::new(false);
static HW_PUMP_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORKER_GEN: AtomicU64 = AtomicU64::new(1);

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
                NativeBackendKind::Usb => crate::native_usb_audio::aluminos_usb_audio_v1_begin(token),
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
            NativeBackendKind::Usb => crate::native_usb_audio::aluminos_usb_audio_v1_clock(self.token),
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

fn mark_wavehdr_done_in_guest(hdr_ptr: u64) {
    if let Some(flags) = get::<u32>(hdr_ptr.wrapping_add(24)) {
        let updated = (flags & !WHDR_INQUEUE) | WHDR_DONE;
        put(hdr_ptr.wrapping_add(24), updated);
    }
}

fn mix_slice_from_hub(
    my_gen: u64,
    accum_slice: &mut [[i32; 2]],
    target_period: usize,
    now_ns: u64,
    events_to_signal: &mut Vec<u64>,
) -> usize {
    accum_slice.fill([0, 0]);
    let mut max_consumed = 0usize;
    let mut done_hdrs = Vec::new();

    {
        let mut hub = HUB.lock();
        if WORKER_GEN.load(Ordering::Acquire) != my_gen {
            return 0;
        }
        for entry in hub.wasapi_streams.values_mut() {
            if !entry.state.started {
                continue;
            }
            let consumed = entry.state.ring.mix_into(accum_slice);
            if consumed > max_consumed {
                max_consumed = consumed;
            }
            let wake_clock = entry.state.on_hardware_consumed(consumed, now_ns);
            // Keep at least two hardware periods buffered ahead so 10 ms WASAPI
            // games smoothly feed 21.3 ms HDA periods without silence gaps.
            let need_refill = entry.state.ring.buffered_frames() < target_period.saturating_mul(2);
            if (wake_clock || need_refill) && entry.state.event_handle != 0 {
                events_to_signal.push(entry.state.event_handle);
            }
        }

        let mut pending_cbs = Vec::new();
        for (&hwo, stream) in hub.waveout_streams.iter_mut() {
            if stream.paused {
                continue;
            }
            let consumed = stream.ring.mix_into(accum_slice);
            if consumed > max_consumed {
                max_consumed = consumed;
            }
            let completed = stream.collect_completed_headers();
            for hdr_ptr in completed {
                done_hdrs.push(hdr_ptr);
                let cb_type = stream.callback_flags & CALLBACK_TYPEMASK;
                if cb_type == CALLBACK_EVENT && stream.callback != 0 {
                    events_to_signal.push(stream.callback);
                } else if cb_type == CALLBACK_FUNCTION && stream.callback != 0 {
                    pending_cbs.push(PendingWaveCallback {
                        proc_addr: stream.callback,
                        hwo,
                        instance: stream.instance,
                        hdr_ptr,
                        msg: WOM_DONE,
                    });
                }
            }
        }
        hub.pending_wave_callbacks.extend(pending_cbs);
    }

    if WORKER_GEN.load(Ordering::Acquire) == my_gen {
        for hdr_ptr in done_hdrs {
            mark_wavehdr_done_in_guest(hdr_ptr);
        }
    }

    max_consumed
}

fn pace_streams_without_hardware(my_gen: u64, now_ns: u64, events_to_signal: &mut Vec<u64>) {
    let mut done_hdrs = Vec::new();
    {
        let mut hub = HUB.lock();
        if WORKER_GEN.load(Ordering::Acquire) != my_gen {
            return;
        }
        for entry in hub.wasapi_streams.values_mut() {
            if entry.state.advance_wall_clock(now_ns) && entry.state.event_handle != 0 {
                events_to_signal.push(entry.state.event_handle);
            }
        }
        let mut pending_cbs = Vec::new();
        for (&hwo, stream) in hub.waveout_streams.iter_mut() {
            let completed = stream.advance_wall_clock(now_ns);
            for hdr_ptr in completed {
                done_hdrs.push(hdr_ptr);
                let cb_type = stream.callback_flags & CALLBACK_TYPEMASK;
                if cb_type == CALLBACK_EVENT && stream.callback != 0 {
                    events_to_signal.push(stream.callback);
                } else if cb_type == CALLBACK_FUNCTION && stream.callback != 0 {
                    pending_cbs.push(PendingWaveCallback {
                        proc_addr: stream.callback,
                        hwo,
                        instance: stream.instance,
                        hdr_ptr,
                        msg: WOM_DONE,
                    });
                }
            }
        }
        hub.pending_wave_callbacks.extend(pending_cbs);
    }
    if WORKER_GEN.load(Ordering::Acquire) == my_gen {
        for hdr_ptr in done_hdrs {
            mark_wavehdr_done_in_guest(hdr_ptr);
        }
    }
}

unsafe extern "C" fn audio_pump_worker(arg: *mut c_void) -> *mut c_void {
    let my_gen = arg as usize as u64;
    let wait_tok = aluminos_scheduler::WaitToken::new().ok();
    let mut sink: Option<ActiveNativeSink> = None;
    let mut accum: Vec<[i32; 2]> = Vec::new();
    let mut staged_frames: usize = 0;
    let mut starve_ticks: u32 = 0;
    let mut period_pcm: Vec<i16> = Vec::new();
    let mut events_to_signal: Vec<u64> = Vec::new();
    let mut idle_ticks: u32 = 0;

    loop {
        if WORKER_GEN.load(Ordering::Acquire) != my_gen {
            break;
        }
        let active = HUB.lock().has_active_streams();
        if !active {
            idle_ticks = idle_ticks.saturating_add(1);
            if idle_ticks >= 250 {
                // ~1 second of inactivity: retire hardware lease and exit worker.
                break;
            }
        } else {
            idle_ticks = 0;
        }

        let now_ns = rt::now_ns();
        events_to_signal.clear();

        if active && sink.is_none() {
            if let Some(opened) = ActiveNativeSink::try_open() {
                accum.resize(opened.period_frames, [0, 0]);
                staged_frames = 0;
                starve_ticks = 0;
                period_pcm.resize(opened.period_frames * 2, 0);
                HW_PUMP_ACTIVE.store(true, Ordering::Release);
                sink = Some(opened);
            }
        }

        if let Some(hw) = sink.as_ref() {
            let clk = hw.clock();
            if clk.status == 2 {
                // Backend faulted; drop sink and fall back cleanly.
                HW_PUMP_ACTIVE.store(false, Ordering::Release);
                staged_frames = 0;
                starve_ticks = 0;
                if let Some(old) = sink.take() {
                    old.close();
                }
                pace_streams_without_hardware(my_gen, now_ns, &mut events_to_signal);
            } else {
                // Pull continuous audio into the staging buffer even before
                // submitting so 10 ms WASAPI periods coalesce seamlessly into
                // 21.3 ms HDA periods without silence padding.
                let mut writable = clk.writable != 0;
                for _ in 0..4 {
                    if staged_frames < hw.period_frames {
                        let got = mix_slice_from_hub(
                            my_gen,
                            &mut accum[staged_frames..hw.period_frames],
                            hw.period_frames,
                            now_ns,
                            &mut events_to_signal,
                        );
                        if got > 0 {
                            staged_frames += got;
                            starve_ticks = 0;
                        } else if staged_frames > 0 {
                            starve_ticks = starve_ticks.saturating_add(1);
                        }
                    }
                    let ready_to_submit = staged_frames >= hw.period_frames
                        || (staged_frames > 0 && starve_ticks >= 3);
                    if writable && ready_to_submit {
                        if staged_frames < hw.period_frames {
                            accum[staged_frames..hw.period_frames].fill([0, 0]);
                        }
                        for i in 0..hw.period_frames {
                            period_pcm[i * 2] = accum[i][0]
                                .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                                as i16;
                            period_pcm[i * 2 + 1] = accum[i][1]
                                .clamp(i32::from(i16::MIN), i32::from(i16::MAX))
                                as i16;
                        }
                        staged_frames = 0;
                        starve_ticks = 0;
                        let _ = hw.submit(&period_pcm);
                        writable = hw.clock().writable != 0;
                    } else {
                        break;
                    }
                }
            }
        } else if active {
            pace_streams_without_hardware(my_gen, now_ns, &mut events_to_signal);
        }

        for ev in events_to_signal.drain(..) {
            let _ = rt::set_event(ev);
        }

        let deadline = rt::now_ns().saturating_add(PUMP_SLEEP_NS);
        if let (Some(tok), Ok(home)) = (&wait_tok, crate::browser_smp::homes().current()) {
            let _ = home.wait(tok, Some(deadline), &mut || {
                WORKER_GEN.load(Ordering::Acquire) == my_gen
            });
        } else if let Ok(home) = crate::browser_smp::homes().current() {
            home.yield_now();
        } else {
            break;
        }
    }

    HW_PUMP_ACTIVE.store(false, Ordering::Release);
    if let Some(old) = sink.take() {
        old.close();
    }
    WORKER_RUNNING.store(false, Ordering::Release);
    ptr::null_mut()
}

fn ensure_pump_worker() {
    if WORKER_RUNNING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let audio_home = crate::audio_session::worker_home();
    let gen_arg = WORKER_GEN.load(Ordering::Acquire) as usize as *mut c_void;
    let mut pt = ptr::null_mut();
    let status = crate::browser_guest::with_win64_creation_home(audio_home, || {
        // SAFETY: spawns a detached kernel audio pump worker pinned to `audio_session::worker_home()`.
        unsafe {
            let rc = aluminos_libc_thread_create(
                AUDIO_WORKER_STACK_BYTES,
                audio_pump_worker,
                gen_arg,
                &mut pt,
            );
            if rc == 0 && !pt.is_null() {
                let _ = pthread_detach(pt);
            }
            rc
        }
    });
    if status != 0 {
        WORKER_RUNNING.store(false, Ordering::Release);
    }
}

fn flush_pending_wave_callbacks(teb: u64) {
    if teb == 0 {
        return;
    }
    let pending = {
        let mut hub = HUB.lock();
        if hub.pending_wave_callbacks.is_empty() {
            return;
        }
        core::mem::take(&mut hub.pending_wave_callbacks)
    };
    for cb in pending {
        callback(cb.proc_addr, [cb.hwo, u64::from(cb.msg), cb.instance, cb.hdr_ptr], teb);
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

fn read_pcm_format(p_format: u64) -> Result<PcmFormat, u32> {
    let Some(wfx) = get::<WAVEFORMATEX>(p_format) else {
        return Err(E_POINTER);
    };
    let tag = { wfx.wFormatTag };
    let ext = if tag == WAVE_FORMAT_EXTENSIBLE {
        get::<WAVEFORMATEXTENSIBLE>(p_format)
    } else {
        None
    };
    PcmFormat::from_waveformatex(&wfx, ext.as_ref())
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
        | ComKind::AudioStreamVolume { stream_id } = kind
        {
            if let Some(stream) = hub.wasapi_streams.get_mut(&stream_id) {
                stream.ref_count = stream.ref_count.saturating_add(1);
            }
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
    if this == 0 {
        return None;
    }
    get::<u64>(this.wrapping_add(8))
}

fn com_stream_id(this: u64) -> Option<u64> {
    let id = com_id_from_this(this)?;
    let hub = HUB.lock();
    match hub.com_objects.get(&id)?.kind {
        ComKind::AudioClient { stream_id }
        | ComKind::AudioRenderClient { stream_id }
        | ComKind::AudioClock { stream_id }
        | ComKind::SimpleAudioVolume { stream_id }
        | ComKind::AudioStreamVolume { stream_id } => Some(stream_id),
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
            let removed = hub.com_objects.remove(&obj_id).unwrap();
            let mut buf_to_free = 0u64;
            if let ComKind::AudioClient { stream_id }
            | ComKind::AudioRenderClient { stream_id }
            | ComKind::AudioClock { stream_id }
            | ComKind::SimpleAudioVolume { stream_id }
            | ComKind::AudioStreamVolume { stream_id } = removed.kind
            {
                let remove_stream = if let Some(stream) = hub.wasapi_streams.get_mut(&stream_id) {
                    stream.ref_count = stream.ref_count.saturating_sub(1);
                    stream.ref_count == 0
                } else {
                    false
                };
                if remove_stream {
                    if let Some(mut stream) = hub.wasapi_streams.remove(&stream_id) {
                        stream.close_derpl();
                        buf_to_free = stream.state.guest_buf_ptr;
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

fn enum_audio_endpoints(
    _this: u64,
    data_flow: u32,
    state_mask: u32,
    pp_devices: u64,
) -> u32 {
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

fn get_default_audio_endpoint(
    _this: u64,
    data_flow: u32,
    role: u32,
    pp_endpoint: u64,
) -> u32 {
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
            let sid = hub.alloc_stream_id();
            let epoch = WA_EPOCH.fetch_add(1, Ordering::AcqRel);
            let slot = (sid as usize).wrapping_sub(1) % 32;
            let wa_slot = if crate::derpl_bridge::wa_open(slot, epoch) == 0 {
                Some((slot, epoch))
            } else {
                None
            };
            hub.wasapi_streams.insert(
                sid,
                WasapiStreamEntry {
                    ref_count: 0,
                    wa_slot,
                    state: WasapiStreamState::new(),
                },
            );
            sid
        };
        let vtbl = core::ptr::addr_of!(AUDIO_CLIENT_VTABLE) as u64;
        match create_com_object(vtbl, ComKind::AudioClient { stream_id }) {
            Some(ptr) => {
                put(pp_interface, ptr);
                S_OK
            }
            None => {
                HUB.lock().wasapi_streams.remove(&stream_id);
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
        let staging_bytes = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
                return E_POINTER;
            };
            match entry.state.initialize(
                share_mode,
                stream_flags,
                hns_buffer_duration,
                hns_periodicity,
                format,
            ) {
                Ok(bytes) => bytes,
                Err(hr) => return hr,
            }
        };
        let guest_buf = rt::alloc(staging_bytes.max(64), true);
        if guest_buf == 0 {
            return E_OUTOFMEMORY;
        }
        let buf_frames = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
                drop(hub);
                rt::free(guest_buf);
                return E_POINTER;
            };
            entry.state.guest_buf_ptr = guest_buf;
            if let Some((slot, epoch)) = entry.wa_slot {
                let _ = crate::derpl_bridge::wa_initialize(slot, epoch, entry.state.buffer_frames);
            }
            entry.state.buffer_frames
        };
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
        if !entry.state.initialized {
            return AUDCLNT_E_NOT_INITIALIZED;
        }
        put(p_num_buffer_frames, entry.state.buffer_frames);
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
        if !entry.state.initialized {
            return AUDCLNT_E_NOT_INITIALIZED;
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
        let now_ns = rt::now_ns();
        let hw_active = HW_PUMP_ACTIVE.load(Ordering::Acquire);
        let (result, event_to_fire) = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
                return E_POINTER;
            };
            let mut ev = 0u64;
            if !hw_active && entry.state.advance_wall_clock(now_ns) {
                ev = entry.state.event_handle;
            }
            (entry.state.current_padding(), ev)
        };
        if event_to_fire != 0 {
            let _ = rt::set_event(event_to_fire);
        }
        match result {
            Ok(padding) => {
                put(p_num_padding_frames, padding);
                S_OK
            }
            Err(hr) => hr,
        }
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
        let now_ns = rt::now_ns();
        let initial_event = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
                return E_POINTER;
            };
            if let Err(hr) = entry.state.start(now_ns) {
                return hr;
            }
            if let Some((slot, epoch)) = entry.wa_slot {
                let _ = crate::derpl_bridge::wa_start(slot, epoch);
            }
            if (entry.state.stream_flags & AUDCLNT_STREAMFLAGS_EVENTCALLBACK) != 0 {
                entry.state.event_handle
            } else {
                0
            }
        };
        ensure_pump_worker();
        if initial_event != 0 {
            let _ = rt::set_event(initial_event);
        }
        S_OK
    })
}

fn audio_client_stop(this: u64) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let now_ns = rt::now_ns();
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        match entry.state.stop(now_ns) {
            Ok(()) => {
                if let Some((slot, epoch)) = entry.wa_slot {
                    let _ = crate::derpl_bridge::wa_stop(slot, epoch);
                }
                S_OK
            }
            Err(hr) => hr,
        }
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
        match entry.state.reset() {
            Ok(()) => {
                if let Some((slot, epoch)) = entry.wa_slot {
                    let _ = crate::derpl_bridge::wa_reset(slot, epoch);
                }
                S_OK
            }
            Err(hr) => hr,
        }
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
        match entry.state.set_event_handle(event_handle) {
            Ok(()) => S_OK,
            Err(hr) => hr,
        }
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
            .is_some_and(|e| e.state.initialized);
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
        } else {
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
        (i64::from(period_in_frames) * 10_000_000) / i64::from(format.sample_rate)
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
    put(pp_data, 0u64);
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let now_ns = rt::now_ns();
        let hw_active = HW_PUMP_ACTIVE.load(Ordering::Acquire);
        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        if !hw_active {
            let _ = entry.state.advance_wall_clock(now_ns);
        }
        if let Err(hr) = entry.state.begin_get_buffer(num_frames_requested) {
            return hr;
        }
        put(pp_data, entry.state.guest_buf_ptr);
        S_OK
    })
}

fn render_client_release_buffer(this: u64, num_frames_written: u32, dw_flags: u32) -> u32 {
    kernel(|_| {
        let Some(stream_id) = com_stream_id(this) else {
            return E_POINTER;
        };
        let (buf_ptr, byte_len) = {
            let hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get(&stream_id) else {
                return E_POINTER;
            };
            let bytes = (num_frames_written as usize)
                .saturating_mul(entry.state.format.bytes_per_frame())
                .min(entry.state.guest_buf_bytes);
            (entry.state.guest_buf_ptr, bytes)
        };

        let mut staging = vec![0u8; byte_len];
        if byte_len > 0 && !read_bytes(buf_ptr, &mut staging) {
            return E_POINTER;
        }

        let mut hub = HUB.lock();
        let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
            return E_POINTER;
        };
        match entry
            .state
            .release_buffer(num_frames_written, dw_flags, &staging)
        {
            Ok(()) => S_OK,
            Err(hr) => hr,
        }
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
        put(pu64_frequency, u64::from(entry.state.format.sample_rate));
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
        let now_ns = rt::now_ns();
        let hw_active = HW_PUMP_ACTIVE.load(Ordering::Acquire);
        let (_, pos, qpc) = {
            let mut hub = HUB.lock();
            let Some(entry) = hub.wasapi_streams.get_mut(&stream_id) else {
                return E_POINTER;
            };
            if !hw_active {
                let _ = entry.state.advance_wall_clock(now_ns);
            }
            entry.state.clock_position(now_ns)
        };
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
        match entry.state.set_master_volume(f_level) {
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
        put(pf_level, entry.state.master_volume);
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
        entry.state.muted = b_mute != 0;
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
        put(pb_mute, i32::from(entry.state.muted));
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
        put(pdw_count, u32::from(entry.state.format.channels));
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
        match entry.state.set_channel_volume(dw_index, f_level) {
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
        if dw_index >= u32::from(entry.state.format.channels) {
            return E_INVALIDARG;
        }
        put(pf_level, entry.state.channel_volumes[dw_index as usize]);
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
        if dw_count != u32::from(entry.state.format.channels) {
            return E_INVALIDARG;
        }
        for i in 0..dw_count {
            let Some(v) = get::<f32>(pf_volumes.wrapping_add(u64::from(i) * 4)) else {
                return E_POINTER;
            };
            if let Err(hr) = entry.state.set_channel_volume(i, v) {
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
        if dw_count != u32::from(entry.state.format.channels) {
            return E_INVALIDARG;
        }
        for i in 0..dw_count {
            put(
                pf_volumes.wrapping_add(u64::from(i) * 4),
                entry.state.channel_volumes[i as usize],
            );
        }
        S_OK
    })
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
            let _ = rt::set_event(cb);
        }
        CALLBACK_FUNCTION => {
            if teb != 0 {
                callback(cb, [hwo, u64::from(msg), instance, param1], teb);
            }
        }
        _ => {}
    }
}

fn advance_wave_stream_if_no_hw(hwo: u64, teb: u64) {
    if !HW_PUMP_ACTIVE.load(Ordering::Acquire) {
        let now_ns = rt::now_ns();
        let (done_hdrs, cb_flags, cb, instance) = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return;
            };
            let done = stream.advance_wall_clock(now_ns);
            (done, stream.callback_flags, stream.callback, stream.instance)
        };
        for hdr_ptr in done_hdrs {
            mark_wavehdr_done_in_guest(hdr_ptr);
            deliver_wave_callback(teb, cb_flags, cb, hwo, WOM_DONE, instance, hdr_ptr);
        }
    }
    flush_pending_wave_callbacks(teb);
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
        let hwo = {
            let mut hub = HUB.lock();
            let h = hub.alloc_wave_handle();
            hub.waveout_streams.insert(
                h,
                WaveOutStreamState::new(format, dw_callback, dw_instance, fdw_open),
            );
            h
        };
        put(phwo, hwo);
        crate::application_runtime::log_line(format_args!(
            "AluminOS: win64-waveout-open hwo={hwo:#x} rate={} ch={} align={}",
            format.sample_rate, format.channels, format.block_align
        ));
        deliver_wave_callback(teb, fdw_open, dw_callback, hwo, WOM_OPEN, dw_instance, 0);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutPrepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    if pwh == 0 || (cbwh as usize) < core::mem::size_of::<WAVEHDR>() {
        return MMSYSERR_INVALPARAM;
    }
    let Some(mut hdr) = get::<WAVEHDR>(pwh) else {
        return MMSYSERR_INVALPARAM;
    };
    kernel(|_| {
        let rc = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            stream.prepare_header(pwh, &mut hdr)
        };
        if rc == MMSYSERR_NOERROR {
            put(pwh, hdr);
        }
        rc
    })
}

pub(crate) fn waveOutUnprepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    if pwh == 0 || (cbwh as usize) < core::mem::size_of::<WAVEHDR>() {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|teb| {
        advance_wave_stream_if_no_hw(hwo, teb);
        let Some(mut hdr) = get::<WAVEHDR>(pwh) else {
            return MMSYSERR_INVALPARAM;
        };
        let rc = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            stream.unprepare_header(pwh, &mut hdr)
        };
        if rc == MMSYSERR_NOERROR {
            put(pwh, hdr);
        }
        rc
    })
}

pub(crate) fn waveOutWrite(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    if pwh == 0 || (cbwh as usize) < core::mem::size_of::<WAVEHDR>() {
        return MMSYSERR_INVALPARAM;
    }
    let Some(mut hdr) = get::<WAVEHDR>(pwh) else {
        return MMSYSERR_INVALPARAM;
    };
    kernel(|teb| {
        advance_wave_stream_if_no_hw(hwo, teb);
        let len = (hdr.dwBufferLength as usize).min(4 * 1024 * 1024);
        let mut pcm = vec![0u8; len];
        if len > 0 && !read_bytes(hdr.lpData, &mut pcm) {
            return MMSYSERR_INVALPARAM;
        }
        let now_ns = rt::now_ns();
        let rc = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            match stream.write_header(pwh, &mut hdr, &pcm, now_ns) {
                Ok(()) => MMSYSERR_NOERROR,
                Err(code) => code,
            }
        };
        if rc == MMSYSERR_NOERROR {
            put(pwh, hdr);
            ensure_pump_worker();
        }
        rc
    })
}

pub(crate) fn waveOutReset(hwo: u64) -> u32 {
    kernel(|teb| {
        let (done_hdrs, cb_flags, cb, instance) = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            let done = stream.reset();
            (done, stream.callback_flags, stream.callback, stream.instance)
        };
        for hdr_ptr in done_hdrs {
            mark_wavehdr_done_in_guest(hdr_ptr);
            deliver_wave_callback(teb, cb_flags, cb, hwo, WOM_DONE, instance, hdr_ptr);
        }
        flush_pending_wave_callbacks(teb);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutClose(hwo: u64) -> u32 {
    kernel(|teb| {
        advance_wave_stream_if_no_hw(hwo, teb);
        let (cb_flags, cb, instance) = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            if !stream.can_close() {
                return WAVERR_STILLPLAYING;
            }
            let removed = hub.waveout_streams.remove(&hwo).unwrap();
            (removed.callback_flags, removed.callback, removed.instance)
        };
        deliver_wave_callback(teb, cb_flags, cb, hwo, WOM_CLOSE, instance, 0);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutPause(hwo: u64) -> u32 {
    kernel(|teb| {
        let now_ns = rt::now_ns();
        let (done_hdrs, cb_flags, cb, instance) = {
            let mut hub = HUB.lock();
            let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
                return MMSYSERR_INVALHANDLE;
            };
            let done = stream.pause(now_ns);
            (done, stream.callback_flags, stream.callback, stream.instance)
        };
        for hdr_ptr in done_hdrs {
            mark_wavehdr_done_in_guest(hdr_ptr);
            deliver_wave_callback(teb, cb_flags, cb, hwo, WOM_DONE, instance, hdr_ptr);
        }
        flush_pending_wave_callbacks(teb);
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutRestart(hwo: u64) -> u32 {
    kernel(|_| {
        let now_ns = rt::now_ns();
        let mut hub = HUB.lock();
        let Some(stream) = hub.waveout_streams.get_mut(&hwo) else {
            return MMSYSERR_INVALHANDLE;
        };
        stream.restart(now_ns);
        drop(hub);
        ensure_pump_worker();
        MMSYSERR_NOERROR
    })
}

pub(crate) fn waveOutGetPosition(hwo: u64, pmmt: u64, cbmmt: u32) -> u32 {
    if pmmt == 0 || (cbmmt as usize) < core::mem::size_of::<MMTIME>() {
        return MMSYSERR_INVALPARAM;
    }
    let Some(req) = get::<MMTIME>(pmmt) else {
        return MMSYSERR_INVALPARAM;
    };
    kernel(|teb| {
        advance_wave_stream_if_no_hw(hwo, teb);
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
    WORKER_GEN.fetch_add(1, Ordering::AcqRel);
    HW_PUMP_ACTIVE.store(false, Ordering::Release);
    let mut hub = HUB.lock();
    hub.com_objects.clear();
    for (_, mut stream) in core::mem::take(&mut hub.wasapi_streams) {
        stream.close_derpl();
    }
    hub.waveout_streams.clear();
    hub.pending_wave_callbacks.clear();
    hub.next_com_id = 1;
    hub.next_stream_id = 1;
    hub.next_wave_handle = 0x4800_0001;
}

#[allow(dead_code)]
pub(crate) fn reset_process_state() {
    reset_process();
}

/// Convenience symbol lookup for `winmm.dll` `waveOut*` exports.
pub(crate) fn resolve_audio_symbol(dll: &str, name: &str) -> Option<u64> {
    aluminos_win64::win64_audio_exports!(native_address, aluminos_win64::extended_abi::canonical_system_dll(dll), name)
}

#[allow(dead_code)]
pub(crate) const NATIVE_BRIDGE_SAMPLE_RATE: u32 = NATIVE_SAMPLE_RATE;
