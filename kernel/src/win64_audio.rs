//! Win64 WASAPI vtables, guest buffers and native audio submission.
#![allow(non_snake_case)]

use alloc::vec::Vec;
use aluminos_scheduler::Thread;
use aluminos_win64::{audio::*, derpl_ffi::audio_wasapi::*};
use core::ptr;
use core::sync::atomic::{AtomicUsize, Ordering};
use spin::Mutex;

use crate::arch::win64::{win64_fn, win64_fn_ty};
use crate::win64_extended::{callback, copy, get, kernel, put, read_bytes, wide};
use crate::win64_runtime::cp2077 as rt;

const AUDIO_WORKER_STACK_BYTES: usize = 512 * 1024;
const USB_VIRTIO_PERIOD_FRAMES: usize = 480;
const MAX_HEADER_BYTES: usize = 4 * 1024 * 1024;

fn pcm_bytes(len: usize) -> Option<Vec<u8>> {
    let mut pcm = Vec::new();
    pcm.try_reserve_exact(len).ok()?;
    pcm.resize(len, 0);
    Some(pcm)
}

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

fn yield_audio() {
    if let Ok(home) = crate::browser_smp::homes().current() {
        home.yield_now();
    } else {
        core::hint::spin_loop();
    }
}

struct Worker {
    running: bool,
    starting: bool,
    resetting: bool,
    processes: Vec<u32>,
}

static PUMP_ID: AtomicUsize = AtomicUsize::new(0);

/// Device admission checks the scheduler identity without taking WORKER.
pub(crate) fn is_pump_worker(id: usize) -> bool {
    id != 0 && PUMP_ID.load(Ordering::Acquire) == id
}

impl Worker {
    fn stopped(&mut self, id: usize) {
        debug_assert!(is_pump_worker(id));
        PUMP_ID.store(0, Ordering::Release);
        self.running = false;
    }
}

static WORKER: Mutex<Worker> = Mutex::new(Worker {
    running: false,
    starting: false,
    resetting: false,
    processes: Vec::new(),
});

// The runtime tears down the primary process and all children in one pass.
fn admit(pid: u32) -> Option<spin::MutexGuard<'static, Worker>> {
    let mut worker = WORKER.lock();
    if worker.resetting {
        return None;
    }
    if !worker.processes.contains(&pid) {
        worker.processes.push(pid);
    }
    Some(worker)
}

fn deliver(n: Notice, teb: u64) {
    if n.callback == 0 {
        return;
    }
    match n.mode {
        CALLBACK_EVENT => {
            rt::set_event_for_pid(n.pid, n.callback);
        }
        CALLBACK_FUNCTION if teb != 0 => {
            callback(
                n.callback,
                [n.handle, u64::from(n.message), n.instance, n.key, 0],
                teb,
            );
        }
        _ => {}
    }
    wau_delivered(n);
}

// Publish INQUEUE before the worker can write DONE for the same header.
static HEADERS: Mutex<()> = Mutex::new(());

fn flush_pending_wave_callbacks(teb: u64) {
    let pid = if teb == 0 { 0 } else { rt::pid() };
    loop {
        {
            let _guard = HEADERS.lock();
            loop {
                let n = wau_wave_flags();
                if n.key == 0 {
                    break;
                }
                let ok = rt::is_overlapped_writable(n.pid, n.key, size_of::<WAVEHDR>()) && {
                    let field = n.key + core::mem::offset_of!(WAVEHDR, dwFlags) as u64;
                    get::<u32>(field).is_some_and(|flags| put(field, wau_done_flags(flags)))
                };
                wau_wave_ack(n, ok);
            }
        }
        let n = wau_callback(pid, teb);
        if n.message == 0 {
            break;
        }
        deliver(n, teb);
    }
}

fn audio_pump_worker(_: usize) {
    let id = crate::smp_runtime::homes()
        .current()
        .expect("audio worker home")
        .current_id()
        .get() as usize;
    PUMP_ID.store(id, Ordering::Release);
    let wait_tok = aluminos_scheduler::WaitToken::new().ok();
    let mut sink: Option<ActiveNativeSink> = None;
    let mut fault = false;
    loop {
        let worker = WORKER.lock();
        if worker.starting {
            drop(worker);
            yield_audio();
            continue;
        }
        let resetting = worker.resetting;
        drop(worker);
        if resetting {
            if let Some(old) = sink.take() {
                old.close();
            }
            WORKER.lock().stopped(id);
            return;
        }
        if sink.is_none() && !fault && wau_active() {
            sink = ActiveNativeSink::try_open();
        }
        let mut clock = Clock::default();
        if let Some(hw) = &sink {
            let c = hw.clock();
            clock.played = c.played_frames;
            clock.next = c.next_frame;
            clock.writable = c.writable;
            clock.period = hw.period_frames as u32;
            clock.status = c.status;
        }
        clock.now = rt::now_ns();
        let reply = safe::wau_pump(clock, &mut |pcm| {
            sink.as_ref().map_or(2, |hw| hw.submit(pcm))
        });
        if reply.kind != 0 {
            if let Some(old) = sink.take() {
                old.close();
            }
            fault = reply.kind == 1;
            if reply.kind == 2 {
                let mut worker = WORKER.lock();
                if !wau_active() {
                    worker.stopped(id);
                    return;
                }
            }
        }
        loop {
            let n = wau_event(clock.now);
            if n.callback == 0 {
                break;
            }
            deliver(n, 0);
        }
        flush_pending_wave_callbacks(0);
        if let (Some(tok), Ok(home)) = (&wait_tok, crate::browser_smp::homes().current()) {
            let _ = home.wait(tok, Some(reply.value), &mut || true);
        } else {
            yield_audio();
        }
    }
}

// Hold admission across the engine call so an idle worker cannot exit mid-start.
fn with_worker<T>(start: impl FnOnce(bool) -> T) -> T {
    loop {
        let mut w = WORKER.lock();
        if w.resetting {
            return start(false);
        }
        if w.starting {
            drop(w);
            yield_audio();
            continue;
        }
        if w.running {
            return start(true);
        }
        w.starting = true;
        w.running = true;
        break;
    }
    let started = crate::audio_session::worker_home().is_some_and(|home| {
        crate::native_threads::spawn_pinned(home, AUDIO_WORKER_STACK_BYTES, audio_pump_worker, 0)
            .is_ok()
    });
    let mut w = WORKER.lock();
    w.starting = false;
    w.running = started;
    start(w.running && !w.resetting)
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

fn format_bytes(address: u64) -> Vec<u8> {
    let pid = rt::pid();
    if !readable(pid, address, size_of::<WAVEFORMATEX>()) {
        return Vec::new();
    }
    let size = if get::<u16>(address) == Some(WAVE_FORMAT_EXTENSIBLE) {
        size_of::<WAVEFORMATEXTENSIBLE>()
    } else {
        size_of::<WAVEFORMATEX>()
    };
    if !readable(pid, address, size) {
        return Vec::new();
    }
    let mut bytes = alloc::vec![0; size];
    read_bytes(address, &mut bytes);
    bytes
}

fn guest_bytes(bytes: &[u8]) -> u64 {
    let addr = rt::alloc(bytes.len(), false);
    copy(addr, bytes);
    addr
}

fn device_text(name: bool) -> u64 {
    let mut bytes = [0; 128];
    if wau_device_text(name, &mut bytes) != 0 {
        return 0;
    }
    let len = bytes.chunks_exact(2).position(|p| p == [0, 0]).unwrap() + 1;
    guest_bytes(&bytes[..2 * len])
}

fn write<T: Copy>(out: u64, value: T) -> u32 {
    if put(out, value) { S_OK } else { E_POINTER }
}

fn allocated(out: u64, addr: u64) -> u32 {
    put(out, addr);
    if addr == 0 { E_OUTOFMEMORY } else { S_OK }
}

fn identify(id: [u8; 16]) -> u32 {
    wau_iid(
        u64::from_le_bytes(id[..8].try_into().unwrap()),
        u64::from_le_bytes(id[8..].try_into().unwrap()),
    )
}

// Keep a client allocation alive while a render request copies its guest bytes.
static RENDER_COPY: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn object_id(this: u64) -> u64 {
    if this < 0x10000 || this.checked_add(16).is_none() {
        return 0;
    }
    get(this + 8).unwrap_or(0)
}

fn vtable(kind: u32) -> u64 {
    match kind {
        2 => ptr::addr_of!(ENUMERATOR_VTABLE) as u64,
        3 => ptr::addr_of!(DEVICE_COLLECTION_VTABLE) as u64,
        4 => ptr::addr_of!(DEVICE_VTABLE) as u64,
        5 => ptr::addr_of!(ENDPOINT_VTABLE) as u64,
        6 => ptr::addr_of!(PROPERTY_STORE_VTABLE) as u64,
        7 => ptr::addr_of!(AUDIO_CLIENT_VTABLE) as u64,
        8 => ptr::addr_of!(AUDIO_RENDER_CLIENT_VTABLE) as u64,
        9 => ptr::addr_of!(AUDIO_CLOCK_VTABLE) as u64,
        10 => ptr::addr_of!(SIMPLE_AUDIO_VOLUME_VTABLE) as u64,
        11 => ptr::addr_of!(AUDIO_STREAM_VOLUME_VTABLE) as u64,
        12 => ptr::addr_of!(AUDIO_SESSION_CONTROL_VTABLE) as u64,
        _ => unreachable!(),
    }
}

fn object(create: impl FnOnce(u32, u64) -> Reply) -> Result<u64, u32> {
    let pid = rt::pid();
    let _admission = admit(pid).ok_or(E_OUTOFMEMORY)?;
    let guest = rt::alloc(16, true);
    let r = create(pid, guest);
    if r.status != 0 || r.extra != guest {
        if guest != 0 {
            rt::free(guest);
        }
        if r.status != 0 {
            return Err(r.status);
        }
    } else {
        put(guest, [vtable(r.kind), r.value]);
    }
    Ok(r.extra)
}

fn output_object(out: u64, create: impl FnOnce(u32, u64) -> Reply) -> u32 {
    if !put(out, 0u64) {
        return E_POINTER;
    }
    match object(create) {
        Ok(addr) => write(out, addr),
        Err(hr) => hr,
    }
}

fn interface(out: u64, riid: u64, create: impl FnOnce(u32, u32, u64) -> Reply) -> u32 {
    kernel(|_| {
        let Some(id) = get::<[u8; 16]>(riid) else {
            put(out, 0u64);
            return E_POINTER;
        };
        let iid = identify(id);
        output_object(out, |pid, guest| create(pid, iid, guest))
    })
}

fn snapshot<T: Copy>(this: u64, out: u64, field: impl FnOnce(Snapshot) -> T) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let s = wau_state(rt::pid(), object_id(this), rt::now_ns());
        if s.status != 0 {
            return s.status;
        }
        write(out, field(s))
    })
}

fn initialize(this: u64, mode: u32, flags: u32, duration: i64, interval: i64, data: &[u8]) -> u32 {
    let g = wau_geometry(data, duration, interval);
    if g.status != 0 {
        return g.status;
    }
    let ptr = rt::alloc(g.bytes as usize, true);
    let hr = wau_initialize(
        rt::pid(),
        object_id(this),
        mode,
        flags,
        duration,
        interval,
        data,
        ptr,
    );
    if hr != 0 && ptr != 0 {
        rt::free(ptr);
    }
    hr
}

fn volumes(this: u64, count: u32, ptr: u64, set: bool) -> u32 {
    if ptr == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let mut values = [0; 8];
        let Some(levels) = values.get_mut(..count as usize) else {
            return E_INVALIDARG;
        };
        if set {
            if !readable(rt::pid(), ptr, core::mem::size_of_val(levels)) {
                return E_POINTER;
            }
            for (i, bits) in levels.iter_mut().enumerate() {
                *bits = get(ptr + 4 * i as u64).unwrap();
            }
        }
        let hr = wau_channels(rt::pid(), object_id(this), set, levels);
        if !set && hr == 0 {
            copy(ptr, levels);
        }
        hr
    })
}

fn session(this: u64, slot: u32, out: u64) -> u32 {
    kernel(|_| {
        let r = wau_session(rt::pid(), object_id(this), slot);
        if r.status != 0 {
            return r.status;
        }
        match r.kind {
            31 if out != 0 => allocated(out, rt::alloc(r.value as usize, true)),
            31 => E_POINTER,
            72 => write(out, [0u8; 16]),
            _ if slot == 3 || slot == 14 => write(out, r.value as u32),
            _ => r.status,
        }
    })
}

win64_fn! {
fn com_query_interface(this: u64, riid: u64, ppv: u64) -> u32 {
    interface(ppv, riid, |pid, iid, guest| {
        wau_query(pid, object_id(this), iid, guest)
    })
}

fn com_add_ref(this: u64) -> u32 {
    kernel(|_| wau_addref(rt::pid(), object_id(this)))
}

fn com_release(this: u64) -> u32 {
    kernel(|_| {
        let (pid, id) = (rt::pid(), object_id(this));
        loop {
            let r = wau_release(pid, id);
            if r.status == AUDCLNT_E_BUFFER_OPERATION_PENDING {
                yield_audio();
                continue;
            }
            if r.extra != 0 {
                let _guard = RENDER_COPY.lock();
                rt::free(r.extra);
            }
            if r.value != 0 {
                rt::free(r.value);
            }
            return r.kind;
        }
    })
}

fn enum_audio_endpoints(_this: u64, flow: u32, mask: u32, out: u64) -> u32 {
    kernel(|_| output_object(out, |pid, guest| wau_endpoints(pid, flow, mask, guest)))
}
fn get_default_audio_endpoint(_this: u64, flow: u32, role: u32, out: u64) -> u32 {
    kernel(|_| {
        output_object(out, |pid, guest| {
            wau_default_endpoint(pid, flow, role, guest)
        })
    })
}
fn get_device(_this: u64, id: u64, out: u64) -> u32 {
    if id == 0 || !put(out, 0u64) {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(text) = wide(id) else {
            return E_INVALIDARG;
        };
        let units: Vec<_> = text.encode_utf16().collect();
        output_object(out, |pid, guest| wau_get_device(pid, &units, guest))
    })
}
fn register_endpoint_notification_callback(_this: u64, client: u64) -> u32 {
    wau_notification(client)
}
fn unregister_endpoint_notification_callback(_this: u64, client: u64) -> u32 {
    wau_notification(client)
}
fn collection_get_count(this: u64, out: u64) -> u32 {
    kernel(|_| write(out, wau_count(rt::pid(), object_id(this))))
}
fn collection_item(this: u64, index: u32, out: u64) -> u32 {
    kernel(|_| {
        output_object(out, |pid, guest| {
            wau_item(pid, object_id(this), index, guest)
        })
    })
}
fn device_activate(_this: u64, riid: u64, _ctx: u32, _params: u64, out: u64) -> u32 {
    interface(out, riid, |pid, iid, guest| wau_activate(pid, iid, guest))
}
fn device_open_property_store(_this: u64, _access: u32, out: u64) -> u32 {
    kernel(|_| output_object(out, |pid, guest| wau_property_store(pid, guest)))
}
fn device_get_id(_this: u64, out: u64) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    kernel(|_| allocated(out, device_text(false)))
}
fn device_get_state(_this: u64, out: u64) -> u32 {
    write(out, wau_device_state())
}
fn endpoint_get_data_flow(_this: u64, out: u64) -> u32 {
    write(out, wau_data_flow())
}
fn propstore_get_count(_this: u64, out: u64) -> u32 {
    write(out, wau_property_count())
}
fn propstore_get_at(_this: u64, index: u32, out: u64) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    let mut key = [0; size_of::<PROPERTYKEY>()];
    let hr = wau_property_key(index, &mut key);
    if hr == 0 {
        copy(out, &key);
    }
    hr
}
fn propstore_get_value(_this: u64, key: u64, out: u64) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let Some(bytes) = get::<[u8; size_of::<PROPERTYKEY>()]>(key) else {
            return E_POINTER;
        };
        let r = wau_property_value(&bytes);
        if r.status != 0 {
            return r.status;
        }
        let mut pv = PROPVARIANT {
            vt: r.value as u16,
            ..Default::default()
        };
        match pv.vt {
            VT_LPWSTR => {
                pv.val1 = device_text(true);
                if pv.val1 == 0 {
                    return E_OUTOFMEMORY;
                }
            }
            VT_BLOB => {
                let mut mix = [0; size_of::<WAVEFORMATEXTENSIBLE>()];
                let hr = wau_mix_format(&mut mix);
                if hr != 0 {
                    return hr;
                }
                pv.val1 = mix.len() as u64;
                pv.val2 = guest_bytes(&mix);
                if pv.val2 == 0 {
                    return E_OUTOFMEMORY;
                }
            }
            _ => {}
        }
        write(out, pv)
    })
}
fn propstore_set_value(_this: u64, _key: u64, _pv: u64) -> u32 {
    wau_property_write(false)
}
fn propstore_commit(_this: u64) -> u32 {
    wau_property_write(true)
}

fn audio_client_initialize(
    this: u64,
    mode: u32,
    flags: u32,
    duration: i64,
    interval: i64,
    format: u64,
    _session: u64,
) -> u32 {
    kernel(|_| initialize(this, mode, flags, duration, interval, &format_bytes(format)))
}
fn audio_client_get_buffer_size(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.capacity)
}
fn audio_client_get_stream_latency(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.latency)
}
fn audio_client_get_current_padding(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.padding)
}
fn audio_client_is_format_supported(_this: u64, mode: u32, format: u64, closest: u64) -> u32 {
    kernel(|_| {
        put(closest, 0u64);
        let mut mix = [0; size_of::<WAVEFORMATEXTENSIBLE>()];
        let hr = wau_negotiate(mode, &format_bytes(format), closest != 0, &mut mix);
        if hr == S_FALSE && allocated(closest, guest_bytes(&mix)) != 0 {
            return E_OUTOFMEMORY;
        }
        hr
    })
}
fn audio_client_get_mix_format(_this: u64, out: u64) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let mut mix = [0; size_of::<WAVEFORMATEXTENSIBLE>()];
        let hr = wau_mix_format(&mut mix);
        if hr != 0 {
            return hr;
        }
        allocated(out, guest_bytes(&mix))
    })
}
fn audio_client_get_device_period(_this: u64, normal: u64, minimum: u64) -> u32 {
    let r = wau_device_period(normal != 0, minimum != 0);
    put(normal, r.value);
    put(minimum, r.extra);
    r.status
}
fn audio_client_start(this: u64) -> u32 {
    kernel(|teb| {
        let pid = rt::pid();
        let id = object_id(this);
        let n = with_worker(|ready| wau_start(pid, id, rt::now_ns(), ready));
        deliver(n, teb);
        n.status
    })
}
fn audio_client_stop(this: u64) -> u32 {
    kernel(|_| {
        let (pid, id) = (rt::pid(), object_id(this));
        loop {
            let hr = wau_stop(pid, id);
            if hr != AUDCLNT_E_BUFFER_OPERATION_PENDING {
                return hr;
            }
            yield_audio();
        }
    })
}
fn audio_client_reset(this: u64) -> u32 {
    kernel(|_| wau_reset(rt::pid(), object_id(this)))
}
fn audio_client_set_event_handle(this: u64, event: u64) -> u32 {
    kernel(|_| wau_set_event(rt::pid(), object_id(this), event))
}
fn audio_client_get_service(this: u64, riid: u64, out: u64) -> u32 {
    interface(out, riid, |pid, iid, guest| {
        wau_service(pid, object_id(this), iid, guest)
    })
}
fn audio_client2_is_offload_capable(_this: u64, _category: u32, out: u64) -> u32 {
    write(out, i32::from(wau_offload()))
}
fn audio_client2_set_client_properties(_this: u64, properties: u64) -> u32 {
    wau_client_properties(properties)
}
fn audio_client2_get_buffer_size_limits(
    _this: u64,
    format: u64,
    _events: i32,
    min: u64,
    max: u64,
) -> u32 {
    if min == 0 || max == 0 {
        return E_POINTER;
    }
    let r = wau_limits(format != 0);
    if r.status == 0 {
        put(min, r.value);
        put(max, r.extra);
    }
    r.status
}
fn audio_client3_get_shared_mode_engine_period(
    _this: u64,
    format: u64,
    normal: u64,
    fundamental: u64,
    min: u64,
    max: u64,
) -> u32 {
    kernel(|_| {
        let r = wau_engine_period(&format_bytes(format));
        if r.status == 0 {
            put(normal, r.kind);
            put(fundamental, r.value as u32);
            put(min, r.value as u32);
            put(max, r.extra as u32);
        }
        r.status
    })
}
fn audio_client3_get_current_shared_mode_engine_period(
    _this: u64,
    format: u64,
    period: u64,
) -> u32 {
    if format == 0 || period == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let mut mix = [0; size_of::<WAVEFORMATEXTENSIBLE>()];
        let r = wau_current_period(&mut mix);
        if r.status != 0 {
            return r.status;
        }
        let hr = allocated(format, guest_bytes(&mix));
        if hr == 0 {
            put(period, r.value as u32);
        }
        hr
    })
}
fn audio_client3_initialize_shared_audio_stream(
    this: u64,
    flags: u32,
    frames: u32,
    format: u64,
    _session: u64,
) -> u32 {
    kernel(|_| {
        let bytes = format_bytes(format);
        let r = wau_shared_period(&bytes, frames);
        if r.status != 0 {
            return r.status;
        }
        initialize(
            this,
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            r.value as i64,
            r.extra as i64,
            &bytes,
        )
    })
}
fn render_client_get_buffer(this: u64, frames: u32, out: u64) -> u32 {
    kernel(|teb| {
        let pid = rt::pid();
        if !rt::is_overlapped_writable(pid, out, size_of::<u64>()) {
            return E_POINTER;
        }
        let r = wau_get_buffer(pid, object_id(this), teb, frames);
        put(out, r.value);
        r.status
    })
}
fn render_client_release_buffer(this: u64, frames: u32, flags: u32) -> u32 {
    kernel(|teb| {
        let (pid, id) = (rt::pid(), object_id(this));
        let mut pcm = RENDER_COPY.lock();
        let r = wau_render_request(pid, id, teb, frames, flags);
        if r.status != 0 {
            return r.status;
        }
        let len = r.kind as usize;
        if len != 0 && !readable(pid, r.value, len) {
            return E_POINTER;
        }
        pcm.clear();
        if pcm.try_reserve(len).is_err() {
            return E_OUTOFMEMORY;
        }
        pcm.resize(len, 0);
        if !read_bytes(r.value, &mut pcm) {
            return E_POINTER;
        }
        wau_release_buffer(pid, id, teb, r.extra, frames, flags, &pcm)
    })
}
fn audio_clock_get_frequency(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| u64::from(s.rate))
}
fn audio_clock_get_position(this: u64, out: u64, qpc: u64) -> u32 {
    snapshot(this, out, |s| {
        put(qpc, s.qpc);
        s.position
    })
}
fn audio_clock_get_characteristics(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.characteristics)
}
fn simple_volume_set_master(this: u64, level: f32, _context: u64) -> u32 {
    kernel(|_| wau_master(rt::pid(), object_id(this), level.to_bits()))
}
fn simple_volume_get_master(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.master)
}
fn simple_volume_set_mute(this: u64, mute: i32, _context: u64) -> u32 {
    kernel(|_| wau_mute(rt::pid(), object_id(this), mute))
}
fn simple_volume_get_mute(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.mute)
}
fn stream_volume_get_channel_count(this: u64, out: u64) -> u32 {
    snapshot(this, out, |s| s.channels)
}
fn stream_volume_set_channel_volume(this: u64, index: u32, level: f32) -> u32 {
    kernel(|_| wau_channel(rt::pid(), object_id(this), index, true, level.to_bits()).status)
}
fn stream_volume_get_channel_volume(this: u64, index: u32, out: u64) -> u32 {
    if out == 0 {
        return E_POINTER;
    }
    kernel(|_| {
        let r = wau_channel(rt::pid(), object_id(this), index, false, 0);
        if r.status == 0 {
            put(out, r.value as u32);
        }
        r.status
    })
}
fn stream_volume_set_all_volumes(this: u64, count: u32, values: u64) -> u32 {
    volumes(this, count, values, true)
}
fn stream_volume_get_all_volumes(this: u64, count: u32, values: u64) -> u32 {
    volumes(this, count, values, false)
}

fn session_ctrl_get_state(this: u64, out: u64) -> u32 {
    session(this, 3, out)
}
fn session_ctrl_get_display_name(this: u64, out: u64) -> u32 {
    session(this, 4, out)
}
fn session_ctrl_set_display_name(this: u64, _name: u64, _context: u64) -> u32 {
    session(this, 5, 0)
}
fn session_ctrl_get_icon_path(this: u64, out: u64) -> u32 {
    session(this, 6, out)
}
fn session_ctrl_set_icon_path(this: u64, _name: u64, _context: u64) -> u32 {
    session(this, 7, 0)
}
fn session_ctrl_get_grouping_param(this: u64, out: u64) -> u32 {
    session(this, 8, out)
}
fn session_ctrl_set_grouping_param(this: u64, _group: u64, _context: u64) -> u32 {
    session(this, 9, 0)
}
fn session_ctrl_register_notification(this: u64, _client: u64) -> u32 {
    session(this, 10, 0)
}
fn session_ctrl_unregister_notification(this: u64, _client: u64) -> u32 {
    session(this, 11, 0)
}
fn session_ctrl_get_session_id(this: u64, out: u64) -> u32 {
    session(this, 12, out)
}
fn session_ctrl_get_session_instance_id(this: u64, out: u64) -> u32 {
    session(this, 13, out)
}
fn session_ctrl_get_process_id(this: u64, out: u64) -> u32 {
    session(this, 14, out)
}
fn session_ctrl_is_system_sounds(this: u64) -> u32 {
    session(this, 15, 0)
}
fn session_ctrl_set_ducking(this: u64, _opt_out: i32) -> u32 {
    session(this, 16, 0)
}
}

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
    get_display_name: session_ctrl_get_display_name,
    set_display_name: session_ctrl_set_display_name,
    get_icon_path: session_ctrl_get_icon_path,
    set_icon_path: session_ctrl_set_icon_path,
    get_grouping_param: session_ctrl_get_grouping_param,
    set_grouping_param: session_ctrl_set_grouping_param,
    register_notification: session_ctrl_register_notification,
    unregister_notification: session_ctrl_unregister_notification,
    get_session_id: session_ctrl_get_session_id,
    get_session_instance_id: session_ctrl_get_session_instance_id,
    get_process_id: session_ctrl_get_process_id,
    is_system_sounds: session_ctrl_is_system_sounds,
    set_ducking: session_ctrl_set_ducking,
};

pub(crate) fn co_create_mmdevice_enumerator(iid: Option<[u8; 16]>) -> Result<u64, u32> {
    kernel(|_| {
        object(|pid, guest| {
            wau_create(
                pid,
                identify(CLSID_MMDeviceEnumerator),
                identify(iid.unwrap_or(IID_IUnknown)),
                guest,
            )
        })
    })
}

pub(crate) fn try_co_create_instance(
    clsid: [u8; 16],
    iid: Option<[u8; 16]>,
) -> Option<Result<u64, u32>> {
    (identify(clsid) == identify(CLSID_MMDeviceEnumerator))
        .then(|| co_create_mmdevice_enumerator(iid))
}

fn wave_caps(device: u64, out: u64, size: u32, wide: bool) -> u32 {
    let mut caps = [0; size_of::<WAVEOUTCAPSW>()];
    let len = if wide {
        caps.len()
    } else {
        size_of::<WAVEOUTCAPSA>()
    };
    let n = if out == 0 { 0 } else { len.min(size as usize) };
    let rc = wau_wave_caps(device, wide, &mut caps[..n]);
    if rc == 0 {
        copy(out, &caps[..n]);
    }
    rc
}

fn wave_header(handle: u64, key: u64, size: u32, prepare: Option<bool>) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        let pid = rt::pid();
        let _guard = HEADERS.lock();
        if (size as usize) < size_of::<WAVEHDR>()
            || !rt::is_overlapped_writable(pid, key, size_of::<WAVEHDR>())
        {
            return MMSYSERR_INVALPARAM;
        }
        let Some(h) = get::<WAVEHDR>(key) else {
            return MMSYSERR_INVALPARAM;
        };
        let header = Header {
            key,
            data: h.lpData,
            owner: teb,
            size,
            bytes: h.dwBufferLength,
            flags: h.dwFlags,
        };
        let r = if let Some(enable) = prepare {
            wau_wave_prepare(pid, handle, header, enable)
        } else {
            let len = header.bytes as usize;
            if len > MAX_HEADER_BYTES || (len != 0 && !readable(pid, header.data, len)) {
                return MMSYSERR_INVALPARAM;
            }
            let Some(mut pcm) = pcm_bytes(len) else {
                return MMSYSERR_NOMEM;
            };
            if !read_bytes(header.data, &mut pcm) {
                return MMSYSERR_INVALPARAM;
            }
            with_worker(|ready| wau_wave_write(pid, handle, header, &pcm, rt::now_ns(), ready))
        };
        if r.status == 0 {
            put(
                key + core::mem::offset_of!(WAVEHDR, dwFlags) as u64,
                r.value as u32,
            );
        }
        r.status
    })
}

fn wave_fence(handle: u64, operation: extern "C" fn(u32, u64) -> u32) -> u32 {
    kernel(|teb| {
        loop {
            let rc = operation(rt::pid(), handle);
            if rc != WAVERR_STILLPLAYING {
                flush_pending_wave_callbacks(teb);
                return rc;
            }
            yield_audio();
        }
    })
}

win64_fn! {
pub(crate) fn waveOutGetNumDevs() -> u32 {
    wau_wave_devices()
}
pub(crate) fn waveOutGetDevCapsW(device_id: u64, caps: u64, cb_caps: u32) -> u32 {
    wave_caps(device_id, caps, cb_caps, true)
}
pub(crate) fn waveOutGetDevCapsA(device_id: u64, caps: u64, cb_caps: u32) -> u32 {
    wave_caps(device_id, caps, cb_caps, false)
}
pub(crate) fn waveOutOpen(
    phwo: u64,
    device_id: u32,
    pwfx: u64,
    dw_callback: u64,
    dw_instance: u64,
    fdw_open: u32,
) -> u32 {
    kernel(|teb| {
        let pid = rt::pid();
        let Some(admission) = admit(pid) else {
            return MMSYSERR_NOMEM;
        };
        let writable = rt::is_overlapped_writable(pid, phwo, size_of::<u64>());
        let n = wau_wave_open(
            pid,
            device_id,
            &format_bytes(pwfx),
            dw_callback,
            dw_instance,
            fdw_open,
            teb,
            writable,
        );
        if n.status == 0 && n.handle != 0 {
            put(phwo, n.handle);
            drop(admission);
            deliver(n, teb);
            flush_pending_wave_callbacks(teb);
        }
        n.status
    })
}
pub(crate) fn waveOutPrepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    wave_header(hwo, pwh, cbwh, Some(true))
}
pub(crate) fn waveOutUnprepareHeader(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    wave_header(hwo, pwh, cbwh, Some(false))
}
pub(crate) fn waveOutWrite(hwo: u64, pwh: u64, cbwh: u32) -> u32 {
    wave_header(hwo, pwh, cbwh, None)
}
pub(crate) fn waveOutReset(hwo: u64) -> u32 {
    wave_fence(hwo, wau_wave_reset)
}
pub(crate) fn waveOutClose(hwo: u64) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        let n = wau_wave_close(rt::pid(), hwo, teb);
        deliver(n, teb);
        n.status
    })
}
pub(crate) fn waveOutPause(hwo: u64) -> u32 {
    wave_fence(hwo, wau_wave_pause)
}
pub(crate) fn waveOutRestart(hwo: u64) -> u32 {
    kernel(|_| with_worker(|ready| wau_wave_restart(rt::pid(), hwo, rt::now_ns(), ready)))
}
pub(crate) fn waveOutGetPosition(hwo: u64, pmmt: u64, cbmmt: u32) -> u32 {
    kernel(|teb| {
        flush_pending_wave_callbacks(teb);
        if cbmmt < size_of::<MMTIME>() as u32
            || !rt::is_overlapped_writable(rt::pid(), pmmt, size_of::<MMTIME>())
        {
            return MMSYSERR_INVALPARAM;
        }
        let Some(kind) = get(pmmt) else {
            return MMSYSERR_INVALPARAM;
        };
        let r = wau_wave_position(rt::pid(), hwo, kind, cbmmt);
        if r.status == 0 {
            put(
                pmmt,
                MMTIME {
                    wType: r.kind,
                    u: r.value.to_le_bytes(),
                },
            );
        }
        r.status
    })
}
pub(crate) fn waveOutGetVolume(hwo: u64, pdw_volume: u64) -> u32 {
    if pdw_volume == 0 {
        return MMSYSERR_INVALPARAM;
    }
    kernel(|_| {
        let r = wau_wave_volume(
            rt::pid(),
            hwo,
            false,
            crate::audio_session::OUTPUT_VOLUME.percent().into(),
        );
        if r.status == 0 {
            put(pdw_volume, r.value as u32);
        }
        r.status
    })
}
pub(crate) fn waveOutSetVolume(hwo: u64, dw_volume: u32) -> u32 {
    kernel(|_| {
        let r = wau_wave_volume(rt::pid(), hwo, true, dw_volume);
        if r.kind == 1 {
            crate::audio_session::OUTPUT_VOLUME.set_level(r.value as u8);
        }
        r.status
    })
}
}

pub(crate) fn reset_process() {
    let mut worker = WORKER.lock();
    worker.resetting = true;
    while worker.running || worker.starting {
        drop(worker);
        yield_audio();
        worker = WORKER.lock();
    }
    let pids = core::mem::take(&mut worker.processes);
    drop(worker);
    crate::native_threads::reap_retired();
    for pid in pids {
        while wau_retire(pid) == AUDCLNT_E_BUFFER_OPERATION_PENDING {
            yield_audio();
        }
    }
    *RENDER_COPY.lock() = Vec::new();
    WORKER.lock().resetting = false;
}

#[allow(dead_code)]
pub(crate) fn reset_process_state() {
    reset_process();
}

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

    static AUDIO_TEST: Mutex<()> = Mutex::new(());

    fn pcm(rate: u32) -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        }
    }

    fn out<T>(v: &mut T) -> u64 {
        ptr::from_mut(v) as u64
    }

    #[test]
    fn periods_fit_twice_and_fractional_rates_conserve_frames() {
        let _guard = AUDIO_TEST.lock();
        let data = format_bytes(ptr::from_ref(&pcm(48000)) as u64);
        let g = wau_geometry(&data, 0, 10_000_000);
        assert_eq!((g.status, g.period, g.capacity), (0, 48_000, 96_000));
        assert_eq!(
            wau_geometry(&data, 0, 10_000_209).status,
            AUDCLNT_E_INVALID_DEVICE_PERIOD
        );
        for rate in [8000, 44100, 48000, 96000, 192000] {
            let pid = rt::pid();
            let client = wau_activate(pid, identify(IID_IAudioClient), 1).value;
            let data = format_bytes(ptr::from_ref(&pcm(rate)) as u64);
            assert_eq!(
                wau_initialize(pid, client, 0, 0, 20_000_000, 0, &data, 2),
                0
            );
            let render = wau_service(pid, client, identify(IID_IAudioRenderClient), 3).value;
            let count = 10240 * rate / 48000;
            let grant = wau_get_buffer(pid, render, 1, count);
            assert_eq!(grant.status, 0);
            assert_eq!(
                wau_release_buffer(
                    pid,
                    render,
                    1,
                    grant.extra,
                    count,
                    AUDCLNT_BUFFERFLAGS_SILENT,
                    &[]
                ),
                0
            );
            assert_eq!(wau_start(pid, client, 0, true).status, 0);
            for i in 1..=10 {
                assert_eq!(safe::wau_mix(1024 * i, 1024, &mut |_| 0), 0);
                wau_complete(1024 * i);
            }
            assert_eq!(wau_state(pid, client, 0).position, u64::from(count));
            assert_eq!(wau_release(pid, client).kind, 0);
            assert_eq!(wau_release(pid, render).extra, 2);
        }
    }

    #[test]
    fn com_identity_endpoint_properties_and_format_negotiation() {
        let _guard = AUDIO_TEST.lock();
        let enumerator =
            try_co_create_instance(CLSID_MMDeviceEnumerator, Some(IID_IMMDeviceEnumerator))
                .unwrap()
                .unwrap();
        assert_eq!(
            get::<u64>(enumerator),
            Some(ptr::addr_of!(ENUMERATOR_VTABLE) as u64)
        );
        let mut same = 0u64;
        assert_eq!(
            (ENUMERATOR_VTABLE.qi)(enumerator, IID_IUnknown.as_ptr() as u64, out(&mut same)),
            S_OK
        );
        assert_eq!(same, enumerator);
        assert_eq!(com_release(same), 1);
        let mut list = 0u64;
        assert_eq!(
            enum_audio_endpoints(enumerator, E_ALL, DEVICE_STATE_ACTIVE, out(&mut list)),
            S_OK
        );
        let mut n = 0u32;
        assert_eq!(collection_get_count(list, out(&mut n)), S_OK);
        assert_eq!(n, 1);
        let mut device = 0u64;
        assert_eq!(collection_item(list, 0, out(&mut device)), S_OK);
        let mut endpoint = 0u64;
        assert_eq!(
            com_query_interface(device, IID_IMMEndpoint.as_ptr() as u64, out(&mut endpoint)),
            S_OK
        );
        assert_eq!(endpoint_get_data_flow(endpoint, out(&mut n)), S_OK);
        assert_eq!(n, E_RENDER);
        let mut store = 0u64;
        assert_eq!(device_open_property_store(device, 0, out(&mut store)), S_OK);
        let mut key = [0u8; 20];
        assert_eq!(propstore_get_at(store, 3, out(&mut key)), S_OK);
        let mut pv = PROPVARIANT::default();
        assert_eq!(
            propstore_get_value(store, out(&mut key), out(&mut pv)),
            S_OK
        );
        assert_eq!((pv.vt, pv.val1), (VT_BLOB, 40));
        assert_eq!(wau_parse(&format_bytes(pv.val2)).tag, 3);
        rt::free(pv.val2);
        let mut bad = pcm(7999);
        let mut closest = 0u64;
        assert_eq!(
            audio_client_is_format_supported(0, 0, out(&mut bad), out(&mut closest)),
            S_FALSE
        );
        assert_eq!(wau_parse(&format_bytes(closest)).rate, 48_000);
        rt::free(closest);
        for p in [endpoint, store, device, list, enumerator] {
            assert_eq!(com_release(p), 0);
        }
    }

    #[test]
    fn com_retry_clock_and_last_release() {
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
        let id = object_id(client);
        assert_eq!(
            render_client_get_buffer(render, 480, &mut buf as *mut _ as u64),
            S_OK
        );
        assert_ne!(buf, 0);
        assert_eq!(
            render_client_release_buffer(render, 480, AUDCLNT_BUFFERFLAGS_SILENT),
            S_OK
        );
        WORKER.lock().running = true;
        let start = 1_000_000_000;
        assert_eq!(wau_start(rt::pid(), id, start, true).status, S_OK);
        assert_eq!(audio_client_start(client), S_OK);
        wau_pace(start + 5_000_000);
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
        assert_eq!(wau_state(rt::pid(), id, 0).status, E_POINTER);
        WORKER.lock().running = false;
    }

    #[test]
    fn split_grant_rejected_submit_and_clock_retirement() {
        let _guard = AUDIO_TEST.lock();
        let mut client = 0u64;
        let mut render = 0u64;
        let mut volume = 0u64;
        let mut channels = 0u64;
        let mut clock = 0u64;
        let mut format = pcm(48_000);
        assert_eq!(
            device_activate(0, IID_IAudioClient3.as_ptr() as u64, 0, 0, out(&mut client)),
            S_OK
        );
        assert_eq!(
            audio_client3_initialize_shared_audio_stream(client, 0, 480, out(&mut format), 0),
            S_OK
        );
        for (iid, addr) in [
            (IID_IAudioRenderClient, &mut render),
            (IID_IAudioClock, &mut clock),
            (IID_ISimpleAudioVolume, &mut volume),
            (IID_IAudioStreamVolume, &mut channels),
        ] {
            assert_eq!(
                audio_client_get_service(client, iid.as_ptr() as u64, out(addr)),
                0
            );
        }
        let mut buf = 0u64;
        assert_eq!(render_client_get_buffer(render, 0, out(&mut buf)), 0);
        assert_eq!(
            render_client_get_buffer(render, 1, out(&mut buf)),
            AUDCLNT_E_OUT_OF_ORDER
        );
        assert_eq!(
            audio_client_reset(client),
            AUDCLNT_E_BUFFER_OPERATION_PENDING
        );
        assert_eq!(render_client_release_buffer(render, 0, 0), 0);
        assert_eq!(render_client_get_buffer(render, 3, out(&mut buf)), 0);
        assert_eq!(
            wau_render_request(rt::pid(), object_id(render), u64::MAX, 3, 0).status,
            AUDCLNT_E_OUT_OF_ORDER
        );
        assert_eq!(
            render_client_release_buffer(render, 4, 0),
            AUDCLNT_E_INVALID_SIZE
        );
        copy(buf, &[100i16, -100, 200, -200, 300, -300]);
        assert_eq!(render_client_release_buffer(render, 3, 0), 0);
        assert_eq!(
            render_client_release_buffer(render, 1, 0),
            AUDCLNT_E_OUT_OF_ORDER
        );
        assert_eq!(simple_volume_set_master(volume, 0.5, 0), 0);
        assert_eq!(
            stream_volume_set_all_volumes(channels, 2, out(&mut [0.5f32, 1.])),
            0
        );
        let mut gains = [0f32; 2];
        assert_eq!(
            stream_volume_get_all_volumes(channels, 2, out(&mut gains)),
            0
        );
        assert_eq!(gains, [0.5, 1.]);
        WORKER.lock().running = true;
        assert_eq!(audio_client_start(client), 0);
        let mut padding = 0u32;
        let mut pos = 0u64;
        for rc in [1, 2, 0] {
            assert_eq!(
                safe::wau_mix(2, 2, &mut |samples| {
                    assert_eq!(samples, [25, -50, 50, -100]);
                    rc
                }),
                rc
            );
            assert_eq!(
                audio_client_get_current_padding(client, out(&mut padding)),
                0
            );
            assert_eq!(padding, if rc == 0 { 1 } else { 3 });
            assert_eq!(audio_clock_get_position(clock, out(&mut pos), 0), 0);
            assert_eq!(pos, 0);
        }
        assert_eq!(
            render_client_get_buffer(render, 960, out(&mut buf)),
            AUDCLNT_E_BUFFER_TOO_LARGE
        );
        wau_complete(2);
        assert_eq!(audio_clock_get_position(clock, out(&mut pos), 0), 0);
        assert_eq!(pos, 2);
        assert_eq!(render_client_get_buffer(render, 959, out(&mut buf)), 0);
        assert_eq!(
            render_client_release_buffer(render, 959, AUDCLNT_BUFFERFLAGS_SILENT),
            0
        );
        assert_eq!(
            safe::wau_mix(963, 961, &mut |samples| {
                assert_eq!(&samples[..2], &[75, -150]);
                assert!(samples[2..].iter().all(|&s| s == 0));
                0
            }),
            0
        );
        wau_complete(963);
        let s = wau_state(rt::pid(), object_id(clock), 0);
        assert_eq!((s.position, s.padding, s.underruns), (962, 0, 1));
        assert_eq!(audio_client_stop(client), 0);
        assert_eq!(audio_client_reset(client), 0);
        for obj in [render, channels, clock, volume, client] {
            assert_eq!(com_release(obj), 0);
        }
        WORKER.lock().running = false;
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
        WORKER.lock().running = true;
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
        assert_eq!(safe::wau_mix(480, 480, &mut |_| 1), 1);
        assert_eq!(safe::wau_mix(480, 480, &mut |_| 0), 0);
        wau_complete(479);
        let mut pos = MMTIME {
            wType: TIME_SAMPLES,
            ..Default::default()
        };
        assert_eq!(waveOutGetPosition(handle, out(&mut pos), 12), 0);
        assert_eq!(u64::from_le_bytes(pos.u), 0);
        wau_complete(480);
        assert_eq!(waveOutGetPosition(handle, out(&mut pos), 12), 0);
        assert_eq!(u64::from_le_bytes(pos.u), 480);
        assert_eq!(headers[0].dwFlags, 0x40 | WHDR_PREPARED | WHDR_DONE);
        assert_eq!(headers[1].dwFlags, 0x40 | WHDR_PREPARED | WHDR_INQUEUE);
        assert_eq!(waveOutReset(handle), 0);
        assert_eq!(waveOutReset(handle), 0);
        assert_eq!(
            headers.map(|h| h.dwFlags),
            [0x40 | WHDR_PREPARED | WHDR_DONE; 2]
        );
        assert_eq!(waveOutGetPosition(handle, out(&mut pos), 12), 0);
        assert_eq!(u64::from_le_bytes(pos.u), 0);
        WORKER.lock().running = false;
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
